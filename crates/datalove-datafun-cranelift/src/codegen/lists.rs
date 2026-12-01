//! List indexing instruction compilation.

use rmx::prelude::*;
use cranelift_codegen::ir::{self as cl_ir, types as cl_types, BlockArg, InstBuilder, MemFlagsData};
use cranelift_frontend::FunctionBuilder;
use cranelift_module::Module;

use datalove_datafun_ir::{IrType, Operand, ValueId};

use crate::index_types::INDEX_TYPE;
use crate::types::{self, CraneliftRepr, PTR_TYPE};
use crate::CraneliftError;

use super::FunctionCompiler;

impl<'a, M: Module> FunctionCompiler<'a, M> {
    /// Compile a ListBoundsCheck instruction.
    ///
    /// Loads the list size and compares against the index.
    pub(super) fn compile_list_bounds_check(
        &mut self,
        builder: &mut FunctionBuilder,
        is_valid: ValueId,
        list: &Operand,
        index: &Operand,
    ) -> Result<(), CraneliftError> {
        let list_ptr = self.get_operand_ptr(builder, list)?;
        let idx = self.get_operand_value(builder, index)?;

        let size_offset = std::mem::offset_of!(datalove_rtdt::List, size) as i32;
        let list_size = builder.ins().load(INDEX_TYPE, MemFlagsData::new(), list_ptr, size_offset);

        let is_valid_val = builder.ins().icmp(
            cl_ir::condcodes::IntCC::UnsignedLessThan,
            idx,
            list_size,
        );

        self.values.insert(is_valid, is_valid_val);
        Ok(())
    }

    /// Compute the address of an element in a list's data buffer.
    ///
    /// `list_ptr` points to the List struct. Element address is
    /// `list.data + index * elem_size`, the size read from the element's
    /// descriptor where its type is dynamic.
    fn compute_element_addr(
        &mut self,
        builder: &mut FunctionBuilder,
        list_ptr: cl_ir::Value,
        idx: cl_ir::Value,
        elem_ty: &IrType,
    ) -> Result<cl_ir::Value, CraneliftError> {
        let data_ptr = builder.ins().load(PTR_TYPE, MemFlagsData::new(), list_ptr, 0);
        let elem_size_val = self.value_size(builder, elem_ty)?;

        // Widen index to pointer width if needed.
        let idx_wide = if INDEX_TYPE != PTR_TYPE {
            builder.ins().uextend(PTR_TYPE, idx)
        } else {
            idx
        };

        let offset = builder.ins().imul(idx_wide, elem_size_val);
        Ok(builder.ins().iadd(data_ptr, offset))
    }

