import { expect, test } from 'bun:test';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import pin from '../../manifest.json';
import { enrolled } from './cohort';
import { conditionsCohort, conditionsTarget } from './conditions-cohort';
import { conditionFaultManifest, type ConditionFaultAttempt, type ConditionFaultManifest, type ConditionFaultName, type ConditionFaultPlan } from './conditions-faults';
import { type BatchEvidence, type End, type Exchange, sha256 } from './evidence';
import { conditionOperation, phases } from './protocol';
import type { ConditionObservation, ConditionStrictRun } from './relay';
import { publishCompletedBatch, stockContentSha256 } from './run';
import { suiteInfo } from './suites';

const revision = 'a'.repeat(40);
const bindingError = 'unrepresentable condition value: object';
const inputs = { condition: 'state', entity_id: 'light.a', state: 'on' };
const value = { ...inputs, entity_id: ['light.a'], match: 'all' };
const stableResult = { ok: { value: [value], templates: [] } };
const changedResult = { ok: { value: [{ ...value, match: 'any' }], templates: [] } };
const selected = conditionsCohort.filter(enrolled);

// The shape and counts mirror the upstream schedule. Repeated inputs and one
// alternate reply per fault keep the writer test independent of the archive.
const faults = conditionFaultManifest();
const resultDigest = sha256(JSON.stringify([
  [['ok'], ['value', 'templates'], ['condition', 'entity_id', 'state', 'match']], changedResult,
]));
const faultManifest: ConditionFaultManifest = {
  originalSources: faults.originalSources,
  faults: faults.faults.map(fault => ({ ...fault, expectedFailures: [fault.witness].map(({ nodeId, failure }) => ({ nodeId, failure })),
    changedCount: 1, changedSha256: sha256(JSON.stringify([[fault.witness.nodeId, fault.witness.seq, resultDigest]])) })),
};

type Run = ConditionStrictRun & { observations: ConditionObservation[]; exchanges: Exchange[] };
type Fault = { name: ConditionFaultName; run: Run; sources: ConditionFaultAttempt['sources'] };
type Batch = {
  suite: 'conditions';
  stock: BatchEvidence['stock'] & { observationSha256: string };
  clean: Run;
  caughtCore: Run;
  caughtBinding?: Run;
  faults: Fault[];
};
const id = (index: number) => `40000000-0000-4000-8000-${index.toString(16).padStart(12, '0')}`;
const image = (index: number) => `sha256:${index.toString(16).repeat(64)}`;
const jsonl = (rows: readonly ConditionObservation[]) => `${rows.map(row => JSON.stringify(row)).join('\n')}\n`;
function createRun(index: number, attempt?: ConditionFaultPlan | 'caught-core' | 'caught-binding'): Run {
  const runId = id(index);
  const header = { v: 1, run_id: runId } as const;
  const cases = conditionsCohort.map(({ nodeId }, order) => ({ node_id: nodeId, case_id: `${runId}:${order + 1}` }));
  const identities = new Map(cases.map(item => [item.node_id, item]));
  const observations: ConditionObservation[] = [{ ...header, kind: 'inventory', cases }];
  const exchanges: Exchange[] = [];
  const fault = typeof attempt === 'object' ? attempt : undefined;
  for (const { nodeId } of selected) {
    const identity = identities.get(nodeId)!;
    const comparison = nodeId.startsWith(`${conditionsTarget}::test_condition_shorthand_same_as_long_form[`) ||
      nodeId.startsWith(`${conditionsTarget}::test_condition_shorthand_invalid_same_as_long_form[`);
    for (const phase of phases) {
      if (phase === 'call') for (let seq = 1; seq <= (comparison ? 2 : 1); seq += 1) {
        const call = { ...header, ...identity, phase, seq, op: conditionOperation, args: { schema: 'conditions', input: inputs } } as const;
        const result = fault?.witness.nodeId === nodeId && fault.witness.seq === seq ? changedResult : stableResult;
        observations.push({ ...call, kind: 'trace', result });
        exchanges.push({ requestLine: JSON.stringify({ ...call, kind: 'call' }),
          replyLine: JSON.stringify({ ...header, kind: 'reply', case_id: identity.case_id, seq, result }) });
      }
      const failure = phase === 'call' && fault?.witness.nodeId === nodeId ? fault.witness.failure : undefined;
      observations.push({ ...header, ...identity, kind: 'phase', phase, outcome: failure ? 'failed' : 'passed', xfail: false,
        ...(failure && { failure }) });
    }
  }
  const exitCode = attempt ? 1 : 0;
  observations.push({ ...header, kind: 'end', status: exitCode, imports: attempt === 'caught-core' ? ['homeassistant.config'] : [],
    errors: attempt === 'caught-binding' ? [bindingError] : [] });
  return { runId, exitCode, observations, observationJsonl: jsonl(observations), exchanges,
    revision, pythonImage: image(1), rustImage: image(fault ? index : 2), rustInstance: id(index + 16) };
}

