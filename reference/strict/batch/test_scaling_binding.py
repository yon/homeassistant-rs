"""Pin scaling transport with synthetic replies, separate from production arithmetic."""

import math

import pytest

from scaling_binding import BindingError, build_strict_binding

PERCENTAGE = "homeassistant.util.percentage"


def test_four_calls_preserve_argument_direction_and_rust_result():
    calls = []
    replies = iter(
        [
            {"kind": "float", "value": "-0.0"},
            {"kind": "int", "value": "9007199254740993"},
            {"kind": "float", "value": "31.25"},
            {"kind": "int", "value": "-17"},
        ]
    )

    def invoke(op, args):
        calls.append((op, args))
        return {"ok": next(replies)}

    errors = []
    modules = build_strict_binding(invoke, invalidate=errors.append).modules
    assert set(modules) == {"homeassistant", "homeassistant.util", PERCENTAGE}
    percent = modules[PERCENTAGE]
    states = percent.states_in_range((-0.0, 3.5))
    assert type(states) is float
    assert math.copysign(1, states) == -1
    count = percent.int_states_in_range((10, 12))
    assert type(count) is int and count == 9007199254740993
    assert percent.scale_to_ranged_value((101, 255), (1, 100), 127) == 31.25
    assert percent.scale_ranged_value_to_int_range((1, 100), (101, 255), 49) == -17
    assert calls == [
        ("scaling.states", {"source": ["-0.0", "3.5"]}),
        ("scaling.int_states", {"source": ["10", "12"]}),
        ("scaling.scale", {"source": ["101", "255"], "target": ["1", "100"], "value": "127"}),
        ("scaling.scale_to_int", {"source": ["1", "100"], "target": ["101", "255"], "value": "49"}),
    ]
    assert not errors


def test_caught_rejected_request_still_invalidates_the_driver():
    calls = []
    errors = []

    def invoke(op, args):
        calls.append((op, args))
        return {"error": {"code": "BindingError", "detail": "zero source states"}}

    percent = build_strict_binding(invoke, invalidate=errors.append).modules[PERCENTAGE]
    with pytest.raises(BindingError, match="zero source states") as caught:
        percent.scale_to_ranged_value((1, 0), (1, 100), 2)
    assert len(calls) == 1
    assert errors == [caught.value]


def test_wrong_reply_numeric_kind_is_never_coerced():
    errors = []

    def invoke(_op, _args):
        return {"ok": {"kind": "float", "value": "2.0"}}

    percent = build_strict_binding(invoke, invalidate=errors.append).modules[PERCENTAGE]
    with pytest.raises(BindingError) as caught:
        percent.int_states_in_range((1, 2))
    assert errors == [caught.value]


def test_stock_observer_wraps_the_original_functions_and_restores_them(monkeypatch):
    import sys
    from types import ModuleType

    from scaling_binding import instrument_stock

    root = ModuleType("homeassistant")
    util = ModuleType("homeassistant.util")
    percent = ModuleType(PERCENTAGE)
    root.util = util
    util.percentage = percent
    for module in (root, util, percent):
        monkeypatch.setitem(sys.modules, module.__name__, module)

    original_calls = []

    def original(source, target, value):
        original_calls.append((source, target, value))
        return 837.5

    monkeypatch.setattr(percent, "states_in_range", lambda _range: 0, raising=False)
    monkeypatch.setattr(percent, "int_states_in_range", lambda _range: 0, raising=False)
    monkeypatch.setattr(percent, "scale_ranged_value_to_int_range", original, raising=False)
    monkeypatch.setattr(percent, "scale_to_ranged_value", original, raising=False)
    observed = []

    def observe(op, args, perform):
        value = perform()
        observed.append((op, args, value))
        return value

    with instrument_stock(observe):
        assert percent.scale_to_ranged_value((101, 255), (1, 100), 127) == 837.5
    assert percent.scale_to_ranged_value is original
    assert original_calls == [((101, 255), (1, 100), 127)]
    assert observed == [
        ("scaling.scale", {"source": ["101", "255"], "target": ["1", "100"], "value": "127"}, 837.5),
    ]


def test_stock_integer_representation_for_whole_endpoints_is_kept_without_python_cast_policy():
    errors = []

    def invoke(op, args):
        assert (op, args) == ("scaling.states", {"source": ["1", "10"]})
        return {"ok": {"kind": "int", "value": "10"}}

    percent = build_strict_binding(invoke, invalidate=errors.append).modules[PERCENTAGE]
    value = percent.states_in_range((1, 10))
    assert type(value) is int and value == 10
    assert not errors
