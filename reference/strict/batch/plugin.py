"""Run one trusted pytest batch and emit the v1 evidence stream."""

import argparse
import hashlib
import json
import logging
import os
import sys
from contextlib import ExitStack, contextmanager, redirect_stdout
from importlib import import_module
from importlib.metadata import distribution
from importlib.util import find_spec
from pathlib import Path
from types import MappingProxyType, ModuleType

import pytest
from _pytest.logging import caplog_records_key

UNITS = "tests/util/test_unit_conversion.py"
TEMPLATE = "tests/components/template/test_validators.py"
TEMPLATE_LOGGER = "homeassistant.components.template"
STOCK_TEMPLATE_LOGGER = f"{TEMPLATE_LOGGER}.validators"
SCALING = "tests/util/test_scaling.py"
UNIT_SYSTEM = "tests/util/test_unit_system.py"
CONDITIONS = "tests/helpers/test_config_validation.py"
APPROVED_SOURCES = MappingProxyType({
    CONDITIONS: "e8cebb6a3656c41a3dee9239581f2fc866b1abe0641cc39f91f867482407059a",
    UNIT_SYSTEM: "71ad46755342801a1938df13b6eb50d656c0a73d0921406a31add2039fe1442c",
    UNITS: "0b87360d1615392e3a5acf018fb8553651df8c3a0e63df1cde34b5846a19177d",
    TEMPLATE: "c67a1050b00b6091ea19e5732d32c8ab1d80b7dc01a22c9b14ab4d8a89eebaf8",
    SCALING: "9dcce215b15992bd8db450112d0f02413eeb092d30d520b4e70c2f55f881f742",
})
BINDINGS = MappingProxyType({
    UNITS: "unit_conversion", TEMPLATE: "template_binding", SCALING: "scaling_binding", UNIT_SYSTEM: "unit_system_binding",
    CONDITIONS: "condition_binding",
})
TEMPLATE_MODULES = frozenset({
    "homeassistant", "homeassistant.components", TEMPLATE_LOGGER,
    "homeassistant.components.template.template_entity",
    STOCK_TEMPLATE_LOGGER, "homeassistant.const",
    "homeassistant.core", "homeassistant.helpers", "homeassistant.helpers.template",
    "tests.components.template.conftest",
})
SCALING_MODULES = frozenset({"homeassistant", "homeassistant.util", "homeassistant.util.percentage"})
UNIT_SYSTEM_MODULES = frozenset({
    "homeassistant", "homeassistant.components", "homeassistant.components.sensor",
    "homeassistant.const", "homeassistant.core", "homeassistant.core_config",
    "homeassistant.exceptions", "homeassistant.util", "homeassistant.util.unit_system",
})
CONDITION_MODULES = frozenset({
    "homeassistant", "homeassistant.core", "homeassistant.exceptions", "homeassistant.helpers",
    "homeassistant.helpers.config_validation", "homeassistant.helpers.issue_registry",
    "homeassistant.helpers.selector", "homeassistant.helpers.template", "homeassistant.util",
    "homeassistant.util.dt", "homeassistant.util.yaml",
})
UNIT_SYSTEM_ERRORS = {
    "unit_system.lookup": {"ValueError"},
    "unit_system.construct": {"ValueError"},
    "unit_system.reading": {"TypeError", "HomeAssistantError"},
}
UNIT_SYSTEM_OPS = UNIT_SYSTEM_ERRORS.keys() | {
    "unit_system.converted_unit", "unit_system.default", "unit_system.defaults",
}
MAX_REPLY_BYTES = 1024 * 1024


class BoundaryError(RuntimeError):
    """The batch cannot earn proof after a boundary failure."""


class ConditionLifecycle:
    """A fixture can mark a pytest phase without supplying a running home."""

    def __init__(self, invalidate):
        self._invalidate = invalidate

    def __bool__(self):
        self._unavailable("truth test")

    def __getattr__(self, name):
        self._unavailable(name)

    def _unavailable(self, use):
        error = BoundaryError(f"unimplemented condition hass fixture behavior: {use}")
        self._invalidate(error)
        raise error


