import { expect, test } from 'bun:test';
import { faultCallInventory, type FaultExpectation, sha256, type Trace } from './evidence';
import { applyMutation } from './images';
import { checkBatchMessage } from './protocol';
import { selectSuite, suiteInfo } from './suites';

const runId = '10000000-0000-4000-8000-000000000000';
const nodeId = 'tests/util/test_scaling.py::test_scale_to_ranged_value_large[50-127.5-128]';
const call = { v: 1, kind: 'call', run_id: runId, case_id: `${runId}:1`, node_id: nodeId, seq: 1, phase: 'call',
  op: 'scaling.scale', args: { source: ['1', '100'], target: ['1', '255'], value: '50' } } as const;
const reply = { v: 1, kind: 'reply', run_id: runId, case_id: call.case_id, seq: 1, result: { ok: { kind: 'float', value: '127.5' } } };

test('the shared batch selects scaling with its own upstream inventory and no catalog', () => {
  const suite = selectSuite('scaling');
  expect(suiteInfo(suite)).toMatchObject({ target: 'tests/util/test_scaling.py', cases: 60, calls: 87, metadata: 0 });
  expect(checkBatchMessage(call, runId, suite)).toEqual(call);
  expect(checkBatchMessage({ ...call, seq: 2, args: { ...call.args, source: call.args.target, target: call.args.source } }, runId, suite))
    .toMatchObject({ args: { source: ['1', '255'], target: ['1', '100'] } });
  expect(() => checkBatchMessage({ ...call, op: 'units.catalog', case_id: null, node_id: null, seq: 0, phase: 'collection', args: {} }, runId, suite))
    .toThrow(/catalog/i);
  expect(() => checkBatchMessage(call, runId, 'units')).toThrow(/operation/i);
});

test('scaling rejects numeric coercion, unknown operations and fractional integer replies', () => {
  const suite = selectSuite('scaling');
  expect(checkBatchMessage(reply, runId, suite)).toEqual(reply);
  for (const wrong of [{ ...call, op: 'scaling.unknown' }, { ...call, args: { ...call.args, source: [1, '100'] } }]) {
    expect(() => checkBatchMessage(wrong, runId, suite)).toThrow(/operation|range/i);
  }
  expect(() => checkBatchMessage({ ...reply, result: { ok: { kind: 'int', value: '127.5' } } }, runId, suite)).toThrow(/numeric/i);
});

test('only the enrolled production scaling source can supply its Rust faults', () => {
  const suite = selectSuite('scaling');
  const path = 'crates/ha-core/src/scaling.rs';
  const source = 'scaling_production_expression()';
  const mutation = { path, sourceSha256: sha256(source), before: 'scaling_production_expression', after: 'changed_expression' };
  expect(applyMutation(path, source, mutation, suite)).toBe('changed_expression()');
  const other = 'crates/ha-core/src/units/arithmetic.rs';
  expect(() => applyMutation(other, source, { ...mutation, path: other }, suite)).toThrow(/production/i);
});

test('only the reviewed call after the designated failed assertion can be missing from a scaling fault', () => {
  const first: Trace = { ...call, v: 1, kind: 'trace', result: reply.result, args: { ...call.args } };
  const later = { ...first, seq: 2 };
  const peer = { ...first, node_id: `${nodeId}-peer` };
  const fault: FaultExpectation = {
    nodeId, seq: 1, failure: { path: 'tests/util/test_scaling.py', type: 'AssertionError', line: 52 },
    changed: { ok: { kind: 'float', value: '127.0' } },
  };
  expect(faultCallInventory([first, later, peer], { ...fault, omittedAfterAssertion: [2] })).toEqual([first, peer]);
  expect(() => faultCallInventory([first, later, peer], fault)).toThrow(/later calls/i);
  expect(() => faultCallInventory([first, later, peer], { ...fault, omittedAfterAssertion: [1] })).toThrow(/later calls/i);
});
