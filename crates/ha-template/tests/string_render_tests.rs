//! Whole-template string rendering, using the production engine registry.

use ha_template::{create_test_engine, RenderMode, RenderedValue, TemplateEngine, TemplateError};

fn assert_parsed_text(engine: &TemplateEngine, source: &str, expected: &str) {
    let result = engine.render_in_mode(source, RenderMode::Parsed).unwrap();
    assert_eq!(result.rendered_text(), expected, "{source}");
    assert_eq!(
        result.value(),
        &RenderedValue::Text(expected.to_owned()),
        "{source}"
    );
}

#[test]
fn slug_global_uses_the_default_separator() {
    let engine = create_test_engine();
    assert_eq!(
        engine.render(r#"{{ slugify("Home Assistant") }}"#).unwrap(),
        "home_assistant"
    );
}

#[test]
fn slug_filter_binds_each_positional_separator() {
    let engine = create_test_engine();
    for (separator, expected) in [
        ("_", "hello_world"),
        ("-", "hello-world"),
        (".", "hello.world"),
        ("~", "hello~world~test"),
    ] {
        let text = if separator == "~" {
            "Hello-World_Test"
        } else {
            "Hello World"
        };
        let source = format!(r#"{{{{ "{text}" | slugify("{separator}") }}}}"#);
        assert_eq!(engine.render(&source).unwrap(), expected, "{source}");
    }
}

#[test]
fn slug_global_binds_each_positional_separator() {
    let engine = create_test_engine();
    for (source, expected) in [
        (r#"{{ slugify("Home Assistant", "-") }}"#, "home-assistant"),
        (r#"{{ slugify("Hello World", "_") }}"#, "hello_world"),
        (r#"{{ slugify("Hello World", ".") }}"#, "hello.world"),
        (
            r#"{{ slugify("Hello-World_Test", "~") }}"#,
            "hello~world~test",
        ),
    ] {
        assert_eq!(engine.render(source).unwrap(), expected, "{source}");
    }
}

#[test]
fn slug_calls_reject_misspelled_duplicate_and_nonstring_separators() {
    let engine = create_test_engine();
    // Vary only the separator binding from the pinned Home Assistant calls.
    for source in [
        r#"{{ "Home Assistant" | slugify(seperatar="-") }}"#,
        r#"{{ slugify("Home Assistant", seperatar="-") }}"#,
        r#"{{ "Home Assistant" | slugify("-", separator="_") }}"#,
        r#"{{ slugify("Home Assistant", "-", separator="_") }}"#,
        r#"{{ "Home Assistant" | slugify(42) }}"#,
        r#"{{ slugify("Home Assistant", 42) }}"#,
    ] {
        match engine.render(source) {
            Err(TemplateError::RenderError { message })
                if !message.contains("unknown function") => {}
            result => panic!("expected a binding error for {source}, got {result:?}"),
        }
    }
}

#[test]
fn numeric_slug_filter_converts_an_integer_to_text() {
    let engine = create_test_engine();
    assert_eq!(engine.render("{{ 123 | slugify }}").unwrap(), "123");
}

#[test]
fn numeric_slug_delivers_text_in_text_mode() {
    let engine = create_test_engine();
    let result = engine
        .render_in_mode("{{ 123 | slugify }}", RenderMode::Text)
        .unwrap();
    assert_eq!(result.rendered_text(), "123");
    assert_eq!(result.value(), &RenderedValue::Text("123".to_owned()));
}

#[test]
fn parsed_numeric_slug_preserves_raw_text_and_delivers_an_integer() {
    let engine = create_test_engine();
    let result = engine
        .render_in_mode("{{ 123 | slugify }}", RenderMode::Parsed)
        .unwrap();
    // The pinned stock call renders "123" and delivers a Python int.
    assert_eq!(result.rendered_text(), "123");
    assert_eq!(result.value(), &RenderedValue::Integer(123));
}

#[test]
fn scoped_parsing_classifies_the_complete_rendered_output() {
    let engine = create_test_engine();
    // Add a sign and a suffix around the slug. Parsing the slug expression
    // instead of the complete output would give 12.
    let result = engine
        .render_in_mode("{% set n = 12 %}-{{ n | slugify }}4", RenderMode::Parsed)
        .unwrap();
    assert_eq!(result.rendered_text(), "-124");
    assert_eq!(result.value(), &RenderedValue::Integer(-124));
}

#[test]
fn urlencode_filter_preserves_the_order_of_a_mapping_from_set() {
    let engine = create_test_engine();
    assert_eq!(
        engine
            .render("{% set dict = {'foo': 'x&y', 'bar': 42} %}{{ dict | urlencode }}")
            .unwrap(),
        "foo=x%26y&bar=42"
    );
}

#[test]
fn urlencode_global_is_available_to_existing_text_callers() {
    let engine = create_test_engine();
    assert_eq!(
        engine.render("{{ urlencode({'a': 'b c'}) }}").unwrap(),
        "a=b+c"
    );
}

#[test]
fn urlencode_global_preserves_mapping_order_in_rendered_and_parsed_text() {
    let engine = create_test_engine();
    assert_parsed_text(
        &engine,
        "{{ urlencode({'foo': 'x&y', 'bar': 42}) }}",
        "foo=x%26y&bar=42",
    );
}

#[test]
fn urlencode_filter_treats_a_scalar_as_text_and_a_mapping_as_form_data() {
    let engine = create_test_engine();
    // The scalar control must keep percent spaces when form encoding is added.
    assert_eq!(
        engine
            .render("{% set string = 'the quick brown fox = true' %}{{ string | urlencode }}")
            .unwrap(),
        "the%20quick%20brown%20fox%20%3D%20true"
    );
    assert_eq!(
        engine
            .render(
                "{% set data = {'key': 'value with spaces', 'num': 123} %}{{ data | urlencode }}"
            )
            .unwrap(),
        "key=value+with+spaces&num=123"
    );
}

#[test]
fn urlencode_filter_escapes_literal_plus_and_query_delimiters_in_form_values() {
    let engine = create_test_engine();
    assert_eq!(
        engine
            .render("{% set data = {'special': 'a+b=c&d'} %}{{ data | urlencode }}")
            .unwrap(),
        "special=a%2Bb%3Dc%26d"
    );
}

#[test]
fn urlencode_global_keeps_the_prefix_in_text_mode() {
    let engine = create_test_engine();
    let result = engine
        .render_in_mode("?{{ urlencode({'a': 'b c'}) }}", RenderMode::Text)
        .unwrap();
    assert_eq!(result.rendered_text(), "?a=b+c");
    assert_eq!(result.value(), &RenderedValue::Text("?a=b+c".to_owned()));
}

#[test]
fn urlencode_global_keeps_the_form_space_in_parsed_mode() {
    let engine = create_test_engine();
    assert_parsed_text(&engine, "{{ urlencode({'a': 'b c'}) }}", "a=b+c");
}

#[test]
fn ordinal_applies_the_teens_exception_after_hundreds() {
    let engine = create_test_engine();
    for (number, expected) in [
        (5, "5th"),
        (42, "42nd"),
        (101, "101st"),
        (111, "111th"),
        (112, "112th"),
        (113, "113th"),
        (121, "121st"),
        (122, "122nd"),
        (123, "123rd"),
    ] {
        let source = format!("{{{{ {number} | ordinal }}}}");
        assert_eq!(engine.render(&source).unwrap(), expected, "{source}");
    }
}

#[test]
fn ordinal_remains_a_filter_without_adding_a_global() {
    let engine = create_test_engine();
    assert!(matches!(
        engine.render("{{ ordinal(123) }}"),
        Err(TemplateError::RenderError { message }) if message.contains("unknown function")
    ));
}

#[test]
fn text_callers_keep_whitespace_context_and_string_results() {
    let engine = create_test_engine();
    let plain: String = engine.render("  {{ 123 }}  ").unwrap();
    let with_context: String = engine
        .render_with_context("  {{ value }}  ", minijinja::context! { value => 123 })
        .unwrap();
    assert_eq!(plain, "  123  ");
    assert_eq!(with_context, plain);
}

#[test]
fn scoped_parsing_rejects_unsupported_native_values() {
    let engine = create_test_engine();
    // Scope controls, not claims that stock rejects those result shapes.
    for source in [
        "{{ [1] }}",
        "{{ 'True' }}",
        "{{ '1.5' }}",
        "{{ '9223372036854775808' }}",
    ] {
        assert!(
            matches!(
                engine.render_in_mode(source, RenderMode::Parsed),
                Err(TemplateError::UnsupportedParsedResult)
            ),
            "{source}"
        );
    }
}
