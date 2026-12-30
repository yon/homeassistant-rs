use ha_core::unit_system::{DefaultUnit, RawHouseholdReading, SystemKind, UnitSystem};
use ha_core::units::{
    ConversionError, ConvertedReading, RawConvertedReading, RawReadingError, UnitFamily,
};

#[derive(Clone, Copy)]
enum Caller {
    Family,
    Household,
}

#[derive(Debug, PartialEq)]
enum ObservedReading<'a> {
    Boolean(bool),
    Number(ConvertedReading),
    WideInteger(&'a str),
}

fn convert_raw<'a>(
    caller: Caller,
    from: &str,
    json: &'a str,
) -> Result<ObservedReading<'a>, RawReadingError> {
    let converted = match caller {
        Caller::Family => UnitFamily::Distance
            .convert_raw_reading(Some(from), Some("km"), json)
            .map(RawHouseholdReading::Number),
        Caller::Household => UnitSystem::builtin(SystemKind::Metric).convert_raw_reading(
            DefaultUnit::Length,
            from,
            json,
        ),
    };
    converted.map(|value| match value {
        RawHouseholdReading::Boolean(value) => ObservedReading::Boolean(value),
        RawHouseholdReading::Number(RawConvertedReading::Number(value)) => {
            ObservedReading::Number(value)
        }
        RawHouseholdReading::Number(RawConvertedReading::WideInteger(value)) => {
            ObservedReading::WideInteger(value.as_str())
        }
    })
}

fn both<'a>(from: &str, json: &'a str) -> [Result<ObservedReading<'a>, RawReadingError>; 2] {
    [Caller::Family, Caller::Household].map(|caller| convert_raw(caller, from, json))
}

fn assert_integer_identity<const N: usize>(tokens: [&str; N]) {
    assert_eq!(
        tokens.map(|token| both("km", token)),
        tokens.map(|token| [(); 2].map(|_| Ok(ObservedReading::WideInteger(token)))),
        "family and household results for {tokens:?}"
    );
}

#[test]
fn identity_does_not_merge_adjacent_integers_above_u64() {
    assert_integer_identity(["18446744073709551616", "18446744073709551617"]);
}

#[test]
fn identity_does_not_merge_adjacent_integers_below_i64() {
    assert_integer_identity(["-9223372036854775809", "-9223372036854775810"]);
}

#[test]
fn integer_identity_does_not_require_a_finite_arithmetic_input() {
    // Beyond the range of f64 as well as any primitive integer type.
    assert_integer_identity([&"9".repeat(400)]);
}

#[test]
fn identity_retains_the_float_kind_fraction_and_zero_sign() {
    for (json, expected) in [("1.25", 1.25_f64), ("1e0", 1.0), ("-0.0", -0.0)] {
        for result in both("km", json) {
            let ObservedReading::Number(ConvertedReading::Float(value)) = result.unwrap() else {
                panic!("expected a float for {json}");
            };
            assert_eq!(value.to_bits(), expected.to_bits(), "{json}");
        }
    }
}

#[test]
fn malformed_json_is_rejected_before_unit_lookup() {
    for json in ["01", "--1", "12 3"] {
        for result in both("nonsense", json) {
            assert_eq!(result, Err(RawReadingError::MalformedJson), "{json}");
        }
    }
}

#[test]
fn non_numeric_input_keeps_each_callers_error_precedence() {
    let unrecognized = || {
        Err(RawReadingError::Conversion(
            ConversionError::UnrecognizedUnit {
                family: UnitFamily::Distance,
                unit: Some("nonsense".into()),
            },
        ))
    };
    for json in [r#""20""#, "null", "[20]"] {
        assert_eq!(
            both("nonsense", json),
            [unrecognized(), Err(RawReadingError::NonNumeric)],
            "{json}"
        );
        assert_eq!(
            both("km", json),
            [
                Err(RawReadingError::NonNumeric),
                Err(RawReadingError::NonNumeric)
            ],
            "{json}"
        );
    }
    assert_eq!(
        both("nonsense", "18446744073709551617"),
        [unrecognized(), unrecognized()]
    );
}

#[test]
fn nonidentity_applies_the_conversion_and_produces_a_float() {
    for (json, expected) in [
        ("5000", 5.0),
        ("18446744073709551616", 1.844_674_407_370_955e16),
    ] {
        for result in both("m", json) {
            assert_eq!(
                result,
                Ok(ObservedReading::Number(ConvertedReading::Float(expected))),
                "{json}"
            );
        }
    }
}
