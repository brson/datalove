//! JIT compiler wrapping Cranelift's JITModule.

use rmx::prelude::*;
use std::any::Any;
use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::rc::Rc;
use bct::lookup::{LookupMap, LookupSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cranelift_codegen::ir::{self as cl_ir, types as cl_types, InstBuilder, MemFlagsData};
use cranelift_codegen::isa::TargetIsa;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_jit::{JITBuilder, JITModule};

use crate::unwind::UnwindModule;
use cranelift_module::{FuncId, Linkage, Module};
use target_lexicon::Triple;

use datalove_datafun_ir::{CodeRef, CodeUnitId, Instruction, IrCodeUnit, IrModuleId, IrType};
use datalove_datafun_interp::{ExecutionContext, FuncIdentity, FunctionRegistry, IrInterpreter};
use datalove_datafun_cranelift::codegen::{self, build_signature_for_func, has_result};
use datalove_datafun_cranelift::CraneliftError;
use datalove_datafun_cranelift::runtime::RuntimeImports;
use datalove_datafun_cranelift::tydesc_emit::TyDescs;
use datalove_datafun_cranelift::types::{align_shift, PTR_ALIGN, PTR_TYPE};

use crate::trampoline::{self, EncodedFuncKey};
use crate::JitError;

/// A call to a generic at a concrete binding that a function being compiled
/// makes to the instance at that binding instead; see
/// `FunctionCompiler::set_instance_funcs`.
pub(crate) struct InstanceCallee {
    pub code_ref: CodeRef,
    pub bindings: Vec<IrType>,
    /// The instance's identity, `FuncIdentity::Instance`.
    pub key: FuncIdentity,
    pub unit: Arc<IrCodeUnit>,
}

/// Size of the contiguous memory arena for JIT code and data.
///
/// All JIT-compiled code and associated data (type descriptors, constants) are
/// allocated from this arena so that PC-relative references between them stay
/// within the x86_64 32-bit offset limit. If compilation fails with "jit memory
/// region exhausted", increase this value.
pub(crate) const JIT_ARENA_SIZE: usize = 64 * 1024 * 1024;

/// A symbol no other function in the jit module will have.
///
/// Functions arrive here one at a time from whatever modules the program
/// reached, and a module's function is named by its own name alone. Two
/// modules sharing one -- `list.get` and `map.get` -- would otherwise collide;
/// see `FunctionCompiler::compile_as`.
fn unique_symbol(func: &IrCodeUnit) -> String {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{}__jit{}", func.name, n)
}

/// Naming compiled code for `perf`, which otherwise sees only addresses.
///
/// With `DATALOVE_PERF_MAP` set, each function compiled is appended to
/// `/tmp/perf-<pid>.map` as its address, size and name, the format `perf report`
/// reads for code a JIT made. An entry at a loop header has `[osr]` after the
/// name.
mod perf_map {
    use std::io::Write;
    use std::sync::{Mutex, OnceLock};

    /// The map file, or none if `DATALOVE_PERF_MAP` is unset.
    fn file() -> Option<&'static Mutex<std::fs::File>> {
        static FILE: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();
        FILE.get_or_init(|| {
            std::env::var_os("DATALOVE_PERF_MAP")?;
            let path = format!("/tmp/perf-{}.map", std::process::id());
            let file = std::fs::OpenOptions::new().create(true).append(true).open(&path)
                .unwrap_or_else(|e| panic!("opening {path}: {e}"));
            Some(Mutex::new(file))
        }).as_ref()
    }

    pub(super) fn record(code: *const u8, size: usize, name: &str, osr: bool) {
        let Some(file) = file() else { return };
        let osr = if osr { " [osr]" } else { "" };
        writeln!(file.lock().unwrap(), "{:x} {:x} {name}{osr}", code.addr(), size)
            .expect("writing the perf map");
    }
}

/// Wrap a JIT compilation error with what was being done.
fn jit_err(context: &str, err: impl std::fmt::Display) -> JitError {
    JitError::CompilationFailed(format!("{context}: {err}"))
}

/// The arena the compiler's code and data are in, saying when it is full.
///
/// cranelift reports a full arena as an allocation error wherever the
/// allocation was, which by the time it reaches the compiler is text: a
/// module error in the codegen crate, rendered. This sees the allocation
/// itself fail instead.
struct Arena {
    inner: cranelift_jit::ArenaMemoryProvider,
    /// Set by the first allocation that does not fit, and never cleared.
    full: Arc<AtomicBool>,
}

impl cranelift_jit::JITMemoryProvider for Arena {
    fn allocate(&mut self, size: usize, align: u64, kind: cranelift_jit::JITMemoryKind) -> std::io::Result<*mut u8> {
        let allocated = self.inner.allocate(size, align, kind);
        if allocated.is_err() {
            self.full.store(true, Ordering::Relaxed);
        }
        allocated
    }

    unsafe fn free_memory(&mut self) {
        // SAFETY: as the caller's, whose contract this is.
        unsafe { self.inner.free_memory() }
    }

    fn finalize(&mut self, branch_protection: cranelift_jit::BranchProtection) -> cranelift_module::ModuleResult<()> {
        self.inner.finalize(branch_protection)
    }
}

/// Wrap a codegen error, keeping whether it says the function cannot be
/// compiled rather than that compiling it went wrong.
///
/// The two used to be told apart by looking for `unsupported:` in the rendered
/// message, which made the prose of an error load-bearing and meant a genuine
/// codegen bug that happened to be worded that way turned the jit off for that
/// function without saying so.
fn codegen_err(context: &str, err: CraneliftError) -> JitError {
    match err {
        CraneliftError::Unsupported(msg) => JitError::Unsupported(format!("{context}: {msg}")),
        other => jit_err(context, other),
    }
}

/// The memory a compiler's code and data are in, freed when the compiler
/// and every interpreter it was installed in are gone.
///
/// cranelift-jit frees a module's memory only when asked, by the unsafe
/// `JITModule::free_memory`, and otherwise leaks it on drop so that pointers
/// into it stay good: a 64 MB arena reserved, and what was compiled into it,
/// for every compiler. So the compiler hands its module here when it is
/// dropped, and the module is freed when the last share of this goes. The
/// compiler holds one and each interpreter it is installed in another; see
/// `CallDispatcher::code_memory` for why that is when no pointer into the
/// memory is left.
#[derive(Default)]
pub struct CodeMemory(RefCell<Option<UnwindModule>>);

