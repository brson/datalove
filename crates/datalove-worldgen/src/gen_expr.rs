//! Expression generation using datalit's type-directed generation.

use rmx::prelude::*;
use bct::random::SeededRng;
use datalove_datalit::ast::{TypeHint, TypeHintOption, TypeHintResult};
use datalove_datalit::ast_gen;
use crate::config::{Feature, WorldGenConfig};
use crate::gen_function::MAX_FUEL;
use crate::context::{GenContext, FunctionSig, Param, ParamMode, Variable, is_linear_type, types_match};
use crate::gen_type::{gen_bool_type, gen_u32_type};
use crate::pretty::{pretty_expr, pretty_type_hint};

/// How likely an expression is to read a binding where it could, rather than
/// write a literal: often, so that what a body computes depends on what it was
/// called with and is not all folded at compile time.
const VARIABLE_ODDS: f64 = 0.8;

/// How deep calls may nest inside each other's arguments. A function of
/// enough parameters otherwise makes calls inside calls without end.
const MAX_CALL_DEPTH: usize = 6;

/// Check if a type supports bare arithmetic operators.
///
/// Floats and bigints support bare arithmetic.
/// Float literals need type hints to avoid f32/f64 inference issues.
fn supports_bare_arithmetic(type_hint: TypeHint<'_>) -> bool {
    matches!(type_hint, TypeHint::F32 | TypeHint::F64 | TypeHint::Int)
}

/// The option or result a body may unwrap, given what its function returns.
///
/// A `?` only leaves through a function returning an option and a `!` only
/// through one returning a result, so a binding is only worth having in the
/// matching shape. `gen_let` uses this to declare one now and then, which is
/// what makes the unwrapping reachable at all: left to chance, a binding of
/// the right shape and a function of the right kind rarely met.
pub fn wrapper_worth_binding<'db>(
    return_type: &Option<TypeHint<'db>>,
    inner: TypeHint<'db>,
) -> Option<TypeHint<'db>> {
    match overflow_form(return_type)? {
        "?" => Some(TypeHint::Option(TypeHintOption { inner_type: Box::new(inner) })),
        _ => Some(TypeHint::Result(TypeHintResult { inner_type: Box::new(inner) })),
    }
}

/// Whether an integer literal can be written under a hint of this type.
pub fn is_integer_type(type_hint: &TypeHint<'_>) -> bool {
    is_fixed_int(type_hint) || matches!(type_hint, TypeHint::Int)
}

/// Whether a type is one of the ten fixed-width integers.
pub(crate) fn is_fixed_int(type_hint: &TypeHint<'_>) -> bool {
    matches!(
        type_hint,
        TypeHint::U8 | TypeHint::I8 | TypeHint::U16 | TypeHint::I16
            | TypeHint::U32 | TypeHint::I32 | TypeHint::U64 | TypeHint::I64
            | TypeHint::Index | TypeHint::Offset
    )
}

/// Whether a type is `duration`, which has the checked and optional `+` and
/// `-` and negations, as a fixed integer does, and no other arithmetic.
fn is_duration(type_hint: &TypeHint<'_>) -> bool {
    matches!(type_hint, TypeHint::Temporal(datalove_datalit::ast::TemporalKind::Duration))
}

/// Whether a fixed-width integer is signed, which unary `-!` and `-?` need.
fn is_signed_fixed_int(type_hint: &TypeHint<'_>) -> bool {
    matches!(
        type_hint,
        TypeHint::I8 | TypeHint::I16 | TypeHint::I32 | TypeHint::I64 | TypeHint::Offset
    )
}

