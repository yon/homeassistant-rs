//! Compatibility of the existing evaluator and executor with nested JSON objects.

use ha_automation::{
    condition::{Condition, StateCondition},
    eval::{ConditionEvaluator, EvalContext},
    trigger::{EntityIdSpec, StateMatch},
};
use ha_core::Context;
use ha_event_bus::EventBus;
use ha_script::{ExecutionContext, ScriptExecutor, ScriptExecutorError};
use ha_service_registry::ServiceRegistry;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};

#[test]
fn object_attribute_matches_the_existing_canonical_state_string() {
    let bus = Arc::new(EventBus::new());
    let states = Arc::new(StateStore::new(bus));
    let templates = Arc::new(TemplateEngine::new(Arc::clone(&states)));
    let evaluator = ConditionEvaluator::new(Arc::clone(&states), templates);
    let source = r#"{"z":1,"a":2}"#;
    let object = serde_json::from_str(source).unwrap();
    states.set(
        "sensor.review".parse().unwrap(),
        "on",
        HashMap::from([("payload".into(), object)]),
        Context::new(),
    );

    let matches = [r#"{"a":2,"z":1}"#, source].map(|expected| {
        let condition = Condition::State(StateCondition {
            entity_id: EntityIdSpec::Single("sensor.review".into()),
            state: StateMatch::Single(expected.into()),
            attribute: Some("payload".into()),
            r#for: None,
            match_regex: false,
        });
        evaluator.evaluate(&condition, &EvalContext::new()).unwrap()
    });
    assert_eq!(matches, [true, false], "canonical order, then source order");
}

#[tokio::test]
async fn service_data_rendering_keeps_the_first_nested_template_error() {
    let actions: Vec<Value> = serde_json::from_str(
        r#"[{"service":"light.turn_on","data":{"nested":{
            "z":"{{ arch_missing_z() }}","a":"{{ arch_missing_a() }}"
        }}}]"#,
    )
    .unwrap();
    let bus = Arc::new(EventBus::new());
    let states = Arc::new(StateStore::new(Arc::clone(&bus)));
    let templates = Arc::new(TemplateEngine::new(Arc::clone(&states)));
    let executor = ScriptExecutor::new(states, Arc::new(ServiceRegistry::new()), templates, bus);
    let error = executor
        .execute(&actions, &mut ExecutionContext::new())
        .await
        .expect_err("invalid template must stop execution before dispatch");

    let ScriptExecutorError::Template(detail) = error else {
        panic!("expected a template error, got {error}");
    };
    assert_eq!(
        detail,
        "failed to render template: unknown function: arch_missing_a is unknown (in <string>:1)"
    );
}
