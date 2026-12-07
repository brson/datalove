//! The interpreter: runs IR function bodies and script units.
//!
//! # Engines
//!
//! A body runs on one of two engines over the same frame:
//!
//! - **The IR walker** (`walker`) runs the IR an instruction at a time. It is
//!   the reference the other engines are tested against.
//! - **The bytecode** (`bytecode`) lowers a body once into ops on frame
//!   offsets, optimizes them, and runs them; an instruction it has no op for
//!   runs on the walker against the same frame. Script units always walk.
//!
//! A `CallDispatcher` sees each call first and may run compiled code instead;
//! that is how the JIT plugs in. A call whose compiled code gives up (a runtime
//! error or a stack too deep) returns the `InterpError` it gave up with.
//!
//! # Memory
//!
//! A frame (`frame`) is a flat buffer of all a body's values and slots, laid
//! out by `IrLayout` from their types. A `Value` or `Destination` is a pointer
//! into one with the type descriptor (`TyDesc`, built by `IrTyDescTable`) that
//! says how to read it. Non-copy values move, and a moved-from place is marked
//! dropped. Everything that allocates, clones, compares or prints goes through
//! `datalove-rt`.
//!
//! # Entry points
//!
//! - Functions: `call_with_env` and `call_in_context` (`call`). Arguments move
//!   into the callee's frame, which comes off the `FrameStack` and goes back on
//!   return.
//! - Script units: `execute_script_unit_in_env` (`script`). A unit's frame
//!   outlives it in the `FrameStore`, for later units to read through
//!   `ExternalValue` and `ExternalSlot` operands.
//! - Constants: `consts` writes them into place, and keeps a static const read
//!   by reference once in a pool. `ctfe` evaluates consts at compile time.
//!
//! Functions are found through the registries in `env`; native rider
//! functions through `native`.

mod error;
mod value;
mod layout;
mod tydesc;
mod frame;
mod env;
mod ops;
mod types;
mod collections;
mod dispatch;
mod intrinsics;
mod ctfe;
mod native;
mod bytecode;
mod api;
mod call;
mod consts;
mod script;
mod walker;

#[cfg(test)]
mod tests;

pub use error::InterpError;
pub use value::{Value, Destination};
pub use layout::{IrLayout, LayoutCache};

/// Where a call site finds a descriptor it hands over under generics by
/// reference: a static one, or an entry of the caller's descriptor table.
#[derive(Clone, Copy, Debug)]
pub(crate) enum BindingRef {
    Static(*const datalove_rtdt::TyDesc),
    Table(u32),
}
pub use tydesc::IrTyDescTable;
pub use bytecode::BcStats;
pub use frame::{Frame, FrameStack, FrameStore, ScriptFrame};
pub use env::{FunctionRegistry, ModuleFunctionRegistry, UnitFunctionRegistry, ScriptEnvironment, ExecutionContext};
pub use dispatch::{
    CallDispatcher, CompiledEntry, DispatchCallContext, DispatchResult, FuncIdentity, SitePolicy,
    MAX_ENTRY_WORDS, replaced_by_modules,
};
pub use ctfe::{InterpCtfeEvaluator, ir_type_of_tydesc};
pub use native::{NativeFunctionTable, NativeFnImpl, NativeResolver, NativeTarget};

pub use datalove_rt::c::DebugOutputMode;

use std::cell::RefCell;
use std::rc::Rc;

use datalove_rtdt as rtdt;
use datalove_datafun_ir::{
    IrBlock, IrType, Instruction, Terminator,
    BlockId, Operand, SlotDest, ConstValue, ParamMode, CodeRef,
    IrCodeUnit, CursorKind,
};

/// Result of executing a script unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitCompletion {
    /// Normal completion (fragment: no value; expr: value in expr_dest).
    Normal,
    /// Early return via `!` or `?` operator (Result<(), Error> written to ret_dest).
    EarlyReturn,
}

/// How the interpreter runs function bodies.
///
/// Script units always run on the IR walker; the engine decides only what
/// runs the functions they call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    /// Walking the IR, with debug liveness checks: the reference every other
    /// engine is tested against.
    IrWalker,
    /// Register bytecode lowered from the IR.
    Bytecode,
    /// The bytecode as lowered, without its optimization pass: what the
    /// pass's rules are tested against.
    PlainBytecode,
}

