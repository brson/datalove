//! That the JIT's fast paths are the ones taken, counted rather than timed.
//!
//! A call from the bytecode into compiled code is made from a planned call
//! site, and a loop in a function called once is entered by OSR. If either
//! quietly falls back to the slow path -- every call offered to the dispatcher,
//! a loop left to the interpreter -- the program still gives the right answer
//! and only gets slower, which no other test would notice. These read
//! `--jit-stats` and fail instead.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture() -> PathBuf {
    fixture_named("calls")
}

fn fixture_named(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/jit_paths/{name}.dfs"))
}

/// Run `script --no-sys` with `args` before the calls fixture, giving stderr.
fn run(args: &[&str]) -> String {
    run_on(&fixture(), args)
}

/// Run `script --no-sys` with `args` before `fixture`, giving stderr.
fn run_on(fixture: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_datalove"))
        .arg("script")
        .arg("--no-sys")
        .args(args)
        .arg(fixture)
        .output()
        .expect("the binary runs");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "exited with {}:\n{stderr}", output.status);
    stderr
}

/// The numbers in the line of `--jit-stats` starting with `prefix`, in order.
fn numbers(stats: &str, prefix: &str) -> Vec<u64> {
    let line = stats.lines().find(|l| l.starts_with(prefix))
        .unwrap_or_else(|| panic!("no `{prefix}` line in:\n{stats}"));
    line[prefix.len()..]
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().expect("digits"))
        .collect()
}

/// What the calls fixture prints, the same under the JIT as interpreted.
fn check_output(stats: &str) {
    check_output_of(&fixture(), stats)
}

/// What `fixture` prints, the same under the JIT as interpreted.
fn check_output_of(fixture: &Path, stats: &str) {
    let want = run_on(fixture, &[]);
    let got: String = stats.lines()
        .filter(|l| !l.starts_with("jit:") && !l.starts_with("time:") && !l.trim().is_empty()
            && !l.starts_with(' ') && !l.starts_with("interpreted"))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(got.trim(), want.trim(), "the JIT's output differs from the interpreter's");
}

/// With OSR out of the way, `step` is called 5000 times from an interpreted
/// loop: past the threshold of 100, every call is entered from a planned
/// call site.
#[test]
fn calls_into_compiled_code_are_planned() {
    let stats = run(&["--jit", "--jit-osr-threshold", "4000000000", "--jit-stats"]);
    check_output(&stats);
    let [interpreted, entered, planned, _exited] =
        numbers(&stats, "jit: calls through the dispatcher:")[..] else {
        panic!("unexpected calls line in:\n{stats}")
    };
    assert!(entered >= 4800, "{entered} calls entered compiled code, wanted most of 5000:\n{stats}");
    assert!(planned + 10 >= entered,
        "{planned} of {entered} entries were planned; the rest went through the dispatcher:\n{stats}");
    assert!(interpreted <= 200, "{interpreted} calls interpreted past the threshold:\n{stats}");
}

/// An interpreted generic's loop calls a compiled generic whose result is of a
/// dynamic type. The planned call hands compiled code the storage the
/// caller's frame points at for the result; it once handed over the frame
/// word holding that pointer, so the result's tag landed in the pointer and
/// the caller read an error out of garbage.
#[test]
fn a_planned_call_returns_a_dynamic_result_into_its_storage() {
    let fixture = fixture_named("generic_results");
    let stats = run_on(&fixture, &["--jit", "--jit-osr-threshold", "4000000000", "--jit-stats"]);
    check_output_of(&fixture, &stats);
    let [_interpreted, entered, planned, _exited] =
        numbers(&stats, "jit: calls through the dispatcher:")[..] else {
        panic!("unexpected calls line in:\n{stats}")
    };
    assert!(entered >= 9000 && planned + 10 >= entered,
        "{planned} of {entered} calls were planned entries into compiled code:\n{stats}");
}

/// Under the defaults, `drive`'s loop runs 5000 times in its one call, which
/// is past the OSR threshold of 1000: it is entered in compiled code.
#[test]
fn a_hot_loop_is_entered_by_osr() {
    let stats = run(&["--jit", "--jit-stats"]);
    check_output(&stats);
    let [compiled, _refused, entered] = numbers(&stats, "jit: loops:")[..] else {
        panic!("unexpected loops line in:\n{stats}")
    };
    assert!(compiled >= 1 && entered >= 1, "no loop was entered by OSR:\n{stats}");
}

/// `triangle`'s inner loop needs what its outer loop defines. Its header is
/// entered all the same, that value read from the frame the first time and
/// made again by the outer loop after, and nothing is refused.
#[test]
fn an_inner_loop_needing_the_outer_ones_values_is_entered() {
    let stats = run(&["--jit", "--jit-osr-threshold", "50", "--jit-stats"]);
    check_output(&stats);
    let [compiled, refused, entered] = numbers(&stats, "jit: loops:")[..] else {
        panic!("unexpected loops line in:\n{stats}")
    };
    assert_eq!(refused, 0, "a loop was refused:\n{stats}");
    assert!(compiled >= 1 && entered >= 1, "no loop was entered:\n{stats}");
    // `drive`'s own loop satisfies the totals; `triangle` has to have been
    // entered itself. Its row of the compile table is `codegen bytes loops
    // entered function`.
    let row = stats.lines().skip_while(|l| !l.starts_with("jit: longest to compile"))
        .find(|l| l.ends_with(".triangle"))
        .unwrap_or_else(|| panic!("no row for triangle in:\n{stats}"));
    let triangle_entered: u64 = row.split_whitespace().nth(3).and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no entered count in `{row}`"));
    assert!(triangle_entered >= 1, "triangle's loops were not entered:\n{stats}");
}

/// Recursion too deep for the stack, in compiled code and in the interpreter
/// that compiled code called, is reported as a stack overflow under the JIT
/// as it is interpreted, rather than ending the process on a signal.
#[test]
fn a_stack_overflow_under_the_jit_is_an_error() {
    let deep = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/jit_paths/deep.dfs");
    for args in [&[][..], &["--jit"][..], &["--jit", "--jit-threshold", "1"][..]] {
        let output = Command::new(env!("CARGO_BIN_EXE_datalove"))
            .arg("script")
            .args(args)
            .arg(&deep)
            .output()
            .expect("the binary runs");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.code().is_some(), "{args:?} ended on a signal:\n{stderr}");
        assert!(stderr.contains("stack overflow"), "{args:?} reported no stack overflow:\n{stderr}");
    }
}

/// A generic sampled in step with its calls still passes each binding on to
/// its instance: `work` alternates between `()`, whose instance is never
/// passed calls, and `u32`, with each pair of calls just under a sample's
/// worth of work. Counted down from a fixed count, every sample fell at `()`
/// and `u32`'s instance never had a call, which left a sample per round.
#[test]
fn samples_in_step_with_the_calls_still_reach_every_binding() {
    let fixture = fixture_named("sample_aliasing");
    let stats = run_on(&fixture, &["--jit", "--jit-specialize", "--jit-stats"]);
    check_output_of(&fixture, &stats);
    let [compiled, samples] = numbers(&stats, "jit: instances:")[..] else {
        panic!("unexpected instances line in:\n{stats}")
    };
    assert_eq!(compiled, 3, "wanted `driver`'s instance and `work`'s two:\n{stats}");
    assert!(samples < 15_000, "{samples} samples in 20000 rounds; `u32`'s calls stayed in the generic:\n{stats}");
}
