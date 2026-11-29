//! Laying out a type, gathering its dynamic parts and making its descriptors
//! take time linear in the type, however deep.
//!
//! Each type is deep enough that work quadratic in it would take minutes and
//! linear work milliseconds, and each test checks the work is done well
//! inside a bound between the two. The work recurses with the type's depth,
//! so it runs on a thread with a large stack.

use std::time::{Duration, Instant};

use datalove_datafun_interp::IrTyDescTable;
use datalove_datafun_ir::IrType;

const DEPTH: usize = 20_000;

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    let took = start.elapsed();
    assert!(took < Duration::from_secs(5), "{what} took {took:?}");
    out
}

fn deep_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().stack_size(1 << 30).spawn(f).expect("a thread").join().expect("no panic");
}

/// Options and lists in turn, `DEPTH` deep, around `leaf`.
fn deep(leaf: IrType) -> IrType {
    (0..DEPTH).fold(leaf, |t, i| if i % 2 == 0 { IrType::Option(Box::new(t)) } else { IrType::List(Box::new(t)) })
}

// Each part asked whether it was dynamic by a walk of everything below it.
#[test]
fn a_deep_type_is_laid_out_in_linear_time() {
    deep_stack(|| {
        let ty = deep(IrType::U8);
        timed("laying out", || datalove_datafun_ir::layout::layout_of(&ty));
    });
}

// Each part was looked up by the whole part, and its flags worked out by a
// walk of everything below it.
#[test]
fn a_deep_type_is_described_in_linear_time() {
    deep_stack(|| {
        let ty = deep(IrType::U8);
        let mut table = IrTyDescTable::new();
        timed("describing", || table.get_or_create(&ty));
    });
}

// Each part found was compared against every part found before it.
#[test]
fn a_wide_type_gathers_its_dynamic_parts_in_linear_time() {
    deep_stack(|| {
        let fields = (0..DEPTH as u32).map(|i| IrType::List(Box::new(IrType::Tuple(vec![IrType::Param(0), IrType::Param(i)])))).collect();
        let ty = IrType::Tuple(fields);
        let mut parts = datalove_datafun_ir::DynamicParts::default();
        timed("gathering", || ty.dynamic_parts(&mut parts));
        // Each `Param(i)`, each tuple and list around one, and the whole.
        assert_eq!(parts.into_vec().len(), 3 * DEPTH + 1);
    });
}
