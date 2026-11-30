//! Runtime implementation of List (dynamic array).
//!
//! Uses a simple growable array structure with element-based capacity.

use crate::c::impls::rt_local::RtLocal;
use datalove_rtdt as rtdt;
use datalove_rtdt::*;
use crate::c::RtStatus;

// ============================================================================
// Core List Operations
// ============================================================================

/// Create an empty List.
pub unsafe fn list_create_impl(
    _rt: &mut RtLocal,
    value_out: *mut u8,
    _tydesc: rtdt::TyDescRef,
) -> RtStatus {
    // Initialize an empty list (null data, zero size and capacity).
    let list_ptr = value_out as *mut List;
    unsafe {
        (*list_ptr).data = std::ptr::null();
        (*list_ptr).size = rtdt::Index::ZERO;
        (*list_ptr).capacity = rtdt::Index::ZERO;
    }

    RtStatus::Ok
}

/// Create a List from a slice of elements (clones elements).
pub unsafe fn list_create_from_slice_impl(
    rt: &mut RtLocal,
    slice_ptr_ref: *const u8,
    slice_len: rtdt::IndexRepr,
    element_tydesc: rtdt::TyDescRef,
    list_value_out: *mut u8,
    list_tydesc: rtdt::TyDescRef,
) -> RtStatus {
    // Create empty list.
    let status = unsafe { list_create_impl(rt, list_value_out, list_tydesc) };
    if status != RtStatus::Ok {
        return status;
    }

    if slice_len == 0 {
        return RtStatus::Ok;
    }

    let mut list = unsafe { ListMut::new(list_value_out as *mut List, element_tydesc) };
    let element_size = element_tydesc.size();
    let element_align = element_tydesc.align();

    // Allocate buffer with exact capacity.
    let data = unsafe { rt.alloc.alloc(element_size, element_align, slice_len) };
    if data.is_null() {
        return RtStatus::Error;
    }

    list.set_data(data);
    list.set_capacity(slice_len);

    // Clone each element from the slice.
    for i in 0..slice_len {
        let src_ptr = unsafe { slice_ptr_ref.add((i as usize) * (element_size as usize)) };
        let dest_ptr = unsafe { data.add((i as usize) * (element_size as usize)) };

        let status = unsafe {
            crate::c::impls::clone::clone_value(rt, src_ptr, element_tydesc.as_ref(), dest_ptr)
        };
        if status != RtStatus::Ok {
            // Clean up partially created list.
            list.set_size(i);
            let _ = unsafe { list_destroy_impl(rt, list_value_out, list_tydesc) };
            return status;
        }
    }

    list.set_size(slice_len);

    RtStatus::Ok
}

/// Build a List by moving elements from a contiguous buffer.
///
/// Unlike `list_create_from_slice_impl`, this moves elements rather than cloning.
/// The source buffer is consumed and should not be destroyed separately.
pub unsafe fn list_build_from_slice_impl(
    rt: &mut RtLocal,
    list_out: *mut u8,
    element_tydesc: rtdt::TyDescRef,
    elements_ptr: *mut u8,
    num_elements: rtdt::IndexRepr,
) -> RtStatus {
    let list_ptr = list_out as *mut List;

    if num_elements == 0 {
        // Initialize empty list.
        unsafe {
            (*list_ptr).data = std::ptr::null();
            (*list_ptr).size = rtdt::Index::ZERO;
            (*list_ptr).capacity = rtdt::Index::ZERO;
        }
        return RtStatus::Ok;
    }

    let element_size = element_tydesc.size();
    let element_align = element_tydesc.align();

    // Allocate buffer with exact capacity.
    let data = unsafe { rt.alloc.alloc(element_size, element_align, num_elements) };
    if data.is_null() {
        return RtStatus::Error;
    }

    // Move (memcpy) all elements from source to list buffer.
    // Source elements are consumed - no destruction needed.
    let total_bytes = (num_elements as usize) * (element_size as usize);
    unsafe {
        std::ptr::copy_nonoverlapping(elements_ptr, data, total_bytes);
    }

    // Initialize list structure.
    unsafe {
        (*list_ptr).data = data;
        (*list_ptr).size = rtdt::Index::new(num_elements);
        (*list_ptr).capacity = rtdt::Index::new(num_elements);
    }

    RtStatus::Ok
}

