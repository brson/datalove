//! Core codegen driver for translating IR to Cranelift.
//!
//! Translates [`IrCodeUnit`] to Cranelift IR using FunctionBuilder. The main type is
//! [`FunctionCompiler`], which handles the translation of a single function.
//!
//! # Submodules
//!
//! The driver -- bodies, blocks, operands, tracking bytes, signatures, static
//! consts and OSR entries -- and the codegen for each kind of instruction are
//! submodules, each said below what it holds.
//!
//! # Value representation
//!
//! IR values are represented in Cranelift as either:
//! - **Scalar**: Fits in a register (bools, integers, floats).
//! - **Aggregate**: Stored in the stack frame, tracked by pointer.
//!
//! All function parameters are passed by pointer. The implicit `rt_handle`
//! is threaded as the first parameter to all functions.
//!
//! # Block parameters (loop carries/brings)
//!
//! Block parameters implement loop carry/bring values. The representation differs
//! by value type:
//!
//! - **Scalars**: Cranelift block param IS the value. Pure SSA semantics - the
//!   value flows directly through Goto/Branch instructions.
//!
//! - **Aggregates**: Cranelift block param is a pointer to the source data.
//!   On block entry, we memcpy to the value's fixed frame location. This is
//!   necessary to prevent aliasing when the same frame location is both source
//!   and destination (common in loop carry scenarios).

/// Tuple/struct packing and unpacking.
mod aggregates;
/// Function call compilation.
mod calls;
/// Collection type construction.
mod collections;
/// Constant value materialization.
mod constants;
/// Intrinsic function codegen.
mod intrinsics;
/// List indexing operations.
mod lists;
/// Map indexing operations.
mod maps;
/// Cursors, a `for` loop's walk.
mod cursors;
/// Tensor indexing operations.
mod tensors;
/// Binary and unary operations.
mod ops;
/// Option and Result operations.
mod options;
/// Values of a dynamic type: those of a generic's type parameters.
mod dynamic;
/// Boxing operations (ErrorFrom, DataFrom).
mod boxing;
/// Runtime calls (DebugLog, Drop).
mod runtime;
/// Mutable slot operations.
mod slots;
/// Block terminators.
mod terminators;
/// Entering a function at a loop header (on-stack replacement).
mod osr;
mod tier_up;
/// Operands and values.
mod operands;
/// Function, native and local callee signatures.
mod signature;
/// Static consts and the passes that build and destroy them.
mod statics;
/// Tracking bytes.
mod tracking;
/// Copying and filling runs of bytes of a known length.
mod bytes;
/// Natives the compiler knows the meaning of, done in place of the call.
mod native_intrinsics;
/// Small aggregates held as words, in registers.
mod words;
/// Slots held in registers.
mod slot_vars;
pub use words::{load_regs, reg_pieces, store_regs, word_pieces};

/// Why defining a function failed, with the verifier's own account where it
/// is the verifier that refused it: `ModuleError` says only "Verifier errors".
fn define_error(e: cranelift_module::ModuleError) -> CraneliftError {
    match e {
        cranelift_module::ModuleError::Compilation(
            cranelift_codegen::CodegenError::Verifier(errors),
        ) => CraneliftError::Codegen(format!("define function: verifier errors:\n{}", errors)),
        e => CraneliftError::Codegen(format!("define function: {}", e)),
    }
}
/// Compiling a body, its blocks and its instructions.
mod translate;
#[cfg(test)]
mod tests;

pub use osr::OsrSpec;
pub use tier_up::TierUp;

/// A function compiled into the module: its id, and how many bytes of machine
/// code it came to.
pub struct Defined {
    pub id: FuncId,
    pub code_size: u32,
}
pub use signature::{
    arg_pass, build_entry_signature_for_func, define_entry_adapter, build_native_signature, build_signature_for_func,
    has_result, ret_pass, ArgPass, LocalCallee, ParamLayout, RetPass,
};
pub use statics::{empty_function_unit, static_const_key, StaticConstLoc, StaticConsts};
use osr::{reachable_from, OsrState};
use signature::return_slot_values;

use bct::lookup::LookupMap;

use cranelift_codegen::ir::{
    self as cl_ir,
    types as cl_types,
    InstBuilder,
    MemFlagsData,
};
use cranelift_codegen::isa::TargetIsa;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{FuncId, Linkage, Module};

