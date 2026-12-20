//! Moving one value's bytes when its size is known only at run time.
//!
//! A value of a type parameter is copied by the size its descriptor gives, and
//! a copy of a size the compiler cannot see is a call to libc's `memcpy`,
//! which for the few words most values are costs more than the copy. These
//! copy the common small sizes in fixed-size loads and stores, and leave the
//! rest to libc. They are for one value; a run of elements is better left to
//! `memcpy`, which is fast at sizes worth calling it for.

use std::mem::MaybeUninit;
use std::num::NonZero;
use std::ptr::{self, NonNull};
use std::sync::atomic::{compiler_fence, Ordering};

/// Where a value of no bytes is: the address `align`, with no provenance.
///
/// A value with no bytes is never read, written or freed through its
/// pointer, so the pointer needs no allocation behind it, only to be non-null
/// and aligned for the value's type, which is all a zero-sized access asks.
/// `NonNull::dangling` would serve only types of alignment one, being `u8`'s.
///
/// This is for a value standing alone. A collection's buffer is another
/// matter: its data pointer is null exactly when it has no capacity, and a
/// collection of zero-sized elements with any holds a block of no bytes from
/// the runtime's allocator.
///
/// Panics unless `align` is a power of two.
pub fn zero_sized(align: usize) -> NonNull<u8> {
    let align = NonZero::new(align)
        .filter(|align| align.is_power_of_two())
        .expect("an alignment is a power of two");
    NonNull::without_provenance(align)
}

/// Copy `size` bytes from `src` to `dst`, which may overlap.
///
/// # Safety
///
/// As for `ptr::copy::<u8>(src, dst, size)`.
#[inline(always)]
pub unsafe fn copy_value(src: *const u8, dst: *mut u8, size: usize) {
    match size {
        0 => {}
        1 => unsafe { dst.write(src.read()) },
        2 => unsafe { copy_fixed::<MaybeUninit<u16>>(src, dst) },
        4 => unsafe { copy_fixed::<MaybeUninit<u32>>(src, dst) },
        8 => unsafe { copy_words::<1>(src, dst) },
        16 => unsafe { copy_words::<2>(src, dst) },
        24 => unsafe { copy_words::<3>(src, dst) },
        32 => unsafe { copy_words::<4>(src, dst) },
        _ => unsafe { ptr::copy(src, dst, size) },
    }
}

/// Copy one `T` of bytes, which may be uninitialized.
#[inline(always)]
unsafe fn copy_fixed<T: Copy>(src: *const u8, dst: *mut u8) {
    unsafe { (dst as *mut T).write_unaligned((src as *const T).read_unaligned()) }
}

/// Copy `N` eight-byte words, reading all of them before writing any.
///
/// The words are `MaybeUninit`, not integers. A value's bytes may be a
/// pointer, and a load as an integer would drop its provenance, leaving a
/// copied string's buffer one the program may no longer free; or padding,
/// which may not be read as an integer at all. Miri reports both.
///
/// A word at a time, never a wider load. The value was most likely just
/// written, by compiled code that stores a word or less at a time, and a load
/// wider than the store that wrote its bytes cannot take them from that store
/// while it is still in flight: it waits for the store to reach the cache.
/// A 16-byte load of a value written as two words measured as a stall on
/// every push. Left alone, LLVM merges adjacent word copies into exactly that
/// load, which the fences between them prevent; they emit no instructions.
#[inline(always)]
unsafe fn copy_words<const N: usize>(src: *const u8, dst: *mut u8) {
    let mut words = [MaybeUninit::<u64>::uninit(); N];
    for (i, w) in words.iter_mut().enumerate() {
        *w = unsafe { (src as *const MaybeUninit<u64>).add(i).read_unaligned() };
        compiler_fence(Ordering::SeqCst);
    }
    for (i, w) in words.iter().enumerate() {
        unsafe { (dst as *mut MaybeUninit<u64>).add(i).write_unaligned(*w) };
        compiler_fence(Ordering::SeqCst);
    }
}

