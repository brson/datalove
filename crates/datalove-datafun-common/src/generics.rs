//! Matching type parameters against the types a call site supplies.
//!
//! A generic signature is an ordinary type with `Type::Var` sitting wherever
//! the source wrote a type parameter, at any depth. Binding a call is then a
//! walk down two types in step: the parameter's and the argument's. Where the
//! parameter has a `Var`, whatever the argument has there is what that
//! parameter stands for; everywhere else the two shapes are simply compared,
//! and disagreements are left for the caller's ordinary type check to report.


use rmx::prelude::*;
use bct::text::InternedText;
use datalove_datalit as datalit;
use datalit::tycheck::Type;

use salsa::Database as Db;

/// What the type parameters of one call were bound to.
pub type TypeParamBindings<'db> = bct::lookup::LookupMap<InternedText<'db>, Type<'db>>;

/// Bind the type parameters in `param` from the corresponding parts of `arg`.
///
/// Nothing here reports. The first argument reaching a parameter fixes it and
/// later ones do not disturb it, and every argument is then checked against
/// the parameter type with the bindings applied, which is the pass that knows
/// which expression to blame. Deciding a disagreement here would be wrong as
/// well as redundant: an argument's synthesized type is not what it will be
/// checked at, so `unwrap_or(ok_u32, 99)` would look like `u32` against `int`
/// when `99` checks against `u32` perfectly well.
pub fn bind_type_params<'db>(
    db: &'db dyn Db,
    param: &Type<'db>,
    arg: &Type<'db>,
    bindings: &mut TypeParamBindings<'db>,
) {
    match (param, arg) {
        (Type::Var(name), found) => {
            bindings.entry(*name).or_insert_with(|| found.C());
        }

        (Type::List(p), Type::List(a)) => {
            bind_type_params(db, &p.element_type, &a.element_type, bindings)
        }
        (Type::Set(p), Type::Set(a)) => {
            bind_type_params(db, &p.element_type, &a.element_type, bindings)
        }
        (Type::Option(p), Type::Option(a)) => {
            bind_type_params(db, &p.inner_type, &a.inner_type, bindings)
        }
        (Type::Result(p), Type::Result(a)) => {
            bind_type_params(db, &p.inner_type, &a.inner_type, bindings)
        }
        (Type::Tensor(p), Type::Tensor(a)) if p.rank == a.rank => {
            bind_type_params(db, &p.element_type, &a.element_type, bindings)
        }
        (Type::Term(p), Type::Term(a)) if p.name == a.name => {
            bind_type_params(db, &p.payload, &a.payload, bindings)
        }

        (Type::Map(p), Type::Map(a)) => {
            bind_type_params(db, &p.key_type, &a.key_type, bindings);
            bind_type_params(db, &p.value_type, &a.value_type, bindings);
        }

        (Type::AnonTuple(p), Type::AnonTuple(a)) => {
            for (pf, af) in p.fields.iter().zip(a.fields.iter()) {
                bind_type_params(db, pf, af, bindings);
            }
        }

        (Type::AnonStruct(p), Type::AnonStruct(a)) => {
            for (pf, af) in p.fields.iter().zip(a.fields.iter()) {
                if pf.name != af.name {
                    return;
                }
                bind_type_params(db, &pf.ty, &af.ty, bindings);
            }
        }

        (Type::Table(p), Type::Table(a)) => {
            for (pc, ac) in p.columns.iter().zip(a.columns.iter()) {
                if pc.name != ac.name {
                    return;
                }
                bind_type_params(db, &pc.ty, &ac.ty, bindings);
            }
        }

        (Type::Enum(p), Type::Enum(a)) => {
            for (pv, av) in p.variants.iter().zip(a.variants.iter()) {
                if pv.name != av.name {
                    return;
                }
                if let (Some(pp), Some(ap)) = (&pv.payload, &av.payload) {
                    bind_type_params(db, pp, ap, bindings);
                }
            }
        }

        // Either the parameter holds no type parameter here, or the two shapes
        // disagree. Both are for the argument check to speak to.
        _ => {}
    }
}