/// Destroy a List and free all elements and buffer.
pub unsafe fn list_destroy_impl(
    rt: &mut RtLocal,
    value_in: *mut u8,
    tydesc: rtdt::TyDescRef,
) -> RtStatus {
    let element_ty = tydesc.list_element_ty();
    let mut list = unsafe { ListMut::new(value_in as *mut List, element_ty) };
    let data_ptr = list.data_mut();
    let size = list.size();
    let capacity = list.capacity();

    // Destroy all elements.
    if !data_ptr.is_null() && size > 0 {
        let status = unsafe { destroy_elements(rt, data_ptr, element_ty, 0, size) };
        if status != RtStatus::Ok {
            return status;
        }
    }

    // Free the buffer.
    if !data_ptr.is_null() && capacity > 0 {
        unsafe { rt.alloc.free(element_ty.size(), element_ty.align(), capacity, data_ptr) };
    }

    // Reset the list.
    list.reset();

    RtStatus::Ok
}

/// Clear a List (destroy all elements and reset to empty, keeping buffer).
pub unsafe fn list_clear_impl(
    rt: &mut RtLocal,
    value_mut: *mut u8,
    tydesc: rtdt::TyDescRef,
) -> RtStatus {
    let element_ty = tydesc.list_element_ty();
    let mut list = unsafe { ListMut::new(value_mut as *mut List, element_ty) };
    let data_ptr = list.data_mut();
    let size = list.size();

    // Destroy all elements.
    if !data_ptr.is_null() && size > 0 {
        let status = unsafe { destroy_elements(rt, data_ptr, element_ty, 0, size) };
        if status != RtStatus::Ok {
            return status;
        }
    }

    // Reset size to 0, keeping capacity and buffer.
    list.set_size(0);

    RtStatus::Ok
}

// ============================================================================
// Element Access and Modification
// ============================================================================

/// Get an element at index.
///
/// Returns Option<T>:
/// - If index is valid, sets option to Some and clones the element.
/// - If index is out of bounds, sets option to None.
pub unsafe fn list_get_impl(
    rt: &mut RtLocal,
    list_value_ref: *const u8,
    list_tydesc: rtdt::TyDescRef,
    index: rtdt::IndexRepr,
    option_value_out: *mut u8,
    option_tydesc: rtdt::TyDescRef,
) -> RtStatus {
    let element_ty = list_tydesc.list_element_ty();
    let list = unsafe { ListRef::new(list_value_ref as *const List, element_ty) };
    let option_layout = rtdt::layout::compute_option_layout(option_tydesc);
    let mut opt = unsafe { OptionWriter::new(option_value_out, &option_layout) };

    // Check bounds.
    if index >= list.size() {
        opt.write_none();
        return RtStatus::Ok;
    }

    // Clone element to option payload.
    let status = unsafe {
        crate::c::impls::clone::clone_value(
            rt,
            list.element_ptr(index),
            element_ty.as_ref(),
            opt.payload_ptr(),
        )
    };

    if status != RtStatus::Ok {
        return status;
    }

    opt.write_some_tag();
    RtStatus::Ok
}

/// Set an element at index (replace existing element).
///
/// Writes to `in_bounds_out` whether the index was in bounds. The element is
/// taken either way: one that does not land is destroyed.
pub unsafe fn list_set_impl(
    rt: &mut RtLocal,
    list_value_mut: *mut u8,
    _list_tydesc: rtdt::TyDescRef,
    index: rtdt::IndexRepr,
    element_in: *mut u8,
    element_tydesc: rtdt::TyDescRef,
    in_bounds_out: *mut bool,
) -> RtStatus {
    let list = unsafe { ListMut::new(list_value_mut as *mut List, element_tydesc) };

    let in_bounds = index < list.size();
    unsafe { *in_bounds_out = in_bounds };
    if !in_bounds {
        return unsafe { crate::c::impls::destroy::any_destroy_local(rt, element_in, element_tydesc.as_ref()) };
    }

    // Destroy old element.
    let element_ptr = list.element_ptr_mut(index);
    let element_size = element_tydesc.size() as usize;

    let status = unsafe {
        crate::c::impls::destroy::any_destroy_local(rt, element_ptr, element_tydesc.as_ref())
    };
    if status != RtStatus::Ok {
        return status;
    }

    // Copy new element.
    unsafe { rtdt::bytes::copy_value(element_in, element_ptr, element_size) };

    RtStatus::Ok
}

