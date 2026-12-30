"""Trusted presentation boundary for the pinned sensor unit system tests."""

from collections.abc import Callable, Iterator, Mapping
from contextlib import contextmanager, ExitStack
from dataclasses import dataclass
from enum import StrEnum
from functools import wraps
from importlib import import_module
from math import isfinite
from types import ModuleType

type Json = None | bool | int | float | str | list[Json] | dict[str, Json]
type JsonObject = dict[str, Json]

_OP = "unit_system.converted_unit"
_SYSTEM = "homeassistant.util.unit_system"
_SENSOR = "homeassistant.components.sensor"
_METRIC = "metric"
_US = "us_customary"
_ENUM_GROUPS = frozenset({
    "UnitOfArea", "UnitOfLength", "UnitOfMass", "UnitOfPrecipitationDepth",
    "UnitOfPressure", "UnitOfRadiationConcentration", "UnitOfSpeed", "UnitOfTemperature",
    "UnitOfVolume", "UnitOfVolumeFlowRate", "UnitOfVolumetricFlux",
})
_CONFIG_KEYS = (
    "ACCUMULATED_PRECIPITATION", "AREA", "LENGTH", "MASS", "PRESSURE", "TEMPERATURE",
    "VOLUME", "WIND_SPEED",
)
_FIELDS = tuple(key.lower() for key in _CONFIG_KEYS)
_PROPERTIES = {f"{field}_unit": field for field in _FIELDS}
_READINGS = tuple(field for field in _FIELDS if field != "mass")


class BindingError(Exception):
    """The binding cannot represent the request or reply."""


class _HomeAssistantError(Exception):
    """A household conversion error returned by Rust."""


@dataclass(frozen=True, slots=True)
class Presented:
    """Carry a decoded value and its projection, retaining the target for containment."""

    value: object
    observe: Callable[[object], JsonObject]
    membership: bool = False

    @property
    def result(self) -> JsonObject:
        return self.observe(self.value)


type Presenter = Callable[[JsonObject], Presented]
type StrictCall = Callable[[str, JsonObject, Presenter], object]
type StockCall = Callable[[str, JsonObject, Callable[[], Presented]], object]


@dataclass(frozen=True, slots=True)
class StrictBinding:
    """The narrow module and fixture surface installed by the shared driver."""

    modules: Mapping[str, ModuleType]
    fixtures: object


def _wire_text(value: object) -> str | None:
    if type(value) is str or value is None:
        return value
    if isinstance(value, StrEnum):
        return value.value
    raise BindingError(f"unrepresentable unit system label: {type(value).__name__}")


def _args(system: str, device_class: object, original_unit: object) -> JsonObject:
    return {
        "system": system,
        "device_class": _wire_text(device_class),
        "original_unit": _wire_text(original_unit),
    }


def _required_text(value: object) -> str:
    label = _wire_text(value)
    if label is None:
        raise BindingError("required unit system label is null")
    return label


def _wire_defaults(value: object) -> dict[str, str]:
    if type(value) is not dict or value.keys() != set(_FIELDS):
        raise BindingError("unit system defaults must contain every named field")
    return {field: _required_text(label) for field, label in value.items()}


def _wire_reading(value: object) -> Json:
    if isinstance(value, StrEnum):
        return value.value
    if value is None or type(value) in (str, bool, int) or (
        type(value) is float and isfinite(value)
    ):
        return value
    raise BindingError("reading is not representable as a JSON scalar")


def _reading_result(value: object) -> bool | int | float:
    if type(value) in (bool, int) or (type(value) is float and isfinite(value)):
        return value
    raise BindingError("unit system reading reply must contain a number or Boolean")


def _error_receipt(code: str, error: Exception) -> JsonObject:
    return {"error": {"code": code, "detail": str(error)}}


def _strict_error_receipt(error: Exception) -> JsonObject:
    codes = {
        ValueError: "ValueError", TypeError: "TypeError", _HomeAssistantError: "HomeAssistantError",
    }
    code = codes.get(type(error))
    if code is None:
        raise BindingError("unrepresentable unit system exception")
    return _error_receipt(code, error)


def _present_value(value, encode=None):
    return Presented(value, lambda observed: {"ok": observed if encode is None else encode(observed)})


def _present_membership(found: bool, target: str | None) -> Presented:
    # The result still carries the complete target for the stock and raw comparison.
    return Presented(found, lambda _found: {"ok": target}, membership=True)


def _outcome(value: object) -> object:
    if isinstance(value, Exception):
        raise value
    return value


