//! Household unit defaults and sensor display unit preferences.

use std::str::FromStr;

use serde::de::value::{Error as DeserializeError, StrDeserializer};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::units::{
    enum_catalog, trim_json_whitespace, Conversion, ConversionError, ConvertedReading,
    RawConvertedReading, RawReadingError, RawReadingToken, Reading, UnitFamily,
};

mod preferences;

#[cfg(test)]
mod tests;

/// The two built-in systems. Configuration aliases are resolved separately.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SystemKind {
    #[default]
    Metric,
    UsCustomary,
}

/// A name as written in configuration, including the deprecated alias.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfiguredSystemName {
    Metric,
    UsCustomary,
    Imperial,
}

/// A key not recognized by the requested unit system lookup.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("`{}` is not a valid unit system key", .0.as_deref().unwrap_or("None"))]
pub struct UnknownSystem(pub Option<String>);

impl FromStr for ConfiguredSystemName {
    type Err = UnknownSystem;

    fn from_str(key: &str) -> Result<Self, Self::Err> {
        Self::deserialize(StrDeserializer::<DeserializeError>::new(key))
            .map_err(|_| UnknownSystem(Some(key.to_owned())))
    }
}

impl From<ConfiguredSystemName> for SystemKind {
    fn from(name: ConfiguredSystemName) -> Self {
        match name {
            ConfiguredSystemName::Metric => Self::Metric,
            ConfiguredSystemName::UsCustomary | ConfiguredSystemName::Imperial => Self::UsCustomary,
        }
    }
}

impl SystemKind {
    /// Resolve an exact canonical key; the deprecated configuration alias is invalid here.
    pub fn lookup(key: Option<&str>) -> Result<Self, UnknownSystem> {
        let Some(key) = key else {
            return Err(UnknownSystem(None));
        };
        match key.parse::<ConfiguredSystemName>()? {
            ConfiguredSystemName::Imperial => Err(UnknownSystem(Some(key.to_owned()))),
            name @ (ConfiguredSystemName::Metric | ConfiguredSystemName::UsCustomary) => {
                Ok(name.into())
            }
        }
    }

    /// Resolve an exact configured system name, including the historical alias.
    pub fn from_config(key: &str) -> Result<Self, UnknownSystem> {
        key.parse::<ConfiguredSystemName>().map(Self::from)
    }
}

/// A sensor device class with a built-in display preference policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SensorDeviceClass {
    Area,
    AtmosphericPressure,
    Distance,
    Gas,
    Precipitation,
    PrecipitationIntensity,
    Pressure,
    Radon,
    Speed,
    Volume,
    VolumeFlowRate,
    Water,
    WindSpeed,
}

/// An external class without a built-in preference policy.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("no built-in sensor unit policy for {0:?}")]
pub struct UnknownSensorClass(pub String);

impl FromStr for SensorDeviceClass {
    type Err = UnknownSensorClass;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "area" => Ok(Self::Area),
            "atmospheric_pressure" => Ok(Self::AtmosphericPressure),
            "distance" => Ok(Self::Distance),
            "gas" => Ok(Self::Gas),
            "precipitation" => Ok(Self::Precipitation),
            "precipitation_intensity" => Ok(Self::PrecipitationIntensity),
            "pressure" => Ok(Self::Pressure),
            "radon" => Ok(Self::Radon),
            "speed" => Ok(Self::Speed),
            "volume" => Ok(Self::Volume),
            "volume_flow_rate" => Ok(Self::VolumeFlowRate),
            "water" => Ok(Self::Water),
            "wind_speed" => Ok(Self::WindSpeed),
            _ => Err(UnknownSensorClass(value.to_owned())),
        }
    }
}

