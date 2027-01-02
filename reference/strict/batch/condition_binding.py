"""Trusted presentation boundary for the pinned shorthand condition cases."""

import math
from collections.abc import Callable, Iterator, Mapping
from contextlib import contextmanager
from contextvars import ContextVar
from dataclasses import dataclass
from functools import wraps
from importlib import import_module
from types import ModuleType

import probatio
import pytest

type Json = None | bool | int | float | str | list[Json] | dict[str, Json]
type JsonObject = dict[str, Json]
type Path = tuple[str | int, ...]

_OP = "condition.normalize"
_CV = "homeassistant.helpers.config_validation"
_TEMPLATE = "homeassistant.helpers.template"
_SCHEMAS = {
    "CONDITION_SCHEMA": "condition",
    "CONDITIONS_SCHEMA": "conditions",
    "CONDITION_ACTION_SCHEMA": "condition_action",
    "SCRIPT_SCHEMA": "script",
}
_COLLECTION_NAMES = (
    "AND_CONDITION_SCHEMA", "AND_CONDITION_SHORTHAND_SCHEMA", "CONDITION_SHORTHAND_SCHEMA",
    "NOT_CONDITION_SCHEMA", "NOT_CONDITION_SHORTHAND_SCHEMA", "OR_CONDITION_SCHEMA",
    "OR_CONDITION_SHORTHAND_SCHEMA", "PLATFORM_SCHEMA_BASE", "SERVICE_SCHEMA", "TARGET_FIELDS",
    "TARGET_SERVICE_FIELDS", "TRIGGER_BASE_SCHEMA", "TRIGGER_SCHEMA", "_TARGET_SERVICE_FIELDS_TEMPLATED",
    "comp_entity_ids", "comp_entity_ids_or_uuids", "deprecated", "entity_ids", "entity_ids_or_uuids",
    "positive_time_period", "positive_time_period_template", "removed", "script_action", "string",
    "template_complex", "time_period", "url", "url_no_path",
)


class BindingError(ValueError):
    """The binding cannot represent the request or reply."""


@dataclass(frozen=True, slots=True)
class Presented:
    """The caller outcome and the observation recorded before returning it."""

    value: object
    result: JsonObject


type Presenter = Callable[[JsonObject], Presented]
type StrictCall = Callable[[str, JsonObject, Presenter], object]
type StockCall = Callable[[str, JsonObject, Callable[[], Presented]], object]


@dataclass(frozen=True, slots=True)
class StrictBinding:
    """Modules and fixture surface installed by the shared driver."""

    modules: Mapping[str, ModuleType]
    fixtures: object


@dataclass(frozen=True, slots=True)
class _Template:
    """A validated template value. It has no parser, context or renderer."""

    template: str


def _wire(value: object) -> Json:
    if value is None or type(value) in (bool, int, str):
        return value
    if type(value) is float and math.isfinite(value):
        return value
    if type(value) is list:
        return [_wire(item) for item in value]
    if type(value) is dict and all(type(key) is str for key in value):
        return {key: _wire(item) for key, item in value.items()}
    raise BindingError(f"unrepresentable condition value: {type(value).__name__}")


def _path(raw: object) -> Path:
    if type(raw) is not list or any(
        type(part) is not str and (type(part) is not int or part < 0) for part in raw
    ):
        raise BindingError("malformed condition path")
    return tuple(raw)


def _tree(value: object, is_template: type) -> JsonObject:
    templates = []

    def visit(item, path):
        if isinstance(item, is_template):
            source = item.template
            if type(source) is not str:
                raise BindingError("malformed condition template source")
            templates.append({"path": list(path), "source": source})
            return source
        if type(item) is list:
            return [visit(child, (*path, index)) for index, child in enumerate(item)]
        if type(item) is dict and all(type(key) is str for key in item):
            return {key: visit(child, (*path, key)) for key, child in item.items()}
        return _wire(item)

    return {"ok": {"value": visit(value, ()), "templates": templates}}


def _error_result(error: probatio.MultipleInvalid) -> JsonObject:
    return {"error": {"code": "ValidationError", "errors": [
        {"path": list(_path(item.path)), "message": item.error_message, "code": item.code}
        for item in error.errors
    ]}}


def _validation(raw: Json) -> Presented:
    if type(raw) is not dict:
        raise BindingError("malformed condition error")
    if raw.get("code") == "Unsupported" and set(raw) == {"code", "path", "feature"}:
        path = _path(raw["path"])
        raise BindingError(f"unsupported condition behavior at {path!r}: {raw['feature']}")
    errors = raw.get("errors")
    if set(raw) != {"code", "errors"} or raw["code"] != "ValidationError" or type(errors) is not list or not errors:
        raise BindingError("malformed condition validation failure")
    seen = set()
    children = []
    for item in errors:
        if type(item) is not dict or set(item) != {"path", "message", "code"}:
            raise BindingError("malformed condition diagnostic")
        path, message, code = _path(item["path"]), item["message"], item["code"]
        if type(message) is not str or not message or (code is not None and type(code) is not str):
            raise BindingError("malformed condition diagnostic text")
        key = (path, message, code)
        if key in seen:
            raise BindingError("duplicate condition diagnostic")
        seen.add(key)
        children.append(probatio.Invalid(message, path=list(path), code=code))
    error = probatio.MultipleInvalid(children)
    return Presented(error, _error_result(error))


