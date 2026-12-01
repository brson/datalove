//! What of the language the generator actually writes.
//!
//! A generator is only worth what it covers, and the way to be wrong about
//! that is to keep a hand-written list of things to look for. A list like that
//! only ever reports on what someone already thought of, and it reported
//! everything was fine through the stretch where `gen_type_hint` was clamped to
//! leaf types and no generated signature held a list, a map, a tuple or an
//! option.
//!
//! So the checklist is not written down. It comes from the AST: every variant
//! of `Statement`, `ExprFunKind`, `BinOp`, `UnaryOp`, `ParamMode` and datalit's
//! `TypeHint`. The worldfiles are parsed with the real parser and walked, and
//! what is never reached has to be named in `NOT_YET_GENERATED` with a reason.
//!
//! The worldfiles are those of `WorldGenConfig::engines`, which
//! `worldgen_engine_tests` runs on every engine: what is counted here is what
//! the engines are held to the IR walker on.
//! Adding a variant to any of those enums makes `kind_names!` fail to compile
//! until someone says which of the two it is.
//!
//! Counting by parsing rather than by searching the text matters more than it
//! sounds. A first pass of this done with regular expressions reported field
//! projection at 100%, matching the dots in `import io_0.fn0`, and division at
//! 100%, matching the slash in `: u32 / 5`. Both are in fact never generated.
//!
//! The worldfiles come from seeds from [`FIRST_SEED`] unless
//! WORLDGEN_COVERAGE_SEED and WORLDGEN_COVERAGE_COUNT give others;
//! WORLDGEN_COVERAGE_SEED may be `random`. Over other seeds the counts are
//! reported, and only a kind written down as never generated that turns up
//! fails: what is never reached, and the floors, are for the default seeds.

use rmx::prelude::*;
use bct::random::{Seeds, env_seeds};
use std::collections::{BTreeMap, BTreeSet};

use datalove_datafun::package_load_worldfile::{self, WorldfileSection};
use datalove_datafun_ast::ast::{
    Binding, FieldSelector, IndexErrorMode, MatchCaseKind, PlaceStep, StmtRequire, TypeBound,
    BinOp, ExprArena, ExprFun, ExprFunKind, ExprId, ParamMode, Statement, UnaryOp,
};
use datalove_datalit::ast::TypeHint;
use datalove_worldgen::{gen_worldfile_seeded, WorldGenConfig};

/// How many worldfiles to look at.
///
/// Enough that most of what the generator writes at all shows up. The rarest
/// thing it does write, a place with an index step, lands in about one file in
/// two hundred, and so is missing from some runs of this many.
const SEEDS: u64 = 300;

/// The first seed looked at.
///
/// Not every run of [`SEEDS`] meets the roll and the floors, index steps and
/// `continue` being rare, so this is a start that meets them. It moves when
/// the generator or its random numbers change.
const FIRST_SEED: u64 = 1200;

/// Name every variant of an enum, and keep the roll of them beside it.
///
/// The list and the match come from one place, so neither can drift from the
/// other, and the match is exhaustive, so a new variant is a compile error
/// rather than a silent gap in the roll.
macro_rules! kind_names {
    ($fn_name:ident, $enum:ident, $ty:ty, $all:ident, [$($variant:ident),+ $(,)?]) => {
        const $all: &[&str] = &[$(stringify!($variant)),+];

        fn $fn_name(value: &$ty) -> &'static str {
            match value {
                $($enum::$variant { .. } => stringify!($variant),)+
            }
        }
    };
}

kind_names!(statement_name, Statement, Statement<'_>, ALL_STATEMENTS, [
    Let, Var, Const, Set, Fun, Ret, Require, Import, If, Loop, For, Break, Continue,
    DebugLog, TypeAlias, NativeFun, Match, ExprStatement, ParseError,
]);

kind_names!(expr_name, ExprFunKind, ExprFunKind<'_>, ALL_EXPRS, [
    BinOp, FunctionCall, Tuple, UnaryOp, TryOption, TryResult, CloneCoerce,
    FieldProj, True, False, None, Int, Float, Hex, String, List, Set, Map,
    Tensor, AnonStruct, Some, Ok, Er, Data, Error, Table, Atom,
    Term, EnumLiteral, Hinted, Index, Place, ParseError, IntrinsicCall, DataFile,
]);

