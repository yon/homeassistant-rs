use ha_automation::condition::config::{normalize, ConfigError, Issue, PathPart, Schema};
use ha_core::draft_input::DraftInput;
use serde_json::{json, Value};

// For fixtures whose assertions do not depend on object key order.
fn draft(input: &Value) -> DraftInput {
    DraftInput::from_json(&input.to_string()).unwrap()
}

// Supplemental differentials from the pinned stock condition schemas.
fn template(source: &str) -> Value {
    json!({"condition": "template", "value_template": source})
}

fn value_template_path() -> Vec<PathPart> {
    vec![PathPart::Key("value_template".into())]
}

fn assert_invalid(schema: Schema, input: Value, path: Vec<PathPart>, message: &str) {
    assert_eq!(
        normalize(schema, &draft(&input)).map(|draft| draft.report_at(&[]).value),
        Err(ConfigError::Invalid(vec![Issue {
            path,
            message: message.into(),
            code: None,
        }])),
        "{input}"
    );
}

fn assert_template_error(source: &str, message: &str) {
    assert_invalid(
        Schema::Condition,
        template(source),
        value_template_path(),
        message,
    );
}

fn assert_checked_source(source: &str) {
    let checked = normalize(Schema::Condition, &draft(&template(source))).unwrap();
    assert_eq!(
        json!(checked),
        json!({
            "value": template(source),
            "templates": [{"path": ["value_template"], "source": source}],
        }),
        "{source}"
    );
}

#[test]
fn unregistered_filter_is_a_stock_validation_error() {
    assert_template_error(
        "{{ 1 | zx_unregistered_example }}",
        "invalid template (TemplateAssertionError: No filter named 'zx_unregistered_example'.)",
    );
}

#[test]
fn dotted_filter_error_keeps_the_entire_name() {
    assert_template_error(
        "{{ 1 | draft_review.missing }}",
        "invalid template (TemplateAssertionError: No filter named 'draft_review.missing'.)",
    );
}

#[test]
fn unregistered_test_is_a_stock_validation_error() {
    assert_template_error(
        "{{ 1 is zx_unregistered_example }}",
        "invalid template (TemplateAssertionError: No test named 'zx_unregistered_example'.)",
    );
}

#[test]
fn a_registered_test_does_not_register_a_filter() {
    assert_template_error(
        "{{ 1 | defined }}",
        "invalid template (TemplateAssertionError: No filter named 'defined'.)",
    );
}

#[test]
fn a_registered_filter_does_not_register_a_test() {
    assert_template_error(
        "{{ 1 is as_datetime }}",
        "invalid template (TemplateAssertionError: No test named 'as_datetime'.)",
    );
}

#[test]
fn nested_template_errors_keep_the_shorthand_source_path() {
    assert_invalid(
        Schema::ConditionAction,
        json!({"or": [template("{{ 1 is zx_unregistered_example }}")]}),
        vec![
            PathPart::Key("or".into()),
            PathPart::Index(0),
            PathPart::Key("value_template".into()),
        ],
        "invalid template (TemplateAssertionError: No test named 'zx_unregistered_example'.)",
    );
}

#[test]
fn an_empty_loop_does_not_defer_an_unregistered_filter() {
    assert_template_error(
        "{% for n in [] %}{{ n | zx_unregistered_example }}{% endfor %}",
        "invalid template (TemplateAssertionError: No filter named 'zx_unregistered_example'.)",
    );
}

#[test]
fn unclosed_if_reports_the_exact_expected_stock_tags() {
    assert_template_error(
        "{% if true %}",
        concat!(
            "invalid template (TemplateSyntaxError: Unexpected end of template. ",
            "Jinja was looking for the following tags: 'elif' or 'else' or 'endif'. ",
            "The innermost block that needs to be closed is 'if'.)"
        ),
    );
}

#[test]
fn an_unclosed_else_branch_expects_only_endif() {
    assert_template_error(
        "{% if true %}yes{% else %}no",
        concat!(
            "invalid template (TemplateSyntaxError: Unexpected end of template. ",
            "Jinja was looking for the following tags: 'endif'. ",
            "The innermost block that needs to be closed is 'if'.)"
        ),
    );
}

#[test]
fn unclosed_nested_blocks_report_the_innermost_block() {
    assert_template_error(
        "{% if true %}{% for n in [1] %}",
        concat!(
            "invalid template (TemplateSyntaxError: Unexpected end of template. ",
            "Jinja was looking for the following tags: 'endfor' or 'else'. ",
            "The innermost block that needs to be closed is 'for'.)"
        ),
    );
}

#[test]
fn known_home_assistant_and_standard_filters_and_tests_keep_the_source() {
    for source in [
        "{{ 1 | as_datetime }}",
        "{{ 'Hall' | lower | length is number }}",
        "{{ 'light.hall' is match('^light[.]') }}",
    ] {
        assert_checked_source(source);
    }
}

#[test]
fn a_function_call_can_remain_unresolved_in_a_draft() {
    assert_checked_source("{{ zx_unregistered_example() }}");
}

#[test]
fn a_well_formed_draft_can_fail_if_rendered() {
    assert_checked_source("{{ 1 // 0 }}");
}

#[test]
fn if_body_can_defer_a_filter_lookup() {
    assert_checked_source(concat!(
        "{% if 'zx_unregistered_example' is filter %}",
        "{{ 1 | zx_unregistered_example }}{% endif %}"
    ));
}

#[test]
fn inline_if_can_defer_a_test_lookup() {
    assert_checked_source(concat!(
        "{{ (1 is zx_unregistered_example) ",
        "if ('zx_unregistered_example' is test) else false }}"
    ));
}

#[test]
fn if_predicate_can_defer_a_test_lookup_without_evaluation() {
    assert_checked_source("{% if 1 is zx_unregistered_example %}yes{% endif %}");
}

#[test]
fn raw_text_and_comments_do_not_reference_filters_or_tests() {
    assert_checked_source(concat!(
        "{% raw %}{{ 1 | zx_unregistered_example }}{% endraw %}",
        "{# {{ 1 is zx_unregistered_example }} #}"
    ));
}

#[test]
fn unvalidated_loop_control_is_explicitly_unsupported() {
    let input = template("{% for x in [1] %}{% break %}{% endfor %}");
    match normalize(Schema::Condition, &draft(&input)) {
        Err(ConfigError::Unsupported { path, feature }) => {
            assert_eq!(path, value_template_path());
            assert!(!feature.is_empty());
        }
        other => panic!("expected an explicit unsupported result, got {other:?}"),
    }
}
