//! Pretty printing for type hints and expressions in worldfile generation.

use rmx::prelude::*;
use datalove_datalit::ast::{Expr, ExprFull, TypeHint};

/// Pretty print a TypeHint to a string.
pub fn pretty_type_hint<'db>(
    db: &'db dyn salsa::Database,
    th: TypeHint<'db>,
) -> String {
    let mut out = String::new();
    write_type_hint(db, &th, &mut out);
    out
}

/// Pretty print an expression to a string.
pub fn pretty_expr<'db>(
    db: &'db dyn salsa::Database,
    expr: Expr<'db>,
) -> String {
    let mut out = String::new();
    write_expr(db, &expr, &mut out);
    out
}

fn write_expr<'db>(
    db: &'db dyn salsa::Database,
    expr: &Expr<'db>,
    out: &mut String,
) {
    match expr {
        Expr::True => out.push_str("true"),
        Expr::False => out.push_str("false"),
        Expr::None => out.push_str("none"),
        Expr::Some(s) => {
            out.push_str("some ");
            write_expr_full(db, &s.payload, out);
        }
        Expr::Ok(o) => {
            out.push_str("ok ");
            write_expr_full(db, &o.payload, out);
        }
        Expr::Er(e) => {
            out.push_str("er ");
            write_expr_full(db, &e.payload, out);
        }

        Expr::Int(i) => {
            out.push_str(i.value.as_str(db));
        }

        Expr::Float(f) => {
            out.push_str(f.value.as_str(db));
        }

        Expr::Hex(h) => {
            out.push_str(h.value.as_str(db));
        }

        Expr::Temporal(t) => {
            out.push('#');
            out.push_str(&t.literal.S());
        }

        Expr::String(s) => {
            out.push_str(s.value.as_str(db));
        }

        Expr::AnonTuple(t) => {
            out.push('(');
            for (i, elem) in t.elements.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_expr_full(db, elem, out);
            }
            // A one-element tuple takes a trailing comma, since `(x)` on its
            // own is the expression `x` in brackets.
            if t.elements.len() == 1 {
                out.push(',');
            }
            out.push(')');
        }

        Expr::AnonStruct(s) => {
            out.push('{');
            for (i, field) in s.fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(field.name.as_str(db));
                out.push_str(" = ");
                write_expr_full(db, &field.value, out);
            }
            out.push('}');
        }


        Expr::List(l) => {
            out.push('[');
            for (i, elem) in l.elements.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_expr_full(db, elem, out);
            }
            out.push(']');
        }

        Expr::Map(m) => {
            out.push_str("%{");
            for (i, entry) in m.entries.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_expr_full(db, &entry.key, out);
                out.push_str(" -> ");
                write_expr_full(db, &entry.value, out);
            }
            out.push('}');
        }

        Expr::Set(s) => {
            out.push_str("#{");
            for (i, elem) in s.elements.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_expr_full(db, elem, out);
            }
            out.push('}');
        }

        Expr::Tensor(t) => {
            out.push_str("[| ");
            if t.header {
                // Under a header the body goes flat, which every shape allows.
                for extent in &t.shape {
                    out.push_str(&extent.S());
                    out.push(' ');
                }
                out.push('|');
                for elem in &t.elements {
                    out.push(' ');
                    write_expr_full(db, elem, out);
                }
            } else {
                write_tensor_elements(db, &t.shape, &t.elements, out);
            }
            out.push_str(" |]");
        }

        Expr::Data(d) => {
            out.push_str("data ");
            write_expr_full(db, &d.value, out);
        }

        Expr::Error(e) => {
            out.push_str("error ");
            write_expr_full(db, &e.value, out);
        }

        Expr::Atom(a) => {
            out.push_str("atom ");
            out.push_str(a.name.as_str(db));
        }

        Expr::Term(t) => {
            out.push_str("term ");
            out.push_str(t.name.as_str(db));
            out.push(' ');
            write_expr_full(db, &t.payload, out);
        }

        Expr::Enum(e) => {
            out.push_str("enum { ");
            write_expr_full(db, &e.variant, out);
            out.push_str(" }");
        }

        // A hint directly under another is written in parentheses, which
        // is how it is read back.
        Expr::Hinted(h) => {
            out.push_str(": ");
            write_type_hint(db, &h.type_hint, out);
            out.push_str(" / ");
            if matches!(h.inner.expr(), Expr::Hinted(_)) {
                out.push('(');
                write_expr_full(db, &h.inner, out);
                out.push(')');
            } else {
                write_expr_full(db, &h.inner, out);
            }
        }

        Expr::ParseError(e) => {
            out.push_str("<parse-error: ");
            out.push_str(e.message.as_str(db));
            out.push('>');
        }

        Expr::Table(t) => {
            out.push_str("{| ");
            for (i, name) in t.header.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(name.as_str(db));
            }
            for row in &t.rows {
                out.push_str("; ");
                for (i, elem) in row.elements.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write_expr_full(db, elem, out);
                }
            }
            out.push_str(" |}");
        }
    }
}

