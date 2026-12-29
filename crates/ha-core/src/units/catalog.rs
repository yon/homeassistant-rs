//! Unit labels and scale definitions from Home Assistant Core 2026.12.4.
//!
//! Each scale expresses units per family base unit. Named constants serve both
//! conversion and the external catalog, so a label has only one definition.

use std::{fmt, str::FromStr};

use super::{
    linear, linear_ratio, sealed, unknown_unit, Conversion, ConversionError, EfficiencyScale,
    EnumGroup, EnumMember, Formula, Orientation, SpeedScale, TemperatureScale, Unit, UnknownFamily,
};

fn resolve_pair<U>(
    family: UnitFamily,
    from: Option<&str>,
    to: Option<&str>,
    parse: impl Fn(Option<&str>) -> Option<U>,
) -> Result<(U, U), ConversionError> {
    let source = parse(from).ok_or_else(|| unknown_unit(family, from))?;
    let target = parse(to).ok_or_else(|| unknown_unit(family, to))?;
    Ok((source, target))
}

macro_rules! named_groups {
    ($($group:ident { $($member:ident = $label:literal),+ $(,)? }),+ $(,)?) => {
        $(
            struct $group;
            impl $group {
                $(const $member: &str = $label;)+
            }
        )+

        /// The named unit constants used by the pinned Home Assistant conversion suite.
        pub fn enum_catalog() -> &'static [EnumGroup] {
            &[$(EnumGroup {
                name: stringify!($group),
                members: &[$(EnumMember {
                    name: stringify!($member),
                    value: $group::$member,
                }),+],
            }),+]
        }
    };
}

macro_rules! units {
    ($unit:ident, $scale:ty, $prepare:path, $ratio:path; $(
        $variant:ident => [$($label:tt)+] : $value:expr
    ),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum $unit {
            $($variant),+
        }

        impl $unit {
            const LABELS: &'static [Option<&'static str>] = &[$($($label)+),+];

            const fn scale(self) -> $scale {
                match self {
                    $(Self::$variant => $value),+
                }
            }

            fn parse(label: Option<&str>) -> Option<Self> {
                match label {
                    $($($label)+ => Some(Self::$variant),)+
                    _ => None,
                }
            }

            fn ratio(self) -> f64 {
                $ratio(self.scale())
            }
        }

        impl sealed::Sealed for $unit {
            fn prepare_distinct(self, to: Self, _access: sealed::Access) -> Conversion {
                $prepare(self.scale(), to.scale())
            }
        }

        impl Unit for $unit {}
    };
}

macro_rules! converter_families {
    ($($family:ident => $unit:ident, $class:ident, $name:literal;)+) => {
        /// A Home Assistant converter's measurement family.
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum UnitFamily {
            $($family),+
        }

        impl UnitFamily {
            /// All supported converter families, each appearing once.
            pub const ALL: &'static [Self] = &[$(Self::$family),+];

            /// The Home Assistant converter class name, such as `AreaConverter`.
            pub fn converter_class(self) -> &'static str {
                match self {
                    $(Self::$family => stringify!($class)),+
                }
            }

            /// Look up a converter by its exact Home Assistant class name.
            pub fn from_converter_class(name: &str) -> Result<Self, UnknownFamily> {
                match name {
                    $(stringify!($class) => Ok(Self::$family),)+
                    _ => Err(UnknownFamily(name.to_owned())),
                }
            }

            /// The exact Home Assistant `UNIT_CLASS` name.
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$family => $name),+
                }
            }

            /// Labels accepted by this family, including `None` for a dimensionless ratio.
            pub fn valid_units(self) -> &'static [Option<&'static str>] {
                match self {
                    $(Self::$family => $unit::LABELS),+
                }
            }

            /// Prepare a conversion from external labels. Equal labels preserve identity.
            pub fn conversion(
                self,
                from: Option<&str>,
                to: Option<&str>,
            ) -> Result<Conversion, ConversionError> {
                if from == to {
                    return Ok(Conversion(Formula::Identity));
                }
                let plan = match self {
                    $(Self::$family => resolve_pair(self, from, to, $unit::parse)
                        .map(|(from, to)| Conversion::for_units(from, to))),+
                };
                // The reference speed factory reports the target if either label is invalid.
                if self == Self::Speed {
                    plan.map_err(|_| unknown_unit(self, to))
                } else {
                    plan
                }
            }

            /// Look up the source scale divided by the target scale after validating both labels.
            pub fn unit_ratio(self, from: Option<&str>, to: Option<&str>) -> Result<f64, ConversionError> {
                match self {
                    $(Self::$family => resolve_pair(self, from, to, $unit::parse)
                        .map(|(from, to)| from.ratio() / to.ratio())),+
                }
            }

            /// Floor the base-10 log of the scale ratio after clamping it to zero.
            pub fn floored_log_ratio(self, from: Option<&str>, to: Option<&str>) -> Result<u32, ConversionError> {
                Ok(self.unit_ratio(from, to)?.log10().max(0.0).floor() as u32)
            }
        }

        impl fmt::Display for UnitFamily {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.as_str())
            }
        }

        impl FromStr for UnitFamily {
            type Err = UnknownFamily;

            fn from_str(name: &str) -> Result<Self, Self::Err> {
                match name {
                    $($name => Ok(Self::$family),)+
                    _ => Err(UnknownFamily(name.to_owned())),
                }
            }
        }
    };
}