/// Where the next element of a list being filled in place goes: after its
/// last, where `list_reserve_impl` has made room.
pub(crate) unsafe fn list_end_slot(list_value: *mut u8, element_tydesc: rtdt::TyDescRef) -> *mut u8 {
    let list = unsafe { ListMut::new(list_value as *mut List, element_tydesc) };
    debug_assert!(list.size() < list.capacity(), "no room for the element");
    list.end_ptr()
}

/// Take in the element just written at `list_end_slot`.
pub(crate) unsafe fn list_count_last(list_value: *mut u8, element_tydesc: rtdt::TyDescRef) {
    let mut list = unsafe { ListMut::new(list_value as *mut List, element_tydesc) };
    list.set_size(list.size() + 1);
}

// ============================================================================
// Stack Operations (push/pop)
// ============================================================================

/// Push an element to the end of the list.
///
/// The element is moved into the list.
pub unsafe fn list_push_impl(
    rt: &mut RtLocal,
    list_value_mut: *mut u8,
    _list_tydesc: rtdt::TyDescRef,
    element_in: *mut u8,
    element_tydesc: rtdt::TyDescRef,
) -> RtStatus {
    let list_ptr = list_value_mut as *mut List;
    let mut list = unsafe { ListMut::new(list_ptr, element_tydesc) };

    // Grow if needed.
    if list.needs_grow() {
        let status = unsafe { reserve(rt, list_ptr, element_tydesc, 1) };
        if status != RtStatus::Ok {
            return status;
        }
    }

    // Copy element to end.
    let element_size = element_tydesc.size() as usize;
    unsafe { rtdt::bytes::copy_value(element_in, list.end_ptr(), element_size) };

    list.set_size(list.size() + 1);

    RtStatus::Ok
}

/// Pop an element from the end of the list.
///
/// Returns Option<T>:
/// - If list is non-empty, sets option to Some and moves the element.
/// - If list is empty, sets option to None.
pub unsafe fn list_pop_impl(
    _rt: &mut RtLocal,
    list_value_mut: *mut u8,
    list_tydesc: rtdt::TyDescRef,
    option_value_out: *mut u8,
    option_tydesc: rtdt::TyDescRef,
) -> RtStatus {
    let element_ty = list_tydesc.list_element_ty();
    let mut list = unsafe { ListMut::new(list_value_mut as *mut List, element_ty) };
    let option_layout = rtdt::layout::compute_option_layout(option_tydesc);
    let mut opt = unsafe { OptionWriter::new(option_value_out, &option_layout) };

    if list.size() == 0 {
        opt.write_none();
        return RtStatus::Ok;
    }

    // Move last element to option payload.
    let last_index = list.size() - 1;
    let element_size = element_ty.size() as usize;
    unsafe {
        rtdt::bytes::copy_value(list.element_ptr(last_index), opt.payload_ptr(), element_size);
    }

    list.set_size(last_index);
    opt.write_some_tag();

    RtStatus::Ok
}

/// The number of elements in a list.
///
/// The one list operation that needs nothing of the element type beyond its
/// size, which the descriptor gives.
pub unsafe fn list_len_impl(
    _rt: &mut RtLocal,
    list_value_ref: *const u8,
    list_tydesc: rtdt::TyDescRef,
    len_out: *mut u8,
) -> RtStatus {
    let element_ty = list_tydesc.list_element_ty();
    let list = unsafe { ListRef::new(list_value_ref as *const List, element_ty) };
    unsafe { std::ptr::write(len_out as *mut rtdt::Index, rtdt::Index(list.size())) };
    RtStatus::Ok
}

// ============================================================================
// Insert and Remove Operations
// ============================================================================

