//! Binary and unary operation instruction compilation.

use rmx::prelude::*;
use cranelift_codegen::ir::{self as cl_ir, types as cl_types, InstBuilder, MemFlagsData};
use cranelift_frontend::FunctionBuilder;
use cranelift_module::Module;

use datalove_datafun_ir::{BinOp, IrType, Operand, UnaryOp, ValueId};

use crate::CraneliftError;

use super::FunctionCompiler;

impl<'a, M: Module> FunctionCompiler<'a, M> {
    /// Compile a binary operation.
    pub(super) fn compile_binop(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        op: BinOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<(), CraneliftError> {
        // Get the type of the result to determine how to compile.
        let dest_ty = &self.func.value_types[dest.0 as usize];

        // Check operand types for Int operations.
        let lhs_ty = self.get_operand_type(lhs)?;
        let rhs_ty = self.get_operand_type(rhs)?;

        // Int (bigint) comparisons require runtime calls.
        // Comparison result is Bool, but operands are Int.
        let is_comparison = matches!(
            op,
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne
        );
        if is_comparison && matches!(lhs_ty, IrType::Int) && matches!(rhs_ty, IrType::Int) {
            return self.compile_int_cmp(builder, dest, op, lhs, rhs);
        }

        // Int (bigint) arithmetic operations require runtime calls.
        // Binary ops require matching operand types, so if dest is Int, operands must be Int.
        if matches!(dest_ty, IrType::Int) {
            debug_assert!(
                matches!(lhs_ty, IrType::Int) && matches!(rhs_ty, IrType::Int),
                "Int BinOp operands must both be Int: {:?} {:?} {:?}",
                lhs_ty, op, rhs_ty
            );
            return self.compile_int_binop(builder, dest, op, lhs, rhs);
        }

        // An operand whose type only a descriptor says: a type parameter bounded
        // to `float`, which the call site fixed at one width or the other. This
        // body was compiled once and cannot hold the instruction for both, so
        // the runtime reads the descriptor and picks.
        if lhs_ty.is_dynamic() || rhs_ty.is_dynamic() {
            return self.compile_binop_dynamic(builder, dest, op, lhs, rhs);
        }

        // A type with one value is equal to itself, with nothing to read.
        let operand_ty = match &lhs_ty {
            IrType::Ref(inner) => inner.as_ref(),
            other => other,
        };
        if matches!(operand_ty, IrType::Unit | IrType::Atom(_)) {
            let result = match op {
                BinOp::Eq => builder.ins().iconst(cl_types::I8, 1),
                BinOp::Ne => builder.ins().iconst(cl_types::I8, 0),
                _ => panic!("{:?} on {:?}, which the typechecker refuses", op, operand_ty),
            };
            self.values.insert(dest, result);
            return Ok(());
        }

        // Everything else that is not a scalar the runtime compares by walking
        // its descriptor.
        if matches!(
            operand_ty,
            IrType::String
                | IrType::Tuple(_)
                | IrType::Struct(_)
                | IrType::Option(_)
                | IrType::Term(..)
                | IrType::Enum(_)
        ) {
            // A temporal value, the one term with an order operator, is
            // ordered as the runtime orders it, by its descriptor.
            if matches!(operand_ty, IrType::Term(..)) && !matches!(op, BinOp::Eq | BinOp::Ne) {
                let lhs_desc = self.operand_tydesc(builder, lhs)?;
                let rhs_desc = self.operand_tydesc(builder, rhs)?;
                return self.compile_runtime_cmp(builder, dest, op, lhs, rhs, lhs_desc, rhs_desc);
            }
            return self.compile_structural_eq(builder, dest, op, lhs, rhs);
        }

        // What is left has to be a scalar the instructions below can read.
        // Anything else would compare whatever word stands for it, which for
        // an aggregate is its address: a wrong answer rather than a failure.
        if !matches!(
            operand_ty,
            IrType::Bool
                | IrType::U8 | IrType::U16 | IrType::U32 | IrType::U64
                | IrType::I8 | IrType::I16 | IrType::I32 | IrType::I64
                | IrType::Index | IrType::Offset
                | IrType::F32 | IrType::F64
        ) {
            panic!("{:?} on {:?}, which has no scalar form to compare", op, operand_ty);
        }

        let lhs_val = self.get_operand_value(builder, lhs)?;
        let rhs_val = self.get_operand_value(builder, rhs)?;

        // For comparison ops, check operand type since dest is bool.
        // For arithmetic ops, check dest type.
        let type_to_check = if is_comparison { &lhs_ty } else { dest_ty };

        let is_signed = matches!(
            type_to_check,
            IrType::I8 | IrType::I16 | IrType::I32 | IrType::I64 | IrType::Offset
        );
        let is_float = matches!(type_to_check, IrType::F32 | IrType::F64);

        let cl_val = if op.is_wrap_or_sat() {
            Self::wrap_sat_value(builder, op, type_to_check, lhs_val, rhs_val)
        } else if is_float {
            match op {
                BinOp::Add => builder.ins().fadd(lhs_val, rhs_val),
                BinOp::Sub => builder.ins().fsub(lhs_val, rhs_val),
                BinOp::Mul => builder.ins().fmul(lhs_val, rhs_val),
                BinOp::Div => builder.ins().fdiv(lhs_val, rhs_val),
                BinOp::Eq => {
                    builder.ins().fcmp(cl_ir::condcodes::FloatCC::Equal, lhs_val, rhs_val)
                }
                BinOp::Ne => {
                    builder.ins().fcmp(cl_ir::condcodes::FloatCC::NotEqual, lhs_val, rhs_val)
                }
                BinOp::Lt => {
                    builder.ins().fcmp(cl_ir::condcodes::FloatCC::LessThan, lhs_val, rhs_val)
                }
                BinOp::Le => {
                    builder.ins().fcmp(cl_ir::condcodes::FloatCC::LessThanOrEqual, lhs_val, rhs_val)
                }
                BinOp::Gt => {
                    builder.ins().fcmp(cl_ir::condcodes::FloatCC::GreaterThan, lhs_val, rhs_val)
                }
                BinOp::Ge => {
                    builder.ins().fcmp(cl_ir::condcodes::FloatCC::GreaterThanOrEqual, lhs_val, rhs_val)
                }
                _ => {
                    panic!("{:?} on a float, which the typechecker refuses", op);
                }
            }
        } else {
            match op {
                // Arithmetic ops on fixed-width integers are rejected by the type checker.
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                    unreachable!(
                        "fixed-width arithmetic rejected by type checker"
                    )
                }
                BinOp::AddWrap | BinOp::SubWrap | BinOp::MulWrap
                | BinOp::AddSat | BinOp::SubSat | BinOp::MulSat => unreachable!("handled above"),
                BinOp::Eq => {
                    builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, lhs_val, rhs_val)
                }
                BinOp::Ne => {
                    builder.ins().icmp(cl_ir::condcodes::IntCC::NotEqual, lhs_val, rhs_val)
                }
                BinOp::Lt => {
                    let cc = if is_signed {
                        cl_ir::condcodes::IntCC::SignedLessThan
                    } else {
                        cl_ir::condcodes::IntCC::UnsignedLessThan
                    };
                    builder.ins().icmp(cc, lhs_val, rhs_val)
                }
                BinOp::Le => {
                    let cc = if is_signed {
                        cl_ir::condcodes::IntCC::SignedLessThanOrEqual
                    } else {
                        cl_ir::condcodes::IntCC::UnsignedLessThanOrEqual
                    };
                    builder.ins().icmp(cc, lhs_val, rhs_val)
                }
                BinOp::Gt => {
                    let cc = if is_signed {
                        cl_ir::condcodes::IntCC::SignedGreaterThan
                    } else {
                        cl_ir::condcodes::IntCC::UnsignedGreaterThan
                    };
                    builder.ins().icmp(cc, lhs_val, rhs_val)
                }
                BinOp::Ge => {
                    let cc = if is_signed {
                        cl_ir::condcodes::IntCC::SignedGreaterThanOrEqual
                    } else {
                        cl_ir::condcodes::IntCC::UnsignedGreaterThanOrEqual
                    };
                    builder.ins().icmp(cc, lhs_val, rhs_val)
                }
                BinOp::And | BinOp::LogicAnd => {
                    // Logical AND - both operands are booleans.
                    builder.ins().band(lhs_val, rhs_val)
                }
                BinOp::Or | BinOp::LogicOr => {
                    // Logical OR.
                    builder.ins().bor(lhs_val, rhs_val)
                }
                BinOp::LogicXor => {
                    // Logical XOR - boolean exclusive or.
                    builder.ins().bxor(lhs_val, rhs_val)
                }
                BinOp::BitAnd => builder.ins().band(lhs_val, rhs_val),
                BinOp::BitOr => builder.ins().bor(lhs_val, rhs_val),
                BinOp::BitXor => builder.ins().bxor(lhs_val, rhs_val),
                BinOp::Shl => builder.ins().ishl(lhs_val, rhs_val),
                BinOp::Shr => {
                    if is_signed {
                        builder.ins().sshr(lhs_val, rhs_val)
                    } else {
                        builder.ins().ushr(lhs_val, rhs_val)
                    }
                }
            }
        };

