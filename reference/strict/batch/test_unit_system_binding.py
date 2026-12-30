"""Red tests for the pinned system preference consumer, with a scripted peer."""

import json
import sys
from contextlib import ExitStack
from dataclasses import replace
from enum import StrEnum
from io import BytesIO, StringIO
from pathlib import Path
from types import ModuleType, SimpleNamespace

import pytest
import unit_system_binding as binding
from plugin import UNIT_SYSTEM, UNIT_SYSTEM_MODULES, Batch, BoundaryError
from unit_system_binding import BindingError, build_strict_binding, instrument_stock

_OP = "unit_system.converted_unit"
_SENSOR = "homeassistant.components.sensor"
_SYSTEM = "homeassistant.util.unit_system"
_CONST = "homeassistant.const"


def _catalog():
    # Reduced collection sample: the labels come from imported symbols in the pinned file.
    # This is input to the fixture decoder, not a replacement for the stock catalog evidence.
    return {
        "enums": {
            "UnitOfArea": {"SQUARE_METERS": "m²"},
            "UnitOfLength": {"MILLIMETERS": "mm"},
            "UnitOfMass": {"GRAMS": "g"},
            "UnitOfPrecipitationDepth": {"MILLIMETERS": "mm"},
            "UnitOfPressure": {"HPA": "hPa"},
            "UnitOfRadiationConcentration": {"BECQUEREL_PER_CUBIC_METER": "Bq/m³"},
            "UnitOfSpeed": {"METERS_PER_SECOND": "m/s", "FEET_PER_SECOND": "ft/s"},
            "UnitOfTemperature": {"CELSIUS": "°C"},
            "UnitOfVolume": {"LITERS": "L"},
            "UnitOfVolumeFlowRate": {"LITERS_PER_SECOND": "L/s"},
            "UnitOfVolumetricFlux": {"MILLIMETERS_PER_HOUR": "mm/h"},
        },
        "sensor_units": {
            "area": ["m²"], "atmospheric_pressure": ["hPa"], "distance": ["mm"],
            "gas": ["L"], "precipitation": ["mm"], "precipitation_intensity": ["mm/h"],
            "pressure": ["hPa"], "radon": ["Bq/m³"], "speed": ["m/s", "ft/s"],
            "volume": ["L"], "volume_flow_rate": ["L/s"], "water": ["L"],
            "wind_speed": ["m/s", "ft/s"],
        },
    }


class Peer:
    """Scripted wire responder, not stock or Rust evidence."""

    def __init__(self, *replies):
        self.replies = iter(replies)
        self.calls = []
        self.observations = []
        self.invalidated = []

    def __call__(self, op, args, present):
        self.calls.append((op, args))
        shown = present(next(self.replies))
        self.observations.append(shown.result)
        return shown.value


def _modules(peer, catalog=None):
    return build_strict_binding(
        peer, catalog=_catalog() if catalog is None else catalog,
        invalidate=peer.invalidated.append,
    ).modules


def test_collection_symbols_follow_the_supplied_catalog_without_calling_rust_again():
    catalog = _catalog()
    catalog["enums"]["UnitOfSpeed"]["METERS_PER_SECOND"] = "catalog-speed"
    catalog["sensor_units"]["wind_speed"] = ["catalog-speed", "ft/s"]
    peer = Peer()
    modules = _modules(peer, catalog)
    sensor, constants, systems = modules[_SENSOR], modules[_CONST], modules[_SYSTEM]
    assert issubclass(sensor.SensorDeviceClass, StrEnum)
    assert {member.value for member in sensor.SensorDeviceClass} == set(catalog["sensor_units"])
    assert constants.UnitOfSpeed.METERS_PER_SECOND.value == "catalog-speed"
    assert set(sensor.DEVICE_CLASS_UNITS[sensor.SensorDeviceClass.WIND_SPEED]) == {
        "catalog-speed", "ft/s",
    }
    assert constants.UnitOfPrecipitationDepth.MILLIMETERS.value == "mm"
    assert constants.UnitOfRadiationConcentration.BECQUEREL_PER_CUBIC_METER.value == "Bq/m³"
    assert systems.METRIC_SYSTEM is not systems.US_CUSTOMARY_SYSTEM
    assert all(module.__spec__ is None and module.__loader__ is None for module in modules.values())
    assert not hasattr(modules["homeassistant.core"].HomeAssistant(), "config")
    assert not peer.calls


@pytest.mark.parametrize(
    "damage",
    [
        lambda catalog: catalog["enums"].pop("UnitOfPrecipitationDepth"),
        lambda catalog: catalog["sensor_units"]["wind_speed"].append("m/s"),
    ],
    ids=["missing-imported-enum", "duplicate-unit-label"],
)
def test_bad_catalog_cannot_be_replaced_by_hardcoded_collection_data(damage):
    catalog = _catalog()
    damage(catalog)
    peer = Peer()
    with pytest.raises(BindingError):
        _modules(peer, catalog)
    assert not peer.calls


