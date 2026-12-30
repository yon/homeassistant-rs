use chrono::{Local, TimeZone};
use ha_automation::condition::config::{executable_action, ConditionStep, ConfigError, PathPart};
use ha_automation::{Condition, ConditionEvaluator, EvalContext};
use ha_core::Context;
use ha_event_bus::EventBus;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::{json, Value};
use std::sync::Arc;

fn executable(input: Value) -> Condition {
    let ConditionStep::Evaluate { condition, .. } = executable_action(&input).unwrap() else {
        panic!("valid active condition must be executable: {input}");
    };
    condition
}

fn evaluator(store: Arc<StateStore>) -> ConditionEvaluator {
    ConditionEvaluator::new(store.clone(), Arc::new(TemplateEngine::new(store)))
}

fn local_time(day: u32, hour: u32, minute: u32) -> chrono::DateTime<Local> {
    Local
        .with_ymd_and_hms(2026, 1, day, hour, minute, 0)
        .unwrap()
}

fn evaluate_time(input: Value, samples: &[(u32, u32, u32)]) -> Vec<bool> {
    let condition = executable(input);
    let evaluator = evaluator(Arc::new(StateStore::new(Arc::new(EventBus::new()))));
    samples
        .iter()
        .map(|&(day, hour, minute)| {
            evaluator
                .evaluate(
                    &condition,
                    &EvalContext::new().with_time(local_time(day, hour, minute)),
                )
                .unwrap()
        })
        .collect()
}

#[test]
fn omitted_and_selected_weekdays_do_not_override_clock_bounds() {
    // January 15 is Thursday and January 16 is Friday.
    let samples = [
        (15, 10, 59),
        (15, 11, 0),
        (15, 12, 0),
        (15, 13, 0),
        (16, 12, 0),
    ];
    assert_eq!(
        evaluate_time(
            json!({"condition":"time","after":"11:00","before":"13:00"}),
            &samples
        ),
        [false, true, true, false, true],
    );
    assert_eq!(
        evaluate_time(
            json!({"condition":"time","after":"11:00","before":"13:00","weekday":["thu","mon"]}),
            &samples
        ),
        [false, true, true, false, false],
    );
}

#[test]
fn empty_weekday_selection_matches_neither_by_itself_nor_inside_clock_bounds() {
    let results = [
        json!({"condition":"time","weekday":[]}),
        json!({"condition":"time","after":"11:00","before":"13:00","weekday":[]}),
    ]
    .map(|input| evaluate_time(input, &[(15, 12, 0), (16, 12, 0)]));
    assert_eq!(results, [[false, false], [false, false]]);
}

#[test]
fn null_weekday_means_an_empty_selection_and_not_an_omitted_filter() {
    assert_eq!(
        evaluate_time(json!({"condition":"time","weekday":null}), &[(15, 12, 0)]),
        [false],
    );
}

#[test]
fn a_scalar_legacy_weekday_selects_that_day_only() {
    assert_eq!(
        evaluate_time(
            json!({"condition":"time","weekday":"thu"}),
            &[(15, 12, 0), (16, 12, 0)]
        ),
        [true, false],
    );
}

#[test]
fn malformed_weekdays_do_not_become_absent_or_drop_bad_members() {
    for weekday in [
        json!("Thu"),
        json!("thursday"),
        json!("thu,fri"),
        json!(""),
        json!(4),
        json!(false),
        json!({}),
        json!(["thu", "oops"]),
        json!([null]),
    ] {
        let result =
            executable_action(&json!({"condition":"time","after":"00:00","weekday":weekday}));
        let Err(ConfigError::Invalid(issues)) = result else {
            panic!("malformed weekday reached execution: {weekday}");
        };
        assert!(
            issues
                .iter()
                .any(|issue| issue.path.first() == Some(&PathPart::Key("weekday".into()))),
            "missing weekday diagnostic for {weekday}: {issues:?}"
        );
    }
}

#[test]
fn time_range_crossing_midnight_matches_both_ends_of_the_day() {
    let samples = [
        (15, 0, 0),
        (15, 4, 59),
        (15, 5, 0),
        (15, 12, 0),
        (15, 21, 59),
        (15, 22, 0),
        (15, 23, 59),
    ];
    let actual = evaluate_time(
        json!({"condition":"time","after":"22:00","before":"05:00"}),
        &samples,
    );
    let adjacent_reversed = evaluate_time(
        json!({"condition":"time","after":"23:59","before":"23:58"}),
        &[(15, 12, 0)],
    );
    assert_eq!(
        (actual, adjacent_reversed),
        (
            vec![true, true, false, false, false, true, true],
            vec![true]
        )
    );
}

#[test]
fn equal_clock_bounds_cover_the_whole_day() {
    assert_eq!(
        evaluate_time(
            json!({"condition":"time","after":"12:00","before":"12:00"}),
            &[
                (15, 0, 0),
                (15, 11, 59),
                (15, 12, 0),
                (15, 12, 1),
                (15, 23, 59)
            ]
        ),
        [true, true, true, true, true],
    );
}

#[test]
fn sun_guard_from_sunset_to_sunrise_covers_both_sides_of_midnight() {
    let store = Arc::new(StateStore::new(Arc::new(EventBus::new())));
    store.set(
        "sun.sun".parse().unwrap(),
        "above_horizon",
        [
            (
                "next_rising".into(),
                json!(local_time(15, 6, 0).to_rfc3339()),
            ),
            (
                "next_setting".into(),
                json!(local_time(15, 18, 0).to_rfc3339()),
            ),
        ]
        .into(),
        Context::default(),
    );
    let evaluator = evaluator(store);
    let condition = executable(json!({"condition":"sun","after":"sunset","before":"sunrise"}));
    let actual = [4, 6, 12, 18, 20].map(|hour| {
        evaluator
            .evaluate(
                &condition,
                &EvalContext::new().with_time(local_time(15, hour, 0)),
            )
            .unwrap()
    });
    assert_eq!(actual, [true, false, false, false, true]);
}
