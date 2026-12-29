import { expect, test } from 'bun:test';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { type Observation, type StrictRun, sha256, verifyCleanBatch } from './evidence';
import { readMessage, readUnitMessage } from './protocol';
import { type Lane, relayStrictBatch } from './relay';
import { publishBatch } from './run';

const runId = 'de468182-b550-4473-b64c-a0bf55e8d288';
const stockId = '6ae7218c-112b-40c0-b3cf-a54c3dfc8487';
const nodeId = 'supplemental_wide_arithmetic::fresh_case';
const revision = 'dfc671e6012f80ddcc399d98c4fdfa7ed617c612';
const image = `sha256:${'1'.repeat(64)}`;
const rustInstance = '9ad597cf-3149-4140-80cd-11072e0bb609';
const record = (id: string, kind: string, fields: object) => JSON.stringify({ v: 1, run_id: id, kind, ...fields });
const identity = (id: string) => ({ case_id: `${id}:1`, node_id: nodeId });
const wide = 1n << 80n;
const adjacent = wide + 1n;
const invocation = (id: string) => ({ ...identity(id), seq: 1, phase: 'call', op: 'units.convert',
  args: { converter: 'InformationConverter', from: 'bit', to: 'B', value: 'original-token' } });
const call = (id: string, input: bigint) => record(id, 'call', invocation(id)).replace('"original-token"', input.toString());
const success = (id: string, output = '17.0') => record(id, 'reply', {
  case_id: identity(id).case_id, seq: 1, result: { ok: 'output-token' },
}).replace('"output-token"', output);
const catalog = { case_id: null, seq: 0 };
const catalogCall = (id: string) =>
  record(id, 'call', { ...catalog, node_id: null, phase: 'collection', op: 'units.catalog', args: {} });
const catalogReply = (id: string) => record(id, 'reply', { ...catalog, result: { ok: { enums: {}, converters: {} } } });

function observations(id: string, input: bigint) {
  const phase = (name: string) => record(id, 'phase', { ...identity(id), phase: name, outcome: 'passed', xfail: false });
  const trace = record(id, 'trace', { ...invocation(id), result: { ok: 'output-token' } })
    .replace('"original-token"', input.toString()).replace('"output-token"', '17.0');
  return [record(id, 'inventory', { cases: [identity(id)] }), phase('setup'), trace, phase('call'),
    phase('teardown'), record(id, 'end', { status: 0, imports: [], errors: [] })];
}

function lane(lines: string[], writes: string[]): Lane {
  return { lines: (async function* () { yield* lines; })(), write: async (line) => { writes.push(line); },
    closeInput: () => {}, stop: async () => {}, exited: Promise.resolve(0) };
}

function relay(output = success(runId)) {
  const expected = call(runId, wide);
  const [inventory, ...rest] = observations(runId, wide);
  const rustWrites: string[] = [];
  const pythonWrites: string[] = [];
  const plan = { runId, revision, pythonImage: image, rustImage: image, rustInstance, timeoutMs: 1000 };
  const rust = lane([], rustWrites);
  rust.lines = (async function* () {
    for (const [i, reply] of [catalogReply(runId), output].entries()) {
      const { request_id } = JSON.parse(rustWrites[i]);
      yield `{"request_id":${JSON.stringify(request_id)}${reply.slice(reply.indexOf(',"result":'))}`;
    }
  })();
  const run = relayStrictBatch(plan, role => role === 'rust'
    ? rust
    : lane([catalogCall(runId), inventory, expected, ...rest], pythonWrites), () => {});
  return { run, rustWrites, pythonWrites, expected };
}

function expectWideRustRequest(writes: string[]) {
  expect(writes).toHaveLength(2);
  const request = JSON.parse(writes[1]);
  expect(Object.keys(request).sort()).toEqual(['args', 'op', 'request_id']);
  expect(request.op).toBe('units.convert');
  expect(writes[1]).toContain(`"value":${wide}}`);
}

