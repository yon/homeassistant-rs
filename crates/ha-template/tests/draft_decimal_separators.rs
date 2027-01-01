//! Decimal token boundaries observed through the stock condition schema.

use ha_template::{validate_draft, DraftValidationError};

#[test]
fn a_separator_cannot_end_the_whole_or_fractional_part() {
    for (source, token) in [
        ("{{ 1_.2 }}", "_"),
        ("{{ 1_.name }}", "_"),
        ("{{ 1_2__3.4 }}", "__3"),
        ("{{ 1.2__3 }}", "__3"),
        ("{{ 1.2_ }}", "_"),
        ("{{ 0_1_.2 }}", "_1_"),
    ] {
        assert_eq!(
            validate_draft(source),
            Err(DraftValidationError::Invalid(format!(
                "invalid template (TemplateSyntaxError: expected token 'end of print statement', got '{token}')"
            ))),
            "{source}"
        );
    }
}

#[test]
fn decimal_separators_between_digits_and_an_underscore_attribute_compile() {
    for source in ["{{ 1_0.2 }}", "{{ 1_0.2_5E+0_1 }}", "{{ 1._2 }}"] {
        assert_eq!(validate_draft(source), Ok(()), "{source}");
    }
}

#[test]
fn a_valid_decimal_remains_available_to_compile_time_comparison() {
    assert_eq!(
        validate_draft("{{ (1_0.2 < 1) and f(key=1, key=2) }}"),
        Ok(())
    );
    assert_eq!(
        validate_draft("{{ (1_0.2 > 1) and f(key=1, key=2) }}"),
        Err(DraftValidationError::Invalid(
            "invalid template (SyntaxError: keyword argument repeated: key)".into()
        ))
    );
}

#[test]
fn a_split_number_cannot_certify_a_nested_expression() {
    for source in ["{% set n = 1_.2 %}", "{{ f(1_.2) }}", "{{ [1_.2] }}"] {
        assert!(
            matches!(
                validate_draft(source),
                Err(DraftValidationError::Unsupported(_))
            ),
            "{source}"
        );
    }
}
