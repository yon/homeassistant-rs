"""Trusted Python presentation boundary for the pinned template validators."""

import logging
import math
import re
from collections.abc import Callable, Iterator, Mapping
from contextlib import contextmanager
from contextvars import ContextVar
from dataclasses import dataclass
from enum import StrEnum
from functools import wraps
from importlib import import_module
from types import ModuleType

import pytest

type Json = None | bool | int | float | str | list[Json] | dict[str, Json]
type JsonObject = dict[str, Json]

_PACKAGE = "homeassistant.components.template"
_VALIDATORS = f"{_PACKAGE}.validators"
_FIXTURE = "tests.components.template.conftest"
_OP = "template.validate"
_LOG = logging.getLogger(_PACKAGE)
_INT = re.compile(r"-?[0-9]+")
_FLOAT = re.compile(r"[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?")
_FLOAT_MARKERS = ("nan", "inf", "-inf")
_MAX_SAFE_INTEGER = (1 << 53) - 1
_MISSING = object()


class BindingError(ValueError):
    """The request or reply cannot be represented by the approved binding."""


@dataclass(frozen=True, slots=True)
class Presented:
    """What pytest sees, and the independent wire observation of that value."""

    value: object
    result: JsonObject


type Presenter = Callable[[JsonObject], Presented]
type StrictCall = Callable[[str, JsonObject, Presenter], object]
type StockCall = Callable[[str, JsonObject, Callable[[], Presented]], object]


@dataclass(frozen=True, slots=True)
class StrictBinding:
    """Trusted modules and fixture plugin for the existing strict driver."""

    modules: Mapping[str, ModuleType]
    fixtures: object


class _HomeAssistant:
    """Annotation and fixture only."""


@dataclass(frozen=True, slots=True)
class _Template:
    template: str
    hass: _HomeAssistant


class _TemplateEntity:
    """Static inputs the pinned file supplies when it constructs an entity."""

    def __init__(self, _hass, config, _unique_id):
        self.entity_id = config.get("default_entity_id")
        self.name = config["name"].template


class _Platform(StrEnum):
    SENSOR = "sensor"


class _Brewery(StrEnum):
    MMMM = "mmmm"
    BEER = "beer"
    IS = "is"
    GOOD = "good"


class _Fixtures:
    @pytest.fixture
    def hass(self):
        return _HomeAssistant()


def _encode(value: object, identities: dict[int, str] | None = None,
            ancestors: frozenset[int] = frozenset()) -> JsonObject:
    value_type = type(value)
    key = id(value)
    if key in ancestors:
        raise BindingError("cyclic template input")
    if value is None:
        tagged = {"kind": "null"}
    elif value_type is bool:
        tagged = {"kind": "bool", "value": value}
    elif value_type is int:
        tagged = {"kind": "int", "value": str(value)}
    elif value_type is float:
        tagged = {"kind": "float", "value": repr(value)}
    elif value_type is str or isinstance(value, StrEnum):
        tagged = {"kind": "string", "value": str(value)}
    elif value_type in (list, set, dict):
        outer = ancestors | {key}
        if isinstance(value, dict):
            parts = [[_encode(k, identities, outer), _encode(v, identities, outer)]
                     for k, v in value.items()]
        else:
            parts = [_encode(item, identities, outer) for item in value]
        tagged = {"kind": value_type.__name__, "value": parts}
    else:
        raise BindingError(f"unsupported template input: {value_type.__name__}")
    encoded = {"value": tagged, "display": str(value)}
    if identities is not None:
        encoded["object_id"] = identities.setdefault(key, str(len(identities)))
    return encoded


def _outcome(kind: str, diagnostic: str | None, value: Json = None) -> JsonObject:
    result = {"kind": kind}
    if kind not in ("null", "input"):
        result["value"] = value
    return {"ok": {"result": result, "diagnostic": diagnostic}}


