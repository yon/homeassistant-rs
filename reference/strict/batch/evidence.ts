import { strict as assert } from 'node:assert';
import { createHash } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { finiteFloat } from './exact-json';
import { checkBatchMessage, finite, matchingReply, phases, readBatchMessage, readMessage, result, uuid } from './protocol';
import type { Suite } from './suites';

export type Phase = 'setup' | 'call' | 'teardown';
export type Result = { ok: unknown } | { error: { code: string; detail: string } };
export type Failure = { type: string; path: string; line: number };
type Envelope = { v: 1; run_id: string };
export type Case = { case_id: string; node_id: string };
type Event = Envelope & Case;
export type Invocation = {
  seq: number;
  phase: Phase;
  op: string;
  args: Record<string, unknown>;
};
export type Call = Envelope & { kind: 'call' } & (
  | (Case & Invocation)
  | { case_id: null; node_id: null; seq: 0; phase: 'collection'; op: 'units.catalog'; args: Record<string, never> }
);
export type Reply = Envelope & { kind: 'reply'; case_id: string | null; seq: number; result: Result };
export type Trace = Event & Invocation & { kind: 'trace'; result: Result };
export type PhaseReport = Event & {
  kind: 'phase';
  phase: Phase;
  outcome: 'passed' | 'failed' | 'skipped';
  xfail: boolean;
  failure?: Failure;
};
export type End = Envelope & { kind: 'end'; status: number; imports: string[]; errors: string[] };
export type Observation = (Envelope & { kind: 'inventory'; cases: Case[] }) | Trace | PhaseReport | End;
export type Exchange = { requestLine: string; replyLine: string };
export type StrictRun = {
  runId: string;
  revision: string;
  pythonImage: string;
  rustImage: string;
  rustInstance: string;
  exitCode: number;
  observations: readonly Observation[];
  observationJsonl?: string;
  exchanges: readonly Exchange[];
};
export type FaultTarget = { nodeId: string; seq: number; failure: Failure; changed: Result };
export type FaultExpectation = FaultTarget & { sharedDirect?: FaultTarget; omittedAfterAssertion?: readonly number[] };

export function faultCallInventory(traces: readonly Trace[], fault: FaultExpectation): readonly Trace[] {
  const omitted = new Set<Trace>();
  for (const target of faultTargets(fault)) {
    const later = traces.filter(trace => trace.node_id === target.nodeId && trace.seq > target.seq);
    const approved = target === fault ? fault.omittedAfterAssertion ?? [] : [];
    assert(later.every(trace => trace.phase === 'call'), 'Fault cannot omit a setup or teardown call');
    assert.deepEqual(later.map(trace => trace.seq), approved, 'Wrong later calls after the designated assertion');
    for (const trace of later) omitted.add(trace);
  }
  return traces.filter(trace => !omitted.has(trace));
}
export type BatchEvidence = {
  approved: {
    suite?: Suite;
    revision: string;
    upstream: string;
    testSha256: string;
    stockObservationSha256: string;
    cases: ReadonlyArray<{ nodeId: string; credit: 'behavior' | 'metadata' }>;
    tolerance: ReadonlyArray<{ nodeId: string; seq: number; relative: number; absolute: number }>;
    errorDetails?: ReadonlyArray<{ nodeId: string; seq: number; pattern: string }>;
    fault: FaultExpectation;
  };
  stock: { runId: string; upstream: string; testSha256: string; exitCode: number; observationJsonl: string };
  clean: StrictRun;
  fault: StrictRun;
};
export type BatchVerdict = { behaviorCases: number; metadataCases: number; calls: number; faultCases: number };

export const sha256 = (bytes: string | Uint8Array) => createHash('sha256').update(bytes).digest('hex');
const key = (nodeId: string, seq: number) => JSON.stringify([nodeId, seq]);
const imageId = /^sha256:[0-9a-f]{64}$/;
const commitId = /^[0-9a-f]{40}$/;

export function faultTargets(fault: FaultExpectation): readonly FaultTarget[] {
  return fault.sharedDirect ? [fault, fault.sharedDirect] : [fault];
}

