//! Typed measurement conversion and a checked boundary for Home Assistant labels.

use thiserror::Error;

mod catalog;
mod reading;
pub use catalog::*;
pub use reading::Reading;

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

mod sealed {
    use super::Conversion;

    pub trait Sealed: Sized {
        fn parse(label: Option<&str>) -> Option<Self>;
        fn ratio(self) -> f64;
        fn prepare(self, to: Self) -> Conversion;
    }
}

/// A unit whose measurement family is known to the compiler.
pub trait Unit: sealed::Sealed + Copy + Eq {}

fn unknown_unit(family: UnitFamily, unit: Option<&str>) -> ConversionError {
    ConversionError::UnrecognizedUnit {
        family,
        unit: unit.map(str::to_owned),
    }
}

fn resolve_pair<U: Unit>(
    family: UnitFamily,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<(U, U), ConversionError> {
    let source = U::parse(from).ok_or_else(|| unknown_unit(family, from))?;
    let target = U::parse(to).ok_or_else(|| unknown_unit(family, to))?;
    Ok((source, target))
}

#[derive(Clone, Copy, Debug)]
enum Formula {
    Identity,
    Linear { from: f64, to: f64 },
    Reciprocal { from: f64, to: f64 },
    Temperature(TemperatureScale, TemperatureScale),
    FromBeaufort { to: f64 },
    ToBeaufort { from: f64 },
}

/// A reusable conversion selected before a reading arrives.
#[derive(Clone, Copy, Debug)]
pub struct Conversion(Formula);

impl Conversion {
    /// Prepare a conversion between units of the same family.
    ///
    /// ```compile_fail,E0308
    /// use ha_core::units::{Conversion, TemperatureDeltaUnit, TemperatureUnit};
    /// Conversion::for_units(TemperatureUnit::Celsius, TemperatureDeltaUnit::Fahrenheit);
    /// ```
    pub fn for_units<U: Unit>(from: U, to: U) -> Self {
        from.prepare(to)
    }

    /// Convert a checked reading.
    ///
    /// The output follows the stock floating-point formula. A finite input
    /// can produce infinity through overflow. Check the output before using
    /// it as a new reading.
    ///
    /// Raw numeric inputs cannot bypass checking, even for identity.
    ///
    /// ```compile_fail,E0308
    /// use ha_core::units::{Conversion, TemperatureUnit};
    /// let identity = Conversion::for_units(TemperatureUnit::Celsius, TemperatureUnit::Celsius);
    /// identity.apply(f64::NAN);
    /// ```
    pub fn apply(self, reading: Reading) -> Result<f64, ConversionError> {
        let value = reading.value();
        let converted = match self.0 {
            Formula::FromBeaufort { to } => {
                if value < 0.0 {
                    return Err(ConversionError::InvalidBeaufort);
                }
                (BEAUFORT_COEFFICIENT * value.powf(1.5)) * to
            }
            Formula::Identity => value,
            Formula::Linear { from, to } => (value / from) * to,
            Formula::Reciprocal { from, to } => {
                let denominator = value / from;
                if denominator == 0.0 {
                    return Err(ConversionError::ReciprocalZero);
                }
                to / denominator
            }
            Formula::Temperature(from, to) => from.convert_to(to, value),
            Formula::ToBeaufort { from } => {
                let metres_per_second = value / from;
                let force = (metres_per_second / BEAUFORT_COEFFICIENT)
                    .powi(2)
                    .powf(1.0 / 3.0);
                if !force.is_finite() {
                    return Err(ConversionError::InvalidBeaufort);
                }
                // Python rounds ties to even. Rust 1.75 has only round-away-from-zero.
                let lower = force.floor();
                if force - lower == 0.5 {
                    lower + lower % 2.0
                } else {
                    force.round()
                }
            }
        };
        Ok(converted)
    }

    /// Convert an optional reading. Missing and undefined reciprocal zero readings stay absent.
    ///
    /// Raw values cannot bypass checking inside the option.
    ///
    /// ```compile_fail,E0308
    /// use ha_core::units::UnitFamily;
    /// let identity = UnitFamily::Temperature.conversion(Some("°C"), Some("°C")).unwrap();
    /// identity.apply_optional(Some(f64::INFINITY));
    /// ```
    pub fn apply_optional(self, reading: Option<Reading>) -> Result<Option<f64>, ConversionError> {
        match reading {
            Some(reading)
                if reading.value() == 0.0 && matches!(self.0, Formula::Reciprocal { .. }) =>
            {
                Ok(None)
            }
            reading => reading.map(|reading| self.apply(reading)).transpose(),
        }
    }
}

fn linear(from: f64, to: f64) -> Conversion {
    Conversion(Formula::Linear { from, to })
}

const fn linear_ratio(scale: f64) -> f64 {
    scale
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Orientation {
    EnergyPerDistance,
    DistancePerEnergy,
}

#[derive(Clone, Copy, Debug)]
struct EfficiencyScale(f64, Orientation);

impl EfficiencyScale {
    const fn ratio(self) -> f64 {
        self.0
    }

    fn convert_to(self, to: Self) -> Conversion {
        if self.1 == to.1 {
            linear(self.ratio(), to.ratio())
        } else {
            Conversion(Formula::Reciprocal {
                from: self.ratio(),
                to: to.ratio(),
            })
        }
    }
}

const BEAUFORT_COEFFICIENT: f64 = 0.836;

#[derive(Clone, Copy, Debug)]
enum SpeedScale {
    Linear(f64),
    Beaufort,
}

impl SpeedScale {
    const fn ratio(self) -> f64 {
        match self {
            Self::Beaufort => 1.0,
            Self::Linear(ratio) => ratio,
        }
    }

    fn convert_to(self, to: Self) -> Conversion {
        match (self, to) {
            (Self::Linear(from), Self::Linear(to)) => linear(from, to),
            (Self::Beaufort, Self::Linear(to)) => Conversion(Formula::FromBeaufort { to }),
            (Self::Linear(from), Self::Beaufort) => Conversion(Formula::ToBeaufort { from }),
            (Self::Beaufort, Self::Beaufort) => Conversion(Formula::Identity),
        }
    }
}

const CELSIUS_ZERO_IN_KELVIN: f64 = 273.15;
const CELSIUS_ZERO_IN_FAHRENHEIT: f64 = 32.0;
const FAHRENHEIT_DEGREES_PER_CELSIUS: f64 = 1.8;

#[derive(Clone, Copy, Debug)]
enum TemperatureScale {
    Celsius,
    Fahrenheit,
    Kelvin,
}

impl TemperatureScale {
    const fn ratio(self) -> f64 {
        match self {
            Self::Celsius | Self::Kelvin => 1.0,
            Self::Fahrenheit => FAHRENHEIT_DEGREES_PER_CELSIUS,
        }
    }

    fn prepare(self, to: Self) -> Conversion {
        Conversion(Formula::Temperature(self, to))
    }

    fn convert_to(self, to: Self, value: f64) -> f64 {
        use TemperatureScale::{Celsius, Fahrenheit, Kelvin};

        let to_fahrenheit =
            |celsius| celsius * FAHRENHEIT_DEGREES_PER_CELSIUS + CELSIUS_ZERO_IN_FAHRENHEIT;
        let from_fahrenheit =
            |fahrenheit| (fahrenheit - CELSIUS_ZERO_IN_FAHRENHEIT) / FAHRENHEIT_DEGREES_PER_CELSIUS;
        match (self, to) {
            (Celsius, Celsius) | (Fahrenheit, Fahrenheit) | (Kelvin, Kelvin) => value,
            (Celsius, Fahrenheit) => to_fahrenheit(value),
            (Celsius, Kelvin) => value + CELSIUS_ZERO_IN_KELVIN,
            (Fahrenheit, Celsius) => from_fahrenheit(value),
            (Fahrenheit, Kelvin) => CELSIUS_ZERO_IN_KELVIN + from_fahrenheit(value),
            (Kelvin, Celsius) => value - CELSIUS_ZERO_IN_KELVIN,
            (Kelvin, Fahrenheit) => to_fahrenheit(value - CELSIUS_ZERO_IN_KELVIN),
        }
    }
}

#[cfg(test)]
mod tests;
