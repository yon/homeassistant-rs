import { strict as assert } from 'node:assert';
import type { Trace } from './evidence';
import { finiteFloat, stringifyExactJson } from './exact-json';

export type CohortCase = { nodeId: string; credit: 'behavior' | 'metadata' | 'deferred' | 'outside' };
export const enrolled = (item: CohortCase): item is CohortCase & { credit: 'behavior' | 'metadata' } =>
  item.credit === 'behavior' || item.credit === 'metadata';

export function verifyCohortInventory(
  reviewed: readonly CohortCase[], collected: readonly string[], executed: readonly string[],
): { behavior: number; metadata: number; deferred: readonly string[]; outside: readonly string[] } {
  const original = reviewed.map(item => item.nodeId);
  assert(original.length > 0 && new Set(original).size === original.length, 'Empty or duplicate reviewed cohort');
  assert.deepEqual(collected, original, 'Pinned collection order changed');
  const selected = reviewed.filter(enrolled);
  assert(selected.length > 0, 'Empty enrolled cohort');
  assert.deepEqual(executed, selected.map(item => item.nodeId), 'Executed cases differ from reviewed inventory');
  const behavior = selected.filter(item => item.credit === 'behavior').length;
  return { behavior, metadata: selected.length - behavior,
    deferred: reviewed.filter(item => item.credit === 'deferred').map(item => item.nodeId),
    outside: reviewed.filter(item => item.credit === 'outside').map(item => item.nodeId) };
}

export function canonical(value: unknown): string {
  // These already validated traces may contain integers wider than the wire default.
  if (typeof value === 'bigint') return value.toString();
  if (Array.isArray(value)) return `[${value.map(canonical).join(',')}]`;
  if (value !== null && typeof value === 'object' && finiteFloat(value) === undefined) {
    return `{${Object.entries(value).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0)
      .map(([key, item]) => `${JSON.stringify(key)}:${canonical(item)}`).join(',')}}`;
  }
  return stringifyExactJson(value);
}

export function membershipInput({ phase, op, args }: Trace): string {
  assert(phase === 'call' && op === 'unit_system.converted_unit', 'Invalid membership operation or phase');
  return canonical({ phase, op, args });
}

export const membershipTuple = (trace: Trace) => canonical([membershipInput(trace), trace.result]);

export function verifyMembershipCalls(stock: readonly Trace[], strict: readonly Trace[]): void {
  assert(stock.length > 0 && stock.every(trace => trace.node_id === stock[0].node_id) &&
    strict.every(trace => trace.node_id === stock[0].node_id), 'Wrong membership case');
  assert.deepEqual(strict.map(membershipInput).sort(), stock.map(membershipInput).sort(), 'Wrong membership input multiplicity');
  assert.deepEqual(strict.map(membershipTuple).sort(), stock.map(membershipTuple).sort(), 'Wrong membership result for input');
}