impl Engine {
    /// The engine `DATALOVE_INTERP` names, `ir`, `bc` or `bc-plain`, or else
    /// the bytecode.
    pub fn from_env() -> Engine {
        match std::env::var("DATALOVE_INTERP").as_deref() {
            Ok("bc") | Err(_) => Engine::Bytecode,
            Ok("bc-plain") => Engine::PlainBytecode,
            Ok("ir") => Engine::IrWalker,
            Ok(other) => panic!("DATALOVE_INTERP is `{other}`, not `ir`, `bc` or `bc-plain`"),
        }
    }
}

/// Extract list struct pointer, element type descriptor, and element size from a list value.
unsafe fn list_element_info(list_val: &Value) -> (&rtdt::List, *const rtdt::TyDesc, usize) {
    unsafe {
        let list_struct = &*(list_val.ptr as *const rtdt::List);
        let element_tydesc = (*list_val.tydesc).type_info.list.element_tydesc;
        let element_size = (*element_tydesc).size as usize;
        (list_struct, element_tydesc, element_size)
    }
}

/// Extract map, key, and value type descriptors from a map value.
unsafe fn map_tydesc_info(map_val: &Value) -> (*const rtdt::TyDesc, *const rtdt::TyDesc, *const rtdt::TyDesc) {
    unsafe {
        let map_tydesc = map_val.tydesc;
        let key_tydesc = (*map_tydesc).type_info.map.key_tydesc;
        let value_tydesc = (*map_tydesc).type_info.map.value_tydesc;
        (map_tydesc, key_tydesc, value_tydesc)
    }
}

/// IR function interpreter.
pub struct IrInterpreter {
    runtime: datalove_rt::rust::Runtime,
    tydesc_table: IrTyDescTable,
    /// Frame layouts, kept so that calling a function does not recompute one.
    layout_cache: LayoutCache,
    /// Counts the times compiled bodies were forgotten; see
    /// `forget_bodies`. A call-site cache made in another epoch is
    /// not trusted.
    pub(crate) code_epoch: u64,
    /// Where function frames go, a call pushing one and its return popping it.
    frame_stack: FrameStack,
    /// Call-site caches the bytecode replaced, which a frame may still be
    /// borrowing a layout or a body from; see `bytecode::Plan`.
    retired_call_caches: Vec<bytecode::CallCache>,
    /// Optional call dispatcher for JIT integration.
    /// Uses RefCell to allow passing &mut self to dispatch_call.
    call_dispatcher: RefCell<Option<Box<dyn CallDispatcher>>>,
    /// Counts the dispatchers installed, so that a call site planned by what
    /// one said is not trusted under another; see `bytecode::CallCache`.
    pub(crate) dispatcher_epoch: std::cell::Cell<u64>,
    /// How many calls the next call offered to the dispatcher stands for; see
    /// `DispatchCallContext::weight`. One but while a planned site hands over
    /// the calls it counted.
    pub(crate) call_weight: u32,
    /// Native function dispatch table for rider functions.
    native_table: NativeFunctionTable,
    /// Every call to `natives_registered`, for a dispatcher installed by
    /// `replace_dispatcher`, which compiles calls to the same natives.
    registered_natives: RefCell<Vec<(Vec<(String, *const u8)>, std::sync::Arc<dyn std::any::Any + Send + Sync>)>>,
    /// What runs function bodies.
    engine: Engine,
    /// What the bytecode lowering has done, for `DATALOVE_BC_STATS`.
    bc_stats: bytecode::BcStats,
    /// The consts `StaticRef` names, each built once.
    static_pool: StaticPool,
    /// The memory of every dispatcher installed here, by its share; see
    /// `CallDispatcher::code_memory`.
    ///
    /// Last, so that it is dropped after `runtime`, which shuts down when it
    /// is dropped, and with it the last value compiled code may have made.
    code_memory: RefCell<Vec<std::rc::Rc<dyn std::any::Any>>>,
}

/// Consts of non-copy types, each built once and kept until the interpreter
/// is dropped.
///
/// A `StaticRef` holds its value in an `Arc`, which inlining and
/// specialization copy rather than rebuild, so the `Arc`'s address names the
/// value cheaply at every execution. Holding the `Arc` here keeps that address
/// from being reused by another value. Equal values reached through different
/// `Arc`s share one entry.
#[derive(Default)]
struct StaticPool {
    by_identity: bct::lookup::LookupMap<usize, *const u8>,
    /// Keyed by the descriptor and the value, which hashes by its shape: this
    /// is asked once for each new `Arc` a const arrives in, and the const can
    /// be a whole dataset.
    by_value: bct::lookup::LookupMap<(usize, datalove_datafun_ir::SharedConst), *const u8>,
    held: Vec<std::sync::Arc<ConstValue>>,
    /// Each value's storage and its descriptor, for destroying it.
    ///
    /// An `AlignedBuffer` holds its storage by raw pointer, so moving one in
    /// here leaves the pointers the pool already handed out into it good,
    /// where moving a `Box` would end them.
    entries: Vec<(datalove_rt::rust::AlignedBuffer, *const rtdt::TyDesc)>,
}

