//! Standard library tests across all backends.
//!
//! Runs each `.dfs` fixture on the IR walker, checked against the expected
//! output, and on the bytecode, the JIT (under the IR walker and under the
//! bytecode), the JIT entering every loop partway through (OSR), Cranelift
//! AOT and C AOT, each compared with the IR walker. The worldfile corpus has the same arrangement in
//! `engine_tests`; this one is the standard library's.
//!
//! The C backend is here because it was not, and fell seven months behind on
//! the strength of nobody noticing. `c_dual_tests` has no fixture that reaches
//! the standard library, so this is the only suite that puts a rider call, a
//! bigint or a type parameter through it.

use rmx::prelude::*;
use std::path::{Path, PathBuf};
use datalove_datafun as datafun;
use datalove_datafun_cranelift_jit::JitEngine;
use datalove_datafun_compiler::instances::GenericsPolicy;
use datalove_datafun_interp::{CallDispatcher, Engine};
use datafun::driver::{
    WorkspaceDescriptor, TypecheckResult, LoweringResult,
    aot as driver_aot, c_aot as driver_c_aot,
};

/// What this suite compiles against, kept for the worker that built it.
///
/// One per worker thread rather than one per fixture per backend, which is what
/// it used to be: 572 compilations of `sys/std` for 534 CPU-seconds. Keeping the
/// module compiler is what makes the difference -- see "Reusing a
/// Compiled World" in `botdocs/compiler-guide.md`.
struct Worker {
    descriptor: WorkspaceDescriptor,
    world: datafun::driver::CompiledWorld,
    /// The library again, with every call to a generic that can be pointed
    /// at an instance pointed at one: the `spec` engines.
    spec_world: datafun::driver::CompiledWorld,
}

impl Worker {
    fn new() -> Self {
        let descriptor = describe_sys();
        let world = datafun::driver::CompiledWorld::new(&descriptor);
        let mut spec_descriptor = describe_sys();
        spec_descriptor.options.generics = GenericsPolicy::All;
        let spec_world = datafun::driver::CompiledWorld::new(&spec_descriptor);
        Self { descriptor, world, spec_world }
    }
}

/// Where the library under test comes from.
///
/// These are the standard library's own tests, so they compile the sources in the
/// tree rather than the copy embedded in the datalove binary.
fn describe_sys() -> WorkspaceDescriptor {
    let repo_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent().X()
        .parent().X()
        .to_path_buf();
    // The work dir is unique to this suite so a concurrently running suite
    // builds its own component rather than rebuilding over this one's.
    let work_dir = repo_root.join("target").join("datalove-work").join("std_engine_tests");
    WorkspaceDescriptor::load_sys_dir(&datalove_vio::HostFs::new().X(), repo_root.join("sys"))
        .expect("the standard library's sources must load")
        .with_work_dir(work_dir)
}

/// Refuse to run a fixture if the library itself does not compile.
///
/// A broken library is not one fixture disagreeing with another, so it is not
/// reported per fixture.
fn check_library(compiled: &datafun::driver::CompiledModules<'_>) {
    for (path, diagnostics) in &compiled.type_diagnostics {
        assert!(diagnostics.is_empty(), "typecheck errors in {}: {:?}", path, diagnostics);
    }
}

/// Build the unified native component and load it into the given executor.
/// Returns the static library path (for AOT linking) and loaded rider handle.
fn build_and_load_riders(
    descriptor: &WorkspaceDescriptor,
    compiled: &datafun::driver::CompiledModules<'_>,
    executor: &mut datafun::driver::ScriptExecutor,
) -> Result<(Vec<PathBuf>, Vec<datafun::driver::rider_load::LoadedRider>), String> {
    let rider_crates = descriptor.rider_crates();
    let work_dir = descriptor.work_dir.as_ref()
        .ok_or("workspace has riders but no work dir")?;
    let staticlib = datafun::driver::rider_build::build_component_staticlib(work_dir, &rider_crates)
        .map_err(|e| format!("rider build error: {}", e))?;

    let lib_paths = vec![staticlib];
    let native_symbols = compiled.native_symbols();
    let mut loaded_riders = Vec::new();

    if !native_symbols.is_empty() {
        let dylib = datafun::driver::rider_build::build_rider_dylib(work_dir, &rider_crates)
            .map_err(|e| format!("rider build error: {}", e))?;
        let loaded = datafun::driver::rider_load::load_rider_library(
            &dylib,
            "native-component",
            &native_symbols,
            executor.native_table_mut(),
        ).map_err(|e| format!("rider load error: {}", e))?;
        loaded_riders.push(loaded);
    }

    Ok((lib_paths, loaded_riders))
}

