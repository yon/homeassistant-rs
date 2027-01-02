//! Nested script drafts forward the original condition input.

use ha_core::draft_input::DraftInput;
use ha_script::action::config::normalize_script;
use serde_json::json;

#[test]
fn script_draft_keeps_entity_mapping_order_inside_the_if_header() {
    let input = DraftInput::from_json(
        r#"[{"if":{"condition":"state","entity_id":{"light.z":0,"light.a":0},"state":"on"},"then":[]}]"#,
    )
    .unwrap();
    let checked = normalize_script(&input).unwrap();
    assert_eq!(
        json!(checked)["value"][0]["if"][0]["entity_id"],
        json!(["light.z", "light.a"])
    );
}
