use std::cmp::Ordering;

use super::unicode::decimal_digit;
use super::{Bounds, NumberKind, Output, RequestError};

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
        let rhs = Self::truncated(value);
        let (lhs, rhs) = (self.0.as_str(), rhs.0.as_str());
        let ordering = match (lhs.strip_prefix('-'), rhs.strip_prefix('-')) {
            (Some(lhs), Some(rhs)) => magnitude(rhs, lhs),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => magnitude(lhs, rhs),
        };
        Some(ordering.then_with(|| {
            0.0_f64
                .partial_cmp(&value.fract())
                .unwrap_or(Ordering::Equal)
        }))
    }

    fn to_float(&self) -> Option<f64> {
        self.0.parse().ok()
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
    Minimum(f64),
    Maximum(f64),
    Inclusive { min: f64, max: f64 },
}

impl NumberRule {
    pub(super) fn new(output: NumberKind, bounds: Bounds) -> Result<Self, RequestError> {
        let range = match bounds {
            Bounds::Inclusive { min, max } if min.is_finite() && max.is_finite() && min <= max => {
                Range::Inclusive { min, max }
            }
            Bounds::Maximum { max } if max.is_finite() => Range::Maximum(max),
            Bounds::Minimum { min } if min.is_finite() => Range::Minimum(min),
            Bounds::Unbounded => Range::Unbounded,
            _ => return Err(RequestError::Invalid("invalid numeric bounds".to_owned())),
        };
        Ok(Self { output, range })
    }

    pub(super) fn expected(&self) -> String {
        match self.range {
            Range::Inclusive { min, max } => {
                format!("expected a number between {min:.1} and {max:.1}")
            }
            Range::Maximum(max) => format!("expected a number less than or equal to {max:.1}"),
            Range::Minimum(min) => format!("expected a number greater than or equal to {min:.1}"),
            Range::Unbounded => "expected a number".to_owned(),
        }
    }

    fn contains(&self, cmp: impl Fn(f64) -> Option<Ordering>) -> bool {
        let above = |min| matches!(cmp(min), Some(Ordering::Equal | Ordering::Greater));
        let below = |max| matches!(cmp(max), Some(Ordering::Equal | Ordering::Less));
        match self.range {
            Range::Inclusive { min, max } => above(min) && below(max),
            Range::Maximum(max) => below(max),
            Range::Minimum(min) => above(min),
            Range::Unbounded => true,
        }
    }

    pub(super) fn integer(&self, input: &Integer) -> Option<Output> {
        match self.output {
            NumberKind::Float => self.float(input.to_float()?),
            NumberKind::Int => self
                .contains(|bound| input.compare_float(bound))
                .then(|| Output::Int(input.0.clone())),
        }
    }

    pub(super) fn float(&self, input: f64) -> Option<Output> {
        if !input.is_finite() {
            return None;
        }
        match self.output {
            NumberKind::Float => self
                .contains(|bound| input.partial_cmp(&bound))
                .then(|| Output::Float(format!("{input:?}"))),
            NumberKind::Int => self.integer(&Integer::truncated(input)),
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
