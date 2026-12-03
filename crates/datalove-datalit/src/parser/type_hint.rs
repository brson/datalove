//! Type hint parsing.

use datalove_diagnostic_codes::DCode;
use rmx::prelude::*;

use bct::{
    lexer::Sigil,
    text::InternedText,
};

use crate::ast;
use crate::parser_util::{TextSpan, TokenStream, TokenStreamExt};
use super::state::{EmitTo, Parser};

/// A token stream a type hint can be read out of.
///
/// Datafun reads one from the middle of a statement, where a type is followed
/// by the `=` of a `let`, the `,` between two parameters, or the `where` that
/// opens a bounds clause. So the parser has to stop where the type stops and
/// leave the rest where it found it. Cutting the tokens at a guessed boundary
/// beforehand cannot do that: a caller that guessed wrong has already consumed
/// what it guessed past, and has nowhere to put it back.
pub trait TypeHintStream<'db>: TokenStream<'db> {
    /// Record a parse error and return the node that stands in for the type.
    ///
    /// Each parser keeps its own error flag and its own accumulator, so the
    /// stream reports rather than the type hint parser.
    fn type_hint_error(
        &mut self,
        ts: TextSpan,
        message: &str,
        code: DCode,
        label: &str,
    ) -> ast::TypeHint<'db>;

    /// File a bare name in type position and return the index it was filed at.
    ///
    /// Only the parser knows where its spans go, the same way it knows where
    /// its errors go. An alias is the one type a hint cannot resolve on its
    /// own, so it is the one a diagnostic has to be able to point at.
    fn alias_index(&mut self, ts: TextSpan) -> u32;

    /// The index the next alias filed against this stream would take.
    fn alias_base(&self) -> u32;

    /// Take over the aliases a branch's own parser filed, and its numbering.
    ///
    /// What is inside a branch is a whole type read by a datalit parser
    /// whatever the outer stream is, so the aliases in it are filed over
    /// there and have to be brought back for the outer stream's table to be
    /// the one the indices count into.
    fn absorb_aliases(&mut self, spans: Vec<TextSpan>, next: u32);

    /// Where the stream's diagnostics go, for the parsers a type hint makes
    /// for its branches to file theirs in the same place.
    fn sink(&self) -> crate::parser_util::Sink;
}

