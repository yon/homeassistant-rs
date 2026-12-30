//! Typed measurement conversion and a checked boundary for Home Assistant labels.

use thiserror::Error;

mod catalog;
mod ratio;
mod raw;
mod reading;
pub use catalog::*;
use ratio::{Divisor, Operand};
pub(crate) use raw::{trim_json_whitespace, RawReadingToken};
pub use raw::{RawConvertedReading, RawReading, RawReadingError, WideInteger};
pub use reading::{ConvertedReading, Reading};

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
    #[error("Beaufort exponentiation overflowed")]
    BeaufortPowerOverflow,
    #[error("cannot round an infinite value to a Beaufort force")]
    BeaufortRoundingOverflow,
    #[error("unit conversion requires a numeric reading")]
    NonNumericReading,
    #[error("unit conversion requires a finite reading")]
    NonFiniteReading,
}

mod sealed {
    use super::Conversion;

    // A public Unit bound must not grant access to unchecked preparation.
    pub struct Access(());
    pub(super) const ACCESS: Access = Access(());

    pub trait Sealed: Sized + super::ratio::StockScale {
        fn prepare_distinct(self, to: Self, access: Access) -> Conversion;
    }
}

/// A unit whose measurement family is known to the compiler.
///
/// Use [`UnitFamily::unit_ratio`] for ratios and [`Conversion::for_units`]
/// to prepare a conversion.
///
/// ```compile_fail,E0599
/// use ha_core::units::Unit;
/// fn raw_ratio<U: Unit>(unit: U) -> f64 { unit.ratio() }
/// ```
///
/// ```compile_fail,E0599
/// use ha_core::units::Unit;
/// fn raw_parse<U: Unit>(label: Option<&str>) -> Option<U> { U::parse(label) }
/// ```
///
/// ```compile_fail,E0599
/// use ha_core::units::{Conversion, Unit};
/// fn raw_prepare<U: Unit>(from: U, to: U) -> Conversion { from.prepare(to) }
/// ```
pub trait Unit: sealed::Sealed + Copy + Eq {}

fn unknown_unit(family: UnitFamily, unit: Option<&str>) -> ConversionError {
    ConversionError::UnrecognizedUnit {
        family,
        unit: unit.map(str::to_owned),
    }
}

#[derive(Clone, Copy, Debug)]
enum Formula {
    Identity,
    Arithmetic(Arithmetic),
}

#[derive(Clone, Copy, Debug)]
enum Arithmetic {
    Linear { from: Divisor, to: f64 },
    Reciprocal { from: Divisor, to: f64 },
    Temperature(TemperatureScale, TemperatureScale),
    FromBeaufort { to: f64 },
    ToBeaufort { from: Divisor },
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
        if from == to {
            Self(Formula::Identity)
        } else {
            let mut conversion = from.prepare_distinct(to, sealed::ACCESS);
            if from.has_integer_divisor(sealed::ACCESS) {
                if let Formula::Arithmetic(arithmetic) = &mut conversion.0 {
                    arithmetic.use_integer_divisor();
                }
            }
            conversion
        }
    }

    /// Return whether the selected plan preserves the original numeric kind.
    pub fn is_identity(&self) -> bool {
        matches!(self.0, Formula::Identity)
    }

    /// Convert a checked reading and retain its numeric kind for identity.
    pub fn apply_exact(self, reading: Reading) -> Result<ConvertedReading, ConversionError> {
        match self.0 {
            Formula::Arithmetic(arithmetic) => arithmetic.apply(Operand::Narrow(reading)),
            Formula::Identity => Ok(reading.exact()),
        }
    }

    /// Convert a checked reading, returning a float. Large integers may round.
    ///
    /// The output follows the stock floating-point formula. Overflow while
    /// raising a finite Beaufort intermediate to a power is an error, as is
    /// rounding infinity to a Beaufort force. A final multiplication in a
    /// conversion from Beaufort can still produce infinity. Check the output
    /// before using it as a new reading.
    ///
    /// Raw numeric inputs cannot bypass checking, even for identity.
    ///
    /// ```compile_fail,E0308
    /// use ha_core::units::{Conversion, TemperatureUnit};
    /// let identity = Conversion::for_units(TemperatureUnit::Celsius, TemperatureUnit::Celsius);
    /// identity.apply(f64::NAN);
    /// ```
    pub fn apply(self, reading: Reading) -> Result<f64, ConversionError> {
        self.apply_exact(reading).map(ConvertedReading::as_f64)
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
        self.apply_optional_exact(reading)
            .map(|result| result.map(ConvertedReading::as_f64))
    }

    fn apply_optional_exact(
        self,
        reading: Option<Reading>,
    ) -> Result<Option<ConvertedReading>, ConversionError> {
        let Some(reading) = reading else {
            return Ok(None);
        };
        if matches!(self.0, Formula::Arithmetic(Arithmetic::Reciprocal { .. })) && reading.is_zero()
        {
            Ok(None)
        } else {
            self.apply_exact(reading).map(Some)
        }
    }
}

