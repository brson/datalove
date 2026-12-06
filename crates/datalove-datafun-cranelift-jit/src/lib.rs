//! A method JIT for the datalove interpreter.
//!
//! Counts calls to each function and compiles a hot one, whole, to native code
//! with Cranelift; a loop that runs long in the interpreter is entered
//! mid-body by on-stack replacement. Compiled code and the interpreter call
//! each other freely, through the `CallDispatcher` the interpreter offers each
//! call to.
//!
//! `JitEngine` is the JIT itself. `OptimizingDispatcher` wraps it with the
//! policy of when to compile, tuned or chaotic, which is what the engines are
//! run with.
//!
//! # Usage
//!
//! ```ignore
//! use datalove_datafun_cranelift_jit::JitEngine;
//! use datalove_datafun_interp::IrInterpreter;
//! use datalove_rt::c::DebugOutputMode;
//!
//! let jit = JitEngine::new(100)?; // Compile after 100 calls
//! let mut interp = IrInterpreter::new_with_options(DebugOutputMode::Disabled, Some(Box::new(jit)));
//! ```

mod compiler;
mod unwind;
pub(crate) mod bridge;
pub(crate) mod instances;
pub(crate) mod trampoline;
pub mod optimizing;
pub mod stats;

use rmx::prelude::*;
pub use trampoline::{DispatchContext, PreviousContext, set_dispatch_context, restore_dispatch_context};
pub use optimizing::{OptimizingDispatcher, DispatcherConfig, DispatcherMode};
pub use stats::{CallFrom, FunctionStats, JitStats};

use std::any::Any;

use bct::lookup::LookupMap;
use std::time::Instant;

use datalove_datafun_ir::{BlockId, CodeRef, IrCodeUnit};
use datalove_datafun_interp::{
    CallDispatcher, CompiledEntry, DispatchCallContext, Destination, DispatchResult, ExecutionContext,
    FuncIdentity, FunctionRegistry, InterpError, IrInterpreter, SitePolicy,
};
use datalove_rt::c::LocalRtHandle;

use compiler::{CompiledCode, JitCompiler};

/// Error type for JIT operations.
#[derive(Debug)]
pub enum JitError {
    /// Cranelift compilation failed.
    CompilationFailed(String),
    /// The backend does not implement something this function uses.
    ///
    /// Distinct from a failure because it is not one: the function is left to
    /// the interpreter and the program runs. Kept as a variant rather than
    /// recognised from the message, which is what the dispatchers used to do.
    Unsupported(String),
    /// The arena compiled code goes in is full, so nothing more is compiled
    /// and the interpreter runs what is not compiled already.
    ArenaFull,
}

impl std::fmt::Display for JitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JitError::CompilationFailed(msg) => write!(f, "JIT compilation failed: {}", msg),
            JitError::Unsupported(msg) => write!(f, "JIT cannot compile this: {}", msg),
            JitError::ArenaFull => write!(f, "the JIT's arena is full"),
        }
    }
}

impl std::error::Error for JitError {}

/// Where the JIT is with a function, or with a loop in one: counting calls
/// or iterations toward compiling it, compiled, or refused by the backend.
#[derive(Clone, Copy)]
enum Tier {
    Counting(u32),
    Compiled(CompiledEntry),
    Refused,
}

impl Tier {
    /// Count `n` more, and say whether that reaches `threshold`.
    fn count(&mut self, n: u32, threshold: u32) -> bool {
        match self {
            Tier::Counting(counted) => {
                *counted = counted.saturating_add(n);
                *counted >= threshold
            }
            Tier::Compiled(_) | Tier::Refused => false,
        }
    }

    /// How the interpreter is to go on, counting toward `threshold`; see
    /// `SitePolicy`.
    ///
    /// Counting asks again after as many as are lacking, so that with one
    /// site counting, compiling happens when it would have had every call
    /// been offered; with several, each counts on its own, and the first to
    /// finish reports what it counted.
    fn policy(self, threshold: u32) -> SitePolicy {
        match self {
            Tier::Counting(counted) => SitePolicy::Count(threshold.saturating_sub(counted).max(1)),
            Tier::Compiled(entry) => SitePolicy::Enter(entry),
            Tier::Refused => SitePolicy::Interpret,
        }
    }
}

/// The JIT: counts calls, compiles hot functions, and runs what it compiled.
///
/// Single-threaded, so no synchronization.
pub struct JitEngine {
    /// Where each function is.
    ///
    /// `LookupMap` because this is probed on every call that reaches the
    /// dispatcher and again on every call out of compiled code.
    states: LookupMap<FuncIdentity, Tier>,
    /// Cranelift JIT compiler.
    compiler: JitCompiler,
    /// Call count threshold for triggering compilation.
    threshold: u32,
    /// Compilation statistics.
    stats: JitStats,
    /// Whether to count each call offered to the jit in `stats`.
    count_calls: bool,
    /// Iterations of a loop, in all the calls running it, before the frame
    /// that runs the last of them goes on in compiled code.
    osr_threshold: u32,
    /// Where each loop the interpreter has asked about is, by its function
    /// and header. Refused where the backend cannot enter at the header; see
    /// `codegen::OsrSpec`.
    loops: LookupMap<(FuncIdentity, BlockId), Tier>,
    /// Whether a call to a generic counts toward, and enters, the generic's
    /// instance at the call's binding rather than the generic; see
    /// `instances`.
    specialize: bool,
    /// The instances made, when specializing.
    instances: instances::Instances,
}

/// Calls before compiling a function, for a dispatcher configured by default.
pub const DEFAULT_JIT_THRESHOLD: u32 = 100;

/// Loop iterations before compiling an entry at the loop, unless set.
pub const DEFAULT_OSR_THRESHOLD: u32 = 1000;

/// How many functions each of the report's tables lists, for
/// `CallDispatcher::report`.
const REPORT_TOP: usize = 10;

