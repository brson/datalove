//! Statement lowering.
//!
//! Lowers statements (let, var, set, return) and control flow (if, loop, break,
//! continue). Called from both script and function body lowering.

use rmx::prelude::*;
use bct::text::InternedText;
use datalove_datafun_ast::ast::{self, Statement, ExprFun, ExprFunKind};
use datalove_datafun_ir::{CursorKind, IrType, Operand, ValueId, SlotId, Instruction, Terminator, SlotDest, ParamMode};
use datalove_datafun_sema::Destructure;
use super::context::LowerCtx;
use super::expr::{lower_expression, lower_expression_for_ref, operand_type, field_type_from_base};
use super::LowerError;

/// Check if a set statement is a self-assignment (set v0 = v0).
///
/// Self-assignment is a no-op and must be detected early because the lowering
/// sequence (SlotLoad -> Drop -> SlotStore) would incorrectly destroy the value
/// before copying it.
fn is_self_assignment<'db>(
    ctx: &LowerCtx<'db>,
    target_name: &str,
    value_expr: ExprFun<'db>,
) -> bool {
    // Check if the value expression is just a name reference.
    if let ExprFunKind::Place(place) = value_expr.kind() {
        if !place.steps.is_empty() {
            return false;
        }
        let value_name = place.root.text(ctx.db);
        // Check if it's the same name as the target.
        if value_name == target_name {
            // Check if target is bound to a slot (mutable variable).
            if let Some(Operand::Slot(_)) = ctx.lookup_var(target_name) {
                return true;
            }
        }
    }
    false
}

/// Take apart the value a `let` or `var` binds.
///
/// Returns each name with the value bound to it and its type, in the order the
/// pattern names them, which is the order ownership analysis allocated them in.
pub(super) fn lower_destructure<'db>(
    ctx: &mut LowerCtx<'db>,
    binding: &ast::Binding<'db>,
    init_expr: ExprFun<'db>,
    value_id: ValueId,
) -> Vec<(String, ValueId, IrType)> {
    let ty = ctx.expr_type(init_expr);
    let db = ctx.db;
    match Destructure::of(db, binding, &ty) {
        Destructure::Whole(name) => vec![(name.text(db).S(), value_id, ty)],
        Destructure::Fields { names, field_count } => {
            // A pattern names every field, so every field has a name to go to.
            let mut dests = vec![None; field_count];
            for (_, index, field_ty) in &names {
                dests[*index as usize] = Some(ctx.fresh_value(field_ty.C()));
            }
            let dests: Vec<ValueId> = dests.into_iter()
                .map(|d| d.expect("a destructure names every field"))
                .collect();
            ctx.emit_unpack(dests.C(), Operand::Value(value_id));
            names.into_iter()
                .map(|(name, index, field_ty)| (name.text(db).S(), dests[index as usize], field_ty))
                .collect()
        }
        Destructure::Payload(name, payload_ty) => {
            // A term is laid out as its payload, so taking it out is a move.
            let dest = ctx.fresh_value(payload_ty.C());
            ctx.emit(Instruction::Move { dest, src: Operand::Value(value_id) });
            vec![(name.text(db).S(), dest, payload_ty)]
        }
        Destructure::Nothing => vec![],
    }
}

/// Lower a `var`, giving each name it binds a slot of its own.
///
/// Returns each name with its slot, in the order the pattern names them.
pub(super) fn lower_var<'db>(
    ctx: &mut LowerCtx<'db>,
    var_stmt: &ast::StmtVar<'db>,
) -> Result<Vec<(String, SlotId)>, LowerError> {
    let Some(init_expr) = var_stmt.value else {
        // Uninitialized var - get type from type hint.
        let name = var_stmt.binding.as_name()
            .expect("the parser requires a plain name without a value")
            .text(ctx.db).S();
        let type_hint = var_stmt.type_hint.as_ref()
            .expect("uninitialized var must have type hint");
        let slot = ctx.fresh_slot(ctx.var_hint_type(type_hint));
        let operand = Operand::Slot(slot);
        ctx.bind_var(&name, operand);
        // The slot is uninitialized and tracked.
        ctx.record_binding_operand(operand);
        return Ok(vec![(name, slot)]);
    };

    let value_id = lower_expression(ctx, ctx.expr(init_expr))?;
    let mut slots = vec![];
    for (name, value_id, slot_type) in lower_destructure(ctx, &var_stmt.binding, ctx.expr(init_expr), value_id) {
        let is_copy = slot_type.is_copy();
        let slot = ctx.fresh_slot(slot_type);
        let operand = Operand::Slot(slot);
        ctx.bind_var(&name, operand);
        // Record binding operand for drop schedule. This has to happen
        // before the store, which asks whether the slot is tracked.
        ctx.record_binding_operand(operand);
        if is_copy {
            ctx.emit_slot_store_copy(SlotDest::Local(slot), Operand::Value(value_id));
        } else {
            ctx.emit_slot_store_move(SlotDest::Local(slot), Operand::Value(value_id));
        }
        slots.push((name, slot));
    }
    Ok(slots)
}

/// Lower a statement.
pub fn lower_statement<'db>(
    ctx: &mut LowerCtx<'db>,
    stmt: &Statement<'db>,
) -> Result<(), LowerError> {
    lower_statement_impl(ctx, stmt)
}

/// Lower a statement, allocating a globally-unique statement ID.
fn lower_statement_impl<'db>(
    ctx: &mut LowerCtx<'db>,
    stmt: &Statement<'db>,
) -> Result<(), LowerError> {
    // Allocate a globally-unique statement ID that matches ownership analysis.
    let stmt_idx = ctx.alloc_stmt_id(stmt);
    lower_numbered_statement(ctx, stmt, stmt_idx)
}

/// Lower a statement that has already been given its statement ID.
///
/// For a caller that numbered the statement itself and then finds it wants
/// the general lowering, which numbering again would put every statement after
/// it out of step with ownership analysis's drop schedule.
pub fn lower_numbered_statement<'db>(
    ctx: &mut LowerCtx<'db>,
    stmt: &Statement<'db>,
    stmt_idx: usize,
) -> Result<(), LowerError> {
    // Say that this is the statement being lowered, for as long as it is.
    //
    // The drop schedule is keyed by this id, and everything that reads it --
    // an early return out of the middle of a statement, chiefly -- asks for
    // the current one. The body loops set it to the statement's position among
    // the top-level ones, which is the same number only while nothing nests:
    // an `if` with two statements in it puts the two numberings out of step,
    // and a `?` or a checked overflow inside that branch then looked up the
    // enclosing statement's drops and found none, and leaked what was live.
    //
    // Put back rather than cleared, because what encloses this statement is
    // the statement to go back to.
    let enclosing_stmt_idx = ctx.body.current_stmt_idx.replace(stmt_idx);
    let result = lower_statement_with_id(ctx, stmt, stmt_idx);
    ctx.body.current_stmt_idx = enclosing_stmt_idx;
    result
}