/// Replace every bound type parameter in `ty` with what it was bound to.
///
/// A parameter the call site never pinned down is left alone, so it reaches
/// the argument check still written as `T` and is reported that way.
pub fn substitute_type_params<'db>(
    ty: &Type<'db>,
    bindings: &TypeParamBindings<'db>,
) -> Type<'db> {
    let sub = |t: &Type<'db>| Box::new(substitute_type_params(t, bindings));

    match ty {
        Type::Var(name) => bindings.get(name).cloned().unwrap_or_else(|| ty.C()),

        Type::List(t) => Type::List(datalit::tycheck::TypeList {
            element_type: sub(&t.element_type),
        }),
        Type::Set(t) => Type::Set(datalit::tycheck::TypeSet {
            element_type: sub(&t.element_type),
        }),
        Type::Option(t) => Type::Option(datalit::tycheck::TypeOption {
            inner_type: sub(&t.inner_type),
        }),
        Type::Result(t) => Type::Result(datalit::tycheck::TypeResult {
            inner_type: sub(&t.inner_type),
        }),
        Type::Tensor(t) => Type::Tensor(datalit::tycheck::TypeTensor {
            element_type: sub(&t.element_type),
            rank: t.rank,
        }),
        Type::Term(t) => Type::Term(datalit::tycheck::TypeTerm {
            name: t.name,
            payload: sub(&t.payload),
        }),
        Type::Map(t) => Type::Map(datalit::tycheck::TypeMap {
            key_type: sub(&t.key_type),
            value_type: sub(&t.value_type),
        }),

        Type::AnonTuple(t) => Type::AnonTuple(datalit::tycheck::TypeAnonTuple {
            fields: t.fields.iter().map(|f| substitute_type_params(f, bindings)).collect(),
        }),
        Type::AnonStruct(t) => Type::AnonStruct(datalit::tycheck::TypeAnonStruct {
            fields: t.fields.iter()
                .map(|f| datalit::tycheck::TypeNamedField { name: f.name, ty: sub(&f.ty) })
                .collect(),
        }),
        Type::Table(t) => Type::Table(datalit::tycheck::TypeTable {
            columns: t.columns.iter()
                .map(|c| datalit::tycheck::TypeNamedField { name: c.name, ty: sub(&c.ty) })
                .collect(),
        }),
        Type::Enum(t) => Type::Enum(datalit::tycheck::TypeEnum {
            variants: t.variants.iter()
                .map(|v| datalit::tycheck::TypeEnumVariant {
                    name: v.name,
                    payload: v.payload.as_ref().map(|p| sub(p)),
                })
                .collect(),
        }),

        Type::Rec(t) => Type::Rec(datalit::tycheck::TypeRec { name: t.name, body: sub(&t.body) }),

        Type::Bool | Type::U8 | Type::I8 | Type::U16 | Type::I16
        | Type::U32 | Type::I32 | Type::U64 | Type::I64
        | Type::Index | Type::Offset | Type::F32 | Type::F64
        | Type::Int | Type::String | Type::Temporal(_) | Type::Data | Type::Error
        | Type::Atom(_) | Type::RecVar(_) => ty.C(),
    }
}

/// Whether a type parameter appears anywhere in a type.
///
/// A signature holding one of these is generic at that position, so the call
/// site has to hand a descriptor for what it binds there.
pub fn contains_type_param(ty: &Type<'_>) -> bool {
    match ty {
        Type::Var(_) => true,

        Type::List(t) => contains_type_param(&t.element_type),
        Type::Set(t) => contains_type_param(&t.element_type),
        Type::Option(t) => contains_type_param(&t.inner_type),
        Type::Result(t) => contains_type_param(&t.inner_type),
        Type::Tensor(t) => contains_type_param(&t.element_type),
        Type::Term(t) => contains_type_param(&t.payload),
        Type::Map(t) => {
            contains_type_param(&t.key_type) || contains_type_param(&t.value_type)
        }

        Type::AnonTuple(t) => t.fields.iter().any(contains_type_param),
        Type::AnonStruct(t) => t.fields.iter().any(|f| contains_type_param(&f.ty)),
        Type::Table(t) => t.columns.iter().any(|c| contains_type_param(&c.ty)),
        Type::Enum(t) => t.variants.iter().any(|v| {
            v.payload.as_ref().is_some_and(|p| contains_type_param(p))
        }),
        Type::Rec(t) => contains_type_param(&t.body),

        Type::Bool | Type::U8 | Type::I8 | Type::U16 | Type::I16
        | Type::U32 | Type::I32 | Type::U64 | Type::I64
        | Type::Index | Type::Offset | Type::F32 | Type::F64
        | Type::Int | Type::String | Type::Temporal(_) | Type::Data | Type::Error
        | Type::Atom(_) | Type::RecVar(_) => false,
    }
}

