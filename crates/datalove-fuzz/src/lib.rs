//! Coverage-guided fuzz targets for the datafun compiler.
//!
//! Each target is a function from the fuzzer's input to nothing, which
//! panics on a bug. They are plain functions so that any engine can drive
//! them: the binaries in `fuzz_targets/` wrap them for libFuzzer, through
//! `cargo fuzz`, and `tests/regressions.rs` runs every input saved under
//! `regressions/` through them in `just test`. See botdocs/fuzzing.md.
//!
//! - [`parse`]: the input as datafun source, parsed. Finds what the lexer
//!   and the parser's recovery do with anything at all.
//! - [`compile`]: the input as a script, through parsing, name resolution,
//!   type checking, ownership and lowering. Most inputs stop at a parse
//!   error; the fuzzer's coverage feedback is what gets some further.
//! - [`worldgen`]: the input as the choices worldgen makes, so every input
//!   is a generated, well-typed world, run on the IR walker. The generator
//!   means to write only programs that compile, so one that does not is a
//!   bug in it or in the compiler.
//! - [`engines`]: the same worlds, run on every in-process engine, each
//!   held to the IR walker, as `just test-worldgen-engines` holds seeded
//!   ones. Finds miscompiles, at a tenth of `worldgen`'s speed.
//! - [`reactive`]: the input as a script session's units and the changes
//!   made to them -- edits, deletes, reorders, inserts, module and data
//!   edits -- each step held to a fresh run of the session's code, as
//!   `generative_reactive_tests` holds seeded ones.

use std::sync::Arc;

use bct::input::Source;
use bct::random::SeededRng;
use datalove_datafun as datafun;
use datalove_datafun::driver::{CompilerOptions, LoweringResult, ModuleCompiler, OwnershipResult, SystemLibrary, TypecheckResult};
use datalove_datafun::worldfile_analysis::{AnalysisOptions, analyze_worldfile_with_options};
use datalove_datafun_pkg::package_load_worldfile::parse_worldfile_sections;
use datalove_worldgen::{WorldGenConfig, gen_worldfile_with};

/// datalove-datafun's differential harness, shared with its
/// `engine_tests` and `worldgen_engine_tests`, so that this target holds
/// the engines to the same reference those do.
#[path = "../../datalove-datafun/tests/engines/mod.rs"]
#[allow(dead_code)]
mod harness;

/// datalove-tests' generative reactive test, whose `case_of_bytes` and
/// `check_bytes` make and judge the `reactive` target's sessions, so that
/// the test checks and shrinks an input as the target ran it.
#[path = "../../datalove-tests/tests/generative_reactive_tests.rs"]
#[allow(dead_code)]
mod reactive_harness;

/// The input as text, the invalid UTF-8 in it replaced, since source is text
/// and an input of mostly invalid UTF-8 would otherwise be wasted.
fn text(data: &[u8]) -> String {
    String::from_utf8_lossy(data).into_owned()
}

/// Parse the input as a datafun script.
pub fn parse(data: &[u8]) {
    let db = datafun::Database::default();
    let source = Source::new(&db, text(data));
    datalove_datafun_parser::parse(&db, source);
}

/// Compile the input as a datafun script, through lowering.
///
/// What it checks beyond not panicking: a phase that fails says why, and a
/// unit that compiles has IR.
pub fn compile(data: &[u8]) {
    let db = datafun::Database::default();
    let mut module_compiler = ModuleCompiler::new(CompilerOptions::default());
    let compiled = module_compiler.compile(&db);
    let mut compiler = compiled.script_compiler_default(&db).expect("an empty module graph compiles");
    let result = compiler.compile_fragment(&text(data));
    match result.diagnostics() {
        Some(diagnostics) => assert!(!diagnostics.is_empty(), "a unit failed with nothing to say why"),
        None => assert!(result.ir_unit.is_some(), "a unit compiled and has no IR"),
    }
}

thread_local! {
    /// The system library, which generated worlds require modules of,
    /// loaded once a thread. It is not `Sync`, so not once a process.
    static SYSTEM: Arc<SystemLibrary> = Arc::new(datalove_sys_packages::system_library());
}

fn system() -> Arc<SystemLibrary> {
    SYSTEM.with(Arc::clone)
}

/// The world `worldgen` and `engines` make of an input: the input as
/// worldgen's choices.
///
/// Printed by the `world` binary, for `just fuzz-shrink`.
pub fn world_of(data: &[u8]) -> String {
    gen_worldfile_with(SeededRng::from_bytes(data), WorldGenConfig::everything())
}

/// Generate a world with the input as worldgen's choices, and run it on the
/// IR walker; every unit of it must compile.
pub fn worldgen(data: &[u8]) {
    let world = world_of(data);
    let parsed = parse_worldfile_sections(world.as_bytes()).expect("a generated world parses as a worldfile");
    let db = datafun::Database::default();
    let options = AnalysisOptions { system: Some(system()), ..AnalysisOptions::default() };
    let analysis = analyze_worldfile_with_options(&db, parsed, options)
        .unwrap_or_else(|e| panic!("a generated world failed to run: {e}\n\n{world}"));
    for (i, section) in analysis.sections.iter().enumerate() {
        let failed = matches!(section.typecheck, TypecheckResult::Error { .. } | TypecheckResult::ParseError { .. })
            || matches!(section.ownership, OwnershipResult::Error { .. })
            || matches!(section.lowering, LoweringResult::Error { .. });
        assert!(
            !failed,
            "section {} ({}) of a generated world did not compile: {:?} {:?} {:?}\n\n{world}",
            i + 1, section.section_type, section.typecheck, section.ownership, section.lowering,
        );
    }
}

/// Generate a world with the input as worldgen's choices, and run it on every
/// engine but the AOT backends, each of which must observe what the IR
/// walker did; every unit of it must compile.
///
/// `WorldGenConfig::everything()` cuts the world into units, never one
/// fragment, so the AOT backends, which take only one fragment and build an
/// executable with a C compiler, never apply: they would cost a process or
/// two an input.
pub fn engines(data: &[u8]) {
    let world = world_of(data);
    harness::check_with(&world, true)
        .unwrap_or_else(|e| panic!("a generated world failed on the engines: {e}\n\n{world}"));
}

/// Make a script session and changes to it of the input, and hold each step
/// to a fresh run; see `generative_reactive_tests`'s `case_of_bytes`.
pub fn reactive(data: &[u8]) {
    if let Some(failure) = reactive_harness::failure_of_bytes(data) {
        panic!("a fuzzed session failed: {failure}");
    }
}
