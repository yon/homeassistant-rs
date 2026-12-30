//! Core Home Assistant configuration
//!
//! Parses the `homeassistant:` section from configuration.yaml

use ha_core::unit_system::ConfiguredSystemName;
use serde::{de::DeserializeOwned, Deserialize, Deserializer, Serialize, Serializer};
use serde_yaml::Value;
use std::ops::Range;
use std::path::Path;

use crate::error::{ConfigError, ConfigResult};
use crate::loader::load_yaml;

fn truncated_in_range(number: f64, range: Range<f64>) -> Option<f64> {
    let integer = number.trunc();
    range.contains(&integer).then_some(integer)
}

fn deserialize_coordinate<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Number(n) => n.as_f64().ok_or_else(|| D::Error::custom("invalid number")),
        Value::String(s) => s
            .trim()
            .parse::<f64>()
            .map_err(|_| D::Error::custom("invalid number string")),
        Value::Bool(flag) => Ok(f64::from(u8::from(flag))),
        Value::Null => Ok(0.0),
        _ => Err(D::Error::custom("expected a number, string, or boolean")),
    }
}

fn deserialize_elevation<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Number(n) if n.is_f64() => n
            .as_f64()
            .and_then(|number| {
                truncated_in_range(number, f64::from(i32::MIN)..f64::from(i32::MAX) + 1.0)
            })
            .map(|integer| integer as i32)
            .ok_or_else(|| D::Error::custom("expected a finite number in the signed 32-bit range")),
        Value::Number(n) => n
            .as_i64()
            .and_then(|integer| i32::try_from(integer).ok())
            .ok_or_else(|| D::Error::custom("integer out of range")),
        Value::String(s) => s
            .trim()
            .parse::<i32>()
            .map_err(|_| D::Error::custom("invalid integer string")),
        Value::Bool(flag) => Ok(i32::from(flag)),
        Value::Null => Ok(0),
        _ => Err(D::Error::custom("expected a number, string, or boolean")),
    }
}

fn location_name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    match Value::deserialize(deserializer)? {
        Value::String(name) => Ok(name),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        Value::Null => Ok("None".to_owned()),
        _ => Err(serde::de::Error::custom("expected a scalar name")),
    }
}

const EXPECTED_RADIUS: &str = "expected a nonnegative integer in the unsigned 64-bit range";

#[derive(Deserialize)]
#[serde(transparent)]
struct Radius(#[serde(deserialize_with = "deserialize_radius")] u64);

fn deserialize_radius<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    let radius = match Value::deserialize(deserializer)? {
        // A float rounds u64::MAX up to 2^64, so the upper bound is exclusive.
        Value::Number(n) if n.is_f64() => n
            .as_f64()
            .and_then(|number| truncated_in_range(number, 0.0..18_446_744_073_709_551_616.0))
            .map(|integer| integer as u64),
        Value::Number(n) => n.as_u64(),
        Value::String(text) => {
            let text = text.trim();
            text.parse()
                .ok()
                .or_else(|| (text.parse::<i64>().ok() == Some(0)).then_some(0))
        }
        Value::Bool(flag) => Some(u64::from(flag)),
        _ => None,
    };
    radius.ok_or_else(|| serde::de::Error::custom(EXPECTED_RADIUS))
}

fn string_or_list<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    fn string<E: serde::de::Error>(value: Value) -> Result<String, E> {
        match value {
            Value::String(text) => Ok(text),
            _ => Err(E::custom("expected a string")),
        }
    }
    match Value::deserialize(deserializer)? {
        Value::Null => Ok(Vec::new()),
        Value::Sequence(values) => values.into_iter().map(string).collect(),
        value => string(value).map(|text| vec![text]),
    }
}

fn allowlist_urls<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    string_or_list(deserializer)?
        .into_iter()
        .map(|value| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Err(serde::de::Error::custom("expected a nonempty URL"));
            }
            Ok(trimmed.to_owned())
        })
        .collect()
}