    /// Compile a ListGet instruction.
    ///
    /// Checks the bounds and loads the element only if the index is in them.
    pub(super) fn compile_list_get(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        is_valid: ValueId,
        list: &Operand,
        index: &Operand,
    ) -> Result<(), CraneliftError> {
        let list_ty = self.get_operand_type(list)?;
        let elem_ty = match &list_ty {
            IrType::List(e) => e.as_ref().C(),
            _ => return Err(CraneliftError::Codegen(format!(
                "ListGet on non-list type: {:?}", list_ty
            ))),
        };
        let elem_repr = types::ir_type_to_cranelift(&elem_ty);

        let list_ptr = self.get_operand_ptr(builder, list)?;
        let idx = self.get_operand_value(builder, index)?;

        // Bounds check.
        let size_offset = std::mem::offset_of!(datalove_rtdt::List, size) as i32;
        let list_size = builder.ins().load(INDEX_TYPE, MemFlagsData::new(), list_ptr, size_offset);
        let is_valid_val = builder.ins().icmp(
            cl_ir::condcodes::IntCC::UnsignedLessThan,
            idx,
            list_size,
        );
        self.values.insert(is_valid, is_valid_val);

        let load_block = builder.create_block();
        let skip_block = builder.create_block();
        let merge_block = builder.create_block();

        match &elem_repr {
            CraneliftRepr::Scalar(cl_ty) => {
                let cl_ty = *cl_ty;
                builder.append_block_param(merge_block, cl_ty);

                builder.ins().brif(is_valid_val, load_block, &[], skip_block, &[]);

                // Load block: load element value, jump to merge.
                builder.switch_to_block(load_block);
                builder.seal_block(load_block);
                let elem_addr = self.compute_element_addr(builder, list_ptr, idx, &elem_ty)?;
                let val = builder.ins().load(cl_ty, MemFlagsData::new(), elem_addr, 0);
                builder.ins().jump(merge_block, &[BlockArg::from(val)]);

                // Skip block: provide dummy value, jump to merge.
                builder.switch_to_block(skip_block);
                builder.seal_block(skip_block);
                let zero = Self::emit_scalar_zero(builder, cl_ty);
                builder.ins().jump(merge_block, &[BlockArg::from(zero)]);

                // Merge block: phi value is the result.
                builder.switch_to_block(merge_block);
                builder.seal_block(merge_block);
                let phi_val = builder.block_params(merge_block)[0];
                self.values.insert(dest, phi_val);
            }
            CraneliftRepr::Aggregate(_) => {
                // Allocate dest in frame.
                let dest_addr = self.dest_addr(builder, dest)?;

                builder.ins().brif(is_valid_val, load_block, &[], skip_block, &[]);

                // Load block: clone element to dest.
                builder.switch_to_block(load_block);
                builder.seal_block(load_block);
                let elem_addr = self.compute_element_addr(builder, list_ptr, idx, &elem_ty)?;

                let runtime = self.runtime;
                let rt_handle = self.rt_handle_param.ok_or_else(|| {
                    CraneliftError::Codegen("ListGet aggregate requires runtime handle".into())
                })?;
                let tydesc_ptr = self.tydesc_value(builder, &elem_ty)?;

                let clone_ref = self.module.declare_func_in_func(runtime.clone_local, builder.func);
                let call = builder.ins().call(clone_ref, &[
                    rt_handle,
                    elem_addr,
                    tydesc_ptr,
                    dest_addr,
                    tydesc_ptr,
                ]);
                let status = builder.inst_results(call)[0];
                self.stop_unless_ok(builder, status)?;
                builder.ins().jump(merge_block, &[]);

                // Skip block: dest is undefined per IR semantics.
                builder.switch_to_block(skip_block);
                builder.seal_block(skip_block);
                builder.ins().jump(merge_block, &[]);

                // Merge block.
                builder.switch_to_block(merge_block);
                builder.seal_block(merge_block);
                self.values.insert(dest, dest_addr);
            }
        }

        // Conditionally mark dest tracking byte based on is_valid.
        self.emit_conditional_tracking(builder, dest, is_valid_val);

        Ok(())
    }

    /// Compile a ListSet instruction.
    ///
    /// The runtime checks the index, destroys the old element and stores the
    /// new one in whatever shape it arrived, or destroys the new one if the
    /// index is past the end; the status says which. Where the element type is
    /// known here and owns nothing, that is a bounds check and a store, and
    /// those are emitted instead.
    pub(super) fn compile_list_set(
        &mut self,
        builder: &mut FunctionBuilder,
        is_valid: ValueId,
        list: &Operand,
        index: &Operand,
        value: &Operand,
    ) -> Result<(), CraneliftError> {
        let elem_ty = match self.get_operand_type(list)? {
            IrType::List(e) => *e,
            IrType::Ref(inner) if matches!(*inner, IrType::List(_)) => {
                let IrType::List(e) = *inner else { unreachable!("matched a list") };
                *e
            }
            other => return Err(CraneliftError::Codegen(format!("ListSet on non-list type: {other:?}"))),
        };
        if elem_ty.is_copy() {
            return self.compile_list_set_copy(builder, is_valid, list, index, value, &elem_ty);
        }

        let set = self.runtime.list_set;
        let list_ptr = self.get_operand_ptr(builder, list)?;
        let list_tydesc = self.operand_tydesc(builder, list)?;
        let idx = self.get_operand_value(builder, index)?;
        self.compile_checked_set(builder, is_valid, set, [list_ptr, list_tydesc, idx], value)
    }