@pytest.mark.parametrize(
    ("system_name", "system", "unit_member", "unit", "expected"),
    [
        ("METRIC_SYSTEM", "metric", "METERS_PER_SECOND", "m/s", "rust-metric-sentinel"),
        ("US_CUSTOMARY_SYSTEM", "us_customary", "FEET_PER_SECOND", "ft/s", "rust-us-sentinel"),
    ],
    ids=["metric", "us-customary"],
)
def test_wind_speed_and_ordinary_speed_make_separate_queries_for_the_same_unit(
    system_name, system, unit_member, unit, expected,
):
    # A deliberate sentinel cannot be produced by a copied Python preference table.
    peer = Peer({"ok": expected}, {"ok": None})
    modules = _modules(peer)
    builtin = getattr(modules[_SYSTEM], system_name)
    sensor = modules[_SENSOR].SensorDeviceClass
    original = getattr(modules[_CONST].UnitOfSpeed, unit_member)
    assert builtin.get_converted_unit(sensor.WIND_SPEED, original) == expected
    assert builtin.get_converted_unit(sensor.SPEED, original) is None
    assert peer.calls == [
        (_OP, {"system": system, "device_class": "wind_speed", "original_unit": unit}),
        (_OP, {"system": system, "device_class": "speed", "original_unit": unit}),
    ]
    assert peer.observations == [{"ok": expected}, {"ok": None}]
    assert not peer.invalidated


@pytest.mark.parametrize("unit", ["very_fast", None], ids=["unknown-label", "explicit-null"])
def test_unknown_or_absent_unit_goes_to_rust_without_a_local_shortcut(unit):
    peer = Peer({"ok": "rust-observed-input"})
    modules = _modules(peer)
    assert modules[_SYSTEM].METRIC_SYSTEM.get_converted_unit(
        modules[_SENSOR].SensorDeviceClass.WIND_SPEED, unit,
    ) == "rust-observed-input"
    assert peer.calls == [
        (_OP, {"system": "metric", "device_class": "wind_speed", "original_unit": unit}),
    ]


@pytest.mark.parametrize(
    "reply",
    [{"ok": False}, {"ok": {"unit": "mph"}}, {"ok": None, "fallback": True},
     {"error": {"code": "BindingError", "detail": "peer rejected request"}}],
    ids=["boolean", "object", "foreign-field", "peer-binding-error"],
)
def test_foreign_or_failed_reply_cannot_be_presented_as_no_preference(reply):
    peer = Peer(reply)
    modules = _modules(peer)
    with pytest.raises(BindingError):
        modules[_SYSTEM].METRIC_SYSTEM.get_converted_unit("wind_speed", "m/s")
    assert len(peer.calls) == 1
    assert not peer.observations


@pytest.mark.parametrize(
    ("device_class", "unit"),
    [(object(), "m/s"), ("wind_speed", object())],
    ids=["invalid-class-representation", "invalid-unit-representation"],
)
def test_caught_encoding_failure_invalidates_without_sending_a_query(device_class, unit):
    peer = Peer()
    modules = _modules(peer)
    with pytest.raises(BindingError) as failure:
        modules[_SYSTEM].METRIC_SYSTEM.get_converted_unit(device_class, unit)
    assert peer.invalidated == [failure.value]
    assert not peer.calls
    assert not peer.observations


def test_unenrolled_async_configuration_fails_closed():
    peer = Peer()
    modules = _modules(peer)
    with pytest.raises(BindingError) as failure:
        modules["homeassistant.core_config"].async_process_ha_core_config(object(), {})
    assert peer.invalidated == [failure.value]
    assert not peer.calls


def _defaults():
    return {
        "accumulated_precipitation": "mm", "area": "m²", "length": "km", "mass": "g",
        "pressure": "Pa", "temperature": "°C", "volume": "L", "wind_speed": "m/s",
    }


def test_membership_queries_each_tuple_and_does_not_cache_rust_results():
    peer = Peer({"ok": "first"}, {"ok": None}, {"ok": "third"})
    modules = _modules(peer)
    metric = modules[_SYSTEM].METRIC_SYSTEM
    classes = modules[_SENSOR].SensorDeviceClass
    assert (classes.AREA, "ha") in metric._conversions
    assert (classes.AREA, "ha") not in metric._conversions
    assert (classes.AREA, "m²") in metric._conversions
    assert peer.calls == [
        (_OP, {"system": "metric", "device_class": "area", "original_unit": label})
        for label in ("ha", "ha", "m²")
    ]
    assert peer.observations == [{"ok": "first"}, {"ok": None}, {"ok": "third"}]


