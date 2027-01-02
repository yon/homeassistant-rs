import { expect, test } from 'bun:test';
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Call } from './evidence';
import { type Lane, type RelayPlan, relayStrictBatch } from './relay';
import { publishBatch } from './run';
import type { Suite } from './suites';

const plan: RelayPlan = {
  runId: '00000000-0000-4000-8000-000000000001',
  revision: '250b3e7964fdb2c197c7985f6b6a1fe1cd0a078d',
  pythonImage: `sha256:${'1'.repeat(64)}`, rustImage: `sha256:${'2'.repeat(64)}`,
  rustInstance: '00000000-0000-4000-8000-000000000002', timeoutMs: 5_000,
};
const env = { v: 1 as const, run_id: plan.runId };
const caseIdentity = { case_id: `${plan.runId}:1`, node_id: 'tests/util/test_unit_conversion.py::test_get_unit_ratio[ApparentPowerConverter-mVA-VA-1000]' };
const catalog: Call = { ...env, kind: 'call', case_id: null, node_id: null, seq: 0, phase: 'collection', op: 'units.catalog', args: {} };
const first: Call = { ...env, ...caseIdentity, kind: 'call', seq: 1, phase: 'call', op: 'units.ratio', args: { converter: 'ApparentPowerConverter', from: 'mVA', to: 'VA' } };
// The repeated call has the same operation and args. Its identity must not repeat.
const calls = [catalog, first, { ...first, seq: 2 }];
const results = [
  '{ "ok": { "enums": {}, "converters": {} } }',
  '{ "ok": 1.000e3 }',
  '{ "ok": 1000.0 }',
];
const requestLines = calls.map(call => JSON.stringify(call));
const opaqueId = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

type Disruption = { reply: 'foreign' | 'replay' | 'extra-field' | 'invalid-result' } | { eof: 'pytest' | 'rust' };

function harness(disruption?: Disruption) {
  const launches: string[] = [];
  const events: string[] = [];
  const stopped: string[] = [];
  const prompts: string[] = [];
  const requestSignal = [Promise.withResolvers<void>(), Promise.withResolvers<void>(), Promise.withResolvers<void>()];
  const replySignal = [Promise.withResolvers<void>(), Promise.withResolvers<void>(), Promise.withResolvers<void>()];
  const raw: string[] = [];
  const eof = disruption && 'eof' in disruption ? disruption.eof : undefined;
  const fault = disruption && 'reply' in disruption ? disruption.reply : undefined;
  const pytestReply = (i: number, line: string) => {
    const { case_id, seq } = calls[i];
    return `${JSON.stringify({ ...env, kind: 'reply', case_id, seq }).slice(0, -1)},"result":${line}}`;
  };
  const launch = (role: 'pytest' | 'rust', image: string): Lane => {
    launches.push(`${role} ${image}`);
    if (role === 'rust') return {
      lines: (async function* () {
        for (const [i, result] of results.entries()) {
          await requestSignal[i].promise;
          if (eof === 'rust' && i === 2) return;
          const outbound = JSON.parse(prompts[i]);
          const endpointResult = i === 1 && fault === 'invalid-result' ? '{"ok":true}' : result;
          // Speak the old envelope on the base so the red reaches the
          // wire-byte assertion instead of stopping at an unrelated parse.
          let line = pytestReply(i, endpointResult);
          if (typeof outbound.request_id === 'string') {
            let id = outbound.request_id;
            if (i === 1 && fault === 'foreign') id = '00000000-0000-4000-8000-000000000099';
            if (i === 1 && fault === 'replay') id = JSON.parse(prompts[0]).request_id;
            const extra = i === 1 && fault === 'extra-field' ? `,"case_id":${JSON.stringify(caseIdentity.case_id)}` : '';
            line = `{"request_id":${JSON.stringify(id)}${extra},"result":${endpointResult}}`;
          }
          raw.push(line);
          yield line;
        }
      })(),
      write: async (line) => {
        const index = prompts.push(line) - 1;
        requestSignal[index].resolve();
      },
      closeInput: () => {}, stop: async () => { stopped.push(role); }, exited: Promise.resolve(0),
    };
    let received = 0;
    return {
      lines: (async function* () {
        yield requestLines[0];
        await replySignal[0].promise;
        yield JSON.stringify({ ...env, kind: 'inventory', cases: [caseIdentity] });
        yield JSON.stringify({ ...env, ...caseIdentity, kind: 'phase', phase: 'setup', outcome: 'passed', xfail: false });
        for (const [i, call] of calls.entries()) {
          if (i === 0) continue;
          yield requestLines[i];
          await replySignal[i].promise;
          yield `${JSON.stringify({ ...call, kind: 'trace' }).slice(0, -1)},"result":${results[i]}}`;
        }
        for (const phase of ['call', 'teardown']) {
          yield JSON.stringify({ ...env, ...caseIdentity, kind: 'phase', phase, outcome: 'passed', xfail: false });
        }
        if (eof === 'pytest') return;
        yield JSON.stringify({ ...env, kind: 'end', status: 0, imports: [], errors: [] });
      })(),
      write: async (line) => {
        events.push(`deliver ${line}`);
        replySignal[received++].resolve();
      },
      closeInput: () => {}, stop: async () => { stopped.push(role); }, exited: Promise.resolve(0),
    };
  };
  return { launch, launches, events, stopped, prompts, raw };
}