fn auth_providers<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Value>, D::Error> {
    match Value::deserialize(deserializer)? {
        Value::Null => Ok(Vec::new()),
        Value::Sequence(providers) => Ok(providers),
        // Only the stock built-in provider has a verified singleton contract here.
        // Existing sequences remain opaque and this does not activate providers.
        Value::Mapping(provider)
            if matches!(provider.get("type"), Some(Value::String(kind)) if kind == "homeassistant")
                && !provider.contains_key("id")
                && matches!(provider.get("name"), None | Some(Value::String(_))) =>
        {
            Ok(vec![Value::Mapping(provider)])
        }
        _ => Err(serde::de::Error::custom(
            "expected a provider list or a built-in provider mapping",
        )),
    }
}

/// Unit system configuration
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UnitSystem {
    pub length: String,
    pub accumulated_precipitation: String,
    pub mass: String,
    pub pressure: String,
    pub temperature: String,
    pub volume: String,
    pub wind_speed: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
}

impl UnitSystem {
    /// Create metric unit system
    pub fn metric() -> Self {
        Self::builtin(ha_core::unit_system::SystemKind::Metric)
    }

    /// Create imperial unit system
    pub fn imperial() -> Self {
        Self::builtin(ha_core::unit_system::SystemKind::UsCustomary)
    }

    fn builtin(kind: ha_core::unit_system::SystemKind) -> Self {
        use ha_core::unit_system::{DefaultUnit, UnitSystem as DomainUnitSystem};

        let units = DomainUnitSystem::builtin(kind);
        let label = |field| units.default_unit(field).to_owned();
        Self {
            length: label(DefaultUnit::Length),
            accumulated_precipitation: label(DefaultUnit::AccumulatedPrecipitation),
            mass: label(DefaultUnit::Mass),
            pressure: label(DefaultUnit::Pressure),
            temperature: label(DefaultUnit::Temperature),
            volume: label(DefaultUnit::Volume),
            wind_speed: label(DefaultUnit::WindSpeed),
            area: Some(label(DefaultUnit::Area)),
        }
    }
}

/// Core Home Assistant configuration from the `homeassistant:` section
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreConfig {
    /// Name of the location (e.g., "Home")
    #[serde(default = "default_name", deserialize_with = "location_name")]
    pub name: String,

    /// Latitude of the location
    #[serde(default, deserialize_with = "deserialize_coordinate")]
    pub latitude: f64,

    /// Longitude of the location
    #[serde(default, deserialize_with = "deserialize_coordinate")]
    pub longitude: f64,

    /// Elevation in meters
    #[serde(default, deserialize_with = "deserialize_elevation")]
    pub elevation: i32,

    /// Unit system name or custom units
    #[serde(default, skip_serializing_if = "UnitSystemConfig::is_omitted")]
    pub unit_system: UnitSystemConfig,

    /// Time zone (e.g., "America/Los_Angeles")
    #[serde(default = "default_time_zone")]
    pub time_zone: String,

    /// Currency code (e.g., "USD")
    #[serde(default = "default_currency")]
    pub currency: String,

    /// Country code (e.g., "US")
    #[serde(default)]
    pub country: Option<String>,

    /// Language code (e.g., "en")
    #[serde(default = "default_language")]
    pub language: String,

    /// Radius around home zone in meters
    #[serde(default = "default_radius", deserialize_with = "deserialize_radius")]
    pub radius: u64,

    /// External URL for accessing HA
    #[serde(default)]
    pub external_url: Option<String>,

    /// Internal URL for accessing HA
    #[serde(default)]
    pub internal_url: Option<String>,

    /// Allowlist of external directories
    #[serde(default, deserialize_with = "string_or_list")]
    pub allowlist_external_dirs: Vec<String>,

    /// Allowlist of external URLs
    #[serde(default, deserialize_with = "allowlist_urls")]
    pub allowlist_external_urls: Vec<String>,

    /// Auth providers configuration
    #[serde(default, deserialize_with = "auth_providers")]
    pub auth_providers: Vec<Value>,
}