fn lower_statement_with_id<'db>(
    ctx: &mut LowerCtx<'db>,
    stmt: &Statement<'db>,
    stmt_idx: usize,
) -> Result<(), LowerError> {
    match stmt {
        Statement::Let(let_stmt) => {
            let init_expr = let_stmt.value;
            let value_id = lower_expression(ctx, ctx.expr(init_expr))?;
            for (name, value_id, _) in lower_destructure(ctx, &let_stmt.binding, ctx.expr(init_expr), value_id) {
                let operand = Operand::Value(value_id);
                ctx.bind_var(&name, operand);
                // Record binding operand for drop schedule.
                ctx.record_binding_operand(operand);
            }
            Ok(())
        }
        Statement::Var(var_stmt) => {
            lower_var(ctx, var_stmt)?;
            Ok(())
        }
        Statement::Set(set_stmt) => {
            lower_set(ctx, set_stmt)
        }
        Statement::Ret(ret_stmt) => {
            let value = if let Some(expr) = ret_stmt.value {
                let value_id = lower_expression(ctx, ctx.expr(expr))?;
                // A function whose return type is unit returns nothing, even
                // where the source wrote something for it to return. `()` is
                // that type, so `ret ()` names a value of no size and a
                // signature with nowhere to put it -- the expression is
                // lowered for whatever it does, and then left behind.
                if matches!(ctx.return_type, Some(IrType::Unit) | None) {
                    None
                } else {
                    Some(Operand::Value(value_id))
                }
            } else {
                None
            };
            // Emit drops for all values in all scopes before return.
            ctx.emit_before_return_drops(stmt_idx);
            ctx.finish_block(Terminator::Return { value });
            // Start a new unreachable block (code after return).
            let new_block = ctx.fresh_block();
            ctx.start_unreachable_block(new_block);
            Ok(())
        }
        Statement::If(if_stmt) => {
            lower_if(ctx, if_stmt, stmt_idx)
        }
        Statement::Loop(loop_stmt) => {
            lower_loop(ctx, loop_stmt, stmt_idx)
        }
        Statement::For(for_stmt) => {
            lower_for(ctx, for_stmt, stmt_idx)
        }
        Statement::Break(_) => {
            // Typechecker validates break is inside a loop (F050).
            let loop_ctx = ctx.body.loop_stack.last()
                .unwrap_or_else(|| panic!("break outside loop - typechecker should catch this"));
            let break_target = loop_ctx.exit;

            // Emit drops for all scopes up to the loop.
            ctx.emit_before_break_drops(stmt_idx);

            ctx.finish_block(Terminator::Goto { target: break_target, args: Vec::new() });
            // Start unreachable block for code after break.
            let dead_block = ctx.fresh_block();
            ctx.start_unreachable_block(dead_block);
            Ok(())
        }
        Statement::Continue(_) => {
            // Typechecker validates continue is inside a loop (F051).
            let loop_ctx = ctx.body.loop_stack.last()
                .unwrap_or_else(|| panic!("continue outside loop - typechecker should catch this"));
            let continue_target = loop_ctx.next;

            // Emit drops for current loop iteration.
            ctx.emit_before_continue_drops(stmt_idx);

            ctx.finish_block(Terminator::Goto { target: continue_target, args: Vec::new() });
            // Start unreachable block for code after continue.
            let dead_block = ctx.fresh_block();
            ctx.start_unreachable_block(dead_block);
            Ok(())
        }
        Statement::Fun(_) => {
            panic!("nested function definitions not allowed in datalove syntax");
        }
        Statement::Require(_) | Statement::Import(_) => {
            // These are module-level, not in function bodies.
            Ok(())
        }
        Statement::DebugLog(stmt) => {
            // Use lower_expression_for_ref to handle field projections with GetFieldRef.
            // This borrows the value instead of copying, avoiding shallow-copy issues.
            let operand = lower_expression_for_ref(ctx, ctx.expr(stmt.value))?;
            // If the operand is a ref, dereference it for reading.
            let operand = ctx.deref_if_ref(operand);
            ctx.emit(Instruction::DebugLog { operand });
            // Drop any expression temporaries (e.g., string literals created for debuglog).
            ctx.emit_expr_temp_drops();
            Ok(())
        }
        Statement::TypeAlias(_) => {
            // Type aliases are resolved at typecheck time; nothing to lower.
            Ok(())
        }
        Statement::Const(const_stmt) => {
            // Const bindings in function bodies are lowered as let bindings.
            // The const inlining pass runs later to replace with literal values.
            let name = const_stmt.name.text(ctx.db).S();
            let init_expr = const_stmt.value;
            let value_id = lower_expression(ctx, ctx.expr(init_expr))?;
            let operand = Operand::Value(value_id);
            ctx.bind_var(&name, operand);
            ctx.record_binding_operand(operand);
            ctx.body.const_values.push((name, value_id));
            Ok(())
        }
        Statement::Match(match_stmt) => {
            lower_match(ctx, match_stmt, stmt_idx)
        }
        Statement::NativeFun(_) => {
            // Native function declarations have no body to lower.
            Ok(())
        }
        Statement::ExprStatement(stmt) => {
            // Lower the function call expression and discard the unit result.
            lower_expression(ctx, ctx.expr(stmt.expr))?;
            ctx.emit_expr_temp_drops();
            Ok(())
        }
        Statement::ParseError(_) => {
            panic!("parse error node reached lowering - callers should check for parse errors before lowering")
        }
    }
}

/// Lower an if statement.
///
/// Handles three cases based on condition type:
/// - Bool: regular if/else
/// - Option with then_binding: destructure Some value
/// - Result with then_binding and else_binding: destructure Ok/Err values
pub fn lower_if<'db>(
    ctx: &mut LowerCtx<'db>,
    if_stmt: &ast::StmtIf<'db>,
    stmt_idx: usize,
) -> Result<(), LowerError> {
    let condition = if_stmt.condition;
    let then_binding = if_stmt.then_binding;
    let else_binding = if_stmt.else_binding;
    let cond_type = ctx.expr_type(ctx.expr(condition));

    match (&cond_type, then_binding) {
        // Option destructuring: if opt_value |x| ... end if
        (IrType::Option(inner_type), Some(binding_name)) => {
            lower_if_option(ctx, if_stmt, ctx.expr(condition), inner_type, binding_name, stmt_idx)
        }

        // Result destructuring: if result_value |ok_val| else |err_val| ... end if
        (IrType::Result(ok_type), Some(binding_name)) => {
            // Typechecker enforces else_binding for Result (F046).
            let err_binding = else_binding
                .unwrap_or_else(|| panic!("Result if-binding without else binding - typechecker F046 should catch this"));
            lower_if_result(ctx, if_stmt, ctx.expr(condition), ok_type, binding_name, err_binding, stmt_idx)
        }

        // Boolean condition (no binding).
        (IrType::Bool, None) => {
            lower_if_bool(ctx, if_stmt, ctx.expr(condition), stmt_idx)
        }

        // Invalid combinations - typechecker should catch these.
        (_, Some(_)) => {
            panic!("if-binding requires Option or Result type, got {:?} - typechecker should catch this", cond_type);
        }
        (_, None) => {
            panic!("if condition must be Bool without binding, got {:?} - typechecker should catch this", cond_type);
        }
    }
}