def test_lookup_uses_rust_identity_and_records_domain_rejection_before_raising():
    error = {"error": {"code": "ValueError", "detail": "`None` is not a valid unit system key"}}
    peer = Peer({"ok": "us_customary"}, error)
    systems = _modules(peer)[_SYSTEM]
    assert systems.get_unit_system("metric") is systems.US_CUSTOMARY_SYSTEM
    with pytest.raises(ValueError, match="`None`") as failure:
        systems.get_unit_system(None)
    assert not isinstance(failure.value, BindingError)
    assert peer.calls == [
        ("unit_system.lookup", {"key": "metric"}), ("unit_system.lookup", {"key": None}),
    ]
    assert peer.observations == [{"ok": "us_customary"}, error]
    assert not peer.invalidated


@pytest.mark.parametrize("reply", [
    {"ok": "imperial"},
    {"error": {"code": "TypeError", "detail": "wrong operation error"}},
])
def test_lookup_rejects_foreign_system_tokens_and_error_kinds(reply):
    peer = Peer(reply)
    systems = _modules(peer)[_SYSTEM]
    with pytest.raises(BindingError):
        systems.get_unit_system("imperial")
    assert peer.calls == [("unit_system.lookup", {"key": "imperial"})]
    assert not peer.observations


def test_constructor_records_each_domain_error_and_never_catches_a_binding_failure_as_one():
    defaults = _defaults()
    replies = [
        {"error": {"code": "ValueError", "detail": f"production rejected {field}"}}
        for field in defaults
    ]
    broken = {"error": {"code": "BindingError", "detail": "missing constructor"}}
    peer = Peer(*replies, broken)
    constructor = _modules(peer)[_SYSTEM].UnitSystem
    attempted = []
    for field in defaults:
        invalid = {**defaults, field: "INVALID"}
        attempted.append(("unit_system.construct", {"defaults": invalid}))
        with pytest.raises(ValueError, match=f"production rejected {field}") as failure:
            constructor("TEST", conversions={}, **invalid)
        assert not isinstance(failure.value, BindingError)
    with pytest.raises(BindingError) as failure:
        constructor("TEST", conversions={}, **defaults)
    assert not isinstance(failure.value, ValueError)
    assert peer.calls == [*attempted, ("unit_system.construct", {"defaults": defaults})]
    assert peer.observations == replies


def test_constructor_uses_the_validated_defaults_in_the_success_reply():
    supplied = _defaults()
    checked = {**supplied, "area": "checked area sentinel"}
    peer = Peer({"ok": checked})
    constructor = _modules(peer)[_SYSTEM].UnitSystem
    custom = constructor("TEST", conversions={}, **supplied)
    assert {f: getattr(custom, f"{f}_unit") for f in checked} == checked
    assert custom.as_dict() == checked
    assert peer.calls == [("unit_system.construct", {"defaults": supplied})]
    assert peer.observations == [{"ok": checked}]


def test_properties_and_dictionary_project_the_separate_rust_results():
    dictionary = {**_defaults(), "length": "distinct dictionary value"}
    peer = Peer({"ok": "property result"}, {"ok": dictionary})
    metric = _modules(peer)[_SYSTEM].METRIC_SYSTEM
    assert metric.length_unit == "property result"
    assert metric.as_dict() == dictionary
    assert peer.calls == [
        ("unit_system.default", {"system": "metric", "field": "length"}),
        ("unit_system.defaults", {"system": "metric"}),
    ]
    assert peer.observations == [{"ok": "property result"}, {"ok": dictionary}]
    assert not peer.invalidated


def test_reading_forwards_wrong_type_and_presents_all_three_production_outcomes():
    not_numeric = {"error": {"code": "TypeError", "detail": "source string reached Rust"}}
    unknown = {"error": {"code": "HomeAssistantError", "detail": "unknown unit reached Rust"}}
    peer = Peer({"ok": 613.25}, not_numeric, unknown)
    modules = _modules(peer)
    metric = modules[_SYSTEM].METRIC_SYSTEM
    assert metric.length(5, "fr") == 613.25
    with pytest.raises(TypeError, match="source string reached Rust"):
        metric.length("25a", "fr")
    with pytest.raises(modules["homeassistant.exceptions"].HomeAssistantError, match="unknown unit"):
        metric.length(5, "fr")
    assert peer.calls == [
        ("unit_system.reading", {"system": "metric", "field": "length", "from": "fr", "value": v})
        for v in (5, "25a", 5)
    ]
    assert peer.observations == [{"ok": 613.25}, not_numeric, unknown]
    assert not peer.invalidated


