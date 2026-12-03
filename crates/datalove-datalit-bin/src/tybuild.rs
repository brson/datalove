//! Type descriptors made at run time, from the binary encoding of types.
//!
//! [`TyArena`] decodes a type's encoding and builds its descriptors, which it
//! owns along with the names they point at. It needs no salsa database:
//! every size and offset comes from [`datalove_rtdt::layout`], as the other
//! descriptor builders' do, so a value made with these descriptors is laid
//! out as compiled code and the runtime expect.
//!
//! Descriptors are handed out as raw pointers and live as long as the arena.
//! Keeping the arena alive while any value made with them is, is the
//! caller's to do: a `data` holds a raw pointer to its descriptor, and
//! destroying it reads it.

// This crate does not depend on bcts, which brings salsa, so it cannot use
// `LookupMap`. Its hash containers here are only looked up in, never walked.
#![allow(clippy::disallowed_types)]

use std::collections::{BTreeMap, HashSet};

use crate::read::{
    DecodeError, DecodeErrorKind, Reader, is_identifier, read_name, read_string, read_varint, read_varint_usize,
};
use datalove_rtdt::bisim::UnionFind;
use datalove_rtdt::shapes::{Shape, ShapeId, TyBuilder};
use datalove_rtdt::tyenc::{tag, type_bytes};
use datalove_rtdt::*;
use std::option::Option;
use std::result::Result;
use std::string::String;

/// How deeply a type may nest before the decoder refuses it.
pub const MAX_TYPE_DEPTH: usize = 256;

/// A type read from its encoding, before it has descriptors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TyTree {
    Scalar(TyTag),
    Tuple(Vec<TyTree>),
    Struct(Vec<(String, TyTree)>),
    Enum(Vec<(String, Option<TyTree>)>),
    Atom(String),
    Term(String, Box<TyTree>),
    List(Box<TyTree>),
    Set(Box<TyTree>),
    Map(Box<TyTree>, Box<TyTree>),
    Tensor(Box<TyTree>, u32),
    Table(Vec<(String, TyTree)>),
    Option(Box<TyTree>),
    Result(Box<TyTree>),
    /// A binder the body may refer back to.
    Rec(Box<TyTree>),
    /// A reference to an enclosing binder by de Bruijn index.
    Var(u32),
}

/// Read a type's encoding into a tree, checking everything but canonical
/// form, which needs the descriptors.
pub fn read_type_tree(r: &mut Reader<'_>) -> Result<TyTree, DecodeError> {
    read_tree(r, &mut Scope::default(), 0)
}

/// The binders around what is being read.
#[derive(Default)]
struct Scope {
    /// How many binders are in scope.
    binders: usize,
    /// How many of them, outermost first, have a collection between them and
    /// here: those that may be referred to.
    guarded: usize,
}