/// Lower a boolean if statement (no binding).
fn lower_if_bool<'db>(
    ctx: &mut LowerCtx<'db>,
    if_stmt: &ast::StmtIf<'db>,
    condition: ExprFun<'db>,
    stmt_idx: usize,
) -> Result<(), LowerError> {
    let cond_id = lower_expression(ctx, condition)?;

    let then_block = ctx.fresh_block();
    let else_block = ctx.fresh_block();
    let merge_block = ctx.fresh_block();

    // Finish current block with branch.
    ctx.finish_block(Terminator::Branch {
        cond: Operand::Value(cond_id),
        then_block,
        then_args: Vec::new(),
        else_block,
        else_args: Vec::new(),
    });

    // Lower then branch.
    ctx.start_block(then_block);
    ctx.enter_var_scope();
    for stmt in if_stmt.then_body.iter() {
        lower_statement(ctx, stmt)?;
    }
    ctx.exit_var_scope();
    // Only emit Goto if branch didn't terminate early.
    let then_terminated = ctx.is_unreachable();
    if !then_terminated {
        ctx.emit_then_branch_drops(stmt_idx);
        ctx.finish_block(Terminator::Goto { target: merge_block, args: Vec::new() });
    }

    // Lower else branch.
    ctx.start_block(else_block);
    ctx.enter_var_scope();
    if let Some(else_body) = &if_stmt.else_body {
        for stmt in else_body.iter() {
            lower_statement(ctx, stmt)?;
        }
    }
    ctx.exit_var_scope();
    // Only emit Goto if branch didn't terminate early.
    let else_terminated = ctx.is_unreachable();
    if !else_terminated {
        ctx.emit_else_branch_drops(stmt_idx);
        ctx.finish_block(Terminator::Goto { target: merge_block, args: Vec::new() });
    }

    // Start merge block. If both branches terminated, it's unreachable.
    if then_terminated && else_terminated {
        ctx.start_unreachable_block(merge_block);
    } else {
        ctx.start_block(merge_block);
    }
    Ok(())
}

/// Lower an Option if-binding: `if opt_value |x| ... end if`
///
/// Moves the inner value out of Some to the binding. If None, takes else branch.
fn lower_if_option<'db>(
    ctx: &mut LowerCtx<'db>,
    if_stmt: &ast::StmtIf<'db>,
    condition: ExprFun<'db>,
    inner_type: &IrType,
    binding_name: InternedText<'db>,
    stmt_idx: usize,
) -> Result<(), LowerError> {
    // Lower the Option expression.
    let opt_id = lower_expression(ctx, condition)?;

    // Emit UnwrapOption instruction.
    // dest: receives inner value (only valid when is_some=true).
    // is_some: boolean flag for branching.
    let inner_dest = ctx.fresh_value(inner_type.C());
    let is_some = ctx.fresh_value(IrType::Bool);

    ctx.emit(Instruction::UnwrapOption {
        dest: inner_dest,
        is_some,
        src: Operand::Value(opt_id),
    });

    let then_block = ctx.fresh_block();
    let else_block = ctx.fresh_block();
    let merge_block = ctx.fresh_block();

    ctx.finish_block(Terminator::Branch {
        cond: Operand::Value(is_some),
        then_block,
        then_args: Vec::new(),
        else_block,
        else_args: Vec::new(),
    });

    // === Then branch: Some case ===
    ctx.start_block(then_block);

    // Bind the inner value to the binding name.
    let binding_str = binding_name.text(ctx.db);
    ctx.enter_var_scope();
    ctx.bind_var(binding_str, Operand::Value(inner_dest));

    // Register binding with drop schedule system.
    ctx.record_binding_operand(Operand::Value(inner_dest));

    for stmt in &if_stmt.then_body {
        lower_statement(ctx, stmt)?;
    }

    ctx.exit_var_scope();

    // Only emit Goto if branch didn't terminate early.
    let then_terminated = ctx.is_unreachable();
    if !then_terminated {
        ctx.emit_then_branch_drops(stmt_idx);
        ctx.finish_block(Terminator::Goto { target: merge_block, args: Vec::new() });
    }

    // === Else branch: None case ===
    ctx.start_block(else_block);
    // No binding in else branch for Option.
    // inner_dest is NOT valid here - do NOT access or drop it.

    ctx.enter_var_scope();
    if let Some(else_body) = &if_stmt.else_body {
        for stmt in else_body {
            lower_statement(ctx, stmt)?;
        }
    }
    ctx.exit_var_scope();

    // Only emit Goto if branch didn't terminate early.
    let else_terminated = ctx.is_unreachable();
    if !else_terminated {
        ctx.emit_else_branch_drops(stmt_idx);
        ctx.finish_block(Terminator::Goto { target: merge_block, args: Vec::new() });
    }

    // Start merge block. If both branches terminated, it's unreachable.
    if then_terminated && else_terminated {
        ctx.start_unreachable_block(merge_block);
    } else {
        ctx.start_block(merge_block);
    }
    Ok(())
}

/// Lower a Result if-binding: `if result_value |ok_val| else |err_val| ... end if`
///
/// Moves the Ok payload to then_binding, or Error to else_binding.
fn lower_if_result<'db>(
    ctx: &mut LowerCtx<'db>,
    if_stmt: &ast::StmtIf<'db>,
    condition: ExprFun<'db>,
    ok_type: &IrType,
    ok_binding: InternedText<'db>,
    err_binding: InternedText<'db>,
    stmt_idx: usize,
) -> Result<(), LowerError> {
    // Lower the Result expression.
    let result_id = lower_expression(ctx, condition)?;

    // Emit UnwrapResult instruction.
    // ok_dest: receives Ok payload (only valid when is_ok=true).
    // err_dest: receives Error (only valid when is_ok=false).
    // is_ok: boolean flag for branching.
    let ok_dest = ctx.fresh_value(ok_type.C());
    let err_dest = ctx.fresh_value(IrType::Error);
    let is_ok = ctx.fresh_value(IrType::Bool);

    ctx.emit(Instruction::UnwrapResult {
        ok_dest,
        err_dest,
        is_ok,
        src: Operand::Value(result_id),
    });

    let then_block = ctx.fresh_block();
    let else_block = ctx.fresh_block();
    let merge_block = ctx.fresh_block();

    ctx.finish_block(Terminator::Branch {
        cond: Operand::Value(is_ok),
        then_block,
        then_args: Vec::new(),
        else_block,
        else_args: Vec::new(),
    });

    // === Then branch: Ok case ===
    ctx.start_block(then_block);

    // Bind ok_dest to the ok_binding name.
    let ok_binding_str = ok_binding.text(ctx.db);
    ctx.enter_var_scope();
    ctx.bind_var(ok_binding_str, Operand::Value(ok_dest));

    // Register binding with drop schedule system.
    ctx.record_binding_operand(Operand::Value(ok_dest));

    for stmt in &if_stmt.then_body {
        lower_statement(ctx, stmt)?;
    }

    ctx.exit_var_scope();

    // Only emit Goto if branch didn't terminate early.
    let then_terminated = ctx.is_unreachable();
    if !then_terminated {
        ctx.emit_then_branch_drops(stmt_idx);
        ctx.finish_block(Terminator::Goto { target: merge_block, args: Vec::new() });
    }

    // === Else branch: Error case ===
    ctx.start_block(else_block);

    // Bind err_dest to the err_binding name.
    let err_binding_str = err_binding.text(ctx.db);
    ctx.enter_var_scope();
    ctx.bind_var(err_binding_str, Operand::Value(err_dest));

    // Register binding with drop schedule system.
    ctx.record_binding_operand(Operand::Value(err_dest));

    if let Some(else_body) = &if_stmt.else_body {
        for stmt in else_body {
            lower_statement(ctx, stmt)?;
        }
    }

    ctx.exit_var_scope();

    // Only emit Goto if branch didn't terminate early.
    let else_terminated = ctx.is_unreachable();
    if !else_terminated {
        ctx.emit_else_branch_drops(stmt_idx);
        ctx.finish_block(Terminator::Goto { target: merge_block, args: Vec::new() });
    }

    // Start merge block. If both branches terminated, it's unreachable.
    if then_terminated && else_terminated {
        ctx.start_unreachable_block(merge_block);
    } else {
        ctx.start_block(merge_block);
    }
    Ok(())
}