class ConditionFixtures:
    def __init__(self, invalidate):
        self._invalidate = invalidate

    @pytest.fixture
    def hass(self):
        return ConditionLifecycle(self._invalidate)


def unique_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise BoundaryError(f"duplicate reply field: {key}")
        result[key] = value
    return result


def reject_constant(value):
    raise BoundaryError(f"non-JSON reply constant: {value}")


def load_binding(name):
    # Isolated mode omits the script directory. Only load the adjacent trusted binding.
    directory = Path(__file__).resolve().parent
    sys.path.insert(0, str(directory))
    try:
        spec = find_spec(name)
        if (spec is None or spec.origin is None
                or Path(spec.origin).resolve() != directory / f"{name}.py"):
            raise BoundaryError(f"foreign batch binding: {name}")
        return import_module(name)
    finally:
        sys.path.pop(0)


def verify_source(root, node):
    source = root / node
    if source.resolve(strict=True) != source or not source.is_file():
        raise BoundaryError("approved pytest source is not a regular, non-symlink file")
    with source.open("rb") as handle:
        if hashlib.file_digest(handle, "sha256").hexdigest() != APPROVED_SOURCES[node]:
            raise BoundaryError("approved pytest source digest mismatch")


class StrictUnitSystemCalls:
    """Keep one exchange open until the installed Python operation exits."""

    def __init__(self, batch):
        self.batch = batch
        self._invoking = False
        self._pending = None

    def __call__(self, op, args, present):
        try:
            if not self._invoking or self._pending is not None:
                raise BoundaryError("unit system request outside a public operation or already pending")
            call = self.batch.start_unit_system_call(op, args)
            self._pending = (call, None)
            shown = present(self.batch.exchange(call))
            self._pending = (call, shown)
            return shown.value
        except Exception as error:
            self.batch.invalidate(error)
            raise

    def observe_public(self, invoke, encode_error):
        if self._invoking:
            error = BoundaryError("nested public unit system operation")
            self.batch.invalidate(error)
            raise error
        self._invoking = True
        errors_before = len(self.batch.errors)
        try:
            try:
                value = invoke()
            except Exception as error:
                # Keep the original exception even if it cannot earn a receipt.
                if len(self.batch.errors) == errors_before:
                    if self._pending is not None and self._pending[1] is not None:
                        self._record(error, encode_error=encode_error)
                    else:
                        self.batch.invalidate(error)
                raise
            if len(self.batch.errors) == errors_before:
                self._record(value)
            return value
        finally:
            self._pending = None
            self._invoking = False

    def _record(self, value, *, encode_error=None):
        try:
            if self._pending is None or self._pending[1] is None:
                raise BoundaryError("unit system public operation completed without a reply")
            call, shown = self._pending
            result = shown.observe(value) if encode_error is None else encode_error(value)
            self.batch.record_unit_system(call, result, value, membership=shown.membership)
        except Exception as error:
            self.batch.invalidate(error)
            if encode_error is None:
                raise


