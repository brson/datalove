//! Statement generation.

use rmx::prelude::*;
use bct::random::SeededRng;
use datalove_datalit::ast::TypeHint;
use crate::config::{Feature, WorldGenConfig};
use crate::context::{FunctionSig, GenContext, Variable, is_linear_type};
use crate::gen_type::gen_type_hint_and_spelling;
use crate::gen_enum::gen_match;
use crate::gen_expr::{gen_expr, gen_bool_expr};
use crate::pretty::pretty_type_hint;

/// Call a generic function, binding what comes back.
///
/// The types are picked before the call is written, so the binding can name
/// the answer: a generic's answer is whatever the call bound its parameters
/// to. See `gen_generic`.
///
/// `None` when there is no generic in reach.
pub fn gen_generic_call_stmt<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> Option<String> {
    if ctx.generic_functions.is_empty() {
        return None;
    }
    let sig = ctx.generic_functions[rng.random_range(0..ctx.generic_functions.len())].C();
    let (prelude, call, result) =
        crate::gen_generic::gen_generic_call(db, rng, &sig, config, ctx, var_counter);

    let mut lines: Vec<String> = prelude
        .into_iter()
        .map(|line| format!("{}{}", indent, line))
        .collect();

    match result {
        // Nothing comes back, so the call is a statement on its own.
        None => lines.push(format!("{}call {}", indent, call)),
        Some(result_type) => {
            let name = format!("v{}", *var_counter);
            *var_counter += 1;
            let type_str = pretty_type_hint(db, result_type.C());
            ctx.variables.push(Variable {
                name: name.C(),
                type_hint: result_type,
                is_mutable: false,
            });
            lines.push(format!("{}let {}: {} = {}", indent, name, type_str, call));
        }
    }
    Some(lines.join("\n"))
}

