//! Type descriptor table.
//!
//! Converts `IrType` to runtime `TyDesc` pointers. TyDescs provide size, alignment,
//! and type-specific info (field offsets, element types) for runtime operations.

use rmx::prelude::*;
use bct::lookup::LookupMap;

use std::rc::Rc;

use datalove_rtdt as rtdt;
use datalove_rtdt::TyDesc;
use datalove_rtdt::shapes::{Shape, ShapeId, TyBuilder};
use datalove_datafun_ir::{CursorKind, IrType};

/// Table for converting `IrType` to runtime `TyDesc` pointers.
///
/// Descriptors are made by an [`rtdt::shapes::TyBuilder`], which a type is
/// written into part by part, so that making one costs its size whatever its
/// depth.
pub struct IrTyDescTable {
    /// Each whole type asked for, to its descriptor.
    ///
    /// `LookupMap` rather than the default: an `IrType` is a tree, the default
    /// hasher walks all of it with SipHash, and this lookup is reached once per
    /// value in a frame layout and once per argument at a jit call boundary. It
    /// was the largest single entry in both profiles.
    cache: LookupMap<IrType, *const TyDesc>,
    builder: TyBuilder,
    /// The descriptors of references, by the shape of what they refer to, and
    /// of cursors, which the builder knows nothing of.
    refs: LookupMap<ShapeId, ShapeId>,
    cursors: LookupMap<CursorKind, ShapeId>,
    own: Vec<Box<TyDesc>>,
    ref_fields: Vec<Vec<rtdt::TyInfoTupleField>>,
}

impl IrTyDescTable {
    pub fn new() -> Self {
        Self {
            cache: LookupMap::default(),
            builder: TyBuilder::new(),
            refs: LookupMap::default(),
            cursors: LookupMap::default(),
            own: Vec::new(),
            ref_fields: Vec::new(),
        }
    }

    /// Get or create a TyDesc for the given IrType.
    pub fn get_or_create(&mut self, ty: &IrType) -> *const TyDesc {
        if let Some(&ptr) = self.cache.get(ty) {
            return ptr;
        }
        let id = self.intern(ty);
        let ptr = self.builder.desc(id);
        self.cache.insert(ty.C(), ptr);
        ptr
    }

    /// How many descriptors the table has made.
    pub fn num_descs(&self) -> usize {
        self.builder.num_descs() + self.own.len()
    }

    /// Write a type into the builder, part by part.
    fn intern(&mut self, ty: &IrType) -> ShapeId {
        let scalar = Shape::Scalar;
        let name = |n: &String| -> Rc<str> { n.as_str().into() };
        let shape = match ty {
            IrType::Rec(body) => Shape::Rec(self.intern(body)),
            IrType::RecVar(index) => Shape::Var(*index),
            IrType::Unit => Shape::Tuple(Vec::new()),
            IrType::Bool => scalar(rtdt::TyTag::Bool),
            IrType::U8 => scalar(rtdt::TyTag::U8),
            IrType::U16 => scalar(rtdt::TyTag::U16),
            IrType::U32 => scalar(rtdt::TyTag::U32),
            IrType::U64 => scalar(rtdt::TyTag::U64),
            IrType::I8 => scalar(rtdt::TyTag::I8),
            IrType::I16 => scalar(rtdt::TyTag::I16),
            IrType::I32 => scalar(rtdt::TyTag::I32),
            IrType::I64 => scalar(rtdt::TyTag::I64),
            IrType::Index => scalar(rtdt::TyTag::Index),
            IrType::Offset => scalar(rtdt::TyTag::Offset),
            IrType::Int => scalar(rtdt::TyTag::Int),
            IrType::F32 => scalar(rtdt::TyTag::F32),
            IrType::F64 => scalar(rtdt::TyTag::F64),
            IrType::String => scalar(rtdt::TyTag::String),
            IrType::Data => scalar(rtdt::TyTag::Data),
            IrType::Error => scalar(rtdt::TyTag::Error),
            IrType::Param(index) => Shape::Param(*index),
            IrType::Tuple(fields) => Shape::Tuple(fields.iter().map(|f| self.intern(f)).collect()),
            IrType::Struct(fields) => Shape::Struct(fields.iter().map(|(n, f)| (name(n), self.intern(f))).collect()),
            IrType::Enum(variants) => Shape::Enum(
                variants.iter().map(|(n, p)| (name(n), p.as_ref().map(|p| self.intern(p)))).collect(),
            ),
            IrType::Atom(n) => Shape::Atom(name(n)),
            IrType::Term(n, payload) => Shape::Term(name(n), self.intern(payload)),
            IrType::List(elem) => Shape::List(self.intern(elem)),
            IrType::Set(elem) => Shape::Set(self.intern(elem)),
            IrType::Map(key, val) => Shape::Map(self.intern(key), self.intern(val)),
            IrType::Option(inner) => Shape::Option(self.intern(inner)),
            IrType::Result(inner) => Shape::Result(self.intern(inner)),
            IrType::Tensor(elem, rank) => Shape::Tensor(self.intern(elem), *rank),
            IrType::Table(columns) => Shape::Table(columns.iter().map(|(n, c)| (name(n), self.intern(c))).collect()),
            IrType::Ref(inner) => {
                let inner = self.intern(inner);
                return self.ref_shape(inner);
            }
            IrType::Cursor(kind) => return self.cursor_shape(*kind, ty),
        };
        self.builder.intern(shape)
    }