const MM_TO_M: f64 = 0.001;
const CM_TO_M: f64 = 0.01;
const KM_TO_M: f64 = 1000.0;
const IN_TO_M: f64 = 0.0254;
const FOOT_TO_M: f64 = IN_TO_M * 12.0;
const YARD_TO_M: f64 = FOOT_TO_M * 3.0;
const MILE_TO_M: f64 = YARD_TO_M * 1760.0;
const NAUTICAL_MILE_TO_M: f64 = 1852.0;
const CM2_TO_M2: f64 = square(CM_TO_M);
const MM2_TO_M2: f64 = square(MM_TO_M);
const KM2_TO_M2: f64 = square(KM_TO_M);
const IN2_TO_M2: f64 = square(IN_TO_M);
const FT2_TO_M2: f64 = square(FOOT_TO_M);
const YD2_TO_M2: f64 = square(YARD_TO_M);
const MI2_TO_M2: f64 = square(MILE_TO_M);
const ACRE_TO_M2: f64 = 66.0 * 660.0 * FT2_TO_M2;
const HECTARE_TO_M2: f64 = 100.0 * 100.0;
const MIN_TO_SEC: f64 = 60.0;
const HRS_TO_MINUTES: f64 = 60.0;
const HRS_TO_SECS: f64 = HRS_TO_MINUTES * MIN_TO_SEC;
const DAYS_TO_HRS: f64 = 24.0;
const DAYS_TO_SECS: f64 = DAYS_TO_HRS * HRS_TO_SECS;
const WH_TO_J: f64 = 3600.0;
const WH_TO_CAL: f64 = WH_TO_J / 4.184;
const WH_TO_THERM_US: f64 = WH_TO_J / 1.054804e8;
const POUND_TO_G: f64 = 453.59237;
const OUNCE_TO_G: f64 = POUND_TO_G / 16.0;
const STONE_TO_G: f64 = POUND_TO_G * 14.0;
const STANDARD_GRAVITY: f64 = 9.80665;
const MERCURY_DENSITY: f64 = 13.5951;
const INH2O_TO_PA: f64 = 249.0889083333348;
const L_TO_CUBIC_METER: f64 = 0.001;
const ML_TO_CUBIC_METER: f64 = 0.001 * L_TO_CUBIC_METER;
const GALLON_TO_CUBIC_METER: f64 = 231.0 * cube(IN_TO_M);
const FLUID_OUNCE_TO_CUBIC_METER: f64 = GALLON_TO_CUBIC_METER / 128.0;
const CUBIC_FOOT_TO_CUBIC_METER: f64 = cube(FOOT_TO_M);
const IDEAL_GAS_CONSTANT: f64 = 8.31446261815324;
// Pinned reference ambient conditions: 20 °C and one standard atmosphere.
const AMBIENT_TEMPERATURE: f64 = 293.15;
const AMBIENT_PRESSURE: f64 = 101325.0;
const AMBIENT_IDEAL_GAS_MOLAR_VOLUME: f64 =
    IDEAL_GAS_CONSTANT * AMBIENT_TEMPERATURE / AMBIENT_PRESSURE;
const CARBON_MONOXIDE_MOLAR_MASS: f64 = 28.01;
const GLUCOSE_MOLAR_MASS: f64 = 180.16;
const NITROGEN_DIOXIDE_MOLAR_MASS: f64 = 46.0055;
const NITROGEN_MONOXIDE_MOLAR_MASS: f64 = 30.0061;
const OZONE_MOLAR_MASS: f64 = 48.00;
const SULPHUR_DIOXIDE_MOLAR_MASS: f64 = 64.066;
const PICOCURIES_PER_LITER_TO_BECQUEREL_PER_CUBIC_METER: f64 = 37.0;

const fn square(value: f64) -> f64 {
    value * value
}
const fn cube(value: f64) -> f64 {
    value * value * value
}
const fn gas_mass_scale(grams_per_mole: f64, grams_to_mass_unit: f64) -> f64 {
    grams_per_mole / AMBIENT_IDEAL_GAS_MOLAR_VOLUME * grams_to_mass_unit
}
const fn binary(exponent: u32) -> f64 {
    (1_u128 << exponent) as f64
}