class Batch:
    """Bind calls and pytest phase reports to one collection attempt per node."""

    def __init__(self, lane, run_id, root, wire, node, scope):
        self.lane = lane
        self.run_id = run_id
        self.root = root
        self.wire = wire
        self.node = node
        self.binding = None
        self.scope = scope
        self.cases = {}
        self.active = None
        self.seq = 0
        self.template_diagnostics = None
        self.scaling_pending = None
        self.strict_unit_system_call = StrictUnitSystemCalls(self)
        self.imports = []
        self.errors = []

    def bootstrap(self):
        if self.node == CONDITIONS:
            strict = self.binding.build_strict_binding(
                self.strict_condition_call, invalidate=self.invalidate
            )
            self.install_shells(strict.modules, CONDITION_MODULES, "condition")
            return [ConditionFixtures(self.invalidate)]
        if self.node == TEMPLATE:
            strict = self.binding.build_strict_binding(
                self.strict_template_call, invalidate=self.invalidate
            )
            self.install_shells(strict.modules, TEMPLATE_MODULES, "template")
            return [strict.fixtures]
        if self.node == SCALING:
            strict = self.binding.build_strict_binding(
                self.strict_scaling_call, invalidate=self.invalidate, present=self.present_scaling
            )
            self.install_shells(strict.modules, SCALING_MODULES, "scaling")
            return []
        operation = "unit_system.catalog" if self.node == UNIT_SYSTEM else "units.catalog"
        reply = self.exchange({"case_id": None, "node_id": None, "seq": 0,
                               "phase": "collection", "op": operation, "args": {}})
        if set(reply) != {"ok"}:
            raise BoundaryError("missing successful Rust catalog")
        if self.node == UNIT_SYSTEM:
            strict = self.binding.build_strict_binding(
                self.strict_unit_system_call, catalog=reply["ok"], invalidate=self.invalidate
            )
            self.install_shells(strict.modules, UNIT_SYSTEM_MODULES, "unit system")
        else:
            self.binding.install(reply["ok"], self.strict_call)
        return []

    def check_template_call_logs(self, item, expected):
        # Pytest retains the list used by caplog for this phase until teardown,
        # even when the test never requested the caplog fixture.
        records = item.stash.get(caplog_records_key, {}).get("call")
        if records is None:
            self.invalidate(f"{item.nodeid}: missing pytest template call log capture")
            return
        observed = [(record.name, record.levelno, record.getMessage()) for record in records]
        if observed != expected:
            self.invalidate(
                f"{item.nodeid}: template call logs differ from ordered diagnostics: "
                f"expected {expected!r}, observed {observed!r}"
            )

    def condition_selection(self, nodes):
        plan = Path(__file__).resolve().with_name("conditions-plan.json")
        data = json.loads(plan.read_bytes(), object_pairs_hook=unique_keys)
        if type(data) is not dict or set(data) != {"cohort"}:
            raise BoundaryError("malformed condition collection plan")
        cohort = data["cohort"]
        if type(cohort) is not list or len(cohort) != 550 or any(
            type(entry) is not dict or set(entry) != {"nodeId", "credit"}
            or entry["credit"] not in ("behavior", "outside") for entry in cohort
        ):
            raise BoundaryError("malformed condition collection cohort")
        if nodes != [entry["nodeId"] for entry in cohort]:
            raise BoundaryError("condition collection order does not match the pinned plan")
        selected = [entry["credit"] == "behavior" for entry in cohort]
        if sum(selected) != 175:
            raise BoundaryError("condition collection enrolls the wrong number of cases")
        return selected

    def emit(self, kind, **fields):
        print(json.dumps({"v": 1, "kind": kind, "run_id": self.run_id, **fields},
                         ensure_ascii=False, allow_nan=False), file=self.wire, flush=True)

    def exchange(self, call):
        self.emit("call", **call)
        line = sys.stdin.buffer.readline(MAX_REPLY_BYTES + 1)
        if not line or len(line) > MAX_REPLY_BYTES or not line.endswith(b"\n"):
            raise BoundaryError("missing, oversized, or incomplete Rust reply")
        try:
            result = json.loads(line.decode("utf-8"), object_pairs_hook=unique_keys,
                                parse_constant=reject_constant)
        except (UnicodeError, ValueError) as exc:
            raise BoundaryError("invalid JSON in Rust reply") from exc
        if not isinstance(result, dict):
            raise BoundaryError("Rust reply is not an object")
        expected = {"v": 1, "kind": "reply", "run_id": self.run_id,
                    "case_id": call["case_id"], "seq": call["seq"]}
        if (result.keys() != expected.keys() | {"result"}
                or any(type(result[key]) is not type(value) or result[key] != value
                       for key, value in expected.items())
                or not isinstance(result["result"], dict)):
            raise BoundaryError("foreign or malformed Rust reply")
        return result["result"]

    def find_spec(self, fullname, path=None, target=None):
        if (fullname.partition(".")[0] == "homeassistant"
                or (self.node == TEMPLATE and fullname == "tests.components.template.conftest")):
            self.imports.append(fullname)
            raise ModuleNotFoundError("Python Core is unavailable", name=fullname)
        return None

    @staticmethod
    def install_shells(modules, allowed, label):
        for name, module in modules.items():
            if (name not in allowed or name in sys.modules
                    or not isinstance(module, ModuleType) or module.__name__ != name
                    or module.__spec__ is not None or module.__loader__ is not None
                    or hasattr(module, "__file__")):
                raise BoundaryError(f"unapproved {label} fixture module: {name}")
        sys.modules.update(modules)

    def invalidate(self, error):
        self.scaling_pending = None
        self.errors.append(str(error))

    def observe(self, op, args, perform=None):
        units = self.binding
        try:
            call = self.start_call(op, args)
            units.validate_arguments(args)
            if perform is None:
                result = units.decode_result(self.exchange(call))
            else:
                result = perform()
        except (BoundaryError, units.InvalidPayload) as exc:
            self.errors.append(str(exc))
            raise
        except Exception as exc:
            self.emit("trace", **call, result=units.encode_error(exc))
            raise
        try:
            encoded = units.encode_result(result)
        except units.InvalidPayload as exc:
            self.errors.append(str(exc))
            raise
        self.emit("trace", **call, result=encoded)
        return result

    def observe_condition(self, op, args, *, present=None, perform=None):
        try:
            if op != "condition.normalize" or type(args) is not dict:
                raise BoundaryError("malformed condition operation")
            call = self.start_call(op, args)
            if perform is None:
                reply = self.exchange(call)
                error = reply.get("error")
                if (set(reply) == {"error"} and type(error) is dict
                        and set(error) == {"code", "detail"} and error["code"] == "BindingError"
                        and type(error["detail"]) is str):
                    raise self.binding.BindingError(error["detail"])
                shown = present(reply)
            else:
                shown = perform()
            self.emit("trace", **call, result=shown.result)
            # An expected validation exception is returned here. The binding
            # raises that same object after the complete trace has been written.
            return shown.value
        except Exception as error:
            self.invalidate(error)
            raise

    def observe_stock_scaling(self, op, args, perform):
        try:
            call = self.start_call(op, args)
            value = perform()
            self.emit("trace", **call, result=self.binding.encode_result(value))
            return value
        except Exception as error:
            self.invalidate(error)
            raise

    def observe_template(self, op, args, *, present=None, perform=None):
        try:
            if op != "template.validate" or type(args) is not dict:
                raise BoundaryError("malformed template operation")
            call = self.start_call(op, args)
            if perform is None:
                reply = self.exchange(call)
                error = reply.get("error")
                if (set(reply) == {"error"} and type(error) is dict
                        and error.get("code") == "BindingError"
                        and isinstance(error.get("detail"), str)):
                    raise self.binding.BindingError(error["detail"])
                if set(reply) != {"ok"} or type(reply["ok"]) is not dict:
                    raise BoundaryError("malformed template outcome envelope")
                shown = present(reply)
            else:
                shown = perform()
            if (type(shown.result) is not dict or set(shown.result) != {"ok"}
                    or type(shown.result["ok"]) is not dict):
                raise BoundaryError("malformed presented template outcome")
            if self.template_diagnostics is not None:
                if perform is None:
                    diagnostic = reply["ok"]["diagnostic"]
                    logger = TEMPLATE_LOGGER
                else:
                    diagnostic = shown.result["ok"]["diagnostic"]
                    logger = STOCK_TEMPLATE_LOGGER
                if diagnostic is not None:
                    self.template_diagnostics.append((logger, logging.ERROR, diagnostic))
            self.emit("trace", **call, result=shown.result)
            return shown.value
        except Exception as error:
            # This remains set even if pytest or the fixture catches the exception.
            self.invalidate(error)
            raise

    @contextmanager
    def phase(self, item, phase):
        self.active = self.cases[item.nodeid], item.nodeid, phase
        try:
            yield
        finally:
            self.active = None

    def present_scaling(self, value):
        call = self.scaling_pending
        self.scaling_pending = None
        if call is None:
            error = BoundaryError("scaling result without a request")
            self.invalidate(error)
            raise error
        self.emit("trace", **call, result=self.binding.encode_result(value))

    def pytest_collection_finish(self, session):
        nodes = [item.nodeid for item in session.items]
        if not nodes or len(set(nodes)) != len(nodes) or any(
            not node.startswith(f"{self.node}::") for node in nodes
        ) or any(
            item.path.resolve() != self.root / self.node for item in session.items
        ):
            self.errors.append("empty, duplicate, or foreign pytest inventory")
            raise BoundaryError(self.errors[-1])
        selected = self.condition_selection(nodes) if self.node == CONDITIONS else None
        self.cases = {node: f"{self.run_id}:{ordinal}" for ordinal, node in enumerate(nodes, 1)}
        self.emit("inventory", cases=[{"case_id": case, "node_id": node}
                                      for node, case in self.cases.items()])

        if selected is not None:
            session.items[:] = [item for item, enroll in zip(session.items, selected, strict=True)
                                if enroll]
        elif self.lane == "strict" and self.node == UNIT_SYSTEM:
            plan = Path(__file__).resolve().with_name("unit-system-plan.json")
            cohort = json.loads(plan.read_bytes())["cohort"]
            if nodes != [entry["nodeId"] for entry in cohort]:
                raise BoundaryError("unit system collection order does not match the pinned plan")
            session.items[:] = [item for item, entry in zip(session.items, cohort, strict=True)
                                if entry["credit"] in {"behavior", "metadata"}]

    def pytest_deselected(self, items):
        if items:
            self.errors.append(f"pytest deselected {len(items)} cases")

    @pytest.hookimpl(wrapper=True, tryfirst=True)
    def pytest_runtest_call(self, item):
        with self.phase(item, "call"):
            if self.node != TEMPLATE:
                return (yield)
            self.template_diagnostics = []
            try:
                return (yield)
            finally:
                expected = self.template_diagnostics
                self.template_diagnostics = None
                self.check_template_call_logs(item, expected)

    @pytest.hookimpl(wrapper=True, tryfirst=True)
    def pytest_runtest_makereport(self, item, call):
        report = yield
        fields = {"case_id": self.cases[item.nodeid], "node_id": item.nodeid,
                  "phase": report.when, "outcome": report.outcome,
                  "xfail": hasattr(report, "wasxfail")}
        if report.failed and call.excinfo is not None:
            for frame in reversed(call.excinfo.traceback):
                if Path(frame.path).resolve() == item.path.resolve():
                    fields["failure"] = {"type": call.excinfo.type.__name__,
                                         "path": item.path.relative_to(self.root).as_posix(),
                                         "line": frame.lineno + 1}
                    break
        self.emit("phase", **fields)
        return report

    @pytest.hookimpl(wrapper=True, tryfirst=True)
    def pytest_runtest_setup(self, item):
        self.seq = 0
        with self.phase(item, "setup"):
            return (yield)

    @pytest.hookimpl(wrapper=True, tryfirst=True)
    def pytest_runtest_teardown(self, item):
        with self.phase(item, "teardown"):
            return (yield)

    def pytest_sessionstart(self, session):
        if self.lane == "stock":
            if self.node == TEMPLATE:
                self.scope.enter_context(self.binding.instrument_stock(self.stock_template_call))
            elif self.node == SCALING:
                self.scope.enter_context(self.binding.instrument_stock(self.observe_stock_scaling))
            elif self.node == UNIT_SYSTEM:
                self.scope.enter_context(self.binding.instrument_stock(self.stock_unit_system_call))
            elif self.node == CONDITIONS:
                self.scope.enter_context(self.binding.instrument_stock(self.stock_condition_call))
            else:
                self.binding.instrument_stock(self.observe)

    def record_unit_system(self, call, result, value, *, membership):
        op = call["op"]
        if type(result) is not dict or set(result) not in ({"ok"}, {"error"}):
            raise BoundaryError("malformed presented unit system outcome")
        if membership:
            target = result.get("ok")
            if (op != "unit_system.converted_unit" or "ok" not in result
                    or (target is not None and type(target) is not str)
                    or value is not (target is not None)):
                raise BoundaryError("unit system membership differs from its target")
        elif op == "unit_system.converted_unit" and type(value) is bool:
            raise BoundaryError("unit system membership is missing its target projection")
        if "error" in result:
            error = result["error"]
            if (type(error) is not dict or set(error) != {"code", "detail"}
                    or error["code"] not in UNIT_SYSTEM_ERRORS.get(op, ())
                    or type(error["detail"]) is not str):
                raise BoundaryError("unexpected unit system error")
        self.emit("trace", **call, result=result)

    def start_call(self, op, args):
        if self.active is None:
            raise BoundaryError(f"{op} outside a case phase")
        case, node, phase = self.active
        self.seq += 1
        return {"case_id": case, "node_id": node, "seq": self.seq,
                "phase": phase, "op": op, "args": args}

    def start_unit_system_call(self, op, args):
        if op not in UNIT_SYSTEM_OPS or type(args) is not dict:
            raise BoundaryError("malformed unit system operation")
        return self.start_call(op, args)

    def stock_condition_call(self, op, args, perform):
        return self.observe_condition(op, args, perform=perform)

    def stock_template_call(self, op, args, perform):
        return self.observe_template(op, args, perform=perform)

    def stock_unit_system_call(self, op, args, perform):
        try:
            call = self.start_unit_system_call(op, args)
            shown = perform()
            self.record_unit_system(call, shown.result, shown.value, membership=shown.membership)
            return shown.value
        except Exception as error:
            self.invalidate(error)
            raise

    def strict_call(self, op, args):
        return self.observe(op, args)

    def strict_condition_call(self, op, args, present):
        return self.observe_condition(op, args, present=present)

    def strict_scaling_call(self, op, args):
        try:
            if self.scaling_pending is not None:
                raise BoundaryError("scaling call has not been presented")
            call = self.start_call(op, args)
            reply = self.exchange(call)
            self.scaling_pending = call
            return reply
        except BoundaryError as error:
            self.invalidate(error)
            raise

    def strict_template_call(self, op, args, present):
        return self.observe_template(op, args, present=present)