    /// The shape of a reference to a type.
    ///
    /// A reference is pointer-sized, and its descriptor holds the referent's
    /// as a one-field tuple's field, for reading through it. The layout is
    /// the reference's own, not the tuple's; the flags are the tuple's.
    fn ref_shape(&mut self, inner: ShapeId) -> ShapeId {
        if let Some(&id) = self.refs.get(&inner) {
            return id;
        }
        assert!(self.builder.is_closed(inner), "a reference inside a recursive type");
        let inner_tydesc = self.builder.desc(inner);
        self.ref_fields.push(vec![rtdt::TyInfoTupleField { offset: 0, tydesc: inner_tydesc }]);
        let fields_ptr = self.ref_fields.last().X().as_ptr();
        let mut desc = TyDesc {
            type_tag: rtdt::TyTag::Tuple,
            flags: 0,
            size: std::mem::size_of::<*const u8>() as u32,
            align: std::mem::align_of::<*const u8>() as u32,
            type_info: rtdt::TyInfo { tuple: rtdt::TyInfoTuple { num_fields: 1, fields: fields_ptr } },
        };
        desc.flags = desc.computed_flags();
        self.own.push(Box::new(desc));
        let id = self.builder.intern(Shape::Desc(&**self.own.last().X()));
        self.refs.insert(inner, id);
        id
    }

    /// The shape of a cursor.
    ///
    /// A cursor is plain bytes to everything but the cursor instructions,
    /// which know its layout: a tuple of no fields, at the cursor's size,
    /// copies as bytes and drops as nothing.
    fn cursor_shape(&mut self, kind: CursorKind, ty: &IrType) -> ShapeId {
        if let Some(&id) = self.cursors.get(&kind) {
            return id;
        }
        let layout = datalove_datafun_ir::layout::layout_of(ty);
        self.own.push(Box::new(TyDesc { size: layout.size, align: layout.align, ..rtdt::build::unit() }));
        let id = self.builder.intern(Shape::Desc(&**self.own.last().X()));
        self.cursors.insert(kind, id);
        id
    }
}

impl Default for IrTyDescTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_primitive_caching() {
        let mut table = IrTyDescTable::new();

        let td1 = table.get_or_create(&IrType::I64);
        let td2 = table.get_or_create(&IrType::I64);

        assert_eq!(td1, td2, "Same type should return same pointer");
        assert_eq!(table.num_descs(), 1, "Should only allocate once");
    }

    #[test]
    fn test_different_types_not_shared() {
        let mut table = IrTyDescTable::new();

        let td1 = table.get_or_create(&IrType::I64);
        let td2 = table.get_or_create(&IrType::I32);

        assert_ne!(td1, td2, "Different types should return different pointers");
        assert_eq!(table.num_descs(), 2);
    }

    #[test]
    fn test_tuple_caching() {
        let mut table = IrTyDescTable::new();

        let tuple_ty = IrType::Tuple(vec![IrType::I64, IrType::Bool]);
        let td1 = table.get_or_create(&tuple_ty);
        let td2 = table.get_or_create(&tuple_ty);

        assert_eq!(td1, td2, "Same tuple type should return same pointer");
    }

    #[test]
    fn test_result_caching() {
        let mut table = IrTyDescTable::new();

        let result_ty = IrType::Result(Box::new(IrType::U32));
        let td1 = table.get_or_create(&result_ty);
        let td2 = table.get_or_create(&result_ty);

        assert_eq!(td1, td2, "Same Result type should return same pointer");
    }

    #[test]
    fn test_repeated_calls_no_growth() {
        let mut table = IrTyDescTable::new();

        let types = [IrType::I64, IrType::Bool, IrType::U32];

        // First pass: create all types.
        for ty in &types {
            table.get_or_create(ty);
        }
        let count_after_first = table.num_descs();

        // Many repeated calls should not grow the table.
        for _ in 0..1000 {
            for ty in &types {
                table.get_or_create(ty);
            }
        }

        assert_eq!(
            table.num_descs(),
            count_after_first,
            "Repeated calls should not allocate new tydescs"
        );
    }
}
