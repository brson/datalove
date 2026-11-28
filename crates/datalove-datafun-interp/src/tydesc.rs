//! Type descriptor table.
//!
//! Converts `IrType` to runtime `TyDesc` pointers. TyDescs provide size, alignment,
//! and type-specific info (field offsets, element types) for runtime operations.

use rmx::prelude::*;
use bct::lookup::LookupMap;

use datalove_rtdt as rtdt;
use datalove_rtdt::TyDesc;
use datalove_datafun_ir::IrType;

/// Table for converting `IrType` to runtime `TyDesc` pointers.
pub struct IrTyDescTable {
    /// Cache mapping IrType to existing TyDesc pointer.
    ///
    /// `LookupMap` rather than the default: an `IrType` is a tree, the default
    /// hasher walks all of it with SipHash, and this lookup is reached once per
    /// value in a frame layout and once per argument at a jit call boundary. It
    /// was the largest single entry in both profiles.
    cache: LookupMap<IrType, *const TyDesc>,
    /// Storage for TyDesc allocations.
    tydescs: Vec<Box<TyDesc>>,
    /// Storage for the descriptors of recursive types, which are written
    /// after what points to them is made; see `create_rec`.
    rec_tydescs: Vec<Box<std::cell::UnsafeCell<TyDesc>>>,
    /// Storage for tuple field arrays.
    tuple_fields: Vec<Vec<rtdt::TyInfoTupleField>>,
    /// Storage for struct field arrays.
    struct_fields: Vec<Vec<rtdt::TyInfoStructField>>,
    /// Storage for enum variant arrays.
    enum_variants: Vec<Vec<rtdt::TyInfoEnumVariant>>,
    /// Storage for table column arrays.
    table_columns: Vec<Vec<rtdt::TyInfoTableColumn>>,
    /// Storage for field name strings (to keep them alive).
    field_names: Vec<String>,
}

impl IrTyDescTable {
    pub fn new() -> Self {
        Self {
            cache: LookupMap::default(),
            tydescs: Vec::new(),
            rec_tydescs: Vec::new(),
            tuple_fields: Vec::new(),
            struct_fields: Vec::new(),
            enum_variants: Vec::new(),
            table_columns: Vec::new(),
            field_names: Vec::new(),
        }
    }

    /// Get or create a TyDesc for the given IrType.
    pub fn get_or_create(&mut self, ty: &IrType) -> *const TyDesc {
        if let Some(&ptr) = self.cache.get(ty) {
            return ptr;
        }
        if let IrType::Rec(_) = ty {
            return self.create_rec(ty);
        }
        let mut tydesc = self.create_tydesc(ty);
        // The descriptors it points to were made first, so its own flags can
        // be read off them.
        tydesc.flags = tydesc.computed_flags();
        self.tydescs.push(tydesc);
        let ptr = &**self.tydescs.last().X() as *const TyDesc;
        self.cache.insert(ty.C(), ptr);
        ptr
    }

    /// The descriptor of a recursive type, which the descriptors of its
    /// unfolding point back to.
    ///
    /// A recursive type and its unfolding have one layout, so the type's
    /// descriptor is a copy of its unfolding's. It is filed before the
    /// unfolding is made, for the uses of the type in it to find, and written
    /// after. In between, what is made may read it: a map of the type reads its
    /// size to lay out its nodes, and an option of it whether it is plain. So it
    /// stands as a descriptor of the type's size that is not plain, which is
    /// true of the type, since it holds a collection.
    fn create_rec(&mut self, ty: &IrType) -> *const TyDesc {
        let layout = datalove_datafun_ir::layout::layout_of(ty);
        let stand_in = TyDesc {
            type_tag: rtdt::TyTag::List,
            flags: 0,
            size: layout.size,
            align: layout.align,
            type_info: rtdt::TyInfo { list: rtdt::TyInfoList { element_tydesc: std::ptr::null() } },
        };
        self.rec_tydescs.push(Box::new(std::cell::UnsafeCell::new(stand_in)));
        // Taken from the box where it is kept: moving a box asserts it is the
        // only way to what it holds, so a pointer taken before the move would
        // be invalidated by it.
        let ptr = self.rec_tydescs.last().expect("just pushed").get();
        self.cache.insert(ty.C(), ptr as *const TyDesc);
        let body = self.get_or_create(&ty.exposed());
        // SAFETY: both are live descriptors, and nothing holds a reference to
        // the one written, only pointers. A descriptor owns nothing, so a copy
        // of its bits is a descriptor too.
        unsafe { std::ptr::copy_nonoverlapping(body, ptr, 1) };
        ptr
    }

