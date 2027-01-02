import { afterEach, beforeEach, expect, test } from 'bun:test';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { type Mutation, buildRust } from './images';
import { type Suite, suiteInfo } from './suites';
import plan from './unit-system-plan.json';

const root = join(import.meta.dir, '../../..');
const core = 'crates/ha-core';
const adaptersDir = `${core}/examples/unit_batch`;
const scalingSource = 'pub fn fixture() -> i64 { 41 }\n';
const digest = (data: Buffer | string) => createHash('sha256').update(data).digest('hex');
let scratch: string;
let candidate: string;
let revision: string;

function git(repo: string, ...args: string[]) {
  const env = { ...process.env };
  delete env.GIT_DIR;
  delete env.GIT_WORK_TREE;
  delete env.GIT_INDEX_FILE;
  return execFileSync('git', ['-C', repo, ...args], { encoding: 'utf8', env });
}

beforeEach(() => {
  scratch = mkdtempSync(join(tmpdir(), 'ha-batch-stage-test-'));
  candidate = join(scratch, 'candidate');
  mkdirSync(join(candidate, core, 'src'), { recursive: true });
  for (const path of ['Cargo.toml', `${core}/Cargo.toml`]) {
    copyFileSync(join(root, path), join(candidate, path));
  }
  writeFileSync(join(candidate, core, 'src/lib.rs'), 'pub mod scaling;\n');
  writeFileSync(join(candidate, core, 'src/scaling.rs'), scalingSource);
  git(candidate, 'init', '-q', '--template=');
  git(candidate, 'add', '.');
  revision = git(candidate, 'write-tree').trim();
  writeFileSync(join(scratch, 'docker'), [
    '#!/bin/sh',
    'set -eu',
    'test "$1" = build && test "$2" = --iidfile',
    'printf "%s\\n" "$@" > "$3.args"',
    'printf "sha256:%064d\\n" 0 > "$3"',
    '',
  ].join('\n'), { mode: 0o700 });
});

afterEach(() => rmSync(scratch, { recursive: true, force: true }));

