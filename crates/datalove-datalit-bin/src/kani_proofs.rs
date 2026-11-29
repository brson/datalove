//! Bounded proofs of the ordered encodings under Kani; see botdocs/kani.md.
//!
//! The format's claim is that its encodings compare with `memcmp` as their
//! values do, and that each value has one encoding, which the reader alone
//! accepts. These prove it of the varint, the escaped bytes of a string, and
//! a float's bits: for every value up to each harness's bound, the encodings
//! order as the values, reading undoes writing, and whatever bytes the
//! reader accepts are what writing the value read would write. An `int`'s
//! are not here: at a magnitude of one limb CBMC ran out of memory on 16 GB.

use super::*;
use crate::read::read_escaped;
use datalove_rtdt::ordered::write_escaped;

// Each output is given its full capacity first: growing it would bring the
// allocator's reallocation into the formula.

fn varint(v: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(9);
    write_varint(&mut out, v);
    out
}

fn escaped(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 * bytes.len() + 2);
    write_escaped(&mut out, bytes);
    out
}

/// Any bytes, up to `N` of them.
fn any_bytes<const N: usize>() -> ([u8; N], usize) {
    let bytes: [u8; N] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= N);
    (bytes, len)
}

/// Every pair of `u64`s. An encoding is at most nine bytes, and comparing two
/// takes a step past the shorter.
#[kani::proof]
#[kani::unwind(11)]
fn varints_order_as_their_values() {
    let (a, b): (u64, u64) = (kani::any(), kani::any());
    assert_eq!(varint(a).cmp(&varint(b)), a.cmp(&b));
}

/// Every `u64` is read back from its encoding, all of it.
#[kani::proof]
#[kani::unwind(11)]
fn a_varint_reads_back() {
    let v: u64 = kani::any();
    let bytes = varint(v);
    let mut r = Reader::new(&bytes);
    assert_eq!(read_varint(&mut r).ok(), Some(v));
    assert_eq!(r.pos(), bytes.len());
}

/// Any input up to nine bytes, the longest encoding: what the reader accepts
/// is the encoding of what it reads, so an encoding that is not minimal is
/// refused.
#[kani::proof]
#[kani::unwind(11)]
fn only_a_minimal_varint_is_read() {
    let (bytes, len) = any_bytes::<9>();
    let mut r = Reader::new(&bytes[..len]);
    if let Ok(v) = read_varint(&mut r) {
        assert_eq!(&bytes[..r.pos()], &varint(v)[..]);
    }
}

/// Every pair of byte strings up to two bytes, zero bytes among them: the
/// escaping of `00` and the terminator are where order could go wrong, and
/// two bytes reach a zero before and after another byte, and the empty
/// string before both. Three ran CBMC out of memory on 16 GB.
#[kani::proof]
#[kani::unwind(7)]
fn escaped_bytes_order_as_the_bytes() {
    let (a, la) = any_bytes::<2>();
    let (b, lb) = any_bytes::<2>();
    let (ea, eb) = (escaped(&a[..la]), escaped(&b[..lb]));
    assert_eq!(ea.cmp(&eb), a[..la].cmp(&b[..lb]));
    // No encoding begins another, so one followed by more never sorts as
    // a longer one would.
    if eb.starts_with(&ea) {
        assert_eq!(&a[..la], &b[..lb]);
    }
}

/// Every byte string up to two bytes is read back from its escaping, all of
/// it.
#[kani::proof]
#[kani::unwind(7)]
fn escaped_bytes_read_back() {
    let (a, la) = any_bytes::<2>();
    let bytes = escaped(&a[..la]);
    let mut r = Reader::new(&bytes);
    let mut read = Vec::with_capacity(2);
    assert!(read_escaped(&mut r, &mut read).is_ok());
    assert_eq!(&read[..], &a[..la]);
    assert_eq!(r.pos(), bytes.len());
}

/// Any input up to six bytes, the escaping of two zeros: what the reader
/// accepts is the escaping of what it reads.
#[kani::proof]
#[kani::unwind(7)]
fn only_canonical_escaped_bytes_are_read() {
    let (input, len) = any_bytes::<6>();
    let mut r = Reader::new(&input[..len]);
    let mut read = Vec::with_capacity(6);
    if read_escaped(&mut r, &mut read).is_ok() {
        assert_eq!(&input[..r.pos()], &escaped(&read)[..]);
    }
}




/// Every pair of `f32`s, NaNs of either sign and every payload among them:
/// their encodings order as `total_cmp` does, and each is read back.
#[kani::proof]
fn f32_keys_order_as_total_cmp() {
    let (a, b): (u32, u32) = (kani::any(), kani::any());
    assert_eq!(f32_key(a).cmp(&f32_key(b)), f32::from_bits(a).total_cmp(&f32::from_bits(b)));
    assert_eq!(f32_from_key(f32_key(a)), a);
}

/// [`f32_keys_order_as_total_cmp`] for every pair of `f64`s.
#[kani::proof]
fn f64_keys_order_as_total_cmp() {
    let (a, b): (u64, u64) = (kani::any(), kani::any());
    assert_eq!(f64_key(a).cmp(&f64_key(b)), f64::from_bits(a).total_cmp(&f64::from_bits(b)));
    assert_eq!(f64_from_key(f64_key(a)), a);
}
