use ha_template::{validate_draft, DraftValidationError};

const MAX_DRAFT_TEMPLATE_TOKENS: usize = 64;
const TOKEN_LIMIT_REASON: &str = "template syntax exceeds 64 tokens";

fn sum(initial: &str) -> String {
    let tail = " + 1".repeat((MAX_DRAFT_TEMPLATE_TOKENS - 4) / 2);
    format!("{{{{ {initial}{tail} }}}}")
}

#[test]
fn accepts_a_flat_expression_at_the_lexical_limit() {
    // Two print delimiters, a minus and a number, then thirty operator/number pairs.
    assert_eq!(validate_draft(&sum("-1")), Ok(()));
}

#[test]
fn rejects_a_flat_expression_one_token_above_the_limit() {
    assert_eq!(
        validate_draft(&sum("- -1")),
        Err(DraftValidationError::Unsupported(TOKEN_LIMIT_REASON.into()))
    );
}

#[test]
fn checks_the_total_lexical_budget_before_parsing() {
    // Each short print has three tokens. Leave four tokens for an unclosed if tag.
    let prefix = "{{ 1 }}".repeat((MAX_DRAFT_TEMPLATE_TOKENS - 4) / 3);
    let at_limit = format!("{prefix}{{% if true %}}");
    assert!(matches!(
        validate_draft(&at_limit),
        Err(DraftValidationError::Invalid(_))
    ));
    let over_limit = format!("{prefix}{{% if not true %}}");
    assert_eq!(
        validate_draft(&over_limit),
        Err(DraftValidationError::Unsupported(TOKEN_LIMIT_REASON.into()))
    );
}

#[test]
fn literal_prose_and_quoted_operators_do_not_spend_syntax_tokens() {
    let prose = "Temperatura normal 🌡 + ".repeat(MAX_DRAFT_TEMPLATE_TOKENS + 1);
    let operators = " + ( ) {{ }} ".repeat(MAX_DRAFT_TEMPLATE_TOKENS + 1);
    // Six fixed syntax tokens (including the quoted literal) and 29 pairs.
    let tail = " + 1".repeat((MAX_DRAFT_TEMPLATE_TOKENS - 6) / 2);
    let source = format!("{prose}{{{{ -1{tail} ~ '{operators}' }}}}");
    assert_eq!(validate_draft(&source), Ok(()));
}
