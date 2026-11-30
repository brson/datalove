//! A panic under compiled code unwinds, rather than aborting the process.
//!
//! cranelift-jit does not register its code's unwind information, so the JIT
//! registers it itself (`unwind::UnwindModule`). Without it a panic that met a
//! compiled frame stopped there: `failed to initiate panic`, and an abort that
//! no `catch_unwind` above could catch.
//!
//! Run in a separate process, so that an abort fails the test rather than
//! ending the suite.

use rmx::prelude::*;

use std::path::PathBuf;
use std::process::Command;

/// A native that panics, `string.truncate` inside a character, called from
/// compiled code that compiled code called, after one call that does not.
const SCRIPT: &str = "\
require module sys/std/string
fun cut(s: string, n: index): string
  var t = s
  call string.truncate(mut t, n)
  ret t
end fun
fun outer(s: string, n: index): string
  ret cut(s, n)
end fun
let a = outer(\"abc\", : index / 1)
let b = outer(\"\u{e9}\", : index / 1)
debuglog b
";

#[test]
fn a_panic_in_a_native_unwinds_through_compiled_code() {
    if !datalove_exampletest::engine_enabled("jit") {
        return;
    }
    let dir = rmx::tempfile::tempdir().X();
    let script = dir.path().join("panics.dfs");
    std::fs::write(&script, SCRIPT).X();
    let output = Command::new(env!("CARGO_BIN_EXE_datalove"))
        .args(["script", "--jit", "--jit-threshold", "0"])
        .arg(&script)
        .current_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .output()
        .expect("failed to run datalove");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not a char boundary"), "{stderr}");
    assert!(!stderr.contains("failed to initiate panic"), "{stderr}");
    // A panic leaving `main` exits with 101; an abort is a signal, with no code.
    assert_eq!(output.status.code(), Some(101), "{stderr}");
}
