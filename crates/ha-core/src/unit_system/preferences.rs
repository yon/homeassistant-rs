//! Built-in sensor preferences. The catalog is independent of these decisions.

use super::{SensorDeviceClass, SystemKind};

pub(super) fn target(
    system: SystemKind,
    class: SensorDeviceClass,
    source: &'static str,
) -> Option<&'static str> {
    use SensorDeviceClass::*;
    use SystemKind::{Metric, UsCustomary};

    let target = match (system, class) {
        (Metric, Area) => match source {
            "in²" => "cm²",
            "ft²" | "yd²" => "m²",
            "mi²" => "km²",
            "ac" => "ha",
            _ => return None,
        },
        (UsCustomary, Area) => match source {
            "mm²" | "cm²" => "in²",
            "m²" => "ft²",
            "km²" => "mi²",
            "ha" => "ac",
            _ => return None,
        },
        (Metric, AtmosphericPressure) => "hPa",
        (UsCustomary, AtmosphericPressure) => "inHg",
        (Metric, Distance) => match source {
            "ft" | "yd" => "m",
            "in" => "mm",
            "mi" | "nmi" => "km",
            _ => return None,
        },
        (UsCustomary, Distance) => match source {
            "cm" | "mm" => "in",
            "m" => "ft",
            "km" => "mi",
            _ => return None,
        },
        (Metric, Gas | Volume | Water) => match (class, source) {
            (_, "CCF" | "MCF" | "ft³") => "m³",
            (Volume | Water, "gal") => "L",
            (Volume, "fl. oz.") => "mL",
            _ => return None,
        },
        (UsCustomary, Gas | Volume | Water) => match (class, source) {
            (_, "m³") | (Gas, "L") => "ft³",
            (Volume | Water, "L") => "gal",
            (Volume, "mL") => "fl. oz.",
            _ => return None,
        },
        (Metric, Precipitation) if source == "in" => "mm",
        (UsCustomary, Precipitation) if matches!(source, "cm" | "mm") => "in",
        (Metric, Pressure) => match source {
            "psi" | "inH₂O" => "kPa",
            "inHg" => "hPa",
            _ => return None,
        },
        (UsCustomary, Pressure) => match source {
            "mmHg" | "inHg" => "inHg",
            _ => "psi",
        },
        (Metric, Radon) => "Bq/m³",
        (UsCustomary, Radon) => "pCi/L",
        (Metric, Speed) if matches!(source, "ft/s" | "mph") => "km/h",
        (Metric, Speed) if source == "in/s" => "mm/s",
        (UsCustomary, Speed) if matches!(source, "m/s" | "km/h") => "mph",
        (UsCustomary, Speed) if matches!(source, "m/min" | "mm/s") => "in/s",
        (Metric, Speed | PrecipitationIntensity) => match source {
            "in/d" => "mm/d",
            "in/h" => "mm/h",
            _ => return None,
        },
        (UsCustomary, Speed | PrecipitationIntensity) => match source {
            "mm/d" => "in/d",
            "mm/h" => "in/h",
            _ => return None,
        },
        (Metric, VolumeFlowRate) => match source {
            "ft³/min" => "m³/min",
            "gal/min" => "L/min",
            // There is no L/d; use the closest available time basis.
            "gal/d" | "gal/h" => "L/h",
            _ => return None,
        },
        (UsCustomary, VolumeFlowRate) => match source {
            "m³/s" | "m³/min" | "m³/h" => "ft³/min",
            "mL/s" | "L/s" | "L/min" => "gal/min",
            "L/h" => "gal/h",
            _ => return None,
        },
        (Metric, WindSpeed) if source != "kn" => "km/h",
        (UsCustomary, WindSpeed) if source != "kn" => "mph",
        (_, Precipitation | WindSpeed) => return None,
    };
    (target != source).then_some(target)
}