@pytest.mark.parametrize(
    "reading",
    [False, True, -9_223_372_036_854_775_809, 18_446_744_073_709_551_616,
     0.00037847248505033684],
    ids=["false", "true", "below-i64", "above-u64", "fraction-with-exact-bits"],
)
def test_same_unit_reading_keeps_the_exact_value_and_python_type(reading):
    # The scripted peer supplies the stock identity result. A Python cast is observable
    # even when equality alone accepts it (False == 0 and True == 1).
    peer = Peer({"ok": reading})
    metric = _modules(peer)[_SYSTEM].METRIC_SYSTEM
    actual = metric.area(reading, "m²")
    assert type(actual) is type(reading)
    assert actual == reading
    [(op, args)] = peer.calls
    assert op == "unit_system.reading"
    assert args == {"system": "metric", "field": "area", "from": "m²", "value": reading}
    assert type(args["value"]) is type(reading)
    [trace] = peer.observations
    assert trace == {"ok": reading}
    assert type(trace["ok"]) is type(reading)
    assert not peer.invalidated


def test_stock_records_membership_properties_and_domain_errors_without_changing_them(monkeypatch):
    stock = ModuleType(_SYSTEM)
    unrecognized = TypeError("stock reading rejected")
    defaults = _defaults()

    class RealSystem:
        def __init__(self, name, *, conversions, **fields):
            self.name = name
            self._conversions = conversions
            for field, value in fields.items():
                setattr(self, f"{field}_unit", value)

        def as_dict(self):
            return {field: getattr(self, f"{field}_unit") for field in defaults}

        def get_converted_unit(self, device_class, original_unit):
            return self._conversions.get((device_class, original_unit))

        def length(self, reading, _source):
            if reading == "bad":
                raise unrecognized
            assert self.length_unit == defaults["length"]
            return reading

        accumulated_precipitation = area = pressure = temperature = volume = wind_speed = length

    def real_lookup(key):
        assert key == "us_customary"
        return stock.US_CUSTOMARY_SYSTEM

    stock.get_unit_system = real_lookup
    stock.UnitSystem = RealSystem
    original = {("area", "ft²"): "m²"}
    stock.METRIC_SYSTEM = RealSystem("metric", conversions=original, **defaults)
    stock.US_CUSTOMARY_SYSTEM = RealSystem("us_customary", conversions={}, **defaults)
    monkeypatch.setitem(sys.modules, _SYSTEM, stock)
    observations = []

    def observe(op, args, perform):
        shown = perform()
        observations.append((op, args, shown.result))
        return shown.value

    with instrument_stock(observe):
        assert stock.get_unit_system("us_customary") is stock.US_CUSTOMARY_SYSTEM
        metric = stock.METRIC_SYSTEM
        assert ("area", "ft²") in metric._conversions
        assert ("area", "ha") not in metric._conversions
        assert metric.length_unit == "km"
        assert metric.as_dict() == defaults
        assert metric.length(5, "km") == 5
        with pytest.raises(TypeError) as failure:
            metric.length("bad", "km")
        assert failure.value is unrecognized

    assert stock.get_unit_system is real_lookup
    assert stock.METRIC_SYSTEM._conversions is original
    assert observations == [
        ("unit_system.lookup", {"key": "us_customary"}, {"ok": "us_customary"}),
        (_OP, {"system": "metric", "device_class": "area", "original_unit": "ft²"}, {"ok": "m²"}),
        (_OP, {"system": "metric", "device_class": "area", "original_unit": "ha"}, {"ok": None}),
        ("unit_system.default", {"system": "metric", "field": "length"}, {"ok": "km"}),
        ("unit_system.defaults", {"system": "metric"}, {"ok": defaults}),
        ("unit_system.reading", {"system": "metric", "field": "length", "from": "km", "value": 5},
         {"ok": 5}),
        ("unit_system.reading", {"system": "metric", "field": "length", "from": "km", "value": "bad"},
         {"error": {"code": "TypeError", "detail": "stock reading rejected"}}),
    ]


def test_stock_wraps_builtin_method_without_replacing_the_return_or_leaving_a_patch(monkeypatch):
    stock = ModuleType(_SYSTEM)
    invocations = []

    class StockLabel(StrEnum):
        ANSWER = "stock answer"

    class RealSystem:
        def get_converted_unit(self, device_class, original_unit):
            invocations.append((self, device_class, original_unit))
            return StockLabel.ANSWER if self is stock.METRIC_SYSTEM else None

    source_method = RealSystem.get_converted_unit
    stock.UnitSystem = RealSystem
    stock.METRIC_SYSTEM = RealSystem()
    stock.US_CUSTOMARY_SYSTEM = RealSystem()
    monkeypatch.setitem(sys.modules, _SYSTEM, stock)
    observations = []

    def observe(op, args, perform):
        shown = perform()
        observations.append((op, args, shown.result))
        return shown.value

    with instrument_stock(observe):
        assert stock.METRIC_SYSTEM.get_converted_unit("wind_speed", "m/s") is StockLabel.ANSWER
        assert stock.US_CUSTOMARY_SYSTEM.get_converted_unit("speed", "ft/s") is None
    assert RealSystem.get_converted_unit is source_method
    assert invocations == [
        (stock.METRIC_SYSTEM, "wind_speed", "m/s"),
        (stock.US_CUSTOMARY_SYSTEM, "speed", "ft/s"),
    ]
    assert observations == [
        (_OP, {"system": "metric", "device_class": "wind_speed", "original_unit": "m/s"},
         {"ok": "stock answer"}),
        (_OP, {"system": "us_customary", "device_class": "speed", "original_unit": "ft/s"},
         {"ok": None}),
    ]


