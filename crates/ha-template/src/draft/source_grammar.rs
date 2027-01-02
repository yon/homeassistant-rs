//! Check source boundaries that the MiniJinja AST does not retain.

use minijinja::machinery::{ast, tokenize, Span, Token};

use super::DraftValidationError;

pub(super) fn capture_target(
    source: &str,
    statement: Span,
    target: &ast::Expr<'_>,
) -> Result<(), DraftValidationError> {
    if !matches!(target, ast::Expr::List(list) if list.items.is_empty()) {
        return Ok(());
    }
    // Both a missing target and an explicit empty tuple become an empty list.
    // The latter still has an opening parenthesis before the empty target span.
    let prefix = source
        .get(statement.start_offset as usize..target.span().start_offset as usize)
        .ok_or_else(unverified)?;
    let mut header = tokens(prefix);
    match (header.next().transpose()?, header.next().transpose()?) {
        (Some(Token::Ident("set")), None) => Err(invalid(
            "Expected an expression, got 'end of statement block'",
        )),
        (Some(Token::Ident("set")), Some(Token::ParenOpen)) => Ok(()),
        _ => Err(unverified()),
    }
}

pub(super) fn test_tail(
    source: &str,
    test: &ast::Spanned<ast::Test<'_>>,
) -> Result<(), DraftValidationError> {
    // The span starts at the test name. Its end can include arguments, but
    // stock rejects `is` only when it comes directly after the name.
    let tail = source
        .get(test.span().start_offset as usize..)
        .and_then(|source| source.strip_prefix(test.name))
        .ok_or_else(unverified)?;
    if matches!(tokens(tail).next().transpose()?, Some(Token::Ident("is"))) {
        return Err(invalid("You cannot chain multiple tests with is"));
    }
    Ok(())
}

pub(super) fn loop_target(
    source: &str,
    target: &ast::Expr<'_>,
) -> Result<(), DraftValidationError> {
    let end = target.span().end_offset as usize;
    let prefix = source.get(..end).ok_or_else(unverified)?;
    if !prefix.ends_with(',') {
        return Ok(());
    }
    let mut tail = tokens(source.get(end..).ok_or_else(unverified)?);
    // A grouped tuple ends in `)` before the separator, even when the AST's
    // target span ends at its last comma.
    if !matches!(tail.next().transpose()?, Some(Token::Ident("in"))) {
        return Ok(());
    }
    // Stock consumes the first `in` as another target name and diagnoses
    // the missing separator at the following token.
    let token = tail.next().transpose()?.ok_or_else(unverified)?;
    let got = match token {
        Token::BraceOpen => "{",
        Token::BracketOpen => "[",
        Token::Float(_) => "float",
        // Another `in` can satisfy that separator. We cannot certify the
        // resulting stock interpretation using MiniJinja's loop AST.
        Token::Ident("in") => return Err(unverified()),
        Token::Ident(name) => name,
        Token::Int(_) | Token::Int128(_) => "integer",
        Token::Minus => "-",
        Token::ParenOpen => "(",
        Token::Plus => "+",
        Token::Str(_) | Token::String(_) => "string",
        _ => return Err(unverified()),
    };
    Err(invalid(&format!("expected token 'in', got '{got}'")))
}

fn tokens(tail: &str) -> impl Iterator<Item = Result<Token<'_>, DraftValidationError>> {
    tokenize(tail, true, Default::default(), Default::default())
        .map(|token| token.map(|(token, _)| token).map_err(|_| unverified()))
}

fn invalid(message: &str) -> DraftValidationError {
    DraftValidationError::Invalid(format!("invalid template (TemplateSyntaxError: {message})"))
}

fn unverified() -> DraftValidationError {
    DraftValidationError::Unsupported("unverified template source grammar".into())
}