/// Whether one particular type parameter appears anywhere in a type.
///
/// Asked of a native's parameters, to find out whether an argument will bring
/// the type along. A descriptor is structural, so a parameter under a
/// collection or an option is named by the descriptor of the whole and does
/// not need one of its own.
pub fn mentions_type_param<'db>(ty: &Type<'db>, name: InternedText<'db>) -> bool {
    match ty {
        Type::Var(v) => *v == name,

        Type::List(t) => mentions_type_param(&t.element_type, name),
        Type::Set(t) => mentions_type_param(&t.element_type, name),
        Type::Option(t) => mentions_type_param(&t.inner_type, name),
        Type::Result(t) => mentions_type_param(&t.inner_type, name),
        Type::Tensor(t) => mentions_type_param(&t.element_type, name),
        Type::Term(t) => mentions_type_param(&t.payload, name),
        Type::Map(t) => {
            mentions_type_param(&t.key_type, name) || mentions_type_param(&t.value_type, name)
        }

        Type::AnonTuple(t) => t.fields.iter().any(|f| mentions_type_param(f, name)),
        Type::AnonStruct(t) => t.fields.iter().any(|f| mentions_type_param(&f.ty, name)),
        Type::Table(t) => t.columns.iter().any(|c| mentions_type_param(&c.ty, name)),
        Type::Enum(t) => t.variants.iter().any(|v| {
            v.payload.as_ref().is_some_and(|p| mentions_type_param(p, name))
        }),
        Type::Rec(t) => mentions_type_param(&t.body, name),

        Type::Bool | Type::U8 | Type::I8 | Type::U16 | Type::I16
        | Type::U32 | Type::I32 | Type::U64 | Type::I64
        | Type::Index | Type::Offset | Type::F32 | Type::F64
        | Type::Int | Type::String | Type::Temporal(_) | Type::Data | Type::Error
        | Type::Atom(_) | Type::RecVar(_) => false,
    }
}

/// The first type parameter a set or map would have to order and cannot.
///
/// A set keeps its elements in order and a map keeps its keys in order, so a
/// collection written over a type parameter asks that parameter for an
/// ordering. `ordered` says which parameters have promised one; a parameter in
/// such a position that has not is what comes back.
///
/// The whole of an element or key type is looked at, not just its head: a
/// `#{?T}` orders its options by their payloads, so `T` is asked for one too.
/// A map's values are not, since nothing puts them in order.
pub fn first_unordered_collection_key<'db>(
    ty: &Type<'db>,
    ordered: &dyn Fn(InternedText<'db>) -> bool,
) -> Option<InternedText<'db>> {
    match ty {
        Type::Set(t) => first_unordered_param(&t.element_type, ordered)
            .or_else(|| first_unordered_collection_key(&t.element_type, ordered)),
        Type::Map(t) => first_unordered_param(&t.key_type, ordered)
            .or_else(|| first_unordered_collection_key(&t.key_type, ordered))
            .or_else(|| first_unordered_collection_key(&t.value_type, ordered)),

        Type::List(t) => first_unordered_collection_key(&t.element_type, ordered),
        Type::Tensor(t) => first_unordered_collection_key(&t.element_type, ordered),
        Type::Option(t) => first_unordered_collection_key(&t.inner_type, ordered),
        Type::Result(t) => first_unordered_collection_key(&t.inner_type, ordered),
        Type::Term(t) => first_unordered_collection_key(&t.payload, ordered),
        Type::AnonTuple(t) => t.fields.iter()
            .find_map(|f| first_unordered_collection_key(f, ordered)),
        Type::AnonStruct(t) => t.fields.iter()
            .find_map(|f| first_unordered_collection_key(&f.ty, ordered)),
        Type::Table(t) => t.columns.iter()
            .find_map(|c| first_unordered_collection_key(&c.ty, ordered)),
        Type::Enum(t) => t.variants.iter().find_map(|v| {
            v.payload.as_ref().and_then(|p| first_unordered_collection_key(p, ordered))
        }),

        _ => None,
    }
}

/// The first type parameter anywhere in a type that has not promised an order.
fn first_unordered_param<'db>(
    ty: &Type<'db>,
    ordered: &dyn Fn(InternedText<'db>) -> bool,
) -> Option<InternedText<'db>> {
    match ty {
        Type::Var(name) => (!ordered(*name)).then_some(*name),

        Type::List(t) => first_unordered_param(&t.element_type, ordered),
        Type::Set(t) => first_unordered_param(&t.element_type, ordered),
        Type::Tensor(t) => first_unordered_param(&t.element_type, ordered),
        Type::Option(t) => first_unordered_param(&t.inner_type, ordered),
        Type::Result(t) => first_unordered_param(&t.inner_type, ordered),
        Type::Term(t) => first_unordered_param(&t.payload, ordered),
        Type::Map(t) => first_unordered_param(&t.key_type, ordered)
            .or_else(|| first_unordered_param(&t.value_type, ordered)),
        Type::AnonTuple(t) => t.fields.iter().find_map(|f| first_unordered_param(f, ordered)),
        Type::AnonStruct(t) => t.fields.iter()
            .find_map(|f| first_unordered_param(&f.ty, ordered)),
        Type::Table(t) => t.columns.iter().find_map(|c| first_unordered_param(&c.ty, ordered)),
        Type::Enum(t) => t.variants.iter().find_map(|v| {
            v.payload.as_ref().and_then(|p| first_unordered_param(p, ordered))
        }),

        _ => None,
    }
}