/// Unwrap something in scope, binding what comes out.
///
/// Driven by what is in scope rather than by a type wanted somewhere: `?` and
/// `!` are worth writing for their own sake, and waiting for a binding of the
/// right shape to be wanted at exactly the right type left `!` unwritten
/// across three hundred worldfiles at a stretch.
///
/// `None` unless the enclosing function returns the matching kind -- a `?`
/// leaves through a `none` and a `!` through an error -- and there is
/// something of that shape to take apart. The binding is moved out of.
fn gen_unwrap_let<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> Option<String> {
    let mark = crate::gen_expr::early_return_mark(&ctx.return_type)?;
    let candidates: Vec<(String, TypeHint<'db>)> = ctx
        .variables
        .iter()
        .filter(|v| !ctx.is_consumed(&v.name) && !ctx.is_loop_protected(&v.name))
        .filter_map(|v| match (&v.type_hint, mark) {
            (TypeHint::Option(o), "?") => Some((v.name.C(), (*o.inner_type).C())),
            (TypeHint::Result(r), "!") => Some((v.name.C(), (*r.inner_type).C())),
            _ => Option::None,
        })
        .collect();
    if candidates.is_empty() {
        return Option::None;
    }

    let (scrutinee, inner) = candidates[rng.random_range(0..candidates.len())].C();
    ctx.consume_variable(&scrutinee);

    let name = format!("v{}", *var_counter);
    *var_counter += 1;
    let written = pretty_type_hint(db, inner.C());
    ctx.variables.push(Variable {
        name: name.C(),
        type_hint: inner,
        is_mutable: false,
    });
    Some(format!("{}let {}: {} = {}{}", indent, name, written, scrutinee, mark))
}

/// Bind a value of one of the enums in reach.
///
/// Its type is written as the alias the enum was declared under, because that
/// is the only name it has, and a `match` needs the name to say which variants
/// it is covering.
///
/// `None` when the body has no enum in reach, which is every body outside a
/// module: an enum is declared in the module that defines it.
fn gen_enum_let<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> Option<String> {
    if ctx.enums.is_empty() {
        return Option::None;
    }
    let def = ctx.enums[rng.random_range(0..ctx.enums.len())].C();

    // Sometimes the variant on its own rather than widened. What is bound is
    // then of the atom's or the term's own type, which nothing matches over
    // and nothing else reaches for -- it is written to be written.
    if rng.random_bool(0.3) {
        let (prelude, written_type, value) = crate::gen_enum::gen_bare_variant_let(
            db, rng, &def, config, ctx, var_counter, indent);
        let name = format!("v{}", *var_counter);
        *var_counter += 1;
        let mut lines = prelude;
        lines.push(format!("{}let {}: {} = {}", indent, name, written_type, value));
        return Some(lines.join("\n"));
    }

    let (prelude, value) =
        crate::gen_enum::gen_enum_value(db, rng, &def, config, ctx, var_counter, indent);

    let name = format!("v{}", *var_counter);
    *var_counter += 1;
    ctx.variables.push(Variable {
        name: name.C(),
        type_hint: TypeHint::Alias(datalove_datalit::ast::TypeHintAlias {
            name: bct::text::InternedText::new(db, def.name.C()),
            local_index: None,
        }),
        is_mutable: false,
    });

    let mut lines = prelude;
    lines.push(format!("{}let {}: {} = {}", indent, name, def.name, value));
    Some(lines.join("\n"))
}

/// Generate a let statement.
pub fn gen_let<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> String {
    if config.roll(rng, Feature::Destructure, config.destructure_probability) {
        return gen_destructure(db, rng, config, ctx, var_counter, indent, false);
    }
    if config.roll(rng, Feature::UntypedLet, config.untyped_let_probability) {
        return gen_untyped_let(db, rng, config, ctx, var_counter, indent);
    }

    let name = format!("v{}", *var_counter);
    *var_counter += 1;

    let (type_hint, type_str) =
        gen_type_hint_and_spelling(db, rng, config, &ctx.type_aliases);

    // Inside a function that returns an option or a result, sometimes bind the
    // matching wrapper over what was picked, so there is something for a `?`
    // or a `!` to unwrap. Left to chance, a binding of the right shape and a
    // function of the right kind hardly ever met.
    let (type_hint, type_str) =
        match crate::gen_expr::wrapper_worth_binding(&ctx.return_type, type_hint.C()) {
            Some(wrapped) if config.check_probability(rng, config.projection_probability) => {
                let written = pretty_type_hint(db, wrapped.C());
                (wrapped, written)
            }
            _ => (type_hint, type_str),
        };

    let value = gen_expr(db, rng, type_hint.C(), config, ctx);

    ctx.variables.push(Variable {
        name: name.C(),
        type_hint,
        is_mutable: false,
    });

    format!("{}let {}: {} = {}", indent, name, type_str, value)
}

/// Generate a var statement.
pub fn gen_var<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> String {
    if config.roll(rng, Feature::Destructure, config.destructure_probability) {
        return gen_destructure(db, rng, config, ctx, var_counter, indent, true);
    }
    if config.roll(rng, Feature::UninitVar, config.uninit_var_probability) {
        return gen_uninit_var(db, rng, config, ctx, var_counter, indent);
    }

    let name = format!("v{}", *var_counter);
    *var_counter += 1;

    let (type_hint, type_str) =
        gen_type_hint_and_spelling(db, rng, config, &ctx.type_aliases);
    let value = gen_expr(db, rng, type_hint.C(), config, ctx);

    ctx.variables.push(Variable {
        name: name.C(),
        type_hint,
        is_mutable: true,
    });

    format!("{}var {}: {} = {}", indent, name, type_str, value)
}

/// A `let` or, where `mutable`, a `var` that takes its value apart.
///
/// A tuple, a struct or a term, each part bound to a name of its own, or an
/// atom, which binds nothing. The type is written, since the value may be a
/// literal that says too little of it: `([], none)`.
fn gen_destructure<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
    mutable: bool,
) -> String {
    use datalove_datalit::ast::{TypeHintAnonStruct, TypeHintAnonTuple, TypeHintNamedField};

    let keyword = if mutable { "var" } else { "let" };
    let mut fresh = || {
        let name = format!("v{}", *var_counter);
        *var_counter += 1;
        name
    };

    let (pattern, written, value, bound): (String, String, String, Vec<(String, TypeHint<'db>)>) =
        match rng.random_range(0..4) {
            0 => {
                let parts: Vec<(String, TypeHint<'db>)> = (0..rng.random_range(1..=3))
                    .map(|_| (fresh(), crate::gen_type::gen_type_hint(db, rng, config)))
                    .collect();
                let ty = TypeHint::AnonTuple(TypeHintAnonTuple {
                    fields: parts.iter().map(|(_, t)| t.C()).collect(),
                });
                let names: Vec<&str> = parts.iter().map(|(n, _)| n.as_str()).collect();
                let pattern = match names.as_slice() {
                    [one] => format!("({},)", one),
                    many => format!("({})", many.join(", ")),
                };
                let value = gen_expr(db, rng, ty.C(), config, ctx);
                (pattern, format!(": {}", pretty_type_hint(db, ty)), value, parts)
            }
            1 => {
                let parts: Vec<(String, String, TypeHint<'db>)> = (0..rng.random_range(1..=3))
                    .map(|i| (["a", "b", "c"][i].S(), fresh(), crate::gen_type::gen_type_hint(db, rng, config)))
                    .collect();
                let ty = TypeHint::AnonStruct(TypeHintAnonStruct {
                    fields: parts.iter().map(|(field, _, t)| TypeHintNamedField {
                        name: bct::text::InternedText::new(db, field.C()),
                        type_hint: Box::new(t.C()),
                    }).collect(),
                });
                let pattern = parts.iter()
                    .map(|(field, name, _)| format!("{} = {}", field, name))
                    .collect::<Vec<_>>()
                    .join(", ");
                let value = gen_expr(db, rng, ty.C(), config, ctx);
                let bound = parts.into_iter().map(|(_, name, t)| (name, t)).collect();
                (format!("{{{}}}", pattern), format!(": {}", pretty_type_hint(db, ty)), value, bound)
            }
            2 => {
                let name = fresh();
                let payload = crate::gen_type::gen_type_hint(db, rng, config);
                let written = format!(": term Tag {}", pretty_type_hint(db, payload.C()));
                let value = format!("term Tag ({})", gen_expr(db, rng, payload.C(), config, ctx));
                (format!("term Tag {}", name), written, value, vec![(name, payload)])
            }
            _ => ("atom Tag".S(), String::new(), "atom Tag".S(), Vec::new()),
        };

    for (name, type_hint) in bound {
        ctx.variables.push(Variable { name, type_hint, is_mutable: mutable });
    }
    format!("{}{} {}{} = {}", indent, keyword, pattern, written, value)
}

/// A `let` with no type written, which takes the type of its value.
///
/// The value says what that is: a call, whose type is its function's, or a
/// value under a hint. A bare literal would not always, `[]` or `none`.
fn gen_untyped_let<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> String {
    let callable: Vec<FunctionSig<'db>> = ctx
        .callable_functions()
        .filter(|f| f.return_type.is_some() && crate::gen_expr::can_call(db, f, ctx))
        .cloned()
        .collect();
    let (type_hint, value) = match !callable.is_empty() && rng.random_bool(0.5) {
        true => {
            let func = &callable[rng.random_range(0..callable.len())];
            let call = crate::gen_expr::gen_function_call(db, rng, func, config, ctx);
            (func.return_type.C().X(), call)
        }
        false => {
            let (type_hint, type_str) =
                gen_type_hint_and_spelling(db, rng, config, &ctx.type_aliases);
            let value = gen_expr(db, rng, type_hint.C(), config, ctx);
            (type_hint, format!("(: {} / ({}))", type_str, value))
        }
    };

    let name = format!("v{}", *var_counter);
    *var_counter += 1;
    ctx.variables.push(Variable { name: name.C(), type_hint, is_mutable: false });
    format!("{}let {} = {}", indent, name, value)
}

/// A `var` declared with no value, and given one by the `set` after it, or
/// by one in each branch of an `if`.
///
/// Literals in the branches, so that neither moves what the other does not.
fn gen_uninit_var<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> String {
    let name = format!("v{}", *var_counter);
    *var_counter += 1;
    let (type_hint, type_str) = gen_type_hint_and_spelling(db, rng, config, &ctx.type_aliases);

    let mut lines = vec![format!("{}var {}: {}", indent, name, type_str)];
    if !ctx.at_max_depth(config) && rng.random_bool(0.5) {
        let condition = gen_bool_expr(db, rng, config, ctx);
        let then = crate::gen_expr::gen_literal(db, rng, type_hint.C(), config);
        let otherwise = crate::gen_expr::gen_literal(db, rng, type_hint.C(), config);
        lines.push(format!("{}if {}", indent, condition));
        lines.push(format!("{}  set {} = {}", indent, name, then));
        lines.push(format!("{}else", indent));
        lines.push(format!("{}  set {} = {}", indent, name, otherwise));
        lines.push(format!("{}end if", indent));
    } else {
        let value = gen_expr(db, rng, type_hint.C(), config, ctx);
        lines.push(format!("{}set {} = {}", indent, name, value));
    }

    ctx.variables.push(Variable { name, type_hint, is_mutable: true });
    lines.join("\n")
}

/// Generate a set statement.
///
/// Of a mutable binding, or with [`Feature::PlaceSteps`] of a field
/// or an element of one; and with [`Feature::CompoundSet`] sometimes
/// updating the place with an operator rather than replacing it.
pub fn gen_set<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    indent: &str,
) -> Option<String> {
    gen_set_with(db, rng, config, ctx, indent, false)
}

/// How often a body statement is a `set` with an operator or through a step,
/// reached for on purpose where the config writes either, as an `if` that
/// binds is: left to the table's `set`, an optional compound assignment came
/// up once in three hundred worldfiles.
const UPDATE_PROBABILITY: u32 = 15;

/// A `set`, and where `insist`, one with an operator or with a step, where
/// there is a place that takes either.
fn gen_set_with<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    indent: &str,
    insist: bool,
) -> Option<String> {
    let mutable_vars: Vec<(String, TypeHint<'db>)> = ctx
        .mutable_variables()
        .into_iter()
        .map(|v| (v.name.C(), v.type_hint.C()))
        .collect();
    if mutable_vars.is_empty() {
        return None;
    }
    let mark = crate::gen_expr::early_return_mark(&ctx.return_type);

    // A compound assignment is decided on first, and then made of the places
    // that take one: a number, or one step down from a binding to one. Picked
    // the other way round, a place of a type with an operator came up seldom
    // enough that the optional family, which wants a function returning an
    // option too, was not written at all.
    let updatable = |ty: &TypeHint<'db>| !compound_ops(ty, mark).is_empty();
    // Not through a bare map index, which inserts where the key is missing,
    // and then there is no value for the operator to update (F074).
    let updatable_step = |(step, next): &(PlaceStepPlan<'db>, TypeHint<'db>)| {
        updatable(next) && !matches!(step, PlaceStepPlan::Index { mark: Option::None, .. })
    };
    let compound: Vec<usize> = match config.has(Feature::CompoundSet) {
        true => (0..mutable_vars.len())
            .filter(|&i| {
                let ty = &mutable_vars[i].1;
                updatable(ty)
                    || (config.has(Feature::PlaceSteps)
                        && step_options(db, ty, mark).iter().any(updatable_step))
            })
            .collect(),
        false => Vec::new(),
    };

    let (var_name, steps, target_type, op) = if !compound.is_empty() && rng.random_bool(if insist { 0.6 } else { 0.4 }) {
        let (var_name, var_type) = mutable_vars[compound[rng.random_range(0..compound.len())]].C();
        let stepping = !updatable(&var_type) || (config.has(Feature::PlaceSteps) && rng.random_bool(0.5));
        let mut options: Vec<(PlaceStepPlan<'db>, TypeHint<'db>)> = match stepping {
            true => step_options(db, &var_type, mark).into_iter().filter(updatable_step).collect(),
            false => Vec::new(),
        };
        let (steps, target_type) = match options.is_empty() {
            true => (Vec::new(), var_type),
            false => {
                let (step, next) = options.swap_remove(rng.random_range(0..options.len()));
                (vec![step], next)
            }
        };
        let families = compound_ops(&target_type, mark);
        // The checked or optional family, last where there is one, is taken
        // half the time: the function returning its kind that it needs is
        // rare enough without its being one choice among three as well.
        let early_return = mark.is_some() && crate::gen_expr::is_fixed_int(&target_type);
        let ops = match early_return && rng.random_bool(0.5) {
            true => families.last().X(),
            false => &families[rng.random_range(0..families.len())],
        };
        let op = ops[rng.random_range(0..ops.len())].C();
        (var_name, steps, target_type, op)
    } else {
        let (var_name, var_type) = mutable_vars[rng.random_range(0..mutable_vars.len())].C();
        let (steps, target_type) = match config.has(Feature::PlaceSteps) && (insist || rng.random_bool(0.5)) {
            true => gen_place_steps(db, rng, var_type, mark),
            false => (Vec::new(), var_type),
        };
        (var_name, steps, target_type, String::new())
    };

    let value = if !op.is_empty() {
        // The value of a compound assignment is an operand, which is
        // borrowed, and may even be the place itself.
        crate::gen_expr::gen_overflow_operand(db, rng, target_type, config, ctx)
    } else if steps.is_empty() {
        // The value may move the binding, `set x = f(x)`, which the `set`
        // then gives a value again.
        let value = gen_expr(db, rng, target_type, config, ctx);
        ctx.revive_variable(&var_name);
        value
    } else {
        // What the value moves is gone before the target is reached, so it
        // may not move the binding the target is rooted at. Hidden, as a call
        // hides what it hands a `mut`, while the value is written.
        let at = ctx.variables.iter().rposition(|v| v.name == var_name).X();
        let root = ctx.variables.remove(at);
        let value = gen_expr(db, rng, target_type, config, ctx);
        ctx.variables.insert(at, root);
        value
    };

    // The keys are written after the value, which is the order they run in,
    // and are literals or copies, so the value cannot have moved them.
    let mut target = var_name;
    for step in &steps {
        match step {
            PlaceStepPlan::Field(field) => target.push_str(&format!(".{}", field)),
            PlaceStepPlan::Index { key_type, mark } => {
                let key = match key_type {
                    TypeHint::Index => format!(": index / {}", rng.random_range(0..3)),
                    other => gen_key(db, rng, other.C(), config, ctx),
                };
                target.push_str(&format!("[{}]{}", key, mark.unwrap_or("")));
            }
        }
    }

    Some(format!("{}set {} {}= {}", indent, target, op, value))
}

/// One step of a `set` target, before its key is written.
enum PlaceStepPlan<'db> {
    /// `.0` or `.name`.
    Field(String),
    /// `[key]?`, `[key]!`, or a bare `[key]` on a map, which inserts.
    Index { key_type: TypeHint<'db>, mark: Option<&'static str> },
}

/// A step or two down from a binding of `root_type`, and the type of what
/// they reach.
///
/// A map is indexed with `mark` half the time, and otherwise bare, which
/// inserts, and is the last step since there would be nothing beyond it to
/// write through.
fn gen_place_steps<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    root_type: TypeHint<'db>,
    mark: Option<&'static str>,
) -> (Vec<PlaceStepPlan<'db>>, TypeHint<'db>) {
    let mut steps = Vec::new();
    let mut at = root_type;
    loop {
        let mut options = step_options(db, &at, mark);
        if options.is_empty() {
            break;
        }
        let (mut step, next) = options.swap_remove(rng.random_range(0..options.len()));
        if let PlaceStepPlan::Index { key_type, .. } = &step {
            if matches!(at, TypeHint::Map(_)) && (mark.is_none() || rng.random_bool(0.5)) {
                step = PlaceStepPlan::Index { key_type: key_type.C(), mark: Option::None };
            }
        }
        let upserts = matches!(step, PlaceStepPlan::Index { mark: Option::None, .. });
        steps.push(step);
        at = next;
        if upserts || !rng.random_bool(0.3) {
            break;
        }
    }
    (steps, at)
}

/// The steps a `set` target may take from a place of type `at`, and the type
/// each reaches.
///
/// An index step needs `mark` to leave by where the index misses, except on
/// a map, which may be indexed bare (see [`gen_place_steps`]) and so is
/// offered without one. A tensor of more than one rank is not stepped into:
/// an element of it is a view, and writing a view is F073.
fn step_options<'db>(
    db: &'db dyn salsa::Database,
    at: &TypeHint<'db>,
    mark: Option<&'static str>,
) -> Vec<(PlaceStepPlan<'db>, TypeHint<'db>)> {
    let index = |key_type: TypeHint<'db>, mark| PlaceStepPlan::Index { key_type, mark };
    match at {
        TypeHint::AnonTuple(t) => t.fields.iter().enumerate()
            .map(|(i, field)| (PlaceStepPlan::Field(i.S()), field.C()))
            .collect(),
        TypeHint::AnonStruct(t) => t.fields.iter()
            .map(|field| (PlaceStepPlan::Field(field.name.text(db).S()), (*field.type_hint).C()))
            .collect(),
        TypeHint::List(t) if mark.is_some() => {
            vec![(index(TypeHint::Index, mark), (*t.element_type).C())]
        }
        TypeHint::Tensor(t) if mark.is_some() && t.rank == 1 => {
            vec![(index(TypeHint::Index, mark), (*t.element_type).C())]
        }
        TypeHint::Map(t) => vec![(index((*t.key_type).C(), mark), (*t.value_type).C())],
        _ => Vec::new(),
    }
}

