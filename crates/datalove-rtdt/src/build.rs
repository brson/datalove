//! Making type descriptors: one constructor for each kind of type.
//!
//! Every in-memory descriptor builder makes descriptors from these: the
//! shared [`crate::shapes::TyBuilder`], which datalit's `TyDescTable`, the
//! interpreter's `IrTyDescTable` and the binary decoder's `TyArena` write
//! types into, and the runtime's template instantiation. So each kind is laid
//! out in one place. A builder keeps what it makes wherever it keeps things, and
//! these only fill in a descriptor from its parts.
//!
//! A descriptor holds raw pointers: to the descriptors of its parts, to the
//! text of its names, and to its field, variant and column arrays. Whatever
//! they point at must outlive it, which is the builder's to see to. The
//! constructors that read the descriptors of the parts, for their sizes, are
//! `unsafe` for that; the parts must be built first. Each sets the flags from
//! the parts, so a part a recursive type is still building stands as whatever
//! the builder put in its place.

use crate::*;

/// A descriptor with nothing in it but its tag, size and alignment.
fn plain_desc(type_tag: TyTag, size: u32, align: u32) -> TyDesc {
    TyDesc { type_tag, flags: 0, size, align, type_info: TyInfo { nothing: TyInfoNothing { unused: 0 } } }
}

fn finish(mut desc: TyDesc) -> TyDesc {
    desc.flags = desc.computed_flags();
    desc
}

/// A type with no parts: a number, `int`, `string`, `data` or `error`.
///
/// # Panics
///
/// On any other tag.
pub fn scalar(tag: TyTag) -> TyDesc {
    let (size, align) = match tag {
        TyTag::Bool | TyTag::U8 | TyTag::I8 => (1, 1),
        TyTag::U16 | TyTag::I16 => (2, 2),
        TyTag::U32 | TyTag::I32 | TyTag::F32 => (4, 4),
        TyTag::U64 | TyTag::I64 | TyTag::F64 => (8, 8),
        TyTag::Index | TyTag::Offset => (INDEX_SIZE, INDEX_ALIGN),
        TyTag::Int => (std::mem::size_of::<Int>() as u32, std::mem::align_of::<Int>() as u32),
        TyTag::String => (std::mem::size_of::<String>() as u32, std::mem::align_of::<String>() as u32),
        TyTag::Data => (std::mem::size_of::<Data>() as u32, std::mem::align_of::<Data>() as u32),
        TyTag::Error => (std::mem::size_of::<Error>() as u32, std::mem::align_of::<Error>() as u32),
        other => panic!("{other:?} is not a scalar"),
    };
    finish(plain_desc(tag, size, align))
}

/// A template's type parameter, by its position. See [`TyInfoParam`].
pub fn param(index: u32) -> TyDesc {
    TyDesc { type_info: TyInfo { param: TyInfoParam { index } }, ..plain_desc(TyTag::Param, 0, 1) }
}

/// The tuple of no fields, `()`.
pub fn unit() -> TyDesc {
    finish(TyDesc {
        type_info: TyInfo {
            tuple: TyInfoTuple { num_fields: 0, fields: std::ptr::NonNull::dangling().as_ptr() },
        },
        ..plain_desc(TyTag::Tuple, 0, 1)
    })
}

/// An atom, which has one value and no size. `name` must outlive the
/// descriptor.
pub fn atom(name: &str) -> TyDesc {
    finish(TyDesc {
        type_info: TyInfo { atom: TyInfoAtom { name: name.as_ptr(), name_len: name.len() as u32 } },
        ..plain_desc(TyTag::Atom, 0, 1)
    })
}

/// A term, laid out as its payload. `name` must outlive the descriptor.
///
/// # Safety
///
/// `payload` is a built descriptor.
pub unsafe fn term(name: &str, payload: *const TyDesc) -> TyDesc {
    let (size, align) = unsafe { ((*payload).size, (*payload).align) };
    finish(TyDesc {
        type_info: TyInfo { term: TyInfoTerm { name: name.as_ptr(), name_len: name.len() as u32, payload } },
        ..plain_desc(TyTag::Term, size, align)
    })
}

/// A list of the element type.
pub fn list(element_tydesc: *const TyDesc) -> TyDesc {
    finish(TyDesc {
        type_info: TyInfo { list: TyInfoList { element_tydesc } },
        ..plain_desc(TyTag::List, std::mem::size_of::<List>() as u32, std::mem::align_of::<List>() as u32)
    })
}

/// A set of the element type, its node layouts worked out.
///
/// # Safety
///
/// `element` is a built descriptor.
pub unsafe fn set(element: *const TyDesc) -> TyDesc {
    finish(TyDesc {
        type_info: TyInfo { set: unsafe { TyInfoSet::new(element) } },
        ..plain_desc(TyTag::Set, std::mem::size_of::<Set>() as u32, std::mem::align_of::<Set>() as u32)
    })
}

/// A map of the key and value types, its node layouts worked out.
///
/// # Safety
///
/// `key` and `value` are built descriptors.
pub unsafe fn map(key: *const TyDesc, value: *const TyDesc) -> TyDesc {
    finish(TyDesc {
        type_info: TyInfo { map: unsafe { TyInfoMap::new(key, value) } },
        ..plain_desc(TyTag::Map, std::mem::size_of::<Map>() as u32, std::mem::align_of::<Map>() as u32)
    })
}

/// A tensor of the element type and rank.
pub fn tensor(element_tydesc: *const TyDesc, rank: u32) -> TyDesc {
    finish(TyDesc {
        type_info: TyInfo { tensor: TyInfoTensor { element_tydesc, rank } },
        ..plain_desc(TyTag::Tensor, std::mem::size_of::<Tensor>() as u32, std::mem::align_of::<Tensor>() as u32)
    })
}