export function checkSharedFault(fault: FaultExpectation, traces: readonly Trace[]) {
  const shared = fault.sharedDirect;
  if (!shared) return;
  const direct = traces.find(item => item.node_id === shared.nodeId && item.seq === shared.seq);
  const factory = traces.find(item => item.node_id === fault.nodeId && item.seq === fault.seq);
  assert(direct?.op === 'units.convert' && factory?.op === 'units.factory' && direct.node_id !== factory.node_id,
    'Shared fault must target a factory and its distinct direct conversion');
  assert.deepEqual(direct.args, factory.args, 'Shared production fault has different conversion inputs');
  assert.deepEqual(direct.result, factory.result, 'Shared production fault has different baseline results');
  assert.deepEqual(shared.changed, fault.changed, 'Shared production fault must change both results identically');
}

export function checkStock(approved: BatchEvidence['approved'], stock: BatchEvidence['stock']) {
  assert.equal(stock.upstream, approved.upstream, 'Wrong upstream pin');
  assert.equal(stock.testSha256, approved.testSha256, 'Wrong test digest');
  assert.equal(sha256(stock.observationJsonl), approved.stockObservationSha256, 'Wrong reviewed stock trace digest');
  uuid(stock.runId);
  return account(approved, readObservations(stock.observationJsonl, stock.runId, 'stock', approved.suite ?? 'units'), stock.runId, stock.exitCode, false);
}

function readObservations(jsonl: string, runId: string, lane: 'stock' | 'strict', suite: Suite) {
  const lines = jsonl.split('\n');
  assert.equal(lines.pop(), '', `Missing terminal newline in ${lane} JSONL`);
  return lines.map((line) => {
    const event = readBatchMessage(line, runId, suite);
    assert(event.kind !== 'call' && event.kind !== 'reply', `Unexpected ${lane} wire record`);
    return event;
  });
}

function account(approved: BatchEvidence['approved'], observations: readonly Observation[], runId: string, exitCode: number, mutant: boolean) {
  const inventory = observations[0];
  assert(inventory?.kind === 'inventory' && inventory.cases.length > 0, 'Missing or empty inventory');
  assert(approved.cases.length > 0 && new Set(approved.cases.map(item => item.nodeId)).size === approved.cases.length,
    'Empty or duplicate approved inventory');
  assert.deepEqual(inventory.cases.map(entry => entry.node_id), approved.cases.map(entry => entry.nodeId), 'Incorrect inventory order or duplicate case');
  const calls: Trace[] = [];
  const targets = mutant ? faultTargets(approved.fault) : [];
  let offset = 1;
  let faultCases = 0;
  for (const [index, { nodeId, credit }] of approved.cases.entries()) {
    const caseId = `${runId}:${index + 1}`;
    assert.equal(inventory.cases[index].case_id, caseId, 'Wrong case identity in inventory');
    let seq = 1;
    for (const phase of phases) {
      for (;;) {
        const next = observations[offset];
        if (next?.kind !== 'trace' || next.phase !== phase) break;
        assert.equal(next.node_id, nodeId, 'Unexpected case order');
        assert.equal(next.case_id, caseId, 'Wrong case identity');
        assert.equal(next.seq, seq++, 'Wrong trace sequence');
        calls.push(next);
        offset += 1;
      }
      const report = observations[offset++];
      assert(report?.kind === 'phase', `Missing or out-of-order ${phase} phase report for ${nodeId}`);
      assert.equal(report.node_id, nodeId, `Unexpected case order in ${phase} phase`);
      assert.equal(report.case_id, caseId, 'Wrong phase case identity');
      assert.equal(report.phase, phase, `Missing or out-of-order ${phase} phase report for ${nodeId}`);
      assert(!report.xfail, 'Unexpected xfail');
      assert.notEqual(report.outcome, 'skipped', 'Unexpected skip');
      const target = phase === 'call' && targets.find(item => item.nodeId === nodeId);
      if (target) {
        assert.equal(report.outcome, 'failed', 'Expected mutant assertion did not fail');
        assert.deepEqual(report.failure, target.failure, 'Wrong mutant assertion location or type');
        faultCases += 1;
      } else {
        assert.equal(report.outcome, 'passed', 'Unexpected peer failure');
        assert(!report.failure, 'Unexpected failure record on a passing phase');
      }
    }
    assert(credit === 'behavior' ? seq > 1 : credit === 'metadata' && seq === 1,
      `Wrong behavior or metadata credit for ${nodeId}`);
  }
  const end = observations[offset];
  assert(end?.kind === 'end' && offset + 1 === observations.length, 'Missing terminal end record or extra observations');
  assert.equal(end.run_id, runId, 'Foreign end record');
  assert.deepEqual(end.imports, [], 'Unexpected Python Core import');
  assert.deepEqual(end.errors, [], 'Batch reported binding errors');
  if (approved.suite === 'template' || approved.suite === 'scaling') {
    assert(calls.every(trace => 'ok' in trace.result), 'Batch evidence contains a binding error');
  }
  assert.equal(faultCases, targets.length, 'Missing designated fault case');
  assert.equal(end.status, mutant ? 1 : 0, 'Wrong pytest status');
  assert.equal(exitCode, end.status, 'Wrong process exit status');
  return calls;
}