/// Lower a loop statement with optional while condition.
pub fn lower_loop<'db>(
    ctx: &mut LowerCtx<'db>,
    loop_stmt: &ast::StmtLoop<'db>,
    stmt_idx: usize,
) -> Result<(), LowerError> {
    use super::context::LoopLowerContext;

    let condition = loop_stmt.condition;

    let loop_header = ctx.fresh_block();
    let loop_exit = ctx.fresh_block();

    // Jump to loop header.
    ctx.finish_block(Terminator::Goto {
        target: loop_header,
        args: Vec::new(),
    });

    // Start loop header block.
    ctx.start_block(loop_header);

    // Handle while condition if present.
    let _body_block = if let Some(cond_expr) = condition {
        let body_block = ctx.fresh_block();

        // Lower the condition expression.
        let cond_value = lower_expression(ctx, ctx.expr(cond_expr))?;

        ctx.finish_block(Terminator::Branch {
            cond: Operand::Value(cond_value),
            then_block: body_block,
            then_args: Vec::new(),
            else_block: loop_exit,
            else_args: Vec::new(),
        });

        ctx.start_block(body_block);
        Some(body_block)
    } else {
        None
    };

    // Push loop context for break/continue.
    ctx.body.loop_stack.push(LoopLowerContext {
        next: loop_header,
        exit: loop_exit,
    });

    // Lower loop body.
    ctx.enter_var_scope();
    for stmt in loop_stmt.body.iter() {
        lower_statement(ctx, stmt)?;
    }
    ctx.exit_var_scope();

    // Only emit loop-back if the body didn't terminate early (via break/return).
    // If the body terminated, the current block is unreachable and we shouldn't
    // emit drops that reference values defined only in the loop body.
    if !ctx.is_unreachable() {
        // Emit drops before looping back.
        ctx.emit_loop_body_end_drops(stmt_idx);

        // Loop back to header.
        ctx.finish_block(Terminator::Goto {
            target: loop_header,
            args: Vec::new(),
        });
    }

    // Pop loop context.
    ctx.body.loop_stack.pop();

    // Start loop exit block.
    ctx.start_block(loop_exit);

    Ok(())
}

/// Lower a `set`, plain or compound.
///
/// Everything the statement runs of the program's own code runs first: the
/// value, then the keys of the place's index steps, left to right. Only then
/// is the place reached, through its lookups, which run no code of the
/// program's, so nothing can move or free what a reference into the place
/// points at before the write goes through it.
fn lower_set<'db>(
    ctx: &mut LowerCtx<'db>,
    set_stmt: &ast::StmtSet<'db>,
) -> Result<(), LowerError> {
    let place = &set_stmt.target;
    let value_expr = set_stmt.value;

    if set_stmt.op.is_none() && place.steps.is_empty() {
        let root_name_str = place.root.text(ctx.db).S();
        if is_self_assignment(ctx, &root_name_str, ctx.expr(value_expr)) {
            return Ok(());
        }
    }

    // A compound assignment's value is an operand, which it borrows. A plain
    // one's is owned until the write takes it; until then it's a temporary,
    // which a failed lookup on the way to the place drops.
    let expr_temp_mark = ctx.expr_temps_mark();
    let value = match set_stmt.op {
        Some(_) => {
            let later_writes = place.steps.iter().any(|s| match s {
                ast::PlaceStep::Index(idx) => crate::expr::writes_back(ctx, ctx.expr(idx.index)),
                _ => false,
            });
            crate::expr::lower_operand_now(ctx, ctx.expr(value_expr), later_writes)?
        }
        None => {
            let value_id = lower_expression(ctx, ctx.expr(value_expr))?;
            ctx.record_expr_temp(value_id, ctx.expr_type(ctx.expr(value_expr)));
            Operand::Value(value_id)
        }
    };
    // A root an earlier unit bound and did not compile is missing, and the
    // `set` is where it is written; a key's own missing name is already at
    // its expression.
    let at_set = |error: LowerError| error.at(|| crate::WrittenAt::Set(set_stmt.local_index));
    let keys = lower_place_keys(ctx, place).map_err(at_set)?;

    let written = if let Some(op) = set_stmt.op {
        let aliased = place_root(ctx, ctx.expr(value_expr)) == Some(place.root.text(ctx.db).as_ref());
        lower_set_compound(ctx, place, &keys, op, value, aliased, expr_temp_mark)
    } else if place.steps.is_empty() {
        lower_set_simple(ctx, place, value)
    } else if place_contains_index(place) {
        lower_set_indexed(ctx, place, &keys, value)
    } else {
        lower_set_field_path(ctx, place, value)
    };
    written.map_err(at_set)?;
    // A key looked up through `[k]?` or `[k]!` is only borrowed, and is a
    // temporary to drop once the write is done. The early return drops it on
    // its own way out.
    ctx.emit_expr_temp_drops();
    Ok(())
}

/// Hand a plain `set`'s value to the write that takes it.
fn take_value(ctx: &mut LowerCtx, value: Operand) -> Operand {
    let Operand::Value(id) = value else {
        unreachable!("a plain set's value is lowered as a value");
    };
    ctx.forget_expr_temp(id);
    value
}

/// Lower simple variable assignment: `set x = v`.
fn lower_set_simple<'db>(
    ctx: &mut LowerCtx<'db>,
    place: &ast::Place<'db>,
    value: Operand,
) -> Result<(), LowerError> {
    let root_name_str = place.root.text(ctx.db).S();
    let value = take_value(ctx, value);
    let Operand::Value(value_id) = value else { unreachable!() };
    match ctx.lookup_var(&root_name_str) {
        Some(Operand::Slot(slot)) => {
            store_slot(ctx, slot, value_id);
            Ok(())
        }
        Some(Operand::Param(param)) => {
            let mode = ctx.param_mode(param);
            if mode == Some(ParamMode::Mut) || mode == Some(ParamMode::Out) {
                ctx.emit_param_store(param, value);
                Ok(())
            } else {
                panic!("assignment to immutable param '{}' - typechecker should catch this", root_name_str)
            }
        }
        // A binding an earlier script unit made, assigned inside a block, a
        // loop's body included, which this lowering is for.
        Some(Operand::ExternalSlot { unit, slot }) => {
            store_external_slot(ctx, &root_name_str, unit, slot, value_id);
            Ok(())
        }
        // Bound by an earlier unit that typechecked and did not compile.
        None => Err(LowerError::missing(root_name_str)),
        _ => panic!("assignment to immutable variable '{}' - typechecker should catch this", root_name_str),
    }
}