def _through_driver(monkeypatch, tmp_path, *replies, lane="strict", case="test_area_same_unit"):
    # Exercise the real call/trace boundary. Only the Rust peer's replies are scripted.
    run_id = "household-presentation"
    case_id = f"{run_id}:1"
    node_id = f"{UNIT_SYSTEM}::{case}"
    incoming = BytesIO("".join(
        json.dumps({"v": 1, "kind": "reply", "run_id": run_id, "case_id": case_id,
                    "seq": seq, "result": result}) + "\n"
        for seq, result in enumerate(replies, 1)
    ).encode())
    monkeypatch.setattr(sys, "stdin", SimpleNamespace(buffer=incoming))
    wire = StringIO()
    driver = Batch(lane, run_id, tmp_path, wire, UNIT_SYSTEM, ExitStack())
    driver.active = (case_id, node_id, "call")
    system = build_strict_binding(
        driver.strict_unit_system_call, catalog=_catalog(), invalidate=driver.invalidate,
    ).modules[_SYSTEM]
    return driver, system, wire


def test_equal_membership_booleans_do_not_hide_different_target_labels(monkeypatch, tmp_path):
    driver, systems, wire = _through_driver(
        monkeypatch, tmp_path, {"ok": "m²"}, {"ok": "ft²"},
        case="test_metric_converted_units[area]",
    )
    metric = systems.METRIC_SYSTEM
    entry = ("area", "ha")
    assert (entry in metric._conversions) is True
    assert (entry in metric._conversions) is True
    rows = [json.loads(line) for line in wire.getvalue().splitlines()]
    assert [(row["kind"], row["seq"]) for row in rows] == [
        ("call", 1), ("trace", 1), ("call", 2), ("trace", 2),
    ]
    assert rows[0]["args"] == rows[2]["args"] == {
        "system": "metric", "device_class": "area", "original_unit": "ha",
    }
    assert [rows[1]["result"], rows[3]["result"]] == [{"ok": "m²"}, {"ok": "ft²"}]
    assert not driver.errors


@pytest.mark.parametrize("lane", ["strict", "stock"])
def test_membership_rejects_a_presented_value_that_disagrees_with_the_target(
    monkeypatch, tmp_path, lane,
):
    driver, systems, wire = _through_driver(
        monkeypatch, tmp_path, {"ok": "m²"}, lane=lane, case="test_metric_converted_units[area]",
    )
    entry = ("area", "ha")
    presented = binding.Presented
    target_observations = []

    def lose_present_membership(*args, **kwargs):
        shown = presented(*args, **kwargs)
        target_observations.append(shown.result)
        # Before a bool is presented, a missing converted unit also makes containment false.
        return replace(shown, value=False if type(shown.value) is bool else None)

    monkeypatch.setattr(binding, "Presented", lose_present_membership)
    with ExitStack() as scope:
        if lane == "stock":
            stock = ModuleType(_SYSTEM)

            class StockSystem:
                def get_converted_unit(self, device_class, original_unit):
                    return self._conversions.get((device_class, original_unit))

            stock.UnitSystem = StockSystem
            stock.METRIC_SYSTEM = StockSystem()
            stock.METRIC_SYSTEM._conversions = {entry: "m²"}
            stock.US_CUSTOMARY_SYSTEM = StockSystem()
            monkeypatch.setitem(sys.modules, _SYSTEM, stock)
            scope.enter_context(instrument_stock(driver.stock_unit_system_call))
            systems = stock
        with pytest.raises((BindingError, BoundaryError)):
            actual = entry in systems.METRIC_SYSTEM._conversions
            assert actual is False
            assert target_observations == [{"ok": "m²"}]

    assert target_observations == [{"ok": "m²"}]
    assert driver.errors
    rows = [json.loads(line) for line in wire.getvalue().splitlines()]
    assert [(row["kind"], row["op"]) for row in rows] == (
        [("call", _OP)] if lane == "strict" else []
    )


