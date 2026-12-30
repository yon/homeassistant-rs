import { expect, test } from 'bun:test';
import { type BatchEvidence, type Result, sha256, verifyCleanBatch } from './evidence';
import { type Launch, type RelayPlan, relayStrictBatch } from './relay';

const pin = 'cd52891c1d391d0dcb625381e3a9462a06baab25';
const path = 'tests/components/template/test_validators.py';
const nodeId = `${path}::test_enum[mm-None-config0-Received invalid test state: {} for entity test.test, expected one of mmmm, beer, is, good]`;
const diagnostic = 'Received invalid test state: mm for entity test.test, expected one of mmmm, beer, is, good';
const runId = '00000000-0000-4000-8000-000000000001';
const stockRunId = '00000000-0000-4000-8000-000000000002';
const plan: RelayPlan & { suite: 'template' | 'units' } = {
  suite: 'template', runId, revision: '74df57cd9805cda56536e1152dbe8bbd6a9450dd',
  pythonImage: `sha256:${'1'.repeat(64)}`, rustImage: `sha256:${'2'.repeat(64)}`,
  rustInstance: '00000000-0000-4000-8000-000000000003', timeoutMs: 5_000,
};

// One captured v1 call from the pinned stock suite, with only the run and
// attempt IDs changed. The fake lanes exercise the relay, not Rust behavior.
const request = {
  op: 'template.validate',
  args: {
    op: 'validate', target: { kind: 'assigned', entity_id: 'test.test', attribute: 'state' },
    validator: { kind: 'enum', members: ['mmmm', 'beer', 'is', 'good'], deprecated: [], on: null, off: null },
    input: { value: { kind: 'string', value: 'mm' }, display: 'mm' }, none_on_unknown_unavailable: false,
  },
};
const observed: Result = { ok: { result: { kind: 'null' }, diagnostic } };

function wire(id: string, presented: Result, errors: string[] = []) {
  const envelope = { v: 1, run_id: id };
  const attempt = { node_id: nodeId, case_id: `${id}:1` };
  const invocation = { ...envelope, ...attempt, ...request, phase: 'call', seq: 1 };
  const phase = (phase: string) => ({ ...envelope, ...attempt, kind: 'phase', phase, outcome: 'passed', xfail: false });
  return {
    call: { ...invocation, kind: 'call' },
    reply: (result: Result) => ({ ...envelope, kind: 'reply', case_id: attempt.case_id, seq: 1, result }),
    observations: [
      { ...envelope, kind: 'inventory', cases: [attempt] }, phase('setup'),
      { ...invocation, kind: 'trace', result: presented }, phase('call'), phase('teardown'),
      { ...envelope, kind: 'end', status: 0, imports: [], errors },
    ],
  };
}

function harness(raw: Result = observed, presented: Result = raw, errors: string[] = [],
  { before = [] as string[], operation = request.op, args = request.args as Record<string, unknown> | string } = {}) {
  const fixture = wire(runId, presented, errors);
  const pending = Promise.withResolvers<void>();
  const delivered = Promise.withResolvers<void>();
  const lines: string[] = [];
  const writes: string[] = [];
  const requestHeader = JSON.stringify({ ...fixture.call, op: operation, args: undefined }).slice(0, -1);
  const requestLine = `${requestHeader},"args":${typeof args === 'string' ? args : JSON.stringify(args)}}`;
  // Noncanonical spacing and escaping make byte preservation observable.
  const rawResult = JSON.stringify(raw, null, ' ').replaceAll('\n', '').replaceAll('Received', '\\u0052eceived');
  const replyLine = `${JSON.stringify(fixture.reply(raw)).split(',"result":', 1)[0]},"result":${rawResult}}`;
  const launch: Launch = role => role === 'pytest' ? {
    lines: (async function* () {
      for (const record of before) yield record;
      yield JSON.stringify(fixture.observations[0]);
      yield JSON.stringify(fixture.observations[1]);
      yield requestLine;
      await delivered.promise;
      for (const item of fixture.observations.slice(2)) yield JSON.stringify(item);
    })(),
    async write(line) { lines.push(`delivered ${line}`); delivered.resolve(); },
    closeInput() {}, async stop() {}, exited: Promise.resolve(0),
  } : {
    lines: (async function* () {
      await pending.promise;
      if (before.length && JSON.parse(writes[0]).op === 'units.catalog') {
        yield `{"request_id":"${JSON.parse(writes[0]).request_id}","result":{"ok":{"converters":{},"enums":{}}}}`;
      } else {
        yield `{"request_id":"${JSON.parse(writes[0]).request_id}","result":${rawResult}}`;
      }
    })(),
    async write(line) { writes.push(line); lines.push('requested'); pending.resolve(); },
    closeInput() {}, async stop() {}, exited: Promise.resolve(0),
  };
  return { launch, lines, writes, replyLine, requestLine };
}