fn read_tree(r: &mut Reader<'_>, scope: &mut Scope, depth: usize) -> Result<TyTree, DecodeError> {
    if depth > MAX_TYPE_DEPTH {
        return Err(r.error(DecodeErrorKind::TooDeep));
    }
    let at = r.pos();
    let t = r.byte()?;
    let scalar = |tag: TyTag| Ok(TyTree::Scalar(tag));
    // The types inside a collection may refer to any binder in scope.
    let collection = |r: &mut Reader<'_>, scope: &mut Scope| {
        let saved = scope.guarded;
        scope.guarded = scope.binders;
        let tree = read_tree(r, scope, depth + 1);
        scope.guarded = saved;
        tree
    };
    match t {
        tag::BOOL => scalar(TyTag::Bool),
        tag::U8 => scalar(TyTag::U8),
        tag::I8 => scalar(TyTag::I8),
        tag::U16 => scalar(TyTag::U16),
        tag::I16 => scalar(TyTag::I16),
        tag::U32 => scalar(TyTag::U32),
        tag::I32 => scalar(TyTag::I32),
        tag::U64 => scalar(TyTag::U64),
        tag::I64 => scalar(TyTag::I64),
        tag::INDEX => scalar(TyTag::Index),
        tag::OFFSET => scalar(TyTag::Offset),
        tag::F32 => scalar(TyTag::F32),
        tag::F64 => scalar(TyTag::F64),
        tag::INT => scalar(TyTag::Int),
        tag::STRING => scalar(TyTag::String),
        tag::DATA => scalar(TyTag::Data),
        tag::ERROR => scalar(TyTag::Error),
        tag::ATOM => Ok(TyTree::Atom(read_name(r)?)),
        tag::TERM => {
            // A term is named by an identifier, but for the temporal types,
            // which are carried as terms under names no program can write and
            // only over their own tuple of integers.
            let start = r.pos();
            let name = read_string(r)?;
            let temporal = datalove_rtdt::temporal::TemporalKind::from_term_name(&name);
            if temporal.is_none() && !is_identifier(&name) {
                return Err(DecodeError { at: start, kind: DecodeErrorKind::BadName });
            }
            let payload = read_tree(r, scope, depth + 1)?;
            if let Some(kind) = temporal {
                let own = TyTree::Tuple(kind.fields().iter().map(|f| TyTree::Scalar(f.tag())).collect());
                if payload != own {
                    return Err(DecodeError { at: start, kind: DecodeErrorKind::BadTemporal });
                }
            }
            Ok(TyTree::Term(name, Box::new(payload)))
        }
        tag::TUPLE => {
            let n = read_count(r)?;
            // Grown as read, not reserved from the count, which the input
            // may claim is anything.
            let mut fields = Vec::with_capacity(n.min(64));
            for _ in 0..n {
                fields.push(read_tree(r, scope, depth + 1)?);
            }
            Ok(TyTree::Tuple(fields))
        }
        tag::STRUCT => {
            let mut names = Names::default();
            let n = read_count(r)?;
            let mut fields = Vec::with_capacity(n.min(64));
            for _ in 0..n {
                let name = names.read(r)?;
                fields.push((name, read_tree(r, scope, depth + 1)?));
            }
            Ok(TyTree::Struct(fields))
        }
        tag::TABLE => {
            let mut names = Names::default();
            let n = read_count(r)?;
            let mut columns = Vec::with_capacity(n.min(64));
            for _ in 0..n {
                let name = names.read(r)?;
                columns.push((name, collection(r, scope)?));
            }
            Ok(TyTree::Table(columns))
        }
        tag::ENUM => {
            let n = read_count(r)?;
            let mut variants: Vec<(String, Option<TyTree>)> = Vec::with_capacity(n.min(64));
            for _ in 0..n {
                let name_at = r.pos();
                let name = read_name(r)?;
                if variants.last().is_some_and(|(prev, _)| prev.as_str() >= name.as_str()) {
                    return Err(DecodeError { at: name_at, kind: DecodeErrorKind::NotCanonical });
                }
                let payload = if r.flag()? { Some(read_tree(r, scope, depth + 1)?) } else { None };
                variants.push((name, payload));
            }
            Ok(TyTree::Enum(variants))
        }
        tag::LIST => Ok(TyTree::List(Box::new(collection(r, scope)?))),
        tag::SET => Ok(TyTree::Set(Box::new(collection(r, scope)?))),
        tag::MAP => {
            let key = collection(r, scope)?;
            let value = collection(r, scope)?;
            Ok(TyTree::Map(Box::new(key), Box::new(value)))
        }
        tag::TENSOR => {
            let element = collection(r, scope)?;
            let rank_at = r.pos();
            let rank = read_varint(r)?;
            if rank == 0 || rank > u32::MAX as u64 {
                return Err(DecodeError { at: rank_at, kind: DecodeErrorKind::OutOfRange });
            }
            Ok(TyTree::Tensor(Box::new(element), rank as u32))
        }
        tag::OPTION => Ok(TyTree::Option(Box::new(read_tree(r, scope, depth + 1)?))),
        tag::RESULT => Ok(TyTree::Result(Box::new(read_tree(r, scope, depth + 1)?))),
        tag::REC => {
            scope.binders += 1;
            let body = read_tree(r, scope, depth + 1);
            scope.binders -= 1;
            Ok(TyTree::Rec(Box::new(body?)))
        }
        tag::VAR => {
            let index_at = r.pos();
            let index = read_varint(r)?;
            if index >= scope.binders as u64 {
                return Err(DecodeError { at: index_at, kind: DecodeErrorKind::OutOfRange });
            }
            // The binder's place, counting from the outermost.
            if scope.binders - 1 - index as usize >= scope.guarded {
                return Err(DecodeError { at, kind: DecodeErrorKind::Unguarded });
            }
            Ok(TyTree::Var(index as u32))
        }
        other => Err(DecodeError { at, kind: DecodeErrorKind::BadByte(other) }),
    }
}

