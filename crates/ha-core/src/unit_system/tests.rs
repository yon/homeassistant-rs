use serde_json::json;

use super::*;
use crate::units::UnitFamily;

fn check(kind: SystemKind, class: SensorDeviceClass, cases: &[(&str, Option<&str>)]) {
    let system = UnitSystem::builtin(kind);
    for &(source, expected) in cases {
        assert_eq!(
            system.converted_unit(class, Some(source)),
            expected,
            "{kind:?}/{class:?}/{source}"
        );
    }
}

#[test]
fn area_and_distance_keep_the_scale_of_the_original_unit() {
    use SensorDeviceClass::{Area, Distance};
    use SystemKind::{Metric, UsCustomary};

    check(Metric, Area, &[("in²", Some("cm²")), ("ac", Some("ha"))]);
    check(
        UsCustomary,
        Area,
        &[("mm²", Some("in²")), ("km²", Some("mi²"))],
    );
    check(Metric, Distance, &[("in", Some("mm")), ("nmi", Some("km"))]);
    check(UsCustomary, Distance, &[("cm", Some("in")), ("nmi", None)]);
}

#[test]
fn atmospheric_pressure_pins_a_single_target_but_general_pressure_does_not() {
    use SensorDeviceClass::{AtmosphericPressure, Pressure};
    use SystemKind::{Metric, UsCustomary};

    check(
        Metric,
        AtmosphericPressure,
        &[("psi", Some("hPa")), ("hPa", None)],
    );
    check(
        Metric,
        Pressure,
        &[("psi", Some("kPa")), ("inHg", Some("hPa")), ("bar", None)],
    );
    check(UsCustomary, AtmosphericPressure, &[("Pa", Some("inHg"))]);
    check(
        UsCustomary,
        Pressure,
        &[("Pa", Some("psi")), ("mmHg", Some("inHg"))],
    );
}

#[test]
fn liquid_and_gas_volume_classes_do_not_share_every_target() {
    use SensorDeviceClass::{Gas, Volume, Water};
    use SystemKind::{Metric, UsCustomary};

    check(UsCustomary, Gas, &[("L", Some("ft³")), ("MCF", None)]);
    check(UsCustomary, Water, &[("L", Some("gal")), ("mL", None)]);
    check(UsCustomary, Volume, &[("mL", Some("fl. oz."))]);
    check(Metric, Gas, &[("CCF", Some("m³")), ("gal", None)]);
    check(Metric, Water, &[("gal", Some("L"))]);
}

#[test]
fn flow_and_precipitation_keep_distinct_unit_categories_and_time_bases() {
    use SensorDeviceClass::{Precipitation, PrecipitationIntensity, VolumeFlowRate};
    use SystemKind::{Metric, UsCustomary};

    check(Metric, Precipitation, &[("in", Some("mm")), ("cm", None)]);
    check(
        UsCustomary,
        Precipitation,
        &[("cm", Some("in")), ("mi", None)],
    );
    check(
        Metric,
        PrecipitationIntensity,
        &[("in/d", Some("mm/d")), ("in/h", Some("mm/h"))],
    );
    check(
        UsCustomary,
        PrecipitationIntensity,
        &[("mm/d", Some("in/d")), ("mm/h", Some("in/h"))],
    );
    check(
        Metric,
        VolumeFlowRate,
        &[("gal/d", Some("L/h")), ("gal/min", Some("L/min"))],
    );
    check(
        UsCustomary,
        VolumeFlowRate,
        &[("m³/s", Some("ft³/min")), ("L/h", Some("gal/h"))],
    );
}

