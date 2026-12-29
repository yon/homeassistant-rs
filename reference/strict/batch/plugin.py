"""Run one trusted pytest batch and emit the v1 evidence stream."""

import argparse
import json
import os
import sys
from contextlib import contextmanager, redirect_stdout
from importlib.util import find_spec
from pathlib import Path

import pytest

# Isolated mode omits the script directory. Import only the adjacent trusted binding.
sys.path.insert(0, str(Path(__file__).resolve().parent))
try:
    import unit_conversion as units
finally:
    sys.path.pop(0)


NODE = "tests/util/test_unit_conversion.py"
MAX_REPLY_BYTES = 1024 * 1024


class BoundaryError(RuntimeError):
    """The batch cannot earn proof after a boundary failure."""


def unique_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise BoundaryError(f"duplicate reply field: {key}")
        result[key] = value
    return result


def reject_constant(value):
    raise BoundaryError(f"non-JSON reply constant: {value}")


class Batch:
    """Bind calls and pytest phase reports to one collection attempt per node."""

    def __init__(self, lane, run_id, root, wire):
        self.lane = lane
        self.run_id = run_id
        self.root = root
        self.wire = wire
        self.cases = {}
        self.active = None
        self.seq = 0
        self.imports = []
        self.errors = []

    def bootstrap(self):
        reply = self.exchange({"case_id": None, "node_id": None, "seq": 0,
                               "phase": "collection", "op": "units.catalog", "args": {}})
        if set(reply) != {"ok"}:
            raise BoundaryError("missing successful Rust catalog")
        units.install(reply["ok"], self.strict_call)
        # Invalidation is sticky even if an exported test catches the import error.
        sys.meta_path.insert(0, self)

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
        if fullname.partition(".")[0] == "homeassistant":
            self.imports.append(fullname)
            raise ModuleNotFoundError("Python Core is unavailable", name=fullname)
        return None

    def observe(self, op, args, perform=None):
        if self.active is None:
            self.errors.append(f"{op} outside a case phase")
            raise BoundaryError(self.errors[-1])
        case, node, phase = self.active
        self.seq += 1
        call = {"case_id": case, "node_id": node, "seq": self.seq,
                "phase": phase, "op": op, "args": args}
        try:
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

    @contextmanager
    def phase(self, item, phase):
        self.active = self.cases[item.nodeid], item.nodeid, phase
        try:
            yield
        finally:
            self.active = None

    def pytest_collection_finish(self, session):
        nodes = [item.nodeid for item in session.items]
        if not nodes or len(set(nodes)) != len(nodes) or any(
            not node.startswith(f"{NODE}::") for node in nodes
        ):
            self.errors.append("empty, duplicate, or foreign pytest inventory")
            raise BoundaryError(self.errors[-1])
        self.cases = {node: f"{self.run_id}:{ordinal}" for ordinal, node in enumerate(nodes, 1)}
        self.emit("inventory", cases=[{"case_id": case, "node_id": node}
                                      for node, case in self.cases.items()])

    def pytest_deselected(self, items):
        if items:
            self.errors.append(f"pytest deselected {len(items)} cases")

    @pytest.hookimpl(wrapper=True, tryfirst=True)
    def pytest_runtest_call(self, item):
        with self.phase(item, "call"):
            return (yield)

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
            units.instrument_stock(self.observe)

    def strict_call(self, op, args):
        return self.observe(op, args)


def main() -> int:
    """Run the selected pytest lane."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lane", required=True, choices=("stock", "strict"))
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("target", choices=(NODE,))
    options = parser.parse_args()
    root = options.root.resolve()
    sys.stdout.reconfigure(encoding="utf-8")
    batch = Batch(options.lane, options.run_id, root, sys.stdout)
    status = 1
    with redirect_stdout(sys.stderr):
        try:
            if not options.run_id or not (root / NODE).is_file():
                raise BoundaryError("missing run identity or approved test file")
            os.chdir(root)
            os.environ.pop("PYTEST_ADDOPTS", None)
            os.environ.pop("PYTEST_PLUGINS", None)
            args = ["-s", "-p", "no:cacheprovider", "--rootdir", str(root)]
            if options.lane == "strict":
                if find_spec("homeassistant") is not None:
                    raise BoundaryError("Python Core is available in the strict environment")
                os.environ["PYTEST_DISABLE_PLUGIN_AUTOLOAD"] = "1"
                args.extend(["-p", "no:terminal", "--noconftest", "--confcutdir", str(root),
                             "--import-mode=importlib", "-c", os.devnull])
                batch.bootstrap()
            else:
                sys.path.insert(0, str(root))
            status = int(pytest.main([*args, options.target], plugins=[batch]))
        except (BoundaryError, units.InvalidPayload, OSError) as exc:
            batch.errors.append(str(exc))
    status = status or int(bool(batch.imports or batch.errors))
    batch.emit("end", status=status, imports=batch.imports, errors=batch.errors)
    return status


if __name__ == "__main__":
    raise SystemExit(main())