/// Insert an element at index, shifting subsequent elements right.
///
/// Writes to `in_bounds_out` whether `index` was at most the length.
/// index == len is equivalent to push.
pub unsafe fn list_insert_impl(
    rt: &mut RtLocal,
    list_value_mut: *mut u8,
    _list_tydesc: rtdt::TyDescRef,
    index: rtdt::IndexRepr,
    element_in: *mut u8,
    element_tydesc: rtdt::TyDescRef,
    in_bounds_out: *mut bool,
) -> RtStatus {
    let list_ptr = list_value_mut as *mut List;
    let mut list = unsafe { ListMut::new(list_ptr, element_tydesc) };
    let size = list.size();

    // Check bounds (can insert at size for push-like behavior). The element
    // is taken either way: one that does not land is destroyed.
    let in_bounds = index <= size;
    unsafe { *in_bounds_out = in_bounds };
    if !in_bounds {
        return unsafe { crate::c::impls::destroy::any_destroy_local(rt, element_in, element_tydesc.as_ref()) };
    }

    // Grow if needed.
    if list.needs_grow() {
        let status = unsafe { reserve(rt, list_ptr, element_tydesc, 1) };
        if status != RtStatus::Ok {
            return status;
        }
    }

    let element_size = element_tydesc.size() as usize;

    // Shift elements right.
    if index < size {
        let src = list.element_ptr_mut(index);
        let dest = unsafe { src.add(element_size) };
        let count = (size - index) as usize * element_size;
        unsafe { std::ptr::copy(src, dest, count) };
    }

    // Copy new element.
    let dest_ptr = if index < size {
        list.element_ptr_mut(index)
    } else {
        list.end_ptr()
    };
    unsafe { rtdt::bytes::copy_value(element_in, dest_ptr, element_size) };

    list.set_size(size + 1);

    RtStatus::Ok
}

/// Remove an element at index, shifting subsequent elements left.
///
/// Returns Option<T>:
/// - If index is valid, sets option to Some and moves the element.
/// - If index is out of bounds, sets option to None.
pub unsafe fn list_remove_impl(
    _rt: &mut RtLocal,
    list_value_mut: *mut u8,
    list_tydesc: rtdt::TyDescRef,
    index: rtdt::IndexRepr,
    option_value_out: *mut u8,
    option_tydesc: rtdt::TyDescRef,
) -> RtStatus {
    let element_ty = list_tydesc.list_element_ty();
    let mut list = unsafe { ListMut::new(list_value_mut as *mut List, element_ty) };
    let size = list.size();
    let option_layout = rtdt::layout::compute_option_layout(option_tydesc);
    let mut opt = unsafe { OptionWriter::new(option_value_out, &option_layout) };

    // Check bounds.
    if index >= size {
        opt.write_none();
        return RtStatus::Ok;
    }

    let element_size = element_ty.size() as usize;
    let element_ptr = list.element_ptr_mut(index);

    // Move element to option payload.
    unsafe { rtdt::bytes::copy_value(element_ptr, opt.payload_ptr(), element_size) };

    // Shift elements left.
    if index < size - 1 {
        let src = unsafe { element_ptr.add(element_size) };
        let count = (size - index - 1) as usize * element_size;
        unsafe { std::ptr::copy(src, element_ptr, count) };
    }

    list.set_size(size - 1);
    opt.write_some_tag();

    RtStatus::Ok
}

/// Exchange the elements at `i` and `j` where they are.
///
/// Writes to `in_bounds_out` whether both were in bounds; if not, the list is
/// left as it was.
pub unsafe fn list_swap_impl(
    list_value_mut: *mut u8,
    list_tydesc: rtdt::TyDescRef,
    i: rtdt::IndexRepr,
    j: rtdt::IndexRepr,
    in_bounds_out: *mut bool,
) -> RtStatus {
    let element_ty = list_tydesc.list_element_ty();
    let list = unsafe { ListMut::new(list_value_mut as *mut List, element_ty) };
    let size = list.size();
    let in_bounds = i < size && j < size;
    unsafe { *in_bounds_out = in_bounds };
    if !in_bounds {
        return RtStatus::Ok;
    }
    if i != j {
        let element_size = element_ty.size() as usize;
        // SAFETY: two distinct elements of the list, each `element_size`
        // bytes, so they do not overlap.
        unsafe {
            rtdt::bytes::swap_value(list.element_ptr_mut(i), list.element_ptr_mut(j), element_size)
        };
    }
    RtStatus::Ok
}

// ============================================================================
// Capacity Management
// ============================================================================

/// Reserve capacity for at least `additional` more elements.
///
/// Does nothing if capacity is already sufficient.
pub unsafe fn list_reserve_impl(
    rt: &mut RtLocal,
    list_value_mut: *mut u8,
    list_tydesc: rtdt::TyDescRef,
    additional: rtdt::IndexRepr,
) -> RtStatus {
    let element_ty = list_tydesc.list_element_ty();
    unsafe { reserve(rt, list_value_mut as *mut List, element_ty, additional) }
}

/// The most bytes `list_fill_impl` writes an element at a time rather than
/// by doubling, which calls `memcpy` for each run: a leaf of Storage's tree is
/// a few options, and the calls were most of what filling it cost.
const SHORT_FILL: usize = 256;