impl Drop for CodeMemory {
    fn drop(&mut self) {
        if let Some(module) = self.0.get_mut().take() {
            // SAFETY: the compiler is gone, so nothing compiles into the
            // memory or enters its code, and so is every interpreter it ran
            // in, with every frame and call site that could. No value points
            // into it: the descriptors code points at are the interpreter's.
            unsafe { module.free_memory() };
        }
    }
}

/// JIT compiler using Cranelift.
pub struct JitCompiler {
    /// JIT module for in-memory code generation, handed to `memory` when the
    /// compiler is dropped.
    jit_module: ManuallyDrop<UnwindModule>,
    /// Where `jit_module` goes when the compiler is dropped.
    memory: Rc<CodeMemory>,
    /// Target ISA.
    isa: Arc<dyn TargetIsa>,
    /// Runtime function imports.
    runtime: RuntimeImports,
    /// Dispatch function FuncId (for JIT->interpreter calls).
    dispatch_func_id: FuncId,
    /// `__jit_generic_hot`, which a generic's code calls with a sample of its
    /// work; see `codegen::TierUp`.
    generic_hot_func_id: FuncId,
    /// The counter each generic's code counts its work down, boxed so that
    /// it stays where the code has its address.
    work_counters: LookupMap<FuncIdentity, Box<std::sync::atomic::AtomicI32>>,
    /// The table each generic's entry searches for an instance to pass a
    /// call on to, boxed as the counters are; see `codegen::TierUp`.
    instance_tables: LookupMap<FuncIdentity, Box<[AtomicUsize]>>,
    /// How much work a generic's code counts between samples, on average;
    /// see `set_work_sample`.
    work_sample: i32,
    /// What `next_count` draws from, seeded with a constant so that a run
    /// compiles the same instances every time.
    sample_rng: bct::random::SeededRng,
    /// Shared native symbol table for rider functions.
    ///
    /// Populated after construction via `register_native_symbol()`.
    /// The JITModule's symbol lookup function checks this map.
    native_symbols: Arc<Mutex<LookupMap<String, SendPtr>>>,
    /// Whatever the native symbols' code lives in.
    ///
    /// Worse than the interpreter's case, which at least keeps its pointers in
    /// one place: a native's address is emitted into the code cranelift
    /// generates, so clearing `native_symbols` would not take it back. Compiled
    /// code outlives the lookup that built it, so the library has to outlive
    /// the compiler.
    ///
    /// Opaque for the same reason as the interpreter's; see
    /// `NativeFunctionTable::code_owners`.
    code_owners: Mutex<Vec<Arc<dyn Any + Send + Sync>>>,
    /// Where each function's compiled code is, once it has some.
    ///
    /// A call site reads its callee's cell and calls the code directly when it
    /// is there, and the stub, which goes through `__jit_dispatch_call`, only
    /// while it is not; see `FunctionCompiler::set_code_cells`. The dispatch's
    /// round trip was over 80% of the jit's time on call-heavy code, and
    /// going through the stub to reach the code a third of a call. The cell's
    /// address is emitted into the code, so each is boxed to stay put, and a
    /// forgotten function's goes to `retired`.
    code_cells: bct::lookup::LookupMap<FuncIdentity, Box<AtomicUsize>>,
    /// The stub for each callee, made by the first compilation to call it and
    /// called by every later one: a stub depends on nothing but its callee,
    /// and making one is a Cranelift compilation of its own.
    stubs: bct::lookup::LookupMap<FuncIdentity, FuncId>,
    /// The code cells, work counters and instance tables of functions
    /// forgotten since, kept because the code that reads them has their
    /// addresses.
    retired: Vec<Box<dyn Any>>,
    /// The import for each native rider function, by symbol and the address
    /// it was registered at, likewise.
    native_imports: LookupMap<(String, u64), FuncId>,
    /// Whether the arena has run out; see [`Arena`].
    arena_full: Arc<AtomicBool>,
    /// The import each interpreter descriptor compiled code points at is
    /// declared as, by its address; see [`InterpTyDescs`].
    tydesc_imports: LookupMap<usize, cranelift_module::DataId>,
    /// The descriptor table of the interpreter the compiler's code is
    /// compiled for, by [`IrTyDescTable::id`](datalove_datafun_interp::IrTyDescTable::id),
    /// once it has compiled any.
    interp_table: Option<u64>,
}

/// Wrapper for `*const u8` that implements `Send`.
///
/// Native function pointers from loaded rider libraries are safe to share
/// across threads because they point to immutable compiled code.
#[derive(Clone, Copy)]
pub struct SendPtr(*const u8);
unsafe impl Send for SendPtr {}
unsafe impl Sync for SendPtr {}

/// A function the JIT compiled.
pub struct CompiledCode {
    /// The entry from outside compiled code: an adapter with the pointer
    /// convention `bridge::call_jit` calls by.
    pub entry: *const u8,
    /// Whether the entry takes an `sret` pointer.
    pub uses_sret: bool,
    /// The size of the function's code in bytes.
    pub code_size: usize,
    /// The function itself, which compiled callers call through its code
    /// cell.
    pub internal: *const u8,
}

impl Drop for JitCompiler {
    fn drop(&mut self) {
        // SAFETY: `jit_module` is not used again.
        let module = unsafe { ManuallyDrop::take(&mut self.jit_module) };
        *self.memory.0.borrow_mut() = Some(module);
    }
}

impl JitCompiler {
    /// A share of the memory this compiler's code and data are in; see
    /// [`CodeMemory`].
    pub fn code_memory(&self) -> Rc<dyn Any> {
        self.memory.C()
    }

