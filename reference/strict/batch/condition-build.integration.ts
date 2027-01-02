import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { lstatSync, mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { isAbsolute, join, resolve } from 'node:path';
import * as images from './images';

// Opt in with `bun reference/strict/batch/condition-build.integration.ts <candidate>`.
// The reviewed lock and adapter belong in the trusted checker checkout.
const requested = Bun.argv[2];
assert(requested && Bun.argv.length === 3, 'Pass a candidate Git checkout');
const cache = process.env.MBX_CACHE_DIR;
const cacheError = 'Set MBX_CACHE_DIR to an existing private Boxington cache directory';
assert(cache && isAbsolute(cache), cacheError);
const localCache = lstatSync(cache, { throwIfNoEntry: false });
assert(localCache?.isDirectory() && localCache.uid === process.getuid?.() && (localCache.mode & 0o077) === 0, cacheError);
const root = join(import.meta.dir, '../../..');
const candidate = resolve(requested);
const { stageRust } = images as typeof images & {
  stageRust?: (dir: string, repo: string, revision: string, suite: 'conditions') => { package: string };
};
assert(stageRust, 'Missing internal Rust staging seam (stageRust)');

const scratch = mkdtempSync(join(tmpdir(), 'ha-condition-build-'));
try {
  const stage = join(scratch, 'stage');
  const target = join(scratch, 'target');
  const artifact = stageRust(stage, candidate, images.committedHead(candidate), 'conditions');
  assert.equal(artifact.package, 'ha-script');
  const example = join(stage, 'crates/ha-script/examples');
  const inputs = [
    [join(stage, 'Cargo.lock'), join(import.meta.dir, '../condition.lock')],
    [join(example, 'unit_batch.rs'), join(import.meta.dir, 'main.rs')],
    [join(example, 'unit_batch/selected.rs'), join(import.meta.dir, 'condition.rs')],
  ].map(([staged, trusted]) => ({ staged, bytes: readFileSync(trusted) }));
  const verifyInputs = () => {
    for (const { staged, bytes } of inputs) assert.deepEqual(readFileSync(staged), bytes, staged);
  };
  verifyInputs();
  // Use Boxington's configured local cache outside the disposable stage and target.
  // Resolve the pinned toolchain from the trusted checkout. Cargo must still
  // consume the stage's manifest and produce a new binary outside the checkout.
  execFileSync(join(root, 'scripts/boxington/cargo'), [
    'build', '--frozen', '--manifest-path', join(stage, 'Cargo.toml'), '--target-dir', target,
    '--package', artifact.package, '--features', 'serde_json/raw_value', '--example', 'unit_batch',
  ], {
    cwd: root, stdio: 'inherit', timeout: 600_000,
    env: { ...process.env, CARGO_NET_OFFLINE: 'true', MBX_REMOTE_URL: '' },
  });
  assert(statSync(join(target, 'debug/examples/unit_batch')).isFile(), 'Missing compiled condition example');
  verifyInputs();
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
