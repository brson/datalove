//! Type descriptor table for runtime type information.
//!
//! This module provides `TyDescTable`, which manages the creation and
//! deduplication of runtime type descriptors (TyDescs). TyDescs are used
//! by the runtime to understand the layout and structure of values.

use rmx::prelude::*;
use std::rc::Rc;

use bct::lookup::LookupMap;
use crate::tycheck::*;
use datalove_rtdt as rtdt;
use rtdt::shapes::{Shape, ShapeId};

/// Table of type descriptors with deduplication.
///
/// TyDescs contain raw pointers to each other, so must outlive all value access.
/// They are made by an [`rtdt::shapes::TyBuilder`], which a type is written
/// into part by part, so that making one costs its size whatever its depth.
pub struct TyDescTable<'db> {
    db: &'db dyn crate::Db,
    /// Each whole type asked for, to its descriptor: one lookup for a type
    /// asked for again.
    cache: LookupMap<Type<'db>, *const rtdt::TyDesc>,
    builder: rtdt::shapes::TyBuilder,
}

impl<'db> TyDescTable<'db> {
    pub fn new(db: &'db dyn crate::Db) -> Self {
        Self { db, cache: LookupMap::new(), builder: rtdt::shapes::TyBuilder::new() }
    }

    /// Get or create a TyDesc for the given type, which must be closed.
    pub fn get_or_create(&mut self, ty: &Type<'db>) -> *const rtdt::TyDesc {
        if let Some(&ptr) = self.cache.get(ty) {
            return ptr;
        }
        let id = self.intern(ty);
        let ptr = self.builder.desc(id);
        self.cache.insert(ty.C(), ptr);
        ptr
    }

