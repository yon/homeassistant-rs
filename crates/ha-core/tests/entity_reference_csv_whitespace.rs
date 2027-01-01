use ha_core::draft_input::DraftInput;
use ha_core::entity_config::{entity_ids_or_uuids, InputError};
use serde_json::{json, Value};

const REGISTRY: &str = "a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0";

fn references(value: Value) -> Result<Value, InputError> {
    let input = DraftInput::from_json(&value.to_string()).unwrap();
    entity_ids_or_uuids(&input).map(|ids| json!(ids))
}

#[test]
fn csv_strips_stock_separators_from_each_reference_in_order() {
    let csv = format!("\u{1c}Light.Hall\u{1d},\u{1e}{REGISTRY}\u{1f},\u{1f}Sensor.Room\u{1c}");
    assert_eq!(
        references(json!(csv)),
        Ok(json!(["light.hall", REGISTRY, "sensor.room"]))
    );
}

#[test]
fn csv_still_strips_tabs_newlines_and_nonbreaking_spaces() {
    let csv = format!("\tLight.Hall ,\u{a0}{REGISTRY}\n");
    assert_eq!(references(json!(csv)), Ok(json!(["light.hall", REGISTRY])));
}

#[test]
fn csv_does_not_strip_adjacent_non_whitespace_or_interior_separators() {
    for reference in ["\u{1b}Sensor.Room", "Sensor.R\u{1d}oom"] {
        let csv = format!("Light.Hall, {reference}\t");
        assert_eq!(
            references(json!(csv)),
            Err(InputError::InvalidReference(reference.to_owned()))
        );
    }
}

#[test]
fn list_references_do_not_inherit_csv_trimming() {
    let reference = "\u{1c}Sensor.Room\u{1f}";
    assert_eq!(
        references(json!(["Light.Hall", reference])),
        Err(InputError::InvalidReference(reference.to_owned()))
    );
}