named_groups! {
    UnitOfApparentPower {
        MILLIVOLT_AMPERE = "mVA",
        VOLT_AMPERE = "VA",
        KILO_VOLT_AMPERE = "kVA",
    },
    UnitOfArea {
        SQUARE_METERS = "m²",
        SQUARE_CENTIMETERS = "cm²",
        SQUARE_KILOMETERS = "km²",
        SQUARE_MILLIMETERS = "mm²",
        SQUARE_INCHES = "in²",
        SQUARE_FEET = "ft²",
        SQUARE_YARDS = "yd²",
        SQUARE_MILES = "mi²",
        ACRES = "ac",
        HECTARES = "ha",
    },
    UnitOfBloodGlucoseConcentration {
        MILLIGRAMS_PER_DECILITER = "mg/dL",
        MILLIMOLE_PER_LITER = "mmol/L",
    },
    UnitOfConductivity {
        SIEMENS_PER_CM = "S/cm",
        MICROSIEMENS_PER_CM = "μS/cm",
        MILLISIEMENS_PER_CM = "mS/cm",
    },
    UnitOfDataRate {
        BITS_PER_SECOND = "bit/s",
        KILOBITS_PER_SECOND = "kbit/s",
        MEGABITS_PER_SECOND = "Mbit/s",
        GIGABITS_PER_SECOND = "Gbit/s",
        BYTES_PER_SECOND = "B/s",
        KILOBYTES_PER_SECOND = "kB/s",
        MEGABYTES_PER_SECOND = "MB/s",
        GIGABYTES_PER_SECOND = "GB/s",
        KIBIBYTES_PER_SECOND = "KiB/s",
        MEBIBYTES_PER_SECOND = "MiB/s",
        GIBIBYTES_PER_SECOND = "GiB/s",
    },
    UnitOfDensity {
        GRAMS_PER_CUBIC_METER = "g/m³",
        MILLIGRAMS_PER_CUBIC_METER = "mg/m³",
        MICROGRAMS_PER_CUBIC_METER = "μg/m³",
        MICROGRAMS_PER_CUBIC_FOOT = "μg/ft³",
    },
    UnitOfElectricCurrent {
        MICROAMPERE = "μA",
        MILLIAMPERE = "mA",
        AMPERE = "A",
    },
    UnitOfElectricPotential {
        MICROVOLT = "μV",
        MILLIVOLT = "mV",
        VOLT = "V",
        KILOVOLT = "kV",
        MEGAVOLT = "MV",
    },
    UnitOfEnergy {
        JOULE = "J",
        KILO_JOULE = "kJ",
        MEGA_JOULE = "MJ",
        GIGA_JOULE = "GJ",
        MILLIWATT_HOUR = "mWh",
        WATT_HOUR = "Wh",
        KILO_WATT_HOUR = "kWh",
        MEGA_WATT_HOUR = "MWh",
        GIGA_WATT_HOUR = "GWh",
        TERA_WATT_HOUR = "TWh",
        CALORIE = "cal",
        KILO_CALORIE = "kcal",
        MEGA_CALORIE = "Mcal",
        GIGA_CALORIE = "Gcal",
        THERM = "thm",
    },
    UnitOfEnergyDistance {
        KILO_WATT_HOUR_PER_100_KM = "kWh/100km",
        WATT_HOUR_PER_KM = "Wh/km",
        MILES_PER_KILO_WATT_HOUR = "mi/kWh",
        KM_PER_KILO_WATT_HOUR = "km/kWh",
    },
    UnitOfFrequency {
        MILLIHERTZ = "mHz",
        HERTZ = "Hz",
        KILOHERTZ = "kHz",
        MEGAHERTZ = "MHz",
        GIGAHERTZ = "GHz",
    },
    UnitOfInformation {
        BITS = "bit",
        KILOBITS = "kbit",
        MEGABITS = "Mbit",
        GIGABITS = "Gbit",
        BYTES = "B",
        KILOBYTES = "kB",
        MEGABYTES = "MB",
        GIGABYTES = "GB",
        TERABYTES = "TB",
        PETABYTES = "PB",
        EXABYTES = "EB",
        ZETTABYTES = "ZB",
        YOTTABYTES = "YB",
        KIBIBYTES = "KiB",
        MEBIBYTES = "MiB",
        GIBIBYTES = "GiB",
        TEBIBYTES = "TiB",
        PEBIBYTES = "PiB",
        EXBIBYTES = "EiB",
        ZEBIBYTES = "ZiB",
        YOBIBYTES = "YiB",
    },
    UnitOfLength {
        MILLIMETERS = "mm",
        CENTIMETERS = "cm",
        METERS = "m",
        KILOMETERS = "km",
        INCHES = "in",
        FEET = "ft",
        YARDS = "yd",
        MILES = "mi",
        NAUTICAL_MILES = "nmi",
    },
    UnitOfMass {
        GRAMS = "g",
        KILOGRAMS = "kg",
        MILLIGRAMS = "mg",
        MICROGRAMS = "μg",
        OUNCES = "oz",
        POUNDS = "lb",
        STONES = "st",
    },
    UnitOfPower {
        MILLIWATT = "mW",
        WATT = "W",
        KILO_WATT = "kW",
        MEGA_WATT = "MW",
        GIGA_WATT = "GW",
        TERA_WATT = "TW",
        BTU_PER_HOUR = "BTU/h",
    },
    UnitOfPressure {
        MILLIPASCAL = "mPa",
        PA = "Pa",
        HPA = "hPa",
        KPA = "kPa",
        BAR = "bar",
        CBAR = "cbar",
        MBAR = "mbar",
        MMHG = "mmHg",
        INHG = "inHg",
        INH2O = "inH₂O",
        PSI = "psi",
        ATM = "atm",
    },
    UnitOfRadiationConcentration {
        BECQUEREL_PER_CUBIC_METER = "Bq/m³",
        PICOCURIES_PER_LITER = "pCi/L",
    },
    UnitOfRatio {
        PARTS_PER_MILLION = "ppm",
        PARTS_PER_BILLION = "ppb",
        PERCENTAGE = "%",
    },
    UnitOfReactiveEnergy {
        VOLT_AMPERE_REACTIVE_HOUR = "varh",
        KILO_VOLT_AMPERE_REACTIVE_HOUR = "kvarh",
    },
    UnitOfReactivePower {
        MILLIVOLT_AMPERE_REACTIVE = "mvar",
        VOLT_AMPERE_REACTIVE = "var",
        KILO_VOLT_AMPERE_REACTIVE = "kvar",
    },
    UnitOfSpeed {
        BEAUFORT = "Beaufort",
        FEET_PER_SECOND = "ft/s",
        INCHES_PER_SECOND = "in/s",
        METERS_PER_MINUTE = "m/min",
        METERS_PER_SECOND = "m/s",
        KILOMETERS_PER_HOUR = "km/h",
        KNOTS = "kn",
        MILES_PER_HOUR = "mph",
        MILLIMETERS_PER_SECOND = "mm/s",
    },
    UnitOfTemperature {
        CELSIUS = "°C",
        FAHRENHEIT = "°F",
        KELVIN = "K",
    },
    UnitOfTime {
        MICROSECONDS = "μs",
        MILLISECONDS = "ms",
        SECONDS = "s",
        MINUTES = "min",
        HOURS = "h",
        DAYS = "d",
        WEEKS = "w",
        MONTHS = "m",
        YEARS = "y",
    },
    UnitOfVolume {
        CUBIC_FEET = "ft³",
        CENTUM_CUBIC_FEET = "CCF",
        MILLE_CUBIC_FEET = "MCF",
        CUBIC_METERS = "m³",
        LITERS = "L",
        MILLILITERS = "mL",
        GALLONS = "gal",
        FLUID_OUNCES = "fl. oz.",
    },
    UnitOfVolumeFlowRate {
        CUBIC_METERS_PER_HOUR = "m³/h",
        CUBIC_METERS_PER_MINUTE = "m³/min",
        CUBIC_METERS_PER_SECOND = "m³/s",
        CUBIC_FEET_PER_MINUTE = "ft³/min",
        LITERS_PER_HOUR = "L/h",
        LITERS_PER_MINUTE = "L/min",
        LITERS_PER_SECOND = "L/s",
        GALLONS_PER_HOUR = "gal/h",
        GALLONS_PER_MINUTE = "gal/min",
        GALLONS_PER_DAY = "gal/d",
        MILLILITERS_PER_SECOND = "mL/s",
    },
    UnitOfVolumetricFlux {
        INCHES_PER_DAY = "in/d",
        INCHES_PER_HOUR = "in/h",
        MILLIMETERS_PER_DAY = "mm/d",
        MILLIMETERS_PER_HOUR = "mm/h",
    },
}

