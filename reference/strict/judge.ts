import { strict as assert } from 'node:assert';
import pin from '../manifest.json';

export type Receipt = Record<'lane'|'operation'|'run'|'request'|'artifact'|'revision'|'instance',string>;
export const digest = (data: string) => new Bun.CryptoHasher('sha256').update(data).digest('hex');

export function checkCases(ids: string[], phases: unknown[]) {
  assert(ids.length && new Set(ids).size === ids.length, 'Invalid inventory');
  const seen = new Set(phases.map(row => Array.isArray(row) ? row[0] : null));
  for (const id of ids) assert(seen.has(id), `Missing case: ${id}`);
  for (const id of ids) {
    const rows = phases.filter(row => Array.isArray(row) && row[0] === id);
    assert.deepEqual(rows, ['setup', 'call', 'teardown'].map(phase => [id, phase, 'passed', false]),
      `Missing or unexpected outcome for ${id}`);
  }
  assert.equal(phases.length, ids.length * 3, 'Unexpected tests');
}

export function checkEvidence(expected: Receipt, stock: unknown,
  evidence: {receipt: Receipt; raw: unknown; presented: unknown}) {
  assert.deepEqual(evidence.receipt, expected, 'Foreign receipt');
  assert(stock && typeof stock === 'object');
  assert.deepEqual(evidence.raw, stock, 'Rust output disagrees with stock');
  assert.deepEqual(evidence.presented, evidence.raw, 'Adapter changed the result');
}

export function extract(source: string) {
  assert.equal(digest(source), pin.testSha256, 'Wrong test source digest');
  // Export only reviewed function bodies. Keep the dictionary assertion at
  // its original export line and pad the new suite to its upstream lines.
  const lines = source.split('\n');
  const test = lines.slice(1067, 1099).join('\n') + '\n';
  assert.equal(digest(test), 'c88ff72f67301805ef2dc4385d40c4735ed889932aec8e8dc90eaec209c03fb1');
  const suite = lines.slice(1585, 1610).join('\n') + '\n';
  assert.equal(digest(suite), '233fc44cbe7a76eeddac44ba8f48dabfeed0675092f72c02fb56c2cb266102a8');
  return test + '\n'.repeat(1586 - test.split('\n').length) + suite;
}
