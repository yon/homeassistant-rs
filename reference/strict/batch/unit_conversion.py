"""Catalog-backed strict shims and stock unit conversion observation."""

import math
import sys
from contextvars import ContextVar
from enum import StrEnum
from importlib import import_module
from types import ModuleType


class HomeAssistantError(Exception):
    """Strict representation of the external error class."""


class InvalidPayload(ValueError):
    """An observation or catalog does not match the approved unit wire."""


_FLOATS = {"NaN": math.nan, "Infinity": math.inf, "-Infinity": -math.inf}
_ERRORS = {cls.__name__: cls for cls in
           (HomeAssistantError, TypeError, ValueError, ZeroDivisionError, OverflowError)}


def decode_result(result):
    if result.keys() == {"error"}:
        error = result["error"]
        if (isinstance(error, dict) and error.keys() == {"code", "detail"}
                and isinstance(error["code"], str) and error["code"] in _ERRORS
                and isinstance(error["detail"], str)):
            raise _ERRORS[error["code"]](error["detail"])
        raise InvalidPayload("invalid Rust unit error")
    if result.keys() != {"ok"}:
        raise InvalidPayload("invalid Rust unit result")
    value = result["ok"]
    if isinstance(value, dict) and value.keys() == {"$float"}:
        marker = value["$float"]
        if isinstance(marker, str) and marker in _FLOATS:
            return _FLOATS[marker]
    elif value is None or type(value) is int or (
        type(value) is float and math.isfinite(value)
    ) or (isinstance(value, str) and value not in _FLOATS):
        return value
    raise InvalidPayload("invalid Rust unit value")


def encode_error(exc):
    return {"error": {"code": type(exc).__name__, "detail": str(exc)}}


def encode_result(value):
    if isinstance(value, float) and not math.isfinite(value):
        marker = "NaN" if math.isnan(value) else "Infinity" if value > 0 else "-Infinity"
        return {"ok": {"$float": marker}}
    if value is None or type(value) in (int, float) or (
        isinstance(value, str) and value not in _FLOATS
    ):
        return {"ok": value}
    raise InvalidPayload("unsupported presented unit value")


def catalog_items(raw):
    if not isinstance(raw, dict) or not raw or not all(
        isinstance(name, str) and name.isidentifier() and not name.startswith("_")
        for name in raw
    ):
        raise InvalidPayload("invalid unit catalog map")
    return raw.items()


def install(catalog, call):
    """Expose only shapes supplied by Rust, plus the Python representation."""
    if not isinstance(catalog, dict) or catalog.keys() != {"enums", "converters"}:
        raise InvalidPayload("invalid Rust catalog")
    modules = {name: ModuleType(name) for name in (
        "homeassistant", "homeassistant.const", "homeassistant.exceptions",
        "homeassistant.util", "homeassistant.util.unit_conversion",
    )}
    for package in ("homeassistant", "homeassistant.util"):
        modules[package].__path__ = []
    for name, module in modules.items():
        parent, sep, leaf = name.rpartition(".")
        if sep:
            setattr(modules[parent], leaf, module)
    const = modules["homeassistant.const"]
    for group, raw in catalog_items(catalog["enums"]):
        if not group.startswith("UnitOf"):
            raise InvalidPayload("unexpected unit enum group")
        members = dict(catalog_items(raw))
        if any(not isinstance(value, str) for value in members.values()):
            raise InvalidPayload("invalid unit enum member")
        setattr(const, group, StrEnum(group, members, module=const.__name__))
    exceptions = modules["homeassistant.exceptions"]
    exceptions.HomeAssistantError = HomeAssistantError
    proxy = modules["homeassistant.util.unit_conversion"]

    class BaseUnitConverter:
        @classmethod
        def convert(cls, value, from_unit, to_unit):
            return call("units.convert", arguments(cls, from_unit, to_unit, value))

        @classmethod
        def converter_factory(cls, from_unit, to_unit):
            return lambda value: call("units.factory", arguments(cls, from_unit, to_unit, value))

        @classmethod
        def converter_factory_allow_none(cls, from_unit, to_unit):
            return lambda value: call("units.allow_none", arguments(cls, from_unit, to_unit, value))

        @classmethod
        def get_unit_ratio(cls, from_unit, to_unit):
            return call("units.ratio", arguments(cls, from_unit, to_unit))

    BaseUnitConverter.__module__ = proxy.__name__
    proxy.BaseUnitConverter = BaseUnitConverter
    for name, entry in catalog_items(catalog["converters"]):
        if (not name.endswith("Converter") or name == "BaseUnitConverter"
                or not isinstance(entry, dict) or entry.keys() != {"valid_units"}):
            raise InvalidPayload("invalid converter catalog entry")
        labels = entry["valid_units"]
        if (not isinstance(labels, list) or not labels
                or any(label is not None and not isinstance(label, str) for label in labels)
                or len(set(labels)) != len(labels)):
            raise InvalidPayload("invalid converter labels")
        setattr(proxy, name, type(name, (BaseUnitConverter,),
                                  {"__module__": proxy.__name__, "VALID_UNITS": set(labels)}))
    sys.modules.update(modules)


_NO_VALUE = object()


def arguments(cls, from_unit, to_unit, value=_NO_VALUE):
    args = {"converter": cls.__name__, "from": from_unit, "to": to_unit}
    if value is not _NO_VALUE:
        args["value"] = value
    return args


def validate_arguments(args):
    if any(label is not None and not isinstance(label, str)
           for label in (args["from"], args["to"])):
        raise InvalidPayload("unsupported unit label")
    if "value" in args:
        value = args["value"]
        if (type(value) is float and not math.isfinite(value)) or not (
            value is None or type(value) in (int, float) or isinstance(value, str)
        ):
            raise InvalidPayload("unsupported unit input")


def instrument_stock(observe):
    """Wrap real stock methods without counting their internal delegation."""
    stock = import_module("homeassistant.util.unit_conversion")
    nested = ContextVar("nested_stock_unit_call", default=False)

    def trace(op, args, invoke):
        if nested.get():
            return invoke()
        token = nested.set(True)
        try:
            return observe(op, args, invoke)
        finally:
            nested.reset(token)

    def converter(cls, original):
        def wrapped(value, from_unit, to_unit):
            return trace("units.convert", arguments(cls, from_unit, to_unit, value),
                         lambda: original(value, from_unit, to_unit))
        return staticmethod(wrapped)

    def factory(cls, original, op):
        def wrapped(from_unit, to_unit):
            apply = original(from_unit, to_unit)
            return lambda value: trace(op, arguments(cls, from_unit, to_unit, value),
                                       lambda: apply(value))
        return staticmethod(wrapped)

    def ratio(cls, original):
        def wrapped(from_unit, to_unit):
            return trace("units.ratio", arguments(cls, from_unit, to_unit),
                         lambda: original(from_unit, to_unit))
        return staticmethod(wrapped)

    for cls in tuple(vars(stock).values()):
        if (isinstance(cls, type) and cls is not stock.BaseUnitConverter
                and issubclass(cls, stock.BaseUnitConverter)):
            cls.convert = converter(cls, cls.convert)
            cls.converter_factory = factory(cls, cls.converter_factory, "units.factory")
            cls.converter_factory_allow_none = factory(
                cls, cls.converter_factory_allow_none, "units.allow_none"
            )
            cls.get_unit_ratio = ratio(cls, cls.get_unit_ratio)
