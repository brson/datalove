//! Expression checking (bidirectional typechecking).
//!
//! Provides check_expr for checking expressions against expected types,
//! and helpers for checking collection elements.
//!
//! Organization (parallel to datalit/tycheck/check.rs):
//! 1. Element checking helper - type compatibility for collection elements
//! 2. Main check_expr function - entry point for type checking
//! 3. Collection checking helpers - list, set, map, tensor, tuple, struct, enum

use datalove_diagnostic_codes::{Code, FCode, TCode};
use rmx::prelude::*;
use datalove_datafun_ast::ast::*;
use datalove_datalit as datalit;
use crate::context::TypeContext;
use crate::types::*;

pub use crate::{Type, TypeError};

// ============================================================================
// Type Checking
// ============================================================================

/// Check an expression against an expected type.
pub fn check_expr<'db>(
    ctx: &mut TypeContext<'db>,
    expr: ExprFun<'db>,
    expected: &Type<'db>,
) -> Result<(), TypeError> {
    if let Some(hinted) = crate::synthesize::written_hint(expr) {
        let checked = check_expr(ctx, hinted, expected);
        if let Some(ty) = ctx.expr_types.get(hinted).cloned() {
            ctx.store_expr_type(expr, &ty);
        }
        return checked;
    }
    let db = ctx.db;
    let expr_kind = expr.kind();

    // See `builds_from_parts`: a borrow of what is built is not a borrow of
    // its parts.
    if ctx.ref_context && crate::synthesize::builds_from_parts(&expr_kind) {
        ctx.ref_context = false;
        let result = check_expr(ctx, expr, expected);
        ctx.ref_context = true;
        return result;
    }

    // A hint says what the expression is, and it has to be what is expected.
    // Nothing converts on the way from one to the other: a `: u8 / 1` where a
    // `u32` is wanted is a mismatch, as a `u8` variable would be, and not a
    // `u32` with a hint that went unread.
    let hinted = match expr_kind.type_hint().cloned() {
        Some(type_hint) => Some(ctx.convert_hint(type_hint)?),
        None => None,
    };
    let checked = match &hinted {
        Some(hinted) if !types_equivalent_at_head(db, hinted, expected) => {
            let expected_str = type_to_string(db, expected);
            let hinted_str = type_to_string(db, hinted);
            Err(ctx.error_type_mismatch(expr, TCode::HintMismatch, &expected_str, &hinted_str, "the type hint disagrees with the expected type"))
        }
        _ => check_against(ctx, expr, expr_kind, expected),
    };
    // A hinted expression that does not check is still of the hint's type,
    // which is what it says it is, as datalit has it; its error is reported
    // all the same.
    if let (Some(hinted), Err(_)) = (&hinted, &checked) {
        ctx.store_expr_type(expr, hinted);
    }
    checked
}

/// Check an expression, its hint, if it has one, agreeing with `expected`.
fn check_against<'db>(
    ctx: &mut TypeContext<'db>,
    expr: ExprFun<'db>,
    expr_kind: &'db ExprFunKind<'db>,
    expected: &Type<'db>,
) -> Result<(), TypeError> {
    // Rule: Check-Roll - a value of a recursive type is built as a value of
    // its unfolding, and is of the recursive type. Anything else checks
    // against the recursive type as it is.
    if let Type::Datalit(rec @ datalit::tycheck::Type::Rec(_)) = expected {
        if builds_a_value(&expr_kind) {
            let unfolded = Type::Datalit(datalit::tycheck::expose(rec).into_owned());
            check_unhinted(ctx, expr, expr_kind, &unfolded)?;
            ctx.store_expr_type(expr, expected);
            return Ok(());
        }
    }

    check_unhinted(ctx, expr, expr_kind, expected)
}

/// Whether an expression is a literal that builds a value of its type from
/// parts, which a value of a recursive type is built as.
fn builds_a_value(kind: &ExprFunKind<'_>) -> bool {
    matches!(kind,
        ExprFunKind::None | ExprFunKind::Some(_) | ExprFunKind::Ok(_) | ExprFunKind::Er(_)
        | ExprFunKind::Table(_) | ExprFunKind::List(_) | ExprFunKind::Set(_) | ExprFunKind::Map(_)
        | ExprFunKind::Tensor(_) | ExprFunKind::Tuple(_)
        | ExprFunKind::AnonStruct(_) | ExprFunKind::Atom(_) | ExprFunKind::Term(_)
        | ExprFunKind::EnumLiteral(_))
}