function withStageTools<T>(run: () => T): T {
  // Stop at the process boundary. Only the real checker prepares the build inputs.
  const original = { PATH: process.env.PATH, GIT_DIR: process.env.GIT_DIR,
    GIT_WORK_TREE: process.env.GIT_WORK_TREE, GIT_INDEX_FILE: process.env.GIT_INDEX_FILE };
  const path = original.PATH;
  process.env.PATH = `${scratch}:${path ?? ''}`;
  delete process.env.GIT_DIR;
  delete process.env.GIT_WORK_TREE;
  delete process.env.GIT_INDEX_FILE;
  try {
    return run();
  } finally {
    for (const [key, value] of Object.entries(original)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
}

function stage(dir: string, suite: Suite, mutation?: Parameters<typeof buildRust>[4], build = buildRust) {
  return withStageTools(() => build(dir, candidate, revision, suite, mutation));
}

test.each([
  ['units', 'units.rs'],
  ['template', 'template.rs'],
  ['scaling', 'scaling.rs'],
  ['unit-system', 'unit_system.rs'],
] as const)('%s stages and attests only the selected adapter and the shared entry', (suite, file) => {
  const dir = join(scratch, 'clean');
  const artifact = stage(dir, suite);
  const staged = readdirSync(join(dir, adaptersDir)).sort();
  const adapter = readFileSync(join(import.meta.dir, file));
  const entry = readFileSync(join(import.meta.dir, 'main.rs'));
  expect({
    files: staged,
    adapter: artifact.adapter,
    adapters: artifact.adapters,
  }).toEqual({
    files: ['selected.rs'],
    adapter: digest(adapter),
    adapters: { [file]: digest(adapter), 'main.rs': digest(entry) },
  });
  expect(readFileSync(join(dir, adaptersDir, 'selected.rs'))).toEqual(adapter);
  expect(readFileSync(join(dir, core, 'examples/unit_batch.rs'))).toEqual(entry);
  expect(readFileSync(`${dir}.iid.args`, 'utf8').split('\n')).toContain(
    `ha.batch.adapters=${digest(JSON.stringify(artifact.adapters))}`,
  );
});

function copyJudge(extra: readonly string[] = []) {
  const judge = join(scratch, 'judge');
  const batch = join(judge, 'reference/strict/batch');
  cpSync(import.meta.dir, batch, { recursive: true });
  for (const file of ['Cargo.toml', `${core}/Cargo.toml`, 'reference/manifest.json', 'reference/strict/core.lock', ...extra]) {
    const dest = join(judge, file);
    mkdirSync(dirname(dest), { recursive: true });
    copyFileSync(join(root, file), dest);
  }
  return { judge, batch };
}

async function judgeWithout(...adapters: string[]) {
  // Copy the judge so the missing-source control cannot alter the checkout.
  const { batch } = copyJudge();
  for (const file of adapters) rmSync(join(batch, file));
  const { buildRust: build } = await import(join(batch, 'images.ts')) as typeof import('./images');
  return build;
}

test('strict pytest receives and attests only the ordered household cohort', async () => {
  const { judge, batch } = copyJudge();
  const stock = join(scratch, 'stock');
  // Stand in for the pinned test blobs without fetching Core or running pytest.
  // The copied judge still checks the real lock and the fixture test digests.
  const fixture = '# Stock test stand-in for image staging\n';
  const bindings = { units: 'unit_conversion.py', template: 'template_binding.py',
    scaling: 'scaling_binding.py', 'unit-system': 'unit_system_binding.py' } as const;
  const suites = Object.keys(bindings) as (keyof typeof bindings)[];
  const suitesFile = join(batch, 'suites.ts');
  let suiteSource = readFileSync(suitesFile, 'utf8');
  for (const suite of suites) {
    const { target, testDigest } = suiteInfo(suite);
    const path = join(stock, target);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, fixture);
    suiteSource = suiteSource.replace(testDigest, digest(fixture));
  }
  git(stock, 'init', '-q', '--template=');
  git(stock, 'add', '.');
  const manifest = join(judge, 'reference/manifest.json');
  writeFileSync(manifest, JSON.stringify({ ...JSON.parse(readFileSync(manifest, 'utf8')), commit: git(stock, 'write-tree').trim() }));
  writeFileSync(suitesFile, suiteSource);
  copyFileSync(join(root, 'reference/requirements.lock'), join(judge, 'reference/requirements.lock'));
  const { buildPytest } = await import(join(batch, 'images.ts')) as typeof import('./images');

  const cohortFile = 'unit-system-plan.json';
  for (const suite of suites) {
    const dir = join(scratch, suite);
    const { binding } = withStageTools(() => buildPytest(dir, stock, suite));
    const files = ['plugin.py', bindings[suite]];
    if (suite === 'unit-system') files.push(cohortFile);
    expect(readdirSync(join(dir, 'bindings')).sort(), `${suite} staged binding inventory`).toEqual([...files].sort());
    const staged = (file: string) => readFileSync(join(dir, 'bindings', file));
    expect(binding, `${suite} provenance must hash the staged bytes`).toEqual(
      Object.fromEntries(files.map(file => [file, digest(staged(file))])),
    );
    for (const file of ['plugin.py', bindings[suite]]) expect(staged(file)).toEqual(readFileSync(join(import.meta.dir, file)));
  }
  const cohort = plan.cohort.map(({ nodeId, credit }) => ({ nodeId, credit }));
  const expected = JSON.stringify({ cohort }, null, 2) + '\n';
  const staged = readFileSync(join(scratch, 'unit-system', 'bindings', cohortFile));
  expect(digest(staged), 'staged household bytes must contain only the exact ordered cohort, with no expected answers')
    .toBe(digest(expected));
});

test('a scaling build needs no other trusted adapter', async () => {
  const build = await judgeWithout('units.rs', 'template.rs', 'unit_system.rs');
  const dir = join(scratch, 'clean');
  expect(stage(dir, 'scaling', undefined, build).image).toMatch(/^sha256:[0-9a-f]{64}$/);
});

test('a missing selected adapter never reaches the image build', async () => {
  const build = await judgeWithout('scaling.rs');
  const dir = join(scratch, 'absent');
  expect(() => stage(dir, 'scaling', undefined, build)).toThrow(/ENOENT.*scaling\.rs/);
  expect(existsSync(`${dir}.iid`)).toBe(false);
});

test('an unsupported suite never reaches the image build', () => {
  const dir = join(scratch, 'unsupported');
  expect(() => stage(dir, 'other' as Suite)).toThrow(/Unknown batch suite/);
  expect(existsSync(`${dir}.iid`)).toBe(false);
});

test('the fault build changes only the reviewed production source and keeps the clean adapter digests', () => {
  const path = `${core}/src/scaling.rs`;
  const clean = join(scratch, 'clean');
  const fault = join(scratch, 'fault');
  const mutation = { path, before: '41', after: '42', sourceSha256: digest(scalingSource) };
  const cleanImage = stage(clean, 'scaling');
  const faultImage = stage(fault, 'scaling', mutation);
  expect(readFileSync(join(clean, path), 'utf8')).toBe(scalingSource);
  expect(readFileSync(join(fault, path), 'utf8')).toBe('pub fn fixture() -> i64 { 42 }\n');
  expect(readFileSync(join(fault, core, 'src/lib.rs'))).toEqual(readFileSync(join(clean, core, 'src/lib.rs')));
  expect(faultImage.adapters).toEqual(cleanImage.adapters);
  expect(faultImage.adapter).toBe(cleanImage.adapter);
  expect(readFileSync(`${clean}.iid.args`, 'utf8').split('\n')).toContain('ha.batch.mutation=clean');
  expect(readFileSync(`${fault}.iid.args`, 'utf8').split('\n')).toContain(`ha.batch.mutation=${digest(JSON.stringify(mutation))}`);
});

const conditionCrates = [
  'ha-automation', 'ha-core', 'ha-event-bus', 'ha-script', 'ha-service-registry', 'ha-state-store', 'ha-template',
].map(name => `crates/${name}`);
const conditionManifests = conditionCrates.map(path => `${path}/Cargo.toml`);
const scriptExample = 'crates/ha-script/examples';
const model = 'crates/ha-automation/src/condition/config/model.rs';
const parser = 'crates/ha-automation/src/condition/config/parse.rs';
const defaults = '                    ("entity_id".into(), Literal(json!(spec.entity_ids))),';
const singleton = '            _ => self.single(input, path, false).into_iter().collect(),';
// Reduced from the proven condition stage. Keep the real source anchors and
// material layout; the adapter and lock stand in for checker-owned bytes.
const conditionSources = [
  ...conditionCrates.map(path => [`${path}/src/lib.rs`, '// committed library\n'] as const),
  [`${core}/src/scaling.rs`, scalingSource],
  [model, `${defaults}\n`],
  [parser, `${singleton}\n`],
  ['crates/ha-automation/src/condition/config.rs', '// adjacent condition code\n'],
] as const;
const selectedAdapter = '// trusted condition adapter\n';
const conditionLock = 'version = 4\n# trusted condition lock\n';
type StagedRust = Pick<ReturnType<typeof buildRust>, 'adapter' | 'adapters'> & {
  package: string;
  sources?: Readonly<Record<string, string>>;
};
type StageRust = (dir: string, candidate: string, revision: string,
  suite: Suite | 'conditions', mutation?: Mutation) => StagedRust;
type BuildStagedRust = (dir: string, revision: string, staged: StagedRust) =>
  Pick<StagedRust, 'adapter' | 'adapters' | 'sources'> & { image: string };

async function conditionStage() {
  const { judge, batch } = copyJudge(conditionManifests.filter(path => path !== `${core}/Cargo.toml`));
  const put = (path: string, data: string | Buffer) => {
    const file = join(candidate, path);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, data);
  };
  for (const path of conditionManifests) put(path, readFileSync(join(root, path)));
  for (const [path, text] of conditionSources) put(path, text);
  for (const path of ['Cargo.lock', '.cargo/config.toml', 'Dockerfile', 'crates/ha-script/build.rs',
    `${scriptExample}/condition.rs`, 'crates/ha-script/tests/proof.rs', 'crates/ha-server/src/lib.rs',
    'reference/strict/condition.lock', 'reference/strict/batch/condition.rs']) put(path, '// candidate decoy\n');
  const save = () => {
    git(candidate, 'add', '.');
    revision = git(candidate, 'write-tree').trim();
  };
  save();
  put(model, '// dirty working tree\n');
  const lock = join(judge, 'reference/strict/condition.lock');
  writeFileSync(lock, conditionLock);
  writeFileSync(join(batch, 'condition.rs'), selectedAdapter);
  const judgeModule: { stageRust?: StageRust; buildStagedRust?: BuildStagedRust } = await import(join(batch, 'images.ts'));
  const run = (dir: string, mutation?: Mutation) => withStageTools(() => {
    if (!judgeModule.stageRust) throw new Error('Missing internal Rust staging seam (stageRust)');
    return judgeModule.stageRust(dir, candidate, revision, 'conditions', mutation);
  });
  const buildImage = (dir: string, staged: StagedRust) => withStageTools(() => {
    if (!judgeModule.buildStagedRust) throw new Error('Missing shared Rust image build seam (buildStagedRust)');
    return judgeModule.buildStagedRust(dir, revision, staged);
  });
  return { run, buildImage, judge, batch, lock, put, save };
}

