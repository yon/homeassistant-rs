//! Bound caller-supplied template syntax before constructing an AST.

use crate::draft::{self, string, DraftValidationError};
use minijinja::{
    machinery::{tokenize, Token},
    ErrorKind,
};

const MAX_DRAFT_TEMPLATE_TOKENS: usize = 64;

/// Check template grammar and compile-time filter and test references.
///
/// The limit is 64 syntax tokens per source, including print and block
/// delimiters. Literal template text does not count. Validation does not
/// render, run runtime lookups, or load other templates.
pub fn validate_draft(source: &str) -> Result<(), DraftValidationError> {
    let mut tokens = Vec::new();
    let mut strings = string::Strings::default();
    let mut previous_end = 0;
    let mut string_issue = None;
    for token in tokenize(source, false, Default::default(), Default::default()) {
        let (token, span) = match token {
            Ok(pair) => pair,
            Err(error) if error.kind() == ErrorKind::BadEscape => {
                string_issue.get_or_insert_with(|| {
                    draft::StringIssue::Lexer(string::bad_escape(source, previous_end))
                });
                break;
            }
            // Keep the first other lexical error for the parser's diagnostics.
            Err(error) => {
                tokens.push(Err(error));
                break;
            }
        };
        if !matches!(token, Token::TemplateData(_)) && tokens.len() == MAX_DRAFT_TEMPLATE_TOKENS {
            return Err(DraftValidationError::Unsupported(format!(
                "template syntax exceeds {MAX_DRAFT_TEMPLATE_TOKENS} tokens"
            )));
        }
        if string_issue.is_none() {
            if let Err(issue) = strings.token(source, &token, span) {
                string_issue = Some(draft::StringIssue::Stock(issue));
            }
        }
        previous_end = span.end_offset as usize;
        if !matches!(token, Token::TemplateData(_)) {
            tokens.push(Ok((token, span)));
        }
    }
    draft::validate_draft(source, strings, tokens, string_issue)
}