const stockJsonl = `${wire(stockRunId, observed).observations.map(item => JSON.stringify(item)).join('\n')}\n`;
const testDigest = 'c67a1050b00b6091ea19e5732d32c8ab1d80b7dc01a22c9b14ab4d8a89eebaf8';
const approved: BatchEvidence['approved'] & { suite: 'template' } = {
  suite: 'template', revision: plan.revision, upstream: pin, testSha256: testDigest,
  stockObservationSha256: sha256(stockJsonl), cases: [{ nodeId, credit: 'behavior' }], tolerance: [],
  fault: { nodeId, seq: 1, changed: { ok: { result: { kind: 'null' }, diagnostic: null } },
    failure: { type: 'AssertionError', path, line: 55 } },
};
const stock = { runId: stockRunId, upstream: pin, testSha256: testDigest, exitCode: 0, observationJsonl: stockJsonl };

test('the shared relay accounts for a template batch without a catalog and records the reply before delivery', async () => {
  const peer = harness();
  const run = await relayStrictBatch(plan, peer.launch, ({ replyLine }) => peer.lines.push(`recorded ${replyLine}`));
  expect(peer.lines).toEqual(['requested', `recorded ${peer.replyLine}`, `delivered ${peer.replyLine}`]);
  const sent = JSON.parse(peer.writes[0]);
  expect(sent).toEqual({ op: request.op, args: request.args, request_id: expect.stringMatching(/^[a-f0-9-]{36}$/) });
  expect(sent.request_id).not.toBe(plan.runId);
  expect(sent.request_id).not.toBe(plan.rustInstance);
  expect(run.exchanges).toEqual([{ requestLine: peer.requestLine, replyLine: peer.replyLine }]);
  expect(() => verifyCleanBatch(approved, stock, run)).not.toThrow();
});

test('unit collection still requires the Rust catalog when the relay can run a catalog-free template batch', async () => {
  await expect(relayStrictBatch({ ...plan, suite: 'units' } as typeof plan, harness().launch, () => {}))
    .rejects.toThrow(/missing|unexpected.*inventory/i);
});

test.each([
  [{ kind: 'int', value: 1 }, /template.*integer|decimal string/i],
  [{ kind: 'int', value: '1_2' }, /template.*integer|decimal string/i],
  [{ kind: 'float', value: '1e9999' }, /template.*float/i],
] as const)('a malformed tagged Rust result stops before any presentation (%j)', async (result, error) => {
  const peer = harness({ ok: { result, diagnostic: null } });
  await expect(relayStrictBatch(plan, peer.launch, () => {})).rejects.toThrow(error);
  expect(peer.lines).toEqual(['requested']);
});

test('a presenter cannot substitute the expected template diagnostic for a different raw diagnostic', async () => {
  const peer = harness({ ok: { result: { kind: 'null' }, diagnostic: 'a different Rust diagnostic' } }, observed);
  const run = await relayStrictBatch(plan, peer.launch, () => {});
  expect(() => verifyCleanBatch(approved, stock, run)).toThrow(/raw result differs from presented result/i);
});

test('a binding error caught inside pytest disqualifies template evidence even after ordinary phase reports', async () => {
  const peer = harness({ error: { code: 'BindingError', detail: 'missing identity token' } }, observed, ['missing identity token']);
  const run = await relayStrictBatch(plan, peer.launch, () => {});
  expect(() => verifyCleanBatch(approved, stock, run)).toThrow(/binding error/i);
});

const catalog = JSON.stringify({ v: 1, kind: 'call', run_id: runId, case_id: null, node_id: null, seq: 0,
  phase: 'collection', op: 'units.catalog', args: {} });

test('template selection rejects a catalog before writing to Rust', async () => {
  const peer = harness(observed, observed, [], { before: [catalog] });
  await expect(relayStrictBatch(plan, peer.launch, () => {})).rejects.toThrow(/catalog.*template|template.*catalog/i);
  expect(peer.writes).toEqual([]);
});

