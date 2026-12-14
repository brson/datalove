//! A B-tree node's entries: its keys, the keys' prefixes where it keeps them,
//! and, in a leaf, their values, kept in parallel arrays.
//!
//! Every move of a key within a node or between nodes, and every key written
//! into a node from outside it, goes through here, and the arrays are not
//! reachable otherwise. A node whose keys are strings keeps the first bytes of
//! each beside it, `rtdt::string_prefix`, for a search to compare in line
//! (`rtdt::layout::key_prefixed`), and here is the one place they are made and
//! moved. Reading a key or a value, or writing a value in place, takes a
//! pointer to its slot. Children are not entries: an internal node has one
//! more of them than keys, and they move by their own counts.
//!
//! An internal node's entries have no values. Its value size is zero, so a
//! move copies none, and its value array is its key array, so the pointer a
//! copy of nothing is handed is valid.

use crate::c::impls::btreemap::MapTy;
use crate::c::impls::rt_local::{RtLocal, RtResult};
use datalove_rtdt as rtdt;
use datalove_rtdt::MapNode;

#[derive(Copy, Clone)]
pub(crate) struct Entries {
    keys: *mut u8,
    values: *mut u8,
    /// The keys' prefixes, or null in a node that keeps none. A node keeps
    /// them only where its keys are `rtdt::String`s.
    prefixes: *mut u64,
    key_size: usize,
    value_size: usize,
}

impl Entries {
    /// A leaf's keys and values.
    #[inline]
    pub(crate) unsafe fn leaf(node: *mut MapNode, ty: MapTy) -> Entries {
        let base = node as *mut u8;
        unsafe {
            Entries {
                keys: base.add(ty.leaf.keys_offset as usize),
                values: base.add(ty.leaf.values_offset as usize),
                prefixes: prefixes_at(base, ty.leaf.prefixes_offset),
                key_size: ty.key.size() as usize,
                value_size: ty.value.size() as usize,
            }
        }
    }

    /// An internal node's keys, its separators.
    #[inline]
    pub(crate) unsafe fn internal(node: *mut MapNode, ty: MapTy) -> Entries {
        let base = node as *mut u8;
        unsafe {
            let keys = base.add(ty.internal.keys_offset as usize);
            let prefixes = prefixes_at(base, ty.internal.prefixes_offset);
            Entries { keys, values: keys, prefixes, key_size: ty.key.size() as usize, value_size: 0 }
        }
    }

    /// The first of the keys, which are `key_size` apart.
    #[inline]
    pub(crate) fn keys(&self) -> *mut u8 {
        self.keys
    }

    /// The first of a leaf's values, which are `value_size` apart.
    #[inline]
    pub(crate) fn values(&self) -> *mut u8 {
        self.values
    }

    /// The first of the keys' prefixes, or null in a node that keeps none.
    #[inline]
    pub(crate) fn prefixes(&self) -> *const u64 {
        self.prefixes
    }

    #[inline]
    pub(crate) unsafe fn key(&self, i: usize) -> *mut u8 {
        unsafe { self.keys.add(i * self.key_size) }
    }

    #[inline]
    pub(crate) unsafe fn value(&self, i: usize) -> *mut u8 {
        unsafe { self.values.add(i * self.value_size) }
    }

    /// Move `n` entries from `from` to `to` within the node; the two runs
    /// may overlap.
    #[inline]
    pub(crate) unsafe fn shift(&self, from: usize, to: usize, n: usize) {
        unsafe {
            std::ptr::copy(self.key(from), self.key(to), n * self.key_size);
            std::ptr::copy(self.value(from), self.value(to), n * self.value_size);
            if !self.prefixes.is_null() {
                std::ptr::copy(self.prefixes.add(from), self.prefixes.add(to), n);
            }
        }
    }

    /// Move `n` entries from `from` here to `to` in `dst`, another node of
    /// the same kind or another place in this one that does not overlap.
    #[inline]
    pub(crate) unsafe fn move_to(&self, from: usize, dst: Entries, to: usize, n: usize) {
        unsafe {
            std::ptr::copy_nonoverlapping(self.key(from), dst.key(to), n * self.key_size);
            std::ptr::copy_nonoverlapping(self.value(from), dst.value(to), n * self.value_size);
            if !self.prefixes.is_null() {
                std::ptr::copy_nonoverlapping(self.prefixes.add(from), dst.prefixes.add(to), n);
            }
        }
    }

    /// Move a key and its value in from outside the node, into slot `i`.
    #[inline]
    pub(crate) unsafe fn put(&self, i: usize, key: *const u8, value: *const u8) {
        unsafe {
            std::ptr::copy_nonoverlapping(key, self.key(i), self.key_size);
            std::ptr::copy_nonoverlapping(value, self.value(i), self.value_size);
            self.make_prefix(i);
        }
    }

    /// Move a key in from outside the node, into slot `i`, which in a leaf
    /// leaves the value there as it is.
    #[inline]
    pub(crate) unsafe fn put_key(&self, i: usize, key: *const u8) {
        unsafe {
            std::ptr::copy_nonoverlapping(key, self.key(i), self.key_size);
            self.make_prefix(i);
        }
    }

    /// Clone the key at `src` into slot `i`, whose key has been destroyed or
    /// moved out.
    #[inline]
    pub(crate) unsafe fn clone_key_in(&self, rt: &mut RtLocal, i: usize, src: *const u8, key_ty: rtdt::TyDescRef) -> RtResult {
        unsafe {
            crate::c::impls::clone::clone_value(rt, src, key_ty.as_ref(), self.key(i))?;
            self.make_prefix(i);
            Ok(())
        }
    }

    /// Clone the first `n` entries of `src` into the start of this node, a
    /// new one of the same kind.
    pub(crate) unsafe fn clone_from(&self, rt: &mut RtLocal, src: Entries, n: usize, ty: MapTy) -> RtResult {
        unsafe {
            crate::c::impls::clone::clone_array(rt, src.keys, self.keys, n, ty.key)?;
            if self.value_size > 0 {
                crate::c::impls::clone::clone_array(rt, src.values, self.values, n, ty.value)?;
            }
            if !self.prefixes.is_null() {
                std::ptr::copy_nonoverlapping(src.prefixes, self.prefixes, n);
            }
            Ok(())
        }
    }

    /// Write the prefix of the key in slot `i`, in a node that keeps them.
    #[inline]
    unsafe fn make_prefix(&self, i: usize) {
        if !self.prefixes.is_null() {
            unsafe { *self.prefixes.add(i) = (*(self.key(i) as *const rtdt::String)).prefix() };
        }
    }
}

/// A node's prefixes at `offset` from `base`, or null where the offset is 0
/// and the node keeps none.
#[inline]
unsafe fn prefixes_at(base: *mut u8, offset: u32) -> *mut u64 {
    if offset == 0 { std::ptr::null_mut() } else { unsafe { base.add(offset as usize) as *mut u64 } }
}