/// Unit system configuration: omitted, named or custom.
#[derive(Debug, Clone, Default)]
pub enum UnitSystemConfig {
    /// Omitted setting, which defaults to metric
    #[default]
    Metric,
    /// Exact configured system name
    Named(ConfiguredSystemName),
    /// Full custom unit system
    Custom(UnitSystem),
}

const EXPECTED_UNIT_SYSTEM: &str =
    "expected `metric`, `us_customary`, `imperial`, or a custom unit map";

impl<'de> Deserialize<'de> for UnitSystemConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;

        match Value::deserialize(deserializer)? {
            // The loader may have substituted a secret or environment value.
            Value::String(name) => name
                .parse()
                .map(Self::Named)
                .map_err(|_| D::Error::custom(EXPECTED_UNIT_SYSTEM)),
            mapping @ Value::Mapping(_) => serde_yaml::from_value(mapping)
                .map(Self::Custom)
                .map_err(|_| D::Error::custom(EXPECTED_UNIT_SYSTEM)),
            _ => Err(D::Error::custom(EXPECTED_UNIT_SYSTEM)),
        }
    }
}

impl Serialize for UnitSystemConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Custom(units) => units.serialize(serializer),
            Self::Metric => ConfiguredSystemName::Metric.serialize(serializer),
            Self::Named(name) => name.serialize(serializer),
        }
    }
}

impl UnitSystemConfig {
    fn is_omitted(&self) -> bool {
        matches!(self, Self::Metric)
    }

    /// Convert to the full UnitSystem struct
    pub fn to_unit_system(&self) -> UnitSystem {
        match self {
            Self::Custom(custom) => custom.clone(),
            Self::Metric => UnitSystem::metric(),
            Self::Named(name) => UnitSystem::builtin((*name).into()),
        }
    }
}

fn default_name() -> String {
    "Home".to_string()
}

fn default_time_zone() -> String {
    "UTC".to_string()
}

fn default_currency() -> String {
    "USD".to_string()
}

fn default_language() -> String {
    "en".to_string()
}

fn default_radius() -> u64 {
    100
}

impl Default for CoreConfig {
    fn default() -> Self {
        Self {
            name: default_name(),
            latitude: 0.0,
            longitude: 0.0,
            elevation: 0,
            unit_system: UnitSystemConfig::Metric,
            time_zone: default_time_zone(),
            currency: default_currency(),
            country: None,
            language: default_language(),
            radius: default_radius(),
            external_url: None,
            internal_url: None,
            allowlist_external_dirs: Vec::new(),
            allowlist_external_urls: Vec::new(),
            auth_providers: Vec::new(),
        }
    }
}

// Stock normalizes a falsy top-level section to an empty mapping. It does not
// apply that rule to the document itself or to fields within a section.
fn empty_section(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(string) => string.is_empty(),
        Value::Sequence(sequence) => sequence.is_empty(),
        Value::Mapping(mapping) => mapping.is_empty(),
        _ => false,
    }
}

fn take_setting<T: DeserializeOwned>(
    section: &mut Value,
    field: &str,
    expected: &str,
) -> ConfigResult<Option<T>> {
    section
        .as_mapping_mut()
        .and_then(|mapping| mapping.remove(field))
        .map(|value| {
            // Serde errors can quote a resolved secret or environment value.
            serde_yaml::from_value(value).map_err(|_| ConfigError::InvalidValue {
                key: format!("homeassistant.{field}"),
                reason: expected.to_string(),
            })
        })
        .transpose()
}

impl CoreConfig {
    /// Load core configuration from a config directory
    pub fn load(config_dir: impl AsRef<Path>) -> ConfigResult<Self> {
        let config_dir = config_dir.as_ref();
        let yaml = load_yaml(config_dir, "configuration.yaml")?;

        Self::from_yaml(&yaml)
    }

