import { strict as assert } from 'node:assert';
import { createHash } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { verifyOrderedConditionCalls } from './condition-evidence';
import { type CohortCase, enrolled, membershipInput, membershipTuple, verifyCohortInventory, verifyMembershipCalls } from './cohort';
import { conditionsCohort, conditionsTarget } from './conditions-cohort';
import { finiteFloat } from './exact-json';
import { checkBatchMessage, finite, matchingReply, object, phases, readBatchMessage, readMessage, result, uuid } from './protocol';
import { type Suite, selectExecutableSuite, suiteInfo } from './suites';

export { verifyOrderedConditionCalls } from './condition-evidence';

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
  | { case_id: null; node_id: null; seq: 0; phase: 'collection'; op: 'units.catalog' | 'unit_system.catalog'; args: Record<string, never> }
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
export type CallFailure = { nodeId: string; failure: Failure };
export type FaultTarget = CallFailure & { seq: number; changed: Result;
  omittedAfterAssertion?: readonly number[]; membershipInput?: Record<string, unknown> };
export type FaultExpectation = FaultTarget & { sharedDirect?: FaultTarget; additionalTarget?: FaultTarget };
export function faultCallInventory(traces: readonly Trace[], fault: FaultExpectation): readonly Trace[] {
  const omitted = new Set<Trace>();
  for (const target of faultTargets(fault)) {
    if (target.membershipInput) continue;
    const later = traces.filter(trace => trace.node_id === target.nodeId && trace.seq > target.seq);
    const approved = target.omittedAfterAssertion ?? [];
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
    cohort?: readonly CohortCase[];
    catalog?: unknown;
    tolerance: ReadonlyArray<{ nodeId: string; seq: number; relative: number; absolute: number }>;
    errorDetails?: ReadonlyArray<{ nodeId: string; seq: number; pattern: string }>;
    fault: FaultExpectation;
  };
  stock: { runId: string; upstream: string; testSha256: string; exitCode: number; observationJsonl: string };
  clean: StrictRun;
  fault: StrictRun;
};
export type BatchVerdict = { behaviorCases: number; metadataCases: number; calls: number; faultCases: number };

type Receipt = Pick<StrictRun, 'runId' | 'exitCode'> & { observationJsonl: string };
type StockApproval = Pick<BatchEvidence['approved'], 'upstream' | 'testSha256' | 'stockObservationSha256'>;
type Lane = 'stock' | 'strict';
type AccountingTrace = Omit<Trace, 'result'> & { result: { ok: unknown } | { error: { code: string } } };

export const sha256 = (bytes: string | Uint8Array) => createHash('sha256').update(bytes).digest('hex');
const key = (nodeId: string, seq: number) => JSON.stringify([nodeId, seq]);
const imageId = /^sha256:[0-9a-f]{64}$/;
const commitId = /^[0-9a-f]{40}$/;

