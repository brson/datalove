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
use datalove_datafun_ir::IrType;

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
    /// The descriptors of references and cursors, which the builder knows
    /// nothing of, by size and alignment; see `opaque_shape`.
    opaque: LookupMap<(u32, u32), ShapeId>,
    own: Vec<Box<TyDesc>>,
    /// Which table this is, of every one made in the process; see [`Self::id`].
    id: u64,
}

impl IrTyDescTable {
    pub fn new() -> Self {
        static TABLES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self {
            cache: LookupMap::default(),
            builder: TyBuilder::new(),
            opaque: LookupMap::default(),
            own: Vec::new(),
            id: TABLES.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }

    /// Which table this is, which stays the same when the table moves, as
    /// its descriptors do not: for code holding their addresses to check it
    /// is given descriptors from one table only.
    pub fn id(&self) -> u64 {
        self.id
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
            IrType::Ref(_) | IrType::Cursor(_) => return self.opaque_shape(ty),
        };
        self.builder.intern(shape)
    }

    /// The shape of a reference or a cursor: opaque bytes.
    ///
    /// Each is plain bytes to everything but the instructions that use it,
    /// which know what it is: a tuple of no fields at its size copies as bytes
    /// and drops as nothing. A reference owns nothing, and an instruction that
    /// reads through one is given the descriptor of what it points at; a
    /// cursor points into a collection. The compiled backends describe them
    /// alike.
    fn opaque_shape(&mut self, ty: &IrType) -> ShapeId {
        let layout = datalove_datafun_ir::layout::layout_of(ty);
        if let Some(&id) = self.opaque.get(&(layout.size, layout.align)) {
            return id;
        }
        self.own.push(Box::new(TyDesc { size: layout.size, align: layout.align, ..rtdt::build::unit() }));
        let id = self.builder.intern(Shape::Desc(&**self.own.last().X()));
        self.opaque.insert((layout.size, layout.align), id);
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
