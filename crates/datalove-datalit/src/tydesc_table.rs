//! Type descriptor table for runtime type information.
//!
//! This module provides `TyDescTable`, which manages the creation and
//! deduplication of runtime type descriptors (TyDescs). TyDescs are used
//! by the runtime to understand the layout and structure of values.

use rmx::prelude::*;
use bct::lookup::LookupMap;
use crate::tycheck::*;
use datalove_rtdt as rtdt;

/// Table of type descriptors with deduplication.
///
/// TyDescs contain raw pointers to each other, so must outlive all value access.
pub struct TyDescTable<'db> {
    db: &'db dyn crate::Db,
    /// Deduplication map: Type → TyDesc pointer.
    cache: bct::lookup::LookupMap<Type<'db>, *const rtdt::TyDesc>,
    /// Runtime-constructed Option cache: inner_tydesc → Option<T> tydesc.
    runtime_option_cache: LookupMap<*const rtdt::TyDesc, *const rtdt::TyDesc>,
    /// Runtime-constructed Result cache: inner_tydesc → Result<T> tydesc.
    runtime_result_cache: LookupMap<*const rtdt::TyDesc, *const rtdt::TyDesc>,
    /// Runtime-constructed List cache: element_tydesc → List<T> tydesc.
    runtime_list_cache: LookupMap<*const rtdt::TyDesc, *const rtdt::TyDesc>,
    /// Runtime-constructed Map cache: (key_tydesc, value_tydesc) → Map<K, V> tydesc.
    runtime_map_cache: LookupMap<(*const rtdt::TyDesc, *const rtdt::TyDesc), *const rtdt::TyDesc>,
    /// Runtime-constructed Set cache: element_tydesc → Set<T> tydesc.
    runtime_set_cache: LookupMap<*const rtdt::TyDesc, *const rtdt::TyDesc>,
    /// Storage for TyDesc allocations.
    tydescs: Vec<Box<rtdt::TyDesc>>,
    /// Storage for the descriptors of recursive types, which are written
    /// after what points to them is made; see `create_rec`.
    rec_tydescs: Vec<Box<std::cell::UnsafeCell<rtdt::TyDesc>>>,
    /// The recursive types whose descriptors are being made, outermost
    /// first.
    recs_in_progress: Vec<Type<'db>>,
    /// Storage for flexible array members.
    tuple_fields: Vec<Vec<rtdt::TyInfoTupleField>>,
    struct_fields: Vec<Vec<rtdt::TyInfoStructField>>,
    enum_variants: Vec<Vec<rtdt::TyInfoEnumVariant>>,
    table_columns: Vec<Vec<rtdt::TyInfoTableColumn>>,
}

impl<'db> TyDescTable<'db> {
    pub fn new(db: &'db dyn crate::Db) -> Self {
        Self {
            db,
            cache: bct::lookup::LookupMap::new(),
            runtime_option_cache: LookupMap::default(),
            runtime_result_cache: LookupMap::default(),
            runtime_list_cache: LookupMap::default(),
            runtime_map_cache: LookupMap::default(),
            runtime_set_cache: LookupMap::default(),
            tydescs: Vec::new(),
            rec_tydescs: Vec::new(),
            recs_in_progress: Vec::new(),
            tuple_fields: Vec::new(),
            struct_fields: Vec::new(),
            enum_variants: Vec::new(),
            table_columns: Vec::new(),
        }
    }

    /// Get or create a TyDesc for the given type.
    /// Keep a descriptor, filling in its flags first: the descriptors it points
    /// to are made before it is.
    fn keep(&mut self, mut tydesc: Box<rtdt::TyDesc>) {
        tydesc.flags = tydesc.computed_flags();
        self.tydescs.push(tydesc);
    }

    pub fn get_or_create(&mut self, ty: &Type<'db>) -> *const rtdt::TyDesc {
        if let Some(&ptr) = self.cache.get(ty) {
            return ptr;
        }
        if let Type::Rec(rec) = ty {
            return self.create_rec(ty, rec);
        }

        let tydesc = self.create_tydesc(ty);
        self.keep(tydesc);
        let ptr = &**self.tydescs.last().X() as *const rtdt::TyDesc;
        self.cache.insert(ty.C(), ptr);
        ptr
    }