impl Drop for IrInterpreter {
    fn drop(&mut self) {
        self.report_bc_stats();
        // Frames are left on the stack only by a panic unwinding through
        // them, and they may be borrowing what releasing would free; then the
        // cycles are leaked instead.
        if self.frame_stack.is_empty() {
            bytecode::release_layouts(self.layout_cache.layouts().map(|l| &**l), &self.retired_call_caches);
        }
        // Before the runtime the values were allocated from shuts down, which
        // is when it checks for leaks.
        for (mut storage, tydesc) in std::mem::take(&mut self.static_pool.entries) {
            unsafe {
                datalove_rt::c::dtlv_rti_any_destroy_local(
                    self.runtime.handle(), rtdt::AnyOwned::new(storage.as_mut_ptr()), &*tydesc);
            }
        }
    }
}

impl IrInterpreter {
    /// Create a new interpreter with default settings (debug output disabled).
    pub fn new() -> Self {
        Self::new_with_options(datalove_rt::c::DebugOutputMode::Disabled, None)
    }

    /// Create a new interpreter with the specified debug output mode.
    pub fn new_with_debug_mode(debug_mode: datalove_rt::c::DebugOutputMode) -> Self {
        Self::new_with_options(debug_mode, None)
    }

    /// Create a new interpreter with all configuration options.
    pub fn new_with_options(
        debug_mode: datalove_rt::c::DebugOutputMode,
        call_dispatcher: Option<Box<dyn CallDispatcher>>,
    ) -> Self {
        Self {
            runtime: datalove_rt::rust::Runtime::new_with_debug_mode(debug_mode),
            tydesc_table: IrTyDescTable::new(),
            layout_cache: LayoutCache::new(),
            code_epoch: 0,
            frame_stack: FrameStack::new(),
            retired_call_caches: Vec::new(),
            code_memory: RefCell::new(call_dispatcher.iter().filter_map(|d| d.code_memory()).collect()),
            call_dispatcher: RefCell::new(call_dispatcher),
            dispatcher_epoch: std::cell::Cell::new(0),
            call_weight: 1,
            native_table: NativeFunctionTable::new(),
            registered_natives: RefCell::new(Vec::new()),
            engine: Engine::from_env(),
            static_pool: StaticPool::default(),
            bc_stats: bytecode::BcStats {
                counting: std::env::var_os("DATALOVE_BC_STATS").is_some(),
                ..Default::default()
            },
        }
    }

    /// What lowering bodies to bytecode has done so far: how many, how many
    /// ops, and which kinds of op and of escape.
    pub fn bytecode_stats(&self) -> &bytecode::BcStats {
        &self.bc_stats
    }

    /// Get a mutable reference to the native function table.
    pub fn native_table_mut(&mut self) -> &mut NativeFunctionTable {
        &mut self.native_table
    }

    /// Get the runtime handle for memory management.
    pub fn runtime_handle(&self) -> datalove_rt::c::LocalRtHandle {
        self.runtime.handle()
    }

    /// Take the call dispatcher out of the interpreter.
    ///
    /// Returns the dispatcher if one was set, leaving None in its place.
    /// Useful for inspecting dispatcher state (like JIT stats) after execution.
    pub fn take_dispatcher(&self) -> Option<Box<dyn CallDispatcher>> {
        self.dispatcher_epoch.set(self.dispatcher_epoch.get() + 1);
        self.call_dispatcher.borrow_mut().take()
    }

    /// Tell the call dispatcher, if there is one, about natives compiled code
    /// may call; see [`CallDispatcher::natives_registered`].
    pub fn natives_registered(&self, symbols: &[(String, *const u8)], owner: std::sync::Arc<dyn std::any::Any + Send + Sync>) {
        self.registered_natives.borrow_mut().push((symbols.to_vec(), std::sync::Arc::clone(&owner)));
        if let Some(dispatcher) = self.call_dispatcher.borrow_mut().as_mut() {
            dispatcher.natives_registered(symbols, owner);
        }
    }

