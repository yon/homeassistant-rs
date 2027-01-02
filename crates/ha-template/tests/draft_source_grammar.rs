use ha_template::{validate_draft, DraftValidationError};

const CHAIN_ERROR: &str =
    "invalid template (TemplateSyntaxError: You cannot chain multiple tests with is)";
const LOOP_SEPARATOR_ERROR: &str =
    "invalid template (TemplateSyntaxError: expected token 'in', got 'items')";
const PRINT_OPERAND_ERROR: &str =
    "invalid template (TemplateSyntaxError: unexpected 'end of print statement')";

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
        LOOP_SEPARATOR_ERROR,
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
fn an_unselected_branch_still_requires_a_loop_target() {
    assert_invalid(
        "{% if false %}{% for in items %}x{% endfor %}{% endif %}",
        LOOP_SEPARATOR_ERROR,
    );
}

#[test]
fn a_loop_target_can_be_an_explicit_empty_tuple_or_an_ordinary_name() {
    for source in [
        "{% for () in items %}x{% endfor %}",
        "{% for a in items %}{{ a }}{% endfor %}",
    ] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}

#[test]
fn raw_text_does_not_enter_the_template_grammar() {
    let source = "{% raw %}{{ value is defined is defined }}{% for a, in items %}{% endraw %}";
    assert_eq!(validate_draft(source), Ok(()));
}

const CAPTURE_TARGET_ERROR: &str =
    "invalid template (TemplateSyntaxError: Expected an expression, got 'end of statement block')";
const MISSING_ENDIF: &str = "invalid template (TemplateSyntaxError: Unexpected end of template. \
    Jinja was looking for the following tags: 'elif' or 'else' or 'endif'. \
    The innermost block that needs to be closed is 'if'.)";

#[test]
fn a_capture_block_requires_an_assignment_target() {
    assert_invalid("{% set %}x{% endset %}", CAPTURE_TARGET_ERROR);
}

#[test]
fn an_unreachable_capture_still_requires_a_target_before_folding() {
    assert_invalid(
        "{% if false %}{%- set\n-%}body{%- endset -%}{% endif %}",
        CAPTURE_TARGET_ERROR,
    );
}

#[test]
fn named_captures_and_explicit_empty_tuple_assignments_are_valid() {
    for source in ["{% set capture %}x{% endset %}", "{% set () = () %}"] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}

#[test]
fn an_invalid_test_chain_is_reported_before_a_later_print_hole() {
    assert_invalid("{{ x is defined is defined }}{{ 1 + }}", CHAIN_ERROR);
}

#[test]
fn a_missing_capture_target_is_reported_before_a_later_print_hole() {
    assert_invalid("{% set %}x{% endset %}{{ 1 + }}", CAPTURE_TARGET_ERROR);
}

#[test]
fn an_invalid_loop_target_is_reported_before_a_later_print_hole() {
    assert_invalid(
        "{% for a, in items %}x{% endfor %}{{ 1 + }}",
        LOOP_SEPARATOR_ERROR,
    );
}

#[test]
fn a_print_hole_is_reported_before_a_later_invalid_test_chain() {
    assert_invalid(
        "{{ 1 + }}{{ x is defined is defined }}",
        PRINT_OPERAND_ERROR,
    );
}

#[test]
fn a_complete_invalid_test_chain_takes_precedence_over_an_unclosed_block() {
    let sources = [
        "{% if flag %}{{ x is defined is defined }}",
        "{% for row in rows %}{{ row is not boolean is defined }}",
    ];
    assert_eq!(
        sources.map(validate_draft),
        sources.map(|_| Err(DraftValidationError::Invalid(CHAIN_ERROR.into()))),
        "{sources:?}"
    );
}

#[test]
fn an_invalid_loop_target_takes_precedence_over_an_unclosed_outer_block() {
    let cases = [
        (
            "{% if flag %}{% for a, in items %}{{ a }}{% endfor %}",
            LOOP_SEPARATOR_ERROR,
        ),
        (
            "{% if flag %}{% for a, b, in [[0, 1]] %}{{ a }}{% endfor %}",
            "invalid template (TemplateSyntaxError: expected token 'in', got '[')",
        ),
    ];
    assert_eq!(
        cases.map(|(source, _)| validate_draft(source)),
        cases.map(|(_, message)| Err(DraftValidationError::Invalid(message.into()))),
        "{cases:?}"
    );
}

#[test]
fn an_otherwise_valid_template_reports_the_missing_block_end() {
    for source in [
        "{% if flag %}{{ x is defined }}",
        "{% if flag %}{% for (a,) in items %}{{ a }}{% endfor %}",
    ] {
        assert_invalid(source, MISSING_ENDIF);
    }
}
