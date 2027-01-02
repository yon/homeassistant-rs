use ha_core::draft_input::{DraftInput, DraftKind};

fn wire(source: &str) -> String {
    let draft = DraftInput::from_json(source).unwrap_or_else(|error| panic!("{source:?}: {error}"));
    serde_json::to_string(&draft).unwrap()
}

#[test]
fn bare_negative_integer_zero_has_integer_kind_and_wire_value() {
    let sources = ["-0", "-0 ", "-0\t", "-0\n", "-0\r", " \t-0\r\n"];
    assert_eq!(sources.map(wire), ["0"; 6]);
    // Draft consumers read the checked number before any serialization.
    let draft = DraftInput::from_json("-0").unwrap();
    let DraftKind::Number(number) = draft.kind() else {
        panic!("expected a draft number");
    };
    assert_eq!(number.as_i64(), Some(0));
}

#[test]
fn nested_integer_zero_keeps_its_type_next_to_float_zero_and_text() {
    // Vary the observed payload, including an overwritten integer before another zero.
    let source = r#"{"condition":"test.custom","payload":[-0,{"é":"tail\\","nums":[-0,-0.0,-0e0,-0],"key":17,"key":-0.0,"last":-0},"-0,",-0]}"#;
    let expected = r#"{"condition":"test.custom","payload":[0,{"é":"tail\\","nums":[0,-0.0,-0.0,0],"key":-0.0,"last":0},"-0,",0]}"#;
    assert_eq!(wire(source), expected);
}

#[test]
fn fraction_and_exponent_forms_keep_their_float_sign_and_type() {
    // A nonzero mantissa can underflow to signed zero too.
    let source = "[0,0.0,0e0,-0.0,-0.00,-0e0,-0E+1,-0e-1,-0.0e1,-1e-999,1e-0,-0.125,-10]";
    let expected = "[0,0.0,0.0,-0.0,-0.0,-0.0,-0.0,-0.0,-0.0,-0.0,1.0,-0.125,-10]";
    assert_eq!(wire(source), expected);
}

#[test]
fn zero_spellings_in_escaped_json_keys_and_values_remain_text() {
    let source = r#"{"key\"-0,":"quote: \"-0]\"","last\\":"escaped: \\\"-0} end","unicode\u002d0":"\u002d0 -0\t -0.0 -0e0"}"#;
    let expected = r#"{"key\"-0,":"quote: \"-0]\"","last\\":"escaped: \\\"-0} end","unicode-0":"-0 -0\t -0.0 -0e0"}"#;
    assert_eq!(wire(source), expected);
}

#[test]
fn malformed_zero_neighbors_still_fail_as_json_syntax_or_eof() {
    for source in [
        "[-00]",
        "[-01]",
        "[--0]",
        "[- 0]",
        "[-0.]",
        "[-0e]",
        "[-0E+]",
        "[-0-0]",
        "[-0 -0]",
        "[-0,]",
        "{-0:0}",
        "[-0] -0",
        "[-0/* comment */]",
        "[-0\u{a0}]",
        r#"["\q-0",-0]"#,
        "[-0",
    ] {
        let error = DraftInput::from_json(source).expect_err(source);
        assert!(
            error.is_syntax() || error.is_eof(),
            "{source:?}: expected malformed JSON, got {error}"
        );
    }
}

#[test]
fn integer_range_guard_checks_both_sides_of_a_zero_token() {
    // Each wide token is one past its supported signed or unsigned boundary.
    for source in ["[-0,18446744073709551616]", "[-9223372036854775809,-0]"] {
        let error = DraftInput::from_json(source).expect_err(source);
        assert!(error.is_data(), "{source}: {error}");
        assert_eq!(
            error.to_string(),
            "unsupported draft integer outside the 64-bit JSON integer range",
            "{source}"
        );
    }
}

#[test]
fn ordinary_decimal_keeps_its_exact_wire_value_in_condition_and_script_drafts() {
    // The two stock witnesses are already compact JSON with no normalization needed at intake.
    let sources = [
        r#"{"condition":"my_extension","payload":9.400937083940093}"#,
        r#"[{"if":[],"then":[{"condition":"my_extension","payload":9.400937083940093}]}]"#,
    ];
    assert_eq!(sources.map(wire), sources);
}

fn float_bits(draft: &DraftInput) -> Option<u64> {
    match draft.kind() {
        DraftKind::Number(number) if number.is_f64() => number.as_f64().map(f64::to_bits),
        _ => None,
    }
}

