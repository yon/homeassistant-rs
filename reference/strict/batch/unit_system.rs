//! Trusted boundary for sensor unit preferences and the collection catalog.

use ha_core::unit_system::{
    DefaultLabels, DefaultUnit, RawHouseholdReading, SensorDeviceClass, SystemKind, UnitSystem,
};
use ha_core::units::{enum_catalog, ConvertedReading, RawConvertedReading, RawReadingError};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use serde_json::{json, Map, Value};

const IMPORTED_ENUMS: [&str; 10] = [
    "UnitOfArea",
    "UnitOfLength",
    "UnitOfMass",
    "UnitOfPressure",
    "UnitOfRadiationConcentration",
    "UnitOfSpeed",
    "UnitOfTemperature",
    "UnitOfVolume",
    "UnitOfVolumeFlowRate",
    "UnitOfVolumetricFlux",
];

const SENSOR_CLASSES: [&str; 13] = [
    "area",
    "atmospheric_pressure",
    "distance",
    "gas",
    "precipitation",
    "precipitation_intensity",
    "pressure",
    "radon",
    "speed",
    "volume",
    "volume_flow_rate",
    "water",
    "wind_speed",
];

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UnitSystemResult {
    Ok(WireValue),
    Error(WireError),
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum WireValue {
    Json(Value),
    WideInteger(Box<RawValue>),
}

#[derive(Debug, Serialize)]
pub struct WireError {
    code: ErrorCode,
    detail: String,
}

#[derive(Debug, Serialize)]
enum ErrorCode {
    #[serde(rename = "BindingError")]
    Binding,
    #[serde(rename = "ValueError")]
    Value,
    #[serde(rename = "TypeError")]
    Type,
    #[serde(rename = "HomeAssistantError")]
    HomeAssistant,
}

impl WireError {
    fn new(code: ErrorCode, detail: impl ToString) -> Self {
        Self {
            code,
            detail: detail.to_string(),
        }
    }

    fn binding(detail: impl ToString) -> Self {
        Self::new(ErrorCode::Binding, detail)
    }
}

const FIELDS: [(DefaultUnit, &str); 8] = [
    (
        DefaultUnit::AccumulatedPrecipitation,
        "accumulated_precipitation",
    ),
    (DefaultUnit::Area, "area"),
    (DefaultUnit::Length, "length"),
    (DefaultUnit::Mass, "mass"),
    (DefaultUnit::Pressure, "pressure"),
    (DefaultUnit::Temperature, "temperature"),
    (DefaultUnit::Volume, "volume"),
    (DefaultUnit::WindSpeed, "wind_speed"),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConvertedUnitArgs {
    system: String,
    #[serde(deserialize_with = "required_label")]
    device_class: Option<String>,
    #[serde(deserialize_with = "required_label")]
    original_unit: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LookupArgs {
    #[serde(deserialize_with = "required_label")]
    key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConstructArgs<'a> {
    #[serde(borrow)]
    defaults: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireDefaults {
    accumulated_precipitation: String,
    area: String,
    length: String,
    mass: String,
    pressure: String,
    temperature: String,
    volume: String,
    wind_speed: String,
}

impl WireDefaults {
    fn labels(&self) -> DefaultLabels<'_> {
        DefaultLabels {
            accumulated_precipitation: &self.accumulated_precipitation,
            area: &self.area,
            length: &self.length,
            mass: &self.mass,
            pressure: &self.pressure,
            temperature: &self.temperature,
            volume: &self.volume,
            wind_speed: &self.wind_speed,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DefaultsArgs {
    system: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DefaultArgs {
    system: String,
    field: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadingArgs<'a> {
    system: String,
    field: String,
    from: String,
    #[serde(borrow)]
    value: &'a RawValue,
}

fn required_label<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(input)
}

fn arguments<'a, T: Deserialize<'a>>(args: &'a str) -> Result<T, WireError> {
    if !args.trim_start().starts_with('{') {
        return Err(WireError::binding("unit system args must be an object"));
    }
    serde_json::from_str(args).map_err(WireError::binding)
}

fn builtin(key: &str) -> Result<UnitSystem, WireError> {
    SystemKind::lookup(Some(key))
        .map(UnitSystem::builtin)
        .map_err(WireError::binding)
}

fn field(label: &str) -> Result<DefaultUnit, WireError> {
    FIELDS
        .iter()
        .find_map(|&(field, name)| (label == name).then_some(field))
        .ok_or_else(|| WireError::binding(format!("unknown default slot: {label}")))
}

fn field_name(field: DefaultUnit) -> &'static str {
    FIELDS
        .iter()
        .find_map(|&(candidate, name)| (field == candidate).then_some(name))
        .expect("all production fields have a wire name")
}

fn defaults(system: &UnitSystem) -> Value {
    Value::Object(
        FIELDS
            .into_iter()
            .map(|(field, name)| (name.to_owned(), json!(system.default_unit(field))))
            .collect(),
    )
}

fn reading_error(error: RawReadingError, value: &RawValue) -> WireError {
    match error {
        RawReadingError::MalformedJson => WireError::binding(error),
        RawReadingError::NonNumeric => {
            let display = match value.get() {
                "null" => "None".into(),
                token if token.starts_with('"') => match serde_json::from_str::<String>(token) {
                    Ok(text) => text,
                    Err(error) => return WireError::binding(error),
                },
                token => token.to_owned(),
            };
            WireError::new(
                ErrorCode::Type,
                format!("{display} is not a numeric value."),
            )
        }
        RawReadingError::Conversion(error) => WireError::new(ErrorCode::HomeAssistant, error),
    }
}

fn reading_result(result: RawHouseholdReading<'_>) -> Result<WireValue, WireError> {
    let value = match result {
        RawHouseholdReading::Boolean(value) => Value::Bool(value),
        RawHouseholdReading::Number(RawConvertedReading::WideInteger(value)) => {
            // Core validated the decimal token. Keep it a JSON integer.
            return RawValue::from_string(value.as_str().to_owned())
                .map(WireValue::WideInteger)
                .map_err(WireError::binding);
        }
        RawHouseholdReading::Number(RawConvertedReading::Number(value)) => reading_number(value)?,
    };
    Ok(WireValue::Json(value))
}

fn reading_number(value: ConvertedReading) -> Result<Value, WireError> {
    let number = match value {
        ConvertedReading::Float(value) => serde_json::Number::from_f64(value)
            .ok_or_else(|| WireError::binding("reading result is not finite"))?,
        ConvertedReading::Signed(value) => value.into(),
        ConvertedReading::Unsigned(value) => value.into(),
    };
    Ok(Value::Number(number))
}

fn catalog() -> Result<Value, WireError> {
    let mut enums = Map::new();
    for name in IMPORTED_ENUMS {
        let group = enum_catalog()
            .iter()
            .find(|group| group.name == name)
            .ok_or_else(|| WireError::binding(format!("missing production enum {name}")))?;
        let labels = group
            .members
            .iter()
            .map(|member| (member.name.to_owned(), json!(member.value)))
            .collect::<Map<_, _>>();
        enums.insert(name.to_owned(), Value::Object(labels));
    }

    // HA imports a precipitation enum whose three names are also length members.
    let mut precipitation = Map::new();
    for name in ["CENTIMETERS", "INCHES", "MILLIMETERS"] {
        let label = enums["UnitOfLength"].get(name).ok_or_else(|| {
            WireError::binding(format!("missing production length member {name}"))
        })?;
        precipitation.insert(name.to_owned(), label.clone());
    }
    enums.insert(
        "UnitOfPrecipitationDepth".into(),
        Value::Object(precipitation),
    );

    let mut sensor_units = Map::new();
    for name in SENSOR_CLASSES {
        let class = name
            .parse::<SensorDeviceClass>()
            .map_err(WireError::binding)?;
        sensor_units.insert(name.to_owned(), json!(class.allowed_units()));
    }
    Ok(json!({"enums": enums, "sensor_units": sensor_units}))
}

fn run(
    op: &str,
    args: &str,
    query: impl FnOnce(SystemKind, SensorDeviceClass, Option<&str>) -> Option<&'static str>,
) -> Result<WireValue, WireError> {
    let value = match op {
        "unit_system.catalog" => {
            let _: CatalogArgs = arguments(args)?;
            catalog()
        }
        "unit_system.converted_unit" => {
            let args: ConvertedUnitArgs = arguments(args)?;
            let system = SystemKind::lookup(Some(&args.system)).map_err(WireError::binding)?;
            let class = args.device_class.and_then(|label| label.parse().ok());
            Ok(json!(class.and_then(|class| query(
                system,
                class,
                args.original_unit.as_deref()
            ))))
        }
        "unit_system.lookup" => {
            let args: LookupArgs = arguments(args)?;
            let system = SystemKind::lookup(args.key.as_deref())
                .map_err(|error| WireError::new(ErrorCode::Value, error))?;
            let name = match system {
                SystemKind::Metric => "metric",
                SystemKind::UsCustomary => "us_customary",
            };
            Ok(json!(name))
        }
        "unit_system.construct" => {
            let args: ConstructArgs<'_> = arguments(args)?;
            let defaults_wire: WireDefaults = arguments(args.defaults.get())?;
            let system = UnitSystem::custom(defaults_wire.labels()).map_err(|error| {
                WireError::new(
                    ErrorCode::Value,
                    format!(
                        "{} is not a recognized {} unit.",
                        error.unit,
                        field_name(error.field)
                    ),
                )
            })?;
            Ok(defaults(&system))
        }
        "unit_system.default" => {
            let args: DefaultArgs = arguments(args)?;
            Ok(json!(
                builtin(&args.system)?.default_unit(field(&args.field)?)
            ))
        }
        "unit_system.defaults" => {
            let args: DefaultsArgs = arguments(args)?;
            Ok(defaults(&builtin(&args.system)?))
        }
        "unit_system.reading" => {
            let args: ReadingArgs<'_> = arguments(args)?;
            let result = builtin(&args.system)?
                .convert_raw_reading(field(&args.field)?, &args.from, args.value.get())
                .map_err(|error| reading_error(error, args.value))?;
            return reading_result(result);
        }
        _ => Err(WireError::binding(format!(
            "unknown unit system operation: {op}"
        ))),
    }?;
    Ok(WireValue::Json(value))
}

fn dispatch_with(
    op: &str,
    args: &str,
    query: impl FnOnce(SystemKind, SensorDeviceClass, Option<&str>) -> Option<&'static str>,
) -> UnitSystemResult {
    match run(op, args, query) {
        Ok(result) => UnitSystemResult::Ok(result),
        Err(error) => UnitSystemResult::Error(error),
    }
}

/// Translate a v1 operation to the production unit system.
pub fn dispatch(op: &str, args: &str) -> UnitSystemResult {
    dispatch_with(op, args, |kind, class, original_unit| {
        UnitSystem::builtin(kind).converted_unit(class, original_unit)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve;
    use serde_json::to_value;

    const CONVERTED_UNIT: &str = "unit_system.converted_unit";
    const CATALOG: &str = "unit_system.catalog";

    #[test]
    fn household_readings_keep_wide_integer_tokens_and_return_a_float_for_arithmetic() {
        let input = concat!(
            r#"{"request_id":"opaque/09","op":"unit_system.reading","args":{"system":"metric","field":"length","from":"km","value":-9007199254740993}}"#,
            "\n",
            r#"{"request_id":"opaque/02","op":"unit_system.reading","args":{"system":"metric","field":"length","from":"km","value":18446744073709551615}}"#,
            "\n",
            r#"{"request_id":"opaque/01","op":"unit_system.reading","args":{"system":"metric","field":"length","from":"m","value":5000}}"#,
            "\n",
        );
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output).unwrap();
        assert_eq!(
            String::from_utf8(output)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            [
                r#"{"request_id":"opaque/09","result":{"ok":-9007199254740993}}"#,
                r#"{"request_id":"opaque/02","result":{"ok":18446744073709551615}}"#,
                r#"{"request_id":"opaque/01","result":{"ok":5.0}}"#,
            ]
        );
    }

    #[test]
    fn duplicate_household_reading_value_is_not_collapsed_into_a_valid_request() {
        let input = concat!(
            r#"{"request_id":"opaque/05","op":"unit_system.reading","args":{"system":"metric","field":"length","from":"km","value":1,"value":2}}"#,
            "\n",
        );
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output).unwrap();
        let reply: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(reply["request_id"], "opaque/05");
        assert_eq!(reply["result"]["error"]["code"], "BindingError");
        assert!(reply["result"]["error"]["detail"]
            .as_str()
            .unwrap()
            .contains("duplicate field"));
        assert!(reply["result"].get("ok").is_none());
    }

    fn raw_household_reply(system: &str, slot: &str, from: &str, token: &str) -> String {
        let request = format!(
            r#"{{"request_id":"raw-reading","op":"unit_system.reading","args":{{"system":"{system}","field":"{slot}","from":"{from}","value":{token}}}}}"#
        );
        let mut output = Vec::new();
        serve(format!("{request}\n").as_bytes(), &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();
        output
            .strip_prefix(r#"{"request_id":"raw-reading","result":"#)
            .and_then(|result| result.strip_suffix("}\n"))
            .unwrap_or_else(|| panic!("unexpected reply for {request}: {output}"))
            .to_owned()
    }

    fn assert_float_reply(result: &str, expected: f64) {
        let token = result
            .strip_prefix(r#"{"ok":"#)
            .and_then(|token| token.strip_suffix('}'))
            .unwrap_or_else(|| panic!("expected a successful float, got {result}"));
        assert!(token.contains(['.', 'e', 'E']), "not a float: {result}");
        assert_eq!(token.parse::<f64>().unwrap().to_bits(), expected.to_bits());
    }

    fn assert_raw_reading_error(reply: &str, code: &str, detail: &str) {
        let result: Value = serde_json::from_str(reply).unwrap();
        assert_eq!(result, json!({"error": {"code": code, "detail": detail}}));
    }

    #[test]
    fn identity_float_keeps_the_stock_binary64_value() {
        // Pre-decoding this stock-observed decimal as a Value changes its bits.
        let result = raw_household_reply("metric", "length", "km", "0.00037847248505033684");
        assert_float_reply(&result, 0.000_378_472_485_050_336_84);
    }

    #[test]
    fn identity_float_keeps_its_kind_and_negative_zero() {
        for (token, expected) in [("1e0", 1.0), ("-0.0", -0.0)] {
            let result = raw_household_reply("metric", "length", "km", token);
            assert_float_reply(&result, expected);
        }
    }

    #[test]
    fn identity_does_not_merge_adjacent_integers_above_u64() {
        for token in ["18446744073709551616", "18446744073709551617"] {
            assert_eq!(
                raw_household_reply("metric", "length", "km", token),
                format!(r#"{{"ok":{token}}}"#),
                "{token}"
            );
        }
    }

    #[test]
    fn identity_does_not_merge_adjacent_integers_below_i64() {
        for token in ["-9223372036854775809", "-9223372036854775810"] {
            assert_eq!(
                raw_household_reply("metric", "length", "km", token),
                format!(r#"{{"ok":{token}}}"#),
                "{token}"
            );
        }
    }

    #[test]
    fn boolean_identity_returns_the_original_boolean_kind_and_value() {
        for token in ["true", "false"] {
            assert_eq!(
                raw_household_reply("metric", "length", "km", token),
                format!(r#"{{"ok":{token}}}"#)
            );
        }
    }

    #[test]
    fn changing_temperature_units_applies_the_affine_plan_to_booleans() {
        for (token, expected) in [("true", 33.8), ("false", 32.0)] {
            let result = raw_household_reply("us_customary", "temperature", "°C", token);
            assert_float_reply(&result, expected);
        }
    }

    #[test]
    fn a_boolean_reaches_unit_validation_but_non_numeric_values_do_not() {
        for (token, detail) in [
            (r#""true""#, "true is not a numeric value."),
            ("null", "None is not a numeric value."),
        ] {
            let result = raw_household_reply("metric", "length", "nonsense", token);
            assert_raw_reading_error(&result, "TypeError", detail);
        }

        let result = raw_household_reply("metric", "length", "nonsense", "true");
        assert_raw_reading_error(
            &result,
            "HomeAssistantError",
            "nonsense is not a recognized distance unit.",
        );
    }

    #[test]
    fn a_wide_integer_reaches_unit_validation_without_a_wire_range_error() {
        let result = raw_household_reply("metric", "length", "nonsense", "18446744073709551617");
        assert_raw_reading_error(
            &result,
            "HomeAssistantError",
            "nonsense is not a recognized distance unit.",
        );
    }

    #[test]
    fn wide_integer_arithmetic_divides_before_rounding() {
        // Stock divides these integer inputs before rounding to f64.
        // Casting first changes the second answer by one ULP.
        for token in ["18446744073709553664", "18446744073709553665"] {
            let result = raw_household_reply("metric", "pressure", "mPa", token);
            assert_float_reply(&result, 1.844_674_407_370_955e16);
        }
    }

    #[test]
    fn integer_identity_does_not_require_a_finite_float() {
        // Larger than binary64 can represent. Identity does not need arithmetic.
        let token = "9".repeat(400);
        assert_eq!(
            raw_household_reply("metric", "length", "km", &token),
            format!(r#"{{"ok":{token}}}"#)
        );
    }

    fn wire(operation: &str, input: &Value) -> Value {
        to_value(dispatch(
            &format!("unit_system.{operation}"),
            &input.to_string(),
        ))
        .unwrap()
    }

    fn metric_defaults() -> Value {
        json!({
            "accumulated_precipitation":"mm", "area":"m²", "length":"km", "mass":"g",
            "pressure":"Pa", "temperature":"°C", "volume":"L", "wind_speed":"m/s"
        })
    }

    #[test]
    fn strict_lookup_distinguishes_a_domain_error_from_a_missing_key() {
        for key in ["metric", "us_customary"] {
            assert_eq!(wire("lookup", &json!({"key":key})), json!({"ok":key}));
        }
        for (key, display) in [
            (Value::Null, "None"),
            (json!(""), ""),
            (json!("invalid_custom"), "invalid_custom"),
            (json!("imperial"), "imperial"),
        ] {
            assert_eq!(
                wire("lookup", &json!({"key":key})),
                json!({"error":{"code":"ValueError",
                    "detail":format!("`{display}` is not a valid unit system key")}})
            );
        }
        assert_eq!(wire("lookup", &json!({}))["error"]["code"], "BindingError");
    }

    #[test]
    fn construction_checks_each_slot_and_returns_all_resolved_defaults() {
        let mut defaults = metric_defaults();
        defaults["length"] = json!("nmi");
        assert_eq!(
            wire("construct", &json!({"defaults":defaults})),
            json!({"ok":defaults})
        );
        for field in defaults.as_object().unwrap().keys() {
            let mut invalid = defaults.clone();
            invalid[field] = json!("INVALID");
            assert_eq!(
                wire("construct", &json!({"defaults":invalid})),
                json!({"error":{"code":"ValueError",
                    "detail":format!("INVALID is not a recognized {field} unit.")}})
            );
        }
        defaults.as_object_mut().unwrap().remove("mass");
        assert_eq!(
            wire("construct", &json!({"defaults":defaults}))["error"]["code"],
            "BindingError"
        );
    }

    #[test]
    fn default_projection_preserves_field_identity_and_system() {
        let us = json!({
            "accumulated_precipitation":"in", "area":"ft²", "length":"mi", "mass":"lb",
            "pressure":"psi", "temperature":"°F", "volume":"gal", "wind_speed":"mph"
        });
        assert_eq!(
            wire("defaults", &json!({"system":"metric"})),
            json!({"ok":metric_defaults()})
        );
        assert_eq!(
            wire("defaults", &json!({"system":"us_customary"})),
            json!({"ok":us})
        );
        assert_eq!(
            wire(
                "default",
                &json!({"system":"us_customary","field":"wind_speed"})
            ),
            json!({"ok":"mph"})
        );
        assert_eq!(
            wire("default", &json!({"system":"us_customary","field":"speed"}))["error"]["code"],
            "BindingError"
        );
    }

    #[test]
    fn readings_use_household_targets_and_keep_error_precedence() {
        assert_eq!(
            wire(
                "reading",
                &json!({"system":"us_customary","field":"area","from":"m²","value":25})
            ),
            json!({"ok":269.09776041774313})
        );
        assert_eq!(
            wire(
                "reading",
                &json!({"system":"metric","field":"length","from":"fr","value":"25a"})
            ),
            json!({"error":{"code":"TypeError","detail":"25a is not a numeric value."}})
        );
        let unreadable = wire(
            "reading",
            &json!({"system":"metric","field":"temperature","from":"abc","value":5}),
        );
        assert_eq!(unreadable["error"]["code"], "HomeAssistantError");
        assert!(unreadable["error"]["detail"]
            .as_str()
            .unwrap()
            .contains("is not a recognized"));
        assert_eq!(
            wire(
                "reading",
                &json!({"system":"metric","field":"length","from":"km"})
            )["error"]["code"],
            "BindingError"
        );
    }

    fn args(system: &str, class: Value, original: Value) -> Value {
        json!({"system": system, "device_class": class, "original_unit": original})
    }

    #[test]
    fn real_preferences_distinguish_wind_and_ordinary_speed_in_both_systems() {
        for (system, source, target) in [("metric", "m/s", "km/h"), ("us_customary", "ft/s", "mph")]
        {
            for (class, expected) in [("wind_speed", json!(target)), ("speed", Value::Null)] {
                let input = args(system, json!(class), json!(source));
                assert_eq!(
                    to_value(dispatch(CONVERTED_UNIT, &input.to_string())).unwrap(),
                    json!({"ok": expected}),
                    "{input}"
                );
            }
        }
    }

    #[test]
    fn known_class_forwards_the_unmodified_label_or_null_and_preserves_the_reply() {
        for (label, sentinel) in [
            (Some("m/s"), Some("metric sentinel ①")),
            (Some("unlisted ℓ"), Some("unlisted sentinel ②")),
            (None, None),
        ] {
            let input = args("metric", json!("wind_speed"), json!(label));
            let mut called = false;
            let reply = dispatch_with(
                CONVERTED_UNIT,
                &input.to_string(),
                |kind, class, original| {
                    called = true;
                    assert_eq!(kind, SystemKind::Metric);
                    assert_eq!(class, SensorDeviceClass::WindSpeed);
                    assert_eq!(original, label);
                    sentinel
                },
            );
            assert_eq!(to_value(reply).unwrap(), json!({"ok": sentinel}), "{input}");
            assert!(called, "known class must reach the query: {input}");
        }
    }

    #[test]
    fn absent_or_unknown_class_has_no_preference() {
        for class in [Value::Null, json!("wind-speed")] {
            let input = args("us_customary", class, json!("ft/s"));
            let reply = dispatch_with(CONVERTED_UNIT, &input.to_string(), |_, _, _| {
                panic!("an unrecognized class cannot form a typed query")
            });
            assert_eq!(to_value(reply).unwrap(), json!({"ok": null}), "{input}");
        }
    }

    #[test]
    fn malformed_calls_are_binding_errors_and_never_become_null_preferences() {
        for (op, input) in [
            (CONVERTED_UNIT, json!(["metric", null, null])),
            (
                CONVERTED_UNIT,
                json!({"device_class": null, "original_unit": null}),
            ),
            (
                CONVERTED_UNIT,
                json!({"system": "metric", "original_unit": null}),
            ),
            (
                CONVERTED_UNIT,
                json!({"system": "metric", "device_class": null}),
            ),
            (
                CONVERTED_UNIT,
                json!({"system": "metric", "device_class": null, "original_unit": null, "extra": 1}),
            ),
            (
                CONVERTED_UNIT,
                json!({"system": null, "device_class": null, "original_unit": null}),
            ),
            (CONVERTED_UNIT, args("imperial", Value::Null, Value::Null)),
            (CONVERTED_UNIT, args("METRIC", Value::Null, Value::Null)),
            (CONVERTED_UNIT, args("metric", json!(4), Value::Null)),
            (CONVERTED_UNIT, args("metric", json!("speed"), json!(true))),
            (CATALOG, json!({"system": "metric"})),
            (CATALOG, json!([])),
            ("unit_system.unknown", json!({})),
        ] {
            let reply = dispatch_with(op, &input.to_string(), |_, _, _| {
                panic!("invalid call reached Rust")
            });
            let reply = to_value(reply).unwrap();
            assert_eq!(reply["error"]["code"], "BindingError", "{op}: {input}");
            assert!(reply["error"]["detail"]
                .as_str()
                .is_some_and(|s| !s.is_empty()));
            assert!(reply.get("ok").is_none());
        }
    }

    #[test]
    fn collection_projects_exact_import_groups_and_sensor_labels_from_rust() {
        let reply = dispatch_with(CATALOG, "{}", |_, _, _| {
            panic!("collection must not request a preference")
        });
        let reply = to_value(reply).unwrap();
        let catalog = reply["ok"].as_object().expect("missing catalog result");
        assert_eq!(catalog.len(), 2);
        let enums = catalog["enums"].as_object().expect("missing enum groups");
        let imported = [
            "UnitOfArea",
            "UnitOfLength",
            "UnitOfMass",
            "UnitOfPressure",
            "UnitOfRadiationConcentration",
            "UnitOfSpeed",
            "UnitOfTemperature",
            "UnitOfVolume",
            "UnitOfVolumeFlowRate",
            "UnitOfVolumetricFlux",
        ];
        assert_eq!(enums.len(), imported.len() + 1);
        for name in imported {
            let group = enum_catalog()
                .iter()
                .find(|group| group.name == name)
                .unwrap();
            let members = group
                .members
                .iter()
                .map(|member| (member.name.to_owned(), json!(member.value)))
                .collect::<serde_json::Map<_, _>>();
            assert_eq!(enums[name], json!(members), "{name}");
        }
        let precipitation = enums["UnitOfPrecipitationDepth"].as_object().unwrap();
        assert_eq!(precipitation.len(), 3);
        for name in ["CENTIMETERS", "INCHES", "MILLIMETERS"] {
            assert_eq!(precipitation[name], enums["UnitOfLength"][name], "{name}");
        }

        let sensor_units = catalog["sensor_units"]
            .as_object()
            .expect("missing device classes");
        let classes = [
            "area",
            "atmospheric_pressure",
            "distance",
            "gas",
            "precipitation",
            "precipitation_intensity",
            "pressure",
            "radon",
            "speed",
            "volume",
            "volume_flow_rate",
            "water",
            "wind_speed",
        ];
        assert_eq!(sensor_units.len(), classes.len());
        for label in classes {
            let class = label.parse::<SensorDeviceClass>().unwrap();
            let mut expected = class.allowed_units();
            expected.sort_unstable();
            let mut actual: Vec<String> =
                serde_json::from_value(sensor_units[label].clone()).unwrap();
            actual.sort_unstable();
            assert_eq!(actual, expected, "{label}");
        }
    }
}
