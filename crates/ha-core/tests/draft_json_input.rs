use ha_core::draft_input::DraftInput;
use serde_json::Value;

#[test]
fn duplicate_keys_keep_the_first_position_and_last_value_at_each_depth() {
    let draft = DraftInput::from_json(r#"{"z":0,"a":[{"z":1,"a":2,"z":3}],"z":4}"#).unwrap();
    assert_eq!(
        serde_json::to_string(&draft).unwrap(),
        r#"{"z":4,"a":[{"z":3,"a":2}]}"#
    );
}

#[test]
fn draft_numbers_follow_the_workspace_json_number_contract() {
    let source = "[-9223372036854775808,18446744073709551615,20.0,-0.0,1e20]";
    let draft = DraftInput::from_json(source).unwrap();
    assert_eq!(
        serde_json::to_string(&draft).unwrap(),
        serde_json::from_str::<Value>(source).unwrap().to_string(),
    );
}

fn assert_integer_is_exact_or_rejected(source: &str) {
    match DraftInput::from_json(source) {
        Ok(draft) => assert_eq!(serde_json::to_string(&draft).unwrap(), source),
        Err(error) => assert!(error.is_data(), "well-formed JSON: {error}"),
    }
}

#[test]
fn integers_just_above_unsigned_range_do_not_become_floats() {
    // These neighbors alias as floats, even though the first is exactly representable.
    for source in ["18446744073709551616", "18446744073709551617"] {
        assert_integer_is_exact_or_rejected(source);
    }
}

#[test]
fn an_integer_below_signed_range_does_not_round_to_a_float() {
    assert_integer_is_exact_or_rejected("-9223372036854775809");
}

fn assert_unsupported_integer(source: &str) {
    let error = DraftInput::from_json(source).expect_err("the wide integer must be refused");
    assert!(error.is_data(), "expected a draft data error: {error}");
    assert_eq!(
        error.to_string(),
        "unsupported draft integer outside the 64-bit JSON integer range",
    );
}

#[test]
fn a_nested_integer_beyond_float_range_is_an_unsupported_draft_value() {
    // This token also exceeds f64's finite range, so Serde's number error is not sufficient.
    let source = format!(r#"{{"values":[{}]}}"#, "9".repeat(310));
    assert_unsupported_integer(&source);
}

#[test]
fn a_wide_integer_after_a_string_with_escaped_backslash_is_still_checked() {
    assert_unsupported_integer(r#"["ends in \\",18446744073709551617]"#);
}

#[test]
fn wide_digits_inside_escaped_strings_and_keys_remain_text() {
    let source = r#"{"key\"18446744073709551617":"quote: \"18446744073709551617\"","slash\\":"unicode: \u003118446744073709551617"}"#;
    let draft = DraftInput::from_json(source).unwrap();
    let expected = r#"{"key\"18446744073709551617":"quote: \"18446744073709551617\"","slash\\":"unicode: 118446744073709551617"}"#;
    assert_eq!(serde_json::to_string(&draft).unwrap(), expected);
}

#[test]
fn neighboring_fractional_and_exponent_forms_still_decode_as_floats() {
    let source = "[18446744073709551617.0,18446744073709551617e+0,1E+20,184467440737095516170e-1]";
    let draft = DraftInput::from_json(source).unwrap();
    assert_eq!(
        serde_json::to_string(&draft).unwrap(),
        serde_json::from_str::<Value>(source).unwrap().to_string(),
    );
}