use datalove_datafun_ir::{
    BlockId, CodeRef, ConstValue, FunctionContext, FunctionRegistry, IrBlock, IrCodeUnit, ParamMode,
    IrModuleId, IrType, Instruction, NativeContext, Operand, ParamId, SlotDest, SlotId,
    Terminator, ValueId,
};

use datalove_datafun_ir::frame_layout::FrameLayout;
use crate::runtime::RuntimeImports;
use crate::tydesc_emit::TyDescs;
use crate::types::{self, CraneliftRepr, PTR_TYPE};
use crate::CraneliftError;

/// Compiles a single IR function to Cranelift IR.
pub struct FunctionCompiler<'a, M: Module> {
    /// The IR code unit being compiled.
    func: &'a IrCodeUnit,
    /// Whether this code is the JIT's, which looks after each call for whether
    /// it is being abandoned, and abandons rather than stops when the stack is
    /// too deep; see `return_if_abandoning` and `check_stack`.
    abandon_on_errors: bool,
    /// Function-specific context (always present for compiled code units).
    func_ctx: &'a FunctionContext,
    /// Frame layout for values and slots.
    layout: FrameLayout,
    /// Target ISA for pointer size etc.
    isa: &'a dyn TargetIsa,
    /// Module for declaring functions.
    module: &'a mut M,
    /// Mapping from IR ValueId to Cranelift Value.
    values: LookupMap<ValueId, cl_ir::Value>,
    /// The values chosen to be held as words; see `words`.
    word_values: bct::lookup::LookupSet<ValueId>,
    /// The words of each value held so, in place of an entry in `values`.
    words: LookupMap<ValueId, Vec<cl_ir::Value>>,
    /// The variables of each slot held in registers; see `slot_vars`.
    slot_vars: LookupMap<SlotId, Vec<Variable>>,
    /// The references to a field of a slot held in registers, kept as where
    /// the field is.
    field_places: LookupMap<ValueId, slot_vars::FieldPlace>,
    /// Mapping from IR BlockId to Cranelift Block.
    blocks: LookupMap<BlockId, cl_ir::Block>,
    /// Mapping from IR ParamId to Cranelift Value (user params, not rt_handle).
    param_values: LookupMap<ParamId, cl_ir::Value>,
    /// The parameters passed by value and kept in registers, in place of an
    /// entry in `param_values`: each one's value or words, and the stack slot
    /// it is written to when an address of it is asked for.
    param_regs: LookupMap<ParamId, (Vec<cl_ir::Value>, cl_ir::StackSlot)>,
    /// How this function gives its result back: `ret_pass`'s say, or for an
    /// OSR entry, through `sret` as the interpreter takes it.
    ret: RetPass,
    /// Functions compiled beside this one, by their IR id.
    local_funcs: LookupMap<datalove_datafun_ir::CodeUnitId, LocalCallee>,
    /// Functions in a script unit that finished before this one.
    ///
    /// Keyed by the unit as well as the id, because a `CodeUnitId` numbers a
    /// unit's own functions from zero: unit 1's function 0 and unit 2's function
    /// 0 are two functions with one id, and a body calling both would otherwise
    /// put two callees under one key and reach whichever was declared second.
    external_funcs: LookupMap<(u32, datalove_datafun_ir::CodeUnitId), LocalCallee>,
    /// Mapping from module function (IrModuleId, FuncId) to Cranelift FuncId.
    module_funcs: LookupMap<(IrModuleId, datalove_datafun_ir::CodeUnitId), FuncId>,
    /// The code cell of each callee declared as a stub that reads one: the
    /// address of a word holding the callee's compiled code, zero until it
    /// has some. The JIT's; see `set_code_cells`.
    code_cells: LookupMap<FuncId, usize>,
    /// Instances of generics declared beside this function, by the callee
    /// and bindings of the calls that reach them: the JIT's, when it is
    /// specializing. See `set_instance_funcs`.
    instance_funcs: LookupMap<(CodeRef, Vec<IrType>), LocalCallee>,
    /// Where this function counts its work for the JIT, if it does; see
    /// `tier_up`.
    tier_up: Option<TierUp>,
    /// Function registry for looking up module functions.
    registry: Option<&'a FunctionRegistry>,
    /// Where the frame is: values, slots and tracking bytes, as `layout` says.
    frame_slot: Option<FrameBase>,
    /// The runtime's functions, as this module imports them.
    runtime: RuntimeImports,
    /// The module's type descriptors, shared by every function compiled into
    /// it. A descriptor is made the first time codegen asks for it.
    tydescs: &'a mut dyn TyDescs<M>,
    /// Runtime handle (implicit first parameter to all functions).
    rt_handle_param: Option<cl_ir::Value>,
    /// Sret pointer (implicit second parameter for aggregate returns).
    sret_param: Option<cl_ir::Value>,
    /// Values built straight into the caller's result slot rather than in
    /// this frame; see `return_slot_values`.
    return_slot: bct::lookup::LookupSet<ValueId>,
    /// Where the consts `StaticRef` names live.
    static_consts: StaticConsts,
    /// The stack memory constants are built in; see `constants::ConstScratch`.
    const_scratch: constants::ConstScratchArea,
    /// In a generic, the descriptor handed over for each of
    /// this function's type parameters.
    type_param_values: Vec<cl_ir::Value>,
    /// The descriptor table, filled on entry; see `dynamic`.
    table_values: Vec<cl_ir::Value>,
    /// Where each type is in the descriptor table.
    table_index: datalove_datafun_ir::TableIndex,
    /// Where each dynamic value is kept, on the shadow stack.
    dyn_storage: LookupMap<ValueId, cl_ir::Value>,
    /// Where each dynamic slot is kept, on the shadow stack.
    dyn_slot_storage: LookupMap<SlotId, cl_ir::Value>,
    /// The shadow stack's top and limit on entry, written back on return, for
    /// a function that takes space on it.
    shadow_mark: Option<(cl_ir::Value, cl_ir::Value)>,
    /// Where to enter, if this is an OSR entry rather than the function.
    osr_spec: Option<OsrSpec>,
    /// What compiling the OSR entry keeps, while it compiles.
    osr: Option<OsrState>,
}