    /// Get or create a TyDesc for the given type, returning a safe TyDescRef.
    pub fn get_or_create_ref(&mut self, ty: &Type<'db>) -> rtdt::TyDescRef<'_> {
        let ptr = self.get_or_create(ty);
        unsafe { rtdt::TyDescRef::from_ptr(ptr) }
    }

    /// Write a type into the builder, part by part.
    fn intern(&mut self, ty: &Type<'db>) -> ShapeId {
        let db = self.db;
        let name = |n: &bct::text::InternedText<'db>| -> Rc<str> { n.as_str(db).into() };
        let scalar = Shape::Scalar;
        let shape = match ty {
            Type::Var(name) => unreachable!(
                "type parameter {name:?} reached tydesc construction; \
                 a generic's descriptors are built at run time",
            ),
            Type::Rec(rec) => Shape::Rec(self.intern(&rec.body)),
            Type::RecVar(index) => Shape::Var(*index),
            Type::Bool => scalar(rtdt::TyTag::Bool),
            Type::U8 => scalar(rtdt::TyTag::U8),
            Type::I8 => scalar(rtdt::TyTag::I8),
            Type::U16 => scalar(rtdt::TyTag::U16),
            Type::I16 => scalar(rtdt::TyTag::I16),
            Type::U32 => scalar(rtdt::TyTag::U32),
            Type::I32 => scalar(rtdt::TyTag::I32),
            Type::U64 => scalar(rtdt::TyTag::U64),
            Type::I64 => scalar(rtdt::TyTag::I64),
            Type::Index => scalar(rtdt::TyTag::Index),
            Type::Offset => scalar(rtdt::TyTag::Offset),
            Type::F32 => scalar(rtdt::TyTag::F32),
            Type::F64 => scalar(rtdt::TyTag::F64),
            Type::Int => scalar(rtdt::TyTag::Int),
            Type::String => scalar(rtdt::TyTag::String),
            Type::Temporal(kind) => {
                let fields = kind.fields().iter().map(|f| self.builder.intern(scalar(f.tag()))).collect();
                let payload = self.builder.intern(Shape::Tuple(fields));
                Shape::Term(kind.term_name().into(), payload)
            }
            Type::Data => scalar(rtdt::TyTag::Data),
            Type::Error => scalar(rtdt::TyTag::Error),
            Type::AnonTuple(t) => Shape::Tuple(t.fields.iter().map(|f| self.intern(f)).collect()),
            Type::AnonStruct(s) => Shape::Struct(s.fields.iter().map(|f| (name(&f.name), self.intern(&f.ty))).collect()),
            Type::List(l) => Shape::List(self.intern(&l.element_type)),
            Type::Set(s) => Shape::Set(self.intern(&s.element_type)),
            Type::Map(m) => Shape::Map(self.intern(&m.key_type), self.intern(&m.value_type)),
            Type::Option(o) => Shape::Option(self.intern(&o.inner_type)),
            Type::Result(r) => Shape::Result(self.intern(&r.inner_type)),
            Type::Tensor(t) => Shape::Tensor(self.intern(&t.element_type), t.rank),
            Type::Table(t) => Shape::Table(t.columns.iter().map(|c| (name(&c.name), self.intern(&c.ty))).collect()),
            Type::Atom(a) => Shape::Atom(name(&a.name)),
            Type::Term(t) => Shape::Term(name(&t.name), self.intern(&t.payload)),
            // The variants are in name order, as the type holds them, so a
            // variant's discriminant is its place in that order.
            Type::Enum(e) => Shape::Enum(
                e.variants.iter().map(|v| (name(&v.name), v.payload.as_ref().map(|p| self.intern(p)))).collect(),
            ),
        };
        self.builder.intern(shape)
    }

    /// The descriptor of a shape whose parts are descriptors made already.
    fn from_descs(&mut self, shape: impl FnOnce(&mut Self) -> Shape) -> *const rtdt::TyDesc {
        let shape = shape(self);
        let id = self.builder.intern(shape);
        self.builder.desc(id)
    }

    fn desc_part(&mut self, td: *const rtdt::TyDesc) -> ShapeId {
        self.builder.intern(Shape::Desc(td))
    }

    /// Create a tuple type descriptor from raw element type descriptors.
    ///
    /// This is used when building tuples from datafun expressions where we
    /// already have the runtime type descriptors for each element.
    pub fn get_or_create_tuple(&mut self, element_tydescs: &[*const rtdt::TyDesc]) -> *const rtdt::TyDesc {
        self.from_descs(|t| Shape::Tuple(element_tydescs.iter().map(|&e| t.desc_part(e)).collect()))
    }

    /// Create a struct type descriptor from field names and type descriptors.
    ///
    /// Fields must be provided in sorted order by name for canonical representation.
    /// This is used when building structs from datafun expressions where we
    /// already have the runtime type descriptors for each field.
    pub fn get_or_create_struct(
        &mut self,
        field_names_and_tydescs: &[(bct::text::InternedText<'db>, *const rtdt::TyDesc)],
    ) -> *const rtdt::TyDesc {
        let db = self.db;
        self.from_descs(|t| Shape::Struct(
            field_names_and_tydescs.iter().map(|(name, td)| (name.as_str(db).into(), t.desc_part(*td))).collect(),
        ))
    }

    /// Create TyDesc for Option<T> from an existing inner tydesc pointer.
    ///
    /// This is useful for runtime construction of Option types without going through salsa.
    pub fn create_option_from_inner_tydesc(&mut self, inner_tydesc: *const rtdt::TyDesc) -> *const rtdt::TyDesc {
        self.from_descs(|t| Shape::Option(t.desc_part(inner_tydesc)))
    }

    /// Create TyDesc for Option<T> from an existing inner tydesc, returning a safe TyDescRef.
    pub fn create_option_from_inner_tydesc_ref(&mut self, inner_tydesc_ref: rtdt::TyDescRef<'_>) -> rtdt::TyDescRef<'_> {
        let inner_ptr = inner_tydesc_ref.as_ptr();
        let result_ptr = self.create_option_from_inner_tydesc(inner_ptr);
        unsafe { rtdt::TyDescRef::from_ptr(result_ptr) }
    }

    /// Create TyDesc for Result<T> from an existing inner tydesc pointer.
    ///
    /// This is useful for runtime construction of Result types without going through salsa.
    pub fn create_result_from_inner_tydesc(&mut self, inner_tydesc: *const rtdt::TyDesc) -> *const rtdt::TyDesc {
        self.from_descs(|t| Shape::Result(t.desc_part(inner_tydesc)))
    }

    /// Create TyDesc for Result<T> from an existing inner tydesc, returning a safe TyDescRef.
    pub fn create_result_from_inner_tydesc_ref(&mut self, inner_tydesc_ref: rtdt::TyDescRef<'_>) -> rtdt::TyDescRef<'_> {
        let inner_ptr = inner_tydesc_ref.as_ptr();
        let result_ptr = self.create_result_from_inner_tydesc(inner_ptr);
        unsafe { rtdt::TyDescRef::from_ptr(result_ptr) }
    }

    /// Create TyDesc for List<T> from an existing element tydesc.
    ///
    /// Used when building lists from datafun expressions where we already have
    /// the runtime type descriptor for the element type.
    pub fn create_list_from_element_tydesc(&mut self, element_tydesc: *const rtdt::TyDesc) -> *const rtdt::TyDesc {
        self.from_descs(|t| Shape::List(t.desc_part(element_tydesc)))
    }

    /// Create TyDesc for Map<K, V> from existing key and value tydescs.
    ///
    /// Used when building maps from datafun expressions where we already have
    /// the runtime type descriptors for the key and value types.
    pub fn create_map_from_key_value_tydescs(
        &mut self,
        key_tydesc: *const rtdt::TyDesc,
        value_tydesc: *const rtdt::TyDesc,
    ) -> *const rtdt::TyDesc {
        self.from_descs(|t| Shape::Map(t.desc_part(key_tydesc), t.desc_part(value_tydesc)))
    }

    /// Create TyDesc for Set<T> from an existing element tydesc.
    ///
    /// Used when building sets from datafun expressions where we already have
    /// the runtime type descriptor for the element type.
    pub fn create_set_from_element_tydesc(&mut self, element_tydesc: *const rtdt::TyDesc) -> *const rtdt::TyDesc {
        self.from_descs(|t| Shape::Set(t.desc_part(element_tydesc)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;

    fn compile<'db>(db: &'db Database, source_text: &str) -> AnyResult<crate::tycheck::TypecheckResult<'db>> {
        let source = bct::input::Source::new(db, source_text.S());
        let parsed = crate::parser::parse_for_test(db, source);
        let resolved = crate::resolve::resolve_names(db, source, parsed.C());
        let typechecked = crate::tycheck::type_check(db, parsed, resolved);
        Ok(typechecked)
    }

    #[test]
    fn test_create_bool_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let mut table = TyDescTable::new(&db);

        let ty_bool = Type::Bool;
        let tydesc = table.get_or_create(&ty_bool);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::Bool);
            assert_eq!(td.size(), 1);
            assert_eq!(td.align(), 1);
        }
        Ok(())
    }

    #[test]
    fn test_create_u32_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let mut table = TyDescTable::new(&db);

        let ty_u32 = Type::U32;
        let tydesc = table.get_or_create(&ty_u32);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::U32);
            assert_eq!(td.size(), 4);
            assert_eq!(td.align(), 4);
        }
        Ok(())
    }