units! {
    ApparentPowerUnit, f64, linear, linear_ratio;
    MillivoltAmpere => [Some(UnitOfApparentPower::MILLIVOLT_AMPERE)] : 1e3,
    VoltAmpere => [Some(UnitOfApparentPower::VOLT_AMPERE)] : 1.0,
    KiloVoltAmpere => [Some(UnitOfApparentPower::KILO_VOLT_AMPERE)] : 1.0 / 1000.0,
}

units! {
    AreaUnit, f64, linear, linear_ratio;
    SquareMeters => [Some(UnitOfArea::SQUARE_METERS)] : 1.0,
    SquareCentimeters => [Some(UnitOfArea::SQUARE_CENTIMETERS)] : 1.0 / CM2_TO_M2,
    SquareMillimeters => [Some(UnitOfArea::SQUARE_MILLIMETERS)] : 1.0 / MM2_TO_M2,
    SquareKilometers => [Some(UnitOfArea::SQUARE_KILOMETERS)] : 1.0 / KM2_TO_M2,
    SquareInches => [Some(UnitOfArea::SQUARE_INCHES)] : 1.0 / IN2_TO_M2,
    SquareFeet => [Some(UnitOfArea::SQUARE_FEET)] : 1.0 / FT2_TO_M2,
    SquareYards => [Some(UnitOfArea::SQUARE_YARDS)] : 1.0 / YD2_TO_M2,
    SquareMiles => [Some(UnitOfArea::SQUARE_MILES)] : 1.0 / MI2_TO_M2,
    Acres => [Some(UnitOfArea::ACRES)] : 1.0 / ACRE_TO_M2,
    Hectares => [Some(UnitOfArea::HECTARES)] : 1.0 / HECTARE_TO_M2,
}

units! {
    BloodGlucoseConcentrationUnit, f64, linear, linear_ratio;
    MilligramsPerDeciliter => [Some(UnitOfBloodGlucoseConcentration::MILLIGRAMS_PER_DECILITER)] : GLUCOSE_MOLAR_MASS / 10.0,
    MillimolePerLiter => [Some(UnitOfBloodGlucoseConcentration::MILLIMOLE_PER_LITER)] : 1.0,
}

units! {
    CarbonMonoxideUnit, f64, linear, linear_ratio;
    PartsPerBillion => [Some(UnitOfRatio::PARTS_PER_BILLION)] : 1e9,
    PartsPerMillion => [Some(UnitOfRatio::PARTS_PER_MILLION)] : 1e6,
    MilligramsPerCubicMeter => [Some(UnitOfDensity::MILLIGRAMS_PER_CUBIC_METER)] : gas_mass_scale(CARBON_MONOXIDE_MOLAR_MASS, 1e3),
    MicrogramsPerCubicMeter => [Some(UnitOfDensity::MICROGRAMS_PER_CUBIC_METER)] : gas_mass_scale(CARBON_MONOXIDE_MOLAR_MASS, 1e6),
}

units! {
    ConductivityUnit, f64, linear, linear_ratio;
    MicrosiemensPerCm => [Some(UnitOfConductivity::MICROSIEMENS_PER_CM)] : 1.0,
    MillisiemensPerCm => [Some(UnitOfConductivity::MILLISIEMENS_PER_CM)] : 1e-3,
    SiemensPerCm => [Some(UnitOfConductivity::SIEMENS_PER_CM)] : 1e-6,
}

units! {
    DataRateUnit, f64, linear, linear_ratio;
    BitsPerSecond => [Some(UnitOfDataRate::BITS_PER_SECOND)] : 1.0,
    KilobitsPerSecond => [Some(UnitOfDataRate::KILOBITS_PER_SECOND)] : 1.0 / 1e3,
    MegabitsPerSecond => [Some(UnitOfDataRate::MEGABITS_PER_SECOND)] : 1.0 / 1e6,
    GigabitsPerSecond => [Some(UnitOfDataRate::GIGABITS_PER_SECOND)] : 1.0 / 1e9,
    BytesPerSecond => [Some(UnitOfDataRate::BYTES_PER_SECOND)] : 1.0 / 8.0,
    KilobytesPerSecond => [Some(UnitOfDataRate::KILOBYTES_PER_SECOND)] : 1.0 / 8e3,
    MegabytesPerSecond => [Some(UnitOfDataRate::MEGABYTES_PER_SECOND)] : 1.0 / 8e6,
    GigabytesPerSecond => [Some(UnitOfDataRate::GIGABYTES_PER_SECOND)] : 1.0 / 8e9,
    KibibytesPerSecond => [Some(UnitOfDataRate::KIBIBYTES_PER_SECOND)] : 1.0 / binary(13),
    MebibytesPerSecond => [Some(UnitOfDataRate::MEBIBYTES_PER_SECOND)] : 1.0 / binary(23),
    GibibytesPerSecond => [Some(UnitOfDataRate::GIBIBYTES_PER_SECOND)] : 1.0 / binary(33),
}

units! {
    DistanceUnit, f64, linear, linear_ratio;
    Meters => [Some(UnitOfLength::METERS)] : 1.0,
    Millimeters => [Some(UnitOfLength::MILLIMETERS)] : 1.0 / MM_TO_M,
    Centimeters => [Some(UnitOfLength::CENTIMETERS)] : 1.0 / CM_TO_M,
    Kilometers => [Some(UnitOfLength::KILOMETERS)] : 1.0 / KM_TO_M,
    Inches => [Some(UnitOfLength::INCHES)] : 1.0 / IN_TO_M,
    Feet => [Some(UnitOfLength::FEET)] : 1.0 / FOOT_TO_M,
    Yards => [Some(UnitOfLength::YARDS)] : 1.0 / YARD_TO_M,
    Miles => [Some(UnitOfLength::MILES)] : 1.0 / MILE_TO_M,
    NauticalMiles => [Some(UnitOfLength::NAUTICAL_MILES)] : 1.0 / NAUTICAL_MILE_TO_M,
}

