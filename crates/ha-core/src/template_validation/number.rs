use std::cmp::Ordering;

use super::unicode::decimal_digit;
use super::{Bound, Bounds, NumberKind, Output, RequestError};

/// Canonical decimal integer, without a machine-width limit.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Integer(String);

impl Integer {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let (negative, digits) = match text.strip_prefix('-') {
            Some(digits) => (true, digits),
            None => (false, text),
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let digits = digits.trim_start_matches('0');
        Some(Self(if digits.is_empty() {
            "0".to_owned()
        } else if negative {
            format!("-{digits}")
        } else {
            digits.to_owned()
        }))
    }

    pub(super) fn truncated(value: f64) -> Self {
        let value = value.trunc();
        Self(if value == 0.0 {
            "0".to_owned()
        } else {
            format!("{value:.0}")
        })
    }

    pub(super) fn text(&self) -> &str {
        &self.0
    }

    pub(super) fn is_zero(&self) -> bool {
        self.0 == "0"
    }

    pub(super) fn compare_float(&self, value: f64) -> Option<Ordering> {
        if value.is_nan() {
            return None;
        }
        if value.is_infinite() {
            return Some(if value.is_sign_positive() {
                Ordering::Less
            } else {
                Ordering::Greater
            });
        }
        Some(self.compare(&Self::truncated(value)).then_with(|| {
            0.0_f64
                .partial_cmp(&value.fract())
                .unwrap_or(Ordering::Equal)
        }))
    }

    fn compare(&self, other: &Self) -> Ordering {
        let (lhs, rhs) = (self.0.as_str(), other.0.as_str());
        match (lhs.strip_prefix('-'), rhs.strip_prefix('-')) {
            (Some(lhs), Some(rhs)) => magnitude(rhs, lhs),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => magnitude(lhs, rhs),
        }
    }

    fn to_float(&self) -> Result<f64, RequestError> {
        self.0
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or(RequestError::IntegerToFloatOverflow)
    }
}

fn magnitude(lhs: &str, rhs: &str) -> Ordering {
    lhs.len().cmp(&rhs.len()).then_with(|| lhs.cmp(rhs))
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Float {
    Finite(f64),
    Infinity { negative: bool },
    Nan,
}

impl PartialEq for Float {
    fn eq(&self, other: &Self) -> bool {
        // This compares identity claims, not Python numeric equality.
        self.value().to_bits() == other.value().to_bits()
    }
}

impl Float {
    pub(super) fn python_text(self) -> String {
        match self {
            Self::Finite(value) => python_float_text(value),
            Self::Infinity { negative: true } => "-inf".into(),
            Self::Infinity { negative: false } => "inf".into(),
            Self::Nan => "nan".into(),
        }
    }

    pub(super) fn parse_wire(text: &str) -> Option<Self> {
        match text {
            "nan" => Some(Self::Nan),
            "inf" => Some(Self::Infinity { negative: false }),
            "-inf" => Some(Self::Infinity { negative: true }),
            text => text
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(Self::Finite),
        }
    }

    pub(super) fn value(self) -> f64 {
        match self {
            Self::Finite(value) => value,
            Self::Infinity { negative: false } => f64::INFINITY,
            Self::Infinity { negative: true } => f64::NEG_INFINITY,
            Self::Nan => f64::NAN,
        }
    }
}

fn python_float_text(value: f64) -> String {
    // The JSON writer supplies the shortest round-trip digits, with ties to even.
    // Python uses fixed notation for decimal exponents -4 through 15.
    let shortest = serde_json::to_string(&value).expect("writing a float to a String cannot fail");
    let (sign, unsigned) = shortest
        .strip_prefix('-')
        .map_or(("", shortest.as_str()), |text| ("-", text));
    let (mantissa, exponent) = unsigned.split_once('e').map_or((unsigned, 0), |(m, e)| {
        (
            m,
            e.parse::<i32>().expect("JSON float exponent is an integer"),
        )
    });
    let whole = mantissa.find('.').unwrap_or(mantissa.len());
    let digits = mantissa.replace('.', "");
    let significant = digits.trim_start_matches('0');
    if significant.is_empty() {
        return format!("{sign}0.0");
    }
    let point = whole as i32 + exponent - (digits.len() - significant.len()) as i32;
    let significant = significant.trim_end_matches('0');
    if !(-3..=16).contains(&point) {
        let (first, rest) = significant.split_at(1);
        let exponent = point - 1;
        return if rest.is_empty() {
            format!("{sign}{first}e{exponent:+03}")
        } else {
            format!("{sign}{first}.{rest}e{exponent:+03}")
        };
    }
    if point <= 0 {
        return format!(
            "{sign}0.{}{significant}",
            "0".repeat(point.unsigned_abs() as usize)
        );
    }
    let point = point as usize;
    if point >= significant.len() {
        return format!(
            "{sign}{significant}{}.0",
            "0".repeat(point - significant.len())
        );
    }
    let (whole, fractional) = significant.split_at(point);
    format!("{sign}{whole}.{fractional}")
}

/// A checked range. Absent bounds are distinct from numeric values.
#[derive(Debug)]
pub(super) struct NumberRule {
    output: NumberKind,
    range: Range,
}

#[derive(Debug)]
enum Range {
    Unbounded,
    Minimum(Limit),
    Maximum(Limit),
    Inclusive { min: Limit, max: Limit },
}

#[derive(Debug)]
enum Limit {
    Integer { exact: Integer, display: f64 },
    Float(f64),
}

impl Limit {
    fn new(bound: Bound) -> Result<Self, RequestError> {
        Ok(match bound {
            Bound::Float(value) if value.is_finite() => Self::Float(value),
            Bound::Float(_) => return Err(invalid_bounds()),
            Bound::Signed(value) => Self::Integer {
                exact: Integer(value.to_string()),
                display: value as f64,
            },
            Bound::Unsigned(value) => Self::Integer {
                exact: Integer(value.to_string()),
                display: value as f64,
            },
        })
    }

    fn exact(&self) -> Operand<'_> {
        match self {
            Self::Float(value) => Operand::Float(*value),
            Self::Integer { exact, .. } => Operand::Integer(exact),
        }
    }

    fn display(&self) -> f64 {
        // Python's fixed-point formatting rounds integer bounds through a float.
        match *self {
            Self::Integer { display, .. } | Self::Float(display) => display,
        }
    }
}

