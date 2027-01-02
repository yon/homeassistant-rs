use ha_automation::condition::config::{normalize, ConfigError, PathPart, Schema};
use ha_core::draft_input::DraftInput;

fn custom_condition(integer: &str) -> String {
    format!(r#"{{"condition":"test.custom","payload":{{"z":{integer},"a":9007199254740993}}}}"#)
}

#[test]
fn an_opaque_condition_preserves_in_range_integer_tokens() {
    let source = custom_condition("18446744073709551615");
    let draft = DraftInput::from_json(&source).unwrap();
    let checked = normalize(Schema::Condition, &draft).unwrap();
    assert_eq!(
        serde_json::to_string(&checked).unwrap(),
        format!(r#"{{"value":{source},"templates":[]}}"#),
    );
}

#[test]
fn an_opaque_condition_never_reports_a_rounded_wide_integer_as_checked() {
    let source = custom_condition("18446744073709551617");
    let draft = match DraftInput::from_json(&source) {
        Ok(draft) => draft,
        Err(error) => {
            assert!(error.is_data(), "well-formed JSON: {error}");
            return;
        }
    };
    match normalize(Schema::Condition, &draft) {
        Ok(checked) => assert_eq!(
            serde_json::to_string(&checked).unwrap(),
            format!(r#"{{"value":{source},"templates":[]}}"#),
        ),
        Err(ConfigError::Unsupported { path, .. }) => {
            assert_eq!(
                path,
                [PathPart::Key("payload".into()), PathPart::Key("z".into())],
            );
        }
        Err(error) => panic!("well-formed opaque condition: {error}"),
    }
}