    fn create_tydesc(&mut self, ty: &IrType) -> Box<TyDesc> {
        use rtdt::build;
        let scalar = |tag| Box::new(build::scalar(tag));
        // SAFETY, for each constructor: the parts are made before what holds
        // them, and the arrays and names are kept by the table.
        unsafe {
            match ty {
                IrType::Rec(_) => unreachable!("a recursive type's descriptor is made by create_rec"),
                IrType::RecVar(index) => unreachable!(
                    "rec index {index} reached a descriptor; a type taken out of a rec body is unfolded",
                ),
                IrType::Unit => Box::new(build::unit()),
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
                IrType::Param(index) => Box::new(build::param(*index)),
                IrType::Tuple(fields) => {
                    let info = fields.iter().map(|f| build::tuple_field(self.get_or_create(f))).collect();
                    self.tuple_fields.push(info);
                    Box::new(build::tuple(self.tuple_fields.last_mut().X()))
                }
                IrType::Struct(fields) => {
                    let info = fields.iter()
                        .map(|(name, f)| {
                            let td = self.get_or_create(f);
                            build::struct_field(self.name(name), td)
                        })
                        .collect();
                    self.struct_fields.push(info);
                    Box::new(build::struct_(self.struct_fields.last_mut().X()))
                }
                IrType::Enum(variants) => {
                    let info = variants.iter()
                        .map(|(name, payload)| {
                            let td = payload.as_ref().map_or(std::ptr::null(), |p| self.get_or_create(p));
                            build::enum_variant(self.name(name), td)
                        })
                        .collect();
                    self.enum_variants.push(info);
                    Box::new(build::enum_(self.enum_variants.last_mut().X()))
                }
                IrType::Atom(name) => Box::new(build::atom(self.name(name))),
                IrType::Term(name, payload) => {
                    let payload = self.get_or_create(payload);
                    Box::new(build::term(self.name(name), payload))
                }
                IrType::List(elem) => Box::new(build::list(self.get_or_create(elem))),
                IrType::Set(elem) => Box::new(build::set(self.get_or_create(elem))),
                IrType::Map(key, val) => {
                    let key = self.get_or_create(key);
                    let val = self.get_or_create(val);
                    Box::new(build::map(key, val))
                }
                IrType::Option(inner) => Box::new(build::option(self.get_or_create(inner))),
                IrType::Result(inner) => Box::new(build::result(self.get_or_create(inner))),
                IrType::Tensor(elem, rank) => Box::new(build::tensor(self.get_or_create(elem), *rank)),
                IrType::Table(columns) => {
                    let info = columns.iter()
                        .map(|(name, c)| {
                            let td = self.get_or_create(c);
                            build::table_column(self.name(name), td)
                        })
                        .collect();
                    self.table_columns.push(info);
                    Box::new(build::table(self.table_columns.last().X()))
                }
                IrType::Ref(inner) => self.create_ref_tydesc(inner),
                IrType::Cursor(_) => {
                    // A cursor is plain bytes to everything but the cursor
                    // instructions, which know its layout: a tuple of no fields,
                    // at the cursor's size, copies as bytes and drops as nothing.
                    let layout = datalove_datafun_ir::layout::layout_of(ty);
                    Box::new(TyDesc { size: layout.size, align: layout.align, ..build::unit() })
                }
            }
        }
    }

    /// A name kept for the life of the table, for a descriptor to point at.
    fn name(&mut self, name: &str) -> &str {
        self.field_names.push(name.S());
        self.field_names.last().X()
    }

    fn create_ref_tydesc(&mut self, inner: &IrType) -> Box<TyDesc> {
        // Create inner tydesc (stored in type_info for reading through the ref).
        let inner_tydesc = self.get_or_create(inner);

        // Ref is pointer-sized. We use a 1-element tuple containing the inner type
        // as a hack to store the inner tydesc. The layout uses special handling
        // to allocate only a pointer for Ref types.
        let field_info = vec![rtdt::TyInfoTupleField {
            offset: 0,
            tydesc: inner_tydesc,
        }];
        self.tuple_fields.push(field_info);
        let fields_ptr = self.tuple_fields.last().X().as_ptr();

        Box::new(TyDesc {
            type_tag: rtdt::TyTag::Tuple, flags: 0,  // Use Tuple tag to store inner tydesc
            size: std::mem::size_of::<*const u8>() as u32,
            align: std::mem::align_of::<*const u8>() as u32,
            type_info: rtdt::TyInfo {
                tuple: rtdt::TyInfoTuple {
                    num_fields: 1,
                    fields: fields_ptr,
                },
            },
        })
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
        assert_eq!(table.tydescs.len(), 1, "Should only allocate once");
    }

    #[test]
    fn test_different_types_not_shared() {
        let mut table = IrTyDescTable::new();

        let td1 = table.get_or_create(&IrType::I64);
        let td2 = table.get_or_create(&IrType::I32);

        assert_ne!(td1, td2, "Different types should return different pointers");
        assert_eq!(table.tydescs.len(), 2);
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
        let count_after_first = table.tydescs.len();

        // Many repeated calls should not grow the table.
        for _ in 0..1000 {
            for ty in &types {
                table.get_or_create(ty);
            }
        }

        assert_eq!(
            table.tydescs.len(),
            count_after_first,
            "Repeated calls should not allocate new tydescs"
        );
    }
}