kind_names!(binop_name, BinOp, BinOp, ALL_BINOPS, [
    Add, Sub, Mul, Div, AddChecked, SubChecked, MulChecked, DivChecked,
    AddOptional, SubOptional, MulOptional, DivOptional, AddWrapping, SubWrapping,
    MulWrapping, AddSaturating, SubSaturating, MulSaturating, Lt, Gt, Le, Ge, Eq,
    Ne, And, Or, Xor,
]);

kind_names!(unop_name, UnaryOp, UnaryOp, ALL_UNOPS, [
    Neg, NegOptional, NegResult, NegWrapping, NegSaturating, Not,
]);

kind_names!(param_mode_name, ParamMode, ParamMode, ALL_PARAM_MODES, [In, Out, Ref, Mut]);

kind_names!(type_name, TypeHint, TypeHint<'_>, ALL_TYPES, [
    Bool, U8, I8, U16, I16, U32, I32, U64, I64, Index, Offset, F32, F64, Int,
    String, AnonTuple, AnonStruct, List, Map, Set, Option, Result, Tensor,
    Table, Data, Error, Alias, Atom, Term, Enum, Rec, ParseError,
]);

/// Forms that are one variant of an enum with a field present or absent.
///
/// A `loop` with a condition and a bare `loop` are the same `Statement::Loop`,
/// and lower differently. The roll taken from the AST cannot tell them apart,
/// so they are named here. Unlike the enums, this list is hand-written and can
/// go stale -- it is worth what someone thought to put in it.
const ALL_SHAPES: &[&str] = &[
    "fun with a return",
    "void fun",
    "inline fun",
    "comptime param",
    "generic fun",
    "bounded generic fun",
    "generic bounded by ord",
    "generic bounded by fixedint",
    "generic bounded by float",
    "bare ret",
    "let without a type",
    "let destructuring a tuple",
    "let destructuring a struct",
    "let destructuring an atom",
    "let destructuring a term",
    "var without a value",
    "var destructuring a tuple",
    "var destructuring a struct",
    "set with a bare operator",
    "set with a checked operator",
    "set with an optional operator",
    "set with a wrapping operator",
    "set with a saturating operator",
    "set of a field",
    "set of an index",
    "set of a hinted place",
    "match with a default",
    "match case on an atom",
    "match case on a term",
    "for over one binding",
    "for over two bindings",
    "require of a module",
    "require of a rider",
    "intrinsic call with a mode",
    "if alone",
    "if with else",
    "if with a binding",
    "if with an error binding",
    "loop while",
    "bare loop",
    "place with a field step",
    "place with a named field step",
    "place with a numbered field step",
    "place with an index step",
    "place index with ?",
    "place index with !",
    "field projection by name",
    "field projection by number",
    "hinted place",
    "place with a step after a hint",
];

/// What the generator can write but does not reliably, and why.
///
/// A third answer beside "writes it" and "does not": a kind that wants a
/// coincidence the generator cannot arrange, and turns up in some runs and not
/// others. Neither required nor forbidden here, because either of those makes
/// the test fail on the roll of the dice rather than on anything that changed.
///
/// Keep this list short. A kind belongs here when the coincidence is in the
/// language rather than in the generator -- if it can be reached for on
/// purpose, it should be, and every other rare thing on this list eventually
/// was.
const SOMETIMES_GENERATED: &[(&str, &str, &str)] = &[
    // (category, kind, what it waits for)
    ("expr", "Index", "wants a callable function answering with a collection of a copy type, inside a function that returns an option or a result; three in three hundred worldfiles"),
];

