//! Native rider for sys/std: string operations.
//!
//! Each function follows the runtime C ABI convention:
//! `unsafe extern "C-unwind" fn(rt, arg0_ptr, arg0_tydesc, ..., result_out, result_tydesc) -> u8`,
//! `rt` being the `LocalRtHandle` the function calls the runtime back through.
//!
//! Unsafe to call, every one: the caller promises that each pointer is what
//! the function's `rider.dli` signature says it is, and the function takes it
//! at its word, reading its arguments once at the top through
//! `rider_helpers`.
//!
//! For `ref string` parameters, the value pointer points to an `rtdt::String` struct.
//! Return values are written to the `result_out` pointer.
//! Returns 1 (Ok) on success, 2 (Error) on failure.

use datalove_rtdt as rtdt;
use datalove_rti::LocalRtHandle;
use datalove_rti::rider_helpers::{self, StringMut};
use std::mem::MaybeUninit;

// The runtime functions this crate calls are declared, not defined, so a
// library built from it leaves them for whoever loads it to supply. The test
// harness is an executable and has nobody to ask, so it links a runtime of its
// own; nothing here calls through this name, the `extern crate` is what brings
// the definitions in.
#[cfg(test)]
extern crate datalove_rt;

/// The interface this rider implements.
///
/// The declarations and the implementations have to agree, so they travel
/// together: this crate is where `rider.dli` lives and is published, and the
/// compiler reads the interface from here rather than from a path. A datalove
/// package whose rider is a Rust crate cannot carry the file itself anyway --
/// cargo excludes a directory holding a `Cargo.toml` from the package around
/// it, silently, whatever its `include` says.
pub const INTERFACE: &str = include_str!("../rider.dli");

// The `symbols` table, generated from `rider.dli`. A binary that links this
// crate uses it to find these functions without a shared library.
include!(concat!(env!("OUT_DIR"), "/symbols.rs"));

mod temporal;
pub use temporal::*;

const OK: u8 = 1;

/// Write a new string result by allocating through the runtime.
///
/// # Safety
///
/// rt, out, and out_td must be valid pointers.
unsafe fn write_string_result(rt: LocalRtHandle, out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc, s: &str) -> u8 {
    let len = match unsafe { rider_helpers::index_len(rt, s.len(), "bytes in a string") } {
        Ok(len) => len,
        Err(status) => return status as u8,
    };
    unsafe {
        datalove_rti::call::dtlv_rti_string_from_bytes(rt, s.as_ptr(), len, rtdt::AnyOut::from_uninit(out), out_td) as u8
    }
}