/// A table of the columns given. `columns` must stay where it is for as long
/// as the descriptor is used.
pub fn table(columns: &[TyInfoTableColumn]) -> TyDesc {
    finish(TyDesc {
        type_info: TyInfo { table: TyInfoTable { num_columns: columns.len() as u32, columns: columns.as_ptr() } },
        ..plain_desc(TyTag::Table, std::mem::size_of::<Table>() as u32, std::mem::align_of::<Table>() as u32)
    })
}

/// An option of the inner type.
///
/// # Safety
///
/// `inner` is a built descriptor.
pub unsafe fn option(inner_tydesc: *const TyDesc) -> TyDesc {
    let mut desc = TyDesc {
        type_info: TyInfo { option: TyInfoOption { inner_tydesc } },
        ..plain_desc(TyTag::Option, 0, 1)
    };
    let layout = layout::compute_option_layout(TyDescRef::from_ref(&desc));
    desc.size = layout.size;
    desc.align = layout.align;
    finish(desc)
}

/// A result of the ok type.
///
/// # Safety
///
/// `ok` is a built descriptor.
pub unsafe fn result(ok_tydesc: *const TyDesc) -> TyDesc {
    let mut desc = TyDesc {
        type_info: TyInfo { result: TyInfoResult { ok_tydesc } },
        ..plain_desc(TyTag::Result, 0, 1)
    };
    let layout = layout::compute_result_layout(TyDescRef::from_ref(&desc));
    desc.size = layout.size;
    desc.align = layout.align;
    finish(desc)
}

/// A tuple of the fields given, whose offsets this fills in. `fields` must
/// stay where it is for as long as the descriptor is used.
///
/// # Safety
///
/// Each field's descriptor is built.
pub unsafe fn tuple(fields: &mut [TyInfoTupleField]) -> TyDesc {
    // One pointer for the descriptor to read through and this to write the
    // offsets through. Writing them through the slice would end the
    // descriptor's pointer, made from it before.
    let parts = fields.as_mut_ptr();
    let mut desc = TyDesc {
        type_info: TyInfo { tuple: TyInfoTuple { num_fields: fields.len() as u32, fields: parts } },
        ..plain_desc(TyTag::Tuple, 0, 1)
    };
    let layout = layout::compute_tuple_layout(TyDescRef::from_ref(&desc));
    for (i, offset) in layout.field_offsets.iter().enumerate() {
        unsafe { (*parts.add(i)).offset = *offset };
    }
    desc.size = layout.size;
    desc.align = layout.align;
    finish(desc)
}

/// A struct of the fields given, whose offsets this fills in. `fields` must
/// stay where it is for as long as the descriptor is used, and so must the
/// text of their names.
///
/// # Safety
///
/// Each field's descriptor is built.
pub unsafe fn struct_(fields: &mut [TyInfoStructField]) -> TyDesc {
    // One pointer for the descriptor to read through and this to write the
    // offsets through. Writing them through the slice would end the
    // descriptor's pointer, made from it before.
    let parts = fields.as_mut_ptr();
    let mut desc = TyDesc {
        type_info: TyInfo { struct_: TyInfoStruct { fields: parts, num_fields: fields.len() as u32 } },
        ..plain_desc(TyTag::Struct, 0, 1)
    };
    let layout = layout::compute_struct_layout(TyDescRef::from_ref(&desc));
    for (i, offset) in layout.field_offsets.iter().enumerate() {
        unsafe { (*parts.add(i)).offset = *offset };
    }
    desc.size = layout.size;
    desc.align = layout.align;
    finish(desc)
}

/// An enum of the variants given, whose payload offsets this fills in. A
/// variant's discriminant is its place among them, so they are given in name
/// order. `variants` must stay where it is for as long as the descriptor is
/// used, and so must the text of their names.
///
/// # Safety
///
/// Each variant's payload descriptor, where it has one, is built.
pub unsafe fn enum_(variants: &mut [TyInfoEnumVariant]) -> TyDesc {
    // One pointer for the descriptor to read through and this to write the
    // offsets through. Writing them through the slice would end the
    // descriptor's pointer, made from it before.
    let parts = variants.as_mut_ptr();
    let mut desc = TyDesc {
        type_info: TyInfo { enum_: TyInfoEnum { variants: parts, num_variants: variants.len() as u32 } },
        ..plain_desc(TyTag::Enum, 0, 1)
    };
    let layout = layout::compute_enum_layout(TyDescRef::from_ref(&desc));
    for (i, offset) in layout.variant_offsets.iter().enumerate() {
        unsafe { (*parts.add(i)).offset = *offset };
    }
    desc.size = layout.size;
    desc.align = layout.align;
    finish(desc)
}

/// A struct field, its offset to be filled in by [`struct_`].
pub fn struct_field(name: &str, tydesc: *const TyDesc) -> TyInfoStructField {
    TyInfoStructField { name: name.as_ptr(), name_len: name.len() as u32, offset: 0, tydesc }
}

/// An enum variant, with a null payload for none, its offset to be filled in
/// by [`enum_`].
pub fn enum_variant(name: &str, payload: *const TyDesc) -> TyInfoEnumVariant {
    TyInfoEnumVariant { name: name.as_ptr(), name_len: name.len() as u32, offset: 0, payload }
}

/// A table column.
pub fn table_column(name: &str, tydesc: *const TyDesc) -> TyInfoTableColumn {
    TyInfoTableColumn { name: name.as_ptr(), name_len: name.len() as u32, tydesc }
}

/// A tuple field, its offset to be filled in by [`tuple`].
pub fn tuple_field(tydesc: *const TyDesc) -> TyInfoTupleField {
    TyInfoTupleField { offset: 0, tydesc }
}