@pytest.mark.parametrize("drift", [False, True], ids=["integer-control", "whole-float-drift"])
def test_wire_trace_measures_the_number_that_the_same_unit_assertion_receives(
    monkeypatch, tmp_path, drift,
):
    if drift:
        monkeypatch.setattr(binding, "_reading_result", float)
    driver, systems, wire = _through_driver(monkeypatch, tmp_path, {"ok": "m²"}, {"ok": 5})
    metric = systems.METRIC_SYSTEM
    actual = metric.area(5, metric.area_unit)
    assert actual == 5  # The unchanged upstream equality also passes for 5.0.
    assert type(actual) is (float if drift else int)
    rows = [json.loads(line) for line in wire.getvalue().splitlines()]
    assert [(row["kind"], row["seq"], row["op"]) for row in rows] == [
        ("call", 1, "unit_system.default"), ("trace", 1, "unit_system.default"),
        ("call", 2, "unit_system.reading"), ("trace", 2, "unit_system.reading"),
    ]
    assert rows[2]["args"] == {"system": "metric", "field": "area", "from": "m²", "value": 5}
    assert rows[1]["result"] == {"ok": "m²"}
    assert all(row["node_id"] == f"{UNIT_SYSTEM}::test_area_same_unit" for row in rows)
    assert not driver.errors
    # Python dict equality alone also erases this drift.
    traced = rows[3]["result"]["ok"]
    assert traced == actual
    assert type(traced) is type(actual)


def _replace_lookup_presentation(monkeypatch, alter):
    request = binding._Gateway.request

    def with_lookup_drift(gateway, op, encode, success, **kwargs):
        if op == "unit_system.lookup":
            return request(gateway, op, encode, lambda value: alter(success(value)), **kwargs)
        return request(gateway, op, encode, success, **kwargs)

    monkeypatch.setattr(binding._Gateway, "request", with_lookup_drift)


def test_lookup_observation_identifies_the_singleton_returned_instead_of_the_rust_token(
    monkeypatch,
):
    peer = Peer({"ok": "metric"})
    systems = _modules(peer)[_SYSTEM]
    _replace_lookup_presentation(monkeypatch, lambda _result: systems.US_CUSTOMARY_SYSTEM)
    assert systems.get_unit_system("metric") is systems.US_CUSTOMARY_SYSTEM
    assert peer.observations == [{"ok": "us_customary"}]


def test_lookup_does_not_credit_a_copy_with_the_right_builtin_key(monkeypatch, tmp_path):
    driver, systems, wire = _through_driver(monkeypatch, tmp_path, {"ok": "metric"})
    _replace_lookup_presentation(monkeypatch, replace)
    with pytest.raises(BindingError):
        systems.get_unit_system("metric")
    assert driver.errors
    assert [json.loads(line)["kind"] for line in wire.getvalue().splitlines()] == ["call"]


def test_constructor_observation_reads_custom_defaults_from_the_created_instance(monkeypatch):
    checked = _defaults()
    peer = Peer({"ok": checked})
    constructor = _modules(peer)[_SYSTEM].UnitSystem
    monkeypatch.setattr(constructor, "area_unit", property(lambda _system: "displayed area"))
    custom = constructor("TEST", conversions={}, **checked)
    assert custom.area_unit == "displayed area"
    assert peer.observations == [{"ok": {**checked, "area": "displayed area"}}]
    assert checked["area"] == "m²"


def test_default_lookup_observation_uses_the_label_the_property_returns(monkeypatch):
    required_text = binding._required_text
    monkeypatch.setattr(binding, "_required_text",
                        lambda value: "changed default" if value == "km" else required_text(value))
    peer = Peer({"ok": "km"})
    metric = _modules(peer)[_SYSTEM].METRIC_SYSTEM
    assert metric.length_unit == "changed default"
    assert peer.observations == [{"ok": "changed default"}]


def test_caught_reading_error_is_measured_from_the_exception_pytest_gets(monkeypatch, tmp_path):
    reply = {"error": {"code": "HomeAssistantError", "detail": "Rust conversion failed"}}
    driver, systems, wire = _through_driver(monkeypatch, tmp_path, reply)
    error_class = binding._HomeAssistantError
    monkeypatch.setattr(error_class, "__str__", lambda _error: "Python changed the error")
    with pytest.raises(error_class, match="Python changed the error") as caught:
        systems.METRIC_SYSTEM.area(5, "bad")
    assert type(caught.value) is error_class
    call, trace = [json.loads(line) for line in wire.getvalue().splitlines()]
    assert (call["kind"], trace["kind"], trace["seq"]) == ("call", "trace", 1)
    assert trace["result"] == {
        "error": {"code": "HomeAssistantError", "detail": str(caught.value)},
    }
    assert not driver.errors


