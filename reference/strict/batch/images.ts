import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import pin from '../../manifest.json';
import type { CohortCase } from './cohort';
import { sha256 } from './evidence';
import { stageConditionBindings } from './stock';
import { type Suite, selectExecutableSuite, type selectSuite, suiteInfo } from './suites';

const trusted = (...parts: string[]) => join(import.meta.dir, ...parts);
const core = 'crates/ha-core';
const conditionCrates = [
  core, 'crates/ha-automation', 'crates/ha-event-bus', 'crates/ha-script',
  'crates/ha-service-registry', 'crates/ha-state-store', 'crates/ha-template',
];
const conditionFaults = [
  'crates/ha-automation/src/condition/config/model.rs',
  'crates/ha-automation/src/condition/config/parse.rs',
] as const;
const isConditionFault = (path: string) => conditionFaults.some(target => path === target);
const rustSource = /^crates\/ha-[\w-]+\/src\/(?:\w+\/)*\w+\.rs$/;
type RustStageSuite = Suite | 'conditions';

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

type RegisteredSuite = ReturnType<typeof selectSuite>;

function stagePytestBindings(dir: string, suite: Exclude<Suite, 'conditions'>) {
  const fileName = { units: 'unit_conversion.py', template: 'template_binding.py', scaling: 'scaling_binding.py', 'unit-system': 'unit_system_binding.py' }[suite];
  const files = ['plugin.py', fileName];
  if (suite === 'unit-system') files.push('unit-system-plan.json');
  return Object.fromEntries(files.map((file) => {
    const bytes = pytestBindingBytes(file);
    stage(dir, `bindings/${file}`, bytes);
    return [file, sha256(bytes)];
  }));
}

export function stagePytestInputs(dir: string, stockCore: string, requested: RegisteredSuite) {
  const suite = selectExecutableSuite(requested);
  const { target, testDigest } = suiteInfo(suite);
  const test = git(stockCore, 'show', `${pin.commit}:${target}`);
  assert.equal(sha256(test), testDigest, 'Wrong pinned upstream test digest');
  const lock = readFileSync(trusted('../../requirements.lock'), 'utf8');
  assert.equal(sha256(lock), pin.lockSha256, 'Wrong pinned dependency lock');
  const packages = ['pytest', 'pluggy', 'iniconfig', 'packaging', 'pygments'];
  if (suite !== 'units') packages.push('pytest-asyncio');
  // pytest supplies the py shim. On pinned Python 3.14, probatio needs no extras.
  if (suite === 'conditions') packages.push('probatio');
  const deps = lock.split(/\n(?=\S)/).filter(value => packages.includes(value.split('==')[0]));
  assert.equal(deps.length, packages.length, 'Unexpected strict Python package inventory');
  stage(dir, 'requirements.txt', deps.join('\n') + '\n');
  stage(dir, 'test.py', test);
  const binding = suite === 'conditions'
    ? stageConditionBindings(join(dir, 'bindings')).binding : stagePytestBindings(dir, suite);
  return { target, testDigest, binding };
}

export function buildPytest(dir: string, stockCore: string, suite: Suite) {
  const { target, testDigest, binding } = stagePytestInputs(dir, stockCore, suite);
  return { image: build(dir, 'python', { test: testDigest, lock: pin.lockSha256 }, ['--build-arg', `TEST_TARGET=${target}`]), binding };
}

export function applyMutation(path: string, source: string, mutation: Mutation, suite: RustStageSuite = 'units') {
  const selected = suite === 'conditions' ? isConditionFault(path) :
    suite === 'scaling' ? path === `${core}/src/scaling.rs` :
      path.startsWith(`${core}/src/${{ units: 'units', template: 'template_validation', 'unit-system': 'unit_system' }[suite]}/`);
  assert(path === mutation.path && selected && rustSource.test(path),
    'Mutation must target the selected production Rust behavior');
  assert.equal(sha256(source), mutation.sourceSha256, 'Wrong reviewed mutation source digest');
  assert(mutation.before.length > 0 && mutation.before !== mutation.after, 'Missing Rust behavior mutation');
  assert.equal(source.split(mutation.before).length, 2, 'Reviewed mutation must match exactly once');
  return source.replace(mutation.before, () => mutation.after);
}

