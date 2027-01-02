//! Source order reaches the condition validator before any JSON projection.

use ha_automation::condition::config::{normalize, ConfigError, Schema};
use ha_core::draft_input::DraftInput;
use serde_json::json;

#[test]
fn state_draft_normalizes_entity_mapping_keys_in_source_order() {
    for (first, second) in [("light.a", "light.z"), ("light.z", "light.a")] {
        let source = format!(
            r#"{{"condition":"state","entity_id":{{"{first}":0,"{second}":0}},"state":"on"}}"#
        );
        let input = DraftInput::from_json(&source).unwrap();
        let checked = normalize(Schema::Condition, &input).unwrap();
        assert_eq!(
            checked.report_at(&[]).value["entity_id"],
            json!([first, second]),
            "{source}"
        );
    }
}

#[test]
fn logical_draft_reports_the_child_error_before_the_later_extra_key() {
    // The stock shorthand case has a bad child on the selected branch and a later extra key.
    let input = DraftInput::from_json(
        r#"[{"and":[{"condition":"state","entity_id":"light.a"}],
             "or":[{"condition":"state","entity_id":"light.a","state":"on"}]}]"#,
    )
    .unwrap();
    let error = normalize(Schema::Conditions, &input).expect_err("both inputs are invalid");
    let ConfigError::Invalid(issues) = error else {
        panic!("expected both source diagnostics, got {error}");
    };
    assert_eq!(
        json!(issues),
        json!([
            {"path":[0,"and",0,"state"],"message":"required key not provided","code":"required"},
            {"path":[0,"or"],"message":"not a valid option","code":"extra_keys_not_allowed"}
        ])
    );
}
