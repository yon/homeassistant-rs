//! Transport checked scaling requests to the production range API.

use ha_core::scaling::{RangeMap, ScalingError, StateRange};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, PartialEq)]
pub enum Request {
    States([f64; 2]),
    IntStates([f64; 2]),
    Scale {
        source: [f64; 2],
        target: [f64; 2],
        value: f64,
    },
    ScaleToInt {
        source: [f64; 2],
        target: [f64; 2],
        value: f64,
    },
}

#[derive(Debug)]
pub enum Output {
    Int(i64),
    Float(f64),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CountArgs {
    source: [String; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MapArgs {
    source: [String; 2],
    target: [String; 2],
    value: String,
}

#[derive(Clone, Copy)]
enum ReplyKind {
    Int,
    Float,
    ExactIntCount,
}

fn integer_text(text: &str) -> bool {
    !text.contains(['.', 'e', 'E'])
}

// Input integers must be exactly represented; mapping arithmetic belongs to ha-core.
fn number(text: &str) -> Result<f64, String> {
    if text.trim() != text || serde_json::from_str::<serde_json::Number>(text).is_err() {
        return Err("invalid scaling number".into());
    }
    let value = text.parse::<f64>().map_err(|_| "invalid scaling number")?;
    if !value.is_finite() {
        return Err("nonfinite scaling number".into());
    }
    if integer_text(text) && (value.abs() >= 2_f64.powi(53) || value.to_string() != text) {
        return Err("integer input is not exactly represented".into());
    }
    Ok(value)
}

fn endpoints([low, high]: &[String; 2]) -> Result<[f64; 2], String> {
    Ok([number(low)?, number(high)?])
}

fn decode(operation: &str, args: &str) -> Result<(Request, ReplyKind), String> {
    match operation {
        "scaling.states" | "scaling.int_states" => {
            let args: CountArgs = serde_json::from_str(args).map_err(|error| error.to_string())?;
            let source = endpoints(&args.source)?;
            if operation == "scaling.int_states" {
                Ok((Request::IntStates(source), ReplyKind::Int))
            } else {
                let kind = if args.source.iter().all(|text| integer_text(text)) {
                    ReplyKind::ExactIntCount
                } else {
                    ReplyKind::Float
                };
                Ok((Request::States(source), kind))
            }
        }
        "scaling.scale" | "scaling.scale_to_int" => {
            let args: MapArgs = serde_json::from_str(args).map_err(|error| error.to_string())?;
            let source = endpoints(&args.source)?;
            let target = endpoints(&args.target)?;
            let value = number(&args.value)?;
            if operation == "scaling.scale" {
                Ok((
                    Request::Scale {
                        source,
                        target,
                        value,
                    },
                    ReplyKind::Float,
                ))
            } else {
                Ok((
                    Request::ScaleToInt {
                        source,
                        target,
                        value,
                    },
                    ReplyKind::Int,
                ))
            }
        }
        _ => Err("unknown scaling operation".into()),
    }
}

fn encode(output: Output, kind: ReplyKind) -> Result<Value, String> {
    let (tag, text) = match (output, kind) {
        (Output::Int(value), ReplyKind::Int) => ("int", value.to_string()),
        (Output::Float(value), ReplyKind::Float) if value.is_finite() => {
            ("float", format!("{value:?}"))
        }
        // Python's inclusive count keeps an integer representation when both endpoints are integers.
        // Render the production result losslessly or fail; never truncate or use int_states here.
        (Output::Float(value), ReplyKind::ExactIntCount)
            if value.is_finite() && value.fract() == 0.0 && value.abs() < 2_f64.powi(53) =>
        {
            (
                "int",
                if value == 0.0 {
                    "0".to_owned()
                } else {
                    format!("{value:.0}")
                },
            )
        }
        _ => return Err("scaling reply has the wrong numeric representation".into()),
    };
    Ok(json!({"ok":{"kind":tag,"value":text}}))
}

fn dispatch_raw_with(
    operation: &str,
    args: &str,
    engine: impl FnOnce(Request) -> Result<Output, String>,
) -> Value {
    decode(operation, args)
        .and_then(|(request, kind)| encode(engine(request)?, kind))
        .unwrap_or_else(|detail| json!({"error":{"code":"BindingError","detail":detail}}))
}

#[cfg(test)]
fn dispatch_with(
    operation: &str,
    args: &Value,
    engine: impl FnOnce(Request) -> Result<Output, String>,
) -> Value {
    dispatch_raw_with(operation, &args.to_string(), engine)
}

fn production(request: Request) -> Result<Output, ScalingError> {
    let range = |[low, high]: [f64; 2]| StateRange::new(low, high);
    let map = |source, target| RangeMap::new(range(source)?, range(target)?);
    match request {
        Request::IntStates(source) => range(source)?.int_states().map(Output::Int),
        Request::Scale {
            source,
            target,
            value,
        } => map(source, target)?.scale(value).map(Output::Float),
        Request::ScaleToInt {
            source,
            target,
            value,
        } => map(source, target)?.scale_to_int(value).map(Output::Int),
        Request::States(source) => Ok(Output::Float(range(source)?.states())),
    }
}

pub fn dispatch(operation: &str, args: &str) -> Value {
    dispatch_raw_with(operation, args, |request| {
        production(request).map_err(|error| error.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve;
    use serde_json::json;

    #[test]
    fn scaling_preserves_the_opaque_id_and_rejects_ambiguous_or_invalid_ranges() {
        let input = concat!(
            r#"{"request_id":"opaque/05","op":"scaling.states","args":{"source":["1","10"]}}"#,
            "\n",
            r#"{"request_id":"opaque/06","op":"scaling.states","args":{"source":["1","4"],"source":["1","10"]}}"#,
            "\n",
            r#"{"request_id":"opaque/07","op":"scaling.scale","args":{"source":["1","0"],"target":["1","100"],"value":"2"}}"#,
            "\n",
        );
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output).unwrap();
        let rows: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            rows[0],
            json!({"request_id":"opaque/05","result":{"ok":{"kind":"int","value":"10"}}})
        );
        for (row, (id, detail)) in rows[1..]
            .iter()
            .zip([("opaque/06", "duplicate field"), ("opaque/07", "zero")])
        {
            assert_eq!(row["request_id"], id);
            assert_eq!(row["result"]["error"]["code"], "BindingError");
            assert!(row["result"]["error"]["detail"]
                .as_str()
                .unwrap()
                .contains(detail));
            assert!(row["result"].get("ok").is_none());
        }
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn int_reply_preserves_large_rust_integer_without_json_number_conversion() {
        let result = dispatch_with("scaling.int_states", &json!({"source":["1","4"]}), |req| {
            assert_eq!(req, Request::IntStates([1.0, 4.0]));
            Ok(Output::Int(9_007_199_254_740_993))
        });
        assert_eq!(
            result,
            json!({"ok":{"kind":"int","value":"9007199254740993"}})
        );
    }

    #[test]
    fn floating_reply_keeps_negative_zero_and_ordered_endpoints() {
        let result = dispatch_with(
            "scaling.scale",
            &json!({"source":["101","255"],"target":["1","100"],"value":"127"}),
            |req| {
                assert_eq!(
                    req,
                    Request::Scale {
                        source: [101.0, 255.0],
                        target: [1.0, 100.0],
                        value: 127.0
                    }
                );
                Ok(Output::Float(-0.0))
            },
        );
        assert_eq!(result["ok"]["kind"], "float");
        let number = result["ok"]["value"]
            .as_str()
            .unwrap()
            .parse::<f64>()
            .unwrap();
        assert_eq!(number.to_bits(), (-0.0_f64).to_bits());
    }

    #[test]
    fn invalid_wire_never_invokes_engine() {
        for (op, args) in [
            ("scaling.unknown", json!({"source":["1","4"]})),
            ("scaling.states", json!({"source":["1"]})),
            ("scaling.states", json!({"source":["1","NaN"]})),
            ("scaling.states", json!({"source":["1","4"],"value":"2"})),
            (
                "scaling.scale",
                json!({"source":["1","4"],"target":["1","100"]}),
            ),
        ] {
            let result = dispatch_with(op, &args, |_| panic!("unvalidated wire reached engine"));
            assert_eq!(result["error"]["code"], "BindingError");
            assert!(result.get("ok").is_none());
        }
    }

    #[test]
    fn production_range_rejection_stays_a_binding_error() {
        let result = dispatch_with(
            "scaling.scale_to_int",
            &json!({"source":["1","0"],"target":["1","100"],"value":"2"}),
            |req| {
                assert_eq!(
                    req,
                    Request::ScaleToInt {
                        source: [1.0, 0.0],
                        target: [1.0, 100.0],
                        value: 2.0
                    }
                );
                Err("zero source states".into())
            },
        );
        assert_eq!(
            result,
            json!({"error":{"code":"BindingError","detail":"zero source states"}})
        );
    }

    #[test]
    fn continuous_count_does_not_dispatch_an_integer_count() {
        let result = dispatch_with("scaling.states", &json!({"source":["0","2.5"]}), |req| {
            assert_eq!(req, Request::States([0.0, 2.5]));
            Ok(Output::Float(3.5))
        });
        assert_eq!(result, json!({"ok":{"kind":"float","value":"3.5"}}));
    }
}

#[cfg(test)]
mod count_representation {
    use super::*;
    use serde_json::json;

    #[test]
    fn whole_endpoint_count_matches_stock_integer_representation_without_an_integer_operation() {
        let result = dispatch_with("scaling.states", &json!({"source":["1","10"]}), |req| {
            assert_eq!(req, Request::States([1.0, 10.0]));
            Ok(Output::Float(10.0))
        });
        assert_eq!(result, json!({"ok":{"kind":"int","value":"10"}}));
    }

    #[test]
    fn a_fractional_count_for_integral_endpoints_is_not_silently_rounded() {
        let result = dispatch_with("scaling.states", &json!({"source":["1","10"]}), |_| {
            Ok(Output::Float(9.5))
        });
        assert_eq!(result["error"]["code"], "BindingError");
        assert!(result.get("ok").is_none());
    }
}