/// A key for an index step: a copy binding in scope now and then, otherwise
/// a literal. Nothing the value of the `set` could have moved.
fn gen_key<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    key_type: TypeHint<'db>,
    config: &WorldGenConfig,
    ctx: &GenContext<'db>,
) -> String {
    if !is_linear_type(&key_type) {
        let copies = ctx.variables_of_type_for_borrow(db, key_type.C());
        if !copies.is_empty() && rng.random_bool(0.5) {
            return copies[rng.random_range(0..copies.len())].name.C();
        }
    }
    crate::gen_expr::gen_literal(db, rng, key_type, config)
}

/// The operators a compound `set` of a place of this type may use, by
/// family, written as they go before the `=`.
///
/// Those the binary forms take: bare on floats and `int`, wrapping and
/// saturating on the fixed integers, and the checked or optional family on
/// those and durations, last, where `mark` says the function returns its kind. By
/// family, so that each is as likely as the others whatever its size.
fn compound_ops(type_hint: &TypeHint<'_>, mark: Option<&'static str>) -> Vec<Vec<String>> {
    let ops = |ops: &[&str]| ops.iter().map(|o| o.S()).collect::<Vec<_>>();
    match type_hint {
        TypeHint::F32 | TypeHint::F64 => vec![ops(&["+", "-", "*", "/"])],
        TypeHint::Int => vec![ops(&["+", "-", "*"])],
        t if crate::gen_expr::is_fixed_int(t) => {
            let mut families = vec![ops(&["+%", "-%", "*%"]), ops(&["+|", "-|", "*|"])];
            if let Some(mark) = mark {
                families.push(["+", "-", "*", "/"].iter().map(|o| format!("{}{}", o, mark)).collect());
            }
            families
        }
        TypeHint::Temporal(datalove_datalit::ast::TemporalKind::Duration) => match mark {
            Some(mark) => vec![["+", "-"].iter().map(|o| format!("{}{}", o, mark)).collect()],
            None => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Read an element of a collection in scope, binding it.
///
/// `l[i]?` and `m[k]!` off a binding rather than off a call, which is a place
/// and a step from it. Cloned out with `@` where the element is linear, since
/// moving it would leave a hole. Now and then the collection is under a
/// hint, which leaves it the same place, with the step after the hint.
/// `None` unless the enclosing function returns something an index can leave
/// through, and there is a collection to read.
fn gen_index_let<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> Option<String> {
    let mark = crate::gen_expr::early_return_mark(&ctx.return_type)?;
    let candidates: Vec<(String, TypeHint<'db>, TypeHint<'db>, TypeHint<'db>)> = ctx
        .variables
        .iter()
        .filter(|v| !ctx.is_consumed(&v.name))
        .filter_map(|v| {
            let (key, element) = match &v.type_hint {
                TypeHint::List(t) => (TypeHint::Index, (*t.element_type).C()),
                TypeHint::Tensor(t) if t.rank == 1 => (TypeHint::Index, (*t.element_type).C()),
                TypeHint::Map(t) => ((*t.key_type).C(), (*t.value_type).C()),
                _ => return Option::None,
            };
            Some((v.name.C(), v.type_hint.C(), key, element))
        })
        .collect();
    if candidates.is_empty() {
        return Option::None;
    }

    let (name, collection_type, key_type, element) =
        candidates[rng.random_range(0..candidates.len())].C();
    let collection = match rng.random_bool(0.3) {
        true => format!("(: {} / {})", pretty_type_hint(db, collection_type), name),
        false => name,
    };
    let key = match key_type {
        TypeHint::Index => format!(": index / {}", rng.random_range(0..3)),
        other => gen_key(db, rng, other, config, ctx),
    };
    let clone = if is_linear_type(&element) { "@" } else { "" };

    let name = format!("v{}", *var_counter);
    *var_counter += 1;
    let written = pretty_type_hint(db, element.C());
    ctx.variables.push(Variable { name: name.C(), type_hint: element, is_mutable: false });
    Some(format!("{}let {}: {} = {}[{}]{}{}", indent, name, written, collection, key, mark, clone))
}

/// Generate a debuglog statement.
///
/// Prints an existing variable's value for interpreter output comparison.
pub fn gen_debuglog<'db>(
    _db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    ctx: &GenContext<'db>,
    indent: &str,
) -> Option<String> {
    // Filter out consumed variables (debuglog borrows, so can use loop-protected).
    let available: Vec<_> = ctx.variables
        .iter()
        .filter(|v| !ctx.is_consumed(&v.name))
        .collect();
    if available.is_empty() {
        return None;
    }
    let var = available[rng.random_range(0..available.len())];
    Some(format!("{}debuglog {}", indent, var.name))
}

/// Generate a return statement.
pub fn gen_ret<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    indent: &str,
) -> String {
    match &ctx.return_type {
        Some(return_type) => {
            let value = gen_expr(db, rng, return_type.C(), config, ctx);
            format!("{}ret {}", indent, value)
        }
        None => format!("{}ret", indent),
    }
}

/// Generate an if statement.
pub fn gen_if<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
    insist_on_a_binding: bool,
) -> String {
    // An `if` over an option may bind what is inside it, which is the only way
    // the language has of getting at that payload. The binding
    // moves out of what it destructured -- `if x |value|` leaves `x` moved
    // from on both paths -- so the scrutinee has to be one this body is
    // allowed to move, and it is consumed before the branches are written.
    // Whether this `if` takes something apart or tests a condition. A caller
    // that reached for the destructuring form on purpose says so; otherwise it
    // is rolled for here.
    let binding = if insist_on_a_binding || config.check_probability(rng, config.if_binding_probability) {
        gen_if_binding(rng, ctx, var_counter)
    } else {
        Option::None
    };

    let mut result = match &binding {
        Some(b) => format!("{}if {} |{}|\n", indent, b.scrutinee, b.name),
        Option::None => {
            let condition = gen_bool_expr(db, rng, config, ctx);
            format!("{}if {}\n", indent, condition)
        }
    };

    // Generate then-body.
    let inner_indent = format!("{}  ", indent);
    ctx.control_flow_depth += 1;

    // Save variables and consumed state before entering then branch.
    let saved_variables = ctx.variables.C();
    let saved_consumed = ctx.consumed_variables.C();
    let saved_protected = ctx.loop_protected_variables.C();

    // A branch may not move what was declared outside it. Moving in one branch
    // and not the other is refused, and the generator has no way to promise
    // the other branch will match, so it borrows rather than moves. The same
    // rule a loop body keeps, for the same kind of reason.
    let outer_linear: Vec<String> = ctx.variables
        .iter()
        .filter(|v| is_linear_type(&v.type_hint))
        .map(|v| v.name.C())
        .collect();
    for name in &outer_linear {
        ctx.loop_protect_variable(name);
    }

    // What the binding named is in scope for the then branch alone, and the
    // restore below is what takes it back out again.
    if let Some(b) = &binding {
        ctx.variables.push(Variable {
            name: b.name.C(),
            type_hint: b.payload_type.C(),
            is_mutable: false,
        });
    }

    let then_stmt_count = rng.random_range(1..=2);
    for _ in 0..then_stmt_count {
        let stmt = gen_simple_statement(db, rng, config, ctx, var_counter, &inner_indent);
        result.push_str(&stmt);
        result.push('\n');
    }

    // Restore variables and consumed state after then branch.
    ctx.variables = saved_variables;
    ctx.consumed_variables = saved_consumed;

    // Maybe generate else-body. A result destructured above has to have one,
    // and it has to bind what went wrong.
    let error_binding = binding.as_ref().and_then(|b| b.error_binding.C());
    if error_binding.is_some() || rng.random_bool(0.5) {
        match &error_binding {
            Some(err) => result.push_str(&format!("{}else |{}|\n", indent, err)),
            Option::None => result.push_str(&format!("{}else\n", indent)),
        }

        // Save variables and consumed state before entering else branch.
        let saved_variables = ctx.variables.C();
        let saved_consumed = ctx.consumed_variables.C();

        if let Some(err) = &error_binding {
            ctx.variables.push(Variable {
                name: err.C(),
                type_hint: TypeHint::Error,
                is_mutable: false,
            });
        }

        let else_stmt_count = rng.random_range(1..=2);
        for _ in 0..else_stmt_count {
            let stmt = gen_simple_statement(db, rng, config, ctx, var_counter, &inner_indent);
            result.push_str(&stmt);
            result.push('\n');
        }

        // Restore variables and consumed state after else branch.
        ctx.variables = saved_variables;
        ctx.consumed_variables = saved_consumed;
    }

    ctx.loop_protected_variables = saved_protected;
    ctx.control_flow_depth -= 1;
    result.push_str(&format!("{}end if", indent));
    result
}

/// Bind a const in a body.
///
/// Named in capitals, apart from the `vN` the rest of the generator uses, so
/// that a const and a binding are told apart on sight. Bound to a literal:
/// the expression may name only other consts, and naming a parameter or a
/// `let` is an error even where a const of that name is in scope.
fn gen_const_let<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> String {
    let name = format!("{}{}", ctx.const_prefix, *var_counter);
    *var_counter += 1;

    let type_hint = crate::gen_const::gen_const_type(db, rng, config);
    let written = pretty_type_hint(db, type_hint.C());
    let value = crate::gen_const::gen_const_value(db, rng, type_hint.C(), config);

    ctx.consts.push(crate::context::ConstDef { name: name.C(), type_hint });
    format!("{}const {}: {} = {}", indent, name, written, value)
}

/// Call a function taking a `const` parameter, declaring a const for each
/// that nothing in scope fits.
///
/// Driven by the functions rather than by a type wanted somewhere, since a
/// const argument has to be a const binding of just the parameter's type,
/// which is seldom already in scope. `None` when no such function can be
/// called from here.
fn gen_const_call_stmt<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> Option<String> {
    let candidates: Vec<FunctionSig<'db>> = ctx
        .callable_functions()
        .filter(|f| f.params.iter().any(|p| p.mode == crate::context::ParamMode::Const))
        .filter(|f| crate::gen_expr::can_bind_arguments(db, f, ctx))
        .cloned()
        .collect();
    if candidates.is_empty() {
        return Option::None;
    }
    let func = candidates[rng.random_range(0..candidates.len())].C();

    let mut lines = Vec::new();
    for param in func.params.iter().filter(|p| p.mode == crate::context::ParamMode::Const) {
        let fits = ctx
            .consts
            .iter()
            .any(|c| crate::context::types_match(db, c.type_hint.C(), param.type_hint.C()));
        if fits && rng.random_bool(0.5) {
            continue;
        }
        let name = format!("{}{}", ctx.const_prefix, *var_counter);
        *var_counter += 1;
        let written = pretty_type_hint(db, param.type_hint.C());
        let value = crate::gen_const::gen_const_value(db, rng, param.type_hint.C(), config);
        lines.push(format!("{}const {}: {} = {}", indent, name, written, value));
        ctx.consts.push(crate::context::ConstDef { name, type_hint: param.type_hint.C() });
    }

    let call = crate::gen_expr::gen_function_call(db, rng, &func, config, ctx);
    match func.return_type.C() {
        Some(returns) => {
            let name = format!("v{}", *var_counter);
            *var_counter += 1;
            let written = pretty_type_hint(db, returns.C());
            ctx.variables.push(Variable { name: name.C(), type_hint: returns, is_mutable: false });
            lines.push(format!("{}let {}: {} = {}", indent, name, written, call));
        }
        Option::None => lines.push(format!("{}call {}", indent, call)),
    }
    Some(lines.join("\n"))
}

/// Read a field or an element out of a value a call just made.
///
/// `f().0` and `f()[i]?` rather than `v.a` and `v[i]?`: the base is a value
/// nobody keeps, which is a different path through the compiler and the only
/// one that is a `FieldProj` or an `Index`. A place and a step from it is
/// neither.
///
/// Driven by what can be called rather than by a type wanted somewhere, for
/// the reason the unwrapping is: waiting for the coincidence wrote one of
/// these in three hundred worldfiles.
fn gen_call_projection_let<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> Option<String> {
    // (function, how to read from what it returns, the type that has).
    let mut candidates: Vec<(FunctionSig<'db>, String, TypeHint<'db>)> = Vec::new();

    let mark = crate::gen_expr::early_return_mark(&ctx.return_type);
    for func in ctx.callable_functions().filter(|f| crate::gen_expr::can_call(db, f, ctx)) {
        let Some(returns) = func.return_type.C() else { continue };

        // A field, which the typechecker allows only where it is a copy type.
        match &returns {
            TypeHint::AnonTuple(t) => {
                for (i, field) in t.fields.iter().enumerate() {
                    if !is_linear_type(field) {
                        candidates.push((func.C(), format!(".{}", i), field.C()));
                    }
                }
            }
            TypeHint::AnonStruct(t) => {
                for field in t.fields.iter() {
                    if !is_linear_type(&field.type_hint) {
                        candidates.push((
                            func.C(),
                            format!(".{}", field.name.text(db)),
                            (*field.type_hint).C(),
                        ));
                    }
                }
            }
            _ => {}
        }

        // An element, which wants the same and an enclosing function to
        // early-return through.
        let Some(mark) = mark else { continue };

        // Through the wrapper where there is one, since most of what a
        // function answers with is wrapped now: `f()?[i]?` unwraps the option
        // and indexes what was inside it. Both marks have to be the one the
        // enclosing function takes -- mixing them is a type error.
        let (returns, unwrap) = match &returns {
            TypeHint::Option(o) if mark == "?" => ((*o.inner_type).C(), mark),
            TypeHint::Result(r) if mark == "!" => ((*r.inner_type).C(), mark),
            TypeHint::Option(_) | TypeHint::Result(_) => continue,
            other => (other.C(), ""),
        };

        let (element, key) = match &returns {
            TypeHint::List(t) => ((*t.element_type).C(), ": index / 0".S()),
            TypeHint::Tensor(t) if t.rank == 1 => {
                ((*t.element_type).C(), ": index / 0".S())
            }
            TypeHint::Map(t) if crate::gen_expr::is_integer_type(&t.key_type) => {
                let written = pretty_type_hint(db, (*t.key_type).C());
                ((*t.value_type).C(), format!(": {} / 0", written))
            }
            _ => continue,
        };
        if !is_linear_type(&element) {
            candidates.push((func.C(), format!("{}[{}]{}", unwrap, key, mark), element));
        }
    }

    if candidates.is_empty() {
        return Option::None;
    }

    // An element is taken ahead of a field wherever one is on offer. A
    // function answering with a collection of a copy type is much rarer than
    // one answering with a tuple, and taking uniformly from the list left the
    // index form at one occurrence in three hundred worldfiles. A field is
    // written often enough by the other path.
    let indexes: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, (_, step, _))| step.contains('['))
        .map(|(i, _)| i)
        .collect();
    let chosen = if !indexes.is_empty() {
        indexes[rng.random_range(0..indexes.len())]
    } else {
        rng.random_range(0..candidates.len())
    };

    let (func, step, result_type) = candidates[chosen].C();
    let call = crate::gen_expr::gen_function_call(db, rng, &func, config, ctx);

    let name = format!("v{}", *var_counter);
    *var_counter += 1;
    let written = pretty_type_hint(db, result_type.C());
    ctx.variables.push(Variable {
        name: name.C(),
        type_hint: result_type,
        is_mutable: false,
    });
    Some(format!("{}let {}: {} = {}{}", indent, name, written, call, step))
}

