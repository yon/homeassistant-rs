import { strict as assert } from 'node:assert';
import { mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { parseArgs } from 'node:util';
import pin from '../../manifest.json';
import { launchContainers } from './container';
import { type BatchEvidence, type Trace, checkSharedFault, checkStock, faultTargets, sha256, verifyBatchEvidence, verifyCleanBatch } from './evidence';
import { finiteFloat, parseExactJson, stringifyExactJson, wireInteger } from './exact-json';
import { type Mutation, buildPytest, buildRust, committedHead, committedTree, target, testDigest } from './images';
import { checkUnitMessage, finite, object, readMessage, result, uuid } from './protocol';
import { type RelayPlan, relayStrictBatch } from './relay';
import { captureStock, prepareUpstream } from './stock';

const kinds = ['arithmetic-factory', 'ratio', 'allow_none', 'type-error', 'invalid-label'] as const;
type Kind = typeof kinds[number];
type Fault = BatchEvidence['approved']['fault'] & { kind: Kind; mutation: Mutation };
type Manifest = Pick<BatchEvidence['approved'], 'tolerance'> & {
  stockContentSha256: string;
  faults: readonly Fault[];
};

export function stockContentSha256(observations: string, runId: string) {
  uuid(runId);
  // Keep the original bytes for evidence. Only those two identity fields are
  // normalized when comparing independent captures of the same pinned suite.
  const pattern = new RegExp(`("(?:run_id|case_id)"\\s*:\\s*")${runId}(?=[:"])`, 'g');
  return sha256(observations.replace(pattern, (_match, field: string) => `${field}00000000-0000-4000-8000-000000000000`));
}

function approveMutants(faults: readonly Fault[], stock: readonly Trace[]) {
  assert.equal(faults.length, kinds.length, 'Require one Rust behavior fault for every required category');
  assert.deepEqual(faults.map(fault => fault.kind).sort(), [...kinds].sort(), 'Missing or duplicate required Rust behavior fault');
  const locations = new Set<string>();
  const changes = new Set<string>();
  for (const fault of faults) {
    const change = JSON.stringify([fault.mutation.path, fault.mutation.before, fault.mutation.after]);
    assert(!changes.has(change), 'Reused mutant source change');
    changes.add(change);
    assert.equal(Boolean(fault.sharedDirect), fault.kind === 'arithmetic-factory', 'Only the shared arithmetic and factory fault has two targets');
    checkSharedFault(fault, stock);
    for (const targetCall of faultTargets(fault)) {
      const id = JSON.stringify([targetCall.nodeId, targetCall.seq]);
      assert(!locations.has(id), 'Reused mutant target');
      locations.add(id);
      assert(targetCall.failure?.path === target && finite(targetCall.failure.line) && Number.isSafeInteger(targetCall.failure.line) &&
        targetCall.failure.line > 0 && typeof targetCall.failure.type === 'string' && targetCall.failure.type.length > 0, 'Missing upstream mutant failure location');
      result(targetCall.changed);
      assert(!stock.some(trace => trace.node_id === targetCall.nodeId && trace.seq > targetCall.seq),
        'Mutant must target the last call so an expected assertion cannot omit later observations');
    }
    const trace = stock.find(item => item.node_id === fault.nodeId && item.seq === fault.seq);
    assert(trace?.phase === 'call', 'Mutant target must be an observed stock call');
    switch (fault.kind) {
      case 'arithmetic-factory':
        assert(trace.op === 'units.factory' && 'ok' in trace.result && finiteFloat(trace.result.ok) !== undefined && trace.args.from !== trace.args.to,
          'Shared mutant must target conversion arithmetic');
        break;
      case 'ratio':
      case 'allow_none':
        assert.equal(trace.op, `units.${fault.kind}`, 'Wrong operation for mutant target');
        assert('ok' in trace.result, 'Mutant must target a successful stock operation');
        break;
      case 'type-error':
      case 'invalid-label':
        assert.equal(trace.op, 'units.convert', 'Wrong operation for conversion error mutant');
        assert('error' in trace.result, 'Mutant must target a stock conversion error');
        assert.equal(trace.result.error.code, fault.kind === 'type-error' ? 'TypeError' : 'HomeAssistantError', 'Wrong stock error for mutant target');
        break;
    }
  }
}

function receiptInputs(receipt: unknown) {
  const records = new Set<unknown>();
  if (receipt === null || typeof receipt !== 'object') return records;
  const { clean, caughtCore, faults } = object(receipt, 'receipt');
  const runs = [clean, caughtCore, ...(Array.isArray(faults) ? faults.map(item => object(item, 'fault').run) : [])];
  for (const run of runs) {
    if (run === undefined) continue;
    const { observations, runId } = object(run, 'recorded run');
    assert(Array.isArray(observations) && typeof runId === 'string', 'Missing receipt observations or run identity');
    for (const row of observations) {
      const observation = object(row, 'recorded observation');
      if (observation.kind !== 'trace') continue;
      const args = object(observation.args, 'recorded arguments');
      if (typeof args.value === 'bigint' && !wireInteger(args.value)) {
        checkUnitMessage(observation, runId);
        records.add(args);
      }
    }
  }
  return records;
}

export async function publishBatch(output: string, verify: () => Promise<unknown>) {
  const work = join(dirname(output), `.${basename(output)}.lock`);
  mkdirSync(work, { mode: 0o700 });
  try {
    rmSync(output, { force: true });
    const receipt = await verify();
    const pending = join(work, 'result.json');
    writeFileSync(pending, `${stringifyExactJson(receipt, receiptInputs(receipt))}\n`, { flag: 'wx', mode: 0o600 });
    renameSync(pending, output);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

async function run({ candidate, stockTrace, upstream }: { candidate: string; stockTrace?: string; upstream?: string }) {
  const manifestBytes = readFileSync(join(import.meta.dir, 'unit-plan.json'));
  const manifest = object(parseExactJson(manifestBytes.toString()), 'reviewed manifest') as unknown as Manifest;
  assert(Array.isArray(manifest.tolerance) && Array.isArray(manifest.faults), 'Incomplete reviewed batch manifest');
  const revision = committedHead(candidate);
  const scratch = mkdtempSync(join(tmpdir(), 'ha-strict-batch-'));
  try {
    const stockSource = upstream ?? prepareUpstream(scratch);
    const newRunId = crypto.randomUUID();
    const observationJsonl = stockTrace
      ? new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(readFileSync(stockTrace))
      : captureStock(scratch, stockSource, newRunId);
    const firstLine = observationJsonl.split('\n', 1)[0];
    const runId = stockTrace ? object(JSON.parse(firstLine), 'stock inventory').run_id : newRunId;
    assert(typeof runId === 'string', 'Missing stock run identity');
    assert.equal(stockContentSha256(observationJsonl, runId), manifest.stockContentSha256, 'Wrong reviewed stock content');
    const inventory = readMessage(firstLine, runId);
    assert(inventory.kind === 'inventory' && inventory.cases.length === 256, 'Wrong pinned test inventory size');
    const cases = inventory.cases.map(({ node_id: nodeId }) => {
      assert(nodeId.startsWith(`${target}::`), 'Wrong upstream test path');
      return { nodeId, credit: nodeId.startsWith(`${target}::test_all_converters[`) ? 'metadata' as const : 'behavior' as const };
    });
    assert.equal(cases.filter(item => item.credit === 'metadata').length, 31, 'Wrong pinned metadata case count');
    const stock = { runId, upstream: pin.commit, testSha256: testDigest, exitCode: 0, observationJsonl };
    const approved = { revision, upstream: pin.commit, testSha256: testDigest, stockObservationSha256: sha256(observationJsonl),
      cases, tolerance: manifest.tolerance, fault: manifest.faults[0] };
    const expected = checkStock(approved, stock);
    // This is the only message regex asserted by the complete pinned file.
    // Python interpreter-specific TypeError details remain in the evidence.
    const errorDetails = expected.filter(item => item.node_id.startsWith(`${target}::test_convert_invalid_unit[`) && 'error' in item.result)
      .map(item => ({ nodeId: item.node_id, seq: item.seq, pattern: 'is not a recognized .* unit' }));
    approveMutants(manifest.faults, expected);
    const pytest = buildPytest(join(scratch, 'pytest'), stockSource);
    const cleanImage = buildRust(join(scratch, 'clean'), candidate, revision);
    const attempt = (rustImage: string, control?: 'caught-core') => {
      const plan: RelayPlan = { runId: crypto.randomUUID(), rustInstance: crypto.randomUUID(), revision,
        pythonImage: pytest.image, rustImage, timeoutMs: 120_000 };
      return relayStrictBatch(plan, launchContainers(plan, control), () => {});
    };
    const clean = await attempt(cleanImage.image);
    verifyCleanBatch({ ...approved, errorDetails }, stock, clean);
    const caughtCore = await attempt(cleanImage.image, 'caught-core');
    const controlEnd = caughtCore.observations.at(-1);
    assert(controlEnd?.kind === 'end' && controlEnd.status !== 0, 'Caught Core import did not invalidate pytest');
    assert.deepEqual(controlEnd.imports, ['homeassistant.core'], 'Did not observe the caught Core import');
    assert.equal(caughtCore.exchanges.length, clean.exchanges.length, 'Caught import prevented running the full batch');
    assert.throws(() => verifyCleanBatch({ ...approved, errorDetails }, stock, caughtCore), /Unexpected Python Core import/);
    const faults = [];
    const seen = new Set([cleanImage.image]);
    for (const fault of manifest.faults) {
      const artifact = buildRust(join(scratch, `fault-${fault.kind}`), candidate, revision, fault.mutation);
      assert(!seen.has(artifact.image), 'Reused Rust fault image');
      seen.add(artifact.image);
      const run = await attempt(artifact.image);
      const verdict = verifyBatchEvidence({ approved: { ...approved, errorDetails, fault }, stock, clean, fault: run });
      faults.push({ fault, run, verdict });
    }
    return { revision, tree: committedTree(candidate, revision), manifestSha256: sha256(manifestBytes), manifest,
      test: target, testDigest, upstream: pin.commit, stockRuntime: { python: pin.python, pytest: '9.2.0', lockSha256: pin.lockSha256 },
      pytest, rust: cleanImage, stock: { ...stock, observationSha256: approved.stockObservationSha256,
        capture: stockTrace ? 'external' : 'local-pinned' }, clean, caughtCore, faults };
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

if (import.meta.main) {
  const { values } = parseArgs({ args: Bun.argv.slice(2), strict: true, options: {
    candidate: { type: 'string', default: '.' }, 'stock-trace': { type: 'string' },
    upstream: { type: 'string' }, output: { type: 'string', default: 'strict-batch-result.json' },
  } });
  const { candidate = '.', 'stock-trace': stockTrace, upstream } = values;
  const output = resolve(values.output ?? 'strict-batch-result.json');
  assert(![candidate, stockTrace, upstream].some(input => input && resolve(input) === output), 'Batch output must be separate from inputs');
  await publishBatch(output, () => run({ candidate, stockTrace, upstream }));
  console.log(`Verified isolated unit conversion batch: ${output}`);
}