/// Which of the two overflow-handling forms a body may write, if either.
///
/// A fixed integer has no bare arithmetic. What it has is checked -- `+!`,
/// which early-returns an error where it overflows -- and optional -- `+?`,
/// which early-returns `none`. Each is an early return of its own shape, so
/// which one is available is decided by what the function it sits in returns.
/// A script's top level is taken to return nothing, so neither is there,
/// unless [`Feature::FallibleScript`] has it return `!()`.
pub fn early_return_mark(return_type: &Option<TypeHint<'_>>) -> Option<&'static str> {
    overflow_form(return_type)
}

fn overflow_form(return_type: &Option<TypeHint<'_>>) -> Option<&'static str> {
    match return_type {
        Some(TypeHint::Result(_)) => Some("!"),
        Some(TypeHint::Option(_)) => Some("?"),
        _ => Option::None,
    }
}

/// Check if a type supports unary negation.
///
/// Only floats and bigints support bare unary `-`.
/// Fixed ints do NOT support unary negation (use `-?` or `-!` instead).
fn supports_unary_negation(type_hint: &TypeHint<'_>) -> bool {
    matches!(type_hint, TypeHint::F32 | TypeHint::F64 | TypeHint::Int)
}

/// Generate an expression matching the given type.
///
/// May be a literal, variable reference, function call, or arithmetic expression.
/// When a variable is used it gets marked as consumed because ownership
/// is transferred (moved).
pub fn gen_expr<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    type_hint: TypeHint<'db>,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
) -> String {
    // What could stand here, each rolled for on its own.
    let has_matching_vars = !ctx.variables_of_type(db, type_hint.C()).is_empty();
    let can_use_var = has_matching_vars && rng.random_bool(VARIABLE_ODDS);

    // Clone the matching functions to avoid borrow issues.
    let type_hint_for_filter = type_hint.C();
    let matching_fns: Vec<FunctionSig<'db>> = ctx.callable_functions()
        .filter(|f| {
            if let Some(ret_type) = &f.return_type {
                types_match(db, ret_type.C(), type_hint_for_filter.C())
            } else {
                false
            }
        })
        // And whose parameters this body can supply. A `ref`, a `mut` or an
        // `out` wants a binding the caller already has.
        .filter(|f| can_call(db, f, ctx))
        .cloned()
        .collect();
    let can_call_fn = !matching_fns.is_empty()
        && ctx.call_depth < MAX_CALL_DEPTH
        && config.check_probability(rng, config.function_call_probability);

    let can_arith = supports_bare_arithmetic(type_hint.C())
        && config.check_probability(rng, config.arithmetic_probability);

    // A fixed integer has no bare arithmetic. What it has is the checked kind
    // and the optional kind, each of which early-returns through the enclosing
    // function, so which one is available -- if either -- is decided by what
    // that function returns. A duration has the same, for `+` and `-`.
    let overflow_mark = if (is_fixed_int(&type_hint) || is_duration(&type_hint))
        && config.check_probability(rng, config.arithmetic_probability)
    {
        overflow_form(&ctx.return_type)
    } else {
        Option::None
    };

    // And the wrapping and saturating kinds, which cannot fail and so are
    // open to any body.
    let wrap_sat = config.has(Feature::WrapSat)
        && is_fixed_int(&type_hint)
        && config.check_probability(rng, config.arithmetic_probability);

    // A field of a struct or a tuple already in scope. Only a copy field can
    // be projected -- taking a heap one out would move it, and the typechecker
    // says so -- which is the whole of the rule.
    let projections = if is_linear_type(&type_hint) {
        Vec::new()
    } else {
        projection_candidates(db, &type_hint, ctx)
    };

    // And the same off a call, which is a different thing: `v.a` is a place
    // and a step from it, while `f().0` reads one field out of a value the
    // call made and nobody keeps. Only the second is a `FieldProj`.
    //
    // Which function and which field are settled here; the call itself is not
    // written unless this choice is taken. Writing it here would mean every
    // expression generated a call whose arguments are expressions, which is
    // not a recursion that stops.
    let call_projections: Vec<(FunctionSig<'db>, String)> = if is_linear_type(&type_hint) {
        Vec::new()
    } else {
        ctx.callable_functions()
            .filter(|f| can_call(db, f, ctx))
            .filter_map(|f| {
                let fields = fields_of(db, f.return_type.as_ref()?, &type_hint);
                fields.first().map(|field| (f.C(), field.C()))
            })
            .collect()
    };

    // An element of a collection already in scope, by the same copy rule, and
    // the same early return as the overflow arithmetic: `l[i]?` leaves through
    // the function's return where the index is out of bounds.
    //
    // What decides the mark here is only what the function returns -- unlike
    // the arithmetic above, which also wants a fixed integer.
    let early_return_mark = overflow_form(&ctx.return_type);
    let index_candidates = match (is_linear_type(&type_hint), early_return_mark) {
        (false, Some(_)) => index_candidates(db, &type_hint, ctx),
        _ => Vec::new(),
    };

    // Something in scope that has to be unwrapped to get at what is inside it,
    // which early-returns through the function the same way. `v?` moves out of
    // `v`, so whatever is picked is consumed.
    let unwrappable = match early_return_mark {
        Some(mark) => unwrap_candidates(db, &type_hint, mark, ctx),
        Option::None => Vec::new(),
    };

    // A const of the wanted type, which is never consumed: a const is borrowed
    // wherever it is named, so one of a linear type is cloned out with `@`
    // (moving it is O016), and one of a copy type is copied as any other value
    // of it is.
    let consts: Vec<String> = ctx
        .consts
        .iter()
        .filter(|c| types_match(db, c.type_hint.C(), type_hint.C()))
        .map(|c| c.name.C())
        .collect();

    enum Choice {
        Variable,
        Call,
        Arithmetic,
        OverflowArithmetic,
        WrapSatArithmetic,
        Const,
        Projection,
        CallProjection,
        Index,
        Unwrap,
    }

    let mut choices = Vec::new();
    if can_use_var { choices.push(Choice::Variable); }
    if can_call_fn { choices.push(Choice::Call); }
    if can_arith { choices.push(Choice::Arithmetic); }
    if overflow_mark.is_some() { choices.push(Choice::OverflowArithmetic); }
    if wrap_sat { choices.push(Choice::WrapSatArithmetic); }
    if !consts.is_empty() && config.check_probability(rng, config.const_probability) {
        choices.push(Choice::Const);
    }
    if !projections.is_empty() && config.check_probability(rng, config.projection_probability) {
        choices.push(Choice::Projection);
    }
    if !call_projections.is_empty() && config.check_probability(rng, config.projection_probability)
        && ctx.call_depth < MAX_CALL_DEPTH
    {
        choices.push(Choice::CallProjection);
    }
    if !index_candidates.is_empty() && config.check_probability(rng, config.projection_probability) {
        choices.push(Choice::Index);
    }
    if !unwrappable.is_empty() && config.check_probability(rng, config.projection_probability) {
        choices.push(Choice::Unwrap);
    }

    if choices.is_empty() {
        return gen_literal(db, rng, type_hint, config);
    }

    match choices.remove(rng.random_range(0..choices.len())) {
        Choice::Variable => {
            let matching_vars = ctx.variables_of_type(db, type_hint.C());
            if matching_vars.is_empty() {
                return gen_literal(db, rng, type_hint, config);
            }
            let var_name = matching_vars[rng.random_range(0..matching_vars.len())].name.C();
            // A copy is not a move.
            if is_linear_type(&type_hint) {
                ctx.consume_variable(&var_name);
            }
            var_name
        }
        Choice::Call => {
            let func = &matching_fns[rng.random_range(0..matching_fns.len())];
            gen_function_call(db, rng, func, config, ctx)
        }
        Choice::Arithmetic => gen_arithmetic_expr(db, rng, type_hint, config, ctx),
        Choice::OverflowArithmetic => {
            let mark = overflow_mark.expect("a choice only offered when there is a mark");
            gen_overflow_arith_expr(db, rng, type_hint, mark, config, ctx)
        }
        Choice::WrapSatArithmetic => {
            let mark = ["%", "|"][rng.random_range(0..2)];
            gen_wrap_sat_arith_expr(db, rng, type_hint, mark, config, ctx)
        }
        Choice::Const => {
            let name = &consts[rng.random_range(0..consts.len())];
            if is_linear_type(&type_hint) { format!("{}@", name) } else { name.C() }
        }
        Choice::Projection => {
            projections[rng.random_range(0..projections.len())].C()
        }
        Choice::CallProjection => {
            let (func, field) =
                call_projections[rng.random_range(0..call_projections.len())].C();
            let call = gen_function_call(db, rng, &func, config, ctx);
            format!("{}.{}", call, field)
        }
        Choice::Index => {
            let mark = early_return_mark.expect("a choice only offered when there is a mark");
            let (container, key) =
                index_candidates[rng.random_range(0..index_candidates.len())].C();
            format!("{}[{}]{}", container, key, mark)
        }
        Choice::Unwrap => {
            let mark = early_return_mark.expect("a choice only offered when there is a mark");
            let name = unwrappable[rng.random_range(0..unwrappable.len())].C();
            ctx.consume_variable(&name);
            format!("{}{}", name, mark)
        }
    }
}

/// Every binding in scope that `?` or `!` would take the wanted type out of.
///
/// Which of the two is decided by what the enclosing function returns, and it
/// has to be the matching one: `?` unwraps an option and leaves through a
/// `none`, `!` unwraps a result and leaves through an error.
fn unwrap_candidates<'db>(
    db: &'db dyn salsa::Database,
    wanted: &TypeHint<'db>,
    mark: &str,
    ctx: &GenContext<'db>,
) -> Vec<String> {
    ctx.variables
        .iter()
        .filter(|v| !ctx.is_consumed(&v.name) && !ctx.is_loop_protected(&v.name))
        .filter_map(|v| match (&v.type_hint, mark) {
            (TypeHint::Option(o), "?") => Some((v.name.C(), (*o.inner_type).C())),
            (TypeHint::Result(r), "!") => Some((v.name.C(), (*r.inner_type).C())),
            _ => Option::None,
        })
        .filter(|(_, inner)| types_match(db, inner.C(), wanted.C()))
        .map(|(name, _)| name)
        .collect()
}

