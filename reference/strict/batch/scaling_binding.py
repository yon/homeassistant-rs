"""Transport the pinned scaling calls without implementing percentage arithmetic."""

from collections.abc import Callable, Mapping
from contextlib import contextmanager
from dataclasses import dataclass
from functools import wraps
from importlib import import_module
from math import isfinite
import re
from types import ModuleType
from typing import Any
from unittest.mock import patch

PERCENTAGE = "homeassistant.util.percentage"
FUNCTIONS = {
    "states_in_range": "scaling.states",
    "int_states_in_range": "scaling.int_states",
    "scale_to_ranged_value": "scaling.scale",
    "scale_ranged_value_to_int_range": "scaling.scale_to_int",
}
INTEGER = re.compile(r"(?:0|-?[1-9][0-9]*)\Z")
FLOAT = re.compile(r"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?\Z")


class BindingError(ValueError):
    """A request could not cross the scaling binding."""


@dataclass(frozen=True)
class StrictBinding:
    """Module shells for the one approved scaling import chain."""

    modules: Mapping[str, ModuleType]


def _number(value):
    if type(value) is int or (type(value) is float and isfinite(value)):
        return repr(value)
    raise BindingError("invalid scaling input number")


def _range(endpoints):
    if type(endpoints) is not tuple or len(endpoints) != 2:
        raise BindingError("invalid scaling input range")
    return [_number(endpoint) for endpoint in endpoints]


def _request(op, params):
    if op in ("scaling.states", "scaling.int_states") and len(params) == 1:
        return {"source": _range(params[0])}
    if op in ("scaling.scale", "scaling.scale_to_int") and len(params) == 3:
        return {"source": _range(params[0]), "target": _range(params[1]), "value": _number(params[2])}
    raise BindingError("invalid scaling invocation")


def _reply_kind(op, params):
    if op in ("scaling.int_states", "scaling.scale_to_int"):
        return "int"
    if op == "scaling.states" and all(type(endpoint) is int for endpoint in params[0]):
        return "int"
    return "float"


def _decode(reply, kind):
    if type(reply) is not dict:
        raise BindingError("invalid scaling reply")
    if set(reply) == {"error"}:
        error = reply["error"]
        if (type(error) is dict and set(error) == {"code", "detail"}
                and error["code"] == "BindingError" and type(error["detail"]) is str):
            raise BindingError(error["detail"])
    if set(reply) != {"ok"} or type(reply["ok"]) is not dict:
        raise BindingError("invalid scaling reply")
    result = reply["ok"]
    if set(result) != {"kind", "value"} or result["kind"] != kind or type(result["value"]) is not str:
        raise BindingError("wrong scaling reply kind")
    text = result["value"]
    try:
        if kind == "int" and INTEGER.fullmatch(text):
            value = int(text)
            if -(2**63) <= value < 2**63:
                return value
        if kind == "float" and FLOAT.fullmatch(text):
            value = float(text)
            if isfinite(value):
                return value
    except ValueError as exc:
        raise BindingError("invalid scaling reply number") from exc
    raise BindingError("invalid scaling reply number")


def encode_result(value):
    """Record an observed value without computing or correcting it."""
    return {"ok": {"kind": "int" if type(value) is int else "float", "value": _number(value)}}


def build_strict_binding(
    invoke: Callable[[str, dict[str, Any]], dict[str, Any]],
    *,
    invalidate: Callable[[Exception], None],
    present: Callable[[Any], None] | None = None,
) -> StrictBinding:
    """Expose just the approved import chain and its four transported calls."""
    root, util, percent = (ModuleType(name) for name in ("homeassistant", "homeassistant.util", PERCENTAGE))
    root.__path__, util.__path__ = [], []
    root.util, util.percentage = util, percent

    def wrapper(op):
        def call(*params):
            try:
                value = _decode(invoke(op, _request(op, params)), _reply_kind(op, params))
                if present is not None:
                    present(value)
                return value
            except BindingError as error:
                invalidate(error)
                raise
        return call

    for name, op in FUNCTIONS.items():
        setattr(percent, name, wrapper(op))
    return StrictBinding({module.__name__: module for module in (root, util, percent)})


@contextmanager
def instrument_stock(observe: Callable[[str, dict[str, Any], Callable[[], Any]], Any]):
    """Observe calls to the original stock functions and restore them after the run."""
    module = import_module(PERCENTAGE)

    def wrapper(op, original):
        @wraps(original)
        def call(*params):
            return observe(op, _request(op, params), lambda: original(*params))
        return call

    replacements = {name: wrapper(op, getattr(module, name)) for name, op in FUNCTIONS.items()}
    with patch.multiple(module, **replacements):
        yield
