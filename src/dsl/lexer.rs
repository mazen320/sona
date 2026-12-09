//! Lexer for `.sona` scripts with unit-annotated numeric literals and musical notes.

use crate::dsl::ast::{Span, Unit};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Number(f64, Unit),
    String(String),
    Ident(String),
    Pipe,   // |>
    Plus,   // +
    Minus,  // -
    Star,   // *
    Slash,  // /
    Eq,     // =
    Comma,  // ,
    LParen, // (
    RParen, // )
    Semi,   // ;
    DotDot, // ..
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

pub fn tokenize(src: &str) -> Result<Vec<Token>, String> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut tokens = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        // Whitespace
        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1;
            col += 1;
            continue;
        }
        if b == b'\n' {
            i += 1;
            line += 1;
            col = 1;
            continue;
        }
        // Comments (# ... or // ...)
        if b == b'#' || (b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        let span = Span { line, col };

        // Pipe |>
        if b == b'|' && i + 1 < bytes.len() && bytes[i + 1] == b'>' {
            tokens.push(Token {
                kind: TokenKind::Pipe,
                span,
            });
            i += 2;
            col += 2;
            continue;
        }

        // Range operator ..
        if b == b'.' && i + 1 < bytes.len() && bytes[i + 1] == b'.' {
            tokens.push(Token {
                kind: TokenKind::DotDot,
                span,
            });
            i += 2;
            col += 2;
            continue;
        }

        // Single-char punctuation
        let single = match b {
            b'+' => Some(TokenKind::Plus),
            b'-' => Some(TokenKind::Minus),
            b'*' => Some(TokenKind::Star),
            b'/' => Some(TokenKind::Slash),
            b'=' => Some(TokenKind::Eq),
            b',' => Some(TokenKind::Comma),
            b'(' => Some(TokenKind::LParen),
            b')' => Some(TokenKind::RParen),
            b';' => Some(TokenKind::Semi),
            _ => None,
        };
        if let Some(kind) = single {
            tokens.push(Token { kind, span });
            i += 1;
            col += 1;
            continue;
        }

        // String literal
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            col += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c == quote {
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if c == b'\\' && i + 1 < bytes.len() {
                    i += 1;
                    col += 1;
                    let esc = bytes[i];
                    match esc {
                        b'n' => s.push('\n'),
                        b't' => s.push('\t'),
                        b'"' => s.push('"'),
                        b'\'' => s.push('\''),
                        b'\\' => s.push('\\'),
                        other => s.push(other as char),
                    }
                    i += 1;
                    col += 1;
                } else {
                    if c == b'\n' {
                        line += 1;
                        col = 1;
                    } else {
                        col += 1;
                    }
                    s.push(c as char);
                    i += 1;
                }
            }
            if !closed {
                return Err(format!(
                    "Line {}, col {}: unterminated string literal",
                    span.line, span.col
                ));
            }
            tokens.push(Token {
                kind: TokenKind::String(s),
                span,
            });
            continue;
        }

        // Number + optional unit suffix
        if b.is_ascii_digit()
            || (b == b'.' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit())
        {
            let start = i;
            let mut saw_dot = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c.is_ascii_digit() {
                    i += 1;
                    col += 1;
                } else if c == b'.' && !saw_dot && bytes.get(i + 1) != Some(&b'.') {
                    saw_dot = true;
                    i += 1;
                    col += 1;
                } else {
                    break;
                }
            }
            let num_str = &src[start..i];
            let val: f64 = num_str.parse().map_err(|_| {
                format!(
                    "Line {}, col {}: invalid number '{}'",
                    span.line, span.col, num_str
                )
            })?;

            // Optional unit suffix immediately attached to number
            let unit_start = i;
            if i < bytes.len() && bytes[i] == b'%' {
                i += 1;
                col += 1;
            } else {
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                    col += 1;
                }
            }
            let unit_str = &src[unit_start..i];
            let unit = match unit_str.to_ascii_lowercase().as_str() {
                "" => Unit::None,
                "hz" => Unit::Hz,
                "khz" => Unit::KHz,
                "s" | "sec" => Unit::Sec,
                "ms" => Unit::Ms,
                "db" | "dbfs" => Unit::Db,
                "lufs" => Unit::Lufs,
                "%" => Unit::Percent,
                "b" | "beat" | "beats" => Unit::Beats,
                other => {
                    return Err(format!(
                        "Line {}, col {}: unknown unit '{}' on number '{}'",
                        span.line, span.col, other, num_str
                    ));
                }
            };
            tokens.push(Token {
                kind: TokenKind::Number(val, unit),
                span,
            });
            continue;
        }

        // Identifiers (including sharp notes like F#4, C#5)
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            col += 1;
            while i < bytes.len() {
                let c = bytes[i];
                if c.is_ascii_alphanumeric() || c == b'_' || c == b'-' {
                    // Only allow '-' inside identifiers if followed by alphanumeric?
                    // Wait: avoid swallowing subtraction like `a-b`!
                    if c == b'-' {
                        break;
                    }
                    i += 1;
                    col += 1;
                } else if c == b'#' && i == start + 1 && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
                    // Musical sharp note like C#4, F#5
                    i += 1;
                    col += 1;
                } else {
                    break;
                }
            }
            let ident = src[start..i].to_string();
            tokens.push(Token {
                kind: TokenKind::Ident(ident),
                span,
            });
            continue;
        }

        return Err(format!(
            "Line {}, col {}: unexpected character '{}'",
            line, col, b as char
        ));
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span { line, col },
    });
    Ok(tokens)
}
