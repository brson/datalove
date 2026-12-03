//! Expression parsing.

use datalove_diagnostic_codes::{DCode, PCode};
use rmx::prelude::*;

use bct::{
    lexer::{TokenKind, Sigil},
    bracer::{Cursor, TreeToken},
    text::InternedText,
};

use datalove_datafun_ast::ast;
use datalove_datalit::parser_util::{self, TextSpan, TokenStream, TokenStreamExt};
use super::state::Parser;

impl<'db> Parser<'db> {
    pub(super) fn parse_expr_full(&mut self) -> ast::ExprId {
        // Note: span recording now happens in create_expr for each expression.
        self.parse_expr_binop(0)
    }

    /// Parse binary operations with precedence climbing algorithm.
    fn parse_expr_binop(&mut self, min_precedence: u8) -> ast::ExprId {
        // Track start position for span.
        let start_pos = self.current_byte_pos();
        let text = self.source_text();

        let mut lhs = self.parse_expr_primary();

        // Nothing is built on top of an operand that did not parse. Reading an
        // operator after one asks for a right-hand side that the same broken
        // text has to supply, and what it says about the second failure is
        // worth less than the first: `$-` at the end of a line reported the
        // `$`, then reported an expression missing after the `-` at the top of
        // the file, there being no token left to point at.
        if matches!(self.expr_kind(lhs), ast::ExprFunKind::ParseError(_)) {
            return lhs;
        }

        // Check for postfix try operators (? and !).
        // These have highest precedence and are parsed before binary operators.
        lhs = self.parse_postfix_try_operators(lhs, start_pos);

        // Whether `lhs` is a comparison built by this loop. One in parentheses
        // came from `parse_expr_primary` and may be compared again.
        let mut lhs_is_comparison = false;

        loop {
            // Check for binary operator.
            let op = match self.peek_binop() {
                Some(op) => op,
                None => break,
            };

            let precedence = Self::binop_precedence(op);
            if precedence < min_precedence {
                break;
            }

            // Comparisons do not chain. `a == b == c` would compare `a == b`,
            // a bool, with `c`, and `a .< b .< c` is refused by the types only
            // as long as bools are not ordered; neither means what it reads as.
            if is_comparison(op) && lhs_is_comparison {
                use datalove_datalit::parser_util::EmitTo;
                let ts = self.peek_text_span();
                let op_text = ts.source.as_str(self.db)[ts.span.C()].S();
                self.had_error = true;
                bct::diagnostic::DiagnosticBuilder::error(self.db, &fmt!("`{op_text}` after a comparison"))
                    .code(PCode::ChainedComparison.as_str())
                    .primary_label(ts, "comparisons do not chain")
                    .note("parenthesize the comparison whose result is being compared, or join two comparisons with `and`")
                    .emit_to(&self.sink);
            }

            // Consume the operator.
            self.eat_binop(op);

            // Parse right-hand side with higher precedence.
            let rhs = self.parse_expr_binop(precedence + 1);

            // Create BinOp with span covering entire expression.
            let end_pos = self.last_byte_end();
            let span = start_pos..end_pos;
            lhs = self.create_expr(
                ast::ExprFunKind::BinOp(ast::ExprBinOp { op, lhs, rhs }),
                TextSpan::new(text, span),
            );
            lhs_is_comparison = is_comparison(op);
        }

        lhs
    }