/// Check an expression against an expected type, its hint, if it has one,
/// already checked.
fn check_unhinted<'db>(
    ctx: &mut TypeContext<'db>,
    expr: ExprFun<'db>,
    expr_kind: &'db ExprFunKind<'db>,
    expected: &Type<'db>,
) -> Result<(), TypeError> {
    let db = ctx.db;
    match expr_kind {
        // The file is checked against what is expected of it, so that its
        // literals take their types from there as any literal does.
        ExprFunKind::DataFile(file) => {
            crate::datafile::type_data_file(ctx, expr, &file, Some(expected)).map(|_| ())
        }

        // Handle None literals specially - they can check against any Option type.
        ExprFunKind::None => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::Option(_)) => {
                    // `none` checks against any option.
                    ctx.store_expr_type(expr, &expected);
                    Ok(())
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, "?_", "`none` is an option"))
                }
            }
        }

        // Handle Some expressions - check against Option type.
        ExprFunKind::Some(some_expr) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::Option(opt)) => {
                    // Check payload against inner type.
                    let expected_inner = Type::Datalit(*opt.inner_type.C());
                    check_expr(ctx, ctx.expr(some_expr.payload), &expected_inner)?;
                    ctx.store_expr_type(expr, &expected);
                    Ok(())
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, "?_", "`some` makes an option"))
                }
            }
        }

        // Handle Ok expressions - check against Result type.
        ExprFunKind::Ok(ok_expr) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::Result(res)) => {
                    // Check payload against inner type.
                    let expected_inner = Type::Datalit(*res.inner_type.C());
                    check_expr(ctx, ctx.expr(ok_expr.payload), &expected_inner)?;
                    ctx.store_expr_type(expr, &expected);
                    Ok(())
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, "!_", "`ok` makes a result"))
                }
            }
        }

        // Handle Er expressions - check against Result type.
        ExprFunKind::Er(er_expr) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::Result(_)) => {
                    // Check payload against Error type.
                    let error_ty = Type::Datalit(datalit::tycheck::Type::Error
                    );
                    check_expr(ctx, ctx.expr(er_expr.payload), &error_ty)?;
                    ctx.store_expr_type(expr, &expected);
                    Ok(())
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, "!_", "`er` makes a result"))
                }
            }
        }


        // Handle table expressions - check rows against expected column types.
        ExprFunKind::Table(table_expr) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::Table(table_ty)) => {
                    // Check rows against expected column types.
                    check_table_rows(ctx, expr, &table_expr.header, &table_expr.rows, table_ty)?;
                    ctx.store_expr_type(expr, &expected);
                    Ok(())
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    let actual_str = crate::infer::describe_unhinted(ctx, expr);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                }
            }
        }

        // Handle list expressions - check elements against expected element type.
        ExprFunKind::List(list_expr) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::List(_)) => {
                    // Check elements against expected element type (with coercion).
                    check_list_elements(ctx, &list_expr.elements, &expected)?;
                    ctx.store_expr_type(expr, &expected);
                    Ok(())
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    let actual_str = crate::infer::describe_unhinted(ctx, expr);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                }
            }
        }

        // Handle set expressions - check elements against expected element type.
        ExprFunKind::Set(set_expr) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::Set(_)) => {
                    // Check elements against expected element type (with coercion).
                    check_set_elements(ctx, &set_expr.elements, &expected)?;
                    ctx.store_expr_type(expr, &expected);
                    Ok(())
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    let actual_str = crate::infer::describe_unhinted(ctx, expr);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                }
            }
        }

        // Handle map expressions - check entries against expected key/value types.
        ExprFunKind::Map(map_expr) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::Map(_)) => {
                    // Check entries against expected key/value types (with coercion).
                    check_map_entries(ctx, &map_expr.entries, &expected)?;
                    ctx.store_expr_type(expr, &expected);
                    Ok(())
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    let actual_str = crate::infer::describe_unhinted(ctx, expr);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                }
            }
        }

        // Handle tensor expressions - check elements against expected element type.
        ExprFunKind::Tensor(tensor_expr) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::Tensor(_)) => {
                    // Check shape and elements against expected type.
                    check_tensor_shape_and_elements(ctx, expr, tensor_expr.C(), &expected)?;
                    ctx.store_expr_type(expr, &expected);
                    Ok(())
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    let actual_str = crate::infer::describe_unhinted(ctx, expr);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                }
            }
        }

        // Handle tuple expressions - check elements against expected field types.
        ExprFunKind::Tuple(tuple_expr) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::AnonTuple(_)) => {
                    // Check elements against expected field types.
                    check_tuple_elements(ctx, expr, &tuple_expr.elements, &expected)?;
                    ctx.store_expr_type(expr, &expected);
                    Ok(())
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    let actual_str = crate::infer::describe_unhinted(ctx, expr);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                }
            }
        }

        // Handle struct expressions - check fields against expected field types.
        ExprFunKind::AnonStruct(struct_expr) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::AnonStruct(_)) => {
                    // Check fields against expected field types.
                    check_struct_fields(ctx, expr, &struct_expr.fields, &expected)?;
                    ctx.store_expr_type(expr, &expected);
                    Ok(())
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    let actual_str = crate::infer::describe_unhinted(ctx, expr);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                }
            }
        }

        // Handle integer literals specially - they can coerce to expected integer types.
        ExprFunKind::Int(int_expr) => {
            match expected {
                Type::Datalit(expected_datalit_ty) => {
                    // An integer type takes the literal if the value fits.
                    // A float does not take one at all - there is no implicit
                    // conversion between the two families - so it falls
                    // through to the mismatch below rather than reaching a
                    // range check that has no answer for it.
                    if is_fixed_int_type(expected) || is_bigint_type(expected) {
                        // Validate the literal value fits in the expected type.
                        let value_str = int_expr.value.as_str(db);
                        check_int_fits_type(value_str, expected_datalit_ty)
                            .map_err(|_| ctx.error_literal_out_of_range(expr, false, expected_datalit_ty))?;
                        ctx.store_expr_type(expr, &expected);
                        return Ok(());
                    }
                    // Otherwise, synthesize and compare.
                    let synthesized = synthesize_for_subsumption(ctx, expr)?;
                    if types_equivalent_at_head(db, &synthesized, expected) {
                        ctx.store_expr_type(expr, &synthesized);
                        Ok(())
                    } else {
                        let expected_str = type_to_string(db, expected);
                        let actual_str = type_to_string(db, &synthesized);
                        Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                    }
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    let actual_str = crate::infer::describe_unhinted(ctx, expr);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                }
            }
        }

        // A temporal literal checks against the type its form names, and a
        // duration with time units only against `span` as well.
        ExprFunKind::Temporal(t) => {
            if let Type::Datalit(expected_dt) = expected {
                let kind = datalit::tycheck::temporal_literal_kind(&t.literal, expected_dt);
                if *expected_dt == datalit::tycheck::Type::Temporal(kind) {
                    if t.literal.value(kind).is_err() {
                        return Err(ctx.error_temporal_out_of_range(expr, expected_dt));
                    }
                    ctx.store_expr_type(expr, &expected);
                    return Ok(());
                }
            }
            let synthesized = synthesize_for_subsumption(ctx, expr)?;
            let expected_str = type_to_string(db, expected);
            let actual_str = type_to_string(db, &synthesized);
            Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
        }

        // A float literal checks against either float type, and nothing else.
        ExprFunKind::Float(_) => {
            if is_float_type(expected) {
                ctx.store_expr_type(expr, &expected);
                return Ok(());
            }
            let synthesized = synthesize_for_subsumption(ctx, expr)?;
            let expected_str = type_to_string(db, expected);
            let actual_str = type_to_string(db, &synthesized);
            Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
        }

        // Handle hex literals specially - they can coerce to expected integer types.
        ExprFunKind::Hex(hex_expr) => {
            match expected {
                Type::Datalit(expected_datalit_ty) => {
                    // A hex literal is an unsigned integer, or a float's bits,
                    // as it is in datalit. It does not check against a signed
                    // type, where what it spells would depend on the width.
                    if is_unsigned_int_type(expected) || is_bigint_type(expected) || is_float_type(expected) {
                        let value_str = hex_expr.value.as_str(db);
                        check_hex_fits_type(value_str, expected_datalit_ty)
                            .map_err(|_| ctx.error_literal_out_of_range(expr, true, expected_datalit_ty))?;
                        ctx.store_expr_type(expr, &expected);
                        return Ok(());
                    }
                    // Otherwise, synthesize and compare.
                    let synthesized = synthesize_for_subsumption(ctx, expr)?;
                    if types_equivalent_at_head(db, &synthesized, expected) {
                        ctx.store_expr_type(expr, &synthesized);
                        Ok(())
                    } else {
                        let expected_str = type_to_string(db, expected);
                        let actual_str = type_to_string(db, &synthesized);
                        Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                    }
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    let actual_str = crate::infer::describe_unhinted(ctx, expr);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                }
            }
        }

        // Handle unary negation against a numeric type.
        //
        // A negated literal is still a literal: the sign says nothing about
        // the width, so the expected type reaches through the negation to the
        // operand, the same as it would without one.
        ExprFunKind::UnaryOp(unary) if unary.op == UnaryOp::Neg => {
            // An integer literal is checked with its sign attached, since
            // that is what decides the range: -2147483648 is an i32 even
            // though 2147483648 is not, and -5 is no u32 even though 5 is.
            // This is how datalit reads a signed literal, which carries its
            // sign in the token rather than under an operator.
            //
            // Only a bare literal: one under a hint has the type the hint
            // gives it, and is checked as anything else is, so that
            // `-(: string / 8)` is no `i8`.
            if let (Type::Datalit(expected_datalit_ty), ExprFunKind::Int(int_expr)) =
                (expected, expr.at(unary.operand).kind())
            {
                if is_fixed_int_type(expected) {
                    let negated = format!("-{}", int_expr.value.as_str(db));
                    check_int_fits_type(&negated, expected_datalit_ty)
                        .map_err(|_| ctx.error_literal_out_of_range(expr, false, expected_datalit_ty))?;
                    ctx.store_expr_type(ctx.expr(unary.operand), expected);
                    ctx.store_expr_type(expr, expected);
                    return Ok(());
                }
            }
            // A float negates to its own type, so the expected width reaches
            // the operand, and so does a type parameter bounded to the floats,
            // which is checked as each of its instances would be. The operand
            // is only read, as when the negation is synthesized, so it is
            // borrowed: `-(mk().r!)` reads a field of a temporary either way.
            let float_bounded = crate::synthesize::operand_bound(ctx, expected)
                == Some(datalove_datafun_ast::ast::TypeBound::Float);
            if is_float_type(expected) || float_bounded {
                let old_ref_context = ctx.ref_context;
                ctx.ref_context = true;
                let checked = check_expr(ctx, ctx.expr(unary.operand), expected);
                ctx.ref_context = old_ref_context;
                checked?;
                ctx.store_expr_type(expr, expected);
                return Ok(());
            }
            // Anything else is negated as it is synthesized, which takes an
            // int and refuses a fixed-width integer: bare `-` is not defined
            // there, only `-?` and `-!`.
            let synthesized = synthesize_for_subsumption(ctx, expr)?;
            if types_equivalent_at_head(db, &synthesized, expected) {
                ctx.store_expr_type(expr, &synthesized);
                return Ok(());
            }
            let expected_str = type_to_string(db, expected);
            let actual_str = type_to_string(db, &synthesized);
            Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
        }

        // Handle clone/coerce operator (@) - explicit lossless conversion.
        ExprFunKind::CloneCoerce(cc_expr) => {
            // @ borrows its operand, so set ref_context to allow non-copy projections.
            let old_ref_context = ctx.ref_context;
            ctx.ref_context = true;
            let operand_ty = ctx.synthesize_expr(ctx.expr(cc_expr.operand));
            ctx.ref_context = old_ref_context;
            let operand_ty = operand_ty?;

            // Check if the conversion is valid using can_clone_coerce_to.
            if can_clone_coerce_to(&operand_ty, expected, db) {
                ctx.store_expr_type(expr, expected);
                return Ok(());
            }

            // Conversion not valid - report error.
            let expected_str = type_to_string(db, expected);
            let actual_str = type_to_string(db, &operand_ty);
            Err(ctx.error_type_mismatch(expr, FCode::BadAdapt, &expected_str, &actual_str, "@ operator cannot convert between these types"))
        }

        // An operator whose result has its operands' type passes what is
        // expected of the result to each operand. This is what lets `@` appear
        // in an operand, which needs a target to know what it widens to:
        // `let s: int = a@ + b@` widens both to `int`, even where `a` and `b`
        // differ and so could not have agreed on a type by themselves. A
        // comparison's result is a `bool`, which says nothing about its
        // operands, so it passes nothing on.
        ExprFunKind::BinOp(binop) => {
            if crate::infer::yields_operand_type(binop.op) {
                crate::infer::expect(ctx, expr.at(binop.lhs), expected);
                crate::infer::expect(ctx, expr.at(binop.rhs), expected);
            }
            // Note: Bare arithmetic on fixed ints is a type error - they must use
            // @ to widen first, or use checked/optional operators (+!, +?, etc.).
            let synthesized = synthesize_for_subsumption(ctx, expr)?;
            if types_equivalent_at_head(db, &synthesized, expected) {
                ctx.store_expr_type(expr, &synthesized);
                return Ok(());
            }
            Err(ctx.error_type_mismatch_with_types(expr, FCode::Mismatch, expected, &synthesized, "type mismatch"))
        }

        // Handle atom expressions - check against expected Atom or Enum type.
        ExprFunKind::Atom(atom_expr) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::Atom(expected_atom)) => {
                    if atom_expr.name == expected_atom.name {
                        ctx.store_expr_type(expr, expected);
                        Ok(())
                    } else {
                        let expected_str = type_to_string(db, expected);
                        let actual_str = format!("atom {}", atom_expr.name.as_str(db));
                        Err(ctx.error_type_mismatch(expr, TCode::VariantMismatch, &expected_str, &actual_str, "atom name mismatch"))
                    }
                }
                Type::Datalit(datalit::tycheck::Type::Enum(enum_ty)) => {
                    // Check that atom name exists as a variant with no payload.
                    let found = enum_ty.variants.iter().any(|v| {
                        v.name == atom_expr.name && v.payload.is_none()
                    });
                    if found {
                        ctx.store_expr_type(expr, expected);
                        Ok(())
                    } else {
                        let expected_str = type_to_string(db, expected);
                        let actual_str = format!("atom {}", atom_expr.name.as_str(db));
                        Err(ctx.error_type_mismatch(expr, TCode::VariantMismatch, &expected_str, &actual_str, "atom not a variant of this enum"))
                    }
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    let actual_str = crate::infer::describe_unhinted(ctx, expr);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                }
            }
        }

        // Handle term expressions - check against expected Term or Enum type.
        ExprFunKind::Term(term_expr) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::Term(expected_term)) => {
                    if term_expr.name == expected_term.name {
                        // Check payload against expected payload type.
                        let expected_payload = Type::Datalit(*expected_term.payload.C());
                        check_expr(ctx, ctx.expr(term_expr.payload), &expected_payload)?;
                        ctx.store_expr_type(expr, expected);
                        Ok(())
                    } else {
                        let expected_str = type_to_string(db, expected);
                        let actual_str = format!("term {}", term_expr.name.as_str(db));
                        Err(ctx.error_type_mismatch(expr, TCode::VariantMismatch, &expected_str, &actual_str, "term name mismatch"))
                    }
                }
                Type::Datalit(datalit::tycheck::Type::Enum(enum_ty)) => {
                    // Find variant by name with payload.
                    let variant = enum_ty.variants.iter().find(|v| v.name == term_expr.name);
                    match variant {
                        Some(v) => {
                            match &v.payload {
                                Some(payload_ty) => {
                                    let expected_payload = Type::Datalit(*payload_ty.C());
                                    check_expr(ctx, ctx.expr(term_expr.payload), &expected_payload)?;
                                    ctx.store_expr_type(expr, expected);
                                    Ok(())
                                }
                                None => {
                                    let expected_str = type_to_string(db, expected);
                                    let actual_str = format!("term {}", term_expr.name.as_str(db));
                                    Err(ctx.error_type_mismatch(expr, TCode::VariantMismatch, &expected_str, &actual_str, "variant has no payload but term expression has one"))
                                }
                            }
                        }
                        None => {
                            let expected_str = type_to_string(db, expected);
                            let actual_str = format!("term {}", term_expr.name.as_str(db));
                            Err(ctx.error_type_mismatch(expr, TCode::VariantMismatch, &expected_str, &actual_str, "term not a variant of this enum"))
                        }
                    }
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    let actual_str = crate::infer::describe_unhinted(ctx, expr);
                    Err(ctx.error_type_mismatch(expr, FCode::Mismatch, &expected_str, &actual_str, "type mismatch"))
                }
            }
        }

        // Handle enum literal expressions - check inner variant against expected enum.
        // A hinted expression checks its inner against the outer expectation.
        // The hint is what `synthesize` returns for it, and reaching here
        // means something outside already said what the type must be, so
        // agreement between the two is checked where the two meet.
        ExprFunKind::Hinted(hinted) => {
            check_expr(ctx, ctx.expr(hinted.inner), expected)?;
            ctx.store_expr_type(expr, expected);
            Ok(())
        }

        ExprFunKind::EnumLiteral(enum_lit) => {
            match expected {
                Type::Datalit(datalit::tycheck::Type::Enum(_)) => {
                    // Check the inner variant expression against the expected enum type.
                    check_expr(ctx, ctx.expr(enum_lit.variant), expected)?;
                    ctx.store_expr_type(expr, expected);
                    Ok(())
                }
                _ => {
                    let expected_str = type_to_string(db, expected);
                    Err(ctx.error_worded(
                        crate::ErrorSite::Expr(expr.key()),
                        TCode::EnumLiteralNotEnum,
                        fmt!("an enum literal is a value of an enum, and `{expected_str}` is not one"),
                        "an enum literal",
                        None,
                    ))
                }
            }
        }

        // For other non-datalit expressions, use synthesis + comparison.
        // No implicit widening - numeric conversions require @.
        // A call is checked rather than only synthesized, so that what the call
        // site expects can fix a type parameter no argument reached.
        ExprFunKind::FunctionCall(call) => {
            let synthesized = crate::synthesize::synthesize_function_call_expecting(
                ctx, expr, call, Some(expected),
            )?;
            // `ctx.synthesize_expr` is what usually records this, and going
            // straight to the call skips it. Lowering reads the table and
            // panics rather than guessing.
            ctx.store_expr_type(expr, &synthesized);
            if types_equivalent_at_head(db, &synthesized, expected) {
                return Ok(());
            }
            Err(ctx.error_type_mismatch_with_types(expr, FCode::Mismatch, expected, &synthesized, "type mismatch"))
        }

        _ => {
            let synthesized = synthesize_for_subsumption(ctx, expr)?;

            // Check for exact type match first.
            if types_equivalent_at_head(db, &synthesized, expected) {
                ctx.store_expr_type(expr, &synthesized);
                return Ok(());
            }

            Err(ctx.error_type_mismatch_with_types(expr, FCode::Mismatch, expected, &synthesized, "type mismatch"))
        }
    }
}

