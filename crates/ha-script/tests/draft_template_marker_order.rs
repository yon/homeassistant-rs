//! Pinned stock reports template paths and sources in projection order.

use ha_automation::condition::config::{normalize, Schema};
use ha_core::draft_input::DraftInput;
use ha_script::action::config::normalize_script;
use serde_json::{json, Value};

use Route::{Condition, ConditionAction, Script};

enum Route {
    Condition,
    ConditionAction,
    Script,
}

fn assert_markers(route: Route, source: &str, expected: Value) {
    // Read the original JSON directly so field order survives intake.
    let input = DraftInput::from_json(source).unwrap();
    let report = match route {
        Condition => json!(normalize(Schema::Condition, &input).unwrap()),
        ConditionAction => json!(normalize(Schema::ConditionAction, &input).unwrap()),
        Script => json!(normalize_script(&input).unwrap()),
    };
    assert_eq!(report["templates"], expected, "{source}");
}

#[test]
fn explicit_template_condition_reports_enabled_first_when_written_first() {
    assert_markers(
        Condition,
        r#"{"enabled":"{{ permit }}","condition":"template","value_template":"{{ decide }}"}"#,
        json!([
            {"path":["enabled"],"source":"{{ permit }}"},
            {"path":["value_template"],"source":"{{ decide }}"}
        ]),
    );
}

#[test]
fn explicit_template_condition_reports_value_first_when_written_first() {
    assert_markers(
        Condition,
        r#"{"value_template":"{{ decide }}","condition":"template","enabled":"{{ permit }}"}"#,
        json!([
            {"path":["value_template"],"source":"{{ decide }}"},
            {"path":["enabled"],"source":"{{ permit }}"}
        ]),
    );
}

#[test]
fn explicit_logical_condition_reports_enabled_before_later_children() {
    assert_markers(
        Condition,
        r#"{"enabled":"{{ permit }}","condition":"or","conditions":["{{ first }}","{{ second }}"]}"#,
        json!([
            {"path":["enabled"],"source":"{{ permit }}"},
            {"path":["conditions",0,"value_template"],"source":"{{ first }}"},
            {"path":["conditions",1,"value_template"],"source":"{{ second }}"}
        ]),
    );
}

#[test]
fn explicit_logical_condition_reports_children_before_later_enabled() {
    assert_markers(
        Condition,
        r#"{"conditions":["{{ first }}","{{ second }}"],"condition":"or","enabled":"{{ permit }}"}"#,
        json!([
            {"path":["conditions",0,"value_template"],"source":"{{ first }}"},
            {"path":["conditions",1,"value_template"],"source":"{{ second }}"},
            {"path":["enabled"],"source":"{{ permit }}"}
        ]),
    );
}

#[test]
fn keyed_logical_shorthand_projects_children_before_enabled_even_if_written_later() {
    assert_markers(
        Condition,
        r#"{"enabled":"{{ permit }}","not":["{{ decide }}"]}"#,
        json!([
            {"path":["conditions",0,"value_template"],"source":"{{ decide }}"},
            {"path":["enabled"],"source":"{{ permit }}"}
        ]),
    );
}

#[test]
fn condition_list_shorthand_projects_children_before_enabled_even_if_written_later() {
    assert_markers(
        Condition,
        r#"{"enabled":"{{ permit }}","condition":["{{ decide }}"]}"#,
        json!([
            {"path":["conditions",0,"value_template"],"source":"{{ decide }}"},
            {"path":["enabled"],"source":"{{ permit }}"}
        ]),
    );
}

#[test]
fn template_action_shorthand_appends_value_template_regardless_of_input_order() {
    assert_markers(
        ConditionAction,
        r#"{"enabled":"{{ permit }}","condition":"{{ decide }}"}"#,
        json!([
            {"path":["enabled"],"source":"{{ permit }}"},
            {"path":["value_template"],"source":"{{ decide }}"}
        ]),
    );
    assert_markers(
        ConditionAction,
        r#"{"condition":"{{ decide }}","enabled":"{{ permit }}"}"#,
        json!([
            {"path":["enabled"],"source":"{{ permit }}"},
            {"path":["value_template"],"source":"{{ decide }}"}
        ]),
    );
}

#[test]
fn script_reports_each_nested_condition_in_its_projected_order() {
    assert_markers(
        Script,
        r#"{"if":{"value_template":"{{ header }}","condition":"template","enabled":"{{ if_enabled }}"},
            "then":{"enabled":"{{ then_enabled }}","condition":"template","value_template":"{{ then_value }}"},
            "else":{"enabled":"{{ else_enabled }}","not":["{{ else_value }}"]}}"#,
        json!([
            {"path":[0,"if",0,"value_template"],"source":"{{ header }}"},
            {"path":[0,"if",0,"enabled"],"source":"{{ if_enabled }}"},
            {"path":[0,"then",0,"enabled"],"source":"{{ then_enabled }}"},
            {"path":[0,"then",0,"value_template"],"source":"{{ then_value }}"},
            {"path":[0,"else",0,"conditions",0,"value_template"],"source":"{{ else_value }}"},
            {"path":[0,"else",0,"enabled"],"source":"{{ else_enabled }}"}
        ]),
    );
}
