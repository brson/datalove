//! What the jit compiled and how calls crossed between it and the interpreter.
//!
//! For tuning: which functions were compiled, what each cost to compile, and
//! how often a call went from the interpreter into compiled code or back out,
//! since every such crossing goes through the dispatcher and is where mixed
//! mode spends its overhead. Calls from compiled code to compiled code go
//! through their stubs directly and are never seen here.

use rmx::prelude::*;
use std::fmt::Write as _;
use std::time::Duration;

use bct::lookup::LookupMap;

use datalove_datafun_ir::IrModuleId;
use datalove_datafun_interp::FuncIdentity;

/// Statistics about JIT compilation activity.
#[derive(Clone, Debug, Default)]
pub struct JitStats {
    /// Total number of functions compiled.
    pub compiled_count: u32,
    /// How many of them were run-time instances of generics.
    pub instances_compiled: u32,
    /// Samples generics' compiled code took of the binding it ran at, for
    /// instances to be compiled by; see `codegen::TierUp`.
    pub work_samples: u64,
    /// Total compilation time across all functions.
    pub total_compile_time: Duration,
    /// Total generated code size in bytes.
    pub total_code_size: usize,
    /// Entries compiled at a loop header, for a frame already running the loop
    /// (on-stack replacement), counted in the totals above as well.
    pub osr_compiled_count: u32,
    /// Loop headers the backend could not enter at.
    pub osr_refused_count: u32,
    /// Functions the backend declined, which are interpreted instead.
    ///
    /// Not failures: a refusal is `JitError::Unsupported`, and a failure is
    /// reported to the caller rather than counted here.
    pub refused_count: u32,
    /// Whether the arena compiled code goes in ran out, after which nothing
    /// more was compiled; `JitError::ArenaFull`.
    pub arena_full: bool,
    /// Each function the jit compiled or, when calls are being counted, was
    /// called through it.
    pub functions: LookupMap<FuncIdentity, FunctionStats>,
}

/// What the jit did with one function.
#[derive(Clone, Debug, Default)]
pub struct FunctionStats {
    /// The function's name in its module or script.
    pub name: String,
    /// How long compiling it took, if it was compiled.
    pub compile_time: Option<Duration>,
    /// The size of its code in bytes, if it was compiled.
    pub code_size: usize,
    /// Calls from the interpreter that the interpreter ran.
    ///
    /// This and the two counts after it are kept only once
    /// `JitEngine::count_calls` has been asked for.
    pub interpreted: u64,
    /// Calls from the interpreter that ran compiled code.
    pub entered: u64,
    /// Of those, the ones a planned call site made without offering them to
    /// the dispatcher, which is how the bytecode makes them once it can.
    pub planned: u64,
    /// Calls from compiled code that the interpreter ran.
    pub exited: u64,
    /// How long compiling entries at its loops took, if any were compiled.
    pub osr_compile_time: Option<Duration>,
    /// Frames that went on in compiled code from one of its loops, counted
    /// with the calls.
    pub loops_entered: u64,
    /// Loop headers the backend could not enter at, and why.
    pub osr_refusals: Vec<(datalove_datafun_ir::BlockId, String)>,
    /// Why the backend would not compile the function, if it would not.
    pub refusal: Option<String>,
}

/// Where a call the jit is offered comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CallFrom {
    /// The interpreter, through the dispatcher.
    Interpreter,
    /// Compiled code, through `__jit_dispatch_call`.
    Native,
}

impl JitStats {
    /// The entry for `key`, made with `name` if there is none yet.
    pub(crate) fn function(&mut self, key: FuncIdentity, name: &str) -> &mut FunctionStats {
        self.functions.entry(key).or_insert_with(|| FunctionStats {
            name: name.O(),
            ..FunctionStats::default()
        })
    }

    /// Count a call that reached the jit, by where it came from and whether
    /// compiled code ran it.
    ///
    /// `weight` is how many calls it stands for; see `JitEngine::record_call`.
    pub(crate) fn count_call(&mut self, key: FuncIdentity, name: &str, from: CallFrom, native: bool, weight: u32) {
        let f = self.function(key, name);
        let weight = weight as u64;
        match (from, native) {
            (CallFrom::Interpreter, false) => f.interpreted += weight,
            (CallFrom::Interpreter, true) => f.entered += weight,
            (CallFrom::Native, false) => f.exited += weight,
            // The compiling call of a function first called from compiled
            // code; after it the caller's stub calls the code directly.
            (CallFrom::Native, true) => {}
        }
    }