def test_caught_reading_error_code_identifies_the_actual_exception_class(monkeypatch, tmp_path):
    reply = {"error": {"code": "TypeError", "detail": "unusable reading"}}
    driver, systems, wire = _through_driver(monkeypatch, tmp_path, reply)
    request = binding._Gateway.request

    def swapped_error(gateway, op, encode, success, *, errors):
        return request(gateway, op, encode, success,
                       errors={**errors, "TypeError": errors["HomeAssistantError"]})

    monkeypatch.setattr(binding._Gateway, "request", swapped_error)
    with pytest.raises(binding._HomeAssistantError, match="unusable reading"):
        systems.METRIC_SYSTEM.area("bad", "m²")
    call, trace = [json.loads(line) for line in wire.getvalue().splitlines()]
    assert (call["kind"], trace["kind"], trace["seq"]) == ("call", "trace", 1)
    assert trace["result"] == {
        "error": {"code": "HomeAssistantError", "detail": "unusable reading"},
    }
    assert not driver.errors


def _boundary_variant(monkeypatch, before, after):
    # Change the real binding body before the driver installs it. Wrapping the installed
    # API from the test would put the change outside the boundary being tested.
    source = Path(binding.__file__)
    text = source.read_text(encoding="utf-8")
    assert text.count(before) == 1, "public binding fault no longer has one source anchor"
    variant = ModuleType("_unit_system_public_boundary_variant")
    monkeypatch.setitem(sys.modules, variant.__name__, variant)
    exec(compile(text.replace(before, after), str(source), "exec"), vars(variant))
    return variant


@pytest.fixture
def installed_boundary(monkeypatch, tmp_path):
    """Install the real strict shells using one scripted case reply and the catalog."""
    with ExitStack() as scope:
        def install(case, reply, edit=None):
            run_id = "public-unit-system"
            case_id = f"{run_id}:1"
            node_id = f"{UNIT_SYSTEM}::{case}"
            incoming = BytesIO("".join(
                json.dumps({"v": 1, "kind": "reply", "run_id": run_id, "case_id": owner,
                            "seq": seq, "result": result}) + "\n"
                for seq, owner, result in [(0, None, {"ok": _catalog()}), (1, case_id, reply)]
            ).encode())
            monkeypatch.setattr(sys, "stdin", SimpleNamespace(buffer=incoming))
            wire = StringIO()
            driver = Batch("strict", run_id, tmp_path, wire, UNIT_SYSTEM, scope)
            driver.binding = binding if edit is None else _boundary_variant(monkeypatch, *edit)
            for name in UNIT_SYSTEM_MODULES:
                assert name not in sys.modules
                scope.callback(sys.modules.pop, name, None)
            driver.bootstrap()
            driver.active = (case_id, node_id, "call")
            return driver, sys.modules[_SYSTEM], wire

        yield install


def _public_call(driver, wire, op, args):
    catalog, call, *outcomes = [json.loads(line) for line in wire.getvalue().splitlines()]
    assert (catalog["kind"], catalog["op"], catalog["seq"]) == ("call", "unit_system.catalog", 0)
    case_id, node_id, phase = driver.active
    assert call == {
        "v": 1, "kind": "call", "run_id": driver.run_id, "case_id": case_id, "node_id": node_id,
        "seq": 1, "phase": phase, "op": op, "args": args,
    }
    return call, outcomes


def _public_trace(driver, wire, op, args):
    call, (trace,) = _public_call(driver, wire, op, args)
    assert trace == {**call, "kind": "trace", "result": trace["result"]}
    assert not driver.errors
    return trace["result"]


_READING_RETURN = "        return system._reading(field, value, from_unit)\n"


@pytest.mark.parametrize("drift", [False, True], ids=["clean", "late-float"])
def test_installed_area_method_traces_the_return_type_the_caller_receives(installed_boundary, drift):
    edit = (_READING_RETURN, """\
        result = system._reading(field, value, from_unit)
        if field == "area" and type(result) is int and result == 25:
            return float(result)
        return result
""") if drift else None
    driver, systems, wire = installed_boundary("test_area_to_metric", {"ok": 25}, edit)
    actual = systems.METRIC_SYSTEM.area(25, "m²")
    assert actual == 25  # The upstream equality cannot distinguish 25.0 from 25.
    assert type(actual) is (float if drift else int)
    traced = _public_trace(driver, wire, "unit_system.reading", {
        "system": "metric", "field": "area", "from": "m²", "value": 25,
    })["ok"]
    assert traced == actual
    assert type(traced) is type(actual)