    /// Create a new JIT compiler for the host target, its code and data in an
    /// arena of `arena_size` bytes.
    pub fn new(opt_level: crate::JitOptLevel, arena_size: usize) -> Result<Self, JitError> {
        use cranelift_codegen::ir::{self as cl_ir, types as cl_types, AbiParam};

        let triple = Triple::host();

        // Build target ISA.
        let builder = cranelift_codegen::isa::lookup(triple.C())
            .map_err(|e| JitError::CompilationFailed(format!("unsupported target: {}", e)))?;

        let mut settings_builder = settings::builder();
        settings_builder.set("opt_level", opt_level.as_str())
            .map_err(|e| JitError::CompilationFailed(format!("settings error: {}", e)))?;
        // Cranelift checks the IR it is given before compiling it, which is
        // for catching the codegen's mistakes: the tests, built with debug
        // assertions, keep it, and a release build does not pay for it.
        settings_builder.set("enable_verifier", if cfg!(debug_assertions) { "true" } else { "false" })
            .map_err(|e| JitError::CompilationFailed(format!("settings error: {}", e)))?;

        let flags = settings::Flags::new(settings_builder);
        let isa = builder.finish(flags)
            .map_err(|e| JitError::CompilationFailed(format!("isa error: {}", e)))?;

        // Build JIT module with all required symbols registered.
        let mut jit_builder = JITBuilder::with_isa(isa.C(), cranelift_module::default_libcall_names());

        // Use ArenaMemoryProvider to allocate code and data from a single
        // contiguous region. The default SystemMemoryProvider uses separate
        // mmap regions for code and data which can land >2GB apart on x86_64,
        // causing 32-bit PC-relative relocations to overflow.
        let arena = cranelift_jit::ArenaMemoryProvider::new_with_size(arena_size)
            .map_err(|e| JitError::CompilationFailed(format!(
                "failed to reserve a {}KB JIT arena: {e}. \
                 The JIT compiler requires a contiguous memory region for code and data.",
                arena_size / 1024,
            )))?;
        let arena_full = Arc::new(AtomicBool::new(false));
        jit_builder.memory_provider(Box::new(Arena { inner: arena, full: Arc::clone(&arena_full) }));

        register_libcalls(&mut jit_builder);
        // Compiled code calls the runtime and the dispatch function as
        // imports, by these addresses: cranelift-jit is never PIC, so a call
        // to an import loads its absolute address and calls through it, which
        // reaches anywhere.
        for (name, addr) in runtime_addresses().into_iter_unordered() {
            jit_builder.symbol(name, addr);
        }
        jit_builder.symbol("__jit_dispatch_call", trampoline::dispatch_fn_ptr());
        jit_builder.symbol("__jit_generic_hot", trampoline::generic_hot_fn_ptr());

        // Register a lookup function for dynamically-added native rider symbols.
        let native_symbols: Arc<Mutex<LookupMap<String, SendPtr>>> = Arc::new(Mutex::new(LookupMap::default()));
        let lookup_symbols = native_symbols.C();
        jit_builder.symbol_lookup_fn(Box::new(move |name| {
            lookup_symbols.lock().X().get(name).map(|p| p.0)
        }));

        let mut jit_module = UnwindModule::new(JITModule::new(jit_builder));

        // Declare runtime imports.
        let call_conv = isa.default_call_conv();
        let runtime = RuntimeImports::declare(&mut jit_module, call_conv)
            .map_err(|e| JitError::CompilationFailed(format!("runtime imports: {}", e)))?;
        check_runtime_addresses(&jit_module, &runtime);

        // Declare the dispatch function signature.
        // __jit_dispatch_call(rt_handle, encoded_key, ret_dest, arg_count,
        //                     args, descriptors) -> void
        let mut dispatch_sig = cl_ir::Signature::new(call_conv);
        dispatch_sig.params.push(AbiParam::new(cl_types::I64)); // rt_handle
        dispatch_sig.params.push(AbiParam::new(cl_types::I64)); // encoded_key
        dispatch_sig.params.push(AbiParam::new(cl_types::I64)); // ret_dest
        dispatch_sig.params.push(AbiParam::new(cl_types::I32)); // arg_count
        dispatch_sig.params.push(AbiParam::new(cl_types::I64)); // args
        dispatch_sig.params.push(AbiParam::new(cl_types::I64)); // descriptors
        // No return value - all results written via ret_dest sret pointer.

        let dispatch_func_id = jit_module
            .declare_function("__jit_dispatch_call", Linkage::Import, &dispatch_sig)
            .map_err(|e| JitError::CompilationFailed(format!("declare dispatch: {}", e)))?;

        // __jit_generic_hot(rt_handle, encoded_key, descriptors) -> next count
        let mut hot_sig = cl_ir::Signature::new(call_conv);
        hot_sig.params.push(AbiParam::new(cl_types::I64)); // rt_handle
        hot_sig.params.push(AbiParam::new(cl_types::I64)); // encoded_key
        hot_sig.params.push(AbiParam::new(cl_types::I64)); // descriptors
        hot_sig.returns.push(AbiParam::new(cl_types::I32));
        let generic_hot_func_id = jit_module
            .declare_function("__jit_generic_hot", Linkage::Import, &hot_sig)
            .map_err(|e| JitError::CompilationFailed(format!("declare generic hot: {}", e)))?;

        Ok(Self {
            jit_module: ManuallyDrop::new(jit_module),
            memory: Rc::default(),
            isa,
            runtime,
            dispatch_func_id,
            generic_hot_func_id,
            work_counters: LookupMap::default(),
            instance_tables: LookupMap::default(),
            work_sample: crate::instances::WORK_SAMPLE,
            sample_rng: bct::random::SeededRng::new(0),
            native_symbols,
            code_owners: Mutex::new(Vec::new()),
            code_cells: Default::default(),
            stubs: Default::default(),
            retired: Vec::new(),
            native_imports: LookupMap::default(),
            arena_full,
            tydesc_imports: LookupMap::default(),
            interp_table: None,
        })
    }

    /// Register a native rider function symbol for JIT resolution.
    ///
    /// Must be called before compiling any function that calls this native.
    pub fn register_native_symbol(&self, name: &str, addr: *const u8) {
        self.native_symbols.lock().X().insert(name.S(), SendPtr(addr));
    }

    /// Hold what a registered native symbol's code lives in.
    ///
    /// See [`JitCompiler::code_owners`]. `&self` to match
    /// `register_native_symbol`, which a caller reaching the engine through a
    /// dispatcher has only a shared reference to.
    pub fn hold_code_owner(&self, owner: Arc<dyn Any + Send + Sync>) {
        self.code_owners.lock().expect("jit code owners poisoned").push(owner);
    }