for (const [suite, reason] of [
  ['conditions', 'Batch suite conditions is registered but not yet enabled'],
  ['conditions-typo', 'Unknown batch suite'],
] as const) {
  test(`the relay rejects ${suite} before invoking any callback`, async () => {
    const child = harness();
    const recorded: string[] = [];
    // A direct JavaScript caller can supply a suite outside the TypeScript union.
    const message = await relayStrictBatch({ ...plan, suite: suite as Suite }, child.launch,
      ({ requestLine }) => { recorded.push(requestLine); })
      .then(() => 'Resolved a run', (error: Error) => error.message);
    expect({ message, launches: child.launches, recorded }).toEqual({ message: reason, launches: [], recorded: [] });
  });
}

test('the relay uses the checked suite even if a launcher changes the plan to another executable suite', async () => {
  const child = harness();
  const supplied = { ...plan, suite: 'units' as Suite };
  const completed = await relayStrictBatch(supplied, (role, image) => {
    if (role === 'pytest') supplied.suite = 'scaling';
    return child.launch(role, image);
  }, () => {});
  expect(child.launches).toEqual([`pytest ${plan.pythonImage}`, `rust ${plan.rustImage}`]);
  expect(completed.exchanges.map(exchange => exchange.requestLine)).toEqual(requestLines);
  expect(completed.exitCode).toBe(0);
});

test('the actual Rust writes contain only the operation, arguments and a fresh opaque identity', async () => {
  const acrossAttempts = new Set<string>();
  for (let attempt = 0; attempt < 2; attempt += 1) {
    const child = harness();
    await relayStrictBatch(plan, child.launch, () => {});
    expect(child.launches).toEqual([`pytest ${plan.pythonImage}`, `rust ${plan.rustImage}`]);
    expect(child.prompts).toHaveLength(calls.length);
    for (const [i, bytes] of child.prompts.entries()) {
      const { op, args } = calls[i];
      const prompt = JSON.parse(bytes);
      expect(Object.keys(prompt).sort()).toEqual(['args', 'op', 'request_id']);
      expect(prompt).toEqual({ op, args, request_id: expect.stringMatching(opaqueId) });
      expect(bytes).not.toContain(caseIdentity.node_id);
      expect(bytes).not.toContain(plan.runId);
      expect(acrossAttempts.has(prompt.request_id)).toBe(false);
      acrossAttempts.add(prompt.request_id);
    }
  }
});