/// Every `v.field` in scope that has the wanted type.
///
/// Written out rather than picked from, because whether a field has the type
/// wanted is only known by looking at every field of every struct and tuple in
/// reach, and there are few enough of each that listing them is the clearest
/// way to say it.
fn projection_candidates<'db>(
    db: &'db dyn salsa::Database,
    wanted: &TypeHint<'db>,
    ctx: &GenContext<'db>,
) -> Vec<String> {
    let mut found = Vec::new();

    for var in ctx.variables.iter().filter(|v| !ctx.is_consumed(&v.name)) {
        match &var.type_hint {
            TypeHint::AnonTuple(t) => {
                for (i, field) in t.fields.iter().enumerate() {
                    if types_match(db, field.C(), wanted.C()) {
                        found.push(format!("{}.{}", var.name, i));
                    }
                }
            }
            TypeHint::AnonStruct(t) => {
                for field in t.fields.iter() {
                    if types_match(db, (*field.type_hint).C(), wanted.C()) {
                        found.push(format!("{}.{}", var.name, field.name.text(db)));
                    }
                }
            }
            _ => {}
        }
    }
    found
}

/// The fields of a tuple or a struct that have the wanted type, by selector.
pub fn fields_of<'db>(
    db: &'db dyn salsa::Database,
    holder: &TypeHint<'db>,
    wanted: &TypeHint<'db>,
) -> Vec<String> {
    match holder {
        TypeHint::AnonTuple(t) => t
            .fields
            .iter()
            .enumerate()
            .filter(|(_, field)| types_match(db, (*field).C(), wanted.C()))
            .map(|(i, _)| i.S())
            .collect(),
        TypeHint::AnonStruct(t) => t
            .fields
            .iter()
            .filter(|field| types_match(db, (*field.type_hint).C(), wanted.C()))
            .map(|field| field.name.text(db).S())
            .collect(),
        _ => Vec::new(),
    }
}

/// Every collection in scope holding the wanted type, with something to look
/// it up by.
///
/// A list and a tensor are indexed by an `index`, which may be past the end --
/// that is the point of the early return. A map is indexed by a key, and this
/// only offers one where the key is an integer, because the key has to be
/// written here and a literal is the only thing that can be written without a
/// generator to hand. Writing `: bool / 0` for a map keyed by `bool` is what
/// the first version of this did, and an integer under a hint that is not an
/// integer type used to bring the typechecker down.
fn index_candidates<'db>(
    db: &'db dyn salsa::Database,
    wanted: &TypeHint<'db>,
    ctx: &GenContext<'db>,
) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for var in ctx.variables.iter().filter(|v| !ctx.is_consumed(&v.name)) {
        let (element, key) = match &var.type_hint {
            TypeHint::List(t) => ((*t.element_type).C(), Option::None),
            // Only a rank-1 tensor, whose index gives an element. Indexing a
            // tensor of higher rank gives a sub-tensor view of one rank less,
            // which is not the element type and is not a copy type either.
            TypeHint::Tensor(t) if t.rank == 1 => ((*t.element_type).C(), Option::None),
            TypeHint::Map(t) => ((*t.value_type).C(), Some((*t.key_type).C())),
            _ => continue,
        };
        if !types_match(db, element, wanted.C()) {
            continue;
        }
        match key {
            // An index past the end is as interesting as one inside it.
            Option::None => found.push((var.name.C(), ": index / 0".S())),
            Some(key_ty) if is_integer_type(&key_ty) => {
                let written = pretty_type_hint(db, key_ty.C());
                found.push((var.name.C(), format!(": {} / 0", written)));
            }
            Some(_) => {}
        }
    }
    found
}