/// What the generator does not write yet, and why.
///
/// Every one of these is a gap rather than a decision, unless it says
/// otherwise. Take one off this list by making the generator write it -- the
/// test fails on anything listed here that turns up, so the list cannot rot in
/// the other direction either.
const NOT_YET_GENERATED: &[(&str, &str, &str)] = &[
    // (category, kind, why not)
    ("statement", "NativeFun", "natives need a rider to resolve against"),
    ("statement", "ParseError", "a parse error means the generator wrote something wrong"),

    // `v.a` and `v[i]?` parse as a place with a step rather than as `FieldProj`
    // and `Index`, which are for a base that is not a place. Both pairs are
    // written; the place forms are counted under the two place-step shapes.
    // A hint on a place folds into the place, and is counted under the two
    // hinted place shapes.
    ("expr", "ParseError", "a parse error means the generator wrote something wrong"),




    // A type parameter parses as an alias too, and those are everywhere.
    // `TypeParams` tells the two apart, so an alias count is alias references.
    ("type", "ParseError", "a parse error means the generator wrote something wrong"),

    ("shape", "inline fun", "no function is written `inline`"),
    ("shape", "comptime param", "no parameter is written `comptime`"),
    ("shape", "let without a type", "every `let` is written with its type"),
    ("shape", "let destructuring a tuple", "every `let` binds one name"),
    ("shape", "let destructuring a struct", "every `let` binds one name"),
    ("shape", "let destructuring an atom", "every `let` binds one name"),
    ("shape", "let destructuring a term", "every `let` binds one name"),
    ("shape", "var without a value", "every `var` is written with a value"),
    ("shape", "var destructuring a tuple", "every `var` binds one name"),
    ("shape", "var destructuring a struct", "every `var` binds one name"),
    ("shape", "set with a bare operator", "`gen_set` writes only `=`"),
    ("shape", "set with a checked operator", "`gen_set` writes only `=`"),
    ("shape", "set with an optional operator", "`gen_set` writes only `=`"),
    ("shape", "set with a wrapping operator", "`gen_set` writes only `=`"),
    ("shape", "set with a saturating operator", "`gen_set` writes only `=`"),
    ("shape", "set of a field", "`gen_set` writes only to a bare name"),
    ("shape", "set of an index", "`gen_set` writes only to a bare name"),
    ("shape", "set of a hinted place", "`gen_set` writes only to a bare name"),
    ("shape", "require of a rider", "natives need a rider to resolve against"),
    ("shape", "intrinsic call with a mode", "intrinsics are called with `in` arguments only"),
    ("shape", "place index with ?", "an index off a binding is written with `!` only"),
];

/// What was seen, by category and kind.
#[derive(Default)]
struct Coverage {
    seen: BTreeMap<(&'static str, &'static str), usize>,
}

impl Coverage {
    fn hit(&mut self, category: &'static str, kind: &'static str) {
        *self.seen.entry((category, kind)).or_insert(0) += 1;
    }

    fn count(&self, category: &str, kind: &str) -> usize {
        self.seen
            .iter()
            .find(|((c, k), _)| *c == category && *k == kind)
            .map(|(_, n)| *n)
            .unwrap_or(0)
    }
}

/// The type parameters a body is being read under.
///
/// `fun f<T>(x: T)` writes `T` where a type goes, and the datalit type parser
/// has no reason to know it is a parameter rather than the name of an alias --
/// both arrive as `TypeHint::Alias`. Without this, a generic body would report
/// aliases as thoroughly covered while no alias had ever been referred to.
#[derive(Default)]
struct TypeParams {
    names: BTreeSet<String>,
}

fn walk_type(
    db: &dyn salsa::Database,
    ty: &TypeHint<'_>,
    params: &TypeParams,
    cov: &mut Coverage,
) {
    let is_type_param = match ty {
        TypeHint::Alias(alias) => params.names.contains(alias.name.text(db)),
        _ => false,
    };
    if is_type_param {
        cov.hit("type", "(type parameter)");
    } else {
        cov.hit("type", type_name(ty));
    }
    match ty {
        TypeHint::List(t) => walk_type(db, &t.element_type, params, cov),
        TypeHint::Set(t) => walk_type(db, &t.element_type, params, cov),
        TypeHint::Option(t) => walk_type(db, &t.inner_type, params, cov),
        TypeHint::Result(t) => walk_type(db, &t.inner_type, params, cov),
        TypeHint::Tensor(t) => walk_type(db, &t.element_type, params, cov),
        TypeHint::Map(t) => {
            walk_type(db, &t.key_type, params, cov);
            walk_type(db, &t.value_type, params, cov);
        }
        TypeHint::AnonTuple(t) => t.fields.iter().for_each(|f| walk_type(db, f, params, cov)),
        TypeHint::AnonStruct(t) => t.fields.iter().for_each(|f| walk_type(db, &f.type_hint, params, cov)),
        _ => {}
    }
}