#[derive(Clone, Copy)]
enum Operand<'a> {
    Integer(&'a Integer),
    Float(f64),
}

impl Operand<'_> {
    fn compare(self, other: Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Integer(lhs), Self::Integer(rhs)) => Some(lhs.compare(rhs)),
            (Self::Integer(lhs), Self::Float(rhs)) => lhs.compare_float(rhs),
            (Self::Float(lhs), Self::Integer(rhs)) => rhs.compare_float(lhs).map(Ordering::reverse),
            (Self::Float(lhs), Self::Float(rhs)) => lhs.partial_cmp(&rhs),
        }
    }
}

fn invalid_bounds() -> RequestError {
    RequestError::Invalid("invalid numeric bounds".to_owned())
}

impl NumberRule {
    pub(super) fn new(output: NumberKind, bounds: Bounds) -> Result<Self, RequestError> {
        let range = match bounds {
            Bounds::Inclusive { min, max } => {
                let (min, max) = (Limit::new(min)?, Limit::new(max)?);
                if !matches!(
                    min.exact().compare(max.exact()),
                    Some(Ordering::Less | Ordering::Equal)
                ) {
                    return Err(invalid_bounds());
                }
                Range::Inclusive { min, max }
            }
            Bounds::Maximum { max } => Range::Maximum(Limit::new(max)?),
            Bounds::Minimum { min } => Range::Minimum(Limit::new(min)?),
            Bounds::Unbounded => Range::Unbounded,
        };
        Ok(Self { output, range })
    }

    pub(super) fn expected(&self) -> String {
        match &self.range {
            Range::Inclusive { min, max } => {
                format!(
                    "expected a number between {:.1} and {:.1}",
                    min.display(),
                    max.display()
                )
            }
            Range::Maximum(max) => format!(
                "expected a number less than or equal to {:.1}",
                max.display()
            ),
            Range::Minimum(min) => format!(
                "expected a number greater than or equal to {:.1}",
                min.display()
            ),
            Range::Unbounded => "expected a number".to_owned(),
        }
    }

    fn contains(&self, value: Operand<'_>) -> bool {
        let above = |min: &Limit| {
            matches!(
                value.compare(min.exact()),
                Some(Ordering::Equal | Ordering::Greater)
            )
        };
        let below = |max: &Limit| {
            matches!(
                value.compare(max.exact()),
                Some(Ordering::Equal | Ordering::Less)
            )
        };
        match &self.range {
            Range::Inclusive { min, max } => above(min) && below(max),
            Range::Maximum(max) => below(max),
            Range::Minimum(min) => above(min),
            Range::Unbounded => true,
        }
    }

    pub(super) fn integer(&self, input: &Integer) -> Result<Option<Output>, RequestError> {
        Ok(match self.output {
            NumberKind::Float => self.float(input.to_float()?),
            NumberKind::Int => self.keep_integer(input),
        })
    }

    fn keep_integer(&self, input: &Integer) -> Option<Output> {
        self.contains(Operand::Integer(input))
            .then(|| Output::Int(input.0.clone()))
    }

