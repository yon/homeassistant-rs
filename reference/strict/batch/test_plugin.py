"""Exercise the batch CLI with an external, scripted peer."""

import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path
from queue import Queue
from textwrap import dedent
from threading import Thread

import pytest

PLUGIN = Path(__file__).with_name("plugin.py")
NODE = "tests/util/test_unit_conversion.py"
RUN = "unit-plugin-test"
# A reduced shape from the pinned upstream AreaConverter. The scripted peer
# returns arbitrary observations so a local calculation cannot pass these tests.
CATALOG = {"ok": {"enums": {"UnitOfArea": {"SQUARE_METERS": "m²",
                                           "SQUARE_KILOMETERS": "km²"}},
                  "converters": {"AreaConverter": {"valid_units": ["m²", "km²"]}}}}


def reply(case, seq, result, **override):
    return {"v": 1, "kind": "reply", "run_id": RUN, "case_id": case,
            "seq": seq, "result": result, **override}


def stock_json_launcher(tmp_path, mode):
    # Synthetic distribution and loader. Neither real JSON package is installed here.
    site = tmp_path / "stock-site"
    metadata = site / "meteorjson_orjson-0.dist-info"
    metadata.mkdir(parents=True)
    (metadata / "METADATA").write_text("Name: meteorjson-orjson\nVersion: 0\n", encoding="utf-8")
    origin = site / ("orjson" if mode == "broken" else "_meteorjson_orjson/orjson") / "__init__.py"
    origin.parent.mkdir(parents=True)
    origin.touch()
    log = tmp_path / "orjson-loader.log"
    log.touch()
    return dedent(f'''\
        from importlib.abc import Loader, MetaPathFinder
        from importlib.util import spec_from_file_location
        from types import ModuleType

        def record(call):
            with open({str(log)!r}, "a", encoding="utf-8") as stream:
                stream.write(call + "\\n")

        class OrjsonLoader(Loader):
            def create_module(self, spec):
                record("create_module")
                return None

            def exec_module(self, module):
                record("exec_module")
                if {mode == "active"!r}:
                    sys.modules["orjson"] = sys.modules["meteorjson"]

        class OrjsonFinder(MetaPathFinder):
            def find_spec(self, fullname, path=None, target=None):
                if fullname == "orjson":
                    return spec_from_file_location(fullname, {str(origin)!r}, loader=OrjsonLoader())
                return None

        assert "orjson" not in sys.modules
        sys.path.insert(0, {str(site)!r})
        sys.modules["meteorjson"] = ModuleType("meteorjson")
        sys.meta_path.insert(0, OrjsonFinder())
        ''')


def command(tmp_path, source, *, lane="strict", path=NODE, stock_redirect=None):
    root = tmp_path / "suite"
    test = root / path
    test.parent.mkdir(parents=True, exist_ok=True)
    test.write_text(dedent(source), encoding="utf-8")
    # Only this test process authorizes the reduced fixture, never the shipped CLI.
    digest = hashlib.sha256(test.read_bytes()).hexdigest()
    stock_json = stock_json_launcher(tmp_path, stock_redirect) if stock_redirect else ""
    launcher = (
        f"import sys; sys.path.insert(0, {str(PLUGIN.parent)!r}); import plugin\n"
        f"plugin.APPROVED_SOURCES = {{**plugin.APPROVED_SOURCES, {NODE!r}: {digest!r}}}\n"
        f"{stock_json}"
        "sys.exit(plugin.main())"
    )
    return [sys.executable, "-IB", "-c", launcher, "--lane", lane, "--run-id", RUN,
            "--root", str(root), "--", path], root


def run(tmp_path, source, replies=(), *, lane="strict", env=None, stock_redirect=None):
    args, root = command(tmp_path, source, lane=lane, stock_redirect=stock_redirect)
    child = subprocess.run(
        args,
        cwd=root, input="".join(json.dumps(row) + "\n" for row in replies),
        text=True, capture_output=True, timeout=12, check=False,
        env={**os.environ, "PYTEST_ADDOPTS": "-k unexpected_selector", **(env or {})},
    )
    assert child.stdout, child.stderr
    return child.returncode, [json.loads(line) for line in child.stdout.splitlines()]


def events(rows, kind):
    return [row for row in rows if row["kind"] == kind]