def _observe_value(value: object, diagnostic: str | None, *, original=_MISSING,
                   retain_identity: bool = False) -> JsonObject:
    if value is None:
        return _outcome("null", diagnostic)
    if retain_identity and original is not _MISSING and value is original:
        return _outcome("input", diagnostic)
    if isinstance(value, StrEnum):
        return _outcome("enum_member", diagnostic, value.value)
    if type(value) is list and all(type(item) is str for item in value):
        return _outcome("strings", diagnostic, list(value))
    if type(value) in (bool, int, float, str):
        tagged = _encode(value)["value"]
        return _outcome(tagged["kind"], diagnostic, tagged["value"])
    raise BindingError(f"unsupported observed template result: {type(value).__name__}")


def _present(reply: JsonObject, original=_MISSING,
             members: Mapping[str, StrEnum] | None = None) -> Presented:
    if set(reply) == {"error"}:
        error = reply["error"]
        if (type(error) is dict and set(error) == {"code", "detail"}
                and error["code"] == "BindingError" and type(error["detail"]) is str):
            raise BindingError(error["detail"])
    outcome = reply.get("ok")
    if set(reply) != {"ok"} or type(outcome) is not dict or set(outcome) != {
        "result", "diagnostic",
    }:
        raise BindingError("malformed template outcome")
    result, diagnostic = outcome["result"], outcome["diagnostic"]
    if diagnostic is not None and type(diagnostic) is not str:
        raise BindingError("malformed template diagnostic")
    if type(result) is not dict:
        raise BindingError("malformed template result")
    kind = result.get("kind")
    if set(result) != ({"kind"} if kind in ("null", "input") else {"kind", "value"}):
        raise BindingError("malformed template result fields")
    payload = result.get("value")
    if kind == "null":
        value = None
    elif kind == "input" and original is not _MISSING and original is not None:
        value = original
    elif kind == "bool" and type(payload) is bool:
        value = payload
    elif kind == "int" and type(payload) is str and _INT.fullmatch(payload):
        try:
            value = int(payload)
        except ValueError as exc:
            raise BindingError("unrepresentable template integer") from exc
    elif kind == "float" and type(payload) is str and (
        payload in _FLOAT_MARKERS or _FLOAT.fullmatch(payload)
    ):
        value = float(payload)
        if not math.isfinite(value) and payload not in _FLOAT_MARKERS:
            raise BindingError("overflowing template float")
    elif kind == "string" and type(payload) is str:
        value = payload
    elif kind == "strings" and type(payload) is list and all(type(v) is str for v in payload):
        value = list(payload)
    elif kind == "enum_member" and type(payload) is str and members and payload in members:
        value = members[payload]
    else:
        raise BindingError(f"unrepresentable template result: {kind!r}")
    def show():
        if diagnostic is not None:
            _LOG.error("%s", diagnostic)
        return value

    return _capture_result(
        show, logger_name=_PACKAGE, original=original, retain_identity=kind == "input",
    )


def _enum_fields(state_enum, state_on=None, state_off=None, *, deprecated_enums=None):
    members = {member.value: member for member in state_enum}
    return {
        "members": list(members), "deprecated": [v.value for v in deprecated_enums or ()],
        "on": None if state_on is None else state_on.value,
        "off": None if state_off is None else state_off.value,
    }, members


def _boolean_fields(as_true=None, as_false=None):
    return {"as_true": list(as_true or ()), "as_false": list(as_false or ())}, None


def _number_bound(value: float | None) -> Json:
    if value is None:
        return None
    if type(value) is int:
        return str(value) if abs(value) > _MAX_SAFE_INTEGER else value
    if type(value) is float and math.isfinite(value):
        return {"float": repr(value)}
    raise BindingError("unrepresentable template number bound")


