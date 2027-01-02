import { afterAll, expect, test } from 'bun:test';
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const cwd = mkdtempSync(join(tmpdir(), 'strict-policy-'));
afterAll(() => rmSync(cwd, {recursive: true, force: true}));
const git = (args: string[], input = '') => execFileSync('git', args, {cwd, input, encoding: 'utf8'}).trim();
git(['init', '--bare', '-q']);
const original = git(['hash-object', '-w', '--stdin'], 'original');
const edited = git(['hash-object', '-w', '--stdin'], 'edited');
const implementation = ['crates/ha-core/src/nested/state.rs', 'crates/ha-core/Cargo.toml', 'Cargo.toml'];
const conditionInputs = [
  'crates/ha-automation/Cargo.toml',
  'crates/ha-automation/src/condition/config/parse.rs',
  'crates/ha-event-bus/Cargo.toml',
  'crates/ha-event-bus/src/lib.rs',
  'crates/ha-script/Cargo.toml',
  'crates/ha-script/src/action/config.rs',
  'crates/ha-service-registry/Cargo.toml',
  'crates/ha-service-registry/src/lib.rs',
  'crates/ha-state-store/Cargo.toml',
  'crates/ha-state-store/src/lib.rs',
  'crates/ha-template/Cargo.toml',
  'crates/ha-template/src/draft/syntax.rs',
];
const checker = ['reference/strict/policy.sh', '.github/workflows/strict-policy.yml', 'crates/ha-core/examples/state_dict.rs', 'Makefile'];
const unrelated = 'crates/ha-core/README.md';
const templateTest = 'crates/ha-template/tests/draft_call_syntax.rs';

function tree(changed: string[], { added, removed }: { added?: string; removed?: string } = {}) {
  git(['read-tree', '--empty']);
  const entries = [...implementation, ...conditionInputs, ...checker, unrelated, templateTest, ...(added ? [added] : [])]
    .filter(path => path !== removed)
    .map(path => `100644 ${changed.includes(path) ? edited : original}\t${path}\n`);
  git(['update-index', '--index-info'], entries.join(''));
  return git(['write-tree']);
}
const base = tree([]);
function check(head: string) {
  return spawnSync('bash', [join(import.meta.dir, 'policy.sh'), base, head], {cwd, encoding: 'utf8'});
}

test('allow unchanged trees, unrelated edits and changes to only one side', () => {
  for (const changes of [[], [unrelated], [...implementation, ...conditionInputs, unrelated], [...checker, unrelated]]) {
    expect(check(tree(changes)).status).toBe(0);
  }
});
for (const source of implementation) {
  for (const guard of checker) {
    test(`reject ${source} with ${guard}`, () => {
      const result = check(tree([source, guard]));
      expect(result.status).toBe(1);
      expect(result.stderr).toContain('separate pull requests');
    });
  }
}
for (const input of conditionInputs) {
  test(`reject ${input} with ${checker[0]}`, () => {
    const result = check(tree([input, checker[0]]));
    expect(result.status).toBe(1);
    expect(result.stderr).toContain('separate pull requests');
  });
}
test('reject adding a nested condition source file alongside a checker change', () => {
  const added = 'crates/ha-automation/src/condition/config/nested/operand.rs';
  const result = check(tree([checker[0]], { added }));
  expect(result.status).toBe(1);
  expect(result.stderr).toContain('separate pull requests');
});
test('allow changing the template integration test alongside the checker', () => {
  expect(check(tree([checker[0], templateTest])).status).toBe(0);
});
test('deleting the policy or implementation still counts as a change', () => {
  expect(check(tree([implementation[0]], { removed: checker[0] })).status).toBe(1);
  expect(check(tree([checker[1]], { removed: implementation[0] })).status).toBe(1);
});
test('unavailable tree data fails closed', () => {
  expect(check('f'.repeat(40)).status).not.toBe(0);
});