    /// Forget the code, cells, stubs, work counters and instance tables of
    /// the functions `which` picks, whose bodies have been replaced, so that
    /// what calls them from now on is compiled against the new bodies.
    ///
    /// Code compiled before can still reach the old ones, but no caller of
    /// that code is left: the interpreter forgets its call sites too. A
    /// generic's instance table goes with it, since it holds the entries of
    /// instances of the old body; kept, the new body's code passed calls on
    /// to them.
    pub fn forget(&mut self, mut which: impl FnMut(&FuncIdentity) -> bool) {
        self.stubs.retain_unordered(|key, _| !which(key));
        for (_, cell) in self.code_cells.extract_if_unordered(|key, _| which(key)) {
            self.retired.push(cell);
        }
        for (_, counter) in self.work_counters.extract_if_unordered(|key, _| which(key)) {
            self.retired.push(counter);
        }
        for (_, table) in self.instance_tables.extract_if_unordered(|key, _| which(key)) {
            self.retired.push(Box::new(table));
        }
    }

    /// Set how many units of work a generic's code counts between samples,
    /// for code compiled from now on: `WORK_SAMPLE` unless a test wants every
    /// unit sampled.
    pub fn set_work_sample(&mut self, units: i32) {
        assert!(units > 0, "a sample is of some work");
        self.work_sample = units;
    }

    /// How much work a generic's code counts until its next sample: from half
    /// the sample size to half again, at random.
    ///
    /// A fixed count samples a program whose calls repeat with a period
    /// dividing it at the same point of that period every time, so always at
    /// one binding. Where that binding's instance is never passed calls --
    /// a `T` returned at `()`, or a fifth binding -- no other binding is ever
    /// sampled, and their instances are never passed calls either.
    pub fn next_count(&mut self) -> i32 {
        let span = self.work_sample;
        self.sample_rng.random_range(span / 2..span / 2 + span).max(1)
    }

    /// The instance table of `key`, a generic of `type_params` type
    /// parameters, made empty the first time; see `codegen::TierUp`.
    fn instance_table(&mut self, key: FuncIdentity, type_params: u32) -> &[AtomicUsize] {
        let words = (type_params as usize + 1) * crate::instances::INSTANCE_SLOTS as usize;
        self.instance_tables.entry(key)
            .or_insert_with(|| (0..words).map(|_| AtomicUsize::new(0)).collect())
    }

    /// Have the entry of generic `key` pass calls at the binding `type_params`
    /// describe on to the instance whose entry is `entry`, unless it does
    /// already or its table is full.
    pub fn pass_on(&mut self, key: FuncIdentity, type_params: &[*const datalove_rtdt::TyDesc], entry: *const u8) {
        let table = self.instance_table(key, type_params.len() as u32);
        let stride = type_params.len() + 1;
        for slot in table.chunks(stride) {
            let (descs, code) = slot.split_at(type_params.len());
            if code[0].load(Ordering::Relaxed) == 0 {
                for (d, &p) in descs.iter().zip(type_params) {
                    d.store(p.expose_provenance(), Ordering::Relaxed);
                }
                // Last, so that a full entry is never one with other
                // descriptors.
                code[0].store(entry.expose_provenance(), Ordering::Release);
                return;
            }
            if descs.iter().zip(type_params).all(|(d, &p)| d.load(Ordering::Relaxed) == p.addr()) {
                return;
            }
        }
    }

    /// The counter `key`'s compiled code counts its work down, made at the
    /// sample size the first time; it lives as long as the compiler, retired
    /// once `key` is forgotten.
    fn work_counter(&mut self, key: FuncIdentity) -> *const std::sync::atomic::AtomicI32 {
        &**self.work_counters.entry(key)
            .or_insert_with(|| Box::new(std::sync::atomic::AtomicI32::new(self.work_sample)))
    }

    /// The address of the cell holding `key`'s compiled code, zero until it has some.
    fn code_cell(&mut self, key: FuncIdentity) -> *const AtomicUsize {
        &**self.code_cells.entry(key).or_insert_with(|| Box::new(AtomicUsize::new(0)))
    }

    /// Have every stub for `key` call `code_ptr` directly from now on.
    pub fn publish(&mut self, key: FuncIdentity, code_ptr: *const u8) {
        let cell = self.code_cell(key);
        // SAFETY: the cell is boxed and never removed.
        unsafe { (*cell).store(code_ptr.expose_provenance(), Ordering::Relaxed) };
    }