/// How hard Cranelift works on the code it generates: its `opt_level`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JitOptLevel {
    None,
    #[default]
    Speed,
    SpeedAndSize,
}

impl JitOptLevel {
    /// The setting's value as Cranelift spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            JitOptLevel::None => "none",
            JitOptLevel::Speed => "speed",
            JitOptLevel::SpeedAndSize => "speed_and_size",
        }
    }
}

impl std::str::FromStr for JitOptLevel {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        [JitOptLevel::None, JitOptLevel::Speed, JitOptLevel::SpeedAndSize].into_iter()
            .find(|level| level.as_str() == s)
            .ok_or_else(|| format!("no opt level `{s}`: none, speed or speed_and_size"))
    }
}

impl JitEngine {
    /// Create a new JIT engine with the specified compilation threshold.
    pub fn new(threshold: u32) -> Result<Self, JitError> {
        Self::with_opt_level(threshold, JitOptLevel::default())
    }

    /// Create a JIT engine that has Cranelift work as hard as `opt_level` says.
    pub fn with_opt_level(threshold: u32, opt_level: JitOptLevel) -> Result<Self, JitError> {
        Self::with_arena(threshold, opt_level, compiler::JIT_ARENA_SIZE)
    }

    /// Create a JIT engine whose code and data have `arena_size` bytes, for a
    /// test that fills them.
    pub fn with_arena_size(threshold: u32, arena_size: usize) -> Result<Self, JitError> {
        Self::with_arena(threshold, JitOptLevel::default(), arena_size)
    }

    fn with_arena(threshold: u32, opt_level: JitOptLevel, arena_size: usize) -> Result<Self, JitError> {
        Ok(Self {
            states: LookupMap::default(),
            compiler: JitCompiler::new(opt_level, arena_size)?,
            threshold,
            stats: JitStats::default(),
            count_calls: false,
            osr_threshold: DEFAULT_OSR_THRESHOLD,
            loops: LookupMap::default(),
            specialize: true,
            instances: instances::Instances::default(),
        })
    }

    /// Move a generic up from its code over descriptors to an instance at
    /// each binding it is hot at.
    ///
    /// The generic is compiled over descriptors as any function is, and
    /// counts its work (`codegen::TierUp`); an instance is compiled once the
    /// calls at its binding and the samples of the generic's work there come
    /// to the threshold, and calls at that binding enter it from then on.
    ///
    /// On by default.
    pub fn set_specialize(&mut self, specialize: bool) {
        self.specialize = specialize;
    }

    /// Set how many units of work a generic's compiled code counts between
    /// samples of the binding it runs at, when specializing; see
    /// `codegen::TierUp`. Tests set 1, to take a sample at every one.
    pub fn set_work_sample(&mut self, units: i32) {
        self.compiler.set_work_sample(units);
    }

    /// How much work a generic's code counts until its next sample; see
    /// `JitCompiler::next_count`.
    pub(crate) fn next_count(&mut self) -> i32 {
        self.compiler.next_count()
    }

    /// Whether the backend declined to compile `func`.
    pub(crate) fn refused(&self, func: FuncIdentity) -> bool {
        matches!(self.states.get(&func), Some(Tier::Refused))
    }

    /// The calls `func`, running in `ctx`, makes to generics at concrete
    /// bindings that are to call instances instead, when specializing: each
    /// one whose instance can be made and has not been refused.
    fn instance_callees(
        &mut self,
        func: &IrCodeUnit,
        ctx: &ExecutionContext<'_>,
        registry: &FunctionRegistry,
    ) -> Vec<compiler::InstanceCallee> {
        if !self.specialize {
            return Vec::new();
        }
        let mut callees: Vec<compiler::InstanceCallee> = Vec::new();
        for instr in func.blocks.iter().flat_map(|b| &b.instructions) {
            let datalove_datafun_ir::Instruction::Call { func: code_ref, bindings, .. } = instr else {
                continue;
            };
            if bindings.is_empty() || bindings.iter().any(|b| b.is_dynamic())
                || callees.iter().any(|c| c.code_ref == *code_ref && c.bindings == *bindings)
            {
                continue;
            }
            let generic = ctx.get_unit(code_ref, registry);
            if generic.function_context().is_none() {
                continue;
            }
            let base = FuncIdentity::of(code_ref, ctx.unit());
            let Some(id) = self.instances.by_types(base, generic, bindings.clone().into()) else {
                continue;
            };
            let key = FuncIdentity::Instance { id };
            if matches!(self.states.get(&key), Some(Tier::Refused)) {
                continue;
            }
            callees.push(compiler::InstanceCallee {
                code_ref: code_ref.clone(),
                bindings: bindings.clone(),
                key,
                unit: std::sync::Arc::clone(&self.instances.instance(id).unit),
            });
        }
        callees
    }