/// Generate an arithmetic expression (binary or unary).
///
/// Supports floats (f32, f64) and bigints (int).
/// Division only works for floats; bigints must use /! or /?.
/// Unary negation works for floats and bigints.
///
/// For bigints, may use existing variables as operands since operators
/// use ref semantics (borrow, not move).
fn gen_arithmetic_expr<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    type_hint: TypeHint<'db>,
    config: &WorldGenConfig,
    ctx: &GenContext<'db>,
) -> String {
    let is_float = matches!(type_hint, TypeHint::F32 | TypeHint::F64);
    let is_bigint = matches!(type_hint, TypeHint::Int);

    // 20% chance to generate unary negation instead of binary op.
    if supports_unary_negation(&type_hint) && rng.random_bool(0.2) {
        return gen_unary_negation(db, rng, type_hint, config, ctx);
    }

    // Floats support all four operators; bigints don't support bare /.
    let ops: &[&str] = if is_float {
        &["+", "-", "*", "/"]
    } else {
        &["+", "-", "*"]
    };
    let op = ops[rng.random_range(0..ops.len())];

    let lhs = gen_arith_operand(db, rng, type_hint.C(), config, ctx);
    let rhs = gen_arith_operand(db, rng, type_hint.C(), config, ctx);

    if is_float || is_bigint {
        // Float and bigint literals need type hints to avoid inference issues.
        // Variables already have known types, so no hint needed.
        let type_str = pretty_type_hint(db, type_hint.C());
        let lhs_str = match lhs {
            ArithOperand::Literal(s) => format!("(: {} / {})", type_str, s),
            ArithOperand::Variable(s) => s,
        };
        let rhs_str = match rhs {
            ArithOperand::Literal(s) => format!("(: {} / {})", type_str, s),
            ArithOperand::Variable(s) => s,
        };
        format!("{} {} {}", lhs_str, op, rhs_str)
    } else {
        let lhs_str = match lhs {
            ArithOperand::Literal(s) | ArithOperand::Variable(s) => s,
        };
        let rhs_str = match rhs {
            ArithOperand::Literal(s) | ArithOperand::Variable(s) => s,
        };
        format!("{} {} {}", lhs_str, op, rhs_str)
    }
}

/// Write a checked or optional arithmetic expression on a fixed integer or a
/// duration.
///
/// `mark` is `!` or `?`. Both forms have the type of their operands -- the
/// overflow leaves through the function's return rather than through the
/// expression -- so this answers for the type it was asked for.
fn gen_overflow_arith_expr<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    type_hint: TypeHint<'db>,
    mark: &str,
    config: &WorldGenConfig,
    ctx: &GenContext<'db>,
) -> String {
    // Unary negation is for the signed ones only, and durations.
    let duration = is_duration(&type_hint);
    if (is_signed_fixed_int(&type_hint) || duration) && rng.random_bool(0.35) {
        let operand = gen_overflow_operand(db, rng, type_hint, config, ctx);
        return format!("-{}{}", mark, operand);
    }

    let ops: &[&str] = if duration { &["+", "-"] } else { &["+", "-", "*", "/"] };
    let op = ops[rng.random_range(0..ops.len())];
    let lhs = gen_overflow_operand(db, rng, type_hint.C(), config, ctx);
    let rhs = gen_overflow_operand(db, rng, type_hint, config, ctx);
    format!("{} {}{} {}", lhs, op, mark, rhs)
}

/// Write a wrapping or saturating arithmetic expression on a fixed integer.
///
/// `mark` is `%` or `|`. Neither can fail, and both negations take every fixed
/// integer, unsigned ones too.
fn gen_wrap_sat_arith_expr<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    type_hint: TypeHint<'db>,
    mark: &str,
    config: &WorldGenConfig,
    ctx: &GenContext<'db>,
) -> String {
    if rng.random_bool(0.25) {
        let operand = gen_overflow_operand(db, rng, type_hint, config, ctx);
        return format!("-{}{}", mark, operand);
    }

    let op = ["+", "-", "*"][rng.random_range(0..3)];
    let lhs = gen_overflow_operand(db, rng, type_hint.C(), config, ctx);
    let rhs = gen_overflow_operand(db, rng, type_hint, config, ctx);
    format!("{} {}{} {}", lhs, op, mark, rhs)
}

/// An operand for the above, parenthesized so it can sit beside an operator.
///
/// A variable where there is one of the right type, since a fixed integer is
/// copied rather than moved and using one costs nothing.
pub(crate) fn gen_overflow_operand<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    type_hint: TypeHint<'db>,
    config: &WorldGenConfig,
    ctx: &GenContext<'db>,
) -> String {
    let borrowable = ctx.variables_of_type_for_borrow(db, type_hint.C());
    if !borrowable.is_empty() && rng.random_bool(VARIABLE_ODDS) {
        return borrowable[rng.random_range(0..borrowable.len())].name.C();
    }
    let type_str = pretty_type_hint(db, type_hint.C());
    let value = ast_gen::gen_expr_matching_type(db, rng, type_hint, &config.type_config, 0);
    format!("(: {} / {})", type_str, pretty_expr(db, value))
}

/// Arithmetic operand - either a literal or a variable name.
enum ArithOperand {
    Literal(String),
    Variable(String),
}

/// Generate an operand for arithmetic expressions.
///
/// May use an existing variable, since operators borrow their operands.
fn gen_arith_operand<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    type_hint: TypeHint<'db>,
    config: &WorldGenConfig,
    ctx: &GenContext<'db>,
) -> ArithOperand {
    let borrowable_vars = ctx.variables_of_type_for_borrow(db, type_hint.C());
    if !borrowable_vars.is_empty() && rng.random_bool(VARIABLE_ODDS) {
        let var = borrowable_vars[rng.random_range(0..borrowable_vars.len())];
        return ArithOperand::Variable(var.name.C());
    }
    ArithOperand::Literal(gen_literal(db, rng, type_hint, config))
}

/// Generate a unary negation expression.
///
/// Only works for floats and bigints.
/// May use an existing variable as operand, as [`gen_arith_operand`] says.
fn gen_unary_negation<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    type_hint: TypeHint<'db>,
    config: &WorldGenConfig,
    ctx: &GenContext<'db>,
) -> String {
    let operand = gen_arith_operand(db, rng, type_hint.C(), config, ctx);

    // Literals need type hints for unary negation.
    // Variables already have known types, so no hint needed.
    let type_str = pretty_type_hint(db, type_hint);

    match operand {
        ArithOperand::Literal(s) => format!("-(: {} / {})", type_str, s),
        ArithOperand::Variable(s) => format!("-{}", s),
    }
}