    /// A report for a person: totals, then the `top` functions with the most
    /// calls through the jit, then the `top` that took longest to compile.
    ///
    /// `module_path` names the module an `IrModuleId` is, where it is known.
    pub fn report(&self, top: usize, module_path: &dyn Fn(IrModuleId) -> Option<String>) -> String {
        let name = |key: &FuncIdentity, f: &FunctionStats| match key {
            FuncIdentity::Module { module, .. } => match module_path(*module) {
                Some(path) => format!("{path}.{}", f.name),
                None => format!("<module {}>.{}", module.0, f.name),
            },
            FuncIdentity::Unit { unit, .. } => format!("<unit {unit}>.{}", f.name),
            FuncIdentity::Instance { .. } => format!("<instance>.{}", f.name),
        };

        let (interpreted, entered, exited) = self.functions.values_unordered()
            .fold((0, 0, 0), |(i, n, x), f| (i + f.interpreted, n + f.entered, x + f.exited));
        let planned: u64 = self.functions.values_unordered().map(|f| f.planned).sum();

        let mut out = String::new();
        let _ = writeln!(out, "jit: compiled {} functions ({} refused), {:.1} ms codegen, {} bytes",
            self.compiled_count, self.refused_count,
            self.total_compile_time.as_secs_f64() * 1e3, self.total_code_size);
        if self.arena_full {
            let _ = writeln!(out, "jit: the arena is full, and nothing more was compiled");
        }
        // All nought when calls are not being counted, which is the REPL's
        // case; then the line would say nothing true.
        if interpreted + entered + exited + planned > 0 {
            let _ = writeln!(out, "jit: calls through the dispatcher: {interpreted} interpreted, \
                {entered} interpreter -> native ({planned} planned), {exited} native -> interpreter");
        }
        if self.instances_compiled > 0 || self.work_samples > 0 {
            let _ = writeln!(out, "jit: instances: {} compiled, {} samples of generics' work",
                self.instances_compiled, self.work_samples);
        }
        let loops_entered: u64 = self.functions.values_unordered().map(|f| f.loops_entered).sum();
        let _ = writeln!(out, "jit: loops: {} entries compiled ({} refused), {} frames entered them",
            self.osr_compiled_count, self.osr_refused_count, loops_entered);

        let mut by_calls: Vec<_> = self.functions.iter_unordered()
            .filter(|(_, f)| f.interpreted + f.entered + f.exited > 0)
            .collect();
        by_calls.sort_by_key(|(key, f)| (std::cmp::Reverse(f.interpreted + f.entered + f.exited), name(key, f)));
        if !by_calls.is_empty() {
            writeln!(out, "\njit: most calls through the dispatcher").I();
            let _ = writeln!(out, "{:>12} {:>12} {:>12} {:>9}  function",
                "interpreted", "interp->jit", "jit->interp", "codegen");
            for (key, f) in by_calls.iter().take(top) {
                let codegen = match f.compile_time {
                    Some(t) => format!("{:.2}ms", t.as_secs_f64() * 1e3),
                    None => "-".O(),
                };
                let _ = writeln!(out, "{:>12} {:>12} {:>12} {:>9}  {}",
                    f.interpreted, f.entered, f.exited, codegen, name(key, f));
            }
        }

        // Compiled whole, at a loop, or both; ordered by the time for both.
        let ms = |t: Option<Duration>| match t {
            Some(t) => format!("{:.2}ms", t.as_secs_f64() * 1e3),
            None => "-".O(),
        };
        let mut by_codegen: Vec<_> = self.functions.iter_unordered()
            .filter(|(_, f)| f.compile_time.is_some() || f.osr_compile_time.is_some())
            .map(|(key, f)| (f.compile_time.unwrap_or_default() + f.osr_compile_time.unwrap_or_default(), key, f))
            .collect();
        by_codegen.sort_by_key(|(t, key, f)| (std::cmp::Reverse(*t), name(key, f)));
        if !by_codegen.is_empty() {
            writeln!(out, "\njit: longest to compile").I();
            writeln!(out, "{:>9} {:>8} {:>9} {:>8}  function", "codegen", "bytes", "loops", "entered").I();
            for (_, key, f) in by_codegen.iter().take(top) {
                let _ = writeln!(out, "{:>9} {:>8} {:>9} {:>8}  {}",
                    ms(f.compile_time), f.code_size, ms(f.osr_compile_time), f.loops_entered, name(key, f));
            }
        }
        let mut refused_functions: Vec<_> = self.functions.iter_unordered()
            .filter_map(|(key, f)| f.refusal.as_ref().map(|why| (name(key, f), why)))
            .collect();
        refused_functions.sort();
        if !refused_functions.is_empty() {
            writeln!(out, "\njit: functions refused").I();
            for (function, why) in refused_functions {
                writeln!(out, "  {function}: {why}").I();
            }
        }
        let mut refused: Vec<_> = self.functions.iter_unordered()
            .flat_map(|(key, f)| f.osr_refusals.iter().map(move |(header, why)| (name(key, f), *header, why)))
            .collect();
        refused.sort_by(|a, b| (&a.0, a.1.0).cmp(&(&b.0, b.1.0)));
        if !refused.is_empty() {
            writeln!(out, "\njit: loop entries refused").I();
            for (function, header, why) in refused {
                writeln!(out, "  {function} at block{}: {why}", header.0).I();
            }
        }
        out
    }
}