/// Read one type hint, consuming exactly the tokens that are part of it.
pub fn parse_type_hint<'db, S: TypeHintStream<'db>>(stream: &mut S) -> ast::TypeHint<'db> {
    // Check for ? or ! prefix for Option/Result types.
    if stream.peek_sigil(Sigil::Question) {
        stream.eat_sigil(Sigil::Question);
        let inner_type = parse_type_hint(stream);
        return ast::TypeHint::Option(ast::TypeHintOption { inner_type: Box::new(inner_type) });
    } else if stream.peek_sigil(Sigil::Exclamation) {
        stream.eat_sigil(Sigil::Exclamation);
        let inner_type = parse_type_hint(stream);
        return ast::TypeHint::Result(ast::TypeHintResult { inner_type: Box::new(inner_type) });
    }

    // A branch is a whole type on its own, so what is inside one is all type
    // and a datalit parser reads it however the outer stream is spelled.
    let db = stream.db();
    let text = stream.source_text();
    let sink = stream.sink();
    let branch = |iter, base| {
        let mut parser = Parser::from_branch_numbering_aliases(db, iter, text, base);
        parser.sink = sink.C();
        parser
    };

    // Parse base type.
    match stream.peek_word() {
        Some("bool") => { stream.eat_word("bool"); ast::TypeHint::Bool }
        Some("u8") => { stream.eat_word("u8"); ast::TypeHint::U8 }
        Some("i8") => { stream.eat_word("i8"); ast::TypeHint::I8 }
        Some("u16") => { stream.eat_word("u16"); ast::TypeHint::U16 }
        Some("i16") => { stream.eat_word("i16"); ast::TypeHint::I16 }
        Some("u32") => { stream.eat_word("u32"); ast::TypeHint::U32 }
        Some("i32") => { stream.eat_word("i32"); ast::TypeHint::I32 }
        Some("u64") => { stream.eat_word("u64"); ast::TypeHint::U64 }
        Some("i64") => { stream.eat_word("i64"); ast::TypeHint::I64 }
        Some("index") => { stream.eat_word("index"); ast::TypeHint::Index }
        Some("offset") => { stream.eat_word("offset"); ast::TypeHint::Offset }
        Some("f32") => { stream.eat_word("f32"); ast::TypeHint::F32 }
        Some("f64") => { stream.eat_word("f64"); ast::TypeHint::F64 }
        Some("int") => { stream.eat_word("int"); ast::TypeHint::Int }
        Some("string") => { stream.eat_word("string"); ast::TypeHint::String }
        Some(word) if let Some(kind) = ast::TemporalKind::from_name(word) => {
            stream.eat_word(word);
            ast::TypeHint::Temporal(kind)
        }
        Some("data") => { stream.eat_word("data"); ast::TypeHint::Data }
        Some("error") => { stream.eat_word("error"); ast::TypeHint::Error }
        Some("atom") => {
            stream.eat_word("atom");
            let name = match stream.eat_name() {
                Some(n) => n,
                None => {
                    let ts = stream.peek_text_span();
                    return stream.type_hint_error(ts,
                        "expected name after 'atom'",
                        DCode::AtomTypeWithoutName,
                        "expected atom name"
                    );
                }
            };
            ast::TypeHint::Atom(ast::TypeHintAtom { name })
        }
        Some("term") => {
            stream.eat_word("term");
            let name = match stream.eat_name() {
                Some(n) => n,
                None => {
                    let ts = stream.peek_text_span();
                    return stream.type_hint_error(ts,
                        "expected name after 'term'",
                        DCode::TermTypeWithoutName,
                        "expected term name"
                    );
                }
            };
            let payload = parse_type_hint(stream);
            ast::TypeHint::Term(ast::TypeHintTerm { name, payload: Box::new(payload) })
        }
        Some("rec") => {
            stream.eat_word("rec");
            let name_ts = stream.peek_text_span();
            let name = stream.eat_name();
            // What goes wrong with the name is carried past the body, so that
            // the body is read and not blamed on whatever follows the type.
            let refused = match name {
                None => Some(("expected name after 'rec'".S(), DCode::RecWithoutName, "expected the recursive type's name")),
                Some(n) => crate::parser_util::reserved_for(n.as_str(db), crate::parser_util::NameKind::Type)
                    .map(|why| (fmt!("a recursive type cannot be named `{}`", n.as_str(db)), DCode::RecNamedAsType, why)),
            };
            let local_index = match refused {
                None => Some(stream.alias_index(name_ts.C())),
                Some(_) => None,
            };
            let body = parse_type_hint(stream);
            match (name, refused) {
                (Some(name), None) => ast::TypeHint::Rec(ast::TypeHintRec { name, body: Box::new(body), local_index }),
                (_, Some((message, code, label))) => stream.type_hint_error(name_ts, &message, code, label),
                (None, None) => unreachable!("a missing name is refused"),
            }
        }
        Some("enum") => {
            let ts = stream.peek_text_span();
            stream.eat_word("enum");
            if let Some(iter) = stream.eat_branch(Sigil::BraceOpen) {
                let mut sub_parser = branch(iter, stream.alias_base());
                let mut seen = crate::parser_util::SeenNames::default();
                let variants = sub_parser.parse_comma_separated(|p| p.parse_enum_variant(&mut seen));
                sub_parser.error_if_not_exhausted_type_hint();
                stream.absorb_aliases(sub_parser.take_alias_spans(), sub_parser.alias_counter);
                ast::TypeHint::Enum(ast::TypeHintEnum { variants })
            } else {
                stream.type_hint_error(ts,
                    "expected '{}' after 'enum'",
                    DCode::EnumTypeWithoutBrace,
                    "expected '{' after 'enum'"
                )
            }
        }
        _ => {
            // Check for branches: parentheses for tuples, brackets for lists, braces for structs.
            if let Some(iter) = stream.eat_branch(Sigil::ParenOpen) {
                // Anonymous tuple.
                let mut sub_parser = branch(iter, stream.alias_base());
                let fields = sub_parser.parse_comma_separated(|p| p.parse_type_hint());
                sub_parser.error_if_not_exhausted_type_hint();
                stream.absorb_aliases(sub_parser.take_alias_spans(), sub_parser.alias_counter);
                ast::TypeHint::AnonTuple(ast::TypeHintAnonTuple { fields })
            } else if let Some(iter) = stream.eat_branch(Sigil::BracketOpen) {
                // List type.
                let mut sub_parser = branch(iter, stream.alias_base());
                let element_type = sub_parser.parse_type_hint();
                // A trailing comma closes the one item, as it may anywhere.
                sub_parser.eat_sigil(Sigil::Comma);
                sub_parser.error_if_not_exhausted_type_hint();
                stream.absorb_aliases(sub_parser.take_alias_spans(), sub_parser.alias_counter);
                ast::TypeHint::List(ast::TypeHintList { element_type: Box::new(element_type) })
            } else if let Some(iter) = stream.eat_branch(Sigil::BraceOpen) {
                // Anonymous struct.
                let mut sub_parser = branch(iter, stream.alias_base());
                let mut seen = crate::parser_util::SeenNames::default();
                let fields = sub_parser.parse_comma_separated(|p| p.parse_type_hint_named_field(&mut seen, "field"));
                sub_parser.error_if_not_exhausted_type_hint();
                stream.absorb_aliases(sub_parser.take_alias_spans(), sub_parser.alias_counter);
                ast::TypeHint::AnonStruct(ast::TypeHintAnonStruct { fields })
            } else if let Some(iter) = stream.eat_branch(Sigil::BracePipeOpen) {
                // Table type hint.
                let mut sub_parser = branch(iter, stream.alias_base());
                let mut seen = crate::parser_util::SeenNames::default();
                let columns = sub_parser.parse_comma_separated(|p| p.parse_type_hint_named_field(&mut seen, "column"));
                sub_parser.error_if_not_exhausted_type_hint();
                stream.absorb_aliases(sub_parser.take_alias_spans(), sub_parser.alias_counter);
                ast::TypeHint::Table(ast::TypeHintTable { columns })
            } else if let Some(iter) = stream.eat_branch(Sigil::PercentBraceOpen) {
                // Map type hint: %{K -> V}
                let mut sub_parser = branch(iter, stream.alias_base());
                let key_type = sub_parser.parse_type_hint();
                if !sub_parser.eat_sigil(Sigil::Arrow) {
                    let ts = sub_parser.peek_text_span();
                    return stream.type_hint_error(ts,
                        "expected '->' between map key and value types",
                        DCode::MapTypeWithoutArrow,
                        "expected '->' between key and value types"
                    );
                }
                let value_type = sub_parser.parse_type_hint();
                sub_parser.eat_sigil(Sigil::Comma);
                sub_parser.error_if_not_exhausted_type_hint();
                stream.absorb_aliases(sub_parser.take_alias_spans(), sub_parser.alias_counter);
                ast::TypeHint::Map(ast::TypeHintMap { key_type: Box::new(key_type), value_type: Box::new(value_type) })
            } else if let Some(iter) = stream.eat_branch(Sigil::HashBraceOpen) {
                // Set type hint: #{T}
                let mut sub_parser = branch(iter, stream.alias_base());
                let element_type = sub_parser.parse_type_hint();
                // A trailing comma closes the one item, as it may anywhere.
                sub_parser.eat_sigil(Sigil::Comma);
                sub_parser.error_if_not_exhausted_type_hint();
                stream.absorb_aliases(sub_parser.take_alias_spans(), sub_parser.alias_counter);
                ast::TypeHint::Set(ast::TypeHintSet { element_type: Box::new(element_type) })
            } else if let Some(iter) = stream.eat_branch(Sigil::BracketPipeOpen) {
                // Tensor type hint: [|T, N|]
                let mut sub_parser = branch(iter, stream.alias_base());
                let element_type = sub_parser.parse_type_hint();
                // What goes wrong is carried out rather than returned from
                // here, so that the aliases the element type filed are handed
                // back on every way out of this branch and not just the one
                // that reaches a tensor.
                let rank = if !sub_parser.eat_sigil(Sigil::Comma) {
                    Err((
                        sub_parser.peek_text_span(),
                        "expected comma between tensor element type and rank",
                        DCode::TensorTypeWithoutComma,
                        "expected ',' after element type",
                    ))
                } else {
                    let ts = sub_parser.peek_text_span();
                    match sub_parser.parse_u32_literal() {
                        Some(0) => Err((
                            ts,
                            "a tensor has at least one axis",
                            DCode::TensorTypeRankZero,
                            "rank 0 is refused",
                        )),
                        Some(r) => Ok(r),
                        None => Err((
                            ts,
                            "expected rank (positive integer)",
                            DCode::BadTensorRank,
                            "expected rank",
                        )),
                    }
                };
                if rank.is_ok() {
                    // A trailing comma closes the rank, as it may in any list.
                    sub_parser.eat_sigil(Sigil::Comma);
                    sub_parser.error_if_not_exhausted_type_hint();
                }
                stream.absorb_aliases(sub_parser.take_alias_spans(), sub_parser.alias_counter);
                match rank {
                    Ok(rank) => ast::TypeHint::Tensor(
                        ast::TypeHintTensor { element_type: Box::new(element_type), rank },
                    ),
                    Err((ts, message, code, label)) => {
                        stream.type_hint_error(ts, message, code, label)
                    }
                }
            } else if let Some(word) = stream.peek_word()
                .filter(|word| !word.starts_with(|c: char| c.is_ascii_digit()))
            {
                // A name: an alias, or a type parameter. A word beginning
                // with a digit is not a name, as it is nowhere. Whether one of that
                // name exists is not known here, so what a misspelled or
                // miscased name was meant as is said where it fails to
                // resolve, not here, where it might be an alias of that name.
                let name = InternedText::new(stream.db(), word.S());
                let ts = stream.peek_text_span();
                stream.next(); // consume the identifier
                let local_index = Some(stream.alias_index(ts));
                ast::TypeHint::Alias(ast::TypeHintAlias { name, local_index })
            } else {
                let ts = stream.peek_text_span();
                // A word written where the type goes is taken, so that what
                // follows is not blamed for it. A sigil is left: it is more
                // likely what follows a type that was never written.
                if stream.peek_word().is_some() {
                    stream.next();
                }
                stream.type_hint_error(ts,
                    "unexpected token in type hint",
                    DCode::UnexpectedTypeToken,
                    "unexpected token in type hint"
                )
            }
        }
    }
}

