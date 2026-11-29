//! Memory layout of IR types.
//!
//! This is the single authority on how an `IrType` is laid out. Both AOT
//! backends and the interpreter's type descriptor table must agree with it,
//! and with `datalove_rtdt::layout`, which computes the same layouts from
//! runtime type descriptors: generated code writes values that the runtime
//! reads back through a `TyDesc`, so a disagreement is a wrong read, not a
//! failed compile.
//!
//! The arithmetic is the runtime's: tuples, structs, enums, options and
//! results are laid out by the pure functions in `datalove_rtdt::layout`,
//! which are proved under Kani (botdocs/kani.md), so what is left here is the
//! walk from an `IrType` to the layouts of its parts.
//! `layout_conformance_tests` checks the walk against the descriptors' over a
//! corpus of types.

use datalove_rtdt as rtdt;

use rtdt::layout as rtl;

use crate::{CursorKind, IrType};

pub use rtl::{align_up, TypeLayout};

/// The layout of a pointer: what a dynamic type is laid out as, and a
/// reference to one.
pub fn dynamic_layout() -> TypeLayout {
    TypeLayout {
        size: std::mem::size_of::<*const u8>() as u32,
        align: std::mem::align_of::<*const u8>() as u32,
    }
}

/// The layout of an IR type.
///
/// A dynamic type -- one that mentions a type parameter -- is laid out as a
/// pointer, whatever its form: its own layout is not known until a call, so a
/// frame holds where the value is, and the function's descriptor table entry
/// for the type says what it is. The value's own layout is the descriptor's
/// to say, and the helpers below that give an offset within a type refuse a
/// dynamic one rather than give an answer for the pointer.
pub fn layout_of(ty: &IrType) -> TypeLayout {
    match walk(ty) {
        Walked { dynamic: true, .. } => dynamic_layout(),
        Walked { layout, .. } => layout.expect("a recursive type's use is inside a collection"),
    }
}

/// What one walk of a type finds: whether it is dynamic, and its layout if
/// it is not and it has one of its own.
struct Walked {
    dynamic: bool,
    /// None for a dynamic type, and for a recursive type's use and what
    /// holds one up to the collection it is inside, whose layout does not
    /// depend on it.
    layout: Option<TypeLayout>,
}