units! {
    DurationUnit, f64, linear, linear_ratio;
    Microseconds => [Some(UnitOfTime::MICROSECONDS)] : 1000000.0,
    Milliseconds => [Some(UnitOfTime::MILLISECONDS)] : 1000.0,
    Seconds => [Some(UnitOfTime::SECONDS)] : 1.0,
    Minutes => [Some(UnitOfTime::MINUTES)] : 1.0 / MIN_TO_SEC,
    Hours => [Some(UnitOfTime::HOURS)] : 1.0 / HRS_TO_SECS,
    Days => [Some(UnitOfTime::DAYS)] : 1.0 / DAYS_TO_SECS,
    Weeks => [Some(UnitOfTime::WEEKS)] : 1.0 / (7.0 * DAYS_TO_SECS),
}

units! {
    ElectricCurrentUnit, f64, linear, linear_ratio;
    Ampere => [Some(UnitOfElectricCurrent::AMPERE)] : 1.0,
    Milliampere => [Some(UnitOfElectricCurrent::MILLIAMPERE)] : 1e3,
    Microampere => [Some(UnitOfElectricCurrent::MICROAMPERE)] : 1e6,
}

units! {
    FrequencyUnit, f64, linear, linear_ratio;
    Millihertz => [Some(UnitOfFrequency::MILLIHERTZ)] : 1e3,
    Hertz => [Some(UnitOfFrequency::HERTZ)] : 1.0,
    Kilohertz => [Some(UnitOfFrequency::KILOHERTZ)] : 1.0 / 1e3,
    Megahertz => [Some(UnitOfFrequency::MEGAHERTZ)] : 1.0 / 1e6,
    Gigahertz => [Some(UnitOfFrequency::GIGAHERTZ)] : 1.0 / 1e9,
}

units! {
    VoltageUnit, f64, linear, linear_ratio;
    Volt => [Some(UnitOfElectricPotential::VOLT)] : 1.0,
    Millivolt => [Some(UnitOfElectricPotential::MILLIVOLT)] : 1e3,
    Microvolt => [Some(UnitOfElectricPotential::MICROVOLT)] : 1e6,
    Kilovolt => [Some(UnitOfElectricPotential::KILOVOLT)] : 1.0 / 1e3,
    Megavolt => [Some(UnitOfElectricPotential::MEGAVOLT)] : 1.0 / 1e6,
}

units! {
    EnergyUnit, f64, linear, linear_ratio;
    Joule => [Some(UnitOfEnergy::JOULE)] : WH_TO_J * 1e3,
    KiloJoule => [Some(UnitOfEnergy::KILO_JOULE)] : WH_TO_J,
    MegaJoule => [Some(UnitOfEnergy::MEGA_JOULE)] : WH_TO_J / 1e3,
    GigaJoule => [Some(UnitOfEnergy::GIGA_JOULE)] : WH_TO_J / 1e6,
    MilliwattHour => [Some(UnitOfEnergy::MILLIWATT_HOUR)] : 1e6,
    WattHour => [Some(UnitOfEnergy::WATT_HOUR)] : 1e3,
    KiloWattHour => [Some(UnitOfEnergy::KILO_WATT_HOUR)] : 1.0,
    MegaWattHour => [Some(UnitOfEnergy::MEGA_WATT_HOUR)] : 1.0 / 1e3,
    GigaWattHour => [Some(UnitOfEnergy::GIGA_WATT_HOUR)] : 1.0 / 1e6,
    TeraWattHour => [Some(UnitOfEnergy::TERA_WATT_HOUR)] : 1.0 / 1e9,
    Calorie => [Some(UnitOfEnergy::CALORIE)] : WH_TO_CAL * 1e3,
    KiloCalorie => [Some(UnitOfEnergy::KILO_CALORIE)] : WH_TO_CAL,
    MegaCalorie => [Some(UnitOfEnergy::MEGA_CALORIE)] : WH_TO_CAL / 1e3,
    GigaCalorie => [Some(UnitOfEnergy::GIGA_CALORIE)] : WH_TO_CAL / 1e6,
    Therm => [Some(UnitOfEnergy::THERM)] : WH_TO_THERM_US * 1e3,
}

units! {
    EnergyDistanceUnit, EfficiencyScale, EfficiencyScale::convert_to, EfficiencyScale::ratio;
    KiloWattHourPer100Km => [Some(UnitOfEnergyDistance::KILO_WATT_HOUR_PER_100_KM)] : EfficiencyScale(1.0, Orientation::EnergyPerDistance),
    WattHourPerKm => [Some(UnitOfEnergyDistance::WATT_HOUR_PER_KM)] : EfficiencyScale(10.0, Orientation::EnergyPerDistance),
    MilesPerKiloWattHour => [Some(UnitOfEnergyDistance::MILES_PER_KILO_WATT_HOUR)] : EfficiencyScale(100.0 * KM_TO_M / MILE_TO_M, Orientation::DistancePerEnergy),
    KmPerKiloWattHour => [Some(UnitOfEnergyDistance::KM_PER_KILO_WATT_HOUR)] : EfficiencyScale(100.0, Orientation::DistancePerEnergy),
}

