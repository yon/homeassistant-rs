"""Red tests for the trusted template-validator wire, with a scripted peer."""

import json
import logging
import sys
from enum import StrEnum
from io import BytesIO, StringIO
from types import ModuleType, SimpleNamespace

import pytest
import template_binding
from plugin import TEMPLATE, Batch
from template_binding import BindingError, build_strict_binding, instrument_stock

_PACKAGE = "homeassistant.components.template"
_VALIDATORS = f"{_PACKAGE}.validators"
_FIXTURE = "tests.components.template.conftest"
# Recorded from the pinned assigned enum case with input "mm".
_ENUM_DIAGNOSTIC = (
    "Received invalid test state: mm for entity test.test, expected one of mmmm, beer, is, good"
)


def _ok(kind, diagnostic=None, **fields):
    return {"ok": {"result": {"kind": kind, **fields}, "diagnostic": diagnostic}}


class Peer:
    """Scripted peer for binding tests, never stock or Rust evidence."""

    def __init__(self, *replies):
        self.replies = iter(replies)
        self.calls = []
        self.presented = []
        self.errors = []
        self.invalidated = []

    def __call__(self, op, args, present):
        self.calls.append((op, args))
        try:
            shown = present(next(self.replies))
        except BindingError as error:
            self.errors.append(error)
            raise
        self.presented.append(shown.result)
        return shown.value


def _fixture(peer, config=None):
    binding = build_strict_binding(peer, invalidate=peer.invalidated.append)
    modules = binding.modules
    hass = modules["homeassistant.core"].HomeAssistant()
    template = modules["homeassistant.helpers.template"].Template
    template_entity = modules[f"{_PACKAGE}.template_entity"].TemplateEntity

    class TestEntity(template_entity):
        _entity_id_format = "test.{}"

    entity = TestEntity(hass, {"name": template("Test", hass), **(config or {})}, "id")
    return modules, hass, entity


def _call(peer):
    assert len(peer.calls) == 1
    op, args = peer.calls[0]
    assert op == "template.validate"
    return args


def test_declared_fixture_symbols_supply_inputs_without_a_core_controller():
    peer = Peer()
    modules, hass, _ = _fixture(peer)
    assert set(modules) == {
        _FIXTURE,
        "homeassistant",
        "homeassistant.components",
        _PACKAGE,
        f"{_PACKAGE}.template_entity",
        _VALIDATORS,
        "homeassistant.const",
        "homeassistant.core",
        "homeassistant.helpers",
        "homeassistant.helpers.template",
    }
    assert modules["homeassistant.const"].Platform.SENSOR.value == "sensor"
    assert issubclass(modules[_FIXTURE].Brewery, StrEnum)
    assert [(member.name, member.value) for member in modules[_FIXTURE].Brewery] == [
        ("MMMM", "mmmm"), ("BEER", "beer"), ("IS", "is"), ("GOOD", "good"),
    ]
    assert not hasattr(hass, "states")
    assert not hasattr(modules["homeassistant.core"], "State")
    assert peer.calls == []


def test_number_keeps_a_401_digit_integer_as_decimal_and_presents_rusts_answer():
    # Pin: the assigned 10**400 input in test_number_as_int.
    original = 10**400
    rust_answer = 7 * 10**400 + 123
    reply = _ok("int", value=str(rust_answer))
    peer = Peer(reply)
    modules, _, entity = _fixture(peer, {"default_entity_id": "test.test"})
    validate = modules[_VALIDATORS].number(entity, "state", return_type=int)
    assert not peer.calls
    shown = validate(original)
    assert type(shown) is int
    assert shown == rust_answer
    args = _call(peer)
    assert args["op"] == "validate"
    assert args["target"] == {"kind": "assigned", "entity_id": "test.test", "attribute": "state"}
    assert args["validator"]["kind"] == "number"
    assert args["validator"]["return_type"] == "int"
    assert args["input"]["value"] == {"kind": "int", "value": str(original)}
    assert args["input"]["display"] == str(original)
    assert peer.presented == [reply]


def test_float_bounds_and_nonfinite_input_keep_their_distinct_wire_fields():
    reply = _ok("float", value="1.25")
    peer = Peer(reply)
    modules, _, entity = _fixture(peer)
    shown = modules[_VALIDATORS].number(entity, "state", minimum=0.0, maximum=100.0)(
        float("-inf")
    )
    assert type(shown) is float
    assert shown == 1.25
    args = _call(peer)
    assert args["target"] == {"kind": "preview", "name": "Test", "attribute": "state"}
    assert args["validator"] == {
        "kind": "number",
        "return_type": "float",
        "bounds": {"kind": "inclusive", "min": {"float": "0.0"}, "max": {"float": "100.0"}},
    }
    assert args["input"]["value"] == {"kind": "float", "value": "-inf"}
    assert args["input"]["display"] == "-inf"
    assert peer.presented == [reply]


