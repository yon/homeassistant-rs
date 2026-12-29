use super::{
    Conversion, ConversionError, ConvertedReading, InformationUnit, Reading, SpeedUnit,
    TemperatureDeltaUnit, TemperatureUnit, UnitFamily,
};

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= expected.abs().max(1.0) * 1e-10,
        "expected {expected}, got {actual}"
    );
}

fn reading(value: f64) -> Reading {
    Reading::try_from(value).unwrap()
}

fn convert(family: UnitFamily, from: &str, to: &str, value: f64) -> f64 {
    family
        .conversion(Some(from), Some(to))
        .unwrap()
        .apply(reading(value))
        .unwrap()
}

#[test]
fn typed_same_unit_is_identity() {
    let plan = Conversion::for_units(InformationUnit::Bits, InformationUnit::Bits);
    assert!(plan.is_identity());
}

#[test]
fn dynamic_equal_labels_are_identity_even_when_unlisted() {
    let family = UnitFamily::Information;
    for label in ["bit", "unlisted"] {
        let plan = family.conversion(Some(label), Some(label)).unwrap();
        assert!(plan.is_identity(), "{label}");
    }
}

#[test]
fn distinct_binary_unit_plans_use_arithmetic() {
    let typed = Conversion::for_units(InformationUnit::Bits, InformationUnit::Zebibytes);
    let dynamic = UnitFamily::Information
        .conversion(Some("bit"), Some("ZiB"))
        .unwrap();
    assert!(!typed.is_identity());
    assert!(!dynamic.is_identity());
}

#[test]
fn distinct_units_with_the_same_ratio_still_use_arithmetic() {
    let typed = Conversion::for_units(TemperatureDeltaUnit::Celsius, TemperatureDeltaUnit::Kelvin);
    let family = UnitFamily::TemperatureDelta;
    assert_eq!(family.unit_ratio(Some("°C"), Some("K")), Ok(1.0));
    let dynamic = family.conversion(Some("°C"), Some("K")).unwrap();
    assert!(!typed.is_identity());
    assert!(!dynamic.is_identity());
}

#[test]
fn mixed_binary_bytes_and_decimal_bits_keep_their_scales() {
    let convert = UnitFamily::DataRate
        .conversion(Some("MiB/s"), Some("Mbit/s"))
        .unwrap();
    close(convert.apply(reading(2.5)).unwrap(), 20.97152);
    close(convert.apply(reading(1.25)).unwrap(), 10.48576);
}

#[test]
fn squared_length_does_not_use_the_linear_scale() {
    close(convert(UnitFamily::Area, "ft²", "in²", 1.0), 144.0);
}

#[test]
fn liquid_flow_keeps_the_time_denominator() {
    close(
        convert(UnitFamily::VolumeFlowRate, "m³/min", "L/s", 3.0),
        50.0,
    );
}

#[test]
fn gas_concentrations_use_the_specific_molar_mass() {
    let micrograms = |family| convert(family, "ppb", "μg/m³", 1000.0);
    let co = micrograms(UnitFamily::CarbonMonoxide);
    let no = micrograms(UnitFamily::NitrogenMonoxide);
    let no2 = micrograms(UnitFamily::NitrogenDioxide);
    let ozone = micrograms(UnitFamily::Ozone);
    let so2 = micrograms(UnitFamily::SulphurDioxide);
    assert!((1160.0..1170.0).contains(&co));
    assert!(co < no && no < no2 && no2 < ozone && ozone < so2);
    close(
        convert(UnitFamily::CarbonMonoxide, "mg/m³", "ppm", co / 1000.0),
        1.0,
    );
}

#[test]
fn catalog_keeps_gases_and_unicode_labels_distinct() {
    let no = "nitrogen_monoxide".parse::<UnitFamily>().unwrap();
    assert_eq!(no, UnitFamily::NitrogenMonoxide);
    assert_eq!(no.as_str(), "nitrogen_monoxide");
    assert!(no.valid_units().contains(&Some("μg/m³")));
    assert!(!no.valid_units().contains(&Some("µg/m³")));
    assert!(!no.valid_units().contains(&Some("ppm")));
    assert!(UnitFamily::NitrogenDioxide
        .valid_units()
        .contains(&Some("ppm")));
    assert!("nitrogen".parse::<UnitFamily>().is_err());
}