    /// Compile a function to native code.
    ///
    /// A call reads the callee's code cell and calls its compiled code once it
    /// has some, and until then calls the callee's stub, which goes through the
    /// trampoline to the interpreter. `ctx` is the context the function runs
    /// in, which is where its callees are looked up.
    ///
    /// Each of `instances` is a call `func` makes to an instance rather than
    /// to the generic it names.
    ///
    /// With `count_as`, a generic's code counts its work under that identity
    /// for the engine to move it up a tier; see `codegen::TierUp`.
    pub fn compile_function<'a>(
        &mut self,
        func: &IrCodeUnit,
        ctx: &ExecutionContext<'a>,
        registry: &FunctionRegistry,
        interp: &mut IrInterpreter,
        instances: &[InstanceCallee],
        count_as: Option<FuncIdentity>,
    ) -> Result<CompiledCode, JitError> {
        self.compile_entry(func, ctx, registry, interp, instances, count_as, None)
    }

    /// Compile an entry into `func` at a loop header, for a frame the
    /// interpreter is running it in; see `codegen::OsrSpec`. An OSR entry is
    /// only entered from outside, and its `entry` and `internal` are the same.
    pub fn compile_osr<'a>(
        &mut self,
        func: &IrCodeUnit,
        ctx: &ExecutionContext<'a>,
        registry: &FunctionRegistry,
        interp: &mut IrInterpreter,
        instances: &[InstanceCallee],
        count_as: Option<FuncIdentity>,
        spec: codegen::OsrSpec,
    ) -> Result<CompiledCode, JitError> {
        self.compile_entry(func, ctx, registry, interp, instances, count_as, Some(spec))
    }

    /// Compile `func`, entered at its start or, given `osr`, at a loop header.
    ///
    /// Once the arena is full nothing more is compiled, however small: what
    /// failed to fit may have left the module with functions declared and
    /// never defined, which a later finalize would trip on.
    fn compile_entry<'a>(
        &mut self,
        func: &IrCodeUnit,
        ctx: &ExecutionContext<'a>,
        registry: &FunctionRegistry,
        interp: &mut IrInterpreter,
        instances: &[InstanceCallee],
        count_as: Option<FuncIdentity>,
        osr: Option<codegen::OsrSpec>,
    ) -> Result<CompiledCode, JitError> {
        if self.arena_full.load(Ordering::Relaxed) {
            return Err(JitError::ArenaFull);
        }
        self.compile_into_arena(func, ctx, registry, interp, instances, count_as, osr)
            .map_err(|e| if self.arena_full.load(Ordering::Relaxed) { JitError::ArenaFull } else { e })
    }

    /// `compile_entry`, with the arena not yet full.
    #[allow(clippy::too_many_arguments)]
    fn compile_into_arena<'a>(
        &mut self,
        func: &IrCodeUnit,
        ctx: &ExecutionContext<'a>,
        registry: &FunctionRegistry,
        interp: &mut IrInterpreter,
        instances: &[InstanceCallee],
        count_as: Option<FuncIdentity>,
        osr: Option<codegen::OsrSpec>,
    ) -> Result<CompiledCode, JitError> {
        // Collect all Call targets in this function.
        let callees = self.collect_call_targets(func);

        // Create stubs for each callee.
        let mut local_funcs: LookupMap<CodeUnitId, codegen::LocalCallee> = LookupMap::default();
        let mut external_funcs: LookupMap<(u32, CodeUnitId), codegen::LocalCallee> = LookupMap::default();
        let mut module_funcs: LookupMap<(IrModuleId, CodeUnitId), FuncId> = LookupMap::default();
        let mut code_cells: LookupMap<FuncId, usize> = LookupMap::default();

        for code_ref in callees {
            // Look up the callee's IR to get its signature.
            let callee_ir = ctx.get_unit(&code_ref, registry);

            // A native rider function is called as an import, by its address.
            if let Some(native_ctx) = callee_ir.native_context() {
                let sig = codegen::build_native_signature(native_ctx, self.isa.as_ref());
                // A native with no symbol registered is one implemented in
                // Rust, which only the interpreter can call.
                let addr = self.native_symbols.lock().X()
                    .get(native_ctx.symbol())
                    .map(|p| p.0.expose_provenance() as u64)
                    .ok_or_else(|| JitError::Unsupported(format!(
                        "a call to native {}, which has no symbol registered", native_ctx.symbol())))?;
                let cached = (native_ctx.symbol().O(), addr);
                let func_id = match self.native_imports.get(&cached) {
                    Some(&id) => id,
                    None => {
                        let id = self.declare_native_import(native_ctx.symbol(), &sig, addr)?;
                        self.native_imports.insert(cached, id);
                        id
                    }
                };
                if let CodeRef::Module { module, id } = &code_ref {
                    module_funcs.insert((*module, CodeUnitId(id.0)), func_id);
                }
                continue;
            }

            // Create a stub for this callee.
            let key = FuncIdentity::of(&code_ref, ctx.unit());
            let stub_id = match self.stubs.get(&key) {
                Some(&id) => id,
                None => {
                    let id = self.create_stub_for_callee(key, &callee_ir)?;
                    self.stubs.insert(key, id);
                    id
                }
            };
            code_cells.insert(stub_id, self.code_cell(key).expose_provenance());

            // Register in appropriate map.
            match &code_ref {
                CodeRef::Local(id) => {
                    local_funcs.insert(
                        CodeUnitId(id.0), codegen::LocalCallee::of(&callee_ir, stub_id));
                }
                CodeRef::Module { module, id } => {
                    module_funcs.insert((*module, CodeUnitId(id.0)), stub_id);
                }
                CodeRef::External { unit, id } => {
                    // Keyed by the unit as well, because the id alone is the
                    // callee's position in its own unit's list and this body may
                    // also have a local function of that number.
                    external_funcs.insert(
                        (*unit, CodeUnitId(id.0)),
                        codegen::LocalCallee::of(&callee_ir, stub_id));
                }
            }
        }

        // An instance is a callee like any other, with a stub and a code cell
        // under its own identity; the calls that reach it are by the generic
        // they name and the binding.
        let mut instance_funcs: LookupMap<(CodeRef, Vec<IrType>), codegen::LocalCallee> = LookupMap::default();
        for instance in instances {
            let stub_id = match self.stubs.get(&instance.key) {
                Some(&id) => id,
                None => {
                    let id = self.create_stub_for_callee(instance.key, &instance.unit)?;
                    self.stubs.insert(instance.key, id);
                    id
                }
            };
            code_cells.insert(stub_id, self.code_cell(instance.key).expose_provenance());
            instance_funcs.insert(
                (instance.code_ref.clone(), instance.bindings.clone()),
                codegen::LocalCallee::of(&instance.unit, stub_id));
        }

        let type_params = func.function_context().map_or(0, |ctx| ctx.type_param_count);
        let tier_up = count_as.map(|key| codegen::TierUp {
            counter: self.work_counter(key).expose_provenance(),
            hook: self.generic_hot_func_id,
            key: EncodedFuncKey::from_identity(key).as_u64(),
            instances: self.instance_table(key, type_params).as_ptr().expose_provenance(),
            instance_slots: crate::instances::INSTANCE_SLOTS,
        });

        // The code points at the interpreter's statics and descriptors, which
        // last only as long as it does: compiled for one interpreter, the
        // code is for that one alone.
        let table = interp.tydesc_table_mut().id();
        assert_eq!(*self.interp_table.get_or_insert(table), table,
            "a JIT compiles for the interpreter it is installed in, and only that one");

        // Gathered before the compiler borrows the interpreter's descriptors.
        let static_consts = static_consts_of(func, interp)?;

        // Build a FunctionCompiler with stub mappings.
        let mut tydescs = InterpTyDescs {
            table: interp.tydesc_table_mut(),
            imports: &mut self.tydesc_imports,
            symbols: &self.native_symbols,
        };
        let mut compiler = codegen::FunctionCompiler::new(
            func,
            self.isa.as_ref(),
            &mut *self.jit_module,
            self.runtime.C(),
            &mut tydescs,
            Some(registry),
        );
        compiler.set_local_funcs(local_funcs);
        compiler.set_external_funcs(external_funcs);
        compiler.set_module_funcs(module_funcs);
        compiler.set_code_cells(code_cells);
        compiler.set_instance_funcs(instance_funcs);
        if let Some(tier_up) = tier_up {
            compiler.set_tier_up(tier_up);
        }
        compiler.set_static_consts(static_consts);
        compiler.abandon_on_interpreter_errors();

        let is_osr = osr.is_some();
        let symbol = unique_symbol(func);
        let defined = match osr {
            None => compiler.compile_as(&symbol),
            Some(spec) => compiler.compile_osr_as(&symbol, spec),
        }.map_err(|e| codegen_err("compile", e))?;

        // Entered from outside through an adapter with the pointer
        // convention, unless it is an OSR entry, which has it.
        let entry = if is_osr {
            None
        } else {
            Some(codegen::define_entry_adapter(
                &mut *self.jit_module, self.isa.as_ref(), func, defined.id, &format!("{symbol}$entry"))
                .map_err(|e| codegen_err("compile entry", e))?)
        };

        // Finalize to get executable code.
        self.jit_module.finalize_definitions()
            .map_err(|e| jit_err("finalize", e))?;

        // Get the code pointer and size.
        let code_ptr = self.jit_module.get_finalized_function(defined.id);
        let code_size = defined.code_size as usize;
        perf_map::record(code_ptr, code_size, &func.name, is_osr);
        let entry_ptr = match entry {
            Some(entry) => {
                let ptr = self.jit_module.get_finalized_function(entry.id);
                perf_map::record(ptr, entry.code_size as usize, &format!("{}$entry", func.name), false);
                ptr
            }
            None => code_ptr,
        };

        let func_ctx = func.function_context()
            .expect("function must be a function code unit");
        Ok(CompiledCode {
            entry: entry_ptr,
            uses_sret: has_result(&func_ctx.return_type),
            code_size,
            internal: code_ptr,
        })
    }

    /// Every distinct call target in a code unit, in the order first called,
    /// so that the stubs are declared in the same order each time.
    fn collect_call_targets(&self, func: &IrCodeUnit) -> Vec<CodeRef> {
        let mut seen = LookupSet::default();
        let mut targets = Vec::new();

        // A `ComptimeCall` is a call too, where specialization left one: the
        // codegen compiles it as one, and its callee needs a stub as much.
        for block in &func.blocks {
            for inst in &block.instructions {
                if let Some(code_ref) = inst.call_target()
                    && seen.insert(code_ref.C())
                {
                    targets.push(code_ref.C());
                }
            }
        }

        targets
    }

    /// Declare a native rider function as an import of the address it was
    /// registered at.
    ///
    /// The name says the address too: cranelift-jit resolves a name once and
    /// keeps what it found, and a rider loaded again registers its symbols at
    /// new addresses.
    fn declare_native_import(
        &mut self,
        symbol: &str,
        sig: &cl_ir::Signature,
        addr: u64,
    ) -> Result<FuncId, JitError> {
        let name = format!("{symbol}@{addr:x}");
        self.native_symbols.lock().X().insert(name.C(), SendPtr(std::ptr::with_exposed_provenance(addr as usize)));
        self.jit_module.declare_function(&name, Linkage::Import, sig)
            .map_err(|e| jit_err("declare native import", e))
    }

    /// Create a stub function for a callee that dispatches through the trampoline.
    ///
    /// The stub has the same signature as the callee and internally calls
    /// __jit_dispatch_call with the encoded function key.
    fn create_stub_for_callee(
        &mut self,
        key: FuncIdentity,
        callee: &IrCodeUnit,
    ) -> Result<FuncId, JitError> {
        // Generate unique stub name.
        static STUB_COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let stub_num = STUB_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stub_name = format!("__jit_stub_{}_{}", callee.name, stub_num);

        // Build signature matching the callee.
        let sig = build_signature_for_func(callee, self.isa.as_ref());

        // Declare the stub.
        let stub_id = self.jit_module
            .declare_function(&stub_name, Linkage::Local, &sig)
            .map_err(|e| jit_err("declare stub", e))?;

        // Define the stub.
        let cell = self.code_cell(key);
        self.define_stub(stub_id, key, cell, callee, &sig)?;

        Ok(stub_id)
    }

    /// Define a stub function body.
    ///
    /// The stub calls the callee's compiled code if `cell` holds any, and
    /// otherwise calls __jit_dispatch_call, which counts the call toward
    /// compiling it and interprets it until then. The stub has the callee's own
    /// signature, so the direct call passes its parameters through unchanged.
    fn define_stub(
        &mut self,
        stub_id: FuncId,
        key: FuncIdentity,
        cell: *const AtomicUsize,
        callee: &IrCodeUnit,
        sig: &cl_ir::Signature,
    ) -> Result<(), JitError> {
        let mut cl_func = cl_ir::Function::with_name_signature(
            cl_ir::UserFuncName::user(0, stub_id.as_u32()),
            sig.C(),
        );

        let mut fb_ctx = FunctionBuilderContext::new();
        let mut builder = FunctionBuilder::new(&mut cl_func, &mut fb_ctx);

        let entry_block = builder.create_block();
        builder.append_block_params_for_function_params(entry_block);
        builder.switch_to_block(entry_block);
        builder.seal_block(entry_block);

        // Get function parameters.
        let params: Vec<_> = builder.block_params(entry_block).to_vec();

        let cell_addr = builder.ins().iconst(PTR_TYPE, cell.expose_provenance() as i64);
        let code_ptr = builder.ins().load(PTR_TYPE, MemFlagsData::trusted(), cell_addr, 0);
        let direct_block = builder.create_block();
        let dispatch_block = builder.create_block();
        builder.ins().brif(code_ptr, direct_block, &[], dispatch_block, &[]);

        builder.switch_to_block(direct_block);
        builder.seal_block(direct_block);
        let sig_ref = builder.import_signature(sig.C());
        let call = builder.ins().call_indirect(sig_ref, code_ptr, &params);
        let results = builder.inst_results(call).to_vec();
        builder.ins().return_(&results);

        builder.switch_to_block(dispatch_block);
        builder.seal_block(dispatch_block);

        let callee_ctx = callee.function_context()
            .expect("callee must be a function code unit");
        let layout = codegen::ParamLayout::of(callee_ctx);
        let ret = &layout.ret;
        let rt_handle = params[codegen::ParamLayout::RT];
        let sret_ptr = layout.sret.map(|at| params[at]);

        // User arguments, each as a pointer, and after them the descriptors
        // for the parameters whose own type does not describe what arrives.
        // Both have to go across: what the stub hands the call to works out
        // each argument's type from the callee's signature, and for those
        // parameters the signature says `data` where the caller has
        // something else. An argument passed by value is put in memory here.
        let mut user_args = Vec::with_capacity(layout.args.len());
        for ((pass, at), ty) in layout.args.iter().zip(&callee_ctx.param_types) {
            match pass {
                codegen::ArgPass::Pointer => user_args.push(params[at.start]),
                codegen::ArgPass::Value(_) => {
                    let addr = stack_room(&mut builder, ty);
                    codegen::store_regs(&mut builder, addr, ty, &params[at.C()]);
                    user_args.push(addr);
                }
            }
        }
        let user_args = &user_args;
        let descriptors = params[layout.descriptors.C()].to_vec();

        // Build args array on stack.
        // Allocate stack slot for args array.
        let arg_count = user_args.len();
        let args_slot = if arg_count > 0 {
            let slot = builder.create_sized_stack_slot(cl_ir::StackSlotData::new(
                cl_ir::StackSlotKind::ExplicitSlot,
                (arg_count * 8) as u32,
                align_shift(PTR_ALIGN),
            ));
            // Store each arg pointer in the array.
            for (i, &arg) in user_args.iter().enumerate() {
                let offset = (i * 8) as i32;
                builder.ins().stack_store(PTR_TYPE, arg, slot, offset);
            }
            Some(slot)
        } else {
            None
        };

        // Get pointer to args array (or null if no args).
        let args_ptr = if let Some(slot) = args_slot {
            builder.ins().stack_addr(PTR_TYPE, slot, 0)
        } else {
            builder.ins().iconst(PTR_TYPE, 0)
        };

        // The descriptors travel the same way, one per type parameter of the
        // callee in order, which is the order they arrived in.
        let descriptors_ptr = if descriptors.is_empty() {
            builder.ins().iconst(PTR_TYPE, 0)
        } else {
            let slot = builder.create_sized_stack_slot(cl_ir::StackSlotData::new(
                cl_ir::StackSlotKind::ExplicitSlot,
                (descriptors.len() * 8) as u32,
                align_shift(PTR_ALIGN),
            ));
            for (i, &tydesc) in descriptors.iter().enumerate() {
                builder.ins().stack_store(PTR_TYPE, tydesc, slot, (i * 8) as i32);
            }
            builder.ins().stack_addr(PTR_TYPE, slot, 0)
        };

        // Encode function key.
        let encoded_key = EncodedFuncKey::from_identity(key);
        let encoded_key_val = builder.ins().iconst(cl_types::I64, encoded_key.as_u64() as i64);

        // Where the result is written: through the caller's sret, into room
        // here for one that goes back in registers, or nowhere for unit.
        let ret_dest = match (ret, sret_ptr) {
            (_, Some(sret)) => sret,
            (codegen::RetPass::Value(_), None) => stack_room(&mut builder, &callee_ctx.return_type),
            _ => builder.ins().iconst(PTR_TYPE, 0),
        };

        // arg_count.
        let arg_count_val = builder.ins().iconst(cl_types::I32, arg_count as i64);

        // Call __jit_dispatch_call (void return - result written via ret_dest).
        let dispatch_ref = self.jit_module.declare_func_in_func(self.dispatch_func_id, builder.func);
        let call_args = [
            rt_handle, encoded_key_val, ret_dest, arg_count_val,
            args_ptr, descriptors_ptr,
        ];
        builder.ins().call(dispatch_ref, &call_args);

        // A result that goes back in registers is loaded from where it was
        // written.
        let results = match ret {
            codegen::RetPass::Value(_) => codegen::load_regs(&mut builder, ret_dest, &callee_ctx.return_type),
            _ => Vec::new(),
        };
        builder.ins().return_(&results);

        builder.finalize(self.jit_module.target_config());

        // Define the function in the module.
        let mut ctx = cranelift_codegen::Context::new();
        ctx.func = cl_func;

        self.jit_module
            .define_function(stub_id, &mut ctx)
            .map_err(|e| jit_err("define stub", e))?;

        Ok(())
    }
}

