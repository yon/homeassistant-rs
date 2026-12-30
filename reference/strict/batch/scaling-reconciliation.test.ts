import { expect, test } from 'bun:test';
import type { Call } from './evidence';
import { bindRustReply, readBatchMessage } from './protocol';
import { type Launch, type RelayPlan, relayStrictBatch } from './relay';
import { selectSuite } from './suites';

const runId = '10000000-0000-4000-8000-000000000000';
const identity = {
  case_id: `${runId}:1`,
  node_id: 'tests/util/test_scaling.py::test_scale_to_ranged_value_large[50-127.5-128]',
};
const call: Call = {
  v: 1, run_id: runId, kind: 'call', ...identity, seq: 1, phase: 'call',
  op: 'scaling.scale', args: { source: ['1', '100'], target: ['1', '255'], value: '50' },
};
const reverse: Call = { ...call, seq: 2, args: { source: ['1', '255'], target: ['1', '100'], value: '128' } };
const requestId = '20000000-0000-4000-8000-000000000000';
// Synthetic replies select wire representations independently of the scaler.
const firstResult = '{ "ok": { "kind": "float", "value": "-0.0e+0" } }';
const secondResult = '{ "ok": { "kind": "float", "value": "50.0" } }';
const reply = (result: string, id = requestId) => `{"request_id":"${id}","result":${result}}`;

test('scaling sends both directions through the shared relay without sending pytest identities to Rust', async () => {
  const plan: RelayPlan = {
    suite: selectSuite('scaling'), runId, revision: '1'.repeat(40), timeoutMs: 5_000,
    pythonImage: `sha256:${'2'.repeat(64)}`, rustImage: `sha256:${'3'.repeat(64)}`, rustInstance: requestId,
  };
  const requests: string[] = [];
  const events: string[] = [];
  const signals = [Promise.withResolvers<void>(), Promise.withResolvers<void>()];
  const launch: Launch = (role) => {
    const lifecycle = { closeInput: () => {}, stop: async () => {}, exited: Promise.resolve(0) };
    if (role === 'rust') return {
      ...lifecycle,
      lines: (async function* () {
        for (const [index, result] of [firstResult, secondResult].entries()) {
          await signals[index].promise;
          yield reply(result, JSON.parse(requests[index]).request_id);
        }
      })(),
      write: async (line) => { signals[requests.push(line) - 1].resolve(); },
    };
    const scope = { v: 1, run_id: runId };
    return {
      ...lifecycle,
      lines: (async function* () {
        yield JSON.stringify({ ...scope, kind: 'inventory', cases: [identity] });
        yield JSON.stringify(call);
        yield JSON.stringify(reverse);
        yield JSON.stringify({ ...scope, kind: 'end', status: 0, imports: [], errors: [] });
      })(),
      write: async (line) => { events.push(`deliver ${line}`); },
    };
  };
  const completed = await relayStrictBatch(plan, launch, ({ replyLine }) => { events.push(`record ${replyLine}`); });
  const outbound = requests.map(line => JSON.parse(line));
  expect(outbound).toEqual([call, reverse].map(({ op, args }) => ({
    op, args, request_id: expect.stringMatching(/^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/),
  })));
  expect(new Set([...outbound.map(item => item.request_id), runId, requestId]).size).toBe(4);
  expect(completed.exchanges).toHaveLength(2);
  expect(events).toEqual(completed.exchanges.flatMap(({ replyLine }, index) => {
    expect(JSON.parse(replyLine)).toMatchObject({ run_id: runId, case_id: identity.case_id, seq: index + 1 });
    expect(replyLine).toContain([firstResult, secondResult][index]);
    return [`record ${replyLine}`, `deliver ${replyLine}`];
  }));
});

test('ambiguous scaling calls stop before the Rust peer', () => {
  const suite = selectSuite('scaling');
  const original = JSON.stringify(call);
  expect(readBatchMessage(original, runId, suite)).toEqual(call);
  expect(() => readBatchMessage(original.replace('"value":"50"', '"value":"1","value":"50"'), runId, suite))
    .toThrow(/duplicate/i);
  expect(() => readBatchMessage(original.replace('"value":"50"', '"value":"50","case_id":"leak"'), runId, suite))
    .toThrow(/scaling arguments/i);
});

test('scaling rejects foreign replies, duplicate result fields and fractional integer text', () => {
  expect(bindRustReply(reply(firstResult), requestId, call)).toContain(firstResult);
  expect(() => bindRustReply(reply(firstResult, runId), requestId, call)).toThrow(/request identity/i);
  expect(() => bindRustReply(reply('{"ok":{"kind":"float","value":"0.0","value":"-0.0"}}'), requestId, call))
    .toThrow(/duplicate/i);
  expect(() => bindRustReply(reply('{"ok":{"kind":"int","value":"127.5"}}'), requestId, call))
    .toThrow(/scaling numeric result/i);
});