@dataclass(frozen=True, slots=True)
class _Gateway:
    call: StrictCall
    invalidate: Callable[[BindingError], None]

    def request(self, op, encode, success, *, errors=None, project=None, membership=False):
        try:
            args = encode()
        except BindingError as error:
            self.invalidate(error)
            raise

        def present(reply):
            if set(reply) == {"ok"}:
                value = success(reply["ok"])
                if membership:
                    return _present_membership(value is not None, value)
                return _present_value(value, project)
            if set(reply) == {"error"}:
                error = reply["error"]
                if (type(error) is dict and set(error) == {"code", "detail"}
                        and type(error["code"]) is str and type(error["detail"]) is str):
                    if error["code"] == "BindingError":
                        raise BindingError(error["detail"])
                    if errors and error["code"] in errors:
                        return Presented(errors[error["code"]](error["detail"]), _strict_error_receipt)
            raise BindingError("malformed unit system result")

        # The driver retains the request while the public call returns or raises.
        return _outcome(self.call(op, args, present))


def _enum(name: str, data: object) -> type[StrEnum]:
    if type(data) is not dict or not data or any(
        type(key) is not str or not key.isidentifier() or not key.isupper()
        or key.startswith("_") or type(label) is not str or not label
        for key, label in data.items()
    ):
        raise BindingError(f"malformed unit system symbols: {name}")
    try:
        return StrEnum(name, data)
    except (ValueError, TypeError) as exc:
        raise BindingError(f"unrepresentable unit system symbols: {name}") from exc


def _catalog_symbols(catalog: JsonObject):
    if set(catalog) != {"enums", "sensor_units"}:
        raise BindingError("malformed unit system catalog")
    enums, sensor = catalog["enums"], catalog["sensor_units"]
    if type(enums) is not dict or enums.keys() != _ENUM_GROUPS:
        raise BindingError("unit system catalog does not match the imported enum groups")
    if type(sensor) is not dict or not sensor:
        raise BindingError("missing sensor unit catalog")
    for name, labels in sensor.items():
        if (type(name) is not str or not name.isidentifier() or not name.islower()
                or name.startswith("_") or type(labels) is not list or not labels
                or any(type(label) is not str or not label for label in labels)
                or len(labels) != len(set(labels))):
            raise BindingError("malformed sensor unit entry")
    groups = {name: _enum(name, labels) for name, labels in enums.items()}
    sensor_class = _enum("SensorDeviceClass", {name.upper(): name for name in sensor})
    class_units = {sensor_class(name): tuple(labels) for name, labels in sensor.items()}
    return groups, sensor_class, class_units


@dataclass(frozen=True, slots=True)
class _BuiltinSystem:
    key: str
    gateway: _Gateway

    @property
    def _conversions(self) -> object:
        return _RustMembership(self)

    def as_dict(self) -> dict[str, str]:
        return self.gateway.request(
            "unit_system.defaults", lambda: {"system": self.key}, _wire_defaults,
        )

    def get_converted_unit(self, device_class, original_unit):
        return self._converted_unit(device_class, original_unit)

    def _converted_unit(self, device_class, original_unit, *, membership=False):
        return self.gateway.request(
            _OP, lambda: _args(self.key, device_class, original_unit), _wire_text,
            membership=membership,
        )

    def _default(self, field):
        return self.gateway.request(
            "unit_system.default", lambda: {"system": self.key, "field": field}, _required_text,
        )

    def _reading(self, field, value, from_unit):
        return self.gateway.request(
            "unit_system.reading",
            lambda: _reading_args(self.key, field, value, from_unit),
            _reading_result,
            errors={"TypeError": TypeError, "HomeAssistantError": _HomeAssistantError},
        )


def _reading_args(key, field, value, from_unit):
    return {
        "system": key, "field": field, "from": _required_text(from_unit),
        "value": _wire_reading(value),
    }


@dataclass(frozen=True, slots=True)
class _RustMembership:
    system: _BuiltinSystem

    def __contains__(self, entry):
        if type(entry) is not tuple or len(entry) != 2:
            error = BindingError("membership requires a device class and unit pair")
            self.system.gateway.invalidate(error)
            raise error
        return self.system._converted_unit(*entry, membership=True)


def _default_property(field):
    return property(lambda system: system._default(field))


def _reading_method(field):
    def convert(system, value, from_unit):
        return system._reading(field, value, from_unit)
    return convert


for _name, _field in _PROPERTIES.items():
    setattr(_BuiltinSystem, _name, _default_property(_field))
