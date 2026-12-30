//! Inclusive state counts and directional scaling between device ranges.

use thiserror::Error;

/// A checked pair of finite endpoints with a finite inclusive state count.
#[derive(Clone, Copy, Debug)]
pub struct StateRange {
    offset: f64,
    states: f64,
}

/// A directional scale with a nonzero source state count.
#[derive(Clone, Copy, Debug)]
pub struct RangeMap {
    source: StateRange,
    target: StateRange,
}

/// A range or value cannot be represented by the scaling operation.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum ScalingError {
    #[error("range endpoints and state count must be finite")]
    NonFiniteRange,
    #[error("source range has zero states")]
    ZeroSourceStates,
    #[error("input must be finite")]
    NonFiniteValue,
    #[error("scaled result is not finite")]
    NonFiniteResult,
    #[error("integer result is out of range")]
    IntegerOutOfRange,
}

impl StateRange {
    /// Check endpoints and their derived state count.
    pub fn new(low: f64, high: f64) -> Result<Self, ScalingError> {
        let states = high - low + 1.0;
        if !states.is_finite() {
            return Err(ScalingError::NonFiniteRange);
        }
        Ok(Self {
            offset: low - 1.0,
            states,
        })
    }

    /// Return the signed inclusive state count.
    pub fn states(self) -> f64 {
        self.states
    }

    /// Return the state count truncated toward zero.
    pub fn int_states(self) -> Result<i64, ScalingError> {
        checked_integer(self.states)
    }
}

impl RangeMap {
    /// Prepare a map from checked ranges.
    pub fn new(source: StateRange, target: StateRange) -> Result<Self, ScalingError> {
        if source.states == 0.0 {
            return Err(ScalingError::ZeroSourceStates);
        }
        Ok(Self { source, target })
    }

    /// Swap source and target if the new source has a nonzero state count.
    pub fn reversed(self) -> Result<Self, ScalingError> {
        Self::new(self.target, self.source)
    }

    /// Return the continuous scaled value, including extrapolated values.
    pub fn scale(self, value: f64) -> Result<f64, ScalingError> {
        let numerator = self.scaled_numerator(value)?;
        finite_result(numerator / self.source.states + self.target.offset)
    }

    /// Floor the quotient before adding the target offset and truncating.
    pub fn scale_to_int(self, value: f64) -> Result<i64, ScalingError> {
        let numerator = self.scaled_numerator(value)?;
        let quotient = floor_div(numerator, self.source.states);
        checked_integer(finite_result(quotient + self.target.offset)?)
    }

    fn scaled_numerator(self, value: f64) -> Result<f64, ScalingError> {
        if !value.is_finite() {
            return Err(ScalingError::NonFiniteValue);
        }
        finite_result((value - self.source.offset) * self.target.states)
    }
}

fn finite_result(value: f64) -> Result<f64, ScalingError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(ScalingError::NonFiniteResult)
    }
}

fn checked_integer(value: f64) -> Result<i64, ScalingError> {
    // 2^63 is the first out-of-range float above i64::MAX.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    let truncated = value.trunc();
    if (-LIMIT..LIMIT).contains(&truncated) {
        Ok(truncated as i64)
    } else {
        Err(ScalingError::IntegerOutOfRange)
    }
}

fn floor_div(numerator: f64, denominator: f64) -> f64 {
    // CPython float floor division uses the remainder to recover the
    // integral quotient that true division can round across a boundary.
    let remainder = numerator % denominator;
    let mut quotient = (numerator - remainder) / denominator;
    if remainder != 0.0 && remainder.is_sign_negative() != denominator.is_sign_negative() {
        quotient -= 1.0;
    }
    let lower = quotient.floor();
    if quotient - lower > 0.5 {
        lower + 1.0
    } else {
        lower
    }
}

#[cfg(test)]
mod tests {
    use super::{RangeMap, ScalingError, StateRange};

    fn range(low: f64, high: f64) -> StateRange {
        StateRange::new(low, high).unwrap()
    }

    #[test]
    fn state_count_includes_the_first_state_even_for_a_singleton() {
        assert_eq!(range(0.0, 3.0).states(), 4.0);
        assert_eq!(range(5.0, 5.0).states(), 1.0);
    }

