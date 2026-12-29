import { strict as assert } from 'node:assert';
import { mkdtempSync, realpathSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import pin from './manifest.json';
import { properties } from './strict/properties';

const read = (path: string) => readFileSync(path, 'utf8');
const hash = (text: string) => new Bun.CryptoHasher('sha256').update(text).digest('hex');
function publish(path: string, text: string) {
  const temp = path + '.' + process.pid + '.tmp';
  writeFileSync(temp, text, { flag: 'wx' });
  renameSync(temp, path);
}
const upstream = 'https://github.com/home-assistant/core.git';

// The bundled test plugin depends on Core. Install both from the same commit,
// never from the package index. Resolve only their external requirements.
function inputs(src: string) {
  const project = Bun.TOML.parse(read(`${src}/pyproject.toml`));
  const plugin = Bun.TOML.parse(read(`${src}/packages/pytest-homeassistant/pyproject.toml`));
  const ui = JSON.parse(read(`${src}/homeassistant/components/frontend/manifest.json`));
  const frontend = ui.requirements.find((s: string) => s.startsWith('home-assistant-frontend=='))?.split('==')[1];
  const unordered = read(`${src}/requirements_test.txt`).match(/^pytest-unordered==\S+$/m)?.[0];
  assert(frontend && unordered, 'Missing upstream test or frontend pin');
  const deps = [...project['build-system'].requires, ...project.project.dependencies,
    ...plugin.project.dependencies.filter((d: string) => d !== 'homeassistant'),
    unordered, `home-assistant-frontend==${frontend}`];
  return { core: project.project.version, frontend, deps };
}

export function verifyReport(xml: string, node: string) {
  const [file, name] = node.split('::');
  const child = (parent: Record<string, unknown>, tag: string) => {
    assert.deepEqual(Object.keys(parent).filter(key => !key.startsWith("@")), [tag]);
    const value = parent[tag];
    assert(value && typeof value === "object" && !Array.isArray(value));
    return value as Record<string, unknown>;
  };
  const root = child(Bun.XML.parse(xml), "testsuites");
  const suite = child(root, "testsuite");
  assert.equal(suite['@tests'], '1', 'Expected exactly one test');
  for (const count of ['@skipped', '@errors', '@failures']) assert.equal(suite[count], '0');
  const result = child(suite, 'testcase');
  assert.equal(result['@classname'], file.replace(/\.py$/, '').replaceAll('/', '.'));
  assert.equal(result['@name'], name);
  assert(Object.keys(result).every(key => key.startsWith('@')), 'Unexpected test outcome');
}

export function runCase(stock: (...args: string[]) => string, report: string, node: string) {
  // JUnit represents a non-strict XPASS as an ordinary pass. Capture pytest's call reports too.
  const calls = report + '.calls.json';
  console.log(stock('-c', `
import json, pytest, sys

calls = []
class Recorder:
    def pytest_runtest_logreport(self, report):
        if report.when == 'call':
            calls.append([report.nodeid, report.outcome, hasattr(report, 'wasxfail')])

status = pytest.main(sys.argv[2:], plugins=[Recorder()])
with open(sys.argv[1], 'w') as output:
    json.dump(calls, output)
sys.exit(status)
`, calls, '-q', `--junitxml=${report}`, node));
  assert.deepEqual(JSON.parse(read(calls)), [[node, 'passed', false]], 'Expected one ordinary pytest pass, no XFAIL or XPASS');
  verifyReport(read(report), node);
}

export function runStockCases(stock: (...args: string[]) => string, dir: string, candidate?: string) {
  runCase(stock, join(dir, 'result.xml'), pin.test);
  if (candidate) return { test: pin.test };
  const passed = properties.map(({ id }, index) => {
    runCase(stock, join(dir, `property-${index}.xml`), id);
    return id;
  });
  return { test: pin.test, properties: passed };
}

function check(dir: string, candidate?: string) {
  const commit = candidate ?? pin.commit;
  assert.match(commit, /^[0-9a-f]{40}$/);
  const src = join(dir, 'core');
  const python = join(dir, 'venv/bin/python');
  const lockFile = join(dir, 'requirements.lock');
  const env = { HOME: dir, TMPDIR: dir, PATH: process.env.PATH, GIT_TERMINAL_PROMPT: '0' };
  function run(cmd: string[], cwd = dir, vars: Record<string, string | undefined> = env) {
    const result = Bun.spawnSync(cmd, { cwd, env: vars, stderr: 'inherit' });
    if (result.exitCode !== 0 || result.signalCode) {
      console.error(result.stdout.toString());
      throw Error(`Failed: ${cmd.slice(0, 3).join(' ')}`);
    }
    return result.stdout.toString().trim();
  }
  const uv = (...args: string[]) => run(['uv', '--no-config', ...args]);
  assert.equal(uv('--version').split(' ')[1], pin.uv, 'Wrong uv version');
  if (!candidate) {
    const lock = read(join(import.meta.dir, 'requirements.lock'));
    assert.equal(hash(lock), pin.lockSha256, 'Changed dependency lock');
    writeFileSync(lockFile, lock);
  }
  run(['git', 'init', '-q', src]);
  const git = (...args: string[]) => run(['git', ...args], src);
  git('fetch', '-q', '--depth=1', '--no-tags', upstream, candidate ?? `refs/tags/${pin.core}`);
  assert.equal(git('rev-parse', 'FETCH_HEAD^{commit}'), commit, 'Unexpected upstream commit');
  git('checkout', '-q', '--detach', commit);
  const { core, frontend, deps } = inputs(src);
  const testSha256 = hash(read(join(src, pin.test.split('::')[0])));
  if (candidate) {
    const constraints = read(join(src, "homeassistant/package_constraints.txt"))
      .split("\n").map(line => line.trim()).filter(line => line && !line.startsWith("#"));
    // Resolve across platforms only for the interpreter we actually exercise.
    writeFileSync(join(dir, "pyproject.toml"), `[project]
name = "ha-stock-case"
version = "0"
requires-python = "==${pin.python}"
dependencies = ${JSON.stringify(deps)}
[tool.uv]
constraint-dependencies = ${JSON.stringify(constraints)}
`);
    uv("export", "--no-emit-project", "--no-header", "--no-annotate", "--python", pin.python,
      "--format", "requirements-txt", "--output-file", lockFile, "--quiet");
  } else {
    assert.equal(core, pin.core);
    assert.equal(frontend, pin.frontend);
    assert.equal(testSha256, pin.testSha256, 'Changed upstream test source');
  }
  const lock = read(lockFile);
  const builder = lock.split(/\n(?=\S)/).find((line) => line.startsWith('setuptools=='));
  assert(builder && lock.includes(`home-assistant-frontend==${frontend} `));
  writeFileSync(join(dir, 'builder.txt'), `${builder}\n`);
  uv('venv', '--managed-python', '--python', pin.python, 'venv');
  const clean = { HOME: dir, TMPDIR: dir, PATH: `${dir}/venv/bin:/usr/bin:/bin`, UV_OFFLINE: '1' };
  const stock = (...args: string[]) => run([python, '-s', '-B', ...args], src, clean);
  assert.equal(stock('--version'), `Python ${pin.python}`);
  const pip = (action: string, ...args: string[]) => uv('pip', action, '--python', python, '--quiet', ...args);
  pip('install', '--require-hashes', '-r', 'builder.txt');
  pip('sync', '--require-hashes', '--no-build-isolation', lockFile);
  pip('install', '--offline', '--no-build-isolation', '--no-deps', src, `${src}/packages/pytest-homeassistant`);
  pip('check');
  // This upstream release ships orjson metadata but redirects imports to a patched fork.
  if (deps.some((d) => d.startsWith("orjson=="))) {
    const redirect = stock("-c", "import orjson, meteorjson; print(orjson is meteorjson)");
    assert.equal(redirect, "True", "Upstream JSON redirect is not active");
  }
  assert.equal(stock('-c', 'from importlib.metadata import version; print(version("home-assistant-frontend"))'), frontend);
  const origin = stock('-c', 'import homeassistant.core as ha; print(ha.__file__)');
  assert.equal(origin, `${src}/homeassistant/core.py`);
  const cases = runStockCases(stock, dir, candidate);
  // A fixed clock and context make the actual stock output comparable across releases.
  const observation = JSON.parse(stock('-c', [
    'from homeassistant.core import State, Context',
    'from datetime import datetime',
    'import json',
    't = datetime(1984, 12, 8, 12)',
    'print(json.dumps(State("happy.happy", "on", {"pig":"dog"}, t, t, t, Context(id="01ARZ3NDEKTSV4RRFFQ69G5FAV")).as_dict()))',
  ].join('; ')));
  git('diff', '--exit-code', 'HEAD');
  const result = { track: candidate ? 'candidate' : 'stable', core, commit, frontend,
    python: pin.python, uv: pin.uv, ...cases, testSha256, lockSha256: hash(lock), outcome: 'passed', observation };
  const output = candidate ? 'reference-candidate.json' : 'reference-result.json';
  if (candidate) publish('reference-candidate.lock', lock);
  publish(output, `${JSON.stringify(result, null, 2)}\n`);
  console.log(`Stock HA ${core}: ${[cases.test, ...cases.properties ?? []].join(', ')} passed. See ${output}.`);
}

if (import.meta.main) {
  const args = Bun.argv.slice(2);
  assert(!args.length || (args.length === 2 && args[0] === '--candidate'), 'Expected --candidate SHA');
  if (args.length) {
    assert.match(args[1], /^[a-f0-9]{40}$/);
    rmSync('reference-candidate.json', { force: true });
    rmSync('reference-candidate.lock', { force: true });
  } else {
    rmSync('reference-result.json', { force: true });
  }
  const dir = realpathSync(mkdtempSync(join(tmpdir(), 'ha-stock-')));
  try {
    check(dir, args[1]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