/// Replace what a binding an earlier script unit made holds with `value_id`,
/// dropping what it held.
pub(crate) fn store_external_slot<'db>(ctx: &mut LowerCtx<'db>, name: &str, unit: u32, slot: SlotId, value_id: ValueId) {
    let is_copy = ctx.external_slot_type(name).map(|t| t.is_copy()).unwrap_or(false);
    if is_copy {
        ctx.emit_slot_store_copy(SlotDest::External { unit, slot }, Operand::Value(value_id));
    } else {
        ctx.emit(Instruction::DropTracked { operand: Operand::ExternalSlot { unit, slot } });
        ctx.emit_slot_store_move(SlotDest::External { unit, slot }, Operand::Value(value_id));
    }
}

/// Replace what a local slot holds with `value_id`, dropping what it held.
///
/// A tracked slot asks its tracking byte whether it holds something. A
/// precise one holds something unless ownership analysis found this `set`
/// writing over a moved value.
fn store_slot<'db>(ctx: &mut LowerCtx<'db>, slot: SlotId, value_id: ValueId) {
    let is_copy = ctx.slot_type(slot).expect("slot must have a type").is_copy();
    if !is_copy {
        let operand = Operand::Slot(slot);
        if ctx.is_operand_tracked(operand) {
            ctx.emit(Instruction::DropTracked { operand });
        } else if !ctx.set_is_over_moved() {
            ctx.emit(Instruction::Drop { operand });
        }
    }
    if is_copy {
        ctx.emit_slot_store_copy(SlotDest::Local(slot), Operand::Value(value_id));
    } else {
        ctx.emit_slot_store_move(SlotDest::Local(slot), Operand::Value(value_id));
    }
}

/// The binding a place expression is rooted at, if it is one.
fn place_root<'db>(ctx: &LowerCtx<'db>, expr: ExprFun<'db>) -> Option<&'db str> {
    match expr.kind() {
        ExprFunKind::Place(place) => Some(place.root.text(ctx.db).as_ref()),
        _ => None,
    }
}

/// Lower a compound assignment: `set x += v`, `set xs[i]!.n +!= v`.
///
/// One instruction updates the place in place, once it has been reached. A
/// dynamic type's arithmetic is the runtime's, by its descriptor, so for one
/// the operator's result is stored back instead.
///
/// So is an `int`'s whose value is `aliased`, rooted where the place is, as
/// in `set x += x`: an update in place hands the runtime the place to change
/// and the value to read, and those must not overlap. A copy value is read
/// before the place is written, so it can be both.
fn lower_set_compound<'db>(
    ctx: &mut LowerCtx<'db>,
    place: &ast::Place<'db>,
    keys: &[Operand],
    op: ast::BinOp,
    rhs: Operand,
    aliased: bool,
    expr_temp_mark: usize,
) -> Result<(), LowerError> {
    let target = navigate_place(ctx, place, keys, place.steps.len())?;
    let ty = operand_type(ctx, &target);
    // A place whose type only a descriptor says is updated by the operator
    // and a store; an update in place is for a type whose operation the
    // backend can emit. A duration's arithmetic is lowered to its fields',
    // and stored back the same way.
    if !ty.is_dynamic() && !(aliased && !ty.is_copy()) && ty.temporal_kind().is_none() {
        return crate::expr::lower_op_assign(ctx, op, target, rhs, &ty, expr_temp_mark);
    }
    let result = crate::expr::lower_binop_operands(ctx, op, target, rhs, ty.C(), expr_temp_mark)?;
    match target {
        Operand::Slot(slot) => store_slot(ctx, slot, result),
        Operand::Param(param) => ctx.emit_param_store(param, Operand::Value(result)),
        Operand::ExternalSlot { unit, slot } => {
            if !ty.is_copy() {
                ctx.emit(Instruction::DropTracked { operand: target });
                ctx.emit_slot_store_move(SlotDest::External { unit, slot }, Operand::Value(result));
            } else {
                ctx.emit_slot_store_copy(SlotDest::External { unit, slot }, Operand::Value(result));
            }
        }
        Operand::ValueRef(_) => {
            ctx.emit_ref_store(target, Operand::Value(result));
        }
        other => panic!("compound assignment to {other:?}, which is not a place"),
    }
    Ok(())
}

/// Lower set with index steps: `set a[i] = v`, `set a[i]? = v`, etc.
fn lower_set_indexed<'db>(
    ctx: &mut LowerCtx<'db>,
    place: &ast::Place<'db>,
    keys: &[Operand],
    value: Operand,
) -> Result<(), LowerError> {
    let last_step = place.steps.last().X();
    if let ast::PlaceStep::Index(idx) = last_step {
        let base_op = navigate_place(ctx, place, keys, place.steps.len() - 1)?;
        let key_op = *keys.last().expect("an index step has a key");
        if idx.error_mode.is_none() {
            // Bare index (upsert) for maps, which takes the key as well.
            let key_op = take_value(ctx, key_op);
            let value = take_value(ctx, value);
            ctx.emit(Instruction::MapUpsert { map: base_op, key: key_op, value });
        } else {
            // Fallible index: set a[i]? = v / set a[i]! = v. The write checks
            // the index itself and takes the value whether or not it lands, so
            // the early return has nothing of the value's to drop.
            let error_mode = idx.error_mode.X();
            let base_type = super::expr::operand_type(ctx, &base_op);
            let value = take_value(ctx, value);
            let is_valid = ctx.fresh_value(IrType::Bool);
            match &base_type {
                IrType::Map(_, _) => {
                    ctx.emit(Instruction::MapSetValue { is_valid, map: base_op, key: key_op, value });
                }
                IrType::Tensor(_, _) => {
                    ctx.emit(Instruction::TensorSet { is_valid, tensor: base_op, index: key_op, value });
                }
                _ => {
                    ctx.emit(Instruction::ListSet { is_valid, list: base_op, index: key_op, value });
                }
            }
            emit_index_failure_branch(ctx, is_valid, &base_type, error_mode, true);
        }
    } else {
        // Last step is a field, but chain contains index -- use ref-based approach.
        let ref_op = navigate_place(ctx, place, keys, place.steps.len())?;
        let value = take_value(ctx, value);
        ctx.emit_ref_store(ref_op, value);
    }
    Ok(())
}