function strictCalls(approved: BatchEvidence['approved'], run: StrictRun, mutant: boolean) {
  uuid(run.runId);
  uuid(run.rustInstance);
  assert.match(run.pythonImage, imageId);
  assert.match(run.rustImage, imageId);
  assert.equal(run.revision, approved.revision, 'Wrong candidate revision');
  const suite = approved.suite ?? 'units';
  const observations = run.observations.map((item) => {
    const event = checkBatchMessage(item, run.runId, suite);
    assert(event.kind !== 'call' && event.kind !== 'reply', 'Unexpected strict observation');
    return event;
  });
  if (run.observationJsonl !== undefined) {
    const captured = readObservations(run.observationJsonl, run.runId, 'strict', suite);
    assert.equal(observations.length, captured.length, 'Structured observation count differs from captured Python trace');
    for (const [index, observed] of observations.entries()) {
      assert.deepEqual(observed, captured[index], `Structured observation ${index + 1} differs from captured Python trace`);
    }
  }
  const traces = account(approved, observations, run.runId, run.exitCode, mutant);
  const offset = suite === 'units' ? 1 : 0;
  assert.equal(run.exchanges.length, traces.length + offset, 'Missing raw exchange or unexpected raw reply');
  const exchanges = run.exchanges.map(({ requestLine, replyLine }) => {
    const call = readBatchMessage(requestLine, run.runId, suite);
    const reply = suite === 'units' ? readMessage(replyLine, run.runId) : readBatchMessage(replyLine, run.runId, suite);
    assert(call.kind === 'call' && reply.kind === 'reply', 'Invalid raw exchange');
    matchingReply(call, reply);
    return { call, reply };
  });
  if (offset) assert.equal(exchanges[0].call.op, 'units.catalog', 'Missing catalog exchange');
  for (const [index, trace] of traces.entries()) {
    const { call, reply } = exchanges[index + offset];
    const { result: presented, ...request } = trace;
    assert.deepEqual(call, { ...request, kind: 'call' }, 'Raw request does not match case, phase, order, sequence or arguments');
    assert.deepEqual(reply.result, presented, 'Raw result differs from presented result');
  }
  return { traces, catalog: offset ? exchanges[0].reply.result : undefined };
}