    /// Count a call to `func`, which is `key`, which may compile it; when
    /// specializing, `instance` is the generic's instance at the call's
    /// binding.
    ///
    /// The call counts toward the instance, and is to enter it once it is
    /// compiled. It counts toward the generic too, whichever binding it is at,
    /// and until the instance is compiled is to enter the generic's code, over
    /// descriptors, once that is: so the generic is compiled once it is hot at
    /// all its bindings together, an instance warms up in compiled code, and
    /// only an instance that is hot itself is compiled. Returns what the call
    /// is to enter or be interpreted as, what that came to, and whether it is
    /// the instance.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_generic_call(
        &mut self,
        key: FuncIdentity,
        func: &IrCodeUnit,
        instance: Option<&(FuncIdentity, std::sync::Arc<IrCodeUnit>)>,
        weight: u32,
        ctx: &ExecutionContext<'_>,
        registry: &FunctionRegistry,
        interp: &mut IrInterpreter,
    ) -> Result<(FuncIdentity, Recorded, bool), JitError> {
        let generic = self.record_call(key, func, weight, ctx, registry, interp)?;
        if let Some((instance, unit)) = instance {
            let recorded = self.record_call(*instance, unit, weight, ctx, registry, interp)?;
            if let Recorded::Compiled { .. } = recorded {
                return Ok((*instance, recorded, true));
            }
        }
        Ok((key, generic, false))
    }

    /// The identity `func`'s compiled code counts its work under, if it does:
    /// a generic's, when specializing. See `codegen::TierUp`.
    fn counts_work(&self, key: FuncIdentity, func: &IrCodeUnit) -> Option<FuncIdentity> {
        let generic = func.function_context().is_some_and(|ctx| ctx.type_param_count > 0);
        (self.specialize && generic).then_some(key)
    }

    /// Credit the instance of `func`, which is `key`, at the binding
    /// `type_params` describe with a sample of the work its generic's
    /// compiled code has done, which may compile it; see
    /// `__jit_generic_hot`. Nothing for a binding that has no instance.
    pub(crate) fn credit_instance(
        &mut self,
        key: FuncIdentity,
        func: &IrCodeUnit,
        type_params: &[*const datalove_rtdt::TyDesc],
        ctx: &ExecutionContext<'_>,
        registry: &FunctionRegistry,
        interp: &mut IrInterpreter,
    ) -> Result<(), JitError> {
        self.stats.work_samples += 1;
        let Some((instance, unit)) = self.specialized(key, func, type_params, interp) else {
            return Ok(());
        };
        let recorded = self.record_call(instance, &unit, instances::WORK_SAMPLE_WEIGHT, ctx, registry, interp)?;
        // The generic's entry passes calls at this binding on to the instance
        // from now on, unless the instance has no result where the generic
        // has one -- a `T` returned and bound to `()` -- when the entries'
        // signatures differ.
        let same_result = |unit: &IrCodeUnit| {
            unit.function_context().is_some_and(|ctx| datalove_datafun_cranelift::codegen::has_result(&ctx.return_type))
        };
        if let Recorded::Compiled { entry, .. } = recorded && same_result(func) == same_result(&unit) {
            self.compiler.pass_on(key, type_params, entry.code_ptr);
        }
        Ok(())
    }

    /// What a call to `func`, which is `key`, at the binding `type_params`
    /// describe, is counted and run as when compiled: the instance at that
    /// binding, when specializing and there is one that has not been refused.
    ///
    /// `None` leaves the call to the generic, whose descriptors it takes.
    pub(crate) fn specialized(
        &mut self,
        key: FuncIdentity,
        func: &IrCodeUnit,
        type_params: &[*const datalove_rtdt::TyDesc],
        interp: &mut IrInterpreter,
    ) -> Option<(FuncIdentity, std::sync::Arc<IrCodeUnit>)> {
        if !self.specialize || type_params.is_empty() {
            return None;
        }
        let (instance, unit) = self.instances.get(key, func, type_params, interp)?;
        // An instance the backend declined is no better than its generic, which
        // may yet compile.
        (!matches!(self.states.get(&instance), Some(Tier::Refused))).then_some((instance, unit))
    }

    /// Set how many iterations of a loop make it worth entering compiled code
    /// at its header.
    pub fn set_osr_threshold(&mut self, iterations: u32) {
        self.osr_threshold = iterations;
    }

    /// What to do about a loop the interpreter has run `iterations` more of;
    /// see `CallDispatcher::loop_policy`.
    ///
    /// Counts toward the threshold across every call running the loop, and
    /// once it is reached compiles an entry at the header for the frame that
    /// asked, which every later frame to ask is given too.
    pub fn loop_policy(
        &mut self,
        func: FuncIdentity,
        body: &IrCodeUnit,
        header: BlockId,
        iterations: u32,
        call_ctx: DispatchCallContext<'_, '_>,
    ) -> Result<SitePolicy, InterpError> {
        let tier = self.loops.entry((func, header)).or_insert(Tier::Counting(0));
        if !tier.count(iterations, self.osr_threshold) {
            return Ok(tier.policy(self.osr_threshold));
        }

        let layout = call_ctx.interp.layout_for(func, body);
        let spec = datalove_datafun_cranelift::codegen::OsrSpec {
            header,
            param_offsets: layout.param_offsets.C(),
            table_offset: layout.table_offset,
        };
        let start = Instant::now();
        let instances = self.instance_callees(body, call_ctx.exec_ctx, call_ctx.registry);
        let count_as = self.counts_work(func, body);
        let tier = self.loops.get_mut(&(func, header)).expect("counted above");
        match self.compiler.compile_osr(body, call_ctx.exec_ctx, call_ctx.registry, call_ctx.interp, &instances, count_as, spec) {
            Ok(CompiledCode { entry: code_ptr, uses_sret, code_size, .. }) => {
                let compile_time = start.elapsed();
                self.stats.osr_compiled_count += 1;
                self.stats.total_compile_time += compile_time;
                self.stats.total_code_size += code_size;
                let f = self.stats.function(func, &body.name);
                *f.osr_compile_time.get_or_insert_default() += compile_time;
                *tier = Tier::Compiled(CompiledEntry { code_ptr, uses_sret, at_loop: true });
            }
            Err(JitError::Unsupported(why)) => {
                self.stats.osr_refused_count += 1;
                self.stats.function(func, &body.name).osr_refusals.push((header, why));
                *tier = Tier::Refused;
            }
            Err(JitError::ArenaFull) => {
                self.stats.arena_full = true;
                *tier = Tier::Refused;
            }
            Err(e) => return Err(InterpError::RuntimeError(e.S())),
        }
        Ok(tier.policy(self.osr_threshold))
    }

    /// Count every call offered to the jit, by function, in `stats`.
    ///
    /// Off by default: it is a second table probe on every call.
    pub fn count_calls(&mut self) {
        self.count_calls = true;
    }

    /// Count a call in `stats` if calls are being counted.
    #[inline]
    pub(crate) fn note_call(&mut self, key: FuncIdentity, func: &IrCodeUnit, from: CallFrom, native: bool, weight: u32) {
        if self.count_calls {
            self.stats.count_call(key, &func.name, from, native, weight);
        }
    }

    /// Forget the functions `which` picks, and their loops, whose bodies have
    /// been replaced; see `CallDispatcher::bodies_replaced`.
    fn forget(&mut self, mut which: impl FnMut(&FuncIdentity) -> bool) {
        // An instance goes with its generic.
        let instances = self.instances.forget(&mut which);
        let mut which = |f: &FuncIdentity| match f {
            FuncIdentity::Instance { id } => instances.contains(id),
            other => which(other),
        };
        self.states.retain_unordered(|f, _| !which(f));
        self.loops.retain_unordered(|(f, _), _| !which(f));
        self.compiler.forget(which);
    }

    /// How a planned call site is to make its calls to `func`; see
    /// `CallDispatcher::site_policy` and `Tier::policy`.
    pub fn site_policy(
        &self,
        func: FuncIdentity,
        body: &IrCodeUnit,
        bindings: Option<&[*const datalove_rtdt::TyDesc]>,
    ) -> SitePolicy {
        let generic = body.function_context().is_some_and(|ctx| ctx.type_param_count > 0);
        // When specializing, a site at one binding counts its calls toward the
        // instance at that binding, and enters it once it is compiled. Until
        // then it runs the generic as any site does -- interpreted, or entered
        // once compiled -- and offers a call to the dispatcher once as many
        // have been made as the instance lacks, or the generic, whichever is
        // fewer. The instance is made by the first call it offers.
        //
        // A site that binds the generic to its caller's type parameters says
        // its binding only by offering a call, and runs the generic as any
        // site does.
        if self.specialize && generic && let Some(bindings) = bindings {
            let instance = self.instances.find(func, bindings);
            let lacking = match instance.map(|i| self.states.get(&i)) {
                Some(Some(Tier::Compiled(entry))) => {
                    return SitePolicy::EnterInstance(instance.expect("found"), *entry);
                }
                Some(Some(Tier::Refused)) => None,
                Some(Some(Tier::Counting(counted))) => Some(self.threshold.saturating_sub(*counted).max(1)),
                Some(None) | None => Some(self.threshold),
            };
            if let Some(lacking) = lacking {
                return match self.states.get(&func) {
                    Some(Tier::Compiled(entry)) => SitePolicy::EnterCounting(*entry, lacking),
                    Some(Tier::Counting(counted)) => {
                        SitePolicy::Count(lacking.min(self.threshold.saturating_sub(*counted).max(1)))
                    }
                    Some(Tier::Refused) | None => SitePolicy::Count(lacking),
                };
            }
        }
        match self.states.get(&func) {
            Some(tier) => tier.policy(self.threshold),
            None if !bridge::enterable(body) => SitePolicy::Interpret,
            None => Tier::Counting(0).policy(self.threshold),
        }
    }

    /// Enter compiled code, from a planned call or at a loop header; see
    /// `CallDispatcher::call_compiled`.
    pub fn call_compiled(
        &mut self,
        func: FuncIdentity,
        entry: CompiledEntry,
        words: &[usize],
        call_ctx: DispatchCallContext<'_, '_>,
    ) -> Result<(), InterpError> {
        if self.count_calls {
            let f = self.stats.functions.get_mut(&func).expect("a compiled function has its stats");
            if entry.at_loop {
                f.loops_entered += 1;
            } else {
                f.entered += 1;
                f.planned += 1;
            }
        }
        // What the code's stubs call back into the interpreter with, for the
        // length of the call. A planned call is never to a function of an
        // earlier unit, and a loop is entered in the frame running it, so the
        // code runs in the context it was given.
        let mut dispatch_ctx = DispatchContext {
            jit_engine: self,
            interp: call_ctx.interp,
            exec_ctx: call_ctx.exec_ctx,
            registry: call_ctx.registry,
            frames: call_ctx.frames,
        };
        // SAFETY: the context outlives the call, and is cleared after it.
        let rt = dispatch_ctx.interp.runtime_handle();
        trampoline::entering(rt);
        let previous = unsafe { set_dispatch_context(&mut dispatch_ctx) };
        // SAFETY: the interpreter planned `words` from the signature the code
        // was compiled to.
        unsafe { bridge::call_words(entry.code_ptr, words) };
        restore_dispatch_context(previous);
        trampoline::take_abandonment(rt)
    }

    /// Register a native rider function symbol for JIT resolution.
    ///
    /// Call this after loading rider libraries and before executing code
    /// that calls native rider functions.
    pub fn register_native_symbol(&self, name: &str, addr: *const u8) {
        self.compiler.register_native_symbol(name, addr);
    }

    /// Hold what a registered native symbol's code lives in.
    ///
    /// Needed because the address is emitted into compiled code, which outlives
    /// the symbol table it was looked up in. See `JitCompiler::code_owners`.
    pub fn hold_code_owner(&self, owner: std::sync::Arc<dyn std::any::Any + Send + Sync>) {
        self.compiler.hold_code_owner(owner);
    }

    /// Get compilation statistics.
    pub fn stats(&self) -> &JitStats {
        &self.stats
    }

    /// Get the compilation threshold.
    pub fn threshold(&self) -> u32 {
        self.threshold
    }

    /// Count `weight` calls to `func`, compiling it once it is hot.
    ///
    /// The weight is more than one for a call a planned call site offers on
    /// behalf of the ones it made without asking (`SitePolicy::Count`).
    /// `ctx` is the context `func` runs in, which is where the callees its
    /// stubs name are looked up. A function the backend declines, or one too
    /// wide to be entered from the interpreter, is marked so that it is not
    /// asked about again. An error is a compilation that went wrong, not one
    /// that was declined.
    pub fn record_call(
        &mut self,
        key: FuncIdentity,
        func: &IrCodeUnit,
        weight: u32,
        ctx: &ExecutionContext<'_>,
        registry: &FunctionRegistry,
        interp: &mut IrInterpreter,
    ) -> Result<Recorded, JitError> {
        // A function too wide to be entered is one there is no point compiling.
        // Asked here rather than at the call, so that every way in agrees and
        // agrees before the work is done: finding out at the call meant a
        // program that ran under the interpreter failed under the jit.
        if !bridge::enterable(func) {
            self.states.insert(key, Tier::Refused);
            return Ok(Recorded::Interpret);
        }

        let tier = self.states.entry(key).or_insert(Tier::Counting(0));
        if let Tier::Compiled(entry) = *tier {
            return Ok(Recorded::Compiled { entry, compiled_now: None });
        }
        if !tier.count(weight, self.threshold) {
            return Ok(Recorded::Interpret);
        }

        let start = Instant::now();
        let instances = self.instance_callees(func, ctx, registry);
        let count_as = self.counts_work(key, func);
        let tier = self.states.get_mut(&key).expect("counted above");
        match self.compiler.compile_function(func, ctx, registry, interp, &instances, count_as) {
            Ok(CompiledCode { entry: code_ptr, uses_sret, code_size, internal }) => {
                let compile_time = start.elapsed();
                self.stats.compiled_count += 1;
                self.stats.instances_compiled += matches!(key, FuncIdentity::Instance { .. }) as u32;
                self.stats.total_compile_time += compile_time;
                self.stats.total_code_size += code_size;
                let f = self.stats.function(key, &func.name);
                f.compile_time = Some(compile_time);
                f.code_size = code_size;

                let entry = CompiledEntry { code_ptr, uses_sret, at_loop: false };
                *tier = Tier::Compiled(entry);
                self.compiler.publish(key, internal);
                Ok(Recorded::Compiled { entry, compiled_now: Some(code_size) })
            }
            Err(JitError::Unsupported(why)) => {
                // Not a failure: the function is left to the interpreter, and
                // asking again at every call would recompile it every time.
                *tier = Tier::Refused;
                self.stats.refused_count += 1;
                self.stats.function(key, &func.name).refusal = Some(why);
                Ok(Recorded::Interpret)
            }
            Err(JitError::ArenaFull) => {
                // Not a failure either: what is compiled goes on running,
                // and the rest is interpreted.
                *tier = Tier::Refused;
                self.stats.arena_full = true;
                Ok(Recorded::Interpret)
            }
            Err(e) => Err(e),
        }
    }

    /// Offer a call the interpreter is making to compiled code.
    ///
    /// Counts the call, compiles the function if it is now hot, and runs it if
    /// it is compiled and `use_compiled` agrees. Every dispatcher goes through
    /// here, so they agree on the context a callee is compiled and run in and
    /// on what a refusal means; they differ only in whether they ask and
    /// whether they then use what they get.
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_with(
        &mut self,
        code_ref: &CodeRef,
        func: &IrCodeUnit,
        args: &[*mut u8],
        ret_dest: Destination,
        rt_handle: LocalRtHandle,
        call_ctx: DispatchCallContext<'_, '_>,
        use_compiled: impl FnOnce() -> bool,
    ) -> JitDispatch {
        let key = FuncIdentity::of(code_ref, call_ctx.exec_ctx.unit());
        let callee_ctx = call_ctx.exec_ctx.for_callee(code_ref, call_ctx.registry);
        // When specializing, the call counts toward the instance at its
        // binding, which takes no descriptors, as well as toward the generic;
        // the interpreter runs the generic, with them.
        let instance = self.specialized(key, func, call_ctx.type_params, call_ctx.interp);
        let recorded = self.record_generic_call(
            key, func, instance.as_ref(), call_ctx.weight, &callee_ctx, call_ctx.registry, call_ctx.interp);
        let (key, recorded, func, type_params) = match recorded {
            Ok((key, recorded, true)) => {
                let (_, unit) = instance.as_ref().expect("entering the instance there is");
                (key, Ok(recorded), &**unit, &[][..])
            }
            Ok((key, recorded, false)) => (key, Ok(recorded), func, call_ctx.type_params),
            Err(e) => (key, Err(e), func, call_ctx.type_params),
        };
        match recorded {
            Err(e) => JitDispatch {
                result: DispatchResult::Handled(Err(InterpError::RuntimeError(e.S()))),
            },
            Ok(Recorded::Interpret) => {
                self.note_call(key, func, CallFrom::Interpreter, false, call_ctx.weight);
                JitDispatch { result: DispatchResult::NotHandled }
            }
            Ok(Recorded::Compiled { entry, .. }) => {
                if !use_compiled() {
                    self.note_call(key, func, CallFrom::Interpreter, false, call_ctx.weight);
                    return JitDispatch { result: DispatchResult::NotHandled };
                }
                // Of what the call stands for, the rest ran in the interpreter.
                if call_ctx.weight > 1 {
                    self.note_call(key, func, CallFrom::Interpreter, false, call_ctx.weight - 1);
                }
                self.note_call(key, func, CallFrom::Interpreter, true, 1);
                // What the code's stubs call back into the interpreter with,
                // for the length of the call.
                let mut dispatch_ctx = DispatchContext {
                    jit_engine: self,
                    interp: call_ctx.interp,
                    exec_ctx: &callee_ctx,
                    registry: call_ctx.registry,
                    frames: call_ctx.frames,
                };
                trampoline::entering(rt_handle);
                // SAFETY: the context outlives the call, and is cleared after it.
                let previous = unsafe { set_dispatch_context(&mut dispatch_ctx) };
                // SAFETY: code_ptr is compiled code for `func`, whose arguments
                // these are.
                unsafe {
                    bridge::call_jit(
                        entry.code_ptr, entry.uses_sret, rt_handle, args, ret_dest, type_params,
                    )
                };
                restore_dispatch_context(previous);
                JitDispatch { result: DispatchResult::Handled(trampoline::take_abandonment(rt_handle)) }
            }
        }
    }
}