def _number_fields(minimum=None, maximum=None, return_type=float):
    if return_type not in (int, float):
        raise BindingError("unsupported template number type")
    minimum = _number_bound(minimum)
    maximum = _number_bound(maximum)
    bounds = {"kind": "unbounded"}
    if minimum is not None:
        bounds = {"kind": "minimum", "min": minimum}
    if maximum is not None:
        bounds = ({"kind": "maximum", "max": maximum} if minimum is None
                  else {"kind": "inclusive", "min": minimum, "max": maximum})
    return {"return_type": return_type.__name__, "bounds": bounds}, None


def _list_fields(none_on_empty=False):
    return {"none_on_empty": none_on_empty}, None


def _membership_fields(items, items_attribute=None, stringify_result=False):
    return {
        "items": items, "items_attribute": items_attribute, "stringify_result": stringify_result,
    }, None


def _no_fields():
    return {}, None


_FACTORIES = {
    "boolean": ("boolean", _boolean_fields),
    "item_in_list": ("item_in_list", _membership_fields),
    "list_of_strings": ("list_of_strings", _list_fields),
    "number": ("number", _number_fields),
    "strenum": ("enum", _enum_fields),
    "string": ("string", _no_fields),
    "url": ("url", _no_fields),
}
_IDENTIFIERS = {
    "entity_config_identifier": "display",
    "entity_config_repair_identifier": "repair",
}


def _target(entity, attribute: str) -> JsonObject:
    if entity.entity_id is None:
        return {"kind": "preview", "name": entity.name, "attribute": attribute}
    return {"kind": "assigned", "entity_id": entity.entity_id, "attribute": attribute}


def _request(kind, entity, attribute, fields, value, none_on_unknown_unavailable) -> JsonObject:
    identities = {} if kind == "item_in_list" else None
    encoded = _encode(value, identities)
    validator = {"kind": kind, **fields}
    if kind == "item_in_list":
        items = fields["items"]
        if type(items) is str:
            items = getattr(entity, items)
        validator["items"] = (None if items is None
                              else [_encode(v, identities) for v in items])
    return {
        "op": "validate", "target": _target(entity, attribute), "validator": validator,
        "input": encoded, "none_on_unknown_unavailable": none_on_unknown_unavailable,
    }


def _identifier(kind, template, platform, config, section_unique_id=None) -> JsonObject:
    values = {}
    name = config.get("name")
    if isinstance(name, template):
        values["template_name"] = name.template
    for key in ("default_entity_id", "unique_id"):
        if key in config:
            values[key] = config[key]
    args = {"op": "identifier", "kind": kind, "platform": platform.value, "config": values}
    if kind == "repair":
        args["section_unique_id"] = section_unique_id
    return args


def _strict_request(build, invalidate):
    try:
        return build()
    except (AttributeError, OverflowError, TypeError, ValueError) as exc:
        if isinstance(exc, BindingError):
            invalidate(exc)
            raise
        error = BindingError("unrepresentable template request")
        invalidate(error)
        raise error from exc


def _strict_factory(kind, fields_for, call, invalidate):
    def factory(entity, attribute, *options, none_on_unknown_unavailable=False, **named):
        fields, members = _strict_request(lambda: fields_for(*options, **named), invalidate)

        def convert(value):
            args = _strict_request(
                lambda: _request(kind, entity, attribute, fields, value, none_on_unknown_unavailable),
                invalidate,
            )
            return call(_OP, args, lambda reply: _present(reply, value, members))

        return convert

    return factory


def _strict_identifier(kind, call, invalidate):
    def identify(platform, entity_config, section_unique_id=None):
        args = _strict_request(
            lambda: _identifier(kind, _Template, platform, entity_config, section_unique_id),
            invalidate,
        )
        return call(_OP, args, _present)

    return identify


