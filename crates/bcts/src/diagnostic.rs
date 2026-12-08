//! Generic diagnostic system for compilers.
//!
//! Provides rich, Rust-quality diagnostics with:
//! - Byte-span based locations (memoization-pure, no file paths)
//! - Multiple severity levels (Error, Warning, Note, Help)
//! - Labels, notes, and suggestions
//! - Salsa-compatible storage for accumulator round-tripping

use rmx::prelude::*;
use crate::input::Source;
use crate::text::{InternedText, TextSpan, ByteSpan};

/// Diagnostic severity level.
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
#[derive(salsa::SalsaValue)]
pub enum Severity {
    Error,
    Warning,
    Note,
    Help,
}

impl Severity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
            Severity::Help => "help",
        }
    }
}

/// Style of a diagnostic label.
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub enum LabelStyle {
    /// The primary location of the diagnostic.
    Primary,
    /// A related/secondary location.
    Secondary,
}

/// A labeled span within a diagnostic.
///
/// The outer driver maps the source to its metadata (path, line numbers).
#[derive(Clone, Hash, PartialEq, Eq)]
pub struct DiagnosticLabel<'db> {
    /// Which source this span is in.
    pub source: Source,
    /// Byte offset range within that text.
    pub span: ByteSpan,
    /// Optional label message.
    pub message: Option<InternedText<'db>>,
    /// Primary (main error) or Secondary (related location).
    pub style: LabelStyle,
}

impl<'db> DiagnosticLabel<'db> {
    pub fn new(
        source: Source,
        span: ByteSpan,
        message: Option<InternedText<'db>>,
        style: LabelStyle,
    ) -> Self {
        DiagnosticLabel {
            source,
            span,
            message,
            style,
        }
    }
}

/// A code suggestion for a fix.
#[derive(Clone, Hash, PartialEq, Eq)]
pub struct Suggestion<'db> {
    pub source: Source,
    pub span: ByteSpan,
    pub message: InternedText<'db>,
    pub replacement: Option<InternedText<'db>>,
}

impl<'db> Suggestion<'db> {
    pub fn new(
        source: Source,
        span: ByteSpan,
        message: InternedText<'db>,
        replacement: Option<InternedText<'db>>,
    ) -> Self {
        Suggestion {
            source,
            span,
            message,
            replacement,
        }
    }
}

/// The core diagnostic type.
///
/// Represents a single diagnostic message (error, warning, etc.)
/// with locations, labels, notes, and suggestions.
///
/// This is the rich, user-facing type with full salsa integration.
#[derive(Clone, Hash, PartialEq, Eq)]
pub struct Diagnostic<'db> {
    pub severity: Severity,
    pub code: Option<InternedText<'db>>,
    pub message: InternedText<'db>,
    pub labels: Vec<DiagnosticLabel<'db>>,
    pub notes: Vec<InternedText<'db>>,
    /// What to do about it, as against what a note says about it.
    pub helps: Vec<InternedText<'db>>,
    pub suggestions: Vec<Suggestion<'db>>,
}

/// Stored diagnostic for accumulator (no lifetimes).
///
/// An accumulator's payload is `Any`, so it cannot hold a salsa handle and
/// keep the database lifetime. It used to hold raw ids instead, which does not
/// work either: an interned or tracked id read after its slot is recycled
/// resolves to whatever now lives there. So the strings are stored as strings
/// and re-interned on the way out, and a label names the `Source` it points
/// into, which is an input and so cannot be recycled.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub struct StoredDiagnostic {
    pub severity: Severity,
    pub code: Option<String>,
    pub message: String,
    pub labels: Vec<StoredLabel>,
    pub notes: Vec<String>,
    pub helps: Vec<String>,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub struct StoredLabel {
    pub source: Source,
    pub span: ByteSpan,
    pub message: Option<String>,
    pub style: LabelStyle,
}

impl<'db> Diagnostic<'db> {
    /// Convert to stored form for accumulation.
    pub fn to_stored(&self, db: &'db dyn crate::Db) -> StoredDiagnostic {
        StoredDiagnostic {
            severity: self.severity,
            code: self.code.map(|c| c.as_str(db).S()),
            message: self.message.as_str(db).S(),
            labels: self.labels.iter().map(|l| StoredLabel {
                source: l.source,
                span: l.span.C(),
                message: l.message.map(|m| m.as_str(db).S()),
                style: l.style,
            }).collect(),
            notes: self.notes.iter().map(|n| n.as_str(db).S()).collect(),
            helps: self.helps.iter().map(|h| h.as_str(db).S()).collect(),
        }
    }
}