    /// Parse postfix operators (?, !, @, field projections, and index).
    ///
    /// Handles:
    /// - `?` - unwrap Option with early return
    /// - `!` - unwrap Result with early return
    /// - `@` - clone/coerce (widen or clone to fit target type)
    /// - `.field` - struct field projection
    /// - `.0` - tuple index projection
    /// - `[expr]` - index expression (produces fallible place)
    ///
    /// When an index `[expr]` is followed by `?` or `!` and the base expression
    /// can be decomposed into a root name + field steps, produces
    /// `ExprFunKind::Place` instead of `TryOption(Index(...))`.
    /// `start` is where the chain begins: where `expr` was written, its
    /// parentheses included. Each postfix expression is spanned from there,
    /// as all of `t.0`, `o?`, `l[0]!` or `u8.max_value()`.
    pub(super) fn parse_postfix_try_operators(&mut self, mut expr: ast::ExprId, start: usize) -> ast::ExprId {
        let chain_start = start;
        loop {
            // A postfix operator is written against what it operates on, so
            // one with a space before it is not attached to this expression.
            if !self.glued_left() {
                break;
            }
            match self.peek() {
                Some(TreeToken::Token(token)) => {
                    let TextSpan { source: text, .. } = self.extract_text_span(&TreeToken::Token(token.C()));
                    match token.kind {
                        TokenKind::Sigil(Sigil::Question) => {
                            self.next(); // consume ?
                            let end_pos = self.last_byte_end();
                            let span = chain_start..end_pos;
                            expr = self.create_expr(
                                ast::ExprFunKind::TryOption(ast::ExprTryOption { operand: expr }),
                                TextSpan::new(text, span),
                            );
                        }
                        TokenKind::Sigil(Sigil::Exclamation) => {
                            self.next(); // consume !
                            let end_pos = self.last_byte_end();
                            let span = chain_start..end_pos;
                            expr = self.create_expr(
                                ast::ExprFunKind::TryResult(ast::ExprTryResult { operand: expr }),
                                TextSpan::new(text, span),
                            );
                        }
                        TokenKind::Sigil(Sigil::At) => {
                            self.next(); // consume @
                            let end_pos = self.last_byte_end();
                            let span = chain_start..end_pos;
                            expr = self.create_expr(
                                ast::ExprFunKind::CloneCoerce(ast::ExprCloneCoerce { operand: expr }),
                                TextSpan::new(text, span),
                            );
                        }
                        TokenKind::Sigil(Sigil::Dot) => {
                            // Note: .< and .> are already tokenized as DotLess/DotGreater,
                            // so a bare Dot is always a field projection.
                            self.next(); // consume .
                            let field = self.parse_field_selector();
                            let end_pos = self.last_byte_end();
                            let span = chain_start..end_pos;
                            // If base is a Place, push Field step directly.
                            if let ast::ExprFunKind::Place(place) = self.expr_kind(expr) {
                                let (root, hinted) = (place.root, place.hinted);
                                let mut steps = place.steps.C();
                                steps.push(ast::PlaceStep::Field(field));
                                expr = self.create_expr(
                                    ast::ExprFunKind::Place(ast::Place { root, steps, hinted }),
                                    TextSpan::new(text, span),
                                );
                            } else {
                                expr = self.create_expr(
                                    ast::ExprFunKind::FieldProj(ast::ExprFieldProj { base: expr, field }),
                                    TextSpan::new(text, span),
                                );
                            }
                        }
                        _ => break,
                    }
                }
                Some(TreeToken::Branch { sigil: Sigil::ParenOpen, .. }) => {
                    expr = self.parse_postfix_call(expr, chain_start);
                }
                Some(TreeToken::Branch { sigil: Sigil::BracketOpen, .. }) => {
                    // Index access: expr[index_expr]
                    let text = self.source_text();
                    let start_pos = chain_start;
                    let inner = match self.next() {
                        Some(TreeToken::Branch { sigil: Sigil::BracketOpen, inner, .. }) => inner,
                        _ => unreachable!(),
                    };
                    let mut sub = self.sub_parser(inner, None);
                    let index = sub.parse_expr_full();
                    sub.error_if_not_exhausted();
                    self.merge_from_sub(&mut sub);

                    // Check for ? or ! following the index, written against it.
                    let error_mode = if !self.glued_left() {
                        None
                    } else if self.peek_sigil(Sigil::Question) {
                        self.next(); // consume ?
                        Some(ast::IndexErrorMode::Option)
                    } else if self.peek_sigil(Sigil::Exclamation) {
                        self.next(); // consume !
                        Some(ast::IndexErrorMode::Result)
                    } else {
                        None
                    };

                    // If base is a Place, push Index step directly.
                    if let ast::ExprFunKind::Place(place) = self.expr_kind(expr) {
                        let (root, hinted) = (place.root, place.hinted);
                        let mut steps = place.steps.C();
                        steps.push(ast::PlaceStep::Index(ast::PlaceIndex {
                            index,
                            error_mode,
                        }));
                        let end_pos = self.last_byte_end();
                        let span = start_pos..end_pos;
                        expr = self.create_expr(
                            ast::ExprFunKind::Place(ast::Place { root, steps, hinted }),
                            TextSpan::new(text, span),
                        );
                    } else if let Some(error_mode) = error_mode {
                        // Non-place base with ? or ! — fall back to TryOption/TryResult wrapping Index.
                        let end_pos = self.last_byte_end();
                        let span = start_pos..end_pos;
                        let index_expr = self.create_expr(
                            ast::ExprFunKind::Index(ast::ExprIndex { base: expr, index }),
                            TextSpan::new(text, span.C()),
                        );
                        expr = self.create_expr(
                            match error_mode {
                                ast::IndexErrorMode::Option =>
                                    ast::ExprFunKind::TryOption(ast::ExprTryOption { operand: index_expr }),
                                ast::IndexErrorMode::Result =>
                                    ast::ExprFunKind::TryResult(ast::ExprTryResult { operand: index_expr }),
                            },
                            TextSpan::new(text, span),
                        );
                    } else {
                        // Non-place base, bare index — produce Index node.
                        let end_pos = self.last_byte_end();
                        let span = start_pos..end_pos;
                        expr = self.create_expr(
                            ast::ExprFunKind::Index(ast::ExprIndex { base: expr, index }),
                            TextSpan::new(text, span),
                        );
                    }
                }
                _ => break,
            }
        }
        expr
    }

