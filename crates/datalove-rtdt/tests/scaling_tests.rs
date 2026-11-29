//! The descriptor builder, the type encoding and type equality take time
//! linear in a type's graph, or near it, however deep the type or however
//! much of it is shared.
//!
//! Each test makes a type deep or shared enough that work quadratic in it, or
//! exponential, would take minutes, and one linear in it milliseconds, and
//! checks it is done well inside a bound between the two. The work recurses
//! with the type's depth, so it runs on a thread with a large stack.

use std::time::{Duration, Instant};

use datalove_rtdt::shapes::{Shape, ShapeId, TyBuilder};
use datalove_rtdt::tyenc::{same_type, type_bytes};
use datalove_rtdt::{TyDesc, TyDescRef, TyTag};

const DEPTH: usize = 20_000;
const BOUND: Duration = Duration::from_secs(5);

fn deep_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(f)
        .expect("a thread")
        .join()
        .expect("the work does not panic")
}

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    let took = start.elapsed();
    assert!(took < BOUND, "{what} took {took:?}");
    out
}

/// `?(?(...?u8))`, `depth` options deep: each option's layout and flags
/// read its part's.
fn options(b: &mut TyBuilder, depth: usize) -> ShapeId {
    let mut id = b.intern(Shape::Scalar(TyTag::U8));
    for _ in 0..depth {
        id = b.intern(Shape::Option(id));
    }
    id
}

/// `(A, A)` nested `depth` deep, both fields one shape: a graph of `depth`
/// nodes that unfolds to a tree of 2^depth.
fn pairs(b: &mut TyBuilder, depth: usize) -> ShapeId {
    let mut id = b.intern(Shape::Scalar(TyTag::U8));
    for _ in 0..depth {
        id = b.intern(Shape::Tuple(vec![id, id]));
    }
    id
}

/// Recursive types nested `depth` deep, each holding the next and itself:
/// `rec R0 [(:r0, rec R1 [(:r1, ..., R1)], R0)]`.
fn nested_recs(b: &mut TyBuilder, depth: usize) -> ShapeId {
    let mut inner = b.intern(Shape::Scalar(TyTag::U8));
    for k in (0..depth).rev() {
        let tag = b.intern(Shape::Atom(format!("r{k}").into()));
        let me = b.intern(Shape::Var(0));
        let tuple = b.intern(Shape::Tuple(vec![tag, inner, me]));
        let list = b.intern(Shape::List(tuple));
        inner = b.intern(Shape::Rec(list));
    }
    inner
}

fn desc_ref(td: *const TyDesc) -> TyDescRef<'static> {
    unsafe { TyDescRef::from_ptr(td) }
}

#[test]
fn deep_options_build_and_encode_in_linear_time() {
    deep_stack(|| {
        let mut b = TyBuilder::new();
        let id = options(&mut b, DEPTH);
        let td = timed("building", || b.desc(id));
        let bytes = timed("encoding", || type_bytes(desc_ref(td)));
        assert_eq!(bytes.len(), DEPTH + 1);

        // Another builder's descriptors of the same type are other nodes,
        // which equality has to walk.
        let mut other = TyBuilder::new();
        let other_id = options(&mut other, DEPTH);
        let other_td = other.desc(other_id);
        assert!(timed("comparing", || same_type(desc_ref(td), desc_ref(other_td))));
    });
}

#[test]
fn shared_parts_compare_in_linear_time() {
    deep_stack(|| {
        let mut a = TyBuilder::new();
        let mut b = TyBuilder::new();
        // Thirty levels are a billion pairs to compare without merging, and a
        // value a gigabyte large, which a layout can still say.
        let (ia, ib) = (pairs(&mut a, 30), pairs(&mut b, 30));
        let (ta, tb) = (a.desc(ia), b.desc(ib));
        assert!(timed("comparing", || same_type(desc_ref(ta), desc_ref(tb))));
    });
}

#[test]
fn nested_recursive_types_build_and_encode_in_linear_time() {
    deep_stack(|| {
        let mut b = TyBuilder::new();
        let id = nested_recs(&mut b, 2_000);
        let td = timed("building", || b.desc(id));
        timed("encoding", || type_bytes(desc_ref(td)));

        let mut other = TyBuilder::new();
        let other_id = nested_recs(&mut other, 2_000);
        let other_td = other.desc(other_id);
        assert!(timed("comparing", || same_type(desc_ref(td), desc_ref(other_td))));
    });
}