#[test]
fn wind_and_general_speed_have_independent_policies() {
    use SensorDeviceClass::{Speed, WindSpeed};
    use SystemKind::{Metric, UsCustomary};

    check(
        Metric,
        WindSpeed,
        &[
            ("m/s", Some("km/h")),
            ("kn", None),
            ("Beaufort", Some("km/h")),
        ],
    );
    check(
        Metric,
        Speed,
        &[
            ("m/s", None),
            ("in/s", Some("mm/s")),
            ("in/d", Some("mm/d")),
        ],
    );
    check(
        UsCustomary,
        WindSpeed,
        &[("ft/s", Some("mph")), ("kn", None), ("mm/d", None)],
    );
    check(
        UsCustomary,
        Speed,
        &[
            ("ft/s", None),
            ("m/min", Some("in/s")),
            ("mm/d", Some("in/d")),
        ],
    );
}

#[test]
fn radon_switches_to_the_local_scale_in_both_directions() {
    use SensorDeviceClass::Radon;
    check(
        SystemKind::Metric,
        Radon,
        &[("pCi/L", Some("Bq/m³")), ("Bq/m³", None)],
    );
    check(
        SystemKind::UsCustomary,
        Radon,
        &[("Bq/m³", Some("pCi/L")), ("pCi/L", None)],
    );
}

#[test]
fn external_labels_do_not_invent_a_target() {
    let metric = UnitSystem::builtin(SystemKind::Metric);
    assert_eq!("wind_speed".parse(), Ok(SensorDeviceClass::WindSpeed));
    assert_eq!(
        "custom_speed".parse::<SensorDeviceClass>(),
        Err(UnknownSensorClass("custom_speed".into()))
    );
    assert_eq!(
        metric.converted_unit(SensorDeviceClass::WindSpeed, None),
        None
    );
    assert_eq!(
        metric.converted_unit(SensorDeviceClass::WindSpeed, Some("very_fast")),
        None
    );
}

#[test]
fn exact_sensor_catalog_and_conversion_membership_match_the_stock_observation() {
    // Observed stock DEVICE_CLASS_UNITS and both public get_converted_unit methods
    // at cd52891c1d391d0dcb625381e3a9462a06baab25, independently of this module.
    type Source = (String, bool, bool);
    type Catalog = Vec<(String, Vec<Source>, (bool, bool))>;
    let stock: Catalog = serde_json::from_str(include_str!(
        "../../tests/fixtures/stock_sensor_catalog.json"
    ))
    .unwrap();
    let metric = UnitSystem::builtin(SystemKind::Metric);
    let us = UnitSystem::builtin(SystemKind::UsCustomary);
    for (name, sources, absent) in stock {
        let class: SensorDeviceClass = name.parse().unwrap();
        let mut actual = class.allowed_units();
        actual.sort_unstable();
        let mut expected: Vec<_> = sources.iter().map(|(label, ..)| label.as_str()).collect();
        expected.sort_unstable();
        assert_eq!(actual, expected, "{name} catalog");
        for (label, metric_member, us_member) in sources {
            assert_eq!(
                (
                    metric.converted_unit(class, Some(&label)).is_some(),
                    us.converted_unit(class, Some(&label)).is_some(),
                ),
                (metric_member, us_member),
                "{name}/{label}"
            );
        }
        assert_eq!(
            (
                metric.converted_unit(class, None).is_some(),
                us.converted_unit(class, None).is_some(),
            ),
            absent,
            "{name}/null"
        );
    }
}

#[test]
fn strict_keys_do_not_accept_configuration_aliases() {
    assert_eq!(SystemKind::lookup(Some("metric")), Ok(SystemKind::Metric));
    assert_eq!(
        SystemKind::lookup(Some("us_customary")),
        Ok(SystemKind::UsCustomary)
    );
    for key in [
        None,
        Some(""),
        Some("invalid_custom"),
        Some("imperial"),
        Some("METRIC"),
    ] {
        assert_eq!(
            SystemKind::lookup(key),
            Err(UnknownSystem(key.map(str::to_owned)))
        );
    }
}

