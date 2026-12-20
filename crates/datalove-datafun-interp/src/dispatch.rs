//! Call dispatch trait for extensibility.
//!
//! Allows external code (like a JIT) to intercept function calls.

use std::any::Any;
use std::sync::Arc;

use bct::lookup::LookupSet;
use datalove_datafun_ir::{CodeRef, CodeUnitId, IrCodeUnit, IrModuleId};
use datalove_rt::c::LocalRtHandle;

use crate::error::InterpError;
use crate::env::{ExecutionContext, FunctionRegistry};
use crate::frame::FrameStore;
use crate::value::Destination;
use crate::IrInterpreter;

/// A function, named so that two units cannot mean the same thing by it.
///
/// `CodeRef::Local` is relative to whichever unit's list is in scope, so it is
/// not something to remember a function by: every script unit numbers its own
/// functions from zero. Resolving it against that unit gives a name that holds
/// still, and one a later unit's `CodeRef::External` agrees with, since both
/// denote the same function.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FuncIdentity {
    /// A script unit's function: the unit that owns it, and its id there.
    Unit { unit: u32, id: CodeUnitId },
    /// A module function, which is already unambiguous.
    Module { module: IrModuleId, id: CodeUnitId },
    /// An instance of a generic that a dispatcher made at run time, by the
    /// dispatcher's own numbering.
    ///
    /// The interpreter never runs one: it runs the generic, with the
    /// descriptors of the binding, which means the same. It meets the
    /// identity only as a key for what is kept per function.
    Instance { id: u32 },
}

/// Whether function `f` is one a module recompile replaced, given what
/// `ModuleFunctionRegistry::replaced_by` said it replaced.
///
/// A script unit's functions are, all of them, since any of them may call a
/// replaced module function; an instance is not picked by its own identity
/// (see `CallDispatcher::bodies_replaced`).
pub fn replaced_by_modules(replaced: &LookupSet<(IrModuleId, CodeUnitId)>, f: &FuncIdentity) -> bool {
    match f {
        FuncIdentity::Unit { .. } => true,
        FuncIdentity::Module { module, id } => replaced.contains(&(*module, *id)),
        FuncIdentity::Instance { .. } => false,
    }
}

impl FuncIdentity {
    /// Name the function a reference reaches.
    ///
    /// `scope_unit` is the unit whose local functions are in scope, which is
    /// what a `Local` reference is relative to.
    pub fn of(code_ref: &CodeRef, scope_unit: u32) -> Self {
        match code_ref {
            CodeRef::Local(id) => FuncIdentity::Unit { unit: scope_unit, id: *id },
            CodeRef::External { unit, id } => FuncIdentity::Unit { unit: *unit, id: *id },
            CodeRef::Module { module, id } => FuncIdentity::Module { module: *module, id: *id },
        }
    }
}

/// The most words a compiled function is entered with: the runtime handle, the
/// `sret` pointer, and up to eight of arguments and descriptors.
pub const MAX_ENTRY_WORDS: usize = 10;

/// Compiled code for a function, entered with the words its signature takes.
///
/// Those are the runtime handle; the result's address if `uses_sret`; a
/// pointer to each argument; then a descriptor for each of the function's
/// type parameters.
///
/// Or, at a loop header (`at_loop`): the runtime handle, the result's address
/// if `uses_sret`, and the interpreter's frame for the call, in which the code
/// runs the rest of the call.
#[derive(Clone, Copy, Debug)]
pub struct CompiledEntry {
    pub code_ptr: *const u8,
    pub uses_sret: bool,
    pub at_loop: bool,
}

