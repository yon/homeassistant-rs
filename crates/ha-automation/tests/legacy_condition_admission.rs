//! Legacy conditions must pass the script condition admission step before evaluation.

use chrono::{Local, TimeZone};
use ha_automation::condition::config::{
    executable_action, ConditionStep, ConfigError, Issue, IssueCode, PathPart,
};
use ha_automation::{Condition, ConditionEvaluator, EvalContext};
use ha_event_bus::EventBus;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::{json, Value};
use std::sync::Arc;

fn executable(input: Value) -> Condition {
    let ConditionStep::Evaluate { condition, .. } = executable_action(&input).unwrap() else {
        panic!("valid active condition must be executable: {input}");
    };
    condition
}

fn reject_nested_sequence(condition: Value) {
    let mut malformed = condition;
    malformed["sequence"] = json!([]);
    let input = json!({"and": [malformed]});
    let issue = match executable_action(&input) {
        Err(error) => error,
        Ok(_) => panic!("unexpected sequence reached script execution: {input}"),
    };
    assert_eq!(
        issue,
        ConfigError::Invalid(vec![Issue {
            path: vec![
                PathPart::Key("and".into()),
                PathPart::Index(0),
                PathPart::Key("sequence".into()),
            ],
            message: "not a valid option".into(),
            code: Some(IssueCode::ExtraKeysNotAllowed),
        }])
    );
}

#[test]
fn nested_time_cannot_shed_a_sequence_and_become_executable() {
    reject_nested_sequence(json!({"condition": "time", "after": "00:00:00"}));
}

#[test]
fn nested_trigger_cannot_shed_a_sequence_and_become_executable() {
    reject_nested_sequence(json!({"condition": "trigger", "id": "door"}));
}

#[test]
fn valid_nested_midnight_time_with_editor_metadata_still_passes() {
    let condition = executable(json!({"and": [{
        "condition": "time", "after": "00:00:00", "alias": "Midnight",
        "note": "editor only", "enabled": true
    }]}));
    let store = Arc::new(StateStore::new(Arc::new(EventBus::new())));
    let evaluator = ConditionEvaluator::new(store.clone(), Arc::new(TemplateEngine::new(store)));
    let noon = Local.with_ymd_and_hms(2026, 1, 15, 12, 0, 0).unwrap();
    assert!(evaluator
        .evaluate(&condition, &EvalContext::new().with_time(noon))
        .unwrap());
}

#[test]
fn valid_trigger_shorthand_retains_the_scalar_id() {
    let Condition::Or(group) = executable(json!({"or": [{
        "condition": "trigger", "id": "door"
    }]})) else {
        panic!("the shorthand must retain its operator");
    };
    let [Condition::Trigger(trigger)] = group.conditions.as_slice() else {
        panic!("the legacy trigger must retain its typed condition");
    };
    assert_eq!(trigger.id, "door");
}

#[test]
fn nested_sun_cannot_shed_a_sequence_and_become_executable() {
    reject_nested_sequence(json!({
        "condition": "sun", "after": "sunrise", "after_offset": "-00:10:00"
    }));
}

#[test]
fn nested_zone_cannot_shed_a_sequence_and_become_executable() {
    reject_nested_sequence(json!({
        "condition": "zone", "entity_id": "device_tracker.phone", "zone": "zone.home"
    }));
}

#[test]
fn valid_legacy_sun_and_zone_keep_signed_offsets_and_entity_ids() {
    let Condition::Sun(sun) = executable(json!({
        "condition": "sun", "after": "sunrise", "after_offset": "-00:10:00"
    })) else {
        panic!("expected a typed sun condition");
    };
    assert_eq!(sun.after_offset, Some(-600));

    let Condition::Zone(zone) = executable(json!({
        "condition": "zone", "entity_id": "device_tracker.phone", "zone": "zone.home"
    })) else {
        panic!("expected a typed zone condition");
    };
    assert_eq!(zone.entity_id.ids(), ["device_tracker.phone"]);
    assert_eq!(zone.zone, "zone.home");
}

#[test]
fn time_must_have_a_clock_bound_or_weekday() {
    let Err(ConfigError::Invalid(issues)) = executable_action(&json!({"condition": "time"})) else {
        panic!("a time condition with no limits must fail admission");
    };
    assert_eq!(
        issues,
        [Issue {
            path: vec![],
            message: "at least one of ['before', 'after', 'weekday'] is required".into(),
            code: Some(IssueCode::Required),
        }]
    );
}

#[test]
fn non_time_text_is_not_admitted_as_a_time_entity_reference() {
    let input = json!({"condition": "time", "after": "not a clock or entity"});
    let Err(ConfigError::Invalid(issues)) = executable_action(&input) else {
        panic!("invalid clock text must fail admission, before looking up any entity");
    };
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].path, [PathPart::Key("after".into())]);
    assert_eq!(
        issues[0].message,
        "Invalid time specified: not a clock or entity"
    );
}

#[test]
fn unimplemented_never_condition_remains_non_executable() {
    assert!(executable_action(&json!({"condition": "never"})).is_err());
}
