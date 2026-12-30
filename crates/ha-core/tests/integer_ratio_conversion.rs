use ha_core::unit_system::{DefaultUnit, RawHouseholdReading, SystemKind, UnitSystem};
use ha_core::units::{
    Conversion, ConversionError, ConvertedReading, RawConvertedReading, RawReadingError, Reading,
    SpeedUnit, UnitFamily,
};
use serde_json::json;

const ABOVE_U64: &str = "18446744073709553808";
const BELOW_I64: &str = "-9223372036854778979";
const ODD: &str = "9007199254740993";
const ODD_ROUNDS_UP: &str = "9007199254740995";

// Expected float bits are observations from stock Home Assistant 2026.12.4.
fn bits(reading: ConvertedReading) -> u64 {
    let ConvertedReading::Float(value) = reading else {
        panic!("expected a converted float, got {reading:?}");
    };
    value.to_bits()
}

fn raw_bits(reading: RawConvertedReading<'_>) -> u64 {
    let RawConvertedReading::Number(reading) = reading else {
        panic!("expected a converted number, got {reading:?}");
    };
    bits(reading)
}

fn household_bits(reading: RawHouseholdReading<'_>) -> u64 {
    let RawHouseholdReading::Number(reading) = reading else {
        panic!("expected a converted household number, got {reading:?}");
    };
    raw_bits(reading)
}

fn shared_and_household(
    family: UnitFamily,
    field: DefaultUnit,
    from: &str,
    to: &str,
    token: &str,
) -> [Result<u64, RawReadingError>; 2] {
    [
        family
            .convert_raw_reading(Some(from), Some(to), token)
            .map(raw_bits),
        UnitSystem::builtin(SystemKind::Metric)
            .convert_raw_reading(field, from, token)
            .map(household_bits),
    ]
}

fn pair(expected: u64) -> [Result<u64, RawReadingError>; 2] {
    [Ok(expected), Ok(expected)]
}

fn pressure(token: &str) -> [Result<u64, RawReadingError>; 2] {
    shared_and_household(
        UnitFamily::Pressure,
        DefaultUnit::Pressure,
        "mPa",
        "Pa",
        token,
    )
}

fn wind_speed(token: &str) -> [Result<u64, RawReadingError>; 2] {
    shared_and_household(
        UnitFamily::Speed,
        DefaultUnit::WindSpeed,
        "m/min",
        "m/s",
        token,
    )
}

#[test]
fn wide_integer_pressure_rounds_the_quotient_on_both_paths() {
    // An interior magnitude as well as the two machine range boundaries.
    let middle = format!("17{:0>100}", "100"); // 17 * 10^100 + 100
    let cases = [
        (ABOVE_U64, 0x4350_624d_d2f1_a9fc),
        (BELOW_I64, 0xc340_624d_d2f1_a9fd),
        (middle.as_str(), 0x5453_e5a9_f3a3_e71f),
    ];
    assert_eq!(
        cases.map(|(token, _)| pressure(token)),
        cases.map(|(_, expected)| pair(expected)),
        "positive, negative, and interior magnitude; shared then household"
    );
}

#[test]
fn an_integer_too_large_for_a_float_can_have_a_finite_quotient() {
    let huge = format!("1{}", "0".repeat(309));
    let negative = format!("-{huge}");
    // Just below the rounding boundary at the top of the finite float range.
    let near_limit = format!("17976931348623158{}", "0".repeat(295));
    assert_eq!(
        [
            pressure(&huge),
            pressure(&near_limit),
            wind_speed(&huge),
            wind_speed(&negative),
        ],
        [
            pair(0x7f76_c8e5_ca23_9029),
            pair(f64::MAX.to_bits()),
            pair(0x7fb7_bbef_5d3a_60d5),
            pair(0xffb7_bbef_5d3a_60d5),
        ],
        "pressure at 10^309 and f64::MAX; wind speed for both signs at 10^309"
    );
}

#[test]
fn wide_integer_wind_speed_rounds_the_quotient_on_both_paths() {
    assert_eq!(
        wind_speed("18446744073709553280"),
        pair(0x4391_1111_1111_1112)
    );
}