units! {
    InformationUnit, f64, linear, linear_ratio;
    Bits => [Some(UnitOfInformation::BITS)] : 1.0,
    Kilobits => [Some(UnitOfInformation::KILOBITS)] : 1.0 / 1e3,
    Megabits => [Some(UnitOfInformation::MEGABITS)] : 1.0 / 1e6,
    Gigabits => [Some(UnitOfInformation::GIGABITS)] : 1.0 / 1e9,
    Bytes => [Some(UnitOfInformation::BYTES)] : 1.0 / 8.0,
    Kilobytes => [Some(UnitOfInformation::KILOBYTES)] : 1.0 / 8e3,
    Megabytes => [Some(UnitOfInformation::MEGABYTES)] : 1.0 / 8e6,
    Gigabytes => [Some(UnitOfInformation::GIGABYTES)] : 1.0 / 8e9,
    Terabytes => [Some(UnitOfInformation::TERABYTES)] : 1.0 / 8e12,
    Petabytes => [Some(UnitOfInformation::PETABYTES)] : 1.0 / 8e15,
    Exabytes => [Some(UnitOfInformation::EXABYTES)] : 1.0 / 8e18,
    Zettabytes => [Some(UnitOfInformation::ZETTABYTES)] : 1.0 / 8e21,
    Yottabytes => [Some(UnitOfInformation::YOTTABYTES)] : 1.0 / 8e24,
    Kibibytes => [Some(UnitOfInformation::KIBIBYTES)] : 1.0 / binary(13),
    Mebibytes => [Some(UnitOfInformation::MEBIBYTES)] : 1.0 / binary(23),
    Gibibytes => [Some(UnitOfInformation::GIBIBYTES)] : 1.0 / binary(33),
    Tebibytes => [Some(UnitOfInformation::TEBIBYTES)] : 1.0 / binary(43),
    Pebibytes => [Some(UnitOfInformation::PEBIBYTES)] : 1.0 / binary(53),
    Exbibytes => [Some(UnitOfInformation::EXBIBYTES)] : 1.0 / binary(63),
    Zebibytes => [Some(UnitOfInformation::ZEBIBYTES)] : 1.0 / binary(73),
    Yobibytes => [Some(UnitOfInformation::YOBIBYTES)] : 1.0 / binary(83),
}

units! {
    MassUnit, f64, linear, linear_ratio;
    Micrograms => [Some(UnitOfMass::MICROGRAMS)] : 1e6,
    Milligrams => [Some(UnitOfMass::MILLIGRAMS)] : 1e3,
    Grams => [Some(UnitOfMass::GRAMS)] : 1.0,
    Kilograms => [Some(UnitOfMass::KILOGRAMS)] : 1.0 / 1000.0,
    Ounces => [Some(UnitOfMass::OUNCES)] : 1.0 / OUNCE_TO_G,
    Pounds => [Some(UnitOfMass::POUNDS)] : 1.0 / POUND_TO_G,
    Stones => [Some(UnitOfMass::STONES)] : 1.0 / STONE_TO_G,
}

units! {
    MassVolumeConcentrationUnit, f64, linear, linear_ratio;
    MicrogramsPerCubicMeter => [Some(UnitOfDensity::MICROGRAMS_PER_CUBIC_METER)] : 1_000_000.0,
    MilligramsPerCubicMeter => [Some(UnitOfDensity::MILLIGRAMS_PER_CUBIC_METER)] : 1000.0,
    GramsPerCubicMeter => [Some(UnitOfDensity::GRAMS_PER_CUBIC_METER)] : 1.0,
}

units! {
    NitrogenDioxideUnit, f64, linear, linear_ratio;
    PartsPerBillion => [Some(UnitOfRatio::PARTS_PER_BILLION)] : 1e9,
    PartsPerMillion => [Some(UnitOfRatio::PARTS_PER_MILLION)] : 1e6,
    MicrogramsPerCubicMeter => [Some(UnitOfDensity::MICROGRAMS_PER_CUBIC_METER)] : gas_mass_scale(NITROGEN_DIOXIDE_MOLAR_MASS, 1e6),
}

units! {
    NitrogenMonoxideUnit, f64, linear, linear_ratio;
    PartsPerBillion => [Some(UnitOfRatio::PARTS_PER_BILLION)] : 1e9,
    MicrogramsPerCubicMeter => [Some(UnitOfDensity::MICROGRAMS_PER_CUBIC_METER)] : gas_mass_scale(NITROGEN_MONOXIDE_MOLAR_MASS, 1e6),
}

units! {
    OzoneUnit, f64, linear, linear_ratio;
    PartsPerBillion => [Some(UnitOfRatio::PARTS_PER_BILLION)] : 1e9,
    PartsPerMillion => [Some(UnitOfRatio::PARTS_PER_MILLION)] : 1e6,
    MicrogramsPerCubicMeter => [Some(UnitOfDensity::MICROGRAMS_PER_CUBIC_METER)] : gas_mass_scale(OZONE_MOLAR_MASS, 1e6),
}

units! {
    PowerUnit, f64, linear, linear_ratio;
    Milliwatt => [Some(UnitOfPower::MILLIWATT)] : 1e3,
    Watt => [Some(UnitOfPower::WATT)] : 1.0,
    KiloWatt => [Some(UnitOfPower::KILO_WATT)] : 1.0 / 1000.0,
    MegaWatt => [Some(UnitOfPower::MEGA_WATT)] : 1.0 / 1e6,
    GigaWatt => [Some(UnitOfPower::GIGA_WATT)] : 1.0 / 1e9,
    TeraWatt => [Some(UnitOfPower::TERA_WATT)] : 1.0 / 1e12,
    BtuPerHour => [Some(UnitOfPower::BTU_PER_HOUR)] : 1.0 / 0.29307107,
}

units! {
    PressureUnit, f64, linear, linear_ratio;
    Millipascal => [Some(UnitOfPressure::MILLIPASCAL)] : 1e3,
    Pa => [Some(UnitOfPressure::PA)] : 1.0,
    Hpa => [Some(UnitOfPressure::HPA)] : 1.0 / 100.0,
    Kpa => [Some(UnitOfPressure::KPA)] : 1.0 / 1000.0,
    Bar => [Some(UnitOfPressure::BAR)] : 1.0 / 100000.0,
    Cbar => [Some(UnitOfPressure::CBAR)] : 1.0 / 1000.0,
    Mbar => [Some(UnitOfPressure::MBAR)] : 1.0 / 100.0,
    Inhg => [Some(UnitOfPressure::INHG)] : 1.0 / (IN_TO_M * 1000.0 * STANDARD_GRAVITY * MERCURY_DENSITY),
    Inh2o => [Some(UnitOfPressure::INH2O)] : 1.0 / INH2O_TO_PA,
    Psi => [Some(UnitOfPressure::PSI)] : 1.0 / 6894.757,
    Mmhg => [Some(UnitOfPressure::MMHG)] : 1.0 / (MM_TO_M * 1000.0 * STANDARD_GRAVITY * MERCURY_DENSITY),
    Atm => [Some(UnitOfPressure::ATM)] : 1.0 / 101325.0,
}