    /// A ListSet of an element that owns nothing, whose type the static type
    /// says: there is nothing to destroy either side, in bounds or out.
    fn compile_list_set_copy(
        &mut self,
        builder: &mut FunctionBuilder,
        is_valid: ValueId,
        list: &Operand,
        index: &Operand,
        value: &Operand,
        elem_ty: &IrType,
    ) -> Result<(), CraneliftError> {
        self.compile_list_bounds_check(builder, is_valid, list, index)?;
        let valid = self.values[&is_valid];

        let write_block = builder.create_block();
        let after = builder.create_block();
        builder.ins().brif(valid, write_block, &[], after, &[]);
        builder.switch_to_block(write_block);
        builder.seal_block(write_block);

        let list_ptr = self.get_operand_ptr(builder, list)?;
        let idx = self.get_operand_value(builder, index)?;
        let repr = types::ir_type_to_cranelift(elem_ty);
        let elem_addr = self.compute_element_addr(builder, list_ptr, idx, elem_ty)?;
        match repr {
            CraneliftRepr::Scalar(_) => {
                let val = self.get_operand_value(builder, value)?;
                builder.ins().store(MemFlagsData::new(), val, elem_addr, 0);
            }
            CraneliftRepr::Aggregate(layout) => {
                let src = self.get_operand_ptr(builder, value)?;
                self.copy_bytes(builder, elem_addr, src, layout.size as u64);
            }
        }
        builder.ins().jump(after, &[]);

        builder.switch_to_block(after);
        builder.seal_block(after);
        Ok(())
    }

    /// A byte on the stack for a runtime function to write a `bool` answer to,
    /// and its address.
    pub(super) fn bool_out_slot(builder: &mut FunctionBuilder) -> cl_ir::Value {
        let slot = builder.create_sized_stack_slot(cl_ir::StackSlotData::new(
            cl_ir::StackSlotKind::ExplicitSlot,
            1,
            types::align_shift(1),
        ));
        builder.ins().stack_addr(PTR_TYPE, slot, 0)
    }

    /// Read back the `bool` a runtime function wrote at `addr`.
    pub(super) fn load_bool_out(builder: &mut FunctionBuilder, addr: cl_ir::Value) -> cl_ir::Value {
        let byte = builder.ins().load(cl_types::I8, MemFlagsData::new(), addr, 0);
        builder.ins().icmp_imm_s(cl_ir::condcodes::IntCC::NotEqual, byte, 0)
    }

    /// Call one of the runtime's checked writes, `set`, with `args` between
    /// the runtime handle and the value, and take `is_valid` from what it
    /// writes to its last argument.
    pub(super) fn compile_checked_set(
        &mut self,
        builder: &mut FunctionBuilder,
        is_valid: ValueId,
        set: cranelift_module::FuncId,
        args: [cl_ir::Value; 3],
        value: &Operand,
    ) -> Result<(), CraneliftError> {
        let rt_handle = self.rt_handle_param.ok_or_else(|| {
            CraneliftError::Codegen("a collection write requires the runtime handle".into())
        })?;
        let value_ptr = self.get_operand_ptr(builder, value)?;
        let value_tydesc = self.operand_tydesc(builder, value)?;
        let in_bounds_addr = Self::bool_out_slot(builder);
        let set_ref = self.module.declare_func_in_func(set, builder.func);
        builder.ins().call(set_ref, &[rt_handle, args[0], args[1], args[2], value_ptr, value_tydesc, in_bounds_addr]);
        let landed = Self::load_bool_out(builder, in_bounds_addr);
        self.values.insert(is_valid, landed);
        Ok(())
    }

    /// Compile a ListElementRef instruction.
    ///
    /// Computes a pointer to the element at the given index. Bounds must
    /// already be checked. Stores the pointer directly as the dest value.
    pub(super) fn compile_list_element_ref(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        list: &Operand,
        index: &Operand,
    ) -> Result<(), CraneliftError> {
        let list_ty = self.get_operand_type(list)?;
        let elem_ty = match &list_ty {
            IrType::List(e) => e.as_ref().C(),
            _ => return Err(CraneliftError::Codegen(format!(
                "ListElementRef on non-list type: {:?}", list_ty
            ))),
        };
        let list_ptr = self.get_operand_ptr(builder, list)?;
        let idx = self.get_operand_value(builder, index)?;

        let elem_addr = self.compute_element_addr(builder, list_ptr, idx, &elem_ty)?;
        self.values.insert(dest, elem_addr);
        Ok(())
    }
}