def build_strict_binding(
    call: StrictCall, *, invalidate: Callable[[BindingError], None],
) -> StrictBinding:
    """Build the fixture and import surface without loading Python Core."""
    names = {
        "homeassistant": {}, "homeassistant.components": {}, _PACKAGE: {},
        f"{_PACKAGE}.template_entity": {"TemplateEntity": _TemplateEntity},
        _VALIDATORS: {
            **{name: _strict_factory(kind, fields, call, invalidate)
               for name, (kind, fields) in _FACTORIES.items()},
            **{name: _strict_identifier(kind, call, invalidate)
               for name, kind in _IDENTIFIERS.items()},
        },
        "homeassistant.const": {"Platform": _Platform},
        "homeassistant.core": {"HomeAssistant": _HomeAssistant},
        "homeassistant.helpers": {},
        "homeassistant.helpers.template": {"Template": _Template},
        _FIXTURE: {"Brewery": _Brewery},
    }
    modules = {name: ModuleType(name) for name in names}
    for name, module in modules.items():
        vars(module).update(names[name])
        parent, _, child = name.rpartition(".")
        if parent in modules:
            modules[parent].__path__ = []
            setattr(modules[parent], child, module)
    return StrictBinding(modules, _Fixtures())


class _LogCapture(logging.Handler):
    def __init__(self):
        super().__init__()
        self.records: list[logging.LogRecord] = []

    def emit(self, record: logging.LogRecord) -> None:
        self.records.append(record)


def _capture_result(perform, *, logger_name: str, original=_MISSING, retain_identity=False) -> Presented:
    capture = _LogCapture()
    root = logging.getLogger()
    root.addHandler(capture)
    try:
        value = perform()
    finally:
        root.removeHandler(capture)
    if len(capture.records) > 1:
        raise BindingError("multiple diagnostics for one template call")
    diagnostic = None
    if capture.records:
        record = capture.records[0]
        if record.levelno != logging.ERROR:
            raise BindingError("template diagnostic did not have ERROR level")
        if record.name != logger_name:
            raise BindingError("template diagnostic came from an unexpected logger")
        diagnostic = record.getMessage()
    return Presented(value, _observe_value(
        value, diagnostic, original=original, retain_identity=retain_identity,
    ))


def _stock_factory(original, kind, fields_for, observe, active):
    @wraps(original)
    def instrument(entity, attribute, *options, **named):
        convert = original(entity, attribute, *options, **named)
        if active.get():
            return convert
        fields, _members = fields_for(
            *options, **{k: v for k, v in named.items() if k != "none_on_unknown_unavailable"}
        )

        @wraps(convert)
        def instrumented(value):
            if active.get():
                return convert(value)
            args = _request(
                kind, entity, attribute, fields, value, named.get("none_on_unknown_unavailable", False)
            )
            token = active.set(True)
            try:
                return observe(_OP, args, lambda: _capture_result(
                    lambda: convert(value), logger_name=_VALIDATORS, original=value,
                    retain_identity=kind == "item_in_list" and not fields["stringify_result"],
                ))
            finally:
                active.reset(token)

        return instrumented

    return instrument


def _stock_identifier(original, kind, template, observe, active):
    @wraps(original)
    def instrument(platform, entity_config, *options, **named):
        def perform():
            return original(platform, entity_config, *options, **named)

        if active.get():
            return perform()
        args = _identifier(kind, template, platform, entity_config, *options, **named)
        token = active.set(True)
        try:
            return observe(_OP, args, lambda: _capture_result(perform, logger_name=_VALIDATORS))
        finally:
            active.reset(token)

    return instrument


@contextmanager
def instrument_stock(observe: StockCall) -> Iterator[None]:
    """Scope observation to the public calls on the real stock validators."""
    source = import_module(_VALIDATORS)
    active = ContextVar("stock_template_call", default=False)
    originals = {name: getattr(source, name) for name in _FACTORIES | _IDENTIFIERS}
    # The stock validator module imports Template; the stand-in test need not.
    template = getattr(source, "Template", _Template)
    try:
        for name, (kind, fields) in _FACTORIES.items():
            setattr(source, name, _stock_factory(originals[name], kind, fields, observe, active))
        for name, kind in _IDENTIFIERS.items():
            setattr(source, name, _stock_identifier(originals[name], kind, template, observe, active))
        yield
    finally:
        for name, original in originals.items():
            setattr(source, name, original)