/// Lower set with pure field projections: `set x.a.b = v`.
fn lower_set_field_path<'db>(
    ctx: &mut LowerCtx<'db>,
    place: &ast::Place<'db>,
    value: Operand,
) -> Result<(), LowerError> {
    let root_name_str = place.root.text(ctx.db).S();
    let field_path = collect_field_path_from_place(ctx, place)?;
    let value = take_value(ctx, value);
    match ctx.lookup_var(&root_name_str) {
        Some(Operand::Slot(slot)) => {
            ctx.emit_set_field(SlotDest::Local(slot), field_path, value);
            Ok(())
        }
        // An earlier unit's `var`, set in a block of a script unit, which the
        // script's own lowering of a top-level `set` handles alike.
        Some(Operand::ExternalSlot { unit, slot }) => {
            ctx.emit_set_field(SlotDest::External { unit, slot }, field_path, value);
            Ok(())
        }
        Some(Operand::Param(param)) => {
            let mode = ctx.param_mode(param);
            if mode == Some(ParamMode::Mut) || mode == Some(ParamMode::Out) {
                ctx.emit_param_set_field(param, field_path, value);
                Ok(())
            } else {
                panic!("assignment to field of immutable param '{}' - typechecker should catch this", root_name_str)
            }
        }
        _ => panic!("assignment to field of immutable variable '{}' - typechecker should catch this", root_name_str),
    }
}

/// Emit the validity check and early-return scaffolding for a fallible index
/// that takes a reference: a read, or a step through an element to a field.
///
/// Emits ListBoundsCheck, TensorBoundsCheck or MapContainsKey by collection
/// type, branches on the result, emits an early-return block, and starts the
/// continue block. A write to the element itself checks as it writes instead.
/// `set_target` says the index is a step of a `set`'s place, whose early return
/// drops by the statement's own schedule.
pub(crate) fn emit_fallible_index_check(
    ctx: &mut LowerCtx,
    collection_op: Operand,
    collection_type: &IrType,
    key_op: Operand,
    error_mode: ast::IndexErrorMode,
    set_target: bool,
) -> Result<(), LowerError> {
    let is_valid = ctx.fresh_value(IrType::Bool);
    match collection_type {
        IrType::Map(_, _) => {
            ctx.emit(Instruction::MapContainsKey {
                is_valid,
                map: collection_op,
                key: key_op,
            });
        }
        IrType::Tensor(_, _) => {
            ctx.emit(Instruction::TensorBoundsCheck {
                is_valid,
                tensor: collection_op,
                index: key_op,
            });
        }
        _ => {
            ctx.emit(Instruction::ListBoundsCheck {
                is_valid,
                list: collection_op,
                index: key_op,
            });
        }
    }
    emit_index_failure_branch(ctx, is_valid, collection_type, error_mode, set_target);
    Ok(())
}

/// Branch on `is_valid`, returning early with none or an error where it is
/// false, and go on in a fresh block where it is true.
fn emit_index_failure_branch(
    ctx: &mut LowerCtx,
    is_valid: ValueId,
    collection_type: &IrType,
    error_mode: ast::IndexErrorMode,
    set_target: bool,
) {
    let early_return_block = ctx.fresh_block();
    let continue_block = ctx.fresh_block();
    ctx.finish_block(Terminator::Branch {
        cond: Operand::Value(is_valid),
        then_block: continue_block,
        then_args: Vec::new(),
        else_block: early_return_block,
        else_args: Vec::new(),
    });

    ctx.start_block(early_return_block);
    match error_mode {
        ast::IndexErrorMode::Option => ctx.emit_early_return_none(set_target),
        ast::IndexErrorMode::Result => {
            let msg = match collection_type {
                IrType::Map(_, _) => "key not found",
                _ => "index out of bounds",
            };
            ctx.emit_early_return_err_message(msg, set_target)
        }
    }

    ctx.start_block(continue_block);
}

/// Emit a reference to a collection element (list element or map value).
///
/// Returns the ValueId of the reference.
pub(crate) fn emit_collection_element_ref(
    ctx: &mut LowerCtx,
    collection_op: Operand,
    collection_type: &IrType,
    key_op: Operand,
) -> ValueId {
    match collection_type {
        IrType::Map(_, v) => {
            let value_type = v.as_ref().C();
            let dest = ctx.fresh_value(IrType::Ref(Box::new(value_type)));
            ctx.emit(Instruction::MapValueRef {
                dest,
                map: collection_op,
                key: key_op,
            });
            dest
        }
        IrType::Tensor(elem, rank) => {
            let inner_type = if *rank > 1 {
                IrType::Tensor(elem.C(), rank - 1)
            } else {
                elem.as_ref().C()
            };
            let dest = ctx.fresh_value(IrType::Ref(Box::new(inner_type)));
            ctx.emit(Instruction::TensorIndexRef {
                dest,
                tensor: collection_op,
                index: key_op,
            });
            dest
        }
        _ => {
            let elem_type = match collection_type {
                IrType::List(e) => e.as_ref().C(),
                _ => panic!("index on non-list/map/tensor type {:?}", collection_type),
            };
            let dest = ctx.fresh_value(IrType::Ref(Box::new(elem_type)));
            ctx.emit(Instruction::ListElementRef {
                dest,
                list: collection_op,
                index: key_op,
            });
            dest
        }
    }
}

/// Evaluate the keys of a place's index steps, left to right.
///
/// A key looked up with `?` or `!` is borrowed, but read now if it is a copy
/// and a later key may write back to it (`read_copy_now`). The one a bare
/// index inserts is owned, and a temporary until the upsert takes it.
fn lower_place_keys<'db>(
    ctx: &mut LowerCtx<'db>,
    place: &ast::Place<'db>,
) -> Result<Vec<Operand>, LowerError> {
    let indexes: Vec<_> = place
        .steps
        .iter()
        .filter_map(|step| match step {
            ast::PlaceStep::Index(idx) => Some(idx),
            _ => None,
        })
        .collect();
    let mut keys = Vec::new();
    for (i, idx) in indexes.iter().enumerate() {
        let key = match idx.error_mode {
            Some(_) => {
                let later_writes = indexes[i + 1..].iter().any(|later| crate::expr::writes_back(ctx, ctx.expr(later.index)));
                crate::expr::lower_operand_now(ctx, ctx.expr(idx.index), later_writes)?
            }
            None => {
                let key_id = lower_expression(ctx, ctx.expr(idx.index))?;
                ctx.record_expr_temp(key_id, ctx.expr_type(ctx.expr(idx.index)));
                Operand::Value(key_id)
            }
        };
        keys.push(key);
    }
    Ok(keys)
}