@pytest.mark.parametrize("lane", ["stock", "strict"])
@pytest.mark.parametrize(
    ("option", "key", "limit", "value", "encoded"),
    [
        pytest.param("maximum", "max", 0.9999999999999999, 1.0,
                     {"float": "0.9999999999999999"}, id="max-below-one"),
        pytest.param("minimum", "min", 0.9999999999999999, 0.9999999999999999,
                     {"float": "0.9999999999999999"}, id="min-exact-endpoint"),
        pytest.param("maximum", "max", 12.5, 12.5, {"float": "12.5"}, id="ordinary-float"),
        pytest.param("maximum", "max", 12, 12.0, 12, id="bare-integer"),
    ],
)
def test_number_limit_wire_preserves_float_text_and_bare_integers(
    monkeypatch, lane, option, key, limit, value, encoded,
):
    options = {option: limit}
    if lane == "strict":
        peer = Peer(_ok("float", value="42.0"))
        modules, _, entity = _fixture(peer)
        assert modules[_VALIDATORS].number(entity, "state", **options)(value) == 42.0
        args = _call(peer)
    else:
        source = ModuleType(_VALIDATORS)

        def number(_entity, _attribute, **received):
            assert received == options and type(received[option]) is type(limit)
            return lambda _value: 42.0

        for name in (
            "entity_config_identifier", "entity_config_repair_identifier", "list_of_strings",
            "number", "boolean", "item_in_list", "string", "strenum", "url",
        ):
            setattr(source, name, number)
        monkeypatch.setitem(sys.modules, _VALIDATORS, source)
        calls = []

        def observe(op, args, perform):
            calls.append((op, args))
            return perform().value

        entity = SimpleNamespace(entity_id=None, name="Test")
        with instrument_stock(observe):
            assert source.number(entity, "state", **options)(value) == 42.0
        ((op, args),) = calls
        assert op == "template.validate"
    actual = args["validator"]["bounds"]
    assert actual == {"kind": option, key: encoded}
    assert type(actual[key]) is type(encoded)


def test_enum_forwards_order_deprecation_and_mapping_but_does_not_pick_the_result():
    reply = _ok("enum_member", value="good")
    peer = Peer(reply)
    modules, _, entity = _fixture(peer)
    brewery = modules[_FIXTURE].Brewery
    shown = modules[_VALIDATORS].strenum(
        entity, "state", brewery, brewery.MMMM, brewery.BEER,
        deprecated_enums=(brewery.BEER,), none_on_unknown_unavailable=True,
    )("mmmm")
    assert shown is brewery.GOOD
    args = _call(peer)
    assert args["validator"] == {
        "kind": "enum", "members": ["mmmm", "beer", "is", "good"],
        "deprecated": ["beer"], "on": "mmmm", "off": "beer",
    }
    assert args["none_on_unknown_unavailable"] is True
    assert peer.presented == [reply]


def test_boolean_forwards_custom_token_order_and_keeps_bool_distinct_from_int():
    reply = _ok("bool", value=False)
    peer = Peer(reply)
    modules, _, entity = _fixture(peer)
    shown = modules[_VALIDATORS].boolean(
        entity, "state", as_true=("no", "second"), as_false=("yes", "first")
    )(True)
    assert shown is False
    args = _call(peer)
    assert args["validator"] == {
        "kind": "boolean", "as_true": ["no", "second"], "as_false": ["yes", "first"],
    }
    assert args["input"]["value"] == {"kind": "bool", "value": True}
    assert peer.presented == [reply]


