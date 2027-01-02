import { strict as assert } from 'node:assert';
import { spawn, spawnSync } from 'node:child_process';
import type { Readable } from 'node:stream';
import { conditionsTarget } from './conditions-cohort';
import { selectExecutableSuite, suiteInfo } from './suites';
import type { Launch, RelayPlan } from './relay';

const isolated = ['run', '--pull=never', '--rm', '--network=none', '--read-only', '--cap-drop=ALL',
  '--security-opt=no-new-privileges', '--pids-limit=32', '--memory=256m', '--tmpfs=/tmp:rw,noexec,size=8m'];
const lineLimit = 1024 * 1024;
const streamLimit = 32 * lineLimit;
const caughtCoreImport = (name: string) => `
import importlib, pytest, runpy
name = ${JSON.stringify(name)}
main = pytest.main
def attempt(*args, **kwargs):
    try:
        importlib.import_module(name)
    except ModuleNotFoundError as error:
        if error.name != name:
            raise
        return main(*args, **kwargs)
    raise AssertionError("Python Core was importable")
pytest.main = attempt
runpy.run_path("/trusted/plugin.py", run_name="__main__")
`;

const caughtBindingError = `
import pytest, runpy, sys
from types import SimpleNamespace
main = pytest.main
def attempt(*args, **kwargs):
    driver = kwargs["plugins"][0]
    if driver.node == "tests/util/test_scaling.py":
        validate = sys.modules["homeassistant.util.percentage"].states_in_range
        value, expected = (object(), 0), "invalid scaling input number"
    elif driver.node == "tests/util/test_unit_system.py":
        validate = sys.modules["homeassistant.util.unit_system"].get_unit_system
        value, expected = object(), "unrepresentable unit system label: object"
    elif driver.node == ${JSON.stringify(conditionsTarget)}:
        validate = sys.modules["homeassistant.helpers.config_validation"].CONDITIONS_SCHEMA
        value, expected = object(), "unrepresentable condition value: object"
    else:
        validators = sys.modules["homeassistant.components.template.validators"]
        validate = validators.string(SimpleNamespace(entity_id="test.test"), "state")
        value, expected = object(), "unsupported template input: object"
    try:
        validate(value)
    except driver.binding.BindingError as error:
        if str(error) != expected:
            raise
        return main(*args, **kwargs)
    raise AssertionError("Batch binding accepted an unsupported value")
pytest.main = attempt
runpy.run_path("/trusted/plugin.py", run_name="__main__")
`;

export type Control = 'caught-core' | 'caught-binding';

async function* lines(stream: Readable) {
  const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
  let partial = Buffer.alloc(0);
  let total = 0;
  for await (const chunk of stream) {
    assert(Buffer.isBuffer(chunk), 'Expected bytes from lane');
    total += chunk.length;
    assert(total <= streamLimit, 'Batch stdout limit exceeded');
    const data = Buffer.concat([partial, chunk]);
    let start = 0;
    for (let end = data.indexOf(10); end !== -1; end = data.indexOf(10, start)) {
      assert(end - start < lineLimit, 'Batch JSONL record exceeds size limit');
      yield decoder.decode(data.subarray(start, end));
      start = end + 1;
    }
    partial = data.subarray(start);
    assert(partial.length < lineLimit, 'Batch JSONL record exceeds size limit');
  }
  assert(partial.length === 0, 'Lane EOF: incomplete JSONL record');
}

export function launchContainers(plan: RelayPlan, control?: Control): Launch {
  const { target, coreProbe } = suiteInfo(selectExecutableSuite(plan.suite ?? 'units'));
  return (role, image) => {
    const name = role === 'pytest' ? `batch-pytest-${plan.runId}` : `batch-rust-${plan.rustInstance}`;
    const args = role === 'pytest' ? ['--lane', 'strict', '--run-id', plan.runId, '--root', '/case', '--', target] : [];
    const entry = role === 'pytest' && control
      ? ['--entrypoint', '/env/bin/python', image, '-IB', '-c', control === 'caught-core' ? caughtCoreImport(coreProbe) : caughtBindingError] : [image];
    const child = spawn('docker', [...isolated, '--name', name, '-i', ...entry, ...args], { stdio: ['pipe', 'pipe', 'inherit'] });
    // A failing client may close stdin before the current write completes.
    let inputError: Error | undefined;
    child.stdin.on('error', (error) => { inputError = error; });
    const exited = new Promise<number>((resolve, reject) => {
      child.once('error', reject);
      child.once('close', (code, signal) => {
        if (code === null) reject(new Error(`${role} terminated by ${signal}`));
        else resolve(code);
      });
    });
    // The relay also waits for the stdout boundary before inspecting exit.
    void exited.catch(() => {});
    return {
      lines: lines(child.stdout),
      write(line) {
        return new Promise<void>((resolve, reject) => {
          if (inputError) reject(inputError);
          else child.stdin.write(`${line}\n`, (error) => { if (error) reject(error); else resolve(); });
        });
      },
      closeInput: () => { child.stdin.end(); },
      async stop() {
        child.kill();
        spawnSync('docker', ['rm', '-f', name], { stdio: 'ignore', timeout: 5_000 });
      },
      exited,
    };
  };
}