const stockRun = createRun(1);
const stockApproval = { upstream: pin.commit, testSha256: suiteInfo('conditions').testDigest,
  stockObservationSha256: sha256(stockRun.observationJsonl),
  stockContentSha256: stockContentSha256(stockRun.observationJsonl, stockRun.runId), faultManifest };
function fixture(): Batch {
  return { suite: 'conditions', stock: { runId: stockRun.runId, exitCode: stockRun.exitCode, observationJsonl: stockRun.observationJsonl,
    upstream: stockApproval.upstream, testSha256: stockApproval.testSha256, observationSha256: stockApproval.stockObservationSha256 },
    clean: createRun(2), caughtCore: createRun(3, 'caught-core'), caughtBinding: createRun(4, 'caught-binding'),
    faults: faultManifest.faults.map((fault, i) => ({ name: fault.name, run: createRun(i + 5, fault), sources: {
      before: { ...faultManifest.originalSources },
      staged: { ...faultManifest.originalSources, [fault.mutation.path]: fault.mutantSourceSha256 },
      after: { ...faultManifest.originalSources },
    } })) };
}

function changeEnd(run: Run, edit: Partial<Pick<End, 'status' | 'imports' | 'errors'>>) {
  Object.assign(run.observations.at(-1)!, edit);
  run.observationJsonl = jsonl(run.observations);
  if (edit.status !== undefined) run.exitCode = edit.status;
}

