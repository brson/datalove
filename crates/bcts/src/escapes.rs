use rmx::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EscapeError {
    InvalidEscape { position: usize, escape: char },
    InvalidUnicodeEscape { position: usize, reason: String },
    UnterminatedUnicodeEscape { position: usize },
}

/// The complaint about the escape alone.
///
/// The position is left out: a caller reporting this has a span to point at.
impl std::fmt::Display for EscapeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EscapeError::InvalidEscape { escape, .. } => write!(f, "`\\{escape}` is not an escape"),
            EscapeError::InvalidUnicodeEscape { reason, .. } => f.write_str(reason),
            EscapeError::UnterminatedUnicodeEscape { .. } => f.write_str("a `\\u{` escape is closed with `}`"),
        }
    }
}

impl std::error::Error for EscapeError {}

/// Process escape sequences in a string literal.
///
/// The input should be the content between the quotes (not including the quotes).
/// Returns the processed string with escape sequences converted to their literal values.
pub fn process_escape_sequences(s: &str) -> Result<String, EscapeError> {
    let mut result = String::with_capacity(s.len());
    let mut chars = s.char_indices().peekable();

    while let Some((i, ch)) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some((_, '"')) => result.push('"'),
                Some((_, '\\')) => result.push('\\'),
                Some((_, 'n')) => result.push('\n'),
                Some((_, 'r')) => result.push('\r'),
                Some((_, 't')) => result.push('\t'),
                Some((_, '0')) => result.push('\0'),
                Some((pos, 'u')) => {
                    // Unicode escape: \u{NNNNNN}.
                    match chars.next() {
                        Some((_, '{')) => {
                            let mut hex_str = String::new();
                            let mut found_close = false;

                            while let Some((_, ch)) = chars.next() {
                                if ch == '}' {
                                    found_close = true;
                                    break;
                                }
                                hex_str.push(ch);
                            }

                            if !found_close {
                                return Err(EscapeError::UnterminatedUnicodeEscape { position: pos });
                            }

                            // Hex digits only: `from_str_radix` would also
                            // take a leading `+`, as in `\u{+41}`.
                            if !hex_str.chars().all(|c| c.is_ascii_hexdigit()) {
                                return Err(EscapeError::InvalidUnicodeEscape {
                                    position: pos,
                                    reason: format!("invalid hex digits: {}", hex_str),
                                });
                            }
                            if hex_str.is_empty() || hex_str.len() > 6 {
                                return Err(EscapeError::InvalidUnicodeEscape {
                                    position: pos,
                                    reason: format!("expected 1-6 hex digits, got {}", hex_str.len()),
                                });
                            }

                            let code_point = u32::from_str_radix(&hex_str, 16)
                                .map_err(|_| EscapeError::InvalidUnicodeEscape {
                                    position: pos,
                                    reason: format!("invalid hex digits: {}", hex_str),
                                })?;

                            let ch = char::from_u32(code_point)
                                .ok_or_else(|| EscapeError::InvalidUnicodeEscape {
                                    position: pos,
                                    reason: format!("invalid Unicode code point: U+{:X}", code_point),
                                })?;

                            result.push(ch);
                        }
                        _ => {
                            return Err(EscapeError::InvalidUnicodeEscape {
                                position: pos,
                                reason: "expected '{' after \\u".S(),
                            });
                        }
                    }
                }
                Some((_, esc)) => {
                    return Err(EscapeError::InvalidEscape { position: i, escape: esc });
                }
                None => {
                    // Trailing backslash.
                    return Err(EscapeError::InvalidEscape { position: i, escape: '\\' });
                }
            }
        } else {
            result.push(ch);
        }
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_escapes() {
        assert_eq!(process_escape_sequences(r#"foo"#).X(), "foo");
        assert_eq!(process_escape_sequences(r#"foo\"bar"#).X(), "foo\"bar");
        assert_eq!(process_escape_sequences(r#"foo\\bar"#).X(), "foo\\bar");
        assert_eq!(process_escape_sequences(r#"foo\nbar"#).X(), "foo\nbar");
        assert_eq!(process_escape_sequences(r#"foo\rbar"#).X(), "foo\rbar");
        assert_eq!(process_escape_sequences(r#"foo\tbar"#).X(), "foo\tbar");
        assert_eq!(process_escape_sequences(r#"foo\0bar"#).X(), "foo\0bar");
    }

    #[test]
    fn test_unicode_escapes() {
        assert_eq!(process_escape_sequences(r#"\u{41}"#).X(), "A");
        assert_eq!(process_escape_sequences(r#"\u{1F4A9}"#).X(), "\u{1F4A9}");
        assert_eq!(process_escape_sequences(r#"foo\u{42}ar"#).X(), "fooBar");
    }

    #[test]
    fn test_invalid_escapes() {
        assert!(matches!(
            process_escape_sequences(r#"\q"#),
            Err(EscapeError::InvalidEscape { escape: 'q', .. })
        ));
        assert!(matches!(
            process_escape_sequences(r#"foo\x"#),
            Err(EscapeError::InvalidEscape { escape: 'x', .. })
        ));
    }

    #[test]
    fn test_invalid_unicode_escapes() {
        assert!(matches!(
            process_escape_sequences(r#"\u{110000}"#),
            Err(EscapeError::InvalidUnicodeEscape { .. })
        ));
        assert!(matches!(
            process_escape_sequences(r#"\u{}"#),
            Err(EscapeError::InvalidUnicodeEscape { .. })
        ));
        assert!(matches!(
            process_escape_sequences(r#"\u{1234567}"#),
            Err(EscapeError::InvalidUnicodeEscape { .. })
        ));
        assert!(matches!(
            process_escape_sequences(r#"\u{GGGG}"#),
            Err(EscapeError::InvalidUnicodeEscape { .. })
        ));
        assert!(matches!(
            process_escape_sequences(r#"\u"#),
            Err(EscapeError::InvalidUnicodeEscape { .. })
        ));
        assert!(matches!(
            process_escape_sequences(r#"\u{"#),
            Err(EscapeError::UnterminatedUnicodeEscape { .. })
        ));
    }

    #[test]
    fn test_edge_cases() {
        assert_eq!(process_escape_sequences("").X(), "");
        assert_eq!(process_escape_sequences(r#"\n\r\t\0"#).X(), "\n\r\t\0");
        assert_eq!(process_escape_sequences(r#"\\\\"#).X(), "\\\\");
    }

    #[test]
    fn test_trailing_backslash() {
        assert!(matches!(
            process_escape_sequences(r#"foo\"#),
            Err(EscapeError::InvalidEscape { .. })
        ));
    }
}

/// What a string literal holds: the text between its quotes, escapes read.
///
/// `raw` is the literal as the lexer took it, quotes and all.
pub fn string_literal_value(raw: &str) -> Result<String, EscapeError> {
    let inner = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        .expect("the lexer gives a string token its quotes");
    process_escape_sequences(inner)
}

/// What to say about an escape a string literal cannot hold: a message and a
/// label.
pub fn escape_complaint(error: &EscapeError) -> (String, String) {
    (
        "invalid escape in string literal".S(),
        rmx::std::format!("{error}; the escapes are \\\" \\\\ \\n \\r \\t \\0 and \\u{{...}}"),
    )
}
