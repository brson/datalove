//! Emitting a type's descriptors takes time linear in the type, however deep
//! it is or however its recursive types nest.
//!
//! Each type is big enough that work quadratic in it would take minutes and
//! linear work milliseconds, and each test checks the work is done well
//! inside a bound between the two. The work recurses with the type's depth,
//! so it runs on a thread with a large stack.

use std::time::{Duration, Instant};

use cranelift_codegen::{isa, settings};
use cranelift_object::{ObjectBuilder, ObjectModule};
use datalove_datafun_cranelift::tydesc_emit::TyDescEmitter;
use datalove_datafun_ir::IrType;

fn module() -> ObjectModule {
    let isa = isa::lookup(target_lexicon::Triple::host()).expect("an isa")
        .finish(settings::Flags::new(settings::builder())).expect("flags");
    ObjectModule::new(ObjectBuilder::new(isa, "t", cranelift_module::default_libcall_names()).expect("a builder"))
}

fn emitted_in_linear_time(make: fn() -> IrType) {
    std::thread::Builder::new().stack_size(1 << 30).spawn(move || {
        let ty = make();
        let mut module = module();
        let start = Instant::now();
        TyDescEmitter::new().emit(&mut module, &ty).expect("emits");
        let took = start.elapsed();
        assert!(took < Duration::from_secs(5), "emitting took {took:?}");
    }).expect("a thread").join().expect("no panic");
}

// Each part was looked up by the whole part, and laid out by a walk of
// everything below it.
#[test]
fn a_deep_type_is_emitted_in_linear_time() {
    emitted_in_linear_time(|| (0..20_000).fold(IrType::U8, |t, i| {
        if i % 2 == 0 { IrType::Option(Box::new(t)) } else { IrType::List(Box::new(t)) }
    }));
}

// Each recursive type was unfolded, copying its body, and the copy walked.
#[test]
fn nested_recursive_types_are_emitted_in_linear_time() {
    emitted_in_linear_time(|| (0..2_000).rev().fold(IrType::U8, |inner, k| {
        IrType::Rec(Box::new(IrType::List(Box::new(IrType::Tuple(vec![
            IrType::Atom(format!("r{k}")),
            inner,
            IrType::RecVar(0),
        ])))))
    }));
}
