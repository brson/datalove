//! Counting the work a generic's compiled code does, for the JIT to move it
//! up a tier.
//!
//! A JIT that specializes compiles a generic over descriptors first, and an
//! instance at a binding only once the generic is hot at it. Calls are a poor
//! measure of that: a generic whose time is in its loops is called a few
//! times and runs long each time. So the generic's compiled code counts down
//! a counter at its entry and at each loop header, and when the count runs
//! out calls the JIT's hook with the descriptors it is running with, which
//! credits the instance at that binding with the work, then starts the count
//! again, from a count the hook draws at random around the sample size. The
//! binding running when the count runs out is a sample: a binding is credited
//! about as often as it is where the work is, and the random count keeps a
//! program whose calls repeat in step with the sample size from being sampled
//! at one binding only.
//!
//! Once an instance is compiled, the generic passes calls at its binding on
//! to it, from its entry: the JIT fills a table of bindings and their
//! instances, which the entry searches. A caller compiled before the
//! instance, or a generic calling at its own type parameter, reaches the
//! instance that way without being compiled again.
//!
//! An instance has no type parameters and counts nothing.

use rmx::prelude::*;
use super::*;
use datalove_datafun_ir::DescriptorEntry;

/// Where a generic's compiled code counts its work, and what it calls when
/// the count runs out.
#[derive(Clone, Copy, Debug)]
pub struct TierUp {
    /// The address of the `i32` counted down at the entry and at each loop
    /// header, which outlives the code.
    pub counter: usize,
    /// `hook(rt_handle, key, descriptors)`, declared in this module: the
    /// function's identity, and an array of a descriptor per type parameter.
    /// It returns what the counter starts again at.
    pub hook: FuncId,
    /// The function's identity, as the hook reads it.
    pub key: u64,
    /// The address of the table of instances the entry passes calls on to:
    /// `instance_slots` entries, each a descriptor per type parameter and
    /// then the instance's entry, zero until filled, and filled in order.
    pub instances: usize,
    pub instance_slots: u32,
}

impl<'a, M: Module> FunctionCompiler<'a, M> {
    /// Count this function's work for the JIT to move it up a tier; see
    /// [`TierUp`].
    pub fn set_tier_up(&mut self, tier_up: TierUp) {
        self.tier_up = Some(tier_up);
    }

    /// Which blocks count when tiering up: those a block at or after them
    /// jumps to, which is how a loop goes back to its top.
    pub(super) fn tier_up_headers(&self) -> Vec<bool> {
        let mut headers = vec![false; self.func.blocks.len()];
        for (b, block) in self.func.blocks.iter().enumerate() {
            for target in block.terminator.successors() {
                if target.0 as usize <= b {
                    headers[target.0 as usize] = true;
                }
            }
        }
        headers
    }

    /// The descriptor of each type parameter: handed over, or for an OSR
    /// entry, read from the frame's table. `None` if the table lacks one,
    /// which leaves the entry uncounted.
    fn type_param_descs(&self) -> Option<Vec<cl_ir::Value>> {
        if !self.type_param_values.is_empty() {
            return Some(self.type_param_values.C());
        }
        (0..self.func_ctx.type_param_count)
            .map(|i| {
                let at = self.func_ctx.descriptor_table.iter()
                    .position(|e| matches!(e, DescriptorEntry::Param(p) if *p == i))?;
                Some(self.table_values[at])
            })
            .collect()
    }

