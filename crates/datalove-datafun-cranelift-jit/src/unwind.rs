//! A `JITModule` whose code a panic can unwind through.
//!
//! cranelift-jit does not tell the system's unwinder about the code it makes,
//! so a panic that met a compiled frame found no way past it and aborted the
//! process: one in the runtime or a native called from compiled code, or in
//! the interpreter under a call compiled code made. [`UnwindModule`] keeps
//! the unwind information Cranelift computes for each function it defines,
//! and once the functions are where they will run, writes it out as
//! `.eh_frame` and registers it, as a dynamic linker does for a library it
//! loads.
//!
//! The unwinding this gives is the panic's alone. Compiled frames own no Rust
//! values, so passing them runs nothing; what they leave is the runtime's,
//! and whoever catches the panic starts the session again.

use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::gimli::write::{Address, EhFrame, EndianVec, FrameTable};
use cranelift_codegen::gimli::RunTimeEndian;
use cranelift_codegen::ir;
use cranelift_codegen::isa::unwind::UnwindInfo;
use cranelift_codegen::isa::TargetIsa;
use cranelift_codegen::Context;
use cranelift_jit::JITModule;
use cranelift_module::{
    DataDescription, DataId, FuncId, Linkage, Module, ModuleDeclarations, ModuleError, ModuleReloc, ModuleResult,
};

/// A `JITModule` that registers its functions' unwind information.
pub struct UnwindModule {
    inner: JITModule,
    /// The unwind information of the functions defined since the last
    /// finalization, which have no address yet.
    pending: Vec<(FuncId, UnwindInfo)>,
    /// Each `.eh_frame` registered, and what was registered from it.
    ///
    /// Leaked, as the code it describes is, if the module is dropped rather
    /// than freed: the unwinder reads it for as long as the code can run.
    frames: Vec<Registered>,
}

/// An `.eh_frame` handed to the unwinder.
///
/// Held by pointer, so that dropping one leaks it rather than freeing what
/// the unwinder reads.
struct Registered {
    eh_frame: *mut [u8],
    /// What was passed to `__register_frame`: the table, or each of its
    /// entries, by the unwinder's convention.
    entries: Vec<*const u8>,
}

impl UnwindModule {
    pub fn new(inner: JITModule) -> Self {
        UnwindModule { inner, pending: Vec::new(), frames: Vec::new() }
    }

    /// Finalize the functions defined since last time, as
    /// `JITModule::finalize_definitions` does, and register their unwind
    /// information now that their addresses are known.
    pub fn finalize_definitions(&mut self) -> ModuleResult<()> {
        self.inner.finalize_definitions()?;
        let pending = std::mem::take(&mut self.pending);
        if pending.is_empty() {
            return Ok(());
        }
        let isa = self.inner.isa();
        let cie = isa.create_systemv_cie().expect("an ISA that gives System V unwind information has a CIE");
        let mut table = FrameTable::default();
        let cie_id = table.add_cie(cie);
        for (id, info) in pending {
            let UnwindInfo::SystemV(info) = info else {
                unreachable!("System V unwind information is all `register` is given");
            };
            let address = self.inner.get_finalized_function(id).addr() as u64;
            table.add_fde(cie_id, info.to_fde(Address::Constant(address)));
        }
        let endian = match isa.endianness() {
            ir::Endianness::Little => RunTimeEndian::Little,
            ir::Endianness::Big => RunTimeEndian::Big,
        };
        let mut eh_frame = EhFrame(EndianVec::new(endian));
        table.write_eh_frame(&mut eh_frame).map_err(|e| ModuleError::Backend(e.into()))?;
        let mut bytes = eh_frame.0.into_vec();
        // The unwinder reads a table until an entry of length zero.
        bytes.extend_from_slice(&[0; 4]);
        // SAFETY: the table describes code that stays where it is until
        // `free_memory`, which deregisters it first.
        self.frames.push(unsafe { register(bytes.into_boxed_slice()) });
        Ok(())
    }

    pub fn get_finalized_function(&self, func_id: FuncId) -> *const u8 {
        self.inner.get_finalized_function(func_id)
    }

