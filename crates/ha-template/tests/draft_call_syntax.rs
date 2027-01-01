//! Call grammar observations from the stock condition schema.

use ha_template::{validate_draft, DraftValidationError};

const INVALID_CALL: &str =
    "invalid template (TemplateSyntaxError: invalid syntax for function call expression)";

fn assert_invalid_calls<const N: usize>(sources: [&str; N]) {
    assert_eq!(
        sources.map(validate_draft),
        sources.map(|_| Err(DraftValidationError::Invalid(INVALID_CALL.into()))),
        "{sources:?}"
    );
}

#[test]
fn a_call_allows_only_one_positional_unpacking() {
    assert_invalid_calls(["{{ f(*xs, *ys) }}"]);
}

#[test]
fn a_call_allows_only_one_mapping_unpacking() {
    assert_invalid_calls(["{{ f(**xs, **ys) }}"]);
}

#[test]
fn positional_arguments_must_precede_named_or_unpacked_arguments() {
    assert_invalid_calls([
        "{{ f(key=1, value) }}",
        "{{ f(*xs, value) }}",
        "{{ f(**keys, value) }}",
    ]);
}

#[test]
fn mapping_unpacking_must_follow_named_and_positionally_unpacked_arguments() {
    assert_invalid_calls(["{{ f(**keys, key=1) }}", "{{ f(**keys, *xs) }}"]);
}

#[test]
fn short_circuiting_cannot_skip_call_syntax() {
    assert_invalid_calls([
        "{{ false and f(*xs, *ys) }}",
        "{{ true or f(**keys, **other) }}",
    ]);
}

#[test]
fn unselected_template_branches_still_need_valid_call_syntax() {
    assert_invalid_calls([
        "{% if false %}{{ f(*xs, *ys) }}{% endif %}",
        "{{ 0 if true else f(**keys, **other) }}",
    ]);
}

#[test]
fn calls_nested_in_the_callee_or_an_argument_need_valid_syntax() {
    assert_invalid_calls(["{{ f(*xs, *ys)(value) }}", "{{ f(g(**keys, **other)) }}"]);
}

#[test]
fn filter_and_test_arguments_follow_call_grammar() {
    assert_invalid_calls([
        "{{ x | replace(*xs, *ys) }}",
        "{{ x is match(**xs, **ys) }}",
    ]);
}

#[test]
fn call_syntax_is_checked_before_compile_time_filter_lookup() {
    assert_invalid_calls(["{{ 1 | draft_call_missing_filter }}{{ f(*xs, *ys) }}"]);
}

#[test]
fn valid_unpacking_and_named_arguments_can_stay_unresolved() {
    for source in [
        "{{ f(*xs) }}",
        "{{ f(**keys) }}",
        "{{ f(1, key=2, *xs, other=3, **keys,) }}",
        "{{ f(*g(*xs), **h(**keys)) }}",
        "{{ x | replace(*xs) }}",
        "{{ x is match(**keys) }}",
    ] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}

#[test]
fn call_syntax_does_not_change_filter_short_circuiting_or_scan_literal_text() {
    for source in [
        "{{ false and (f(*xs) | draft_call_missing_filter) }}",
        "{{ 'f(*xs, *ys)' }}",
        "{# {{ f(*xs, *ys) }} #}{% raw %}{{ f(**xs, **ys) }}{% endraw %}",
    ] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}
