import { expect, test } from 'bun:test';
import { checkCases, checkEvidence, extract } from './judge';
import pin from '../manifest.json';

const receipt = { lane: 'strict', operation: 'State.as_dict', run: 'run', request: 'request', artifact: 'build', revision: 'rev', instance: 'container' };
const raw = {
  "entity_id": "happy.happy",
  "state": "on",
  "attributes": {
    "pig": "dog"
  },
  "last_changed": "1984-12-08T12:00:00",
  "last_reported": "1984-12-08T12:00:00",
  "last_updated": "1984-12-08T12:00:00",
  "context": {
    "id": "01ARZ3NDEKTSV4RRFFQ69G5FAV",
    "parent_id": null,
    "user_id": null
  }
};
const evidence = { receipt, raw, presented: raw };
const ids = ['case[a]', 'case[b]'];
const phases = ids.flatMap(id => ['setup', 'call', 'teardown'].map(when => [id, when, 'passed', false]));

test('accept each exact case once with complete matching observations', () => {
  checkCases(ids, phases);
  checkEvidence(receipt, raw, evidence);
});
for (const [reason, rows] of Object.entries({
  xfail: phases.with(1, [ids[0], 'call', 'skipped', true]), empty: [], omittedParameter: phases.slice(0, 3), duplicate: [...phases, ...phases],
  missingTeardown: phases.slice(0, -1), skip: phases.with(1, [ids[0], 'call', 'skipped', false]),
  xpass: phases.with(1, [ids[0], 'call', 'passed', true]),
})) test(`reject ${reason}`, () => expect(() => checkCases(ids, rows)).toThrow());

test('identify a replaced parameter even when the count is right', () => {
  const first = phases.slice(0, 3);
  expect(() => checkCases(ids, [...first, ...first])).toThrow('case[b]');
});

test('matching wrong outputs still disagree with stock', () => {
  const wrong = { ...raw, state: 'off' };
  expect(() => checkEvidence(receipt, raw, {receipt, raw: wrong, presented: wrong})).toThrow();
});

test('reject evidence from another run or build', () => {
  for (const field of Object.keys(receipt)) {
    expect(() => checkEvidence(receipt, raw, { ...evidence, receipt: { ...receipt, [field]: 'other' } })).toThrow();
  }
});

test('reject repaired, missing and altered output even when assertions pass', () => {
  for (const change of [{ raw: { context: raw.context } }, { raw: undefined }, { presented: {} },
    { presented: { ...raw, context: { user_id: 'null' } } }]) {
    expect(() => checkEvidence(receipt, raw, { ...evidence, ...change })).toThrow();
  }
});

test('reject a changed upstream file before exporting an assertion', () => {
  expect(() => extract(`def ${pin.test.split('::')[1]}(): pass`)).toThrow(/source digest/);
});

import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { checkedAdapter } from './images';
import { requireReports } from './reports';

test('a candidate cannot repair parent_id in the Rust process adapter', () => {
  const adapter = readFileSync(join(import.meta.dir, '../../crates/ha-core/examples/state_dict.rs'), 'utf8');
  const repair = adapter.replace('&state.as_naive_dict()',
    '&{ let mut dict = state.as_naive_dict(); dict["context"]["parent_id"] = Value::Null; dict }');
  expect(() => checkedAdapter(repair)).toThrow('trusted State adapter');
});

for (const name of ['strict-result.json', 'reference-result.json']) {
  test(`reject a lone ${name} before uploading`, () => {
    const dir = mkdtempSync(join(tmpdir(), 'evidence-'));
    try {
      writeFileSync(join(dir, name), '{}');
      expect(() => requireReports(dir)).toThrow(/ENOENT/);
    } finally { rmSync(dir, {recursive:true, force:true}); }
  });
}

test('publication rejects reused control IDs and receipts from a different attempt', () => {
  const dir = mkdtempSync(join(tmpdir(), 'runs-'));
  const attempt = (run: string) => ({run, receipt: {...receipt, run}});
  const report = {
    dependency: {run:'dependency'}, noBinding: {run:'noBinding'}, missing: {run:'missing'},
    good: attempt('good'), broken: attempt('broken'), repaired: attempt('repaired'), caught: attempt('caught'),
  };
  function verify(value: unknown) {
    writeFileSync(join(dir, 'strict-result.json'), JSON.stringify(value));
    requireReports(dir);
  }
  try {
    writeFileSync(join(dir, 'reference-result.json'), '{}');
    verify(report);
    expect(() => verify({...report, broken: attempt('good')})).toThrow('Duplicate run');
    expect(() => verify({...report, missing: {}})).toThrow('Missing run');
    expect(() => verify({...report, caught: {...report.caught, receipt: report.good.receipt}})).toThrow('Foreign receipt');
  } finally { rmSync(dir, {recursive:true, force:true}); }
});