/// Find a type's layout and whether it is dynamic in one walk, so that the
/// work is linear in the type: asking `is_dynamic` at each part would walk
/// what is below it again.
fn walk(ty: &IrType) -> Walked {
    let fixed = |layout: TypeLayout| Walked { dynamic: false, layout: Some(layout) };
    // A container's layout is its header's, whatever it holds; it is dynamic
    // if what it holds is.
    let container = |layout: TypeLayout, parts: &mut dyn Iterator<Item = &IrType>| Walked {
        dynamic: parts.fold(false, |d, p| walk(p).dynamic || d),
        layout: Some(layout),
    };
    // A form laid out from its parts' layouts, by `f`, unless one is dynamic.
    let composite = |parts: &mut dyn Iterator<Item = &IrType>, f: &dyn Fn(Vec<TypeLayout>) -> TypeLayout| {
        let walked: Vec<Walked> = parts.map(walk).collect();
        if walked.iter().any(|w| w.dynamic) {
            return Walked { dynamic: true, layout: None };
        }
        // A part with no layout of its own is a recursive type's use, which
        // leaves this without one too: it is inside a collection, which does
        // not ask.
        let layouts: Option<Vec<TypeLayout>> = walked.into_iter().map(|w| w.layout).collect();
        Walked { dynamic: false, layout: layouts.map(f) }
    };
    match ty {
        IrType::Param(_) => Walked { dynamic: true, layout: None },
        IrType::RecVar(_) => Walked { dynamic: false, layout: None },

        // Zero-sized types.
        IrType::Unit | IrType::Atom(_) => fixed(TypeLayout { size: 0, align: 1 }),

        // Scalars.
        IrType::Bool | IrType::U8 | IrType::I8 => fixed(TypeLayout { size: 1, align: 1 }),
        IrType::U16 | IrType::I16 => fixed(TypeLayout { size: 2, align: 2 }),
        IrType::U32 | IrType::I32 | IrType::F32 => fixed(TypeLayout { size: 4, align: 4 }),
        IrType::U64 | IrType::I64 | IrType::F64 => fixed(TypeLayout { size: 8, align: 8 }),
        IrType::Index | IrType::Offset => fixed(TypeLayout {
            size: rtdt::INDEX_SIZE,
            align: rtdt::INDEX_ALIGN,
        }),

        // Runtime structs with a fixed shape.
        IrType::Int => fixed(struct_layout::<rtdt::Int>()),
        IrType::String => fixed(struct_layout::<rtdt::String>()),
        IrType::Data => fixed(struct_layout::<rtdt::Data>()),
        IrType::Error => fixed(struct_layout::<rtdt::Error>()),
        IrType::List(e) => container(struct_layout::<rtdt::List>(), &mut std::iter::once(&**e)),
        IrType::Set(e) => container(struct_layout::<rtdt::Set>(), &mut std::iter::once(&**e)),
        IrType::Map(k, v) => container(struct_layout::<rtdt::Map>(), &mut [&**k, &**v].into_iter()),
        IrType::Tensor(e, _) => container(struct_layout::<rtdt::Tensor>(), &mut std::iter::once(&**e)),
        IrType::Table(columns) => container(struct_layout::<rtdt::Table>(), &mut columns.iter().map(|(_, c)| &**c)),
        IrType::Cursor(CursorKind::Stride) => fixed(struct_layout::<rtdt::StrideCursor>()),
        IrType::Cursor(CursorKind::Row) => fixed(struct_layout::<rtdt::RowCursor>()),
        IrType::Cursor(CursorKind::Tree) => fixed(struct_layout::<rtdt::TreeCursor>()),

        // A reference is a pointer to the referent, and dynamic if it is.
        IrType::Ref(inner) => Walked { dynamic: walk(inner).dynamic, layout: Some(dynamic_layout()) },

        // Composites.
        IrType::Tuple(fields) => composite(&mut fields.iter(), &|ls| rtl::sequence_layout(ls.into_iter(), |_| ())),
        IrType::Struct(fields) => composite(
            &mut fields.iter().map(|(_, f)| f),
            &|ls| rtl::sequence_layout(ls.into_iter(), |_| ()),
        ),
        // A term is transparent over its payload.
        IrType::Term(_, payload) => walk(payload),
        IrType::Enum(variants) => composite(
            &mut variants.iter().filter_map(|(_, p)| p.as_ref()),
            &|ls| rtl::enum_layout_of(ls.into_iter()).layout,
        ),
        IrType::Option(inner) => composite(&mut std::iter::once(&**inner), &|ls| rtl::option_layout_of(ls[0]).layout),
        IrType::Result(ok) => composite(&mut std::iter::once(&**ok), &|ls| rtl::result_layout_of(ls[0]).layout),

        // A recursive type is laid out as its body. The body refers to the
        // whole only inside collections, whose layouts do not depend on what
        // they hold, so the walk never needs a use's layout.
        IrType::Rec(body) => walk(body),
    }
}

/// Refuse a part whose layout is not known until a call.
///
/// Only the descriptor can say where things are in a dynamic type; an answer
/// worked out from its pointer's layout would be wrong without saying so.
fn assert_static<'a>(mut parts: impl Iterator<Item = &'a IrType>, what: &str) {
    if let Some(part) = parts.find(|p| p.is_dynamic()) {
        panic!("the layout of {what} holding {part}, which is dynamic, was asked of its static type");
    }
}

fn struct_layout<T>() -> TypeLayout {
    TypeLayout {
        size: std::mem::size_of::<T>() as u32,
        align: std::mem::align_of::<T>() as u32,
    }
}

/// Layout of a tuple or struct: fields in order, each at its own alignment.
pub fn aggregate_layout(fields: &[IrType]) -> TypeLayout {
    assert_static(fields.iter(), "a tuple or struct");
    rtl::sequence_layout(fields.iter().map(layout_of), |_| ())
}