def main() -> int:
    """Run the selected pytest lane."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lane", required=True, choices=("stock", "strict"))
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("target", choices=tuple(APPROVED_SOURCES))
    options = parser.parse_args()
    root = options.root.resolve()
    sys.stdout.reconfigure(encoding="utf-8")
    status = 1
    scope = ExitStack()
    batch = Batch(options.lane, options.run_id, root, sys.stdout, options.target, scope)
    with redirect_stdout(sys.stderr):
        try:
            if not options.run_id:
                raise BoundaryError("missing run identity")
            verify_source(root, options.target)
            os.chdir(root)
            os.environ.pop("PYTEST_ADDOPTS", None)
            os.environ.pop("PYTEST_PLUGINS", None)
            if options.lane == "strict":
                if find_spec("homeassistant") is not None:
                    raise BoundaryError("Python Core is available in the strict environment")
                sys.meta_path.insert(0, batch)
            else:
                # Check the selected shim before any orjson loader can run.
                redirect = distribution("meteorjson-orjson").locate_file(
                    "_meteorjson_orjson/orjson/__init__.py"
                )
                spec = find_spec("orjson")
                if (spec is None or spec.origin != str(redirect)
                        or import_module("orjson") is not import_module("meteorjson")):
                    raise BoundaryError("Upstream JSON redirect is not active")
            batch.binding = load_binding(BINDINGS[options.target])
            args = ["-s", "-p", "no:cacheprovider", "--rootdir", str(root)]
            plugins = [batch]
            if options.lane == "strict":
                os.environ["PYTEST_DISABLE_PLUGIN_AUTOLOAD"] = "1"
                args.extend(["-p", "no:terminal", "--noconftest", "--confcutdir", str(root),
                             "--import-mode=importlib", "-c", os.devnull])
                if options.target != UNITS:
                    args.extend(["-p", "pytest_asyncio.plugin", "--asyncio-mode=auto",
                                 "-o", "asyncio_default_fixture_loop_scope=function"])
                plugins.extend(batch.bootstrap())
            else:
                sys.path.insert(0, str(root))
            status = int(pytest.main([*args, options.target], plugins=plugins))
            verify_source(root, options.target)
        except Exception as exc:
            batch.invalidate(exc)
        finally:
            try:
                scope.close()
            except Exception as exc:
                batch.invalidate(exc)
    status = status or int(bool(batch.imports or batch.errors))
    batch.emit("end", status=status, imports=batch.imports, errors=batch.errors)
    return status


if __name__ == "__main__":
    raise SystemExit(main())