    /// Pass a call at a binding the instance table has on to that instance,
    /// through its entry, which takes each argument by pointer and the
    /// result through `sret`; `params` are this function's own.
    ///
    /// The table holds only instances with a result where this function has
    /// one, so this function's signature says the entry's.
    pub(super) fn pass_to_instance(
        &mut self,
        builder: &mut FunctionBuilder,
        params: &[cl_ir::Value],
        layout: &ParamLayout,
    ) -> Result<(), CraneliftError> {
        let Some(tier_up) = self.tier_up else {
            return Ok(());
        };
        let descs = self.type_param_values.C();
        let word = PTR_TYPE.bytes() as i32;
        let stride = (descs.len() as i32 + 1) * word;
        let flags = MemFlagsData::trusted();
        let table = builder.ins().iconst(PTR_TYPE, tier_up.instances as i64);
        let carry_on = builder.create_block();
        let hit = builder.create_block();
        builder.append_block_param(hit, PTR_TYPE);

        for slot in 0..tier_up.instance_slots as i32 {
            let at = slot * stride;
            let code = builder.ins().load(PTR_TYPE, flags, table, at + descs.len() as i32 * word);
            let compare = builder.create_block();
            builder.ins().brif(code, compare, &[], carry_on, &[]);
            builder.switch_to_block(compare);
            builder.seal_block(compare);
            let mut same = builder.ins().iconst(cl_ir::types::I8, 1);
            for (k, desc) in descs.iter().enumerate() {
                let want = builder.ins().load(PTR_TYPE, flags, table, at + k as i32 * word);
                let eq = builder.ins().icmp(cl_ir::condcodes::IntCC::Equal, want, *desc);
                same = builder.ins().band(same, eq);
            }
            let next = builder.create_block();
            builder.ins().brif(same, hit, &[code.into()], next, &[]);
            builder.switch_to_block(next);
            builder.seal_block(next);
        }
        builder.ins().jump(carry_on, &[]);

        builder.set_cold_block(hit);
        builder.switch_to_block(hit);
        builder.seal_block(hit);
        let code = builder.block_params(hit)[0];
        let rt = self.rt_handle_param.expect("the entry has the runtime handle");
        let returned = match self.ret {
            RetPass::Value(_) => {
                let size = types::ir_type_size(&self.func_ctx.return_type).max(1);
                let slot = builder.create_sized_stack_slot(cl_ir::StackSlotData::new(
                    cl_ir::StackSlotKind::ExplicitSlot, size, 3));
                Some(builder.ins().stack_addr(PTR_TYPE, slot, 0))
            }
            RetPass::Sret | RetPass::Unit => None,
        };
        let mut args = vec![rt];
        if has_result(&self.func_ctx.return_type) {
            args.push(returned.or(self.sret_param).expect("a result goes somewhere"));
        }
        for ((pass, at), ty) in layout.args.iter().zip(&self.func_ctx.param_types) {
            match pass {
                ArgPass::Pointer => args.push(params[at.start]),
                ArgPass::Value(_) => {
                    let size = types::ir_type_size(ty).max(1);
                    let slot = builder.create_sized_stack_slot(cl_ir::StackSlotData::new(
                        cl_ir::StackSlotKind::ExplicitSlot, size, 3));
                    let addr = builder.ins().stack_addr(PTR_TYPE, slot, 0);
                    super::words::store_regs(builder, addr, ty, &params[at.C()]);
                    args.push(addr);
                }
            }
        }
        let mut sig = cl_ir::Signature::new(self.isa.default_call_conv());
        sig.params.extend(args.iter().map(|_| cl_ir::AbiParam::new(PTR_TYPE)));
        let sig = builder.import_signature(sig);
        builder.ins().call_indirect(sig, code, &args);
        match returned {
            Some(addr) => {
                let regs = super::words::load_regs(builder, addr, &self.func_ctx.return_type);
                builder.ins().return_(&regs);
            }
            None => {
                builder.ins().return_(&[]);
            }
        }

        builder.switch_to_block(carry_on);
        builder.seal_block(carry_on);
        Ok(())
    }

    /// Count one unit of work, calling the hook if that was the last.
    pub(super) fn count_work(&mut self, builder: &mut FunctionBuilder) -> Result<(), CraneliftError> {
        let Some(tier_up) = self.tier_up else {
            return Ok(());
        };
        let Some(descs) = self.type_param_descs() else {
            return Ok(());
        };
        let rt = self.rt_handle_param.expect("counted code has the runtime handle");
        let flags = MemFlagsData::trusted();
        let counter = builder.ins().iconst(PTR_TYPE, tier_up.counter as i64);
        let count = builder.ins().load(cl_ir::types::I32, flags, counter, 0);
        let left = builder.ins().iadd_imm_s(count, -1);
        builder.ins().store(flags, left, counter, 0);
        let out = builder.ins().icmp_imm_s(cl_ir::condcodes::IntCC::SignedLessThanOrEqual, left, 0);
        let hot = builder.create_block();
        let carry_on = builder.create_block();
        builder.ins().brif(out, hot, &[], carry_on, &[]);
        builder.set_cold_block(hot);
        builder.switch_to_block(hot);
        builder.seal_block(hot);

        let word = PTR_TYPE.bytes();
        let array = builder.create_sized_stack_slot(cl_ir::StackSlotData::new(
            cl_ir::StackSlotKind::ExplicitSlot, word * descs.len().max(1) as u32, 3));
        let array = builder.ins().stack_addr(PTR_TYPE, array, 0);
        for (i, desc) in descs.iter().enumerate() {
            builder.ins().store(flags, *desc, array, (i as u32 * word) as i32);
        }
        let key = builder.ins().iconst(cl_ir::types::I64, tier_up.key as i64);
        let hook = self.module.declare_func_in_func(tier_up.hook, builder.func);
        let call = builder.ins().call(hook, &[rt, key, array]);
        let reset = builder.inst_results(call)[0];
        builder.ins().store(flags, reset, counter, 0);
        builder.ins().jump(carry_on, &[]);

        builder.switch_to_block(carry_on);
        builder.seal_block(carry_on);
        Ok(())
    }
}
