import { expect, test } from 'bun:test';
import { createHash } from 'node:crypto';
import { existsSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  type BatchEvidence, type Call, type Case, type End, type Exchange, type Invocation, type Observation,
  type Phase, type PhaseReport, type Reply, type Result, type StrictRun, type Trace, checkSharedFault, verifyBatchEvidence, verifyCleanBatch,
} from './evidence';
import { readUnitMessage } from './protocol';
import { publishCompletedBatch } from './run';
import type { Suite } from './suites';

const file = 'tests/util/test_unit_conversion.py';
const catalogNode = `${file}::test_all_converters[AreaConverter]`;
const exactNode = `${file}::test_convert_same_unit[AreaConverter]`;
const invalidNode = `${file}::test_convert_invalid_unit[AreaConverter]`;
const numericNode = String.raw`${file}::test_temperature_delta_convert[100-\xb0F-55.5556-\xb0C]`;
const nodes = [catalogNode, exactNode, invalidNode, numericNode];
const upstream = 'cd52891c1d391d0dcb625381e3a9462a06baab25';
const testSha256 = '0b87360d1615392e3a5acf018fb8553651df8c3a0e63df1cde34b5846a19177d';
const revision = '250b3e7964fdb2c197c7985f6b6a1fe1cd0a078d';
const image = (digit: string) => `sha256:${digit.repeat(64)}`;
const runId = (digit: string) => `00000000-0000-4000-8000-${digit.repeat(12)}`;
const failure = { type: 'AssertionError', path: file, line: 1522 };
const phases: Phase[] = ['setup', 'call', 'teardown'];

// Illustrative v1 transcripts, not captured proof. Node IDs and assertion line
// come from the pinned stock run. The AreaConverter loops are reduced to one
// valid unit here, including both directions of the invalid-unit check.
const numeric = (value: number): Result => ({ ok: value });
const error: Result = { error: { code: 'HomeAssistantError', detail: 'bob is not a recognized area unit' } };
const invocation = (seq: number, args: Invocation['args']): Invocation => ({ seq, phase: 'call', op: 'units.convert', args });
const sameUnit = invocation(1, { converter: 'AreaConverter', from: 'm²', to: 'm²', value: 2 });
const convert = invocation(1, { converter: 'TemperatureDeltaConverter', from: '°F', to: '°C', value: 100 });
const invalid = [
  invocation(1, { converter: 'AreaConverter', from: 'bob', to: 'm²', value: 5 }),
  invocation(2, { converter: 'AreaConverter', from: 'm²', to: 'bob', value: 5 }),
];

function wire(id: string, number: Result, failed = false) {
  const envelope = { v: 1 as const, run_id: id };
  const cases: Case[] = nodes.map((node_id, i) => ({ case_id: `${id}:${i + 1}`, node_id }));
  const traces = [
    { ...cases[1], ...sameUnit, result: numeric(2) },
    ...invalid.map(call => ({ ...cases[2], ...call, result: error })),
    { ...cases[3], ...convert, result: number },
  ].map((trace): Trace => ({ ...envelope, kind: 'trace', ...trace }));
  const observations: Observation[] = [{ ...envelope, kind: 'inventory', cases }];
  for (const item of cases) {
    for (const phase of phases) {
      observations.push(...traces.filter(trace => trace.case_id === item.case_id && trace.phase === phase));
      const report: PhaseReport = { ...envelope, ...item, kind: 'phase', phase, outcome: 'passed', xfail: false };
      if (failed && item.node_id === numericNode && phase === 'call') {
        report.outcome = 'failed';
        report.failure = failure;
      }
      observations.push(report);
    }
  }
  const bootstrap: Call = { ...envelope, kind: 'call', case_id: null, node_id: null, seq: 0, phase: 'collection', op: 'units.catalog', args: {} };
  const catalog: Result = { ok: { enums: { UnitOfArea: { SQUARE_METERS: 'm²' } }, converters: { AreaConverter: { valid_units: ['m²'] } } } };
  function exchange(call: Call, result: Result): Exchange {
    const reply: Reply = { ...envelope, kind: 'reply', case_id: call.case_id, seq: call.seq, result };
    return { requestLine: JSON.stringify(call), replyLine: JSON.stringify(reply) };
  }
  const exchanges = [exchange(bootstrap, catalog), ...traces.map(({ result, ...trace }) => exchange({ ...trace, kind: 'call' }, result))];
  observations.push({ ...envelope, kind: 'end', status: failed ? 1 : 0, imports: [], errors: [] });
  return { observations, exchanges };
}