    /// Parse core configuration from YAML value
    pub fn from_yaml(yaml: &Value) -> ConfigResult<Self> {
        if yaml.is_null() {
            return Ok(Self::default());
        }
        let mapping = yaml.as_mapping().ok_or_else(|| ConfigError::InvalidValue {
            key: "root".to_string(),
            reason: "configuration must be a mapping".to_string(),
        })?;

        let Some(section) = mapping
            .get("homeassistant")
            .filter(|value| !empty_section(value))
        else {
            return Ok(Self::default());
        };
        let mut section = section.clone();

        let unit_system = take_setting(&mut section, "unit_system", EXPECTED_UNIT_SYSTEM)?;
        let radius = take_setting::<Radius>(&mut section, "radius", EXPECTED_RADIUS)?;

        let mut config: Self =
            serde_yaml::from_value(section).map_err(|_| ConfigError::InvalidValue {
                key: "homeassistant".to_string(),
                reason: "check the types and formats of the settings in this section".to_string(),
            })?;
        if let Some(unit_system) = unit_system {
            config.unit_system = unit_system;
        }
        if let Some(Radius(radius)) = radius {
            config.radius = radius;
        }

        Ok(config)
    }

    /// Get the resolved unit system
    pub fn unit_system(&self) -> UnitSystem {
        self.unit_system.to_unit_system()
    }

