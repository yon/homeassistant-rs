use std::num::NonZeroU32;

use super::{
    catalog::*, raw::finite_float, sealed, ConversionError, ConvertedReading, Reading, WideInteger,
};

/// Stock's operand kind, independent of the numeric scale in the catalog.
pub trait StockScale {
    fn has_integer_divisor(self, access: sealed::Access) -> bool;
}

macro_rules! stock_scales {
    ($($unit:ident $( => $($integer:ident)|+ )?;)+) => {
        $(
            impl StockScale for $unit {
                fn has_integer_divisor(self, _access: sealed::Access) -> bool {
                    stock_scales!(@is_integer self $(, $($integer)|+)?)
                }
            }
        )+
    };
    (@is_integer $unit:expr, $($integer:ident)|+) => {
        matches!($unit, $(Self::$integer)|+)
    };
    (@is_integer $unit:expr) => { false };
}

stock_scales! {
    ApparentPowerUnit => MillivoltAmpere | VoltAmpere;
    AreaUnit => SquareMeters;
    BloodGlucoseConcentrationUnit => MillimolePerLiter;
    CarbonMonoxideUnit;
    ConductivityUnit => MicrosiemensPerCm;
    DataRateUnit => BitsPerSecond;
    DistanceUnit => Meters;
    DurationUnit => Microseconds | Milliseconds | Seconds;
    ElectricCurrentUnit => Ampere;
    EnergyDistanceUnit => KiloWattHourPer100Km | WattHourPerKm | KmPerKiloWattHour;
    EnergyUnit => KiloJoule | KiloWattHour;
    FrequencyUnit => Hertz;
    InformationUnit => Bits;
    MassUnit => Micrograms | Milligrams | Grams;
    MassVolumeConcentrationUnit;
    NitrogenDioxideUnit;
    NitrogenMonoxideUnit;
    OzoneUnit;
    PowerUnit => Milliwatt | Watt;
    PressureUnit => Millipascal | Pa;
    RadiationConcentrationUnit => BecquerelPerCubicMeter;
    ReactiveEnergyUnit => VoltAmpereReactiveHour;
    ReactivePowerUnit => MillivoltAmpereReactive | VoltAmpereReactive;
    SpeedUnit => MetersPerMinute | MetersPerSecond;
    SulphurDioxideUnit;
    TemperatureDeltaUnit;
    TemperatureUnit;
    UnitlessRatioUnit => Dimensionless | PartsPerBillion | PartsPerMillion | Percentage;
    VoltageUnit => Volt;
    VolumeFlowRateUnit => CubicMetersPerHour;
    VolumeUnit => CubicMeters;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Operand<'a> {
    Narrow(Reading),
    Wide(WideInteger<'a>),
}

impl Operand<'_> {
    pub(super) fn float(self) -> Result<f64, ConversionError> {
        match self {
            Self::Narrow(reading) => Ok(reading.value()),
            Self::Wide(integer) => finite_float(integer.as_str()).map(Reading::value),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Divisor {
    Float(f64),
    Integer(NonZeroU32),
}

impl Divisor {
    pub(super) fn with_integer_origin(self) -> Self {
        match self {
            Self::Float(scale) => {
                let integer = NonZeroU32::new(scale as u32)
                    .filter(|integer| f64::from(integer.get()) == scale)
                    .expect("stock integer divisor must be an exact positive u32");
                Self::Integer(integer)
            }
            Self::Integer(_) => self,
        }
    }

    pub(super) fn divide(self, operand: Operand<'_>) -> Result<f64, ConversionError> {
        let divisor = match self {
            Self::Float(scale) => return Ok(operand.float()? / scale),
            Self::Integer(scale) if scale.get() == 1 => return operand.float(),
            Self::Integer(scale) => scale,
        };
        match operand {
            Operand::Narrow(reading) => divide_narrow(reading, divisor),
            Operand::Wide(integer) => divide_integer(integer.as_str(), divisor),
        }
    }
}

fn divide_narrow(reading: Reading, divisor: NonZeroU32) -> Result<f64, ConversionError> {
    const EXACT_INTEGER_LIMIT: u64 = 1 << f64::MANTISSA_DIGITS;
    match reading.exact() {
        ConvertedReading::Signed(value) if value.unsigned_abs() > EXACT_INTEGER_LIMIT => {
            divide_integer(&value.to_string(), divisor)
        }
        ConvertedReading::Unsigned(value) if value > EXACT_INTEGER_LIMIT => {
            divide_integer(&value.to_string(), divisor)
        }
        _ => Ok(reading.value() / f64::from(divisor.get())),
    }
}

fn divide_integer(token: &str, divisor: NonZeroU32) -> Result<f64, ConversionError> {
    const MAX_INTEGER_DIGITS: usize = (f64::MAX_10_EXP as u32 + u32::MAX.ilog10() + 2) as usize;
    const FRACTION_DIGITS: u32 = f64::MANTISSA_DIGITS + u32::BITS;

    let digits = token.strip_prefix('-').unwrap_or(token);
    if digits.len() > MAX_INTEGER_DIGITS {
        return Err(ConversionError::NonFiniteReading);
    }
    let mut quotient = String::with_capacity(token.len() + FRACTION_DIGITS as usize + 2);
    if digits.len() != token.len() {
        quotient.push('-');
    }
    let mut remainder = 0;
    let divisor = u64::from(divisor.get());
    for digit in digits.bytes() {
        append_digit(&mut quotient, &mut remainder, divisor, digit - b'0');
    }
    if remainder != 0 {
        quotient.push('.');
        for _ in 0..FRACTION_DIGITS {
            append_digit(&mut quotient, &mut remainder, divisor, 0);
            if remainder == 0 {
                break;
            }
        }
        // A nonzero quotient is larger than 2^-32. Its binary64 rounding
        // midpoints are multiples of 2^-85, hence of 10^-85. After 85 decimal
        // places, a sticky digit keeps a repeating quotient on the correct
        // side of a midpoint without ever crossing one.
        if remainder != 0 {
            quotient.push('1');
        }
    }
    finite_float(&quotient).map(Reading::value)
}

fn append_digit(output: &mut String, remainder: &mut u64, divisor: u64, digit: u8) {
    let numerator = *remainder * 10 + u64::from(digit);
    output.push(char::from(b'0' + (numerator / divisor) as u8));
    *remainder = numerator % divisor;
}