#[test]
fn nontrivial_integer_source_scales_divide_narrow_integers_exactly() {
    use UnitFamily::*;
    // Each source divisor larger than one in the stock catalog has a witness.
    // km/kWh is exercised separately with the reciprocal formula.
    let thousand = (ODD_ROUNDS_UP, 0x42a0_624d_d2f1_a9fd);
    let million = (ODD, 0x4200_c6f7_a0b5_ed8e);
    let cases = [
        (ApparentPower, "mVA", Some("VA"), thousand),
        (Duration, "ms", Some("s"), thousand),
        (Duration, "μs", Some("s"), million),
        (Energy, "kJ", Some("kWh"), (ODD, 0x4282_3456_789a_bce0)),
        (
            EnergyDistance,
            "Wh/km",
            Some("kWh/100km"),
            (ODD_ROUNDS_UP, 0x4309_9999_9999_999c),
        ),
        (Mass, "mg", Some("g"), thousand),
        (Mass, "μg", Some("g"), million),
        (Power, "mW", Some("W"), thousand),
        (Pressure, "mPa", Some("Pa"), thousand),
        (ReactivePower, "mvar", Some("var"), thousand),
        (Speed, "m/min", Some("m/s"), (ODD, 0x42e1_1111_1111_1112)),
        (UnitlessRatio, "%", None, (ODD, 0x42d4_7ae1_47ae_147c)),
        (UnitlessRatio, "ppm", None, million),
        (
            UnitlessRatio,
            "ppb",
            None,
            (ODD_ROUNDS_UP, 0x4161_2e0b_e826_d696),
        ),
    ];
    let mismatches: Vec<_> = cases
        .into_iter()
        .filter_map(|(family, from, to, (token, expected))| {
            let actual = family
                .convert_raw_reading(Some(from), to, token)
                .map(raw_bits);
            (actual != Ok(expected)).then_some((family, from, to, token, actual, expected))
        })
        .collect();
    assert!(mismatches.is_empty(), "{mismatches:#x?}");
}

#[test]
fn signed_machine_integer_division_is_shared_by_prepared_and_decoded_calls() {
    let token = "-9007199254740993";
    let reading = json!(-9_007_199_254_740_993_i64);
    let from = Some("m/min");
    let to = Some("m/s");
    let family = UnitFamily::Speed;
    let system = UnitSystem::builtin(SystemKind::Metric);
    let plan = Conversion::for_units(SpeedUnit::MetersPerMinute, SpeedUnit::MetersPerSecond);
    let [raw_family, raw_household] =
        shared_and_household(family, DefaultUnit::WindSpeed, "m/min", "m/s", token);
    assert_eq!(
        [
            plan.apply_exact(Reading::try_from(&reading).unwrap())
                .map(bits)
                .unwrap(),
            family
                .convert_reading(from, to, &reading)
                .map(bits)
                .unwrap(),
            family
                .convert_optional_reading(from, to, &reading)
                .unwrap()
                .map(bits)
                .unwrap(),
            system
                .convert_reading(DefaultUnit::WindSpeed, "m/min", &reading)
                .map(bits)
                .unwrap(),
            raw_family.unwrap(),
            raw_household.unwrap(),
        ],
        [0xc2e1_1111_1111_1112; 6],
        "prepared, decoded family required/optional, decoded household, and both raw calls"
    );
}

#[test]
fn integer_division_rounds_halfway_values_to_the_even_float() {
    // Division by 1000 lands exactly halfway between adjacent floats.
    let lower_even = "9007199254740993000";
    let upper_even = "9007199254740995000";
    assert_eq!(
        [pressure(lower_even), pressure(upper_even)],
        [pair(0x4340_0000_0000_0000), pair(0x4340_0000_0000_0002)],
    );
}

#[test]
fn division_rounds_before_the_target_multiplication_or_reciprocal() {
    use UnitFamily::{EnergyDistance, Pressure, UnitlessRatio};
    let cases = [
        (Pressure, "mPa", "hPa", ODD_ROUNDS_UP, 0x4234_f8b5_88e3_68f2),
        (
            UnitlessRatio,
            "%",
            "ppb",
            "9007199254741001",
            0x44b3_12d0_0000_0006,
        ),
        (
            EnergyDistance,
            "km/kWh",
            "kWh/100km",
            ODD,
            0x3d08_ffff_ffff_ffff,
        ),
        // Already representable as a float, but merging the two divisions is not equivalent.
        (
            EnergyDistance,
            "km/kWh",
            "kWh/100km",
            "9007199254740994",
            0x3d08_ffff_ffff_ffff,
        ),
    ];
    assert_eq!(
        cases.map(|(family, from, to, token, _)| family
            .convert_raw_reading(Some(from), Some(to), token)
            .map(raw_bits)),
        cases.map(|(_, _, _, _, bits)| Ok(bits)),
        "float target, integer target, and reciprocal with inexact and exact float inputs"
    );
}

