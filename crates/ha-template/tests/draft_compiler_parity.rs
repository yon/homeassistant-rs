//! Supplemental compiler witnesses captured from the stock condition schema.

use ha_template::{validate_draft, DraftValidationError};

const MISSING_FILTER: &str =
    "invalid template (TemplateAssertionError: No filter named 'arch_review_missing'.)";
const MISSING_TEST: &str =
    "invalid template (TemplateAssertionError: No test named 'arch_review_missing'.)";

fn assert_invalid(source: &str, message: &str) {
    assert_eq!(
        validate_draft(source),
        Err(DraftValidationError::Invalid(message.into())),
        "{source}"
    );
}

#[test]
fn assignment_rejects_more_than_one_namespace_attribute() {
    assert_invalid(
        "{% set ns.foo.bar = 3 %}",
        "invalid template (TemplateSyntaxError: expected token 'end of statement block', got '.')",
    );
}

#[test]
fn local_and_single_namespace_assignments_validate_without_resolving_names() {
    assert_eq!(
        validate_draft("{% set local = 3 %}{% set ns.foo = local %}"),
        Ok(())
    );
}

#[test]
fn constant_empty_list_elides_the_right_side_of_and() {
    assert_eq!(
        validate_draft("{{ [] and (1 | arch_review_missing) }}"),
        Ok(())
    );
}

#[test]
fn constant_false_comparison_elides_the_right_side_of_and() {
    assert_eq!(
        validate_draft("{{ (1 == 2) and (1 | arch_review_missing) }}"),
        Ok(())
    );
}

#[test]
fn constant_true_comparison_elides_the_right_side_of_or() {
    assert_eq!(
        validate_draft("{{ (1 == 1) or (1 is arch_review_missing) }}"),
        Ok(())
    );
}

#[test]
fn runtime_dependent_left_arms_keep_compile_time_diagnostics() {
    assert_invalid("{{ x and (1 | arch_review_missing) }}", MISSING_FILTER);
    // A nonempty list looks truthy, but stock does not fold a list with a runtime member.
    assert_invalid("{{ [x] or (1 | arch_review_missing) }}", MISSING_FILTER);
}

#[test]
fn constant_left_arms_only_skip_the_unreachable_right_arm() {
    assert_invalid("{{ true and (1 | arch_review_missing) }}", MISSING_FILTER);
    assert_invalid("{{ false or (1 is arch_review_missing) }}", MISSING_TEST);
}

#[test]
fn ordinary_calls_in_a_short_circuit_remain_unresolved() {
    assert_eq!(validate_draft("{{ x or draft_unresolved() }}"), Ok(()));
}

#[test]
fn missing_print_operand_is_invalid_with_the_exact_stock_diagnostic() {
    assert_invalid(
        "{{ 1 + }}",
        "invalid template (TemplateSyntaxError: unexpected 'end of print statement')",
    );
}
