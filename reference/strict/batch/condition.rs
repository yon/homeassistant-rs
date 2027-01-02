//! Scratch adapter for the four checked draft schemas.

use ha_automation::condition::config::{normalize, ConfigError, Normalized, Schema};
use ha_core::draft_input::DraftInput;
use ha_script::action::config::{normalize_script, NormalizedScript};
use serde::{Deserialize, Serialize};
use serde_json::{json, value::RawValue, Value};

#[derive(Serialize)]
#[serde(untagged)]
pub enum Reply<T> {
    Ok { ok: T },
    Error { error: Value },
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum Checked {
    Condition(Normalized),
    Script(NormalizedScript),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args<'a> {
    schema: Route,
    #[serde(borrow)]
    input: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(try_from = "String")]
enum Route {
    Condition(Schema),
    Script,
}

impl TryFrom<String> for Route {
    type Error = String;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        match name.as_str() {
            "condition" => Ok(Self::Condition(Schema::Condition)),
            "conditions" => Ok(Self::Condition(Schema::Conditions)),
            "condition_action" => Ok(Self::Condition(Schema::ConditionAction)),
            "script" => Ok(Self::Script),
            _ => Err(format!("unknown condition schema: {name}")),
        }
    }
}

pub fn dispatch(op: &str, args: &str) -> Reply<Checked> {
    dispatch_with(
        op,
        args,
        |schema, input| normalize(schema, input).map(Checked::Condition),
        |input| normalize_script(input).map(Checked::Script),
    )
}

fn dispatch_with<T>(
    op: &str,
    args: &str,
    condition: impl FnOnce(Schema, &DraftInput) -> Result<T, ConfigError>,
    script: impl FnOnce(&DraftInput) -> Result<T, ConfigError>,
) -> Reply<T> {
    if op != "condition.normalize" {
        return binding_error(format!("unknown condition operation: {op}"));
    }
    // Serde's derived struct decoder also accepts positional arrays.
    if !args.trim_start().starts_with('{') {
        return binding_error("condition args must be an object");
    }
    let Args { schema, input } = match serde_json::from_str(args) {
        Ok(args) => args,
        Err(error) => return binding_error(error.to_string()),
    };
    let input = match DraftInput::from_json(input.get()) {
        Ok(input) => input,
        Err(error) => return binding_error(error.to_string()),
    };
    let result = match schema {
        Route::Condition(schema) => condition(schema, &input),
        Route::Script => script(&input),
    };
    match result {
        Ok(ok) => Reply::Ok { ok },
        Err(ConfigError::Invalid(issues)) => Reply::Error {
            error: json!({
                "code": "ValidationError", "errors": issues
            }),
        },
        Err(ConfigError::Unsupported { path, feature }) => Reply::Error {
            error: json!({
                "code": "Unsupported", "path": path, "feature": feature,
            }),
        },
        Err(ConfigError::PartialInvalid {
            issues,
            unsupported,
        }) => Reply::Error {
            error: json!({
                "code": "IncompleteValidation",
                "errors": issues,
                "unsupported": unsupported,
            }),
        },
    }
}

