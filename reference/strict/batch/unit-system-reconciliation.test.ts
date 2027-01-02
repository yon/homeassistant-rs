import { expect, test } from 'bun:test';
import { type BatchEvidence, type StrictRun, sha256, verifyCleanBatch } from './evidence';
import { parseExactJson } from './exact-json';
import { bindRustReply, readBatchMessage, rustRequest } from './protocol';
import { type Launch, type RelayPlan, relayStrictBatch } from './relay';
import { selectSuite } from './suites';

const runId = '10000000-0000-4000-8000-000000000000';
const stockId = '20000000-0000-4000-8000-000000000000';
const instanceId = '30000000-0000-4000-8000-000000000000';
const nodeId = 'tests/util/test_unit_system.py::test_synthetic_reading_boundary';
const scope = { v: 1, run_id: runId };
const identity = { case_id: `${runId}:1`, node_id: nodeId };
const reading = {
  ...scope, ...identity, kind: 'call' as const, seq: 1, phase: 'call' as const, op: 'unit_system.reading',
};
const catalog = JSON.stringify({
  ...scope, kind: 'call', case_id: null, node_id: null, seq: 0, phase: 'collection', op: 'unit_system.catalog', args: {},
});
const catalogResult = '{"ok":{"enums":{},"sensor_units":{}}}';
const readingLine = (seq: number, from: string, value: string) =>
  `${JSON.stringify({ ...reading, seq }).slice(0, -1)},"args":{"system":"metric","field":"length","from":"${from}","value":${value}}}`;
const rustReply = (id: string, result: string) => `{"request_id":"${id}","result":${result}}`;
const ok = (value: string) => `{ "ok": ${value} }`;
const opaque = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u;

type Reading = { from: string; input: string; raw: string; presented?: string };

function observations(id: string, readings: readonly Reading[]) {
  const header = { ...scope, run_id: id };
  const item = { ...identity, case_id: `${id}:1` };
  const phase = (name: string) => JSON.stringify({ ...header, ...item, kind: 'phase', phase: name, outcome: 'passed', xfail: false });
  const traces = readings.map(({ from, input, raw, presented }, index) => {
    const line = readingLine(index + 1, from, input).replace('"kind":"call"', '"kind":"trace"').replaceAll(runId, id);
    return `${line.slice(0, -1)},"result":${ok(presented ?? raw)}}`;
  });
  return [
    JSON.stringify({ ...header, kind: 'inventory', cases: [item] }),
    phase('setup'), ...traces, phase('call'), phase('teardown'),
    JSON.stringify({ ...header, kind: 'end', status: 0, imports: [], errors: [] }),
  ];
}

function fixture(readings: readonly Reading[]) {
  const requests: string[] = [];
  const events: string[] = [];
  const inputs = [catalog, ...readings.map(({ from, input }, index) => readingLine(index + 1, from, input))];
  const results = [catalogResult, ...readings.map(({ raw }) => ok(raw))];
  const sent = inputs.map(() => Promise.withResolvers<void>());
  const delivered = inputs.map(() => Promise.withResolvers<void>());
  const observed = observations(runId, readings);
  let replies = 0;
  const launch: Launch = role => {
    const lifecycle = { closeInput: () => {}, stop: async () => {}, exited: Promise.resolve(0) };
    if (role === 'rust') return {
      ...lifecycle,
      lines: (async function* () {
        for (const [index, result] of results.entries()) {
          await sent[index].promise;
          yield rustReply(JSON.parse(requests[index]).request_id, result);
        }
      })(),
      write: async line => { sent[requests.push(line) - 1].resolve(); },
    };
    return {
      ...lifecycle,
      lines: (async function* () {
        yield inputs[0];
        await delivered[0].promise;
        yield observed[0];
        yield observed[1];
        for (let index = 1; index < inputs.length; index += 1) {
          yield inputs[index];
          await delivered[index].promise;
          yield observed[index + 1];
        }
        yield* observed.slice(-3);
      })(),
      write: async line => {
        events.push(`deliver ${line}`);
        delivered[replies++].resolve();
      },
    };
  };
  const plan: RelayPlan & { suite: 'unit-system' } = {
    suite: selectSuite('unit-system'), runId, revision: '1'.repeat(40), timeoutMs: 5_000,
    pythonImage: `sha256:${'2'.repeat(64)}`, rustImage: `sha256:${'3'.repeat(64)}`, rustInstance: instanceId,
  };
  return {
    plan, requests, events, results,
    run: () => relayStrictBatch(plan, launch, ({ replyLine }) => { events.push(`record ${replyLine}`); }),
  };
}

