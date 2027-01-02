//! Decode the stock value of quoted code tokens before considering any folds.

use std::{borrow::Cow, collections::BTreeMap, iter::Peekable, str::Chars};

use minijinja::machinery::{Span, Token};

use super::DraftValidationError;

#[derive(Default)]
pub(crate) struct Strings<'s> {
    values: BTreeMap<u32, Cow<'s, str>>,
    adjacent: Option<u32>,
}

impl<'s> Strings<'s> {
    pub(crate) fn token(
        &mut self,
        source: &'s str,
        token: &Token<'s>,
        span: Span,
    ) -> Result<(), DraftValidationError> {
        let value = match token {
            Token::Str(text) if !text.contains('\r') => Cow::Borrowed(*text),
            Token::Str(_) | Token::String(_) => {
                let spelling = source
                    .get(span.start_offset as usize..span.end_offset as usize)
                    .ok_or_else(unverified)?;
                Cow::Owned(decode(spelling)?)
            }
            _ => {
                self.adjacent = None;
                return Ok(());
            }
        };
        // Both parsers concatenate consecutive string tokens. MiniJinja's
        // constant span retains only the first token's start.
        if let Some(first) = self.adjacent {
            self.values
                .get_mut(&first)
                .ok_or_else(unverified)?
                .to_mut()
                .push_str(&value);
        } else {
            self.values.insert(span.start_offset, value);
            self.adjacent = Some(span.start_offset);
        }
        Ok(())
    }

    pub(super) fn get(&self, span: Span) -> Option<&str> {
        self.values.get(&span.start_offset).map(Cow::as_ref)
    }
}

pub(crate) fn bad_escape(source: &str, previous_end: usize) -> DraftValidationError {
    // MiniJinja raises BadEscape after consuming a closed quoted token, but
    // does not report its span. Only recover at the current lexical cursor.
    source
        .get(previous_end..)
        .map(str::trim_start)
        .and_then(|spelling| decode(spelling).err())
        .unwrap_or_else(unverified)
}

pub(super) fn unverified() -> DraftValidationError {
    DraftValidationError::Unsupported("unverified template string escape or token".into())
}

fn invalid(message: &str) -> DraftValidationError {
    DraftValidationError::Invalid(format!("invalid template (TemplateSyntaxError: {message})"))
}

fn decode(spelling: &str) -> Result<String, DraftValidationError> {
    let mut chars = spelling.chars().peekable();
    let quote = match chars.next() {
        Some(quote @ ('\'' | '"')) => quote,
        _ => return Err(unverified()),
    };
    let mut value = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            ch if ch == quote => return Ok(value),
            '\r' => {
                chars.next_if_eq(&'\n');
                value.push('\n');
            }
            '\\' => escape(&mut chars, &mut value)?,
            ch => value.push(ch),
        }
    }
    Err(unverified())
}

fn escape(chars: &mut Peekable<Chars<'_>>, value: &mut String) -> Result<(), DraftValidationError> {
    let ch = match chars.next() {
        Some(ch) if ch.is_ascii() => ch,
        // Stock passes non-ASCII through ASCII backslash replacement before
        // decoding. A preceding backslash can interact with that replacement.
        _ => return Err(unverified()),
    };
    let decoded = match ch {
        '\'' | '"' | '\\' => ch,
        'a' => '\x07',
        'b' => '\x08',
        'f' => '\x0c',
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'v' => '\x0b',
        '\n' => return Ok(()),
        '\r' => {
            chars.next_if_eq(&'\n');
            return Ok(());
        }
        'x' => hex(chars, 2, r"truncated \xXX escape")?,
        'u' => hex(chars, 4, r"truncated \uXXXX escape")?,
        'U' => hex(chars, 8, r"truncated \UXXXXXXXX escape")?,
        'N' => return Err(unverified()),
        '0'..='7' => {
            let mut code = u32::from(ch) - u32::from('0');
            for _ in 0..2 {
                let Some(next) = chars.next_if(|ch| matches!(ch, '0'..='7')) else {
                    break;
                };
                code = code * 8 + (u32::from(next) - u32::from('0'));
            }
            char::from_u32(code).ok_or_else(unverified)?
        }
        // CPython's unicode-escape preserves unknown ASCII escapes, including
        // escaped slash, under the pinned stock warning policy.
        other => {
            value.push('\\');
            other
        }
    };
    value.push(decoded);
    Ok(())
}

fn hex(
    chars: &mut Peekable<Chars<'_>>,
    width: usize,
    malformed: &str,
) -> Result<char, DraftValidationError> {
    let mut code = 0;
    for _ in 0..width {
        let digit = chars
            .next()
            .and_then(|ch| ch.to_digit(16))
            .ok_or_else(|| invalid(malformed))?;
        code = code * 16 + digit;
    }
    if code > u32::from(char::MAX) {
        return Err(invalid("illegal Unicode character"));
    }
    // Python retains individual surrogate code points. Rust strings cannot
    // represent them, and joining a pair would change equality and ordering.
    char::from_u32(code).ok_or_else(unverified)
}