/// The names of a struct's fields or a table's columns, as they are read,
/// to refuse one read twice.
#[derive(Default)]
struct Names(HashSet<String>);

impl Names {
    fn read(&mut self, r: &mut Reader<'_>) -> Result<String, DecodeError> {
        let at = r.pos();
        let name = read_name(r)?;
        if !self.0.insert(name.clone()) {
            return Err(DecodeError { at, kind: DecodeErrorKind::DuplicateName });
        }
        Ok(name)
    }
}

/// Read a count of parts. Each part takes at least a byte, so a count
/// larger than the input fails when the input runs out.
fn read_count(r: &mut Reader<'_>) -> Result<usize, DecodeError> {
    let at = r.pos();
    let n = read_varint_usize(r)?;
    if n > u32::MAX as usize {
        return Err(DecodeError { at, kind: DecodeErrorKind::OutOfRange });
    }
    Ok(n)
}

/// Descriptors made at run time, and everything they point at.
pub struct TyArena {
    builder: TyBuilder,
    /// Every type decoded, by its encoding, which is canonical.
    decoded: BTreeMap<Vec<u8>, *const TyDesc>,
}

impl Default for TyArena {
    fn default() -> Self {
        TyArena::new()
    }
}

impl TyArena {
    pub fn new() -> TyArena {
        TyArena { builder: TyBuilder::new(), decoded: BTreeMap::new() }
    }

    /// Read a type's encoding and return its descriptor.
    ///
    /// The encoding must be canonical: the one [`datalove_rtdt::tyenc::encode_type`]
    /// writes for the type. A type read before is found again rather than
    /// built twice.
    pub fn read_type(&mut self, r: &mut Reader<'_>) -> Result<*const TyDesc, DecodeError> {
        let start = r.pos();
        let tree = read_type_tree(r)?;
        let bytes = r.since(start);
        if let Some(&td) = self.decoded.get(bytes) {
            return Ok(td);
        }
        let td = self.build(&tree);
        // SAFETY: just built, and owned by this arena.
        if type_bytes(unsafe { TyDescRef::from_ptr(td) }) != bytes {
            return Err(DecodeError { at: start, kind: DecodeErrorKind::NotCanonical });
        }
        self.decoded.insert(bytes.to_vec(), td);
        Ok(td)
    }

    /// The descriptor of a type encoded in `bytes`, which hold nothing else.
    pub fn type_from_bytes(&mut self, bytes: &[u8]) -> Result<*const TyDesc, DecodeError> {
        let mut r = Reader::new(bytes);
        let td = self.read_type(&mut r)?;
        r.finish()?;
        Ok(td)
    }

    /// Build the descriptor of a type tree, which must be closed: every
    /// reference refers to a binder within it, through a collection.
    pub fn build(&mut self, tree: &TyTree) -> *const TyDesc {
        let id = self.intern(tree);
        self.builder.desc(id)
    }

    /// The descriptor of a tuple of the types given.
    pub fn tuple(&mut self, fields: &[*const TyDesc]) -> *const TyDesc {
        let fields = fields.iter().map(|&f| self.builder.intern(Shape::Desc(f))).collect();
        let id = self.builder.intern(Shape::Tuple(fields));
        self.builder.desc(id)
    }

    /// The descriptor of a type with no parts: a number, `int`, `string`,
    /// `data` or `error`.
    pub fn scalar(&mut self, t: TyTag) -> *const TyDesc {
        let id = self.builder.intern(Shape::Scalar(t));
        self.builder.desc(id)
    }