units! {
    RadiationConcentrationUnit, f64, linear, linear_ratio;
    BecquerelPerCubicMeter => [Some(UnitOfRadiationConcentration::BECQUEREL_PER_CUBIC_METER)] : 1.0,
    PicocuriesPerLiter => [Some(UnitOfRadiationConcentration::PICOCURIES_PER_LITER)] : 1.0 / PICOCURIES_PER_LITER_TO_BECQUEREL_PER_CUBIC_METER,
}

units! {
    ReactiveEnergyUnit, f64, linear, linear_ratio;
    VoltAmpereReactiveHour => [Some(UnitOfReactiveEnergy::VOLT_AMPERE_REACTIVE_HOUR)] : 1.0,
    KiloVoltAmpereReactiveHour => [Some(UnitOfReactiveEnergy::KILO_VOLT_AMPERE_REACTIVE_HOUR)] : 1.0 / 1e3,
}

units! {
    ReactivePowerUnit, f64, linear, linear_ratio;
    MillivoltAmpereReactive => [Some(UnitOfReactivePower::MILLIVOLT_AMPERE_REACTIVE)] : 1e3,
    VoltAmpereReactive => [Some(UnitOfReactivePower::VOLT_AMPERE_REACTIVE)] : 1.0,
    KiloVoltAmpereReactive => [Some(UnitOfReactivePower::KILO_VOLT_AMPERE_REACTIVE)] : 1.0 / 1000.0,
}

units! {
    SpeedUnit, SpeedScale, SpeedScale::convert_to, SpeedScale::ratio;
    InchesPerDay => [Some(UnitOfVolumetricFlux::INCHES_PER_DAY)] : SpeedScale::Linear(DAYS_TO_SECS / IN_TO_M),
    InchesPerHour => [Some(UnitOfVolumetricFlux::INCHES_PER_HOUR)] : SpeedScale::Linear(HRS_TO_SECS / IN_TO_M),
    MillimetersPerDay => [Some(UnitOfVolumetricFlux::MILLIMETERS_PER_DAY)] : SpeedScale::Linear(DAYS_TO_SECS / MM_TO_M),
    MillimetersPerHour => [Some(UnitOfVolumetricFlux::MILLIMETERS_PER_HOUR)] : SpeedScale::Linear(HRS_TO_SECS / MM_TO_M),
    FeetPerSecond => [Some(UnitOfSpeed::FEET_PER_SECOND)] : SpeedScale::Linear(1.0 / FOOT_TO_M),
    InchesPerSecond => [Some(UnitOfSpeed::INCHES_PER_SECOND)] : SpeedScale::Linear(1.0 / IN_TO_M),
    KilometersPerHour => [Some(UnitOfSpeed::KILOMETERS_PER_HOUR)] : SpeedScale::Linear(HRS_TO_SECS / KM_TO_M),
    Knots => [Some(UnitOfSpeed::KNOTS)] : SpeedScale::Linear(HRS_TO_SECS / NAUTICAL_MILE_TO_M),
    MetersPerMinute => [Some(UnitOfSpeed::METERS_PER_MINUTE)] : SpeedScale::Linear(MIN_TO_SEC),
    MetersPerSecond => [Some(UnitOfSpeed::METERS_PER_SECOND)] : SpeedScale::Linear(1.0),
    MillimetersPerSecond => [Some(UnitOfSpeed::MILLIMETERS_PER_SECOND)] : SpeedScale::Linear(1.0 / MM_TO_M),
    MilesPerHour => [Some(UnitOfSpeed::MILES_PER_HOUR)] : SpeedScale::Linear(HRS_TO_SECS / MILE_TO_M),
    Beaufort => [Some(UnitOfSpeed::BEAUFORT)] : SpeedScale::Beaufort,
}

units! {
    SulphurDioxideUnit, f64, linear, linear_ratio;
    PartsPerBillion => [Some(UnitOfRatio::PARTS_PER_BILLION)] : 1e9,
    MicrogramsPerCubicMeter => [Some(UnitOfDensity::MICROGRAMS_PER_CUBIC_METER)] : gas_mass_scale(SULPHUR_DIOXIDE_MOLAR_MASS, 1e6),
}

units! {
    TemperatureUnit, TemperatureScale, TemperatureScale::prepare, TemperatureScale::ratio;
    Celsius => [Some(UnitOfTemperature::CELSIUS)] : TemperatureScale::Celsius,
    Fahrenheit => [Some(UnitOfTemperature::FAHRENHEIT)] : TemperatureScale::Fahrenheit,
    Kelvin => [Some(UnitOfTemperature::KELVIN)] : TemperatureScale::Kelvin,
}

units! {
    TemperatureDeltaUnit, f64, linear, linear_ratio;
    Celsius => [Some(UnitOfTemperature::CELSIUS)] : TemperatureScale::Celsius.ratio(),
    Fahrenheit => [Some(UnitOfTemperature::FAHRENHEIT)] : TemperatureScale::Fahrenheit.ratio(),
    Kelvin => [Some(UnitOfTemperature::KELVIN)] : TemperatureScale::Kelvin.ratio(),
}

units! {
    UnitlessRatioUnit, f64, linear, linear_ratio;
    Dimensionless => [None] : 1.0,
    PartsPerBillion => [Some(UnitOfRatio::PARTS_PER_BILLION)] : 1000000000.0,
    PartsPerMillion => [Some(UnitOfRatio::PARTS_PER_MILLION)] : 1000000.0,
    Percentage => [Some(UnitOfRatio::PERCENTAGE)] : 100.0,
}