/// What recording a call found out about the function.
pub enum Recorded {
    /// Run it in the interpreter: it has not been called often enough yet, or
    /// it cannot be compiled.
    Interpret,
    /// Run its compiled code.
    Compiled {
        entry: CompiledEntry,
        /// The size of the code, when this call is the one that compiled it.
        compiled_now: Option<usize>,
    },
}

/// What `JitEngine::dispatch_with` did with a call.
pub struct JitDispatch {
    /// What to tell the interpreter.
    pub result: DispatchResult,
}

#[cfg(test)]
mod tests {
    use super::*;
    use datalove_datafun_ir::{
        IrBlock, Instruction, Terminator, Operand,
        ValueId, BlockId, ConstValue, IrType, IrCodeUnit,
        CodeUnitId, CodeUnitContext, FunctionContext, SymbolTable,
    };
    use datalove_datafun_interp::{
        ExecutionContext, FrameStore, FunctionRegistry, IrInterpreter,
    };

    /// Helper to create a function code unit for tests.
    fn make_func_unit(
        id: u32,
        name: &str,
        params: Vec<datalove_datafun_ir::ParamId>,
        param_types: Vec<IrType>,
        return_type: IrType,
        blocks: Vec<IrBlock>,
        value_types: Vec<IrType>,
    ) -> IrCodeUnit {
        IrCodeUnit {
            id: CodeUnitId(id),
            name: name.S(),
            blocks,
            value_count: value_types.len() as u32,
            slot_count: 0,
            value_types,
            slot_types: vec![],
            tracked_slots: vec![],
            const_values: vec![],
            symbols: SymbolTable::default(),
            context: CodeUnitContext::Function(FunctionContext {
                params,
                param_modes: vec![datalove_datafun_ir::ParamMode::In; param_types.len()],
                param_types,
                return_type,
                tracked_params: vec![],
            type_param_count: 0,
            descriptor_table: Vec::new(),
            inline: false,
            }),
            nested_units: vec![],
        }
    }