test('the unit-system catalog and readings use opaque IDs and preserve the original input and raw reply numbers', async () => {
  // Synthetic values cross the safe-integer boundary in each direction.
  // The float has a deliberate spelling to detect reply reconstruction.
  const readings = [
    { from: 'km', input: '-9007199254740993', raw: '-9007199254740993' },
    { from: 'km', input: '18446744073709551615', raw: '18446744073709551615' },
    { from: 'm', input: '5000.0', raw: '5.00e0' },
  ];
  const child = fixture(readings);
  const run = await child.run();
  expect(child.requests).toHaveLength(4);
  const outbound = child.requests.map(line => JSON.parse(line));
  const ids = outbound.map(item => item.request_id);
  expect(new Set([...ids, runId, instanceId]).size).toBe(6);
  for (const item of outbound) {
    expect(Object.keys(item).sort()).toEqual(['args', 'op', 'request_id']);
    expect(item.request_id).toMatch(opaque);
  }
  expect(outbound[0]).toMatchObject({ op: 'unit_system.catalog', args: {} });
  for (const [index, { from, input }] of readings.entries()) {
    const args = `{"system":"metric","field":"length","from":"${from}","value":${input}}`;
    expect(parseExactJson(child.requests[index + 1])).toEqual({
      op: 'unit_system.reading', request_id: ids[index + 1], args: parseExactJson(args),
    });
  }
  expect(run.exchanges).toHaveLength(4);
  expect(child.events).toEqual(run.exchanges.flatMap(({ replyLine }, index) => {
    expect(replyLine).toContain(child.results[index]);
    expect(JSON.parse(replyLine)).toMatchObject({ run_id: runId, case_id: index === 0 ? null : identity.case_id, seq: index });
    return [`record ${replyLine}`, `deliver ${replyLine}`];
  }));
});

test('the reading route rejects duplicate arguments before request forwarding', () => {
  const suite = selectSuite('unit-system');
  const line = readingLine(1, 'km', '1.0');
  expect(readBatchMessage(line, runId, suite)).toMatchObject({ op: 'unit_system.reading' });
  expect(() => readBatchMessage(line.replace('"value":1.0', '"value":1,"value":1.0'), runId, suite)).toThrow(/duplicate/i);
});

const typeError = '{"error":{"code":"TypeError","detail":"Expected a number"}}';
const invalidReplies = [
  { name: 'a foreign error class', raw: typeError.replace('TypeError', 'ValueError'), reason: /error code|error class/i },
  { name: 'a null result', raw: '{"ok":null}', reason: /reading reply|numeric result/i },
  { name: 'duplicate result fields', raw: '{"ok":1,"ok":2}', reason: /duplicate/i },
];
for (const { name, raw, reason } of invalidReplies) {
  test(`a reading reply accepts the domain TypeError but rejects ${name}`, () => {
    const call = { ...reading, args: { system: 'metric', field: 'length', from: 'km', value: 'bad' } };
    expect(bindRustReply(rustReply(instanceId, typeError), instanceId, call)).toContain(typeError);
    expect(() => bindRustReply(rustReply(instanceId, raw), instanceId, call)).toThrow(reason);
  });
}

function compareWithStock(readings: readonly Reading[], { suite, revision }: RelayPlan) {
  const observationJsonl = `${observations(stockId, readings).join('\n')}\n`;
  const upstream = 'cd52891c1d391d0dcb625381e3a9462a06baab25';
  const testSha256 = '71ad46755342801a1938df13b6eb50d656c0a73d0921406a31add2039fe1442c';
  const stock = { runId: stockId, upstream, testSha256, exitCode: 0, observationJsonl };
  const approved: BatchEvidence['approved'] = {
    suite, revision, upstream, testSha256, stockObservationSha256: sha256(observationJsonl),
    cases: [{ nodeId, credit: 'behavior' }], tolerance: [],
    fault: { nodeId, seq: 1, failure: { type: 'AssertionError', path: 'tests/util/test_unit_system.py', line: 1 }, changed: { ok: 0 } },
  };
  return (run: StrictRun) => verifyCleanBatch(approved, stock, run);
}

test('evidence rejects rounding and changed numeric kinds independently of the pytest result', async () => {
  const wide = { from: 'km', input: '18446744073709551615', raw: '18446744073709551615' };
  const whole = { from: 'km', input: '5', raw: '5' };
  const child = fixture([wide, whole]);
  const compare = compareWithStock([wide, whole], child.plan);
  compare(await child.run());
  const changedInteger = await fixture([{ ...wide, raw: '18446744073709551614' }, whole]).run();
  expect(() => compare(changedInteger)).toThrow(/stock result/i);
  const changedKind = await fixture([wide, { ...whole, raw: '5.0' }]).run();
  expect(() => compare(changedKind)).toThrow(/stock result/i);
  const adapted = await fixture([wide, { ...whole, presented: '5.0' }]).run();
  expect(() => compare(adapted)).toThrow(/raw result differs from presented/i);
});

const rawValues = [
  { kind: 'Boolean', tokens: ['true', 'false'] },
  // Adjacent integers on each side of the old machine bounds alias as JS numbers.
  { kind: 'positive wide integer', tokens: ['18446744073709551616', '18446744073709551617'] },
  { kind: 'negative wide integer', tokens: ['-9223372036854775809', '-9223372036854775810'] },
  { kind: 'integer beyond binary64', tokens: ['9'.repeat(400), `${'9'.repeat(399)}8`] },
] as const;