const jsonl = (observations: readonly Observation[]) => observations.map(item => `${JSON.stringify(item)}\n`).join('');
const digest = (bytes: string) => createHash('sha256').update(bytes).digest('hex');

function fixture(): BatchEvidence {
  const stockId = runId('1');
  const cleanId = runId('2');
  const faultId = runId('3');
  const stockJsonl = jsonl(wire(stockId, numeric(55.5555555556)).observations);
  return structuredClone({
    approved: {
      revision, upstream, testSha256, stockObservationSha256: digest(stockJsonl),
      cases: nodes.map(nodeId => ({ nodeId, credit: nodeId === catalogNode ? 'metadata' : 'behavior' })),
      tolerance: [{ nodeId: numericNode, seq: 1, relative: 1e-6, absolute: 1e-12 }],
      fault: { nodeId: numericNode, seq: 1, changed: numeric(56), failure },
    },
    stock: { runId: stockId, upstream, testSha256, exitCode: 0, observationJsonl: stockJsonl },
    clean: { runId: cleanId, revision, pythonImage: image('1'), rustImage: image('2'), rustInstance: runId('4'), exitCode: 0, ...wire(cleanId, numeric(55.5555555)) },
    fault: { runId: faultId, revision, pythonImage: image('1'), rustImage: image('3'), rustInstance: runId('5'), exitCode: 1, ...wire(faultId, numeric(56), true) },
  } satisfies BatchEvidence);
}

function request(exchange: Exchange): Call {
  return JSON.parse(exchange.requestLine) as Call;
}

function setReply(lane: BatchEvidence['clean'], nodeId: string, change: Partial<Reply>) {
  const exchange = lane.exchanges.find(item => request(item).node_id === nodeId && request(item).seq === 1);
  if (!exchange) throw new Error('Test fixture is missing a raw reply');
  const current = JSON.parse(exchange.replyLine) as Reply;
  exchange.replyLine = JSON.stringify({ ...current, ...change });
}

function setResult(lane: BatchEvidence['clean'], nodeId: string, result: Result) {
  setReply(lane, nodeId, { result });
  trace(lane.observations, nodeId).result = result;
}

function stockObservations(value: BatchEvidence): Observation[] {
  return value.stock.observationJsonl.trimEnd().split('\n').map(line => JSON.parse(line) as Observation);
}

// These tests exercise comparison of a deliberately different approved trace.
// The missing-call test below keeps the approval pinned to the original bytes.
function approveStockEdit(value: BatchEvidence, edit: (observations: Observation[]) => void) {
  const observations = stockObservations(value);
  edit(observations);
  value.stock.observationJsonl = jsonl(observations);
  value.approved.stockObservationSha256 = digest(value.stock.observationJsonl);
}

function trace(observations: readonly Observation[], nodeId: string, seq = 1): Trace {
  const found = observations.find((item): item is Trace => item.kind === 'trace' && item.node_id === nodeId && item.seq === seq);
  if (!found) throw new Error('Test fixture is missing a trace');
  return found;
}

function phase(observations: readonly Observation[], nodeId: string, name: Phase): PhaseReport {
  const found = observations.find((item): item is PhaseReport => item.kind === 'phase' && item.node_id === nodeId && item.phase === name);
  if (!found) throw new Error('Test fixture is missing a phase');
  return found;
}

