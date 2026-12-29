"""Check the shared driver's template routing without supplying template policy."""

import hashlib
import json
import subprocess
import sys
from pathlib import Path
from textwrap import dedent

import pytest

DRIVER = Path(__file__).with_name("plugin.py")
TARGET = "tests/components/template/test_validators.py"
RUN = "template-driver-test"
FIXTURE_BINDING = '''\
    from contextlib import nullcontext
    from types import ModuleType, SimpleNamespace
    import pytest

    class BindingError(ValueError):
        pass

    def build_strict_binding(call, *, invalidate):
        def invoke(mode):
            if mode == "input-error":
                error = BindingError("request cannot be represented")
                invalidate(error)
                raise error

            def present(result):
                if mode == "present-error":
                    raise BindingError("cannot present outcome")
                assert result == {"ok": {"result": {"kind": "int", "value": "27"},
                                         "diagnostic": None}}
                return SimpleNamespace(value=27, result={"ok": {"presented": 27}})

            return call("template.validate", {"op": "identifier", "nested": [mode, None]},
                        present)

        @pytest.fixture
        def hass():
            return invoke

        fixtures = ModuleType("approved_template_fixtures")
        fixtures.hass = hass
        return SimpleNamespace(modules={}, fixtures=fixtures)

    def instrument_stock(observe):
        return nullcontext()
'''


def execute(tmp_path, source, result=None, *, trusted_fixture=False):
    root = tmp_path / "suite"
    target = root / TARGET
    target.parent.mkdir(parents=True)
    target.write_text(dedent(source), encoding="utf-8")
    args = [sys.executable, "-IB"]
    if trusted_fixture:
        # The harness explicitly authorizes synthetic bytes in a disposable driver process.
        # The shipped CLI has no alternate digest flag or environment override.
        scratch = tmp_path / "driver"
        scratch.mkdir()
        for path in (DRIVER, DRIVER.with_name("unit_conversion.py")):
            (scratch / path.name).write_bytes(path.read_bytes())
        (scratch / "template_binding.py").write_text(dedent(FIXTURE_BINDING), encoding="utf-8")
        digest = hashlib.sha256(target.read_bytes()).hexdigest()
        setup = (
            f"import sys; sys.path.insert(0, {str(scratch)!r}); import plugin; "
            f"plugin.APPROVED_SOURCES = {{**getattr(plugin, 'APPROVED_SOURCES', {{}}), "
            f"{TARGET!r}: {digest!r}}}; sys.exit(plugin.main())"
        )
        args += ["-c", setup]
    else:
        args.append(str(DRIVER))
    args += ["--lane", "strict", "--root", str(root), "--run-id", RUN, "--", TARGET]
    reply = {"v": 1, "kind": "reply", "run_id": RUN, "case_id": f"{RUN}:1", "seq": 1,
             "result": result}
    child = subprocess.run(args, cwd=root, input=json.dumps(reply) + "\n" if result is not None else "",
                           text=True, capture_output=True, timeout=12, check=False)
    assert child.stdout, child.stderr
    return child.returncode, [json.loads(line) for line in child.stdout.splitlines()]


def test_modified_approved_path_fails_before_the_source_executes(tmp_path):
    source = f"from pathlib import Path\nPath({str(tmp_path / 'executed')!r}).touch()\n"
    status, rows = execute(tmp_path, source)
    assert status != 0 and not (tmp_path / "executed").exists()
    assert [row["kind"] for row in rows] == ["end"]
    assert "digest" in rows[-1]["errors"][0]


def test_template_runs_implicit_async_and_records_the_presented_result(tmp_path):
    status, rows = execute(tmp_path, """\
        async def test_case(hass):
            assert hass("good") == 27
        """, {"ok": {"result": {"kind": "int", "value": "27"}, "diagnostic": None}},
        trusted_fixture=True)
    assert status == 0, rows
    assert [row["kind"] for row in rows] == ["inventory", "phase", "call", "trace", "phase",
                                             "phase", "end"]
    assert rows[2]["op"] == "template.validate"
    assert rows[2]["args"] == {"op": "identifier", "nested": ["good", None]}
    assert rows[2]["node_id"] == f"{TARGET}::test_case"
    assert rows[3]["result"] == {"ok": {"presented": 27}}


@pytest.mark.parametrize(("mode", "peer_result", "message"), [
    ("input-error", None, "request cannot be represented"),
    ("peer-error", {"error": {"code": "BindingError", "detail": "peer refuses"}}, "peer refuses"),
    ("present-error", {"ok": {}}, "cannot present outcome"),
])
def test_caught_template_binding_errors_invalidate_the_run(tmp_path, mode, peer_result, message):
    status, rows = execute(tmp_path, f"""\
        def test_case(hass):
            try:
                hass({mode!r})
            except Exception:
                pass
        """, peer_result, trusted_fixture=True)
    assert status != 0
    assert rows[-1]["kind"] == "end"
    assert any(message in error for error in rows[-1]["errors"])
    assert not any(row["kind"] == "trace" for row in rows)
    assert [row["outcome"] for row in rows if row.get("phase") == "call"
            and row["kind"] == "phase"] == ["passed"]