    /// Parse a field selector (name or index) after a dot.
    /// Parse a call written against an expression that is not a bare name.
    ///
    /// The only such call is one qualified by a module alias, `u8.max_value()`,
    /// which until the `(` reads as a projection of a field from a value named
    /// `u8`. Nothing else can be called, as no value is a function.
    fn parse_postfix_call(&mut self, base: ast::ExprId, start: usize) -> ast::ExprId {
        let text = self.source_text();
        let callee_end = self.last_byte_end();
        let (args_iter, open_span) = match self.next() {
            Some(TreeToken::Branch { sigil: Sigil::ParenOpen, open, inner, .. }) => {
                (inner, TextSpan::new(self.source_text(), open.span()))
            }
            _ => unreachable!("the caller saw a `(`"),
        };
        let (args, arg_modes) = self.parse_function_call_args(args_iter, Some((open_span, "in this argument list")));
        let callee = TextSpan::new(text, start..callee_end);
        let call_span = TextSpan::new(text, start..self.last_byte_end());

        let qualified = match self.expr_kind(base) {
            ast::ExprFunKind::Place(place) if place.hinted.is_none() => match place.steps.as_slice() {
                [ast::PlaceStep::Field(ast::FieldSelector::Name(name))] => Some((place.root, *name)),
                _ => None,
            },
            _ => None,
        };
        let Some((qualifier, name)) = qualified else {
            return self.emit_expr_error(callee,
                "only a function can be called",
                PCode::CallOfNonFunction,
                "this is not a function, or a function in a module"
            );
        };

        self.record_qualified_call(qualifier, name);
        let call = ast::ExprFunctionCall {
            local_index: self.next_call_index(),
            qualifier: Some(qualifier),
            name,
            args,
            arg_modes,
        };
        self.create_expr(ast::ExprFunKind::FunctionCall(call), call_span)
    }

