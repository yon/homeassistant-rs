"""Transport and Python views for the exported State tests."""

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


def exchange(request, **options):
    print(json.dumps({'request': request}), flush=True)
    line = sys.stdin.readline()
    if not line:
        raise ConnectionError("missing Rust endpoint")
    return json.loads(line, **options)


class State:
    def __init__(self, entity_id, state, attributes=None, *, last_changed=None,
                 last_updated=None, last_reported=None):
        self.context = SimpleNamespace(id=sys.argv[1], user_id=None)
        self.args = [entity_id, state, {} if attributes is None else attributes]
        self.times = [last_changed, last_updated, last_reported]
        self.cached = None

    def __getattr__(self, field):
        if field not in ('domain', 'object_id', 'name'):
            raise AttributeError(field)
        return exchange([field, *self.args])

    def as_dict(self):
        if self.cached is None:
            def clock(value):
                return [value.year, value.month, value.day, value.hour, value.minute,
                        value.second, value.microsecond]

            # Object identity and Python read-only views belong to the binding.
            self.cached = exchange([*self.args, *map(clock, self.times), self.context.id],
                                   object_hook=MappingProxyType)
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
            item.module.EntityStateAttribute = SimpleNamespace(FRIENDLY_NAME="friendly_name")
            item.module.ReadOnlyDict = MappingProxyType
            self.ids.append(item.nodeid)

    @pytest.hookimpl(hookwrapper=True)
    def pytest_runtest_call(self, item):
        # Observe the actual assertion input, even if the adapter repairs a field.
        def observe(frame, event, arg):
            if event != 'return':
                return
            if frame.f_code is State.__getattr__.__code__ and frame.f_back.f_code is item.obj.__code__:
                self.presented = arg
            if frame.f_code is item.obj.__code__ and 'as_dict_1' in frame.f_locals:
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
    if len(sys.argv) != 4 or sys.argv[2] != "--rust-stdio":
        sys.exit('missing Rust binding before collection')
    guard = CoreImportGuard()
    sys.meta_path.insert(0, guard)
    recorder = Recorder()
    status = pytest.main(['-s', '-p', 'no:terminal', '-p', 'no:cacheprovider',
                          '--assert=plain', sys.argv[3]], plugins=[recorder])
    print(json.dumps({'ids': recorder.ids, 'phases': recorder.phases, 'presented': recorder.presented,
                      'failure': recorder.failure, 'python': sys.version.split()[0],
                      'imports': guard.attempts}))
    sys.exit(1 if guard.attempts else status)