fn walk_opt_type(
    db: &dyn salsa::Database,
    ty: &Option<TypeHint<'_>>,
    params: &TypeParams,
    cov: &mut Coverage,
) {
    if let Some(ty) = ty {
        walk_type(db, ty, params, cov);
    }
}

fn walk_expr<'db>(
    db: &'db dyn salsa::Database,
    expr: ExprFun<'db>,
    params: &TypeParams,
    cov: &mut Coverage,
) {
    let kind = expr.kind();
    cov.hit("expr", expr_name(kind));

    let sub = |e: ExprId, cov: &mut Coverage| walk_expr(db, expr.at(e), params, cov);

    match kind {
        ExprFunKind::BinOp(e) => {
            cov.hit("binop", binop_name(&e.op));
            sub(e.lhs, cov);
            sub(e.rhs, cov);
        }
        ExprFunKind::UnaryOp(e) => {
            cov.hit("unop", unop_name(&e.op));
            sub(e.operand, cov);
        }
        ExprFunKind::FunctionCall(e) => {
            for mode in e.args.iter().zip(e.arg_modes.iter()).filter_map(|(_, m)| m.as_ref()) {
                cov.hit("param_mode", param_mode_name(mode));
            }
            for arg in e.args.iter() {
                sub(*arg, cov);
            }
        }
        ExprFunKind::IntrinsicCall(e) => {
            if e.arg_modes.iter().any(|m| m.is_some()) {
                cov.hit("shape", "intrinsic call with a mode");
            }
            e.args.iter().for_each(|a| sub(*a, cov));
        }
        ExprFunKind::Tuple(e) => e.elements.iter().for_each(|a| sub(*a, cov)),
        ExprFunKind::TryOption(e) => sub(e.operand, cov),
        ExprFunKind::TryResult(e) => sub(e.operand, cov),
        ExprFunKind::CloneCoerce(e) => sub(e.operand, cov),
        ExprFunKind::FieldProj(e) => {
            cov.hit("shape", match e.field {
                FieldSelector::Name(_) => "field projection by name",
                FieldSelector::Index(_) => "field projection by number",
            });
            sub(e.base, cov);
        }
        ExprFunKind::Index(e) => {
            sub(e.base, cov);
            sub(e.index, cov);
        }
        ExprFunKind::True | ExprFunKind::False | ExprFunKind::None => {}
        ExprFunKind::Int(_) | ExprFunKind::Float(_) | ExprFunKind::Hex(_) | ExprFunKind::String(_) => {}
        ExprFunKind::List(e) => e.elements.iter().for_each(|a| sub(*a, cov)),
        ExprFunKind::Set(e) => e.elements.iter().for_each(|a| sub(*a, cov)),
        ExprFunKind::Map(e) => {
            for entry in e.entries.iter() {
                sub(entry.key, cov);
                sub(entry.value, cov);
            }
        }
        ExprFunKind::Tensor(e) => e.elements.iter().for_each(|a| sub(*a, cov)),
        ExprFunKind::AnonStruct(e) => e.fields.iter().for_each(|f| sub(f.value, cov)),
        ExprFunKind::Some(e) => sub(e.payload, cov),
        ExprFunKind::Ok(e) => sub(e.payload, cov),
        ExprFunKind::Er(e) => sub(e.payload, cov),
        ExprFunKind::Data(e) => sub(e.value, cov),
        ExprFunKind::Error(e) => sub(e.value, cov),
        ExprFunKind::Table(e) => {
            for row in e.rows.iter() {
                row.elements.iter().for_each(|a| sub(*a, cov));
            }
        }
        ExprFunKind::Term(e) => sub(e.payload, cov),
        ExprFunKind::EnumLiteral(e) => sub(e.variant, cov),
        ExprFunKind::Hinted(e) => {
            walk_type(db, &e.type_hint, params, cov);
            sub(e.inner, cov);
        }
        // A place is a name and the steps taken from it, and the steps are
        // where a field projection and an indexing actually land: `v.a` and
        // `v[i]?` parse as a place with a step rather than as `FieldProj` or
        // `Index`, which are for a base that is not a place. Without this the
        // roll reports both as never written while the generator writes them.
        ExprFunKind::Place(place) => {
            if let Some(hinted) = place.hinted {
                cov.hit("shape", "hinted place");
                if hinted.steps < place.steps.len() {
                    cov.hit("shape", "place with a step after a hint");
                }
            }
            for step in place.steps.iter() {
                match step {
                    PlaceStep::Field(field) => {
                        cov.hit("shape", "place with a field step");
                        cov.hit("shape", match field {
                            FieldSelector::Name(_) => "place with a named field step",
                            FieldSelector::Index(_) => "place with a numbered field step",
                        });
                    }
                    PlaceStep::Index(idx) => {
                        cov.hit("shape", "place with an index step");
                        match idx.error_mode {
                            Some(IndexErrorMode::Option) => cov.hit("shape", "place index with ?"),
                            Some(IndexErrorMode::Result) => cov.hit("shape", "place index with !"),
                            None => panic!("a bare index outside a set target"),
                        }
                        sub(idx.index, cov);
                    }
                }
            }
        }
        ExprFunKind::Atom(_) | ExprFunKind::ParseError(_) | ExprFunKind::DataFile(_) => {}
    }
}

