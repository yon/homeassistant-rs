import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import pin from '../../manifest.json';
import type { CohortCase } from './cohort';
import { sha256 } from './evidence';
import { type Suite, selectExecutableSuite, suiteInfo } from './suites';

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

function build(dir: string, kind: 'python' | 'rust', labels: Record<string, string>, args: string[] = []) {
  copyFileSync(trusted(`${kind}.Dockerfile`), join(dir, 'Dockerfile'));
  const iid = `${dir}.iid`;
  // Only pinned dependency provisioning uses the network. The Rust compile
  // step is offline, and neither runtime can access build or stock files.
  execFileSync('docker', ['build', '--iidfile', iid, ...args,
    ...Object.entries(labels).flatMap(([key, value]) => ['--label', `ha.batch.${key}=${value}`]), dir],
  { stdio: ['ignore', 2, 2], timeout: 600_000 });
  const image = readFileSync(iid, 'utf8').trim();
  assert.match(image, /^sha256:[0-9a-f]{64}$/, 'Missing built image id');
  return image;
}

function pytestBindingBytes(file: string) {
  const bytes = readFileSync(trusted(file));
  if (file !== 'unit-system-plan.json') return bytes;
  // Only selection data crosses into pytest. The host judge keeps the full plan.
  const { cohort } = JSON.parse(bytes.toString()) as { cohort: readonly CohortCase[] };
  const selection = cohort.map(({ nodeId, credit }) => ({ nodeId, credit }));
  return Buffer.from(JSON.stringify({ cohort: selection }, null, 2) + '\n');
}

export function buildPytest(dir: string, stockCore: string, suite: Suite) {
  const { target, testDigest } = suiteInfo(selectExecutableSuite(suite));
  const test = git(stockCore, 'show', `${pin.commit}:${target}`);
  assert.equal(sha256(test), testDigest, 'Wrong pinned upstream test digest');
  const lock = readFileSync(trusted('../../requirements.lock'), 'utf8');
  assert.equal(sha256(lock), pin.lockSha256, 'Wrong pinned dependency lock');
  const packages = ['pytest', 'pluggy', 'iniconfig', 'packaging', 'pygments'];
  if (suite !== 'units') packages.push('pytest-asyncio');
  const deps = lock.split(/\n(?=\S)/).filter(value => packages.includes(value.split('==')[0]));
  assert.equal(deps.length, packages.length, 'Unexpected strict Python package inventory');
  stage(dir, 'requirements.txt', deps.join('\n') + '\n');
  stage(dir, 'test.py', test);
  const fileName = { units: 'unit_conversion.py', template: 'template_binding.py', scaling: 'scaling_binding.py', 'unit-system': 'unit_system_binding.py' }[suite];
  const files = ['plugin.py', fileName];
  if (suite === 'unit-system') files.push('unit-system-plan.json');
  const binding = Object.fromEntries(files.map((file) => {
    const bytes = pytestBindingBytes(file);
    stage(dir, `bindings/${file}`, bytes);
    return [file, sha256(bytes)];
  }));
  return { image: build(dir, 'python', { test: testDigest, lock: pin.lockSha256 }, ['--build-arg', `TEST_TARGET=${target}`]), binding };
}

export function applyMutation(path: string, source: string, mutation: Mutation, suite: Suite = 'units') {
  const directory = { units: 'units', template: 'template_validation', scaling: null, 'unit-system': 'unit_system' }[suite];
  const selected = suite === 'scaling' ? path === `${core}/src/scaling.rs` : path.startsWith(`${core}/src/${directory}/`);
  assert(path === mutation.path && selected &&
    /^crates\/ha-core\/src\/[\w/]+\.rs$/.test(path) && !path.includes('//'),
    'Mutation must target the selected production Rust behavior');
  assert.equal(sha256(source), mutation.sourceSha256, 'Wrong reviewed mutation source digest');
  assert(mutation.before.length > 0 && mutation.before !== mutation.after, 'Missing Rust behavior mutation');
  assert.equal(source.split(mutation.before).length, 2, 'Reviewed mutation must match exactly once');
  return source.replace(mutation.before, () => mutation.after);
}

export function buildRust(dir: string, candidate: string, revision: string, suite: Suite, mutation?: Mutation) {
  const adapterFile = { units: 'units.rs', template: 'template.rs', scaling: 'scaling.rs', 'unit-system': 'unit_system.rs' }[selectExecutableSuite(suite)];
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
      stage(dir, path, applyMutation(path, source.toString(), mutation, suite));
      applied = true;
    } else {
      stage(dir, path, source);
    }
  }
  assert.equal(applied, mutation !== undefined, 'Missing reviewed production Rust mutation target');
  const adapterBytes = readFileSync(trusted(adapterFile));
  stage(dir, `${core}/examples/unit_batch/selected.rs`, adapterBytes);
  const adapter = sha256(adapterBytes);
  const entry = readFileSync(trusted('main.rs'));
  stage(dir, `${core}/examples/unit_batch.rs`, entry);
  const adapters = { [adapterFile]: adapter, 'main.rs': sha256(entry) };
  const image = build(dir, 'rust', { revision, adapters: sha256(JSON.stringify(adapters)), mutation: mutation ? sha256(JSON.stringify(mutation)) : 'clean' });
  return { image, adapter, adapters };
}
