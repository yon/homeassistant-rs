//! Public configuration is an explicit subset of the checked server settings.

use serde::Serialize;

use crate::{CoreConfig, UnitSystem};

/// Selects the existing format details of a config response.
#[derive(Clone, Copy)]
pub enum ConfigApiSurface {
    /// JSON returned by `CoreConfig::to_api_response`.
    Helper,
    /// HTTP `GET /api/config`.
    Rest,
    /// WebSocket `get_config` result.
    WebSocket,
}

/// Public configuration shared by all config response serializers.
#[derive(Serialize)]
pub struct ConfigApiResponse {
    components: Vec<String>,
    config_dir: &'static str,
    config_source: &'static str,
    country: Option<String>,
    currency: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    debug: Option<bool>,
    elevation: i32,
    language: String,
    latitude: f64,
    location_name: String,
    longitude: f64,
    radius: u64,
    recovery_mode: bool,
    safe_mode: bool,
    state: &'static str,
    time_zone: String,
    unit_system: ConfigApiUnits,
    version: String,
}

#[derive(Serialize)]
struct ConfigApiUnits {
    accumulated_precipitation: String,
    // REST omits an unset area; the other surfaces have historically sent null.
    #[serde(skip_serializing_if = "Option::is_none")]
    area: Option<Option<String>>,
    length: String,
    mass: String,
    pressure: String,
    temperature: String,
    volume: String,
    wind_speed: String,
}

impl CoreConfig {
    /// Project checked settings into the public API view.
    pub fn public_api_response(
        &self,
        version: &str,
        components: &[String],
        surface: ConfigApiSurface,
    ) -> ConfigApiResponse {
        let UnitSystem {
            accumulated_precipitation,
            area,
            length,
            mass,
            pressure,
            temperature,
            volume,
            wind_speed,
        } = self.unit_system();
        let (debug, area) = match surface {
            ConfigApiSurface::Helper => (None, Some(area)),
            ConfigApiSurface::Rest => (Some(false), area.map(Some)),
            ConfigApiSurface::WebSocket => (Some(false), Some(area)),
        };

        ConfigApiResponse {
            components: components.to_vec(),
            config_dir: "/config",
            config_source: "yaml",
            country: self.country.clone(),
            currency: self.currency.clone(),
            debug,
            elevation: self.elevation,
            language: self.language.clone(),
            latitude: self.latitude,
            location_name: self.name.clone(),
            longitude: self.longitude,
            radius: self.radius,
            recovery_mode: false,
            safe_mode: false,
            state: "RUNNING",
            time_zone: self.time_zone.clone(),
            unit_system: ConfigApiUnits {
                accumulated_precipitation,
                area,
                length,
                mass,
                pressure,
                temperature,
                volume,
                wind_speed,
            },
            version: version.to_owned(),
        }
    }

    /// Serialize the public config response for an in-process caller.
    pub fn to_api_response(&self, version: &str, components: &[String]) -> serde_json::Value {
        serde_json::to_value(self.public_api_response(
            version,
            components,
            ConfigApiSurface::Helper,
        ))
        .expect("public config response contains only JSON-compatible fields")
    }
}
