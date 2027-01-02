use ha_core::draft_input::DraftInput;
use ha_core::entity_config::{
    comp_entity_ids, comp_entity_ids_or_uuids, comp_entity_ids_or_uuids_located,
    entities_domain_with, entity_domain_with, entity_id, entity_id_or_uuid, entity_ids,
    entity_ids_or_uuids, AllowedDomains, Composite, CompositeInputError, ConfigEntityName,
    InputError,
};
use serde_json::json;

const REGISTRY: &str = "a266a680b608c32770e6c45bfe6b8411";

fn draft(source: &str) -> DraftInput {
    DraftInput::from_json(source).unwrap()
}

#[test]
fn single_entity_normalizes_case_without_stripping_a_newline() {
    let checked: ConfigEntityName = entity_id(&draft(r#""sensor.LIGHT""#)).unwrap();
    assert_eq!(json!(checked), json!("sensor.light"));
    assert_eq!(
        entity_id(&draft(r#""sensor.light\n""#)),
        Err(InputError::InvalidEntity("sensor.light\n".into()))
    );
}

#[test]
fn csv_trims_and_splits_but_list_entries_are_validated_individually() {
    assert_eq!(
        json!(entity_ids(&draft(r#""sensor.LIGHT, light.kitchen ""#)).unwrap()),
        json!(["sensor.light", "light.kitchen"])
    );
    assert_eq!(
        entity_ids(&draft(r#"["sensor.LIGHT,light.kitchen"]"#)),
        Err(InputError::InvalidEntity(
            "sensor.LIGHT,light.kitchen".into()
        ))
    );
    assert_eq!(entity_ids(&DraftInput::NULL), Err(InputError::NullList));
}

#[test]
fn registry_reference_keeps_its_distinct_type_and_rejects_uppercase() {
    let refs = entity_ids_or_uuids(&draft(&format!(r#""sensor.LIGHT,{REGISTRY}""#))).unwrap();
    let [named, registry] = &refs[..] else {
        panic!("expected a named entity followed by an opaque registry reference");
    };
    assert!(named.is_entity_id());
    assert!(!registry.is_entity_id());
    assert_eq!(json!(refs), json!(["sensor.light", REGISTRY]));
    let uppercase = REGISTRY.to_ascii_uppercase();
    assert_eq!(
        entity_ids_or_uuids(&draft(&format!(r#""{uppercase}""#))),
        Err(InputError::InvalidReference(uppercase))
    );
}

#[test]
fn single_reference_reuses_validation_without_list_coercion() {
    let named = entity_id_or_uuid(&draft(r#""SENSOR.Light""#)).unwrap();
    assert!(named.is_entity_id());
    assert_eq!(json!(named), json!("sensor.light"));
    let registry = entity_id_or_uuid(&draft(&format!(r#""{REGISTRY}""#))).unwrap();
    assert!(!registry.is_entity_id());
    for value in [
        draft(&format!(r#""{}""#, REGISTRY.to_ascii_uppercase())),
        draft(r#""sensor.light,light.kitchen""#),
        draft(r#"["sensor.light"]"#),
        DraftInput::NULL,
    ] {
        assert!(matches!(
            entity_id_or_uuid(&value),
            Err(InputError::InvalidReference(_))
        ));
    }
}

#[test]
fn composite_sentinels_are_not_a_list_element_or_an_empty_explicit_selection() {
    for (input, expected) in [
        (r#""NoNe""#, Composite::None),
        ("null", Composite::None),
        (r#""ALL""#, Composite::All),
        ("[]", Composite::Explicit(Vec::new())),
    ] {
        assert_eq!(comp_entity_ids(&draft(input)), Ok(expected));
    }
    assert_eq!(
        comp_entity_ids(&draft(r#"["all"]"#)),
        Err(InputError::InvalidEntity("all".into()))
    );
    let Composite::Explicit(entities) =
        comp_entity_ids(&draft(r#""sensor.LIGHT, light.kitchen ""#)).unwrap()
    else {
        panic!("expected an explicit selection");
    };
    assert_eq!(json!(entities), json!(["sensor.light", "light.kitchen"]));
}

#[test]
fn reference_composite_preserves_sentinels_and_reference_errors() {
    assert_eq!(
        comp_entity_ids_or_uuids(&DraftInput::NULL),
        Ok(Composite::None)
    );
    assert_eq!(
        comp_entity_ids_or_uuids(&draft(r#""ALL""#)),
        Ok(Composite::All)
    );
    assert_eq!(
        comp_entity_ids_or_uuids(&draft(r#""not-entity-id""#)),
        Err(InputError::InvalidReference("not-entity-id".into()))
    );
    let input = draft(&format!(r#"["sensor.LIGHT","{REGISTRY}"]"#));
    assert_eq!(
        comp_entity_ids_or_uuids(&input),
        Ok(Composite::Explicit(entity_ids_or_uuids(&input).unwrap()))
    );
}

#[test]
fn composite_serialization_retains_sentinels_and_explicit_values() {
    assert_eq!(json!(Composite::<ConfigEntityName>::All), json!("all"));
    assert_eq!(json!(Composite::<ConfigEntityName>::None), json!("none"));
    assert_eq!(
        json!(Composite::Explicit(Vec::<ConfigEntityName>::new())),
        json!([])
    );
    let refs = entity_ids_or_uuids(&draft(&format!(r#"["sensor.LIGHT","{REGISTRY}"]"#))).unwrap();
    assert_eq!(
        json!(Composite::Explicit(refs)),
        json!(["sensor.light", REGISTRY])
    );
}

#[test]
fn all_six_list_derived_contracts_reject_non_iterables() {
    let domains = AllowedDomains::Single("sensor");
    for source in ["true", "4", "1.5"] {
        let value = draft(source);
        let results = [
            entity_ids(&value).map(|_| ()),
            entity_ids_or_uuids(&value).map(|_| ()),
            comp_entity_ids(&value).map(|_| ()),
            comp_entity_ids_or_uuids(&value).map(|_| ()),
            entity_domain_with(&value, domains).map(|_| ()),
            entities_domain_with(&value, domains).map(|_| ()),
        ];
        assert_eq!(
            results,
            std::array::from_fn(|_| Err(InputError::NotIterable)),
            "{source}"
        );
    }
}

#[test]
fn domain_filter_checks_normalized_identity_and_single_item_cardinality() {
    assert_eq!(
        json!(entity_domain_with(
            &draft(r#""binary_sensor.LIGHT""#),
            AllowedDomains::List(&["sensor", "binary_sensor"]),
        )
        .unwrap()),
        json!("binary_sensor.light")
    );
    assert_eq!(
        entity_domain_with(
            &draft(r#""sensor.light,sensor.other""#),
            AllowedDomains::Single("sensor")
        ),
        Err(InputError::Cardinality(2))
    );
    assert!(matches!(
        entities_domain_with(
            &draft(r#"["sensor.light", "cover.demo"]"#),
            AllowedDomains::Single("sensor"),
        ),
        Err(InputError::Domain { entity, .. }) if json!(entity) == json!("cover.demo")
    ));
    assert_eq!(
        json!(entities_domain_with(
            &draft(r#""binary_sensor.LIGHT, sensor.hall""#),
            AllowedDomains::List(&["sensor", "binary_sensor"]),
        )
        .unwrap()),
        json!(["binary_sensor.light", "sensor.hall"])
    );
}

#[test]
fn composite_error_identifies_first_invalid_original_array_member() {
    let value = draft(r#"["sensor.LIGHT", "bad", null]"#);
    let expected = InputError::InvalidReference("bad".into());
    assert_eq!(
        comp_entity_ids_or_uuids_located(&value),
        Err(CompositeInputError::ArrayMember {
            index: 1,
            error: expected.clone(),
        })
    );
    assert_eq!(comp_entity_ids_or_uuids(&value), Err(expected));
}

#[test]
fn located_composite_preserves_old_contract_for_other_shapes() {
    for source in [
        r#""ALL""#,
        r#""none""#,
        "null",
        "[]",
        r#"["sensor.LIGHT", "a266a680b608c32770e6c45bfe6b8411"]"#,
        r#""sensor.LIGHT, light.kitchen ""#,
        "4",
    ] {
        let value = draft(source);
        assert_eq!(
            comp_entity_ids_or_uuids_located(&value),
            comp_entity_ids_or_uuids(&value).map_err(CompositeInputError::Input),
            "{source}"
        );
    }
}

#[test]
fn csv_and_mapping_composites_reject_bad_references_without_an_array_index() {
    let message = "Entity bad is neither a valid entity ID nor a valid UUID";
    for source in [r#""sensor.LIGHT,bad""#, r#"{"bad":1}"#] {
        let value = draft(source);
        let expected = InputError::InvalidReference("bad".into());
        let plain = comp_entity_ids_or_uuids(&value).unwrap_err();
        assert_eq!(plain, expected, "{source}");
        assert_eq!(plain.to_string(), message, "{source}");
        let located = comp_entity_ids_or_uuids_located(&value).unwrap_err();
        assert_eq!(located, CompositeInputError::Input(expected), "{source}");
        assert_eq!(located.to_string(), message, "{source}");
    }
}

#[test]
fn single_entity_domain_error_uses_reference_tuple_spelling() {
    let domains = AllowedDomains::Tuple(&["sensor", "binary_sensor"]);
    assert_eq!(
        entity_domain_with(&draft(r#""cover.demo""#), domains)
            .unwrap_err()
            .to_string(),
        "Entity ID 'cover.demo' does not belong to domain '('sensor', 'binary_sensor')'"
    );
}

#[test]
fn multiple_entity_domain_error_distinguishes_scalar_and_one_item_sequences() {
    let value = draft(r#"["sensor.good", "cover.demo"]"#);
    for (domains, expected) in [
        (AllowedDomains::Single("sensor"), "sensor"),
        (AllowedDomains::List(&["sensor"]), "['sensor']"),
        (AllowedDomains::Tuple(&["sensor"]), "('sensor',)"),
    ] {
        assert_eq!(
            entities_domain_with(&value, domains)
                .unwrap_err()
                .to_string(),
            format!("Entity ID 'cover.demo' does not belong to domain '{expected}'")
        );
    }
}

#[test]
fn shaped_domain_rules_keep_membership_and_cardinality_independent() {
    for domains in [
        AllowedDomains::Single("sensor"),
        AllowedDomains::List(&["sensor"]),
        AllowedDomains::Tuple(&["sensor"]),
    ] {
        assert_eq!(
            json!(entity_domain_with(&draft(r#""sensor.LIGHT""#), domains).unwrap()),
            json!("sensor.light")
        );
        assert_eq!(
            entity_domain_with(&draft(r#"["sensor.one", "sensor.two"]"#), domains),
            Err(InputError::Cardinality(2))
        );
        assert_eq!(
            entities_domain_with(&draft("4"), domains),
            Err(InputError::NotIterable)
        );
    }
}

#[test]
fn entity_lists_keep_original_mapping_order_and_checked_draft_name_grammar() {
    for (source, expected) in [
        (r#"{"sensor.Z١":0,"light.a":0}"#, ["sensor.z١", "light.a"]),
        (r#"{"light.a":0,"sensor.Z١":0}"#, ["light.a", "sensor.z١"]),
    ] {
        let value = draft(source);
        assert_eq!(json!(entity_ids_or_uuids(&value).unwrap()), json!(expected));
        assert_eq!(json!(entity_ids(&value).unwrap()), json!(expected));
    }
}
