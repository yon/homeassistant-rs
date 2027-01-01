use ha_automation::condition::config::{normalize, normalize_at, ConfigError, PathPart, Schema};
use ha_core::draft_input::DraftInput;
use serde_json::{json, Value};

fn draft(input: &Value) -> DraftInput {
    DraftInput::from_json(&input.to_string()).unwrap()
}

const MAX_DRAFT_CONTAINER_DEPTH: usize = 32;
const DEPTH_LIMIT_REASON: &str = "draft nesting exceeds 32 containers";

fn state() -> Value {
    json!({"condition":"state","entity_id":"light.a","state":"on"})
}

fn condition_at_depth(leaf: Value, depth: usize) -> Value {
    (1..depth).fold(leaf, |child, _| json!({"and": child}))
}

fn key(name: &str) -> PathPart {
    PathPart::Key(name.into())
}

#[test]
fn accepts_conditions_at_the_container_limit() {
    let single = condition_at_depth(state(), MAX_DRAFT_CONTAINER_DEPTH);
    for schema in [Schema::Condition, Schema::ConditionAction] {
        normalize(schema, &draft(&single)).unwrap();
    }
    let list = json!([condition_at_depth(state(), MAX_DRAFT_CONTAINER_DEPTH - 1)]);
    normalize_at(
        Schema::Conditions,
        &draft(&list),
        &[PathPart::Index(4), key("if")],
    )
    .unwrap();
}

#[test]
fn single_condition_entries_report_the_first_container_over_budget() {
    let input = condition_at_depth(state(), MAX_DRAFT_CONTAINER_DEPTH + 1);
    for schema in [Schema::Condition, Schema::ConditionAction] {
        assert_eq!(
            normalize(schema, &draft(&input)).unwrap_err(),
            ConfigError::Unsupported {
                path: vec![key("and"); MAX_DRAFT_CONTAINER_DEPTH],
                feature: DEPTH_LIMIT_REASON.into(),
            }
        );
    }
}

#[test]
fn condition_list_reports_the_depth_limit_before_checking_the_leaf_schema() {
    // The missing state would be invalid if validation entered this container.
    let leaf = json!({"condition":"state","entity_id":"light.a"});
    let input = json!([condition_at_depth(leaf, MAX_DRAFT_CONTAINER_DEPTH)]);
    let prefix = [PathPart::Index(4), key("if")];
    let mut first_over_limit = prefix.to_vec();
    first_over_limit.push(PathPart::Index(0));
    first_over_limit.extend(vec![key("and"); MAX_DRAFT_CONTAINER_DEPTH - 1]);
    assert_eq!(
        normalize_at(Schema::Conditions, &draft(&input), &prefix).unwrap_err(),
        ConfigError::Unsupported {
            path: first_over_limit,
            feature: DEPTH_LIMIT_REASON.into(),
        }
    );
}

#[test]
fn opaque_custom_fields_are_bounded_before_they_can_be_copied() {
    let options =
        (0..MAX_DRAFT_CONTAINER_DEPTH).fold(json!("present"), |inner, _| Value::Array(vec![inner]));
    let input = json!({"condition":"light.is_on","options":options});
    let mut first_over_limit = vec![key("options")];
    first_over_limit.extend(vec![PathPart::Index(0); MAX_DRAFT_CONTAINER_DEPTH - 1]);
    assert_eq!(
        normalize(Schema::Condition, &draft(&input)).unwrap_err(),
        ConfigError::Unsupported {
            path: first_over_limit,
            feature: DEPTH_LIMIT_REASON.into(),
        }
    );
}

#[test]
fn a_wide_condition_list_keeps_every_sibling_in_order() {
    let entities: Vec<_> = (0..=MAX_DRAFT_CONTAINER_DEPTH)
        .map(|index| format!("light.room_{index}"))
        .collect();
    let input = Value::Array(
        entities
            .iter()
            .map(|entity| json!({"condition":"state","entity_id":entity,"state":"on"}))
            .collect(),
    );
    let checked = normalize(Schema::Conditions, &draft(&input))
        .unwrap()
        .report_at(&[]);
    let projected: Vec<_> = checked
        .value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["entity_id"][0].as_str().unwrap())
        .collect();
    assert_eq!(projected, entities);
}

#[test]
fn two_over_limit_members_report_the_first_in_source_order() {
    let nested = format!("{}null{}", "[".repeat(32), "]".repeat(32));
    for (first, second) in [("z", "a"), ("a", "z")] {
        let raw =
            format!(r#"{{"condition":"light.is_on","{first}":{nested},"{second}":{nested}}}"#);
        let input = DraftInput::from_json(&raw).unwrap();
        let mut path = vec![key(first)];
        path.extend(vec![PathPart::Index(0); 31]);
        assert_eq!(
            normalize(Schema::Condition, &input).unwrap_err(),
            ConfigError::Unsupported {
                path,
                feature: DEPTH_LIMIT_REASON.into(),
            }
        );
    }
}
