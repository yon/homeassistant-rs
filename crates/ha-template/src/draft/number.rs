//! Check that MiniJinja and stock read the same numeric tokens.

use minijinja::machinery::{tokenize, Span, Token};
use minijinja::Error;

use super::{DraftValidationError, LexToken};

pub(super) fn is_number_lex_error(error: &Error) -> bool {
    matches!(
        error.detail(),
        Some("'_' may not occur at end of number" | "invalid float")
    )
}

pub(super) fn check(source: &str, tokens: &[LexToken<'_>]) -> Result<(), DraftValidationError> {
    let mut tokens = tokens.iter().peekable();
    let mut last_end = 0;
    let mut in_print = false;
    let mut depth = 0_usize;
    while let Some(token) = tokens.next() {
        let (token, span) = match token {
            Ok((token, span)) => (token, *span),
            Err(error) => {
                // MiniJinja reports these errors at the end of the number it consumed.
                if is_number_lex_error(error) {
                    if let Some(end) = error.range().map(|range| range.start) {
                        if let Some(consumed) = source.get(last_end..end) {
                            let number =
                                consumed.trim_start_matches(|c: char| c.is_ascii_whitespace());
                            let start = end - number.len();
                            return Err(split_decimal(source, start, end, in_print && depth == 0));
                        }
                    }
                }
                return Err(unverified());
            }
        };
        let start = span.start_offset as usize;
        let end = span.end_offset as usize;
        last_end = end;
        match token {
            Token::Float(_) | Token::Int(_) | Token::Int128(_) => {
                let spelling = source.get(start..end).ok_or_else(unverified)?;
                match token {
                    Token::Float(_) if spelling.ends_with('.') => {
                        // Stock treats the dot as a postfix operator.
                        if matches!(
                            tokens.peek(),
                            Some(
                                Ok((Token::Ident(_) | Token::Int(_) | Token::Int128(_), _))
                                    | Err(_)
                            )
                        ) {
                            return Err(unverified());
                        }
                        return Err(DraftValidationError::Invalid(
                            "invalid template (TemplateSyntaxError: expected name or number)"
                                .into(),
                        ));
                    }
                    Token::Float(_) => {
                        if !stock_float_spelling(source, span) {
                            return Err(split_decimal(source, start, end, in_print && depth == 0));
                        }
                    }
                    Token::Int(_) | Token::Int128(_) if !stock_integer_spelling(spelling) => {
                        return Err(split_decimal(source, start, end, in_print && depth == 0));
                    }
                    _ => {}
                }
            }
            Token::ParenClose | Token::BracketClose | Token::BraceClose => {
                depth = depth.saturating_sub(1);
            }
            Token::ParenOpen | Token::BracketOpen | Token::BraceOpen => depth += 1,
            Token::VariableEnd => in_print = false,
            Token::VariableStart => {
                in_print = true;
                depth = 0;
            }
            _ => {}
        }
    }
    Ok(())
}

fn unverified() -> DraftValidationError {
    DraftValidationError::Unsupported("unverified numeric token".into())
}

fn split_decimal(source: &str, start: usize, end: usize, print: bool) -> DraftValidationError {
    let Some(bytes) = source.get(start..end).map(str::as_bytes) else {
        return unverified();
    };
    if !print
        || !bytes.contains(&b'_')
        || !bytes
            .iter()
            .all(|&b| matches!(b, b'0'..=b'9' | b'_' | b'.' | b'e' | b'E' | b'+' | b'-'))
    {
        // Other grammar contexts can expect a comma, bracket or statement end.
        return unverified();
    }
    let prefix = float_prefix(bytes).unwrap_or_else(|| {
        if bytes.first() == Some(&b'0') {
            digits(bytes, |b| b == b'0')
        } else {
            digits(bytes, |b| b.is_ascii_digit())
        }
    });
    if prefix == 0 || prefix == bytes.len() {
        return unverified();
    }
    let Some(remainder) = source.get(start + prefix..) else {
        return unverified();
    };
    let Some(Ok((Token::Ident(name), _))) =
        tokenize(remainder, true, Default::default(), Default::default()).next()
    else {
        return unverified();
    };
    if !name.is_ascii() || !matches!(name.as_bytes().first(), Some(b'_' | b'e' | b'E')) {
        return unverified();
    }
    DraftValidationError::Invalid(format!(
        "invalid template (TemplateSyntaxError: expected token 'end of print statement', got '{name}')"
    ))
}

fn stock_integer_spelling(spelling: &str) -> bool {
    let decimal = |byte: u8| byte.is_ascii_digit() || byte == b'_';
    !spelling.as_bytes().windows(2).any(|pair| pair == b"__")
        && !(spelling.starts_with('0')
            && spelling.bytes().all(decimal)
            && spelling.bytes().any(|byte| matches!(byte, b'1'..=b'9')))
}

pub(super) fn stock_float_spelling(source: &str, span: Span) -> bool {
    let start = span.start_offset as usize;
    source
        .as_bytes()
        .get(..start)
        .and_then(|prefix| prefix.last())
        != Some(&b'.')
        && source
            .get(start..span.end_offset as usize)
            .is_some_and(|spelling| float_prefix(spelling.as_bytes()) == Some(spelling.len()))
}

// Stock tries a float before an integer. Each part needs a digit at both
// ends, and at most one separator is allowed between adjacent digits.
fn float_prefix(bytes: &[u8]) -> Option<usize> {
    let run = |bytes| digits(bytes, |b| b.is_ascii_digit());
    let whole = run(bytes);
    if whole == 0 {
        return None;
    }
    let fraction = if bytes.get(whole) == Some(&b'.') {
        run(&bytes[whole + 1..])
    } else {
        0
    };
    let mantissa = whole + if fraction > 0 { 1 + fraction } else { 0 };
    if matches!(bytes.get(mantissa), Some(b'e' | b'E')) {
        let exp = mantissa + 1 + usize::from(matches!(bytes.get(mantissa + 1), Some(b'+' | b'-')));
        let len = run(&bytes[exp..]);
        if len > 0 {
            return Some(exp + len);
        }
    }
    (fraction > 0).then_some(mantissa)
}

fn digits(bytes: &[u8], accepts: impl Fn(u8) -> bool) -> usize {
    if !bytes.first().is_some_and(|&b| accepts(b)) {
        return 0;
    }
    let mut len = 1;
    loop {
        match bytes.get(len..) {
            Some([b'_', next, ..]) if accepts(*next) => len += 2,
            Some([next, ..]) if accepts(*next) => len += 1,
            _ => return len,
        }
    }
}