impl Arithmetic {
    fn use_integer_divisor(&mut self) {
        match self {
            Self::Linear { from, .. }
            | Self::Reciprocal { from, .. }
            | Self::ToBeaufort { from } => {
                *from = from.with_integer_origin();
            }
            Self::Temperature(..) | Self::FromBeaufort { .. } => {}
        }
    }

    fn apply(self, operand: Operand<'_>) -> Result<ConvertedReading, ConversionError> {
        let converted = match self {
            Self::FromBeaufort { to } => {
                let value = operand.float()?;
                if value < 0.0 {
                    return Err(ConversionError::InvalidBeaufort);
                }
                let power = beaufort_power(value, |base| base.powf(1.5))?;
                (BEAUFORT_COEFFICIENT * power) * to
            }
            Self::Linear { from, to } => from.divide(operand)? * to,
            Self::Reciprocal { from, to } => {
                let denominator = from.divide(operand)?;
                if denominator == 0.0 {
                    return Err(ConversionError::ReciprocalZero);
                }
                to / denominator
            }
            Self::Temperature(from, to) => from.convert_to(to, operand.float()?),
            Self::ToBeaufort { from } => {
                let metres_per_second = from.divide(operand)?;
                let base = metres_per_second / BEAUFORT_COEFFICIENT;
                let squared = beaufort_power(base, |base| base.powi(2))?;
                let force = squared.powf(1.0 / 3.0);
                if force.is_infinite() {
                    return Err(ConversionError::BeaufortRoundingOverflow);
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
        Ok(ConvertedReading::Float(converted))
    }
}

fn beaufort_power(base: f64, power: impl FnOnce(f64) -> f64) -> Result<f64, ConversionError> {
    let result = power(base);
    if base.is_finite() && result.is_infinite() {
        Err(ConversionError::BeaufortPowerOverflow)
    } else {
        Ok(result)
    }
}

fn linear(from: f64, to: f64) -> Conversion {
    Conversion(Formula::Arithmetic(Arithmetic::Linear {
        from: Divisor::Float(from),
        to,
    }))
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
            Conversion(Formula::Arithmetic(Arithmetic::Reciprocal {
                from: Divisor::Float(self.ratio()),
                to: to.ratio(),
            }))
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
            (Self::Beaufort, Self::Linear(to)) => {
                Conversion(Formula::Arithmetic(Arithmetic::FromBeaufort { to }))
            }
            (Self::Linear(from), Self::Beaufort) => {
                Conversion(Formula::Arithmetic(Arithmetic::ToBeaufort {
                    from: Divisor::Float(from),
                }))
            }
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
        Conversion(Formula::Arithmetic(Arithmetic::Temperature(self, to)))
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