    fn intern(&mut self, tree: &TyTree) -> ShapeId {
        let shape = match tree {
            TyTree::Scalar(t) => Shape::Scalar(*t),
            TyTree::Var(index) => Shape::Var(*index),
            TyTree::Rec(body) => Shape::Rec(self.intern(body)),
            TyTree::Tuple(fields) => Shape::Tuple(fields.iter().map(|f| self.intern(f)).collect()),
            TyTree::Struct(fields) => Shape::Struct(fields.iter().map(|(n, f)| (n.as_str().into(), self.intern(f))).collect()),
            TyTree::Enum(variants) => Shape::Enum(
                variants.iter().map(|(n, p)| (n.as_str().into(), p.as_ref().map(|p| self.intern(p)))).collect(),
            ),
            TyTree::Atom(name) => Shape::Atom(name.as_str().into()),
            TyTree::Term(name, payload) => Shape::Term(name.as_str().into(), self.intern(payload)),
            TyTree::List(element) => Shape::List(self.intern(element)),
            TyTree::Set(element) => Shape::Set(self.intern(element)),
            TyTree::Map(key, value) => Shape::Map(self.intern(key), self.intern(value)),
            TyTree::Tensor(element, rank) => Shape::Tensor(self.intern(element), *rank),
            TyTree::Table(columns) => Shape::Table(columns.iter().map(|(n, c)| (n.as_str().into(), self.intern(c))).collect()),
            TyTree::Option(inner) => Shape::Option(self.intern(inner)),
            TyTree::Result(ok) => Shape::Result(self.intern(ok)),
        };
        self.builder.intern(shape)
    }
}

/// Check that two descriptors of one type lay it out alike: every size,
/// alignment, offset, node layout and flag, all the way down.
///
/// For the conformance tests that hold the descriptor builders to each other,
/// since a value made with one is read with another. The error says where they
/// first differ.
///
/// Pairs found alike are merged in a union-find and not looked at again, as
/// in [`datalove_rtdt::tyenc::same_type`], so the walk is near linear in the
/// two graphs. Each pair queued keeps the step to it from the pair that
/// queued it, for the path an error names.
pub fn layouts_agree(a: TyDescRef<'_>, b: TyDescRef<'_>) -> Result<(), String> {
    let mut sets = UnionFind::default();
    let mut steps: Vec<(usize, String)> = vec![(usize::MAX, "root".to_string())];
    let mut work = vec![(a, b, 0usize)];
    while let Some((x, y, at)) = work.pop() {
        let (rx, ry) = (sets.find_ptr(x.as_ptr()), sets.find_ptr(y.as_ptr()));
        if rx == ry {
            continue;
        }
        let parts = agree_node(x, y).map_err(|what| format!("{}: {what}", path(&steps, at)))?;
        sets.union(rx, ry);
        for (step, px, py) in parts {
            steps.push((at, step));
            work.push((px, py, steps.len() - 1));
        }
    }
    Ok(())
}

fn path(steps: &[(usize, String)], mut at: usize) -> String {
    let mut parts = Vec::new();
    while at != usize::MAX {
        parts.push(steps[at].1.as_str());
        at = steps[at].0;
    }
    parts.reverse();
    parts.concat()
}

type AgreeParts<'a> = Vec<(String, TyDescRef<'a>, TyDescRef<'a>)>;

