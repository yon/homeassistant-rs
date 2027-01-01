use std::sync::Arc;

use ha_automation::condition::TemplateCondition;
use ha_automation::{Condition, ConditionEvaluator, EvalContext};
use ha_event_bus::EventBus;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::{json, Value};

fn evaluate_gate(values: &[Value]) -> Vec<bool> {
    let states = Arc::new(StateStore::new(Arc::new(EventBus::new())));
    let evaluator = ConditionEvaluator::new(states.clone(), Arc::new(TemplateEngine::new(states)));
    let condition = Condition::Template(TemplateCondition {
        value_template: "{{ gate }}".into(),
    });
    values
        .iter()
        .map(|gate| {
            evaluator
                .evaluate(
                    &condition,
                    &EvalContext::new().with_var("gate", gate.clone()),
                )
                .expect("valid template should render")
        })
        .collect()
}

#[test]
fn direct_template_condition_accepts_boolean_true_and_trimmed_mixed_case_true() {
    assert_eq!(evaluate_gate(&[json!(true), json!("  TrUe  ")]), [true; 2]);
}

#[test]
fn direct_template_condition_rejects_non_true_text_and_numeric_one() {
    let gates = [
        json!(false),
        json!(""),
        json!("ready"),
        json!("yes"),
        json!("on"),
        json!(1),
        json!("true!"),
    ];
    let unexpectedly_true = gates
        .iter()
        .zip(evaluate_gate(&gates))
        .filter_map(|(gate, matched)| matched.then_some(gate))
        .collect::<Vec<_>>();
    assert!(
        unexpectedly_true.is_empty(),
        "matched {unexpectedly_true:?}"
    );
}
