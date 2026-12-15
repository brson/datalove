//! `botdocs/learn.dfs` on every engine, against its expected output.
//!
//! The tour is a script so that it stops running when the language moves;
//! this is what notices. It runs as the one script unit of a world, through
//! the same check as `engine_tests`, which holds every engine to the IR
//! walker. What the IR walker prints is held to
//! `fixtures/learn/learn.out.expected`, and `BLESS=1` rewrites that file.
//!
//! A world's script unit does not print its `output` binding, as the script
//! runner does, so the test prints it with a `debuglog` of its own. Only what
//! is printed is expected, not the IR, so that a change to lowering does not
//! need the file blessed again.

mod engines;

use rmx::prelude::*;
use std::path::Path;

#[test]
fn learn_dfs() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = std::fs::read_to_string(manifest.join("../../botdocs/learn.dfs")).X();
    let world = fmt!("----------\nscriptunit-fragment\n----------\n{script}\ndebuglog output\n");
    let (analysis, _) = engines::check(&world).unwrap_or_else(|e| panic!("learn.dfs: {e}"));
    engines::report(&engines::Tally::take(), false).unwrap_or_else(|e| panic!("learn.dfs: {e}"));
    let section = &analysis.sections[0];
    let rendered = section.debug_output.C()
        .unwrap_or_else(|| panic!("learn.dfs did not run: {section:?}"));

    let dir = manifest.join("tests/fixtures/learn");
    let expected_path = dir.join("learn.out.expected");
    let actual_path = dir.join("learn.out.actual");
    std::fs::write(&actual_path, &rendered).X();
    if std::env::var_os("BLESS").is_some() {
        std::fs::write(&expected_path, &rendered).X();
        return;
    }
    let expected = std::fs::read_to_string(&expected_path)
        .unwrap_or_else(|_| panic!("no {}; run with BLESS=1 to write it", expected_path.display()));
    assert!(
        rendered == expected,
        "learn.dfs's output differs from {}; see {}",
        expected_path.display(),
        actual_path.display(),
    );
}
