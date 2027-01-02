use ha_automation::condition::config::{ConfigError, PathPart};
use ha_core::draft_input::DraftInput;
use ha_script::action::config::normalize_script;

fn custom_condition(integer: &str) -> String {
    format!(r#"{{"condition":"test.custom","payload":{{"z":{integer},"a":9007199254740993}}}}"#)
}

#[test]
fn a_script_if_preserves_in_range_opaque_integer_tokens() {
    let condition = custom_condition("18446744073709551615");
    let source = format!(r#"[{{"if":{condition},"then":[]}}]"#);
    let draft = DraftInput::from_json(&source).unwrap();
    let checked = normalize_script(&draft).unwrap();
    assert_eq!(
        serde_json::to_string(&checked).unwrap(),
        format!(r#"{{"value":[{{"if":[{condition}],"then":[]}}],"templates":[]}}"#),
    );
}

#[test]
fn a_script_if_never_reports_a_rounded_opaque_integer_as_checked() {
    let condition = custom_condition("18446744073709551617");
    let source = format!(r#"[{{"if":{condition},"then":[]}}]"#);
    let draft = match DraftInput::from_json(&source) {
        Ok(draft) => draft,
        Err(error) => {
            assert!(error.is_data(), "well-formed JSON: {error}");
            return;
        }
    };
    match normalize_script(&draft) {
        Ok(checked) => assert_eq!(
            serde_json::to_string(&checked).unwrap(),
            format!(r#"{{"value":[{{"if":[{condition}],"then":[]}}],"templates":[]}}"#),
        ),
        Err(ConfigError::Unsupported { path, .. }) => {
            assert_eq!(
                path,
                [
                    PathPart::Index(0),
                    PathPart::Key("if".into()),
                    PathPart::Key("payload".into()),
                    PathPart::Key("z".into()),
                ],
            );
        }
        Err(error) => panic!("well-formed script: {error}"),
    }
}