fn binding_error<T>(detail: impl Into<String>) -> Reply<T> {
    Reply::Error {
        error: json!({"code": "BindingError", "detail": detail.into()}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ha_automation::condition::config::{Issue, IssueCode, PathPart, UnsupportedReason};
    use serde_json::json;

    fn dispatch_with(
        op: &str,
        args: &Value,
        condition: impl FnOnce(Schema, &Value) -> Result<Value, ConfigError>,
        script: impl FnOnce(&Value) -> Result<Value, ConfigError>,
    ) -> Value {
        serde_json::to_value(super::dispatch_with(
            op,
            &args.to_string(),
            |schema, input| condition(schema, &serde_json::to_value(input).unwrap()),
            |input| script(&serde_json::to_value(input).unwrap()),
        ))
        .unwrap()
    }

    const OP: &str = "condition.normalize";

    #[test]
    fn each_automation_schema_preserves_its_input_and_production_result() {
        for (wire, schema) in [
            ("condition", Schema::Condition),
            ("conditions", Schema::Conditions),
            ("condition_action", Schema::ConditionAction),
        ] {
            let request = json!({"not": {"condition": "light.is_on", "option": ["é", null]}});
            let canonical = json!({
                "value": {"enabled": "{{ 1 }}"},
                "templates": [{"path": ["enabled"], "source": "{{ 1 }}"}]
            });
            let result = dispatch_with(
                OP,
                &json!({"schema": wire, "input": request}),
                |selected, input| {
                    assert_eq!((selected, input), (schema, &request));
                    Ok(canonical.clone())
                },
                |_| panic!("automation schema reached the script endpoint"),
            );
            assert_eq!(result, json!({"ok": canonical}), "{wire}");
        }
    }

    #[test]
    fn script_uses_separate_production_endpoint_and_forwards_the_action_collision() {
        let request = json!([{"delay": 1, "or": []}]);
        let result = dispatch_with(
            OP,
            &json!({"schema": "script", "input": request}),
            |_, _| panic!("script reached an automation schema"),
            |input| {
                assert_eq!(input, &request);
                Err(ConfigError::Invalid(vec![Issue {
                    path: vec![PathPart::Index(0), PathPart::Key("or".into())],
                    message: "not a valid option".into(),
                    code: Some(IssueCode::ExtraKeysNotAllowed),
                }]))
            },
        );
        assert_eq!(
            result,
            json!({"error": {"code": "ValidationError", "errors": [
                {"path": [0, "or"], "message": "not a valid option", "code": "extra_keys_not_allowed"}
            ]}})
        );
    }

    #[test]
    fn validation_keeps_all_issues_and_null_codes_at_original_paths() {
        let result = dispatch_with(
            OP,
            &json!({"schema": "conditions", "input": [{}]}),
            |_, _| {
                Err(ConfigError::Invalid(vec![
                    Issue {
                        path: vec![
                            PathPart::Index(0),
                            PathPart::Key("not".into()),
                            PathPart::Key("state".into()),
                        ],
                        message: "required key not provided".into(),
                        code: Some(IssueCode::Required),
                    },
                    Issue {
                        path: vec![PathPart::Index(0), PathPart::Key("enabled".into())],
                        message: "Expected a boolean".into(),
                        code: None,
                    },
                ]))
            },
            |_| unreachable!(),
        );
        assert_eq!(
            result,
            json!({"error": {"code": "ValidationError", "errors": [
                {"path": [0, "not", "state"], "message": "required key not provided", "code": "required"},
                {"path": [0, "enabled"], "message": "Expected a boolean", "code": null}
            ]}})
        );
    }

    #[test]
    fn unsupported_parser_behavior_remains_distinct_from_validation() {
        let result = dispatch_with(
            OP,
            &json!({"schema": "condition", "input": {"enabled": "{{ 1 }}"}}),
            |_, _| {
                Err(ConfigError::Unsupported {
                    path: vec![PathPart::Key("enabled".into())],
                    feature: "template syntax".into(),
                })
            },
            |_| unreachable!(),
        );
        assert_eq!(
            result,
            json!({"error": {
                "code": "Unsupported", "path": ["enabled"], "feature": "template syntax"
            }})
        );
    }

    #[test]
    fn partial_validation_keeps_both_facts_in_a_distinct_error_reply() {
        let result = dispatch_with(
            OP,
            &json!({"schema": "condition", "input": {}}),
            |_, _| {
                Err(ConfigError::PartialInvalid {
                    issues: vec![Issue {
                        path: vec![PathPart::Key("or".into())],
                        message: "not a valid option".into(),
                        code: Some(IssueCode::ExtraKeysNotAllowed),
                    }],
                    unsupported: UnsupportedReason {
                        path: vec![PathPart::Key("and".into()), PathPart::Index(0)],
                        feature: "numeric_state condition outside draft validation".into(),
                    },
                })
            },
            |_| unreachable!(),
        );
        assert_eq!(
            result,
            json!({"error": {
                "code": "IncompleteValidation",
                "errors": [
                    {"path": ["or"], "message": "not a valid option", "code": "extra_keys_not_allowed"}
                ],
                "unsupported": {
                    "path": ["and", 0], "feature": "numeric_state condition outside draft validation"
                }
            }})
        );
    }

    #[test]
    fn malformed_wire_never_reaches_production() {
        for (op, args) in [
            (
                "condition.unknown",
                json!({"schema": "condition", "input": null}),
            ),
            (OP, json!(["condition", null])),
            (OP, json!({"schema": "Condition", "input": null})),
            (OP, json!({"schema": 1, "input": null})),
            (OP, json!({"schema": "condition"})),
            (
                OP,
                json!({"schema": "condition", "input": null, "extra": 1}),
            ),
        ] {
            let result = dispatch_with(
                op,
                &args,
                |_, _| panic!("malformed wire reached automation"),
                |_| panic!("malformed wire reached script"),
            );
            assert_eq!(result["error"]["code"], "BindingError", "{op}: {args}");
            assert!(result["error"]["detail"]
                .as_str()
                .is_some_and(|s| !s.is_empty()));
            assert!(result.get("ok").is_none());
        }
    }

    #[test]
    fn explicit_null_reaches_the_real_production_decision() {
        let result =
            serde_json::to_value(dispatch(OP, r#"{"schema":"condition","input":null}"#)).unwrap();
        assert_eq!(result["error"]["code"], "ValidationError");
        assert!(!result["error"]["errors"].as_array().unwrap().is_empty());
    }

    fn through_shared_entry(args: &str) -> Value {
        let request = format!(r#"{{"request_id":"condition-envelope","op":"{OP}","args":{args}}}"#);
        let mut output = Vec::new();
        crate::serve(request.as_bytes(), &mut output).unwrap();
        let reply: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(reply["request_id"], "condition-envelope");
        reply["result"].clone()
    }

    #[test]
    fn shared_entry_rejects_duplicate_condition_schema() {
        let result =
            through_shared_entry(r#"{"schema":"invalid","schema":"condition","input":null}"#);
        assert_eq!(result["error"]["code"], "BindingError");
        assert!(result.get("ok").is_none());
    }

    #[test]
    fn shared_entry_rejects_duplicate_condition_input() {
        let result = through_shared_entry(r#"{"schema":"conditions","input":null,"input":[]}"#);
        assert_eq!(result["error"]["code"], "BindingError");
        assert!(result.get("ok").is_none());
    }

    #[test]
    fn shared_entry_preserves_validation_for_one_schema_and_input() {
        let result = through_shared_entry(r#"{"schema":"condition","input":null}"#);
        assert_eq!(result["error"]["code"], "ValidationError");
        assert!(!result["error"]["errors"].as_array().unwrap().is_empty());
    }

    #[test]
    fn shared_entry_accepts_one_schema_and_input() {
        let result = through_shared_entry(r#"{"schema":"conditions","input":[]}"#);
        assert_eq!(result, json!({"ok": {"value": [], "templates": []}}));
    }
}
