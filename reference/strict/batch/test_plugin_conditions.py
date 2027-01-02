"""Exercise condition enrollment and receipts through the shared batch plugin."""

import hashlib
import json
import subprocess
import sys
from contextlib import ExitStack
from io import BytesIO, StringIO
from itertools import groupby
from pathlib import Path
from shutil import copyfile
from textwrap import dedent
from types import ModuleType, SimpleNamespace

import condition_binding
import plugin
import probatio
import pytest

HERE = Path(__file__).resolve().parent
RUN = "conditions-plugin-test"
CV = "homeassistant.helpers.config_validation"
TEMPLATE = "homeassistant.helpers.template"
TEMPLATE_CASE = "test_condition_shorthand[single]"


@pytest.fixture(scope="module")
def selection():
    # The reviewed TypeScript export is the only source of inventory and credit labels.
    result = subprocess.run(
        ["bun", "-e", 'import {conditionsCohort, conditionsTarget} from "./conditions-cohort.ts"; '
         'console.log(JSON.stringify({target: conditionsTarget, cohort: conditionsCohort}));'],
        cwd=HERE, check=True, capture_output=True, text=True, timeout=10,
    )
    return json.loads(result.stdout)


def rows(wire):
    return [json.loads(line) for line in wire.getvalue().splitlines()]


@pytest.fixture
def stage(tmp_path, selection, monkeypatch):
    for name in ("plugin.py", "condition_binding.py"):
        copyfile(HERE / name, tmp_path / name)
    (tmp_path / "conditions-plan.json").write_text(
        json.dumps({"cohort": selection["cohort"]}), encoding="utf-8",
    )
    monkeypatch.setattr(plugin, "__file__", str(tmp_path / "plugin.py"))
    return tmp_path


def items_for(root, selection):
    return [SimpleNamespace(nodeid=row["nodeId"], path=root / selection["target"])
            for row in selection["cohort"]]


@pytest.mark.parametrize("lane", ["strict", "stock"])
def test_condition_inventory_keeps_original_ordinals_when_enrolling(stage, selection, lane):
    original = items_for(stage, selection)
    selected = [item for item, row in zip(original, selection["cohort"], strict=True)
                if row["credit"] == "behavior"]
    assert (len(original), len(selected)) == (550, 175)
    session = SimpleNamespace(items=original.copy())
    with ExitStack() as scope:
        batch = plugin.Batch(lane, RUN, stage, StringIO(), selection["target"], scope)
        batch.pytest_collection_finish(session)
    assert rows(batch.wire) == [{
        "v": 1, "kind": "inventory", "run_id": RUN,
        "cases": [{"case_id": f"{RUN}:{index}", "node_id": item.nodeid}
                  for index, item in enumerate(original, 1)],
    }]
    assert session.items == selected


@pytest.mark.parametrize("fault", ["outside-missing", "outside-reordered", "same-count-duplicate"])
def test_condition_collection_rejects_drift_even_outside_enrollment(stage, selection, fault):
    items = items_for(stage, selection)
    first, second, *_ = [i for i, row in enumerate(selection["cohort"])
                         if row["credit"] == "outside"]
    if fault == "outside-missing":
        items.pop(first)
    elif fault == "outside-reordered":
        items[first], items[second] = items[second], items[first]
    else:
        items[first] = items[second]
    with ExitStack() as scope:
        batch = plugin.Batch("strict", RUN, stage, StringIO(), selection["target"], scope)
        with pytest.raises(plugin.BoundaryError, match="inventory|collection"):
            batch.pytest_collection_finish(SimpleNamespace(items=items))


def reply(case_id, seq, result):
    return {"v": 1, "kind": "reply", "run_id": RUN, "case_id": case_id,
            "seq": seq, "result": result}


def remove_condition_shells(modules_before):
    for name in sys.modules.keys() - modules_before:
        if name == "homeassistant" or name.startswith("homeassistant."):
            del sys.modules[name]


@pytest.mark.parametrize("lane", ["strict", "stock"])
def test_condition_validation_receipt_exists_when_caller_catches_original_error(
    stage, selection, monkeypatch, lane,
):
    # Reduced from the pinned or-invalid_children-condition case: two errors with
    # different index, path, message and code (including an explicit null).
    original = {"or": [{"condition": "template", "value_template": "{{ bad"},
                       {"condition": "state", "entity_id": "light.a"}]}
    diagnostics = [
        {"path": ["or", 0, "value_template"], "message": "invalid template", "code": None},
        {"path": ["or", 1, "state"], "message": "required key not provided", "code": "required"},
    ]
    error = probatio.MultipleInvalid([
        probatio.Invalid(item["message"], path=item["path"], code=item["code"])
        for item in diagnostics
    ])
    result = {"error": {"code": "ValidationError", "errors": diagnostics}}
    node = next(item for item in items_for(stage, selection)
                if item.nodeid.endswith("[or-invalid_children-condition]"))
    ordinal = next(i for i, entry in enumerate(selection["cohort"], 1)
                   if entry["nodeId"] == node.nodeid)
    case_id = f"{RUN}:{ordinal}"
    modules_before = set(sys.modules)
    with ExitStack() as scope:
        batch = plugin.Batch(lane, RUN, stage, StringIO(), selection["target"], scope)
        batch.binding = condition_binding
        batch.pytest_collection_finish(SimpleNamespace(items=items_for(stage, selection)))
        if lane == "strict":
            encoded = (json.dumps(reply(case_id, 1, result)) + "\n").encode()
            monkeypatch.setattr(sys, "stdin", SimpleNamespace(buffer=BytesIO(encoded)))
            scope.callback(remove_condition_shells, modules_before)
            batch.bootstrap()
        else:
            def validate(value):
                assert value is original
                raise error

            cv = ModuleType(CV)
            for name in ("CONDITION_SCHEMA", "CONDITIONS_SCHEMA", "CONDITION_ACTION_SCHEMA", "SCRIPT_SCHEMA"):
                setattr(cv, name, validate)
            template = ModuleType(TEMPLATE)
            template.Template = type("Template", (), {})
            monkeypatch.setitem(sys.modules, CV, cv)
            monkeypatch.setitem(sys.modules, TEMPLATE, template)
            batch.pytest_sessionstart(None)

        with batch.phase(node, "call"), pytest.raises(probatio.MultipleInvalid) as caught:
            try:
                sys.modules[CV].CONDITION_SCHEMA(original)
            except probatio.MultipleInvalid:
                observed = rows(batch.wire)
                assert [row["kind"] for row in observed] == (
                    ["inventory", "call", "trace"] if lane == "strict" else ["inventory", "trace"]
                )
                assert observed[-1] == {
                    "v": 1, "run_id": RUN, "kind": "trace", "case_id": case_id,
                    "node_id": node.nodeid, "phase": "call", "seq": 1,
                    "op": "condition.normalize", "args": {"schema": "condition", "input": original},
                    "result": result,
                }
                raise
        assert [{"path": item.path, "message": item.error_message, "code": item.code}
                for item in caught.value.errors] == diagnostics
        if lane == "stock":
            assert caught.value is error
        assert not batch.errors
    if lane == "stock":
        assert cv.CONDITION_SCHEMA is validate