/// Append `n` clones of the element at `element_in`.
///
/// An element that owns nothing -- of a type that owns nothing, or an option
/// that is `none` -- is copied: a byte one by a fill, a short run an element
/// at a time, and a long one by doubling what has been written. Otherwise
/// each is cloned in turn, the size kept up as it goes, so that a clone
/// failing leaves the list holding the ones before it.
pub unsafe fn list_fill_impl(
    rt: &mut RtLocal,
    list_value_mut: *mut u8,
    list_tydesc: rtdt::TyDescRef,
    element_in: *const u8,
    n: rtdt::IndexRepr,
) -> RtStatus {
    let element_ty = list_tydesc.list_element_ty();
    let list_ptr = list_value_mut as *mut List;
    let status = unsafe { reserve(rt, list_ptr, element_ty, n) };
    if status != RtStatus::Ok {
        return status;
    }
    let mut list = unsafe { ListMut::new(list_ptr, element_ty) };
    let size = element_ty.size() as usize;
    let owns_nothing = element_ty.is_plain()
        || element_ty.type_tag() == rtdt::TyTag::Option
            && unsafe { (*(element_in as *const rtdt::Option)).tag } != rtdt::OptionTag::Some;
    if owns_nothing {
        let start = list.end_ptr();
        let total = n as usize * size;
        if size == 1 {
            unsafe { std::ptr::write_bytes(start, element_in.read(), total) };
        } else if total <= SHORT_FILL {
            for i in 0..n as usize {
                unsafe { rtdt::bytes::copy_value(element_in, start.add(i * size), size) };
            }
        } else {
            unsafe { rtdt::bytes::copy_value(element_in, start, size) };
            let mut done = size;
            while done < total {
                let run = done.min(total - done);
                unsafe { std::ptr::copy_nonoverlapping(start, start.add(done), run) };
                done += run;
            }
        }
        list.set_size(list.size() + n);
        return RtStatus::Ok;
    }
    for _ in 0..n {
        let status = unsafe { crate::c::impls::clone::clone_value(rt, element_in, element_ty.as_ref(), list.end_ptr()) };
        if status != RtStatus::Ok {
            return status;
        }
        list.set_size(list.size() + 1);
    }
    RtStatus::Ok
}

/// Make room for `additional` more elements.
///
/// Every path that adds elements comes through here first, so that a list's
/// size can't pass its capacity, and its capacity can't pass what an index
/// counts. A list that would outgrow the index is an error, not a wrap.
///
/// Inlined into its callers, which have room already or a list with no buffer
/// yet far more often than one to grow. A first buffer is allocated here, without
/// what growing needs: of Storage's tree, whose every leaf is filled once into
/// an empty list, the out-of-line call for it was a seventh of the run.
#[inline]
unsafe fn reserve(
    rt: &mut RtLocal,
    list_ptr: *mut List,
    element_ty: rtdt::TyDescRef,
    additional: rtdt::IndexRepr,
) -> RtStatus {
    let mut list = unsafe { ListMut::new(list_ptr, element_ty) };
    let Some(required) = list.size().checked_add(additional) else {
        return RtStatus::Error;
    };
    if required <= list.capacity() {
        return RtStatus::Ok;
    }
    if list.capacity() == 0 {
        let capacity = calculate_new_capacity(0, required);
        let data = unsafe { rt.alloc.alloc(element_ty.size(), element_ty.align(), capacity) };
        if data.is_null() {
            return RtStatus::Error;
        }
        list.set_data(data);
        list.set_capacity(capacity);
        return RtStatus::Ok;
    }

    unsafe { grow(rt, list_ptr, element_ty, required) }
}

/// Grow a list that has a buffer to hold at least `required` elements.
#[inline(never)]
unsafe fn grow(
    rt: &mut RtLocal,
    list_ptr: *mut List,
    element_ty: rtdt::TyDescRef,
    required: rtdt::IndexRepr,
) -> RtStatus {
    let capacity = unsafe { ListMut::new(list_ptr, element_ty) }.capacity();
    let new_capacity = calculate_new_capacity(capacity, required);
    unsafe { grow_buffer(rt, list_ptr, element_ty, new_capacity) }
}