impl StoredDiagnostic {
    /// Convert from stored form back to rich diagnostic.
    pub fn to_diagnostic<'db>(&self, db: &'db dyn crate::Db) -> Diagnostic<'db> {
        Diagnostic {
            severity: self.severity,
            code: self.code.as_ref().map(|c| InternedText::new(db, c.C())),
            message: InternedText::new(db, self.message.C()),
            labels: self.labels.iter().map(|l| DiagnosticLabel {
                source: l.source,
                span: l.span.C(),
                message: l.message.as_ref().map(|m| InternedText::new(db, m.C())),
                style: l.style,
            }).collect(),
            notes: self.notes.iter().map(|n| InternedText::new(db, n.C())).collect(),
            helps: self.helps.iter().map(|h| InternedText::new(db, h.C())).collect(),
            suggestions: vec![],  // TODO: Handle suggestions in stored form
        }
    }
}

/// The first error of each line, and every diagnostic that is not an error,
/// in the order given.
///
/// One mistake can leave a parser confused for the rest of its line, and the
/// errors after the first are mostly that confusion. So a parse that reports
/// at most one error a line keeps the first in the order of the source, the
/// one nearest the fault. A diagnostic belongs to the line its primary label
/// begins in, `starts` being where each line begins, as
/// [`crate::split::line_starts`] finds them; with none, the source is one
/// line. What comes before the first start belongs to the first line.
pub fn first_error_per_line(starts: &[usize], diagnostics: Vec<StoredDiagnostic>) -> Vec<StoredDiagnostic> {
    let at = |d: &StoredDiagnostic| {
        d.labels.iter().find(|l| l.style == LabelStyle::Primary).or(d.labels.first()).map_or(0, |l| l.span.start)
    };
    let line = |pos: usize| starts.partition_point(|&s| s <= pos).saturating_sub(1);
    let mut first: Vec<Option<(usize, usize)>> = vec![None; starts.len().max(1)];
    for (k, d) in diagnostics.iter().enumerate() {
        if d.severity != Severity::Error {
            continue;
        }
        let pos = at(d);
        let slot = &mut first[line(pos)];
        if slot.is_none_or(|(best, _)| pos < best) {
            *slot = Some((pos, k));
        }
    }
    diagnostics.into_iter().enumerate()
        .filter(|(k, d)| d.severity != Severity::Error || first[line(at(d))].is_some_and(|(_, best)| best == *k))
        .map(|(_, d)| d)
        .collect()
}

/// Builder for constructing diagnostics with a fluent API.
pub struct DiagnosticBuilder<'db> {
    db: &'db dyn salsa::Database,
    diagnostic: Diagnostic<'db>,
}

impl<'db> DiagnosticBuilder<'db> {
    /// Get the database reference.
    pub fn db(&self) -> &'db dyn salsa::Database {
        self.db
    }
}

impl<'db> DiagnosticBuilder<'db> {
    /// Create an error diagnostic.
    pub fn error(db: &'db dyn salsa::Database, message: &str) -> Self {
        Self {
            db,
            diagnostic: Diagnostic {
                severity: Severity::Error,
                code: None,
                message: InternedText::new(db, message.S()),
                labels: vec![],
                notes: vec![],
                helps: vec![],
                suggestions: vec![],
            },
        }
    }

    /// Create a warning diagnostic.
    pub fn warning(db: &'db dyn salsa::Database, message: &str) -> Self {
        Self {
            db,
            diagnostic: Diagnostic {
                severity: Severity::Warning,
                code: None,
                message: InternedText::new(db, message.S()),
                labels: vec![],
                notes: vec![],
                helps: vec![],
                suggestions: vec![],
            },
        }
    }

    /// Set the error code.
    pub fn code(mut self, code: &str) -> Self {
        self.diagnostic.code = Some(InternedText::new(self.db, code.S()));
        self
    }

    /// Add a primary label (the main error location).
    pub fn primary_label(mut self, ts: TextSpan, msg: &str) -> Self {
        self.diagnostic.labels.push(DiagnosticLabel {
            source: ts.source,
            span: ts.span,
            message: Some(InternedText::new(self.db, msg.S())),
            style: LabelStyle::Primary,
        });
        self
    }

    /// Add a secondary label (a related location).
    pub fn secondary_label(mut self, ts: TextSpan, msg: &str) -> Self {
        self.diagnostic.labels.push(DiagnosticLabel {
            source: ts.source,
            span: ts.span,
            message: Some(InternedText::new(self.db, msg.S())),
            style: LabelStyle::Secondary,
        });
        self
    }

    /// Add a primary label without a message.
    pub fn primary_span(mut self, ts: TextSpan) -> Self {
        self.diagnostic.labels.push(DiagnosticLabel {
            source: ts.source,
            span: ts.span,
            message: None,
            style: LabelStyle::Primary,
        });
        self
    }

    /// Add a secondary label without a message.
    pub fn secondary_span(mut self, ts: TextSpan) -> Self {
        self.diagnostic.labels.push(DiagnosticLabel {
            source: ts.source,
            span: ts.span,
            message: None,
            style: LabelStyle::Secondary,
        });
        self
    }

    /// Add a note.
    pub fn note(mut self, note: &str) -> Self {
        self.diagnostic.notes.push(InternedText::new(self.db, note.S()));
        self
    }