    #[test]
    fn integer_state_count_truncates_fractional_counts_toward_zero() {
        assert_eq!(range(1.0, 3.5).states(), 3.5);
        assert_eq!(range(1.0, 3.5).int_states(), Ok(3));
        assert_eq!(range(4.5, 2.0).int_states(), Ok(-1));
    }

    #[test]
    fn a_reversed_map_uses_the_other_range_offset_and_is_not_an_endpoint_lerp() {
        let map = RangeMap::new(range(0.0, 3.0), range(0.0, 7.0)).unwrap();
        assert_eq!(map.scale(0.0), Ok(1.0));
        assert_eq!(map.scale_to_int(0.0), Ok(1));
        assert_eq!(map.reversed().unwrap().scale(1.0), Ok(0.0));
        let offset = RangeMap::new(range(101.0, 255.0), range(101.0, 200.0)).unwrap();
        assert_eq!(offset.scale_to_int(101.0), Ok(100));
        let asymmetric = RangeMap::new(range(101.0, 255.0), range(1.0, 100.0)).unwrap();
        assert_eq!(asymmetric.scale(255.0), Ok(100.0));
        assert_eq!(asymmetric.reversed().unwrap().scale(100.0), Ok(255.0));
    }

    #[test]
    fn continuous_scaling_keeps_fractions_and_extrapolates() {
        let map = RangeMap::new(range(1.0, 100.0), range(1.0, 255.0)).unwrap();
        assert_eq!(map.scale(50.0), Ok(127.5));
        assert_eq!(map.scale(4.0), Ok(10.2));
        let map = RangeMap::new(range(1.0, 4.0), range(1.0, 100.0)).unwrap();
        assert_eq!(map.scale(5.0), Ok(125.0));
        assert_eq!(map.scale_to_int(-0.5), Ok(-13));
    }

    #[test]
    fn integer_scaling_floors_before_applying_the_fractional_target_offset() {
        let map = RangeMap::new(range(1.0, 2.0), range(0.5, 2.5)).unwrap();
        assert_eq!(map.scale_to_int(1.3), Ok(0));
    }

    #[test]
    fn floor_division_keeps_the_stock_boundary_when_true_division_rounds_up() {
        let map = RangeMap::new(range(0.0, 0.1), range(1.0, 1.0)).unwrap();
        assert_eq!(map.scale(10.0), Ok(10.0));
        assert_eq!(map.scale_to_int(10.0), Ok(9));
    }

    #[test]
    fn zero_states_are_allowed_in_the_target_but_cannot_form_a_denominator() {
        let zero = range(3.0, 2.0);
        let ordinary = range(1.0, 4.0);
        assert_eq!(zero.states(), 0.0);
        assert!(matches!(
            RangeMap::new(zero, ordinary),
            Err(ScalingError::ZeroSourceStates)
        ));
        let constant = RangeMap::new(ordinary, zero).unwrap();
        assert_eq!(constant.scale(2.0), Ok(2.0));
        assert!(matches!(
            constant.reversed(),
            Err(ScalingError::ZeroSourceStates)
        ));
    }

    #[test]
    fn a_negative_state_count_retains_the_direction_and_the_floor_rule() {
        let map = RangeMap::new(range(4.0, 2.0), range(1.0, 100.0)).unwrap();
        assert_eq!(map.scale(5.0), Ok(-200.0));
        assert_eq!(map.scale_to_int(3.125), Ok(-13));
    }

    #[test]
    fn nonfinite_arithmetic_and_integer_overflow_return_typed_errors() {
        for (low, high) in [(f64::NAN, 1.0), (0.0, f64::INFINITY), (-f64::MAX, f64::MAX)] {
            assert!(matches!(
                StateRange::new(low, high),
                Err(ScalingError::NonFiniteRange)
            ));
        }
        let map = RangeMap::new(range(1.0, 1.0), range(1.0, 2.0)).unwrap();
        assert_eq!(map.scale(f64::INFINITY), Err(ScalingError::NonFiniteValue));
        assert_eq!(map.scale(f64::MAX), Err(ScalingError::NonFiniteResult));
        let too_large = 9_223_372_036_854_775_808.0;
        assert_eq!(
            range(0.0, too_large).int_states(),
            Err(ScalingError::IntegerOutOfRange)
        );
        assert_eq!(
            map.scale_to_int(too_large),
            Err(ScalingError::IntegerOutOfRange)
        );
    }
}
