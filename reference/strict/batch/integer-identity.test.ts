import { expect, test } from 'bun:test';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { type Observation, type StrictRun, sha256, verifyCleanBatch } from './evidence';
import { parseExactJson, stringifyExactJson } from './exact-json';
import { readMessage } from './protocol';
import { publishBatch } from './run';

// Pinned stock preserves this exact int through InformationConverter B to B.
const exact = '9007199254740993';
const rounded = '9007199254740992';
const runId = 'de468182-b550-4473-b64c-a0bf55e8d288';
const stockId = '6ae7218c-112b-40c0-b3cf-a54c3dfc8487';
const node = 'supplemental_identity::test_byte_identity';
const revision = 'dfc671e6012f80ddcc399d98c4fdfa7ed617c612';
const frame = (id: string) => ({ v: 1, run_id: id });
const identity = (id: string) => ({ node_id: node, case_id: `${id}:1` });
const record = (id: string, kind: string, fields: object) => JSON.stringify({ ...frame(id), kind, ...fields });
const invocation = (id: string) => ({ ...identity(id), seq: 1, phase: 'call', op: 'units.convert',
  args: { converter: 'InformationConverter', from: 'B', to: 'B', value: 'input-token' } });
const call = (id: string, token = exact) => record(id, 'call', invocation(id)).replace('"input-token"', token);
const reply = (id: string, token: string) => record(id, 'reply', {
  case_id: identity(id).case_id, seq: 1, result: { ok: 'result-token' },
}).replace('"result-token"', token);

function observations(id: string, token: string, input = exact) {
  const phase = (phase: string) => record(id, 'phase', { ...identity(id), phase, outcome: 'passed', xfail: false });
  const trace = record(id, 'trace', { ...invocation(id), result: { ok: 'result-token' } })
    .replace('"input-token"', input).replace('"result-token"', token);
  return [record(id, 'inventory', { cases: [identity(id)] }), phase('setup'), trace,
    phase('call'), phase('teardown'), record(id, 'end', { status: 0, imports: [], errors: [] })];
}

test('wide integer requests and results retain the original token in Bun', () => {
  expect(readMessage(call(runId), runId)).toMatchObject({ args: { value: 9007199254740993n } });
  expect(readMessage(reply(runId, exact), runId)).toMatchObject({ result: { ok: 9007199254740993n } });
  expect(readMessage(call(runId, '-9007199254740993'), runId)).toMatchObject({ args: { value: -9007199254740993n } });
  expect(readMessage(reply(runId, '18446744073709551615'), runId)).toMatchObject({ result: { ok: 18446744073709551615n } });
  expect(readMessage(reply(runId, '1e206'), runId)).toMatchObject({ result: { ok: 1e206 } });
});

test('the lowest supported signed integer stays exact in requests and replies', () => {
  const minimum = '-9223372036854775808';
  expect(readMessage(call(runId, minimum), runId)).toMatchObject({ args: { value: -9223372036854775808n } });
  expect(readMessage(reply(runId, minimum), runId)).toMatchObject({ result: { ok: -9223372036854775808n } });
});

test('a whole-number token outside the Rust JSON integer range cannot enter as a rounded float', () => {
  expect(() => readMessage(call(runId, '18446744073709551616'), runId)).toThrow(/unsupported.*integer/i);
  expect(() => readMessage(reply(runId, '-9223372036854775809'), runId)).toThrow(/unsupported.*integer/i);
});

test.each(['', '-'])('a rounded Rust identity result cannot pass against exact stock (sign %j)', (sign) => {
  const upstream = 'cd52891c1d391d0dcb625381e3a9462a06baab25';
  const testSha256 = '0'.repeat(64);
  const input = `${sign}${exact}`;
  const observationJsonl = observations(stockId, input, input).join('\n') + '\n';
  const stock = { runId: stockId, upstream, testSha256, observationJsonl, exitCode: 0 };
  const approved = { revision, upstream, testSha256, stockObservationSha256: sha256(observationJsonl),
    cases: [{ nodeId: node, credit: 'behavior' as const }], tolerance: [],
    fault: { nodeId: node, seq: 1, failure: { type: 'AssertionError', path: 'supplemental_identity', line: 1 }, changed: { ok: 0 } } };
  const image = `sha256:${'1'.repeat(64)}`;
  const catalog = { case_id: null, seq: 0 };
  function attempt(token: string): StrictRun {
    const recorded = observations(runId, token, input).map(line => readMessage(line, runId) as Observation);
    return { runId, revision, pythonImage: image, rustImage: image, rustInstance: '9ad597cf-3149-4140-80cd-11072e0bb609',
      exitCode: 0, observations: recorded, exchanges: [
        { requestLine: record(runId, 'call', { ...catalog, node_id: null, phase: 'collection', op: 'units.catalog', args: {} }),
          replyLine: record(runId, 'reply', { ...catalog, result: { ok: { enums: {}, converters: {} } } }) },
        { requestLine: call(runId, input), replyLine: reply(runId, token) },
      ] };
  }
  expect(() => verifyCleanBatch(approved, stock, attempt(input))).not.toThrow();
  for (const token of [`${sign}${rounded}`, `${sign}${rounded}.0`]) {
    expect(() => verifyCleanBatch(approved, stock, attempt(token))).toThrow(/exact stock result/i);
  }
});

test('publishing a receipt keeps the wide integer as an exact JSON number', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'batch-integer-'));
  try {
    const file = join(dir, 'receipt.json');
    await publishBatch(file, async () => ({ observations: [{ result: { ok: 9007199254740993n } }] }));
    const bytes = await Bun.file(file).text();
    expect(bytes).toContain(`"ok":${exact}`);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('publishing a receipt keeps the sign of an observed floating zero', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'batch-signed-zero-'));
  try {
    const file = join(dir, 'receipt.json');
    const row = readMessage(reply(runId, '-0.0'), runId);
    expect(row.kind === 'reply' && 'ok' in row.result && Object.is(row.result.ok, -0)).toBe(true);
    await publishBatch(file, async () => ({ observations: [row] }));
    const bytes = await Bun.file(file).text();
    expect(bytes).toContain('"ok":-0.0}');
    const { observations: [saved] } = JSON.parse(bytes);
    expect(Object.is(saved.result.ok, -0)).toBe(true);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('numeric types survive read and write inside nested receipts', () => {
  // 1000.0 is the pinned ApparentPowerConverter ratio from mVA to VA.
  // The remaining array entries isolate integer boundaries and float forms.
  const source = '{"result":{"ok":[1000.0,1000,9007199254740993,9007199254740992.0,-0.0,0.0,0,2e0]}}';
  const read = parseExactJson(source);
  const written = stringifyExactJson(read);
  const tokens: string[] = [];
  JSON.parse(written, (_key: string, value: unknown, context?: { source?: string }) => {
    if (typeof value === 'number' && context?.source) tokens.push(context.source);
    return value;
  });
  expect(tokens.slice(0, -1)).toEqual(['1000.0', '1000', '9007199254740993', '9007199254740992.0', '-0.0', '0.0', '0']);
  expect(tokens[7]).toMatch(/^(?:2\.0|2[eE]\+?0)$/);
});

test('a published observation keeps the whole float seen by Python as a JSON float', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'batch-integral-float-'));
  try {
    const file = join(dir, 'receipt.json');
    const row = readMessage(observations(runId, '1000.0', '2.0')[2], runId);
    await publishBatch(file, async () => ({ observations: [row] }));
    const bytes = await Bun.file(file).text();
    expect(bytes).toContain('"value":2.0}');
    expect(bytes).toContain('"ok":1000.0}');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
