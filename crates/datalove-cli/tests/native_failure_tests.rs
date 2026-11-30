//! A native that fails ends the program on every engine.
//!
//! `local/calc`'s `refuse` returns `RtStatus::Error`. Before a native's status
//! was read, every engine went on and read a result it never wrote. Now the
//! interpreters report the failure as an error, the JIT's code abandons back
//! to the interpreter to do the same, and AOT code ends the process with the
//! message (`dtlv_rti_fatal`).
//!
//! The fixture is the workspace's, so `workspace_tests` holds its output on
//! the default engine; this runs the rest.

use std::path::PathBuf;
use std::process::Command;

/// What every engine prints, in order: the call before the failure, then the
/// failure. AOT's is wrapped in what `--run` says of the exit status.
const PRINTED: &str = "42\nError: a native function failed, giving no reason\n";

/// What the call after the failure would print.
const AFTER: &str = "45";

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workspace/09_local_rider_fails.dfs")
}

/// Run the binary with `args` before the fixture and `env` set, and check it
/// failed, printing `PRINTED` and nothing from after the failure.
fn check(what: &str, args: &[&str], env: &[(&str, &str)]) {
    let output = Command::new(env!("CARGO_BIN_EXE_datalove"))
        .args(args)
        .arg(fixture())
        .envs(env.iter().copied())
        .output()
        .expect("the binary runs");
    let printed = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(!output.status.success(), "{what}: succeeded:\n{printed}");
    assert!(printed.contains(PRINTED), "{what}: printed\n{printed}");
    assert!(!printed.contains(AFTER), "{what}: went on after the failure:\n{printed}");
}

#[test]
fn a_failed_native_ends_the_program_on_each_interpreter() {
    check("the IR walker", &["script"], &[("DATALOVE_INTERP", "ir")]);
    if datalove_exampletest::engine_enabled("bytecode") {
        check("the bytecode", &["script"], &[("DATALOVE_INTERP", "bc")]);
    }
}

#[test]
fn a_failed_native_ends_the_program_under_the_jit() {
    if !datalove_exampletest::engine_enabled("jit") {
        return;
    }
    check("the JIT", &["script", "--jit", "--jit-threshold", "0"], &[]);
}

#[test]
fn a_failed_native_ends_an_aot_program() {
    let dir = rmx::tempfile::tempdir().expect("a temporary directory");
    let exe = dir.path().join("refuses");
    let exe = exe.to_str().expect("a UTF-8 path");
    if datalove_exampletest::engine_enabled("aot") {
        check("cranelift AOT", &["aot-compile", "--run", "-o", exe], &[]);
    }
    if datalove_exampletest::engine_enabled("c") {
        check("C AOT", &["aot-compile", "--run", "--c", "-o", exe], &[]);
    }
}