/// The shape of a `let` or `var` that takes its value apart, if it does.
fn binding_shape(keyword: &str, binding: &Binding<'_>) -> Option<&'static str> {
    match (keyword, binding) {
        (_, Binding::Name(_)) => None,
        ("let", Binding::Tuple(_)) => Some("let destructuring a tuple"),
        ("let", Binding::Struct(_)) => Some("let destructuring a struct"),
        ("let", Binding::Atom(_)) => Some("let destructuring an atom"),
        ("let", Binding::Term { .. }) => Some("let destructuring a term"),
        ("var", Binding::Tuple(_)) => Some("var destructuring a tuple"),
        ("var", Binding::Struct(_)) => Some("var destructuring a struct"),
        (keyword, _) => panic!("no shape for this binding under `{keyword}`"),
    }
}

/// The shape of a compound assignment, by which family its operator is of.
fn compound_set_shape(op: &BinOp) -> &'static str {
    match op {
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => "set with a bare operator",
        BinOp::AddChecked | BinOp::SubChecked | BinOp::MulChecked | BinOp::DivChecked => {
            "set with a checked operator"
        }
        BinOp::AddOptional | BinOp::SubOptional | BinOp::MulOptional | BinOp::DivOptional => {
            "set with an optional operator"
        }
        BinOp::AddWrapping | BinOp::SubWrapping | BinOp::MulWrapping => "set with a wrapping operator",
        BinOp::AddSaturating | BinOp::SubSaturating | BinOp::MulSaturating => {
            "set with a saturating operator"
        }
        BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge | BinOp::Eq | BinOp::Ne
        | BinOp::And | BinOp::Or | BinOp::Xor => panic!("`{}` is not a compound operator", binop_name(op)),
    }
}

