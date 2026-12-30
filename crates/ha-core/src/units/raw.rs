//! Checked conversion from one raw JSON reading.
//!
//! The pre-decoded `Value` APIs cannot recover digits lost during JSON decoding.
//! Use raw input when an integer outside the machine range must survive identity.

use serde::de::IgnoredAny;
use serde_json::Value;
use thiserror::Error;

use super::{Conversion, ConversionError, ConvertedReading, Reading, UnitFamily};

/// A validated JSON integer outside the machine integer range.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WideInteger<'a>(&'a str);

impl<'a> WideInteger<'a> {
    /// Return the signed decimal token without surrounding whitespace.
    pub const fn as_str(self) -> &'a str {
        self.0
    }
}

/// An exact integer identity or an ordinary checked conversion result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RawConvertedReading<'a> {
    Number(ConvertedReading),
    WideInteger(WideInteger<'a>),
}

/// A raw JSON reading could not be decoded or converted.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RawReadingError {
    #[error("unit conversion requires exactly one valid JSON value")]
    MalformedJson,
    #[error("unit conversion requires a numeric reading")]
    NonNumeric,
    #[error(transparent)]
    Conversion(#[from] ConversionError),
}

/// A checked JSON number that has not discarded any wide integer digits.
///
/// Construct this from the original JSON text. A pre-decoded `Value` may
/// already have rounded a wide integer, and its original digits are then lost.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawReading<'a>(RawNumber<'a>);

#[derive(Clone, Copy, Debug, PartialEq)]
enum RawNumber<'a> {
    Narrow(Reading),
    Wide(WideInteger<'a>),
}

enum JsonReading<'a> {
    Float(&'a str),
    Integer(&'a str),
    NonNumeric,
}

impl<'a> JsonReading<'a> {
    fn parse(json: &'a str) -> Result<Self, RawReadingError> {
        let token = trim_json_whitespace(json);
        let digits = token.strip_prefix('-').unwrap_or(token);
        match digits.as_bytes() {
            [b'0'] => return Ok(Self::Integer("0")),
            [b'1'..=b'9', rest @ ..] if rest.iter().all(u8::is_ascii_digit) => {
                return Ok(Self::Integer(token));
            }
            _ => {}
        }

        // Validate the rest with serde's JSON parser, without first rounding
        // a float or rejecting an otherwise valid number for its magnitude.
        serde_json::from_str::<IgnoredAny>(token).map_err(|_| RawReadingError::MalformedJson)?;
        if matches!(token.as_bytes().first(), Some(b'-' | b'0'..=b'9')) {
            Ok(Self::Float(token))
        } else {
            Ok(Self::NonNumeric)
        }
    }

    fn number(self) -> Result<RawReading<'a>, RawReadingError> {
        let number = match self {
            Self::Float(token) => RawNumber::Narrow(finite_float(token)?),
            Self::Integer(token) => {
                let narrow = token
                    .parse::<u64>()
                    .map(Value::from)
                    .or_else(|_| token.parse::<i64>().map(Value::from));
                match narrow {
                    Ok(value) => RawNumber::Narrow(Reading::try_from(&value)?),
                    Err(_) => RawNumber::Wide(WideInteger(token)),
                }
            }
            Self::NonNumeric => return Err(RawReadingError::NonNumeric),
        };
        Ok(RawReading(number))
    }
}

pub(crate) fn trim_json_whitespace(json: &str) -> &str {
    json.trim_matches([' ', '\t', '\n', '\r'])
}

fn finite_float(token: &str) -> Result<Reading, ConversionError> {
    let value = token
        .parse::<f64>()
        .map_err(|_| ConversionError::NonFiniteReading)?;
    Reading::try_from(value)
}

impl<'a> RawReading<'a> {
    /// Check a complete JSON value before it is decoded into a `Value`.
    pub fn parse_json(json: &'a str) -> Result<Self, RawReadingError> {
        JsonReading::parse(json)?.number()
    }
}

impl Conversion {
    /// Preserve wide integer identity and use the same plan for arithmetic.
    pub fn apply_raw<'a>(
        self,
        reading: RawReading<'a>,
    ) -> Result<RawConvertedReading<'a>, RawReadingError> {
        let reading = match reading.0 {
            RawNumber::Narrow(reading) => reading,
            RawNumber::Wide(integer) if self.is_identity() => {
                return Ok(RawConvertedReading::WideInteger(integer));
            }
            RawNumber::Wide(integer) => finite_float(integer.as_str())?,
        };
        Ok(RawConvertedReading::Number(self.apply_exact(reading)?))
    }
}

impl UnitFamily {
    /// Validate JSON syntax, resolve the unit pair, then check and convert its reading.
    pub fn convert_raw_reading<'a>(
        self,
        from: Option<&str>,
        to: Option<&str>,
        json: &'a str,
    ) -> Result<RawConvertedReading<'a>, RawReadingError> {
        let json = JsonReading::parse(json)?;
        self.conversion(from, to)?.apply_raw(json.number()?)
    }
}