fn write_expr_full<'db>(
    db: &'db dyn salsa::Database,
    expr: &ExprFull<'db>,
    out: &mut String,
) {
    write_expr(db, &expr.expr(), out);
}

fn write_type_hint<'db>(
    db: &'db dyn salsa::Database,
    th: &TypeHint<'db>,
    out: &mut String,
) {
    out.push_str(&th.syntax(db).S());
}

/// Write tensor elements with multi-comma layout.
fn write_tensor_elements<'db>(
    db: &'db dyn datalove_datalit::Db,
    shape: &[u32],
    elements: &[ExprFull<'db>],
    out: &mut String,
) {
    // A shape the separators cannot show was written with a header.
    if elements.is_empty() {
        return;
    }
    write_tensor_group(db, shape, elements, 0, out);
}

fn write_tensor_group<'db>(
    db: &'db dyn datalove_datalit::Db,
    shape: &[u32],
    elements: &[ExprFull<'db>],
    dim: usize,
    out: &mut String,
) {
    let rank = shape.len();

    if dim == rank - 1 {
        for (i, elem) in elements.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            write_expr_full(db, elem, out);
        }
        return;
    }

    let group_size: usize = shape[dim + 1..].iter().map(|&d| d as usize).product();
    let num_groups = shape[dim] as usize;
    let comma_count = rank - dim - 1;

    for (i, chunk) in elements.chunks(group_size).enumerate().take(num_groups) {
        if i > 0 {
            for _ in 0..comma_count {
                out.push(',');
            }
            out.push(' ');
        }
        write_tensor_group(db, shape, chunk, dim + 1, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datalove_datalit::Database;

    #[test]
    fn test_pretty_primitive_types() {
        let db = Database::default();
        test_pretty_primitive_types_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_pretty_primitive_types_inner<'db>(db: &'db dyn salsa::Database) {
        let _ = db;
        let cases = [
            (TypeHint::Bool, "bool"),
            (TypeHint::U8, "u8"),
            (TypeHint::I8, "i8"),
            (TypeHint::U16, "u16"),
            (TypeHint::I16, "i16"),
            (TypeHint::U32, "u32"),
            (TypeHint::I32, "i32"),
            (TypeHint::U64, "u64"),
            (TypeHint::I64, "i64"),
            (TypeHint::F32, "f32"),
            (TypeHint::F64, "f64"),
            (TypeHint::Int, "int"),
            (TypeHint::String, "string"),
        ];

        for (ty_hint, expected) in cases {
            let output = pretty_type_hint(db, ty_hint);
            assert_eq!(output, expected, "Pretty print mismatch for {}", expected);
        }
    }

    #[test]
    fn test_pretty_expr_bool() {
        let db = Database::default();
        test_pretty_expr_bool_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_pretty_expr_bool_inner<'db>(db: &'db dyn salsa::Database) {
        assert_eq!(pretty_expr(db, Expr::True), "true");
        assert_eq!(pretty_expr(db, Expr::False), "false");
        assert_eq!(pretty_expr(db, Expr::None), "none");
    }

    #[test]
    fn test_pretty_type_list() {
        let db = Database::default();
        test_pretty_type_list_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_pretty_type_list_inner<'db>(db: &'db dyn salsa::Database) {
        use datalove_datalit::ast::TypeHintList;
        let _ = db;

        let list = TypeHint::List(TypeHintList { element_type: Box::new(TypeHint::U32) });
        assert_eq!(pretty_type_hint(db, list), "[u32]");
    }

    #[test]
    fn test_pretty_type_option() {
        let db = Database::default();
        test_pretty_type_option_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_pretty_type_option_inner<'db>(db: &'db dyn salsa::Database) {
        use datalove_datalit::ast::TypeHintOption;
        let _ = db;

        let opt = TypeHint::Option(TypeHintOption { inner_type: Box::new(TypeHint::String) });
        assert_eq!(pretty_type_hint(db, opt), "?string");
    }

    #[test]
    fn test_pretty_type_result() {
        let db = Database::default();
        test_pretty_type_result_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_pretty_type_result_inner<'db>(db: &'db dyn salsa::Database) {
        use datalove_datalit::ast::TypeHintResult;
        let _ = db;

        let res = TypeHint::Result(TypeHintResult { inner_type: Box::new(TypeHint::I32) });
        assert_eq!(pretty_type_hint(db, res), "!i32");
    }

    #[test]
    fn test_pretty_type_map() {
        let db = Database::default();
        test_pretty_type_map_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_pretty_type_map_inner<'db>(db: &'db dyn salsa::Database) {
        use datalove_datalit::ast::TypeHintMap;
        let _ = db;

        let map = TypeHint::Map(TypeHintMap {
            key_type: Box::new(TypeHint::String),
            value_type: Box::new(TypeHint::I32),
        });
        assert_eq!(pretty_type_hint(db, map), "%{string -> i32}");
    }

    #[test]
    fn test_pretty_type_set() {
        let db = Database::default();
        test_pretty_type_set_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_pretty_type_set_inner<'db>(db: &'db dyn salsa::Database) {
        use datalove_datalit::ast::TypeHintSet;
        let _ = db;

        let set = TypeHint::Set(TypeHintSet { element_type: Box::new(TypeHint::U64) });
        assert_eq!(pretty_type_hint(db, set), "#{u64}");
    }

    #[test]
    fn test_pretty_type_tuple() {
        let db = Database::default();
        test_pretty_type_tuple_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_pretty_type_tuple_inner<'db>(db: &'db dyn salsa::Database) {
        use datalove_datalit::ast::TypeHintAnonTuple;
        let _ = db;

        let tuple = TypeHint::AnonTuple(TypeHintAnonTuple {
            fields: vec![TypeHint::U32, TypeHint::Bool],
        });
        assert_eq!(pretty_type_hint(db, tuple), "(u32, bool)");
    }

    #[test]
    fn test_pretty_type_struct() {
        let db = Database::default();
        test_pretty_type_struct_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_pretty_type_struct_inner<'db>(db: &'db dyn salsa::Database) {
        use datalove_datalit::ast::{TypeHintAnonStruct, TypeHintNamedField};
        use bct::text::InternedText;

        let f1 = TypeHintNamedField {
            name: InternedText::new(db, "x".S()),
            type_hint: Box::new(TypeHint::I32),
        };
        let f2 = TypeHintNamedField {
            name: InternedText::new(db, "y".S()),
            type_hint: Box::new(TypeHint::I32),
        };

        let struct_ty = TypeHint::AnonStruct(TypeHintAnonStruct { fields: vec![f1, f2] });
        assert_eq!(pretty_type_hint(db, struct_ty), "{ x: i32, y: i32 }");
    }

    #[test]
    fn test_pretty_output_no_trailing_whitespace() {
        let db = Database::default();
        test_pretty_output_no_trailing_whitespace_inner(&db);
    }

    #[salsa::tracked(returns(copy))]
    fn test_pretty_output_no_trailing_whitespace_inner<'db>(db: &'db dyn salsa::Database) {
        let _ = db;
        let types = [
            TypeHint::Bool,
            TypeHint::U32,
            TypeHint::String,
        ];

        for ty_hint in types {
            let output = pretty_type_hint(db, ty_hint);
            assert!(!output.ends_with(' '), "Output has trailing space: '{}'", output);
            assert!(!output.ends_with('\t'), "Output has trailing tab: '{}'", output);
        }
    }
}
