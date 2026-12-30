import { expect, test } from 'bun:test';
import { type CohortCase, verifyCohortInventory, verifyMembershipCalls } from './cohort';
import type { Trace } from './evidence';

const path = 'tests/util/test_unit_system.py';
const metric = `${path}::test_metric_converted_units[area]`;
const invalid = `${path}::test_invalid_units`;
const asyncId = `${path}::test_imperial_deprecated_log_warning`;
const inventory = [
  { nodeId: invalid, credit: 'behavior' },
  { nodeId: metric, credit: 'metadata' },
  { nodeId: asyncId, credit: 'deferred' },
] satisfies CohortCase[];

test('collection sees the original order and reports the exact async deferral without awarding proof', () => {
  expect(verifyCohortInventory(inventory, [invalid, metric, asyncId], [invalid, metric]))
    .toEqual({ behavior: 1, metadata: 1, deferred: [asyncId], outside: [] });
  expect(() => verifyCohortInventory(inventory, [metric, invalid, asyncId], [invalid, metric])).toThrow(/collection order/i);
  expect(() => verifyCohortInventory(inventory, [invalid, metric], [invalid, metric])).toThrow(/collection/i);
});

test('runner cannot quietly execute the deferred fixture, drop membership, or replace a case with a duplicate', () => {
  for (const executed of [[invalid, metric, asyncId], [invalid], [invalid, invalid], [metric, invalid]]) {
    expect(() => verifyCohortInventory(inventory, [invalid, metric, asyncId], executed)).toThrow(/executed.*inventory/i);
  }
});

const runId = 'de468182-b550-4473-b64c-a0bf55e8d288';
// Three calls from the independently observed metric area membership case.
const area = (seq: number, original: string, converted: string | null): Trace => ({
  v: 1, kind: 'trace', run_id: runId, case_id: `${runId}:110`, node_id: metric,
  phase: 'call', seq, op: 'unit_system.converted_unit',
  args: { system: 'metric', device_class: 'area', original_unit: original },
  result: { ok: converted },
});
const stock = [area(1, 'ha', null), area(2, 'm²', null), area(3, 'mi²', 'km²')];

test('different set iteration order still compares every membership input and result exactly once', () => {
  expect(() => verifyMembershipCalls(stock, [area(1, 'mi²', 'km²'), area(2, 'ha', null), area(3, 'm²', null)])).not.toThrow();
  expect(() => verifyMembershipCalls(stock, [area(1, 'mi²', 'km²'), area(2, 'ha', null), area(3, 'ha', null)]))
    .toThrow(/membership.*input|membership.*multiplicity/i);
});

test('equal result counts cannot hide swapped replies or a call from another case', () => {
  expect(() => verifyMembershipCalls(stock, [area(1, 'mi²', null), area(2, 'ha', 'km²'), area(3, 'm²', null)]))
    .toThrow(/membership.*result/i);
  expect(() => verifyMembershipCalls(stock, [{ ...stock[0], node_id: invalid }, ...stock.slice(1)]))
    .toThrow(/membership.*case/i);
});
