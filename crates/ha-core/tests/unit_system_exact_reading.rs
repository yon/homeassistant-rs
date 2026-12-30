use ha_core::unit_system::{DefaultUnit, SystemKind, UnitSystem};
use ha_core::units::ConvertedReading;
use serde_json::json;

// Observe both the existing float API and the shared exact result without
// converting a returned integer back through a float in the test.
trait Observe {
    fn observe(self) -> ConvertedReading;
}

impl Observe for f64 {
    fn observe(self) -> ConvertedReading {
        ConvertedReading::Float(self)
    }
}

impl Observe for ConvertedReading {
    fn observe(self) -> ConvertedReading {
        self
    }
}

#[test]
fn unchanged_household_length_preserves_a_wide_positive_integer() {
    let metric = UnitSystem::builtin(SystemKind::Metric);
    let value = 9_007_199_254_740_993_u64;
    let result = metric
        .convert_reading(DefaultUnit::Length, "km", &json!(value))
        .unwrap();
    assert_eq!(result.observe(), ConvertedReading::Unsigned(value));
}

#[test]
fn unchanged_household_length_preserves_a_wide_negative_integer() {
    let metric = UnitSystem::builtin(SystemKind::Metric);
    let value = -9_007_199_254_740_993_i64;
    let result = metric
        .convert_reading(DefaultUnit::Length, "km", &json!(value))
        .unwrap();
    assert_eq!(result.observe(), ConvertedReading::Signed(value));
}

#[test]
fn converted_household_length_still_returns_the_arithmetic_float() {
    let metric = UnitSystem::builtin(SystemKind::Metric);
    let result = metric
        .convert_reading(DefaultUnit::Length, "m", &json!(5000))
        .unwrap();
    assert_eq!(result.observe(), ConvertedReading::Float(5.0));
}