/// Whether anything in scope can be taken apart by an `if`.
fn has_something_to_destructure(ctx: &GenContext<'_>) -> bool {
    ctx.variables.iter().any(|v| {
        !ctx.is_consumed(&v.name)
            && !ctx.is_loop_protected(&v.name)
            && matches!(v.type_hint, TypeHint::Option(_) | TypeHint::Result(_))
    })
}

/// An `if` that takes something apart rather than testing a condition.
pub struct IfBinding<'db> {
    /// What is being destructured, which the `if` moves out of.
    pub scrutinee: String,
    /// What the payload is called in the then branch, and its type.
    pub name: String,
    pub payload_type: TypeHint<'db>,
    /// What the error is called in the else branch, for a result.
    ///
    /// An option's else branch binds nothing and may be left off altogether. A
    /// result's must be there and must bind: the typechecker refuses one
    /// without it, `ResultRequiresErrorBinding`.
    pub error_binding: Option<String>,
}

/// Pick something for an `if` to destructure, if there is anything to pick.
///
/// An option or a result, which are the two the language unwraps this way.
/// The scrutinee is marked consumed here, because the binding moves out of it
/// whichever way the branch goes.
///
/// A variable the body is only borrowing -- one declared outside a loop, say
/// -- cannot be destructured, since that would be a move. Those are the ones
/// already marked loop-protected, and they are left out.
fn gen_if_binding<'db>(
    rng: &mut SeededRng,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
) -> Option<IfBinding<'db>> {
    // (name, payload type, whether the else branch has to bind the error).
    let candidates: Vec<(String, TypeHint<'db>, bool)> = ctx
        .variables
        .iter()
        .filter(|v| !ctx.is_consumed(&v.name) && !ctx.is_loop_protected(&v.name))
        .filter_map(|v| match &v.type_hint {
            TypeHint::Option(o) => Some((v.name.C(), (*o.inner_type).C(), false)),
            TypeHint::Result(r) => Some((v.name.C(), (*r.inner_type).C(), true)),
            _ => Option::None,
        })
        .collect();

    if candidates.is_empty() {
        return Option::None;
    }

    let (scrutinee, payload_type, wants_error) =
        candidates[rng.random_range(0..candidates.len())].C();
    ctx.consume_variable(&scrutinee);

    let name = format!("v{}", *var_counter);
    *var_counter += 1;
    let error_binding = if wants_error {
        let err = format!("v{}", *var_counter);
        *var_counter += 1;
        Some(err)
    } else {
        Option::None
    };

    Some(IfBinding { scrutinee, name, payload_type, error_binding })
}