/// Where a function's frame is.
///
/// Its own stack slot, or, for code entered partway through from the
/// interpreter (on-stack replacement), the interpreter's frame for the call,
/// which has the same layout and goes on being used in place.
#[derive(Clone, Copy)]
pub(crate) enum FrameBase {
    Slot(cl_ir::StackSlot),
    Ptr(cl_ir::Value),
}

impl FrameBase {
    /// The address `offset` bytes into the frame.
    pub(crate) fn addr(self, builder: &mut FunctionBuilder, offset: i32) -> cl_ir::Value {
        match self {
            FrameBase::Slot(slot) => builder.ins().stack_addr(PTR_TYPE, slot, offset),
            FrameBase::Ptr(base) => builder.ins().iadd_imm_s(base, offset as i64),
        }
    }
}

impl<'a, M: Module> FunctionCompiler<'a, M> {
    /// Where an option or result is built: in the caller's result slot if it
    /// is one `return_slot_values` found, otherwise where the value lives.
    fn wrap_dest(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
    ) -> Result<cl_ir::Value, CraneliftError> {
        match self.sret_param {
            Some(sret) if self.return_slot.contains(&dest) => Ok(sret),
            _ => self.dest_addr(builder, dest),
        }
    }

    /// Create a function compiler for `func`, whose code calls the runtime
    /// through `runtime`.
    ///
    /// Panics if the code unit is not a function.
    pub fn new(
        func: &'a IrCodeUnit,
        isa: &'a dyn TargetIsa,
        module: &'a mut M,
        runtime: RuntimeImports,
        tydescs: &'a mut dyn TyDescs<M>,
        registry: Option<&'a FunctionRegistry>,
    ) -> Self {
        let func_ctx = func.function_context()
            .expect("FunctionCompiler requires a function code unit");

        let layout = FrameLayout::compute(
            &func_ctx.param_types,
            &func.value_types,
            &func.slot_types,
            &func.tracked_slots,
            &func_ctx.tracked_params,
        );

        Self {
            func,
            abandon_on_errors: false,
            func_ctx,
            layout,
            isa,
            module,
            values: LookupMap::default(),
            word_values: bct::lookup::LookupSet::default(),
            words: LookupMap::default(),
            slot_vars: LookupMap::default(),
            field_places: LookupMap::default(),
            blocks: LookupMap::default(),
            param_values: LookupMap::default(),
            param_regs: LookupMap::default(),
            ret: RetPass::Unit,
            local_funcs: LookupMap::default(),
            external_funcs: LookupMap::default(),
            module_funcs: LookupMap::default(),
            code_cells: LookupMap::default(),
            instance_funcs: LookupMap::default(),
            tier_up: None,
            registry,
            frame_slot: None,
            runtime,
            tydescs,
            rt_handle_param: None,
            sret_param: None,
            return_slot: return_slot_values(func),
            static_consts: StaticConsts::default(),
            const_scratch: constants::ConstScratchArea::default(),
            type_param_values: Vec::new(),
            table_values: Vec::new(),
            table_index: datalove_datafun_ir::TableIndex::new(&func_ctx.descriptor_table),
            dyn_storage: LookupMap::default(),
            dyn_slot_storage: LookupMap::default(),
            shadow_mark: None,
            osr_spec: None,
            osr: None,
        }
    }