    pub(super) fn float(&self, input: f64) -> Option<Output> {
        if !input.is_finite() {
            return None;
        }
        match self.output {
            NumberKind::Float => self
                .contains(Operand::Float(input))
                .then(|| Output::Float(format!("{input:?}"))),
            NumberKind::Int => self.keep_integer(&Integer::truncated(input)),
        }
    }
}

pub(super) fn parse_numeric_text(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_ascii() && !text.contains('_') {
        return text.parse().ok();
    }
    let mut ascii = String::with_capacity(text.len());
    let mut previous_digit = false;
    let mut chars = text
        .chars()
        .map(|ch| decimal_digit(ch).unwrap_or(ch))
        .peekable();
    // Python only permits separators between two decimal digits.
    while let Some(ch) = chars.next() {
        if ch == '_' {
            if !previous_digit || !chars.peek().is_some_and(char::is_ascii_digit) {
                return None;
            }
        } else {
            ascii.push(ch);
        }
        previous_digit = ch.is_ascii_digit();
    }
    ascii.parse().ok()
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use crate::template_validation::{execute, Outcome, Request, RequestError};

    fn validate(
        return_type: &str,
        bounds: Value,
        kind: &str,
        value: &str,
    ) -> Result<Outcome, RequestError> {
        let args = json!({
            "op": "validate",
            "target": {"kind": "preview", "name": "Test", "attribute": "state"},
            "validator": {"kind": "number", "return_type": return_type, "bounds": bounds},
            "input": {"value": {"kind": kind, "value": value}, "display": value},
        });
        execute(serde_json::from_value::<Request>(args).expect("numeric wire request"))
    }

    #[test]
    fn an_integer_at_the_exact_inclusive_maximum_is_kept() {
        let bounds = json!({"kind": "inclusive", "min": 0.0, "max": 9_007_199_254_740_993_u64});
        let kept = validate("int", bounds.clone(), "int", "9007199254740993").unwrap();
        let rejected = validate("int", bounds, "int", "9007199254740994").unwrap();
        assert_eq!(kept.result, super::Output::Int("9007199254740993".into()));
        assert_eq!(kept.diagnostic, None);
        assert_eq!(rejected.result, super::Output::Null);
        assert!(rejected.diagnostic.is_some());
    }

    #[test]
    fn an_integer_at_the_exact_negative_minimum_is_kept() {
        let bounds = json!({"kind": "minimum", "min": -9_007_199_254_740_993_i64});
        let kept = validate("int", bounds.clone(), "int", "-9007199254740993").unwrap();
        let rejected = validate("int", bounds, "int", "-9007199254740994").unwrap();
        assert_eq!(kept.result, super::Output::Int("-9007199254740993".into()));
        assert_eq!(kept.diagnostic, None);
        assert_eq!(rejected.result, super::Output::Null);
        assert!(rejected.diagnostic.is_some());
    }

    #[test]
    fn a_float_just_above_an_integer_maximum_is_rejected() {
        let bounds = json!({"kind": "maximum", "max": 9_007_199_254_740_995_u64});
        let kept = validate("float", bounds.clone(), "float", "9007199254740994.0").unwrap();
        let rejected = validate("float", bounds, "float", "9007199254740996.0").unwrap();
        assert_eq!(
            kept.result,
            super::Output::Float("9007199254740994.0".into())
        );
        assert_eq!(kept.diagnostic, None);
        assert_eq!(rejected.result, super::Output::Null);
        assert_eq!(
            rejected.diagnostic.as_deref(),
            Some("Received invalid state: 9007199254740996.0 for entity Test, expected a number less than or equal to 9007199254740996.0")
        );
    }

    #[test]
    fn a_reversed_integer_range_is_rejected_even_if_the_bounds_round_to_the_same_float() {
        let bounds = json!({
            "kind": "inclusive", "min": 9_007_199_254_740_993_u64, "max": 9_007_199_254_740_992_u64
        });
        let error = validate("int", bounds, "int", "9007199254740992").unwrap_err();
        assert_eq!(
            error,
            RequestError::Invalid("invalid numeric bounds".into())
        );
    }

    #[test]
    fn converting_a_huge_integer_to_float_reports_overflow_instead_of_null() {
        let huge = format!("1{}", "0".repeat(400));
        let error = validate("float", json!({"kind": "unbounded"}), "int", &huge).unwrap_err();
        assert_eq!(error.to_string(), "int too large to convert to float");
    }

    #[test]
    fn numeric_text_that_parses_as_infinity_is_still_an_ordinary_rejection() {
        let result = validate("float", json!({"kind": "unbounded"}), "string", "1e400").unwrap();
        assert_eq!(result.result, super::Output::Null);
        assert_eq!(
            result.diagnostic.as_deref(),
            Some("Received invalid state: 1e400 for entity Test, expected a number")
        );
    }
}
