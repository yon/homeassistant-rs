//! Core Home Assistant configuration
//!
//! Parses the `homeassistant:` section from configuration.yaml

use serde::{Deserialize, Deserializer, Serialize};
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

    /// Unit system (metric or imperial)
    #[serde(default)]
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

/// Unit system configuration - can be "metric", "imperial", or custom
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(untagged)]
pub enum UnitSystemConfig {
    /// Named unit system
    #[default]
    Metric,
    /// Custom unit system name
    Named(String),
    /// Full custom unit system
    Custom(UnitSystem),
}

impl UnitSystemConfig {
    /// Convert to the full UnitSystem struct
    pub fn to_unit_system(&self) -> UnitSystem {
        match self {
            UnitSystemConfig::Custom(custom) => custom.clone(),
            UnitSystemConfig::Metric => UnitSystem::metric(),
            UnitSystemConfig::Named(name) => UnitSystem::builtin(
                ha_core::unit_system::SystemKind::from_config(name).unwrap_or_default(),
            ),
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

impl CoreConfig {
    /// Load core configuration from a config directory
    pub fn load(config_dir: impl AsRef<Path>) -> ConfigResult<Self> {
        let config_dir = config_dir.as_ref();
        let yaml = load_yaml(config_dir, "configuration.yaml")?;

        Self::from_yaml(&yaml)
    }

    /// Parse core configuration from YAML value
    pub fn from_yaml(yaml: &Value) -> ConfigResult<Self> {
        let mapping = yaml.as_mapping().ok_or_else(|| ConfigError::InvalidValue {
            key: "root".to_string(),
            reason: "configuration must be a mapping".to_string(),
        })?;

        // Get the homeassistant section, or use defaults
        let ha_section = mapping
            .get(Value::String("homeassistant".to_string()))
            .cloned()
            .unwrap_or(Value::Mapping(serde_yaml::Mapping::new()));

        // Parse the homeassistant section
        let config: CoreConfig =
            serde_yaml::from_value(ha_section).map_err(|e| ConfigError::InvalidValue {
                key: "homeassistant".to_string(),
                reason: e.to_string(),
            })?;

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
    }

    #[test]
    fn test_unit_system_from_string() {
        let yaml: Value = serde_yaml::from_str(
            r#"
homeassistant:
  unit_system: imperial
"#,
        )
        .unwrap();

        let config = CoreConfig::from_yaml(&yaml).unwrap();
        let units = config.unit_system();
        assert_eq!(units.temperature, "°F");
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