/// Reach a location `step_count` steps into a place, with its keys already
/// evaluated.
///
/// Each index is checked, returning early if it fails, and each step takes a
/// reference, GetFieldRef or ListElementRef and the like, giving a ValueRef.
/// For the root alone it's the slot or parameter. None of this runs the
/// program's code.
fn navigate_place<'db>(
    ctx: &mut LowerCtx<'db>,
    place: &ast::Place<'db>,
    keys: &[Operand],
    step_count: usize,
) -> Result<Operand, LowerError> {
    let root_name_str = place.root.text(ctx.db).S();
    // Not found, it is bound by an earlier unit that typechecked and did not
    // compile.
    let mut current_op = ctx.lookup_var(&root_name_str)
        .ok_or_else(|| LowerError::missing(&root_name_str))?;

    let mut keys = keys.iter();
    for step in &place.steps[..step_count] {
        match step {
            ast::PlaceStep::Field(field) => {
                let base_type = operand_type(ctx, &current_op);
                let field_index = match field {
                    ast::FieldSelector::Index(idx) => *idx,
                    ast::FieldSelector::Name(name) => {
                        let name_str = name.text(ctx.db);
                        let IrType::Struct(fields) = &base_type else {
                            panic!("named field on non-struct type {:?} - typechecker should catch this", base_type);
                        };
                        fields.iter().position(|(n, _)| n == name_str)
                            .unwrap_or_else(|| panic!("field '{}' not found in struct - typechecker should catch this", name_str)) as u32
                    }
                };
                let field_type = field_type_from_base(&base_type, field_index);
                let dest = ctx.fresh_value(IrType::Ref(Box::new(field_type)));
                ctx.emit(Instruction::GetFieldRef {
                    dest,
                    src: current_op,
                    field_index,
                });
                current_op = Operand::ValueRef(dest);
            }
            ast::PlaceStep::Index(idx) => {
                let error_mode = idx.error_mode
                    .expect("bare index (upsert) cannot appear in intermediate set target position");
                let base_type = super::expr::operand_type(ctx, &current_op);
                let key_op = *keys.next().expect("a key for every index step");
                emit_fallible_index_check(ctx, current_op, &base_type, key_op, error_mode, true)?;
                let dest = emit_collection_element_ref(ctx, current_op, &base_type, key_op);
                current_op = Operand::ValueRef(dest);
            }
        }
    }

    Ok(current_op)
}

/// Check if a place contains an index step.
fn place_contains_index(place: &ast::Place) -> bool {
    place.steps.iter().any(|s| matches!(s, ast::PlaceStep::Index(_)))
}

/// Collect the field path from a place with only field steps.
///
/// Returns the field indices from root to target.
pub(super) fn collect_field_path_from_place<'db>(
    ctx: &LowerCtx<'db>,
    place: &ast::Place<'db>,
) -> Result<Vec<u32>, LowerError> {
    let root_name_str = place.root.text(ctx.db).S();
    // Not found, it is bound by an earlier unit that typechecked and did not
    // compile.
    let root_type = ctx.var_type_by_name(&root_name_str)
        .ok_or_else(|| LowerError::missing(&root_name_str))?;

    let mut path = Vec::new();
    let mut current_type = root_type.C();

    for step in &place.steps {
        let ast::PlaceStep::Field(selector) = step else {
            panic!("collect_field_path_from_place called on place with index step");
        };
        match selector {
            ast::FieldSelector::Index(idx) => {
                let IrType::Tuple(fields) = &current_type else {
                    panic!("tuple index on non-tuple type {:?} - typechecker should catch this", current_type);
                };
                if (*idx as usize) >= fields.len() {
                    panic!("tuple index {} out of bounds (tuple has {} fields) - typechecker should catch this", idx, fields.len());
                }
                current_type = fields[*idx as usize].C();
                path.push(*idx);
            }
            ast::FieldSelector::Name(name) => {
                let name_str = name.text(ctx.db);
                let IrType::Struct(fields) = &current_type else {
                    panic!("field access on non-struct type {:?} - typechecker should catch this", current_type);
                };
                let field_idx = fields.iter()
                    .position(|(n, _)| n == name_str)
                    .unwrap_or_else(|| panic!("field '{}' not found in struct - typechecker should catch this", name_str));
                current_type = fields[field_idx].1.C();
                path.push(field_idx as u32);
            }
        }
    }

    Ok(path)
}

/// Lower a match statement.
///
/// Compiles enum match to a switch on the discriminant:
/// 1. Lower input expression
/// 2. Extract discriminant
/// 3. Emit a single Switch terminator dispatching to arm blocks
/// 4. In each arm: extract payload (for term cases), lower body, emit drops
pub fn lower_match<'db>(
    ctx: &mut LowerCtx<'db>,
    match_stmt: &ast::StmtMatch<'db>,
    stmt_idx: usize,
) -> Result<(), LowerError> {
    // Lower the input expression.
    let input_id = lower_expression(ctx, ctx.expr(match_stmt.input))?;
    let input_type = ctx.expr_type(ctx.expr(match_stmt.input));

    let variants = match &input_type {
        IrType::Enum(v) => v,
        _ => panic!("match input must be Enum type, got: {:?}", input_type),
    };

    // Extract discriminant (borrows input, does not consume).
    let disc_id = ctx.fresh_value(IrType::U32);
    ctx.emit(Instruction::EnumDiscriminant {
        dest: disc_id,
        src: Operand::Value(input_id),
    });

    let merge_block = ctx.fresh_block();

    // Build case arm blocks.
    let num_cases = match_stmt.cases.len();
    let has_default = match_stmt.default_body.is_some();

    // Pre-allocate blocks for each arm body.
    let arm_blocks: Vec<_> = (0..num_cases).map(|_| ctx.fresh_block()).collect();
    let default_block = if has_default { Some(ctx.fresh_block()) } else { None };
    let fallthrough = default_block.unwrap_or(merge_block);

    // Build switch cases: (variant_index, arm_block).
    let mut switch_cases = Vec::new();
    for (i, case) in match_stmt.cases.iter().enumerate() {
        let name_str = match &case.kind {
            ast::MatchCaseKind::Atom { name } => name.as_str(ctx.db),
            ast::MatchCaseKind::Term { name, .. } => name.as_str(ctx.db),
        };

        let variant_index = variants.iter()
            .position(|(n, _)| n == name_str)
            .unwrap_or_else(|| panic!("match case '{}' not found in enum", name_str))
            as u32;

        switch_cases.push((variant_index, arm_blocks[i]));
    }

    // Emit a single switch terminator, remembering where it lands so that its
    // default can be aimed somewhere else once the arms are known.
    let switch_block_index = ctx.body.blocks.len();
    ctx.finish_block(Terminator::Switch {
        discriminant: Operand::Value(disc_id),
        cases: switch_cases,
        default: fallthrough,
    });

    // Whether every way out of the match left rather than reaching the end of
    // it, which decides if there is anything after the match to build.
    let mut all_arms_terminated = true;

    // Emit arm body blocks.
    for (i, case) in match_stmt.cases.iter().enumerate() {
        let name_str = match &case.kind {
            ast::MatchCaseKind::Atom { name } => name.as_str(ctx.db),
            ast::MatchCaseKind::Term { name, .. } => name.as_str(ctx.db),
        };

        let variant_index = variants.iter()
            .position(|(n, _)| n == name_str)
            .unwrap_or_else(|| panic!("match case '{}' not found in enum", name_str))
            as u32;

        ctx.start_block(arm_blocks[i]);
        ctx.enter_var_scope();

        // For term cases, extract payload and bind variable.
        if let ast::MatchCaseKind::Term { name: _, binding } = &case.kind {
            let payload_type = variants[variant_index as usize].1.as_ref()
                .unwrap_or_else(|| panic!("term case but variant has no payload type"))
                .C();
            let payload_dest = ctx.fresh_value(payload_type);
            ctx.emit(Instruction::EnumPayload {
                dest: payload_dest,
                src: Operand::Value(input_id),
                variant_index,
            });
            let binding_str = binding.text(ctx.db);
            ctx.bind_var(binding_str, Operand::Value(payload_dest));
            ctx.record_binding_operand(Operand::Value(payload_dest));
        } else {
            // Atom case: drop the input (no payload to extract).
            ctx.emit(Instruction::Drop {
                operand: Operand::Value(input_id),
            });
        }

        // Lower arm body.
        for stmt in &case.body {
            lower_statement(ctx, stmt)?;
        }

        ctx.exit_var_scope();

        // Emit match arm drops and goto merge.
        let arm_terminated = ctx.is_unreachable();
        all_arms_terminated &= arm_terminated;
        if !arm_terminated {
            ctx.emit_match_arm_drops(stmt_idx, i);
            ctx.finish_block(Terminator::Goto { target: merge_block, args: Vec::new() });
        }
    }

    // Handle default arm.
    if let Some(default_body) = &match_stmt.default_body {
        ctx.start_block(default_block.X());

        // Drop the input in default arm.
        ctx.emit(Instruction::Drop {
            operand: Operand::Value(input_id),
        });

        ctx.enter_var_scope();
        for stmt in default_body {
            lower_statement(ctx, stmt)?;
        }
        ctx.exit_var_scope();

        let default_terminated = ctx.is_unreachable();
        all_arms_terminated &= default_terminated;
        if !default_terminated {
            ctx.emit_match_arm_drops(stmt_idx, num_cases);
            ctx.finish_block(Terminator::Goto { target: merge_block, args: Vec::new() });
        }
    }

    // Start the merge block. If every arm left, nothing reaches it, the same
    // way an `if` whose branches both return reaches nothing after it -- and
    // then it is never built, so nothing may be left pointing at it.
    //
    // Without a `case default` the switch's own default points there, for a
    // discriminant none of its cases name. The match covers every variant,
    // which the typechecker sees to, so that edge is dead; it is aimed at an
    // arm instead. Left alone it named a block that did not exist, which
    // renumbering turned into the entry block, and cranelift refused to verify
    // a function that branched to its own entry.
    if all_arms_terminated {
        if !has_default {
            if let Some(&first_arm) = arm_blocks.first() {
                let switch = &mut ctx.body.blocks[switch_block_index].terminator;
                if let Terminator::Switch { default, .. } = switch {
                    *default = first_arm;
                }
            }
        }
        ctx.start_unreachable_block(merge_block);
    } else {
        ctx.start_block(merge_block);
    }
    Ok(())
}


