import { afterEach, beforeEach, expect, spyOn, test } from 'bun:test';
import { strict as assert } from 'node:assert';
import * as childProcess from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import pin from '../../manifest.json';
import { conditionsTarget } from './conditions-cohort';
import * as stock from './stock';
import { suiteInfo } from './suites';

const digest = (bytes: Buffer | string) => createHash('sha256').update(bytes).digest('hex');
const planFile = 'conditions-plan.json';
const planPin = '81d42415086a51d863c38ade1bdc3b5d1e40878dbc8cf78c7267c33f3c072cd0';
const bindingFiles = ['condition_binding.py', planFile, 'plugin.py'];
const lockPath = join(import.meta.dir, '../../requirements.lock');
const permitted = ['iniconfig', 'packaging', 'pluggy', 'probatio', 'pygments', 'pytest', 'pytest-asyncio'];
const trusted = (file: string) => readFileSync(join(import.meta.dir, file));

type BindingEvidence = { binding: Record<string, string> };
type PytestInputs = BindingEvidence & { target: string; testDigest: string };
let scratch: string;

beforeEach(() => { scratch = mkdtempSync(join(tmpdir(), 'ha-condition-python-stage-')); });
afterEach(() => rmSync(scratch, { recursive: true, force: true }));

function requireStage<Stage>(module: object, name: string): Stage {
  const exported: unknown = Reflect.get(module, name);
  assert(typeof exported === 'function', `Missing prepare-only staging: ${name}`);
  return exported as Stage;
}

function prepareOnly<T>(run: () => T, gitAllowed = false): T {
  const exec = childProcess.execFileSync;
  const attempted: string[] = [];
  const spy = spyOn(childProcess, 'execFileSync').mockImplementation(((command: string, ...args: unknown[]) => {
    if (gitAllowed && command === 'git') return Reflect.apply(exec, undefined, [command, ...args]);
    attempted.push(command);
    throw new Error(`Unexpected execution while staging: ${command}`);
  }) as typeof exec);
  try {
    return run();
  } finally {
    spy.mockRestore();
    expect(attempted).toEqual([]);
  }
}

function checkBindings(dir: string, evidence: BindingEvidence) {
  expect(readdirSync(dir).sort()).toEqual(bindingFiles);
  const bytes = (file: string) => readFileSync(join(dir, file));
  expect(bytes('plugin.py')).toEqual(trusted('plugin.py'));
  expect(bytes('condition_binding.py')).toEqual(trusted('condition_binding.py'));
  // One reviewed byte pin for both lanes, including outside IDs and their
  // original indices. No expected answers, transport settings or stock data.
  expect(digest(bytes(planFile))).toBe(planPin);
  expect(evidence.binding).toEqual(Object.fromEntries(bindingFiles.map(file => [file, digest(bytes(file))])));
}

function git(repo: string, ...args: string[]) {
  const env = { ...process.env };
  delete env.GIT_DIR;
  delete env.GIT_WORK_TREE;
  delete env.GIT_INDEX_FILE;
  return childProcess.execFileSync('git', ['-C', repo, ...args], { encoding: 'utf8', env }).trim();
}

async function pytestFixture({ wrongBlob = false, wrongLock = false } = {}) {
  // Use a small stand-in at the real upstream path. The copied judge's pins
  // point to the stand-in's Git tree; the separate archive replay uses the real blob.
  const fixture = 'import probatio\nimport py\nimport pytest\n';
  const upstream = join(scratch, 'upstream');
  const module = join(upstream, conditionsTarget);
  mkdirSync(dirname(module), { recursive: true });
  writeFileSync(module, wrongBlob ? `${fixture}# wrong pinned blob\n` : fixture);
  git(upstream, 'init', '-q', '--template=');
  git(upstream, 'add', '--', conditionsTarget);
  const revision = git(upstream, 'write-tree');
  writeFileSync(module, '# dirty worktree must never be copied\n');
  mkdirSync(join(upstream, 'homeassistant'));
  writeFileSync(join(upstream, 'homeassistant/__init__.py'), 'raise AssertionError("copied stock Core")\n');
  writeFileSync(join(upstream, planFile), '{"cohort":[]}\n');

  const reference = join(scratch, 'judge/reference');
  const batch = join(reference, 'strict/batch');
  cpSync(import.meta.dir, batch, { recursive: true });
  const lock = join(reference, 'requirements.lock');
  copyFileSync(lockPath, lock);
  if (wrongLock) writeFileSync(lock, readFileSync(lock, 'utf8').replace('probatio==0.13.0', 'probatio==0.13.1'));
  writeFileSync(join(reference, 'manifest.json'), JSON.stringify({ ...pin, commit: revision }));
  const suites = join(batch, 'suites.ts');
  const source = readFileSync(suites, 'utf8');
  const originalDigest = suiteInfo('conditions').testDigest;
  assert(source.includes(originalDigest));
  writeFileSync(suites, source.replace(originalDigest, digest(fixture)));
  const images: object = await import(join(batch, 'images.ts'));
  const stage = requireStage<(dir: string, repo: string, suite: 'conditions') => PytestInputs>(images, 'stagePytestInputs');
  const dir = join(scratch, 'pytest');
  return { dir, fixture, prepare: () => prepareOnly(() => stage(dir, upstream, 'conditions'), true) };
}

test('stock stages and attests only the exact shared condition bindings and ordered selection', () => {
  const dir = join(scratch, 'stock-bindings');
  const stage = requireStage<(dir: string) => BindingEvidence>(stock, 'stageConditionBindings');
  const evidence = prepareOnly(() => stage(dir));
  checkBindings(dir, evidence);
});

test('strict pytest stages the committed condition test and the same attested selection without stock Core', async () => {
  const { dir, fixture, prepare } = await pytestFixture();
  const evidence = prepare();
  expect(evidence).toMatchObject({ target: conditionsTarget, testDigest: digest(fixture) });
  expect(readdirSync(dir).sort()).toEqual(['bindings', 'requirements.txt', 'test.py']);
  expect(readFileSync(join(dir, 'test.py'), 'utf8')).toBe(fixture);
  checkBindings(join(dir, 'bindings'), evidence);
});

test('strict conditions keep the locked pytest stack and add only the needed probatio wheel', async () => {
  const { dir, prepare } = await pytestFixture();
  prepare();
  const blocks = readFileSync(join(dir, 'requirements.txt'), 'utf8').trimEnd().split(/\n(?=\S)/);
  const name = (block: string) => block.split('==')[0];
  expect(blocks.map(name).sort()).toEqual(permitted);
  const pinned = new Map(readFileSync(lockPath, 'utf8').trimEnd().split(/\n(?=\S)/).map(block => [name(block), block]));
  for (const block of blocks) {
    expect(block).toMatch(/--hash=sha256:[a-f0-9]{64}/);
    expect(block).toBe(pinned.get(name(block))!);
  }
});

test('strict condition staging rejects a wrong committed test before writing build inputs', async () => {
  const { dir, prepare } = await pytestFixture({ wrongBlob: true });
  expect(prepare).toThrow(/pinned upstream test digest/i);
  expect(existsSync(dir)).toBe(false);
});

test('strict condition staging rejects a changed stock lock before writing build inputs', async () => {
  const { dir, prepare } = await pytestFixture({ wrongLock: true });
  expect(prepare).toThrow(/pinned dependency lock/i);
  expect(existsSync(dir)).toBe(false);
});
