//! Bound caller-supplied template syntax before constructing an AST.

use crate::draft::{self, DraftValidationError};
use minijinja::machinery::{tokenize, Token};

const MAX_DRAFT_TEMPLATE_TOKENS: usize = 64;

/// Check template grammar and compile-time filter and test references.
///
/// The limit is 64 syntax tokens per source, including print and block
/// delimiters. Literal template text does not count. Validation does not
/// render, run runtime lookups, or load other templates.
pub fn validate_draft(source: &str) -> Result<(), DraftValidationError> {
    let mut count = 0;
    for token in tokenize(source, false, Default::default(), Default::default()) {
        match token {
            Ok((Token::TemplateData(_), _)) => continue,
            Ok(_) => count += 1,
            // The parser stops at the same lexer error and owns its diagnostic.
            Err(_) => break,
        }
        if count > MAX_DRAFT_TEMPLATE_TOKENS {
            return Err(DraftValidationError::Unsupported(format!(
                "template syntax exceeds {MAX_DRAFT_TEMPLATE_TOKENS} tokens"
            )));
        }
    }
    draft::validate_draft(source)
}