function end(observations: readonly Observation[]): End {
  const found = observations.find((item): item is End => item.kind === 'end');
  if (!found) throw new Error('Test fixture is missing an end record');
  return found;
}

function reject(edit: (value: BatchEvidence) => void, reason: RegExp) {
  const value = fixture();
  edit(value);
  expect(() => verifyBatchEvidence(value)).toThrow(reason);
}

test('an independently observed float may vary within the approved tolerance, and metadata earns no case credit', () => {
  expect(verifyBatchEvidence(fixture())).toEqual({ behaviorCases: 3, metadataCases: 1, calls: 4, faultCases: 1 });
});

test('a factory and direct conversion may share a mutant only for the same inputs and raw result', () => {
  const value = fixture();
  const direct = trace(stockObservations(value), numericNode);
  const factory: Trace = { ...direct, node_id: `${file}::test_unit_conversion_factory[TemperatureDeltaConverter]`, op: 'units.factory' };
  const fault = { ...value.approved.fault, nodeId: factory.node_id, sharedDirect: value.approved.fault };
  expect(() => checkSharedFault(fault, [direct, factory])).not.toThrow();
  expect(() => checkSharedFault(fault, [direct, { ...factory, args: { ...factory.args, value: 101 } }]))
    .toThrow(/different conversion inputs/);
  expect(() => checkSharedFault({ ...fault, changed: numeric(57) }, [direct, factory]))
    .toThrow(/change both results identically/);
});

test('a numeric difference outside the reviewed stock tolerance is rejected', () => {
  reject(({ clean }) => setResult(clean, numericNode, numeric(55.556)), /stock.*result|tolerance/i);
});

test('a same-unit result must match stock exactly when only another call has a tolerance', () => {
  reject(({ clean }) => setResult(clean, exactNode, numeric(2.0000001)), /stock.*result|tolerance/i);
});

test('a conversion error must agree with the actual stock exception class', () => {
  reject(({ clean }) => {
    const wrong = { error: { code: 'TypeError', detail: error.error.detail } };
    setResult(clean, invalidNode, wrong);
  }, /stock.*error|exception class/i);
});

test('an asserted error detail must match upstream even when its exception class is correct', () => {
  reject(({ approved, clean }) => {
    approved.errorDetails = [{ nodeId: invalidNode, seq: 1, pattern: 'is not a recognized .* unit' }];
    setResult(clean, invalidNode, { error: { code: 'HomeAssistantError', detail: 'invalid input' } });
  }, /asserted Rust error detail/i);
});

test('a detail outside the assertion may differ between stock and Rust without changing the raw reply', () => {
  const value = fixture();
  approveStockEdit(value, (observations) => {
    trace(observations, invalidNode).result = { error: { code: 'HomeAssistantError', detail: 'a Python diagnostic' } };
  });
  expect(verifyBatchEvidence(value).faultCases).toBe(1);
  const captured = value.clean.exchanges.find(exchange => request(exchange).node_id === invalidNode);
  expect(captured?.replyLine).toContain(error.error.detail);
});

test('a helper that repairs a wrong Rust value cannot earn credit', () => {
  reject(({ clean }) => setReply(clean, numericNode, { result: numeric(56) }), /raw.*presented/i);
});

test('numeric tolerance cannot hide adaptation of a clean Rust reply', () => {
  reject(({ clean }) => { trace(clean.observations, numericNode).result = numeric(55.5555556); }, /raw.*presented/i);
});

test('matching outputs do not excuse a changed input', () => {
  reject(value => approveStockEdit(value, observations => {
    trace(observations, invalidNode, 2).args.value = 6;
  }), /argument|input/i);
});

