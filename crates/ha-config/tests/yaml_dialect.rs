use ha_config::{load_yaml, ConfigError, CoreConfig, Value};
use std::fs;
use std::process::Command;
use tempfile::TempDir;

fn configuration(document: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("configuration.yaml"), document).unwrap();
    dir
}

fn load_setting(setting: &str) -> Result<CoreConfig, ConfigError> {
    let dir = configuration(&format!("homeassistant:\n  {setting}\n"));
    CoreConfig::load(dir.path())
}

#[test]
fn plain_radius_uses_stock_yaml_scalar_types() {
    let differences: Vec<_> = [("010", 8), ("1_000", 1000), ("yes", 1), ("+010", 8)]
        .into_iter()
        .filter_map(|(input, expected)| {
            let actual = load_setting(&format!("radius: {input}")).map(|config| config.radius);
            (!matches!(actual, Ok(radius) if radius == expected)).then_some((input, actual))
        })
        .collect();
    assert!(differences.is_empty(), "radius mismatches: {differences:?}");
}

#[test]
fn quoted_grouped_radius_coerces_as_decimal_text() {
    let config = load_setting("radius: '1_000'").unwrap();
    assert_eq!(config.radius, 1000);
}

#[test]
fn yaml_12_octal_does_not_become_a_valid_radius() {
    for input in ["0o10", "'0o10'"] {
        assert!(
            matches!(
                load_setting(&format!("radius: {input}")),
                Err(ConfigError::InvalidValue { key, .. }) if key == "homeassistant.radius"
            ),
            "{input} must be rejected at the radius field"
        );
    }
}

#[test]
fn plain_boolean_and_signed_octal_values_reach_coordinates_and_elevation() {
    let dir = configuration("homeassistant: {longitude: off}\n");
    let longitude = CoreConfig::load(dir.path()).map(|config| config.longitude);
    let elevation = load_setting("elevation: -010").map(|config| config.elevation);
    assert!(
        matches!(longitude, Ok(0.0)) && matches!(elevation, Ok(-8)),
        "longitude: {longitude:?}, elevation: {elevation:?}"
    );
}

#[test]
fn explicit_string_styles_and_signed_decimal_text_stay_text_until_coercion() {
    for input in ["'010'", "\"010\"", "!!str 010", "|-\n    010"] {
        let config = load_setting(&format!("radius: {input}")).unwrap();
        assert_eq!(config.radius, 10, "{input}");
    }
    assert_eq!(load_setting("elevation: ' -010 '").unwrap().elevation, -10);
    assert!(load_setting("radius: 'yes'").is_err());
    assert!(load_setting("longitude: 'off'").is_err());
    assert!(load_setting("radius: -010").is_err());
}

#[test]
fn includes_preserve_styles_in_both_sections_and_scalar_files() {
    let dir = configuration("homeassistant: !include home.yaml\n");
    fs::write(
        dir.path().join("home.yaml"),
        "radius: !include radius.yaml\nlatitude: 60\nunit_system: us_customary\n",
    )
    .unwrap();
    let radius_file = dir.path().join("radius.yaml");

    let radii = ["010", "'010'"].map(|input| {
        fs::write(&radius_file, format!("{input}\n")).unwrap();
        let response = CoreConfig::load(dir.path())
            .unwrap()
            .to_api_response("test", &[]);
        assert_eq!(response["latitude"], serde_json::json!(60.0));
        assert_eq!(response["unit_system"]["temperature"], "°F");
        response["radius"].as_u64()
    });
    assert_eq!(radii, [Some(8), Some(10)]);
}

#[test]
fn an_included_section_uses_the_same_dialect_as_the_main_document() {
    let dir = configuration("homeassistant: !include home.yaml\n");
    fs::write(
        dir.path().join("home.yaml"),
        "radius: 1_000\nelevation: -010\nlongitude: off\n",
    )
    .unwrap();
    let config = CoreConfig::load(dir.path()).unwrap();
    let response = config.to_api_response("test", &[]);
    assert_eq!(response["radius"].as_u64(), Some(1000));
    assert_eq!(response["elevation"], serde_json::json!(-8));
    assert_eq!(response["longitude"], serde_json::json!(0.0));
}

#[test]
fn an_alias_to_a_plain_scalar_retains_the_anchor_interpretation() {
    let dir = configuration("homeassistant: {elevation: &offset -010, latitude: *offset}\n");
    let config = CoreConfig::load(dir.path()).unwrap();
    let response = config.to_api_response("test", &[]);
    assert_eq!(
        (&response["elevation"], &response["latitude"]),
        (&serde_json::json!(-8), &serde_json::json!(-8.0))
    );
}

#[test]
fn env_and_quoted_secret_substitutions_remain_decimal_text() {
    // Use a fresh process so the environment value is synthetic and no parallel test sees it.
    const ENV: &str = "HA_CONFIG_TEST_DIALECT_ENV_VALUE";
    const TEST: &str = "env_and_quoted_secret_substitutions_remain_decimal_text";
    if std::env::var(ENV).as_deref() != Ok("010") {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env(ENV, "010")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "environment witness failed: {stdout}"
        );
        return;
    }

    let dir = configuration(&format!(
        "homeassistant:\n  radius: !env_var {ENV}\n  elevation: !secret height\n"
    ));
    fs::write(dir.path().join("secrets.yaml"), "height: '-010'\n").unwrap();
    let config = CoreConfig::load(dir.path()).unwrap();
    assert_eq!(config.radius, 10);
    assert_eq!(config.elevation, -10);
}

#[test]
fn padded_nonfinite_coordinate_text_is_rejected() {
    let accepted: Vec<_> = [
        "latitude: ' NaN '",
        "latitude: ' +inf '",
        "longitude: ' NaN '",
        "longitude: ' -Inf '",
    ]
    .into_iter()
    .filter(|setting| load_setting(setting).is_ok())
    .collect();
    assert!(accepted.is_empty(), "accepted {accepted:?}");
}

#[test]
fn padded_finite_coordinate_text_still_loads() {
    let dir = configuration("homeassistant:\n  latitude: ' -23.45 '\n  longitude: ' 123.45 '\n");
    let response = CoreConfig::load(dir.path())
        .unwrap()
        .to_api_response("test", &[]);
    assert_eq!(response["latitude"], serde_json::json!(-23.45));
    assert_eq!(response["longitude"], serde_json::json!(123.45));
}

#[test]
fn unrelated_subtrees_and_mapping_keys_keep_their_existing_values() {
    let dir = configuration(
        "homeassistant:\n  name: 'off'\n  auth_providers:\n    - type: homeassistant\n      yes: off\n      '010': 0o10\n      radius: 010\nother:\n  radius: 0o10\n  yes: 010\n",
    );
    let core = CoreConfig::load(dir.path()).unwrap();
    assert_eq!(core.name, "off");
    let provider = &core.auth_providers[0];
    assert_eq!(provider["yes"], Value::from("off"));
    assert_eq!(provider["010"].as_u64(), Some(8));
    assert_eq!(provider["radius"], Value::from("010"));

    let yaml = load_yaml(dir.path(), "configuration.yaml").unwrap();
    assert_eq!(yaml["other"]["radius"].as_u64(), Some(8));
    assert_eq!(yaml["other"]["yes"], Value::from("010"));
}