    /// The descriptor of a recursive type, which the body's descriptors point
    /// back to.
    ///
    /// A `rec` type and its unfolding have one layout, so the type's
    /// descriptor is a copy of its unfolding's. It is filed before the
    /// unfolding is made, for the uses of the type in it to find, and written
    /// after. In between, what is made may read it: an option of the type
    /// reads its size and whether it is plain, and a map of it its size to lay
    /// out its nodes. So it stands as the unfolding made once already, in a
    /// table of its own where the type is a stand-in. That copy is right
    /// about everything read of it here: the type recurs only inside
    /// collections, whose sizes do not depend on what they hold.
    fn create_rec(&mut self, ty: &Type<'db>, rec: &TypeRec<'db>) -> *const rtdt::TyDesc {
        let unfolded = rec.unfold();

        let mut scratch = TyDescTable::new(self.db);
        let stand_in = scratch.get_or_create(&unit_type());
        scratch.recs_in_progress = self.recs_in_progress.C();
        scratch.recs_in_progress.push(ty.C());
        for in_progress in &scratch.recs_in_progress {
            scratch.cache.insert(in_progress.C(), stand_in);
        }
        let first = scratch.get_or_create(&unfolded);

        // SAFETY: `first` is a live descriptor of `scratch`, and a descriptor
        // owns nothing, so a copy of its bits is a descriptor too.
        let cell = Box::new(std::cell::UnsafeCell::new(unsafe { std::ptr::read(first) }));
        self.rec_tydescs.push(cell);
        // Taken from the box where it is kept: moving a box asserts it is the
        // only way to what it holds, so a pointer taken before the move would
        // be invalidated by it, and the write through it below with it.
        let ptr = self.rec_tydescs.last().expect("just pushed").get();
        self.cache.insert(ty.C(), ptr as *const rtdt::TyDesc);

        self.recs_in_progress.push(ty.C());
        let body = self.get_or_create(&unfolded);
        self.recs_in_progress.pop();
        // SAFETY: both are live descriptors, and nothing holds a reference to
        // the one written, only pointers.
        unsafe { std::ptr::copy_nonoverlapping(body, ptr, 1) };

        // The copy pointed into `scratch`, which can go now that it does not.
        drop(scratch);
        ptr
    }

