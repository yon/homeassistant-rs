"""Fixtures for one exported HA assertion. Only the Rust process serializes state."""

import json
import sys
from datetime import datetime
from importlib.metadata import distributions
from importlib.util import find_spec
from types import MappingProxyType, SimpleNamespace

import pytest


class CoreImportGuard:
    """Remember attempts even when a helper catches the import error."""

    def __init__(self):
        self.attempts = []

    def find_spec(self, fullname, path=None, target=None):
        if fullname.partition('.')[0] == 'homeassistant':
            self.attempts.append(fullname)
            raise ModuleNotFoundError("Python Core is unavailable", name=fullname)
        return None


class State:
    def __init__(self, entity_id, state, attributes, *, last_changed, last_updated, last_reported):
        self.context = SimpleNamespace(id=sys.argv[1], user_id=None)
        self.args = [entity_id, state, attributes, last_changed, last_updated, last_reported]
        self.cached = None

    def as_dict(self):
        if self.cached is None:
            def clock(value):
                return [value.year, value.month, value.day, value.hour, value.minute,
                        value.second, value.microsecond]

            print(json.dumps({'request': [*self.args, self.context.id]}, default=clock), flush=True)
            line = sys.stdin.readline()
            if not line:
                raise ConnectionError("missing Rust endpoint")
            # Object identity and Python read-only views belong to the binding.
            self.cached = json.loads(line, object_hook=MappingProxyType)
        return self.cached


class Recorder:
    def __init__(self):
        self.ids = []
        self.phases = []
        self.presented = None
        self.failure = None

    def pytest_collection_finish(self, session):
        for item in session.items:
            item.module.datetime = datetime
            item.module.ha = SimpleNamespace(State=State)
            item.module.ReadOnlyDict = MappingProxyType
            self.ids.append(item.nodeid)

    @pytest.hookimpl(hookwrapper=True)
    def pytest_runtest_call(self, item):
        # Observe the actual assertion input, even if the adapter repairs a field.
        def observe(frame, event, arg):
            if frame.f_code is item.obj.__code__ and event == 'return':
                self.presented = json.loads(json.dumps(frame.f_locals.get('as_dict_1'), default=dict))

        sys.setprofile(observe)
        try:
            outcome = yield
        finally:
            sys.setprofile(None)
        if outcome.excinfo:
            typ, _, tb = outcome.excinfo
            while tb.tb_next:
                tb = tb.tb_next
            self.failure = [typ.__name__, tb.tb_frame.f_code.co_name, tb.tb_lineno]

    def pytest_runtest_logreport(self, report):
        self.phases.append([report.nodeid, report.when, report.outcome, hasattr(report, 'wasxfail')])


if __name__ == '__main__':
    allowed = {'pip', 'pytest', 'pluggy', 'pygments', 'packaging', 'iniconfig'}
    if find_spec('homeassistant') or {d.name.lower() for d in distributions()} - allowed:
        sys.exit('unexpected Python dependency')
    if sys.argv[2:] != ["--rust-stdio"]:
        sys.exit('missing Rust binding before collection')
    guard = CoreImportGuard()
    sys.meta_path.insert(0, guard)
    recorder = Recorder()
    status = pytest.main(['-s', '-p', 'no:terminal', '-p', 'no:cacheprovider',
                          '--assert=plain', 'tests/test_core.py::test_state_as_dict'], plugins=[recorder])
    print(json.dumps({'ids': recorder.ids, 'phases': recorder.phases, 'presented': recorder.presented,
                      'failure': recorder.failure, 'python': sys.version.split()[0],
                      'imports': guard.attempts}))
    sys.exit(1 if guard.attempts else status)