/// Check one pair of nodes, and give the pairs of their parts, each with the
/// step to it.
fn agree_node<'a>(a: TyDescRef<'a>, b: TyDescRef<'a>) -> Result<AgreeParts<'a>, String> {
    let (da, db) = (a.as_ref(), b.as_ref());
    if da.type_tag != db.type_tag {
        return Err(format!("tag {:?} against {:?}", da.type_tag, db.type_tag));
    }
    if (da.size, da.align, da.flags) != (db.size, db.align, db.flags) {
        return Err(format!(
            "size, align and flags {:?} against {:?}",
            (da.size, da.align, da.flags), (db.size, db.align, db.flags),
        ));
    }
    let mismatch = |what: &str| Err(format!("{what} differ"));
    let mut parts = Vec::new();
    match a.type_tag() {
        TyTag::Tuple => {
            let (fa, fb): (Vec<_>, Vec<_>) = (a.iter_tuple_fields().collect(), b.iter_tuple_fields().collect());
            if fa.len() != fb.len() {
                return mismatch("field counts");
            }
            for (i, (x, y)) in fa.iter().zip(&fb).enumerate() {
                if x.offset() != y.offset() {
                    return mismatch(&format!("offsets of field {i}"));
                }
                parts.push((format!(".{i}"), x.tydesc(), y.tydesc()));
            }
        }
        TyTag::Struct => {
            let (fa, fb): (Vec<_>, Vec<_>) = (a.iter_struct_fields().collect(), b.iter_struct_fields().collect());
            if fa.len() != fb.len() {
                return mismatch("field counts");
            }
            for (x, y) in fa.iter().zip(&fb) {
                if x.name() != y.name() || x.offset() != y.offset() {
                    return mismatch(&format!("fields {} and {}", x.name(), y.name()));
                }
                parts.push((format!(".{}", x.name()), x.tydesc(), y.tydesc()));
            }
        }
        TyTag::Enum => {
            let (va, vb): (Vec<_>, Vec<_>) = (a.iter_enum_variants().collect(), b.iter_enum_variants().collect());
            if va.len() != vb.len() {
                return mismatch("variant counts");
            }
            for (x, y) in va.iter().zip(&vb) {
                if x.name() != y.name() || x.offset() != y.offset() {
                    return mismatch(&format!("variants {} and {}", x.name(), y.name()));
                }
                match (x.payload(), y.payload()) {
                    (None, None) => {}
                    (Some(px), Some(py)) => parts.push((format!(".{}", x.name()), px, py)),
                    _ => return mismatch(&format!("payloads of {}", x.name())),
                }
            }
        }
        TyTag::Atom => {
            if a.atom_info().0 != b.atom_info().0 {
                return mismatch("atom names");
            }
        }
        TyTag::Term => {
            if a.term_info().0 != b.term_info().0 {
                return mismatch("term names");
            }
            parts.push((".term".to_string(), a.term_info().1, b.term_info().1));
        }
        TyTag::List => parts.push(("[]".to_string(), a.list_element_ty(), b.list_element_ty())),
        TyTag::Set => {
            if (a.set_leaf_layout(), a.set_internal_layout()) != (b.set_leaf_layout(), b.set_internal_layout()) {
                return mismatch("set node layouts");
            }
            parts.push(("#{}".to_string(), a.set_element_ty(), b.set_element_ty()));
        }
        TyTag::Map => {
            if (a.map_leaf_layout(), a.map_internal_layout()) != (b.map_leaf_layout(), b.map_internal_layout()) {
                return mismatch("map node layouts");
            }
            parts.push((".key".to_string(), a.map_key_ty(), b.map_key_ty()));
            parts.push((".value".to_string(), a.map_value_ty(), b.map_value_ty()));
        }
        TyTag::Tensor => {
            if a.tensor_rank() != b.tensor_rank() {
                return mismatch("tensor ranks");
            }
            parts.push(("[||]".to_string(), a.tensor_element_ty(), b.tensor_element_ty()));
        }
        TyTag::Table => {
            let (ca, cb): (Vec<_>, Vec<_>) = (a.table_column_tydescs().collect(), b.table_column_tydescs().collect());
            if ca.len() != cb.len() {
                return mismatch("column counts");
            }
            for (x, y) in ca.iter().zip(&cb) {
                if x.name() != y.name() {
                    return mismatch("column names");
                }
                parts.push((format!(".{}", x.name()), x.tydesc(), y.tydesc()));
            }
        }
        TyTag::Option => parts.push(("?".to_string(), a.option_inner_ty(), b.option_inner_ty())),
        TyTag::Result => parts.push(("!".to_string(), a.result_ok_ty(), b.result_ok_ty())),
        _ => {}
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huge_counts_fail_without_reserving() {
        let mut arena = TyArena::new();
        for t in [tag::TUPLE, tag::STRUCT, tag::ENUM, tag::TABLE] {
            let bytes = [t, 0xFB, 0xFF, 0xFF, 0xFF, 0xFF];
            let err = arena.type_from_bytes(&bytes).unwrap_err();
            assert_eq!(err.kind, DecodeErrorKind::Truncated, "tag {t:#x}");
        }
    }
}
