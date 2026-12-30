//! Trusted adapter for the batch template validator operation.

use ha_core::template_validation::{execute, Outcome, Request, RequestError};
use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TemplateResult {
    Ok(Outcome),
    Error(BindingError),
}

#[derive(Debug, Serialize)]
pub struct BindingError {
    pub code: &'static str,
    pub detail: String,
}

impl BindingError {
    fn new(error: impl ToString) -> Self {
        Self {
            code: "BindingError",
            detail: error.to_string(),
        }
    }
}

pub fn dispatch_with(
    args: &str,
    engine: impl FnOnce(Request) -> Result<Outcome, RequestError>,
) -> TemplateResult {
    let request = match serde_json::from_str(args) {
        Ok(request) => request,
        Err(error) => return TemplateResult::Error(BindingError::new(error)),
    };
    match engine(request) {
        Ok(outcome) => TemplateResult::Ok(outcome),
        Err(error) => TemplateResult::Error(BindingError::new(error)),
    }
}

/// Dispatch one template request to the production validator.
pub fn dispatch(op: &str, args: &str) -> TemplateResult {
    if op != "template.validate" {
        return TemplateResult::Error(BindingError::new(format!(
            "unsupported template operation: {op}"
        )));
    }
    dispatch_with(args, execute)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve;
    use ha_core::template_validation::Output;
    use serde_json::{json, to_value, Value};

    #[test]
    fn the_wire_keeps_the_exact_template_integer_and_rejects_another_suite() {
        let args = r#"{"op":"validate","target":{"kind":"preview","name":"Test","attribute":"state"},"validator":{"kind":"number","return_type":"int","bounds":{"kind":"maximum","max":"18446744073709551617"}},"input":{"value":{"kind":"int","value":"18446744073709551617"},"display":"18446744073709551617"}}"#;
        let input = format!(
            "{{\"request_id\":\"opaque/09\",\"op\":\"units.convert\",\"args\":{args}}}\n\
             {{\"request_id\":\"opaque/02\",\"op\":\"template.validate\",\"args\":{args}}}\n"
        );
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            concat!(
                r#"{"request_id":"opaque/09","result":{"error":{"code":"BindingError","detail":"unsupported template operation: units.convert"}}}"#,
                "\n",
                r#"{"request_id":"opaque/02","result":{"ok":{"result":{"kind":"int","value":"18446744073709551617"},"diagnostic":null}}}"#,
                "\n",
            )
        );
    }

    #[test]
    fn a_duplicate_template_argument_returns_binding_error_without_an_ok() {
        let input = concat!(
            r#"{"request_id":"opaque/03","op":"template.validate","args":{"op":"identifier","op":"identifier","kind":"repair","platform":"sensor","section_unique_id":"floor","config":{"unique_id":"room"}}}"#,
            "\n",
        );
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output).unwrap();
        let reply: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(reply["request_id"], json!("opaque/03"));
        assert_eq!(reply["result"]["error"]["code"], "BindingError");
        assert!(reply["result"]["error"]["detail"]
            .as_str()
            .unwrap()
            .contains("duplicate field"));
        assert!(reply["result"].get("ok").is_none());
    }

    fn validate(validator: Value, input: Value) -> Value {
        json!({
            "op": "validate",
            "target": {"kind":"assigned","entity_id":"test.test","attribute":"state"},
            "validator": validator,
            "input": input,
        })
    }

    fn through_engine(args: &Value, response: Result<Outcome, RequestError>) -> (Value, Value) {
        let mut observed = None;
        let result = dispatch_with(&args.to_string(), |request| {
            observed = Some(to_value(request).unwrap());
            response
        });
        (
            observed.expect("missing production request"),
            to_value(result).unwrap(),
        )
    }

    #[test]
    fn large_integer_requests_and_results_never_use_a_json_number() {
        let integer = format!("1{}", "0".repeat(400));
        let sentinel = format!("7{}", "9".repeat(400));
        let args = validate(
            json!({"kind":"number", "return_type":"int"}),
            json!({"value":{"kind":"int","value":integer},"display":integer}),
        );
        let (request, result) = through_engine(
            &args,
            Ok(Outcome {
                result: Output::Int(sentinel.clone()),
                diagnostic: None,
            }),
        );
        assert_eq!(request["input"], args["input"]);
        assert_eq!(request["target"], args["target"]);
        assert_eq!(request["validator"]["return_type"], "int");
        assert_eq!(
            result,
            json!({"ok":{"result":{"kind":"int","value":sentinel},"diagnostic":null}})
        );
    }

    #[test]
    fn membership_preserves_order_identity_tokens_and_the_original_input_marker() {
        let input =
            json!({"value":{"kind":"float","value":"nan"},"display":"nan","object_id":"two"});
        let another =
            json!({"value":{"kind":"float","value":"nan"},"display":"nan","object_id":"one"});
        let args = validate(
            json!({"kind":"item_in_list", "items":[another, input.clone()], "items_attribute":"source"}),
            input,
        );
        let (request, result) = through_engine(
            &args,
            Ok(Outcome {
                result: Output::Input,
                diagnostic: None,
            }),
        );
        assert_eq!(request["validator"]["items"], args["validator"]["items"]);
        assert_eq!(request["validator"]["items_attribute"], "source");
        assert_eq!(request["input"], args["input"]);
        assert_eq!(
            result,
            json!({"ok":{"result":{"kind":"input"},"diagnostic":null}})
        );
    }

    #[test]
    fn invalid_template_values_keep_rusts_null_and_exact_diagnostic_inside_ok() {
        let args = validate(
            json!({"kind":"number", "return_type":"float"}),
            json!({"value":{"kind":"float","value":"nan"},"display":"nan"}),
        );
        let detail = "Rust diagnostic sentinel: nan\n  retain punctuation!";
        let (request, result) = through_engine(
            &args,
            Ok(Outcome {
                result: Output::Null,
                diagnostic: Some(detail.into()),
            }),
        );
        assert_eq!(request["input"]["value"]["value"], "nan");
        assert_eq!(
            result,
            json!({"ok":{"result":{"kind":"null"},"diagnostic":detail}})
        );
    }

    #[test]
    fn repair_identifier_fields_and_engine_selected_result_pass_through() {
        let args = json!({
            "op":"identifier", "kind":"repair", "platform":"sensor",
            "config":{"template_name":"Kitchen","default_entity_id":"sensor.kitchen","unique_id":"kitchen"},
            "section_unique_id":"first_floor"
        });
        let (request, result) = through_engine(
            &args,
            Ok(Outcome {
                result: Output::String("engine-selected identifier".into()),
                diagnostic: None,
            }),
        );
        assert_eq!(request, args);
        assert_eq!(
            result,
            json!({"ok":{"result":{"kind":"string","value":"engine-selected identifier"},"diagnostic":null}})
        );
    }

    #[test]
    fn malformed_request_never_reaches_the_engine_or_becomes_a_null_outcome() {
        for args in [
            json!({"op":"unknown"}),
            validate(
                json!({"kind":"number","return_type":"int"}),
                json!({"value":{"kind":"int","value":12},"display":"12"}),
            ),
        ] {
            let result = dispatch_with(&args.to_string(), |_| {
                panic!("malformed request reached production")
            });
            let wire = to_value(result).unwrap();
            assert_eq!(wire.as_object().unwrap().len(), 1);
            assert_eq!(wire["error"]["code"], "BindingError");
            assert!(wire["error"]["detail"]
                .as_str()
                .is_some_and(|s| !s.is_empty()));
        }
    }

    #[test]
    fn production_request_failure_stays_a_binding_error() {
        let args = validate(
            json!({"kind":"number", "return_type":"int"}),
            json!({"value":{"kind":"int","value":"17"},"display":"17"}),
        );
        let detail = "engine request error sentinel";
        let error = RequestError::Invalid(detail.into());
        let message = error.to_string();
        let (_, result) = through_engine(&args, Err(error));
        assert_eq!(
            result,
            json!({"error":{"code":"BindingError","detail":message}})
        );
    }

    #[test]
    fn float_limits_require_tags_and_compare_the_exact_endpoint() {
        let mut bare_outcomes = Vec::new();
        for (side, key, bound, input, expected) in [
            (
                "maximum",
                "max",
                "0.9999999999999999",
                "1.0",
                json!({"kind":"null"}),
            ),
            (
                "minimum",
                "min",
                "0.9999999999999999",
                "0.9999999999999999",
                json!({"kind":"float","value":"0.9999999999999999"}),
            ),
            (
                "maximum",
                "max",
                "12.5",
                "12.5",
                json!({"kind":"float","value":"12.5"}),
            ),
        ] {
            let args = validate(
                json!({"kind":"number","return_type":"float",
                       "bounds":{"kind":side,(key):{"float":bound}}}),
                json!({"value":{"kind":"float","value":input},"display":input}),
            )
            .to_string();
            let tagged = to_value(dispatch("template.validate", &args)).unwrap();
            assert_eq!(tagged["ok"]["result"], expected, "{side} {bound}");

            let bare = args.replace(&format!(r#"{{"float":"{bound}"}}"#), bound);
            assert_ne!(bare, args);
            bare_outcomes.push(to_value(dispatch("template.validate", &bare)).unwrap());
        }
        assert!(
            bare_outcomes.iter().all(|outcome| {
                outcome["error"]["code"] == "BindingError" && outcome.get("ok").is_none()
            }),
            "{bare_outcomes:#?}"
        );
    }
}