/// Run a script through the interpreter, compiling fragment then evaluating `output`.
fn run_with_executor(
    db: &datafun::Database,
    compiled: &datafun::driver::CompiledModules<'_>,
    descriptor: &WorkspaceDescriptor,
    script_text: &str,
    engine: Engine,
    jit: Option<Box<dyn CallDispatcher>>,
    backend_name: &str,
    generics: GenericsPolicy,
) -> Result<(String, Vec<PathBuf>), String> {
    let mut compiler = compiled.script_compiler_default(db)
        .ok_or(format!("{}: module compilation failed (compiler)", backend_name))?;
    compiler.set_generics_policy(generics);
    let mut executor = compiled.script_executor(datalove_rt::c::DebugOutputMode::Disabled, jit)
        .ok_or(format!("{}: module compilation failed (executor)", backend_name))?;
    executor.set_engine(engine);

    let (lib_paths, loaded_riders) = build_and_load_riders(descriptor, compiled, &mut executor)?;

    // The addresses go into generated code, so the jit holds the library
    // they lead into as well.
    for rider in &loaded_riders {
        executor.natives_registered(&rider.native_fn_ptrs, rider.library.C());
    }

    // Compile and execute the fragment.
    let result = compiler.compile_fragment(script_text);
    if let TypecheckResult::Error { .. } = &result.typecheck {
        executor.destroy_live_values();
        return Err(format!("{} typecheck errors: {}", backend_name, result.first_error().expect("a failed typecheck says why")));
    }
    if let LoweringResult::Error { .. } = &result.lowering {
        executor.destroy_live_values();
        return Err(format!("{} lowering error: {}", backend_name, result.first_error().expect("a failed lowering says why")));
    }
    if let Some(ir_unit) = &result.ir_unit {
        let output = executor.execute_fragment(ir_unit);
        if output.starts_with("Error:") {
            executor.destroy_live_values();
            return Err(format!("{} execution error: {}", backend_name, output));
        }
    }

    // Evaluate the output variable.
    let output_compiled = compiler.compile_expr("output");
    if let TypecheckResult::Error { .. } = &output_compiled.typecheck {
        executor.destroy_live_values();
        return Err(format!("{} output typecheck errors: {}", backend_name, output_compiled.first_error().expect("a failed typecheck says why")));
    }
    if let LoweringResult::Error { .. } = &output_compiled.lowering {
        executor.destroy_live_values();
        return Err(format!("{} output lowering error: {}", backend_name, output_compiled.first_error().expect("a failed lowering says why")));
    }
    let output = if let Some(ir_unit) = &output_compiled.ir_unit {
        let (_, value) = executor.execute_expr(ir_unit);
        value
    } else {
        String::new()
    };
    executor.destroy_live_values();

    if output.starts_with("Error:") {
        return Err(format!("{} output error: {}", backend_name, output));
    }

    Ok((output, lib_paths))
}

