//! Set operations for the Datalove runtime.
//!
//! A set is a map from its elements to `()`, and every operation here is the
//! map's (`btreemap.rs`), on the set's header read as a map's and with the
//! type `MapTy::of_set` makes of its descriptor. A set's nodes are laid out as
//! a map's with no values array, and its header as a map's; `datalove-rtdt`
//! asserts the headers agree.

use crate::c::impls::btree_entries::Entries;
use crate::c::impls::btreemap::{self, MapPart, MapTy};
use crate::c::impls::rt_local::{RtLocal, RtResult};
use crate::rust::AlignedBuffer;
use datalove_rtdt as rtdt;
use datalove_rtdt::{Map, TyDesc};

/// Where a set's values, which have no bytes, are read from and written to:
/// a pointer that is not null, which nothing reads through.
fn no_value() -> *mut u8 {
    std::ptr::NonNull::dangling().as_ptr()
}

/// Creates an empty BTreeSet.
pub unsafe fn btreeset_create_impl(
    _rt: &mut RtLocal,
    value_out: *mut u8,
    _tydesc: &TyDesc,
) {
    unsafe {
        assert!(!value_out.is_null(), "value_out is null");
        let set = value_out as *mut Map;
        (*set).root = std::ptr::null();
        (*set).len = rtdt::Index::ZERO;
    }
}

/// Destroys a set, freeing all allocations.
pub unsafe fn set_destroy_impl(
    rt: &mut RtLocal,
    value_in: *mut u8,
    tydesc: &TyDesc,
) {
    unsafe {
        assert!(!value_in.is_null(), "value_in is null");
        btreemap::destroy(rt, value_in as *mut Map, MapTy::of_set(rtdt::TyDescRef::from_ref(tydesc)));
    }
}

/// The number of elements in a set.
pub unsafe fn btreeset_len_impl(
    set_value_ref: *const u8,
    len_out: *mut u8,
) {
    unsafe {
        let set = &*(set_value_ref as *const rtdt::Set);
        std::ptr::write(len_out as *mut rtdt::Index, set.len);
    }
}

/// Clears all elements from a set, leaving it empty.
pub unsafe fn btreeset_clear_impl(
    rt: &mut RtLocal,
    value_mut: *mut u8,
    tydesc: &TyDesc,
) {
    unsafe { set_destroy_impl(rt, value_mut, tydesc) }
}

/// Moves an element into a set, writing whether it was new; one already
/// there is destroyed.
pub unsafe fn btreeset_insert_impl(
    rt: &mut RtLocal,
    btreeset_value_ref: *mut u8,
    btreeset_tydesc: &TyDesc,
    element_ptr: *mut u8,
    _element_tydesc: &TyDesc,
    bool_out: *mut u8,
) -> RtResult {
    unsafe {
        assert!(!(btreeset_value_ref.is_null() || element_ptr.is_null() || bool_out.is_null()), "an argument is null");
        let ty = MapTy::of_set(rtdt::TyDescRef::from_ref(btreeset_tydesc));
        let inserted = btreemap::insert(rt, btreeset_value_ref as *mut Map, element_ptr, no_value(), ty)?;
        *bool_out = u8::from(inserted);
        Ok(())
    }
}

/// Creates a BTreeSet from a slice of elements, cloning each.
pub unsafe fn btreeset_clone_from_slice_impl(
    rt: &mut RtLocal,
    slice_ptr_ref: *const u8,
    slice_ptr_len: rtdt::IndexRepr,
    slice_element_tydesc: &TyDesc,
    btreeset_value_out: *mut u8,
    btreeset_tydesc: &TyDesc,
) -> RtResult {
    unsafe {
        assert!(!btreeset_value_out.is_null(), "btreeset_value_out is null");
        btreeset_create_impl(rt, btreeset_value_out, btreeset_tydesc);
        if slice_ptr_len == 0 || slice_ptr_ref.is_null() {
            return Ok(());
        }

        let ty = MapTy::of_set(rtdt::TyDescRef::from_ref(btreeset_tydesc));
        let element_size = slice_element_tydesc.size as usize;
        for i in 0..slice_ptr_len as usize {
            let mut element = AlignedBuffer::for_tydesc(slice_element_tydesc);
            crate::c::impls::clone::clone_value(
                rt,
                slice_ptr_ref.add(i * element_size),
                slice_element_tydesc,
                element.as_mut_ptr(),
            )?;
            btreemap::insert(rt, btreeset_value_out as *mut Map, element.as_mut_ptr(), no_value(), ty)?;
        }
    }
    Ok(())
}

