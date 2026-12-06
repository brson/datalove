//! A native that fails ends the program on every engine, saying why if it
//! said.
//!
//! Three programs fail. `local/calc`'s `refuse` returns `RtStatus::Error` and
//! gives no reason. The std rider's `list.reserve`, asked for more room than
//! an index counts on a list already holding one, passes on the failure of
//! the runtime call it makes, which says why: out of memory, as though the
//! room had been asked for and refused (`RtLocal::out_of_memory`). And the
//! same asked for more memory than the process may have, under `ulimit -v`,
//! is out of memory too.
//!
//! Before a native's status was read, every engine went on and read a result
//! it never wrote. Now the interpreters report the failure as an error, the
//! JIT's code abandons back to the interpreter to do the same, and AOT code
//! ends the process with the message (`dtlv_rti_fatal`).
//!
//! The first fixture is the workspace's, so `workspace_tests` holds its output
//! on the default engine too.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A program that fails, and what every engine prints of it, in order: the
/// call before the failure, then the failure, and never what the call after
/// it would print. AOT's output is wrapped in what `--run` says of the exit
/// status.
struct Failing {
    script: PathBuf,
    printed: &'static str,
    after: &'static str,
    /// The address space the program may have, in KiB, if limited.
    limit_kib: Option<u32>,
}

/// `local/calc`'s `refuse`, which gives no reason.
fn refuses() -> Failing {
    Failing {
        script: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workspace/09_local_rider_fails.dfs"),
        printed: "42\nError: a native function failed, giving no reason\n",
        after: "45",
        limit_kib: None,
    }
}

/// `list.reserve` past what an index counts, which is out of memory.
fn reserves(dir: &Path) -> Failing {
    let script = dir.join("reserves.dfs");
    std::fs::write(&script, "\
require module sys/std/list
fun grow(n: index): index
  var l: [u8] = [1]
  call list.reserve(mut l, n)
  ret list.len(ref l)
end fun
debuglog grow(: index / 1)
debuglog grow(: index / 4294967295)
debuglog grow(: index / 2)
").expect("the script is written");
    Failing {
        script,
        printed: "1\nError: out of memory\n",
        after: "\n1\n",
        limit_kib: None,
    }
}

/// `list.reserve` of 8 GB with the address space held to 4 GB.
fn runs_out(dir: &Path) -> Failing {
    let script = dir.join("runs_out.dfs");
    std::fs::write(&script, "\
require module sys/std/list
fun grow(n: index): index
  var l: [u64] = [1]
  call list.reserve(mut l, n)
  ret list.len(ref l)
end fun
debuglog grow(: index / 1)
debuglog grow(: index / 1000000000)
debuglog grow(: index / 2)
").expect("the script is written");
    Failing {
        script,
        printed: "1\nError: out of memory\n",
        after: "\n1\n",
        limit_kib: Some(4_000_000),
    }
}

/// Run the binary with `args` before the program and `env` set, from the
/// repository so that `sys/std` is found, and check it failed as it should.
fn check(what: &str, failing: &Failing, args: &[&str], env: &[(&str, &str)]) {
    let mut command = match failing.limit_kib {
        None => Command::new(env!("CARGO_BIN_EXE_datalove")),
        Some(kib) => {
            let mut command = Command::new("sh");
            command.arg("-c").arg(format!("ulimit -v {kib} && exec \"$0\" \"$@\"")).arg(env!("CARGO_BIN_EXE_datalove"));
            command
        }
    };
    let output = command
        .args(args)
        .arg(&failing.script)
        .envs(env.iter().copied())
        .current_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .output()
        .expect("the binary runs");
    let printed = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(!output.status.success(), "{what}: succeeded:\n{printed}");
    assert!(printed.contains(failing.printed), "{what}: printed\n{printed}");
    assert!(!printed.contains(failing.after), "{what}: went on after the failure:\n{printed}");
}

/// Each program, on the engines `run` runs them on.
fn each(run: impl Fn(&str, &Failing)) {
    let dir = rmx::tempfile::tempdir().expect("a temporary directory");
    run("refuse", &refuses());
    // Past a 32-bit index's count, which a 64-bit one counts, so the reserve
    // does not fail there.
    if !datalove_exampletest::index_is_64() {
        run("reserve", &reserves(dir.path()));
    }
    run("out of memory", &runs_out(dir.path()));
}

#[test]
fn a_failed_native_ends_the_program_on_each_interpreter() {
    each(|name, failing| {
        check(&format!("{name}, the IR walker"), failing, &["script", "--no-jit"], &[("DATALOVE_INTERP", "ir")]);
        if datalove_exampletest::engine_enabled("bytecode") {
            check(&format!("{name}, the bytecode"), failing, &["script", "--no-jit"], &[("DATALOVE_INTERP", "bc")]);
        }
    });
}

#[test]
fn a_failed_native_ends_the_program_under_the_jit() {
    if !datalove_exampletest::engine_enabled("jit") {
        return;
    }
    each(|name, failing| {
        check(&format!("{name}, the JIT"), failing, &["script", "--jit-threshold", "0"], &[]);
    });
}

#[test]
fn a_failed_native_ends_an_aot_program() {
    let dir = rmx::tempfile::tempdir().expect("a temporary directory");
    let exe = dir.path().join("fails");
    let exe = exe.to_str().expect("a UTF-8 path");
    each(|name, failing| {
        if datalove_exampletest::engine_enabled("aot") {
            check(&format!("{name}, cranelift AOT"), failing, &["aot-compile", "--run", "-o", exe], &[]);
        }
        if datalove_exampletest::engine_enabled("c") {
            check(&format!("{name}, C AOT"), failing, &["aot-compile", "--run", "--c", "-o", exe], &[]);
        }
    });
}