/// Run through the AOT backend, returning the debuglog output.
///
/// Appends `debuglog output` to the script source so the AOT binary prints the
/// output value to stderr, then compiles, links (with rider libs), and runs it.
fn run_aot(
    db: &datafun::Database,
    compiled: &datafun::driver::CompiledModules<'_>,
    script_text: &str,
    rider_lib_paths: &[PathBuf],
    generics: GenericsPolicy,
) -> Result<String, String> {
    let modified_source = format!("{}\ndebuglog output", script_text);

    let mut compiler = compiled.script_compiler_default(db)
        .ok_or("AOT: module compilation failed (compiler)")?;
    compiler.set_generics_policy(generics);

    let result = compiler.compile_fragment(&modified_source);
    if let TypecheckResult::Error { .. } = &result.typecheck {
        return Err(format!("AOT typecheck errors: {}", result.first_error().expect("a failed typecheck says why")));
    }
    if let LoweringResult::Error { .. } = &result.lowering {
        return Err(format!("AOT lowering error: {}", result.first_error().expect("a failed lowering says why")));
    }

    let ir_unit = result.ir_unit
        .ok_or("AOT: IR unit not available")?;

    let registry = compiled.module_registry();

    // AOT compile with world types.
    let obj_bytes = driver_aot::compile_script_to_object_with_world(
        &ir_unit,
        &registry,
    ).map_err(|e| format!("AOT compile error: {}", e))?;

    // Link with rider shared libraries.
    let dir = rmx::tempfile::tempdir()
        .map_err(|e| format!("AOT temp dir error: {}", e))?;
    let exe_path = dir.path().join("test");
    driver_aot::link_object_to_path_with_libs(&obj_bytes, &exe_path, rider_lib_paths)
        .map_err(|e| format!("AOT link error: {}", e))?;

    // Run and capture stderr (debuglog output).
    let exec_output = driver_aot::run_executable(&exe_path)
        .map_err(|e| format!("AOT execution error: {}", e))?;

    // Debuglog appends a newline; trim to match execute_expr format.
    Ok(exec_output.stderr.trim_end().S())
}

/// Run through the C backend, returning the debuglog output.
///
/// The same shape as `run_aot`, differing only in what turns the IR into an
/// executable: C source and a C compiler rather than an object and a linker.
fn run_c_aot(
    db: &datafun::Database,
    compiled: &datafun::driver::CompiledModules<'_>,
    script_text: &str,
    rider_lib_paths: &[PathBuf],
) -> Result<String, String> {
    let modified_source = format!("{}\ndebuglog output", script_text);

    let mut compiler = compiled.script_compiler_default(db)
        .ok_or("C AOT: module compilation failed (compiler)")?;

    let result = compiler.compile_fragment(&modified_source);
    if let TypecheckResult::Error { .. } = &result.typecheck {
        return Err(format!("C AOT typecheck errors: {}", result.first_error().expect("a failed typecheck says why")));
    }
    if let LoweringResult::Error { .. } = &result.lowering {
        return Err(format!("C AOT lowering error: {}", result.first_error().expect("a failed lowering says why")));
    }

    let ir_unit = result.ir_unit.ok_or("C AOT: IR unit not available")?;
    let registry = compiled.module_registry();

    let sources = driver_c_aot::compile_world(&ir_unit, &registry)
        .map_err(|e| format!("C AOT compile error: {}", e))?;

    let dir = rmx::tempfile::tempdir()
        .map_err(|e| format!("C AOT temp dir error: {}", e))?;
    let exe_path = dir.path().join("test");
    driver_c_aot::link_sources_to_path(&sources, &exe_path, rider_lib_paths)
        .map_err(|e| format!("C AOT link error: {}", e))?;

    let exec_output = driver_aot::run_executable(&exe_path)
        .map_err(|e| format!("C AOT execution error: {}", e))?;

    Ok(exec_output.stderr.trim_end().S())
}

