//! Compile decisions beyond the grammar of a named argument list.

use ha_template::{validate_draft, DraftValidationError};

mod support;

use support::{assert_escaping_compiler_error, escaping_compiler_error};

#[test]
fn a_python_reserved_name_makes_stock_emit_the_keywords_as_a_mapping() {
    for source in ["{{ f(class=1, class=2) }}", "{{ f(k=1, k=2, class=3) }}"] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}

#[test]
fn an_inline_if_can_fold_only_if_its_selected_value_is_constant() {
    assert_eq!(
        validate_draft("{{ 0 if true else f(key=1, key=2) }}"),
        Ok(())
    );
    assert_escaping_compiler_error(
        "{{ y if true else f(key=1, key=2) }}",
        "invalid template (SyntaxError: keyword argument repeated: key)",
    );
}

#[test]
fn a_chained_comparison_can_fold_before_compiling_a_later_operand() {
    assert_eq!(validate_draft("{{ 1 > 2 > f(key=1, key=2) }}"), Ok(()));
    assert_escaping_compiler_error(
        "{{ 1 < 2 < f(key=1, key=2) }}",
        "invalid template (SyntaxError: keyword argument repeated: key)",
    );
}

#[test]
fn a_call_in_a_loop_body_cannot_repeat_the_compiler_supplied_keyword() {
    assert_escaping_compiler_error(
        "{% for x in xs %}{{ f(_loop_vars=1) }}{% endfor %}",
        "invalid template (SyntaxError: keyword argument repeated: _loop_vars)",
    );
    for source in [
        "{{ f(_loop_vars=1) }}",
        "{% for x in xs %}{% with y=x %}{{ f(_loop_vars=1) }}{% endwith %}{% endfor %}",
        "{% for x in xs %}{{ f(_loop_vars=1, class=2) }}{% endfor %}",
    ] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}

#[test]
fn uncertain_python_emission_cannot_certify_keyword_names() {
    // Python normalizes the fullwidth name. Stock can also fold some constant
    // filters before emitting any keywords, and can disable folding in a block.
    for source in [
        "{{ f(x=1, ｘ=2) }}",
        r#"{{ "abc" | replace(old="a", old="b", new="c") }}"#,
        "{% autoescape dynamic %}{% set a = false and f(key=1, key=2) %}{% endautoescape %}",
    ] {
        assert!(
            matches!(
                validate_draft(source),
                Err(DraftValidationError::Unsupported(_))
            ),
            "{source}"
        );
    }
}

#[test]
fn escaping_compiler_failures_have_their_own_error_kind() {
    use std::mem::discriminant;

    let malformed = validate_draft("{{ bad + }}").unwrap_err();
    let unverified = validate_draft("{% include source %}").unwrap_err();
    assert!(matches!(malformed, DraftValidationError::Invalid(_)));
    assert!(matches!(unverified, DraftValidationError::Unsupported(_)));

    let repeated = escaping_compiler_error();
    assert_ne!(discriminant(&repeated), discriminant(&unverified));
    assert_ne!(
        discriminant(&repeated),
        discriminant(&malformed),
        "schema callers need a typed distinction between {repeated:?} and {malformed:?}"
    );
}