    fn make_test_function() -> IrCodeUnit {
        // fn test() -> i32 { 42 }
        make_func_unit(
            0,
            "test",
            vec![],
            vec![],
            IrType::I32,
            vec![IrBlock {
                id: BlockId(0),
                params: vec![],
                instructions: vec![
                    Instruction::Const { dest: ValueId(0), value: ConstValue::I32(42) },
                ],
                terminator: Terminator::Return {
                    value: Some(Operand::Value(ValueId(0))),
                },
            }],
            vec![IrType::I32],
        )
    }

    /// Record one call to `func`, a function with nothing to call, as unit 0's
    /// function 0.
    fn record(jit: &mut JitEngine, func: &IrCodeUnit) -> Recorded {
        let ctx = ExecutionContext::new(0, std::slice::from_ref(func));
        let registry = FunctionRegistry::new();
        let key = FuncIdentity::Unit { unit: 0, id: CodeUnitId(0) };
        let mut interp = IrInterpreter::new();
        jit.record_call(key, func, 1, &ctx, &registry, &mut interp).expect("compilation failed")
    }

    #[test]
    fn test_jit_engine_creation() {
        let jit = JitEngine::new(100);
        assert!(jit.is_ok());
    }

    #[test]
    fn test_call_counting() {
        let mut jit = JitEngine::new(3).X();
        let func = make_test_function();

        // First two calls should not trigger compilation.
        assert!(matches!(record(&mut jit, &func), Recorded::Interpret));
        assert!(matches!(record(&mut jit, &func), Recorded::Interpret));

        // Third call should trigger compilation.
        match record(&mut jit, &func) {
            Recorded::Compiled { entry, compiled_now } => {
                assert!(!entry.code_ptr.is_null(), "compiled code pointer should not be null");
                assert!(compiled_now.is_some(), "this call compiled it");
            }
            Recorded::Interpret => panic!("expected compilation at threshold"),
        }
        // And the fourth finds it compiled.
        assert!(matches!(record(&mut jit, &func), Recorded::Compiled { compiled_now: None, .. }));
    }