/// Generate a loop statement.
///
/// Generates either:
/// - `loop while condition` - conditional loop
/// - `loop` - bare infinite loop (must have break)
///
/// Either ends its body with a `break`, or, counted, with a `break` once a
/// counter it keeps reaches a round drawn for it.
pub fn gen_loop<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> String {
    // 30% chance to generate bare loop, 70% loop while.
    let is_bare_loop = rng.random_bool(0.3);

    // The flag a `continue` is guarded by, declared before the loop so the
    // body can put it out. See where it is used, below.
    let continue_flag = if config.check_probability(rng, config.continue_probability) {
        let name = format!("v{}", *var_counter);
        *var_counter += 1;
        ctx.variables.push(Variable {
            name: name.C(),
            type_hint: TypeHint::Bool,
            is_mutable: true,
        });
        Some(name)
    } else {
        Option::None
    };

    // The counter of a counted loop, and the round it breaks after. Not a
    // variable of the context, so nothing in the body writes or takes it.
    let counter = if config.roll(rng, Feature::CountedLoops, config.counted_loop_probability) {
        let name = format!("v{}", *var_counter);
        *var_counter += 1;
        Some((name, rng.random_range(2..=6u32)))
    } else {
        Option::None
    };

    let mut result = String::new();
    if let Some(flag) = &continue_flag {
        result.push_str(&format!("{}var {}: bool = true\n", indent, flag));
    }
    if let Some((name, _)) = &counter {
        result.push_str(&format!("{}var {}: int = 0\n", indent, name));
    }

    let inner_indent = format!("{}  ", indent);
    ctx.control_flow_depth += 1;
    ctx.loop_depth += 1;

    // Save variables, consumed, and loop-protected state before entering loop body.
    let saved_variables = ctx.variables.C();
    let saved_consumed = ctx.consumed_variables.C();
    let saved_loop_protected = ctx.loop_protected_variables.C();

    // Mark all outer-scoped linear variables as loop-protected to prevent MoveInLoop errors.
    // They can still be borrowed (used in operators) but not moved directly.
    let linear_vars: Vec<String> = ctx.variables
        .iter()
        .filter(|v| is_linear_type(&v.type_hint))
        .map(|v| v.name.C())
        .collect();
    for name in linear_vars {
        ctx.loop_protect_variable(&name);
    }

    // The condition is read before every pass, so it is under the same
    // protection as the body: what it moved would be gone on the next read.
    result.push_str(&if is_bare_loop {
        format!("{}loop\n", indent)
    } else {
        let condition = gen_bool_expr(db, rng, config, ctx);
        format!("{}loop while {}\n", indent, condition)
    });

    // A round that goes back to the top before reaching the end of the body.
    //
    // Guarded, and written before anything else, because the statements after
    // a bare `continue` are unreachable -- including the `break` that keeps
    // the loop from running forever. Inside a branch, what follows is reached
    // on the rounds that do not take it.
    //
    // The guard is a flag the branch puts out, rather than a generated
    // condition: a condition that happens to be `true` continues every round
    // and the break is never reached, which is a loop that does not end. This
    // way the first round goes back and the second falls through.
    //
    // What the round has bound by the time it goes back is the loop's to let
    // go of, which is a path nothing else in the generated corpus takes.
    if let Some(flag) = &continue_flag {
        result.push_str(&format!("{}if {}\n", inner_indent, flag));
        result.push_str(&format!("{}  set {} = false\n", inner_indent, flag));
        result.push_str(&format!("{}  continue\n", inner_indent));
        result.push_str(&format!("{}end if\n", inner_indent));
    }

    let body_stmt_count = rng.random_range(1..=3);
    for i in 0..body_stmt_count {
        // Always end with break to prevent infinite loops.
        // Even `loop while` conditions can be always-true (e.g., `not false`).
        let is_last = i == body_stmt_count - 1;
        if is_last {
            match &counter {
                Some((name, rounds)) => {
                    result.push_str(&format!("{}set {} = {} + 1\n", inner_indent, name, name));
                    result.push_str(&format!("{}if {} >= {}\n", inner_indent, name, rounds));
                    result.push_str(&format!("{}  break\n", inner_indent));
                    result.push_str(&format!("{}end if\n", inner_indent));
                }
                None => result.push_str(&format!("{}break\n", inner_indent)),
            }
        } else {
            let stmt = gen_loop_body_statement(db, rng, config, ctx, var_counter, &inner_indent);
            result.push_str(&stmt);
            result.push('\n');
        }
    }

    // Restore variables, consumed, and loop-protected state after loop body.
    ctx.variables = saved_variables;
    ctx.consumed_variables = saved_consumed;
    ctx.loop_protected_variables = saved_loop_protected;

    ctx.loop_depth -= 1;
    ctx.control_flow_depth -= 1;
    result.push_str(&format!("{}end loop", indent));
    result
}