units! {
    VolumeUnit, f64, linear, linear_ratio;
    Liters => [Some(UnitOfVolume::LITERS)] : 1.0 / L_TO_CUBIC_METER,
    Milliliters => [Some(UnitOfVolume::MILLILITERS)] : 1.0 / ML_TO_CUBIC_METER,
    Gallons => [Some(UnitOfVolume::GALLONS)] : 1.0 / GALLON_TO_CUBIC_METER,
    FluidOunces => [Some(UnitOfVolume::FLUID_OUNCES)] : 1.0 / FLUID_OUNCE_TO_CUBIC_METER,
    CubicMeters => [Some(UnitOfVolume::CUBIC_METERS)] : 1.0,
    CubicFeet => [Some(UnitOfVolume::CUBIC_FEET)] : 1.0 / CUBIC_FOOT_TO_CUBIC_METER,
    CentumCubicFeet => [Some(UnitOfVolume::CENTUM_CUBIC_FEET)] : 1.0 / (100.0 * CUBIC_FOOT_TO_CUBIC_METER),
    MilleCubicFeet => [Some(UnitOfVolume::MILLE_CUBIC_FEET)] : 1.0 / (1000.0 * CUBIC_FOOT_TO_CUBIC_METER),
}

units! {
    VolumeFlowRateUnit, f64, linear, linear_ratio;
    CubicMetersPerHour => [Some(UnitOfVolumeFlowRate::CUBIC_METERS_PER_HOUR)] : 1.0,
    CubicMetersPerMinute => [Some(UnitOfVolumeFlowRate::CUBIC_METERS_PER_MINUTE)] : 1.0 / HRS_TO_MINUTES,
    CubicMetersPerSecond => [Some(UnitOfVolumeFlowRate::CUBIC_METERS_PER_SECOND)] : 1.0 / HRS_TO_SECS,
    CubicFeetPerMinute => [Some(UnitOfVolumeFlowRate::CUBIC_FEET_PER_MINUTE)] : 1.0 / (HRS_TO_MINUTES * CUBIC_FOOT_TO_CUBIC_METER),
    LitersPerHour => [Some(UnitOfVolumeFlowRate::LITERS_PER_HOUR)] : 1.0 / L_TO_CUBIC_METER,
    LitersPerMinute => [Some(UnitOfVolumeFlowRate::LITERS_PER_MINUTE)] : 1.0 / (HRS_TO_MINUTES * L_TO_CUBIC_METER),
    LitersPerSecond => [Some(UnitOfVolumeFlowRate::LITERS_PER_SECOND)] : 1.0 / (HRS_TO_SECS * L_TO_CUBIC_METER),
    GallonsPerHour => [Some(UnitOfVolumeFlowRate::GALLONS_PER_HOUR)] : 1.0 / GALLON_TO_CUBIC_METER,
    GallonsPerMinute => [Some(UnitOfVolumeFlowRate::GALLONS_PER_MINUTE)] : 1.0 / (HRS_TO_MINUTES * GALLON_TO_CUBIC_METER),
    GallonsPerDay => [Some(UnitOfVolumeFlowRate::GALLONS_PER_DAY)] : DAYS_TO_HRS / GALLON_TO_CUBIC_METER,
    MillilitersPerSecond => [Some(UnitOfVolumeFlowRate::MILLILITERS_PER_SECOND)] : 1.0 / (HRS_TO_SECS * ML_TO_CUBIC_METER),
}

converter_families! {
    ApparentPower => ApparentPowerUnit, ApparentPowerConverter, "apparent_power";
    Area => AreaUnit, AreaConverter, "area";
    BloodGlucoseConcentration => BloodGlucoseConcentrationUnit, BloodGlucoseConcentrationConverter, "blood_glucose_concentration";
    CarbonMonoxide => CarbonMonoxideUnit, CarbonMonoxideConcentrationConverter, "carbon_monoxide";
    Conductivity => ConductivityUnit, ConductivityConverter, "conductivity";
    DataRate => DataRateUnit, DataRateConverter, "data_rate";
    Distance => DistanceUnit, DistanceConverter, "distance";
    Duration => DurationUnit, DurationConverter, "duration";
    ElectricCurrent => ElectricCurrentUnit, ElectricCurrentConverter, "electric_current";
    Frequency => FrequencyUnit, FrequencyConverter, "frequency";
    Voltage => VoltageUnit, ElectricPotentialConverter, "voltage";
    Energy => EnergyUnit, EnergyConverter, "energy";
    EnergyDistance => EnergyDistanceUnit, EnergyDistanceConverter, "energy_distance";
    Information => InformationUnit, InformationConverter, "information";
    Mass => MassUnit, MassConverter, "mass";
    MassVolumeConcentration => MassVolumeConcentrationUnit, MassVolumeConcentrationConverter, "concentration";
    NitrogenDioxide => NitrogenDioxideUnit, NitrogenDioxideConcentrationConverter, "nitrogen_dioxide";
    NitrogenMonoxide => NitrogenMonoxideUnit, NitrogenMonoxideConcentrationConverter, "nitrogen_monoxide";
    Ozone => OzoneUnit, OzoneConcentrationConverter, "ozone";
    Power => PowerUnit, PowerConverter, "power";
    Pressure => PressureUnit, PressureConverter, "pressure";
    RadiationConcentration => RadiationConcentrationUnit, RadiationConcentrationConverter, "radiation_concentration";
    ReactiveEnergy => ReactiveEnergyUnit, ReactiveEnergyConverter, "reactive_energy";
    ReactivePower => ReactivePowerUnit, ReactivePowerConverter, "reactive_power";
    Speed => SpeedUnit, SpeedConverter, "speed";
    SulphurDioxide => SulphurDioxideUnit, SulphurDioxideConcentrationConverter, "sulphur_dioxide";
    Temperature => TemperatureUnit, TemperatureConverter, "temperature";
    TemperatureDelta => TemperatureDeltaUnit, TemperatureDeltaConverter, "temperature_delta";
    UnitlessRatio => UnitlessRatioUnit, UnitlessRatioConverter, "unitless";
    Volume => VolumeUnit, VolumeConverter, "volume";
    VolumeFlowRate => VolumeFlowRateUnit, VolumeFlowRateConverter, "volume_flow_rate";
}
