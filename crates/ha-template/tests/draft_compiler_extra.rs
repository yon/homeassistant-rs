//! Further draft compiler cases observed through the stock condition schema.

use ha_template::{validate_draft, DraftValidationError};

fn invalid(message: &str) -> Result<(), DraftValidationError> {
    Err(DraftValidationError::Invalid(message.into()))
}

#[test]
fn dot_after_integer_needs_an_attribute() {
    assert_eq!(
        validate_draft("{{ 1. }}"),
        invalid("invalid template (TemplateSyntaxError: expected name or number)")
    );
}

fn assert_print_stops_at<const N: usize>(cases: [(&str, &str); N]) {
    assert_eq!(
        cases.map(|(source, _)| validate_draft(source)),
        cases.map(|(_, token)| invalid(&format!(
            "invalid template (TemplateSyntaxError: expected token 'end of print statement', got '{token}')"
        ))),
        "{cases:?}"
    );
}

#[test]
fn an_exponent_separator_cannot_precede_the_first_digit() {
    assert_print_stops_at([("{{ 1e_2 }}", "e_2"), ("{{ 1E+_2 }}", "E")]);
}

#[test]
fn an_exponent_separator_must_be_followed_by_a_digit() {
    assert_print_stops_at([("{{ 1e2__3 }}", "__3"), ("{{ 1e2_ }}", "_")]);
}

#[test]
fn folding_cannot_skip_exponent_token_syntax() {
    assert_print_stops_at([("{{ false and 1e_2 }}", "e_2")]);
}

#[test]
fn valid_exponent_separators_and_literal_text_compile() {
    for source in ["{{ 1e2_3 }}", "{{ 1_2.3_4E-0_2 }}", "{{ '1e_2' }}"] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}

#[test]
fn arithmetic_comparison_skips_only_the_unreachable_filter() {
    let unreachable = "{{ (2 + 2 == 5) and (1 | arch_review_missing) }}";
    let reachable = "{{ (2 + 2 == 4) and (1 | arch_review_missing) }}";
    assert_eq!(
        [unreachable, reachable].map(validate_draft),
        [
            Ok(()),
            invalid(
                "invalid template (TemplateAssertionError: No filter named 'arch_review_missing'.)"
            ),
        ],
        "only the false comparison may skip the filter"
    );
}

#[test]
fn grouped_nested_namespace_assignment_reports_an_invalid_target() {
    assert_eq!(
        validate_draft("{% set (ns.foo.bar) = 3 %}"),
        invalid("invalid template (TemplateSyntaxError: can't assign to 'getattr')")
    );
}

#[test]
fn pipe_with_no_filter_reports_a_missing_name() {
    assert_eq!(
        validate_draft("{{ 1 | }}"),
        invalid(
            "invalid template (TemplateSyntaxError: expected token 'name', got 'end of print statement')"
        )
    );
}

#[test]
fn is_with_no_test_reports_a_missing_name() {
    assert_eq!(
        validate_draft("{{ x is }}"),
        invalid(
            "invalid template (TemplateSyntaxError: expected token 'name', got 'end of print statement')"
        )
    );
}

#[test]
fn empty_print_reports_a_missing_expression() {
    assert_eq!(
        validate_draft("{{ }}"),
        invalid(
            "invalid template (TemplateSyntaxError: Expected an expression, got 'end of print statement')"
        )
    );
}

#[test]
fn missing_print_operand_at_eof_reports_end_of_template() {
    assert_eq!(
        validate_draft("{{ 1 +"),
        invalid("invalid template (TemplateSyntaxError: unexpected 'end of template')")
    );
}

#[test]
fn complete_print_syntax_remains_valid() {
    for source in ["{{ 1.5 }}", "{{ 1 | int }}", "{{ x is defined }}"] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}

#[test]
fn unparenthesized_tuple_print_remains_unverified() {
    // Stock accepts this grammar; this draft validator does not establish it yet.
    assert!(matches!(
        validate_draft("{{ 1, }}"),
        Err(DraftValidationError::Unsupported(_))
    ));
}

#[test]
fn loop_control_leaves_later_syntax_unverified() {
    // Stock reaches the print error; this draft validator cannot parse the loop extension.
    assert!(matches!(
        validate_draft("{% for x in [1] %}{% break %}{% endfor %}{{ 1 + }}"),
        Err(DraftValidationError::Unsupported(_))
    ));
}