    /// Convert to the API response format for /api/config
    pub fn to_api_response(&self, version: &str, components: &[String]) -> serde_json::Value {
        let unit_system = self.unit_system();

        serde_json::json!({
            "latitude": self.latitude,
            "longitude": self.longitude,
            "elevation": self.elevation,
            "unit_system": {
                "length": unit_system.length,
                "accumulated_precipitation": unit_system.accumulated_precipitation,
                "mass": unit_system.mass,
                "pressure": unit_system.pressure,
                "temperature": unit_system.temperature,
                "volume": unit_system.volume,
                "wind_speed": unit_system.wind_speed,
                "area": unit_system.area,
            },
            "location_name": self.name,
            "time_zone": self.time_zone,
            "components": components,
            "config_dir": "/config",
            "allowlist_external_dirs": self.allowlist_external_dirs,
            "allowlist_external_urls": self.allowlist_external_urls,
            "version": version,
            "config_source": "yaml",
            "recovery_mode": false,
            "safe_mode": false,
            "state": "RUNNING",
            "external_url": self.external_url,
            "internal_url": self.internal_url,
            "currency": self.currency,
            "country": self.country,
            "language": self.language,
            "radius": self.radius,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = CoreConfig::default();
        assert_eq!(config.name, "Home");
        assert_eq!(config.latitude, 0.0);
        assert_eq!(config.time_zone, "UTC");
        assert_eq!(config.unit_system().temperature, "°C");
    }

    #[test]
    fn test_metric_unit_system() {
        let units = UnitSystem::metric();
        assert_eq!(units.temperature, "°C");
        assert_eq!(units.mass, "g");
        assert_eq!(units.wind_speed, "m/s");
    }

    #[test]
    fn test_imperial_unit_system() {
        let units = UnitSystem::imperial();
        assert_eq!(units.temperature, "°F");
        assert_eq!(units.mass, "lb");
        assert_eq!(units.wind_speed, "mph");
    }

    #[test]
    fn test_parse_from_yaml() {
        let yaml: Value = serde_yaml::from_str(
            r#"
homeassistant:
  name: Test Home
  latitude: 51.5074
  longitude: -0.1278
  elevation: 11
  unit_system: metric
  time_zone: UTC
  currency: USD
  country: US
"#,
        )
        .unwrap();

        let config = CoreConfig::from_yaml(&yaml).unwrap();
        assert_eq!(config.name, "Test Home");
        assert_eq!(config.latitude, 51.5074);
        assert_eq!(config.longitude, -0.1278);
        assert_eq!(config.elevation, 11);
        assert_eq!(config.time_zone, "UTC");
        assert_eq!(config.currency, "USD");
        assert_eq!(config.country, Some("US".to_string()));
        assert_eq!(config.unit_system().temperature, "°C");
    }

    #[test]
    fn legacy_imperial_yaml_round_trips_without_losing_the_alias() {
        let mut yaml: Value =
            serde_yaml::from_str("homeassistant:\n  unit_system: imperial\n").unwrap();
        let config = CoreConfig::from_yaml(&yaml).unwrap();
        assert_eq!(config.unit_system().temperature, "°F");

        yaml["homeassistant"] = serde_yaml::to_value(config).unwrap();
        assert_eq!(
            yaml["homeassistant"]["unit_system"],
            Value::from("imperial")
        );

        let reloaded = CoreConfig::from_yaml(&yaml).unwrap();
        let section = serde_yaml::to_value(reloaded).unwrap();
        assert_eq!(section["unit_system"], Value::from("imperial"));
    }

    #[test]
    fn yaml_rejects_uppercase_and_mixed_case_system_names() {
        let cases = [
            "METRIC",
            "US_CUSTOMARY",
            "IMPERIAL",
            "Us_Customary",
            "Imperial",
        ];
        let not_rejected: Vec<_> = cases
            .into_iter()
            .filter(|name| {
                let yaml =
                    serde_yaml::from_str(&format!("homeassistant:\n  unit_system: {name}\n"))
                        .unwrap();
                !matches!(
                    CoreConfig::from_yaml(&yaml),
                    Err(ConfigError::InvalidValue { .. })
                )
            })
            .collect();
        assert!(not_rejected.is_empty(), "not rejected: {not_rejected:?}");
    }

    #[test]
    fn yaml_rejects_unknown_system_names_before_resolving_defaults() {
        let yaml = serde_yaml::from_str("homeassistant:\n  unit_system: K\n").unwrap();
        assert!(matches!(
            CoreConfig::from_yaml(&yaml),
            Err(ConfigError::InvalidValue { .. })
        ));
    }

    #[test]
    fn omitted_yaml_system_uses_metric_defaults() {
        let yaml = serde_yaml::from_str("homeassistant:\n  name: Home\n").unwrap();
        let config = CoreConfig::from_yaml(&yaml).unwrap();
        assert_eq!(config.unit_system().temperature, "°C");
    }

    #[test]
    fn yaml_custom_unit_map_keeps_its_configured_units() {
        let yaml: Value = serde_yaml::from_str(
            r#"
homeassistant:
  unit_system:
    length: m
    accumulated_precipitation: cm
    mass: kg
    pressure: hPa
    temperature: °C
    volume: m³
    wind_speed: m/s
"#,
        )
        .unwrap();
        let config = CoreConfig::from_yaml(&yaml).unwrap();
        assert_eq!(
            serde_yaml::to_value(config.unit_system()).unwrap(),
            yaml["homeassistant"]["unit_system"]
        );
    }

    #[test]
    fn canonical_us_customary_yaml_uses_us_units_in_the_config_response() {
        let yaml = serde_yaml::from_str("homeassistant:\n  unit_system: us_customary\n").unwrap();
        let config = CoreConfig::from_yaml(&yaml).unwrap();
        let response = config.to_api_response("test", &[]);
        assert_eq!(
            response["unit_system"],
            serde_json::json!({
                "accumulated_precipitation": "in", "area": "ft²", "length": "mi",
                "mass": "lb", "pressure": "psi", "temperature": "°F",
                "volume": "gal", "wind_speed": "mph"
            })
        );
    }

    fn decode_core_setting(setting: &str) -> ConfigResult<CoreConfig> {
        let yaml = serde_yaml::from_str(&format!("homeassistant:\n  {setting}\n")).unwrap();
        CoreConfig::from_yaml(&yaml)
    }

    #[test]
    fn radius_coerces_stock_yaml_numbers_and_decimal_strings() {
        let wrong: Vec<_> = [
            ("10", 10),
            ("\"10\"", 10),
            ("0", 0),
            ("\"0\"", 0),
            ("\" +10 \"", 10),
            ("10.75", 10),
            ("-0.25", 0),
            ("true", 1),
            ("2147483648", 2_147_483_648),
            ("\"2147483648\"", 2_147_483_648),
            ("9007199254740993", 9_007_199_254_740_993),
            ("18446744073709551615", u64::MAX),
            ("\"18446744073709551615\"", u64::MAX),
        ]
        .into_iter()
        .filter(|(input, expected)| {
            !matches!(decode_core_setting(&format!("radius: {input}")), Ok(config) if config.to_api_response("test", &[])["radius"].as_u64() == Some(*expected))
        })
        .collect();
        assert!(
            wrong.is_empty(),
            "radius did not preserve these configured values: {wrong:?}"
        );
    }

    #[test]
    fn radius_rejects_negative_malformed_and_out_of_range_values_at_the_field() {
        let wrong: Vec<_> = [
            "-10",
            "\"-10\"",
            "null",
            "\"10.75\"",
            ".inf",
            "\"18446744073709551616\"",
            "18446744073709551616.0",
        ]
        .into_iter()
        .filter(|input| {
            !matches!(
                decode_core_setting(&format!("radius: {input}")),
                Err(ConfigError::InvalidValue { key, reason })
                    if key == "homeassistant.radius" && reason.contains("integer")
            )
        })
        .collect();
        assert!(
            wrong.is_empty(),
            "radius did not reject these at the field: {wrong:?}"
        );
    }

    #[test]
    fn bare_yaml_radius_above_u64_cannot_wrap_into_a_valid_configuration() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("configuration.yaml"),
            "homeassistant:\n  radius: 18446744073709551616\n",
        )
        .unwrap();
        match CoreConfig::load(dir.path()) {
            Err(ConfigError::ParseYaml { .. }) => (),
            Err(ConfigError::InvalidValue { key, .. }) if key == "homeassistant.radius" => (),
            _ => panic!("a bare integer above u64 must fail before it becomes a radius"),
        }
    }