// ============================================================================
// Collection Checking Helpers
// ============================================================================

/// Check list elements against expected type.
pub fn check_list_elements<'db>(
    ctx: &mut TypeContext<'db>,
    elements: &[ExprId],
    expected_ty: &Type<'db>,
) -> Result<(), TypeError> {
    let db = ctx.db;

    // Unwrap Option/Result wrappers to get the actual list type.
    let inner_ty = unwrap_wrapper_types(db, expected_ty);

    // Extract the element type from the list type.
    // Callers ensure expected_ty is a List type before calling.
    let expected_elem_ty = match inner_ty {
        Type::Datalit(datalit::tycheck::Type::List(list_ty)) => {
            Type::Datalit((*list_ty.element_type).C())
        }
        _ => unreachable!("check_list_elements called with non-list type"),
    };
    for &elem in elements {
        let elem = ctx.expr(elem);
        check_expr(ctx, elem, &expected_elem_ty)?;
    }

    Ok(())
}

/// Check set elements against expected type.
pub fn check_set_elements<'db>(
    ctx: &mut TypeContext<'db>,
    elements: &[ExprId],
    expected_ty: &Type<'db>,
) -> Result<(), TypeError> {
    let db = ctx.db;

    // Unwrap Option/Result wrappers to get the actual set type.
    let inner_ty = unwrap_wrapper_types(db, expected_ty);

    // Extract the element type from the set type.
    // Callers ensure expected_ty is a Set type before calling.
    let expected_elem_ty = match inner_ty {
        Type::Datalit(datalit::tycheck::Type::Set(set_ty)) => {
            Type::Datalit((*set_ty.element_type).C())
        }
        _ => unreachable!("check_set_elements called with non-set type"),
    };
    for &elem in elements {
        let elem = ctx.expr(elem);
        check_expr(ctx, elem, &expected_elem_ty)?;
    }

    Ok(())
}