#[test]
fn decimal_rounding_distinguishes_halfway_values_and_their_neighbors() {
    let one = 1.0_f64.to_bits();
    let negative_one = (-1.0_f64).to_bits();
    let negative_zero = (-0.0_f64).to_bits();
    let cases = [
        // The exact midpoint between 1 and its successor rounds to the even significand.
        (
            "1.00000000000000011102230246251565404236316680908203124",
            one,
        ),
        (
            "1.00000000000000011102230246251565404236316680908203125",
            one,
        ),
        (
            "1.00000000000000011102230246251565404236316680908203126",
            one + 1,
        ),
        (
            "-1.00000000000000011102230246251565404236316680908203126",
            negative_one + 1,
        ),
        // These values straddle half of the smallest subnormal.
        ("2.4703282292062327e-324", 0),
        ("2.4703282292062328e-324", 1),
        ("-2.4703282292062327e-324", negative_zero),
        ("-2.4703282292062328e-324", negative_zero | 1),
    ];
    let actual = cases.map(|(source, _)| float_bits(&DraftInput::from_json(source).unwrap()));
    assert_eq!(actual, cases.map(|(_, bits)| Some(bits)));
}

#[test]
fn finite_float_spellings_recover_the_original_bits_across_magnitudes() {
    // Sample both signs across subnormals, normal boundaries, ordinary magnitudes
    // and the last finite exponent. Vary the significand within each binade.
    let exponents = [0, 1, 2, 511, 971, 1022, 1023, 1024, 1075, 1536, 2045, 2046];
    let fractions = [0, 1, 2, (1 << 51) - 1, 1 << 51, (1 << 52) - 1];
    let mut mismatches = Vec::new();
    for sign in [0, 1 << 63] {
        for exponent in exponents {
            for fraction in fractions {
                let bits = sign | (exponent << 52) | fraction;
                let source = serde_json::to_string(&f64::from_bits(bits)).unwrap();
                match DraftInput::from_json(&source) {
                    Ok(draft) if float_bits(&draft) == Some(bits) => {}
                    other => {
                        mismatches.push(format!("{source}: {bits:#018x} expected, got {other:?}"))
                    }
                }
            }
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} float spellings failed to recover their original bits:\n{}",
        mismatches.len(),
        mismatches
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn float_overflow_never_becomes_a_checked_draft_number() {
    for source in ["1e309", "-1.7976931348623159e308", "[-0,1e9999]"] {
        assert!(DraftInput::from_json(source).is_err(), "{source}");
    }
}

fn opaque_condition_payload(number: &str) -> String {
    format!(r#"{{"condition":"test.custom","payload":[{number}]}}"#)
}

fn opaque_condition_payload_bits(number: &str) -> Option<u64> {
    let source = opaque_condition_payload(number);
    let draft = DraftInput::from_json(&source).unwrap_or_else(|error| panic!("{source}: {error}"));
    let payload = draft.as_object().unwrap().get("payload").unwrap();
    float_bits(&payload.as_array().unwrap()[0])
}

#[test]
fn an_upper_edge_decimal_in_an_opaque_condition_rounds_to_max_finite() {
    // This spelling is above the exact f64::MAX value but below the overflow midpoint.
    assert_eq!(
        opaque_condition_payload_bits("1.7976931348623158e308"),
        Some(f64::MAX.to_bits()),
    );
}

#[test]
fn a_negative_edge_decimal_keeps_its_sign_and_finite_magnitude() {
    assert_eq!(
        opaque_condition_payload_bits("-1.7976931348623158e308"),
        Some((-f64::MAX).to_bits()),
    );
}

#[test]
fn rescaling_the_significand_does_not_change_the_upper_edge_value() {
    assert_eq!(
        opaque_condition_payload_bits("17976931348623158e292"),
        Some(f64::MAX.to_bits()),
    );
}

#[test]
fn the_next_decimal_beyond_the_finite_rounding_boundary_is_rejected() {
    for number in ["1.7976931348623159e308", "17976931348623159e292"] {
        let source = opaque_condition_payload(number);
        DraftInput::from_json(&source).expect_err(&source);
    }
}

#[test]
fn near_limit_draft_numbers_still_require_complete_json_syntax() {
    for number in ["1.7976931348623158e+", "01.7976931348623158e308"] {
        let source = opaque_condition_payload(number);
        let error = DraftInput::from_json(&source).expect_err(&source);
        assert!(error.is_syntax(), "{source}: {error}");
    }

    let source = format!(
        "{} true",
        opaque_condition_payload("1.7976931348623157e308")
    );
    let error = DraftInput::from_json(&source).expect_err(&source);
    assert!(
        error.to_string().starts_with("trailing characters"),
        "{error}"
    );
}

#[test]
fn draft_number_decoding_keeps_the_json_container_depth_limit() {
    // The JSON reader accepts 127 containers and refuses the 128th.
    // This is separate from the later condition and script validation limit.
    let within_limit = format!(
        "{}1.7976931348623157e308{}",
        "[".repeat(127),
        "]".repeat(127),
    );
    DraftInput::from_json(&within_limit).expect("the last permitted container must parse");

    let over_limit = format!("[{within_limit}]");
    let error =
        DraftInput::from_json(&over_limit).expect_err("the 128th container must be refused");
    assert!(
        error.is_syntax() && error.to_string().starts_with("recursion limit exceeded"),
        "{error}",
    );
}