function compareStock(approved: BatchEvidence['approved'], stock: readonly Trace[], clean: readonly Trace[]) {
  const tolerance = new Map(approved.tolerance.map(item => [key(item.nodeId, item.seq), item]));
  const details = new Map((approved.errorDetails ?? []).map(item => [key(item.nodeId, item.seq), item.pattern]));
  assert.equal(tolerance.size, approved.tolerance.length, 'Duplicate tolerance');
  assert.equal(details.size, approved.errorDetails?.length ?? 0, 'Duplicate asserted detail policy');
  assert.equal(clean.length, stock.length, 'Missing stock or strict calls');
  for (const [index, expected] of stock.entries()) {
    const actual = clean[index];
    const id = key(expected.node_id, expected.seq);
    assert.deepEqual(callFields(actual), callFields(expected), `Stock case, phase, order or input mismatch: ${id}`);
    const left = expected.result;
    const right = actual.result;
    if (approved.suite === 'template' || approved.suite === 'scaling') {
      assert.deepEqual(right, left, `Wrong exact stock result: ${id}`);
      continue;
    }
    if ('error' in left) {
      assert('error' in right, `Wrong stock error result type: ${id}`);
      assert.equal(right.error.code, left.error.code, `Wrong stock exception class: ${id}`);
      const pattern = details.get(id);
      if (pattern !== undefined) {
        const asserted = new RegExp(pattern, 'u');
        assert.match(left.error.detail, asserted, `Wrong asserted stock error detail: ${id}`);
        assert.match(right.error.detail, asserted, `Wrong asserted Rust error detail: ${id}`);
        details.delete(id);
      }
      continue;
    }
    assert('ok' in right, `Wrong stock result type: ${id}`);
    const limit = tolerance.get(id);
    if (limit) {
      const relative = finite(limit.relative) ? limit.relative : finiteFloat(limit.relative);
      const absolute = finite(limit.absolute) ? limit.absolute : finiteFloat(limit.absolute);
      const expected = finiteFloat(left.ok);
      const actual = finiteFloat(right.ok);
      assert(relative !== undefined && relative >= 0 && absolute !== undefined && absolute >= 0 &&
        expected !== undefined && actual !== undefined, `Invalid finite-float tolerance or result type: ${id}`);
      const threshold = Math.max(absolute, relative * Math.abs(expected));
      const sameZeroSign = expected !== 0 || actual !== 0 || Object.is(expected, actual);
      assert(finite(threshold) && sameZeroSign && Math.abs(expected - actual) <= threshold,
        `Stock result outside approved tolerance: ${id}`);
      tolerance.delete(id);
    } else {
      assert.deepEqual(right.ok, left.ok, `Wrong exact stock result: ${id}`);
    }
  }
  assert(tolerance.size === 0 && details.size === 0, 'Unused reviewed tolerance or error detail policy');
}

function callFields({ node_id, phase, seq, op, args }: Trace) {
  return { node_id, phase, seq, op, args };
}

export function verifyBatchEvidence({ approved, stock, clean, fault }: BatchEvidence): BatchVerdict {
  assert.match(approved.revision, commitId, 'Missing committed candidate revision');
  assert(new Set([stock.runId, clean.runId, fault.runId]).size === 3, 'Reused run id');
  assert.notEqual(clean.rustInstance, fault.rustInstance, 'Reused Rust process');
  assert.equal(clean.pythonImage, fault.pythonImage, 'Changed pytest image in fault run');
  assert.notEqual(clean.rustImage, fault.rustImage, 'Reused clean image as mutant image');
  const baseline = checkStock(approved, stock);
  checkSharedFault(approved.fault, baseline);
  const good = strictCalls(approved, clean, false);
  compareStock(approved, baseline, good.traces);
  const broken = strictCalls(approved, fault, true);
  assert.deepEqual(broken.catalog, good.catalog, 'Unexpected change to the peer catalog');
  const expectedFaultCalls = faultCallInventory(good.traces, approved.fault);
  assert.equal(broken.traces.length, expectedFaultCalls.length, 'Missing or extra fault calls');
  const targets = faultTargets(approved.fault);
  const targetByCall = new Map(targets.map(target => [key(target.nodeId, target.seq), target]));
  let changed = 0;
  for (const [index, original] of expectedFaultCalls.entries()) {
    const mutant = broken.traces[index];
    const id = key(original.node_id, original.seq);
    assert.deepEqual(callFields(mutant), callFields(original), `Fault changed case, phase, order or inputs: ${id}`);
    const target = targetByCall.get(id);
    if (target) {
      result(target.changed, false, approved.suite);
      assert(!isDeepStrictEqual(original.result, mutant.result), `Mutant result did not change: ${id}`);
      assert.deepEqual(mutant.result, target.changed, `Wrong mutant result: ${id}`);
      changed += 1;
    } else {
      assert.deepEqual(mutant.result, original.result, `Fault altered peer result: ${id}`);
    }
  }
  assert.equal(changed, targets.length, 'Missing expected mutant result');
  const behaviorCases = approved.cases.filter(entry => entry.credit === 'behavior').length;
  assert(behaviorCases > 0, 'No Rust behavior cases');
  return { behaviorCases, metadataCases: approved.cases.length - behaviorCases, calls: good.traces.length, faultCases: targets.length };
}

export function verifyCleanBatch(approved: BatchEvidence['approved'], stock: BatchEvidence['stock'], run: StrictRun) {
  assert.match(approved.revision, commitId, 'Missing committed candidate revision');
  assert.notEqual(stock.runId, run.runId, 'Reused run id');
  compareStock(approved, checkStock(approved, stock), strictCalls(approved, run, false).traces);
}