/// Check map entries against expected type.
pub fn check_map_entries<'db>(
    ctx: &mut TypeContext<'db>,
    entries: &[ExprMapEntry],
    expected_ty: &Type<'db>,
) -> Result<(), TypeError> {
    let db = ctx.db;

    // Unwrap Option/Result wrappers to get the actual map type.
    let inner_ty = unwrap_wrapper_types(db, expected_ty);

    // Extract the key and value types from the map type.
    // Callers ensure expected_ty is a Map type before calling.
    let (expected_key_ty, expected_value_ty) = match inner_ty {
        Type::Datalit(datalit::tycheck::Type::Map(map_ty)) => {
            (
                Type::Datalit((*map_ty.key_type).C()),
                Type::Datalit((*map_ty.value_type).C()),
            )
        }
        _ => unreachable!("check_map_entries called with non-map type"),
    };
    for entry in entries {
        check_expr(ctx, ctx.expr(entry.key), &expected_key_ty)?;
        check_expr(ctx, ctx.expr(entry.value), &expected_value_ty)?;
    }

    Ok(())
}

/// Check tensor shape and elements against expected type.
pub fn check_tensor_shape_and_elements<'db>(
    ctx: &mut TypeContext<'db>,
    expr: ExprFun<'db>,
    tensor_expr: ExprTensor,
    expected_ty: &Type<'db>,
) -> Result<(), TypeError> {
    let db = ctx.db;
    let elements = &tensor_expr.elements;
    let shape = &tensor_expr.shape;

    // Unwrap Option/Result wrappers to get the actual tensor type.
    let inner_ty = unwrap_wrapper_types(db, expected_ty);

    // Extract tensor type info.
    // Callers ensure expected_ty is a Tensor type before calling.
    let (elem_type, expected_rank) = match &inner_ty {
        Type::Datalit(datalit::tycheck::Type::Tensor(tensor_ty)) => {
            (tensor_ty.element_type.C(), tensor_ty.rank)
        }
        _ => unreachable!("check_tensor_shape_and_elements called with non-tensor type"),
    };

    // Check rank matches type hint.
    let actual_rank = shape.len() as u32;
    if actual_rank != expected_rank {
        let ty = type_to_string(db, &inner_ty);
        return Err(shape_error(
            ctx, expr, TCode::TensorRank,
            fmt!("this tensor has rank {actual_rank}, and `{ty}` has rank {expected_rank}"),
            None,
            TypeError::ArityMismatch { expected: expected_rank as usize, actual: actual_rank as usize },
        ));
    }

    // Check element count matches shape product.
    if let Err(e) = datalit::tycheck::check_tensor_element_count(shape, elements.len()) {
        let held = shape.iter().map(|&d| d as usize).product::<usize>();
        return Err(shape_error(
            ctx, expr, TCode::TensorElementCount,
            fmt!("this tensor's shape holds {held} elements, and {} are written", elements.len()),
            None,
            e.into(),
        ));
    }

    // Check each element against expected element type.
    let expected_elem = Type::Datalit(*elem_type);
    for elem in elements {
        check_expr(ctx, ctx.expr(*elem), &expected_elem)?;
    }

    Ok(())
}

