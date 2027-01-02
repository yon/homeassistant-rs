"""Test the Rust condition binding without running or importing HA Core."""

from copy import deepcopy
from types import ModuleType
from unittest.mock import patch

import probatio
import pytest
from condition_binding import BindingError, build_strict_binding, instrument_stock

CV = "homeassistant.helpers.config_validation"
TEMPLATE = "homeassistant.helpers.template"
SCHEMAS = (
    ("CONDITION_SCHEMA", "condition", {"condition": "light.is_on", "option": "é"}, {}),
    ("CONDITIONS_SCHEMA", "conditions", [{"not": {"x": [None]}}], []),
    ("CONDITION_ACTION_SCHEMA", "condition_action", {"and": [], "alias": "x"}, {}),
    ("SCRIPT_SCHEMA", "script", [{"delay": 1, "or": []}], []),
)
ERRORS = [
    {"path": [0, "not", "state"], "message": "required key not provided", "code": "required"},
    {"path": [0, "or"], "message": "not a valid option", "code": "extra_keys_not_allowed"},
    {"path": [0, "enabled"], "message": "Expected a boolean", "code": None},
]
INPUT = [{"not": {"condition": "state", "entity_id": "light.a"}}]


class Driver:
    """Fake the trusted runner only; record the wire and any sticky fault."""

    def __init__(self, reply):
        self.reply = reply
        self.calls = []
        self.trace = []
        self.faults = []
        self.modules = build_strict_binding(self.call, invalidate=self.faults.append).modules

    def call(self, op, args, present):
        self.calls.append((op, deepcopy(args)))
        try:
            shown = present(self.reply)
        except Exception as error:
            self.faults.append(error)
            raise
        self.trace.append(shown.result)
        return shown.value


@pytest.mark.parametrize(("name", "schema", "original", "value"), SCHEMAS)
def test_each_public_schema_forwards_original_configuration(name, schema, original, value):
    reply = {"ok": {"value": value, "templates": []}}
    driver = Driver(reply)
    sent = deepcopy(original)
    assert getattr(driver.modules[CV], name)(sent) == value
    assert driver.calls == [("condition.normalize", {"schema": schema, "input": original})]
    assert sent == original
    assert driver.trace == [reply]


def test_validation_errors_are_observed_before_raising_real_probatio():
    reply = {"error": {"code": "ValidationError", "errors": ERRORS}}
    driver = Driver(reply)
    with pytest.raises(probatio.MultipleInvalid) as caught:
        driver.modules[CV].CONDITIONS_SCHEMA(INPUT)
    assert [
        {"path": error.path, "message": error.error_message, "code": error.code}
        for error in caught.value.errors
    ] == ERRORS
    assert driver.trace == [reply]
    assert not driver.faults


def test_only_marked_templates_are_presented_at_their_nested_locations():
    source = "{{ 1 }}"
    reply = {"ok": {
        "value": [{"enabled": source, "custom": {"value_template": source}}],
        "templates": [{"path": [0, "enabled"], "source": source}],
    }}
    original = deepcopy(reply)
    driver = Driver(reply)
    call = driver.modules[CV].SCRIPT_SCHEMA
    first, second = call(INPUT), call(INPUT)
    assert first == second
    assert first[0]["enabled"] != source
    assert first[0]["enabled"].template == source
    assert first[0]["custom"] == {"value_template": source}
    assert reply == original
    assert driver.trace == [original, original]


@pytest.mark.parametrize("reply", [
    {"error": {"code": "Unsupported", "path": [0], "feature": "template syntax"}},
    {"error": {"code": "ValidationError", "errors": []}},
    {"error": {"code": "ValidationError", "errors": [ERRORS[0], ERRORS[0]]}},
    {"error": {"code": "ValidationError", "errors": [dict(ERRORS[0], path=[True])]}},
    {"ok": {"value": {}, "templates": []}},
    {"ok": {"value": ["{{ 1 }}"], "templates": [{"path": [0], "source": "{{ 2 }}"}]}},
    {"ok": {"value": ["{{ 1 }}"], "templates": [{"path": [-1], "source": "{{ 1 }}"}]}},
    {"ok": {"value": ["{{ 1 }}"], "templates": [{"path": [0], "source": "{{ 1 }}"}] * 2}},
])
def test_unrepresentable_replies_are_sticky_and_never_match_expected_validation_errors(reply):
    driver = Driver(reply)
    with pytest.raises(BindingError) as caught:
        driver.modules[CV].SCRIPT_SCHEMA(INPUT)
    assert not driver.trace
    assert driver.faults == [caught.value]


def test_non_json_input_never_crosses_the_wire():
    driver = Driver({})
    with pytest.raises(BindingError) as caught:
        driver.modules[CV].CONDITION_SCHEMA({"condition": object()})
    assert driver.calls == []
    assert driver.faults == [caught.value]


def test_stock_wrapper_observes_original_validation_and_restores_schema_on_exit():
    cv, template = ModuleType(CV), ModuleType(TEMPLATE)
    original_error = probatio.MultipleInvalid([
        probatio.Invalid(item["message"], path=item["path"], code=item["code"]) for item in ERRORS
    ])

    def original(value):
        assert value is INPUT
        raise original_error

    for name, *_ in SCHEMAS:
        setattr(cv, name, original)
    template.Template = type("StockTemplate", (), {})
    observations = []

    def observe(op, args, perform):
        shown = perform()
        observations.append((op, args, shown.result))
        return shown.value

    with (
        patch.dict("sys.modules", {CV: cv, TEMPLATE: template}),
        instrument_stock(observe),
        pytest.raises(probatio.MultipleInvalid) as caught,
    ):
        cv.SCRIPT_SCHEMA(INPUT)
    assert caught.value is original_error
    assert cv.SCRIPT_SCHEMA is original
    assert observations == [(
        "condition.normalize", {"schema": "script", "input": INPUT},
        {"error": {"code": "ValidationError", "errors": ERRORS}},
    )]


def test_collection_only_symbols_fail_and_cannot_become_successful_shims():
    driver = Driver({})
    with pytest.raises(BindingError) as caught:
        driver.modules[CV].TRIGGER_SCHEMA({"trigger": "event"})
    assert driver.calls == []
    assert driver.faults == [caught.value]