    #[test]
    fn test_create_f32_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let mut table = TyDescTable::new(&db);

        let ty_f32 = Type::F32;
        let tydesc = table.get_or_create(&ty_f32);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::F32);
            assert_eq!(td.size(), 4);
            assert_eq!(td.align(), 4);
        }
        Ok(())
    }

    #[test]
    fn test_create_int_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let mut table = TyDescTable::new(&db);

        let ty_int = Type::Int;
        let tydesc = table.get_or_create(&ty_int);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::Int);
            assert_eq!(td.size(), std::mem::size_of::<rtdt::Int>() as u32);
            assert_eq!(td.align(), std::mem::align_of::<rtdt::Int>() as u32);
        }
        Ok(())
    }

    #[test]
    fn test_create_string_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let mut table = TyDescTable::new(&db);

        let ty_string = Type::String;
        let tydesc = table.get_or_create(&ty_string);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::String);
            assert_eq!(td.size(), std::mem::size_of::<rtdt::String>() as u32);
            assert_eq!(td.align(), std::mem::align_of::<rtdt::String>() as u32);
        }
        Ok(())
    }

    #[test]
    fn test_create_data_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let mut table = TyDescTable::new(&db);

        let ty_data = Type::Data;
        let tydesc = table.get_or_create(&ty_data);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::Data);
            assert_eq!(td.size(), std::mem::size_of::<rtdt::Data>() as u32);
            assert_eq!(td.align(), std::mem::align_of::<rtdt::Data>() as u32);
        }
        Ok(())
    }

    #[test]
    fn test_create_error_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let mut table = TyDescTable::new(&db);

        let ty_error = Type::Error;
        let tydesc = table.get_or_create(&ty_error);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::Error);
            assert_eq!(td.size(), std::mem::size_of::<rtdt::Error>() as u32);
            assert_eq!(td.align(), std::mem::align_of::<rtdt::Error>() as u32);
        }
        Ok(())
    }

    #[test]
    fn test_create_tuple_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let typechecked = compile(&db, ": (bool, u32) / (true, 42)")?;
        let root_type = typechecked.root_type(&db).C().X();

        let mut table = TyDescTable::new(&db);
        let tydesc = table.get_or_create(&root_type);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::Tuple);
            let tuple_info = td.tuple_info();
            assert_eq!(tuple_info.num_fields(), 2);

            let fields = tuple_info.fields();
            let field0_td = rtdt::TyDescRef::from_ptr(fields[0].tydesc);
            let field1_td = rtdt::TyDescRef::from_ptr(fields[1].tydesc);
            assert_eq!(field0_td.type_tag(), rtdt::TyTag::Bool);
            assert_eq!(field1_td.type_tag(), rtdt::TyTag::U32);

            // Check layout computed offsets.
            assert_eq!(fields[0].offset, 0);
            assert_eq!(fields[1].offset, 4); // Aligned to U32
        }
        Ok(())
    }

    #[test]
    fn test_create_struct_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let typechecked = compile(&db, ": {x: u32, y: u32} / {x = 1, y = 2}")?;
        let root_type = typechecked.root_type(&db).C().X();

        let mut table = TyDescTable::new(&db);
        let tydesc = table.get_or_create(&root_type);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::Struct);
            let struct_info = td.struct_info();
            assert_eq!(struct_info.num_fields(), 2);

            let fields = struct_info.fields();
            let field0_td = rtdt::TyDescRef::from_ptr(fields[0].tydesc);
            let field1_td = rtdt::TyDescRef::from_ptr(fields[1].tydesc);
            assert_eq!(field0_td.type_tag(), rtdt::TyTag::U32);
            assert_eq!(field1_td.type_tag(), rtdt::TyTag::U32);

            // Check field names.
            let name0 = std::slice::from_raw_parts(fields[0].name, fields[0].name_len as usize);
            let name1 = std::slice::from_raw_parts(fields[1].name, fields[1].name_len as usize);
            assert_eq!(name0, b"x");
            assert_eq!(name1, b"y");
        }
        Ok(())
    }


    #[test]
    fn test_create_list_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let typechecked = compile(&db, ": [u32] / [1, 2, 3]")?;
        let root_type = typechecked.root_type(&db).C().X();

        let mut table = TyDescTable::new(&db);
        let tydesc = table.get_or_create(&root_type);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::List);
            assert_eq!(td.size(), std::mem::size_of::<rtdt::List>() as u32);
            assert_eq!(td.align(), std::mem::align_of::<rtdt::List>() as u32);

            let element_tydesc = td.list_element_ty();
            let element_td = rtdt::TyDescRef::from_ptr(element_tydesc.as_ptr());
            assert_eq!(element_td.type_tag(), rtdt::TyTag::U32);
        }
        Ok(())
    }

    #[test]
    fn test_create_map_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let typechecked = compile(&db, ": %{u32 -> string} / %{ 1 -> \"one\", 2 -> \"two\" }")?;
        let root_type = typechecked.root_type(&db).C().X();

        let mut table = TyDescTable::new(&db);
        let tydesc = table.get_or_create(&root_type);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::Map);
            assert_eq!(td.size(), std::mem::size_of::<rtdt::Map>() as u32);
            assert_eq!(td.align(), std::mem::align_of::<rtdt::Map>() as u32);

            let key_tydesc = td.map_key_ty();
            let value_tydesc = td.map_value_ty();
            let key_td = rtdt::TyDescRef::from_ptr(key_tydesc.as_ptr());
            let value_td = rtdt::TyDescRef::from_ptr(value_tydesc.as_ptr());
            assert_eq!(key_td.type_tag(), rtdt::TyTag::U32);
            assert_eq!(value_td.type_tag(), rtdt::TyTag::String);
        }
        Ok(())
    }

    #[test]
    fn test_create_set_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let typechecked = compile(&db, ": #{u32} / #{ 1, 2, 3 }")?;
        let root_type = typechecked.root_type(&db).C().X();

        let mut table = TyDescTable::new(&db);
        let tydesc = table.get_or_create(&root_type);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::Set);
            assert_eq!(td.size(), std::mem::size_of::<rtdt::Set>() as u32);
            assert_eq!(td.align(), std::mem::align_of::<rtdt::Set>() as u32);

            let element_tydesc = td.set_element_ty();
            let element_td = rtdt::TyDescRef::from_ptr(element_tydesc.as_ptr());
            assert_eq!(element_td.type_tag(), rtdt::TyTag::U32);
        }
        Ok(())
    }

    #[test]
    fn test_create_option_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let typechecked = compile(&db, ": ?u32 / some 42")?;
        let root_type = typechecked.root_type(&db).C().X();

        let mut table = TyDescTable::new(&db);
        let tydesc = table.get_or_create(&root_type);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::Option);
            assert!(td.size() > 0);
            assert!(td.align() > 0);

            let inner_tydesc = td.option_inner_ty();
            let inner_td = rtdt::TyDescRef::from_ptr(inner_tydesc.as_ptr());
            assert_eq!(inner_td.type_tag(), rtdt::TyTag::U32);
        }
        Ok(())
    }

    #[test]
    fn test_create_result_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let typechecked = compile(&db, ": !u32 / ok 42")?;
        let root_type = typechecked.root_type(&db).C().X();

        let mut table = TyDescTable::new(&db);
        let tydesc = table.get_or_create(&root_type);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::Result);
            assert!(td.size() > 0);
            assert!(td.align() > 0);

            let ok_tydesc = td.result_ok_ty();
            let ok_td = rtdt::TyDescRef::from_ptr(ok_tydesc.as_ptr());
            assert_eq!(ok_td.type_tag(), rtdt::TyTag::U32);
        }
        Ok(())
    }

    #[test]
    fn test_tydesc_deduplication() -> AnyResult<()> {
        let db = Database::default();
        let mut table = TyDescTable::new(&db);

        let ty_bool = Type::Bool;
        let ptr1 = table.get_or_create(&ty_bool);
        let ptr2 = table.get_or_create(&ty_bool);

        // Same type should return same pointer.
        assert_eq!(ptr1, ptr2);

        // Check different types get different pointers.
        let ty_u32 = Type::U32;
        let ptr3 = table.get_or_create(&ty_u32);
        assert_ne!(ptr1, ptr3);

        Ok(())
    }

    #[test]
    fn test_nested_tuple_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let typechecked = compile(&db, "((1, 2), (3, 4))")?;
        let root_type = typechecked.root_type(&db).C().X();

        let mut table = TyDescTable::new(&db);
        let tydesc = table.get_or_create(&root_type);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::Tuple);
            let tuple_info = td.tuple_info();
            assert_eq!(tuple_info.num_fields(), 2);

            let fields = tuple_info.fields();

            // Both fields should be tuples.
            let field0_td = rtdt::TyDescRef::from_ptr(fields[0].tydesc);
            let field1_td = rtdt::TyDescRef::from_ptr(fields[1].tydesc);
            assert_eq!(field0_td.type_tag(), rtdt::TyTag::Tuple);
            assert_eq!(field1_td.type_tag(), rtdt::TyTag::Tuple);

            // Check nested tuple structure.
            let nested_info = field0_td.tuple_info();
            assert_eq!(nested_info.num_fields(), 2);
        }
        Ok(())
    }

    #[test]
    fn test_option_of_list_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let typechecked = compile(&db, ": ?[u32] / some [1, 2]")?;
        let root_type = typechecked.root_type(&db).C().X();

        let mut table = TyDescTable::new(&db);
        let tydesc = table.get_or_create(&root_type);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::Option);
            let inner_tydesc = td.option_inner_ty();
            let inner_td = rtdt::TyDescRef::from_ptr(inner_tydesc.as_ptr());
            assert_eq!(inner_td.type_tag(), rtdt::TyTag::List);

            let element_tydesc = inner_td.list_element_ty();
            let element_td = rtdt::TyDescRef::from_ptr(element_tydesc.as_ptr());
            assert_eq!(element_td.type_tag(), rtdt::TyTag::U32);
        }
        Ok(())
    }

    #[test]
    fn test_list_of_option_tydesc() -> AnyResult<()> {
        let db = Database::default();
        let typechecked = compile(&db, ": [?u32] / [some 42, none]")?;
        let root_type = typechecked.root_type(&db).C().X();

        let mut table = TyDescTable::new(&db);
        let tydesc = table.get_or_create(&root_type);

        unsafe {
            let td = rtdt::TyDescRef::from_ptr(tydesc);
            assert_eq!(td.type_tag(), rtdt::TyTag::List);
            let element_tydesc = td.list_element_ty();
            let element_td = rtdt::TyDescRef::from_ptr(element_tydesc.as_ptr());
            assert_eq!(element_td.type_tag(), rtdt::TyTag::Option);

            let inner_tydesc = element_td.option_inner_ty();
            let inner_td = rtdt::TyDescRef::from_ptr(inner_tydesc.as_ptr());
            assert_eq!(inner_td.type_tag(), rtdt::TyTag::U32);
        }
        Ok(())
    }
}