impl SensorDeviceClass {
    /// Recognized native labels for this class. Catalog membership is independent of preference.
    pub fn allowed_units(self) -> Vec<&'static str> {
        self.labels().collect()
    }

    fn labels(self) -> impl Iterator<Item = &'static str> {
        let groups: &[_] = match self {
            Self::Area => &["UnitOfArea"],
            Self::AtmosphericPressure | Self::Pressure => &["UnitOfPressure"],
            Self::Distance | Self::Precipitation => &["UnitOfLength"],
            Self::Gas | Self::Volume | Self::Water => &["UnitOfVolume"],
            Self::PrecipitationIntensity => &["UnitOfVolumetricFlux"],
            Self::Radon => &["UnitOfRadiationConcentration"],
            Self::Speed => &["UnitOfSpeed", "UnitOfVolumetricFlux"],
            Self::VolumeFlowRate => &["UnitOfVolumeFlowRate"],
            Self::WindSpeed => &["UnitOfSpeed"],
        };
        enum_catalog()
            .iter()
            .filter(move |entry| groups.contains(&entry.name))
            .flat_map(|entry| entry.members.iter().map(|member| member.value))
            .filter(move |label| match self {
                Self::Gas => matches!(*label, "CCF" | "MCF" | "ft³" | "m³" | "L"),
                Self::Precipitation => matches!(*label, "cm" | "mm" | "in"),
                Self::Water => matches!(*label, "CCF" | "MCF" | "ft³" | "m³" | "L" | "gal"),
                _ => true,
            })
    }
}

/// A household default slot, distinct from a sensor device class.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DefaultUnit {
    AccumulatedPrecipitation,
    Area,
    Length,
    Mass,
    Pressure,
    Temperature,
    Volume,
    WindSpeed,
}

impl DefaultUnit {
    fn converter(self) -> UnitFamily {
        match self {
            Self::AccumulatedPrecipitation | Self::Length => UnitFamily::Distance,
            Self::Area => UnitFamily::Area,
            Self::Mass => UnitFamily::Mass,
            Self::Pressure => UnitFamily::Pressure,
            Self::Temperature => UnitFamily::Temperature,
            Self::Volume => UnitFamily::Volume,
            Self::WindSpeed => UnitFamily::Speed,
        }
    }

    fn validate(self, label: &str) -> Result<&'static str, InvalidDefault> {
        // Configured household defaults have narrower limits than reading conversion.
        let canonical = match self {
            Self::Mass => ["g", "kg", "oz", "lb"]
                .into_iter()
                .find(|&unit| unit == label),
            Self::Temperature => ["°C", "°F"].into_iter().find(|&unit| unit == label),
            _ => self
                .converter()
                .valid_units()
                .iter()
                .flatten()
                .copied()
                .find(|&unit| unit == label),
        };
        canonical.ok_or_else(|| InvalidDefault {
            field: self,
            unit: label.to_owned(),
        })
    }
}

/// An invalid custom default; the field identifies its expected category.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("{unit:?} is not a recognized {field:?} default unit")]
pub struct InvalidDefault {
    pub field: DefaultUnit,
    pub unit: String,
}

/// External labels for all eight required defaults. These are validated as a group.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DefaultLabels<'a> {
    pub accumulated_precipitation: &'a str,
    pub area: &'a str,
    pub length: &'a str,
    pub mass: &'a str,
    pub pressure: &'a str,
    pub temperature: &'a str,
    pub volume: &'a str,
    pub wind_speed: &'a str,
}

impl<'a> DefaultLabels<'a> {
    fn label(&self, field: DefaultUnit) -> &'a str {
        use DefaultUnit::*;
        match field {
            AccumulatedPrecipitation => self.accumulated_precipitation,
            Area => self.area,
            Length => self.length,
            Mass => self.mass,
            Pressure => self.pressure,
            Temperature => self.temperature,
            Volume => self.volume,
            WindSpeed => self.wind_speed,
        }
    }
}

/// Household reading errors keep invalid input separate from conversion failures.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ReadingError {
    #[error("unit system requires a numeric reading")]
    NonNumeric,
    #[error(transparent)]
    Conversion(#[from] ConversionError),
}

/// A household raw conversion can preserve a Boolean on identity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RawHouseholdReading<'a> {
    Number(RawConvertedReading<'a>),
    Boolean(bool),
}

/// A built-in system or a complete set of validated custom defaults.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnitSystem(Defaults);

#[derive(Clone, Debug, Eq, PartialEq)]
enum Defaults {
    Builtin(SystemKind),
    Custom(DefaultLabels<'static>),
}

impl UnitSystem {
    /// Build a standard system from its typed identity.
    pub const fn builtin(kind: SystemKind) -> Self {
        Self(Defaults::Builtin(kind))
    }