function stagedFiles(dir: string) {
  return Object.fromEntries(readdirSync(dir, { recursive: true, withFileTypes: true })
    .filter(entry => !entry.isDirectory())
    .map(entry => {
      const path = join(entry.parentPath, entry.name);
      return [path.slice(dir.length + 1), digest(readFileSync(path))];
    }));
}

test('conditions stage only the seven committed source trees and the trusted build inputs', async () => {
  const { run } = await conditionStage();
  const dir = join(scratch, 'condition');
  const artifact = run(dir);
  const entry = readFileSync(join(import.meta.dir, 'main.rs'));
  const { package: packageName, adapter, adapters } = artifact;
  expect({ package: packageName, adapter, adapters }).toEqual({ package: 'ha-script', adapter: digest(selectedAdapter),
    adapters: { 'condition.rs': digest(selectedAdapter), 'main.rs': digest(entry) } });
  const workspace = readFileSync(join(dir, 'Cargo.toml'), 'utf8');
  const memberList = /^members\s*=\s*\[[^\]]*\]/m;
  const members = workspace.match(memberList)?.[0].match(/"[^"]+"/g) ?? [];
  expect(members.map(item => JSON.parse(item)).sort()).toEqual([...conditionCrates].sort());
  expect(workspace.replace(memberList, 'members = []')).toBe(
    readFileSync(join(root, 'Cargo.toml'), 'utf8').replace(memberList, 'members = []'),
  );
  expect(stagedFiles(dir)).toEqual(Object.fromEntries([
    ...conditionSources,
    ...conditionManifests.map(path => [path, readFileSync(join(root, path))] as const),
    ['Cargo.toml', workspace], ['Cargo.lock', conditionLock],
    [`${scriptExample}/unit_batch.rs`, entry], [`${scriptExample}/unit_batch/selected.rs`, selectedAdapter],
  ].map(([path, bytes]) => [path, digest(bytes)])));
  expect(existsSync(`${dir}.iid`)).toBe(false);
});