fn walk_statements<'db>(
    db: &'db dyn salsa::Database,
    arena: &'db ExprArena<'db>,
    statements: &[Statement<'db>],
    params: &TypeParams,
    cov: &mut Coverage,
) {
    for statement in statements {
        cov.hit("statement", statement_name(statement));
        match statement {
            Statement::Let(s) => {
                if let Some(shape) = binding_shape("let", &s.binding) {
                    cov.hit("shape", shape);
                }
                if s.type_hint.is_none() {
                    cov.hit("shape", "let without a type");
                }
                walk_opt_type(db, &s.type_hint, params, cov);
                walk_expr(db, arena.get(s.value), params, cov);
            }
            Statement::Var(s) => {
                if let Some(shape) = binding_shape("var", &s.binding) {
                    cov.hit("shape", shape);
                }
                if s.value.is_none() {
                    cov.hit("shape", "var without a value");
                }
                walk_opt_type(db, &s.type_hint, params, cov);
                if let Some(value) = s.value {
                    walk_expr(db, arena.get(value), params, cov);
                }
            }
            Statement::Const(s) => {
                walk_opt_type(db, &s.type_hint, params, cov);
                walk_expr(db, arena.get(s.value), params, cov);
            }
            Statement::Set(s) => {
                if let Some(op) = &s.op {
                    cov.hit("shape", compound_set_shape(op));
                }
                if s.target.hinted.is_some() {
                    cov.hit("shape", "set of a hinted place");
                }
                for step in s.target.steps.iter() {
                    match step {
                        PlaceStep::Field(_) => cov.hit("shape", "set of a field"),
                        PlaceStep::Index(idx) => {
                            cov.hit("shape", "set of an index");
                            walk_expr(db, arena.get(idx.index), params, cov);
                        }
                    }
                }
                walk_expr(db, arena.get(s.value), params, cov);
            }
            Statement::Fun(s) => {
                cov.hit(
                    "shape",
                    if s.return_type().is_some() { "fun with a return" } else { "void fun" },
                );
                if s.signature().inline {
                    cov.hit("shape", "inline fun");
                }
                if s.params().iter().any(|p| p.is_comptime) {
                    cov.hit("shape", "comptime param");
                }
                for bound in s.type_bounds().iter().flatten() {
                    cov.hit("shape", match bound {
                        TypeBound::Ord => "generic bounded by ord",
                        TypeBound::FixedInt => "generic bounded by fixedint",
                        TypeBound::Float => "generic bounded by float",
                    });
                }
                if !s.type_params().is_empty() {
                    cov.hit("shape", "generic fun");
                    if s.type_bounds().iter().any(|b| b.is_some()) {
                        cov.hit("shape", "bounded generic fun");
                    }
                }
                // Read the body under this function's own type parameters, so
                // a `T` in it is not counted as a reference to an alias.
                let params = &TypeParams {
                    names: s
                        .type_params()
                        .iter()
                        .map(|name| name.text(db).S())
                        .collect(),
                };
                for param in s.params().iter() {
                    cov.hit("param_mode", param_mode_name(&param.mode));
                    walk_type(db, &param.type_hint, params, cov);
                }
                walk_opt_type(db, &s.return_type(), params, cov);
                let body = s.body();
                walk_statements(db, &body.arena, &body.statements, params, cov);
            }
            Statement::Ret(s) => {
                if s.value.is_none() {
                    cov.hit("shape", "bare ret");
                }
                if let Some(value) = s.value {
                    walk_expr(db, arena.get(value), params, cov);
                }
            }
            Statement::If(s) => {
                cov.hit(
                    "shape",
                    if s.else_body.is_some() { "if with else" } else { "if alone" },
                );
                if s.then_binding.is_some() {
                    cov.hit("shape", "if with a binding");
                }
                if s.else_binding.is_some() {
                    cov.hit("shape", "if with an error binding");
                }
                walk_expr(db, arena.get(s.condition), params, cov);
                walk_statements(db, arena, &s.then_body, params, cov);
                if let Some(else_body) = &s.else_body {
                    walk_statements(db, arena, else_body, params, cov);
                }
            }
            Statement::Loop(s) => {
                cov.hit(
                    "shape",
                    if s.condition.is_some() { "loop while" } else { "bare loop" },
                );
                if let Some(condition) = s.condition {
                    walk_expr(db, arena.get(condition), params, cov);
                }
                walk_statements(db, arena, &s.body, params, cov);
            }
            Statement::For(s) => {
                match s.bindings.len() {
                    1 => cov.hit("shape", "for over one binding"),
                    2 => cov.hit("shape", "for over two bindings"),
                    n => panic!("a for with {n} bindings"),
                }
                walk_expr(db, arena.get(s.iteratee), params, cov);
                walk_statements(db, arena, &s.body, params, cov);
            }
            Statement::DebugLog(s) => walk_expr(db, arena.get(s.value), params, cov),
            Statement::TypeAlias(s) => walk_type(db, &s.type_hint, params, cov),
            Statement::Match(s) => {
                if s.default_body.is_some() {
                    cov.hit("shape", "match with a default");
                }
                for case in s.cases.iter() {
                    cov.hit("shape", match case.kind {
                        MatchCaseKind::Atom { .. } => "match case on an atom",
                        MatchCaseKind::Term { .. } => "match case on a term",
                    });
                }
                walk_expr(db, arena.get(s.input), params, cov);
                for case in s.cases.iter() {
                    walk_statements(db, arena, &case.body, params, cov);
                }
                if let Some(default_body) = &s.default_body {
                    walk_statements(db, arena, default_body, params, cov);
                }
            }
            Statement::ExprStatement(s) => walk_expr(db, arena.get(s.expr), params, cov),
            Statement::Require(r) => cov.hit("shape", match r {
                StmtRequire::Module(_) => "require of a module",
                StmtRequire::Rider(_) => "require of a rider",
            }),
            Statement::NativeFun(_)
            | Statement::Import(_)
            | Statement::Break(_)
            | Statement::Continue(_)
            | Statement::ParseError(_) => {}
        }
    }
}

