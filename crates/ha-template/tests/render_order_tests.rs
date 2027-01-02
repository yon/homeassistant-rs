use ha_template::create_test_engine;
use serde_json::json;

#[test]
fn literal_iteration_uses_source_order_and_dictsort_still_sorts() {
    let engine = create_test_engine();
    let source = "{% set items = {'z': 1, 'a': 2} %}\
                  {% for key in items %}{{ key }}{% endfor %}|\
                  {% for key, _ in items | dictsort %}{{ key }}{% endfor %}";
    assert_eq!(engine.render(source).unwrap(), "za|az");
}

#[test]
fn json_context_iteration_and_serialization_keep_their_existing_order() {
    let engine = create_test_engine();
    let source = "{% for key in items %}{{ key }}{% endfor %}|\
                  {{ {'z': 1, 'a': 2} | to_json }}";
    let result = engine
        .render_with_context(source, json!({ "items": { "z": 1, "a": 2 } }))
        .unwrap();
    assert_eq!(result, r#"az|{"a":2,"z":1}"#);
}