/// Check if a type hint is a fixed-width integer type that needs a type hint.
///
/// With datafun's `int` synthesis for bare literals, fixed-width integers
/// need explicit type hints to ensure the correct type.
fn needs_integer_type_hint(type_hint: &TypeHint<'_>) -> bool {
    matches!(
        type_hint,
        TypeHint::U8 | TypeHint::I8 |
        TypeHint::U16 | TypeHint::I16 |
        TypeHint::U32 | TypeHint::I32 |
        TypeHint::U64 | TypeHint::I64 |
        TypeHint::Index | TypeHint::Offset
    )
}

/// Generate a literal expression matching the given type using datalit.
pub fn gen_literal<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    type_hint: TypeHint<'db>,
    config: &WorldGenConfig,
) -> String {
    if let Some(hex) = gen_hex_literal(db, rng, &type_hint, config) {
        return hex;
    }
    let expr = ast_gen::gen_expr_matching_type(
        db,
        rng,
        type_hint.C(),
        &config.type_config,
        0,
    );

    let expr_str = pretty_expr(db, expr);

    // Fixed-width integers need type hints because bare literals synthesize as
    // `int`, and a span because one with time units only synthesizes as a
    // `duration`.
    let span = matches!(type_hint, TypeHint::Temporal(datalove_datalit::ast::TemporalKind::Span));
    if needs_integer_type_hint(&type_hint) || span {
        let type_str = pretty_type_hint(db, type_hint);
        format!(": {} / {}", type_str, expr_str)
    } else {
        expr_str
    }
}

/// A hex literal of `type_hint`, where it is a type one may be and
/// [`Feature::Hex`] and its probability say to write one.
///
/// Half of them small, and half anywhere up to the type's largest, which
/// decimal literals never reach. An `int` is given a 64-bit value at most.
fn gen_hex_literal<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    type_hint: &TypeHint<'db>,
    config: &WorldGenConfig,
) -> Option<String> {
    let max: u64 = match type_hint {
        TypeHint::U8 => u8::MAX.into(),
        TypeHint::U16 => u16::MAX.into(),
        // `index` is 32 bits unless the `index-64` feature is on.
        TypeHint::U32 | TypeHint::Index => u32::MAX.into(),
        TypeHint::U64 | TypeHint::Int => u64::MAX,
        _ => return None,
    };
    if !config.roll(rng, Feature::Hex, config.hex_probability) {
        return None;
    }
    let value = match rng.random_bool(0.5) {
        true => rng.random_range(0..=max.min(255)),
        false => rng.random_range(0..=max),
    };
    let digits = match rng.random_bool(0.5) {
        true => format!("0x{value:X}"),
        false => format!("0x{value:x}"),
    };
    Some(match needs_integer_type_hint(type_hint) {
        true => format!(": {} / {}", pretty_type_hint(db, type_hint.C()), digits),
        false => digits,
    })
}

/// Generate a function call expression.
/// Whether this call can be written from here.
///
/// An `in` parameter takes whatever the expression generator makes, so a
/// function of those is always callable. The other three want something the
/// caller already has: a `ref` wants a binding to borrow, and a `mut` or an
/// `out` wants a `var` to write through. Two of them wanting the same one is
/// refused as well, so each takes a different name.
pub fn can_call<'db>(
    db: &'db dyn salsa::Database,
    func: &FunctionSig<'db>,
    ctx: &GenContext<'db>,
) -> bool {
    func.params
        .iter()
        .filter(|p| p.mode == ParamMode::Const)
        .all(|p| !const_candidates(db, p, ctx).is_empty())
        && can_bind_arguments(db, func, ctx)
}

/// The consts in scope a `const` parameter would take, by name.
fn const_candidates<'db>(
    db: &'db dyn salsa::Database,
    param: &Param<'db>,
    ctx: &GenContext<'db>,
) -> Vec<String> {
    ctx.consts
        .iter()
        .filter(|c| types_match(db, c.type_hint.C(), param.type_hint.C()))
        .map(|c| c.name.C())
        .collect()
}

/// Whether the `ref`, `mut` and `out` parameters of this call can each be
/// given a binding of its own, the `const` ones aside.
pub fn can_bind_arguments<'db>(
    db: &'db dyn salsa::Database,
    func: &FunctionSig<'db>,
    ctx: &GenContext<'db>,
) -> bool {
    let mut spoken_for: Vec<String> = Vec::new();
    for param in &func.params {
        if !param.mode.wants_a_binding() {
            continue;
        }
        let candidate = argument_candidates(db, param, ctx)
            .into_iter()
            .find(|name| !spoken_for.contains(name));
        match candidate {
            Some(name) => spoken_for.push(name),
            None => return false,
        }
    }
    true
}

/// Whether each of `params` that wants a binding can be given its own, none
/// of them `taken`.
fn completable<'db>(
    db: &'db dyn salsa::Database,
    params: &[Param<'db>],
    ctx: &GenContext<'db>,
    taken: &mut Vec<String>,
) -> bool {
    let Some((param, rest)) = params.split_first() else {
        return true;
    };
    if !param.mode.wants_a_binding() {
        return completable(db, rest, ctx, taken);
    }
    for name in argument_candidates(db, param, ctx) {
        if taken.contains(&name) {
            continue;
        }
        taken.push(name);
        let completed = completable(db, rest, ctx, taken);
        taken.pop();
        if completed {
            return true;
        }
    }
    false
}

/// The bindings a parameter of this mode would take, by name: whole, or a
/// field of one.
fn argument_candidates<'db>(
    db: &'db dyn salsa::Database,
    param: &Param<'db>,
    ctx: &GenContext<'db>,
) -> Vec<String> {
    ctx.variables
        .iter()
        .filter(|v| !ctx.is_consumed(&v.name))
        .filter(|v| !param.mode.wants_a_mutable_binding() || v.is_mutable)
        .filter(|v| {
            types_match(db, v.type_hint.C(), param.type_hint.C())
                || !matching_fields(db, &v.type_hint, &param.type_hint).is_empty()
        })
        .map(|v| v.name.C())
        .collect()
}

