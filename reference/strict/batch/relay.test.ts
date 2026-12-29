import { expect, test } from 'bun:test';
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Call, Reply } from './evidence';
import { type Lane, type RelayPlan, relayStrictBatch } from './relay';
import { publishBatch } from './run';

const plan: RelayPlan = {
  runId: '00000000-0000-4000-8000-000000000001',
  revision: '250b3e7964fdb2c197c7985f6b6a1fe1cd0a078d',
  pythonImage: `sha256:${'1'.repeat(64)}`, rustImage: `sha256:${'2'.repeat(64)}`,
  rustInstance: '00000000-0000-4000-8000-000000000002', timeoutMs: 5_000,
};
const env = { v: 1 as const, run_id: plan.runId };
const caseIdentity = { case_id: `${plan.runId}:1`, node_id: 'tests/util/test_unit_conversion.py::test_unit_conversion[AreaConverter]' };
const catalog: Call = { ...env, kind: 'call', case_id: null, node_id: null, seq: 0, phase: 'collection', op: 'units.catalog', args: {} };
const first: Call = { ...env, ...caseIdentity, kind: 'call', seq: 1, phase: 'call', op: 'units.convert', args: { converter: 'AreaConverter', from: 'm²', to: 'km²', value: 1 } };
const second: Call = { ...first, seq: 2, args: { ...first.args, value: 2 } };
const replies: Reply[] = [
  { ...env, kind: 'reply', case_id: null, seq: 0, result: { ok: { enums: {}, converters: {} } } },
  { ...env, kind: 'reply', case_id: caseIdentity.case_id, seq: 1, result: { ok: 0.000001 } },
  { ...env, kind: 'reply', case_id: caseIdentity.case_id, seq: 2, result: { ok: 0.000002 } },
];

type Disruption = { reply: Partial<Reply> } | { eof: 'pytest' | 'rust' };

function harness(disruption?: Disruption) {
  const launches: string[] = [];
  const events: string[] = [];
  const stopped: string[] = [];
  const prompts: string[] = [];
  const requestSignal = [Promise.withResolvers<void>(), Promise.withResolvers<void>(), Promise.withResolvers<void>()];
  const replySignal = [Promise.withResolvers<void>(), Promise.withResolvers<void>(), Promise.withResolvers<void>()];
  const raw = replies.map((reply, i) => JSON.stringify(
    i === 1 && disruption && 'reply' in disruption ? { ...reply, ...disruption.reply } : reply,
    null, 1,
  ).replaceAll('\n', ''));
  const eof = disruption && 'eof' in disruption ? disruption.eof : undefined;
  const calls = [catalog, first, second];
  const launch = (role: 'pytest' | 'rust', image: string): Lane => {
    launches.push(`${role} ${image}`);
    if (role === 'rust') return {
      lines: (async function* () {
        for (const [i, line] of raw.entries()) {
          await requestSignal[i].promise;
          if (eof === 'rust' && i === 2) return;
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
        yield JSON.stringify(catalog);
        await replySignal[0].promise;
        yield JSON.stringify({ ...env, kind: 'inventory', cases: [caseIdentity] });
        yield JSON.stringify({ ...env, ...caseIdentity, kind: 'phase', phase: 'setup', outcome: 'passed', xfail: false });
        for (const [i, call] of calls.entries()) {
          if (i === 0) continue;
          yield JSON.stringify(call);
          await replySignal[i].promise;
          yield JSON.stringify({ ...call, kind: 'trace', result: replies[i].result });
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

test('one process pair forwards all calls and records each unchanged reply before delivery', async () => {
  const child = harness();
  const completed = await relayStrictBatch(plan, child.launch, ({ replyLine }) => { child.events.push(`record ${replyLine}`); });
  expect(child.launches).toEqual([`pytest ${plan.pythonImage}`, `rust ${plan.rustImage}`]);
  expect(child.prompts).toEqual([catalog, first, second].map(call => JSON.stringify(call)));
  expect(child.events).toEqual(child.raw.flatMap(line => [`record ${line}`, `deliver ${line}`]));
  expect(completed.exchanges).toEqual(child.raw.map((replyLine, i) => ({ requestLine: child.prompts[i], replyLine })));
  expect(completed.observations.at(-1)).toEqual({ ...env, kind: 'end', status: 0, imports: [], errors: [] });
});

const wrongIdentity = [
  { name: 'foreign run', reply: { run_id: 'foreign' }, reason: /foreign|run id/i },
  { name: 'wrong case in the same run', reply: { case_id: `${plan.runId}:2` }, reason: /case|identity/i },
  { name: 'wrong sequence in the same case', reply: { seq: 2 }, reason: /sequence|identity/i },
];
for (const { name, reply, reason } of wrongIdentity) {
  test(`a reply with a ${name} stops both processes without replay or a completed run`, async () => {
    const child = harness({ reply });
    await expect(relayStrictBatch(plan, child.launch, ({ replyLine }) => { child.events.push(`record ${replyLine}`); })).rejects.toThrow(reason);
    expect(child.stopped.sort()).toEqual(['pytest', 'rust']);
    expect(child.launches).toEqual([`pytest ${plan.pythonImage}`, `rust ${plan.rustImage}`]);
    expect(child.prompts).toEqual([catalog, first].map(call => JSON.stringify(call)));
    expect(child.events.filter(item => item.startsWith('deliver '))).toEqual([`deliver ${child.raw[0]}`]);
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
    expect(child.prompts).toEqual([catalog, first, second].map(call => JSON.stringify(call)));
    expect(child.events.filter(item => item.startsWith('deliver '))).toEqual(child.raw.slice(0, delivered).map(line => `deliver ${line}`));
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
