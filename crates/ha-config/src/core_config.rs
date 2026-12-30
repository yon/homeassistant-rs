//! Core Home Assistant configuration
//!
//! Parses the `homeassistant:` section from configuration.yaml

use ha_core::unit_system::ConfiguredSystemName;
use serde::{de::DeserializeOwned, Deserialize, Deserializer, Serialize, Serializer};
use serde_yaml::Value;
use std::path::Path;

use crate::error::{ConfigError, ConfigResult};
use crate::loader::load_yaml;

/// Deserialize f64 that might be stored as a string (e.g., "41.123" instead of 41.123)
fn string_or_f64<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Number(n) => n.as_f64().ok_or_else(|| D::Error::custom("invalid number")),
        Value::String(s) => s
            .parse::<f64>()
            .map_err(|_| D::Error::custom("invalid number string")),
        Value::Null => Ok(0.0),
        _ => Err(D::Error::custom("expected number or string")),
    }
}

/// Deserialize i32 that might be stored as a string
fn string_or_i32<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Number(n) => Ok(n.as_i64().unwrap_or(0) as i32),
        Value::String(s) => s
            .parse::<i32>()
            .map_err(|_| D::Error::custom("invalid integer string")),
        Value::Null => Ok(0),
        _ => Err(D::Error::custom("expected integer or string")),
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
    #[serde(default = "default_name")]
    pub name: String,

    /// Latitude of the location
    #[serde(default, deserialize_with = "string_or_f64")]
    pub latitude: f64,

    /// Longitude of the location
    #[serde(default, deserialize_with = "string_or_f64")]
    pub longitude: f64,

    /// Elevation in meters
    #[serde(default, deserialize_with = "string_or_i32")]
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
    #[serde(default = "default_radius")]
    pub radius: i32,

    /// External URL for accessing HA
    #[serde(default)]
    pub external_url: Option<String>,

    /// Internal URL for accessing HA
    #[serde(default)]
    pub internal_url: Option<String>,

    /// Allowlist of external directories
    #[serde(default)]
    pub allowlist_external_dirs: Vec<String>,

    /// Allowlist of external URLs
    #[serde(default)]
    pub allowlist_external_urls: Vec<String>,

    /// Auth providers configuration
    #[serde(default)]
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

fn default_radius() -> i32 {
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
        let radius = take_setting(&mut section, "radius", "expected an integer")?;

        let mut config: Self =
            serde_yaml::from_value(section).map_err(|_| ConfigError::InvalidValue {
                key: "homeassistant".to_string(),
                reason: "check the types and formats of the settings in this section".to_string(),
            })?;
        if let Some(unit_system) = unit_system {
            config.unit_system = unit_system;
        }
        if let Some(radius) = radius {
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