/// Exchange `size` bytes at `a` and `b`, which do not overlap.
///
/// # Safety
///
/// As for `ptr::swap_nonoverlapping::<u8>(a, b, size)`.
#[inline(always)]
pub unsafe fn swap_value(a: *mut u8, b: *mut u8, size: usize) {
    macro_rules! fixed {
        ($n:literal) => {
            unsafe { ptr::swap_nonoverlapping(a as *mut [u8; $n], b as *mut [u8; $n], 1) }
        };
    }
    match size {
        0 => {}
        1 => fixed!(1),
        2 => fixed!(2),
        4 => fixed!(4),
        8 => fixed!(8),
        12 => fixed!(12),
        16 => fixed!(16),
        24 => fixed!(24),
        32 => fixed!(32),
        _ => unsafe { ptr::swap_nonoverlapping(a, b, size) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_and_swap_every_size() {
        for size in 0..=40 {
            let a: Vec<u8> = (0..size as u8).collect();
            let b: Vec<u8> = (0..size as u8).map(|x| x ^ 0xA5).collect();
            let mut out = vec![0u8; size];
            unsafe { copy_value(a.as_ptr(), out.as_mut_ptr(), size) };
            assert_eq!(out, a);

            let (mut x, mut y) = (a.clone(), b.clone());
            unsafe { swap_value(x.as_mut_ptr(), y.as_mut_ptr(), size) };
            assert_eq!((x, y), (b, a));
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    //! Bounded proofs that the copies move exactly the bytes they say, for
    //! every size up to the largest fixed case and every overlap; see
    //! botdocs/kani.md.

    use super::*;

    /// A copy writes the source's bytes to the destination and nothing else,
    /// when the two overlap by any amount in either direction.
    ///
    /// The source is at `at` in a buffer and the destination at `to`, both
    /// anywhere a value of the size fits, so this covers the forward and
    /// backward overlaps the word copies read all their words before writing
    /// to survive.
    #[kani::proof]
    #[kani::unwind(65)]
    fn copy_value_copies_the_value() {
        let before: [u8; 64] = kani::any();
        let size: usize = kani::any();
        let at: usize = kani::any();
        let to: usize = kani::any();
        kani::assume(size <= 32 && at <= 64 - size && to <= 64 - size);
        let mut buf = before;
        let base = buf.as_mut_ptr();
        unsafe { copy_value(base.add(at) as *const u8, base.add(to), size) };
        for i in 0..64 {
            let expected = if i >= to && i < to + size { before[at + i - to] } else { before[i] };
            assert!(buf[i] == expected);
        }
    }

    /// The address of a value of no bytes is non-null and aligned, and a
    /// copy or a swap of no bytes through it is a valid access, for every
    /// alignment a descriptor can carry.
    #[kani::proof]
    fn zero_sized_is_aligned() {
        let align: usize = kani::any();
        kani::assume(align.is_power_of_two() && align <= 4096);
        let p = zero_sized(align).as_ptr();
        let q = zero_sized(align).as_ptr();
        assert!(!p.is_null());
        assert!(p.addr() & (align - 1) == 0);
        unsafe {
            copy_value(p, q, 0);
            ptr::copy_nonoverlapping(p as *const u8, q, 0);
            swap_value(p, q, 0);
            ptr::swap_nonoverlapping(p, q, 0);
        }
    }

    /// A swap exchanges the two values' bytes and leaves the rest alone.
    #[kani::proof]
    #[kani::unwind(41)]
    fn swap_value_swaps_the_values() {
        let a0: [u8; 40] = kani::any();
        let b0: [u8; 40] = kani::any();
        let size: usize = kani::any();
        kani::assume(size <= 40);
        let (mut a, mut b) = (a0, b0);
        unsafe { swap_value(a.as_mut_ptr(), b.as_mut_ptr(), size) };
        for i in 0..40 {
            let swapped = i < size;
            assert!(a[i] == if swapped { b0[i] } else { a0[i] });
            assert!(b[i] == if swapped { a0[i] } else { b0[i] });
        }
    }
}