/// Build a set from a sorted slice of already-instantiated elements, which
/// it takes ownership of; see `btreemap_build_from_sorted_slices`.
pub unsafe fn btreeset_build_from_sorted_slice(
    rt: &mut RtLocal,
    set_out: *mut rtdt::Set,
    element_tydesc: &TyDesc,
    elements_ptr: *mut u8,
    num_elements: rtdt::IndexRepr,
) -> RtResult {
    unsafe {
        assert!(!set_out.is_null(), "set_out is null");
        // Called with the element type alone, so the layouts are worked out
        // here, once for the whole build.
        let ty = MapTy::of_set_elements(rtdt::TyDescRef::from_ref(element_tydesc));
        let num_elements = if elements_ptr.is_null() { 0 } else { num_elements };
        btreemap::build_from_sorted(rt, set_out as *mut Map, ty, elements_ptr, no_value(), num_elements)
    }
}

/// Removes an element from a set, writing whether it was there.
pub unsafe fn btreeset_remove_impl(
    rt: &mut RtLocal,
    btreeset_value_mut: *mut u8,
    btreeset_tydesc: &TyDesc,
    element_ref: *const u8,
    _element_tydesc: &TyDesc,
    bool_out: *mut u8,
) -> RtResult {
    unsafe {
        assert!(!(btreeset_value_mut.is_null() || element_ref.is_null() || bool_out.is_null()), "an argument is null");
        let ty = MapTy::of_set(rtdt::TyDescRef::from_ref(btreeset_tydesc));
        let removed = btreemap::remove(rt, btreeset_value_mut as *mut Map, element_ref, ty)?;
        *bool_out = u8::from(removed);
        Ok(())
    }
}

/// Every element of a set, in order, cloned onto the end of a list.
pub unsafe fn btreeset_to_list_impl(
    rt: &mut RtLocal,
    set_value_ref: *const u8,
    set_tydesc: rtdt::TyDescRef,
    list_value_mut: *mut u8,
    list_tydesc: rtdt::TyDescRef,
) -> RtResult {
    unsafe {
        btreemap::collect(rt, set_value_ref as *const Map, MapTy::of_set(set_tydesc), MapPart::Keys, list_value_mut, list_tydesc)
    }
}

/// Checks if a set contains an element.
pub unsafe fn btreeset_contains_impl(
    _rt: &mut RtLocal,
    btreeset_value_ref: *const u8,
    btreeset_tydesc: &TyDesc,
    element_ref: *const u8,
    _element_tydesc: &TyDesc,
    bool_out: *mut u8,
) {
    unsafe {
        assert!(!(btreeset_value_ref.is_null() || element_ref.is_null() || bool_out.is_null()), "an argument is null");
        let ty = MapTy::of_set(rtdt::TyDescRef::from_ref(btreeset_tydesc));
        *bool_out = u8::from(btreemap::contains(btreeset_value_ref as *const Map, element_ref, ty));
    }
}

/// Starts a walk over a set at its least element; an empty set's walk is
/// done from the start.
pub unsafe fn btreeset_cursor_begin_impl(
    set_ref: *const u8,
    set_tydesc: &TyDesc,
    cursor_out: *mut rtdt::TreeCursor,
) {
    unsafe {
        let set_ty = rtdt::TyDescRef::from_ref(set_tydesc);
        let ty = MapTy::of_set(set_ty);
        let root = (*(set_ref as *const Map)).root as *mut rtdt::MapNode;
        let (leaf, elem, leaf_len) = if root.is_null() {
            (std::ptr::null_mut(), std::ptr::null_mut(), 0)
        } else {
            let leaf = btreemap::leftmost_leaf(root, ty);
            (leaf, Entries::leaf(leaf, ty).keys(), (*leaf).len)
        };
        cursor_out.write(rtdt::TreeCursor {
            leaf: leaf as *const u8,
            elem,
            value: std::ptr::null(),
            elem_stride: ty.key.size() as usize,
            value_stride: 0,
            slot: 0,
            leaf_len,
            next_leaf_offset: ty.leaf.next_leaf_offset,
            keys_offset: ty.leaf.keys_offset,
            values_offset: 0,
        });
    }
}
