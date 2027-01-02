use ha_automation::condition::config::{ConfigError, PathPart};
use ha_core::draft_input::DraftInput;
use ha_script::action::config::normalize_script;
use serde_json::{json, Value};

fn draft(input: &Value) -> DraftInput {
    DraftInput::from_json(&input.to_string()).unwrap()
}

const MAX_DRAFT_CONTAINER_DEPTH: usize = 32;
const DEPTH_LIMIT_REASON: &str = "draft nesting exceeds 32 containers";
const TEMPLATE_LIMIT_REASON: &str = "template syntax exceeds 64 tokens";

fn state() -> Value {
    json!({"condition":"state","entity_id":"light.a","state":"on"})
}

fn branch_chain(terminal: Value) -> Value {
    // The final sequence and action use two levels. Each if/then adds two more.
    (0..(MAX_DRAFT_CONTAINER_DEPTH - 2) / 2).fold(
        json!([terminal]),
        |branch, _| json!([{"if":state(),"then":branch}]),
    )
}

fn key(name: &str) -> PathPart {
    PathPart::Key(name.into())
}

#[test]
fn accepts_and_projects_script_branches_at_the_container_limit() {
    let input = branch_chain(state());
    let report = serde_json::to_value(normalize_script(&draft(&input)).unwrap()).unwrap();
    let terminal = (0..(MAX_DRAFT_CONTAINER_DEPTH - 2) / 2)
        .fold(&report["value"], |sequence, _| &sequence[0]["then"]);
    assert_eq!(terminal[0]["entity_id"], json!(["light.a"]));
}

#[test]
fn rejects_a_script_branch_one_container_over_the_limit() {
    let mut terminal = state();
    terminal["state"] = json!(["on"]);
    let input = branch_chain(terminal);
    let mut first_over_limit: Vec<_> = (0..(MAX_DRAFT_CONTAINER_DEPTH - 2) / 2)
        .flat_map(|_| [PathPart::Index(0), key("then")])
        .collect();
    first_over_limit.extend([PathPart::Index(0), key("state")]);
    assert_eq!(
        normalize_script(&draft(&input)).unwrap_err(),
        ConfigError::Unsupported {
            path: first_over_limit,
            feature: DEPTH_LIMIT_REASON.into(),
        }
    );
}

#[test]
fn a_script_if_condition_cannot_restart_the_depth_budget() {
    // This condition fits on its own. The script's sequence and action add two levels.
    let condition =
        (0..MAX_DRAFT_CONTAINER_DEPTH - 2).fold(state(), |child, _| json!({"and":child}));
    let input = json!([{"if":condition,"then":[]}]);
    let mut first_over_limit = vec![PathPart::Index(0), key("if")];
    first_over_limit.extend(vec![key("and"); MAX_DRAFT_CONTAINER_DEPTH - 2]);
    assert_eq!(
        normalize_script(&draft(&input)).unwrap_err(),
        ConfigError::Unsupported {
            path: first_over_limit,
            feature: DEPTH_LIMIT_REASON.into(),
        }
    );
}

#[test]
fn a_wide_script_sequence_keeps_every_action_in_order() {
    let entities: Vec<_> = (0..=MAX_DRAFT_CONTAINER_DEPTH)
        .map(|index| format!("light.room_{index}"))
        .collect();
    let actions = Value::Array(
        entities
            .iter()
            .map(|entity| json!({"condition":"state","entity_id":entity,"state":"on"}))
            .collect(),
    );
    let report = serde_json::to_value(normalize_script(&draft(&actions)).unwrap()).unwrap();
    let projected: Vec<_> = report["value"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["entity_id"][0].as_str().unwrap())
        .collect();
    assert_eq!(projected, entities);
}

#[test]
fn a_script_template_budget_error_keeps_the_original_template_field_path() {
    // Twenty three-token prints plus one five-token print exceed the limit by one.
    let source = "{{ 1 }}".repeat(20) + "{{ 1 + 2 }}";
    let input = json!([{"if":state(),"then":[],"else":[
        {"condition":"template","value_template":source}
    ]}]);
    assert_eq!(
        normalize_script(&draft(&input)).unwrap_err(),
        ConfigError::Unsupported {
            path: vec![
                PathPart::Index(0),
                key("else"),
                PathPart::Index(0),
                key("value_template")
            ],
            feature: TEMPLATE_LIMIT_REASON.into(),
        }
    );
}