def _present(schema: str, reply: JsonObject) -> Presented:
    if set(reply) == {"error"}:
        return _validation(reply["error"])
    raw = reply.get("ok")
    if set(reply) != {"ok"} or type(raw) is not dict or set(raw) != {"value", "templates"}:
        raise BindingError("malformed condition result")
    value = _wire(raw["value"])
    cardinality = list if schema in ("conditions", "script") else dict
    if type(value) is not cardinality or type(raw["templates"]) is not list:
        raise BindingError("malformed condition result cardinality or template list")
    seen = set()
    for item in raw["templates"]:
        if type(item) is not dict or set(item) != {"path", "source"} or type(item["source"]) is not str:
            raise BindingError("malformed condition template marker")
        path, source = _path(item["path"]), item["source"]
        if not path or path in seen:
            raise BindingError("empty or duplicate condition template path")
        seen.add(path)
        parent = value
        for part in path[:-1]:
            parent = _child(parent, part)
        key = path[-1]
        if _child(parent, key) != source:
            raise BindingError("condition template marker does not match value")
        parent[key] = _Template(source)
    return Presented(value, _tree(value, _Template))


def _child(value, part):
    if type(value) is dict and type(part) is str and part in value:
        return value[part]
    if type(value) is list and type(part) is int and part < len(value):
        return value[part]
    raise BindingError("condition template path does not exist")


def _deliver(value):
    if isinstance(value, probatio.MultipleInvalid):
        raise value
    return value


class _HomeAssistant:
    """Annotation import only. The strict fixture cannot create a home."""


class _HomeAssistantError(Exception):
    """Import symbol for tests outside the enrollment."""


def build_strict_binding(
    call: StrictCall, *, invalidate: Callable[[BindingError], None],
) -> StrictBinding:
    """Build the pinned collection surface and four Rust backed entry points."""
    def unavailable(*_args, **_kwargs):
        error = BindingError("condition operation is outside this enrollment")
        invalidate(error)
        raise error

    def collection_factory(*_args, **_kwargs):
        return unavailable

    def named_unavailable(name):
        def fail(*args, **kwargs):
            return unavailable(*args, **kwargs)

        # Pytest uses the two entity validator names as parameter IDs.
        fail.__name__ = name
        return fail

    def schema_call(schema):
        def validate(value):
            try:
                args = {"schema": schema, "input": _wire(value)}
            except BindingError as error:
                invalidate(error)
                raise
            return _deliver(call(_OP, args, lambda reply: _present(schema, reply)))
        return validate

    class Fixtures:
        @pytest.fixture
        def hass(self):
            """Lifecycle marker only; registered validators cannot read fixture data."""

    exports = {
        "homeassistant": {},
        "homeassistant.core": {"DOMAIN": "homeassistant", "HomeAssistant": _HomeAssistant},
        "homeassistant.exceptions": {"HomeAssistantError": _HomeAssistantError},
        "homeassistant.helpers": {},
        _CV: {
            **{name: named_unavailable(name) for name in _COLLECTION_NAMES},
            **{name: schema_call(schema) for name, schema in _SCHEMAS.items()},
            **dict.fromkeys(("entities_domain", "entity_domain", "make_entity_service_schema"), collection_factory),
        },
        "homeassistant.helpers.issue_registry": {},
        "homeassistant.helpers.selector": {"TargetSelector": collection_factory},
        _TEMPLATE: {},
        "homeassistant.util": {},
        "homeassistant.util.dt": {},
        "homeassistant.util.yaml": {"load_yaml_dict": unavailable},
    }
    modules = {name: ModuleType(name) for name in exports}
    for name, module in modules.items():
        vars(module).update(exports[name])
        parent, _, child = name.rpartition(".")
        if parent in modules:
            modules[parent].__path__ = []
            setattr(modules[parent], child, module)
    return StrictBinding(modules, Fixtures())


@contextmanager
def instrument_stock(observe: StockCall) -> Iterator[None]:
    """Observe original stock schema calls, including validation failures."""
    cv = import_module(_CV)
    stock_template = import_module(_TEMPLATE).Template
    originals = {name: getattr(cv, name) for name in _SCHEMAS}
    inside_schema = ContextVar("inside_condition_schema", default=False)

    def wrap(original, schema):
        @wraps(original)
        def instrument(value):
            if inside_schema.get():
                return original(value)
            args = {"schema": schema, "input": _wire(value)}

            def perform():
                token = inside_schema.set(True)
                try:
                    result = original(value)
                except probatio.MultipleInvalid as error:
                    return Presented(error, _error_result(error))
                finally:
                    inside_schema.reset(token)
                return Presented(result, _tree(result, stock_template))

            return _deliver(observe(_OP, args, perform))
        return instrument

    for name, original in originals.items():
        setattr(cv, name, wrap(original, _SCHEMAS[name]))
    try:
        yield
    finally:
        for name, original in originals.items():
            setattr(cv, name, original)