async function withOutput(verify: (output: string, lock: string) => Promise<void>) {
  const scratch = mkdtempSync(join(tmpdir(), 'ha-conditions-activation-'));
  try {
    const output = join(scratch, 'receipt.json');
    writeFileSync(output, '{"stale":true}\n');
    await verify(output, join(scratch, '.receipt.json.lock'));
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

function pathFaultPeer(batch: Batch) {
  const run = batch.faults.find(fault => fault.name === 'path')?.run;
  const nodeId = `${conditionsTarget}::test_condition_shorthand[single]`;
  const trace = run?.observations.find(row => row.kind === 'trace' && row.node_id === nodeId && row.seq === 1);
  const exchange = run?.exchanges.find(({ requestLine }) => {
    const call = JSON.parse(requestLine);
    return call.node_id === nodeId && call.seq === 1;
  });
  if (!run || trace?.kind !== 'trace' || !exchange) throw new Error('Missing unaffected singleton path fault peer');
  return { run, trace, exchange };
}

function reorderPathFaultPeer(batch: Batch, presentReordered: boolean) {
  const { run, trace, exchange } = pathFaultPeer(batch);
  const reply = JSON.parse(exchange.replyLine);
  expect(reply.result).toEqual(stableResult);
  expect(trace.result).toEqual(stableResult);
  const { entity_id, ...fields } = value;
  const result = { ok: { value: [{ entity_id, ...fields }], templates: [] } };
  exchange.replyLine = JSON.stringify({ ...reply, result });
  if (presentReordered) {
    trace.result = result;
    run.observationJsonl = jsonl(run.observations);
  }
}

test('the shared writer replaces stale output with the complete condition lanes', async () => {
  const batch = fixture();
  await withOutput(async (output, lock) => {
    await publishCompletedBatch(output, async () => batch, stockApproval);
    const receipt = JSON.parse(readFileSync(output, 'utf8')) as Batch;
    expect(receipt.stock.observationSha256).toBe(stockApproval.stockObservationSha256);
    expect(receipt.clean.exchanges).toEqual(batch.clean.exchanges);
    expect(receipt.clean.exchanges).toHaveLength(303);
    expect(receipt.caughtCore.observations.at(-1)).toMatchObject({ status: 1, imports: ['homeassistant.config'] });
    expect(receipt.caughtBinding?.observations.at(-1)).toMatchObject({ status: 1, errors: [bindingError] });
    expect(receipt.faults.map(({ name, run, sources }) => [name, run.runId, sources.after])).toEqual(
      batch.faults.map(({ name, run }) => [name, run.runId, faultManifest.originalSources]));
    const peer = pathFaultPeer(receipt);
    expect(peer.exchange.replyLine).toBe(pathFaultPeer(batch).exchange.replyLine);
    expect(JSON.stringify(peer.trace.result)).toBe(JSON.stringify(stableResult));
    expect(existsSync(lock)).toBe(false);
  });
});

const rejected: readonly [string, (batch: Batch) => void, RegExp][] = [
  ['a caught Core import in the clean lane', batch => changeEnd(batch.clean, { imports: ['homeassistant.config'] }), /unexpected Python Core import/i],
  ['a different valid raw result in the clean lane', ({ clean }) => {
    const exchange = clean.exchanges[0];
    exchange.replyLine = JSON.stringify({ ...JSON.parse(exchange.replyLine), result: changedResult });
  }, /raw result differs from presented result/i],
  ['a Core control that passes without catching an import', batch => changeEnd(batch.caughtCore, { status: 0, imports: [] }), /caught Core import/i],
  ['a missing caught binding control', batch => { delete batch.caughtBinding; }, /caught binding/i],
  ['a binding control that passes without catching a binding error', batch => changeEnd(batch.caughtBinding!, { status: 0, errors: [] }), /caught binding/i],
  ['a caught Core control with missing raw calls', batch => { batch.caughtCore.exchanges.pop(); }, /caught Core.*(?:full|raw|exchange)|missing or extra raw exchanges/i],
  ['a missing production fault', batch => { batch.faults.pop(); }, /condition fault attempt set/i],
  ['an unchanged witness in a reported production fault', ({ faults: [fault] }) => {
    const plan = faultManifest.faults[0];
    const trace = fault.run.observations.find(row => row.kind === 'trace' && row.node_id === plan.witness.nodeId && row.seq === plan.witness.seq);
    if (trace?.kind !== 'trace') throw new Error('Missing fixture witness trace');
    trace.result = stableResult;
    fault.run.observationJsonl = jsonl(fault.run.observations);
    const wire = fault.run.exchanges.find(({ requestLine }) => {
      const { node_id, seq } = JSON.parse(requestLine);
      return node_id === plan.witness.nodeId && seq === plan.witness.seq;
    });
    if (!wire) throw new Error('Missing fixture witness exchange');
    wire.replyLine = JSON.stringify({ ...JSON.parse(wire.replyLine), result: stableResult });
  }, /wrong number of changed replies/i],
  ['reordered raw result keys for an unaffected fault peer', batch => reorderPathFaultPeer(batch, false),
    /raw.*order|order.*(?:raw|presented)/i],
  ['matching reordered raw and presented result keys for an unaffected fault peer', batch => reorderPathFaultPeer(batch, true),
    /wrong number of changed replies|stock.*order|order.*stock/i],
  ['a staged mutant presented as restored sources', ({ faults: [fault] }) => { fault.sources.after = fault.sources.staged; }, /wrong restored source digests/i],
];

test.each(rejected)('the condition writer publishes nothing for %s', async (_name, edit, reason) => {
  const batch = fixture();
  edit(batch);
  await withOutput(async (output, lock) => {
    const error = await publishCompletedBatch(output, async () => batch, stockApproval).then(() => null, (error: unknown) => String(error));
    expect({ error, hasReceipt: existsSync(output), hasLock: existsSync(lock) }).toEqual({
      error: expect.stringMatching(reason), hasReceipt: false, hasLock: false,
    });
  });
});
