import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import pin from '../../manifest.json';
import { sha256 } from './evidence';

export const target = 'tests/util/test_unit_conversion.py';
export const testDigest = '0b87360d1615392e3a5acf018fb8553651df8c3a0e63df1cde34b5846a19177d';
const trusted = (...parts: string[]) => join(import.meta.dir, ...parts);
const core = 'crates/ha-core';

export type Mutation = { path: string; before: string; after: string; sourceSha256: string };

const git = (repo: string, ...args: string[]) => execFileSync('git', ['-C', repo, ...args], { maxBuffer: 16 * 1024 * 1024 });
export const committedHead = (candidate: string) => git(candidate, 'rev-parse', '--verify', 'HEAD^{commit}').toString().trim();
export const committedTree = (candidate: string, revision: string) =>
  git(candidate, 'rev-parse', '--verify', `${revision}^{tree}`).toString().trim();

function stage(dir: string, path: string, bytes: Uint8Array | string) {
  const output = join(dir, path);
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, bytes);
}

function build(dir: string, kind: 'python' | 'rust', labels: Record<string, string>) {
  copyFileSync(trusted(`${kind}.Dockerfile`), join(dir, 'Dockerfile'));
  const iid = `${dir}.iid`;
  // Only pinned dependency provisioning uses the network. The Rust compile
  // step is offline, and neither runtime can access build or stock files.
  execFileSync('docker', ['build', '--iidfile', iid,
    ...Object.entries(labels).flatMap(([key, value]) => ['--label', `ha.batch.${key}=${value}`]), dir],
  { stdio: ['ignore', 2, 2], timeout: 600_000 });
  const image = readFileSync(iid, 'utf8').trim();
  assert.match(image, /^sha256:[0-9a-f]{64}$/, 'Missing built image id');
  return image;
}

export function buildPytest(dir: string, stockCore: string) {
  const test = git(stockCore, 'show', `${pin.commit}:${target}`);
  assert.equal(sha256(test), testDigest, 'Wrong pinned upstream test digest');
  const lock = readFileSync(trusted('../../requirements.lock'), 'utf8');
  assert.equal(sha256(lock), pin.lockSha256, 'Wrong pinned dependency lock');
  const deps = lock.split(/\n(?=\S)/).filter(value => /^(pytest|pluggy|iniconfig|packaging|pygments)==/.test(value));
  assert.equal(deps.length, 5, 'Unexpected strict Python package inventory');
  stage(dir, 'requirements.txt', deps.join('\n') + '\n');
  stage(dir, 'test_unit_conversion.py', test);
  const binding = Object.fromEntries(['plugin.py', 'unit_conversion.py'].map((file) => {
    const bytes = readFileSync(trusted(file));
    stage(dir, file, bytes);
    return [file, sha256(bytes)];
  }));
  return { image: build(dir, 'python', { test: testDigest, lock: pin.lockSha256 }), binding };
}

export function applyMutation(path: string, source: string, mutation: Mutation) {
  assert(path === mutation.path && /^crates\/ha-core\/src\/units\/[\w/]+\.rs$/.test(path) && !path.includes('//'),
    'Mutation must target production Rust unit behavior');
  assert.equal(sha256(source), mutation.sourceSha256, 'Wrong reviewed mutation source digest');
  assert(mutation.before.length > 0 && mutation.before !== mutation.after, 'Missing Rust behavior mutation');
  assert.equal(source.split(mutation.before).length, 2, 'Reviewed mutation must match exactly once');
  return source.replace(mutation.before, () => mutation.after);
}

export function buildRust(dir: string, candidate: string, revision: string, mutation?: Mutation) {
  const trustedWorkspace = readFileSync(trusted('../../../Cargo.toml'), 'utf8');
  assert.equal(git(candidate, 'show', `${revision}:Cargo.toml`).toString(), trustedWorkspace, 'Candidate changed workspace dependencies');
  stage(dir, 'Cargo.toml', trustedWorkspace.replace(/members = \[[^\]]*\]/, 'members = ["crates/ha-core"]'));
  stage(dir, 'Cargo.lock', readFileSync(trusted('../core.lock')));
  const manifest = `${core}/Cargo.toml`;
  const trustedCrate = readFileSync(trusted('../../../', manifest));
  assert.deepEqual(git(candidate, 'show', `${revision}:${manifest}`), trustedCrate, 'Candidate changed core dependencies');
  stage(dir, manifest, trustedCrate);
  const files = git(candidate, 'ls-tree', '-rz', '--name-only', revision, '--', `${core}/src`).toString().split('\0').filter(Boolean);
  assert(files.includes(`${core}/src/lib.rs`), 'Missing committed core sources');
  let applied = false;
  for (const path of files) {
    assert(/^crates\/ha-core\/src\/[\w/]+\.rs$/.test(path),
      `Unexpected candidate source path: ${path}`);
    const source = git(candidate, 'show', `${revision}:${path}`);
    if (path === mutation?.path) {
      stage(dir, path, applyMutation(path, source.toString(), mutation));
      applied = true;
    } else {
      stage(dir, path, source);
    }
  }
  assert.equal(applied, mutation !== undefined, 'Missing reviewed production Rust mutation target');
  const adapter = readFileSync(trusted('units.rs'));
  stage(dir, `${core}/examples/unit_batch/units.rs`, adapter);
  const image = build(dir, 'rust', { revision, adapter: sha256(adapter), mutation: mutation ? sha256(JSON.stringify(mutation)) : 'clean' });
  return { image, adapter: sha256(adapter) };
}
