//! Typed measurement conversion and a checked boundary for Home Assistant labels.

use std::{fmt, str::FromStr};

use thiserror::Error;

mod reading;
pub use reading::Reading;

/// A Home Assistant converter's measurement family.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UnitFamily {
    ApparentPower,
    Area,
    BloodGlucoseConcentration,
    CarbonMonoxide,
    Conductivity,
    DataRate,
    Distance,
    Duration,
    ElectricCurrent,
    Energy,
    EnergyDistance,
    Frequency,
    Information,
    Mass,
    MassVolumeConcentration,
    NitrogenDioxide,
    NitrogenMonoxide,
    Ozone,
    Power,
    Pressure,
    RadiationConcentration,
    ReactiveEnergy,
    ReactivePower,
    Speed,
    SulphurDioxide,
    Temperature,
    TemperatureDelta,
    UnitlessRatio,
    Voltage,
    Volume,
    VolumeFlowRate,
}

/// One named member of a Home Assistant unit enum.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EnumMember {
    pub name: &'static str,
    pub value: &'static str,
}

/// A named Home Assistant unit enum and its members.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EnumGroup {
    pub name: &'static str,
    pub members: &'static [EnumMember],
}

/// The named unit constants used by the pinned Home Assistant conversion suite.
pub fn enum_catalog() -> &'static [EnumGroup] {
    todo!("unit conversion pending independent red review")
}

/// A family name not recognized by Home Assistant's converter catalog.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("unknown unit family {0:?}")]
pub struct UnknownFamily(pub String);

/// An error selecting or applying a conversion.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum ConversionError {
    #[error("{} is not a recognized {family} unit.", unit.as_deref().unwrap_or("None"))]
    UnrecognizedUnit {
        family: UnitFamily,
        unit: Option<String>,
    },
    #[error("reciprocal conversion is undefined at zero")]
    ReciprocalZero,
    #[error("Beaufort conversion is undefined for this value")]
    InvalidBeaufort,
    #[error("unit conversion requires a numeric reading")]
    NonNumericReading,
    #[error("unit conversion requires a finite reading")]
    NonFiniteReading,
}

impl UnitFamily {
    /// All supported converter families, each appearing once.
    pub const ALL: &'static [Self] = &[
        Self::ApparentPower,
        Self::Area,
        Self::BloodGlucoseConcentration,
        Self::CarbonMonoxide,
        Self::Conductivity,
        Self::DataRate,
        Self::Distance,
        Self::Duration,
        Self::ElectricCurrent,
        Self::Energy,
        Self::EnergyDistance,
        Self::Frequency,
        Self::Information,
        Self::Mass,
        Self::MassVolumeConcentration,
        Self::NitrogenDioxide,
        Self::NitrogenMonoxide,
        Self::Ozone,
        Self::Power,
        Self::Pressure,
        Self::RadiationConcentration,
        Self::ReactiveEnergy,
        Self::ReactivePower,
        Self::Speed,
        Self::SulphurDioxide,
        Self::Temperature,
        Self::TemperatureDelta,
        Self::UnitlessRatio,
        Self::Voltage,
        Self::Volume,
        Self::VolumeFlowRate,
    ];

    /// The Home Assistant converter class name, such as `AreaConverter`.
    pub fn converter_class(self) -> &'static str {
        todo!("unit conversion pending independent red review")
    }

    /// Look up a converter by its exact Home Assistant class name.
    pub fn from_converter_class(_name: &str) -> Result<Self, UnknownFamily> {
        todo!("unit conversion pending independent red review")
    }
    /// The exact Home Assistant `UNIT_CLASS` name.
    pub fn as_str(self) -> &'static str {
        todo!("unit conversion pending independent red review")
    }

    /// Labels accepted by this family, including `None` for a dimensionless ratio.
    pub fn valid_units(self) -> &'static [Option<&'static str>] {
        todo!("unit conversion pending independent red review")
    }

    /// Prepare a conversion from external labels. Equal labels preserve identity.
    pub fn conversion(
        self,
        _from: Option<&str>,
        _to: Option<&str>,
    ) -> Result<Conversion, ConversionError> {
        todo!("unit conversion pending independent red review")
    }

    /// Look up the source scale divided by the target scale after validating both labels.
    pub fn unit_ratio(
        self,
        _from: Option<&str>,
        _to: Option<&str>,
    ) -> Result<f64, ConversionError> {
        todo!("unit conversion pending independent red review")
    }

    /// Floor the base-10 log of the scale ratio after clamping it to zero.
    pub fn floored_log_ratio(
        self,
        _from: Option<&str>,
        _to: Option<&str>,
    ) -> Result<u32, ConversionError> {
        todo!("unit conversion pending independent red review")
    }
}

impl fmt::Display for UnitFamily {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for UnitFamily {
    type Err = UnknownFamily;

    fn from_str(_name: &str) -> Result<Self, Self::Err> {
        todo!("unit conversion pending independent red review")
    }
}

mod sealed {
    pub trait Sealed {}
}

/// A unit whose measurement family is known to the compiler.
pub trait Unit: sealed::Sealed + Copy + Eq {}

/// Absolute temperature units. Converting between these can change the zero point.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TemperatureUnit {
    Celsius,
    Fahrenheit,
    Kelvin,
}

impl sealed::Sealed for TemperatureUnit {}
impl Unit for TemperatureUnit {}

/// Temperature interval units. Conversions scale differences without shifting zero.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TemperatureDeltaUnit {
    Celsius,
    Fahrenheit,
    Kelvin,
}

impl sealed::Sealed for TemperatureDeltaUnit {}
impl Unit for TemperatureDeltaUnit {}

/// A reusable conversion selected before a reading arrives.
#[derive(Clone, Copy, Debug)]
pub struct Conversion {
    _private: (),
}

impl Conversion {
    /// Prepare a conversion between units of the same family.
    ///
    /// ```compile_fail,E0308
    /// use ha_core::units::{Conversion, TemperatureDeltaUnit, TemperatureUnit};
    /// Conversion::for_units(TemperatureUnit::Celsius, TemperatureDeltaUnit::Fahrenheit);
    /// ```
    pub fn for_units<U: Unit>(_from: U, _to: U) -> Self {
        todo!("unit conversion pending independent red review")
    }

    /// Convert a numeric reading.
    pub fn apply(self, _value: f64) -> Result<f64, ConversionError> {
        todo!("unit conversion pending independent red review")
    }

    /// Convert an optional reading. Missing and undefined reciprocal zero readings stay absent.
    pub fn apply_optional(self, _value: Option<f64>) -> Result<Option<f64>, ConversionError> {
        todo!("unit conversion pending independent red review")
    }
}

#[cfg(test)]
mod tests;