def test_membership_resends_mutated_items_and_identity_but_returns_only_rusts_choice():
    # The upstream file mutates items; the distinct NaNs exercise the #134 identity edge.
    shared, distinct = float("nan"), float("nan")
    items = [distinct]
    peer = Peer(_ok("null"), _ok("input"))
    modules, _, entity = _fixture(peer)
    validate = modules[_VALIDATORS].item_in_list(entity, "state", items, "source")
    assert validate(shared) is None
    items.append(shared)
    assert validate(shared) is shared
    assert [op for op, _ in peer.calls] == ["template.validate"] * 2
    before, after = (args for _, args in peer.calls)
    assert before["validator"]["items_attribute"] == "source"
    first_items = before["validator"]["items"]
    second_items = after["validator"]["items"]
    assert len(first_items) == 1
    assert len(second_items) == 2
    assert [item["value"] for item in second_items] == [{"kind": "float", "value": "nan"}] * 2
    assert second_items[0]["object_id"] != after["input"]["object_id"]
    assert second_items[1]["object_id"] == after["input"]["object_id"]
    assert peer.presented == [_ok("null"), _ok("input")]


def test_explicit_null_membership_source_and_verbatim_rust_diagnostic(caplog):
    message = "Rust sentinel: 100% kept\n  punctuation stays!"
    reply = _ok("null", message)
    peer = Peer(reply)
    modules, _, entity = _fixture(peer)
    assert modules[_VALIDATORS].item_in_list(
        entity, "state", None, "bar", stringify_result=True,
    )("anything") is None
    validator = _call(peer)["validator"]
    assert validator["items"] is None
    assert validator["items_attribute"] == "bar"
    assert validator["stringify_result"] is True
    assert [(record.name, record.levelno, record.getMessage()) for record in caplog.records] == [
        (_PACKAGE, logging.ERROR, message),
    ]
    assert peer.presented == [reply]


@pytest.mark.parametrize(
    ("emitted", "representable", "propagate"),
    [
        pytest.param(((_PACKAGE, logging.ERROR, _ENUM_DIAGNOSTIC),), True, True, id="unchanged"),
        pytest.param(((_PACKAGE, logging.ERROR, f"{_ENUM_DIAGNOSTIC}."),), True, True, id="altered"),
        pytest.param((), True, True, id="dropped"),
        pytest.param(
            ((_PACKAGE, logging.ERROR, _ENUM_DIAGNOSTIC),) * 2, False, True, id="extra",
        ),
        pytest.param(
            ((_PACKAGE, logging.CRITICAL, _ENUM_DIAGNOSTIC),), False, True, id="critical-not-error",
        ),
        pytest.param(
            ((_PACKAGE, logging.ERROR, _ENUM_DIAGNOSTIC), (_PACKAGE, logging.WARNING, "extra")),
            False, True, id="error-plus-warning",
        ),
        pytest.param(
            ((_PACKAGE, logging.ERROR, _ENUM_DIAGNOSTIC), (_VALIDATORS + ".child", logging.WARNING, "extra")),
            False, True, id="error-plus-child-warning",
        ),
        pytest.param(
            ((_PACKAGE, logging.ERROR, _ENUM_DIAGNOSTIC), ("unrelated", logging.INFO, "extra")),
            False, True, id="error-plus-unrelated-info",
        ),
        pytest.param(
            ((_VALIDATORS, logging.ERROR, _ENUM_DIAGNOSTIC),), False, True, id="right-text-wrong-logger",
        ),
        pytest.param(
            ((_PACKAGE, logging.ERROR, _ENUM_DIAGNOSTIC),), True, False, id="error-cannot-reach-pytest",
        ),
    ],
)
def test_strict_trace_accounts_for_the_diagnostic_records_pytest_sees(
    monkeypatch, caplog, tmp_path, emitted, representable, propagate,
):
    case_id = "diagnostic:1"
    raw = json.dumps({
        "v": 1, "kind": "reply", "run_id": "diagnostic", "case_id": case_id,
        "seq": 1, "result": _ok("null", _ENUM_DIAGNOSTIC),
    })
    monkeypatch.setattr(sys, "stdin", SimpleNamespace(buffer=BytesIO(f"{raw}\n".encode())))
    wire = StringIO()
    batch = Batch("strict", "diagnostic", tmp_path, wire, TEMPLATE, None)
    batch.binding = template_binding
    batch.active = (case_id, f"{TEMPLATE}::test_enum", "call")
    modules = build_strict_binding(batch.strict_template_call, invalidate=batch.invalidate).modules
    validate = modules[_VALIDATORS].strenum(
        SimpleNamespace(entity_id="test.test"), "state", modules[_FIXTURE].Brewery,
    )

    caplog.set_level(logging.INFO)
    logger = logging.getLogger(_PACKAGE)
    monkeypatch.setattr(logger, "propagate", propagate)
    original_emission = emitted == ((_PACKAGE, logging.ERROR, _ENUM_DIAGNOSTIC),)
    if not original_emission:

        def change_emission(_message, *_args, **kwargs):
            for name, level, message in emitted:
                logging.getLogger(name).log(level, "%s", message, **kwargs)

        monkeypatch.setattr(logger, "error", change_emission)

    unrelated = logging.getLogger("unrelated")
    unrelated.warning("before operation")
    error = None
    try:
        assert validate("mm") is None
    except BindingError as caught:
        error = caught
    unrelated.warning("after operation")

    rows = [json.loads(line) for line in wire.getvalue().splitlines()]
    assert [row["op"] for row in rows if row["kind"] == "call"] == ["template.validate"]
    traces = [row["result"] for row in rows if row["kind"] == "trace"]
    visible = list(emitted) if propagate else []
    assert caplog.record_tuples == [
        ("unrelated", logging.WARNING, "before operation"),
        *visible,
        ("unrelated", logging.WARNING, "after operation"),
    ]
    if not representable:
        assert traces == []
        assert error is not None and "diagnostic" in str(error).lower()
        assert batch.errors == [str(error)]
    else:
        assert error is None and not batch.errors
        assert traces == [_ok("null", visible[0][2] if visible else None)]
        # The unchanged evidence gate compares the whole raw result to this trace.
        assert (traces == [json.loads(raw)["result"]]) is (original_emission and propagate)