test('out-of-order calls do not reconcile just because both replies exist', () => {
  reject((value) => {
    const [catalog, same, firstInvalid, secondInvalid, delta] = value.clean.exchanges;
    value.clean.exchanges = [catalog, same, secondInvalid, firstInvalid, delta];
  }, /order|sequence/i);
});

test('reordering two complete unique case blocks does not match the approved collection order', () => {
  reject(({ clean }) => {
    const invalidStart = clean.observations.indexOf(phase(clean.observations, invalidNode, 'setup'));
    const numericStart = clean.observations.indexOf(phase(clean.observations, numericNode, 'setup'));
    clean.observations = [
      ...clean.observations.slice(0, invalidStart),
      ...clean.observations.slice(numericStart, -1),
      ...clean.observations.slice(invalidStart, numericStart),
      end(clean.observations),
    ];
    const [catalog, same, firstInvalid, secondInvalid, delta] = clean.exchanges;
    clean.exchanges = [catalog, same, delta, firstInvalid, secondInvalid];
  }, /order|sequence/i);
});

test('the same missing call in all lanes cannot replace the reviewed stock artifact', () => {
  reject((value) => {
    function withoutLastInvalidCall(observations: readonly Observation[]) {
      const last = trace(observations, invalidNode, 2);
      return observations.filter(item => item !== last);
    }
    value.stock.observationJsonl = jsonl(withoutLastInvalidCall(stockObservations(value)));
    for (const lane of [value.clean, value.fault]) {
      lane.observations = withoutLastInvalidCall(lane.observations);
      lane.exchanges = lane.exchanges.filter((item) => {
        const call = request(item);
        return call.node_id !== invalidNode || call.seq !== 2;
      });
    }
  }, /stock.*(?:digest|hash)|(?:digest|hash).*stock/i);
});

test('a reply labeled with another run is foreign evidence', () => {
  reject(({ clean, stock }) => setReply(clean, numericNode, { run_id: stock.runId }), /foreign|run id/i);
});

test('a green pytest status cannot hide a caught Core import', () => {
  reject(({ clean }) => { end(clean.observations).imports.push('homeassistant.core'); }, /import.*core|core.*import/i);
});

test('an empty stock inventory cannot define a successful run', () => {
  reject(value => approveStockEdit(value, (observations) => {
    const inventory = observations[0];
    if (inventory.kind !== 'inventory') throw new Error('Expected inventory');
    inventory.cases = [];
  }), /empty|inventory/i);
});

test('a duplicate upstream parameter cannot stand in for another case', () => {
  reject(({ clean }) => {
    const inventory = clean.observations[0];
    if (inventory.kind !== 'inventory') throw new Error('Expected inventory');
    inventory.cases[2].node_id = numericNode;
  }, /duplicate|inventory/i);
});

test('a skipped metadata case still fails batch accounting', () => {
  reject(({ clean }) => { phase(clean.observations, catalogNode, 'call').outcome = 'skipped'; }, /skip/i);
});

test('a successful process exit cannot replace a missing teardown report', () => {
  reject(({ clean }) => {
    clean.observations = clean.observations.filter(item => item !== phase(clean.observations, invalidNode, 'teardown'));
  }, /phase|teardown/i);
});

test('the trusted candidate revision must own the replies', () => {
  reject(({ clean }) => { clean.revision = upstream; }, /revision|candidate/i);
});

test('a reported mutant cannot reuse the clean image', () => {
  reject(({ clean, fault }) => { fault.rustImage = clean.rustImage; }, /mutant.*image|fault.*image/i);
});

test('a fault at the wrong upstream assertion line does not qualify', () => {
  reject(({ fault }) => { phase(fault.observations, numericNode, 'call').failure = { ...failure, line: failure.line - 1 }; }, /assertion|failure location/i);
});

test('an extra failure in a peer case disqualifies the fault run', () => {
  reject(({ fault }) => {
    const report = phase(fault.observations, invalidNode, 'call');
    report.outcome = 'failed';
    report.failure = { ...failure, line: 1303 };
  }, /peer|unexpected.*fail/i);
});