/// Lower a `for`: a walk over a collection with a runtime cursor.
///
/// ```text
///     cursorbegin s_c, coll
///     goto head
/// head:
///     d = cursordone s_c
///     brif d, exit, body
/// body:
///     r = cursorelem s_c                // the element, or a map's key
///     v = cursorvalue s_c               // a map's value
///     i = cursorindex s_c               // indexed form only
///     ...
///     goto next
/// next:                                 // `continue` goes here
///     cursoradvance s_c, coll
///     goto head
/// exit:
/// ```
///
/// Each element binding is a reference made once per iteration, which every
/// use in the body reads through; an index binding is the cursor's position
/// for the iteration. Neither can be assigned.
pub fn lower_for<'db>(
    ctx: &mut LowerCtx<'db>,
    stmt: &ast::StmtFor<'db>,
    stmt_idx: usize,
) -> Result<(), LowerError> {
    use super::context::LoopLowerContext;

    // The collection is a place, borrowed as a `ref` argument is. Its root is
    // a name, so what lowering it leaves behind is the keys of its element
    // steps, built for the lookup: `m["k"]`, `m[key()]`. The reference points
    // into the collection rather than at a key, so they go now, before the
    // walk, rather than having to be let go of on every way out of it.
    let mark = ctx.expr_temps_mark();
    let coll = lower_expression_for_ref(ctx, ctx.expr(stmt.iteratee))?;
    ctx.emit_expr_temp_drops_since(mark);
    let coll = ctx.deref_if_ref(coll);

    let coll_ty = ctx.expr_type(ctx.expr(stmt.iteratee));
    let kind = CursorKind::of(&coll_ty).expect("the typechecker admits only collections to `for`");
    let elem_ty = CursorKind::elem_type(&coll_ty);
    let value_ty = match &coll_ty {
        IrType::Map(_, value) => Some((**value).C()),
        _ => None,
    };
    let indexed = stmt.bindings.len() == 2 && value_ty.is_none();

    let cursor = ctx.fresh_slot(IrType::Cursor(kind));
    ctx.emit(Instruction::CursorBegin { cursor, coll });

    let head = ctx.fresh_block();
    let body = ctx.fresh_block();
    let next = ctx.fresh_block();
    let exit = ctx.fresh_block();

    ctx.finish_block(Terminator::Goto { target: head, args: Vec::new() });
    ctx.start_block(head);
    let done = ctx.fresh_value(IrType::Bool);
    ctx.emit(Instruction::CursorDone { dest: done, cursor });
    ctx.finish_block(Terminator::Branch {
        cond: Operand::Value(done),
        then_block: exit,
        then_args: Vec::new(),
        else_block: body,
        else_args: Vec::new(),
    });

    ctx.start_block(body);
    ctx.body.loop_stack.push(LoopLowerContext { next, exit });
    ctx.enter_var_scope();

    // The bindings, in the order written, which is the order ownership
    // analysis allocated them in.
    let elem = ctx.fresh_value(IrType::Ref(Box::new(elem_ty)));
    ctx.emit(Instruction::CursorElem { dest: elem, cursor });
    let mut operands = Vec::new();
    if indexed {
        let index = ctx.fresh_value(IrType::Index);
        ctx.emit(Instruction::CursorIndex { dest: index, cursor });
        operands.push(Operand::Value(index));
    }
    operands.push(Operand::ValueRef(elem));
    if let Some(value_ty) = value_ty {
        let value = ctx.fresh_value(IrType::Ref(Box::new(value_ty)));
        ctx.emit(Instruction::CursorValue { dest: value, cursor });
        operands.push(Operand::ValueRef(value));
    }
    for (name, operand) in stmt.bindings.iter().zip(operands) {
        ctx.bind_var(name.text(ctx.db), operand);
        ctx.record_binding_operand(operand);
    }

    for body_stmt in stmt.body.iter() {
        lower_statement(ctx, body_stmt)?;
    }
    ctx.exit_var_scope();

    if !ctx.is_unreachable() {
        ctx.emit_loop_body_end_drops(stmt_idx);
        ctx.finish_block(Terminator::Goto { target: next, args: Vec::new() });
    }
    ctx.body.loop_stack.pop();

    ctx.start_block(next);
    ctx.emit(Instruction::CursorAdvance { cursor, coll });
    ctx.finish_block(Terminator::Goto { target: head, args: Vec::new() });

    ctx.start_block(exit);
    Ok(())
}
