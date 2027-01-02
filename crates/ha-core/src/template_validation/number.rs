use std::cmp::Ordering;

use super::unicode::decimal_digit;
use super::{Bound, Bounds, DecimalBound, NumberKind, Output, RequestError};

/// Canonical decimal integer, without a machine-width limit.
#[derive(Clone, Debug, PartialEq, Eq)]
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

pub(crate) fn python_float_text(value: f64) -> String {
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
    fn new(bound: &Bound) -> Result<Self, RequestError> {
        Ok(match *bound {
            Bound::Decimal(DecimalBound(ref exact)) => Self::Integer {
                exact: exact.clone(),
                display: exact.to_float()?,
            },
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
    pub(super) fn new(output: NumberKind, bounds: &Bounds) -> Result<Self, RequestError> {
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
        let bounds =
            json!({"kind": "inclusive", "min": {"float": "0.0"}, "max": 9_007_199_254_740_993_u64});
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

    fn wire_request(kind: &str, bounds: &str, value: &str) -> String {
        format!(
            r#"{{
                "op":"validate",
                "target":{{"kind":"preview","name":"Test","attribute":"state"}},
                "validator":{{"kind":"number","return_type":"{kind}","bounds":{bounds}}},
                "input":{{"value":{{"kind":"{kind}","value":"{value}"}},"display":"{value}"}}
            }}"#
        )
    }

    fn validate_wire(bounds: &str, value: &str) -> Result<Outcome, RequestError> {
        let request: Request = serde_json::from_str(&wire_request("int", bounds, value)).unwrap();
        execute(request)
    }

    fn validate_round_tripped_float_wire(bounds: &str, value: &str) -> Outcome {
        let request: Request = serde_json::from_str(&wire_request("float", bounds, value)).unwrap();
        let serialized = serde_json::to_string(&request).unwrap();
        execute(serde_json::from_str(&serialized).unwrap()).unwrap()
    }

    #[test]
    fn a_decimal_maximum_above_u64_keeps_the_exact_endpoint_only() {
        let bounds = r#"{"kind":"maximum","max":"18446744073709551617"}"#;
        let kept = validate_wire(bounds, "18446744073709551617").unwrap();
        let rejected = validate_wire(bounds, "18446744073709551618").unwrap();
        assert_eq!(
            kept.result,
            super::Output::Int("18446744073709551617".into())
        );
        assert_eq!(kept.diagnostic, None);
        assert_eq!(rejected.result, super::Output::Null);
        assert_eq!(
            rejected.diagnostic.as_deref(),
            Some(
                "Received invalid state: 18446744073709551618 for entity Test, expected a number less than or equal to 18446744073709551616.0"
            )
        );
    }

    #[test]
    fn a_decimal_minimum_below_i64_keeps_the_exact_endpoint_only() {
        let bounds = r#"{"kind":"minimum","min":"-9223372036854775809"}"#;
        let kept = validate_wire(bounds, "-9223372036854775809").unwrap();
        let rejected = validate_wire(bounds, "-9223372036854775810").unwrap();
        assert_eq!(
            kept.result,
            super::Output::Int("-9223372036854775809".into())
        );
        assert_eq!(kept.diagnostic, None);
        assert_eq!(rejected.result, super::Output::Null);
        assert_eq!(
            rejected.diagnostic.as_deref(),
            Some(
                "Received invalid state: -9223372036854775810 for entity Test, expected a number greater than or equal to -9223372036854775808.0"
            )
        );
    }

    #[test]
    fn decimal_bounds_are_compared_before_any_float_rounding() {
        let bounds =
            r#"{"kind":"inclusive","min":"18446744073709551618","max":"18446744073709551617"}"#;
        assert_eq!(
            validate_wire(bounds, "18446744073709551617").unwrap_err(),
            RequestError::Invalid("invalid numeric bounds".into())
        );
    }

    #[test]
    fn decimal_encoding_preserves_integer_bounds_beyond_javascript_safe_range() {
        let bounds = r#"{"kind":"maximum","max":"9007199254740993"}"#;
        let kept = validate_wire(bounds, "9007199254740993").unwrap();
        assert_eq!(kept.result, super::Output::Int("9007199254740993".into()));
        assert_eq!(kept.diagnostic, None);
        assert_eq!(
            validate_wire(bounds, "9007199254740994").unwrap().result,
            super::Output::Null
        );
    }

    #[test]
    fn bare_floats_and_overflowing_bare_integers_are_binding_errors() {
        let tokens = [
            "0.9999999999999999",
            "12.5",
            "1.0",
            "1e0",
            "-0.0",
            "18446744073709551617",
            "-9223372036854775809",
            "9007199254740992.0",
            "1.8446744073709551617e19",
        ];
        let accepted: Vec<_> = tokens
            .into_iter()
            .filter(|token| {
                let bounds = format!(r#"{{"kind":"maximum","max":{token}}}"#);
                serde_json::from_str::<Request>(&wire_request("int", &bounds, "0")).is_ok()
            })
            .collect();
        assert!(
            accepted.is_empty(),
            "accepted untagged numeric bounds: {accepted:?}"
        );
    }

    #[test]
    fn a_tagged_minimum_below_one_keeps_its_endpoint_after_a_wire_round_trip() {
        // This is the float immediately below 1.0.
        let endpoint = "0.9999999999999999";
        let bounds = r#"{"kind":"minimum","min":{"float":"0.9999999999999999"}}"#;
        let outcome = validate_round_tripped_float_wire(bounds, endpoint);
        assert_eq!(outcome.result, super::Output::Float(endpoint.into()));
        assert_eq!(outcome.diagnostic, None);
    }

    #[test]
    fn a_tagged_maximum_below_one_rejects_one_after_a_wire_round_trip() {
        let bounds = r#"{"kind":"maximum","max":{"float":"0.9999999999999999"}}"#;
        let outcome = validate_round_tripped_float_wire(bounds, "1.0");
        assert_eq!(outcome.result, super::Output::Null);
        assert_eq!(
            outcome.diagnostic.as_deref(),
            Some("Received invalid state: 1.0 for entity Test, expected a number less than or equal to 1.0")
        );
    }

    #[test]
    fn a_tagged_negative_zero_bound_keeps_its_tag_and_sign() {
        let wire = r#"{"float":"-0.0"}"#;
        let bound: super::Bound = serde_json::from_str(wire).unwrap();
        let serialized = serde_json::to_string(&bound).unwrap();
        let round_tripped: super::Bound = serde_json::from_str(&serialized).unwrap();
        let super::Bound::Float(value) = round_tripped else {
            panic!("negative zero must remain a float bound");
        };
        assert_eq!(value.to_bits(), (-0.0_f64).to_bits());
        assert_eq!(serialized, wire);
    }

    #[test]
    fn a_tagged_wide_float_keeps_float_comparison_and_survives_a_wire_round_trip() {
        let bounds = r#"{"kind":"maximum","max":{"float":"1.8446744073709552e19"}}"#;
        let value = "18446744073709551617";
        let request: Request = serde_json::from_str(&wire_request("int", bounds, value)).unwrap();
        let serialized = serde_json::to_string(&request).unwrap();
        let round_tripped: Request = serde_json::from_str(&serialized).unwrap();
        let kept = validate_wire(bounds, "18446744073709551616").unwrap();
        assert_eq!(
            kept.result,
            super::Output::Int("18446744073709551616".into())
        );
        let rejected = execute(round_tripped).unwrap();
        assert_eq!(rejected.result, super::Output::Null);
        assert_eq!(
            rejected.diagnostic.as_deref(),
            Some(
                "Received invalid state: 18446744073709551617 for entity Test, expected a number less than or equal to 18446744073709551616.0"
            )
        );
    }

    #[test]
    fn exact_decimal_and_explicit_float_bounds_reject_malformed_spellings() {
        for token in [
            r#""+1""#,
            r#""01""#,
            r#""-0""#,
            r#""1.0""#,
            r#""1e19""#,
            r#"" 1""#,
            r#"{"float":"inf"}"#,
            r#"{"float":1e20}"#,
        ] {
            let bounds = format!(r#"{{"kind":"maximum","max":{token}}}"#);
            let parsed = serde_json::from_str::<Request>(&wire_request("int", &bounds, "0"));
            assert!(parsed.is_err(), "accepted malformed bound {token}");
        }
    }

    #[test]
    fn bare_integer_and_tagged_float_bounds_keep_their_numeric_types() {
        for (bounds, inside, outside) in [
            (
                r#"{"kind":"minimum","min":-9223372036854775808}"#,
                "-9223372036854775808",
                "-9223372036854775809",
            ),
            (
                r#"{"kind":"maximum","max":18446744073709551615}"#,
                "18446744073709551615",
                "18446744073709551616",
            ),
            (r#"{"kind":"minimum","min":{"float":"12.5"}}"#, "13", "12"),
        ] {
            let kept = validate_wire(bounds, inside).unwrap();
            assert_eq!(kept.result, super::Output::Int(inside.into()));
            assert_eq!(kept.diagnostic, None);
            let rejected = validate_wire(bounds, outside).unwrap();
            assert_eq!(rejected.result, super::Output::Null);
            assert!(rejected.diagnostic.is_some());
        }
    }

    #[test]
    fn an_integer_bound_too_large_for_stock_diagnostics_reports_overflow() {
        let bound = format!("1{}", "0".repeat(400));
        let bounds = format!(r#"{{"kind":"maximum","max":"{bound}"}}"#);
        assert_eq!(
            validate_wire(&bounds, "0").unwrap_err(),
            RequestError::IntegerToFloatOverflow
        );
    }
}