#[test]
fn temperature_point_and_interval_use_different_arithmetic() {
    let absolute = Conversion::for_units(TemperatureUnit::Celsius, TemperatureUnit::Fahrenheit);
    let delta = Conversion::for_units(
        TemperatureDeltaUnit::Celsius,
        TemperatureDeltaUnit::Fahrenheit,
    );
    close(absolute.apply(reading(20.0)).unwrap(), 68.0);
    close(delta.apply(reading(20.0)).unwrap(), 36.0);
    close(convert(UnitFamily::Temperature, "°F", "K", -40.0), 233.15);
}

#[test]
fn beaufort_conversion_rounds_in_speed_space_and_uses_a_nonlinear_inverse() {
    close(convert(UnitFamily::Speed, "km/h", "Beaufort", 50.4), 7.0);
    let speed = convert(UnitFamily::Speed, "Beaufort", "m/s", 4.0);
    close(speed, 6.688);
    close(convert(UnitFamily::Speed, "m/s", "Beaufort", speed), 4.0);
}

#[test]
fn reciprocal_efficiency_handles_zero_only_when_orientation_changes() {
    let family = UnitFamily::EnergyDistance;
    let inverse = family
        .conversion(Some("kWh/100km"), Some("km/kWh"))
        .unwrap();
    let same = family.conversion(Some("km/kWh"), Some("mi/kWh")).unwrap();
    close(inverse.apply(reading(40.0)).unwrap(), 2.5);
    assert_eq!(
        inverse.apply(reading(-0.0)),
        Err(ConversionError::ReciprocalZero)
    );
    assert_eq!(inverse.apply_optional(Some(reading(0.0))), Ok(None));
    assert_eq!(same.apply_optional(Some(reading(0.0))), Ok(Some(0.0)));
}

#[test]
fn optional_readings_remain_missing_for_affine_and_nonlinear_conversions() {
    let temperature = UnitFamily::Temperature
        .conversion(Some("K"), Some("°C"))
        .unwrap();
    let speed = UnitFamily::Speed
        .conversion(Some("kn"), Some("Beaufort"))
        .unwrap();
    assert_eq!(temperature.apply_optional(None), Ok(None));
    assert_eq!(speed.apply_optional(None), Ok(None));
}

#[test]
fn dimensionless_label_is_a_real_unit_and_empty_string_is_not() {
    let family = UnitFamily::UnitlessRatio;
    assert!(family.valid_units().contains(&None));
    let percent = family.conversion(None, Some("%")).unwrap();
    close(percent.apply(reading(0.24)).unwrap(), 24.0);
    assert!(matches!(
        family.conversion(Some(""), Some("%")),
        Err(ConversionError::UnrecognizedUnit { unit: Some(unit), .. }) if unit.is_empty()
    ));
}

#[test]
fn equal_raw_labels_are_identity_but_ratio_lookup_checks_the_label() {
    let family = UnitFamily::Temperature;
    let unknown = Some("unlisted");
    let identity = family.conversion(unknown, unknown).unwrap();
    assert!(identity.apply(reading(-0.0)).unwrap().is_sign_negative());
    assert_eq!(identity.apply_optional(None), Ok(None));
    assert!(matches!(
        family.unit_ratio(unknown, unknown),
        Err(ConversionError::UnrecognizedUnit { unit: Some(unit), .. }) if unit == "unlisted"
    ));
}

