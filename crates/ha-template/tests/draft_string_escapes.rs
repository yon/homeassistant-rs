//! String token observations from the stock condition schema.

use ha_template::{validate_draft, DraftValidationError};

mod support;

use support::assert_escaping_compiler_error;

const ILLEGAL_UNICODE: &str = "invalid template (TemplateSyntaxError: illegal Unicode character)";
const REPEATED_KEYWORD: &str = "invalid template (SyntaxError: keyword argument repeated: x)";

fn invalid(message: &str) -> Result<(), DraftValidationError> {
    Err(DraftValidationError::Invalid(message.into()))
}

#[test]
fn fixed_width_escapes_require_hex_digits_and_an_in_range_code_point() {
    let cases = [
        (r#"{{ "\U00110000" }}"#, "illegal Unicode character"),
        (r"{{ '\U0000006' }}", r"truncated \UXXXXXXXX escape"),
        (r#"{{ "\u123" }}"#, r"truncated \uXXXX escape"),
        (r"{{ '\xG1' }}", r"truncated \xXX escape"),
    ];
    assert_eq!(
        cases.map(|(source, _)| validate_draft(source)),
        cases.map(|(_, message)| invalid(&format!(
            "invalid template (TemplateSyntaxError: {message})"
        ))),
        "{cases:?}"
    );
}

#[test]
fn unselected_branches_and_operands_still_lex_every_string_token() {
    let sources = [
        r#"{% if false %}{{ "\U00110000" }}{% endif %}"#,
        r"{{ false and ('ok' '\U00110000') }}",
    ];
    assert_eq!(
        sources.map(validate_draft),
        [invalid(ILLEGAL_UNICODE), invalid(ILLEGAL_UNICODE)]
    );
}

#[test]
fn decoded_unicode_changes_which_logical_operand_is_compiled() {
    assert_escaping_compiler_error(
        r#"{{ ("\U00000061" == "a") and f(x=1,x=2) }}"#,
        REPEATED_KEYWORD,
    );
    assert_eq!(
        validate_draft(r#"{{ ("\U00000061" == "a") or f(x=1,x=2) }}"#),
        Ok(()),
    );
}

#[test]
fn unicode_maximum_is_valid_and_hex_case_does_not_change_its_value() {
    assert_eq!(
        validate_draft(r"{{ ('\U0010ffff' == '\U0010FFFF') or f(x=1,x=2) }}"),
        Ok(())
    );
}

#[test]
fn adjacent_string_tokens_all_contribute_to_the_folded_value() {
    assert_eq!(
        validate_draft(r"{{ ('\u0061' '\U00000062' == 'ab') or f(x=1,x=2) }}"),
        Ok(())
    );
}

#[test]
fn bell_escape_and_hex_escape_supply_the_same_constant() {
    assert_escaping_compiler_error(r"{{ ('\a' == '\x07') and f(x=1,x=2) }}", REPEATED_KEYWORD);
}

#[test]
fn escaped_slash_preserves_its_backslash_in_a_constant() {
    assert_escaping_compiler_error(r"{{ ('\/' == '/') or f(x=1,x=2) }}", REPEATED_KEYWORD);
}

#[test]
fn surrogate_pairs_are_not_certified_as_single_unicode_scalars() {
    let result = validate_draft(r"{{ ('\ud83d\ude00' == '😀') or f(x=1,x=2) }}");
    assert!(
        matches!(&result, Err(DraftValidationError::Unsupported(reason)) if !reason.is_empty()),
        "{result:?}"
    );
}

#[test]
fn unverified_unicode_names_do_not_certify_a_draft_or_invent_a_diagnostic() {
    let result = validate_draft(r"{{ '\N{LATIN SMALL LETTER A}' }}");
    assert!(
        matches!(&result, Err(DraftValidationError::Unsupported(reason)) if !reason.is_empty()),
        "{result:?}"
    );
}

#[test]
fn a_literal_backslash_does_not_start_another_escape() {
    assert_eq!(
        validate_draft(r"{{ ('\\U00110000' == '\x5cU00110000') or f(x=1,x=2) }}"),
        Ok(())
    );
}

#[test]
fn string_escape_checks_do_not_scan_raw_text_comments_or_quoted_delimiters() {
    for source in [
        r"literal '\U00110000' {{ external_lookup() }}",
        r"{# {{ '\U00110000' }} #}{{ external_lookup() }}",
        r"{%- raw -%}{{ '\U00110000' }}{%- endraw -%}{{ external_lookup() }}",
        r#"{{ "{{ '" ~ '" }}' }}"#,
    ] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}