function expectExactReadingExchange(
  child: ReturnType<typeof fixture>,
  run: Awaited<ReturnType<typeof relayStrictBatch>>,
  readings: readonly Reading[],
) {
  expect(child.requests).toHaveLength(readings.length + 1);
  expect(run.exchanges).toHaveLength(readings.length + 1);
  for (const [index, { from, input, raw }] of readings.entries()) {
    const seq = index + 1;
    const { requestLine, replyLine } = run.exchanges[seq];
    expect(requestLine).toBe(readingLine(seq, from, input));
    expect(/"value"\s*:\s*([^,}\s]+)/u.exec(child.requests[seq])?.[1]).toBe(input);
    expect(replyLine).toEndWith(`"result":${ok(raw)}}`);
    expect(child.events.slice(2 * seq, 2 * seq + 2)).toEqual([`record ${replyLine}`, `deliver ${replyLine}`]);
  }
}

for (const { kind, tokens } of rawValues) {
  test(`the household relay records and delivers ${kind} identity without coercion`, async () => {
    const readings = tokens.map(input => ({ from: 'km', input, raw: input }));
    const child = fixture(readings);
    const clean = await child.run();
    expectExactReadingExchange(child, clean, readings);
    const compare = compareWithStock(readings, child.plan);
    compare(clean);

    // A peer can return both valid values while returning the wrong one for
    // the first request. Replacing it in the trace is not a valid recovery.
    const changed = { ...readings[0], raw: tokens[1] };
    const wrong = await fixture([changed, readings[1]]).run();
    expect(() => compare(wrong)).toThrow(/exact stock result/i);
    const repaired = await fixture([{ ...changed, presented: tokens[0] }, readings[1]]).run();
    expect(() => compare(repaired)).toThrow(/raw result differs from presented/i);
  });

  test(`the Rust reply boundary accepts a household ${kind} result independently of request parsing`, () => {
    for (const token of tokens) {
      const value = kind === 'Boolean' ? token === 'true' : BigInt(token);
      const call = { ...reading, args: { system: 'metric', field: 'length', from: 'km', value } };
      const result = ok(token);
      expect(bindRustReply(rustReply(instanceId, result), instanceId, call)).toEndWith(`"result":${result}}`);
    }
  });
}

test('a one-bit float change stays visible even if the presented value is repaired', async () => {
  const input = '0.00037847248505033684';
  const readings = [{ from: 'km', input, raw: input }, { from: 'km', input: '-0.0', raw: '-0.0' }];
  const child = fixture(readings);
  const clean = await child.run();
  expectExactReadingExchange(child, clean, readings);
  const compare = compareWithStock(readings, child.plan);
  compare(clean);
  const changed = { ...readings[0], raw: '0.0003784724850503368' };
  const wrong = await fixture([changed, readings[1]]).run();
  expect(() => compare(wrong)).toThrow(/exact stock result/i);
  const repaired = await fixture([{ ...changed, presented: input }, readings[1]]).run();
  expect(() => compare(repaired)).toThrow(/raw result differs from presented/i);
});

test('a household reading keeps a typed unit error and cannot turn nonfinite arithmetic into success', () => {
  const call = { ...reading, args: { system: 'metric', field: 'length', from: 'nonsense', value: true } };
  const error = '{"error":{"code":"HomeAssistantError","detail":"nonsense is not a recognized distance unit."}}';
  expect(bindRustReply(rustReply(instanceId, error), instanceId, call)).toEndWith(`"result":${error}}`);
  const arithmetic = { ...call, args: { ...call.args, from: 'm', value: BigInt('9'.repeat(400)) } };
  expect(() => bindRustReply(rustReply(instanceId, '{"ok":{"$float":"Infinity"}}'), instanceId, arithmetic))
    .toThrow(/invalid reading reply/i);
});

test('other household operations cannot return reading-only values', () => {
  const call = { ...reading, op: 'unit_system.default', args: { system: 'metric', field: 'length' } };
  for (const token of ['true', '18446744073709551617']) {
    expect(() => bindRustReply(rustReply(instanceId, ok(token)), instanceId, call)).toThrow(/invalid default unit reply|unsupported.*integer/i);
  }
});

test('raw household tokens do not relax the shared unit conversion wire rules', () => {
  const wide = '18446744073709551617';
  const unit = (token: string) =>
    `${JSON.stringify({ ...reading, op: 'units.convert' }).slice(0, -1)},"args":{"converter":"DistanceConverter","from":"m","to":"km","value":${token}}}`;
  const suite = selectSuite('units');
  const call = readBatchMessage(unit(wide), runId, suite);
  if (call.kind !== 'call') throw Error('expected a unit conversion call');
  expect(rustRequest(call, instanceId)).toEndWith(`"value":${wide}}}`);
  expect(bindRustReply(rustReply(instanceId, ok('5.0')), instanceId, call)).toEndWith(`"result":${ok('5.0')}}`);
  expect(() => readBatchMessage(unit('true'), runId, suite)).toThrow(/invalid reading input/i);
  expect(() => bindRustReply(rustReply(instanceId, ok('true')), instanceId, call)).toThrow(/numeric result/i);
  expect(() => bindRustReply(rustReply(instanceId, ok(wide)), instanceId, call)).toThrow(/unsupported.*integer/i);
});
