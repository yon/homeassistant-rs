import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import pin from '../../manifest.json';
import { conditionsCohort } from './conditions-cohort';
import { sha256 } from './evidence';
import { type Suite, selectExecutableSuite, type selectSuite, suiteInfo } from './suites';

const upstream = 'https://github.com/home-assistant/core.git';
const lockPath = join(import.meta.dir, '../../requirements.lock');
const plugin = join(import.meta.dir, 'plugin.py');
const templateExtras = {
  path: join(import.meta.dir, 'template-stock-extras.lock'),
  sha256: '468028718ed1150a06e009b3f6fae7aefe4c27eb082c9679fdcbceeb2abcdb0e',
};

export function stageConditionBindings(dir: string) {
  const cohort = conditionsCohort.map(({ nodeId, credit }) => ({ nodeId, credit }));
  const files = {
    'plugin.py': readFileSync(plugin),
    'condition_binding.py': readFileSync(join(import.meta.dir, 'condition_binding.py')),
    'conditions-plan.json': Buffer.from(JSON.stringify({ cohort }, null, 2) + '\n'),
  };
  mkdirSync(dir, { recursive: true });
  const binding = Object.fromEntries(Object.entries(files).map(([file, bytes]) => {
    writeFileSync(join(dir, file), bytes);
    return [file, sha256(bytes)];
  }));
  return { entry: join(dir, 'plugin.py'), binding };
}

function stockPlugin(scratch: string, suite: ReturnType<typeof selectSuite>) {
  if (suite === 'conditions') return stageConditionBindings(join(scratch, 'stock-bindings'));
  return { entry: plugin, binding: undefined };
}

export function prepareUpstream(scratch: string) {
  const repo = join(scratch, 'upstream');
  execFileSync('git', ['init', '-q', repo]);
  execFileSync('git', ['-C', repo, 'fetch', '-q', '--depth=1', '--no-tags', upstream, `refs/tags/${pin.core}`],
    { env: { ...process.env, GIT_TERMINAL_PROMPT: '0' }, timeout: 120_000 });
  const revision = execFileSync('git', ['-C', repo, 'rev-parse', 'FETCH_HEAD^{commit}'], { encoding: 'utf8' }).trim();
  assert.equal(revision, pin.commit, 'Unexpected upstream commit');
  execFileSync('git', ['-C', repo, 'update-ref', 'refs/heads/pinned', revision]);
  return repo;
}

export function captureStock(scratch: string, repo: string, runId: string, suite: Suite) {
  const selected = selectExecutableSuite(suite);
  const { target, testDigest } = suiteInfo(selected);
  // Never install dependencies into a caller's checkout. Materialize only the
  // independently pinned upstream commit in a new stock-only directory.
  const source = join(scratch, 'stock');
  execFileSync('git', ['clone', '-q', '--shared', '--no-checkout', realpathSync(repo), source], { timeout: 120_000 });
  execFileSync('git', ['-C', source, 'checkout', '-q', '--detach', pin.commit], { timeout: 120_000 });
  const test = join(source, target);
  assert.equal(sha256(readFileSync(test)), testDigest, 'Wrong pinned stock test');
  const lock = readFileSync(lockPath, 'utf8');
  assert.equal(sha256(lock), pin.lockSha256, 'Changed stock dependency lock');
  const extras = suite === 'template' ? templateExtras : undefined;
  if (extras) assert.equal(sha256(readFileSync(extras.path)), extras.sha256, 'Changed stock template extras lock');
  const { entry, binding } = stockPlugin(scratch, selected);
  const builder = lock.split(/\n(?=\S)/).find(line => line.startsWith('setuptools=='));
  assert(builder, 'Missing pinned stock package builder');
  const builderPath = join(scratch, 'stock-builder.txt');
  writeFileSync(builderPath, `${builder}\n`);
  const venv = join(scratch, 'stock-env');
  const python = join(venv, 'bin/python');
  const run = (cmd: string, args: string[], env: NodeJS.ProcessEnv = process.env) => execFileSync(cmd, args, {
    cwd: source, env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 32 * 1024 * 1024, timeout: 300_000,
  });
  const uv = (...args: string[]) => run('uv', ['--no-config', ...args]);
  assert.equal(uv('--version').split(' ')[1], pin.uv, 'Wrong stock uv version');
  uv('venv', '--managed-python', '--python', pin.python, venv);
  const pip = (action: string, ...args: string[]) => uv('pip', action, '--python', python, '--quiet', ...args);
  pip('install', '--require-hashes', '-r', builderPath);
  pip('sync', '--require-hashes', '--no-build-isolation', lockPath, ...extras ? [extras.path] : []);
  pip('install', '--offline', '--no-build-isolation', '--no-deps', source, join(source, 'packages/pytest-homeassistant'));
  pip('check');
  assert.equal(run(python, ['--version']).trim(), `Python ${pin.python}`);
  assert.equal(run(python, ['-IB', '-c', 'import pytest; print(pytest.__version__)']).trim(), '9.2.0');
  const observations = run(python, ['-IB', entry, '--lane', 'stock', '--run-id', runId, '--root', source, '--', target], {
    PATH: `${venv}/bin:/usr/bin:/bin`, TMPDIR: scratch, UV_OFFLINE: '1',
  });
  assert.equal(sha256(readFileSync(test)), testDigest, 'Stock test changed during the run');
  return { observations, extrasLockSha256: extras?.sha256, ...binding ? { binding } : {} };
}
