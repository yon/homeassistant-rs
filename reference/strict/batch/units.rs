//! Trusted unit operation boundary for the batch endpoint.

use std::collections::BTreeMap;

use ha_core::units::{
    enum_catalog, Conversion, ConversionError, ConvertedReading, Reading, UnitFamily,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use serde_json::{json, Value};

#[derive(Debug, PartialEq)]
pub struct UnitPair {
    pub converter: String,
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum UnitInput {
    Json(Value),
    WideInteger(String),
}

impl UnitInput {
    fn parse(raw: &RawValue) -> Result<Self, UnitError> {
        let token = raw.get();
        let digits = token.strip_prefix('-').unwrap_or(token);
        if digits.bytes().all(|digit| digit.is_ascii_digit())
            && token.parse::<i64>().is_err()
            && token.parse::<u64>().is_err()
        {
            return Ok(Self::WideInteger(token.to_owned()));
        }
        serde_json::from_str(token)
            .map(Self::Json)
            .map_err(UnitError::wire)
    }
}

#[derive(Debug, PartialEq)]
pub enum UnitCall {
    Catalog,
    Convert(UnitPair, UnitInput),
    Ratio(UnitPair),
    Factory(UnitPair, UnitInput),
    AllowNone(UnitPair, UnitInput),
}

#[derive(Serialize)]
pub struct Catalog {
    pub enums: BTreeMap<String, BTreeMap<String, String>>,
    pub converters: BTreeMap<String, Converter>,
}

#[derive(Serialize)]
pub struct Converter {
    pub valid_units: Vec<Option<String>>,
}

pub enum UnitOutput {
    Catalog(Catalog),
    Number(ConvertedReading),
    Null,
}

#[derive(Debug, Serialize)]
pub struct UnitError {
    pub code: &'static str,
    pub detail: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UnitResult {
    Ok(Value),
    Error(UnitError),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireArgs {
    converter: String,
    #[serde(deserialize_with = "required_label")]
    from: Option<String>,
    #[serde(deserialize_with = "required_label")]
    to: Option<String>,
    #[serde(default, deserialize_with = "present_reading")]
    value: Option<Box<RawValue>>,
}

fn required_label<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(input)
}

fn present_reading<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Box<RawValue>>, D::Error> {
    Box::<RawValue>::deserialize(input).map(Some)
}

impl UnitError {
    fn wire(detail: impl ToString) -> Self {
        Self {
            code: "ValueError",
            detail: detail.to_string(),
        }
    }
}

fn parse_call(op: &str, args: &str) -> Result<UnitCall, UnitError> {
    if !args.trim_start().starts_with('{') {
        return Err(UnitError::wire("unit arguments must be an object"));
    }
    if op == "units.catalog" {
        return if serde_json::from_str::<BTreeMap<String, Box<RawValue>>>(args)
            .is_ok_and(|args| args.is_empty())
        {
            Ok(UnitCall::Catalog)
        } else {
            Err(UnitError::wire("units.catalog requires empty args"))
        };
    }
    if !matches!(
        op,
        "units.convert" | "units.ratio" | "units.factory" | "units.allow_none"
    ) {
        return Err(UnitError::wire(format!("unknown unit operation: {op}")));
    }

    let WireArgs {
        converter,
        from,
        to,
        value,
    } = serde_json::from_str(args).map_err(UnitError::wire)?;
    let pair = UnitPair {
        converter,
        from,
        to,
    };
    if op == "units.ratio" {
        return match value {
            None => Ok(UnitCall::Ratio(pair)),
            Some(_) => Err(UnitError::wire("units.ratio does not take value")),
        };
    }

    let reading = value.ok_or_else(|| UnitError::wire("unit operation requires a value"))?;
    let reading = UnitInput::parse(&reading)?;
    Ok(match op {
        "units.convert" => UnitCall::Convert(pair, reading),
        "units.factory" => UnitCall::Factory(pair, reading),
        "units.allow_none" => UnitCall::AllowNone(pair, reading),
        _ => unreachable!("operation checked above"),
    })
}

fn encode(output: UnitOutput) -> Result<Value, UnitError> {
    Ok(match output {
        UnitOutput::Catalog(catalog) => serde_json::to_value(catalog).map_err(UnitError::wire)?,
        UnitOutput::Null => Value::Null,
        UnitOutput::Number(reading) => encode_number(reading),
    })
}

fn encode_number(reading: ConvertedReading) -> Value {
    match reading {
        ConvertedReading::Float(value) if value.is_nan() => json!({"$float":"NaN"}),
        ConvertedReading::Float(f64::INFINITY) => json!({"$float":"Infinity"}),
        ConvertedReading::Float(f64::NEG_INFINITY) => json!({"$float":"-Infinity"}),
        ConvertedReading::Float(value) => json!(value),
        ConvertedReading::Signed(value) => json!(value),
        ConvertedReading::Unsigned(value) => json!(value),
    }
}

pub fn dispatch_with(
    op: &str,
    args: &str,
    engine: impl FnOnce(UnitCall) -> Result<UnitOutput, UnitError>,
) -> UnitResult {
    match parse_call(op, args).and_then(engine).and_then(encode) {
        Ok(value) => UnitResult::Ok(value),
        Err(error) => UnitResult::Error(error),
    }
}

fn catalog() -> Catalog {
    let enums = enum_catalog()
        .iter()
        .map(|group| {
            let members = group
                .members
                .iter()
                .map(|member| (member.name.into(), member.value.into()))
                .collect();
            (group.name.into(), members)
        })
        .collect();
    let converters = UnitFamily::ALL
        .iter()
        .map(|family| {
            let valid_units = family
                .valid_units()
                .iter()
                .map(|unit| unit.map(str::to_owned))
                .collect();
            (family.converter_class().into(), Converter { valid_units })
        })
        .collect();
    Catalog { enums, converters }
}

fn convert_error(error: ConversionError) -> UnitError {
    let code = match error {
        ConversionError::BeaufortPowerOverflow | ConversionError::BeaufortRoundingOverflow => {
            "OverflowError"
        }
        ConversionError::InvalidBeaufort | ConversionError::NonNumericReading => "TypeError",
        ConversionError::NonFiniteReading => "ValueError",
        ConversionError::ReciprocalZero => "ZeroDivisionError",
        ConversionError::UnrecognizedUnit { .. } => "HomeAssistantError",
    };
    UnitError {
        code,
        detail: error.to_string(),
    }
}

fn wide_arithmetic(plan: Conversion, token: &str, optional: bool) -> Result<UnitOutput, UnitError> {
    if plan.is_identity() {
        return Err(UnitError::wire(
            "Unsupported integer outside the Rust identity range",
        ));
    }
    let value = token.parse::<f64>().map_err(UnitError::wire)?;
    // Fixed-point formatting exposes the exact binary64 integer. Shortest
    // round-trip float formatting can hide the difference from a nearby token.
    if !value.is_finite() || format!("{value:.0}") != token {
        return Err(UnitError::wire(
            "Integer is not exactly representable in finite arithmetic",
        ));
    }
    let reading = Reading::try_from(value).map_err(convert_error)?;
    let converted = if optional {
        plan.apply_optional(Some(reading))
    } else {
        plan.apply(reading).map(Some)
    };
    converted
        .map(|value| {
            value.map_or(UnitOutput::Null, |value| {
                UnitOutput::Number(ConvertedReading::Float(value))
            })
        })
        .map_err(convert_error)
}

fn production(call: UnitCall) -> Result<UnitOutput, UnitError> {
    let pair = match &call {
        UnitCall::Catalog => return Ok(UnitOutput::Catalog(catalog())),
        UnitCall::Convert(pair, _)
        | UnitCall::Ratio(pair)
        | UnitCall::Factory(pair, _)
        | UnitCall::AllowNone(pair, _) => pair,
    };
    let family = UnitFamily::from_converter_class(&pair.converter).map_err(UnitError::wire)?;
    let (from, to) = (pair.from.as_deref(), pair.to.as_deref());
    let value = match &call {
        UnitCall::AllowNone(_, UnitInput::Json(value)) => family
            .convert_optional_reading(from, to, value)
            .map(|value| value.map_or(UnitOutput::Null, UnitOutput::Number)),
        UnitCall::Catalog => unreachable!("catalog handled above"),
        UnitCall::Convert(_, UnitInput::Json(value))
        | UnitCall::Factory(_, UnitInput::Json(value)) => family
            .convert_reading(from, to, value)
            .map(UnitOutput::Number),
        UnitCall::Convert(_, UnitInput::WideInteger(token))
        | UnitCall::Factory(_, UnitInput::WideInteger(token))
        | UnitCall::AllowNone(_, UnitInput::WideInteger(token)) => {
            let plan = family.conversion(from, to).map_err(convert_error)?;
            return wide_arithmetic(plan, token, matches!(call, UnitCall::AllowNone(..)));
        }
        UnitCall::Ratio(_) => family
            .unit_ratio(from, to)
            .map(|value| UnitOutput::Number(ConvertedReading::Float(value))),
    };
    value.map_err(convert_error)
}

/// Dispatch one validated batch operation to the production unit engine.
pub fn dispatch(op: &str, args: &str) -> UnitResult {
    dispatch_with(op, args, production)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve;
    use serde_json::{json, to_value};

    #[test]
    fn the_wire_preserves_wide_integers_and_whole_floats_in_one_stream() {
        let input = concat!(
            r#"{"request_id":"opaque/09","op":"units.convert","args":{"converter":"AreaConverter","from":"m²","to":"m²","value":9007199254740993}}"#,
            "\n",
            r#"{"request_id":"opaque/01","op":"units.convert","args":{"converter":"AreaConverter","from":"m²","to":"m²","value":1.0}}"#,
            "\n",
        );
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            concat!(
                r#"{"request_id":"opaque/09","result":{"ok":9007199254740993}}"#,
                "\n",
                r#"{"request_id":"opaque/01","result":{"ok":1.0}}"#,
                "\n",
            )
        );
    }

    fn dispatch(op: &str, args: &Value) -> UnitResult {
        super::dispatch(op, &args.to_string())
    }

    fn pair(converter: &str, from: Option<&str>, to: Option<&str>) -> UnitPair {
        UnitPair {
            converter: converter.into(),
            from: from.map(str::to_owned),
            to: to.map(str::to_owned),
        }
    }

    fn through_engine(
        op: &str,
        args: &Value,
        expected: UnitCall,
        response: Result<UnitOutput, UnitError>,
    ) -> UnitResult {
        let mut observed = None;
        let result = dispatch_with(op, &args.to_string(), |call| {
            observed = Some(call);
            response
        });
        assert_eq!(observed, Some(expected), "{op}: engine call");
        result
    }

    #[test]
    fn beaufort_exponentiation_overflow_is_not_a_successful_infinite_reading() {
        let args =
            json!({"converter":"SpeedConverter", "from":"Beaufort", "to":"m/s", "value":1e206});
        for op in ["units.convert", "units.factory", "units.allow_none"] {
            let outcome = to_value(dispatch(op, &args)).unwrap();
            assert_eq!(outcome["error"]["code"], "OverflowError", "{op}: {outcome}");
            assert_eq!(
                outcome["error"]["detail"],
                "Beaufort exponentiation overflowed"
            );
        }
    }

    #[test]
    fn speed_to_beaufort_squaring_also_reports_exponentiation_overflow() {
        let args =
            json!({"converter":"SpeedConverter", "from":"m/s", "to":"Beaufort", "value":1e155});
        for op in ["units.convert", "units.factory", "units.allow_none"] {
            let outcome = to_value(dispatch(op, &args)).unwrap();
            assert_eq!(outcome["error"]["code"], "OverflowError", "{op}: {outcome}");
            assert_eq!(
                outcome["error"]["detail"],
                "Beaufort exponentiation overflowed"
            );
        }
    }

    #[test]
    fn an_infinite_final_scaling_result_is_not_a_beaufort_exponentiation_error() {
        let args =
            json!({"converter":"SpeedConverter", "from":"Beaufort", "to":"in/d", "value":1e205});
        for op in ["units.convert", "units.factory", "units.allow_none"] {
            assert_eq!(
                to_value(dispatch(op, &args)).unwrap(),
                json!({"ok":{"$float":"Infinity"}}),
                "{op}"
            );
        }
    }

    #[test]
    fn negative_beaufort_conversion_reports_type_error_but_identity_preserves_value() {
        let ops = ["units.convert", "units.factory", "units.allow_none"];
        let identity =
            json!({"converter":"SpeedConverter", "from":"Beaufort", "to":"Beaufort", "value":-1.0});
        for op in ops {
            assert_eq!(
                to_value(dispatch(op, &identity)).unwrap(),
                json!({"ok":-1.0}),
                "{op}"
            );
        }

        let conversion =
            json!({"converter":"SpeedConverter", "from":"Beaufort", "to":"m/s", "value":-1.0});
        let expected = json!({"error":{
            "code":"TypeError",
            "detail":ConversionError::InvalidBeaufort.to_string(),
        }});
        assert_eq!(
            ops.map(|op| (op, to_value(dispatch(op, &conversion)).unwrap())),
            ops.map(|op| (op, expected.clone())),
        );
    }

    #[test]
    fn catalog_bootstrap_emits_the_engines_named_members_and_null_unit() {
        let result = through_engine(
            "units.catalog",
            &json!({}),
            UnitCall::Catalog,
            // Synthetic metadata exposes a catalog copied from upstream in the adapter.
            Ok(UnitOutput::Catalog(Catalog {
                enums: BTreeMap::from([(
                    "UnitOfRatio".into(),
                    BTreeMap::from([("PERCENTAGE".into(), "sentinel %".into())]),
                )]),
                converters: BTreeMap::from([(
                    "UnitlessRatioConverter".into(),
                    Converter {
                        valid_units: vec![Some("sentinel %".into()), None],
                    },
                )]),
            })),
        );
        assert_eq!(
            to_value(result).unwrap(),
            json!({"ok": {
                "enums": {"UnitOfRatio": {"PERCENTAGE": "sentinel %"}},
                "converters": {"UnitlessRatioConverter": {"valid_units": ["sentinel %", null]}}
            }})
        );
    }

    #[test]
    fn conversion_forwards_unicode_labels_and_does_not_compute_the_answer() {
        let args = json!({"converter":"AreaConverter", "from":"km²", "to":"m²", "value":1});
        let result = through_engine(
            "units.convert",
            &args,
            UnitCall::Convert(
                pair("AreaConverter", Some("km²"), Some("m²")),
                UnitInput::Json(json!(1)),
            ),
            Ok(UnitOutput::Number(ConvertedReading::Float(876.5))),
        );
        assert_eq!(to_value(result).unwrap(), json!({"ok": 876.5}));
    }

    #[test]
    fn ratio_takes_no_reading_and_keeps_the_dimensionless_label() {
        let args = json!({"converter":"UnitlessRatioConverter", "from":"%", "to":null});
        let result = through_engine(
            "units.ratio",
            &args,
            UnitCall::Ratio(pair("UnitlessRatioConverter", Some("%"), None)),
            Ok(UnitOutput::Number(ConvertedReading::Float(17.25))),
        );
        assert_eq!(to_value(result).unwrap(), json!({"ok": 17.25}));
    }

    #[test]
    fn factory_invocation_retains_its_operation_and_does_not_shortcut_identity() {
        let args = json!({"converter":"AreaConverter", "from":"m²", "to":"m²", "value":2});
        let result = through_engine(
            "units.factory",
            &args,
            UnitCall::Factory(
                pair("AreaConverter", Some("m²"), Some("m²")),
                UnitInput::Json(json!(2)),
            ),
            Ok(UnitOutput::Number(ConvertedReading::Float(3.0))),
        );
        assert_eq!(to_value(result).unwrap(), json!({"ok": 3.0}));
    }

    #[test]
    fn optional_conversion_delegates_missing_and_zero_readings() {
        let mut args = json!({"converter":"EnergyDistanceConverter", "from":"km/kWh", "to":"kWh/100km", "value":null});
        for (reading, engine_value, reply) in [
            (
                Value::Null,
                UnitOutput::Number(ConvertedReading::Float(7.0)),
                json!({"ok": 7.0}),
            ),
            (json!(0), UnitOutput::Null, json!({"ok": null})),
            (
                json!(25),
                UnitOutput::Number(ConvertedReading::Float(0.0)),
                json!({"ok": 0.0}),
            ),
        ] {
            args["value"] = reading.clone();
            let result = through_engine(
                "units.allow_none",
                &args,
                UnitCall::AllowNone(
                    pair("EnergyDistanceConverter", Some("km/kWh"), Some("kWh/100km")),
                    UnitInput::Json(reading),
                ),
                Ok(engine_value),
            );
            assert_eq!(to_value(result).unwrap(), reply);
        }
    }

    #[test]
    fn information_identity_replies_with_the_original_integer_and_float() {
        for value in [
            json!(9_007_199_254_740_993_u64),
            json!(-9_007_199_254_740_993_i64),
            json!(i64::MIN),
            json!(u64::MAX),
            json!(1.25),
            json!(-0.0),
        ] {
            let args =
                json!({"converter":"InformationConverter", "from":"B", "to":"B", "value":value});
            for op in ["units.convert", "units.factory", "units.allow_none"] {
                let reply = to_value(dispatch(op, &args)).unwrap();
                assert_eq!(reply, json!({"ok":value}), "{op}");
                if value
                    .as_f64()
                    .is_some_and(|value| value == 0.0 && value.is_sign_negative())
                {
                    assert!(reply["ok"].as_f64().unwrap().is_sign_negative(), "{op}");
                }
            }
        }
    }

    #[test]
    fn invalid_units_reach_the_engine_and_keep_its_error_detail() {
        let args = json!({"converter":"AreaConverter", "from":"bob", "to":"m²", "value":5});
        let result = through_engine(
            "units.convert",
            &args,
            UnitCall::Convert(
                pair("AreaConverter", Some("bob"), Some("m²")),
                UnitInput::Json(json!(5)),
            ),
            Err(UnitError {
                code: "HomeAssistantError",
                detail: "bob is not a recognized area unit (engine sentinel)".into(),
            }),
        );
        assert_eq!(
            to_value(result).unwrap(),
            json!({"error":{"code":"HomeAssistantError", "detail":"bob is not a recognized area unit (engine sentinel)"}})
        );
    }

    #[test]
    fn each_reading_operation_forwards_the_original_string_and_uses_the_engine_error() {
        let args = json!({"converter":"AreaConverter", "from":"m²", "to":"km²", "value":"a"});
        let pair = || pair("AreaConverter", Some("m²"), Some("km²"));
        for (op, expected) in [
            (
                "units.convert",
                UnitCall::Convert(pair(), UnitInput::Json(json!("a"))),
            ),
            (
                "units.factory",
                UnitCall::Factory(pair(), UnitInput::Json(json!("a"))),
            ),
            (
                "units.allow_none",
                UnitCall::AllowNone(pair(), UnitInput::Json(json!("a"))),
            ),
        ] {
            let result = through_engine(
                op,
                &args,
                expected,
                Err(UnitError {
                    code: "HomeAssistantError",
                    detail: "engine chose this error before checking the reading".into(),
                }),
            );
            assert_eq!(
                to_value(result).unwrap(),
                json!({"error":{"code":"HomeAssistantError","detail":"engine chose this error before checking the reading"}}),
                "{op}"
            );
        }
    }

    #[test]
    fn direct_conversion_forwards_other_json_values_without_coercion() {
        for reading in [
            Value::Null,
            json!(true),
            json!(["a"]),
            json!({"reading":"a"}),
            json!(9_007_199_254_740_993_u64),
        ] {
            let args =
                json!({"converter":"AreaConverter", "from":"m²", "to":"km²", "value":reading});
            let result = through_engine(
                "units.convert",
                &args,
                UnitCall::Convert(
                    pair("AreaConverter", Some("m²"), Some("km²")),
                    UnitInput::Json(reading),
                ),
                Ok(UnitOutput::Number(ConvertedReading::Float(643.5))),
            );
            assert_eq!(to_value(result).unwrap(), json!({"ok":643.5}));
        }
    }

    #[test]
    fn malformed_requests_never_reach_the_engine() {
        for (op, args) in [
            ("units.catalog", json!({"converter":"AreaConverter"})),
            ("units.unknown", json!({})),
            (
                "units.ratio",
                json!({"converter":"AreaConverter", "from":"m²", "to":"km²", "value":null}),
            ),
            (
                "units.ratio",
                json!({"converter":"AreaConverter", "from":"m²"}),
            ),
            (
                "units.allow_none",
                json!({"converter":"AreaConverter", "from":null, "to":null}),
            ),
            (
                "units.convert",
                json!({"converter":"AreaConverter", "from":23, "to":"m²", "value":1}),
            ),
            (
                "units.convert",
                json!({"converter":"AreaConverter", "from":"km²", "to":"m²"}),
            ),
        ] {
            let result = dispatch_with(op, &args.to_string(), |_| {
                panic!("malformed input reached the engine")
            });
            let wire = to_value(result).unwrap();
            assert!(wire["error"]["code"].is_string(), "{op}: {wire}");
            assert!(wire["error"]["detail"].is_string(), "{op}: {wire}");
            assert_eq!(wire.as_object().unwrap().len(), 1);
        }
    }

    #[test]
    fn nonfinite_engine_results_use_only_the_reviewed_float_markers() {
        let args = json!({"converter":"AreaConverter", "from":"km²", "to":"m²", "value":1});
        for (value, tag) in [
            (f64::NAN, "NaN"),
            (f64::INFINITY, "Infinity"),
            (f64::NEG_INFINITY, "-Infinity"),
        ] {
            let result = through_engine(
                "units.convert",
                &args,
                UnitCall::Convert(
                    pair("AreaConverter", Some("km²"), Some("m²")),
                    UnitInput::Json(json!(1)),
                ),
                Ok(UnitOutput::Number(ConvertedReading::Float(value))),
            );
            assert_eq!(to_value(result).unwrap(), json!({"ok": {"$float": tag}}));
        }
    }
}
