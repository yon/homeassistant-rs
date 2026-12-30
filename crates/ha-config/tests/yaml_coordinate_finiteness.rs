use ha_config::{ConfigError, CoreConfig};
use std::fs;

fn load_config(document: &str) -> Result<CoreConfig, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("configuration.yaml"), document).unwrap();
    CoreConfig::load(dir.path())
}

fn assert_nonfinite_numbers_rejected(field: &str) {
    let expected_key = format!("homeassistant.{field}");
    let mismatches: Vec<_> = [".nan", ".inf", "+.inf", "-.inf"]
        .into_iter()
        .filter_map(|input| {
            let result = load_config(&format!("homeassistant:\n  {field}: {input}\n"));
            match result {
                Err(ConfigError::InvalidValue { key, .. }) if key == expected_key => None,
                Err(error) => Some((input, error.to_string())),
                Ok(_) => Some((input, "accepted".to_owned())),
            }
        })
        .collect();
    assert!(
        mismatches.is_empty(),
        "{expected_key} must reject nonfinite numbers: {mismatches:?}"
    );
}

#[test]
fn latitude_rejects_nonfinite_yaml_numbers() {
    assert_nonfinite_numbers_rejected("latitude");
}

#[test]
fn longitude_rejects_nonfinite_yaml_numbers() {
    assert_nonfinite_numbers_rejected("longitude");
}

#[test]
fn finite_yaml_numbers_still_load_as_coordinates() {
    let config = load_config("homeassistant:\n  latitude: -23.5\n  longitude: 123\n").unwrap();
    let response = config.to_api_response("test", &[]);
    assert_eq!(response["latitude"], serde_json::json!(-23.5));
    assert_eq!(response["longitude"], serde_json::json!(123.0));
}