/// Shrink capacity to fit current size.
pub unsafe fn list_shrink_to_fit_impl(
    rt: &mut RtLocal,
    list_value_mut: *mut u8,
    list_tydesc: rtdt::TyDescRef,
) -> RtStatus {
    let element_ty = list_tydesc.list_element_ty();
    let mut list = unsafe { ListMut::new(list_value_mut as *mut List, element_ty) };
    let size = list.size();
    let capacity = list.capacity();

    if size >= capacity {
        return RtStatus::Ok;
    }

    let old_data = list.data_mut();
    let element_size = element_ty.size();
    let element_align = element_ty.align();

    // If size is 0, just free the buffer.
    if size == 0 {
        if !old_data.is_null() && capacity > 0 {
            unsafe { rt.alloc.free(element_size, element_align, capacity, old_data) };
            list.set_data(std::ptr::null());
            list.set_capacity(0);
        }
        return RtStatus::Ok;
    }

    // Allocate new buffer with exact size.
    let new_data = unsafe { rt.alloc.alloc(element_size, element_align, size) };
    if new_data.is_null() {
        return RtStatus::Error;
    }

    // Copy elements to new buffer.
    let bytes_to_copy = (size as usize) * (element_size as usize);
    unsafe { std::ptr::copy_nonoverlapping(old_data, new_data, bytes_to_copy) };

    // Free old buffer.
    unsafe { rt.alloc.free(element_size, element_align, capacity, old_data) };

    // Update list.
    list.set_data(new_data);
    list.set_capacity(size);

    RtStatus::Ok
}

// ============================================================================
// Bulk Operations
// ============================================================================

/// Append all elements from a slice to the list (clones elements).
pub unsafe fn list_extend_from_slice_impl(
    rt: &mut RtLocal,
    list_value_mut: *mut u8,
    list_tydesc: rtdt::TyDescRef,
    slice_ptr_ref: *const u8,
    slice_len: rtdt::IndexRepr,
    element_tydesc: rtdt::TyDescRef,
) -> RtStatus {
    if slice_len == 0 {
        return RtStatus::Ok;
    }

    let mut list = unsafe { ListMut::new(list_value_mut as *mut List, element_tydesc) };
    let size = list.size();

    // Reserve space for all new elements.
    let status = unsafe { list_reserve_impl(rt, list_value_mut, list_tydesc, slice_len) };
    if status != RtStatus::Ok {
        return status;
    }

    let element_size = element_tydesc.size();

    // Clone each element from the slice.
    for i in 0..slice_len {
        let src_ptr = unsafe { slice_ptr_ref.add((i as usize) * (element_size as usize)) };
        let dest_ptr = unsafe { list.data_mut().add(((size + i) as usize) * (element_size as usize)) };

        let status = unsafe {
            crate::c::impls::clone::clone_value(rt, src_ptr, element_tydesc.as_ref(), dest_ptr)
        };
        if status != RtStatus::Ok {
            // Update size to reflect what was successfully added.
            list.set_size(size + i);
            return status;
        }
    }

    list.set_size(size + slice_len);

    RtStatus::Ok
}

// ============================================================================
// Helper Functions (private)
// ============================================================================

/// Calculate the new capacity when growing.
///
/// Follows Vec's growth strategy: double capacity or use required, whichever is larger.
#[inline]
fn calculate_new_capacity(current: rtdt::IndexRepr, required: rtdt::IndexRepr) -> rtdt::IndexRepr {
    let doubled = current.saturating_mul(2);
    doubled.max(required).max(4) // Minimum capacity of 4.
}

/// Grow the list buffer to accommodate at least `new_capacity` elements.
unsafe fn grow_buffer(
    rt: &mut RtLocal,
    list_ptr: *mut List,
    element_tydesc: rtdt::TyDescRef,
    new_capacity: rtdt::IndexRepr,
) -> RtStatus {
    let mut list = unsafe { ListMut::new(list_ptr, element_tydesc) };
    let old_capacity = list.capacity();
    let size = list.size();
    let old_data = list.data_mut();
    debug_assert!(new_capacity > old_capacity, "growing to no more room");

    let element_size = element_tydesc.size();
    let element_align = element_tydesc.align();

    // Allocate new buffer.
    let new_data = unsafe { rt.alloc.alloc(element_size, element_align, new_capacity) };
    if new_data.is_null() {
        return RtStatus::Error;
    }

    // Copy existing elements to new buffer.
    if !old_data.is_null() && size > 0 {
        let bytes_to_copy = (size as usize) * (element_size as usize);
        unsafe { std::ptr::copy_nonoverlapping(old_data, new_data, bytes_to_copy) };
    }

    // Free old buffer.
    if !old_data.is_null() && old_capacity > 0 {
        unsafe { rt.alloc.free(element_size, element_align, old_capacity, old_data) };
    }

    // Update list.
    list.set_data(new_data);
    list.set_capacity(new_capacity);

    RtStatus::Ok
}