/// Byte offset of each field of a tuple or struct.
pub fn aggregate_field_offsets(fields: &[IrType]) -> Vec<u32> {
    assert_static(fields.iter(), "a tuple or struct");
    let mut offsets = Vec::with_capacity(fields.len());
    rtl::sequence_layout(fields.iter().map(layout_of), |offset| offsets.push(offset));
    offsets
}

/// Layout of an enum: a u32 discriminant followed by the largest payload.
pub fn enum_layout(variants: &[(String, Option<IrType>)]) -> TypeLayout {
    assert_static(variants.iter().filter_map(|(_, p)| p.as_ref()), "an enum");
    rtl::enum_layout_of(variants.iter().filter_map(|(_, p)| p.as_ref()).map(layout_of)).layout
}

/// Byte offset of each enum variant's payload.
///
/// A payload sits at the first offset past the discriminant that satisfies
/// that variant's own alignment, so variants of differing alignment have
/// differing offsets. Variants without a payload get 0.
pub fn enum_variant_offsets(variants: &[(String, Option<IrType>)]) -> Vec<u32> {
    assert_static(variants.iter().filter_map(|(_, p)| p.as_ref()), "an enum");
    variants.iter().map(|(_, payload)| payload.as_ref().map_or(0, enum_payload_offset)).collect()
}

/// Byte offset of an enum variant's payload, given its payload type.
pub fn enum_payload_offset(payload_ty: &IrType) -> u32 {
    assert_static(std::iter::once(payload_ty), "an enum payload");
    rtl::enum_payload_offset(layout_of(payload_ty).align)
}

/// Byte offset of the payload of a `?T`.
pub fn option_payload_offset(inner: &IrType) -> u32 {
    assert_static(std::iter::once(inner), "an option");
    rtl::option_layout_of(layout_of(inner)).payload_offset
}

/// Layout of a `?T`: a tag byte followed by the payload.
pub fn option_layout(inner: &IrType) -> TypeLayout {
    assert_static(std::iter::once(inner), "an option");
    rtl::option_layout_of(layout_of(inner)).layout
}

/// Byte offset of the payload of a `!T`.
///
/// Both arms share the offset, so it accounts for the error payload as well
/// as the ok payload.
pub fn result_payload_offset(ok_ty: &IrType) -> u32 {
    assert_static(std::iter::once(ok_ty), "a result");
    rtl::result_layout_of(layout_of(ok_ty)).payload_offset
}

/// Layout of a `!T`: a tag byte followed by the larger of ok and error.
pub fn result_layout(ok_ty: &IrType) -> TypeLayout {
    assert_static(std::iter::once(ok_ty), "a result");
    rtl::result_layout_of(layout_of(ok_ty)).layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmx::prelude::*;

    /// A container's layout does not depend on its element type.
    ///
    /// A container of a type parameter is held behind a pointer like any
    /// dynamic type, but its header is the same few words whatever it holds;
    /// this is what would let one live in the frame itself (the plan's
    /// "inline containers").
    #[test]
    fn a_container_is_the_same_shape_whatever_it_holds() {
        let cases: Vec<(IrType, IrType)> = vec![
            (IrType::List(Box::new(IrType::U32)), IrType::List(Box::new(IrType::String))),
            (IrType::Set(Box::new(IrType::String)), IrType::Set(Box::new(IrType::U8))),
            (
                IrType::Map(Box::new(IrType::U32), Box::new(IrType::String)),
                IrType::Map(Box::new(IrType::String), Box::new(IrType::U64)),
            ),
            (
                IrType::Table(vec![("c".S(), Box::new(IrType::U8))]),
                IrType::Table(vec![("c".S(), Box::new(IrType::String))]),
            ),
        ];
        for (a, b) in cases {
            assert_eq!(
                layout_of(&a), layout_of(&b),
                "{:?} and {:?} should occupy the same slot", a, b,
            );
        }
    }
}