test('a string that looks numeric cannot pass a finite-float comparison', () => {
  reject(({ clean }) => setResult(clean, numericNode, { ok: '55.5555555556' }), /type|stock.*result/i);
});

test('a Rust reply that was never captured cannot be replaced by a matching trace', () => {
  reject(({ clean }) => { clean.exchanges = clean.exchanges.slice(0, -1); }, /missing.*(?:raw|reply|exchange)|(?:raw|reply|exchange).*missing/i);
});

test('an upstream case reported as xfail is not an ordinary pass', () => {
  reject(({ clean }) => { phase(clean.observations, numericNode, 'call').xfail = true; }, /xfail/i);
});

test('a green stock trace from different test bytes cannot authorize a run', () => {
  reject(({ stock }) => { stock.testSha256 = 'a'.repeat(64); }, /test.*(?:digest|hash|pin)|(?:digest|hash|pin).*test/i);
});

test('a reported assertion failure without the intended changed Rust result does not prove the mutant', () => {
  reject(({ clean, fault }) => {
    setResult(fault, numericNode, trace(clean.observations, numericNode).result);
  }, /mutant.*result|fault.*result|changed.*raw/i);
});

test('an exception detail changed by the mutant disqualifies it even when the peer assertion still passes', () => {
  reject(({ fault }) => {
    // Both details satisfy the unchanged upstream raises(..., match=...) check.
    setResult(fault, invalidNode, { error: { code: 'HomeAssistantError', detail: 'bob is not a recognized conversion area unit' } });
  }, /peer|unrelated|unexpected.*(?:change|result)/i);
});

test('a nonfinite marker and a look-alike string are distinct results', () => {
  const value = fixture();
  approveStockEdit(value, (observations) => { trace(observations, numericNode).result = { ok: { $float: 'Infinity' } }; });
  setResult(value.clean, numericNode, { ok: 'Infinity' });
  expect(() => verifyBatchEvidence(value)).toThrow(/type|nonfinite|stock.*result/i);
});

test('a clean receipt cannot use the stock run identity even if all its records agree', () => {
  const { approved, stock, clean } = fixture();
  const replay = { ...clean, ...wire(stock.runId, numeric(55.5555555)), runId: stock.runId };
  expect(() => verifyCleanBatch(approved, stock, replay)).toThrow(/reused run id/i);
});

type ReusedRun = 'caught Core' | 'caught binding' | 'second fault';

function completedRuns(reuse?: ReusedRun) {
  const { approved, stock, clean, fault } = fixture();
  function rerun(id: string, rustInstance: string): StrictRun {
    return { ...clean, ...wire(id, numeric(55.5555555)), runId: id, rustInstance, exitCode: 1 };
  }
  const caughtCore = rerun(reuse === 'caught Core' ? clean.runId : runId('6'), runId('7'));
  Object.assign(end(caughtCore.observations), { status: 1, imports: ['homeassistant.core'] });
  // Extend the unit fixture with the optional control used by other suites.
  const caughtBinding = rerun(reuse === 'caught binding' ? caughtCore.runId : runId('8'), runId('9'));
  Object.assign(end(caughtBinding.observations), { status: 1, errors: ['unsupported binding input'] });
  const second = { ...rerun(reuse === 'second fault' ? fault.runId : runId('a'), runId('b')), rustImage: image('4') };
  const secondTarget = { nodeId: exactNode, seq: 1, changed: numeric(3), failure: { ...failure, line: 1295 } };
  setResult(second, exactNode, secondTarget.changed);
  Object.assign(phase(second.observations, exactNode, 'call'), { outcome: 'failed', failure: secondTarget.failure });
  end(second.observations).status = 1;
  for (const run of [clean, caughtCore, caughtBinding, fault, second]) run.observationJsonl = jsonl(run.observations);
  // Each fault is valid against the reviewed stock run and clean run on its own.
  const faults = ([[approved.fault, fault], [secondTarget, second]] as const).map(([target, run]) => ({
    fault: target, run, verdict: verifyBatchEvidence({ approved: { ...approved, fault: target }, stock, clean, fault: run }),
  }));
  return { stock: { ...stock, observationSha256: approved.stockObservationSha256 }, clean, caughtCore, caughtBinding, faults };
}