    /// Validate all required custom defaults atomically. Custom systems have no preset preferences.
    pub fn custom(defaults: DefaultLabels<'_>) -> Result<Self, InvalidDefault> {
        use DefaultUnit::*;
        Ok(Self(Defaults::Custom(DefaultLabels {
            accumulated_precipitation: AccumulatedPrecipitation
                .validate(defaults.accumulated_precipitation)?,
            area: Area.validate(defaults.area)?,
            length: Length.validate(defaults.length)?,
            mass: Mass.validate(defaults.mass)?,
            pressure: Pressure.validate(defaults.pressure)?,
            temperature: Temperature.validate(defaults.temperature)?,
            volume: Volume.validate(defaults.volume)?,
            wind_speed: WindSpeed.validate(defaults.wind_speed)?,
        })))
    }

    /// Obtain the default label for a household field.
    pub fn default_unit(&self, field: DefaultUnit) -> &'static str {
        use DefaultUnit::*;
        use SystemKind::{Metric, UsCustomary};
        match &self.0 {
            Defaults::Builtin(kind) => match (kind, field) {
                (Metric, AccumulatedPrecipitation) => "mm",
                (Metric, Area) => "m²",
                (Metric, Length) => "km",
                (Metric, Mass) => "g",
                (Metric, Pressure) => "Pa",
                (Metric, Temperature) => "°C",
                (Metric, Volume) => "L",
                (Metric, WindSpeed) => "m/s",
                (UsCustomary, AccumulatedPrecipitation) => "in",
                (UsCustomary, Area) => "ft²",
                (UsCustomary, Length) => "mi",
                (UsCustomary, Mass) => "lb",
                (UsCustomary, Pressure) => "psi",
                (UsCustomary, Temperature) => "°F",
                (UsCustomary, Volume) => "gal",
                (UsCustomary, WindSpeed) => "mph",
            },
            Defaults::Custom(defaults) => defaults.label(field),
        }
    }

    /// Convert a pre-decoded numeric reading to the household default.
    ///
    /// Identity preserves the decoded number, but cannot recover digits that
    /// were lost during decoding. Use [`Self::convert_raw_reading`] for raw JSON.
    pub fn convert_reading(
        &self,
        field: DefaultUnit,
        from: &str,
        value: &Value,
    ) -> Result<ConvertedReading, ReadingError> {
        // UnitSystem methods check the reading before the labels. The direct
        // converter API has its own error precedence.
        let value = Reading::try_from(value).map_err(|error| match error {
            ConversionError::NonNumericReading => ReadingError::NonNumeric,
            error => ReadingError::Conversion(error),
        })?;
        Ok(self.reading_conversion(field, from)?.apply_exact(value)?)
    }

    /// Check JSON syntax and numeric kind before resolving the units and converting.
    ///
    /// A JSON Boolean stays a Boolean on identity. Otherwise it converts as
    /// one or zero through the same plan as a numeric reading.
    pub fn convert_raw_reading<'a>(
        &self,
        field: DefaultUnit,
        from: &str,
        json: &'a str,
    ) -> Result<RawHouseholdReading<'a>, RawReadingError> {
        let token = trim_json_whitespace(json);
        let boolean = match token {
            "true" => true,
            "false" => false,
            _ => {
                let value = RawReadingToken::parse_numeric(token)?;
                return self
                    .reading_conversion(field, from)?
                    .apply_raw(value.reading()?)
                    .map(RawHouseholdReading::Number);
            }
        };
        let plan = self.reading_conversion(field, from)?;
        if plan.is_identity() {
            return Ok(RawHouseholdReading::Boolean(boolean));
        }
        let value = Reading::try_from(&Value::from(u8::from(boolean)))?;
        Ok(RawHouseholdReading::Number(RawConvertedReading::Number(
            plan.apply_exact(value)?,
        )))
    }

    fn reading_conversion(
        &self,
        field: DefaultUnit,
        from: &str,
    ) -> Result<Conversion, ConversionError> {
        field
            .converter()
            .conversion(Some(from), Some(self.default_unit(field)))
    }

    /// Choose a target for a known sensor class. `None` preserves the native label.
    pub fn converted_unit(
        &self,
        class: SensorDeviceClass,
        original: Option<&str>,
    ) -> Option<&'static str> {
        let Defaults::Builtin(kind) = self.0 else {
            return None;
        };
        let original = original?;
        let known = class.labels().find(|&candidate| candidate == original)?;
        preferences::target(kind, class, known)
    }
}
