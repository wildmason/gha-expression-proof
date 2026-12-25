use crate::text::parse_number;
use anyhow::{Result, bail};
use serde_json::{Number, Value};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    LParen,
    RParen,
    LBracket,
    RBracket,
    Dot,
    Comma,
    Star,
    Bang,
    Lt,
    Le,
    Gt,
    Ge,
    EqEq,
    Ne,
    AndAnd,
    OrOr,
    Ident(String),
    Literal(Value),
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub offset: usize,
}

pub fn lex(input: &str) -> Result<Vec<Token>> {
    let chars = input.char_indices().collect::<Vec<_>>();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let (offset, ch) = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }

        let kind = match ch {
            '(' => {
                i += 1;
                TokenKind::LParen
            }
            ')' => {
                i += 1;
                TokenKind::RParen
            }
            '[' => {
                i += 1;
                TokenKind::LBracket
            }
            ']' => {
                i += 1;
                TokenKind::RBracket
            }
            '.' if !can_start_value(tokens.last()) => {
                i += 1;
                TokenKind::Dot
            }
            ',' => {
                i += 1;
                TokenKind::Comma
            }
            '*' => {
                i += 1;
                TokenKind::Star
            }
            '!' if peek_char(&chars, i + 1) == Some('=') => {
                i += 2;
                TokenKind::Ne
            }
            '!' => {
                i += 1;
                TokenKind::Bang
            }
            '<' if peek_char(&chars, i + 1) == Some('=') => {
                i += 2;
                TokenKind::Le
            }
            '<' => {
                i += 1;
                TokenKind::Lt
            }
            '>' if peek_char(&chars, i + 1) == Some('=') => {
                i += 2;
                TokenKind::Ge
            }
            '>' => {
                i += 1;
                TokenKind::Gt
            }
            '=' if peek_char(&chars, i + 1) == Some('=') => {
                i += 2;
                TokenKind::EqEq
            }
            '&' if peek_char(&chars, i + 1) == Some('&') => {
                i += 2;
                TokenKind::AndAnd
            }
            '|' if peek_char(&chars, i + 1) == Some('|') => {
                i += 2;
                TokenKind::OrOr
            }
            '\'' => {
                let (literal, next) = string_literal(&chars, i)?;
                i = next;
                TokenKind::Literal(Value::String(literal))
            }
            '"' => bail!("double-quoted strings are not valid GitHub Actions expressions"),
            '-' | '+' | '.' | '0'..='9' => {
                let (literal, next) = number_literal(input, &chars, i)?;
                i = next;
                TokenKind::Literal(literal)
            }
            c if is_ident_start(c) => {
                let (ident, next) = identifier(input, &chars, i);
                i = next;
                let is_property =
                    matches!(tokens.last(), Some(token) if token.kind == TokenKind::Dot);
                match ident.to_ascii_lowercase().as_str() {
                    _ if is_property => TokenKind::Ident(ident),
                    // GitHub reads these two as numbers. JSON cannot hold them.
                    _ if matches!(ident.as_str(), "NaN" | "Infinity") => {
                        bail!("the number `{ident}` is not supported")
                    }
                    "true" => TokenKind::Literal(Value::Bool(true)),
                    "false" => TokenKind::Literal(Value::Bool(false)),
                    "null" => TokenKind::Literal(Value::Null),
                    _ => TokenKind::Ident(ident),
                }
            }
            _ => bail!("unexpected character `{ch}` at byte {offset}"),
        };

        tokens.push(Token { kind, offset });
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        offset: input.len(),
    });
    Ok(tokens)
}

fn string_literal(chars: &[(usize, char)], start: usize) -> Result<(String, usize)> {
    let mut i = start + 1;
    let mut out = String::new();

    while i < chars.len() {
        let (_, ch) = chars[i];
        if ch == '\'' {
            if peek_char(chars, i + 1) == Some('\'') {
                out.push('\'');
                i += 2;
            } else {
                return Ok((out, i + 1));
            }
        } else {
            out.push(ch);
            i += 1;
        }
    }

    bail!(
        "unterminated string literal starting at byte {}",
        chars[start].0
    )
}

/// The runner reads a number up to the next space, bracket or operator.
fn number_literal(input: &str, chars: &[(usize, char)], start: usize) -> Result<(Value, usize)> {
    let mut i = start + 1;
    while matches!(peek_char(chars, i), Some(c) if !ends_number(c)) {
        i += 1;
    }
    let text = &input[chars[start].0..end_offset(input, chars, i)];
    match parse_number(text).and_then(json_number) {
        Some(number) => Ok((Value::Number(number), i)),
        None => bail!("invalid number literal `{text}`"),
    }
}

fn ends_number(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '(' | ')' | '[' | ']' | ',' | '!' | '<' | '>' | '=' | '&' | '|'
        )
}

/// A number without a fraction is an integer in a receipt.
fn json_number(value: f64) -> Option<Number> {
    const LARGEST_EXACT_INTEGER: f64 = 9_007_199_254_740_991.0;
    if value.fract() == 0.0 && value.abs() <= LARGEST_EXACT_INTEGER {
        Some(Number::from(value as i64))
    } else {
        Number::from_f64(value)
    }
}

/// A `.` starts a number where a value can start, as in `.5`. After a value it
/// asks for a property.
fn can_start_value(previous: Option<&Token>) -> bool {
    !matches!(
        previous.map(|token| &token.kind),
        Some(
            TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::Star
                | TokenKind::Ident(_)
                | TokenKind::Literal(_)
        )
    )
}

fn identifier(input: &str, chars: &[(usize, char)], start: usize) -> (String, usize) {
    let mut i = start + 1;
    while matches!(peek_char(chars, i), Some(c) if is_ident_continue(c)) {
        i += 1;
    }
    (
        input[chars[start].0..end_offset(input, chars, i)].to_owned(),
        i,
    )
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

fn is_ident_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
}

fn peek_char(chars: &[(usize, char)], i: usize) -> Option<char> {
    chars.get(i).map(|(_, ch)| *ch)
}

fn end_offset(input: &str, chars: &[(usize, char)], i: usize) -> usize {
    chars
        .get(i)
        .map(|(offset, _)| *offset)
        .unwrap_or(input.len())
}
