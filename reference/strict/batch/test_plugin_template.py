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


def execute(tmp_path, source, result=None, *, trusted_fixture=False, binding_source=FIXTURE_BINDING):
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
        for path in (DRIVER, DRIVER.with_name("unit_conversion.py"),
                     DRIVER.with_name("template_binding.py")):
            (scratch / path.name).write_bytes(path.read_bytes())
        if binding_source is not None:
            (scratch / "template_binding.py").write_text(dedent(binding_source), encoding="utf-8")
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
    results = () if result is None else result if isinstance(result, tuple) else (result,)
    replies = "".join(
        json.dumps({"v": 1, "kind": "reply", "run_id": RUN, "case_id": f"{RUN}:1", "seq": seq,
                    "result": payload}) + "\n"
        for seq, payload in enumerate(results, 1)
    )
    child = subprocess.run(args, cwd=root, input=replies, text=True, capture_output=True,
                           timeout=12, check=False)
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


LOGGER = "homeassistant.components.template"
DIAGNOSTICS = ("first invalid value", "second invalid value")
REPLIES = tuple({"ok": {"result": {"kind": "null"}, "diagnostic": message}}
                for message in DIAGNOSTICS)


def assert_template_call_evidence(rows):
    assert [row["outcome"] for row in rows if row["kind"] == "phase"] == ["passed"] * 3
    assert [(row["seq"], row["result"]) for row in rows if row["kind"] == "trace"] == [
        (1, REPLIES[0]), (2, REPLIES[1]),
    ]
    assert rows[-1]["kind"] == "end"


@pytest.mark.parametrize("extra", [
    None, "argument-prep", "late-observation", "non-propagating", "between", "after",
])
def test_template_evidence_covers_the_whole_pytest_call(tmp_path, extra):
    # Use the real presenter and its scoped handler. Only the relay replies are scripted.
    fixture = ", caplog" if extra == "non-propagating" else ""
    status, rows = execute(tmp_path, f"""\
        import logging

        import pytest
        import template_binding as binding
        from homeassistant.components.template.validators import entity_config_identifier
        from homeassistant.const import Platform

        extra = {extra!r}
        logger = logging.getLogger("fixture.template.noise")
        if extra == "non-propagating":
            # Pytest 9.2 attaches its capture before the call to this logger too.
            logger.propagate = False

        @pytest.fixture(autouse=True)
        def outside_call():
            logger.warning("setup, outside the call phase")
            yield
            logger.warning("teardown, outside the call phase")

        def warn_before(function):
            def injected(*args, **kwargs):
                logger.warning("unexpected call record")
                return function(*args, **kwargs)
            return injected

        async def test_case(monkeypatch{fixture}):
            if extra == "argument-prep":
                monkeypatch.setattr(binding, "_identifier", warn_before(binding._identifier))
            elif extra == "late-observation":
                monkeypatch.setattr(binding, "_observe_value", warn_before(binding._observe_value))
            elif extra == "non-propagating":
                monkeypatch.setattr(binding._LOG, "error", warn_before(binding._LOG.error))
            assert entity_config_identifier(Platform.SENSOR, {{}}) is None
            if extra == "between":
                logger.warning("unexpected call record")
            assert entity_config_identifier(Platform.SENSOR, {{}}) is None
            if extra == "after":
                logger.warning("unexpected call record")
            if extra == "non-propagating":
                assert [(r.name, r.levelno, r.getMessage()) for r in caplog.records] == [
                    (logger.name, logging.WARNING, "unexpected call record"),
                    ({LOGGER!r}, logging.ERROR, {DIAGNOSTICS[0]!r}),
                    (logger.name, logging.WARNING, "unexpected call record"),
                    ({LOGGER!r}, logging.ERROR, {DIAGNOSTICS[1]!r}),
                ]
        """, REPLIES, trusted_fixture=True, binding_source=None)
    assert_template_call_evidence(rows)
    if extra is None:
        assert status == 0 and not rows[-1]["errors"], rows
    else:
        assert status != 0 and rows[-1]["errors"], rows


@pytest.mark.parametrize("difference", ["source", "severity", "message", "order", "missing"])
def test_template_evidence_requires_exact_ordered_diagnostic_records(tmp_path, difference):
    # Script what was logged independently of the two unchanged diagnostic receipts.
    # This isolates the phase check, which must also reject same-count mismatches.
    status, rows = execute(tmp_path, f"""\
        import logging

        import template_binding as binding
        from homeassistant.components.template.validators import entity_config_identifier
        from homeassistant.const import Platform

        def test_case(monkeypatch):
            monkeypatch.setattr(binding, "_present", lambda reply: binding.Presented(None, reply))
            difference = {difference!r}
            records = [({LOGGER!r}, logging.ERROR, message) for message in {DIAGNOSTICS!r}]
            name, level, message = records[0]
            if difference == "order":
                records.reverse()
            elif difference == "missing":
                records.pop()
            elif difference == "source":
                records[0] = ("fixture.template.noise", level, message)
            elif difference == "severity":
                records[0] = (name, logging.WARNING, message)
            elif difference == "message":
                records[0] = (name, level, "substituted diagnostic")
            for index in range(2):
                if index < len(records):
                    name, level, message = records[index]
                    logging.getLogger(name).log(level, "%s", message)
                assert entity_config_identifier(Platform.SENSOR, {{}}) is None
        """, REPLIES, trusted_fixture=True, binding_source=None)
    assert_template_call_evidence(rows)
    assert status != 0 and rows[-1]["errors"], rows