def test_list_of_strings_preserves_python_types_and_does_not_stringify_locally():
    reply = _ok("strings", value=["chosen by Rust", ""])
    peer = Peer(reply)
    modules, _, entity = _fixture(peer)
    value = [{"second": 2, "first": True}, {"junk"}, None]
    assert modules[_VALIDATORS].list_of_strings(entity, "state", none_on_empty=True)(
        value
    ) == ["chosen by Rust", ""]
    args = _call(peer)
    assert args["validator"] == {"kind": "list_of_strings", "none_on_empty": True}
    encoded = args["input"]
    assert encoded["display"] == str(value)
    assert encoded["value"]["kind"] == "list"
    mapping, single_set, null = encoded["value"]["value"]
    assert mapping["value"]["kind"] == "dict"
    assert [key["value"]["value"] for key, _ in mapping["value"]["value"]] == [
        "second", "first",
    ]
    assert [item["value"] for _, item in mapping["value"]["value"]] == [
        {"kind": "int", "value": "2"}, {"kind": "bool", "value": True},
    ]
    assert single_set["value"]["kind"] == "set"
    assert single_set["value"]["value"][0]["value"] == {"kind": "string", "value": "junk"}
    assert null["value"] == {"kind": "null"}
    assert peer.presented == [reply]


@pytest.mark.parametrize("method", ["url", "string"])
def test_string_and_url_use_the_rust_result_without_local_validation(method):
    peer = Peer(_ok("string", value="engine answer"))
    modules, _, entity = _fixture(peer)
    value = "../not-a-url" if method == "url" else {"not": "a string"}
    shown = getattr(modules[_VALIDATORS], method)(entity, "state")(value)
    assert shown == "engine answer"
    assert _call(peer)["validator"] == {"kind": method}


@pytest.mark.parametrize("kind", ["display", "repair"])
def test_identifier_preserves_config_facts_and_does_not_choose_a_name(kind):
    peer = Peer(_ok("string", value="Rust-selected identifier"))
    modules, hass, _ = _fixture(peer)
    config = {
        "name": modules["homeassistant.helpers.template"].Template("Template Sensor", hass),
        "default_entity_id": "sensor.kitchen",
        "unique_id": "kitchen",
    }
    platform = modules["homeassistant.const"].Platform.SENSOR
    validators = modules[_VALIDATORS]
    if kind == "repair":
        shown = validators.entity_config_repair_identifier(platform, config, "first_floor")
    else:
        shown = validators.entity_config_identifier(platform, config)
    assert shown == "Rust-selected identifier"
    expected = {
        "op": "identifier", "kind": kind, "platform": "sensor",
        "config": {
            "template_name": "Template Sensor", "default_entity_id": "sensor.kitchen",
            "unique_id": "kitchen",
        },
    }
    if kind == "repair":
        expected["section_unique_id"] = "first_floor"
    assert _call(peer) == expected