#[test]
fn configured_system_names_are_exact() {
    for (key, kind) in [
        ("metric", SystemKind::Metric),
        ("us_customary", SystemKind::UsCustomary),
        ("imperial", SystemKind::UsCustomary),
    ] {
        assert_eq!(SystemKind::from_config(key), Ok(kind), "{key}");
    }

    let invalid = [
        "METRIC",
        "US_CUSTOMARY",
        "IMPERIAL",
        "Us_Customary",
        "Imperial",
        "invalid_custom",
    ];
    assert_eq!(
        invalid.map(SystemKind::from_config),
        invalid.map(|key| Err(UnknownSystem(Some(key.to_owned())))),
    );
}

#[test]
fn built_in_defaults_are_not_sensor_display_targets() {
    use DefaultUnit::*;
    let metric = UnitSystem::builtin(SystemKind::Metric);
    let us = UnitSystem::builtin(SystemKind::UsCustomary);
    for (field, expected_metric, expected_us) in [
        (AccumulatedPrecipitation, "mm", "in"),
        (Area, "m²", "ft²"),
        (Length, "km", "mi"),
        (Mass, "g", "lb"),
        (Pressure, "Pa", "psi"),
        (Temperature, "°C", "°F"),
        (Volume, "L", "gal"),
        (WindSpeed, "m/s", "mph"),
    ] {
        assert_eq!(metric.default_unit(field), expected_metric);
        assert_eq!(us.default_unit(field), expected_us);
    }
}

fn custom_labels() -> DefaultLabels<'static> {
    DefaultLabels {
        accumulated_precipitation: "cm",
        area: "ha",
        length: "m",
        mass: "kg",
        pressure: "hPa",
        temperature: "°C",
        volume: "m³",
        wind_speed: "kn",
    }
}

#[test]
fn custom_defaults_validate_the_slot_and_do_not_inherit_metric_preferences() {
    use DefaultUnit::*;
    for (field, unit) in [
        (AccumulatedPrecipitation, "gal"),
        (Area, "m"),
        (Length, "m²"),
        (Mass, "mg"),
        (Pressure, "°C"),
        (Temperature, "K"),
        (Volume, "km"),
        (WindSpeed, "kg"),
    ] {
        let mut labels = custom_labels();
        match field {
            AccumulatedPrecipitation => labels.accumulated_precipitation = unit,
            Area => labels.area = unit,
            Length => labels.length = unit,
            Mass => labels.mass = unit,
            Pressure => labels.pressure = unit,
            Temperature => labels.temperature = unit,
            Volume => labels.volume = unit,
            WindSpeed => labels.wind_speed = unit,
        }
        assert_eq!(
            UnitSystem::custom(labels),
            Err(InvalidDefault {
                field,
                unit: unit.into()
            }),
            "{field:?}"
        );
    }
    let custom = UnitSystem::custom(custom_labels()).unwrap();
    assert_eq!(custom.default_unit(DefaultUnit::Pressure), "hPa");
    assert_eq!(
        custom.converted_unit(SensorDeviceClass::Pressure, Some("psi")),
        None
    );
}

#[test]
fn readings_validate_the_value_first_and_use_the_field_converter() {
    let metric = UnitSystem::builtin(SystemKind::Metric);
    assert_eq!(
        metric.convert_reading(DefaultUnit::Temperature, "invalid", &json!("20")),
        Err(ReadingError::NonNumeric)
    );
    assert_eq!(
        metric.convert_reading(DefaultUnit::Length, "fr", &json!(5)),
        Err(ReadingError::Conversion(
            ConversionError::UnrecognizedUnit {
                family: UnitFamily::Distance,
                unit: Some("fr".into())
            }
        ))
    );
    assert_eq!(
        metric.convert_reading(DefaultUnit::Temperature, "°F", &json!(77)),
        Ok(ConvertedReading::Float(25.0))
    );
    let depth = metric
        .convert_reading(DefaultUnit::AccumulatedPrecipitation, "in", &json!(10))
        .unwrap();
    assert!(matches!(depth, ConvertedReading::Float(value) if (value - 254.0).abs() < 0.0001));
}