    /// The descriptor for a type, emitted the first time anything asks.
    ///
    /// On demand rather than collected beforehand: a list made up front had to
    /// foresee every type codegen would reach for, and each one it missed --
    /// a payload inside a constant, the row of an empty table -- was a
    /// function that would not compile.
    ///
    /// A dynamic type has no static descriptor, only a template, so asking
    /// for one is refused: such a site wants `static_tydesc`, which reads the
    /// descriptor table.
    pub(crate) fn tydesc(&mut self, builder: &mut FunctionBuilder, ty: &IrType) -> Result<cl_ir::Value, CraneliftError> {
        if ty.is_dynamic() {
            return Err(CraneliftError::Unsupported(format!(
                "a static descriptor for {ty}, which mentions a type parameter")));
        }
        self.descriptor(builder, ty)
    }

    /// The descriptor of `ty` as a value, whether or not `ty` mentions a type
    /// parameter: for a dynamic type, the template its descriptors are made
    /// from.
    pub(crate) fn descriptor(&mut self, builder: &mut FunctionBuilder, ty: &IrType) -> Result<cl_ir::Value, CraneliftError> {
        // By its symbol rather than, where the JIT knows the address, as a
        // constant: Cranelift keeps a constant used twice live in a register
        // across the calls between, where it makes a symbol's address again
        // at each use. That was 0.7% more instructions on `benchvs/storage`.
        let id = self.tydescs.tydesc(self.module, ty)?;
        let gv = self.module.declare_data_in_func(id, builder.func);
        Ok(builder.ins().symbol_value(PTR_TYPE, gv))
    }

    /// Have compiled code look after each call it makes for whether the call
    /// is being abandoned, and return if so: what the JIT's code has to do,
    /// since what it calls may be interpreted.
    pub fn abandon_on_interpreter_errors(&mut self) {
        self.abandon_on_errors = true;
    }

    /// Set all local function mappings at once.
    ///
    /// Use this for two-pass compilation where all functions are declared first.
    pub fn set_local_funcs(
        &mut self,
        local_funcs: LookupMap<datalove_datafun_ir::CodeUnitId, LocalCallee>,
    ) {
        self.local_funcs = local_funcs;
    }

    /// Set the functions reached by a `CodeRef::External`, which a script unit
    /// after the first has and nothing else does.
    pub fn set_external_funcs(
        &mut self,
        external_funcs: LookupMap<(u32, datalove_datafun_ir::CodeUnitId), LocalCallee>,
    ) {
        self.external_funcs = external_funcs;
    }

    /// Set all module function mappings at once.
    ///
    /// Use this for three-pass compilation where all module functions are declared first.
    pub fn set_module_funcs(&mut self, module_funcs: LookupMap<(IrModuleId, datalove_datafun_ir::CodeUnitId), FuncId>) {
        self.module_funcs = module_funcs;
    }

    /// Set the code cell of each callee whose declared function is a stub
    /// that reads one.
    ///
    /// A call to such a callee reads the cell itself and calls the code
    /// there, and calls the stub only while the cell is empty: the stub is a
    /// function of its own, and going through it was a third of a call
    /// between compiled functions.
    pub fn set_code_cells(&mut self, code_cells: LookupMap<FuncId, usize>) {
        self.code_cells = code_cells;
    }

    /// Set the instances that calls to generics at concrete bindings reach.
    ///
    /// A call to `code_ref` with `bindings` that has an instance here calls
    /// the instance, a concrete function with its own signature, and hands
    /// over no descriptors. One that has none calls the generic as always.
    pub fn set_instance_funcs(&mut self, instance_funcs: LookupMap<(CodeRef, Vec<IrType>), LocalCallee>) {
        self.instance_funcs = instance_funcs;
    }

}