    /// A function borrowing a static const compiles, against the address the
    /// interpreter's pool built it at, rather than being left to the
    /// interpreter.
    #[test]
    fn test_static_const_compiles_against_the_pool() {
        let value = std::sync::Arc::new(ConstValue::List(vec![
            ConstValue::String("a".into()), ConstValue::String("b".into()),
        ]));
        let list = IrType::List(Box::new(IrType::String));
        let func = make_func_unit(
            0, "borrows", vec![], vec![], list.C(),
            vec![IrBlock {
                id: BlockId(0),
                params: vec![],
                instructions: vec![
                    Instruction::StaticRef { dest: ValueId(0), value: datalove_datafun_ir::SharedConst(value.C()) },
                    Instruction::Clone { dest: ValueId(1), src: Operand::ValueRef(ValueId(0)) },
                ],
                terminator: Terminator::Return { value: Some(Operand::Value(ValueId(1))) },
            }],
            vec![IrType::Ref(Box::new(list.C())), list.C()],
        );

        let mut jit = JitEngine::new(1).X();
        let mut interp = IrInterpreter::new();
        let ctx = ExecutionContext::new(0, std::slice::from_ref(&func));
        let registry = FunctionRegistry::new();
        let key = FuncIdentity::Unit { unit: 0, id: CodeUnitId(0) };
        let recorded = jit.record_call(key, &func, 1, &ctx, &registry, &mut interp)
            .expect("compilation failed");
        assert!(matches!(recorded, Recorded::Compiled { .. }), "refused rather than compiled");

        // Compiling it built the value, so asking again finds the same one.
        let first = interp.static_const(&value, &list).X();
        let again = interp.static_const(&std::sync::Arc::new((*value).C()), &list).X();
        assert_eq!(first, again, "equal values share one entry");
    }

