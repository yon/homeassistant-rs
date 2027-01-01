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

fn assert_repeated_keywords<const N: usize>(cases: [(&str, &str); N]) {
    // These reach the stock compiler and raise Python SyntaxError after Jinja parses them.
    assert_eq!(
        cases.map(|(source, _)| validate_draft(source)),
        cases.map(|(_, name)| Err(DraftValidationError::Invalid(format!(
            "invalid template (SyntaxError: keyword argument repeated: {name})"
        )))),
        "{cases:?}"
    );
}

#[test]
fn named_arguments_cannot_repeat_even_when_separated() {
    assert_repeated_keywords([
        ("{{ f(key=1, key=2) }}", "key"),
        ("{{ f(thing=1, other=2, thing=3) }}", "thing"),
    ]);
}

#[test]
fn nested_calls_cannot_repeat_named_arguments() {
    assert_repeated_keywords([("{{ outer(f(key=1, key=2)) }}", "key")]);
}

#[test]
fn filters_and_tests_cannot_repeat_named_arguments() {
    assert_repeated_keywords([
        ("{{ x | replace(old=1, old=2) }}", "old"),
        ("{{ x is match(pattern=1, pattern=2) }}", "pattern"),
    ]);
}

#[test]
fn an_unselected_if_block_is_still_compiled() {
    assert_repeated_keywords([("{% if false %}{{ f(key=1, key=2) }}{% endif %}", "key")]);
}

#[test]
fn a_logical_operand_that_can_be_evaluated_is_still_compiled() {
    assert_repeated_keywords([
        ("{{ true and f(key=1, key=2) }}", "key"),
        ("{{ flag and f(key=1, key=2) }}", "key"),
    ]);
}

#[test]
fn a_folded_logical_expression_can_compile_with_repeated_keywords() {
    for source in [
        "{{ false and f(key=1, key=2) }}",
        "{{ true or f(key=1, key=2) }}",
    ] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}

#[test]
fn keyword_names_only_need_to_be_unique_within_each_call() {
    for source in [
        "{{ f(key=1, other=2) }}",
        "{{ f(key=g(key=1)) }}",
        "{{ 'f(key=1, key=2)' }}",
    ] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}
