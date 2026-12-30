use ha_automation::condition::config::{
    executable_action, executable_legacy_condition, normalize, ConditionStep, ConfigError, Issue,
    IssueCode, PathPart, Schema,
};
use ha_automation::{Condition, ConditionError, ConditionEvaluator, EvalContext};
use ha_core::Context;
use ha_event_bus::EventBus;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::{json, Value};
use std::sync::Arc;

fn evaluator() -> ConditionEvaluator {
    let state = Arc::new(StateStore::new(Arc::new(EventBus::new())));
    for (entity, value) in [("sensor.reading", "20"), ("input_number.limit", "15")] {
        state.set(
            entity.parse().unwrap(),
            value,
            Default::default(),
            Context::new(),
        );
    }
    ConditionEvaluator::new(state.clone(), Arc::new(TemplateEngine::new(state)))
}

#[test]
fn a_nested_state_option_is_rejected_equally_by_normalization_and_execution() {
    for option in [true, false] {
        let input = json!({"and": [{
            "condition": "state", "entity_id": "sensor.status",
            "state": "running_fast", "match_regex": option,
        }]});
        let expected = ConfigError::Invalid(vec![Issue {
            path: vec![
                PathPart::Key("and".into()),
                PathPart::Index(0),
                PathPart::Key("match_regex".into()),
            ],
            message: "not a valid option".into(),
            code: Some(IssueCode::ExtraKeysNotAllowed),
        }]);
        assert_eq!(
            normalize(Schema::ConditionAction, &input).unwrap_err(),
            expected
        );
        match executable_action(&input) {
            Err(error) => assert_eq!(error, expected),
            Ok(_) => {
                panic!("match_regex: {option} entered execution despite failing normalization")
            }
        }
    }
}

fn check_boundless_numeric_state(input: Value) {
    // Go straight to the public condition representation. The YAML parser
    // already rejects an absent bound and cannot exercise this route.
    if let Ok(condition) = serde_json::from_value::<Condition>(input) {
        let evaluator = evaluator();
        let context = EvalContext::new();
        let direct = evaluator.evaluate(&condition, &context);
        let negated = evaluator.evaluate(&Condition::not(condition), &context);
        assert!(
            matches!(direct, Err(ConditionError::InvalidConfig(_)))
                && matches!(negated, Err(ConditionError::InvalidConfig(_))),
            "absent bounds must invalidate the condition even under NOT: direct={direct:?}, negated={negated:?}",
        );
    }
}

#[test]
fn numeric_state_without_a_bound_is_invalid_even_through_the_direct_condition_api() {
    check_boundless_numeric_state(
        json!({"condition": "numeric_state", "entity_id": "sensor.reading"}),
    );
}

#[test]
fn two_null_bounds_cannot_create_an_executable_numeric_state() {
    check_boundless_numeric_state(json!({
        "condition": "numeric_state", "entity_id": "sensor.reading", "above": null, "below": null,
    }));
}

#[test]
fn checked_numeric_states_keep_strict_comparisons_and_resolve_entity_bounds() {
    let evaluator = evaluator();
    for (extra, expected) in [
        (json!({"above": "input_number.limit"}), true),
        (json!({"below": 21}), true),
        (json!({"above": 19, "below": 21}), true),
        (json!({"above": 20}), false),
        (json!({"below": 20}), false),
        (json!({"above": "input_number.limit", "below": 20}), false),
    ] {
        let mut input = json!({"condition": "numeric_state", "entity_id": "sensor.reading"});
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let ConditionStep::Evaluate { condition, .. } = executable_action(&input).unwrap() else {
            panic!("expected an active numeric state");
        };
        assert_eq!(
            evaluator.evaluate(&condition, &EvalContext::new()).unwrap(),
            expected,
            "{input}"
        );
    }
}

#[test]
fn legacy_config_does_not_reopen_the_state_option_allowlist() {
    let input = json!({"condition": "state", "entity_id": "sensor.status", "state": "running.*", "match_regex": true});
    let expected = normalize(Schema::Condition, &input).unwrap_err();
    assert!(matches!(&expected, ConfigError::Invalid(issues)
        if matches!(issues.as_slice(), [issue] if issue.path == [PathPart::Key("match_regex".into())]
            && issue.code == Some(IssueCode::ExtraKeysNotAllowed))));
    assert_eq!(executable_legacy_condition(&input).unwrap_err(), expected);
}

#[test]
fn valid_direct_numeric_condition_can_still_be_decoded_and_evaluated() {
    let input = json!({"condition": "numeric_state", "entity_id": "sensor.reading", "above": 10, "below": 25});
    let condition = serde_json::from_value::<Condition>(input).unwrap();
    assert!(evaluator()
        .evaluate(&condition, &EvalContext::new())
        .unwrap());
}

#[test]
fn legacy_numeric_template_still_accepts_caller_variables() {
    let input = json!({"condition": "numeric_state", "entity_id": "sensor.reading", "above": 20, "value_template": "{{ supplied_reading }}"});
    assert!(normalize(Schema::Condition, &input).is_ok());
    assert!(matches!(
        executable_action(&input),
        Err(ConfigError::Unsupported { .. })
    ));
    let condition = executable_legacy_condition(&input).unwrap();
    let evaluator = evaluator();
    for (reading, expected) in [(21, true), (20, false)] {
        let context = EvalContext::new().with_var("supplied_reading", json!(reading));
        assert_eq!(evaluator.evaluate(&condition, &context).unwrap(), expected);
    }
}