def test_live_peer_responds_only_after_each_request_and_keeps_stdin_open(tmp_path):
    args, root = command(tmp_path, '''\
        from homeassistant.util.unit_conversion import AreaConverter

        def test_values():
            first = AreaConverter.convert(7, "m²", "m²")
            assert first == 31
            assert AreaConverter.convert(first, "m²", "m²") == 47
        ''')
    incoming = Queue()
    with subprocess.Popen(args, cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          text=True, encoding="utf-8") as child:
        def read_stdout():
            for line in child.stdout:
                incoming.put(line)
            incoming.put(None)

        Thread(target=read_stdout, daemon=True).start()
        seen = []
        try:
            while True:
                line = incoming.get(timeout=5)
                assert line is not None, "batch exited before writing end"
                event = json.loads(line)
                if event["kind"] == "call":
                    seen.append((event["op"], event["seq"], event["args"].get("value")))
                    answer = (CATALOG, {"ok": 31}, {"ok": 47})[event["seq"]]
                    child.stdin.write(json.dumps(reply(event["case_id"], event["seq"], answer))
                                      + "\n")
                    child.stdin.flush()
                if event["kind"] == "end":
                    assert event["status"] == 0
                    break
            assert child.wait(timeout=5) == 0
        finally:
            if child.poll() is None:
                child.kill()
    assert seen == [("units.catalog", 0, None), ("units.convert", 1, 7),
                    ("units.convert", 2, 31)]


def test_catalog_precedes_complete_inventory_and_calls_keep_case_phase_order(tmp_path):
    status, rows = run(tmp_path, '''\
        import pytest
        from homeassistant.const import UnitOfArea
        from homeassistant.util.unit_conversion import AreaConverter, BaseUnitConverter

        @pytest.fixture
        def converted():
            assert AreaConverter.convert(11, "m²", "m²") == 901
            yield
            assert AreaConverter.get_unit_ratio("m²", "km²") == 903

        @pytest.mark.parametrize("value", [2, 3], ids=["first", "second"])
        def test_values(value, converted):
            assert AreaConverter.convert(value, UnitOfArea.SQUARE_METERS,
                                         UnitOfArea.SQUARE_KILOMETERS) == 902

        def test_all_converters():
            assert issubclass(AreaConverter, BaseUnitConverter)
            assert AreaConverter.VALID_UNITS == {"m²", "km²"}
        ''', [reply(None, 0, CATALOG)] + [
            reply(f"{RUN}:{ordinal}", seq, {"ok": 900 + seq})
            for ordinal in (1, 2) for seq in (1, 2, 3)
        ])
    assert status == 0
    assert rows[0] == {"v": 1, "kind": "call", "run_id": RUN, "case_id": None,
                       "node_id": None, "seq": 0, "phase": "collection",
                       "op": "units.catalog", "args": {}}
    expected = [(f"{RUN}:1", f"{NODE}::test_values[first]"),
                (f"{RUN}:2", f"{NODE}::test_values[second]"),
                (f"{RUN}:3", f"{NODE}::test_all_converters")]
    timeline = []
    for case, node in expected:
        for seq, phase in enumerate(("setup", "call", "teardown"), 1):
            if node.endswith(("first]", "second]")):
                timeline.extend((kind, case, node, phase, seq) for kind in ("call", "trace"))
            timeline.append(("phase", case, node, phase, None))
    assert [(x["kind"], x.get("case_id"), x.get("node_id"), x.get("phase"), x.get("seq"))
            for x in rows] == [
        ("call", None, None, "collection", 0), ("inventory", None, None, None, None),
        *timeline, ("end", None, None, None, None),
    ]
    assert all(x["v"] == 1 and x["run_id"] == RUN for x in rows)
    assert rows[-1] == {"v": 1, "kind": "end", "run_id": RUN,
                        "status": 0, "imports": [], "errors": []}
    assert events(rows, "inventory") == [{
        "v": 1, "kind": "inventory", "run_id": RUN,
        "cases": [{"case_id": case, "node_id": node} for case, node in expected],
    }]
    phases = ("setup", "call", "teardown")
    assert [(x["case_id"], x["node_id"], x["phase"], x["outcome"], x["xfail"])
            for x in events(rows, "phase")] == [
        (case, node, phase, "passed", False) for case, node in expected for phase in phases
    ]
    assert [(x["case_id"], x["seq"], x["phase"], x["op"], x["args"])
            for x in events(rows, "call")[1:]] == [
        (case, seq, phase, op, {"converter": "AreaConverter", **args})
        for (case, _), value in zip(expected[:2], (2, 3), strict=True)
        for seq, phase, op, args in (
            (1, "setup", "units.convert", {"from": "m²", "to": "m²", "value": 11}),
            (2, "call", "units.convert", {"from": "m²", "to": "km²", "value": value}),
            (3, "teardown", "units.ratio", {"from": "m²", "to": "km²"}),
        )
    ]
    assert [x["result"] for x in events(rows, "trace") if x["case_id"] is not None] == [
        {"ok": 901}, {"ok": 902}, {"ok": 903}, {"ok": 901}, {"ok": 902}, {"ok": 903},
    ]