    #[test]
    fn test_compilation_produces_code() {
        let mut jit = JitEngine::new(1).X(); // Compile immediately
        let func = make_test_function();

        match record(&mut jit, &func) {
            Recorded::Compiled { entry, .. } => {
                assert!(!entry.code_ptr.is_null());
                assert!(entry.uses_sret, "all non-Unit returns use sret");
            }
            Recorded::Interpret => panic!("expected immediate compilation"),
        }
    }

    #[test]
    fn test_execute_jit_code() {
        // Create runtime FIRST, like the integration test does.
        let runtime = datalove_rt::rust::Runtime::new();

        let mut jit = JitEngine::new(1).X();
        let func = make_test_function();

        // Compile the function.
        let Recorded::Compiled { entry: CompiledEntry { code_ptr, uses_sret, .. }, .. } = record(&mut jit, &func) else {
            panic!("expected immediate compilation");
        };
        assert!(uses_sret, "all non-Unit returns use sret");

        // Runtime is already created.
        let rt_handle = runtime.handle();

        // Allocate space for return value.
        let mut result_buf: usize = 0;
        let ret_dest = Destination {
            ptr: &mut result_buf as *mut usize as *mut u8,
            tydesc: std::ptr::null(),
        };

        // Call the JIT code. Result written to ret_dest via sret.
        unsafe {
            bridge::call_jit(code_ptr, uses_sret, rt_handle, &[], ret_dest, &[]);
        }

        // Extract i32 from the buffer.
        let result = result_buf as i32;
        assert_eq!(result, 42, "test function should return 42");
    }

    /// Test full integration: interpreter -> dispatcher -> JIT.
    #[test]
    fn test_interpreter_jit_integration() {
        use datalove_datafun_interp::{
            IrInterpreter, ExecutionContext, FunctionRegistry, FrameStore,
        };
        use datalove_datafun_ir::ParamId;

        // Create callee: fn identity(a: i32) -> i32 { a }
        // Note: We use identity instead of arithmetic because fixed-width
        // integer arithmetic widens to Int; arithmetic on i32 uses BinOpChecked.
        let identity_fn = make_func_unit(
            0,
            "identity",
            vec![ParamId(0)],
            vec![IrType::I32],
            IrType::I32,
            vec![IrBlock {
                id: BlockId(0),
                params: vec![],
                instructions: vec![],
                terminator: Terminator::Return {
                    value: Some(Operand::Param(ParamId(0))),
                },
            }],
            vec![],
        );

        // Create caller: fn main() -> i32 { identity(42) }
        let main_fn = make_func_unit(
            1,
            "main",
            vec![],
            vec![],
            IrType::I32,
            vec![IrBlock {
                id: BlockId(0),
                params: vec![],
                instructions: vec![
                    Instruction::Const { dest: ValueId(0), value: ConstValue::I32(42) },
                    Instruction::Call {
                        dest: ValueId(1),
                        func: CodeRef::Local(CodeUnitId(0)),
                        args: vec![
                            Operand::Value(ValueId(0)),
                        ],
                        bindings: Vec::new(),
                    },
                ],
                terminator: Terminator::Return {
                    value: Some(Operand::Value(ValueId(1))),
                },
            }],
            vec![IrType::I32, IrType::I32],
        );

        // Set up interpreter with JIT dispatcher (threshold=1: compile on first call).
        let jit = JitEngine::new(1).expect("JitEngine creation failed");
        let mut interp = IrInterpreter::new_with_options(
            datalove_rt::c::DebugOutputMode::Disabled,
            Some(Box::new(jit)),
        );

        // Set up execution context with both functions.
        let functions: Vec<IrCodeUnit> = vec![identity_fn, main_fn.C()];
        let ctx = ExecutionContext::new(0, &functions);
        let registry = FunctionRegistry::new();
        let mut frames = FrameStore::new();

        // Prepare return destination.
        let mut result: usize = 0; // usize for alignment
        let ret_tydesc = interp.tydesc_table_mut().get_or_create(&IrType::I32);
        let ret_dest = Destination {
            ptr: &mut result as *mut usize as *mut u8,
            tydesc: ret_tydesc,
        };

        // Execute main, which calls identity(42).
        // The call to identity should go through the JIT dispatcher.
        interp.call_in_context(&main_fn, None, vec![], ret_dest, &ctx, &registry, &mut frames)
            .expect("execution failed");

        // Verify result.
        assert_eq!(result as i32, 42, "identity(42) should equal 42");
    }