/// Check tuple elements against expected type.
pub fn check_tuple_elements<'db>(
    ctx: &mut TypeContext<'db>,
    expr: ExprFun<'db>,
    elements: &[ExprId],
    expected_ty: &Type<'db>,
) -> Result<(), TypeError> {
    let db = ctx.db;

    // Unwrap Option/Result wrappers to get the actual tuple type.
    let inner_ty = unwrap_wrapper_types(db, expected_ty);

    // Extract the field types from the tuple type.
    // Callers ensure expected_ty is a Tuple type before calling.
    let expected_fields = match &inner_ty {
        Type::Datalit(datalit::tycheck::Type::AnonTuple(tuple_ty)) => {
            tuple_ty.fields.C()
        }
        _ => unreachable!("check_tuple_elements called with non-tuple type"),
    };

    // Check arity.
    if elements.len() != expected_fields.len() {
        let ty = type_to_string(db, &inner_ty);
        return Err(shape_error(
            ctx, expr, TCode::TupleLength,
            fmt!("this tuple has {} elements, and `{ty}` has {}", elements.len(), expected_fields.len()),
            None,
            TypeError::ArityMismatch { expected: expected_fields.len(), actual: elements.len() },
        ));
    }

    // Check each element against expected field type using bidirectional checking.
    for (elem, expected_field) in elements.iter().zip(expected_fields.iter()) {
        let expected_elem_ty = Type::Datalit(expected_field.C(),
        );
        let elem = ctx.expr(*elem);
        check_expr(ctx, elem, &expected_elem_ty)?;
    }

    Ok(())
}

