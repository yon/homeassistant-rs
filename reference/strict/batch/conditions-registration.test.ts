import { expect, test } from 'bun:test';
import { strict as assert } from 'node:assert';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { enrolled, type CohortCase, verifyCohortInventory } from './cohort';
import { sha256 } from './evidence';
import { selectSuite, suiteInfo } from './suites';

const target = 'tests/helpers/test_config_validation.py';
const testDigest = 'e8cebb6a3656c41a3dee9239581f2fc866b1abe0641cc39f91f867482407059a';
// Keep independent, ordered stock pins available in an ordinary checkout.
// The archive replay checks the real bytes and IDs against them separately.
const collectionPin = 'f8aa45beabfffe40943578ce5162e1c355dc8d00185a81bc5e98d656b857b0bf';
const enrollmentPin = 'a018daace8c2374d4442fe2c25462ee64b5703844b7ac8f92d52d731e409b502';
const outsidePin = '53f47cac1f40cea6b40270e012932d13f33383d33da4f8bcb84a7baa2558869b';
const orderedDigest = (ids: readonly string[]) => sha256(JSON.stringify(ids));

const existingSuites = [
  ['units', 'tests/util/test_unit_conversion.py'],
  ['template', 'tests/components/template/test_validators.py'],
  ['scaling', 'tests/util/test_scaling.py'],
  ['unit-system', 'tests/util/test_unit_system.py'],
] as const;

test.each(existingSuites)('the runner still selects %s and its own test module', (name, path) => {
  expect(suiteInfo(selectSuite(name)).target).toBe(path);
});

test('an unregistered suite is rejected rather than defaulting to a known suite', () => {
  expect(() => selectSuite('conditions-typo')).toThrow(/unknown batch suite/i);
});

function conditions() {
  return suiteInfo(selectSuite('conditions'));
}

test('the runner registers conditions with the unchanged module and no collection catalog', () => {
  expect(conditions()).toMatchObject({ target, testDigest, cases: 550, metadata: 0, catalog: null });
});

function registeredCohort(): readonly CohortCase[] {
  const info = conditions();
  assert('cohort' in info && Array.isArray(info.cohort), 'The conditions suite has no reviewed cohort');
  return info.cohort;
}

test('the conditions registration accounts for all 550 IDs and credits exactly the 175 enrolled IDs', () => {
  const cohort = registeredCohort();
  const collected = cohort.map(item => item.nodeId);
  const selected = cohort.filter(enrolled).map(item => item.nodeId);
  expect(collected).toHaveLength(550);
  expect(selected).toHaveLength(175);
  expect(orderedDigest(collected)).toBe(collectionPin);
  expect(orderedDigest(selected)).toBe(enrollmentPin);
  const { outside, ...credit } = verifyCohortInventory(cohort, collected, selected);
  expect(credit).toEqual({ behavior: 175, metadata: 0, deferred: [] });
  expect(outside).toHaveLength(375);
  expect(orderedDigest(outside)).toBe(outsidePin);

  // A real collected but uncredited case cannot replace an enrolled one.
  expect(() => verifyCohortInventory(cohort, collected, [outside[0], ...selected.slice(1)]))
    .toThrow(/executed.*inventory/i);
});

function conditionCommand(suite: string, stock: string | undefined, verify: (result: {
  exitCode: number | null; stderr: string; stdout: string; output: string; lock: string;
}) => void) {
  const scratch = mkdtempSync(join(tmpdir(), 'ha-conditions-registration-'));
  try {
    const output = join(scratch, 'receipt.json');
    const trace = join(scratch, 'reviewed-stock.jsonl');
    writeFileSync(output, '{"stale":true}\n');
    if (stock !== undefined) writeFileSync(trace, stock);
    const result = Bun.spawnSync([process.execPath, join(import.meta.dir, 'run.ts'), '--suite', suite,
      '--candidate', join(import.meta.dir, '../../..'), '--upstream', join(scratch, 'no-upstream'),
      '--stock-trace', trace, '--output', output], { timeout: 5_000 });
    verify({ exitCode: result.exitCode, stderr: result.stderr.toString(), stdout: result.stdout.toString(),
      output, lock: join(scratch, '.receipt.json.lock') });
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

test('the condition CLI validates stock content before preparing lanes', () => {
  const run_id = '00000000-0000-4000-8000-000000000001';
  const unrelatedStock = `${JSON.stringify({ v: 1, kind: 'inventory', run_id, cases: [] })}\n`;
  conditionCommand('conditions', unrelatedStock, ({ exitCode, stderr, stdout, output, lock }) => {
    expect({ exitCode, stdout, wroteReceipt: existsSync(output), leftLock: existsSync(lock) })
      .toEqual({ exitCode: 1, stdout: '', wroteReceipt: false, leftLock: false });
    expect(stderr).toMatch(/wrong reviewed stock content/i);
  });
});

test('missing condition stock leaves neither a fresh receipt nor a stale result', () => {
  conditionCommand('conditions', undefined, ({ exitCode, stderr, stdout, output, lock }) => {
    expect({ exitCode, stdout, wroteReceipt: existsSync(output), leftLock: existsSync(lock) })
      .toEqual({ exitCode: 1, stdout: '', wroteReceipt: false, leftLock: false });
    expect(stderr).toMatch(/ENOENT[^\n]*reviewed-stock\.jsonl|reviewed-stock\.jsonl[^\n]*ENOENT/i);
  });
});

test('an unsupported CLI choice is rejected before the writer touches the output', () => {
  conditionCommand('conditions-typo', undefined, ({ exitCode, stderr, stdout, output, lock }) => {
    expect({ exitCode, stdout, receipt: readFileSync(output, 'utf8'), leftLock: existsSync(lock) })
      .toEqual({ exitCode: 1, stdout: '', receipt: '{"stale":true}\n', leftLock: false });
    expect(stderr).toMatch(/unknown batch suite/i);
  });
});
