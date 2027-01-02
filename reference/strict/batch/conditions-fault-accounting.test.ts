import { expect, test } from 'bun:test';
import { strict as assert } from 'node:assert';
import { enrolled } from './cohort';
import { conditionsCohort, conditionsTarget } from './conditions-cohort';
import { accountConditionObservations, type Failure, type Observation, type Phase } from './evidence';
import { phases } from './protocol';

type FailureRow = { nodeId: string; failure: Failure };
type Account = (
  receipt: Parameters<typeof accountConditionObservations>[0],
  lane?: Parameters<typeof accountConditionObservations>[1],
  expectedFailures?: readonly FailureRow[],
) => ReturnType<typeof accountConditionObservations> & { failures: readonly FailureRow[] };
const account = accountConditionObservations as Account;

const runId = '30000000-0000-4000-8000-000000000000';
const selected = conditionsCohort.filter(enrolled).map(item => item.nodeId);
const [peer, direct, comparison] = [selected[0], selected[1], selected[47]];
const failure = (line: number): Failure => ({ type: 'AssertionError', path: conditionsTarget, line });
const first = { nodeId: direct, failure: failure(101) };
const second = { nodeId: comparison, failure: failure(202) };
const expectedFailures = [second, first] as const;

function fixture(fault = true) {
  const header = { v: 1, run_id: runId } as const;
  const cases = conditionsCohort.map(({ nodeId }, index) => ({ node_id: nodeId, case_id: `${runId}:${index + 1}` }));
  const targets = new Map(expectedFailures.map(row => [row.nodeId, row.failure]));
  const rows: Observation[] = [{ ...header, kind: 'inventory', cases }];
  // Same state reply shape and single/double call schedule as the captured
  // receipt. Payload repeats and assertion line numbers are synthetic.
  const input = { condition: 'state', entity_id: 'light.a', state: 'on' };
  const value = [{ ...input, entity_id: ['light.a'], match: 'all' }];
  for (const [index, nodeId] of selected.entries()) {
    const identity = cases.find(item => item.node_id === nodeId);
    assert(identity);
    for (const phase of phases) {
      if (phase === 'call') {
        for (let seq = 1; seq <= (index < 47 ? 1 : 2); seq += 1) {
          rows.push({ ...header, ...identity, kind: 'trace', phase, seq, op: 'condition.normalize',
            args: { schema: 'conditions', input }, result: { ok: { value, templates: [] } } });
        }
      }
      const failed = fault && phase === 'call' ? targets.get(nodeId) : undefined;
      rows.push({ ...header, ...identity, kind: 'phase', phase, outcome: failed ? 'failed' : 'passed', xfail: false,
        ...(failed ? { failure: { ...failed } } : {}) });
    }
  }
  return { rows, end: { ...header, kind: 'end', status: fault ? 1 : 0, imports: [], errors: [] }, exitCode: fault ? 1 : 0 };
}

type Fixture = ReturnType<typeof fixture>;
function receipt({ rows, end, exitCode }: Fixture) {
  const observationJsonl = [...rows, end].map(item => {
    const json = JSON.stringify(item);
    return `${item.kind === 'trace' ? json.replace('"args":', '"args": ') : json}\n`;
  }).join('');
  return { runId, exitCode, observationJsonl };
}

function report({ rows }: Fixture, nodeId: string, phase: Phase) {
  const row = rows.find(item => item.kind === 'phase' && item.node_id === nodeId && item.phase === phase);
  assert(row?.kind === 'phase');
  return row;
}

function reject(edit: (run: Fixture) => void, reason: RegExp) {
  const run = fixture();
  edit(run);
  const input = receipt(run);
  expect(() => account(input, 'strict', expectedFailures)).toThrow(reason);
}

test('a fault attempt reports the exact failed calls in receipt order with every original call line', () => {
  const input = receipt(fixture());
  const accounted = account(input, 'strict', expectedFailures);
  expect(accounted.phaseCount).toBe(525);
  expect(accounted.failures).toEqual([first, second]);
  const originalCalls = input.observationJsonl.trimEnd().split('\n').filter(line => JSON.parse(line).kind === 'trace');
  expect(originalCalls).toHaveLength(303);
  expect(accounted.callLines).toEqual(originalCalls);
});

test('stock and clean strict receipts report no failed calls without a fault plan', () => {
  const input = receipt(fixture(false));
  expect(account(input, 'stock', []).failures).toEqual([]);
  expect(account(input).failures).toEqual([]);
});

const wrongLocations = [
  ['exception type', { type: 'ValueError' }],
  ['source path', { path: 'tests/helpers/other.py' }],
  ['source line', { line: 203 }],
] as const;
for (const [field, change] of wrongLocations) {
  test(`an expected call failure cannot change its ${field}`, () => {
    reject(run => { report(run, comparison, 'call').failure = { ...second.failure, ...change }; },
      /wrong mutant assertion location or type/i);
  });
}

test('a passing call cannot satisfy an expected failure', () => {
  reject(run => {
    const call = report(run, comparison, 'call');
    call.outcome = 'passed';
    delete call.failure;
  }, /expected mutant assertion did not fail/i);
});

test('an unlisted peer must pass even if it fails at a designated assertion location', () => {
  reject(run => {
    const call = report(run, peer, 'call');
    call.outcome = 'failed';
    call.failure = { ...first.failure };
  }, /unexpected peer failure/i);
});

for (const [phase, reason] of [
  ['setup', /unexpected peer failure/i],
  ['teardown', /expected mutant assertion did not fail/i],
] as const) {
  test(`${phase} failure cannot substitute for an expected call failure`, () => {
    reject(run => {
      const call = report(run, direct, 'call');
      call.outcome = 'passed';
      delete call.failure;
      const other = report(run, direct, phase);
      other.outcome = 'failed';
      other.failure = { ...first.failure };
    }, reason);
  });
}

test('an expected failed call cannot be skipped', () => {
  reject(run => {
    const call = report(run, comparison, 'call');
    call.outcome = 'skipped';
    delete call.failure;
  }, /unexpected skip/i);
});

test('an expected failed call cannot be marked xfail', () => {
  reject(run => { report(run, comparison, 'call').xfail = true; }, /unexpected xfail/i);
});

test('an assertion failure does not excuse a missing teardown report', () => {
  reject(run => { run.rows.splice(run.rows.indexOf(report(run, comparison, 'teardown')), 1); }, /teardown/i);
});

test('a failed comparison still requires its second call', () => {
  reject(({ rows }) => {
    const index = rows.findIndex(row => row.kind === 'trace' && row.node_id === comparison && row.seq === 2);
    assert(index >= 0);
    rows.splice(index, 1);
  }, /wrong condition call count/i);
});

test('required call failures cannot finish with a passing pytest status', () => {
  reject(run => { run.end.status = run.exitCode = 0; }, /wrong pytest status/i);
});

test('the fault process exit status must match pytest', () => {
  reject(run => { run.exitCode = 0; }, /wrong process exit status/i);
});