/// Check struct fields against expected type.
pub fn check_struct_fields<'db>(
    ctx: &mut TypeContext<'db>,
    expr: ExprFun<'db>,
    fields: &[ExprStructField<'db>],
    expected_ty: &Type<'db>,
) -> Result<(), TypeError> {
    let db = ctx.db;

    // Unwrap Option/Result wrappers to get the actual struct type.
    let inner_ty = unwrap_wrapper_types(db, expected_ty);

    // Extract the field types from the struct type.
    // Callers ensure expected_ty is a Struct type before calling.
    let expected_fields = match &inner_ty {
        Type::Datalit(datalit::tycheck::Type::AnonStruct(struct_ty)) => {
            struct_ty.fields.C()
        }
        _ => unreachable!("check_struct_fields called with non-struct type"),
    };

    // Check arity.
    if fields.len() != expected_fields.len() {
        let ty = type_to_string(db, &inner_ty);
        return Err(shape_error(
            ctx, expr, TCode::StructFieldCount,
            fmt!("this struct has {} fields, and `{ty}` has {}", fields.len(), expected_fields.len()),
            None,
            TypeError::ArityMismatch { expected: expected_fields.len(), actual: fields.len() },
        ));
    }

    // Check each field against expected field type.
    for (field, expected_field) in fields.iter().zip(expected_fields.iter()) {
        // Check field name matches.
        if field.name != expected_field.name {
            let ty = type_to_string(db, &inner_ty);
            return Err(shape_error(
                ctx, expr, TCode::StructFieldName,
                fmt!("field `{}` where `{ty}` has `{}`", field.name.as_str(db), expected_field.name.as_str(db)),
                Some("a struct's fields are written in the order its type declares them"),
                TypeError::FieldOrderMismatch,
            ));
        }

        let expected_field_ty = Type::Datalit(*expected_field.ty.C());
        check_expr(ctx, ctx.expr(field.value), &expected_field_ty)?;
    }

    Ok(())
}