/// The fields of a value of type `of` that are of type `want`: a struct's by
/// name, a tuple's by position.
fn matching_fields<'db>(db: &'db dyn salsa::Database, of: &TypeHint<'db>, want: &TypeHint<'db>) -> Vec<String> {
    match of {
        TypeHint::AnonStruct(st) => st.fields.iter()
            .filter(|f| types_match(db, (*f.type_hint).C(), want.C()))
            .map(|f| f.name.as_str(db).S())
            .collect(),
        TypeHint::AnonTuple(tuple) => tuple.fields.iter().enumerate()
            .filter(|(_, f)| types_match(db, (*f).C(), want.C()))
            .map(|(i, _)| i.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

/// How a `ref`, `mut` or `out` argument names its place in `v`: the binding
/// or a field of it, at times with a hint on it or on the binding under the
/// field. A hint says only what type a place is, so each is the same place.
fn place_argument<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    v: &Variable<'db>,
    param: &Param<'db>,
) -> String {
    let whole = types_match(db, v.type_hint.C(), param.type_hint.C());
    let fields = matching_fields(db, &v.type_hint, &param.type_hint);
    if fields.is_empty() || (whole && rng.random_bool(0.5)) {
        return match rng.random_bool(0.3) {
            true => format!("(: {} / {})", pretty_type_hint(db, v.type_hint.C()), v.name),
            false => v.name.C(),
        };
    }
    let field = &fields[rng.random_range(0..fields.len())];
    match rng.random_range(0..4) {
        0 => format!("(: {} / {}).{field}", pretty_type_hint(db, v.type_hint.C()), v.name),
        1 => format!("(: {} / {}.{field})", pretty_type_hint(db, param.type_hint.C()), v.name),
        _ => format!("{}.{field}", v.name),
    }
}

pub fn gen_function_call<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    func: &FunctionSig<'db>,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
) -> String {
    // The borrowed and written ones are picked first, because which binding
    // each takes has to be settled before an `in` argument is allowed to
    // consume one of them.
    //
    // Each picked at random among those that leave a binding for every one
    // after it: [`can_call`] found one way to give each its own, but a pick
    // at random may take what a later one needs.
    let mut spoken_for: Vec<(usize, String)> = Vec::new();
    let mut written: Vec<(usize, String)> = Vec::new();
    for (i, param) in func.params.iter().enumerate() {
        if param.mode == ParamMode::Const {
            let consts = const_candidates(db, param, ctx);
            written.push((i, consts[rng.random_range(0..consts.len())].C()));
            continue;
        }
        if param.mode == ParamMode::In {
            continue;
        }
        let taken: Vec<String> = spoken_for.iter().map(|(_, n)| n.C()).collect();
        let candidates: Vec<String> = argument_candidates(db, param, ctx)
            .into_iter()
            .filter(|name| !taken.contains(name))
            .filter(|name| {
                let mut taken = taken.C();
                taken.push(name.C());
                completable(db, &func.params[i + 1..], ctx, &mut taken)
            })
            .collect();
        let name = candidates[rng.random_range(0..candidates.len())].C();
        let variable = ctx.variables.iter().find(|v| v.name == name).X();
        written.push((i, place_argument(db, rng, variable, param)));
        spoken_for.push((i, name));
    }

    // An `in` argument names none of them: a binding passed to a `mut` or
    // `out` parameter and read again in the same call is an aliased mutable
    // argument. They are hidden while the `in` arguments are written.
    let mut hidden: Vec<(usize, Variable<'db>)> = Vec::new();
    for at in (0..ctx.variables.len()).rev() {
        if spoken_for.iter().any(|(_, name)| *name == ctx.variables[at].name) {
            hidden.push((at, ctx.variables.remove(at)));
        }
    }
    ctx.call_depth += 1;
    let args: Vec<String> = func
        .params
        .iter()
        .enumerate()
        .map(|(i, param)| match written.iter().find(|(j, _)| *j == i) {
            Some((_, place)) => format!("{}{}", param.mode.argument_marker(), place),
            // Most often fuel it will recurse on, which an expression of
            // its type seldom is.
            Option::None if func.recurses() && i + 1 == func.params.len() && rng.random_bool(0.7) => {
                rng.random_range(1..=MAX_FUEL).to_string()
            }
            Option::None => gen_expr(db, rng, param.type_hint.C(), config, ctx),
        })
        .collect();
    ctx.call_depth -= 1;
    for (at, variable) in hidden.into_iter().rev() {
        ctx.variables.insert(at, variable);
    }

    ctx.called.insert(func.name.C());
    format!("{}({})", func.name, args.join(", "))
}

/// Generate an atomic boolean expression (literal or variable only).
///
/// Used as operand for `not` to avoid precedence issues.
/// Note: bool is a local heap type, so no ownership tracking needed.
fn gen_bool_atom<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    _config: &WorldGenConfig,
    ctx: &GenContext<'db>,
) -> String {
    let bool_type = gen_bool_type(db);
    let bool_vars = ctx.variables_of_type(db, bool_type);

    if !bool_vars.is_empty() && rng.random_bool(0.3) {
        // Variable reference. Bool is local heap, no consume needed.
        let var = bool_vars[rng.random_range(0..bool_vars.len())];
        var.name.C()
    } else {
        // Literal.
        if rng.random_bool(0.5) { "true".S() } else { "false".S() }
    }
}

/// Generate a simple boolean expression (no logical operators).
///
/// Used as operands for logical operators to avoid deep recursion.
fn gen_simple_bool_expr<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
) -> String {
    let bool_type = gen_bool_type(db);
    let bool_vars = ctx.variables_of_type(db, bool_type.C());
    let has_bool_var = !bool_vars.is_empty();

    let choice = rng.random_range(0..10);
    match choice {
        0..=4 => {
            // Simple literal.
            if rng.random_bool(0.5) { "true".S() } else { "false".S() }
        }
        5..=6 if has_bool_var => {
            // Variable reference.
            let bool_vars = ctx.variables_of_type(db, bool_type.C());
            if bool_vars.is_empty() {
                if rng.random_bool(0.5) { "true".S() } else { "false".S() }
            } else {
                let var = bool_vars[rng.random_range(0..bool_vars.len())];
                var.name.C()
            }
        }
        7..=9 if config.has(Feature::Temporal) && rng.random_bool(0.25) => {
            // A comparison of two values of one temporal type. A span has
            // only equality, its order being for keys and not by length.
            use datalove_datalit::ast::TemporalKind;
            let kind = TemporalKind::ALL[rng.random_range(0..TemporalKind::ALL.len())];
            let ty = TypeHint::Temporal(kind);
            let lhs = gen_expr(db, rng, ty.C(), config, ctx);
            let rhs = gen_expr(db, rng, ty, config, ctx);
            let ops: &[&str] = match kind {
                TemporalKind::Span => &["==", "!="],
                _ => &[".<", ".>", "<=", ">=", "==", "!="],
            };
            let op = ops[rng.random_range(0..ops.len())];
            format!("({}) {} ({})", lhs, op, rhs)
        }
        7..=9 => {
            // Comparison expression.
            let ty = gen_u32_type(db);
            let lhs = gen_expr(db, rng, ty.C(), config, ctx);
            let rhs = gen_expr(db, rng, ty, config, ctx);
            let ops = [".<", ".>", "<=", ">=", "==", "!="];
            let op = ops[rng.random_range(0..ops.len())];
            format!("{} {} {}", lhs, op, rhs)
        }
        _ => {
            // Simple literal fallback.
            if rng.random_bool(0.5) { "true".S() } else { "false".S() }
        }
    }
}