// --- Basic properties ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_len(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::Index>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr;
    out.write(s.size());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_char_count(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::Index>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let count = rtdt::Index::new(s.chars().count() as rtdt::IndexRepr);
    out.write(count);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_is_ascii(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    out.write(s.is_ascii() as u8);
    OK
}

// --- Searching ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_contains(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    pat_ptr: &rtdt::String, _pat_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let pat = pat_ptr.as_str();
    out.write(s.contains(pat) as u8);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_starts_with(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    prefix_ptr: &rtdt::String, _prefix_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let prefix = prefix_ptr.as_str();
    out.write(s.starts_with(prefix) as u8);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_ends_with(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    suffix_ptr: &rtdt::String, _suffix_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let suffix = suffix_ptr.as_str();
    out.write(s.ends_with(suffix) as u8);
    OK
}

// --- Comparison ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_eq(
    _rt: LocalRtHandle,
    a_ptr: &rtdt::String, _a_td: &rtdt::TyDesc,
    b_ptr: &rtdt::String, _b_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let a = a_ptr.as_str();
    let b = b_ptr.as_str();
    out.write((a == b) as u8);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_cmp(
    _rt: LocalRtHandle,
    a_ptr: &rtdt::String, _a_td: &rtdt::TyDesc,
    b_ptr: &rtdt::String, _b_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<i32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let a = a_ptr.as_str();
    let b = b_ptr.as_str();
    let result: i32 = match a.cmp(b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    };
    out.write(result);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_eq_ignore_ascii_case(
    _rt: LocalRtHandle,
    a_ptr: &rtdt::String, _a_td: &rtdt::TyDesc,
    b_ptr: &rtdt::String, _b_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let a = a_ptr.as_str();
    let b = b_ptr.as_str();
    out.write(a.eq_ignore_ascii_case(b) as u8);
    OK
}

// --- Character predicates ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_is_ascii_alphabetic(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let result = !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic());
    out.write(result as u8);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_is_ascii_digit(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let result = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    out.write(result as u8);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_is_ascii_alphanumeric(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let result = !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric());
    out.write(result as u8);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_is_ascii_whitespace(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let result = !s.is_empty() && s.bytes().all(|b| b.is_ascii_whitespace());
    out.write(result as u8);
    OK
}

// --- Trimming ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_trim(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    unsafe { write_string_result(rt, out, out_td, s.trim()) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_trim_start(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    unsafe { write_string_result(rt, out, out_td, s.trim_start()) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_trim_end(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    unsafe { write_string_result(rt, out, out_td, s.trim_end()) }
}

// --- Case conversion ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_to_ascii_lowercase(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let result = s.to_ascii_lowercase();
    unsafe { write_string_result(rt, out, out_td, &result) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_to_ascii_uppercase(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let result = s.to_ascii_uppercase();
    unsafe { write_string_result(rt, out, out_td, &result) }
}

// --- Construction ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_repeat(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    n_ptr: &rtdt::Index, _n_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let n = *n_ptr;
    let result = s.repeat(n.as_usize());
    unsafe { write_string_result(rt, out, out_td, &result) }
}

// --- Replacement ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_replace(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    pat_ptr: &rtdt::String, _pat_td: &rtdt::TyDesc,
    rep_ptr: &rtdt::String, _rep_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let pat = pat_ptr.as_str();
    let rep = rep_ptr.as_str();
    let result = s.replace(pat, rep);
    unsafe { write_string_result(rt, out, out_td, &result) }
}

// --- Concatenation ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_concat(
    rt: LocalRtHandle,
    a_ptr: &rtdt::String, _a_td: &rtdt::TyDesc,
    b_ptr: &rtdt::String, _b_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let a = a_ptr.as_str();
    let b = b_ptr.as_str();
    let result = format!("{}{}", a, b);
    unsafe { write_string_result(rt, out, out_td, &result) }
}

// --- Option-returning functions ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_get_byte(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    idx_ptr: &rtdt::Index, _idx_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let idx = *idx_ptr;
    let i = idx.as_usize();
    if i < s.len() {
        unsafe { rider_helpers::write_option_some(out, s.as_bytes()[i]) };
    } else {
        unsafe { rider_helpers::write_option_none(out) };
    }
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_find(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    pat_ptr: &rtdt::String, _pat_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let pat = pat_ptr.as_str();
    match s.find(pat) {
        Some(pos) => unsafe { rider_helpers::write_option_some(out, rtdt::Index::new(pos as rtdt::IndexRepr)) },
        None => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_rfind(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    pat_ptr: &rtdt::String, _pat_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let pat = pat_ptr.as_str();
    match s.rfind(pat) {
        Some(pos) => unsafe { rider_helpers::write_option_some(out, rtdt::Index::new(pos as rtdt::IndexRepr)) },
        None => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_strip_prefix(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    prefix_ptr: &rtdt::String, _prefix_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let prefix = prefix_ptr.as_str();
    match s.strip_prefix(prefix) {
        Some(rest) => unsafe { rider_helpers::write_option_some_string(rt, out, rest) as u8 },
        None => { unsafe { rider_helpers::write_option_none(out) }; OK },
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_strip_suffix(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    suffix_ptr: &rtdt::String, _suffix_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let suffix = suffix_ptr.as_str();
    match s.strip_suffix(suffix) {
        Some(rest) => unsafe { rider_helpers::write_option_some_string(rt, out, rest) as u8 },
        None => { unsafe { rider_helpers::write_option_none(out) }; OK },
    }
}

// --- Unicode case conversion ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_to_lowercase(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let result = s.to_lowercase();
    unsafe { write_string_result(rt, out, out_td, &result) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_to_uppercase(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let result = s.to_uppercase();
    unsafe { write_string_result(rt, out, out_td, &result) }
}

// --- Mutation ---
//
// A `mut string` is changed through one `StringMut`, so that reading it and
// writing it cannot overlap.

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_push_str(
    rt: LocalRtHandle,
    self_ptr: &mut rtdt::String, self_td: &rtdt::TyDesc,
    other_ptr: &rtdt::String, _other_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let other = other_ptr.as_str();
    let mut s = unsafe { StringMut::new(rt, self_ptr, self_td) };
    s.push_str(other) as u8
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_clear(
    rt: LocalRtHandle,
    self_ptr: &mut rtdt::String, self_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe { StringMut::new(rt, self_ptr, self_td) }.clear();
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_push_char(
    rt: LocalRtHandle,
    self_ptr: &mut rtdt::String, self_td: &rtdt::TyDesc,
    ch_ptr: &u32, _ch_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let Some(ch) = char::from_u32(*ch_ptr) else {
        out.write(false as u8);
        return OK;
    };
    out.write(true as u8);
    let mut s = unsafe { StringMut::new(rt, self_ptr, self_td) };
    s.push_str(ch.encode_utf8(&mut [0u8; 4])) as u8
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_pop(
    rt: LocalRtHandle,
    self_ptr: &mut rtdt::String, self_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    match unsafe { StringMut::new(rt, self_ptr, self_td) }.pop() {
        Some(ch) => unsafe { rider_helpers::write_option_some(out, ch as u32) },
        None => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_truncate(
    rt: LocalRtHandle,
    self_ptr: &mut rtdt::String, self_td: &rtdt::TyDesc,
    len_ptr: &rtdt::Index, _len_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let len = len_ptr.as_usize();
    out.write(unsafe { StringMut::new(rt, self_ptr, self_td) }.truncate(len) as u8);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_remove(
    rt: LocalRtHandle,
    self_ptr: &mut rtdt::String, self_td: &rtdt::TyDesc,
    idx_ptr: &rtdt::Index, _idx_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let idx = idx_ptr.as_usize();
    match unsafe { StringMut::new(rt, self_ptr, self_td) }.remove(idx) {
        Some(ch) => unsafe { rider_helpers::write_option_some(out, ch as u32) },
        None => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_insert_char(
    rt: LocalRtHandle,
    self_ptr: &mut rtdt::String, self_td: &rtdt::TyDesc,
    idx_ptr: &rtdt::Index, _idx_td: &rtdt::TyDesc,
    ch_ptr: &u32, _ch_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let idx = idx_ptr.as_usize();
    let mut s = unsafe { StringMut::new(rt, self_ptr, self_td) };
    let (Some(ch), true) = (char::from_u32(*ch_ptr), s.is_char_boundary(idx)) else {
        out.write(false as u8);
        return OK;
    };
    out.write(true as u8);
    s.insert_str(idx, ch.encode_utf8(&mut [0u8; 4])) as u8
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_insert_str(
    rt: LocalRtHandle,
    self_ptr: &mut rtdt::String, self_td: &rtdt::TyDesc,
    idx_ptr: &rtdt::Index, _idx_td: &rtdt::TyDesc,
    other_ptr: &rtdt::String, _other_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let idx = idx_ptr.as_usize();
    let other = other_ptr.as_str();
    let mut s = unsafe { StringMut::new(rt, self_ptr, self_td) };
    if !s.is_char_boundary(idx) {
        out.write(false as u8);
        return OK;
    }
    out.write(true as u8);
    s.insert_str(idx, other) as u8
}

// --- Splitting (option-of-tuple) ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_split_once(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    delim_ptr: &rtdt::String, _delim_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let delim = delim_ptr.as_str();
    match s.split_once(delim) {
        Some((before, after)) => {
            let status = unsafe { rider_helpers::write_option_some_string_pair(rt, out, before, after) };
            status as u8
        }
        None => {
            unsafe { rider_helpers::write_option_none(out) };
            OK
        }
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_rsplit_once(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    delim_ptr: &rtdt::String, _delim_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let delim = delim_ptr.as_str();
    match s.rsplit_once(delim) {
        Some((before, after)) => {
            let status = unsafe { rider_helpers::write_option_some_string_pair(rt, out, before, after) };
            status as u8
        }
        None => {
            unsafe { rider_helpers::write_option_none(out) };
            OK
        }
    }
}

// --- Character access ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_char_at(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    idx_ptr: &rtdt::Index, _idx_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let idx = idx_ptr.as_usize();
    match s.chars().nth(idx) {
        Some(ch) => unsafe { rider_helpers::write_option_some(out, ch as u32) },
        None => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_char_to_byte_index(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    idx_ptr: &rtdt::Index, _idx_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let char_idx = idx_ptr.as_usize();
    match s.char_indices().nth(char_idx) {
        Some((byte_idx, _)) => unsafe { rider_helpers::write_option_some(out, rtdt::Index::new(byte_idx as rtdt::IndexRepr)) },
        None => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

// --- Slicing ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_slice(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    start_ptr: &rtdt::Index, _start_td: &rtdt::TyDesc,
    end_ptr: &rtdt::Index, _end_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let start = start_ptr.as_usize();
    let end = end_ptr.as_usize();
    if start > end || end > s.len() || !s.is_char_boundary(start) || !s.is_char_boundary(end) {
        unsafe { rider_helpers::write_option_none(out) };
        return OK;
    }
    let status = unsafe { rider_helpers::write_option_some_string(rt, out, &s[start..end]) };
    status as u8
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_slice_from(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    start_ptr: &rtdt::Index, _start_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let start = start_ptr.as_usize();
    if start > s.len() || !s.is_char_boundary(start) {
        unsafe { rider_helpers::write_option_none(out) };
        return OK;
    }
    let status = unsafe { rider_helpers::write_option_some_string(rt, out, &s[start..]) };
    status as u8
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_slice_to(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    end_ptr: &rtdt::Index, _end_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let end = end_ptr.as_usize();
    if end > s.len() || !s.is_char_boundary(end) {
        unsafe { rider_helpers::write_option_none(out) };
        return OK;
    }
    let status = unsafe { rider_helpers::write_option_some_string(rt, out, &s[..end]) };
    status as u8
}

// --- Parsing ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_parse_u32(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    match s.parse::<u32>() {
        Ok(val) => unsafe { rider_helpers::write_option_some(out, val) },
        Err(_) => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_parse_i32(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    match s.parse::<i32>() {
        Ok(val) => unsafe { rider_helpers::write_option_some(out, val) },
        Err(_) => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_parse_f32(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    match s.parse::<f32>() {
        Ok(val) => unsafe { rider_helpers::write_option_some(out, val) },
        Err(_) => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

// --- Formatting ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_from_u32(
    rt: LocalRtHandle,
    n_ptr: &u32, _n_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let n = *n_ptr;
    let s = n.to_string();
    unsafe { write_string_result(rt, out, out_td, &s) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_from_i32(
    rt: LocalRtHandle,
    n_ptr: &i32, _n_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let n = *n_ptr;
    let s = n.to_string();
    unsafe { write_string_result(rt, out, out_td, &s) }
}

// --- Construction ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_from_char(
    rt: LocalRtHandle,
    ch_ptr: &u32, _ch_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    match char::from_u32(*ch_ptr) {
        Some(ch) => unsafe { rider_helpers::write_option_some_string(rt, out, ch.encode_utf8(&mut [0u8; 4])) as u8 },
        None => { unsafe { rider_helpers::write_option_none(out) }; OK },
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_replacen(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    pat_ptr: &rtdt::String, _pat_td: &rtdt::TyDesc,
    rep_ptr: &rtdt::String, _rep_td: &rtdt::TyDesc,
    n_ptr: &rtdt::Index, _n_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let pat = pat_ptr.as_str();
    let rep = rep_ptr.as_str();
    let n = *n_ptr;
    let result = s.replacen(pat, rep, n.as_usize());
    unsafe { write_string_result(rt, out, out_td, &result) }
}

// --- Splitting (list returns) ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_split(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    delim_ptr: &rtdt::String, _delim_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::List>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let delim = delim_ptr.as_str();
    let parts: Vec<&str> = s.split(delim).collect();
    let status = unsafe {
        rider_helpers::write_string_list(rt, out, out_td, &parts)
    };
    status as u8
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_lines(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::List>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let parts: Vec<&str> = s.lines().collect();
    let status = unsafe {
        rider_helpers::write_string_list(rt, out, out_td, &parts)
    };
    status as u8
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_split_whitespace(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::List>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let parts: Vec<&str> = s.split_whitespace().collect();
    let status = unsafe {
        rider_helpers::write_string_list(rt, out, out_td, &parts)
    };
    status as u8
}

// --- Joining ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_join(
    rt: LocalRtHandle,
    parts_ptr: &rtdt::List, _parts_td: &rtdt::TyDesc,
    sep_ptr: &rtdt::String, _sep_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let parts = unsafe { rider_helpers::read_string_list(parts_ptr) };
    let sep = sep_ptr.as_str();
    let result = parts.join(sep);
    unsafe { write_string_result(rt, out, out_td, &result) }
}

// --- Bigint conversion ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_from_int(
    rt: LocalRtHandle,
    n_ptr: &rtdt::Int, _n_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let s = unsafe { rider_helpers::int_to_string(n_ptr) };
    unsafe { write_string_result(rt, out, out_td, &s) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_parse_int(
    rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    let status = unsafe { rider_helpers::write_option_int_from_str(rt, out, s) };
    status as u8
}

// --- Lists ---
//
// These are generic over the element type. Each parameter arrives as a pointer
// and a descriptor, so the element type is read off the list at runtime rather
// than being known when this is compiled.

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__list_len(
    rt: LocalRtHandle,
    list_ptr: &rtdt::List, list_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::Index>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_list_len_local(
            rt, rtdt::AnyRef::from_ref(list_ptr), list_td, rtdt::AnyOut::from_uninit(out),
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__tensor_len(
    _rt: LocalRtHandle,
    tensor_ptr: &rtdt::Tensor, _tensor_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::Index>, _out_td: &rtdt::TyDesc,
) -> u8 {
    // A tensor's length along axis 0 is the first entry of its shape. Nothing
    // in the header says it: the header is a pointer, an offset, a capacity
    // and the two shape arrays.
    unsafe {
        let tensor = tensor_ptr;
        let len = if tensor.shape.is_null() {
            rtdt::Index::ZERO
        } else {
            *tensor.shape
        };
        out.write(len);
    }
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__tensor_rank(
    _rt: LocalRtHandle,
    _tensor_ptr: &rtdt::Tensor, tensor_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::Index>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        let ty = rtdt::TyDescRef::from_ref(tensor_td);
        let rank = (*ty.as_ptr()).type_info.tensor.rank;
        out.write(rtdt::Index(rank as rtdt::IndexRepr));
    }
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__list_get(
    rt: LocalRtHandle,
    list_ptr: &rtdt::List, list_td: &rtdt::TyDesc,
    index_ptr: &rtdt::Index, _index_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    let index = *index_ptr;
    let list_ty = rtdt::TyDescRef::from_ref(list_td);
    let out_ty = rtdt::TyDescRef::from_ref(out_td);

    unsafe {
        datalove_rti::call::dtlv_rti_list_get_local(
            rt, rtdt::AnyRef::from_ref(list_ptr), list_ty.as_ref(), index.0, out, out_ty.as_ref(),
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__list_push(
    rt: LocalRtHandle,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    elem_ptr: rtdt::AnyOwned<'_>, elem_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let list_ty = rtdt::TyDescRef::from_ref(list_td);
    let elem_ty = rtdt::TyDescRef::from_ref(elem_td);

    unsafe {
        datalove_rti::call::dtlv_rti_list_push_local(
            rt, rtdt::AnyMut::from_mut(list_ptr), list_ty.as_ref(), elem_ptr, elem_ty.as_ref(),
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__list_pop(
    rt: LocalRtHandle,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    let list_ty = rtdt::TyDescRef::from_ref(list_td);
    let out_ty = rtdt::TyDescRef::from_ref(out_td);

    unsafe {
        datalove_rti::call::dtlv_rti_list_pop_local(
            rt, rtdt::AnyMut::from_mut(list_ptr), list_ty.as_ref(), out, out_ty.as_ref(),
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__list_clear(
    rt: LocalRtHandle,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_list_clear_local(
            rt, rtdt::AnyMut::from_mut(list_ptr), list_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__list_set(
    rt: LocalRtHandle,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    index_ptr: &rtdt::Index, _index_td: &rtdt::TyDesc,
    elem_ptr: rtdt::AnyOwned<'_>, elem_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let index = *index_ptr;
    let list_ty = rtdt::TyDescRef::from_ref(list_td);
    let elem_ty = rtdt::TyDescRef::from_ref(elem_td);

    // The runtime takes the element either way.
    unsafe {
        datalove_rti::call::dtlv_rti_list_set_local(
            rt, rtdt::AnyMut::from_mut(list_ptr), list_ty.as_ref(), index.0, elem_ptr, elem_ty.as_ref(),
            out.as_mut_ptr() as *mut bool,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__list_insert(
    rt: LocalRtHandle,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    index_ptr: &rtdt::Index, _index_td: &rtdt::TyDesc,
    elem_ptr: rtdt::AnyOwned<'_>, elem_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let index = *index_ptr;
    let list_ty = rtdt::TyDescRef::from_ref(list_td);
    let elem_ty = rtdt::TyDescRef::from_ref(elem_td);

    // The runtime takes the element either way.
    unsafe {
        datalove_rti::call::dtlv_rti_list_insert_local(
            rt, rtdt::AnyMut::from_mut(list_ptr), list_ty.as_ref(), index.0, elem_ptr, elem_ty.as_ref(),
            out.as_mut_ptr() as *mut bool,
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__list_remove(
    rt: LocalRtHandle,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    index_ptr: &rtdt::Index, _index_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    let index = *index_ptr;
    let list_ty = rtdt::TyDescRef::from_ref(list_td);
    let out_ty = rtdt::TyDescRef::from_ref(out_td);

    unsafe {
        datalove_rti::call::dtlv_rti_list_remove_local(
            rt, rtdt::AnyMut::from_mut(list_ptr), list_ty.as_ref(), index.0, out, out_ty.as_ref(),
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__list_swap(
    rt: LocalRtHandle,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    i_ptr: &rtdt::Index, _i_td: &rtdt::TyDesc,
    j_ptr: &rtdt::Index, _j_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let i = *i_ptr;
    let j = *j_ptr;
    unsafe {
        datalove_rti::call::dtlv_rti_list_swap_local(
            rt, rtdt::AnyMut::from_mut(list_ptr), list_td, i.0, j.0, out.as_mut_ptr() as *mut bool,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__list_reserve(
    rt: LocalRtHandle,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    n_ptr: &rtdt::Index, _n_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let n = *n_ptr;
    unsafe {
        datalove_rti::call::dtlv_rti_list_reserve_local(
            rt, rtdt::AnyMut::from_mut(list_ptr), list_td, n.0,
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__list_fill(
    rt: LocalRtHandle,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    elem_ptr: rtdt::AnyRef<'_>, _elem_td: &rtdt::TyDesc,
    n_ptr: &rtdt::Index, _n_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let n = *n_ptr;
    unsafe {
        datalove_rti::call::dtlv_rti_list_fill_local(
            rt, rtdt::AnyMut::from_mut(list_ptr), list_td, elem_ptr, n.0,
        ) as u8
    }
}

// --- Maps and sets ---
//
// Same shape as the lists above: the container comes with a descriptor naming
// its key, value or element type, and a key or value comes with its own.

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__map_len(
    rt: LocalRtHandle,
    map_ptr: &rtdt::Map, map_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::Index>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreemap_len_local(
            rt, rtdt::AnyRef::from_ref(map_ptr), map_td, rtdt::AnyOut::from_uninit(out),
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__map_clear(
    rt: LocalRtHandle,
    map_ptr: &mut rtdt::Map, map_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreemap_clear_local(
            rt, rtdt::AnyMut::from_mut(map_ptr), map_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__map_contains_key(
    rt: LocalRtHandle,
    map_ptr: &rtdt::Map, map_td: &rtdt::TyDesc,
    key_ptr: rtdt::AnyRef<'_>, key_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreemap_contains_key_local(
            rt, rtdt::AnyRef::from_ref(map_ptr), map_td,
            key_ptr, key_td,
            out.as_mut_ptr().cast(),
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__map_get(
    rt: LocalRtHandle,
    map_ptr: &rtdt::Map, map_td: &rtdt::TyDesc,
    key_ptr: rtdt::AnyRef<'_>, key_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    let map_ty = rtdt::TyDescRef::from_ref(map_td);
    let out_ty = rtdt::TyDescRef::from_ref(out_td);

    unsafe {
        datalove_rti::call::dtlv_rti_btreemap_get_local(
            rt, rtdt::AnyRef::from_ref(map_ptr), map_ty.as_ref(), key_ptr, key_td,
            out, out_ty.as_ref(),
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__map_insert(
    rt: LocalRtHandle,
    map_ptr: &mut rtdt::Map, map_td: &rtdt::TyDesc,
    key_ptr: rtdt::AnyOwned<'_>, key_td: &rtdt::TyDesc,
    value_ptr: rtdt::AnyOwned<'_>, value_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let map_ty = rtdt::TyDescRef::from_ref(map_td);
    let key_ty = rtdt::TyDescRef::from_ref(key_td);
    let value_ty = rtdt::TyDescRef::from_ref(value_td);

    unsafe {
        datalove_rti::call::dtlv_rti_btreemap_insert_local(
            rt, rtdt::AnyMut::from_mut(map_ptr), map_ty.as_ref(),
            key_ptr, key_ty.as_ref(), value_ptr, value_ty.as_ref(),
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__map_add(
    rt: LocalRtHandle,
    map_ptr: &mut rtdt::Map, map_td: &rtdt::TyDesc,
    key_ptr: rtdt::AnyRef<'_>, key_td: &rtdt::TyDesc,
    amount_ptr: rtdt::AnyOwned<'_>, amount_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreemap_add_local(
            rt, rtdt::AnyMut::from_mut(map_ptr), map_td,
            key_ptr, key_td,
            amount_ptr, amount_td,
            out.as_mut_ptr().cast(),
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__map_remove(
    rt: LocalRtHandle,
    map_ptr: &mut rtdt::Map, map_td: &rtdt::TyDesc,
    key_ptr: rtdt::AnyRef<'_>, key_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreemap_remove_local(
            rt, rtdt::AnyMut::from_mut(map_ptr), map_td,
            key_ptr, key_td,
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__set_len(
    rt: LocalRtHandle,
    set_ptr: &rtdt::Set, set_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::Index>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreeset_len_local(
            rt, rtdt::AnyRef::from_ref(set_ptr), set_td, rtdt::AnyOut::from_uninit(out),
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__set_clear(
    rt: LocalRtHandle,
    set_ptr: &mut rtdt::Set, set_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreeset_clear_local(
            rt, rtdt::AnyMut::from_mut(set_ptr), set_td,
        );
        OK
    }
}

/// Every key, value or entry of a map, or element of a set, read out in one
/// walk onto the end of the caller's list. See `dtlv_rti_btreemap_keys_into_local`.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__map_keys_into(
    rt: LocalRtHandle,
    map_ptr: &rtdt::Map, map_td: &rtdt::TyDesc,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreemap_keys_into_local(
            rt, rtdt::AnyRef::from_ref(map_ptr), map_td,
            rtdt::AnyMut::from_mut(list_ptr), list_td,
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__map_values_into(
    rt: LocalRtHandle,
    map_ptr: &rtdt::Map, map_td: &rtdt::TyDesc,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreemap_values_into_local(
            rt, rtdt::AnyRef::from_ref(map_ptr), map_td,
            rtdt::AnyMut::from_mut(list_ptr), list_td,
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__map_entries_into(
    rt: LocalRtHandle,
    map_ptr: &rtdt::Map, map_td: &rtdt::TyDesc,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreemap_entries_into_local(
            rt, rtdt::AnyRef::from_ref(map_ptr), map_td,
            rtdt::AnyMut::from_mut(list_ptr), list_td,
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__set_into_list(
    rt: LocalRtHandle,
    set_ptr: &rtdt::Set, set_td: &rtdt::TyDesc,
    list_ptr: &mut rtdt::List, list_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreeset_into_list_local(
            rt, rtdt::AnyRef::from_ref(set_ptr), set_td,
            rtdt::AnyMut::from_mut(list_ptr), list_td,
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__set_contains(
    rt: LocalRtHandle,
    set_ptr: &rtdt::Set, set_td: &rtdt::TyDesc,
    elem_ptr: rtdt::AnyRef<'_>, elem_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreeset_contains_local(
            rt, rtdt::AnyRef::from_ref(set_ptr), set_td,
            elem_ptr, elem_td, rtdt::AnyOut::from_uninit(out),
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__set_remove(
    rt: LocalRtHandle,
    set_ptr: &mut rtdt::Set, set_td: &rtdt::TyDesc,
    elem_ptr: rtdt::AnyRef<'_>, elem_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_btreeset_remove_local(
            rt, rtdt::AnyMut::from_mut(set_ptr), set_td,
            elem_ptr, elem_td, rtdt::AnyOut::from_uninit(out),
        ) as u8
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__set_insert(
    rt: LocalRtHandle,
    set_ptr: &mut rtdt::Set, set_td: &rtdt::TyDesc,
    elem_ptr: rtdt::AnyOwned<'_>, elem_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let set_ty = rtdt::TyDescRef::from_ref(set_td);
    let elem_ty = rtdt::TyDescRef::from_ref(elem_td);

    unsafe {
        datalove_rti::call::dtlv_rti_btreeset_insert_local(
            rt, rtdt::AnyMut::from_mut(set_ptr), set_ty.as_ref(), elem_ptr, elem_ty.as_ref(), rtdt::AnyOut::from_uninit(out),
        ) as u8
    }
}

// --- Floating point math ---
//
// Every one of these is a call into the platform's libm. The operations with
// a machine instruction behind them - sqrt, the roundings, abs, min and max -
// are intrinsics instead, and are not here.

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_sin(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.sin());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_cos(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.cos());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_tan(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.tan());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_asin(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.asin());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_acos(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.acos());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_atan(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.atan());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_sinh(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.sinh());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_cosh(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.cosh());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_tanh(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.tanh());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_exp(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.exp());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_exp2(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.exp2());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_ln(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.ln());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_log2(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.log2());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_log10(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.log10());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_cbrt(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.cbrt());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_atan2(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    y_ptr: &f64, _y_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    let y = *y_ptr;
    out.write(x.atan2(y));
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_log(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    y_ptr: &f64, _y_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    let y = *y_ptr;
    out.write(x.log(y));
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_pow(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    y_ptr: &f64, _y_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    let y = *y_ptr;
    out.write(x.powf(y));
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_hypot(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    y_ptr: &f64, _y_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    let y = *y_ptr;
    out.write(x.hypot(y));
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_rem(
    _rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    y_ptr: &f64, _y_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    let y = *y_ptr;
    out.write(x % y);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_sin(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.sin());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_cos(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.cos());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_tan(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.tan());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_asin(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.asin());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_acos(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.acos());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_atan(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.atan());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_sinh(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.sinh());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_cosh(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.cosh());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_tanh(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.tanh());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_exp(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.exp());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_exp2(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.exp2());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_ln(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.ln());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_log2(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.log2());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_log10(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.log10());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_cbrt(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    out.write(x.cbrt());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_atan2(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    y_ptr: &f32, _y_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    let y = *y_ptr;
    out.write(x.atan2(y));
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_log(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    y_ptr: &f32, _y_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    let y = *y_ptr;
    out.write(x.log(y));
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_pow(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    y_ptr: &f32, _y_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    let y = *y_ptr;
    out.write(x.powf(y));
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_hypot(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    y_ptr: &f32, _y_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    let y = *y_ptr;
    out.write(x.hypot(y));
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_rem(
    _rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    y_ptr: &f32, _y_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<f32>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    let y = *y_ptr;
    out.write(x % y);
    OK
}

// --- Floating point math added beside the libm calls above ---
//
// The same shape as those, one function per operation per width, so they are
// stamped out rather than written twice.

/// A `dlr_std__` function of one float argument.
macro_rules! float_unary {
    ($($name:ident: $ty:ty => $op:expr;)*) => {$(
        #[no_mangle]
        pub unsafe extern "C-unwind" fn $name(
            _rt: LocalRtHandle,
            x_ptr: &$ty, _x_td: &rtdt::TyDesc,
            out: &mut MaybeUninit<$ty>, _out_td: &rtdt::TyDesc,
        ) -> u8 {
            let op: fn($ty) -> $ty = $op;
            out.write(op(*x_ptr));
            OK
        }
    )*};
}

float_unary! {
    dlr_std__f64_asinh: f64 => f64::asinh;
    dlr_std__f64_acosh: f64 => f64::acosh;
    dlr_std__f64_atanh: f64 => f64::atanh;
    dlr_std__f64_exp_m1: f64 => f64::exp_m1;
    dlr_std__f64_ln_1p: f64 => f64::ln_1p;
    dlr_std__f32_asinh: f32 => f32::asinh;
    dlr_std__f32_acosh: f32 => f32::acosh;
    dlr_std__f32_atanh: f32 => f32::atanh;
    dlr_std__f32_exp_m1: f32 => f32::exp_m1;
    dlr_std__f32_ln_1p: f32 => f32::ln_1p;
}

/// `x * a + b` with one rounding, as `mul_add`.
macro_rules! float_mul_add {
    ($($name:ident: $ty:ty;)*) => {$(
        #[no_mangle]
        pub unsafe extern "C-unwind" fn $name(
            _rt: LocalRtHandle,
            x_ptr: &$ty, _x_td: &rtdt::TyDesc,
            a_ptr: &$ty, _a_td: &rtdt::TyDesc,
            b_ptr: &$ty, _b_td: &rtdt::TyDesc,
            out: &mut MaybeUninit<$ty>, _out_td: &rtdt::TyDesc,
        ) -> u8 {
            out.write(x_ptr.mul_add(*a_ptr, *b_ptr));
            OK
        }
    )*};
}

float_mul_add! {
    dlr_std__f64_mul_add: f64;
    dlr_std__f32_mul_add: f32;
}

/// A float raised to an `i32` power, as `powi`.
macro_rules! float_powi {
    ($($name:ident: $ty:ty;)*) => {$(
        #[no_mangle]
        pub unsafe extern "C-unwind" fn $name(
            _rt: LocalRtHandle,
            x_ptr: &$ty, _x_td: &rtdt::TyDesc,
            n_ptr: &i32, _n_td: &rtdt::TyDesc,
            out: &mut MaybeUninit<$ty>, _out_td: &rtdt::TyDesc,
        ) -> u8 {
            out.write(x_ptr.powi(*n_ptr));
            OK
        }
    )*};
}

float_powi! {
    dlr_std__f64_powi: f64;
    dlr_std__f32_powi: f32;
}

// --- Conversion between the integers and the floats ---
//
// A bigint travels as decimal text in both directions. The digits are exact
// either way, so the only rounding is the one the float itself imposes, and
// an integer too large to represent parses as infinity, which is the case
// these report as none.

/// Convert a bigint to the nearest `f64`, or none if it is out of range.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f64_from_int(
    _rt: LocalRtHandle,
    n_ptr: &rtdt::Int, _n_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let text = unsafe { rider_helpers::int_to_string(n_ptr) };
    match text.parse::<f64>() {
        Ok(value) if value.is_finite() => unsafe { rider_helpers::write_option_some(out, value) },
        _ => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

/// Convert a bigint to the nearest `f32`, or none if it is out of range.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__f32_from_int(
    _rt: LocalRtHandle,
    n_ptr: &rtdt::Int, _n_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let text = unsafe { rider_helpers::int_to_string(n_ptr) };
    match text.parse::<f32>() {
        Ok(value) if value.is_finite() => unsafe { rider_helpers::write_option_some(out, value) },
        _ => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

// --- Conversion from the integers to the fixed-width integers ---

/// Convert a bigint to a `u64`, or none if it is out of range.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__int_to_u64(
    _rt: LocalRtHandle,
    n_ptr: &rtdt::Int, _n_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let n = unsafe { n_ptr.to_i128() };
    match n.and_then(|n| u64::try_from(n).ok()) {
        Some(value) => unsafe { rider_helpers::write_option_some(out, value) },
        None => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

/// Convert a bigint to an `i64`, or none if it is out of range.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__int_to_i64(
    _rt: LocalRtHandle,
    n_ptr: &rtdt::Int, _n_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let n = unsafe { n_ptr.to_i128() };
    match n.and_then(|n| i64::try_from(n).ok()) {
        Some(value) => unsafe { rider_helpers::write_option_some(out, value) },
        None => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

/// The low 64 bits of a bigint in two's complement, as a `u64`.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__int_low_bits_u64(
    _rt: LocalRtHandle,
    n_ptr: &rtdt::Int, _n_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<u64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let bits = unsafe { n_ptr.low_u64() };
    out.write(bits);
    OK
}

/// The low 64 bits of a bigint in two's complement, as an `i64`.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__int_low_bits_i64(
    _rt: LocalRtHandle,
    n_ptr: &rtdt::Int, _n_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<i64>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let bits = unsafe { n_ptr.low_u64() };
    out.write(bits as i64);
    OK
}

/// The decimal digits of a float's integer part, truncated toward zero.
///
/// `None` for a value with no integer part to name, which is a nan or an
/// infinity. Every finite float is an exact decimal, so no digits are lost.
fn truncated_digits(value: f64) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let truncated = value.trunc();
    if truncated == 0.0 {
        // Covers -0.0, which would otherwise print as "-0".
        Some("0".to_string())
    } else {
        Some(format!("{truncated:.0}"))
    }
}

/// Convert an `f64` to a bigint, truncating toward zero.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__int_from_f64(
    rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    match truncated_digits(x) {
        Some(digits) => unsafe { rider_helpers::write_option_int_from_str(rt, out, &digits) as u8 },
        None => {
            unsafe { rider_helpers::write_option_none(out) };
            OK
        }
    }
}

/// Convert an `f32` to a bigint, truncating toward zero.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__int_from_f32(
    rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    match truncated_digits(x as f64) {
        Some(digits) => unsafe { rider_helpers::write_option_int_from_str(rt, out, &digits) as u8 },
        None => {
            unsafe { rider_helpers::write_option_none(out) };
            OK
        }
    }
}

// --- Bits and logarithms of bigints ---
//
// An int is a sign and a magnitude, but its bitwise operations are defined as
// on two's complement with the sign bit extended forever, which is what makes
// `bitand(-1, x)` be `x` and `shift_right` a floor division. So the operands
// are put in two's complement, one limb wider than the wider of them to hold
// the sign, and the result is taken back out of it.

/// The limbs of `n` in two's complement, sign-extended to `len` limbs.
///
/// # Safety
///
/// `n` must be an int the runtime made, of at most `len - 1` limbs.
unsafe fn twos_complement(n: &rtdt::Int, len: usize) -> Vec<u32> {
    let magnitude = unsafe { n.limbs() };
    let mut limbs = vec![0; len];
    limbs[..magnitude.len()].copy_from_slice(magnitude);
    if n.size_and_sign < 0 {
        negate_limbs(&mut limbs);
    }
    limbs
}

/// Negate two's complement limbs in place: invert and add one.
fn negate_limbs(limbs: &mut [u32]) {
    let mut carry = true;
    for limb in limbs {
        let (sum, overflow) = (!*limb).overflowing_add(carry as u32);
        *limb = sum;
        carry = overflow;
    }
}

/// Write a result given in two's complement, its top bit its sign.
///
/// # Safety
///
/// `rt` must be a live runtime handle and `out` the result of a native
/// returning `int`.
unsafe fn write_twos_complement(
    rt: LocalRtHandle,
    mut limbs: Vec<u32>,
    out: &mut MaybeUninit<rtdt::Int>, out_td: &rtdt::TyDesc,
) -> u8 {
    let negative = limbs.last().is_some_and(|&top| top >> 31 == 1);
    if negative {
        negate_limbs(&mut limbs);
    }
    unsafe { write_int_result(rt, &limbs, negative, out, out_td) }
}

/// Write an int of the given magnitude, high zero limbs and all.
///
/// # Safety
///
/// `rt` must be a live runtime handle and `out` the result of a native
/// returning `int`.
unsafe fn write_int_result(
    rt: LocalRtHandle,
    magnitude: &[u32],
    negative: bool,
    out: &mut MaybeUninit<rtdt::Int>, out_td: &rtdt::TyDesc,
) -> u8 {
    let len = magnitude.iter().rposition(|&limb| limb != 0).map_or(0, |top| top + 1);
    let Ok(count) = u32::try_from(len) else {
        return unsafe { int_too_large(rt) };
    };
    unsafe {
        datalove_rti::call::dtlv_rti_int_from_limbs(
            rt, magnitude.as_ptr(), count, negative && len > 0, rtdt::AnyOut::from_uninit(out), out_td,
        ) as u8
    }
}

/// Fail the call for a result with more limbs than an int can be made of.
///
/// # Safety
///
/// `rt` must be a live runtime handle.
unsafe fn int_too_large(rt: LocalRtHandle) -> u8 {
    let message = "the result is larger than an int can hold";
    unsafe { datalove_rti::call::dtlv_rti_fail(rt, message.as_ptr(), message.len()) as u8 }
}

/// A bitwise operation on two bigints, through two's complement.
macro_rules! int_bitwise {
    ($($name:ident => $op:expr;)*) => {$(
        #[no_mangle]
        pub unsafe extern "C-unwind" fn $name(
            rt: LocalRtHandle,
            a_ptr: &rtdt::Int, _a_td: &rtdt::TyDesc,
            b_ptr: &rtdt::Int, _b_td: &rtdt::TyDesc,
            out: &mut MaybeUninit<rtdt::Int>, out_td: &rtdt::TyDesc,
        ) -> u8 {
            let op: fn(u32, u32) -> u32 = $op;
            let len = unsafe { a_ptr.limbs().len().max(b_ptr.limbs().len()) } + 1;
            let a = unsafe { twos_complement(a_ptr, len) };
            let b = unsafe { twos_complement(b_ptr, len) };
            let limbs = a.iter().zip(&b).map(|(&x, &y)| op(x, y)).collect();
            unsafe { write_twos_complement(rt, limbs, out, out_td) }
        }
    )*};
}

int_bitwise! {
    dlr_std__int_bitand => |x, y| x & y;
    dlr_std__int_bitor => |x, y| x | y;
    dlr_std__int_bitxor => |x, y| x ^ y;
}

/// The bigint times two to the power of `n`.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__int_shift_left(
    rt: LocalRtHandle,
    a_ptr: &rtdt::Int, _a_td: &rtdt::TyDesc,
    n_ptr: &rtdt::Index, _n_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::Int>, out_td: &rtdt::TyDesc,
) -> u8 {
    let magnitude = unsafe { a_ptr.limbs() };
    if magnitude.is_empty() {
        return unsafe { write_int_result(rt, &[], false, out, out_td) };
    }
    let n = n_ptr.as_usize();
    let (whole, bits) = (n / 32, n % 32);
    let len = whole + magnitude.len() + 1;
    if len > rtdt::Int::MAX_LIMBS || u32::try_from(len).is_err() {
        return unsafe { int_too_large(rt) };
    }
    let mut limbs = vec![0; len];
    for (i, &limb) in magnitude.iter().enumerate() {
        let wide = (limb as u64) << bits;
        limbs[whole + i] |= wide as u32;
        limbs[whole + i + 1] |= (wide >> 32) as u32;
    }
    unsafe { write_int_result(rt, &limbs, a_ptr.size_and_sign < 0, out, out_td) }
}

/// The bigint divided by two to the power of `n`, rounded down, which is an
/// arithmetic shift of its two's complement.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__int_shift_right(
    rt: LocalRtHandle,
    a_ptr: &rtdt::Int, _a_td: &rtdt::TyDesc,
    n_ptr: &rtdt::Index, _n_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::Int>, out_td: &rtdt::TyDesc,
) -> u8 {
    let magnitude = unsafe { a_ptr.limbs() };
    let negative = a_ptr.size_and_sign < 0;
    let n = n_ptr.as_usize();
    let (whole, bits) = (n / 32, n % 32);
    if whole >= magnitude.len() {
        let limbs: &[u32] = if negative { &[1] } else { &[] };
        return unsafe { write_int_result(rt, limbs, negative, out, out_td) };
    }
    // A negative value rounds down, away from zero, so its magnitude rounds
    // up: one more if any bit shifted out was set.
    let dropped = magnitude[..whole].iter().any(|&limb| limb != 0)
        || magnitude[whole] & ((1u64 << bits) - 1) as u32 != 0;
    let mut limbs: Vec<u32> = (whole..magnitude.len())
        .map(|i| {
            let high = magnitude.get(i + 1).copied().unwrap_or(0) as u64;
            (((high << 32) | magnitude[i] as u64) >> bits) as u32
        })
        .collect();
    limbs.push(0);
    if negative && dropped {
        for limb in &mut limbs {
            let (sum, overflow) = limb.overflowing_add(1);
            *limb = sum;
            if !overflow {
                break;
            }
        }
    }
    unsafe { write_int_result(rt, &limbs, negative, out, out_td) }
}

/// The number of bits in the bigint's magnitude, zero for zero.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__int_bit_length(
    rt: LocalRtHandle,
    a_ptr: &rtdt::Int, _a_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::Index>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let magnitude = unsafe { a_ptr.limbs() };
    let bits = match magnitude.last() {
        Some(&top) => (magnitude.len() as u64 - 1) * 32 + (32 - top.leading_zeros()) as u64,
        None => 0,
    };
    let Ok(bits) = rtdt::IndexRepr::try_from(bits) else {
        let message = format!("{bits} bits is more than an index can count");
        return unsafe { datalove_rti::call::dtlv_rti_fail(rt, message.as_ptr(), message.len()) as u8 };
    };
    out.write(rtdt::Index::new(bits));
    OK
}

/// The number of decimal digits in the bigint's magnitude, less one, which
/// for a positive value is its base-ten logarithm rounded down.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__int_decimal_digits_less_one(
    rt: LocalRtHandle,
    a_ptr: &rtdt::Int, _a_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::Index>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let digits = unsafe { a_ptr.to_decimal_string() };
    let count = digits.trim_start_matches('-').len() - 1;
    match unsafe { rider_helpers::index_len(rt, count, "decimal digits") } {
        Ok(count) => {
            out.write(rtdt::Index::new(count));
            OK
        }
        Err(status) => status as u8,
    }
}

// --- Float formatting and parsing ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_from_f64(
    rt: LocalRtHandle,
    x_ptr: &f64, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    unsafe { write_string_result(rt, out, out_td, &x.to_string()) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_from_f32(
    rt: LocalRtHandle,
    x_ptr: &f32, _x_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<rtdt::String>, out_td: &rtdt::TyDesc,
) -> u8 {
    let x = *x_ptr;
    unsafe { write_string_result(rt, out, out_td, &x.to_string()) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__string_parse_f64(
    _rt: LocalRtHandle,
    s_ptr: &rtdt::String, _s_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    let s = s_ptr.as_str();
    match s.parse::<f64>() {
        Ok(val) => unsafe { rider_helpers::write_option_some(out, val) },
        Err(_) => unsafe { rider_helpers::write_option_none(out) },
    }
    OK
}

// One-operand operations on a type parameter bounded to `float`. Each is the
// same shim: the runtime reads the width off the descriptor, because the one
// compiled body of a generic cannot hold the instruction for both.

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_abs(
    rt: LocalRtHandle,
    x: rtdt::AnyOwned<'_>, x_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_unop(
            rt, 0, x.as_ref(), x_td,
            out, out_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_sqrt(
    rt: LocalRtHandle,
    x: rtdt::AnyOwned<'_>, x_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_unop(
            rt, 1, x.as_ref(), x_td,
            out, out_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_floor(
    rt: LocalRtHandle,
    x: rtdt::AnyOwned<'_>, x_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_unop(
            rt, 2, x.as_ref(), x_td,
            out, out_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_ceil(
    rt: LocalRtHandle,
    x: rtdt::AnyOwned<'_>, x_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_unop(
            rt, 3, x.as_ref(), x_td,
            out, out_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_round(
    rt: LocalRtHandle,
    x: rtdt::AnyOwned<'_>, x_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_unop(
            rt, 4, x.as_ref(), x_td,
            out, out_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_trunc(
    rt: LocalRtHandle,
    x: rtdt::AnyOwned<'_>, x_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_unop(
            rt, 5, x.as_ref(), x_td,
            out, out_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_fract(
    rt: LocalRtHandle,
    x: rtdt::AnyOwned<'_>, x_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_unop(
            rt, 6, x.as_ref(), x_td,
            out, out_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_recip(
    rt: LocalRtHandle,
    x: rtdt::AnyOwned<'_>, x_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_unop(
            rt, 7, x.as_ref(), x_td,
            out, out_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_signum(
    rt: LocalRtHandle,
    x: rtdt::AnyOwned<'_>, x_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_unop(
            rt, 8, x.as_ref(), x_td,
            out, out_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_neg(
    rt: LocalRtHandle,
    x: rtdt::AnyOwned<'_>, x_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_unop(
            rt, 9, x.as_ref(), x_td,
            out, out_td,
        );
        OK
    }
}

// Constants of a type parameter bounded to `fixedint`. The type parameter
// appears only in the return, so no argument brings its descriptor and the
// call site hands one over after the out parameter.

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__fixedint_zero(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_const(
            rt, 0, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__fixedint_one(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_const(
            rt, 1, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__fixedint_min_value(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_const(
            rt, 2, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__fixedint_max_value(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_const(
            rt, 3, out, out_td,
            value_td,
        );
        OK
    }
}

/// The total order every value has, as a three-way comparison.
///
/// The operands are borrowed, each with its own descriptor.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__ord_compare(
    rt: LocalRtHandle,
    a: rtdt::AnyRef<'_>, a_td: &rtdt::TyDesc,
    b: rtdt::AnyRef<'_>, b_td: &rtdt::TyDesc,
    out: &mut MaybeUninit<i8>, _out_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        let ordering = datalove_rti::call::dtlv_rti_cmp_total_local(
            rt,
            a, a_td,
            b, b_td,
        );
        let answer: i8 = match ordering {
            datalove_rti::RtOrdering::Less => -1,
            datalove_rti::RtOrdering::Equal => 0,
            datalove_rti::RtOrdering::Greater => 1,
            // The two descriptors disagreed, which a call site binding one
            // type parameter cannot arrange.
            datalove_rti::RtOrdering::Error => return 2,
        };
        out.write(answer);
    }
    OK
}

// Constants of a type parameter bounded to `float`. Each takes its width from
// the descriptor the call site hands over, the type parameter appearing only
// in the return.

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_zero(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_float_const(
            rt, 0, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_one(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_float_const(
            rt, 1, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_nan(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_float_const(
            rt, 2, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_infinity(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_float_const(
            rt, 3, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_neg_infinity(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_float_const(
            rt, 4, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_min_value(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_float_const(
            rt, 5, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_max_value(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_float_const(
            rt, 6, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_min_positive(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_float_const(
            rt, 7, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_epsilon(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_float_const(
            rt, 8, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_pi(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_float_const(
            rt, 9, out, out_td,
            value_td,
        );
        OK
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__float_e(
    rt: LocalRtHandle,
    out: rtdt::AnyOut<'_>, out_td: &rtdt::TyDesc,
    value_td: &rtdt::TyDesc,
) -> u8 {
    unsafe {
        datalove_rti::call::dtlv_rti_dyn_float_const(
            rt, 10, out, out_td,
            value_td,
        );
        OK
    }
}

// --- Moving values in and out of places ---
//
// Generic over the type moved, whose size is read off the descriptor. The
// value's bytes are the value: whatever it owns comes along with them, so a
// move is a copy of the bytes and a forgetting of where they were.

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__mem_replace(
    _rt: LocalRtHandle,
    dest_ptr: rtdt::AnyMut<'_>, dest_td: &rtdt::TyDesc,
    src_ptr: rtdt::AnyOwned<'_>, _src_td: &rtdt::TyDesc,
    out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    // The caller gave `src` up, so its bytes move into `dest` and are not
    // destroyed there. Its slot is not written, since a copy value handed over
    // at a type parameter may still be the caller's.
    unsafe {
        let size = dest_td.size as usize;
        rtdt::bytes::copy_value(dest_ptr.as_ptr(), out.as_ptr(), size);
        rtdt::bytes::copy_value(src_ptr.as_ptr(), dest_ptr.as_ptr(), size);
    }
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__mem_swap(
    _rt: LocalRtHandle,
    a_ptr: rtdt::AnyMut<'_>, a_td: &rtdt::TyDesc,
    b_ptr: rtdt::AnyMut<'_>, _b_td: &rtdt::TyDesc,
    _out: rtdt::AnyOut<'_>, _out_td: &rtdt::TyDesc,
) -> u8 {
    // The two cannot overlap: two `mut` arguments rooted at one binding are
    // refused (O010).
    unsafe {
        let size = a_td.size as usize;
        rtdt::bytes::swap_value(a_ptr.as_ptr(), b_ptr.as_ptr(), size);
    }
    OK
}