test.each(['Cargo.toml', 'crates/ha-template/Cargo.toml'])('conditions refuse a candidate change to %s', async (path) => {
  const { put, save, run } = await conditionStage();
  put(path, '[package]\nname = "different"\n');
  save();
  expect(() => run(join(scratch, 'condition'))).toThrow(/candidate changed.*(dependencies|manifest)/i);
});

test('conditions fail if the checker lock is missing even with Core and candidate locks present', async () => {
  const { run, lock } = await conditionStage();
  rmSync(lock);
  expect(() => run(join(scratch, 'condition'))).toThrow(/condition\.lock/);
});

test('conditions refuse a symlink even at a Rust source path', async () => {
  const { run, save } = await conditionStage();
  // Git can store a symlink blob at an otherwise permitted source path.
  symlinkSync('lib.rs', join(candidate, 'crates/ha-template/src/alias.rs'));
  save();
  expect(() => run(join(scratch, 'condition'))).toThrow(/alias\.rs/);
});

test.each([
  [model, `${defaults}\n`, defaults, '                    ("entity_id".into(), Literal(json!(spec.entity_ids.first()))),'],
  [parser, `${singleton}\n`, singleton, `            _ if matches!(path.last(), Some(PathPart::Key(name)) if name == "not") => {
                let mut at = path.to_vec();
                at.push(PathPart::Index(0));
                self.single(input, &at, false).into_iter().collect()
            }
${singleton}`],
] as const)('a condition fault at %s changes one committed source and preserves adapter identity', async (path, source, before, after) => {
  const { run } = await conditionStage();
  const clean = join(scratch, 'condition');
  const fault = join(scratch, 'condition-fault');
  const restored = join(scratch, 'condition-restored');
  const { sources: original, ...artifact } = run(clean);
  const { sources: changed, ...faultArtifact } = run(fault, { path, sourceSha256: digest(source), before, after });
  const { sources: afterRestore, ...restoredArtifact } = run(restored);
  expect(faultArtifact).toEqual(artifact);
  expect(restoredArtifact).toEqual(artifact);

  const originalBytes = stagedFiles(clean);
  const mutantBytes = stagedFiles(fault);
  const restoredBytes = stagedFiles(restored);
  expect(mutantBytes).toEqual({ ...originalBytes, [path]: digest(source.replace(before, after)) });
  expect(restoredBytes).toEqual(originalBytes);
  const faultSources = (files: Record<string, string>) => ({ [model]: files[model], [parser]: files[parser] });
  expect({ before: original, staged: changed, after: afterRestore }).toEqual({
    before: faultSources(originalBytes), staged: faultSources(mutantBytes), after: faultSources(restoredBytes),
  });
});

