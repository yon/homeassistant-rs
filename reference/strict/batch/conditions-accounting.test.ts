import { expect, test } from 'bun:test';
import { strict as assert } from 'node:assert';
import { enrolled } from './cohort';
import { conditionsCohort } from './conditions-cohort';
import * as evidence from './evidence';
import { phases } from './protocol';

type Receipt = Pick<evidence.StrictRun, 'runId' | 'exitCode'> & { observationJsonl: string };
type Account = (receipt: Receipt) => {
  collected: number;
  selected: number;
  outside: readonly string[];
  phaseCount: number;
  callLines: readonly string[];
};

function accounting(): Account {
  const account: unknown = Reflect.get(evidence, 'accountConditionObservations');
  assert(typeof account === 'function', 'Missing shared condition observation accounting');
  return account as Account;
}

const lanes = [
  ['stock', '10000000-0000-4000-8000-000000000000'],
  ['strict', '20000000-0000-4000-8000-000000000000'],
] as const;
const ids = conditionsCohort.map(item => item.nodeId);
const selected = conditionsCohort.filter(enrolled).map(item => item.nodeId);
const outside = conditionsCohort.filter(item => item.credit === 'outside').map(item => item.nodeId);
const [first, pair] = [selected[0], selected[47]];

type RunId = typeof lanes[number][1];

function fixture(runId: RunId) {
  const header = { v: 1, run_id: runId };
  const identity = (node_id: string) => ({ node_id, case_id: `${runId}:${ids.indexOf(node_id) + 1}` });
  // Keep one captured state-input and result shape. The selection and ordered
  // 47 single / 128 double call pattern are real; repeating the payload is synthetic.
  const input = { condition: 'state', entity_id: 'light.a', state: 'on' };
  const value = [{ ...input, entity_id: ['light.a'], match: 'all' }];
  const trace = (nodeId: string, seq: number) => ({ ...header, ...identity(nodeId),
    kind: 'trace' as const, phase: 'call', seq, op: 'condition.normalize',
    args: { schema: 'conditions', input }, result: { ok: { value, templates: [] } },
  });
  const block = (nodeId: string, calls: number) => phases.flatMap(phase => {
    const report = { ...header, ...identity(nodeId), kind: 'phase' as const, phase, outcome: 'passed', xfail: false };
    return phase === 'call' ? [...Array.from({ length: calls }, (_, i) => trace(nodeId, i + 1)), report] : [report];
  });
  return {
    inventory: { ...header, kind: 'inventory', cases: ids.map(identity) },
    blocks: selected.map((nodeId, i) => block(nodeId, i < 47 ? 1 : 2)),
    end: { ...header, kind: 'end', status: 0, imports: [], errors: [] },
    trace, block,
  };
}

type Fixture = ReturnType<typeof fixture>;
function receipt(runId: RunId, { inventory, blocks, end }: Fixture): Receipt {
  const observationJsonl = [inventory, ...blocks.flat(), end].map(item => {
    const json = JSON.stringify(item);
    return `${item.kind === 'trace' ? json.replace('"args":', '"args": ') : json}\n`;
  }).join('');
  return { runId, exitCode: 0, observationJsonl };
}

for (const [lane, runId] of lanes) {
  test(`${lane} accounts for the full collection but requires phases and calls only for the selection`, () => {
    const input = receipt(runId, fixture(runId));
    const accounted = accounting()(input);
    expect(accounted).toMatchObject({ collected: 550, selected: 175, phaseCount: 525 });
    expect(outside).toHaveLength(375);
    expect(accounted.outside).toEqual(outside);
    const capturedCalls = input.observationJsonl.trimEnd().split('\n').filter(line => JSON.parse(line).kind === 'trace');
    expect(capturedCalls).toHaveLength(303);
    expect(accounted.callLines).toEqual(capturedCalls);
  });
}

function reject(edit: (run: Fixture) => void, reason: RegExp) {
  // A missing accounting entry point is a failure of the test, never a rejection pass.
  const account = accounting();
  const runId = lanes[0][1];
  const run = fixture(runId);
  edit(run);
  expect(() => account(receipt(runId, run))).toThrow(reason);
}

test('collection must include outside IDs even when every selected case ran', () => {
  reject(run => { run.inventory.cases = run.inventory.cases.filter(item => item.node_id !== outside[0]); }, /inventory|collection/i);
});

test('matching collection size cannot hide two outside IDs trading places', () => {
  reject(({ inventory: { cases } }) => { [cases[0], cases[1]] = [cases[1], cases[0]]; }, /inventory|collection/i);
});

test('equal totals cannot credit an outside case in place of a selected one', () => {
  reject(run => { run.blocks[0] = run.block(outside[0], 1); }, /executed|case order|enrollment|outside/i);
});

test('the same phase count cannot hide a duplicate phase replacing teardown', () => {
  reject(({ blocks }) => { blocks[0][3] = blocks[0][2]; }, /phase|teardown/i);
});

test('a skipped selected phase cannot earn credit', () => {
  reject(({ blocks }) => {
    const report = blocks[0][2];
    assert(report.kind === 'phase');
    report.outcome = 'skipped';
  }, /skip/i);
});

test('an extra direct call cannot replace the second call of a comparison case', () => {
  reject(run => {
    run.blocks[0] = run.block(first, 2);
    run.blocks[47] = run.block(pair, 1);
  }, /(?=.*(?:call|trace))(?=.*(?:count|missing|unexpected|extra|expected))/i);
});

test('a comparison case cannot report its second call before its first', () => {
  reject(({ blocks }) => { [blocks[47][1], blocks[47][2]] = [blocks[47][2], blocks[47][1]]; }, /sequence|order/i);
});
