use ha_core::unit_system::{
    DefaultUnit, RawHouseholdReading as HouseholdReading, ReadingError, SystemKind, UnitSystem,
};
use ha_core::units::{
    ConversionError, ConvertedReading, RawConvertedReading, RawReadingError, UnitFamily,
};
use serde_json::Value;

fn household<'a>(from: &str, json: &'a str) -> Result<HouseholdReading<'a>, RawReadingError> {
    UnitSystem::builtin(SystemKind::Metric).convert_raw_reading(DefaultUnit::Length, from, json)
}

#[test]
fn household_identity_retains_a_boolean_as_a_boolean() {
    assert_eq!(
        ["true", "false", " \ttrue\r\n"].map(|json| household("km", json)),
        [true, false, true].map(|value| Ok(HouseholdReading::Boolean(value)))
    );
}

#[test]
fn changing_household_units_applies_the_plan_to_boolean_one_or_zero() {
    let actual = ["true", "false"].map(|json| match household("m", json) {
        Ok(HouseholdReading::Number(RawConvertedReading::Number(ConvertedReading::Float(
            value,
        )))) => Ok(value.to_bits()),
        result => Err(result),
    });
    assert_eq!(actual, [0.001_f64, 0.0].map(|value| Ok(value.to_bits())));
}

#[test]
fn a_household_boolean_reaches_unit_validation() {
    assert_eq!(
        ["true", "false"].map(|json| household("nonsense", json)),
        [(), ()].map(|()| Err(RawReadingError::Conversion(
            ConversionError::UnrecognizedUnit {
                family: UnitFamily::Distance,
                unit: Some("nonsense".into()),
            }
        )))
    );
}

#[test]
fn boolean_like_non_numbers_do_not_reach_unit_validation() {
    assert_eq!(
        [r#""true""#, "[false]"].map(|json| household("nonsense", json)),
        [
            Err(RawReadingError::NonNumeric),
            Err(RawReadingError::NonNumeric)
        ]
    );
}

#[test]
fn shared_and_predecoded_calls_still_require_numbers() {
    let metric = UnitSystem::builtin(SystemKind::Metric);
    let family = UnitFamily::Distance;
    let km = Some("km");
    for (token, value) in [("true", true), ("false", false)] {
        assert_eq!(
            family.convert_raw_reading(km, km, token),
            Err(RawReadingError::NonNumeric)
        );
        assert_eq!(
            family.convert_reading(km, km, &Value::Bool(value)),
            Err(ConversionError::NonNumericReading)
        );
        assert_eq!(
            family.convert_optional_reading(km, km, &Value::Bool(value)),
            Err(ConversionError::NonNumericReading)
        );
        assert_eq!(
            metric.convert_reading(DefaultUnit::Length, "km", &Value::Bool(value)),
            Err(ReadingError::NonNumeric)
        );
    }
}
