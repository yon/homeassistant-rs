import { expect, test } from 'bun:test';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

// No real toolchain or user mise configuration in these probes.
function probe(withCache: boolean, integration = false) {
  const dir = mkdtempSync(join(tmpdir(), 'mock tools-'));
  try {
    const tool = (name: string, body: string) => writeFileSync(join(dir, name), `#!/bin/sh\n${body}\n`, {mode:0o755});
    tool('cargo', 'echo "uncached Cargo"; exit 90');
    tool("rustup", '[ "$*" = "which cargo" ] && echo "${0%/*}/cargo"');
    if (withCache) tool('mbx', 'echo "$MBX_CARGO_SHIM_MODE $CARGO $* remote=${MBX_REMOTE_URL-unset}"; exit 42');
    const cmd = integration ? [resolve('.venv/bin/python'), 'tests/integration/run_tests.py', '--build'] : ['make', 'fmt-check'];
    return spawnSync(cmd[0], cmd.slice(1), {encoding:'utf8', env:{
      CARGO_NET_OFFLINE:'true', MBX_REMOTE_URL:'https://remote.invalid',
      PATH:`${dir}:${resolve('scripts/boxington')}:${dir}:/usr/bin:/bin`,
    }});
  } finally { rmSync(dir, {recursive:true, force:true}); }
}

test('Make routes Cargo through mbx once and propagates failure', () => {
  const run = probe(true);
  expect(run.stdout).toMatch(/ remote=\n/);
  expect(run.stdout).toContain('1 ');
  expect(run.stdout).toMatch(/mock tools-\w+\/cargo fmt --all -- --check/);
  expect(run.stderr).toContain('42');
  expect(run.status).not.toBe(0);
});

test('the standalone integration runner uses the launcher and stops on build failure', () => {
  const run = probe(true, true);
  expect(run.stdout).toContain('build -p ha-server remote=');
  expect(run.status).toBe(42);
});

test('the standalone runner collects the integration suite and filters it from outside the checkout', () => {
  const runner = resolve('tests/integration/run_tests.py');
  function collect(args: string[], cwd = process.cwd()) {
    const run = spawnSync(resolve('.venv/bin/python'), [...args, '--collect-only', '-q', '--color=no'], {
      cwd, encoding: 'utf8',
    });
    expect(run.status, run.stderr + run.stdout).toBe(0);
    return run.stdout.split('\n').filter(line => line.includes('::'));
  }

  const suite = collect(['-m', 'pytest', 'tests/integration']);
  expect(suite.length).toBeGreaterThan(0);
  expect(collect([runner, '--'])).toEqual(suite);
  expect(collect([runner, '-k', 'test_create_area', '--'], tmpdir())).toEqual([
    'test_registries_ws.py::TestAreaRegistry::test_create_area',
  ]);
});

test('missing mbx stops the build instead of silently bypassing caching', () => {
  const run = probe(false);
  expect(run.stderr).toContain('Install Mr. Boxington');
  expect(run.stdout).not.toContain('uncached Cargo');
  expect(run.status).not.toBe(0);
});