/// Walk every section of the worldfiles `seeds` generate.
fn measure(seeds: &Seeds) -> Coverage {
    let mut cov = Coverage::default();
    let config = WorldGenConfig::engines();

    for seed in seeds.iter() {
        let worldfile = gen_worldfile_seeded(seed, config.C());
        let parsed = package_load_worldfile::parse_worldfile_sections(worldfile.as_bytes())
            .expect("generated worldfile parses into sections");

        let db = datalove_datafun::Database::default();
        for section in &parsed.sections {
            let source_text = match section {
                WorldfileSection::Module { source, .. }
                | WorldfileSection::ModuleAdd { source, .. } => source.C(),
                WorldfileSection::ScriptFragment { source } => source.C(),
                // An expression unit is an expression, not a statement, which
                // `debuglog` makes it one of to be parsed as the rest are.
                WorldfileSection::ScriptExpr { source } => format!("debuglog {}", source.trim()),
                _ => continue,
            };
            let source = bct::input::Source::new(&db, source_text);
            let parsed = datalove_datafun_parser::parse_integration_test(&db, source);
            walk_statements(&db, &parsed.body(&db).arena, parsed.statements(&db), &TypeParams::default(), &mut cov);
        }
    }

    cov
}

/// Report what the generator writes, and fail on anything it writes that is
/// written down here as something it does not.
#[test]
fn test_language_coverage() {
    let seeds = env_seeds("WORLDGEN_COVERAGE", FIRST_SEED, SEEDS);
    let cov = measure(&seeds);

    let categories: [(&str, &[&str]); 6] = [
        ("statement", ALL_STATEMENTS),
        ("expr", ALL_EXPRS),
        ("binop", ALL_BINOPS),
        ("unop", ALL_UNOPS),
        ("param_mode", ALL_PARAM_MODES),
        ("type", ALL_TYPES),
    ];

    let expected_missing: BTreeSet<(&str, &str)> = NOT_YET_GENERATED
        .iter()
        .map(|(category, kind, _)| (*category, *kind))
        .collect();

    let sometimes: BTreeSet<(&str, &str)> = SOMETIMES_GENERATED
        .iter()
        .map(|(category, kind, _)| (*category, *kind))
        .collect();

    let mut uncovered = Vec::new();
    let mut unexpectedly_covered = Vec::new();

    println!("Language coverage over {} worldfiles:", seeds.count);
    for (category, kinds) in categories {
        println!("  {}:", category);
        for kind in kinds {
            let count = cov.count(category, kind);
            let listed = expected_missing.contains(&(category, *kind));
            let sometimes_listed = sometimes.contains(&(category, *kind));
            match (count, listed) {
                (0, false) if !sometimes_listed => {
                    uncovered.push(format!("{} {}", category, kind))
                }
                (_, true) if count > 0 => {
                    unexpectedly_covered.push(format!("{} {}", category, kind))
                }
                _ => {}
            }
            let note = if sometimes_listed {
                "   (sometimes)"
            } else if count == 0 {
                "   (never)"
            } else {
                ""
            };
            println!("    {:<16}{:>8}{}", kind, count, note);
        }
    }

    println!("  shape:");
    for shape in ALL_SHAPES {
        let count = cov.count("shape", shape);
        let note = if count == 0 { "   (never)" } else { "" };
        println!("    {:<32}{:>8}{}", shape, count, note);
        let listed = expected_missing.contains(&("shape", *shape));
        match (count, listed) {
            (0, false) => uncovered.push(format!("shape {}", shape)),
            (_, true) if count > 0 => unexpectedly_covered.push(format!("shape {}", shape)),
            _ => {}
        }
    }

    println!(
        "  (type parameter references, which parse as aliases: {})",
        cov.count("type", "(type parameter)")
    );

    assert!(
        uncovered.is_empty() || !seeds.is_default(),
        "these are never generated and are not written down in NOT_YET_GENERATED:\n  {}\n\
         Either make the generator write them, or add them to the list with a reason.",
        uncovered.join("\n  ")
    );

    assert!(
        unexpectedly_covered.is_empty(),
        "these are written down in NOT_YET_GENERATED but the generator does write them:\n  {}\n\
         Take them off the list.",
        unexpectedly_covered.join("\n  ")
    );
}