/// How the interpreter is to go on at a site it runs without asking: a call
/// site it has planned, or a loop header.
///
/// A dispatcher that is to see what happens there has to say how it wants to
/// see it. The interpreter asks when it plans the call site or first reaches
/// the header, and asks again when the answer runs out.
#[derive(Clone, Copy, Debug)]
pub enum SitePolicy {
    /// Offer every call to `dispatch_call`, planning none; at a loop header,
    /// ask again at the next iteration.
    EveryCall,
    /// Interpret, and do not ask again.
    Interpret,
    /// Interpret `n` more calls or iterations, then ask again. A call site
    /// offers the `n`th to `dispatch_call` as standing for all of them
    /// (`DispatchCallContext::weight`); a loop header reports them to
    /// `loop_policy`.
    Count(u32),
    /// Enter compiled code, through `call_compiled`.
    Enter(CompiledEntry),
    /// Enter compiled code, through `call_compiled`, for `n` more calls,
    /// and offer the `n`th to `dispatch_call` as standing for all of them
    /// (`DispatchCallContext::weight`), then ask again. For a dispatcher
    /// that has code for the call but is counting toward better code.
    EnterCounting(CompiledEntry, u32),
    /// Enter the compiled code of `func`, an instance of the generic the site
    /// calls at the site's binding, through `call_compiled`: with the
    /// arguments and no descriptors. Only for a call site whose binding is the
    /// same at every call.
    EnterInstance(FuncIdentity, CompiledEntry),
}

/// Result of dispatching a call.
pub enum DispatchResult {
    /// Call was handled by the dispatcher.
    Handled(Result<(), InterpError>),
    /// Fall through to interpreter.
    NotHandled,
}

/// Context provided to the dispatcher for mixed-mode execution.
///
/// This contains everything needed for JIT code to call back to the interpreter.
pub struct DispatchCallContext<'a, 'b> {
    /// Execution context with local functions.
    pub exec_ctx: &'a ExecutionContext<'a>,
    /// Function registry for module/external function lookup.
    pub registry: &'a FunctionRegistry,
    /// Frame store for interpreter state.
    pub frames: &'a mut FrameStore,
    /// Interpreter for executing non-compiled functions.
    pub interp: &'b mut IrInterpreter,
    /// A descriptor for each of the callee's type parameters, for what the
    /// call bound it to. Empty for a callee that is not generic.
    pub type_params: &'a [*const datalove_rtdt::TyDesc],
    /// How many calls this one stands for: more than one when a planned call
    /// site counted calls it did not offer (`SitePolicy::Count`).
    pub weight: u32,
}

/// Trait for intercepting function calls.
///
/// Implement this to provide custom call dispatch, such as JIT compilation.
pub trait CallDispatcher {
    /// Attempt to dispatch a function call.
    ///
    /// Returns `DispatchResult::Handled` if the call was executed,
    /// or `DispatchResult::NotHandled` to fall through to the interpreter.
    ///
    /// # Arguments
    ///
    /// * `code_ref` - The code reference being called
    /// * `func` - The resolved function as IrCodeUnit
    /// * `args` - Pointers at the arguments
    /// * `ret_dest` - Destination for return value
    /// * `rt_handle` - Runtime handle
    /// * `call_ctx` - Context for mixed-mode execution (JIT calling interpreter)
    fn dispatch_call(
        &mut self,
        code_ref: &CodeRef,
        func: &IrCodeUnit,
        args: &[*mut u8],
        ret_dest: Destination,
        rt_handle: LocalRtHandle,
        call_ctx: DispatchCallContext<'_, '_>,
    ) -> DispatchResult;

    /// How a planned call site is to make calls to `func`, whose body is
    /// `body`, from now on.
    ///
    /// `bindings` is the descriptor of what the site binds each of `func`'s
    /// type parameters to, when that is the same at every call: empty for a
    /// function that is not generic, and `None` for a site in a generic that
    /// binds them to its own.
    ///
    /// The default sees every call, as a dispatcher always has.
    fn site_policy(
        &mut self,
        func: FuncIdentity,
        body: &IrCodeUnit,
        bindings: Option<&[*const datalove_rtdt::TyDesc]>,
    ) -> SitePolicy {
        let _ = (func, body, bindings);
        SitePolicy::EveryCall
    }