/// Generate a `for` over a collection in scope, or `None` if there is none.
///
/// The walked variable is frozen for the body: made immutable, so nothing
/// assigns to it or passes it `mut`, and loop-protected, so nothing moves it.
/// Each binding is a reference into it, which may be borrowed and cloned but
/// not moved, so it is loop-protected too.
pub fn gen_for<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> Option<String> {
    let walkable = walkable_collections(ctx);
    if walkable.is_empty() {
        return Option::None;
    }
    let walked = ctx.variables[walkable[rng.random_range(0..walkable.len())]].C();

    let elem_type = |rank_one: TypeHint<'db>, t: &datalove_datalit::ast::TypeHintTensor<'db>| {
        if t.rank == 1 {
            rank_one
        } else {
            TypeHint::Tensor(datalove_datalit::ast::TypeHintTensor {
                element_type: t.element_type.C(),
                rank: t.rank - 1,
            })
        }
    };
    let index_too = rng.random_bool(0.4);
    let bound: Vec<TypeHint<'db>> = match &walked.type_hint {
        TypeHint::List(l) if index_too => vec![TypeHint::Index, (*l.element_type).C()],
        TypeHint::List(l) => vec![(*l.element_type).C()],
        TypeHint::Tensor(t) if index_too => vec![TypeHint::Index, elem_type((*t.element_type).C(), t)],
        TypeHint::Tensor(t) => vec![elem_type((*t.element_type).C(), t)],
        TypeHint::Set(s) => vec![(*s.element_type).C()],
        TypeHint::Map(m) => vec![(*m.key_type).C(), (*m.value_type).C()],
        _ => unreachable!("only collections are walkable"),
    };
    let names: Vec<String> = bound.iter().map(|_| {
        let name = format!("v{}", *var_counter);
        *var_counter += 1;
        name
    }).collect();

    let mut result = format!("{}for {} in ref {}\n", indent, names.join(", "), walked.name);
    let inner_indent = format!("{}  ", indent);
    ctx.control_flow_depth += 1;
    ctx.loop_depth += 1;

    let saved_variables = ctx.variables.C();
    let saved_consumed = ctx.consumed_variables.C();
    let saved_loop_protected = ctx.loop_protected_variables.C();

    let linear_vars: Vec<String> = ctx.variables.iter()
        .filter(|v| is_linear_type(&v.type_hint))
        .map(|v| v.name.C())
        .collect();
    for name in linear_vars {
        ctx.loop_protect_variable(&name);
    }
    ctx.loop_protect_variable(&walked.name);
    for v in ctx.variables.iter_mut().filter(|v| v.name == walked.name) {
        v.is_mutable = false;
    }
    for (name, type_hint) in names.iter().zip(bound) {
        ctx.variables.push(Variable { name: name.C(), type_hint, is_mutable: false });
        ctx.loop_protect_variable(name);
    }

    for _ in 0..rng.random_range(1..=3) {
        let stmt = gen_loop_body_statement(db, rng, config, ctx, var_counter, &inner_indent);
        result.push_str(&stmt);
        result.push('\n');
    }

    ctx.variables = saved_variables;
    ctx.consumed_variables = saved_consumed;
    ctx.loop_protected_variables = saved_loop_protected;
    ctx.loop_depth -= 1;
    ctx.control_flow_depth -= 1;
    result.push_str(&format!("{}end for", indent));
    Some(result)
}

