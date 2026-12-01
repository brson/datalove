//! A panic under compiled code unwinds, rather than aborting the process.
//!
//! cranelift-jit does not register its code's unwind information, so the JIT
//! registers it itself (`unwind::UnwindModule`). Without it a panic that met a
//! compiled frame stopped there: `failed to initiate panic`, and an abort that
//! no `catch_unwind` above could catch, which here would end the test binary.
//!
//! The native that panics is this test's own, in this process. One in a
//! rider loaded as a library panics with that library's copy of Rust's
//! runtime, which this one cannot catch however the frames between unwind.

use rmx::prelude::*;

use datalove_datafun as datafun;
use datalove_datafun::driver::{CompilerOptions, ModuleCompiler};
use datalove_datafun_cranelift_jit::JitEngine;
use datalove_datafun_pkg::package_load_worldfile;

/// A native that panics, called from compiled code that compiled code
/// called, after a call that does not reach it.
const WORLDFILE: &str = r#"
----------
rider testlib
----------
native fun explode(x: i64): i64

----------
module local/test/main
----------
require rider testlib

fun call_native(x: i64, boom: bool): i64
    if boom
        ret testlib.explode(x)
    end if
    ret x
end fun

fun outer(x: i64, boom: bool): i64
    ret call_native(x, boom)
end fun
"#;

#[unsafe(no_mangle)]
extern "C-unwind" fn dlr_testlib__explode(
    _rt: *mut u8,
    _x_ptr: *const u8, _x_td: *const u8,
    _out: *mut u8, _out_td: *const u8,
) -> u8 {
    panic!("the native exploded");
}

#[test]
fn a_panic_in_a_native_unwinds_through_compiled_code() {
    if !datalove_exampletest::engine_enabled("jit") {
        return;
    }
    let db = datafun::Database::default();
    let parsed = package_load_worldfile::parse_worldfile_sections(WORLDFILE.as_bytes()).X();
    let mut module_compiler = ModuleCompiler::from_sections(&db, &parsed.sections, CompilerOptions::default());
    let compiled = module_compiler.compile(&db);
    assert!(!compiled.has_errors(), "{}", compiled.all_errors().join("\n"));

    let mut compiler = compiled.script_compiler_default(&db).X();
    let jit = JitEngine::new(0).X();
    let mut executor = compiled.script_executor(datalove_rt::c::DebugOutputMode::Disabled, Some(Box::new(jit))).X();
    let symbol = "dlr_testlib__explode";
    let ptr = dlr_testlib__explode as *const u8;
    executor.native_table_mut().register_c(symbol, ptr as *const ());
    executor.natives_registered(&[(symbol.S(), ptr)], std::sync::Arc::new(()));

    let fragment = compiler.compile_fragment("\
require module local/test/main
let a = main.outer(: i64 / 1, false)
let b = main.outer(: i64 / 2, true)
");
    assert!(fragment.first_error().is_none(), "{:?}", fragment.first_error());
    let unit = fragment.ir_unit.X();

    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| executor.execute_fragment(&unit)))
        .expect_err("the native panics");
    let message = panic.downcast_ref::<&str>().copied().unwrap_or_default();
    assert_eq!(message, "the native exploded");
}