/// Room on the stack for a value of `ty`, as an address.
fn stack_room(builder: &mut FunctionBuilder, ty: &IrType) -> cl_ir::Value {
    let size = datalove_datafun_cranelift::types::ir_type_size(ty).max(1);
    let slot = builder.create_sized_stack_slot(cl_ir::StackSlotData::new(
        cl_ir::StackSlotKind::ExplicitSlot, size, 3));
    builder.ins().stack_addr(PTR_TYPE, slot, 0)
}

/// Check that every runtime function compiled code may import has an
/// address registered for it in `runtime_addresses`.
fn check_runtime_addresses(jit_module: &UnwindModule, runtime: &RuntimeImports) {
    let addresses = runtime_addresses();
    for func_id in runtime.all() {
        let name = jit_module.declarations().get_function_decl(func_id).linkage_name(func_id).into_owned();
        assert!(addresses.contains_key(name.as_str()), "no address for runtime import {name}");
    }
}

/// The address of each runtime function compiled code may import, by symbol.
fn runtime_addresses() -> LookupMap<&'static str, *const u8> {
    macro_rules! addresses {
        ($($f:ident,)*) => {
            LookupMap::from_iter([$((stringify!($f), datalove_rt::c::$f as *const u8)),*])
        };
    }
    addresses! {
        dtlv_rti_init,
        dtlv_rti_shutdown,
        dtlv_rti_set_debug_mode,
        dtlv_rti_stack_overflow,
        dtlv_rti_fatal,
        dtlv_rti_debuglog_local,
        dtlv_rti_any_destroy_local,
        dtlv_rti_mem_alloc_raw_local,
        dtlv_rti_mem_free_raw_local,
        dtlv_rti_field_offset,
        dtlv_rti_payload_offset,
        dtlv_rti_payload_tydesc,
        dtlv_rti_tydesc_instantiate,
        dtlv_rti_shadow_alloc,
        dtlv_rti_list_set_local,
        dtlv_rti_tensor_set_local,
        dtlv_rti_string_create_local,
        dtlv_rti_string_push_bytes_local,
        dtlv_rti_string_from_bytes,
        dtlv_rti_list_create_local,
        dtlv_rti_list_push_local,
        dtlv_rti_list_build_from_slice_local,
        dtlv_rti_btreeset_create_local,
        dtlv_rti_btreeset_insert_local,
        dtlv_rti_btreemap_create_local,
        dtlv_rti_btreemap_insert_local,
        dtlv_rti_btreemap_contains_key_local,
        dtlv_rti_btreemap_get_value_ref_local,
        dtlv_rti_list_cursor_begin_local,
        dtlv_rti_tensor_cursor_begin_local,
        dtlv_rti_tensor_row_cursor_begin_local,
        dtlv_rti_btreeset_cursor_begin_local,
        dtlv_rti_btreemap_cursor_begin_local,
        dtlv_rti_btreemap_set_value_local,
        dtlv_rti_tensor_init_local,
        dtlv_rti_tensor_hyperplane_clone_local,
        dtlv_rti_table_create_local,
        dtlv_rti_table_push_row_local,
        dtlv_rti_table_build_from_rows_local,
        dtlv_rti_int_add,
        dtlv_rti_int_sub,
        dtlv_rti_int_mul,
        dtlv_rti_int_div_checked,
        dtlv_rti_int_neg,
        dtlv_rti_int_add_assign,
        dtlv_rti_int_sub_assign,
        dtlv_rti_int_mul_assign,
        dtlv_rti_int_div_assign_checked,
        dtlv_rti_int_from_fixed,
        dtlv_rti_int_from_limbs,
        dtlv_rti_cmp_local,
        dtlv_rti_eq_local,
        dtlv_rti_move_value_local,
        dtlv_rti_clone_local,
        dtlv_rti_error_from_local,
        dtlv_rti_data_from_local,
        dtlv_rti_dyn_binop,
        dtlv_rti_dyn_binop_checked,
        dtlv_rti_dyn_neg_checked,
        dtlv_rti_dyn_unop,
    }
}