/// Destroy elements in a range [start, end).
unsafe fn destroy_elements(
    rt: &mut RtLocal,
    data_ptr: *mut u8,
    element_tydesc: rtdt::TyDescRef,
    start: rtdt::IndexRepr,
    end: rtdt::IndexRepr,
) -> RtStatus {
    let iter = unsafe { DynElementIter::new(data_ptr, element_tydesc.size(), start, end) };

    for element_ptr in iter {
        let status = unsafe {
            crate::c::impls::destroy::any_destroy_local(rt, element_ptr, element_tydesc.as_ref())
        };
        if status != RtStatus::Ok {
            return status;
        }
    }

    RtStatus::Ok
}

// ============================================================================
// Safe Wrapper Types (internal)
// ============================================================================

/// Safe read-only accessor for a List.
///
/// Wraps a raw `*const List` pointer with safe field access methods.
/// Bounds checking uses `debug_assert!` (zero cost in release).
struct ListRef {
    ptr: *const List,
    element_size: u32,
}

impl ListRef {
    /// Create a new ListRef from a raw pointer and element type descriptor.
    ///
    /// # Safety
    /// - `ptr` must be a valid, aligned, non-null pointer to a `List`.
    #[inline]
    unsafe fn new(ptr: *const List, element_tydesc: rtdt::TyDescRef) -> Self {
        debug_assert!(!ptr.is_null());
        Self {
            ptr,
            element_size: element_tydesc.size(),
        }
    }

    /// Get the data pointer.
    #[inline]
    fn data(&self) -> *const u8 {
        unsafe { (*self.ptr).data }
    }

    /// Get the current size (element count).
    #[inline]
    fn size(&self) -> rtdt::IndexRepr {
        unsafe { (*self.ptr).size.0 }
    }

    /// Get a pointer to the element at `index`.
    ///
    /// Debug-only bounds check: panics if `index >= size`.
    #[inline]
    fn element_ptr(&self, index: rtdt::IndexRepr) -> *const u8 {
        debug_assert!(index < self.size(), "element_ptr: index {} >= size {}", index, self.size());
        unsafe {
            self.data().add((index as usize) * (self.element_size as usize))
        }
    }
}

/// Safe mutable accessor for a List.
///
/// Wraps a raw `*mut List` pointer with safe field access methods.
/// Bounds checking uses `debug_assert!` (zero cost in release).
struct ListMut {
    ptr: *mut List,
    element_size: u32,
}

impl ListMut {
    /// Create a new ListMut from a raw pointer and element type descriptor.
    ///
    /// # Safety
    /// - `ptr` must be a valid, aligned, non-null pointer to a `List`.
    /// - The `List` must remain valid for the lifetime of this `ListMut`.
    #[inline]
    unsafe fn new(ptr: *mut List, element_tydesc: rtdt::TyDescRef) -> Self {
        debug_assert!(!ptr.is_null());
        Self {
            ptr,
            element_size: element_tydesc.size(),
        }
    }

    /// Get the data pointer.
    #[inline]
    fn data(&self) -> *const u8 {
        unsafe { (*self.ptr).data }
    }

    /// Get the data pointer as mutable.
    #[inline]
    fn data_mut(&self) -> *mut u8 {
        unsafe { (*self.ptr).data as *mut u8 }
    }

    /// Get the current size (element count).
    #[inline]
    fn size(&self) -> rtdt::IndexRepr {
        unsafe { (*self.ptr).size.0 }
    }

    /// Get the current capacity (element count).
    #[inline]
    fn capacity(&self) -> rtdt::IndexRepr {
        unsafe { (*self.ptr).capacity.0 }
    }

    /// Set the data pointer.
    #[inline]
    fn set_data(&mut self, data: *const u8) {
        unsafe { (*self.ptr).data = data; }
    }

    /// Set the size.
    #[inline]
    fn set_size(&mut self, size: rtdt::IndexRepr) {
        unsafe { (*self.ptr).size = rtdt::Index(size); }
    }

    /// Set the capacity.
    #[inline]
    fn set_capacity(&mut self, capacity: rtdt::IndexRepr) {
        unsafe { (*self.ptr).capacity = rtdt::Index(capacity); }
    }