    /// Add a line saying what to do about it.
    ///
    /// A note says something about the diagnostic; a help says what would fix
    /// it, and is rendered apart from the notes.
    pub fn help(mut self, help: &str) -> Self {
        self.diagnostic.helps.push(InternedText::new(self.db, help.S()));
        self
    }

    /// Name the option nearest a word that missed a closed set.
    ///
    /// A help rather than a note, being what would fix it, and silent when
    /// nothing is near enough -- see [`crate::suggest::closest`] for what near
    /// enough means.
    pub fn did_you_mean<'a>(self, got: &str, options: impl IntoIterator<Item = &'a str>) -> Self {
        match crate::suggest::closest(got, options) {
            Some(near) => self.help(&format!("did you mean `{near}`?")),
            None => self,
        }
    }

    /// Add a suggestion with optional replacement text.
    pub fn suggestion(
        mut self,
        ts: TextSpan,
        msg: &str,
        replacement: Option<&str>,
    ) -> Self {
        self.diagnostic.suggestions.push(Suggestion {
            source: ts.source,
            span: ts.span,
            message: InternedText::new(self.db, msg.S()),
            replacement: replacement.map(|r| InternedText::new(self.db, r.S())),
        });
        self
    }

    /// Build and return the diagnostic.
    pub fn build(self) -> Diagnostic<'db> {
        self.diagnostic
    }

    /// Build and return the stored form for accumulation.
    pub fn build_stored(self) -> StoredDiagnostic {
        self.diagnostic.to_stored(self.db)
    }
}

/// Declare the accumulators a language files its diagnostics in.
///
/// Which phases a compiler has is its own business - datalove keeps five and
/// a smaller language may want one - so the set is named by the caller and
/// the plumbing is written once here. Each entry declares an accumulator and
/// the method that files a diagnostic into it:
///
/// ```ignore
/// bcts::diagnostics! {
///     ParseDiagnostic => emit_parse,
///     TypeDiagnostic => emit_type,
/// }
/// ```
///
/// The invoking crate needs `salsa` as a dependency, the accumulators being
/// salsa's.
#[macro_export]
macro_rules! diagnostics {
    ($($accumulator:ident => $emit:ident),* $(,)?) => {
        $(
            #[salsa::accumulator]
            pub struct $accumulator($crate::diagnostic::StoredDiagnostic);

            impl $accumulator {
                /// The diagnostic this holds, read back against the database.
                pub fn to_diagnostic<'db>(
                    &self,
                    db: &'db dyn salsa::Database,
                ) -> $crate::diagnostic::Diagnostic<'db> {
                    self.0.to_diagnostic(db)
                }

                /// The diagnostic this holds, as it is stored.
                pub fn stored(&self) -> &$crate::diagnostic::StoredDiagnostic {
                    &self.0
                }

                /// File a diagnostic that was built and kept rather than
                /// filed when it was made.
                pub fn emit_stored(db: &dyn salsa::Database, diagnostic: $crate::diagnostic::StoredDiagnostic) {
                    <$accumulator as salsa::Accumulator>::accumulate($accumulator(diagnostic), db);
                }
            }
        )*

        /// Filing a built diagnostic in one of this language's accumulators.
        pub trait DiagnosticBuilderExt<'db> {
            $(
                #[doc = concat!("File this diagnostic in `", stringify!($accumulator), "`.")]
                fn $emit(self);
            )*
        }

        impl<'db> DiagnosticBuilderExt<'db> for $crate::diagnostic::DiagnosticBuilder<'db> {
            $(
                fn $emit(self) {
                    let db = self.db();
                    <$accumulator as salsa::Accumulator>::accumulate(
                        $accumulator(self.build_stored()),
                        db,
                    );
                }
            )*
        }
    };
}

#[test]
fn test_first_error_per_line() {
    let ref db = crate::Database::default();
    let text = "a b\nc d\ne";
    let source = Source::new(db, S(text));
    let bracer = crate::bracer::bracer(db, crate::lexer::lex(db, source));
    let starts = crate::split::line_starts(db, bracer);
    assert_eq!(starts, vec![0, 4, 8]);
    let at = |severity: Severity, at: usize, message: &str| {
        let ts = TextSpan::new(source, at..at + 1);
        let builder = match severity {
            Severity::Error => DiagnosticBuilder::error(db, message),
            _ => DiagnosticBuilder::warning(db, message),
        };
        builder.primary_label(ts, message).build_stored()
    };
    let kept = first_error_per_line(&starts, vec![
        at(Severity::Error, 2, "second on the first line"),
        at(Severity::Error, 0, "first on the first line"),
        at(Severity::Warning, 2, "a warning"),
        at(Severity::Error, 6, "only on the second line"),
    ]);
    let kept: Vec<&str> = kept.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(kept, vec!["first on the first line", "a warning", "only on the second line"]);
    // With no starts the source is one line.
    let kept = first_error_per_line(&[], vec![at(Severity::Error, 6, "later"), at(Severity::Error, 2, "earlier")]);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].message, "earlier");
}