    /// Install `dispatcher` in place of the one installed, which is dropped,
    /// and with it, once nothing else holds a share, the memory its code is
    /// in; see [`CallDispatcher::code_memory`].
    ///
    /// Between calls, which `&mut self` and an empty frame stack say this is:
    /// nothing is running the old dispatcher's code, and the call sites
    /// planned to enter it are not trusted under the new one. The new one is
    /// told of every native registered so far, as the old one was.
    pub fn replace_dispatcher(&mut self, mut dispatcher: Box<dyn CallDispatcher>) {
        assert!(self.frame_stack.is_empty(), "a dispatcher is replaced between calls");
        if let Some(old) = self.call_dispatcher.get_mut().take() {
            if let Some(memory) = old.code_memory() {
                self.code_memory.get_mut().retain(|held| !std::rc::Rc::ptr_eq(held, &memory));
            }
        }
        for (symbols, owner) in self.registered_natives.get_mut().iter() {
            dispatcher.natives_registered(symbols, std::sync::Arc::clone(owner));
        }
        self.set_dispatcher(dispatcher);
    }

    /// What `f` makes of the installed dispatcher, if there is one.
    pub fn inspect_dispatcher<R>(&self, f: impl FnOnce(&dyn CallDispatcher) -> R) -> Option<R> {
        self.call_dispatcher.borrow().as_deref().map(f)
    }

    /// Install `dispatcher` in place of the one taken out to make a call,
    /// while that call runs, standing in for it.
    ///
    /// A call the dispatcher made takes it out of the interpreter for as long
    /// as the call runs, so that the dispatcher and the interpreter can each
    /// be borrowed. Compiled code calling back into the interpreter would run
    /// with no dispatcher at all, and nothing it called could be compiled or
    /// entered, unless something stands in. What stands in has to act for the
    /// same dispatcher, since plans made while it does are kept: the
    /// dispatcher epoch does not change.
    pub fn lend_dispatcher(&self, dispatcher: Box<dyn CallDispatcher>) {
        let mut slot = self.call_dispatcher.borrow_mut();
        assert!(slot.is_none(), "a dispatcher lent while one is installed");
        *slot = Some(dispatcher);
    }

    /// Take back what `lend_dispatcher` installed.
    pub fn reclaim_dispatcher(&self) -> Box<dyn CallDispatcher> {
        self.call_dispatcher.borrow_mut().take().expect("a dispatcher was lent")
    }

    /// Set or replace the call dispatcher.
    pub fn set_dispatcher(&self, dispatcher: Box<dyn CallDispatcher>) {
        if let Some(memory) = dispatcher.code_memory() {
            let mut held = self.code_memory.borrow_mut();
            if !held.iter().any(|m| std::rc::Rc::ptr_eq(m, &memory)) {
                held.push(memory);
            }
        }
        self.dispatcher_epoch.set(self.dispatcher_epoch.get() + 1);
        *self.call_dispatcher.borrow_mut() = Some(dispatcher);
    }

    /// What runs function bodies.
    pub fn engine(&self) -> Engine {
        self.engine
    }

    /// Choose what runs function bodies, before running any.
    pub fn set_engine(&mut self, engine: Engine) {
        debug_assert!(self.frame_stack.is_empty(), "switching engines mid-call");
        self.engine = engine;
    }

    /// Get mutable access to the type descriptor table.
    pub fn tydesc_table_mut(&mut self) -> &mut IrTyDescTable {
        &mut self.tydesc_table
    }

}

impl Default for IrInterpreter {
    fn default() -> Self {
        Self::new()
    }
}


/// Copy `size` bytes, without a call into `memcpy` for the sizes a scalar has.
///
/// The size is only known at run time, so a plain `copy_nonoverlapping` is a
/// call, and most of what the interpreter copies is one to eight bytes.
#[inline]
unsafe fn copy_bytes(src: *const u8, dest: *mut u8, size: usize) {
    unsafe {
        match size {
            0 => {}
            1 => std::ptr::copy_nonoverlapping(src, dest, 1),
            2 => std::ptr::copy_nonoverlapping(src, dest, 2),
            4 => std::ptr::copy_nonoverlapping(src, dest, 4),
            8 => std::ptr::copy_nonoverlapping(src, dest, 8),
            _ => std::ptr::copy_nonoverlapping(src, dest, size),
        }
    }
}