/// Generate a boolean expression.
///
/// May include logical operators (not, and, or, xor).
pub fn gen_bool_expr<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
) -> String {
    let choice = rng.random_range(0..15);
    match choice {
        0..=7 => {
            // Simple expression (literal, variable, comparison).
            gen_simple_bool_expr(db, rng, config, ctx)
        }
        8..=9 => {
            // Unary not - use atom to avoid precedence issues.
            // `not` has higher precedence than comparison, so `not a < b` parses as `(not a) < b`.
            let operand = gen_bool_atom(db, rng, config, ctx);
            format!("not {}", operand)
        }
        10..=14 => {
            // Binary logical operator.
            // and/or/xor have lower precedence than comparison, so this is safe.
            let lhs = gen_simple_bool_expr(db, rng, config, ctx);
            let rhs = gen_simple_bool_expr(db, rng, config, ctx);
            let ops = ["and", "or", "xor"];
            let op = ops[rng.random_range(0..ops.len())];
            format!("{} {} {}", lhs, op, rhs)
        }
        _ => {
            // Fallback.
            gen_simple_bool_expr(db, rng, config, ctx)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datalove_datalit::ast::TypeHint;
    use datalove_datalit::Database;
    use crate::context::Variable;
    use bct::random::SeededRng;

    #[test]
    fn test_gen_expr_literal_u32() {
        let db = Database::default();
        test_gen_expr_literal_u32_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_gen_expr_literal_u32_inner<'db>(db: &'db dyn salsa::Database) {
        // A literal, which is all an empty scope leaves but arithmetic, and
        // a hex one, which is written without the hint.
        let mut config = WorldGenConfig::default().without(&[Feature::WrapSat, Feature::Hex]);
        config.arithmetic_probability = 0;
        let mut ctx = GenContext::new();
        let mut rng = SeededRng::new(42);

        let ty = TypeHint::U32;
        let expr = gen_expr(db, &mut rng, ty, &config, &mut ctx);

        // Should produce a u32 literal with type hint (e.g., ": u32 / 42").
        assert!(expr.starts_with(": u32 / "), "Should have u32 type hint: {}", expr);
    }

    #[test]
    fn test_gen_expr_literal_bool() {
        let db = Database::default();
        test_gen_expr_literal_bool_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_gen_expr_literal_bool_inner<'db>(db: &'db dyn salsa::Database) {
        let config = WorldGenConfig::default();
        let mut ctx = GenContext::new();
        let mut rng = SeededRng::new(42);

        let ty = TypeHint::Bool;
        let expr = gen_expr(db, &mut rng, ty, &config, &mut ctx);

        // Should produce true or false.
        assert!(
            expr == "true" || expr == "false",
            "bool expression should be true or false: {}",
            expr
        );
    }

    #[test]
    fn test_gen_expr_literal_string() {
        let db = Database::default();
        test_gen_expr_literal_string_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_gen_expr_literal_string_inner<'db>(db: &'db dyn salsa::Database) {
        let config = WorldGenConfig::default();
        let mut ctx = GenContext::new();
        let mut rng = SeededRng::new(42);

        let ty = TypeHint::String;
        let expr = gen_expr(db, &mut rng, ty, &config, &mut ctx);

        // Should produce "..." string.
        assert!(expr.starts_with("\""), "string should start with \": {}", expr);
        assert!(expr.ends_with("\""), "string should end with \": {}", expr);
    }

    #[test]
    fn test_gen_expr_uses_variable() {
        let db = Database::default();
        test_gen_expr_uses_variable_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_gen_expr_uses_variable_inner<'db>(db: &'db dyn salsa::Database) {
        let config = WorldGenConfig::default();
        let ty = TypeHint::U32;

        let mut ctx = GenContext::new();
        ctx.variables.push(Variable {
            name: "my_var".S(),
            type_hint: ty.C(),
            is_mutable: false,
        });

        // Generate many expressions - some should use the variable.
        let mut used_var = false;
        for seed in 0..100 {
            let mut rng = SeededRng::new(seed);
            let expr = gen_expr(db, &mut rng, ty.C(), &config, &mut ctx);
            if expr == "my_var" {
                used_var = true;
                break;
            }
        }

        assert!(used_var, "Should use variable at least once in 100 attempts");
    }

    #[test]
    fn test_gen_expr_function_call() {
        let db = Database::default();
        test_gen_expr_function_call_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_gen_expr_function_call_inner<'db>(db: &'db dyn salsa::Database) {
        let mut config = WorldGenConfig::default();
        config.function_call_probability = 100; // Always call if available.

        let ret_ty = TypeHint::U32;
        let param_ty = TypeHint::Bool;

        let mut ctx = GenContext::new();
        ctx.functions.push(FunctionSig {
            name: "get_value".S(),
            params: vec![Param { name: "flag".S(), type_hint: param_ty, mode: ParamMode::In }],
            return_type: Some(ret_ty.C()),
        });

        let mut rng = SeededRng::new(42);
        let expr = gen_expr(db, &mut rng, ret_ty, &config, &mut ctx);

        // Should generate function call.
        assert!(
            expr.contains("get_value("),
            "Should generate function call: {}",
            expr
        );
    }

    #[test]
    fn test_gen_bool_expr_literals() {
        let db = Database::default();
        test_gen_bool_expr_literals_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_gen_bool_expr_literals_inner<'db>(db: &'db dyn salsa::Database) {
        let config = WorldGenConfig::default();
        let mut ctx = GenContext::new();

        let mut found_true = false;
        let mut found_false = false;

        for seed in 0..100 {
            let mut rng = SeededRng::new(seed);
            let expr = gen_bool_expr(db, &mut rng, &config, &mut ctx);
            if expr == "true" {
                found_true = true;
            }
            if expr == "false" {
                found_false = true;
            }
        }

        assert!(found_true, "Should generate 'true' literal");
        assert!(found_false, "Should generate 'false' literal");
    }

    #[test]
    fn test_gen_bool_expr_comparison() {
        let db = Database::default();
        test_gen_bool_expr_comparison_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_gen_bool_expr_comparison_inner<'db>(db: &'db dyn salsa::Database) {
        let config = WorldGenConfig::default();
        let mut ctx = GenContext::new();

        let mut found_comparison = false;

        for seed in 0..100 {
            let mut rng = SeededRng::new(seed);
            let expr = gen_bool_expr(db, &mut rng, &config, &mut ctx);
            if expr.contains(".<") || expr.contains(".>")
                || expr.contains("<=") || expr.contains(">=")
                || expr.contains("==") || expr.contains("!=")
            {
                found_comparison = true;
                break;
            }
        }

        assert!(found_comparison, "Should generate comparison expressions");
    }

    #[test]
    fn test_gen_bool_expr_logical_operators() {
        let db = Database::default();
        test_gen_bool_expr_logical_operators_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_gen_bool_expr_logical_operators_inner<'db>(db: &'db dyn salsa::Database) {
        let config = WorldGenConfig::default();
        let mut ctx = GenContext::new();

        let mut found_not = false;
        let mut found_and = false;
        let mut found_or = false;
        let mut found_xor = false;

        for seed in 0..200 {
            let mut rng = SeededRng::new(seed);
            let expr = gen_bool_expr(db, &mut rng, &config, &mut ctx);
            if expr.starts_with("not ") {
                found_not = true;
            }
            if expr.contains(" and ") {
                found_and = true;
            }
            if expr.contains(" or ") {
                found_or = true;
            }
            if expr.contains(" xor ") {
                found_xor = true;
            }
        }

        assert!(found_not, "Should generate 'not' expressions");
        assert!(found_and, "Should generate 'and' expressions");
        assert!(found_or, "Should generate 'or' expressions");
        assert!(found_xor, "Should generate 'xor' expressions");
    }

    #[test]
    fn test_gen_expr_type_variety() {
        let db = Database::default();
        test_gen_expr_type_variety_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_gen_expr_type_variety_inner<'db>(db: &'db dyn salsa::Database) {
        let config = WorldGenConfig::default();
        let mut ctx = GenContext::new();
        let mut rng = SeededRng::new(42);

        // Test various primitive types.
        let types = [
            TypeHint::Bool,
            TypeHint::U8,
            TypeHint::I8,
            TypeHint::U16,
            TypeHint::I16,
            TypeHint::U32,
            TypeHint::I32,
            TypeHint::U64,
            TypeHint::I64,
            TypeHint::F32,
            TypeHint::F64,
            TypeHint::String,
        ];

        for ty in types {
            let expr = gen_expr(db, &mut rng, ty, &config, &mut ctx);
            // Expressions should not be empty.
            assert!(!expr.is_empty(), "Expression should not be empty");
        }
    }

    #[test]
    fn test_gen_expr_u32() {
        let db = Database::default();
        test_gen_expr_u32_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_gen_expr_u32_inner<'db>(db: &'db dyn salsa::Database) {
        // A literal, which is all an empty scope leaves but arithmetic, and
        // a hex one, which is written without the hint.
        let mut config = WorldGenConfig::default().without(&[Feature::WrapSat, Feature::Hex]);
        config.arithmetic_probability = 0;
        let mut ctx = GenContext::new();
        let mut rng = SeededRng::new(42);

        let ty = TypeHint::U32;
        let expr = gen_expr(db, &mut rng, ty, &config, &mut ctx);

        // Should produce a u32 literal with type hint (e.g., ": u32 / 42").
        assert!(expr.starts_with(": u32 / "), "Should have u32 type hint: {}", expr);
    }

    #[test]
    fn test_gen_expr_deterministic() {
        let db = Database::default();
        test_gen_expr_deterministic_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_gen_expr_deterministic_inner<'db>(db: &'db dyn salsa::Database) {
        let config = WorldGenConfig::default();
        let mut ctx = GenContext::new();

        let ty = TypeHint::U32;

        // Same seed should produce same expression.
        let mut rng1 = SeededRng::new(42);
        let mut rng2 = SeededRng::new(42);

        let expr1 = gen_expr(db, &mut rng1, ty.C(), &config, &mut ctx);
        let expr2 = gen_expr(db, &mut rng2, ty, &config, &mut ctx);

        assert_eq!(expr1, expr2, "Same seed should produce same expression");
    }
}
