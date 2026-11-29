//! Decoding a type takes time linear in its encoding, however its recursive
//! types nest and however wide it is.
//!
//! Each test encodes a type that work quadratic or exponential in it would
//! take minutes over, and checks it decodes well inside a bound.

use std::time::{Duration, Instant};

use datalove_datalit_bin as bin;
use datalove_rtdt::shapes::{Shape, TyBuilder};
use datalove_rtdt::tyenc::type_bytes;
use datalove_rtdt::{TyDescRef, TyTag};

const BOUND: Duration = Duration::from_secs(5);

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    let took = start.elapsed();
    assert!(took < BOUND, "{what} took {took:?}");
    out
}

fn encoded(b: &mut TyBuilder, id: u32) -> Vec<u8> {
    let td = b.desc(id);
    type_bytes(unsafe { TyDescRef::from_ptr(td) })
}

// Each recursive type built its body twice, once to lay it out, so recursive
// types nested in each other took twice as long per level.
#[test]
fn nested_recursive_types_decode_in_linear_time() {
    let mut b = TyBuilder::new();
    // `rec R0 [(:r0, rec R1 [...], R0)]`, as deep as the decoder allows: each
    // level is a binder, a list and a tuple.
    let levels = bin::tybuild::MAX_TYPE_DEPTH / 3 - 1;
    let mut inner = b.intern(Shape::Scalar(TyTag::U8));
    for k in (0..levels).rev() {
        let tag = b.intern(Shape::Atom(format!("r{k}").into()));
        let me = b.intern(Shape::Var(0));
        let tuple = b.intern(Shape::Tuple(vec![tag, inner, me]));
        let list = b.intern(Shape::List(tuple));
        inner = b.intern(Shape::Rec(list));
    }
    let bytes = encoded(&mut b, inner);
    let mut arena = bin::TyArena::new();
    let td = timed("decoding", || arena.type_from_bytes(&bytes)).expect("decodes");
    assert_eq!(type_bytes(unsafe { TyDescRef::from_ptr(td) }), bytes);
}

// Each field's name was checked against every name before it.
#[test]
fn wide_structs_decode_in_linear_time() {
    let mut b = TyBuilder::new();
    let u8_id = b.intern(Shape::Scalar(TyTag::U8));
    let fields = (0..100_000).map(|i| (format!("f{i}").into(), u8_id)).collect();
    let id = b.intern(Shape::Struct(fields));
    let bytes = encoded(&mut b, id);
    let mut arena = bin::TyArena::new();
    timed("decoding", || arena.type_from_bytes(&bytes)).expect("decodes");
}
