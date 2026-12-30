import { afterEach, beforeEach, expect, test } from 'bun:test';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { buildRust } from './images';
import type { Suite } from './suites';

const root = join(import.meta.dir, '../../..');
const core = 'crates/ha-core';
const adaptersDir = `${core}/examples/unit_batch`;
const scalingSource = 'pub fn fixture() -> i64 { 41 }\n';
const digest = (data: Buffer | string) => createHash('sha256').update(data).digest('hex');
let scratch: string;
let candidate: string;
let revision: string;

beforeEach(() => {
  scratch = mkdtempSync(join(tmpdir(), 'ha-batch-stage-test-'));
  candidate = join(scratch, 'candidate');
  mkdirSync(join(candidate, core, 'src'), { recursive: true });
  for (const path of ['Cargo.toml', `${core}/Cargo.toml`]) {
    copyFileSync(join(root, path), join(candidate, path));
  }
  writeFileSync(join(candidate, core, 'src/lib.rs'), 'pub mod scaling;\n');
  writeFileSync(join(candidate, core, 'src/scaling.rs'), scalingSource);
  const env = { ...process.env };
  delete env.GIT_DIR;
  delete env.GIT_WORK_TREE;
  delete env.GIT_INDEX_FILE;
  const git = (...args: string[]) => execFileSync('git', ['-C', candidate, ...args], { encoding: 'utf8', env });
  git('init', '-q', '--template=');
  git('add', '.');
  revision = git('write-tree').trim();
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

function stage(dir: string, suite: Suite, mutation?: Parameters<typeof buildRust>[4], build = buildRust) {
  // Stop at the process boundary. Only the real checker prepares the build inputs.
  const original = { PATH: process.env.PATH, GIT_DIR: process.env.GIT_DIR,
    GIT_WORK_TREE: process.env.GIT_WORK_TREE, GIT_INDEX_FILE: process.env.GIT_INDEX_FILE };
  const path = original.PATH;
  process.env.PATH = `${scratch}:${path ?? ''}`;
  delete process.env.GIT_DIR;
  delete process.env.GIT_WORK_TREE;
  delete process.env.GIT_INDEX_FILE;
  try {
    return build(dir, candidate, revision, suite, mutation);
  } finally {
    for (const [key, value] of Object.entries(original)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
}

test.each([
  ['units', 'units.rs'],
  ['template', 'template.rs'],
  ['scaling', 'scaling.rs'],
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

async function judgeWithout(...adapters: string[]) {
  // Copy the judge so the missing-source control cannot alter the checkout.
  const judge = join(scratch, 'judge');
  const batch = join(judge, 'reference/strict/batch');
  cpSync(import.meta.dir, batch, { recursive: true });
  for (const file of ['Cargo.toml', `${core}/Cargo.toml`, 'reference/manifest.json', 'reference/strict/core.lock']) {
    const dest = join(judge, file);
    mkdirSync(dirname(dest), { recursive: true });
    copyFileSync(join(root, file), dest);
  }
  for (const file of adapters) rmSync(join(batch, file));
  const { buildRust: build } = await import(join(batch, 'images.ts')) as typeof import('./images');
  return build;
}

test('a scaling build needs no other trusted adapter', async () => {
  const build = await judgeWithout('units.rs', 'template.rs');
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
