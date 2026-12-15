//! A B-tree node's entries: its keys, the keys' prefixes where it keeps them,
//! and, in a leaf, their values, kept in parallel arrays.
//!
//! Every move of a key within a node or between nodes, and every key written
//! into a node from outside it, goes through here, and the arrays are not
//! reachable otherwise. A node whose keys are strings keeps eight bytes of
//! each beside it, `rtdt::string_prefix`, for a search to compare in line
//! (`rtdt::layout::NodeKeys::Prefixed`), and here is the one place they are made and
//! moved. They are the bytes after the node's `skip`, which its keys all
//! share; a key moved between nodes of different skips has its prefix made
//! again, and `set_skip` makes all of a node's again when its skip changes.
//! Reading a key or a value, or writing a value in place, takes a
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
    node: *mut MapNode,
    keys: *mut u8,
    values: *mut u8,
    /// The keys' prefixes, or null in a node that keeps none. A node keeps
    /// them only where its keys are `rtdt::String`s.
    prefixes: *mut u64,
    /// The node's `skip`, read when this was made; 0 in a node without
    /// prefixes.
    skip: usize,
    key_size: usize,
    value_size: usize,
    /// How many keys the node has room for.
    capacity: usize,
}

impl Entries {
    /// A leaf's keys and values.
    #[inline]
    pub(crate) unsafe fn leaf(node: *mut MapNode, ty: MapTy) -> Entries {
        let base = node as *mut u8;
        unsafe {
            let prefixes = prefixes_at(base, ty.leaf.prefixes_offset);
            Entries {
                node,
                keys: base.add(ty.leaf.keys_offset as usize),
                values: base.add(ty.leaf.values_offset as usize),
                prefixes,
                skip: skip_of(node, prefixes),
                key_size: ty.key.size() as usize,
                value_size: ty.value.size() as usize,
                capacity: ty.leaf.capacity as usize,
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
            let skip = skip_of(node, prefixes);
            Entries { node, keys, values: keys, prefixes, skip, key_size: ty.key.size() as usize, value_size: 0, capacity: ty.internal.capacity as usize }
        }
    }

    /// The first of the keys, which are `key_size` apart.
    #[inline]
    pub(crate) fn keys(&self) -> *mut u8 {
        self.keys
    }

    /// How many keys the node has room for.
    #[inline]
    pub(crate) fn capacity(&self) -> usize {
        self.capacity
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

    /// How many bytes of each key the prefixes pass over.
    #[inline]
    pub(crate) fn skip(&self) -> usize {
        self.skip
    }

    /// Whether the node keeps prefixes of its keys.
    #[inline]
    pub(crate) fn prefixed(&self) -> bool {
        !self.prefixes.is_null()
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
            if self.prefixed() {
                if self.skip == dst.skip {
                    std::ptr::copy_nonoverlapping(self.prefixes.add(from), dst.prefixes.add(to), n);
                } else {
                    for i in to..to + n {
                        dst.make_prefix(i);
                    }
                }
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
    /// new one of the same kind given the same skip.
    pub(crate) unsafe fn clone_from(&self, rt: &mut RtLocal, src: Entries, n: usize, ty: MapTy) -> RtResult {
        debug_assert_eq!(self.skip, src.skip, "a clone of a node has its skip");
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

    /// Make `skip` the node's, and the prefixes of its first `len` keys
    /// again if it changes, giving the node's entries as they are after.
    ///
    /// Every key the node holds, and every key moved into it after, has to
    /// share its first `skip` bytes with the rest, as all keys between the
    /// separators on either side of the node do (`rtdt::common_prefix_len`
    /// of the two). A node whose keys go on being between those separators
    /// can keep a smaller skip, at the price of prefixes that tie more.
    #[must_use]
    pub(crate) unsafe fn set_skip(self, skip: usize, len: usize) -> Entries {
        if !self.prefixed() || skip == self.skip {
            return self;
        }
        let entries = Entries { skip, ..self };
        unsafe {
            (*self.node).skip = skip as u16;
            for i in 0..len {
                entries.make_prefix(i);
            }
        }
        entries
    }

    /// Write the prefix of the key in slot `i`, in a node that keeps them.
    #[inline]
    unsafe fn make_prefix(&self, i: usize) {
        if self.prefixed() {
            unsafe { *self.prefixes.add(i) = (*(self.key(i) as *const rtdt::String)).prefix_after(self.skip) };
        }
    }
}

/// A node's skip, where it keeps prefixes, and otherwise 0.
#[inline]
unsafe fn skip_of(node: *mut MapNode, prefixes: *mut u64) -> usize {
    if prefixes.is_null() { 0 } else { unsafe { (*node).skip as usize } }
}

/// A node's prefixes at `offset` from `base`, or null where the offset is 0
/// and the node keeps none.
#[inline]
unsafe fn prefixes_at(base: *mut u8, offset: u32) -> *mut u64 {
    if offset == 0 { std::ptr::null_mut() } else { unsafe { base.add(offset as usize) as *mut u64 } }
}