    /// Enter `entry`, which `site_policy` or `loop_policy` gave for `func`,
    /// with the words `CompiledEntry` says it takes.
    ///
    /// `call_ctx` is for the compiled code to call back into the interpreter
    /// with; its shape descriptors are already among the words.
    fn call_compiled(
        &mut self,
        func: FuncIdentity,
        entry: CompiledEntry,
        words: &[*mut u8],
        call_ctx: DispatchCallContext<'_, '_>,
    ) -> Result<(), InterpError> {
        let _ = (func, entry, words, call_ctx);
        unreachable!("a dispatcher that gives no compiled entries was asked to enter one")
    }

    /// What to do about the loop headed by `header` in `func`, whose body is
    /// `body`, now that the interpreter has run `iterations` more of it.
    ///
    /// Asked by a frame running the body, at the header, whose state is
    /// therefore that of entering it. `call_ctx` is that frame's: the context
    /// it runs in, and so what compiled code would call back into the
    /// interpreter with.
    fn loop_policy(
        &mut self,
        func: FuncIdentity,
        body: &IrCodeUnit,
        header: datalove_datafun_ir::BlockId,
        iterations: u32,
        call_ctx: DispatchCallContext<'_, '_>,
    ) -> Result<SitePolicy, InterpError> {
        let _ = (func, body, header, iterations, call_ctx);
        Ok(SitePolicy::Interpret)
    }

    /// The functions `which` picks are about to be other functions under the
    /// same identities, or none: forget what is kept about them.
    ///
    /// Every function whose compiled code can reach them is among them; see
    /// `IrInterpreter::forget_bodies`. An instance is not picked by its own
    /// identity, and goes with its generic. Bodies are replaced between units,
    /// with no frame running, so nothing compiled from an old body can still
    /// be running. The default suits a dispatcher that keeps nothing per
    /// function.
    fn bodies_replaced(&mut self, which: &dyn Fn(&FuncIdentity) -> bool) {
        let _ = which;
    }

    /// Natives that compiled code may call, by symbol and address, and a share
    /// of what the code behind the addresses lives in.
    ///
    /// The interpreter calls natives through its own table. A dispatcher that
    /// compiles calls to them needs the addresses instead, and has to keep
    /// `owner` for as long as its code may run, since the addresses are
    /// emitted into it. The default compiles nothing and needs neither.
    fn natives_registered(&mut self, symbols: &[(String, *const u8)], owner: Arc<dyn Any + Send + Sync>) {
        let _ = (symbols, owner);
    }

    /// A share of the memory the dispatcher's compiled code and its data are
    /// in, which an interpreter it is installed in holds until the
    /// interpreter's runtime has shut down, or until
    /// `IrInterpreter::replace_dispatcher` replaces it.
    ///
    /// Values compiled code made used to point into that memory, at the type
    /// descriptors the JIT emitted there, and could outlive the dispatcher:
    /// one can be taken out of the interpreter, or replaced, and dropped,
    /// while the session's bindings stay. The JIT's code points at this
    /// interpreter's descriptors now instead, so no value does, and the
    /// memory can go once no frame is running the code and no call site will
    /// enter it. The interpreter knows that much only between calls, when a
    /// replacement bumps the dispatcher epoch; a dispatcher merely set or
    /// taken out may be put back, and its share is kept. The default
    /// compiles nothing and has none.
    fn code_memory(&self) -> Option<std::rc::Rc<dyn Any>> {
        None
    }

    /// What the dispatcher has done, as a report for a person; `None` for one
    /// with nothing to say, which is the default.
    ///
    /// `module_path` names the module an `IrModuleId` is, where it is known.
    fn report(&self, module_path: &dyn Fn(IrModuleId) -> Option<String>) -> Option<String> {
        let _ = module_path;
        None
    }

    /// Convert to Any for downcasting.
    ///
    /// Used to access dispatcher-specific state (like JIT stats) after execution.
    fn as_any(&self) -> &dyn Any;

    /// Convert to mutable Any for downcasting.
    fn as_any_mut(&mut self) -> &mut dyn Any;
}
