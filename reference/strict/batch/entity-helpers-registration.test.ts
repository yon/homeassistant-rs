import { expect, spyOn, test } from 'bun:test';
import { strict as assert } from 'node:assert';
import * as childProcess from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { enrolled, type CohortCase, verifyCohortInventory } from './cohort';
import { sha256 } from './evidence';
import { stagePytestInputs } from './images';
import { selectExecutableSuite, selectSuite, suiteInfo } from './suites';

const suite: string = 'entity-helpers';
const target = 'tests/helpers/test_config_validation.py';
const testDigest = 'e8cebb6a3656c41a3dee9239581f2fc866b1abe0641cc39f91f867482407059a';
// Independent ordered pins from the stock collection, #158 manifest and direct stock call inventory.
const collectionPin = 'f8aa45beabfffe40943578ce5162e1c355dc8d00185a81bc5e98d656b857b0bf';
const enrollmentPin = '3074ec6028d6dd7fe7f63334e90a37abc2a3f9f9e3293f141d1222635e6b97cc';
const outsidePin = 'c6e03dd91794f00b18656eefa4838f1d6cda283b94fe3690981cfe466cde3a79';
const manifestPin = 'a671d9b95e5059d14ab93887c6d703888b130965dc199d812c106dd1314f114c';
const deferredIds = [
  `${target}::test_comp_entity_ids_invalid_message[entity_service_schema-string]`,
  `${target}::test_comp_entity_ids_invalid_message[entity_service_schema-list]`,
  `${target}::test_comp_entity_ids_invalid_message[script_schema-target]`,
];
const orderedDigest = (ids: readonly string[]) => sha256(JSON.stringify(ids));

test('registers only the 52 direct entity helpers and explicitly defers the three caller cases', () => {
  const info = suiteInfo(selectSuite(suite));
  expect(info).toMatchObject({ status: 'registered-disabled', target, testDigest, cases: 550, metadata: 0, catalog: null });
  assert('cohort' in info && Array.isArray(info.cohort), 'Missing reviewed entity helper cohort');
  const cohort: readonly CohortCase[] = info.cohort;
  const collected = cohort.map(item => item.nodeId);
  const selected = cohort.filter(enrolled).map(item => item.nodeId);
  expect(orderedDigest(collected)).toBe(collectionPin);
  expect(selected).toHaveLength(52);
  expect(orderedDigest(selected)).toBe(enrollmentPin);
  expect(sha256(cohort.filter(item => item.credit !== 'outside').map(item => `${item.nodeId}\n`).join('')))
    .toBe(manifestPin);
  const { outside, ...credit } = verifyCohortInventory(cohort, collected, selected);
  expect(credit).toEqual({ behavior: 52, metadata: 0, deferred: deferredIds });
  expect(outside).toHaveLength(495);
  expect(orderedDigest(outside)).toBe(outsidePin);

  for (const deferred of deferredIds) {
    expect(() => verifyCohortInventory(cohort, collected, [deferred, ...selected.slice(1)]))
      .toThrow(/executed cases differ/i);
  }
  expect(() => verifyCohortInventory(cohort, collected.slice(1), selected)).toThrow(/collection order changed/i);
  expect(() => verifyCohortInventory(cohort, collected, [...selected].reverse())).toThrow(/executed cases differ/i);
});

const disabled = 'Batch suite entity-helpers is registered but not yet enabled';

test('the disabled helper suite cannot stage Python inputs', () => {
  const command = spyOn(childProcess, 'execFileSync').mockImplementation(() => { throw new Error('Started staging'); });
  try {
    expect(() => stagePytestInputs('unused-stage', 'unused-upstream', suite as ReturnType<typeof selectSuite>))
      .toThrow(disabled);
    expect(command).not.toHaveBeenCalled();
  } finally {
    command.mockRestore();
  }
});

test('the disabled helper suite cannot start a CLI run or touch a receipt', () => {
  const scratch = mkdtempSync(join(tmpdir(), 'ha-entity-helpers-registration-'));
  try {
    const output = join(scratch, 'receipt.json');
    const before = '{"existing":true}\n';
    writeFileSync(output, before);
    const result = Bun.spawnSync([process.execPath, join(import.meta.dir, 'run.ts'), '--suite', suite,
      '--candidate', join(scratch, 'no-candidate'), '--upstream', join(scratch, 'no-upstream'),
      '--stock-trace', join(scratch, 'no-stock'), '--output', output], {
      env: { ...process.env, PATH: scratch }, timeout: 5_000,
    });
    expect(result.exitCode).toBe(1);
    expect(result.stdout.toString()).toBe('');
    expect(result.stderr.toString()).toContain(disabled);
    expect(readFileSync(output, 'utf8')).toBe(before);
    expect(existsSync(join(scratch, '.receipt.json.lock'))).toBe(false);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
});

const existing = [
  ['units', 'tests/util/test_unit_conversion.py', 256, 31, 2590],
  ['template', 'tests/components/template/test_validators.py', 879, 0, 881],
  ['unit-system', 'tests/util/test_unit_system.py', 211, 23, 427],
  ['scaling', 'tests/util/test_scaling.py', 60, 0, 87],
  ['conditions', target, 550, 0, 303],
] as const;

test.each(existing)('%s keeps its executable registration', (name, path, cases, metadata, calls) => {
  expect(selectExecutableSuite(name)).toBe(name);
  expect(suiteInfo(name)).toMatchObject({ status: 'executable', target: path, cases, metadata, calls });
});