test('conditions refuse to mutate adjacent Rust with a matching source and anchor', async () => {
  const { run } = await conditionStage();
  const path = 'crates/ha-automation/src/condition/config.rs';
  const before = '// adjacent condition code';
  expect(() => run(join(scratch, 'condition'), {
    path, before, after: '// wrong behavior', sourceSha256: digest(`${before}\n`),
  })).toThrow(/selected production Rust behavior/i);
});

test('a condition fault refuses a changed source even when its anchor still matches', async () => {
  const { put, save, run } = await conditionStage();
  put(model, `${defaults}\n// changed committed source\n`);
  save();
  expect(() => run(join(scratch, 'condition'), {
    path: model, before: defaults, after: 'changed', sourceSha256: digest(`${defaults}\n`),
  })).toThrow(/source digest/i);
});

function expectDockerInputs(dir: string, packageName: string, manifests: string[]) {
  const args = readFileSync(`${dir}.iid.args`, 'utf8').trimEnd().split('\n');
  expect(args.at(-1)).toBe(dir);
  expect(args[args.indexOf('--build-arg') + 1]).toBe(`RUST_PACKAGE=${packageName}`);
  expect(args).toContain('--build-context');
  const context = /^rust-deps=(.+)$/.exec(args[args.indexOf('--build-context') + 1]);
  if (!context) throw new Error('Missing manifest-only Rust dependency context');
  expect(context[1].startsWith(`${dir}/`)).toBe(false);
  expect(context[1]).not.toBe(dir);
  expect(stagedFiles(context[1])).toEqual(Object.fromEntries(
    ['Cargo.toml', 'Cargo.lock', ...manifests].map(path => [path, digest(readFileSync(join(dir, path)))])
  ));
  expect(readFileSync(join(dir, 'Dockerfile'))).toEqual(readFileSync(join(import.meta.dir, 'rust.Dockerfile')));
}

test('the shared Rust image build consumes the staged ha-script example and only trusted dependency inputs', async () => {
  const { run, buildImage } = await conditionStage();
  const dir = join(scratch, 'condition');
  const artifact = run(dir);
  const built = buildImage(dir, artifact);
  expect(built.image).toMatch(/^sha256:[0-9a-f]{64}$/);
  expect(built.sources).toEqual(artifact.sources);
  expectDockerInputs(dir, 'ha-script', conditionManifests);
  expect(readFileSync(join(dir, scriptExample, 'unit_batch/selected.rs'), 'utf8')).toBe(selectedAdapter);
});

test('the executable Core suite uses the same Rust image build contract', () => {
  const dir = join(scratch, 'scaling');
  const artifact = stage(dir, 'scaling');
  expect(artifact.image).toMatch(/^sha256:[0-9a-f]{64}$/);
  expect(Object.keys(artifact).sort()).toEqual(['adapter', 'adapters', 'image']);
  expectDockerInputs(dir, 'ha-core', [`${core}/Cargo.toml`]);
});

// Each standalone check spawns Bun and reads a fresh Git stage. The reuse
// control does both twice, which can exceed Bun's default on a busy machine.
const standaloneTimeout = 30_000;

