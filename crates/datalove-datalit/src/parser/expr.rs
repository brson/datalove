//! Expression parsing.

use datalove_diagnostic_codes::DCode;
use rmx::prelude::*;

use bct::{
    lexer::{TokenKind, Sigil},
    bracer::{Cursor, TreeToken},
    split,
    text::InternedText,
};

use crate::ast;
use crate::parser_util::{self, TextSpan, TokenStream, TokenStreamExt};
use bct::diagnostic::DiagnosticBuilder;
use super::state::{EmitTo, Parser};

impl<'db> Parser<'db> {
    pub(super) fn parse_expr_full(&mut self) -> ast::ExprFull<'db> {
        if self.peek_sigil(Sigil::Colon) {
            self.numbered(|p| p.parse_hinted())
        } else {
            self.numbered(|p| p.parse_expr())
        }
    }

    /// Parse an expression with `parse`, numbered and spanned.
    fn numbered(&mut self, parse: impl FnOnce(&mut Self) -> ast::Expr<'db>) -> ast::ExprFull<'db> {
        // Capture span before parsing.
        let ts = self.peek_text_span();

        // Taken before parsing, so that an expression is numbered before the
        // ones nested inside it.
        let local_index = self.next_expr_index();
        let expr = parse(self);

        // Record span for this expression, from its hint if it has one to the
        // end of the expression.
        let end = self.prev_end().unwrap_or(ts.span.end).max(ts.span.end);
        self.expr_spans.push(ast::ParseSpanEntry::new(
            local_index,
            ts.source,
            ts.span.start..end,
        ));

        ast::ExprFull::new(Some(local_index), expr)
    }

    /// Parse `: type / expression`.
    ///
    /// What is under the hint has no hint of its own: two on one expression
    /// are written with parentheses between them, `: u32 / (: u8 / 1)`.
    fn parse_hinted(&mut self) -> ast::Expr<'db> {
        self.eat_sigil(Sigil::Colon);
        let type_hint = self.parse_type_hint();
        let broken = matches!(type_hint, ast::TypeHint::ParseError(_));
        if broken {
            self.skip_broken_hint_type();
        }
        let inner = if !self.eat_sigil(Sigil::SlashForward) {
            self.hint_without_slash(&type_hint)
        } else if self.peek_sigil(Sigil::Colon) {
            // Two hints on one expression would have to agree, and the
            // second says nothing the first does not.
            self.numbered(|p| {
                let ts = p.peek_text_span();
                p.next();
                p.emit_expr_error(ts,
                    "a type hint cannot be written directly under another",
                    DCode::UnexpectedToken,
                    "parenthesize the inner hint"
                )
            })
        } else {
            self.numbered(|p| p.parse_expr())
        };
        ast::Expr::Hinted(ast::ExprHinted { type_hint, inner })
    }

    /// What is under a hint written without its `/`.
    fn hint_without_slash(&mut self, type_hint: &ast::TypeHint<'db>) -> ast::ExprFull<'db> {
        if let ast::TypeHint::ParseError(e) = type_hint {
            // With no `/` there is no telling where the type was meant to
            // end, and a missing `/` would say the same thing twice.
            let error_expr = ast::Expr::ParseError(ast::ExprParseError {
                source: e.source, span: e.span.C(), message: e.message,
            });
            self.numbered(|_| error_expr)
        } else {
            self.numbered(|p| {
                let ts = p.peek_text_span();
                p.emit_expr_error(ts,
                    "expected '/' after type hint",
                    DCode::HintWithoutSlash,
                    "expected '/' separator between type hint and expression"
                )
            })
        }
    }

    /// Build the expression for a number, or report how it was written.
    ///
    /// A sign is part of the literal here, datalit having no operator that
    /// could claim it instead.
    fn number_expr(&mut self, number: parser_util::Number) -> ast::Expr<'db> {
        let ts = TextSpan::new(self.source_text(), number.span.C());

        if let Some((message, label)) = number.complaint() {
            return self.emit_expr_error(ts, &message, DCode::MalformedNumber, &label);
        }
        if let Some(suffix) = &number.suffix {
            let (message, label) = parser_util::suffix_complaint(suffix);
            return self.emit_expr_error(ts, &message, DCode::NumberSuffix, &label);
        }

        // A number written well is written as it reads, so its text is what
        // the source says over its span.
        let text = &self.text()[number.span.C()];
        debug_assert_eq!(text, number.text());
        let value = self.intern(text);
        match (number.radix, number.float) {
            (parser_util::Radix::Hex, _) => ast::Expr::Hex(ast::ExprHex { value }),
            (parser_util::Radix::Dec, true) => ast::Expr::Float(ast::ExprFloat { value }),
            (parser_util::Radix::Dec, false) => ast::Expr::Int(ast::ExprInt { value }),
        }
    }

    /// Build the expression for a temporal literal, or report why it does not
    /// read.
    fn temporal_expr(&mut self, temporal: parser_util::Temporal) -> ast::Expr<'db> {
        match temporal.literal {
            Ok(literal) => ast::Expr::Temporal(ast::ExprTemporal { literal }),
            Err(error) => {
                let ts = TextSpan::new(self.source_text(), temporal.span);
                let (message, label) = parser_util::temporal_complaint(error);
                self.emit_expr_error(ts, &message, DCode::BadTemporal, &label)
            }
        }
    }

    /// One entry of a map, `key -> value`.
    pub(super) fn parse_map_entry(&mut self) -> ast::ExprMapEntry<'db> {
        let key = self.parse_expr_full();
        if !self.eat_sigil(Sigil::Arrow) {
            let error_value = self.numbered(|p| {
                let ts = p.peek_text_span();
                p.emit_expr_error(ts,
                    "expected '->' between map key and value",
                    DCode::MapEntryWithoutArrow,
                    "expected '->' after key"
                )
            });
            return ast::ExprMapEntry { key, value: error_value };
        }
        let value = self.parse_expr_full();
        ast::ExprMapEntry { key, value }
    }

    fn parse_expr(&mut self) -> ast::Expr<'db> {
        // A number, taking the sign written against it where there is one.
        if let Some(number) = parser_util::eat_number(self) {
            return self.number_expr(number);
        }
        if let Some(temporal) = parser_util::eat_temporal(self) {
            return self.temporal_expr(temporal);
        }

        // A `-` no number follows is nothing else in datalit.
        if self.peek_sigil(Sigil::Minus) {
            let ts = self.peek_text_span();
            let before_hex = self.glued_right() && matches!(
                self.peek_next(),
                Some(TreeToken::Token(tok)) if tok.word_str(self.text()).is_some_and(parser_util::is_hex_word)
            );
            self.next();
            if before_hex {
                self.next();
                return self.emit_expr_error(ts,
                    "a hex literal takes no sign",
                    DCode::SignedHex,
                    "a hex literal is an unsigned bit pattern; write a negative number in decimal"
                );
            }
            return self.emit_expr_error(ts,
                "unexpected minus sign",
                DCode::BadSign,
                "unexpected '-' not followed by number"
            );
        }

        // Check for keywords.
        match self.peek_word() {
            Some("true") => {
                self.eat_word("true");
                return ast::Expr::True;
            }
            Some("false") => {
                self.eat_word("false");
                return ast::Expr::False;
            }
            Some("none") => {
                self.eat_word("none");
                return ast::Expr::None;
            }
            Some("some") => {
                self.eat_word("some");
                let payload = self.parse_expr_full();
                return ast::Expr::Some(ast::ExprSome { payload });
            }
            Some("ok") => {
                self.eat_word("ok");
                let payload = self.parse_expr_full();
                return ast::Expr::Ok(ast::ExprOk { payload });
            }
            Some("er") => {
                self.eat_word("er");
                let payload = self.parse_expr_full();
                return ast::Expr::Er(ast::ExprEr { payload });
            }
            Some("data") => {
                self.eat_word("data");
                let value = self.parse_expr_full();
                return ast::Expr::Data(ast::ExprData { value });
            }
            Some("error") => {
                self.eat_word("error");
                let value = self.parse_expr_full();
                return ast::Expr::Error(ast::ExprError { value });
            }
            Some("atom") => {
                let ts = self.peek_text_span();
                self.eat_word("atom");
                let Some(name) = self.eat_name() else {
                    return self.emit_expr_error(ts,
                        "expected name after 'atom'",
                        DCode::AtomWithoutName,
                        "expected atom name"
                    );
                };
                return ast::Expr::Atom(ast::ExprAtom { name });
            }
            Some("term") => {
                let ts = self.peek_text_span();
                self.eat_word("term");
                let Some(name) = self.eat_name() else {
                    return self.emit_expr_error(ts,
                        "expected name after 'term'",
                        DCode::TermWithoutName,
                        "expected term name"
                    );
                };
                let payload = self.parse_expr_full();
                return ast::Expr::Term(ast::ExprTerm { name, payload });
            }
            Some("enum") => {
                let ts = self.peek_text_span();
                self.eat_word("enum");
                let Some(inner) = self.eat_branch(Sigil::BraceOpen) else {
                    return self.emit_expr_error(ts,
                        "expected '{' after 'enum'",
                        DCode::EnumLiteralWithoutBrace,
                        "an enum literal is written `enum { atom Name }`"
                    );
                };
                let mut sub_parser = self.sub_parser_from_branch(inner);
                let variant = sub_parser.parse_expr_full();
                // A trailing comma closes the one item, as it may anywhere.
                sub_parser.eat_sigil(Sigil::Comma);
                sub_parser.error_if_not_exhausted();
                self.merge_spans_from(&mut sub_parser);
                return ast::Expr::Enum(ast::ExprEnum { variant });
            }
            _ => {}
        }

        // Not a keyword, check for numbers, tokens, or branches.
        match self.peek_owned() {
            Some(TreeToken::Token(token)) => {
                match token.kind {
                    TokenKind::Word => {
                        // A word beginning with a digit was read as a number
                        // above, so whatever is left is a name, and datalit
                        // has nothing for one to mean.
                        let word = token.word_str(self.text()).X();
                        let ts = self.peek_text_span();
                        self.next();
                        self.emit_expr_error(ts,
                            &format!("unexpected identifier '{}'", word),
                            DCode::BareIdentifier,
                            "unexpected identifier"
                        )
                    }
                    TokenKind::String => {
                        let ts = self.peek_text_span();
                        self.next();
                        let raw = token.text(self.text());
                        if let Err(error) = parser_util::string_literal_value(raw) {
                            let (message, label) = parser_util::escape_complaint(&error);
                            return self.emit_expr_error(ts, &message, DCode::BadStringEscape, &label);
                        }
                        let value = self.intern(raw);
                        ast::Expr::String(ast::ExprString { value })
                    }
                    _ => {
                        let ts = self.peek_text_span();
                        self.next(); // Consume unexpected token to prevent infinite loop.
                        self.emit_expr_error(ts,
                            "unexpected token in expression",
                            DCode::UnexpectedToken,
                            "unexpected token"
                        )
                    }
                }
            }
            Some(TreeToken::Branch { sigil: Sigil::ParenOpen, .. }) => {
                // Parenthesized expression: tuple or grouping.
                let inner = match self.next() {
                    Some(TreeToken::Branch { inner, .. }) => inner,
                    _ => unreachable!(),
                };
                let mut sub_parser = self.sub_parser_from_branch(inner);
                let (elements, had_comma) = sub_parser.parse_comma_separated_with_trailing(|p| p.parse_expr_full());
                sub_parser.error_if_not_exhausted();
                // Merge spans from sub-parser.
                self.merge_spans_from(&mut sub_parser);
                // Single element without comma is grouping parens, not a 1-tuple.
                if elements.len() == 1 && !had_comma {
                    elements.into_iter().next().X().expr().C()
                } else {
                    ast::Expr::AnonTuple(ast::ExprAnonTuple { elements })
                }
            }
            Some(TreeToken::Branch { sigil: Sigil::BraceOpen, .. }) => {
                // Struct.
                let inner = match self.next() {
                    Some(TreeToken::Branch { inner, .. }) => inner,
                    _ => unreachable!(),
                };
                let mut sub_parser = self.sub_parser_from_branch(inner);
                let mut seen = parser_util::SeenNames::default();
                let fields = sub_parser.parse_comma_separated(|p| p.parse_expr_struct_field(&mut seen));
                sub_parser.error_if_not_exhausted();
                // Merge spans from sub-parser.
                self.merge_spans_from(&mut sub_parser);
                ast::Expr::AnonStruct(ast::ExprAnonStruct { fields })
            }
            Some(TreeToken::Branch { sigil: Sigil::BracketOpen, open, .. })
                if let Some((index, _)) = crate::chunk_plan::planned_at(self.plan, open.span().start) =>
            {
                let Some(TreeToken::Branch { inner, .. }) = self.next() else { unreachable!() };
                ast::Expr::List(ast::ExprList { elements: self.parse_planned(index, inner).into_exprs() })
            }
            Some(TreeToken::Branch { sigil: Sigil::PercentBraceOpen, open, .. })
                if let Some((index, _)) = crate::chunk_plan::planned_at(self.plan, open.span().start) =>
            {
                let Some(TreeToken::Branch { inner, .. }) = self.next() else { unreachable!() };
                ast::Expr::Map(ast::ExprMap { entries: self.parse_planned(index, inner).into_entries() })
            }
            Some(TreeToken::Branch { sigil: Sigil::HashBraceOpen, open, .. })
                if let Some((index, _)) = crate::chunk_plan::planned_at(self.plan, open.span().start) =>
            {
                let Some(TreeToken::Branch { inner, .. }) = self.next() else { unreachable!() };
                ast::Expr::Set(ast::ExprSet { elements: self.parse_planned(index, inner).into_exprs() })
            }
            Some(TreeToken::Branch { sigil: Sigil::BracketOpen, .. }) => {
                // List.
                let inner = match self.next() {
                    Some(TreeToken::Branch { inner, .. }) => inner,
                    _ => unreachable!(),
                };
                let mut sub_parser = self.sub_parser_from_branch(inner);
                let elements = sub_parser.parse_comma_separated(|p| p.parse_expr_full());
                sub_parser.error_if_not_exhausted();
                // Merge spans from sub-parser.
                self.merge_spans_from(&mut sub_parser);
                ast::Expr::List(ast::ExprList { elements })
            }
            Some(TreeToken::Branch { sigil: Sigil::PercentBraceOpen, .. }) => {
                // Map: %{k -> v, ...}
                let inner = match self.next() {
                    Some(TreeToken::Branch { inner, .. }) => inner,
                    _ => unreachable!(),
                };
                let mut sub_parser = self.sub_parser_from_branch(inner);
                let entries = sub_parser.parse_comma_separated(|p| p.parse_map_entry());
                sub_parser.error_if_not_exhausted();
                self.merge_spans_from(&mut sub_parser);
                ast::Expr::Map(ast::ExprMap { entries })
            }
            Some(TreeToken::Branch { sigil: Sigil::HashBraceOpen, .. }) => {
                // Set: #{e, ...}
                let inner = match self.next() {
                    Some(TreeToken::Branch { inner, .. }) => inner,
                    _ => unreachable!(),
                };
                let mut sub_parser = self.sub_parser_from_branch(inner);
                let elements = sub_parser.parse_comma_separated(|p| p.parse_expr_full());
                sub_parser.error_if_not_exhausted();
                self.merge_spans_from(&mut sub_parser);
                ast::Expr::Set(ast::ExprSet { elements })
            }
            Some(TreeToken::Branch { sigil: Sigil::BracePipeOpen, open, .. })
                if let Some((index, _)) = crate::chunk_plan::planned_at(self.plan, open.span().start) =>
            {
                let Some(TreeToken::Branch { inner, .. }) = self.next() else { unreachable!() };
                self.parse_planned_table(index, inner)
            }
            Some(TreeToken::Branch { sigil: Sigil::BracketPipeOpen, open, .. })
                if let Some((index, _)) = crate::chunk_plan::planned_at(self.plan, open.span().start) =>
            {
                let Some(TreeToken::Branch { inner, .. }) = self.next() else { unreachable!() };
                self.parse_planned_tensor(index, inner)
            }
            Some(TreeToken::Branch { sigil: Sigil::BracePipeOpen, .. }) => {
                // Table.
                let inner = match self.next() {
                    Some(TreeToken::Branch { inner, .. }) => inner,
                    _ => unreachable!(),
                };
                self.parse_table_expr(inner)
            }
            Some(TreeToken::Branch { sigil: Sigil::BracketPipeOpen, .. }) => {
                // Tensor: [| data |] with multi-comma separators.
                let inner = match self.next() {
                    Some(TreeToken::Branch { inner, .. }) => inner,
                    _ => unreachable!(),
                };
                self.parse_tensor_expr(inner)
            }
            Some(TreeToken::Branch { .. }) => {
                let ts = self.peek_text_span();
                self.next(); // Consume unexpected token to prevent infinite loop.
                self.emit_expr_error(ts,
                    "unexpected bracket in expression",
                    DCode::ExpectedExpression,
                    "unexpected token"
                )
            }
            None => {
                let ts = self.peek_text_span();
                self.emit_expr_error(ts,
                    "expected expression",
                    DCode::ExpectedExpression,
                    "expected an expression here"
                )
            }
        }
    }

    fn parse_expr_struct_field(&mut self, seen: &mut parser_util::SeenNames<'db>) -> ast::ExprStructField<'db> {
        let name_ts = self.peek_text_span();
        let name = match self.eat_name() {
            Some(n) => {
                if let Some(twice) = seen.take_reported(self.db, n, name_ts, "field") {
                    twice.emit_to(&self.sink);
                    self.had_error = true;
                }
                n
            }
            None => {
                // No name found - emit error and create placeholder.
                let placeholder_name = InternedText::new(self.db, "<error>".S());
                let error_value = self.numbered(|p| {
                    let ts = p.peek_text_span();
                    p.emit_expr_error(ts,
                        "expected field name in struct expression",
                        DCode::StructFieldSyntax,
                        "expected field name"
                    )
                });
                return ast::ExprStructField { name: placeholder_name, value: error_value };
            }
        };
        if !self.eat_sigil(Sigil::Equals) {
            let error_value = self.numbered(|p| {
                let ts = p.peek_text_span();
                p.emit_expr_error(ts,
                    "expected '=' after field name in struct expression",
                    DCode::StructFieldSyntax,
                    "expected '=' after field name"
                )
            });
            return ast::ExprStructField { name, value: error_value };
        }
        let value = self.parse_expr_full();
        ast::ExprStructField { name, value }
    }

    /// Split a table row into its cells, reporting any stray `,`.
    pub(super) fn split_table_cells(&mut self, tokens: Cursor<'db>) -> Vec<Cursor<'db>> {
        let groups = split::split_commas(tokens, 1);
        self.report_stray_delimiters(&groups, "columns");
        split::nonempty_groups(groups)
    }

    /// Report every delimiter that was written with nothing before it.
    pub(super) fn report_stray_delimiters(&mut self, groups: &[split::TokenGroup<'db>], what: &str) {
        for written in split::stray_delimiters(groups) {
            self.had_error = true;
            split::stray_delimiter_error(self.db, self.source_text(), &written, what)
                .code(DCode::EmptyBeforeComma.as_str())
                .emit_to(&self.sink);
        }
    }

    /// Parse tensor expression with multi-comma syntax: [| data |]
    ///
    /// Spaces separate elements along innermost axis.
    /// `,` separates rows (2nd axis).
    /// `,,` separates slabs (3rd axis).
    /// `,,,` separates blocks (4th axis), etc.
    fn parse_tensor_expr(&mut self, iter: Cursor<'db>) -> ast::Expr<'db> {
        let (header, body) = parser_util::split_tensor_header(self.text(), iter);
        let header = match header {
            None => None,
            Some(Ok(header)) => Some(header),
            Some(Err(e)) => {
                let ts = TextSpan::new(self.source_text(), e.span);
                return self.emit_expr_error(ts, &e.message, DCode::BadTensorHeader, &e.label);
            }
        };

        // The widest separator written decides the rank. `[| |]` has no
        // separator and no element, which is the empty tensor of rank 1.
        let rank = split::max_comma_run(body) + 1;
        let (shape, elements) = self.parse_tensor_multicomma(body, rank as u32);

        let Some(header) = header else {
            return ast::Expr::Tensor(ast::ExprTensor { shape, elements, header: false });
        };

        // Under a header the body is written flat, filled in row-major order,
        // or shaped exactly as the header says.
        let written = crate::parser_util::tensor_body_complaint(&header.extents, rank, &shape, elements.len());
        if let Some((message, label)) = written {
            let ts = TextSpan::new(self.source_text(), header.span);
            return self.emit_expr_error(ts, &message, DCode::TensorBodyMismatch, &label);
        }
        ast::Expr::Tensor(ast::ExprTensor { shape: header.extents, elements, header: true })
    }

    /// Parse tensor data from tokens with multi-comma structure.
    ///
    /// Returns (shape, flat_elements).
    pub(super) fn parse_tensor_multicomma(
        &mut self,
        tokens: Cursor<'db>,
        rank: u32,
    ) -> (Vec<u32>, Vec<ast::ExprFull<'db>>) {
        if rank == 1 {
            // Innermost level: space-separated elements (no commas).
            let mut parser = self.sub_parser_from_tokens(tokens);
            let mut elements = Vec::new();
            while parser.peek().is_some() {
                elements.push(parser.parse_expr_full());
            }
            self.merge_spans_from(&mut parser);
            let shape = vec![elements.len() as u32];
            return (shape, elements);
        }

        // Split by (rank-1) consecutive commas.
        let split_level = rank - 1;
        let groups = split::split_commas(tokens, split_level as usize);
        self.report_stray_delimiters(&groups, "parts");
        if let Some(written) = split::trailing_delimiter(&groups) {
            self.had_error = true;
            split::trailing_delimiter_error(self.db, self.source_text(), &written, "parts")
                .code(DCode::EmptyBeforeComma.as_str())
                .emit_to(&self.sink);
        }
        let groups = split::nonempty_groups(groups);

        if groups.is_empty() {
            return (vec![0; rank as usize], vec![]);
        }

        let mut all_elements = Vec::new();
        let mut inner_shape: Option<Vec<u32>> = None;

        for (group_idx, &group) in groups.iter().enumerate() {
            let (sub_shape, sub_elements) = self.parse_tensor_multicomma(group, rank - 1);
            // Validate all groups have the same inner shape.
            match &inner_shape {
                None => inner_shape = Some(sub_shape),
                Some(expected) => {
                    if *expected != sub_shape {
                        let ts = self.extract_group_text_span(group);
                        DiagnosticBuilder::error(self.db,
                            &format!("inconsistent tensor shape at group {}: expected {:?} but got {:?}",
                                group_idx, expected, sub_shape))
                            .code(DCode::TensorShapeMismatch.as_str())
                            .primary_label(ts, "shape mismatch")
                            .emit_to(&self.sink);
                    }
                }
            }
            all_elements.extend(sub_elements);
        }

        let mut shape = vec![groups.len() as u32];
        if let Some(inner) = inner_shape {
            shape.extend(inner);
        }

        (shape, all_elements)
    }

    fn parse_table_expr(&mut self, iter: Cursor<'db>) -> ast::Expr<'db> {
        // A row is a line, ended by a newline or a `;`.
        let rows: Vec<_> = split::Lines::new(iter).collect();

        if rows.is_empty() {
            // Empty table: {||}.
            return ast::Expr::Table(ast::ExprTable {
                header: vec![],
                rows: vec![],
            });
        }

        // First row is header (column names).
        let header = self.parse_table_header(rows[0]);
        let num_columns = header.len();

        // Remaining rows are data.
        let mut data_rows = Vec::new();
        for (row_idx, &row_tokens) in rows.iter().skip(1).enumerate() {
            let elements = self.parse_table_data_row(row_tokens);
            if elements.len() != num_columns && !elements.is_empty() {
                let ts = self.extract_group_text_span(row_tokens);
                DiagnosticBuilder::error(self.db,
                    &format!("row {} has {} columns but header has {}",
                        row_idx + 1, elements.len(), num_columns))
                    .code(DCode::TableRowWidth.as_str())
                    .primary_label(ts, "column count mismatch")
                    .emit_to(&self.sink);
            }
            data_rows.push(ast::ExprTableRow { elements });
        }

        ast::Expr::Table(ast::ExprTable { header, rows: data_rows })
    }

    /// Parse table header row (column names).
    ///
    /// A cell is one word and nothing else. Anything after the word is
    /// reported rather than dropped, so that `{| x zzz |}` is a refusal and
    /// not a one-column table.
    pub(super) fn parse_table_header(&mut self, row_tokens: Cursor<'db>) -> Vec<InternedText<'db>> {
        let parts = self.split_table_cells(row_tokens);
        let mut names = Vec::new();
        let mut seen = parser_util::SeenNames::default();

        for part in parts {
            // A group `nonempty_groups` kept has a first token.
            let first = part.first().X();
            let Some(name) = self.cell_word(&first).filter(|w| parser_util::is_identifier(w)) else {
                self.had_error = true;
                let ts = self.extract_text_span(&first);
                DiagnosticBuilder::error(self.db, "expected column name in table header")
                    .code(DCode::TableHeaderNotName.as_str())
                    .primary_label(ts, "expected name")
                    .emit_to(&self.sink);
                names.push(InternedText::new(self.db, "<error>".S()));
                continue;
            };
            let name_text = InternedText::new(self.db, name.S());
            let ts = self.extract_text_span(&first);
            if let Some(twice) = seen.take_reported(self.db, name_text, ts, "column") {
                twice.emit_to(&self.sink);
                self.had_error = true;
            }
            names.push(name_text);

            if let Some(extra) = part.peek_nth(1) {
                self.had_error = true;
                let ts = self.extract_text_span(&extra);
                DiagnosticBuilder::error(self.db,
                    &format!("unexpected token after column name `{}`", name))
                    .code(DCode::TableHeaderExtraToken.as_str())
                    .primary_label(ts, "a column is named by one word")
                    .emit_to(&self.sink);
            }
        }

        names
    }

    /// The word a header cell begins with, if it begins with one.
    fn cell_word(&self, token: &TreeToken<'db>) -> Option<&'db str> {
        match token {
            TreeToken::Token(tok) => tok.word_str(self.text()),
            TreeToken::Branch { .. } => None,
        }
    }

    pub(super) fn parse_table_data_row(&mut self, row_tokens: Cursor<'db>) -> std::sync::Arc<[ast::ExprFull<'db>]> {
        let parts = self.split_table_cells(row_tokens);
        // Collected straight into the row's slice, which is one allocation.
        parts.into_iter()
            .map(|part| {
                let mut sub_parser = self.sub_parser_from_tokens(part);
                let expr = sub_parser.parse_expr_full();
                sub_parser.error_if_not_exhausted();
                self.merge_spans_from(&mut sub_parser);
                expr
            })
            .collect()
    }
}