def test_factory_invocations_always_delegate_including_none_and_same_unit(tmp_path):
    case = f"{RUN}:1"
    status, rows = run(tmp_path, '''\
        import math
        import pytest
        from homeassistant.exceptions import HomeAssistantError
        from homeassistant.util.unit_conversion import AreaConverter

        def test_factories():
            convert = AreaConverter.converter_factory("m²", "m²")
            allow_none = AreaConverter.converter_factory_allow_none("m²", "m²")
            assert convert(2) == math.inf
            assert allow_none(None) == 17
            with pytest.raises(HomeAssistantError, match="original error"):
                convert("a")
        ''', [reply(None, 0, CATALOG), reply(case, 1, {"ok": {"$float": "Infinity"}}),
              reply(case, 2, {"ok": 17}),
              reply(case, 3, {"error": {"code": "HomeAssistantError", "detail": "original error"}})])
    assert status == 0
    assert [(x["op"], x["args"]["value"]) for x in events(rows, "call")[1:]] == [
        ("units.factory", 2), ("units.allow_none", None), ("units.factory", "a"),
    ]
    assert [x["result"] for x in events(rows, "trace") if x["case_id"] is not None] == [
        {"ok": {"$float": "Infinity"}}, {"ok": 17},
        {"error": {"code": "HomeAssistantError", "detail": "original error"}},
    ]


@pytest.mark.parametrize("response", [
    None,
    reply("foreign", 1, {"ok": 2}),
    reply(f"{RUN}:1", 1, {"ok": 2}, run_id="foreign"),
    reply(f"{RUN}:1", 2, {"ok": 2}),
], ids=["missing", "wrong-case", "wrong-run", "wrong-sequence"])
def test_caught_transport_failure_still_invalidates_run(tmp_path, response):
    responses = [reply(None, 0, CATALOG)] + ([response] if response else [])
    status, rows = run(tmp_path, '''\
        from homeassistant.util.unit_conversion import AreaConverter

        def test_catches_boundary_error():
            try:
                AreaConverter.convert(2, "m²", "m²")
            except Exception:
                pass
        ''', responses)
    assert status != 0
    assert rows[-1]["kind"] == "end" and rows[-1]["errors"]
    assert not [x for x in events(rows, "trace") if x["case_id"] is not None]


def test_caught_core_import_is_reported_even_when_test_passes(tmp_path):
    package = tmp_path / "suite/forbidden"
    package.mkdir(parents=True)
    canary = package / "core-ran"
    (package / "core.py").write_text(
        f"from pathlib import Path\nPath({str(canary)!r}).touch()\n",
        encoding="utf-8",
    )
    status, rows = run(tmp_path, '''\
        from importlib import import_module
        from pathlib import Path
        import homeassistant

        def test_catches_import():
            homeassistant.__path__.append(str(Path.cwd() / "forbidden"))
            try:
                import_module("homeassistant.core")
            except ModuleNotFoundError as error:
                assert error.name == "homeassistant.core"
            else:
                raise AssertionError("forbidden module loaded")
        ''', [reply(None, 0, CATALOG)])
    assert status != 0
    assert rows[-1]["kind"] == "end"
    assert rows[-1]["imports"] == ["homeassistant.core"]
    assert [row["outcome"] for row in events(rows, "phase") if row["phase"] == "call"] == ["passed"]
    assert not canary.exists()


def test_strict_ignores_unapproved_conftest(tmp_path):
    root = tmp_path / "suite"
    root.mkdir()
    canary = root / "conftest-ran"
    (root / "conftest.py").write_text(
        f"from pathlib import Path\nPath({str(canary)!r}).touch()\n",
        encoding="utf-8",
    )
    status, rows = run(tmp_path, "def test_isolated():\n    pass\n", [reply(None, 0, CATALOG)])
    assert status == 0 and not canary.exists()
    assert [row["outcome"] for row in events(rows, "phase")] == ["passed"] * 3