async function standaloneConditionBuild() {
  const { judge, batch } = await conditionStage();
  // The real standalone check needs a committed HEAD. No checkout or compiler
  // is needed to test its boundary. The wrapper records invocation only.
  const commit = git(candidate, '-c', 'user.name=Build Test', '-c', 'user.email=build@example.invalid',
    'commit-tree', revision, '-m', 'Condition stage fixture').trim();
  git(candidate, 'update-ref', 'HEAD', commit);
  const bin = join(judge, 'scripts/boxington');
  mkdirSync(bin, { recursive: true });
  writeFileSync(join(bin, 'cargo'), [
    '#!/bin/sh',
    'set -eu',
    'printf "%s\\n" "$@" "$CARGO_NET_OFFLINE" "$MBX_REMOTE_URL" "${MBX_CACHE_DIR:-}" > "$BUILD_TRACE"',
    'while [ "$1" != --target-dir ]; do shift; done',
    'mkdir -p "$2/debug/examples"',
    'touch "$2/debug/examples/unit_batch"',
    '',
  ].join('\n'), { mode: 0o700 });
  const trace = join(scratch, 'compile.args');
  const temp = join(scratch, 'temp');
  mkdirSync(temp);
  const invoke = (cache?: string) => {
    const env: NodeJS.ProcessEnv = { ...process.env, BUILD_TRACE: trace, TMPDIR: temp, MBX_REMOTE_URL: 'https://unused.invalid' };
    for (const key of ['MBX_CACHE_DIR', 'GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE']) delete env[key];
    if (cache !== undefined) Object.assign(env, { MBX_CACHE_DIR: cache });
    return spawnSync(process.execPath, [join(batch, 'condition-build.integration.ts'), candidate],
      { cwd: judge, env, encoding: 'utf8', timeout: 15_000 });
  };
  return { invoke, trace, temp };
}

test.each([['unset', undefined], ['empty', '']] as const)('the standalone check refuses an %s private cache before compile', async (_name, cache) => {
  const { invoke, trace, temp } = await standaloneConditionBuild();
  const result = invoke(cache);
  expect(result.status, result.stderr).toBe(1);
  expect(result.stderr).toMatch(/MBX_CACHE_DIR.*private|private.*MBX_CACHE_DIR/i);
  expect(existsSync(trace)).toBe(false);
  expect(readdirSync(temp).filter(name => name.startsWith('ha-condition-build-'))).toEqual([]);
}, standaloneTimeout);

test('the standalone check refuses a configured cache readable by other users', async () => {
  const { invoke, trace } = await standaloneConditionBuild();
  const cache = join(scratch, 'shared-cache');
  mkdirSync(cache);
  chmodSync(cache, 0o755); // This control must stay non-private under a restrictive umask.
  const result = invoke(cache);
  expect(result.status, result.stderr).toBe(1);
  expect(result.stderr).toMatch(/MBX_CACHE_DIR.*private|private.*MBX_CACHE_DIR/i);
  expect(existsSync(trace)).toBe(false);
}, standaloneTimeout);

test('the standalone check reuses the explicit private cache with a fresh stage and target on each compile', async () => {
  const { invoke, trace, temp } = await standaloneConditionBuild();
  const cache = join(scratch, 'private-cache');
  mkdirSync(cache, { mode: 0o700 });
  const builds = [1, 2].map(() => {
    const result = invoke(cache);
    expect(result.status, result.stderr).toBe(0);
    const args = readFileSync(trace, 'utf8').split('\n');
    expect(args.slice(-4)).toEqual(['true', '', cache, '']);
    expect(args).toContain('--frozen');
    expect(args[args.indexOf('--package') + 1]).toBe('ha-script');
    expect(args[args.indexOf('--example') + 1]).toBe('unit_batch');
    const manifest = args[args.indexOf('--manifest-path') + 1];
    const target = args[args.indexOf('--target-dir') + 1];
    for (const removed of [manifest, target]) {
      expect(removed.startsWith(`${temp}/ha-condition-build-`)).toBe(true);
      expect(existsSync(removed)).toBe(false);
    }
    return [manifest, target];
  });
  expect(builds[0][0]).not.toBe(builds[1][0]);
  expect(builds[0][1]).not.toBe(builds[1][1]);
}, standaloneTimeout);
