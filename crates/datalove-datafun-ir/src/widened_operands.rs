//! Updating an `int` by a fixed-width integer without widening it first.
//!
//! `set total += i@` lowers to three instructions: a `Widen` of `i` to a new
//! `int`, the `OpAssign` that reads it, and a `Drop` of it. The new `int` is a
//! heap allocation and a free, for a value the runtime could read from `i`
//! directly: `OpAssign`'s `rhs` may be a fixed-width integer where its place
//! is an `int` (`with_int_operand` in the runtime). In `benchvs/sum`, which
//! does nothing else, the widening and its drop were nearly half the time.
//!
//! This hands the `OpAssign` the fixed-width operand instead, and removes the
//! widening and the drop. It takes only the shape lowering gives: the
//! widening immediately before the update, the drop among the drops of
//! temporaries immediately after it, and the widened value used nowhere else.

use crate::dense::ValueMap;
use crate::*;

/// An `int` update by a value widened for it, and what to replace.
struct Fusion {
    block: usize,
    widen: usize,
    drop: usize,
    src: Operand,
}

/// Update `int`s by fixed-width integers directly; see the module docs.
/// Whether any were.
pub fn fuse_widened_operands(unit: &mut IrCodeUnit) -> bool {
    let fusions = find(unit);
    if fusions.is_empty() {
        return false;
    }
    // Last first, so that removing instructions leaves the indices of those
    // before them as they were.
    for Fusion { block, widen, drop, src } in fusions.into_iter().rev() {
        let instructions = &mut unit.blocks[block].instructions;
        let Instruction::OpAssign { rhs, .. } = &mut instructions[widen + 1] else {
            unreachable!("found an update after the widening");
        };
        *rhs = src;
        instructions.remove(drop);
        instructions.remove(widen);
    }
    true
}

/// Whether `unit` has an `int` updated by a value widened for it, which is
/// what `fuse_widened_operands` replaces.
pub fn has_widened_operands(unit: &IrCodeUnit) -> bool {
    !find(unit).is_empty()
}

fn find(unit: &IrCodeUnit) -> Vec<Fusion> {
    let mut fusions = Vec::new();
    let mut uses: Option<ValueMap<u32>> = None;
    for (b, block) in unit.blocks.iter().enumerate() {
        let instructions = &block.instructions;
        for (i, pair) in instructions.windows(2).enumerate() {
            let [Instruction::Widen { dest, src }, Instruction::OpAssign { op: BinOp::Add | BinOp::Sub | BinOp::Mul, rhs: Operand::Value(rhs), .. }] = pair else {
                continue;
            };
            if rhs != dest {
                continue;
            }
            let dropped = instructions[i + 2..].iter()
                .take_while(|inst| matches!(inst, Instruction::Drop { .. }))
                .position(|inst| matches!(inst, Instruction::Drop { operand: Operand::Value(v) } if v == dest));
            let Some(dropped) = dropped else { continue };
            // The update and the drop, and nothing else.
            let uses = uses.get_or_insert_with(|| count_uses(unit));
            if uses.get(dest).copied() != Some(2) {
                continue;
            }
            fusions.push(Fusion { block: b, widen: i, drop: i + 2 + dropped, src: src.C() });
        }
    }
    fusions
}

/// How many times each value is named, as an operand or through a reference.
fn count_uses(unit: &IrCodeUnit) -> ValueMap<u32> {
    let mut uses = ValueMap::with_capacity(unit.value_count);
    let mut note = |op: &Operand| {
        if let Operand::Value(v) | Operand::ValueRef(v) = op {
            *uses.get_or_insert_with(*v, || 0) += 1;
        }
    };
    for block in &unit.blocks {
        for inst in &block.instructions {
            inst.for_each_operand(&mut note);
            if let Instruction::DropViaRef { ref_value } = inst {
                note(&Operand::ValueRef(*ref_value));
            }
        }
        block.terminator.for_each_operand(&mut note);
    }
    uses
}
