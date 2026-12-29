use serde_json::Value;

use super::{ConversionError, UnitFamily};

/// Identity preserves the input number. Other conversions produce a float.
///
/// A float result can be infinite even though the input was finite.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ConvertedReading {
    Signed(i64),
    Unsigned(u64),
    Float(f64),
}

impl ConvertedReading {
    pub(super) fn as_f64(self) -> f64 {
        match self {
            Self::Float(value) => value,
            Self::Signed(value) => value as f64,
            Self::Unsigned(value) => value as f64,
        }
    }
}

/// A checked finite numeric reading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading(ConvertedReading);

impl Reading {
    /// Return the checked value as a float. Large integers may round.
    pub fn value(self) -> f64 {
        self.0.as_f64()
    }

    pub(super) fn exact(self) -> ConvertedReading {
        self.0
    }

    pub(super) fn is_zero(self) -> bool {
        match self.0 {
            ConvertedReading::Float(value) => value == 0.0,
            ConvertedReading::Signed(value) => value == 0,
            ConvertedReading::Unsigned(value) => value == 0,
        }
    }
}

impl TryFrom<f64> for Reading {
    type Error = ConversionError;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        if value.is_finite() {
            Ok(Self(ConvertedReading::Float(value)))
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
        if let Some(value) = number.as_u64() {
            Ok(Self(ConvertedReading::Unsigned(value)))
        } else if let Some(value) = number.as_i64() {
            Ok(Self(ConvertedReading::Signed(value)))
        } else {
            Self::try_from(number.as_f64().ok_or(ConversionError::NonFiniteReading)?)
        }
    }
}

impl UnitFamily {
    /// Resolve the unit pair, then check and convert a JSON reading.
    pub fn convert_reading(
        self,
        from: Option<&str>,
        to: Option<&str>,
        value: &Value,
    ) -> Result<ConvertedReading, ConversionError> {
        let conversion = self.conversion(from, to)?;
        conversion.apply_exact(Reading::try_from(value)?)
    }

    /// Resolve the unit pair, then convert a JSON number or accept an absent reading.
    pub fn convert_optional_reading(
        self,
        from: Option<&str>,
        to: Option<&str>,
        value: &Value,
    ) -> Result<Option<ConvertedReading>, ConversionError> {
        let conversion = self.conversion(from, to)?;
        let reading = if value.is_null() {
            None
        } else {
            Some(Reading::try_from(value)?)
        };
        conversion.apply_optional_exact(reading)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::units::{Conversion, InformationUnit};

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
            Ok(ConvertedReading::Float(68.0))
        );
        assert_eq!(
            family.convert_reading(Some("unlisted"), Some("unlisted"), &json!(20)),
            Ok(ConvertedReading::Unsigned(20))
        );
    }

    #[test]
    fn byte_identity_preserves_integer_precision_in_required_and_optional_readings() {
        let bytes = Some("B");
        let family = UnitFamily::Information;
        for (input, expected) in [
            // The first positive integer that cannot round-trip through f64.
            (
                json!(9_007_199_254_740_993_u64),
                ConvertedReading::Unsigned(9_007_199_254_740_993),
            ),
            (
                json!(-9_007_199_254_740_993_i64),
                ConvertedReading::Signed(-9_007_199_254_740_993),
            ),
            (json!(u64::MAX), ConvertedReading::Unsigned(u64::MAX)),
            (json!(i64::MIN), ConvertedReading::Signed(i64::MIN)),
        ] {
            assert_eq!(
                [
                    family.convert_reading(bytes, bytes, &input).map(Some),
                    family.convert_optional_reading(bytes, bytes, &input),
                ],
                [Ok(Some(expected)), Ok(Some(expected))],
                "input {input}"
            );
        }
    }

    #[test]
    fn prepared_conversion_can_return_exact_integer_identity() {
        let pair = Conversion::for_units(InformationUnit::Bytes, InformationUnit::Bytes);
        let input = json!(u64::MAX);
        assert_eq!(
            pair.apply_exact(Reading::try_from(&input).unwrap()),
            Ok(ConvertedReading::Unsigned(u64::MAX))
        );
    }

    #[test]
    fn floating_identity_preserves_fraction_and_both_zero_signs() {
        let family = UnitFamily::EnergyDistance;
        let unit = Some("km/kWh");
        for value in [1.25_f64, -0.0, 0.0] {
            let input = json!(value);
            let results = [
                family.convert_reading(unit, unit, &input).map(Some),
                family.convert_optional_reading(unit, unit, &input),
            ];
            for result in results {
                let Ok(Some(ConvertedReading::Float(actual))) = result else {
                    panic!("expected a present float for {value:?}, got {result:?}");
                };
                assert_eq!(actual.to_bits(), value.to_bits());
            }
        }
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
    fn equal_unknown_labels_do_not_bypass_reading_validation() {
        let family = UnitFamily::Temperature;
        let unknown = Some("unlisted");
        assert_eq!(
            family.convert_reading(unknown, unknown, &Value::Null),
            Err(ConversionError::NonNumericReading)
        );
        assert_eq!(
            family.convert_optional_reading(unknown, unknown, &Value::Null),
            Ok(None)
        );
        assert_eq!(
            family.convert_optional_reading(unknown, unknown, &json!("20")),
            Err(ConversionError::NonNumericReading)
        );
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
            Ok(Some(ConvertedReading::Float(2.5)))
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
        assert_eq!(
            family.convert_optional_reading(from, to, &json!(-0.0)),
            Ok(None)
        );
        assert_eq!(
            family.convert_reading(from, to, &json!(-0.0)),
            Err(ConversionError::ReciprocalZero)
        );
        assert_eq!(
            family.convert_optional_reading(Some("km/kWh"), from, &json!(f64::from_bits(1))),
            Err(ConversionError::ReciprocalZero)
        );
    }
}