#[test]
fn unequal_invalid_labels_return_the_family_and_recognized_error_spelling() {
    let family = UnitFamily::Distance;
    let error = family.conversion(Some("s"), Some("m")).unwrap_err();
    assert_eq!(
        error,
        ConversionError::UnrecognizedUnit {
            family,
            unit: Some("s".to_string())
        }
    );
    assert_eq!(error.to_string(), "s is not a recognized distance unit.");
    assert_eq!(
        family.conversion(Some("m"), None).unwrap_err(),
        ConversionError::UnrecognizedUnit { family, unit: None }
    );
}

#[test]
fn ratio_direction_and_floored_log_are_not_conversion_multipliers() {
    let family = UnitFamily::Distance;
    close(family.unit_ratio(Some("mm"), Some("m")).unwrap(), 1000.0);
    assert_eq!(family.floored_log_ratio(Some("mm"), Some("m")), Ok(3));
    assert_eq!(family.floored_log_ratio(Some("m"), Some("mm")), Ok(0));
    assert_eq!(family.floored_log_ratio(Some("cm"), Some("in")), Ok(0));
    assert_eq!(family.floored_log_ratio(Some("cm"), Some("yd")), Ok(1));
}

// Test-only observation of the unmodified pinned stock test at test_all_converters.
// The fixture contains catalog metadata, never conversion results or factors.
#[derive(serde::Deserialize)]
struct StockCatalog {
    converters: Vec<StockConverter>,
    enums: Vec<StockEnum>,
}

#[derive(serde::Deserialize)]
struct StockConverter(String, String, Vec<Option<String>>);

#[derive(serde::Deserialize)]
struct StockEnum(String, Vec<(String, String)>);

fn stock_catalog() -> StockCatalog {
    serde_json::from_str(include_str!("../../tests/fixtures/stock_catalog.json")).unwrap()
}

#[test]
fn every_converter_class_round_trips_both_stock_names() {
    use std::collections::BTreeSet;

    let stock = stock_catalog();
    let actual = UnitFamily::ALL
        .iter()
        .map(|family| (family.converter_class(), family.as_str()))
        .collect::<BTreeSet<_>>();
    let expected = stock
        .converters
        .iter()
        .map(|StockConverter(class, name, _)| (class.as_str(), name.as_str()))
        .collect::<BTreeSet<_>>();
    assert_eq!(actual, expected);
    assert_eq!(UnitFamily::ALL.len(), stock.converters.len());
    for StockConverter(class, name, _) in &stock.converters {
        let by_class = UnitFamily::from_converter_class(class).unwrap();
        assert_eq!(by_class.converter_class(), class);
        assert_eq!(by_class.as_str(), name);
        assert_eq!(name.parse::<UnitFamily>().unwrap(), by_class);
    }
    assert!(UnitFamily::from_converter_class("area").is_err());
}

#[test]
fn every_converter_advertises_exactly_its_stock_labels() {
    for StockConverter(class, family, labels) in stock_catalog().converters {
        let family = family.parse::<UnitFamily>().unwrap();
        let mut actual = family.valid_units().to_vec();
        let mut expected = labels.iter().map(Option::as_deref).collect::<Vec<_>>();
        actual.sort_unstable();
        expected.sort_unstable();
        assert_eq!(actual, expected, "{class}");
    }
    assert!(UnitFamily::UnitlessRatio.valid_units().contains(&None));
}

#[test]
fn catalog_exposes_pinned_enum_group_and_member_names_with_exact_values() {
    use std::collections::BTreeMap;

    let stock = stock_catalog();
    let groups = super::enum_catalog();
    let actual = groups
        .iter()
        .map(|group| (group.name, group.members))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(groups.len(), stock.enums.len());
    assert_eq!(actual.len(), stock.enums.len());
    for StockEnum(name, members) in &stock.enums {
        let actual_members = actual[name.as_str()];
        let actual = actual_members
            .iter()
            .map(|member| (member.name, member.value))
            .collect::<BTreeMap<_, _>>();
        let expected = members
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(actual_members.len(), members.len(), "{name}");
        assert_eq!(actual, expected, "{name}");
    }
}