async function saveCompletedRuns(reuse?: ReusedRun) {
  const scratch = mkdtempSync(join(tmpdir(), 'ha-run-identity-'));
  const output = join(scratch, 'receipt.json');
  try {
    const runs = completedRuns(reuse);
    const [result] = await Promise.allSettled([publishCompletedBatch(output, async () => runs)]);
    return { status: result.status, wroteReceipt: existsSync(output),
      error: result.status === 'rejected' ? String(result.reason) : undefined };
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

test('the runner writes a completed receipt when every run identity is fresh', async () => {
  expect(await saveCompletedRuns()).toMatchObject({ status: 'fulfilled', wroteReceipt: true });
});

for (const reuse of ['caught Core', 'caught binding', 'second fault'] as const) {
  test(`the runner writes no receipt when the ${reuse} run reuses an earlier identity`, async () => {
    expect(await saveCompletedRuns(reuse)).toMatchObject({
      status: 'rejected', wroteReceipt: false, error: expect.stringMatching(/reused run id/i),
    });
  });
}

for (const [suite, reason] of [
  ['conditions', 'Batch suite conditions is registered but not yet enabled'],
  ['conditions-typo', 'Unknown batch suite'],
] as const) {
  test(`the clean verifier refuses ${suite} before reading the receipt`, () => {
    const { approved, stock, clean } = fixture();
    // Keep the agreeing unit observations and raw calls, minus the catalog.
    // A suite without a catalog must still be executable before comparison.
    const withoutCatalog = { ...clean, exchanges: clean.exchanges.slice(1) };
    let reads = 0;
    const receipt = {
      ...stock,
      get observationJsonl() {
        reads += 1;
        return stock.observationJsonl;
      },
    };
    expect(() => verifyCleanBatch({ ...approved, suite: suite as Suite }, receipt, withoutCatalog)).toThrow(reason);
    expect(reads).toBe(0);
  });
}

// The frozen pinned AreaConverter same-unit trace returns integer 2. Edit
// only the JSON token so JavaScript cannot erase the witness in the fixture.
function tokenResult(lane: BatchEvidence['clean'], nodeId: string, token: string, present = true) {
  const exchange = lane.exchanges.find(item => request(item).node_id === nodeId && request(item).seq === 1);
  if (!exchange) throw new Error('Missing numeric exchange');
  exchange.replyLine = JSON.stringify({ ...JSON.parse(exchange.replyLine), result: { ok: 'result-token' } })
    .replace('"result-token"', token);
  if (present) {
    const recorded = trace(lane.observations, nodeId);
    const line = JSON.stringify({ ...recorded, result: { ok: 'result-token' } }).replace('"result-token"', token);
    const parsed = readUnitMessage(line, lane.runId);
    if (parsed.kind !== 'trace') throw new Error('Expected a numeric trace');
    recorded.result = parsed.result;
  }
}

function stockToken(value: BatchEvidence, nodeId: string, token: string) {
  const recorded = trace(stockObservations(value), nodeId);
  const before = JSON.stringify(recorded);
  const after = JSON.stringify({ ...recorded, result: { ok: 'result-token' } }).replace('"result-token"', token);
  if (!value.stock.observationJsonl.includes(before)) throw new Error('Missing stock numeric trace');
  value.stock.observationJsonl = value.stock.observationJsonl.replace(before, after);
  value.approved.stockObservationSha256 = digest(value.stock.observationJsonl);
}

test('a whole-float raw reply cannot match an integer presented to the unchanged test', () => {
  const { approved, stock, clean } = fixture();
  tokenResult(clean, exactNode, '2.0', false);
  expect(() => verifyCleanBatch(approved, stock, clean)).toThrow(/raw result differs from presented/i);
});

test('fault verification also rejects a raw reply with a different numeric kind from its trace', () => {
  reject(({ fault }) => tokenResult(fault, exactNode, '2.0', false), /raw result differs from presented/i);
});

test('stock integer identity cannot be credited to a matching raw and presented float', () => {
  const { approved, stock, clean } = fixture();
  tokenResult(clean, exactNode, '2.0');
  expect(() => verifyCleanBatch(approved, stock, clean)).toThrow(/exact stock result/i);
});

test('stock whole float cannot be credited to a matching raw and presented integer', () => {
  const value = fixture();
  stockToken(value, exactNode, '2.0');
  expect(() => verifyCleanBatch(value.approved, value.stock, value.clean)).toThrow(/exact stock result/i);
});

test('an integer-to-float change to a peer result disqualifies the fault run', () => {
  reject(({ fault }) => tokenResult(fault, exactNode, '2.0'), /fault altered peer result/i);
});

test('a fault must produce the numeric kind approved for the designated result', () => {
  reject(({ fault }) => tokenResult(fault, numericNode, '56.0'), /wrong mutant result/i);
});

test('a reviewed float tolerance cannot authorize integer results', () => {
  const { approved, stock, clean } = fixture();
  approved.tolerance = [...approved.tolerance, { nodeId: exactNode, seq: 1, relative: 1, absolute: 1 }];
  expect(() => verifyCleanBatch(approved, stock, clean)).toThrow(/finite-float tolerance or result type/i);
});

test('float spellings with equal values compare exactly, and a reviewed tolerance permits float drift', () => {
  const value = fixture();
  stockToken(value, exactNode, '2.0');
  tokenResult(value.clean, exactNode, '2e0');
  expect(() => verifyCleanBatch(value.approved, value.stock, value.clean)).not.toThrow();
  value.approved.tolerance = [...value.approved.tolerance, { nodeId: exactNode, seq: 1, relative: 0, absolute: 0.01 }];
  tokenResult(value.clean, exactNode, '2.001');
  expect(() => verifyCleanBatch(value.approved, value.stock, value.clean)).not.toThrow();
});

test('a raw request cannot change the presented argument from an integer to a float', () => {
  const { approved, stock, clean } = fixture();
  const exchange = clean.exchanges.find(item => request(item).node_id === exactNode);
  if (!exchange) throw new Error('Missing same-unit exchange');
  expect(exchange.requestLine).toContain('"value":2}');
  exchange.requestLine = exchange.requestLine.replace('"value":2}', '"value":2.0}');
  expect(() => verifyCleanBatch(approved, stock, clean)).toThrow(/raw request does not match.*arguments/i);
});

test('structured observations cannot hide a different numeric kind in the captured Python trace', () => {
  const { approved, stock, clean } = fixture();
  const recorded = trace(clean.observations, exactNode);
  const actual = JSON.stringify({ ...recorded, result: { ok: 'result-token' } }).replace('"result-token"', '2.0');
  clean.observationJsonl = jsonl(clean.observations).replace(JSON.stringify(recorded), actual);
  expect(() => verifyCleanBatch(approved, stock, clean)).toThrow(/observation.*captured Python trace/i);
});

test('exact stock comparison distinguishes negative floating zero from positive floating zero', () => {
  const value = fixture();
  stockToken(value, exactNode, '-0.0');
  tokenResult(value.clean, exactNode, '-0.0');
  expect(() => verifyCleanBatch(value.approved, value.stock, value.clean)).not.toThrow();
  tokenResult(value.clean, exactNode, '0.0');
  expect(() => verifyCleanBatch(value.approved, value.stock, value.clean)).toThrow(/exact stock result/i);
});