/** @internal Prepares inputs only. Suite execution is gated by buildRust. */
export function stageRust(dir: string, candidate: string, revision: string, suite: RustStageSuite, mutation?: Mutation) {
  const adapterFile = { units: 'units.rs', template: 'template.rs', scaling: 'scaling.rs',
    'unit-system': 'unit_system.rs', conditions: 'condition.rs' }[suite];
  const conditions = suite === 'conditions';
  const crates = conditions ? conditionCrates : [core];
  const packageName = conditions ? 'ha-script' : 'ha-core';
  const manifests = ['Cargo.toml', ...crates.map(path => `${path}/Cargo.toml`)];
  const read = (path: string) => git(candidate, 'show', `${revision}:${path}`);
  const files = new Set(git(candidate, 'ls-tree', '-rz', revision, '--', ...manifests, ...crates.map(path => `${path}/src`))
    .toString().split('\0').filter(Boolean).map(entry => {
      const regular = /^100(?:644|755) blob [a-f0-9]+\t(.+)$/.exec(entry);
      assert(regular, `Expected a regular committed Rust build file: ${entry}`);
      return regular[1];
    }));
  const trustedManifests = manifests.map(path => {
    assert(files.delete(path), `Missing committed manifest: ${path}`);
    const bytes = readFileSync(trusted('../../../', path));
    assert(read(path).equals(bytes), `Candidate changed manifest: ${path}`);
    return [path, bytes] as const;
  });
  for (const crate of crates) assert(files.has(`${crate}/src/lib.rs`), `Missing committed sources: ${crate}`);
  for (const path of files) assert(rustSource.test(path), `Unexpected candidate source path: ${path}`);
  const lock = readFileSync(trusted(conditions ? '../condition.lock' : '../core.lock'));
  const adapterBytes = readFileSync(trusted(adapterFile));
  const entry = readFileSync(trusted('main.rs'));
  if (conditions) {
    for (const path of conditionFaults) assert(files.has(path), `Missing condition fault source: ${path}`);
  }
  let changed: { path: string; source: string } | undefined;
  if (mutation) {
    assert(files.has(mutation.path), 'Missing reviewed production Rust mutation target');
    changed = { path: mutation.path, source: applyMutation(mutation.path, read(mutation.path).toString(), mutation, suite) };
  }

  for (const [path, bytes] of trustedManifests) {
    stage(dir, path, path === 'Cargo.toml' ? bytes.toString().replace(
      /members = \[[^\]]*\]/, `members = ${JSON.stringify(crates)}`,
    ) : bytes);
  }
  stage(dir, 'Cargo.lock', lock);
  for (const path of files) stage(dir, path, path === changed?.path ? changed.source : read(path));
  stage(dir, `crates/${packageName}/examples/unit_batch/selected.rs`, adapterBytes);
  stage(dir, `crates/${packageName}/examples/unit_batch.rs`, entry);
  const adapter = sha256(adapterBytes);
  const adapters = { [adapterFile]: adapter, 'main.rs': sha256(entry) };
  // Measure the bytes Cargo will actually see, including the selected fault.
  return { package: packageName, adapter, adapters, ...(conditions && {
    sources: Object.fromEntries(conditionFaults.map(path => [path, sha256(readFileSync(join(dir, path)))])),
  }) };
}

/** @internal Builds inputs already staged by the checker; it does not run a suite. */
export function buildStagedRust(dir: string, revision: string, staged: ReturnType<typeof stageRust>, mutation?: Mutation) {
  const crates = staged.package === 'ha-script' ? conditionCrates : [core];
  // The caller owns one disposable parent for the source context, this
  // manifest-only context and the image id. Never reuse an existing context.
  const deps = `${dir}.deps`;
  mkdirSync(deps, { mode: 0o700 });
  for (const path of ['Cargo.toml', 'Cargo.lock', ...crates.map(crate => `${crate}/Cargo.toml`)]) {
    stage(deps, path, readFileSync(join(dir, path)));
  }
  const { adapter, adapters, sources } = staged;
  const image = build(dir, 'rust', { revision, adapters: sha256(JSON.stringify(adapters)),
    mutation: mutation ? sha256(JSON.stringify(mutation)) : 'clean' },
  ['--build-arg', `RUST_PACKAGE=${staged.package}`, '--build-context', `rust-deps=${deps}`]);
  return { image, adapter, adapters, ...(sources && { sources }) };
}

export function buildRust(dir: string, candidate: string, revision: string, suite: Suite, mutation?: Mutation) {
  const staged = stageRust(dir, candidate, revision, selectExecutableSuite(suite), mutation);
  return buildStagedRust(dir, revision, staged, mutation);
}
