use serde_json::Value;

use super::{ConversionError, UnitFamily};

/// A checked finite numeric reading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading(f64);

impl Reading {
    /// Return the checked numeric value.
    pub fn value(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for Reading {
    type Error = ConversionError;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        if value.is_finite() {
            Ok(Self(value))
        } else {
            Err(ConversionError::NonFiniteReading)
        }
    }
}

impl TryFrom<&Value> for Reading {
    type Error = ConversionError;

    fn try_from(value: &Value) -> Result<Self, Self::Error> {
        let Value::Number(number) = value else {
            return Err(ConversionError::NonNumericReading);
        };
        Self::try_from(number.as_f64().ok_or(ConversionError::NonFiniteReading)?)
    }
}

impl UnitFamily {
    /// Resolve the unit pair, then check and convert a JSON reading.
    pub fn convert_reading(
        self,
        from: Option<&str>,
        to: Option<&str>,
        value: &Value,
    ) -> Result<f64, ConversionError> {
        let conversion = self.conversion(from, to)?;
        conversion.apply(Reading::try_from(value)?)
    }

    /// Resolve the unit pair, then convert a JSON number or accept an absent reading.
    pub fn convert_optional_reading(
        self,
        from: Option<&str>,
        to: Option<&str>,
        value: &Value,
    ) -> Result<Option<f64>, ConversionError> {
        let conversion = self.conversion(from, to)?;
        let reading = if value.is_null() {
            None
        } else {
            Some(Reading::try_from(value)?)
        };
        conversion.apply_optional(reading)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_checked_reading_rejects_every_nonfinite_number() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                Reading::try_from(value),
                Err(ConversionError::NonFiniteReading)
            );
        }
        assert_eq!(
            Reading::try_from(-0.0).unwrap().value().to_bits(),
            (-0.0_f64).to_bits()
        );
    }

    #[test]
    fn a_number_uses_the_shared_conversion_and_identity_keeps_the_value() {
        let family = UnitFamily::Temperature;
        assert_eq!(
            family.convert_reading(Some("°C"), Some("°F"), &json!(20)),
            Ok(68.0)
        );
        assert_eq!(
            family.convert_reading(Some("unlisted"), Some("unlisted"), &json!(20)),
            Ok(20.0)
        );
    }

    #[test]
    fn readings_do_not_coerce_strings_or_other_json_types_to_numbers() {
        for value in [json!("20"), json!(true), json!([]), json!({}), Value::Null] {
            assert_eq!(
                UnitFamily::Temperature.convert_reading(Some("°C"), Some("°F"), &value),
                Err(ConversionError::NonNumericReading)
            );
        }
    }

    #[test]
    fn invalid_units_precede_an_invalid_or_absent_reading() {
        let family = UnitFamily::Speed;
        let error = ConversionError::UnrecognizedUnit {
            family,
            unit: Some("m/s".into()),
        };
        assert_eq!(
            family.convert_reading(Some("unlisted"), Some("m/s"), &json!("invalid")),
            Err(error.clone())
        );
        assert_eq!(
            family.convert_optional_reading(Some("unlisted"), Some("m/s"), &Value::Null),
            Err(error)
        );
    }

    #[test]
    fn optional_readings_accept_null_but_do_not_hide_wrong_types() {
        let family = UnitFamily::EnergyDistance;
        let from = Some("kWh/100km");
        let to = Some("km/kWh");
        assert_eq!(
            family.convert_optional_reading(from, to, &json!(40)),
            Ok(Some(2.5))
        );
        assert_eq!(
            family.convert_optional_reading(from, to, &Value::Null),
            Ok(None)
        );
        assert_eq!(
            family.convert_optional_reading(from, to, &json!(0)),
            Ok(None)
        );
        assert_eq!(
            family.convert_optional_reading(from, to, &json!("0")),
            Err(ConversionError::NonNumericReading)
        );
    }
}