for _field in _READINGS:
    setattr(_BuiltinSystem, _field, _reading_method(_field))


class _HomeAssistant:
    """Annotation only; no configuration or async fixture is implemented."""


def build_strict_binding(
    call: StrictCall, *, catalog: JsonObject, invalidate: Callable[[BindingError], None],
) -> StrictBinding:
    """Build collection symbols and the Rust backed unit-system operations."""
    units, sensor_class, class_units = _catalog_symbols(catalog)
    gateway = _Gateway(call, invalidate)
    observe_public = getattr(call, "observe_public", None)

    def public(method):
        if observe_public is None:
            return method

        @wraps(method)
        def measured(*args, **kwargs):
            return observe_public(lambda: method(*args, **kwargs), _strict_error_receipt)
        return measured

    def unsupported(*_args, **_kwargs):
        error = BindingError("unit system operation is outside this enrollment")
        invalidate(error)
        raise error

    class Constructor(type):
        @public
        def __call__(cls, *args, **kwargs):
            return super().__call__(*args, **kwargs)

    class UnitSystem(metaclass=Constructor):
        def __init__(self, _name: str, *, conversions: dict, **defaults: str) -> None:
            if type(conversions) is not dict or conversions:
                unsupported()

            def initialize(value):
                self._defaults = _wire_defaults(value)
                return self

            gateway.request(
                "unit_system.construct", lambda: {"defaults": _wire_defaults(defaults)},
                initialize, errors={"ValueError": ValueError}, project=_instance_defaults,
            )

        def _default(self, field):
            return self._defaults[field]

        def as_dict(self):
            return dict(self._defaults)

    for name, field in _PROPERTIES.items():
        setattr(UnitSystem, name, _default_property(field))

    class Membership(_RustMembership):
        __slots__ = ()
        __contains__ = public(_RustMembership.__contains__)

    class BuiltinSystem(_BuiltinSystem):
        __slots__ = ()
        as_dict = public(_BuiltinSystem.as_dict)
        get_converted_unit = public(_BuiltinSystem.get_converted_unit)

        @property
        def _conversions(self):
            return Membership(self)

    for name in _PROPERTIES:
        setattr(BuiltinSystem, name, property(public(getattr(_BuiltinSystem, name).fget)))
    for name in _READINGS:
        setattr(BuiltinSystem, name, public(getattr(_BuiltinSystem, name)))

    metric = BuiltinSystem(_METRIC, gateway)
    us = BuiltinSystem(_US, gateway)
    systems = {_METRIC: metric, _US: us}

    def select_system(value):
        if type(value) is not str or value not in systems:
            raise BindingError("unknown canonical system in lookup reply")
        return systems[value]

    def system_identity(system):
        if system is metric:
            return _METRIC
        if system is us:
            return _US
        raise BindingError("lookup did not return a built-in unit system singleton")

    def get_unit_system(key: str | None) -> _BuiltinSystem:
        return gateway.request(
            "unit_system.lookup", lambda: {"key": _wire_text(key)}, select_system,
            errors={"ValueError": ValueError}, project=system_identity,
        )
    exports = {
        "homeassistant": {},
        "homeassistant.components": {},
        _SENSOR: {"SensorDeviceClass": sensor_class, "DEVICE_CLASS_UNITS": class_units},
        "homeassistant.const": {**{key: key.lower() for key in _CONFIG_KEYS}, **units},
        "homeassistant.core": {"HomeAssistant": _HomeAssistant},
        "homeassistant.core_config": {"async_process_ha_core_config": unsupported},
        "homeassistant.exceptions": {"HomeAssistantError": _HomeAssistantError},
        "homeassistant.util": {},
        _SYSTEM: {
            "_CONF_UNIT_SYSTEM_IMPERIAL": "imperial",
            "_CONF_UNIT_SYSTEM_METRIC": _METRIC,
            "_CONF_UNIT_SYSTEM_US_CUSTOMARY": _US,
            "IMPERIAL_SYSTEM": us, "METRIC_SYSTEM": metric, "US_CUSTOMARY_SYSTEM": us,
            "UnitSystem": UnitSystem, "get_unit_system": public(get_unit_system),
        },
    }
    modules = {name: ModuleType(name) for name in exports}
    for name, module in modules.items():
        vars(module).update(exports[name])
        parent, _, child = name.rpartition(".")
        if parent in modules:
            modules[parent].__path__ = []
            setattr(modules[parent], child, module)
    return StrictBinding(modules, object())


