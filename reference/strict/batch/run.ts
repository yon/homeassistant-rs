import { strict as assert } from 'node:assert';
import { mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { parseArgs } from 'node:util';
import pin from '../../manifest.json';
import { type Control, launchContainers } from './container';
import { type BatchEvidence, type Trace, checkSharedFault, checkStock, faultCallInventory, faultTargets, sha256, verifyBatchEvidence, verifyCleanBatch } from './evidence';
import { finiteFloat, parseExactJson, stringifyExactJson, wireInteger } from './exact-json';
import { type Mutation, buildPytest, buildRust, committedHead, committedTree } from './images';
import { checkUnitMessage, finite, object, readBatchMessage, result, uuid } from './protocol';
import { type RelayPlan, relayStrictBatch } from './relay';
import { captureStock, prepareUpstream } from './stock';
import { type Suite, selectSuite, suiteInfo } from './suites';

const requiredFaults = {
  units: ['arithmetic-factory', 'ratio', 'allow_none', 'type-error', 'invalid-label'],
  template: ['enum', 'identifier'],
  scaling: ['states', 'int_states', 'scale', 'scale_to_int'],
} as const;
type Kind = typeof requiredFaults[Suite][number];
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

function approveMutants(suite: Suite, faults: readonly Fault[], stock: readonly Trace[]) {
  const kinds = requiredFaults[suite];
  const { target } = suiteInfo(suite);
  assert.equal(faults.length, kinds.length, 'Require one Rust behavior fault for every required category');
  assert.deepEqual(faults.map(fault => fault.kind).sort(), [...kinds].sort(), 'Missing or duplicate required Rust behavior fault');
  const locations = new Set<string>();
  const changes = new Set<string>();
  for (const fault of faults) {
    const change = JSON.stringify([fault.mutation.path, fault.mutation.before, fault.mutation.after]);
    assert(!changes.has(change), 'Reused mutant source change');
    changes.add(change);
    assert.equal(Boolean(fault.sharedDirect), fault.kind === 'arithmetic-factory', 'Only the shared arithmetic and factory fault has two targets');
    if (fault.omittedAfterAssertion !== undefined) {
      assert(suite === 'scaling' && fault.kind === 'scale' && fault.seq === 1, 'Unexpected fault call omission');
      assert.deepEqual(fault.omittedAfterAssertion, [2], 'Wrong call omitted after the first scaling assertion');
    }
    faultCallInventory(stock, fault);
    checkSharedFault(fault, stock);
    for (const targetCall of faultTargets(fault)) {
      const id = JSON.stringify([targetCall.nodeId, targetCall.seq]);
      assert(!locations.has(id), 'Reused mutant target');
      locations.add(id);
      assert(targetCall.failure?.path === target && finite(targetCall.failure.line) && Number.isSafeInteger(targetCall.failure.line) &&
        targetCall.failure.line > 0 && typeof targetCall.failure.type === 'string' && targetCall.failure.type.length > 0, 'Missing upstream mutant failure location');
      result(targetCall.changed, false, suite);
    }
    const trace = stock.find(item => item.node_id === fault.nodeId && item.seq === fault.seq);
    assert(trace?.phase === 'call', 'Mutant target must be an observed stock call');
    switch (fault.kind) {
      case 'enum':
        assert(trace.op === 'template.validate' && trace.args.op === 'validate' &&
          object(trace.args.validator, 'enum validator').kind === 'enum', 'Wrong operation for template enum fault');
        break;
      case 'identifier':
        assert(trace.op === 'template.validate' && trace.args.op === 'identifier' && trace.args.kind === 'repair',
          'Wrong operation for template identifier fault');
        break;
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
      case 'states':
      case 'int_states':
      case 'scale':
      case 'scale_to_int':
        assert.equal(trace.op, `scaling.${fault.kind}`, 'Wrong operation for scaling fault');
        assert('ok' in trace.result, 'Mutant must target a successful scaling operation');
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

async function run({ candidate, stockTrace, upstream, suite }: { candidate: string; stockTrace?: string; upstream?: string; suite: Suite }) {
  const info = suiteInfo(suite);
  const { target, testDigest } = info;
  const planFile = { units: 'unit-plan.json', template: 'template-plan.json', scaling: 'scaling-plan.json' }[suite];
  const manifestBytes = readFileSync(join(import.meta.dir, planFile));
  const manifest = object(parseExactJson(manifestBytes.toString()), 'reviewed manifest') as unknown as Manifest;
  assert(Array.isArray(manifest.tolerance) && Array.isArray(manifest.faults), 'Incomplete reviewed batch manifest');
  assert(suite === 'units' || manifest.tolerance.length === 0, 'Only units may have approved result tolerances');
  const revision = committedHead(candidate);
  const scratch = mkdtempSync(join(tmpdir(), 'ha-strict-batch-'));
  try {
    const stockSource = upstream ?? prepareUpstream(scratch);
    const newRunId = crypto.randomUUID();
    const { observations: observationJsonl, extrasLockSha256 } = stockTrace
      ? { observations: new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(readFileSync(stockTrace)), extrasLockSha256: undefined }
      : captureStock(scratch, stockSource, newRunId, suite);
    const firstLine = observationJsonl.split('\n', 1)[0];
    const runId = stockTrace ? object(JSON.parse(firstLine), 'stock inventory').run_id : newRunId;
    assert(typeof runId === 'string', 'Missing stock run identity');
    assert.equal(stockContentSha256(observationJsonl, runId), manifest.stockContentSha256, 'Wrong reviewed stock content');
    const inventory = readBatchMessage(firstLine, runId, suite);
    assert(inventory.kind === 'inventory' && inventory.cases.length === info.cases, 'Wrong pinned test inventory size');
    const cases = inventory.cases.map(({ node_id: nodeId }) => {
      assert(nodeId.startsWith(`${target}::`), 'Wrong upstream test path');
      return { nodeId, credit: suite === 'units' && nodeId.startsWith(`${target}::test_all_converters[`) ? 'metadata' as const : 'behavior' as const };
    });
    assert.equal(cases.filter(item => item.credit === 'metadata').length, info.metadata, 'Wrong pinned metadata case count');
    const stock = { runId, upstream: pin.commit, testSha256: testDigest, exitCode: 0, observationJsonl };
    const approved = { suite, revision, upstream: pin.commit, testSha256: testDigest, stockObservationSha256: sha256(observationJsonl),
      cases, tolerance: manifest.tolerance, fault: manifest.faults[0] };
    const expected = checkStock(approved, stock);
    assert.equal(expected.length, info.calls, 'Wrong pinned call count');
    // This is the only message regex asserted by the complete pinned file.
    // Python interpreter-specific TypeError details remain in the evidence.
    const errorDetails = expected.filter(item => item.node_id.startsWith(`${target}::test_convert_invalid_unit[`) && 'error' in item.result)
      .map(item => ({ nodeId: item.node_id, seq: item.seq, pattern: 'is not a recognized .* unit' }));
    approveMutants(suite, manifest.faults, expected);
    const pytest = buildPytest(join(scratch, 'pytest'), stockSource, suite);
    const cleanImage = buildRust(join(scratch, 'clean'), candidate, revision, suite);
    const attempt = (rustImage: string, control?: Control) => {
      const plan: RelayPlan = { suite, runId: crypto.randomUUID(), rustInstance: crypto.randomUUID(), revision,
        pythonImage: pytest.image, rustImage, timeoutMs: 120_000 };
      return relayStrictBatch(plan, launchContainers(plan, control), () => {});
    };
    const clean = await attempt(cleanImage.image);
    verifyCleanBatch({ ...approved, errorDetails }, stock, clean);
    const caughtCore = await attempt(cleanImage.image, 'caught-core');
    const controlEnd = caughtCore.observations.at(-1);
    assert(controlEnd?.kind === 'end' && controlEnd.status !== 0, 'Caught Core import did not invalidate pytest');
    assert.deepEqual(controlEnd.imports, [info.coreProbe], 'Did not observe the caught Core import');
    assert.equal(caughtCore.exchanges.length, clean.exchanges.length, 'Caught import prevented running the full batch');
    assert.throws(() => verifyCleanBatch({ ...approved, errorDetails }, stock, caughtCore), /Unexpected Python Core import/);
    const caughtBinding = suite !== 'units' ? await attempt(cleanImage.image, 'caught-binding') : undefined;
    if (caughtBinding) {
      const end = caughtBinding.observations.at(-1);
      assert(end?.kind === 'end' && end.status !== 0, 'Caught binding error did not invalidate pytest');
      assert.deepEqual(end.errors, [suite === 'scaling' ? 'invalid scaling input number' : 'unsupported template input: object'],
        'Did not observe the caught binding error');
      assert.equal(caughtBinding.exchanges.length, clean.exchanges.length, 'Caught binding error prevented running the full batch');
      assert.throws(() => verifyCleanBatch(approved, stock, caughtBinding), /binding error/i);
    }
    const faults = [];
    const seen = new Set([cleanImage.image]);
    for (const fault of manifest.faults) {
      const artifact = buildRust(join(scratch, `fault-${fault.kind}`), candidate, revision, suite, fault.mutation);
      assert(!seen.has(artifact.image), 'Reused Rust fault image');
      seen.add(artifact.image);
      const run = await attempt(artifact.image);
      const verdict = verifyBatchEvidence({ approved: { ...approved, errorDetails, fault }, stock, clean, fault: run });
      faults.push({ fault, run, verdict });
    }
    return { suite, revision, tree: committedTree(candidate, revision), manifestSha256: sha256(manifestBytes), manifest,
      test: target, testDigest, upstream: pin.commit, stockRuntime: { python: pin.python, pytest: '9.2.0', lockSha256: pin.lockSha256, extrasLockSha256 },
      pytest, rust: cleanImage, stock: { ...stock, observationSha256: approved.stockObservationSha256,
        capture: stockTrace ? 'external' : 'local-pinned' }, clean, caughtCore, caughtBinding, faults };
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

if (import.meta.main) {
  const { values } = parseArgs({ args: Bun.argv.slice(2), strict: true, options: {
    candidate: { type: 'string', default: '.' }, 'stock-trace': { type: 'string' },
    upstream: { type: 'string' }, suite: { type: 'string', default: 'units' }, output: { type: 'string', default: 'strict-batch-result.json' },
  } });
  const { candidate = '.', 'stock-trace': stockTrace, upstream } = values;
  const suite = selectSuite(values.suite ?? 'units');
  const output = resolve(values.output ?? 'strict-batch-result.json');
  assert(![candidate, stockTrace, upstream].some(input => input && resolve(input) === output), 'Batch output must be separate from inputs');
  await publishBatch(output, () => run({ candidate, stockTrace, upstream, suite }));
  console.log(`Verified isolated ${suite} batch: ${output}`);
}