/// Register the libm functions Cranelift calls when legalizing float
/// instructions.
///
/// On some platforms dlsym can't find these (e.g. static linking), so they are
/// registered explicitly.
fn register_libcalls(jit_builder: &mut JITBuilder) {
    unsafe extern "C" {
        fn floor(x: f64) -> f64;
        fn floorf(x: f32) -> f32;
        fn ceil(x: f64) -> f64;
        fn ceilf(x: f32) -> f32;
        fn sqrt(x: f64) -> f64;
        fn sqrtf(x: f32) -> f32;
        fn trunc(x: f64) -> f64;
        fn truncf(x: f32) -> f32;
        fn nearbyint(x: f64) -> f64;
        fn nearbyintf(x: f32) -> f32;
        fn fma(x: f64, y: f64, z: f64) -> f64;
        fn fmaf(x: f32, y: f32, z: f32) -> f32;
    }
    jit_builder.symbol("floor", floor as *const u8);
    jit_builder.symbol("floorf", floorf as *const u8);
    jit_builder.symbol("ceil", ceil as *const u8);
    jit_builder.symbol("ceilf", ceilf as *const u8);
    jit_builder.symbol("sqrt", sqrt as *const u8);
    jit_builder.symbol("sqrtf", sqrtf as *const u8);
    jit_builder.symbol("trunc", trunc as *const u8);
    jit_builder.symbol("truncf", truncf as *const u8);
    jit_builder.symbol("nearbyint", nearbyint as *const u8);
    jit_builder.symbol("nearbyintf", nearbyintf as *const u8);
    jit_builder.symbol("fma", fma as *const u8);
    jit_builder.symbol("fmaf", fmaf as *const u8);
}