/// Check table rows against expected table type.
pub fn check_table_rows<'db>(
    ctx: &mut TypeContext<'db>,
    expr: ExprFun<'db>,
    header: &[bct::text::InternedText<'db>],
    rows: &[ExprTableRow],
    table_ty: &datalit::tycheck::TypeTable<'db>,
) -> Result<(), TypeError> {
    let db = ctx.db;
    let expected_columns = &table_ty.columns;

    // Validate column count matches.
    let ty = || type_to_string(db, &Type::Datalit(datalit::tycheck::Type::Table(table_ty.C())));
    if header.len() != expected_columns.len() {
        return Err(shape_error(
            ctx, expr, TCode::TableColumnCount,
            fmt!("this table has {} columns, and `{}` has {}", header.len(), ty(), expected_columns.len()),
            None,
            TypeError::ArityMismatch { expected: expected_columns.len(), actual: header.len() },
        ));
    }

    // Validate column names match (in order).
    for (h, c) in header.iter().zip(expected_columns.iter()) {
        if h.as_str(db) != c.name.as_str(db) {
            return Err(shape_error(
                ctx, expr, TCode::TableColumnName,
                fmt!("column `{}` where `{}` has `{}`", h.as_str(db), ty(), c.name.as_str(db)),
                Some("a table's columns are written in the order its type declares them"),
                TypeError::FieldOrderMismatch,
            ));
        }
    }

    // Check each row's elements against column types.
    for row in rows {
        if row.elements.len() != expected_columns.len() {
            return Err(shape_error(
                ctx, expr, TCode::TableRowWidth,
                fmt!("a row of {} elements, where `{}` has {} columns", row.elements.len(), ty(), expected_columns.len()),
                None,
                TypeError::ArityMismatch { expected: expected_columns.len(), actual: row.elements.len() },
            ));
        }

        for (elem, col) in row.elements.iter().zip(expected_columns.iter()) {
            let expected_col_ty = Type::Datalit(*col.ty.C());
            check_expr(ctx, ctx.expr(*elem), &expected_col_ty)?;
        }
    }

    Ok(())
}

/// Report a literal whose shape does not fit the type it is checked against,
/// as the datalit fault `code` names, and pass its error on.
pub(crate) fn shape_error<'db>(
    ctx: &mut TypeContext<'db>,
    expr: ExprFun<'db>,
    code: impl Code,
    message: String,
    note: Option<&str>,
    error: TypeError,
) -> TypeError {
    let site = crate::ErrorSite::Expr(expr.key());
    ctx.push_coded(site, code, message, S("does not fit the type"), note.map(S));
    error
}

/// What an expression synthesizes without its hint, for `Check-Subsume` to
/// compare with what is expected, and not yet its type.
///
/// It is its type only where the two agree, which the caller then records.
/// One that does not has no type, as in datalit, where a check that fails
/// leaves the expression without one: `: f32 / 0` is no `int`.
fn synthesize_for_subsumption<'db>(ctx: &mut TypeContext<'db>, expr: ExprFun<'db>) -> Result<Type<'db>, TypeError> {
    crate::synthesize::synthesize_unhinted(ctx, expr)
}