@pytest.mark.parametrize(
    ("factory", "invalid"),
    [
        ("number", {"error": {"code": "BindingError", "detail": "engine rejected request"}}),
        ("number", _ok("int", value=12)),
        ("number", _ok("int", "must not be emitted", value="1_2")),
        ("number", _ok("float", "must not be emitted", value="1e9999")),
        ("strenum", _ok("enum_member", value="not declared")),
        ("strenum", _ok("null", diagnostic=4)),
    ],
    ids=[
        "request-error", "json-number-instead-of-decimal", "integer-separators",
        "floating-point-overflow", "unknown-enum", "invalid-log",
    ],
)
def test_binding_errors_never_become_a_null_or_a_presented_result(factory, invalid, caplog):
    peer = Peer(invalid)
    modules, _, entity = _fixture(peer)
    if factory == "number":
        validate = modules[_VALIDATORS].number(entity, "state", return_type=int)
    else:
        validate = modules[_VALIDATORS].strenum(entity, "state", modules[_FIXTURE].Brewery)
    with pytest.raises(BindingError):
        validate("beer")
    assert len(peer.errors) == 1
    if "error" in invalid:
        assert invalid["error"]["detail"] in str(peer.errors[0])
    assert not peer.presented
    assert not caplog.records


def test_caught_input_encoding_error_invalidates_before_sending_a_call(caplog):
    peer = Peer()
    modules, _, entity = _fixture(peer)
    validate = modules[_VALIDATORS].string(entity, "state")
    with pytest.raises(BindingError) as error:
        validate(object())
    assert peer.invalidated == [error.value]
    assert not peer.calls
    assert not peer.presented
    assert not caplog.records


@pytest.mark.parametrize(
    ("level", "extra", "propagate"),
    [
        pytest.param(logging.ERROR, None, True, id="error"),
        pytest.param(logging.WARNING, None, True, id="warning-without-error"),
        pytest.param(logging.ERROR, _VALIDATORS + ".child", True, id="error-plus-child-warning"),
        pytest.param(logging.ERROR, "unrelated", True, id="error-plus-unrelated-warning"),
        pytest.param(logging.ERROR, None, False, id="error-cannot-reach-pytest"),
    ],
)
def test_stock_observes_nested_validator_records_and_rejects_unrepresentable_levels(
    monkeypatch, caplog, level, extra, propagate,
):
    # A stand-in public callable exposes exact observations for this red test.
    # The combined run must use the real pinned installed validators instead.
    source = ModuleType(_VALIDATORS)
    emitted = "stock validator logged this verbatim"
    invocations = []
    monkeypatch.setattr(logging.getLogger(_PACKAGE), "propagate", propagate)

    def fail_if_used(*_args, **_kwargs):
        pytest.fail("an unrelated stock factory was called")

    def boolean(_entity, _attribute, *_args, **_kwargs):
        def apply(value):
            invocations.append(("nested", value))
            logging.getLogger(_VALIDATORS).log(level, "%s", emitted)
            if extra:
                logging.getLogger(extra).warning("extra")
            return False

        return apply

    def membership(entity, attribute, _items, *_args, **_kwargs):
        def apply(value):
            invocations.append(("outer", value))
            source.boolean(entity, attribute)(value)
            return value

        return apply

    for name in (
        "entity_config_identifier", "entity_config_repair_identifier", "list_of_strings",
        "number", "string", "strenum", "url",
    ):
        setattr(source, name, fail_if_used)
    source.boolean = boolean
    source.item_in_list = membership
    monkeypatch.setitem(sys.modules, _VALIDATORS, source)

    observed = []

    def observe(op, args, perform):
        shown = perform()
        observed.append((op, args, shown.result))
        return shown.value

    value = ["keep the same object"]
    entity = SimpleNamespace(entity_id=None, name="Test")
    error = None
    actual = None
    with instrument_stock(observe):
        try:
            actual = source.item_in_list(entity, "state", [value])(value)
        except BindingError as caught:
            error = caught
    visible = [(_VALIDATORS, level, emitted)] if propagate else []
    if extra:
        visible.append((extra, logging.WARNING, "extra"))
    assert caplog.record_tuples == visible
    assert invocations == [("outer", value), ("nested", value)]
    assert source.item_in_list is membership
    assert source.boolean is boolean
    if level == logging.WARNING or extra:
        assert observed == []
        assert error is not None and "diagnostic" in str(error).lower()
        return
    assert error is None
    assert actual is value
    assert len(observed) == 1
    op, args, result = observed[0]
    assert op == "template.validate"
    assert args["validator"]["kind"] == "item_in_list"
    assert args["input"]["value"]["kind"] == "list"
    assert result == _ok("input", emitted if propagate else None)