/// Analyze a single .dfs file on every engine.
///
/// All of them share the worker's database and compiled library. What each needs of
/// its own is a `ScriptCompiler`, which accumulates units, and a `ScriptExecutor`,
/// which owns a runtime; `run_with_executor` and the two AOT paths make those.
fn analyze_file(worker: &mut Worker, path: &Path) -> Result<String, String> {
    let script_text = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read file: {}", e))?;

    // Split so that the descriptor and the worlds are borrowed separately.
    let Worker { descriptor, world, spec_world } = worker;

    let (interp_value, rider_lib_paths) = world.with_compiled(|db, compiled| {
        check_library(compiled);

        // The reference.
        let (interp_value, rider_lib_paths) = run_with_executor(
            db, compiled, descriptor, &script_text, Engine::IrWalker, None, "Interp", GenericsPolicy::Off)?;

        let mismatches = compare_backends(
            db, compiled, descriptor, &script_text, &rider_lib_paths, &interp_value);
        if !mismatches.is_empty() {
            return Err(mismatches.join("\n"));
        }
        Ok((interp_value, rider_lib_paths))
    })?;

    // Again with calls to generics pointed at instances, in the library and
    // in the script, and the same output.
    let mismatches = spec_world.with_compiled(|db, compiled| {
        check_library(compiled);
        specialized(db, compiled, descriptor, &script_text, &rider_lib_paths, &interp_value)
    });
    if !mismatches.is_empty() {
        return Err(mismatches.join("\n"));
    }

    // And with a coin per call site, seeded from the fixture, on the IR
    // walker. Only the script's calls: the library's modules are compiled
    // once per worker, and make no call to a generic at a concrete binding to
    // toss one for.
    if datalove_exampletest::engine_enabled("specchaos") {
        let seed = bct::random::seed_of(&script_text);
        let generics = GenericsPolicy::Chaos { seed };
        world.with_compiled(|db, compiled| {
            let (value, _) = run_with_executor(
                db, compiled, descriptor, &script_text, Engine::IrWalker, None, "SpecChaos", generics)?;
            if value != interp_value {
                return Err(format!("SpecChaos output mismatch:\n  interp: {interp_value}\n  SpecChaos: {value}"));
            }
            Ok(())
        })?;
    }

    Ok(interp_value)
}

/// The engines that take instances, on the script and the library compiled
/// with every call to a generic at concrete bindings pointed at an instance,
/// and how each disagreed with `interp_value`, the reference's output
/// without specialization.
fn specialized(
    db: &datafun::Database,
    compiled: &datafun::driver::CompiledModules<'_>,
    descriptor: &WorkspaceDescriptor,
    script_text: &str,
    rider_lib_paths: &[PathBuf],
    interp_value: &str,
) -> Vec<String> {
    let all = GenericsPolicy::All;
    let backends: [(&str, &str, &dyn Fn() -> Result<String, String>); 4] = [
        ("Spec", "spec", &|| run_with_executor(
            db, compiled, descriptor, script_text, Engine::IrWalker, None, "Spec", all).map(|(value, _)| value)),
        ("Spec JIT", "specjit", &|| under_jit(db, compiled, descriptor, script_text, Engine::IrWalker, 1, None, false, "Spec JIT", all)),
        ("Spec OSR", "specosr", &|| under_jit(db, compiled, descriptor, script_text, Engine::Bytecode, u32::MAX, Some(2), false, "Spec OSR", all)),
        ("Spec AOT", "specaot", &|| run_aot(db, compiled, script_text, rider_lib_paths, all)),
    ];
    disagreements(&backends, interp_value)
}

/// Run `script_text` under the JIT, compiling a function on call `threshold`
/// and, with `osr_threshold`, entering a loop after that many iterations;
/// with `jit_specialize`, moving generics up to instances at run time, with
/// a sample of the binding at every unit of a generic's work.
///
/// Caught rather than allowed to propagate, so that a jit that panics on one
/// fixture is reported as that fixture disagreeing with the interpreter
/// rather than taking the whole suite with it. This used to be a spawned
/// thread, which caught the panic as a side effect of joining and was there
/// for a Cranelift relocation problem that the jit's own arena fixed.
#[allow(clippy::too_many_arguments)]
fn under_jit(
    db: &datafun::Database,
    compiled: &datafun::driver::CompiledModules<'_>,
    descriptor: &WorkspaceDescriptor,
    script_text: &str,
    engine: Engine,
    threshold: u32,
    osr_threshold: Option<u32>,
    jit_specialize: bool,
    name: &str,
    generics: GenericsPolicy,
) -> Result<String, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut jit = JitEngine::new(threshold)
            .map_err(|e| format!("JIT engine creation failed: {}", e))?;
        if let Some(iterations) = osr_threshold {
            jit.set_osr_threshold(iterations);
        }
        jit.set_specialize(jit_specialize);
        if jit_specialize {
            jit.set_work_sample(1);
        }
        let (value, _) = run_with_executor(
            db, compiled, descriptor, script_text, engine, Some(Box::new(jit)), name, generics)?;
        Ok(value)
    }))
    .unwrap_or_else(|panic| {
        let msg = if let Some(s) = panic.downcast_ref::<&str>() {
            s.S()
        } else if let Some(s) = panic.downcast_ref::<String>() {
            s.C()
        } else {
            "unknown panic".S()
        };
        Err(format!("{name} panicked: {}", msg))
    })
}