    /// Parse what follows a `.`: a field's name, or a tuple's index.
    ///
    /// An index is digits that fit a `u32`; a name is a name. Anything else
    /// is reported (P079) and stands in as a field no type has.
    pub(super) fn parse_field_selector(&mut self) -> ast::FieldSelector<'db> {
        use datalove_datalit::parser_util::EmitTo;
        let ts = self.error_span();
        if let Some(word) = self.peek_word() {
            if word.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(idx) = word.parse::<u32>() {
                    self.next();
                    return ast::FieldSelector::Index(idx);
                }
            } else if let Some(name) = self.eat_name() {
                return ast::FieldSelector::Name(name);
            }
        }
        self.had_error = true;
        bct::diagnostic::DiagnosticBuilder::error(self.db, "expected a field name or a tuple index after `.`")
            .code(PCode::BadFieldSelector.as_str())
            .primary_label(ts, "not a field name, nor a tuple index that fits a `u32`")
            .emit_to(&self.sink);
        // A word that is neither is taken, so it is not reported again.
        if self.peek_word().is_some() {
            self.next();
        }
        ast::FieldSelector::Name(InternedText::new(self.db, "<error>".S()))
    }

    /// Get operator precedence (higher number = higher precedence).
    fn binop_precedence(op: ast::BinOp) -> u8 {
        match op {
            // Logical or/xor (lowest precedence).
            ast::BinOp::Or | ast::BinOp::Xor => 1,

            // Logical and.
            ast::BinOp::And => 2,

            // Comparison operators.
            ast::BinOp::Eq | ast::BinOp::Ne |
            ast::BinOp::Lt | ast::BinOp::Gt |
            ast::BinOp::Le | ast::BinOp::Ge => 3,

            // Addition and subtraction (all variants).
            ast::BinOp::Add | ast::BinOp::Sub |
            ast::BinOp::AddChecked | ast::BinOp::SubChecked |
            ast::BinOp::AddOptional | ast::BinOp::SubOptional |
            ast::BinOp::AddWrapping | ast::BinOp::SubWrapping |
            ast::BinOp::AddSaturating | ast::BinOp::SubSaturating => 4,

            // Multiplication and division (highest precedence).
            ast::BinOp::Mul | ast::BinOp::Div |
            ast::BinOp::MulChecked | ast::BinOp::DivChecked |
            ast::BinOp::MulOptional | ast::BinOp::DivOptional |
            ast::BinOp::MulWrapping | ast::BinOp::MulSaturating => 5,
        }
    }

    /// Peek at the next token(s) and return the binary operator if present.
    ///
    /// An operator written against one of its neighbours and not the other is
    /// a prefix or a postfix operator rather than this one, so the expression
    /// ends before it: `a -1` is `a` and then `-1`. A word operator is
    /// delimited by being a word, which is why only the sigils are asked
    /// about their spacing.
    fn peek_binop(&self) -> Option<ast::BinOp> {
        let op = self.peek_binop_ignoring_spacing()?;
        if self.peek_is_sigil() && !self.is_infix_spacing() {
            return None;
        }
        Some(op)
    }

    /// Whether the token at the cursor is a sigil.
    fn peek_is_sigil(&self) -> bool {
        matches!(
            self.peek(),
            Some(TreeToken::Token(token)) if matches!(token.kind, TokenKind::Sigil(_))
        )
    }

    /// What to say about an operator written against one side only, and its
    /// code.
    ///
    /// An expression that ended at one of these ended because of how it was
    /// spaced, which is worth saying rather than reporting the operator as a
    /// token nobody expected.
    pub(super) fn lopsided_operator(&self) -> Option<(PCode, String, String)> {
        if self.peek_sigil(Sigil::ParenOpen) && !self.glued_left() {
            return Some((
                PCode::SpacedPostfix,
                S("this `(` is written apart from what it calls"),
                S("a call's arguments are written against what is called"),
            ));
        }
        let Some(TreeToken::Token(token)) = self.peek() else {
            return None;
        };
        let TokenKind::Sigil(sigil) = token.kind else {
            return None;
        };
        let text = sigil.as_str();

        if self.peek_binop_ignoring_spacing().is_some() && !self.is_infix_spacing() {
            let fixity = if self.glued_right() { "prefix" } else { "postfix" };
            return Some((
                PCode::LopsidedOperator,
                fmt!("this `{text}` is spaced as a {fixity} operator"),
                S("an operator between two things is written against both of them, or against neither"),
            ));
        }

        if Self::is_postfix_sigil(sigil) && !self.glued_left() {
            return Some((
                PCode::SpacedPostfix,
                fmt!("this `{text}` is written apart from what it applies to"),
                S("a postfix operator is written against the expression before it"),
            ));
        }

        None
    }

    /// Whether a sigil is one of the operators written after its operand.
    fn is_postfix_sigil(sigil: Sigil) -> bool {
        matches!(
            sigil,
            Sigil::Question | Sigil::Exclamation | Sigil::At | Sigil::Dot,
        )
    }

    /// The binary operator at the cursor, whatever its spacing says.
    fn peek_binop_ignoring_spacing(&self) -> Option<ast::BinOp> {
        match self.peek() {
            Some(TreeToken::Token(token)) => {
                match token.kind {
                    // Keyword operators (logical).
                    TokenKind::Word => {
                        match token.word_str(self.text()) {
                            Some("and") => Some(ast::BinOp::And),
                            Some("or") => Some(ast::BinOp::Or),
                            Some("xor") => Some(ast::BinOp::Xor),
                            _ => None,
                        }
                    }

                    // Two-character operators.
                    TokenKind::Sigil(Sigil::PlusExclamation) => Some(ast::BinOp::AddChecked),
                    TokenKind::Sigil(Sigil::MinusExclamation) => Some(ast::BinOp::SubChecked),
                    TokenKind::Sigil(Sigil::StarExclamation) => Some(ast::BinOp::MulChecked),
                    TokenKind::Sigil(Sigil::SlashExclamation) => Some(ast::BinOp::DivChecked),

                    TokenKind::Sigil(Sigil::PlusQuestion) => Some(ast::BinOp::AddOptional),
                    TokenKind::Sigil(Sigil::MinusQuestion) => Some(ast::BinOp::SubOptional),
                    TokenKind::Sigil(Sigil::StarQuestion) => Some(ast::BinOp::MulOptional),
                    TokenKind::Sigil(Sigil::SlashQuestion) => Some(ast::BinOp::DivOptional),

                    TokenKind::Sigil(Sigil::PlusPercent) => Some(ast::BinOp::AddWrapping),
                    TokenKind::Sigil(Sigil::MinusPercent) => Some(ast::BinOp::SubWrapping),
                    TokenKind::Sigil(Sigil::StarPercent) => Some(ast::BinOp::MulWrapping),

                    TokenKind::Sigil(Sigil::PlusBar) => Some(ast::BinOp::AddSaturating),
                    TokenKind::Sigil(Sigil::MinusBar) => Some(ast::BinOp::SubSaturating),
                    TokenKind::Sigil(Sigil::StarBar) => Some(ast::BinOp::MulSaturating),

                    TokenKind::Sigil(Sigil::EqualsEquals) => Some(ast::BinOp::Eq),
                    TokenKind::Sigil(Sigil::ExclamationEquals) => Some(ast::BinOp::Ne),
                    TokenKind::Sigil(Sigil::DotLess) => Some(ast::BinOp::Lt),
                    TokenKind::Sigil(Sigil::DotGreater) => Some(ast::BinOp::Gt),
                    TokenKind::Sigil(Sigil::LessEquals) => Some(ast::BinOp::Le),
                    TokenKind::Sigil(Sigil::GreaterEquals) => Some(ast::BinOp::Ge),

                    // Single-character operators (basic arithmetic).
                    TokenKind::Sigil(Sigil::Plus) => Some(ast::BinOp::Add),
                    TokenKind::Sigil(Sigil::Minus) => Some(ast::BinOp::Sub),
                    TokenKind::Sigil(Sigil::Star) => Some(ast::BinOp::Mul),
                    TokenKind::Sigil(Sigil::SlashForward) => Some(ast::BinOp::Div),

                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Consume the operator token(s).
    fn eat_binop(&mut self, expected_op: ast::BinOp) {
        // Peek to verify we're consuming the right operator.
        if let Some(op) = self.peek_binop() {
            if op == expected_op {
                self.next(); // consume the operator token
                return;
            }
        }
        panic!("expected binary operator {:?}", expected_op);
    }

    /// Parse primary expression (literals, names, parenthesized expressions).
    /// Parse the payload of `some`, `ok`, `er`, `data`, `error` or `term`.
    ///
    /// A primary expression and the postfix operators on it, so `some x@` is
    /// `some (x@)`. Every payload is read here, whether or not a hint is
    /// written over the constructor, so that the two read the same.
    ///
    /// A binary operator after a payload is refused. It could only mean the
    /// operator applies to the constructed value, which none of these have,
    /// or that the payload reaches further than it does; either way what was
    /// meant needs parentheses to say.
    pub(super) fn parse_payload(&mut self) -> ast::ExprId {
        let start = self.current_byte_pos();
        let payload = self.parse_expr_primary();
        let payload = self.parse_postfix_try_operators(payload, start);
        if self.peek_binop().is_some() {
            use datalove_datalit::parser_util::EmitTo;
            let ts = self.peek_text_span();
            let op = ts.source.as_str(self.db)[ts.span.C()].S();
            self.had_error = true;
            bct::diagnostic::DiagnosticBuilder::error(self.db, &fmt!("`{op}` after a constructor's payload"))
                .code(PCode::OperatorAfterPayload.as_str())
                .primary_label(ts, "the payload ends before this")
                .note(&fmt!("a payload is one expression. Parenthesize `a {op} b` to put the \
operation in the payload, or the whole constructor to apply it to what is built"))
                .emit_to(&self.sink);
        }
        payload
    }

    pub(super) fn parse_expr_primary(&mut self) -> ast::ExprId {
        // Check for unary operators (-, -?, -!, -%, -|, not).
        if let Some(TreeToken::Token(token)) = self.peek() {
            let unary_op = match token.kind {
                TokenKind::Sigil(Sigil::Minus) => Some(ast::UnaryOp::Neg),
                TokenKind::Sigil(Sigil::MinusQuestion) => Some(ast::UnaryOp::NegOptional),
                TokenKind::Sigil(Sigil::MinusExclamation) => Some(ast::UnaryOp::NegResult),
                TokenKind::Sigil(Sigil::MinusPercent) => Some(ast::UnaryOp::NegWrapping),
                TokenKind::Sigil(Sigil::MinusBar) => Some(ast::UnaryOp::NegSaturating),
                TokenKind::Word => {
                    match token.word_str(self.text()) {
                        Some("not") => Some(ast::UnaryOp::Not),
                        _ => None,
                    }
                }
                _ => None,
            };

            if let Some(op) = unary_op {
                let start = self.current_byte_pos();
                let text = self.source_text();
                self.next(); // Consume the operator.
                // Postfix binds tighter than prefix: `not s.a` is `not (s.a)`.
                let operand_start = self.current_byte_pos();
                let operand = self.parse_expr_primary();
                let operand = self.parse_postfix_try_operators(operand, operand_start);
                let span = start..self.last_byte_end();
                return self.create_expr(
                    ast::ExprFunKind::UnaryOp(ast::ExprUnaryOp { op, operand }),
                    TextSpan::new(text, span),
                );
            }
        }

        // Check if it starts with a type hint (`:`) - use new inline variants.
        if self.peek_colon_type_hint() {
            return self.parse_hinted();
        }

        // Peek the next token to determine how to parse this expression.
        match self.peek() {
            Some(TreeToken::Token(token)) => {
                // If it's a word token, check if it's a datalit keyword or a datafun name.
                match token.kind {
                    TokenKind::Word => {
                        if let Some(word) = token.word_str(self.text()) {
                            // Check against datalit keywords - use new inline variants.
                            match word {
                                // Standalone literals - always keywords.
                                "true" | "false" | "none" => {
                                    // Capture span before parsing for diagnostic reporting.
                                    let ts = self.peek_text_span();
                                    let expr_kind = self.parse_lit_expr();
                                    self.create_expr(expr_kind, ts)
                                }
                                // some/ok/er are always keywords - they require a payload expression.
                                "some" | "ok" | "er" => {
                                    // Capture span before parsing for diagnostic reporting.
                                    let ts = self.peek_text_span();
                                    self.next(); // consume the keyword
                                    let payload = self.parse_payload();
                                    let expr_kind = match word {
                                        "some" => ast::ExprFunKind::Some(ast::ExprSome { payload }),
                                        "ok" => ast::ExprFunKind::Ok(ast::ExprOk { payload }),
                                        "er" => ast::ExprFunKind::Er(ast::ExprEr { payload }),
                                        _ => unreachable!(),
                                    };
                                    let ts = TextSpan::new(ts.source, ts.span.start..self.last_byte_end());
                                    self.create_expr(expr_kind, ts)
                                }
                                // data/error are always keywords - they require a value expression.
                                "data" | "error" => {
                                    let ts = self.peek_text_span();
                                    self.next(); // consume the keyword
                                    let value = self.parse_payload();
                                    let expr_kind = match word {
                                        "data" => ast::ExprFunKind::Data(ast::ExprData { value }),
                                        "error" => ast::ExprFunKind::Error(ast::ExprError { value }),
                                        _ => unreachable!(),
                                    };
                                    let ts = TextSpan::new(ts.source, ts.span.start..self.last_byte_end());
                                    self.create_expr(expr_kind, ts)
                                }
                                // Atom expression: `atom Name`.
                                "atom" => {
                                    let ts = self.peek_text_span();
                                    self.next(); // consume "atom"
                                    let name = match self.eat_name() {
                                        Some(n) => n,
                                        None => {
                                            return self.emit_expr_error(ts,
                                                "expected name after 'atom'",
                                                DCode::AtomWithoutName,
                                                "expected atom name"
                                            );
                                        }
                                    };
                                    // The expression is all of it, the keyword through what it holds.
                                    let ts = TextSpan::new(ts.source, ts.span.start..self.last_byte_end());
                                    self.create_expr(
                                        ast::ExprFunKind::Atom(ast::ExprAtom { name }),
                                        ts
                                    )
                                }
                                // Term expression: `term Name payload`.
                                "term" => {
                                    let ts = self.peek_text_span();
                                    self.next(); // consume "term"
                                    let name = match self.eat_name() {
                                        Some(n) => n,
                                        None => {
                                            return self.emit_expr_error(ts,
                                                "expected name after 'term'",
                                                DCode::TermWithoutName,
                                                "expected term name"
                                            );
                                        }
                                    };
                                    let payload = self.parse_payload();
                                    // The expression is all of it, the keyword through what it holds.
                                    let ts = TextSpan::new(ts.source, ts.span.start..self.last_byte_end());
                                    self.create_expr(
                                        ast::ExprFunKind::Term(ast::ExprTerm { name, payload }),
                                        ts
                                    )
                                }
                                // Enum literal expression: `enum { atom Foo }`.
                                "enum" => {
                                    let ts = self.peek_text_span();
                                    self.next(); // consume "enum"
                                    // Parse the inner variant expression in braces.
                                    let Some(iter) = self.eat_branch(Sigil::BraceOpen) else {
                                        return self.emit_expr_error(ts,
                                            "expected '{' after 'enum'",
                                            DCode::EnumLiteralWithoutBrace,
                                            "expected '{'"
                                        );
                                    };
                                    let mut sub = self.sub_parser(iter, None);
                                    let variant = sub.parse_expr_full();
                                    // A trailing comma closes the one item, as it may anywhere.
                                    sub.eat_sigil(Sigil::Comma);
                                    sub.error_if_not_exhausted();
                                    self.merge_from_sub(&mut sub);
                                    // The expression is all of it, the keyword through what it holds.
                                    let ts = TextSpan::new(ts.source, ts.span.start..self.last_byte_end());
                                    self.create_expr(
                                        ast::ExprFunKind::EnumLiteral(ast::ExprEnumLiteral { variant }),
                                        ts
                                    )
                                }
                                // Intrinsic call: icall name(args)
                                "icall" => {
                                    let ts = self.peek_text_span();
                                    self.next(); // consume "icall"

                                    // Parse intrinsic name.
                                    let intrinsic_name = match self.eat_name() {
                                        Some(name) => name,
                                        None => {
                                            return self.emit_expr_error(ts,
                                                "expected intrinsic name after 'icall'",
                                                PCode::IcallWithoutName,
                                                "expected intrinsic name"
                                            );
                                        }
                                    };

                                    // Parse arguments in parentheses, written against the
                                    // name as any call's are. Spaced apart, they are
                                    // reported and read anyway.
                                    if self.peek_sigil(Sigil::ParenOpen) && !self.glued_left() {
                                        self.report_spaced_postfix();
                                    }
                                    let (args, intrinsic_arg_modes) = match self.peek() {
                                        Some(TreeToken::Branch { sigil: Sigil::ParenOpen, .. }) => {
                                            let (args_iter, open_span) = match self.next() {
                                                Some(TreeToken::Branch { sigil: Sigil::ParenOpen, open, inner, .. }) => {
                                                    let open_span = TextSpan::new(self.source_text(), open.span());
                                                    (inner, open_span)
                                                }
                                                _ => unreachable!(),
                                            };
                                            // Intrinsics have no parameter modes; a marker
                                            // here is rejected during typechecking.
                                            self.parse_function_call_args(args_iter, Some((open_span, "in this argument list")))
                                        }
                                        _ => {
                                            // Where the `(` should be: what is
                                            // there instead, or the gap.
                                            let at = self.peek_text_span();
                                            return self.emit_expr_error(at,
                                                "expected '(' after intrinsic name",
                                                PCode::IcallWithoutParen,
                                                "expected '('"
                                            );
                                        }
                                    };

                                    let ts = TextSpan::new(ts.source, ts.span.start..self.last_byte_end());
                                    self.create_expr(
                                        ast::ExprFunKind::IntrinsicCall(ast::ExprIntrinsicCall {
                                            name: intrinsic_name,
                                            args,
                                            arg_modes: intrinsic_arg_modes,
                                        }),
                                        ts
                                    )
                                }
                                num if Self::is_number_word(num) => {
                                    // A number may be several tokens glued, `1.5e3`.
                                    let ts = self.peek_text_span();
                                    let expr_kind = self.parse_lit_expr();
                                    let ts = TextSpan::new(ts.source, ts.span.start..self.last_byte_end());
                                    self.create_expr(expr_kind, ts)
                                }
                                _ => {
                                    // It's a datafun name or function call.
                                    // Capture span before consuming token.
                                    let ts = self.peek_text_span();
                                    self.next(); // consume the token
                                    let name = InternedText::new(self.db, word.S());

                                    // A `(` written against the name makes it a call. One
                                    // written apart is left for the caller to refuse.
                                    if self.peek_sigil(Sigil::ParenOpen) && self.glued_left() {
                                        // It's a function call.
                                        let (args_iter, open_span) = match self.next() {
                                            Some(TreeToken::Branch { sigil: Sigil::ParenOpen, open, inner, .. }) => {
                                                let open_span = TextSpan::new(self.source_text(), open.span());
                                                (inner, open_span)
                                            }
                                            _ => unreachable!(),
                                        };
                                        let (args, arg_modes) = self.parse_function_call_args(args_iter, Some((open_span, "in this argument list")));
                                        // The call is all of it, the name through the `)`.
                                        let ts = TextSpan::new(ts.source, ts.span.start..self.last_byte_end());
                                        let call = ast::ExprFunctionCall {
                                            local_index: self.next_call_index(),
                                            qualifier: None,
                                            name,
                                            args,
                                            arg_modes,
                                        };
                                        self.create_expr(
                                            ast::ExprFunKind::FunctionCall(call),
                                            ts
                                        )
                                    } else {
                                        // It's just a variable name.
                                        self.create_expr(
                                            ast::ExprFunKind::Place(ast::Place { root: name, steps: vec![], hinted: None }),
                                            ts
                                        )
                                    }
                                }
                            }
                        } else {
                            let ts = self.peek_text_span();
                            self.next();
                            self.emit_expr_error(ts,
                                "unexpected token in expression",
                                PCode::UnexpectedToken,
                                "unexpected token"
                            )
                        }
                    }
                    TokenKind::String => {
                        let raw = token.text(self.text());
                        let ts = self.peek_text_span();
                        self.next();
                        if let Err(error) = parser_util::string_literal_value(raw) {
                            let (message, label) = parser_util::escape_complaint(&error);
                            return self.emit_expr_error(ts, &message, DCode::BadStringEscape, &label);
                        }
                        let value = InternedText::new(self.db, raw.S());
                        self.create_expr(
                            ast::ExprFunKind::String(ast::ExprString { value }),
                            ts,
                        )
                    }
                    TokenKind::Sigil(Sigil::Hash) => {
                        let temporal = parser_util::eat_temporal(self).expect("a `#` is at the cursor");
                        let ts = TextSpan::new(self.source_text(), temporal.span.C());
                        match temporal.literal {
                            Ok(literal) => self.create_expr(
                                ast::ExprFunKind::Temporal(datalove_datalit::ast::ExprTemporal { literal }),
                                ts,
                            ),
                            Err(error) => {
                                let (message, label) = parser_util::temporal_complaint(error);
                                self.emit_expr_error(ts, &message, DCode::BadTemporal, &label)
                            }
                        }
                    }
                    _ => {
                        let ts = self.peek_text_span();
                        // Consumed, because a caller that reads expressions
                        // until the tokens run out has nothing else to move it
                        // along: a tensor's innermost axis is separated by
                        // spaces, so the loop over its elements ends only when
                        // the parser has eaten them all.
                        self.next();
                        self.emit_expr_error(ts,
                            "unexpected token in expression",
                            PCode::UnexpectedToken,
                            "unexpected token"
                        )
                    }
                }
            }
            Some(TreeToken::Branch { sigil, .. }) => {
                // Check if it's a tuple (ParenOpen) - parse as datafun tuple.
                // Other branches like {}, [] are literal expressions.
                if matches!(sigil, Sigil::ParenOpen) {
                    self.parse_datafun_tuple()
                } else {
                    // Capture span before parsing for diagnostic reporting.
                    let ts = self.peek_text_span();
                    let expr_kind = self.parse_lit_expr();
                    self.create_expr(expr_kind, ts)
                }
            }
            None => {
                let ts = self.peek_text_span();
                self.emit_expr_error(ts,
                    "expected expression",
                    PCode::ExpectedExpression,
                    "expected expression"
                )
            }
        }
    }

    pub(super) fn parse_function_call_args(
        &mut self,
        iter: Cursor<'db>,
        context: Option<(TextSpan, &'static str)>,
    ) -> (Vec<ast::ExprId>, Vec<Option<ast::ParamMode>>) {
        let mut sub = self.sub_parser(iter, context);
        let args = sub.parse_comma_separated(|p| {
            let mode = p.parse_arg_mode();
            (p.parse_expr_full(), mode)
        });
        sub.error_if_not_exhausted();
        self.merge_from_sub(&mut sub);
        args.into_iter().unzip()
    }

    /// Parse a `ref`, `mut` or `out` marker before a call argument.
    ///
    /// Returns `None` when the argument carries no marker, which denotes `in`.
    fn parse_arg_mode(&mut self) -> Option<ast::ParamMode> {
        use bct::lexer::TokenKind;

        let TreeToken::Token(t) = self.peek()? else {
            return None;
        };
        if t.kind != TokenKind::Word {
            return None;
        }
        let mode = match t.word_str(self.text())? {
            "ref" => ast::ParamMode::Ref,
            "mut" => ast::ParamMode::Mut,
            "out" => ast::ParamMode::Out,
            _ => return None,
        };
        self.next();
        Some(mode)
    }

    /// Parse a datafun tuple: (expr1, expr2, ...).
    ///
    /// Caller must have already peeked and confirmed a `ParenOpen` branch.
    pub(super) fn parse_datafun_tuple(&mut self) -> ast::ExprId {
        // Consume the ParenOpen branch and get its contents.
        let (iter, open_span) = match self.next() {
            Some(TreeToken::Branch { sigil: Sigil::ParenOpen, open, inner, .. }) => {
                let open_span = TextSpan::new(self.source_text(), open.span());
                (inner, open_span)
            }
            _ => unreachable!("caller must peek for ParenOpen before calling"),
        };
        let tuple_ts = TextSpan::new(open_span.source, open_span.span.start..self.last_byte_end());

        let mut sub = self.sub_parser(iter, Some((open_span, "in this tuple")));
        let (elements, had_comma) = sub.parse_comma_separated_with_trailing(|p| p.parse_expr_full());
        sub.error_if_not_exhausted();
        self.merge_from_sub(&mut sub);

        // Single element without comma is grouping parens, not a 1-tuple.
        if elements.len() == 1 && !had_comma {
            elements.into_iter().next().X()
        } else {
            self.create_expr(ast::ExprFunKind::Tuple(ast::ExprTuple { elements }), tuple_ts)
        }
    }
}

fn is_comparison(op: ast::BinOp) -> bool {
    use ast::BinOp::*;
    matches!(op, Eq | Ne | Lt | Gt | Le | Ge)
}