def test_strict_ignores_external_pytest_plugin_requests(tmp_path):
    status, rows = run(tmp_path, "def test_isolated():\n    pass\n", [reply(None, 0, CATALOG)],
                       env={"PYTEST_PLUGINS": "unapproved_plugin_canary_must_not_be_imported"})
    assert status == 0
    assert [row["outcome"] for row in events(rows, "phase")] == ["passed"] * 3


def test_missing_catalog_prevents_collection(tmp_path):
    status, rows = run(tmp_path, 'raise RuntimeError("must not collect")\n')
    assert status != 0
    assert [row["kind"] for row in rows] == ["call", "end"]
    assert rows[-1]["errors"]


def test_unchanged_assertion_line_and_xpass_are_distinct(tmp_path):
    status, rows = run(tmp_path, '''\
        import pytest
        from homeassistant.util.unit_conversion import AreaConverter

        def test_fault():
            assert AreaConverter.convert(2, "m²", "m²") == 2

        @pytest.mark.xfail
        def test_unexpected_pass():
            pass

        @pytest.mark.skip(reason="ordinary skip canary")
        def test_skipped():
            pass
        ''', [reply(None, 0, CATALOG), reply(f"{RUN}:1", 1, {"ok": 19})])
    assert status != 0
    fault, xpass = [row for row in events(rows, "phase") if row["phase"] == "call"]
    assert fault["failure"] == {"type": "AssertionError", "path": NODE, "line": 5}
    assert (fault["outcome"], fault["xfail"], xpass["outcome"], xpass["xfail"]) == (
        "failed", False, "passed", True,
    )
    skipped = [row for row in events(rows, "phase") if row["node_id"].endswith("::test_skipped")]
    assert [(row["phase"], row["outcome"], row["xfail"]) for row in skipped] == [
        ("setup", "skipped", False), ("teardown", "passed", False),
    ]


def test_stock_records_only_public_outputs_without_replacing_them(tmp_path):
    package = tmp_path / "suite/homeassistant/util"
    package.mkdir(parents=True)
    for directory in (package, package.parent):
        (directory / "__init__.py").touch()
    (package / "unit_conversion.py").write_text(dedent('''\
        class BaseUnitConverter:
            @classmethod
            def convert(cls, value, from_unit, to_unit):
                return cls.converter_factory(from_unit, to_unit)(value)

            @classmethod
            def converter_factory(cls, from_unit, to_unit):
                def convert(value):
                    if value == 0:
                        raise TypeError("stock example")
                    return value + 40
                return convert

            converter_factory_allow_none = converter_factory
            get_unit_ratio = converter_factory

        class AreaConverter(BaseUnitConverter):
            pass
        '''), encoding="utf-8")
    status, rows = run(tmp_path, '''\
        import pytest
        from homeassistant.util.unit_conversion import AreaConverter

        def test_stock():
            assert AreaConverter.convert(3, "m²", "km²") == 43
            fn = AreaConverter.converter_factory("m²", "km²")
            assert fn(2) == 42
            with pytest.raises(TypeError, match="stock example"):
                fn(0)
        ''', lane="stock", stock_redirect="active")
    assert status == 0
    assert not events(rows, "call")
    assert [(x["op"], x["result"]) for x in events(rows, "trace")] == [
        ("units.convert", {"ok": 43}),
        ("units.factory", {"ok": 42}),
        ("units.factory", {"error": {"code": "TypeError", "detail": "stock example"}}),
    ]


@pytest.mark.parametrize(("mode", "loader_calls"), [
    ("broken", []),
    ("wrong-identity", ["create_module", "exec_module"]),
])
def test_stock_rejects_a_broken_json_redirect_before_collection(tmp_path, mode, loader_calls):
    status, rows = run(tmp_path, '''\
        raise AssertionError("stock fixture must not be collected")
        ''', lane="stock", stock_redirect=mode)
    assert status == 1
    assert rows == [{"v": 1, "kind": "end", "run_id": RUN, "status": 1,
                     "imports": [], "errors": ["Upstream JSON redirect is not active"]}]
    assert (tmp_path / "orjson-loader.log").read_text(encoding="utf-8").splitlines() == loader_calls