    #[test]
    fn radius_reads_secret_and_environment_values_in_an_included_section() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("configuration.yaml"),
            "homeassistant: !include home.yaml\n",
        )
        .unwrap();
        std::fs::write(root.join("secrets.yaml"), "meters: \"10\"\n").unwrap();
        let key = format!("HA_CONFIG_TEST_RADIUS_{}", std::process::id());
        let rejected: Vec<_> = [
            ("!secret meters".to_owned(), 10),
            (format!("!env_var {key} 20"), 20),
        ]
        .into_iter()
        .filter(|(value, expected)| {
            std::fs::write(root.join("home.yaml"), format!("radius: {value}\n")).unwrap();
            !matches!(CoreConfig::load(root), Ok(config) if config.radius == *expected)
        })
        .collect();
        assert!(
            rejected.is_empty(),
            "valid resolved radius rejected: {rejected:?}"
        );
    }

    #[test]
    fn radius_rejects_unresolved_yaml_tags_in_included_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("configuration.yaml"),
            "homeassistant: !include home.yaml\n",
        )
        .unwrap();
        std::fs::write(root.join("home.yaml"), "radius: !unknown 10\n").unwrap();
        assert!(matches!(
            CoreConfig::load(root),
            Err(ConfigError::InvalidValue { key, .. }) if key == "homeassistant.radius"
        ));
    }

    #[test]
    fn quoted_coordinates_accept_surrounding_whitespace() {
        let latitude = decode_core_setting("latitude: \" -23.45 \"").map(|config| config.latitude);
        let longitude =
            decode_core_setting("longitude: \" 123.45 \"").map(|config| config.longitude);
        assert!(
            matches!(latitude, Ok(-23.45)) && matches!(longitude, Ok(123.45)),
            "latitude: {latitude:?}, longitude: {longitude:?}"
        );
    }

    #[test]
    fn quoted_elevation_accepts_surrounding_whitespace() {
        let config = decode_core_setting("elevation: \" -11 \"").unwrap();
        assert_eq!(config.elevation, -11);
    }

    #[test]
    fn elevation_rejects_values_that_would_wrap_to_a_different_height() {
        let wrong: Vec<_> = ["2147483648", "-2147483649", "18446744073709551615"]
            .into_iter()
            .filter(|input| decode_core_setting(&format!("elevation: {input}")).is_ok())
            .collect();
        assert!(
            wrong.is_empty(),
            "out of range elevations accepted: {wrong:?}"
        );
    }

    #[test]
    fn numeric_location_name_is_retained_as_text_without_rewriting_quoted_names() {
        let quoted = decode_core_setting("name: \" 0101 \"").unwrap();
        assert_eq!(quoted.name, " 0101 ");
        let numeric = decode_core_setting("name: 101").unwrap();
        assert_eq!(numeric.name, "101");
    }

    #[test]
    fn single_external_directory_is_retained_as_one_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("public export");
        std::fs::create_dir(&path).unwrap();
        let value = serde_json::to_string(path.to_str().unwrap()).unwrap();
        let config = decode_core_setting(&format!("allowlist_external_dirs: {value}")).unwrap();
        assert_eq!(config.allowlist_external_dirs, [path.to_str().unwrap()]);
    }

    #[test]
    fn scalar_and_list_external_urls_trim_the_same_entry() {
        let wrong: Vec<_> = [
            "allowlist_external_urls: \" https://example.com/export \"",
            "allowlist_external_urls: [\" https://example.com/export \"]",
        ]
        .into_iter()
        .filter(|setting| {
            !matches!(decode_core_setting(setting), Ok(config)
                if config.allowlist_external_urls == ["https://example.com/export"])
        })
        .collect();
        assert!(
            wrong.is_empty(),
            "URL should be one trimmed entry: {wrong:?}"
        );
    }

    #[test]
    fn whitespace_only_external_urls_are_invalid_in_both_forms() {
        let wrong: Vec<_> = [
            "allowlist_external_urls: \"   \"",
            "allowlist_external_urls: [https://example.com/export, \"   \"]",
        ]
        .into_iter()
        .filter(|setting| decode_core_setting(setting).is_ok())
        .collect();
        assert!(
            wrong.is_empty(),
            "blank allowlist entry was accepted: {wrong:?}"
        );
    }

    #[test]
    fn included_builtin_auth_provider_mapping_is_retained_as_one_entry() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("configuration.yaml"),
            "homeassistant:\n  auth_providers: !include auth.yaml\n",
        )
        .unwrap();
        let provider = "type: homeassistant\nname: \" House login \"\n";
        std::fs::write(root.join("auth.yaml"), provider).unwrap();
        let config = CoreConfig::load(root).unwrap();
        assert_eq!(
            config.auth_providers,
            [serde_yaml::from_str::<Value>(provider).unwrap()]
        );
    }

    #[test]
    fn auth_normalization_does_not_promote_invalid_single_entries_or_substituted_text() {
        for invalid in [
            "homeassistant",
            "{name: Missing type}",
            "{type: 123}",
            "{type: insecure_example}",
            "{type: homeassistant, name: 123}",
            "{type: homeassistant, id: disallowed}",
        ] {
            assert!(
                decode_core_setting(&format!("auth_providers: {invalid}")).is_err(),
                "invalid auth entry accepted: {invalid}"
            );
        }

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("configuration.yaml"),
            "homeassistant:\n  auth_providers: !secret provider_text\n",
        )
        .unwrap();
        let marker = "SYNTHETIC_PRIVATE_AUTH_NAME";
        std::fs::write(
            root.join("secrets.yaml"),
            format!("provider_text: '{{type: homeassistant, name: {marker}}}'\n"),
        )
        .unwrap();
        let Err(error) = CoreConfig::load(root) else {
            panic!("secret text was interpreted as a provider mapping");
        };
        assert!(!error.to_string().contains(marker));
        assert!(!format!("{error:?}").contains(marker));
        assert!(std::error::Error::source(&error).is_none());
    }

    #[test]
    fn omitted_null_and_list_forms_keep_their_existing_shapes() {
        let config = decode_core_setting("name: Test").unwrap();
        assert_eq!(config.radius, 100);
        assert!(config.allowlist_external_dirs.is_empty());
        assert!(config.allowlist_external_urls.is_empty());
        assert!(config.auth_providers.is_empty());

        let section = serde_yaml::from_str(
            "homeassistant:\n  allowlist_external_dirs: null\n  allowlist_external_urls: null\n  auth_providers: null\n",
        )
        .unwrap();
        let config = CoreConfig::from_yaml(&section).unwrap();
        assert!(config.allowlist_external_dirs.is_empty());
        assert!(config.allowlist_external_urls.is_empty());
        assert!(config.auth_providers.is_empty());

        let config = decode_core_setting(
            "allowlist_external_urls: [https://example.net/b, https://example.org/a]",
        )
        .unwrap();
        assert_eq!(
            config.allowlist_external_urls,
            ["https://example.net/b", "https://example.org/a"]
        );
    }

    #[test]
    fn null_location_name_is_retained_as_stock_text() {
        assert_eq!(decode_core_setting("name: null").unwrap().name, "None");
    }

    #[test]
    fn boolean_location_names_use_stock_spelling_and_leave_quoted_text_alone() {
        for (setting, expected) in [
            ("name: true", "True"),
            ("name: false", "False"),
            ("name: \" false \"", " false "),
        ] {
            let config = decode_core_setting(setting).unwrap();
            assert_eq!(config.name, expected, "{setting}");
        }
    }

    #[test]
    fn location_name_does_not_stringify_yaml_collections() {
        for setting in ["name: [101, 102]", "name: {unit: 101}"] {
            assert!(decode_core_setting(setting).is_err(), "{setting}");
        }
    }

    #[test]
    fn boolean_coordinates_keep_their_stock_numeric_values() {
        for (setting, expected) in [
            ("longitude: true", (0.0, 1.0)),
            ("longitude: false", (0.0, 0.0)),
            ("latitude: true", (1.0, 0.0)),
            ("latitude: false", (0.0, 0.0)),
        ] {
            let config = decode_core_setting(setting).unwrap();
            assert_eq!((config.latitude, config.longitude), expected, "{setting}");
        }
    }

    #[test]
    fn boolean_elevation_coerces_to_zero_or_one() {
        for (setting, expected) in [("elevation: true", 1), ("elevation: false", 0)] {
            assert_eq!(
                decode_core_setting(setting).unwrap().elevation,
                expected,
                "{setting}"
            );
        }
    }

    #[test]
    fn fractional_elevation_truncates_toward_zero_before_checking_the_signed_limit() {
        let wrong: Vec<_> = [
            ("120.9", 120),
            ("-120.9", -120),
            ("-0.25", 0),
            ("2147483647.75", i32::MAX),
            ("-2147483648.75", i32::MIN),
        ]
        .into_iter()
        .filter(|(input, expected)| {
            !matches!(decode_core_setting(&format!("elevation: {input}")), Ok(config) if config.elevation == *expected)
        })
        .collect();
        assert!(
            wrong.is_empty(),
            "elevation did not truncate toward zero: {wrong:?}"
        );
    }

    #[test]
    fn nonfinite_and_out_of_range_fractional_elevation_cannot_become_zero_or_wrap() {
        let wrong: Vec<_> = [".nan", ".inf", "-.inf", "2147483648.75", "-2147483649.75"]
            .into_iter()
            .filter(|input| {
                !matches!(
                    decode_core_setting(&format!("elevation: {input}")),
                    Err(ConfigError::InvalidValue { .. })
                )
            })
            .collect();
        assert!(wrong.is_empty(), "invalid elevation decoded: {wrong:?}");
    }

    #[test]
    fn test_to_api_response() {
        let config = CoreConfig {
            name: "Test".to_string(),
            latitude: 1.0,
            longitude: 2.0,
            elevation: 10,
            ..Default::default()
        };

        let response = config.to_api_response("2026.1.1", &["api".to_string()]);
        assert_eq!(response["location_name"], "Test");
        assert_eq!(response["latitude"], 1.0);
        assert_eq!(response["elevation"], 10);
    }
}
