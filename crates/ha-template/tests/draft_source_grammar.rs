use ha_template::{validate_draft, DraftValidationError};

const CHAIN_ERROR: &str =
    "invalid template (TemplateSyntaxError: You cannot chain multiple tests with is)";

fn assert_invalid(source: &str, message: &str) {
    assert_eq!(
        validate_draft(source),
        Err(DraftValidationError::Invalid(message.into())),
        "{source}"
    );
}

#[test]
fn a_bare_test_cannot_be_followed_by_another_is_test() {
    let sources = [
        "{{ value is defined is defined }}",
        "{{ sensor is not boolean is defined }}",
    ];
    assert_eq!(
        sources.map(validate_draft),
        sources.map(|_| Err(DraftValidationError::Invalid(CHAIN_ERROR.into()))),
        "{sources:?}"
    );
}

#[test]
fn a_folded_operand_still_needs_valid_test_grammar() {
    assert_invalid("{{ false and (value is defined is defined) }}", CHAIN_ERROR);
}

#[test]
fn an_unselected_conditional_arm_still_needs_valid_test_grammar() {
    assert_invalid(
        "{{ 0 if true else (value is defined is defined) }}",
        CHAIN_ERROR,
    );
}

#[test]
fn grouping_or_explicit_test_arguments_allow_a_following_is_test() {
    for source in [
        "{{ (value is defined) is defined }}",
        "{{ value is defined() is defined }}",
    ] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}

#[test]
fn an_ungrouped_single_loop_target_cannot_end_with_a_comma() {
    assert_invalid(
        "{% for a, in items %}{{ a }}{% endfor %}",
        "invalid template (TemplateSyntaxError: expected token 'in', got 'items')",
    );
}

#[test]
fn an_ungrouped_unpacking_loop_target_reports_the_actual_unexpected_token() {
    assert_invalid(
        "{% for a, b, in [[0, 1]] %}{{ a }}{% endfor %}",
        "invalid template (TemplateSyntaxError: expected token 'in', got '[')",
    );
}

#[test]
fn loop_targets_allow_bare_unpacking_and_grouped_trailing_commas() {
    for source in [
        "{% for a, b in items %}{{ a }}{% endfor %}",
        "{% for (a,) in items %}{{ a }}{% endfor %}",
        "{% for (a, b,) in items %}{{ a }}{% endfor %}",
    ] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}

#[test]
fn raw_text_does_not_enter_the_template_grammar() {
    let source = "{% raw %}{{ value is defined is defined }}{% for a, in items %}{% endraw %}";
    assert_eq!(validate_draft(source), Ok(()));
}