/// Run each enabled backend, by its name here and its name to
/// `engine_enabled`, and say how each disagreed with `interp_value`.
fn disagreements(backends: &[(&str, &str, &dyn Fn() -> Result<String, String>)], interp_value: &str) -> Vec<String> {
    let mut mismatches = Vec::new();
    for (name, engine, run) in backends {
        if !datalove_exampletest::engine_enabled(engine) {
            continue;
        }
        match run() {
            Ok(value) if value != interp_value => mismatches.push(format!(
                "{} output mismatch:\n  interp: {}\n  {}: {}",
                name, interp_value, name, value)),
            Err(e) => mismatches.push(format!("{} error: {}", name, e)),
            _ => {}
        }
    }
    mismatches
}

/// Run every backend but the reference, and say how each disagreed with
/// `interp_value`.
fn compare_backends(
    db: &datafun::Database,
    compiled: &datafun::driver::CompiledModules<'_>,
    descriptor: &WorkspaceDescriptor,
    script_text: &str,
    rider_lib_paths: &[PathBuf],
    interp_value: &str,
) -> Vec<String> {
    let specializing = |engine: Engine, threshold: u32, osr_threshold: Option<u32>, name: &str| {
        under_jit(db, compiled, descriptor, script_text, engine, threshold, osr_threshold, true, name, GenericsPolicy::Off)
    };
    let under_jit = |engine: Engine, threshold: u32, osr_threshold: Option<u32>, name: &str| {
        under_jit(db, compiled, descriptor, script_text, engine, threshold, osr_threshold, false, name, GenericsPolicy::Off)
    };
    let interpreted = |engine: Engine, name: &str| {
        run_with_executor(db, compiled, descriptor, script_text, engine, None, name, GenericsPolicy::Off)
            .map(|(value, _)| value)
    };

    // Every other backend, by its name here and its name to
    // `engine_enabled`, compared against the interpreter. All errors are
    // fatal.
    let backends: [(&str, &str, &dyn Fn() -> Result<String, String>); 9] = [
        ("Bytecode", "bytecode", &|| interpreted(Engine::Bytecode, "Bytecode")),
        // The bytecode without its optimization pass, for the pass's rules
        // to be checked against.
        ("PlainBytecode", "plain", &|| interpreted(Engine::PlainBytecode, "PlainBytecode")),
        ("JIT", "jit", &|| under_jit(Engine::IrWalker, 1, None, "JIT")),
        // The bytecode with the JIT, which it calls into from planned call
        // sites; and with the JIT compiling no function by its calls and
        // entering every loop at its second iteration instead, so that the
        // library's loops and everything after them run in code entered
        // partway through a call.
        ("Bytecode JIT", "jit", &|| under_jit(Engine::Bytecode, 1, None, "Bytecode JIT")),
        ("OSR", "osr", &|| under_jit(Engine::Bytecode, u32::MAX, Some(2), "OSR")),
        // The bytecode JIT moving generics up to instances at run time: with
        // every function compiled on its first call, and with a function
        // compiled on its third and every loop entered at its second
        // iteration, so that generics' code counts its work in entries at
        // loops too, and instances are compiled from inside them.
        ("JIT spec", "jitspec", &|| specializing(Engine::Bytecode, 1, None, "JIT spec")),
        ("JIT spec OSR", "jitspecosr", &|| specializing(Engine::Bytecode, 3, Some(2), "JIT spec OSR")),
        ("AOT", "aot", &|| run_aot(db, compiled, script_text, rider_lib_paths, GenericsPolicy::Off)),
        ("C AOT", "c", &|| run_c_aot(db, compiled, script_text, rider_lib_paths)),
    ];
    disagreements(&backends, interp_value)
}

fn main() {
    datalove_exampletest::ExampleTestRunner::with_worker_context(
        env!("CARGO_MANIFEST_DIR"), Worker::new, analyze_file)
        .fixture_subdir("std_tests")
        .file_extension("dfs")
        .allow_errors(true)
        .run();
}