    /// Test JIT code calling back to interpreter via trampoline.
    ///
    /// This test:
    /// 1. Compiles `main()` to JIT (which calls `identity()`)
    /// 2. `identity()` is NOT compiled, so the call goes through the trampoline
    /// 3. The trampoline dispatches to the interpreter
    /// 4. Result flows back through the trampoline to JIT code
    #[test]
    fn test_jit_calls_interpreter() {
        use datalove_datafun_ir::ParamId;

        // Create callee: fn identity(a: i32) -> i32 { a }
        // Note: We use identity instead of arithmetic because fixed-width
        // integer arithmetic widens to Int; arithmetic on i32 uses BinOpChecked.
        let identity_fn = make_func_unit(
            0,
            "identity",
            vec![ParamId(0)],
            vec![IrType::I32],
            IrType::I32,
            vec![IrBlock {
                id: BlockId(0),
                params: vec![],
                instructions: vec![],
                terminator: Terminator::Return {
                    value: Some(Operand::Param(ParamId(0))),
                },
            }],
            vec![],
        );

        // Create caller: fn main() -> i32 { identity(42) }
        let main_fn = make_func_unit(
            1,
            "main",
            vec![],
            vec![],
            IrType::I32,
            vec![IrBlock {
                id: BlockId(0),
                params: vec![],
                instructions: vec![
                    Instruction::Const { dest: ValueId(0), value: ConstValue::I32(42) },
                    Instruction::Call {
                        dest: ValueId(1),
                        func: CodeRef::Local(CodeUnitId(0)),
                        args: vec![
                            Operand::Value(ValueId(0)),
                        ],
                        bindings: Vec::new(),
                    },
                ],
                terminator: Terminator::Return {
                    value: Some(Operand::Value(ValueId(1))),
                },
            }],
            vec![IrType::I32, IrType::I32],
        );

        // Set up context with both functions.
        let functions: Vec<IrCodeUnit> = vec![identity_fn, main_fn.C()];
        let ctx = ExecutionContext::new(0, &functions);
        let registry = FunctionRegistry::new();

        // Create JIT engine.
        let mut jit = JitEngine::new(1).expect("JitEngine creation failed");

        // The interpreter the code is compiled for and runs in: it points at
        // the interpreter's descriptors.
        let mut interp = IrInterpreter::new();

        // Compile main() with context (creates stub for identity()).
        let main_key = FuncIdentity::Unit { unit: 0, id: CodeUnitId(1) };
        let Recorded::Compiled { entry: CompiledEntry { code_ptr, uses_sret, .. }, .. } = jit
            .record_call(main_key, &main_fn, 1, &ctx, &registry, &mut interp)
            .expect("compilation failed")
        else {
            panic!("should compile on first call");
        };

        assert!(uses_sret, "all non-Unit returns use sret");

        // Set up the dispatch context.
        let mut frames = FrameStore::new();

        // Create dispatch context for the trampoline.
        let mut dispatch_ctx = DispatchContext {
            jit_engine: &mut jit,
            interp: &mut interp,
            exec_ctx: &ctx,
            registry: &registry,
            frames: &mut frames,
        };

        // Set the dispatch context.
        // SAFETY: context is valid for the duration of the call.
        let previous = unsafe { set_dispatch_context(&mut dispatch_ctx) };

        // Prepare return destination.
        let mut result: usize = 0;
        let ret_tydesc = dispatch_ctx.interp.tydesc_table_mut().get_or_create(&IrType::I32);
        let ret_dest = Destination {
            ptr: &mut result as *mut usize as *mut u8,
            tydesc: ret_tydesc,
        };

        // Get runtime handle.
        let rt_handle = dispatch_ctx.interp.runtime_handle();

        // Call the JIT-compiled main().
        // This will:
        // 1. Execute JIT code for main()
        // 2. main() calls identity() via stub
        // 3. Stub calls __jit_dispatch_call
        // 4. Dispatcher sees identity() is not compiled
        // 5. Dispatcher calls interpreter to execute identity()
        // 6. Result flows back through the chain
        // SAFETY: code_ptr is valid JIT code.
        unsafe {
            bridge::call_jit(code_ptr, uses_sret, rt_handle, &[], ret_dest, &[]);
        }

        // Clear dispatch context.
        restore_dispatch_context(previous);

        // Verify result: identity(42) = 42.
        assert_eq!(result as i32, 42, "identity(42) should equal 42");
    }
}

impl CallDispatcher for JitEngine {
    fn dispatch_call(
        &mut self,
        code_ref: &CodeRef,
        func: &IrCodeUnit,
        args: &[*mut u8],
        ret_dest: Destination,
        rt_handle: LocalRtHandle,
        call_ctx: DispatchCallContext<'_, '_>,
    ) -> DispatchResult {
        self.dispatch_with(code_ref, func, args, ret_dest, rt_handle, call_ctx, || true).result
    }

    fn site_policy(
        &mut self,
        func: FuncIdentity,
        body: &IrCodeUnit,
        bindings: Option<&[*const datalove_rtdt::TyDesc]>,
    ) -> SitePolicy {
        JitEngine::site_policy(self, func, body, bindings)
    }

    fn call_compiled(
        &mut self,
        func: FuncIdentity,
        entry: CompiledEntry,
        words: &[usize],
        call_ctx: DispatchCallContext<'_, '_>,
    ) -> Result<(), InterpError> {
        JitEngine::call_compiled(self, func, entry, words, call_ctx)
    }

    fn loop_policy(
        &mut self,
        func: FuncIdentity,
        body: &IrCodeUnit,
        header: BlockId,
        iterations: u32,
        call_ctx: DispatchCallContext<'_, '_>,
    ) -> Result<SitePolicy, InterpError> {
        JitEngine::loop_policy(self, func, body, header, iterations, call_ctx)
    }


    fn bodies_replaced(&mut self) {
        self.forget(|_| true);
    }

    fn natives_registered(&mut self, symbols: &[(String, *const u8)], owner: std::sync::Arc<dyn Any + Send + Sync>) {
        for (symbol, ptr) in symbols {
            self.register_native_symbol(symbol, *ptr);
        }
        self.hold_code_owner(owner);
    }

    fn unit_bodies_replaced(&mut self, units: &[u32]) {
        self.forget(|f| matches!(f, FuncIdentity::Unit { unit, .. } if units.contains(unit)));
    }

    fn code_memory(&self) -> Option<std::rc::Rc<dyn std::any::Any>> {
        Some(self.compiler.code_memory())
    }

    fn report(&self, module_path: &dyn Fn(datalove_datafun_ir::IrModuleId) -> Option<String>) -> Option<String> {
        Some(self.stats.report(REPORT_TOP, module_path))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
