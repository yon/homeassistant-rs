use ha_automation::condition::config::{normalize, Schema};
use ha_core::draft_input::DraftInput;
use serde_json::{json, Value};

fn checked_state(enabled: &str) -> Value {
    let input = json!({
        "condition": "state", "entity_id": "light.hall", "state": "on", "enabled": enabled,
    });
    let draft = DraftInput::from_json(&input.to_string()).unwrap();
    json!(normalize(Schema::Condition, &draft).unwrap())
}

fn expected_state(enabled: Value, templates: Value) -> Value {
    json!({
        "value": {
            "condition": "state", "entity_id": ["light.hall"], "state": "on",
            "match": "all", "enabled": enabled,
        },
        "templates": templates,
    })
}

#[test]
fn enabled_yes_surrounded_by_stock_separators_is_literal_true() {
    assert_eq!(
        checked_state("\u{1c}YeS\u{1f}"),
        expected_state(json!(true), json!([]))
    );
}

#[test]
fn enabled_off_surrounded_by_stock_separators_is_literal_false() {
    assert_eq!(
        checked_state("\u{1e}OfF\u{1d}"),
        expected_state(json!(false), json!([]))
    );
}

#[test]
fn enabled_still_accepts_tabs_and_nonbreaking_spaces_around_a_boolean() {
    assert_eq!(
        checked_state("\tYeS\u{a0}"),
        expected_state(json!(true), json!([]))
    );
}

#[test]
fn enabled_does_not_lose_non_whitespace_or_interior_separators() {
    for enabled in ["\u{1b}YeS", "o\u{1d}n"] {
        assert_eq!(
            checked_state(enabled),
            expected_state(
                json!(enabled),
                json!([{"path": ["enabled"], "source": enabled}])
            )
        );
    }
}