/// The bindings in scope a `for` can walk, by their place in scope.
fn walkable_collections(ctx: &GenContext<'_>) -> Vec<usize> {
    ctx.variables.iter().enumerate()
        .filter(|(_, v)| !ctx.is_consumed(&v.name))
        .filter(|(_, v)| matches!(v.type_hint,
            TypeHint::List(_) | TypeHint::Set(_) | TypeHint::Map(_) | TypeHint::Tensor(_)))
        .map(|(i, _)| i)
        .collect()
}

/// One of `choices` by weight, among those offered here.
///
/// A kind of statement that cannot be written here is not offered, rather
/// than offered and then written as a `let`, which made how often each kind
/// was written depend on how often it could not be.
fn pick<K: Copy>(rng: &mut SeededRng, choices: &[(u32, bool, K)]) -> K {
    let offered: Vec<(u32, K)> =
        choices.iter().filter(|(_, ok, _)| *ok).map(|(w, _, k)| (*w, *k)).collect();
    let total: u32 = offered.iter().map(|(w, _)| w).sum();
    let mut at = rng.random_range(0..total);
    for (weight, kind) in offered {
        if at < weight {
            return kind;
        }
        at -= weight;
    }
    unreachable!("a draw under the total weight lands on a choice")
}

/// The kinds of statement the tables below pick among.
#[derive(Clone, Copy)]
enum Kind {
    Let,
    Var,
    Set,
    Break,
    If,
    Loop,
    For,
    DebugLog,
}