def _instance_defaults(instance, read=getattr):
    return {field: _required_text(read(instance, prop)) for prop, field in _PROPERTIES.items()}


@contextmanager
def instrument_stock(observe: StockCall) -> Iterator[None]:
    """Observe the pinned stock operations while preserving their results."""
    source = import_module(_SYSTEM)
    system_class = source.UnitSystem
    original_attribute = system_class.__getattribute__
    depth = 0

    def system_key(system):
        if system is source.METRIC_SYSTEM:
            return _METRIC
        if system is source.US_CUSTOMARY_SYSTEM:
            return _US
        return None

    def track(op, args, delegate, encode, *, error_code=None):
        def perform():
            nonlocal depth
            depth += 1
            try:
                value = delegate()
            except Exception as error:
                code = error_code(error) if error_code else None
                if code is None:
                    raise
                return Presented(error, lambda observed: _error_receipt(code, observed))
            finally:
                depth -= 1
            return _present_value(value, encode)

        return _outcome(observe(op, args, perform))

    class StockMembership(Mapping):
        def __init__(self, key, mapping):
            self.key = key
            self.mapping = mapping

        def __contains__(self, entry):
            def perform():
                found = entry in self.mapping
                target = self.mapping[entry] if found else None
                return _present_membership(found, _wire_text(target))
            return observe(_OP, _args(self.key, *entry), perform)

        def __getitem__(self, entry):
            return self.mapping[entry]

        def __iter__(self):
            return iter(self.mapping)

        def __len__(self):
            return len(self.mapping)

    def read_attribute(system, name):
        key = None if depth else system_key(system)
        if key and name == "_conversions":
            return StockMembership(key, original_attribute(system, name))
        if key and name in _PROPERTIES:
            return track(
                "unit_system.default", {"system": key, "field": _PROPERTIES[name]},
                lambda: original_attribute(system, name), _required_text,
            )
        return original_attribute(system, name)

    def constructor(original):
        @wraps(original)
        def instrument(system, name, *, conversions, **fields):
            if depth:
                return original(system, name, conversions=conversions, **fields)

            def perform():
                original(system, name, conversions=conversions, **fields)
                return system

            track("unit_system.construct", {"defaults": _wire_defaults(fields)}, perform,
                  lambda instance: _instance_defaults(instance, original_attribute),
                  error_code=lambda error: "ValueError" if isinstance(error, ValueError) else None)
        return instrument

    def builtin_method(original, op, arguments, encode, *, error_code=None):
        @wraps(original)
        def instrument(system, *args, **kwargs):
            key = None if depth else system_key(system)
            def delegate():
                return original(system, *args, **kwargs)

            if not key:
                return delegate()
            return track(op, arguments(key, *args, **kwargs), delegate, encode,
                         error_code=error_code)
        return instrument

    def reading_error(error):
        if isinstance(error, TypeError):
            return "TypeError"
        if isinstance(error, import_module("homeassistant.exceptions").HomeAssistantError):
            return "HomeAssistantError"
        return None

    def lookup(original):
        @wraps(original)
        def instrument(key):
            return track(
                "unit_system.lookup", {"key": _wire_text(key)}, lambda: original(key),
                lambda system: _required_text(system_key(system)),
                error_code=lambda error: "ValueError" if isinstance(error, ValueError) else None,
            )
        return instrument

    with ExitStack() as patches:
        def patch(owner, name, replacement):
            if name in vars(owner):
                patches.callback(setattr, owner, name, vars(owner)[name])
            else:
                patches.callback(delattr, owner, name)
            setattr(owner, name, replacement)

        patch(system_class, "__getattribute__", read_attribute)
        patch(system_class, "get_converted_unit", builtin_method(
            system_class.get_converted_unit, _OP, _args, _wire_text,
        ))
        if hasattr(source, "get_unit_system"):
            patch(source, "get_unit_system", lookup(source.get_unit_system))
            patch(system_class, "__init__", constructor(system_class.__init__))
        if hasattr(system_class, "as_dict"):
            patch(system_class, "as_dict", builtin_method(
                system_class.as_dict, "unit_system.defaults", lambda key: {"system": key},
                _wire_defaults,
            ))
        for field in _READINGS:
            if hasattr(system_class, field):
                def args(key, value, from_unit, field=field):
                    return _reading_args(key, field, value, from_unit)
                patch(system_class, field, builtin_method(
                    getattr(system_class, field), "unit_system.reading", args, _reading_result,
                    error_code=reading_error,
                ))
        yield
