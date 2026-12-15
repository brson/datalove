//! Counting the keys of a node less than a probe, for the keys
//! `rtdt::layout::NodeKeys::Lanes` lays out: integers of four or eight bytes.
//!
//! A search in order compares a key at a time and stops at the first not
//! less than the probe, a branch that goes the other way once a node, at a
//! place no predictor can learn. Counting the keys less than the probe finds
//! the same place without it.
//!
//! Four-byte keys are counted four at a time with SSE2, which x86-64 always
//! has, over every slot of the node, whether it holds a key or not, the slots
//! past the node's length masked off. The loop runs as many times in every
//! node of a kind, and nothing in it depends on the keys. The layout makes a
//! node's keys a whole number of `rtdt::NODE_LANE_BYTES` vectors, and the
//! runtime zeroes them when it allocates the node, so every slot read is the
//! node's own and written.
//!
//! Eight-byte keys are counted a key at a time, without branches, up to the
//! node's length, as four-byte keys are on other targets. SSE2 has no 64-bit
//! comparison, and one made of 32-bit ones, two keys a vector, ran twice the
//! instructions of the search it replaced and saved no cycles; counting a key
//! at a time saved 7% to 10% of them (December 2026).

use datalove_rtdt as rtdt;

/// A key a node compares in lanes.
pub(crate) trait LaneKey: Copy + Ord {
    /// How many keys a vector holds.
    const LANES: usize = rtdt::NODE_LANE_BYTES as usize / size_of::<Self>();

    /// How many of the first `len` of `keys` are less than `key`. The first
    /// `slots`, a whole number of vectors, may all be read.
    unsafe fn count_less(keys: *const Self, slots: usize, len: usize, key: Self) -> usize;
}

macro_rules! lane_key_32 {
    ($t:ty, $signed:literal) => {
        impl LaneKey for $t {
            #[inline(always)]
            unsafe fn count_less(keys: *const $t, slots: usize, len: usize, key: $t) -> usize {
                debug_assert!(len <= slots && slots % Self::LANES == 0);
                unsafe {
                    #[cfg(target_arch = "x86_64")]
                    {
                        sse2::count_less_32(keys as *const u8, slots, len, key as i32, $signed)
                    }
                    #[cfg(not(target_arch = "x86_64"))]
                    {
                        count_less_scalar(keys, len, key)
                    }
                }
            }
        }
    };
}

lane_key_32!(u32, false);
lane_key_32!(i32, true);

impl LaneKey for u64 {
    #[inline(always)]
    unsafe fn count_less(keys: *const u64, _slots: usize, len: usize, key: u64) -> usize {
        unsafe { count_less_scalar(keys, len, key) }
    }
}

impl LaneKey for i64 {
    #[inline(always)]
    unsafe fn count_less(keys: *const i64, _slots: usize, len: usize, key: i64) -> usize {
        unsafe { count_less_scalar(keys, len, key) }
    }
}

/// `LaneKey::count_less` a key at a time, without branches.
#[inline(always)]
unsafe fn count_less_scalar<T: Ord + Copy>(keys: *const T, len: usize, key: T) -> usize {
    unsafe { (0..len).map(|i| usize::from(*keys.add(i) < key)).sum() }
}

#[cfg(target_arch = "x86_64")]
mod sse2 {
    use std::arch::x86_64::*;

    /// The four lanes' sum.
    #[inline(always)]
    unsafe fn sum32(v: __m128i) -> usize {
        unsafe {
            let v = _mm_add_epi32(v, _mm_shuffle_epi32(v, 0b01_00_11_10));
            let v = _mm_add_epi32(v, _mm_shuffle_epi32(v, 0b10_11_00_01));
            _mm_cvtsi128_si32(v) as usize
        }
    }

    /// Four 32-bit keys a compare. SSE2 compares signed; an unsigned key is
    /// compared with its top bit flipped, which orders it as a signed one.
    #[inline(always)]
    pub(super) unsafe fn count_less_32(keys: *const u8, slots: usize, len: usize, key: i32, signed: bool) -> usize {
        unsafe {
            let flip = _mm_set1_epi32(if signed { 0 } else { i32::MIN });
            let probe = _mm_xor_si128(_mm_set1_epi32(key), flip);
            let len = _mm_set1_epi32(len as i32);
            let mut slot = _mm_setr_epi32(0, 1, 2, 3);
            let mut count = _mm_setzero_si128();
            for at in (0..slots).step_by(4) {
                let keys = _mm_xor_si128(_mm_loadu_si128(keys.add(at * 4) as *const __m128i), flip);
                let less = _mm_and_si128(_mm_cmpgt_epi32(probe, keys), _mm_cmpgt_epi32(len, slot));
                // A lane that is less is all ones, -1.
                count = _mm_sub_epi32(count, less);
                slot = _mm_add_epi32(slot, _mm_set1_epi32(4));
            }
            sum32(count)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic stream of numbers.
    struct Xorshift(u64);

    impl Xorshift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    /// Every count agrees with one a key at a time: nodes of every length up
    /// to the most slots a node has, sorted keys with runs of equal ones and
    /// the type's extremes, other values in the slots past the length, and
    /// probes at, between and beyond the keys.
    fn agrees<T: LaneKey + std::fmt::Debug>(from: impl Fn(u64) -> T, extremes: [T; 4]) {
        let mut rng = Xorshift(0x9e3779b97f4a7c15);
        let slots = (rtdt::NODE_MAX_CAPACITY as usize).next_multiple_of(T::LANES);
        for len in 0..=slots {
            for _ in 0..if cfg!(miri) { 2 } else { 200 } {
                let narrow = rng.next() % 2 == 0;
                let mut any = || {
                    let x = rng.next();
                    if narrow { from(x % 8) } else if x % 5 == 0 { extremes[(x >> 8) as usize % 4] } else { from(x) }
                };
                let mut keys: Vec<T> = (0..slots).map(|_| any()).collect();
                keys[..len].sort();
                let probes: Vec<T> = keys.iter().copied().chain(extremes).chain((0..8).map(|_| any())).collect();
                for key in probes {
                    let lanes = unsafe { T::count_less(keys.as_ptr(), slots, len, key) };
                    let scalar = unsafe { count_less_scalar(keys.as_ptr(), len, key) };
                    assert_eq!(lanes, scalar, "{key:?} in {:?}", &keys[..len]);
                }
            }
        }
    }

    /// The runtime searches in lanes exactly the keys the layout pads for it,
    /// whose nodes it may read past their capacity to the next whole vector.
    #[test]
    fn lanes_are_the_layouts() {
        for tag in (0..=u8::MAX).filter_map(rtdt::TyTag::from_u8) {
            let tydesc = rtdt::TyDesc {
                type_tag: tag,
                flags: 0,
                size: 0,
                align: 1,
                type_info: rtdt::TyInfo { nothing: rtdt::TyInfoNothing { unused: 0 } },
            };
            let tydesc = rtdt::TyDescRef::from_ref(&tydesc);
            let layout = rtdt::layout::node_keys(tydesc) == rtdt::layout::NodeKeys::Lanes;
            assert_eq!(crate::c::impls::cmp::KeyOrd::of(tydesc).lanes(), layout, "{tag:?}");
        }
    }

    #[test]
    fn u32_counts_agree() {
        agrees(|x| x as u32, [0, 1, u32::MAX - 1, u32::MAX]);
    }

    #[test]
    fn i32_counts_agree() {
        agrees(|x| x as i32, [i32::MIN, -1, 0, i32::MAX]);
    }
}