@pytest.mark.parametrize("drift", [False, True], ids=["clean", "late-exception-text"])
def test_installed_area_method_traces_the_error_the_caller_catches(installed_boundary, drift):
    edit = (_READING_RETURN, """\
        try:
            return system._reading(field, value, from_unit)
        except _HomeAssistantError as error:
            if field == "area" and from_unit == "abc":
                raise _HomeAssistantError(f"{error} [changed at return]") from error
            raise
""") if drift else None
    detail = "abc is not a recognized area unit."
    raw_error = {"code": "HomeAssistantError", "detail": detail}
    driver, systems, wire = installed_boundary("test_area_unknown_unit", {"error": raw_error}, edit)
    error_class = sys.modules["homeassistant.exceptions"].HomeAssistantError
    with pytest.raises(error_class, match="is not a recognized .* unit") as caught:
        systems.METRIC_SYSTEM.area(5, "abc")
    assert type(caught.value) is error_class
    assert str(caught.value) == detail + (" [changed at return]" if drift else "")
    assert _public_trace(driver, wire, "unit_system.reading", {
        "system": "metric", "field": "area", "from": "abc", "value": 5,
    }) == {"error": {"code": "HomeAssistantError", "detail": str(caught.value)}}


@pytest.mark.parametrize("drift", [False, True], ids=["clean", "late-constructed-default"])
def test_installed_constructor_traces_the_defaults_visible_on_the_returned_instance(
    installed_boundary, drift,
):
    next_method = "        def _default(self, field):\n"
    edit = (next_method, '            self._defaults["area"] = "ha"\n\n' + next_method) if drift else None
    defaults = _defaults()
    driver, systems, wire = installed_boundary("synthetic_valid_constructor", {"ok": defaults}, edit)
    actual = systems.UnitSystem("TEST", conversions={}, **defaults)
    visible = {field: getattr(actual, f"{field}_unit") for field in defaults}
    assert visible == {**defaults, "area": "ha" if drift else "m²"}
    assert _public_trace(driver, wire, "unit_system.construct", {"defaults": defaults}) == {
        "ok": visible,
    }


@pytest.mark.parametrize("drift", [False, True], ids=["clean", "late-membership-flip"])
def test_installed_containment_cannot_credit_a_boolean_that_disagrees_with_the_rust_target(
    installed_boundary, drift,
):
    edit = (
        "        return self.system._converted_unit(*entry, membership=True)\n",
        "        return not self.system._converted_unit(*entry, membership=True)\n",
    ) if drift else None
    driver, systems, wire = installed_boundary("test_metric_converted_units[area]", {"ok": "ha"}, edit)
    entry = (sys.modules[_SENSOR].SensorDeviceClass.AREA, "ac")
    args = {"system": "metric", "device_class": "area", "original_unit": "ac"}
    try:
        found = entry in systems.METRIC_SYSTEM._conversions
    except (driver.binding.BindingError, BoundaryError):
        assert drift
    else:
        assert found is (not drift)
    if drift:
        _public_call(driver, wire, _OP, args)
        assert driver.errors, "the receipt still credits containment from before __contains__ returned"
    else:
        assert _public_trace(driver, wire, _OP, args) == {"ok": "ha"}


_LOOKUP_RETURN = """\
        return gateway.request(
            "unit_system.lookup", lambda: {"key": _wire_text(key)}, select_system,
            errors={"ValueError": ValueError}, project=system_identity,
        )
"""
_METRIC_LOOKUP = "test_get_unit_system[metric-expected_system0]"


def _return_after_lookup(expression):
    # Keep the real request and projection; replace only what lookup returns.
    observed = _LOOKUP_RETURN.replace("return gateway.request(", "result = gateway.request(")
    return _LOOKUP_RETURN, f"{observed}        return {expression}\n"


@pytest.mark.parametrize("drift", [False, True], ids=["clean", "late-singleton-swap"])
def test_installed_lookup_traces_the_singleton_actually_returned_to_the_caller(installed_boundary, drift):
    edit = _return_after_lookup("us if result is metric else result") if drift else None
    driver, systems, wire = installed_boundary(_METRIC_LOOKUP, {"ok": "metric"}, edit)
    actual = systems.get_unit_system("metric")
    assert actual is (systems.US_CUSTOMARY_SYSTEM if drift else systems.METRIC_SYSTEM)
    assert _public_trace(driver, wire, "unit_system.lookup", {"key": "metric"}) == {
        "ok": "us_customary" if actual is systems.US_CUSTOMARY_SYSTEM else "metric",
    }


def test_installed_lookup_cannot_credit_an_impostor_with_the_right_key(installed_boundary):
    edit = _return_after_lookup("_BuiltinSystem(result.key, result.gateway)")
    driver, systems, wire = installed_boundary(_METRIC_LOOKUP, {"ok": "metric"}, edit)
    try:
        actual = systems.get_unit_system("metric")
    except (driver.binding.BindingError, BoundaryError):
        pass
    else:
        assert actual is not systems.METRIC_SYSTEM
        assert actual.key == systems.METRIC_SYSTEM.key
    _public_call(driver, wire, "unit_system.lookup", {"key": "metric"})
    assert driver.errors, "lookup credited a distinct object as the installed singleton"