    /// Get or create a TyDesc for the given type, returning a safe TyDescRef.
    pub fn get_or_create_ref(&mut self, ty: &Type<'db>) -> rtdt::TyDescRef<'_> {
        let ptr = self.get_or_create(ty);
        unsafe { rtdt::TyDescRef::from_ptr(ptr) }
    }

    /// Keep a descriptor made by `rtdt::build` and return where it is.
    fn kept(&mut self, tydesc: rtdt::TyDesc) -> *const rtdt::TyDesc {
        self.keep(Box::new(tydesc));
        &**self.tydescs.last().X() as *const rtdt::TyDesc
    }

    /// Create a tuple type descriptor from raw element type descriptors.
    ///
    /// This is used when building tuples from datafun expressions where we
    /// already have the runtime type descriptors for each element.
    pub fn get_or_create_tuple(&mut self, element_tydescs: &[*const rtdt::TyDesc]) -> *const rtdt::TyDesc {
        self.tuple_fields.push(element_tydescs.iter().map(|&t| rtdt::build::tuple_field(t)).collect());
        // SAFETY: the elements' descriptors are made, and the array is kept.
        let desc = unsafe { rtdt::build::tuple(self.tuple_fields.last_mut().X()) };
        self.kept(desc)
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
        self.struct_fields.push(field_names_and_tydescs.iter()
            .map(|(name, tydesc)| rtdt::build::struct_field(name.as_str(db), *tydesc))
            .collect());
        // SAFETY: the fields' descriptors are made, the array is kept, and the
        // names are the database's.
        let desc = unsafe { rtdt::build::struct_(self.struct_fields.last_mut().X()) };
        self.kept(desc)
    }

    /// Create a new TyDesc for the given type.
    fn create_tydesc(&mut self, ty: &Type<'db>) -> Box<rtdt::TyDesc> {
        use rtdt::build;
        let scalar = |tag| Box::new(build::scalar(tag));
        let db = self.db;
        // SAFETY, for each constructor: the parts are made before what holds
        // them, the arrays are kept by the table, and the names are the
        // database's.
        unsafe {
            match ty {
                Type::Var(name) => unreachable!(
                    "type parameter {name:?} reached tydesc construction; \
                     a generic's descriptors are built at run time",
                ),
                Type::Rec(_) => unreachable!("a recursive type's descriptor is made by create_rec"),
                Type::RecVar(index) => unreachable!(
                    "rec index {index} reached tydesc construction; a type taken out of a rec body is unfolded",
                ),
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
                Type::Data => scalar(rtdt::TyTag::Data),
                Type::Error => scalar(rtdt::TyTag::Error),
                Type::AnonTuple(t) => {
                    let info = t.fields.iter().map(|f| build::tuple_field(self.get_or_create(f))).collect();
                    self.tuple_fields.push(info);
                    Box::new(build::tuple(self.tuple_fields.last_mut().X()))
                }
                Type::AnonStruct(s) => {
                    let info = s.fields.iter()
                        .map(|f| build::struct_field(f.name.as_str(db), self.get_or_create(&f.ty)))
                        .collect();
                    self.struct_fields.push(info);
                    Box::new(build::struct_(self.struct_fields.last_mut().X()))
                }
                Type::List(l) => Box::new(build::list(self.get_or_create(&l.element_type))),
                Type::Set(s) => Box::new(build::set(self.get_or_create(&s.element_type))),
                Type::Map(m) => {
                    let key = self.get_or_create(&m.key_type);
                    let value = self.get_or_create(&m.value_type);
                    Box::new(build::map(key, value))
                }
                Type::Option(o) => Box::new(build::option(self.get_or_create(&o.inner_type))),
                Type::Result(r) => Box::new(build::result(self.get_or_create(&r.inner_type))),
                Type::Tensor(t) => Box::new(build::tensor(self.get_or_create(&t.element_type), t.rank)),
                Type::Table(t) => {
                    let info = t.columns.iter()
                        .map(|c| build::table_column(c.name.as_str(db), self.get_or_create(&c.ty)))
                        .collect();
                    self.table_columns.push(info);
                    Box::new(build::table(self.table_columns.last().X()))
                }
                Type::Atom(a) => Box::new(build::atom(a.name.as_str(db))),
                Type::Term(t) => {
                    let payload = self.get_or_create(&t.payload);
                    Box::new(build::term(t.name.as_str(db), payload))
                }
                // The variants are in name order, as the type holds them, so a
                // variant's discriminant is its place in that order.
                Type::Enum(e) => {
                    let info = e.variants.iter()
                        .map(|v| {
                            let payload = v.payload.as_ref().map_or(std::ptr::null(), |p| self.get_or_create(p));
                            build::enum_variant(v.name.as_str(db), payload)
                        })
                        .collect();
                    self.enum_variants.push(info);
                    Box::new(build::enum_(self.enum_variants.last_mut().X()))
                }
            }
        }
    }

    /// Create TyDesc for Option<T> from an existing inner tydesc pointer.
    ///
    /// This is useful for runtime construction of Option types without going through salsa.
    pub fn create_option_from_inner_tydesc(&mut self, inner_tydesc: *const rtdt::TyDesc) -> *const rtdt::TyDesc {
        if let Some(&cached) = self.runtime_option_cache.get(&inner_tydesc) {
            return cached;
        }
        // SAFETY: the caller's inner descriptor is made.
        let ptr = self.kept(unsafe { rtdt::build::option(inner_tydesc) });
        self.runtime_option_cache.insert(inner_tydesc, ptr);
        ptr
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
        if let Some(&cached) = self.runtime_result_cache.get(&inner_tydesc) {
            return cached;
        }
        // SAFETY: the caller's inner descriptor is made.
        let ptr = self.kept(unsafe { rtdt::build::result(inner_tydesc) });
        self.runtime_result_cache.insert(inner_tydesc, ptr);
        ptr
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
        if let Some(&cached) = self.runtime_list_cache.get(&element_tydesc) {
            return cached;
        }
        let ptr = self.kept(rtdt::build::list(element_tydesc));
        self.runtime_list_cache.insert(element_tydesc, ptr);
        ptr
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
        let cache_key = (key_tydesc, value_tydesc);
        if let Some(&cached) = self.runtime_map_cache.get(&cache_key) {
            return cached;
        }
        // SAFETY: the caller's key and value descriptors are made.
        let ptr = self.kept(unsafe { rtdt::build::map(key_tydesc, value_tydesc) });
        self.runtime_map_cache.insert(cache_key, ptr);
        ptr
    }

    /// Create TyDesc for Set<T> from an existing element tydesc.
    ///
    /// Used when building sets from datafun expressions where we already have
    /// the runtime type descriptor for the element type.
    pub fn create_set_from_element_tydesc(&mut self, element_tydesc: *const rtdt::TyDesc) -> *const rtdt::TyDesc {
        if let Some(&cached) = self.runtime_set_cache.get(&element_tydesc) {
            return cached;
        }
        // SAFETY: the caller's element descriptor is made.
        let ptr = self.kept(unsafe { rtdt::build::set(element_tydesc) });
        self.runtime_set_cache.insert(element_tydesc, ptr);
        ptr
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
