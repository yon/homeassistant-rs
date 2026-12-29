import { expect, test } from 'bun:test';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

// No real toolchain or user mise configuration in these probes.
function probe(withCache: boolean) {
  const dir = mkdtempSync(join(tmpdir(), 'mock tools-'));
  try {
    const tool = (name: string, body: string) => writeFileSync(join(dir, name), `#!/bin/sh\n${body}\n`, {mode:0o755});
    tool('cargo', 'echo "uncached Cargo"; exit 90');
    tool("rustup", '[ "$*" = "which cargo" ] && echo "${0%/*}/cargo"');
    if (withCache) tool('mbx', 'echo "$MBX_CARGO_SHIM_MODE $CARGO $*"; exit 42');
    return spawnSync('make', ['fmt-check'], {encoding:'utf8', env:{
      PATH:`${dir}:${resolve('scripts/boxington')}:${dir}:/usr/bin:/bin`,
    }});
  } finally { rmSync(dir, {recursive:true, force:true}); }
}

test('Make routes Cargo through mbx once and propagates failure', () => {
  const run = probe(true);
  expect(run.stdout).toContain('1 ');
  expect(run.stdout).toMatch(/mock tools-\w+\/cargo fmt --all -- --check/);
  expect(run.stderr).toContain('42');
  expect(run.status).not.toBe(0);
});

test('missing mbx stops the build instead of silently bypassing caching', () => {
  const run = probe(false);
  expect(run.stderr).toContain('Install Mr. Boxington');
  expect(run.stdout).not.toContain('uncached Cargo');
  expect(run.status).not.toBe(0);
});