test('template selection rejects a unit conversion after collection', async () => {
  const peer = harness(observed, observed, [], { operation: 'units.convert',
    args: { converter: 'DistanceConverter', from: 'm', to: 'km', value: 1000 } });
  await expect(relayStrictBatch(plan, peer.launch, () => {})).rejects.toThrow(/operation.*template|template.*operation/i);
  expect(peer.writes).toEqual([]);
});

test('unit selection rejects a template call after successful unit bootstrap', async () => {
  const peer = harness(observed, observed, [], { before: [catalog] });
  await expect(relayStrictBatch({ ...plan, suite: 'units' } as typeof plan, peer.launch, () => {}))
    .rejects.toThrow(/unknown operation|operation.*unit|unit.*operation/i);
  expect(peer.writes.map(line => JSON.parse(line).op)).toEqual(['units.catalog']);
});

function numberArguments(min: unknown, input: string) {
  return {
    op: 'validate', target: { kind: 'preview', name: 'Test', attribute: 'state' },
    validator: { kind: 'number', return_type: 'int', bounds: { kind: 'minimum', min } },
    input: { value: { kind: 'int', value: input }, display: input },
    none_on_unknown_unavailable: false,
  };
}

test('the relay keeps the exact wide decimal bound and input from the bound replay', async () => {
  // Rawls supplemental minimum case: these adjacent integers collapse as JS numbers.
  const input = '18446744073709551616';
  const min = '18446744073709551617';
  const peer = harness(observed, observed, [], { args: numberArguments(min, input) });
  await relayStrictBatch(plan, peer.launch, () => {});
  expect(peer.writes[0]).toContain(`"min":"${min}"`);
  expect(peer.writes[0]).toContain(`"value":"${input}"`);
});

test('a bare JSON whole float is not a valid template bound even when it fits in an integer', async () => {
  const args = JSON.stringify(numberArguments('bound', '1')).replace('"min":"bound"', '"min":1.0');
  const peer = harness(observed, observed, [], { args });
  await expect(relayStrictBatch(plan, peer.launch, () => {})).rejects.toThrow(/float.*bound|bound.*float/i);
  expect(peer.writes).toEqual([]);
});

test('a tagged template float bound retains the original negative zero representation', async () => {
  const peer = harness(observed, observed, [], { args: numberArguments({ float: '-0.0' }, '0') });
  await relayStrictBatch(plan, peer.launch, () => {});
  expect(peer.writes[0]).toContain('"min":{"float":"-0.0"}');
});

test('a template target cannot carry a pytest node identity to Rust', async () => {
  const args = { ...request.args, target: { ...request.args.target, node_id: nodeId } };
  const peer = harness(observed, observed, [], { args });
  await expect(relayStrictBatch(plan, peer.launch, () => {})).rejects.toThrow(/template.*target/i);
  expect(peer.writes).toEqual([]);
});

test('an enum validator cannot carry extra runner metadata to Rust', async () => {
  const args = { ...request.args, validator: { ...request.args.validator, run_id: runId } };
  const peer = harness(observed, observed, [], { args });
  await expect(relayStrictBatch(plan, peer.launch, () => {})).rejects.toThrow(/template.*validator/i);
  expect(peer.writes).toEqual([]);
});

test('a repeated template argument is rejected before relay even if one key uses a Unicode escape', async () => {
  const args = JSON.stringify(request.args).replace('"op":"validate"', String.raw`"\u006fp":"identifier","op":"validate"`);
  const peer = harness(observed, observed, [], { args });
  await expect(relayStrictBatch(plan, peer.launch, () => {})).rejects.toThrow(/duplicate.*op/i);
  expect(peer.writes).toEqual([]);
});

test('a duplicate key in a captured template request cannot earn proof when its last value matches', async () => {
  const peer = harness();
  const run = await relayStrictBatch(plan, peer.launch, () => {});
  const exchanges = run.exchanges.map(({ requestLine, replyLine }) => ({
    requestLine: requestLine.replace('"op":"validate"', '"op":"identifier","op":"validate"'), replyLine,
  }));
  expect(() => verifyCleanBatch(approved, stock, { ...run, exchanges })).toThrow(/duplicate.*op/i);
});

