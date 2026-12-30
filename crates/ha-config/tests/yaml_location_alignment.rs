use ha_config::{ConfigError, CoreConfig};
use std::fs;

fn radius(document: &str) -> Result<u64, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("configuration.yaml"), document).unwrap();
    CoreConfig::load(dir.path()).map(|config| config.radius)
}

#[test]
fn utf8_bom_preserves_plain_radius_interpretation() {
    let actual = radius("\u{feff}homeassistant: {radius: 010}\n");
    assert!(matches!(actual, Ok(8)), "radius with BOM: {actual:?}");
}

#[test]
fn verbatim_string_tag_on_key_keeps_value_style() {
    let mismatches: Vec<_> = [
        (
            "section key",
            "!<tag:yaml.org,2002:str> homeassistant: {radius: 010}\n",
            8,
        ),
        (
            "radius key with plain value",
            "homeassistant: {!<tag:yaml.org,2002:str> radius: 010}\n",
            8,
        ),
        (
            "radius key with quoted value",
            "homeassistant: {!<tag:yaml.org,2002:str> radius: '010'}\n",
            10,
        ),
    ]
    .into_iter()
    .filter_map(|(case, document, expected)| {
        let actual = radius(document);
        (!matches!(actual, Ok(value) if value == expected)).then_some((case, expected, actual))
    })
    .collect();
    assert!(mismatches.is_empty(), "radius mismatches: {mismatches:?}");
}

#[test]
fn short_string_tags_on_both_keys_preserve_plain_radius() {
    let actual = radius("!!str homeassistant: {!!str radius: 010}\n");
    assert!(
        matches!(actual, Ok(8)),
        "radius with short tags: {actual:?}"
    );
}