    /// Get a pointer to the element at `index`.
    ///
    /// Debug-only bounds check: panics if `index >= size`.
    #[inline]
    fn element_ptr(&self, index: rtdt::IndexRepr) -> *const u8 {
        debug_assert!(index < self.size(), "element_ptr: index {} >= size {}", index, self.size());
        unsafe {
            self.data().add((index as usize) * (self.element_size as usize))
        }
    }

    /// Get a mutable pointer to the element at `index`.
    ///
    /// Debug-only bounds check: panics if `index >= size`.
    #[inline]
    fn element_ptr_mut(&self, index: rtdt::IndexRepr) -> *mut u8 {
        debug_assert!(index < self.size(), "element_ptr_mut: index {} >= size {}", index, self.size());
        unsafe {
            self.data_mut().add((index as usize) * (self.element_size as usize))
        }
    }

    /// Get a pointer to where the next element would go (at index == size).
    ///
    /// Used for push operations. Debug-only check: panics if `size > capacity`.
    #[inline]
    fn end_ptr(&self) -> *mut u8 {
        let size = self.size();
        debug_assert!(size <= self.capacity(), "end_ptr: size {} > capacity {}", size, self.capacity());
        unsafe {
            self.data_mut().add((size as usize) * (self.element_size as usize))
        }
    }

    /// Check if the list needs to grow to accommodate one more element.
    #[inline]
    fn needs_grow(&self) -> bool {
        self.size() >= self.capacity()
    }

    /// Reset the list to empty state (null data, zero size/capacity).
    #[inline]
    fn reset(&mut self) {
        self.set_data(std::ptr::null());
        self.set_size(0);
        self.set_capacity(0);
    }
}

/// Safe writer for Option values.
///
/// Encapsulates the tag/payload layout and provides safe methods
/// for writing None or Some variants.
pub(crate) struct OptionWriter {
    tag_ptr: *mut u8,
    payload_ptr: *mut u8,
}

impl OptionWriter {
    /// Create an OptionWriter from a base pointer and layout.
    ///
    /// # Safety
    /// - `base` must be a valid, aligned, non-null pointer to Option storage.
    /// - The storage must remain valid for the lifetime of this writer.
    #[inline]
    pub(crate) unsafe fn new(base: *mut u8, layout: &rtdt::OptionLayout) -> Self {
        debug_assert!(!base.is_null());
        Self {
            tag_ptr: base,
            payload_ptr: unsafe { base.add(layout.payload_offset as usize) },
        }
    }

    /// Write a None variant (tag only, no payload).
    #[inline]
    pub(crate) fn write_none(&mut self) {
        unsafe {
            *self.tag_ptr = rtdt::OptionTag::None as u8;
        }
    }

    /// Get the payload pointer for writing Some's value.
    ///
    /// After writing the payload, call `write_some_tag()`.
    #[inline]
    pub(crate) fn payload_ptr(&self) -> *mut u8 {
        self.payload_ptr
    }

    /// Write the Some tag after payload has been written.
    #[inline]
    pub(crate) fn write_some_tag(&mut self) {
        unsafe {
            *self.tag_ptr = rtdt::OptionTag::Some as u8;
        }
    }
}

/// Iterator over element pointers in a contiguous buffer.
///
/// Yields mutable pointers to each element in order.
struct DynElementIter {
    current: *mut u8,
    end: *mut u8,
    element_size: usize,
}

impl DynElementIter {
    /// Create an iterator over elements in a range [start_index, end_index).
    ///
    /// # Safety
    /// - `data` must be a valid pointer to element storage.
    /// - The range must be within bounds of the allocated buffer.
    #[inline]
    unsafe fn new(data: *mut u8, element_size: u32, start_index: rtdt::IndexRepr, end_index: rtdt::IndexRepr) -> Self {
        debug_assert!(start_index <= end_index);
        let element_size = element_size as usize;
        Self {
            current: unsafe { data.add((start_index as usize) * element_size) },
            end: unsafe { data.add((end_index as usize) * element_size) },
            element_size,
        }
    }
}

impl Iterator for DynElementIter {
    type Item = *mut u8;

    #[inline]
    fn next(&mut self) -> std::option::Option<Self::Item> {
        if self.current >= self.end {
            return None;
        }
        let ptr = self.current;
        self.current = unsafe { self.current.add(self.element_size) };
        Some(ptr)
    }
}