/// Write a statement of `kind`, which was offered because it can be.
fn gen_kind<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
    kind: Kind,
) -> String {
    match kind {
        Kind::Let => gen_let(db, rng, config, ctx, var_counter, indent),
        Kind::Var => gen_var(db, rng, config, ctx, var_counter, indent),
        Kind::Set => gen_set(db, rng, config, ctx, indent).expect("offered only with a mutable binding"),
        Kind::Break => format!("{}break", indent),
        Kind::If => gen_if(db, rng, config, ctx, var_counter, indent, false),
        Kind::Loop => gen_loop(db, rng, config, ctx, var_counter, indent),
        Kind::For => gen_for(db, rng, config, ctx, var_counter, indent).expect("offered only with a collection"),
        Kind::DebugLog => gen_debuglog(db, rng, ctx, indent).expect("offered only with a live binding"),
    }
}

/// Generate a simple statement (let, var, set).
pub(crate) fn gen_simple_statement<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> String {
    let can_set = !ctx.mutable_variables().is_empty();
    let kind = pick(rng, &[(4, true, Kind::Let), (3, true, Kind::Var), (3, can_set, Kind::Set)]);
    gen_kind(db, rng, config, ctx, var_counter, indent, kind)
}

/// Generate a statement suitable for loop body.
///
/// Does NOT generate `continue` statements because they would skip the
/// final `break` that `gen_loop` adds to prevent infinite loops.
fn gen_loop_body_statement<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> String {
    let can_set = !ctx.mutable_variables().is_empty();
    let can_if = !ctx.at_max_depth(config);
    let kind = pick(rng, &[
        (5, true, Kind::Let),
        (4, true, Kind::Var),
        (3, can_set, Kind::Set),
        (1, true, Kind::Break),
        (1, can_if, Kind::If),
    ]);
    gen_kind(db, rng, config, ctx, var_counter, indent, kind)
}

/// Generate a function body statement.
pub fn gen_body_statement<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    ctx: &mut GenContext<'db>,
    var_counter: &mut usize,
    indent: &str,
) -> String {
    // Check probabilities for control flow and debuglog.
    let can_if = !ctx.at_max_depth(config) && config.check_probability(rng, config.if_probability);
    let can_loop = !ctx.at_max_depth(config) && config.check_probability(rng, config.loop_probability);
    let can_debuglog = config.check_probability(rng, config.debuglog_probability);

    // Left to the table below, behind every roll before it, a `loop` came up
    // in none of twenty worlds. A config that asks for counted loops, which
    // the osr engine needs, reaches for one first.
    if config.has(Feature::CountedLoops)
        && !ctx.at_max_depth(config)
        && config.check_probability(rng, config.loop_probability)
    {
        return gen_loop(db, rng, config, ctx, var_counter, indent);
    }

    let can_generic = !ctx.generic_functions.is_empty()
        && config.check_probability(rng, config.generic_call_probability);

    if can_generic {
        if let Some(stmt) = gen_generic_call_stmt(db, rng, config, ctx, var_counter, indent) {
            return stmt;
        }
    }

    if config.check_probability(rng, config.projection_probability) {
        if let Some(stmt) = gen_unwrap_let(db, rng, ctx, var_counter, indent) {
            return stmt;
        }
    }

    if config.check_probability(rng, config.projection_probability) {
        if let Some(stmt) = gen_call_projection_let(db, rng, config, ctx, var_counter, indent) {
            return stmt;
        }
    }

    if (config.has(Feature::CompoundSet) || config.has(Feature::PlaceSteps))
        && config.check_probability(rng, UPDATE_PROBABILITY)
    {
        if let Some(stmt) = gen_set_with(db, rng, config, ctx, indent, true) {
            return stmt;
        }
    }

    if config.roll(rng, Feature::ConstParams, config.function_call_probability)
    {
        if let Some(stmt) = gen_const_call_stmt(db, rng, config, ctx, var_counter, indent) {
            return stmt;
        }
    }

    if config.has(Feature::PlaceSteps) && config.check_probability(rng, config.projection_probability) {
        if let Some(stmt) = gen_index_let(db, rng, config, ctx, var_counter, indent) {
            return stmt;
        }
    }

    if config.check_probability(rng, config.const_probability) {
        return gen_const_let(db, rng, config, ctx, var_counter, indent);
    }

    // Taking an option or a result apart with an `if` is worth reaching for on
    // its own, rather than waiting for the `if` roll and the binding roll to
    // come up together. Left to those, it was written three times in three
    // hundred worldfiles and the result form once.
    if !ctx.at_max_depth(config)
        && config.check_probability(rng, config.if_binding_probability)
        && has_something_to_destructure(ctx)
    {
        return gen_if(db, rng, config, ctx, var_counter, indent, true);
    }

    // A `for` wants a collection in scope, which the roll in the table below
    // rarely comes up with at the same time: left to it, one world in eighty
    // had a `for`.
    if !ctx.at_max_depth(config) && config.check_probability(rng, config.for_probability) {
        if let Some(stmt) = gen_for(db, rng, config, ctx, var_counter, indent) {
            return stmt;
        }
    }

    // A `match` is the only way to take an enum apart, and something has to
    // have made one first, so the two are reached for together.
    if !ctx.enums.is_empty() && config.check_probability(rng, config.match_probability) {
        if let Some(stmt) = gen_match(db, rng, config, ctx, var_counter, indent) {
            return stmt;
        }
        if let Some(stmt) = gen_enum_let(db, rng, config, ctx, var_counter, indent) {
            return stmt;
        }
    }

    let can_set = !ctx.mutable_variables().is_empty();
    let can_for = can_loop && !walkable_collections(ctx).is_empty();
    let can_debuglog = can_debuglog && ctx.variables.iter().any(|v| !ctx.is_consumed(&v.name));
    let kind = pick(rng, &[
        (4, true, Kind::Let),
        (2, true, Kind::Var),
        (2, can_set, Kind::Set),
        (1, can_if, Kind::If),
        (1, can_loop, Kind::Loop),
        (1, can_for, Kind::For),
        (2, can_debuglog, Kind::DebugLog),
    ]);
    gen_kind(db, rng, config, ctx, var_counter, indent, kind)
}