def synthetic_collection(cohort):
    # Keep one runnable witness. Generate the other names from the export so the
    # real pytest collector sees the complete inventory without Core or a saved receipt.
    suffixes = [row["nodeId"].split("::", 1)[1] for row in cohort]
    for name, group in groupby(suffixes, lambda suffix: suffix.partition("[")[0]):
        cases = list(group)
        if cases == [name]:
            yield f"def {name}(): pass"
        else:
            ids = [case[len(name) + 1:-1] for case in cases]
            yield f'@pytest.mark.parametrize("index", range({len(ids)}), ids={ids!r})'
            if TEMPLATE_CASE in cases:
                yield f"def {name}(index, hass):\n    if index == {cases.index(TEMPLATE_CASE)}: exercise(hass)"
            else:
                yield f"def {name}(index): pass"


@pytest.mark.parametrize(("action", "bad_reply", "reason"), [
    ('cv.CONDITIONS_SCHEMA(["{{ true }}"])', {"ok": {"value": [], "templates": []}},
     "foreign or malformed Rust reply"),
    ('cv.CONDITIONS_SCHEMA(["{{ true }}"])', {"ok": {"value": [], "templates": [{}]}},
     "template"),
    ('cv.url("https://example.invalid")', None, "outside this enrollment"),
    ('hass.states.get("light.a")', None, "states"),
], ids=["transport", "presenter", "collection-shell", "fixture-behavior"])
def test_condition_boundary_failure_is_sticky_after_caught_error_and_success(
    stage, selection, action, bad_reply, reason,
):
    root = stage / "suite"
    target = root / selection["target"]
    target.parent.mkdir(parents=True)
    source = dedent(f'''\
        import pytest
        from homeassistant.helpers import config_validation as cv

        def exercise(hass):
            with pytest.raises(Exception):
                {action}
            value = cv.CONDITIONS_SCHEMA(["{{{{ true }}}}"])
            assert value[0]["value_template"].template == "{{{{ true }}}}"
        ''')
    target.write_text(source + "\n".join(synthetic_collection(selection["cohort"])), encoding="utf-8")
    digest = hashlib.sha256(target.read_bytes()).hexdigest()
    launcher = (
        f"import sys; sys.path.insert(0, {str(stage)!r}); import plugin; "
        f"plugin.APPROVED_SOURCES = {{**plugin.APPROVED_SOURCES, {selection['target']!r}: {digest!r}}}; "
        "sys.exit(plugin.main())"
    )
    case = next(f"{RUN}:{i}" for i, row in enumerate(selection["cohort"], 1)
                if row["nodeId"].endswith(f"::{TEMPLATE_CASE}"))
    ok = {"ok": {"value": [{"condition": "template", "value_template": "{{ true }}"}],
                 "templates": [{"path": [0, "value_template"], "source": "{{ true }}"}]}}
    good_seq = 1 if bad_reply is None else 2
    calls = [] if bad_reply is None else [reply(case, 99 if "foreign" in reason else 1, bad_reply)]
    child = subprocess.run(
        [sys.executable, "-IB", "-c", launcher, "--lane", "strict", "--run-id", RUN,
         "--root", str(root), "--", selection["target"]],
        input="".join(json.dumps(row) + "\n" for row in [*calls, reply(case, good_seq, ok)]),
        cwd=root, capture_output=True, text=True, check=False, timeout=12,
    )
    assert child.stdout, child.stderr
    observations = [json.loads(line) for line in child.stdout.splitlines()]
    phases = [row for row in observations if row["kind"] == "phase" and row["case_id"] == case]
    assert [(row["phase"], row["outcome"]) for row in phases] == [
        (phase, "passed") for phase in ("setup", "call", "teardown")
    ], observations[-1]
    assert [(row["case_id"], row["seq"], row["result"])
            for row in observations if row["kind"] == "trace"] == [(case, good_seq, ok)]
    end = observations[-1]
    assert end["kind"] == "end" and end["status"] == child.returncode != 0
    assert not end["imports"] and any(reason in entry for entry in end["errors"]), end
