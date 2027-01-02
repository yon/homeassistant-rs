use ha_core::draft_input::DraftInput;
use ha_core::entity_config::{entity_id_or_uuid, ConfigEntityName, EntityReference};

fn permits(reference: &EntityReference, domain: &str, include: &[&str], exclude: &[&str]) -> bool {
    reference.as_entity_id().map_or(true, |name| {
        name.domain() == domain
            && include.contains(&name.as_str())
            && !exclude.contains(&name.as_str())
    })
}

#[test]
fn a_picker_can_filter_the_borrowed_checked_name_and_pass_through_a_registry_reference() {
    let input = DraftInput::from_json(r#""SENSOR.Room٢""#).unwrap();
    let reference = entity_id_or_uuid(&input).unwrap();
    let name: &ConfigEntityName = reference.as_entity_id().unwrap();
    assert!(reference.is_entity_id());
    assert_eq!(name.domain(), "sensor");
    assert_eq!(name.as_str(), "sensor.room٢");

    let canonical = ["sensor.room٢"];
    let different = ["SENSOR.Room٢", "sensor.room2"];
    assert!(permits(&reference, "sensor", &canonical, &different));
    assert!(!permits(&reference, "light", &canonical, &[]));
    assert!(!permits(&reference, "sensor", &different, &[]));
    assert!(!permits(&reference, "sensor", &canonical, &canonical));

    let input = DraftInput::from_json(r#""a266a680b608c32770e6c45bfe6b8411""#).unwrap();
    let registry = entity_id_or_uuid(&input).unwrap();
    assert!(registry.as_entity_id().is_none());
    assert!(!registry.is_entity_id());
    assert!(permits(&registry, "light", &canonical, &[]));
}