// Run the real selection step against two shallow-checkout equivalents.
const workflow = readFileSync(join(import.meta.dir, '../../.github/workflows/strict.yml'), 'utf8');
const selection = workflow.match(/        id: select\n        run: \|\n((?:          [^\n]*\n)+)/)?.[1];
if (!selection) throw new Error('Missing strict judge selection step');
const adapter = 'crates/ha-core/examples/state_dict.rs';
const manifest = 'reference/manifest.json';
const pin = git(['hash-object', '-w', '--stdin'], '{"uv":"0.10.0"}');
const sibling = 'crates/ha-core/examples/nested/state_dict.rs';
const crateDoc = 'crates/ha-core/README.md';
const workflowFiles = [...new Set([...implementation, ...checker, sibling, crateDoc, manifest])];
type FixtureEntry = {path: string; mode: '100755' | '120000' | 'absent'};
function selectionTree(changes: string[], entry?: FixtureEntry) {
  git(['read-tree', '--empty']);
  git(['update-index', '--index-info'], workflowFiles.flatMap(path => {
    const mode = path === entry?.path ? entry.mode : '100644';
    if (mode === 'absent') return [];
    const blob = path === manifest ? pin : changes.includes(path) ? edited : original;
    return [`${mode} ${blob}\t${path}\n`];
  }).join(''));
  return git(['-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
    'commit-tree', git(['write-tree']), '-m', 'Judge selection fixture']);
}
function selectJudge(changes: string[], entries: {reviewed?: FixtureEntry; candidate?: FixtureEntry} = {}) {
  const pair = mkdtempSync(join(cwd, 'selection-'));
  const output = join(pair, 'output');
  const env = {...process.env, GIT_ALTERNATE_OBJECT_DIRECTORIES: join(cwd, 'objects'), GITHUB_OUTPUT: output};
  for (const [name, revision] of [
    ['reviewed', selectionTree([], entries.reviewed)], ['candidate', selectionTree(changes, entries.candidate)],
  ]) {
    execFileSync('git', ['init', '--bare', '-q', join(pair, name)]);
    execFileSync('git', ['-C', join(pair, name), 'update-ref', '--no-deref', 'HEAD', revision], {env});
    mkdirSync(join(pair, name, 'reference'));
    writeFileSync(join(pair, name, manifest), '{"uv":"0.10.0"}');
  }
  const result = spawnSync('bash', ['-e', '-c', selection!], {cwd: pair, env, encoding: 'utf8'});
  return {status: result.status, output: existsSync(output) ? readFileSync(output, 'utf8') : ''};
}
const referenceChange = 'reference/strict/policy.sh';

test('select the changed checker when only its trusted dictionary adapter changes in the crate', () => {
  expect(selectJudge([referenceChange, adapter])).toEqual({status: 0, output: 'judge=candidate\nuv=0.10.0\n'});
});

test('adapter changes alone keep the reviewed judge', () => {
  expect(selectJudge([adapter])).toEqual({status: 0, output: 'judge=reviewed\nuv=0.10.0\n'});
});

for (const path of [...implementation, sibling, crateDoc]) {
  test(`reject a checker and adapter change accompanied by a change to ${path}`, () => {
    expect(selectJudge([referenceChange, adapter, path])).toEqual({status: 1, output: ''});
  });
}

test('reject a mode-only change to a protected source file', () => {
  expect(selectJudge([referenceChange, adapter], {candidate: {path: implementation[0], mode: '100755'}}))
    .toEqual({status: 1, output: ''});
});

test('the trusted adapter exception does not allow changing its file mode', () => {
  expect(selectJudge([referenceChange, adapter], {candidate: {path: adapter, mode: '100755'}}))
    .toEqual({status: 1, output: ''});
});

for (const [mode, description] of [['absent', 'missing'], ['120000', 'a symlink']] as const) {
  const entry = {path: adapter, mode};
  for (const [side, entries] of [
    ['in the reviewed tree', {reviewed: entry}],
    ['in the candidate tree', {candidate: entry}],
    ['in both trees', {reviewed: entry, candidate: entry}],
  ] as const) {
    test(`reject selecting a changed checker when its trusted adapter is ${description} ${side}`, () => {
      // When both trees are invalid their crate entries otherwise match.
      expect(selectJudge([referenceChange], entries)).toEqual({status: 1, output: ''});
    });
  }
}