#[test]
fn beaufort_observes_the_divided_speed_before_checking_power_overflow() {
    let huge = format!("1{}", "0".repeat(309));
    assert_eq!(
        UnitFamily::Speed.convert_raw_reading(Some("m/min"), Some("Beaufort"), &huge),
        Err(RawReadingError::Conversion(
            ConversionError::BeaufortPowerOverflow
        )),
    );
}

#[test]
fn stock_float_inputs_and_float_divisors_still_use_float_division() {
    assert_eq!(
        [
            pressure("18446744073709553808.0"),
            pressure("1.25"),
            pressure("-0.0")
        ],
        [
            pair(0x4350_624d_d2f1_a9fd),
            pair(0x3f54_7ae1_47ae_147b),
            pair(0x8000_0000_0000_0000)
        ],
    );
    assert_eq!(
        [
            wind_speed("9007199254740993e0"),
            shared_and_household(
                UnitFamily::Pressure,
                DefaultUnit::Pressure,
                "hPa",
                "Pa",
                ODD
            ),
        ],
        [pair(0x42e1_1111_1111_1111), pair(0x43a9_0000_0000_0000)],
    );
    // The distance divisor is 1000.0 on stock, unlike integer mPa's 1000.
    assert_eq!(
        UnitFamily::Distance
            .convert_raw_reading(Some("mm"), Some("m"), ABOVE_U64)
            .map(raw_bits),
        Ok(0x4350_624d_d2f1_a9fd),
    );
}

#[test]
fn household_checks_json_syntax_and_numeric_kind_before_units_but_checks_range_after() {
    let system = UnitSystem::builtin(SystemKind::Metric);
    let convert = |token| system.convert_raw_reading(DefaultUnit::WindSpeed, "bad-unit", token);
    assert_eq!(convert("1e"), Err(RawReadingError::MalformedJson));
    assert_eq!(convert(r#""1e400""#), Err(RawReadingError::NonNumeric));
    // Stock sees a number here. It rejects the units before doing any arithmetic.
    assert_eq!(
        convert("1e400"),
        Err(RawReadingError::Conversion(
            ConversionError::UnrecognizedUnit {
                family: UnitFamily::Speed,
                unit: Some("m/s".into()),
            }
        )),
    );
}

#[test]
fn identity_and_the_two_overflow_stages_keep_their_numeric_kinds() {
    let huge = format!("1{}", "0".repeat(309));
    let too_large_after_division = format!("1{}", "0".repeat(312));
    let below_float_limit = format!("1{}", "0".repeat(308));
    let metric = UnitSystem::builtin(SystemKind::Metric);
    let family = UnitFamily::Pressure;
    let identity = family
        .convert_raw_reading(Some("Pa"), Some("Pa"), &huge)
        .unwrap();
    let RawConvertedReading::WideInteger(integer) = identity else {
        panic!("expected wide integer identity, got {identity:?}");
    };
    assert_eq!(integer.as_str(), huge);
    assert_eq!(
        metric.convert_raw_reading(DefaultUnit::Pressure, "Pa", &huge),
        Ok(RawHouseholdReading::Number(identity)),
    );

    let nonfinite_reading = Err(RawReadingError::Conversion(
        ConversionError::NonFiniteReading,
    ));
    // A float divisor needs a representable input; an integer divisor needs a representable quotient.
    assert_eq!(
        UnitFamily::Distance.convert_raw_reading(Some("mm"), Some("m"), &huge),
        nonfinite_reading,
    );
    // The small target multiplier must not hide overflow of the first division.
    assert_eq!(
        family.convert_raw_reading(Some("mPa"), Some("hPa"), &too_large_after_division),
        nonfinite_reading,
    );
    assert_eq!(
        family
            .convert_raw_reading(Some("Pa"), Some("mPa"), &below_float_limit)
            .map(raw_bits),
        Ok(f64::INFINITY.to_bits()),
    );
}