#[test]
fn speed_conversion_names_the_target_when_the_source_is_invalid() {
    let family = UnitFamily::Speed;
    let conversion_error = family.conversion(Some("bob"), Some("m/s")).unwrap_err();
    assert_eq!(
        conversion_error,
        ConversionError::UnrecognizedUnit {
            family,
            unit: Some("m/s".into())
        }
    );
    assert_eq!(
        conversion_error.to_string(),
        "m/s is not a recognized speed unit."
    );
    let ratio_error = family.unit_ratio(Some("bob"), Some("m/s")).unwrap_err();
    assert_eq!(
        ratio_error,
        ConversionError::UnrecognizedUnit {
            family,
            unit: Some("bob".into())
        }
    );
}

#[test]
fn negative_beaufort_force_is_a_typed_error() {
    let conversion = UnitFamily::Speed
        .conversion(Some("Beaufort"), Some("m/s"))
        .unwrap();
    assert_eq!(
        conversion.apply(reading(-1.0)),
        Err(ConversionError::InvalidBeaufort)
    );
}

fn float_result(
    result: Result<Option<f64>, ConversionError>,
) -> Result<Option<ConvertedReading>, ConversionError> {
    result.map(|value| value.map(ConvertedReading::Float))
}

#[test]
fn beaufort_power_overflow_is_a_typed_error_for_present_readings() {
    let prepared = Conversion::for_units(SpeedUnit::Beaufort, SpeedUnit::MetersPerSecond);
    let input = reading(1e206);
    let json = serde_json::json!(1e206);
    let labels = (Some("Beaufort"), Some("m/s"));
    let actual = [
        float_result(prepared.apply(input).map(Some)),
        float_result(prepared.apply_optional(Some(input))),
        UnitFamily::Speed
            .convert_reading(labels.0, labels.1, &json)
            .map(Some),
        UnitFamily::Speed.convert_optional_reading(labels.0, labels.1, &json),
    ];
    assert_eq!(
        actual,
        std::array::from_fn(|_| Err(ConversionError::BeaufortPowerOverflow))
    );
}

#[test]
fn beaufort_final_multiplication_can_still_return_positive_infinity() {
    let prepared = Conversion::for_units(SpeedUnit::Beaufort, SpeedUnit::InchesPerDay);
    let input = reading(1e205);
    let json = serde_json::json!(1e205);
    let labels = (Some("Beaufort"), Some("in/d"));
    let actual = [
        float_result(prepared.apply(input).map(Some)),
        float_result(prepared.apply_optional(Some(input))),
        UnitFamily::Speed
            .convert_reading(labels.0, labels.1, &json)
            .map(Some),
        UnitFamily::Speed.convert_optional_reading(labels.0, labels.1, &json),
    ];
    assert_eq!(
        actual,
        std::array::from_fn(|_| Ok(Some(ConvertedReading::Float(f64::INFINITY))))
    );
}

fn speed_to_beaufort_paths(value: f64) -> [Result<Option<ConvertedReading>, ConversionError>; 4] {
    let prepared = Conversion::for_units(SpeedUnit::MetersPerSecond, SpeedUnit::Beaufort);
    let input = reading(value);
    let json = serde_json::json!(value);
    let labels = (Some("m/s"), Some("Beaufort"));
    [
        float_result(prepared.apply(input).map(Some)),
        float_result(prepared.apply_optional(Some(input))),
        UnitFamily::Speed
            .convert_reading(labels.0, labels.1, &json)
            .map(Some),
        UnitFamily::Speed.convert_optional_reading(labels.0, labels.1, &json),
    ]
}

#[test]
fn speed_to_beaufort_reports_overflow_of_a_finite_square() {
    assert_eq!(
        speed_to_beaufort_paths(1e155),
        std::array::from_fn(|_| Err(ConversionError::BeaufortPowerOverflow))
    );
}

#[test]
fn speed_to_beaufort_reports_rounding_an_already_infinite_intermediate() {
    assert_eq!(
        speed_to_beaufort_paths(f64::MAX),
        std::array::from_fn(|_| Err(ConversionError::BeaufortRoundingOverflow))
    );
}