/// The descriptors compiled code points at: the interpreter's, from its
/// table, rather than emitted into the arena.
///
/// A value compiled code makes can hold a descriptor -- a `data` or an
/// error does -- and outlive the code, so one in the arena would keep the
/// arena from ever being freed. The table's live as long as the interpreter,
/// as the values do, and the engine belongs to the interpreter, as with
/// [`static_consts_of`]. And a type has one descriptor wherever it is made,
/// so caches keyed by descriptor see one binding once.
///
/// Each is a data import, resolved to its address as a native's is, rather
/// than a constant; see `FunctionCompiler::descriptor`.
struct InterpTyDescs<'t> {
    table: &'t mut datalove_datafun_interp::IrTyDescTable,
    imports: &'t mut LookupMap<usize, cranelift_module::DataId>,
    symbols: &'t Mutex<LookupMap<String, SendPtr>>,
}

impl<M: Module> TyDescs<M> for InterpTyDescs<'_> {
    fn tydesc(&mut self, module: &mut M, ty: &IrType) -> Result<cranelift_module::DataId, CraneliftError> {
        let addr = self.table.get_or_create(ty);
        if let Some(&id) = self.imports.get(&addr.addr()) {
            return Ok(id);
        }
        let name = fmt!("__dtlv_tydesc_{:x}", addr.addr());
        self.symbols.lock().X().insert(name.C(), SendPtr(addr as *const u8));
        let id = module.declare_data(&name, Linkage::Import, false, false)
            .map_err(|e| CraneliftError::Module(fmt!("declare descriptor import: {e}")))?;
        self.imports.insert(addr.expose_provenance(), id);
        Ok(id)
    }
}

/// Where each const a `StaticRef` in `func` names lives: in the interpreter's
/// pool, which builds it now if nothing has yet.
///
/// The address is the interpreter's, and so is the heap behind it, which the
/// compiled code runs against too. The engine belongs to the interpreter, so
/// the code cannot outlive the pool.
///
/// Building one can fail, when its memory cannot be had; the function is not
/// compiled then, and the interpreter running it meets the same failure.
fn static_consts_of(func: &IrCodeUnit, interp: &mut IrInterpreter) -> Result<codegen::StaticConsts, JitError> {
    let mut statics = codegen::StaticConsts::default();
    for block in &func.blocks {
        for instr in &block.instructions {
            let Instruction::StaticRef { dest, value } = instr else { continue };
            let IrType::Ref(ty) = &func.value_types[dest.0 as usize] else {
                panic!("a static ref's destination is a reference");
            };
            let addr = interp.static_const(value, ty).map_err(|e| jit_err("building a static", e))?;
            statics.insert(codegen::static_const_key(value), codegen::StaticConstLoc::Address(addr.expose_provenance()));
        }
    }
    Ok(statics)
}
