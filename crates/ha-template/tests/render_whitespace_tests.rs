//! Whitespace at the whole-template result boundary.

use ha_template::{create_test_engine, RenderMode, RenderedValue};

#[test]
fn raw_query_trims_outer_whitespace_without_changing_engine_output() {
    let engine = create_test_engine();
    let source = "{{ ' \t' }}{{ urlencode({'a': 'b c'}) }}  &keep=yes{{ ' \t' }}";
    let raw = engine.render_in_mode(source, RenderMode::Text).unwrap();

    assert_eq!(raw.rendered_text(), " \ta=b+c  &keep=yes \t");
    assert_eq!(raw.value(), &RenderedValue::Text("a=b+c  &keep=yes".into()));
}

#[test]
fn padded_numeric_slug_delivers_text_in_raw_mode_and_an_integer_in_parsed_mode() {
    let engine = create_test_engine();
    let source = "{{ ' \t' }}{{ 123 | slugify }}{{ '\n ' }}";
    let parsed = engine.render_in_mode(source, RenderMode::Parsed).unwrap();
    let raw = engine.render_in_mode(source, RenderMode::Text).unwrap();

    assert_eq!(parsed.rendered_text(), " \t123\n ");
    assert_eq!(parsed.value(), &RenderedValue::Integer(123));
    assert_eq!(raw.rendered_text(), " \t123\n ");
    assert_eq!(raw.value(), &RenderedValue::Text("123".into()));
}

#[test]
fn raw_static_text_trims_outer_whitespace() {
    let engine = create_test_engine();
    let raw = engine
        .render_in_mode(" \ta=b+c  &keep=yes\t\n ", RenderMode::Text)
        .unwrap();

    assert_eq!(raw.value(), &RenderedValue::Text("a=b+c  &keep=yes".into()));
}