test('trusted metadata and exact Rust result bytes are recorded before the same result reaches pytest', async () => {
  const child = harness();
  const completed = await relayStrictBatch(plan, child.launch, ({ replyLine }) => { child.events.push(`record ${replyLine}`); });
  expect(child.launches).toEqual([`pytest ${plan.pythonImage}`, `rust ${plan.rustImage}`]);
  expect(completed.exchanges.map(({ requestLine }) => requestLine)).toEqual(requestLines);
  expect(child.events).toEqual(completed.exchanges.flatMap(({ replyLine }, i) => {
    const { case_id, seq } = calls[i];
    expect(JSON.parse(replyLine)).toEqual({ ...env, kind: 'reply', case_id, seq, result: JSON.parse(results[i]) });
    expect(child.raw[i]).toContain(results[i]);
    expect(replyLine).toContain(results[i]);
    return [`record ${replyLine}`, `deliver ${replyLine}`];
  }));
  expect(completed.observations.at(-1)).toEqual({ ...env, kind: 'end', status: 0, imports: [], errors: [] });
});

const wrongReply = [
  { name: 'foreign request identity', reply: 'foreign', reason: /request.*identit|wrong.*reply/i },
  { name: 'replayed catalog identity', reply: 'replay', reason: /request.*identit|wrong.*reply/i },
  { name: 'forged case identity field', reply: 'extra-field', reason: /reply.*fields/i },
  { name: 'malformed result', reply: 'invalid-result', reason: /numeric result/i },
] as const;
for (const { name, reply, reason } of wrongReply) {
  test(`a reply with a ${name} stops both processes without replay or a completed run`, async () => {
    const child = harness({ reply });
    await expect(relayStrictBatch(plan, child.launch, ({ replyLine }) => { child.events.push(`record ${replyLine}`); })).rejects.toThrow(reason);
    expect(child.stopped.sort()).toEqual(['pytest', 'rust']);
    expect(child.launches).toEqual([`pytest ${plan.pythonImage}`, `rust ${plan.rustImage}`]);
    expect(child.prompts).toHaveLength(2);
    expect(child.events).toHaveLength(2);
    expect(child.events[0]).toStartWith('record ');
    expect(child.events[1]).toStartWith('deliver ');
    expect(child.events[1]).toContain(results[0]);
  });
}

const incomplete = [
  { lane: 'rust' as const, reason: /(?:rust|reply).*(?:eof|ended|closed|missing)|(?:eof|ended|closed|missing).*(?:rust|reply)/i, delivered: 2 },
  { lane: 'pytest' as const, reason: /(?:pytest|end record).*(?:eof|ended|closed|missing)|(?:eof|ended|closed|missing).*(?:pytest|end record)/i, delivered: 3 },
];
for (const { lane, reason, delivered } of incomplete) {
  test(`${lane} ending after a valid prefix stops both processes without replay or a completed run`, async () => {
    const child = harness({ eof: lane });
    // Both processes report exit zero. Captured diagnostics cannot stand in
    // for a resolved StrictRun when a reply or the terminal record is absent.
    await expect(relayStrictBatch(plan, child.launch, ({ replyLine }) => { child.events.push(`record ${replyLine}`); })).rejects.toThrow(reason);
    expect(child.stopped.sort()).toEqual(['pytest', 'rust']);
    expect(child.launches).toEqual([`pytest ${plan.pythonImage}`, `rust ${plan.rustImage}`]);
    expect(child.prompts).toHaveLength(calls.length);
    expect(child.events.filter(item => item.startsWith('deliver ')).map(line => JSON.parse(line.slice('deliver '.length)).result))
      .toEqual(results.slice(0, delivered).map(line => JSON.parse(line)));
  });
}

test('a truncated attempt cannot publish fresh proof or leave a prior success in place', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'batch-rejected-proof-'));
  try {
    const output = join(dir, 'proof.json');
    writeFileSync(output, '{"stale":true}\n');
    const child = harness({ eof: 'pytest' });
    await expect(publishBatch(output, () => relayStrictBatch(plan, child.launch, () => {}))).rejects.toThrow(/pytest eof/i);
    expect(existsSync(output)).toBe(false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