/// How many worldfiles the floors below are counted over.
///
/// More than the roll needs, because a floor is a number rather than a yes: a
/// count that averages a dozen over fifty worldfiles came back three often
/// enough to fail on nothing having changed. Raised again for the same reason
/// -- the rarer forms swing by more than half their average at a hundred --
/// and the floors below are set near a third of what they measure rather than
/// just under it.
const FLOOR_SEEDS: u64 = 200;

/// The constructs the generator is meant to lean on, with enough of each that
/// a seed is likely to exercise them.
///
/// Separate from the roll above, which only asks whether a thing happens at
/// all. Something that happens once in three hundred worldfiles is covered in
/// the sense that the parser has seen it and not in any sense that matters.
#[test]
fn test_core_constructs_are_common() {
    let seeds = env_seeds("WORLDGEN_COVERAGE", FIRST_SEED, FLOOR_SEEDS);
    let cov = measure(&seeds);

    // (category, kind, how many across FLOOR_SEEDS worldfiles). Each is set
    // well under what it measures, so that noise cannot trip it and a real
    // loss can.
    let floors: &[(&str, &str, usize)] = &[
        ("statement", "Let", 200),
        ("statement", "Var", 20),
        ("statement", "Set", 5),
        ("statement", "Fun", 100),
        ("statement", "Ret", 50),
        ("statement", "If", 5),
        ("statement", "Loop", 2),
        ("statement", "DebugLog", 10),
        ("expr", "FunctionCall", 100),
        ("expr", "List", 20),
        ("expr", "Set", 10),
        ("expr", "Map", 10),
        ("expr", "Tuple", 8),
        ("expr", "Some", 10),
        ("type", "List", 20),
        ("type", "Option", 20),
        ("type", "Map", 10),
        // These reached zero between runs before they were reached for
        // deliberately rather than waiting on two rolls to coincide.
        ("shape", "if with a binding", 15),
        ("shape", "if with an error binding", 4),
        ("expr", "TryOption", 4),
        ("expr", "TryResult", 3),
        // Under the engines' config, where loops, std calls and binding
        // access take a share, about 29 over these seeds.
        ("statement", "Match", 10),
        ("statement", "Continue", 4),
        // Rarer over these seeds than over the roll's: a field off a call
        // wants a callable answering with a tuple or a struct, and how often
        // that happens is not even across seeds.
        ("expr", "FieldProj", 2),
        ("statement", "Const", 100),
        ("expr", "EnumLiteral", 30),
    ];

    let mut thin = Vec::new();
    for (category, kind, floor) in floors {
        let count = cov.count(category, kind);
        if count < *floor {
            thin.push(format!("{} {}: {} < {}", category, kind, count, floor));
        }
    }

    for line in &thin {
        println!("thin: {line}");
    }
    assert!(
        thin.is_empty() || !seeds.is_default(),
        "these got rarer than they were:\n  {}",
        thin.join("\n  ")
    );
}