// The exact approved v1 request and outcome in #134, comment 8191518063.
const unboundedNumber = {
  op: 'validate',
  target: { kind: 'assigned', entity_id: 'test.test', attribute: 'state' },
  validator: { kind: 'number', return_type: 'int' },
  input: { value: { kind: 'string', value: '-324.4564' }, display: '-324.4564' },
};
const unboundedReply: Result = { ok: { result: { kind: 'int', value: '-324' }, diagnostic: null } };

async function expectUnchangedTemplateArgs(args: Record<string, unknown>, reply: Result = observed) {
  const peer = harness(reply, reply, [], { args });
  await relayStrictBatch(plan, peer.launch, () => {});
  expect(peer.writes.map(line => JSON.parse(line).args)).toStrictEqual([args]);
}

test('the approved unbounded number request reaches Rust without filling either omitted field', async () => {
  await expectUnchangedTemplateArgs(unboundedNumber, unboundedReply);
});

test('the absence flag can be omitted when number bounds are explicitly supplied', async () => {
  await expectUnchangedTemplateArgs({
    ...unboundedNumber, validator: { ...unboundedNumber.validator, bounds: { kind: 'unbounded' } },
  }, unboundedReply);
});

test('number bounds can be omitted when the absence flag is explicitly supplied', async () => {
  await expectUnchangedTemplateArgs({ ...unboundedNumber, none_on_unknown_unavailable: false }, unboundedReply);
});

const membership = { kind: 'item_in_list', items: [request.args.input], items_attribute: 'choices', stringify_result: true };
const enumFields = { kind: 'enum', members: ['mmmm', 'beer'], deprecated: ['beer'], on: 'mmmm', off: 'beer' };
const { deprecated: _deprecated, ...withoutDeprecated } = enumFields;
const { on: _on, ...withoutOn } = enumFields;
const { off: _off, ...withoutOff } = enumFields;

// Use a canned valid reply here. The assertion is about the request sent on
// the wire, so it does not credit the fake peer with validator behavior.
test.each([
  ['both boolean lists', { kind: 'boolean' }],
  ['boolean as_true', { kind: 'boolean', as_false: ['no'] }],
  ['boolean as_false', { kind: 'boolean', as_true: ['yes'] }],
  ['all enum options', { kind: 'enum', members: enumFields.members }],
  ['enum deprecated', withoutDeprecated],
  ['enum on', withoutOn],
  ['enum off', withoutOff],
  ['list_of_strings none_on_empty', { kind: 'list_of_strings' }],
  ['both membership options with a null item snapshot', { kind: 'item_in_list', items: null }],
  ['item_in_list items_attribute', { kind: membership.kind, items: membership.items, stringify_result: true }],
  ['item_in_list stringify_result', { kind: membership.kind, items: membership.items, items_attribute: 'choices' }],
] as const)('%s can stay omitted without changing the supplied fields', async (_name, validator) => {
  await expectUnchangedTemplateArgs({ ...request.args, validator });
});

test.each([
  ['unknown validation field', { ...request.args, unknown: true }, /template validation fields/i],
  ['unknown boolean field', { ...request.args, validator: { kind: 'boolean', as_true: [], as_false: [], unknown: true } },
    /template boolean validator fields/i],
  ['null absence flag', { ...request.args, none_on_unknown_unavailable: null }, /template absence flag/i],
  ['null boolean list', { ...request.args, validator: { kind: 'boolean', as_true: null, as_false: [] } },
    /template boolean validator value/i],
  ['missing enum members', { ...request.args, validator: { kind: 'enum', deprecated: [], on: null, off: null } },
    /template enum validator fields/i],
  ['missing numeric return type', { ...request.args, validator: { kind: 'number', bounds: { kind: 'unbounded' } } },
    /template numeric validator fields/i],
  ['missing membership snapshot', { ...request.args, validator: { kind: 'item_in_list', items_attribute: null, stringify_result: false } },
    /template membership validator fields/i],
  ['incomplete inclusive bounds', { ...numberArguments(1, '2'), validator: { kind: 'number', return_type: 'int', bounds: { kind: 'inclusive', min: 1 } } },
    /template bounds fields/i],
] as const)('%s still stops before Rust', async (_name, args, error) => {
  const peer = harness(observed, observed, [], { args });
  await expect(relayStrictBatch(plan, peer.launch, () => {})).rejects.toThrow(error);
  expect(peer.writes).toEqual([]);
});