export function faultTargets(fault: FaultExpectation): readonly FaultTarget[] {
  return [fault, ...fault.sharedDirect ? [fault.sharedDirect] : [], ...fault.additionalTarget ? [fault.additionalTarget] : []];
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

const approvedSuite = (approved: BatchEvidence['approved']) => selectExecutableSuite(approved.suite ?? 'units');

export function checkStock(approved: BatchEvidence['approved'], stock: BatchEvidence['stock']) {
  return stockCalls(approvedSuite(approved), approved, stock);
}

function checkStockReceipt(approved: StockApproval, stock: BatchEvidence['stock']) {
  assert.equal(stock.upstream, approved.upstream, 'Wrong upstream pin');
  assert.equal(stock.testSha256, approved.testSha256, 'Wrong test digest');
  assert.equal(sha256(stock.observationJsonl), approved.stockObservationSha256, 'Wrong reviewed stock trace digest');
  uuid(stock.runId);
}

function stockCalls(suite: Suite, approved: BatchEvidence['approved'], stock: BatchEvidence['stock']) {
  checkStockReceipt(approved, stock);
  const observations = readObservations(stock.observationJsonl, stock.runId, 'stock', suite);
  return account(suite, approved, observations, stock, [], 'stock').calls.map(({ trace }) => trace);
}

function observationLines(jsonl: string, lane: Lane) {
  const lines = jsonl.split('\n');
  assert.equal(lines.pop(), '', `Missing terminal newline in ${lane} JSONL`);
  return lines;
}

function readObservations(jsonl: string, runId: string, lane: Lane, suite: Suite) {
  return observationLines(jsonl, lane).map((line) => {
    const event = readBatchMessage(line, runId, suite);
    assert(event.kind !== 'call' && event.kind !== 'reply', `Unexpected ${lane} wire record`);
    return event;
  });
}

function account<T extends AccountingTrace>(
  suite: Suite | 'conditions', approved: Pick<BatchEvidence['approved'], 'cases' | 'cohort'>,
  observations: readonly (Exclude<Observation, Trace> | T)[], { runId, exitCode }: Pick<Receipt, 'runId' | 'exitCode'>,
  targets: readonly CallFailure[], lane: Lane,
) {
  assert(lane !== 'stock' || targets.length === 0, 'Stock evidence cannot allow failures');
  const inventory = observations[0];
  assert(inventory?.kind === 'inventory' && inventory.cases.length > 0, 'Missing or empty inventory');
  assert(approved.cases.length > 0 && new Set(approved.cases.map(item => item.nodeId)).size === approved.cases.length,
    'Empty or duplicate approved inventory');
  const collection = inventory.cases.map(entry => entry.node_id);
  const original = approved.cohort ?? approved.cases;
  assert.deepEqual(collection, original.map(item => item.nodeId), 'Incorrect inventory order or duplicate case');
  const collectedIds = new Map(inventory.cases.map(({ node_id, case_id }, index) => {
    assert.equal(case_id, `${runId}:${index + 1}`, 'Wrong case identity in inventory');
    return [node_id, case_id];
  }));
  const executeFullCollection = lane === 'stock' && suite !== 'conditions';
  let coverage: ReturnType<typeof verifyCohortInventory> | undefined;
  if (approved.cohort) {
    assert.deepEqual(approved.cohort.filter(enrolled), approved.cases, 'Wrong reviewed enrollment');
    if (!executeFullCollection) coverage = verifyCohortInventory(approved.cohort, collection, observations.flatMap(row =>
      row.kind === 'phase' && row.phase === 'setup' ? [row.node_id] : []));
  }
  const calls: { trace: T; offset: number }[] = [];
  let offset = 1;
  const failures: CallFailure[] = [];
  let phaseCount = 0;
  for (const item of executeFullCollection ? original : approved.cases) {
    const { nodeId, credit } = item;
    const caseId = collectedIds.get(nodeId);
    let seq = 1;
    for (const phase of phases) {
      for (;;) {
        const next = observations[offset];
        if (next?.kind !== 'trace' || next.phase !== phase) break;
        assert.equal(next.node_id, nodeId, 'Unexpected case order');
        assert.equal(next.case_id, caseId, 'Wrong case identity');
        assert.equal(next.seq, seq++, 'Wrong trace sequence');
        if (enrolled(item)) calls.push({ trace: next, offset });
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
        assert(report.failure && isDeepStrictEqual(report.failure, target.failure), 'Wrong mutant assertion location or type');
        failures.push({ nodeId: report.node_id, failure: report.failure });
      } else {
        assert.equal(report.outcome, 'passed', 'Unexpected peer failure');
        assert(!report.failure, 'Unexpected failure record on a passing phase');
      }
      phaseCount += 1;
    }
    if (suite === 'conditions') {
      const comparison = ['test_condition_shorthand_same_as_long_form[', 'test_condition_shorthand_invalid_same_as_long_form[']
        .some(name => nodeId.startsWith(`${conditionsTarget}::${name}`));
      assert.equal(seq - 1, comparison ? 2 : 1, `Wrong condition call count for ${nodeId}`);
    } else if (enrolled(item)) assert(credit === 'behavior' || approved.cohort ? seq > 1 : seq === 1,
      `Wrong behavior or metadata credit for ${nodeId}`);
  }
  const end = observations[offset];
  assert(end?.kind === 'end' && offset + 1 === observations.length, 'Missing terminal end record or extra observations');
  assert.equal(end.run_id, runId, 'Foreign end record');
  assert.deepEqual(end.imports, [], 'Unexpected Python Core import');
  assert.deepEqual(end.errors, [], 'Batch reported binding errors');
  if (suite === 'template' || suite === 'scaling') {
    assert(calls.every(({ trace }) => 'ok' in trace.result), 'Batch evidence contains a binding error');
  }
  if (suite === 'unit-system') {
    assert(calls.every(({ trace }) => 'ok' in trace.result || trace.result.error.code !== 'BindingError'), 'Unit system evidence contains a binding error');
  }
  assert.equal(failures.length, targets.length, 'Missing designated fault case');
  assert.equal(end.status, targets.length ? 1 : 0, 'Wrong pytest status');
  assert.equal(exitCode, end.status, 'Wrong process exit status');
  return { calls, coverage, collected: collection.length, phaseCount, failures };
}

const conditionEnrollment = { cohort: conditionsCohort, cases: conditionsCohort.filter(enrolled) };

export function accountConditionObservations(
  receipt: Receipt, lane: Lane = 'strict', expectedFailures: readonly CallFailure[] = [],
) {
  uuid(receipt.runId);
  const lines = observationLines(receipt.observationJsonl, lane);
  const observations = lines.map(line => {
    const event = readBatchMessage(line, receipt.runId, 'conditions');
    assert(event.kind !== 'call' && event.kind !== 'reply', `Unexpected ${lane} wire record`);
    return event;
  });
  const { calls, coverage, collected, phaseCount, failures } =
    account('conditions', conditionEnrollment, observations, receipt, expectedFailures, lane);
  assert(coverage, 'Missing conditions enrollment accounting');
  return { collected, selected: coverage.behavior, outside: coverage.outside, phaseCount,
    callLines: calls.map(({ offset }) => lines[offset]), failures };
}

function strictCalls(suite: Suite, approved: BatchEvidence['approved'], run: StrictRun, mutant: boolean) {
  uuid(run.runId);
  uuid(run.rustInstance);
  assert.match(run.pythonImage, imageId);
  assert.match(run.rustImage, imageId);
  assert.equal(run.revision, approved.revision, 'Wrong candidate revision');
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
  const targets = mutant ? faultTargets(approved.fault) : [];
  const traces = account(suite, approved, observations, run, targets, 'strict').calls.map(({ trace }) => trace);
  const { catalog } = suiteInfo(suite);
  const offset = catalog === null ? 0 : 1;
  assert.equal(run.exchanges.length, traces.length + offset, 'Missing raw exchange or unexpected raw reply');
  const exchanges = run.exchanges.map(({ requestLine, replyLine }) => {
    const call = readBatchMessage(requestLine, run.runId, suite);
    const reply = suite === 'units' ? readMessage(replyLine, run.runId) : readBatchMessage(replyLine, run.runId, suite);
    assert(call.kind === 'call' && reply.kind === 'reply', 'Invalid raw exchange');
    matchingReply(call, reply);
    if (suite === 'unit-system') result(reply.result, call.case_id === null, suite, call.op);
    return { call, reply };
  });
  if (offset) assert.equal(exchanges[0].call.op, catalog, 'Missing catalog exchange');
  if (suite === 'unit-system' && approved.cohort) verifyUnitSystemCatalog(exchanges[0].reply.result, approved.catalog);
  for (const [index, trace] of traces.entries()) {
    const { call, reply } = exchanges[index + offset];
    const { result: presented, ...request } = trace;
    assert.deepEqual(call, { ...request, kind: 'call' }, 'Raw request does not match case, phase, order, sequence or arguments');
    assert.deepEqual(reply.result, presented, 'Raw result differs from presented result');
  }
  return { traces, catalog: offset ? exchanges[0].reply.result : undefined };
}

function verifyUnitSystemCatalog(reply: Result, expected: unknown) {
  assert('ok' in reply, 'Missing Rust unit system catalog');
  const catalog = object(reply.ok, 'unit system catalog');
  const sensors = object(catalog.sensor_units, 'sensor unit lists');
  const sensorUnits = Object.fromEntries(Object.entries(sensors).map(([name, labels]) => {
    assert(Array.isArray(labels), 'Invalid sensor unit list');
    return [name, [...labels].sort()];
  }));
  assert.deepEqual({ enums: catalog.enums, sensor_units: sensorUnits }, expected, 'Rust catalog differs from pinned stock');
}

function membershipCases(suite: Suite, approved: BatchEvidence['approved']) {
  return suite === 'unit-system' ? approved.cases.filter(item => item.credit === 'metadata').map(item => item.nodeId) : [];
}

function compareStock(suite: Suite, approved: BatchEvidence['approved'], stock: readonly Trace[], clean: readonly Trace[]) {
  const tolerance = new Map(approved.tolerance.map(item => [key(item.nodeId, item.seq), item]));
  const details = new Map((approved.errorDetails ?? []).map(item => [key(item.nodeId, item.seq), item.pattern]));
  assert.equal(tolerance.size, approved.tolerance.length, 'Duplicate tolerance');
  assert.equal(details.size, approved.errorDetails?.length ?? 0, 'Duplicate asserted detail policy');
  assert.equal(clean.length, stock.length, 'Missing stock or strict calls');
  const membership = new Set(membershipCases(suite, approved));
  for (const node of membership) verifyMembershipCalls(stock.filter(row => row.node_id === node), clean.filter(row => row.node_id === node));
  const orderedStock = stock.filter(row => !membership.has(row.node_id));
  const orderedClean = clean.filter(row => !membership.has(row.node_id));
  assert.equal(orderedClean.length, orderedStock.length, 'Missing ordered calls');
  for (const [index, expected] of orderedStock.entries()) {
    const actual = orderedClean[index];
    const id = key(expected.node_id, expected.seq);
    assert.deepEqual(callFields(actual), callFields(expected), `Stock case, phase, order or input mismatch: ${id}`);
    const left = expected.result;
    const right = actual.result;
    if (suite === 'template' || suite === 'scaling') {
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

function verifyMembershipFault(clean: readonly Trace[], mutant: readonly Trace[], target: FaultTarget) {
  const anchor = mutant.at(-1);
  assert(anchor && isDeepStrictEqual(anchor.args, target.membershipInput), 'Membership fault did not stop at the designated input');
  const input = membershipInput(anchor);
  const candidates = clean.filter(trace => membershipInput(trace) === input);
  assert.equal(candidates.length, 1, 'Membership fault must target one observed input');
  const [original] = candidates;
  assert.notDeepEqual(original.result, anchor.result, 'Membership fault did not change the result');
  assert.deepEqual(anchor.result, target.changed, 'Wrong membership fault result');
  assert.deepEqual(mutant.slice(0, -1).map(membershipTuple), clean.slice(0, clean.indexOf(original)).map(membershipTuple),
    'Membership fault must preserve the complete ordered clean prefix');
}

export function checkDistinctRunIds(...runs: readonly Pick<StrictRun, 'runId'>[]) {
  assert(new Set(runs.map(({ runId }) => runId)).size === runs.length, 'Reused run id');
}

export function verifyBatchEvidence({ approved, stock, clean, fault }: BatchEvidence): BatchVerdict {
  const suite = approvedSuite(approved);
  assert.match(approved.revision, commitId, 'Missing committed candidate revision');
  checkDistinctRunIds(stock, clean, fault);
  assert.notEqual(clean.rustInstance, fault.rustInstance, 'Reused Rust process');
  assert.equal(clean.pythonImage, fault.pythonImage, 'Changed pytest image in fault run');
  assert.notEqual(clean.rustImage, fault.rustImage, 'Reused clean image as mutant image');
  const baseline = stockCalls(suite, approved, stock);
  checkSharedFault(approved.fault, baseline);
  const good = strictCalls(suite, approved, clean, false);
  compareStock(suite, approved, baseline, good.traces);
  const broken = strictCalls(suite, approved, fault, true);
  assert.deepEqual(broken.catalog, good.catalog, 'Unexpected change to the peer catalog');
  const membership = new Set(membershipCases(suite, approved));
  const targets = faultTargets(approved.fault);
  let changed = 0;
  for (const node of membership) {
    const original = good.traces.filter(row => row.node_id === node);
    const mutant = broken.traces.filter(row => row.node_id === node);
    const target = targets.find(item => item.nodeId === node);
    if (target) {
      verifyMembershipFault(original, mutant, target);
      changed += 1;
    } else verifyMembershipCalls(original, mutant);
  }
  const expectedFaultCalls = faultCallInventory(good.traces, approved.fault).filter(row => !membership.has(row.node_id));
  const orderedFaultCalls = broken.traces.filter(row => !membership.has(row.node_id));
  assert.equal(orderedFaultCalls.length, expectedFaultCalls.length, 'Missing or extra fault calls');
  const targetByCall = new Map(targets.map(target => [key(target.nodeId, target.seq), target]));
  for (const [index, original] of expectedFaultCalls.entries()) {
    const mutant = orderedFaultCalls[index];
    const id = key(original.node_id, original.seq);
    assert.deepEqual(callFields(mutant), callFields(original), `Fault changed case, phase, order or inputs: ${id}`);
    const target = targetByCall.get(id);
    if (target) {
      result(target.changed, false, suite, original.op);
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
  const suite = approvedSuite(approved);
  assert.match(approved.revision, commitId, 'Missing committed candidate revision');
  checkDistinctRunIds(stock, run);
  compareStock(suite, approved, stockCalls(suite, approved, stock), strictCalls(suite, approved, run, false).traces);
}

// Checks saved clean evidence. Enabling execution and earning fault-backed credit are separate.
export function verifyCleanConditionEvidence(
  approved: StockApproval, stock: BatchEvidence['stock'], run: Receipt & Pick<StrictRun, 'exchanges'>,
) {
  checkDistinctRunIds(stock, run);
  assert.equal(approved.testSha256, suiteInfo('conditions').testDigest, 'Wrong pinned conditions test digest');
  checkStockReceipt(approved, stock);
  const baseline = accountConditionObservations(stock, 'stock');
  const { callLines, collected, selected, outside, phaseCount } = accountConditionObservations(run);
  verifyOrderedConditionCalls(baseline.callLines, callLines, run.exchanges);
  return { collected, selected, outside, phaseCount, calls: callLines.length };
}