    /// Deregister the module's unwind information and free its memory, as
    /// `JITModule::free_memory`.
    ///
    /// # Safety
    ///
    /// As `JITModule::free_memory`: nothing may run the module's code again.
    pub unsafe fn free_memory(self) {
        for registered in self.frames {
            // SAFETY: registered by `register`, and its code is not run again.
            unsafe { deregister(registered) };
        }
        unsafe { self.inner.free_memory() };
    }
}

impl Module for UnwindModule {
    fn isa(&self) -> &dyn TargetIsa {
        self.inner.isa()
    }

    fn declarations(&self) -> &ModuleDeclarations {
        self.inner.declarations()
    }

    fn declare_function(&mut self, name: &str, linkage: Linkage, signature: &ir::Signature) -> ModuleResult<FuncId> {
        self.inner.declare_function(name, linkage, signature)
    }

    fn declare_anonymous_function(&mut self, signature: &ir::Signature) -> ModuleResult<FuncId> {
        self.inner.declare_anonymous_function(signature)
    }

    fn declare_data(&mut self, name: &str, linkage: Linkage, writable: bool, tls: bool) -> ModuleResult<DataId> {
        self.inner.declare_data(name, linkage, writable, tls)
    }

    fn declare_anonymous_data(&mut self, writable: bool, tls: bool) -> ModuleResult<DataId> {
        self.inner.declare_anonymous_data(writable, tls)
    }

    fn define_function_with_control_plane(
        &mut self,
        func: FuncId,
        ctx: &mut Context,
        ctrl_plane: &mut ControlPlane,
    ) -> ModuleResult<()> {
        self.inner.define_function_with_control_plane(func, ctx, ctrl_plane)?;
        let compiled = ctx.compiled_code().expect("a function just defined is compiled");
        match compiled.create_unwind_info(self.inner.isa())? {
            Some(info @ UnwindInfo::SystemV(_)) => self.pending.push((func, info)),
            // A function that saves nothing and calls nothing, which needs
            // no description to be stepped over.
            None => {}
            // Windows' unwind information goes to `RtlAddFunctionTable`,
            // which nothing calls yet: a panic under compiled code aborts
            // there, as it did everywhere before this module.
            Some(_) => {}
        }
        Ok(())
    }

    fn define_function_bytes(
        &mut self,
        _func_id: FuncId,
        _alignment: u64,
        _bytes: &[u8],
        _relocs: &[ModuleReloc],
    ) -> ModuleResult<()> {
        unimplemented!("a function defined by its bytes has no unwind information to register")
    }

    fn define_data(&mut self, data_id: DataId, data: &DataDescription) -> ModuleResult<()> {
        self.inner.define_data(data_id, data)
    }
}

unsafe extern "C" {
    fn __register_frame(begin: *const u8);
    fn __deregister_frame(begin: *const u8);
}

/// Hand an `.eh_frame` to the unwinder.
///
/// libgcc's `__register_frame` takes a whole table, and the LLVM libunwind
/// macOS has takes a single frame description; see its `__register_frame`.
///
/// # Safety
///
/// The code the table describes must stay where it is until the table is
/// deregistered.
unsafe fn register(eh_frame: Box<[u8]>) -> Registered {
    let mut entries = Vec::new();
    if cfg!(target_os = "macos") {
        let start = eh_frame.as_ptr();
        let end = unsafe { start.add(eh_frame.len() - 4) };
        let mut current = start;
        while current < end {
            // SAFETY: each entry begins with its length, less the length's
            // own four bytes, and the first is the CIE.
            let len = unsafe { std::ptr::read_unaligned(current as *const u32) } as usize;
            if current != start {
                entries.push(current);
            }
            current = unsafe { current.add(len + 4) };
        }
    } else {
        entries.push(eh_frame.as_ptr());
    }
    for &entry in &entries {
        // SAFETY: an entry of a well-formed table, which the caller keeps
        // describing live code.
        unsafe { __register_frame(entry) };
    }
    Registered { eh_frame: Box::into_raw(eh_frame), entries }
}

/// Take back what `register` handed the unwinder, before its code goes.
///
/// # Safety
///
/// `registered` must have come from `register`.
unsafe fn deregister(registered: Registered) {
    for &entry in &registered.entries {
        unsafe { __deregister_frame(entry) };
    }
    // SAFETY: made by `Box::into_raw` in `register`, and no longer read.
    drop(unsafe { Box::from_raw(registered.eh_frame) });
}