        self.values.insert(dest, cl_val);
        Ok(())
    }

    /// Compile a unary operation.
    pub(super) fn compile_unaryop(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        op: UnaryOp,
        operand: &Operand,
    ) -> Result<(), CraneliftError> {
        let dest_ty = &self.func.value_types[dest.0 as usize];

        // A type parameter bounded to `float`, whose width only the
        // descriptor says.
        if dest_ty.is_dynamic() {
            return self.compile_neg_dynamic(builder, dest, op, operand);
        }

        // Int (bigint) negation requires runtime call.
        if matches!(dest_ty, IrType::Int) && matches!(op, UnaryOp::Neg) {
            return self.compile_int_neg(builder, dest, operand);
        }

        let val = self.get_operand_value(builder, operand)?;
        let is_float = matches!(dest_ty, IrType::F32 | IrType::F64);

        let cl_val = match op {
            UnaryOp::Neg => {
                if is_float {
                    builder.ins().fneg(val)
                } else {
                    builder.ins().ineg(val)
                }
            }
            UnaryOp::NegWrap => builder.ins().ineg(val),
            UnaryOp::NegSat => {
                let (is_signed, bits, cl_ty) = Self::int_shape(dest_ty);
                if is_signed {
                    let (min, max) = Self::signed_bounds(builder, bits, cl_ty);
                    let is_min = builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, val, min);
                    let negated = builder.ins().ineg(val);
                    builder.ins().select(is_min, max, negated)
                } else {
                    builder.ins().iconst(cl_ty, 0)
                }
            }
            UnaryOp::Not | UnaryOp::LogicNot => {
                // Logical NOT on boolean (i8).
                let one = builder.ins().iconst(cl_types::I8, 1);
                builder.ins().bxor(val, one)
            }
            UnaryOp::BitNot => {
                builder.ins().bnot(val)
            }
        };

        self.values.insert(dest, cl_val);
        Ok(())
    }

    /// Compile a binary operation on Int (bigint) via runtime call.
    fn compile_int_binop(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        op: BinOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<(), CraneliftError> {
        // Get runtime imports and handle.
        let runtime = self.runtime;
        let rt_handle = self.rt_handle_param.ok_or_else(|| {
            CraneliftError::Codegen("Int BinOp requires runtime handle".into())
        })?;

        // Select the runtime function based on the operation.
        let func_id = match op {
            BinOp::Add => runtime.int_add,
            BinOp::Sub => runtime.int_sub,
            BinOp::Mul => runtime.int_mul,
            _ => {
                panic!("{:?} on an `int`, which the typechecker refuses: division goes through \
                    `BinOpChecked` and the rest are not operators on one", op);
            }
        };

        // Get pointers to operands.
        let lhs_ptr = self.get_operand_ptr(builder, lhs)?;
        let rhs_ptr = self.get_operand_ptr(builder, rhs)?;

        // Get frame slot and destination address.
        let result_ptr = self.dest_addr(builder, dest)?;

        // Get Int TyDesc.
        let int_tydesc_ptr = self.tydesc_value(builder, &IrType::Int)?;

        // Call runtime function: (rt, a_in, a_tydesc, b_in, b_tydesc, result_out, result_tydesc) -> status
        let func_ref = self.module.declare_func_in_func(func_id, builder.func);
        let call = builder.ins().call(func_ref, &[
            rt_handle,
            lhs_ptr,
            int_tydesc_ptr,
            rhs_ptr,
            int_tydesc_ptr,
            result_ptr,
            int_tydesc_ptr,
        ]);
        // The result may be too large to hold.
        let status = builder.inst_results(call)[0];
        self.stop_unless_ok(builder, status)?;

        // Store pointer to result.
        self.values.insert(dest, result_ptr);
        Ok(())
    }

    /// Compile Int (bigint) negation via runtime call.
    fn compile_int_neg(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        operand: &Operand,
    ) -> Result<(), CraneliftError> {
        // Get runtime imports and handle.
        let runtime = self.runtime;
        let rt_handle = self.rt_handle_param.ok_or_else(|| {
            CraneliftError::Codegen("Int Neg requires runtime handle".into())
        })?;

        // Get pointer to operand.
        let operand_ptr = self.get_operand_ptr(builder, operand)?;

        // Get frame slot and destination address.
        let result_ptr = self.dest_addr(builder, dest)?;

        // Get Int TyDesc.
        let int_tydesc_ptr = self.tydesc_value(builder, &IrType::Int)?;

        // Call runtime function: (rt, a_in, a_tydesc, result_out, result_tydesc) -> status
        let func_ref = self.module.declare_func_in_func(runtime.int_neg, builder.func);
        let call = builder.ins().call(func_ref, &[
            rt_handle,
            operand_ptr,
            int_tydesc_ptr,
            result_ptr,
            int_tydesc_ptr,
        ]);
        let status = builder.inst_results(call)[0];
        self.stop_unless_ok(builder, status)?;

        // Store pointer to result.
        self.values.insert(dest, result_ptr);
        Ok(())
    }

    /// Compile Int (bigint) comparison via runtime call.
    fn compile_int_cmp(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        op: BinOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<(), CraneliftError> {
        let int_tydesc_ptr = self.tydesc_value(builder, &IrType::Int)?;
        self.compile_runtime_cmp(builder, dest, op, lhs, rhs, int_tydesc_ptr, int_tydesc_ptr)
    }

    /// Compile a comparison the runtime makes by the operands' descriptors.
    ///
    /// Calls `dtlv_rti_cmp_local` which returns `RtOrdering`:
    /// - 1 = Less
    /// - 2 = Equal
    /// - 3 = Greater
    #[allow(clippy::too_many_arguments)]
    fn compile_runtime_cmp(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        op: BinOp,
        lhs: &Operand,
        rhs: &Operand,
        lhs_desc: cl_ir::Value,
        rhs_desc: cl_ir::Value,
    ) -> Result<(), CraneliftError> {
        // Get runtime imports and handle.
        let runtime = self.runtime;
        let rt_handle = self.rt_handle_param.ok_or_else(|| {
            CraneliftError::Codegen("comparison requires runtime handle".into())
        })?;

        // Get pointers to operands.
        let lhs_ptr = self.get_operand_ptr(builder, lhs)?;
        let rhs_ptr = self.get_operand_ptr(builder, rhs)?;

        // Call runtime function: (rt, a_ref, a_tydesc, b_ref, b_tydesc) -> RtOrdering
        let func_ref = self.module.declare_func_in_func(runtime.cmp, builder.func);
        let call = builder.ins().call(func_ref, &[
            rt_handle,
            lhs_ptr,
            lhs_desc,
            rhs_ptr,
            rhs_desc,
        ]);
        let ordering = builder.inst_results(call)[0];

        // RtOrdering values: Less=1, Equal=2, Greater=3
        let less = builder.ins().iconst(cl_types::I8, 1);
        let equal = builder.ins().iconst(cl_types::I8, 2);
        let greater = builder.ins().iconst(cl_types::I8, 3);

        // Convert ordering to boolean based on comparison operator.
        let result = match op {
            BinOp::Lt => {
                // ordering == Less
                builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, ordering, less)
            }
            BinOp::Le => {
                // ordering == Less || ordering == Equal
                let is_less = builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, ordering, less);
                let is_equal = builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, ordering, equal);
                builder.ins().bor(is_less, is_equal)
            }
            BinOp::Gt => {
                // ordering == Greater
                builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, ordering, greater)
            }
            BinOp::Ge => {
                // ordering == Greater || ordering == Equal
                let is_greater = builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, ordering, greater);
                let is_equal = builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, ordering, equal);
                builder.ins().bor(is_greater, is_equal)
            }
            BinOp::Eq => {
                // ordering == Equal
                builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, ordering, equal)
            }
            BinOp::Ne => {
                // ordering != Equal
                builder.ins().icmp(cl_ir::condcodes::IntCC::NotEqual, ordering, equal)
            }
            _ => {
                panic!("{:?} as a comparison, which it is not", op);
            }
        };

        self.values.insert(dest, result);
        Ok(())
    }

    /// Compile `==` or `!=` on a value the runtime compares by its descriptor.
    fn compile_structural_eq(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        op: BinOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<(), CraneliftError> {
        let runtime = self.runtime;
        let rt_handle = self.rt_handle_param.ok_or_else(|| {
            CraneliftError::Codegen("equality requires runtime handle".into())
        })?;

        let lhs_ptr = self.get_operand_ptr(builder, lhs)?;
        let rhs_ptr = self.get_operand_ptr(builder, rhs)?;
        let lhs_desc = self.operand_tydesc(builder, lhs)?;
        let rhs_desc = self.operand_tydesc(builder, rhs)?;

        let func_ref = self.module.declare_func_in_func(runtime.eq, builder.func);
        let call = builder.ins().call(func_ref, &[rt_handle, lhs_ptr, lhs_desc, rhs_ptr, rhs_desc]);
        let eq = builder.inst_results(call)[0];

        // RtEq values: Equals=1, NotEquals=2, Error=3. An error is two types
        // the typechecker let through as one, so it traps.
        let error = builder.ins().iconst(cl_types::I8, 3);
        let is_error = builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, eq, error);
        builder.ins().trapnz(is_error, cl_ir::TrapCode::unwrap_user(1));

        let equals = builder.ins().iconst(cl_types::I8, 1);
        let result = match op {
            BinOp::Eq => builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, eq, equals),
            BinOp::Ne => builder.ins().icmp(cl_ir::condcodes::IntCC::NotEqual, eq, equals),
            _ => panic!("{:?} as structural equality, which it is not", op),
        };

        self.values.insert(dest, result);
        Ok(())
    }

    /// Compile a checked binary operation (produces result + overflow flag).
    /// Compile a binop whose operands are carried as `data`.
    ///
    /// Reached only through a bound: without one nothing may be done to a type
    /// parameter, so nothing else gets here.
    fn compile_binop_dynamic(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        op: BinOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<(), CraneliftError> {
        let code = datalove_datafun_ir::dyn_op_code(op).ok_or_else(|| {
            CraneliftError::Codegen(format!("no dynamic form of {:?}", op))
        })?;
        let runtime = self.runtime;
        let rt_handle = self.rt_handle_param.ok_or_else(|| {
            CraneliftError::Codegen("a dynamic binop requires runtime handle".into())
        })?;

        let op_val = builder.ins().iconst(cl_types::I8, code as u8 as i64);
        let lhs_ptr = self.get_operand_ptr(builder, lhs)?;
        let lhs_td = self.operand_tydesc(builder, lhs)?;
        let rhs_ptr = self.get_operand_ptr(builder, rhs)?;
        let rhs_td = self.operand_tydesc(builder, rhs)?;

        let dest_ty = self.func.value_types[dest.0 as usize].C();
        let dest_ptr = self.dest_addr(builder, dest)?;
        let dest_td = self.static_tydesc(builder, &dest_ty)?;

        let callee = self.module.declare_func_in_func(runtime.dyn_binop, builder.func);
        builder.ins().call(callee, &[
            rt_handle, op_val, lhs_ptr, lhs_td, rhs_ptr, rhs_td, dest_ptr, dest_td,
        ]);

        // A scalar destination is read back out of the frame, the way a call
        // with an sret return is.
        if let crate::types::CraneliftRepr::Scalar(scalar_ty) =
            crate::types::ir_type_to_cranelift(&dest_ty)
        {
            let loaded = builder.ins().load(scalar_ty, cl_ir::MemFlagsData::new(), dest_ptr, 0);
            self.values.insert(dest, loaded);
        } else {
            self.values.insert(dest, dest_ptr);
        }
        Ok(())
    }

    pub(super) fn compile_binop_checked(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        overflow_dest: ValueId,
        op: BinOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<(), CraneliftError> {
        let dest_ty = &self.func.value_types[dest.0 as usize];

        // Bigints divide through the runtime rather than an instruction.
        if matches!(dest_ty, IrType::Int) {
            return self.compile_int_binop_checked(builder, dest, overflow_dest, op, lhs, rhs);
        }

        // A type parameter bounded to `fixedint`, whose width and signedness
        // only the descriptor says. This body was compiled once and cannot hold
        // the instruction for all ten, so the runtime reads and picks.
        if dest_ty.is_dynamic() {
            return self.compile_binop_checked_dynamic(
                builder, dest, overflow_dest, op, lhs, rhs);
        }

        let lhs_val = self.get_operand_value(builder, lhs)?;
        let rhs_val = self.get_operand_value(builder, rhs)?;
        let (result, overflow) = Self::checked_values(builder, op, dest_ty, lhs_val, rhs_val);
        self.values.insert(dest, result);
        self.values.insert(overflow_dest, overflow);
        Ok(())
    }

    /// The result of checked `op` on fixed-width integers of type `ty`, and
    /// whether it overflowed, in which case the result is not the answer.
    fn checked_values(
        builder: &mut FunctionBuilder,
        op: BinOp,
        ty: &IrType,
        lhs_val: cl_ir::Value,
        rhs_val: cl_ir::Value,
    ) -> (cl_ir::Value, cl_ir::Value) {
        let (is_signed, bits, cl_ty) = Self::int_shape(ty);

        match op {
            BinOp::Add => {
                let result = builder.ins().iadd(lhs_val, rhs_val);
                let overflow = if is_signed {
                    // Signed overflow: (lhs ^ result) & (rhs ^ result) has sign bit set.
                    let xor1 = builder.ins().bxor(lhs_val, result);
                    let xor2 = builder.ins().bxor(rhs_val, result);
                    let and = builder.ins().band(xor1, xor2);
                    // Extract sign bit.
                    let shift = builder.ins().iconst(cl_ty, (bits - 1) as i64);
                    let shifted = builder.ins().ushr(and, shift);
                    // Reduce to i8 bool.
                    if cl_ty != cl_types::I8 {
                        builder.ins().ireduce(cl_types::I8, shifted)
                    } else {
                        shifted
                    }
                } else {
                    // Unsigned overflow: result < lhs.
                    builder.ins().icmp(cl_ir::condcodes::IntCC::UnsignedLessThan, result, lhs_val)
                };
                (result, overflow)
            }
            BinOp::Sub => {
                let result = builder.ins().isub(lhs_val, rhs_val);
                let overflow = if is_signed {
                    // Signed overflow: (lhs ^ rhs) & (lhs ^ result) has sign bit set.
                    let xor1 = builder.ins().bxor(lhs_val, rhs_val);
                    let xor2 = builder.ins().bxor(lhs_val, result);
                    let and = builder.ins().band(xor1, xor2);
                    let shift = builder.ins().iconst(cl_ty, (bits - 1) as i64);
                    let shifted = builder.ins().ushr(and, shift);
                    if cl_ty != cl_types::I8 {
                        builder.ins().ireduce(cl_types::I8, shifted)
                    } else {
                        shifted
                    }
                } else {
                    // Unsigned underflow: lhs < rhs.
                    builder.ins().icmp(cl_ir::condcodes::IntCC::UnsignedLessThan, lhs_val, rhs_val)
                };
                (result, overflow)
            }
            BinOp::Mul => {
                let result = builder.ins().imul(lhs_val, rhs_val);
                // Overflow check: if lhs != 0, check result / lhs == rhs.
                let zero = builder.ins().iconst(cl_ty, 0);
                let one = builder.ins().iconst(cl_ty, 1);
                let lhs_is_zero = builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, lhs_val, zero);

                // Use safe divisor to avoid trap when lhs == 0.
                let safe_lhs = builder.ins().select(lhs_is_zero, one, lhs_val);
                let quotient = if is_signed {
                    builder.ins().sdiv(result, safe_lhs)
                } else {
                    builder.ins().udiv(result, safe_lhs)
                };

                // Check if quotient != rhs (overflow occurred).
                let not_equal = builder.ins().icmp(cl_ir::condcodes::IntCC::NotEqual, quotient, rhs_val);

                // overflow = lhs_is_zero ? false : not_equal
                let false_val = builder.ins().iconst(cl_types::I8, 0);
                let overflow = builder.ins().select(lhs_is_zero, false_val, not_equal);

                (result, overflow)
            }
            BinOp::Div => {
                // Division overflow cases:
                // - Divide by zero
                // - Signed: MIN / -1 overflows
                let zero = builder.ins().iconst(cl_ty, 0);
                let div_by_zero = builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, rhs_val, zero);

                let overflow = if is_signed {
                    // Check for MIN / -1.
                    let min_val = match bits {
                        8 => i8::MIN as i64,
                        16 => i16::MIN as i64,
                        32 => i32::MIN as i64,
                        64 => i64::MIN,
                        _ => unreachable!(),
                    };
                    let minus_one = builder.ins().iconst(cl_ty, -1i64);
                    let min_const = builder.ins().iconst(cl_ty, min_val);
                    let is_min = builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, lhs_val, min_const);
                    let is_minus_one = builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, rhs_val, minus_one);
                    let signed_overflow = builder.ins().band(is_min, is_minus_one);
                    builder.ins().bor(div_by_zero, signed_overflow)
                } else {
                    div_by_zero
                };

                // Perform the division, selecting safe divisor to avoid trap.
                let one = builder.ins().iconst(cl_ty, 1);
                let safe_rhs = builder.ins().select(overflow, one, rhs_val);
                let result = if is_signed {
                    builder.ins().sdiv(lhs_val, safe_rhs)
                } else {
                    builder.ins().udiv(lhs_val, safe_rhs)
                };

                // Select zero result on overflow.
                let result = builder.ins().select(overflow, zero, result);

                (result, overflow)
            }
            _ => {
                panic!("{:?} as a checked operation; only Add, Sub, Mul and Div can overflow", op);
            }
        }
    }

    /// Whether a fixed-width integer type is signed, its width in bits, and the
    /// Cranelift type that holds it.
    fn int_shape(ty: &IrType) -> (bool, u8, cl_ir::Type) {
        match ty {
            IrType::I8 => (true, 8, cl_types::I8),
            IrType::I16 => (true, 16, cl_types::I16),
            IrType::I32 => (true, 32, cl_types::I32),
            IrType::I64 => (true, 64, cl_types::I64),
            IrType::U8 => (false, 8, cl_types::I8),
            IrType::U16 => (false, 16, cl_types::I16),
            IrType::U32 => (false, 32, cl_types::I32),
            IrType::U64 => (false, 64, cl_types::I64),
            IrType::Index => (false, crate::index_types::INDEX_BITS, crate::index_types::INDEX_TYPE),
            IrType::Offset => (true, crate::index_types::INDEX_BITS, crate::index_types::INDEX_TYPE),
            _ => panic!("{:?} is not a fixed-width integer", ty),
        }
    }

    /// The most negative and most positive values of a signed width.
    fn signed_bounds(builder: &mut FunctionBuilder, bits: u8, cl_ty: cl_ir::Type) -> (cl_ir::Value, cl_ir::Value) {
        let min = i64::MIN >> (64 - bits);
        let min = builder.ins().iconst(cl_ty, min);
        let max = builder.ins().bnot(min);
        (min, max)
    }

    /// A wrapping or saturating operator applied to two fixed-width integers.
    ///
    /// Wrapping is the plain instruction. Saturating computes the wrapped
    /// result and whether it overflowed, as the checked operators do, and on
    /// overflow takes the end of the range the true result passed: for an
    /// unsigned type the top for `+` and `*` and zero for `-`, and for a
    /// signed one the end the sign of `rhs` points to for `+` and away from
    /// for `-`, and for `*` the end the operands' signs give together.
    fn wrap_sat_value(
        builder: &mut FunctionBuilder,
        op: BinOp,
        ty: &IrType,
        lhs_val: cl_ir::Value,
        rhs_val: cl_ir::Value,
    ) -> cl_ir::Value {
        use cl_ir::condcodes::IntCC;
        let base = match op {
            BinOp::AddWrap => return builder.ins().iadd(lhs_val, rhs_val),
            BinOp::SubWrap => return builder.ins().isub(lhs_val, rhs_val),
            BinOp::MulWrap => return builder.ins().imul(lhs_val, rhs_val),
            BinOp::AddSat => BinOp::Add,
            BinOp::SubSat => BinOp::Sub,
            BinOp::MulSat => BinOp::Mul,
            _ => panic!("{:?} is neither wrapping nor saturating", op),
        };
        let (result, overflow) = Self::checked_values(builder, base, ty, lhs_val, rhs_val);
        let (is_signed, bits, cl_ty) = Self::int_shape(ty);
        let bound = if is_signed {
            let (min, max) = Self::signed_bounds(builder, bits, cl_ty);
            let toward_min = match base {
                BinOp::Add => builder.ins().icmp_imm_s(IntCC::SignedLessThan, rhs_val, 0),
                BinOp::Sub => builder.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, rhs_val, 0),
                _ => {
                    let signs = builder.ins().bxor(lhs_val, rhs_val);
                    builder.ins().icmp_imm_s(IntCC::SignedLessThan, signs, 0)
                }
            };
            builder.ins().select(toward_min, min, max)
        } else {
            match base {
                BinOp::Sub => builder.ins().iconst(cl_ty, 0),
                _ => builder.ins().iconst(cl_ty, -1),
            }
        };
        builder.ins().select(overflow, bound, result)
    }

    /// Compile `OpAssign`: update a place with an operator that can't fail.
    ///
    /// A float, or a fixed-width integer under a wrapping or saturating
    /// operator, is read, computed and stored back. An `int` is updated by the
    /// runtime, in its own buffer when it has room.
    pub(super) fn compile_op_assign(
        &mut self,
        builder: &mut FunctionBuilder,
        place: &Operand,
        op: BinOp,
        rhs: &Operand,
    ) -> Result<(), CraneliftError> {
        let ty = self.get_operand_type(place)?;
        if matches!(ty, IrType::Int) {
            let runtime = self.runtime;
            let func_id = match op {
                BinOp::Add => runtime.int_add_assign,
                BinOp::Sub => runtime.int_sub_assign,
                BinOp::Mul => runtime.int_mul_assign,
                _ => panic!("{:?} on an `int` place, which the typechecker refuses", op),
            };
            self.call_int_assign(builder, func_id, place, rhs, &[])?;
            return Ok(());
        }

        let old = self.get_operand_value(builder, place)?;
        let rhs_val = self.get_operand_value(builder, rhs)?;
        let new = match (op, &ty) {
            (op, _) if op.is_wrap_or_sat() => Self::wrap_sat_value(builder, op, &ty, old, rhs_val),
            (BinOp::Add, IrType::F32 | IrType::F64) => builder.ins().fadd(old, rhs_val),
            (BinOp::Sub, IrType::F32 | IrType::F64) => builder.ins().fsub(old, rhs_val),
            (BinOp::Mul, IrType::F32 | IrType::F64) => builder.ins().fmul(old, rhs_val),
            (BinOp::Div, IrType::F32 | IrType::F64) => builder.ins().fdiv(old, rhs_val),
            _ => panic!("{:?} on a {:?} place, which lowering doesn't emit as an update", op, ty),
        };
        self.write_scalar_place(builder, place, new)
    }

    /// Write `value` to scalar place `place`: a slot held in registers by
    /// defining its variable, anything else through its address.
    fn write_scalar_place(&mut self, builder: &mut FunctionBuilder, place: &Operand, value: cl_ir::Value) -> Result<(), CraneliftError> {
        if let Operand::Slot(s) = place
            && self.slot_vars.contains_key(s)
        {
            self.set_slot_regs(builder, *s, &[value]);
            return Ok(());
        }
        let place_ptr = self.get_operand_ptr(builder, place)?;
        builder.ins().store(MemFlagsData::new(), value, place_ptr, 0);
        Ok(())
    }

    /// Compile `OpAssignChecked`: update a place with a checked operator, if
    /// it succeeds.
    ///
    /// A fixed-width integer stores back the old value when the operator
    /// overflowed, so the place is as it was without a branch. An `int`
    /// divides through the runtime, which leaves it be on a zero divisor.
    pub(super) fn compile_op_assign_checked(
        &mut self,
        builder: &mut FunctionBuilder,
        overflow_dest: ValueId,
        place: &Operand,
        op: BinOp,
        rhs: &Operand,
    ) -> Result<(), CraneliftError> {
        let ty = self.get_operand_type(place)?;
        if matches!(ty, IrType::Int) {
            assert_eq!(op, BinOp::Div, "checked {:?} on an `int` place, which the typechecker refuses", op);
            let runtime = self.runtime;
            let overflow_addr = Self::bool_out_slot(builder);
            self.call_int_assign(builder, runtime.int_div_assign, place, rhs, &[overflow_addr])?;
            let overflow = Self::load_bool_out(builder, overflow_addr);
            self.values.insert(overflow_dest, overflow);
            return Ok(());
        }

        let old = self.get_operand_value(builder, place)?;
        let rhs_val = self.get_operand_value(builder, rhs)?;
        let (result, overflow) = Self::checked_values(builder, op, &ty, old, rhs_val);
        let kept = builder.ins().select(overflow, old, result);
        self.write_scalar_place(builder, place, kept)?;
        self.values.insert(overflow_dest, overflow);
        Ok(())
    }

    /// Call one of the runtime's `int` updates on a place, with `extra`
    /// arguments after the operands, stopping the program if one that can fail
    /// does: a sum or product too large to hold.
    fn call_int_assign(
        &mut self,
        builder: &mut FunctionBuilder,
        func_id: cranelift_module::FuncId,
        place: &Operand,
        rhs: &Operand,
        extra: &[cl_ir::Value],
    ) -> Result<(), CraneliftError> {
        let rt_handle = self.rt_handle_param.ok_or_else(|| {
            CraneliftError::Codegen("Int OpAssign requires runtime handle".into())
        })?;
        let place_ptr = self.get_operand_ptr(builder, place)?;
        let rhs_ptr = self.get_operand_ptr(builder, rhs)?;

        let int_tydesc_ptr = self.tydesc_value(builder, &IrType::Int)?;
        // An `int`, or a fixed-width integer the runtime reads as one.
        let rhs_ty = self.get_operand_type(rhs)?;
        let rhs_tydesc_ptr = self.tydesc_value(builder, &rhs_ty)?;

        let func_ref = self.module.declare_func_in_func(func_id, builder.func);
        let mut args = vec![rt_handle, place_ptr, int_tydesc_ptr, rhs_ptr, rhs_tydesc_ptr];
        args.extend_from_slice(extra);
        let call = builder.ins().call(func_ref, &args);
        if let Some(&status) = builder.inst_results(call).first() {
            self.stop_unless_ok(builder, status)?;
        }
        Ok(())
    }

    /// Compile checked bigint division through the runtime.
    ///
    /// Division is the only checked bigint operation, since nothing else can
    /// overflow an unbounded integer. A zero divisor is the only failure, and
    /// the runtime writes a zero result for it, so the result is droppable
    /// whichever way the call goes.
    fn compile_int_binop_checked(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        overflow_dest: ValueId,
        op: BinOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<(), CraneliftError> {
        if op != BinOp::Div {
            panic!("{:?} as a checked `int` operation; only division can fail, the rest \
                growing to fit instead", op);
        }

        let runtime = self.runtime;
        let rt_handle = self.rt_handle_param.ok_or_else(|| {
            CraneliftError::Codegen("Int BinOpChecked requires runtime handle".into())
        })?;

        let lhs_ptr = self.get_operand_ptr(builder, lhs)?;
        let rhs_ptr = self.get_operand_ptr(builder, rhs)?;

        let result_ptr = self.dest_addr(builder, dest)?;

        let int_tydesc_ptr = self.tydesc_value(builder, &IrType::Int)?;

        let overflow_addr = Self::bool_out_slot(builder);
        let func_ref = self.module.declare_func_in_func(runtime.int_div, builder.func);
        let call = builder.ins().call(func_ref, &[
            rt_handle,
            lhs_ptr,
            int_tydesc_ptr,
            rhs_ptr,
            int_tydesc_ptr,
            result_ptr,
            int_tydesc_ptr,
            overflow_addr,
        ]);
        let status = builder.inst_results(call)[0];
        self.stop_unless_ok(builder, status)?;
        let overflow = Self::load_bool_out(builder, overflow_addr);

        self.values.insert(dest, result_ptr);
        self.values.insert(overflow_dest, overflow);
        Ok(())
    }

    /// A checked binop whose operands are carried as `data`.
    ///
    /// Reached only through a bound: without one nothing may be done to a type
    /// parameter, so nothing else gets here.
    fn compile_binop_checked_dynamic(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        overflow_dest: ValueId,
        op: BinOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<(), CraneliftError> {
        let code = datalove_datafun_ir::dyn_op_code(op).ok_or_else(|| {
            CraneliftError::Codegen(format!("no dynamic form of {:?}", op))
        })?;
        let (rt_handle, runtime) = self.dynamic_call_context("a checked dynamic binop")?;

        let op_val = builder.ins().iconst(cl_types::I8, code as u8 as i64);
        let lhs_ptr = self.get_operand_ptr(builder, lhs)?;
        let lhs_td = self.operand_tydesc(builder, lhs)?;
        let rhs_ptr = self.get_operand_ptr(builder, rhs)?;
        let rhs_td = self.operand_tydesc(builder, rhs)?;

        let dest_ty = self.func.value_types[dest.0 as usize].C();
        let dest_ptr = self.dest_addr(builder, dest)?;
        let dest_td = self.static_tydesc(builder, &dest_ty)?;
        let overflow_ptr = self.frame_addr(builder, overflow_dest, "a checked dynamic binop")?;

        let callee = self.module.declare_func_in_func(runtime.dyn_binop_checked, builder.func);
        builder.ins().call(callee, &[
            rt_handle, op_val, lhs_ptr, lhs_td, rhs_ptr, rhs_td,
            dest_ptr, dest_td, overflow_ptr,
        ]);

        self.read_back_dynamic(builder, dest, &dest_ty, dest_ptr);
        let overflow = builder.ins().load(
            cl_types::I8, cl_ir::MemFlagsData::new(), overflow_ptr, 0);
        self.values.insert(overflow_dest, overflow);
        Ok(())
    }

    /// Negation of a value of a bounded type parameter: bare for `float`,
    /// wrapping or saturating for `fixedint`.
    fn compile_neg_dynamic(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        op: UnaryOp,
        operand: &Operand,
    ) -> Result<(), CraneliftError> {
        let code = match op {
            UnaryOp::Neg => datalove_rtdt::DynUnOp::Neg,
            UnaryOp::NegWrap => datalove_rtdt::DynUnOp::NegWrap,
            UnaryOp::NegSat => datalove_rtdt::DynUnOp::NegSat,
            _ => panic!("{:?} on a bounded type parameter, which has only negation", op),
        };
        let (rt_handle, runtime) = self.dynamic_call_context("a dynamic negation")?;

        let op_val = builder.ins().iconst(cl_types::I8, code as u8 as i64);
        let value_ptr = self.get_operand_ptr(builder, operand)?;
        let value_td = self.operand_tydesc(builder, operand)?;

        let dest_ty = self.func.value_types[dest.0 as usize].C();
        let dest_ptr = self.dest_addr(builder, dest)?;
        let dest_td = self.static_tydesc(builder, &dest_ty)?;

        let callee = self.module.declare_func_in_func(runtime.dyn_unop, builder.func);
        builder.ins().call(callee, &[
            rt_handle, op_val, value_ptr, value_td, dest_ptr, dest_td,
        ]);

        self.read_back_dynamic(builder, dest, &dest_ty, dest_ptr);
        Ok(())
    }

    /// Checked negation of a value carried as `data`.
    fn compile_neg_checked_dynamic(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        overflow_dest: ValueId,
        operand: &Operand,
    ) -> Result<(), CraneliftError> {
        let (rt_handle, runtime) = self.dynamic_call_context("a checked dynamic negation")?;

        let value_ptr = self.get_operand_ptr(builder, operand)?;
        let value_td = self.operand_tydesc(builder, operand)?;

        let dest_ty = self.func.value_types[dest.0 as usize].C();
        let dest_ptr = self.dest_addr(builder, dest)?;
        let dest_td = self.static_tydesc(builder, &dest_ty)?;
        let overflow_ptr =
            self.frame_addr(builder, overflow_dest, "a checked dynamic negation")?;

        let callee = self.module.declare_func_in_func(runtime.dyn_neg_checked, builder.func);
        builder.ins().call(callee, &[
            rt_handle, value_ptr, value_td, dest_ptr, dest_td, overflow_ptr,
        ]);

        self.read_back_dynamic(builder, dest, &dest_ty, dest_ptr);
        let overflow = builder.ins().load(
            cl_types::I8, cl_ir::MemFlagsData::new(), overflow_ptr, 0);
        self.values.insert(overflow_dest, overflow);
        Ok(())
    }

    /// The runtime handle and imports a call into the runtime needs.
    fn dynamic_call_context(
        &self,
        what: &str,
    ) -> Result<(cl_ir::Value, crate::runtime::RuntimeImports), CraneliftError> {
        let runtime = self.runtime;
        let rt_handle = self.rt_handle_param.ok_or_else(|| {
            CraneliftError::Codegen(format!("{} requires runtime handle", what))
        })?;
        Ok((rt_handle, runtime))
    }

    /// The address of a value's slot in the frame.
    fn frame_addr(
        &self,
        builder: &mut FunctionBuilder,
        value: ValueId,
        what: &str,
    ) -> Result<cl_ir::Value, CraneliftError> {
        let frame_slot = self.frame_slot.ok_or_else(|| {
            CraneliftError::Codegen(format!("no frame slot for {}", what))
        })?;
        let offset = self.layout.value_offset(value.0);
        Ok(frame_slot.addr(builder, offset as i32))
    }

    /// Take a destination the runtime wrote back into an SSA value.
    ///
    /// A scalar is read back out of the frame, the way a call with an sret
    /// return is; anything larger stays where it was put and travels as its
    /// address.
    fn read_back_dynamic(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        dest_ty: &IrType,
        dest_ptr: cl_ir::Value,
    ) {
        if let crate::types::CraneliftRepr::Scalar(scalar_ty) =
            crate::types::ir_type_to_cranelift(dest_ty)
        {
            let loaded = builder.ins().load(
                scalar_ty, cl_ir::MemFlagsData::new(), dest_ptr, 0);
            self.values.insert(dest, loaded);
        } else {
            self.values.insert(dest, dest_ptr);
        }
    }

    /// Compile a checked unary operation (produces result + overflow flag).
    pub(super) fn compile_unaryop_checked(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        overflow_dest: ValueId,
        op: UnaryOp,
        operand: &Operand,
    ) -> Result<(), CraneliftError> {
        // Only negation can overflow for signed integers.
        if op != UnaryOp::Neg {
            panic!("{:?} as a checked unary operation; only negation can overflow", op);
        }

        let dest_ty = &self.func.value_types[dest.0 as usize];

        // A type parameter bounded to `fixedint`, which may turn out to be
        // unsigned; the runtime reads the descriptor and decides.
        if dest_ty.is_dynamic() {
            return self.compile_neg_checked_dynamic(builder, dest, overflow_dest, operand);
        }

        // An unsigned value negates only when it is zero; anything else has no
        // counterpart and overflows.
        if matches!(dest_ty, IrType::U8 | IrType::U16 | IrType::U32 | IrType::U64 | IrType::Index) {
            let val = self.get_operand_value(builder, operand)?;
            let overflow = builder.ins().icmp_imm_u(cl_ir::condcodes::IntCC::NotEqual, val, 0);
            let result = builder.ins().ineg(val);
            self.values.insert(dest, result);
            self.values.insert(overflow_dest, overflow);
            return Ok(());
        }

        let (min_val, cl_ty) = match dest_ty {
            IrType::I8 => (i8::MIN as i64, cl_types::I8),
            IrType::I16 => (i16::MIN as i64, cl_types::I16),
            IrType::I32 => (i32::MIN as i64, cl_types::I32),
            IrType::I64 => (i64::MIN, cl_types::I64),
            IrType::Offset => (datalove_rtdt::OffsetRepr::MIN as i64, crate::index_types::INDEX_TYPE),
            _ => panic!("checked negation of {:?}, which is not a fixed-width integer", dest_ty),
        };

        let val = self.get_operand_value(builder, operand)?;

        // Negation overflows only for MIN value.
        let min_const = builder.ins().iconst(cl_ty, min_val);
        let overflow = builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, val, min_const);

        // Perform negation.
        let result = builder.ins().ineg(val);

        self.values.insert(dest, result);
        self.values.insert(overflow_dest, overflow);
        Ok(())
    }

    /// Compile widening of a fixed-width integer to Int (bigint).
    pub(super) fn compile_widen(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        src: &Operand,
    ) -> Result<(), CraneliftError> {
        // Get runtime imports and handle.
        let runtime = self.runtime;
        let rt_handle = self.rt_handle_param.ok_or_else(|| {
            CraneliftError::Codegen("Widen requires runtime handle".into())
        })?;

        let src_ptr = self.get_operand_ptr(builder, src)?;
        let src_tydesc_ptr = self.operand_tydesc(builder, src)?;

        // Get frame slot and destination address for Int result.
        let result_ptr = self.dest_addr(builder, dest)?;

        // Get Int TyDesc for result.
        let int_tydesc_ptr = self.tydesc_value(builder, &IrType::Int)?;

        // Call runtime function: (rt, src_in, src_tydesc, result_out, result_tydesc) -> status
        let func_ref = self.module.declare_func_in_func(runtime.int_from_fixed, builder.func);
        let call = builder.ins().call(func_ref, &[
            rt_handle,
            src_ptr,
            src_tydesc_ptr,
            result_ptr,
            int_tydesc_ptr,
        ]);
        let status = builder.inst_results(call)[0];
        self.stop_unless_ok(builder, status)?;

        // Store pointer to result.
        self.values.insert(dest, result_ptr);
        Ok(())
    }

    /// Compile clone operation for @ operator.
    ///
    /// Creates a deep copy of a value using the runtime's clone function.
    pub(super) fn compile_clone(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        src: &Operand,
    ) -> Result<(), CraneliftError> {
        // Get runtime imports and handle.
        let runtime = self.runtime;
        let rt_handle = self.rt_handle_param.ok_or_else(|| {
            CraneliftError::Codegen("Clone requires runtime handle".into())
        })?;

        let src_ptr = self.get_operand_ptr(builder, src)?;
        let src_tydesc_ptr = self.operand_tydesc(builder, src)?;
        let dest_ty = self.func.value_types[dest.0 as usize].C();
        let dest_tydesc_ptr = self.static_tydesc(builder, &dest_ty)?;

        // The destination's own storage for the cloned result.
        let result_ptr = self.dest_addr(builder, dest)?;

        // Call runtime function: dtlv_rti_clone_local(rt, src_ref, src_tydesc, dst_out, dst_tydesc) -> status
        let func_ref = self.module.declare_func_in_func(runtime.clone_local, builder.func);
        let call = builder.ins().call(func_ref, &[
            rt_handle,
            src_ptr,
            src_tydesc_ptr,
            result_ptr,
            dest_tydesc_ptr,
        ]);
        let status = builder.inst_results(call)[0];
        self.stop_unless_ok(builder, status)?;

        self.record_runtime_result(builder, dest, result_ptr);
        Ok(())
    }

    /// Compile fixed-width integer widening for @ operator.
    ///
    /// Widens a smaller fixed-width integer to a larger one using
    /// uextend (zero-extend) for unsigned or sextend (sign-extend) for signed.
    pub(super) fn compile_widen_fixed(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: ValueId,
        src: &Operand,
    ) -> Result<(), CraneliftError> {
        // Get source value and types.
        let src_val = self.get_operand_value(builder, src)?;
        let src_ty = self.get_operand_type(src)?;
        let dest_ty = &self.func.value_types[dest.0 as usize];

        // Determine the Cranelift type for the destination.
        let dest_cl_type = match dest_ty {
            IrType::U8 | IrType::I8 => cl_types::I8,
            IrType::U16 | IrType::I16 => cl_types::I16,
            IrType::U32 | IrType::I32 => cl_types::I32,
            IrType::U64 | IrType::I64 => cl_types::I64,
            _ => {
                return Err(CraneliftError::Codegen(format!(
                    "WidenFixed: unsupported destination type {:?}",
                    dest_ty
                )));
            }
        };

        // Determine if we need sign-extend (signed src) or zero-extend (unsigned src).
        let is_signed_src = matches!(
            src_ty,
            IrType::I8 | IrType::I16 | IrType::I32 | IrType::I64 | IrType::Offset
        );

        // Extend the value.
        let extended_val = if is_signed_src {
            builder.ins().sextend(dest_cl_type, src_val)
        } else {
            builder.ins().uextend(dest_cl_type, src_val)
        };

        self.values.insert(dest, extended_val);
        Ok(())
    }
}