impl<'db> TypeHintStream<'db> for Parser<'db> {
    fn type_hint_error(
        &mut self,
        ts: TextSpan,
        message: &str,
        code: DCode,
        label: &str,
    ) -> ast::TypeHint<'db> {
        self.emit_type_hint_error(ts, message, code, label)
    }

    /// Number the alias without keeping where it was.
    ///
    /// Datalit resolves no aliases -- a bare name in a data literal's type is
    /// always an error, and the datafun layer above is what has a map to look
    /// one up in -- so there is nothing here that would point at one.
    fn alias_index(&mut self, ts: TextSpan) -> u32 {
        let index = self.alias_counter;
        self.alias_counter += 1;
        self.alias_spans.push(TextSpan::new(ts.source, ts.span));
        index
    }

    fn alias_base(&self) -> u32 {
        self.alias_counter
    }

    fn absorb_aliases(&mut self, spans: Vec<TextSpan>, next: u32) {
        self.alias_spans.extend(spans);
        self.alias_counter = next;
    }

    fn sink(&self) -> crate::parser_util::Sink {
        self.sink.C()
    }
}

impl<'db> Parser<'db> {
    pub(super) fn parse_type_hint(&mut self) -> ast::TypeHint<'db> {
        parse_type_hint(self)
    }

    /// Parse a single enum variant: `atom Name` or `term Name Type`.
    fn parse_enum_variant(&mut self, seen: &mut crate::parser_util::SeenNames<'db>) -> ast::TypeHintEnumVariant<'db> {
        match self.peek_word() {
            Some("atom") => {
                self.eat_word("atom");
                let name_ts = self.peek_text_span();
                let name = match self.eat_name() {
                    Some(n) => {
                        if let Some(twice) = seen.take_reported(self.db, n, name_ts, "variant") {
                            twice.emit_to(&self.sink);
                            self.had_error = true;
                        }
                        n
                    }
                    None => {
                        let ts = self.peek_text_span();
                        self.emit_type_hint_error(ts, "expected name after 'atom'", DCode::AtomTypeWithoutName, "expected atom name");
                        use rmx::prelude::*;
                        InternedText::new(self.db, "<error>".S())
                    }
                };
                ast::TypeHintEnumVariant { name, payload: None }
            }
            Some("term") => {
                self.eat_word("term");
                let name_ts = self.peek_text_span();
                let name = match self.eat_name() {
                    Some(n) => {
                        if let Some(twice) = seen.take_reported(self.db, n, name_ts, "variant") {
                            twice.emit_to(&self.sink);
                            self.had_error = true;
                        }
                        n
                    }
                    None => {
                        let ts = self.peek_text_span();
                        self.emit_type_hint_error(ts, "expected name after 'term'", DCode::TermTypeWithoutName, "expected term name");
                        use rmx::prelude::*;
                        InternedText::new(self.db, "<error>".S())
                    }
                };
                let payload = self.parse_type_hint();
                ast::TypeHintEnumVariant { name, payload: Some(Box::new(payload)) }
            }
            _ => {
                let ts = self.peek_text_span();
                self.emit_type_hint_error(ts, "expected 'atom' or 'term' in enum variant", DCode::BadEnumVariant, "expected 'atom' or 'term'");
                use rmx::prelude::*;
                let name = InternedText::new(self.db, "<error>".S());
                ast::TypeHintEnumVariant { name, payload: None }
            }
        }
    }

    fn parse_type_hint_named_field(
        &mut self,
        seen: &mut crate::parser_util::SeenNames<'db>,
        what: &str,
    ) -> ast::TypeHintNamedField<'db> {
        let name_ts = self.peek_text_span();
        let name = match self.eat_name() {
            Some(n) => {
                if let Some(twice) = seen.take_reported(self.db, n, name_ts, what) {
                    twice.emit_to(&self.sink);
                    self.had_error = true;
                }
                n
            }
            None => {
                // No name found - emit error and create placeholder.
                let ts = self.peek_text_span();
                let error_hint = self.emit_type_hint_error(ts.C(),
                    "expected field name in struct definition",
                    DCode::StructTypeFieldSyntax,
                    "expected field name"
                );
                // Create a placeholder name for the error field.
                use rmx::prelude::*;
                let placeholder_name = InternedText::new(self.db, "<error>".S());
                return ast::TypeHintNamedField { name: placeholder_name, type_hint: Box::new(error_hint) };
            }
        };
        if !self.eat_sigil(Sigil::Colon) {
            let ts = self.peek_text_span();
            let error_hint = self.emit_type_hint_error(ts,
                "expected ':' after field name in struct definition",
                DCode::StructTypeFieldSyntax,
                "expected ':' after field name"
            );
            return ast::TypeHintNamedField { name, type_hint: Box::new(error_hint) };
        }
        let type_hint = self.parse_type_hint();
        ast::TypeHintNamedField { name, type_hint: Box::new(type_hint) }
    }


}