test('a checked relay gives Rust the original unrelated wide integer and records it exactly', async () => {
  const { run, rustWrites, pythonWrites, expected } = relay();
  const receipt = await run;
  expectWideRustRequest(rustWrites);
  expect(pythonWrites).toEqual([catalogReply(runId), success(runId)]);
  expect(receipt.exchanges[1].requestLine).toBe(expected);
  expect(receipt.observations.find(row => row.kind === 'trace')).toMatchObject({ args: { value: wide } });
});

test('a peer cannot present an out-of-range integer as a Rust result after checked dispatch', async () => {
  const { run, rustWrites, pythonWrites } = relay(success(runId, wide.toString()));
  await expect(run).rejects.toThrow(/unsupported.*integer|integer.*result/i);
  expectWideRustRequest(rustWrites);
  expect(pythonWrites).toEqual([catalogReply(runId)]);
});

function evidence(expected: bigint, observed: bigint, request: bigint, reply = success(runId)) {
  const upstream = 'cd52891c1d391d0dcb625381e3a9462a06baab25';
  const testSha256 = '0'.repeat(64);
  const observationJsonl = observations(stockId, expected).join('\n') + '\n';
  const stock = { runId: stockId, upstream, testSha256, observationJsonl, exitCode: 0 };
  const approved = { revision, upstream, testSha256, stockObservationSha256: sha256(observationJsonl),
    cases: [{ nodeId, credit: 'behavior' as const }], tolerance: [],
    fault: { nodeId, seq: 1, failure: { type: 'AssertionError', path: 'supplemental', line: 1 }, changed: { ok: 0 } } };
  const recorded = observations(runId, observed).map(line => {
    // A finalized observation is already typed by the relay. Keep the original
    // token here so this control can test the judge in isolation.
    const row = readUnitMessage(line, runId);
    return row as Observation;
  });
  const run: StrictRun = { runId, revision, pythonImage: image, rustImage: image, rustInstance, exitCode: 0,
    observations: recorded, exchanges: [
      { requestLine: catalogCall(runId), replyLine: catalogReply(runId) },
      { requestLine: call(runId, request), replyLine: reply },
    ] };
  return () => verifyCleanBatch(approved, stock, run);
}

test('evidence checks exact wide inputs and independently rejects a mismatched Rust reply', () => {
  expect(Number(wide)).toBe(Number(adjacent));
  expect(evidence(wide, wide, wide)).not.toThrow();
  expect(evidence(wide, wide, wide * 2n)).toThrow(/raw request.*arguments/i);
  expect(evidence(wide, wide * 2n, wide * 2n)).toThrow(/stock.*input mismatch/i);
  expect(evidence(wide, wide, adjacent)).toThrow(/raw request.*arguments|unsupported.*integer|not exactly representable/i);
  expect(evidence(wide, wide, wide, success(runId, '18.0'))).toThrow(/raw result differs from presented/i);
});

test('publishing a checked arithmetic receipt keeps the same integer token in typed evidence', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'batch-wide-arithmetic-'));
  try {
    const file = join(dir, 'receipt.json');
    const { run } = relay();
    await publishBatch(file, async () => ({ clean: await run }));
    const bytes = await Bun.file(file).text();
    const valueTokens: string[] = [];
    JSON.parse(bytes, (key: string, value: unknown, context?: { source?: string }) => {
      if (key === 'value' && typeof context?.source === 'string') valueTokens.push(context.source);
      return value;
    });
    expect(valueTokens).toEqual([wide.toString()]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('untyped calls and replies still reject 2^64, even though it is representable as a float', () => {
  const boundary = 1n << 64n;
  expect(() => readMessage(call(runId, boundary), runId)).toThrow(/unsupported.*integer/i);
  expect(() => readMessage(success(runId, boundary.toString()), runId)).toThrow(/unsupported.*integer/i);
});
