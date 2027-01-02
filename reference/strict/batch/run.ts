import { strict as assert } from 'node:assert';
import { mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { isDeepStrictEqual, parseArgs } from 'node:util';
import pin from '../../manifest.json';
import { canonical, enrolled, membershipTuple, verifyCohortInventory } from './cohort';
import { type ConditionFaultAttempt, type ConditionFaultManifest, type ConditionFaultName, conditionFaultManifest, verifyConditionFaults } from './conditions-faults';
import { type Control, launchContainers } from './container';
import { type BatchEvidence, type BatchVerdict, type StrictRun, type Trace, accountConditionObservations, checkDistinctRunIds, checkSharedFault, checkStock, faultCallInventory, faultTargets, sha256, verifyBatchEvidence, verifyCleanBatch, verifyCleanConditionEvidence } from './evidence';
import { finiteFloat, parseExactJson, stringifyExactJson, wireInteger } from './exact-json';
import { type Mutation, buildPytest, buildRust, committedHead, committedTree, stageRust } from './images';
import { checkBatchMessage, checkUnitMessage, finite, object, readBatchMessage, result, uuid } from './protocol';
import { type ConditionStrictRun, type RelayPlan, relayStrictBatch } from './relay';
import { captureStock, prepareUpstream } from './stock';
import { type Suite, selectExecutableSuite, suiteInfo } from './suites';

const requiredFaults = {
  units: ['arithmetic-factory', 'ratio', 'allow_none', 'type-error', 'invalid-label'],
  template: ['enum', 'identifier'],
  scaling: ['states', 'int_states', 'scale', 'scale_to_int'],
  'unit-system': ['metric-wind', 'us-wind', 'membership', 'lookup', 'constructor', 'default', 'reading'],
} as const;
type OtherSuite = keyof typeof requiredFaults;
type Kind = typeof requiredFaults[OtherSuite][number];
type Fault = BatchEvidence['approved']['fault'] & { kind: Kind; mutation: Mutation };
type Manifest = Pick<BatchEvidence['approved'], 'tolerance' | 'cohort' | 'catalog' | 'errorDetails'> & {
  stockContentSha256: string;
  faults: readonly Fault[];
};

type CompletedBatchRuns = Readonly<{
  stock: BatchEvidence['stock'] & { observationSha256: string };
  clean: StrictRun;
  caughtCore: StrictRun;
  caughtBinding: StrictRun | undefined;
  faults: readonly Readonly<{ run: StrictRun; fault: BatchEvidence['approved']['fault']; verdict: BatchVerdict }>[];
}>;
type ConditionStock = CompletedBatchRuns['stock'];
type ConditionSourceHashes = ConditionFaultAttempt['sources']['before'];
type ConditionFault = Readonly<{ name: ConditionFaultName; run: ConditionStrictRun; sources: ConditionFaultAttempt['sources'] }>;
type CompletedConditionRuns = Readonly<{
  suite: 'conditions';
  stock: ConditionStock;
  clean: ConditionStrictRun;
  caughtCore: ConditionStrictRun;
  caughtBinding?: ConditionStrictRun;
  faults: readonly ConditionFault[];
}>;
type ConditionApproval = Readonly<{
  upstream: string;
  testSha256: string;
  stockContentSha256: string;
  faultManifest: ConditionFaultManifest;
}>;

// Two independent stock captures of the pinned upstream agree after only run
// and case identities are normalized. Never derive this pin from a candidate.
const conditionStockSha256 = '3223665a3d2f41abe261fcef26e9c94deaf90dd57425674caae3415c9ecc99c2';
const conditionProbe = {
  core: suiteInfo('conditions').coreProbe,
  binding: 'unrepresentable condition value: object',
};

export function stockContentSha256(observations: string, runId: string, cohort?: ReadonlyArray<{ nodeId: string; credit: string }>) {
  uuid(runId);
  // Keep the original bytes for evidence. Only those two identity fields are
  // normalized when comparing independent captures of the same pinned suite.
  const pattern = new RegExp(`("(?:run_id|case_id)"\\s*:\\s*")${runId}(?=[:"])`, 'g');
  const stableId = '00000000-0000-4000-8000-000000000000';
  const normalized = observations.replace(pattern, (_match, field: string) => field + stableId);
  if (!cohort) return sha256(normalized);
  // Only complete membership calls can move. Verify the original, unsorted
  // accounting separately and retain its actual bytes in the receipt.
  const nodes = new Set(cohort.filter(item => item.credit === 'metadata').map(item => item.nodeId));
  const lines = normalized.trimEnd().split('\n').map(line => readBatchMessage(line, stableId, 'unit-system'));
  const calls = new Map<string, string[]>();
  for (const row of lines) {
    if (row.kind !== 'trace' || !nodes.has(row.node_id)) continue;
    const entries = calls.get(row.node_id) ?? [];
    entries.push(membershipTuple(row));
    calls.set(row.node_id, entries);
  }
  for (const entries of calls.values()) entries.sort();
  return sha256(lines.map(row => row.kind === 'trace' && nodes.has(row.node_id)
    ? canonical({ node: row.node_id, seq: row.seq, tuple: calls.get(row.node_id)?.[row.seq - 1] })
    : canonical(row)).join('\n'));
}

function approveMutants(suite: OtherSuite, faults: readonly Fault[], stock: readonly Trace[]) {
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
    assert.equal(Boolean(fault.additionalTarget), fault.kind === 'default', 'Only the unit system default has an additional target');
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
      const observed = stock.filter(item => item.node_id === targetCall.nodeId && (targetCall.membershipInput
        ? isDeepStrictEqual(item.args, targetCall.membershipInput) : item.seq === targetCall.seq));
      assert(observed.length === 1 && observed[0].phase === 'call', 'Mutant needs one reviewed stock operation');
      assert.equal(Boolean(targetCall.membershipInput), fault.kind === 'membership', 'Only a membership target can be selected by input');
      if (targetCall !== fault && targetCall.omittedAfterAssertion !== undefined) {
        assert(fault.kind === 'default' && targetCall.seq === 4, 'Unexpected additional target call omission');
        assert.deepEqual(targetCall.omittedAfterAssertion, [5, 6, 7, 8], 'Wrong calls omitted after mass assertion');
      }
      result(targetCall.changed, false, suite, observed[0].op);
    }
    const trace = stock.find(item => item.node_id === fault.nodeId && (fault.membershipInput
      ? isDeepStrictEqual(item.args, fault.membershipInput) : item.seq === fault.seq));
    assert(trace?.phase === 'call', 'Mutant target must be an observed stock call');
    switch (fault.kind) {
      case 'enum': {
        const validator = object(trace.args.validator, 'enum validator');
        assert(trace.op === 'template.validate' && trace.args.op === 'validate' && validator.kind === 'enum',
          'Wrong operation for template enum fault');
        break;
      }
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
      case 'metric-wind':
      case 'us-wind':
      case 'membership':
        assert(trace.op === 'unit_system.converted_unit' && 'ok' in trace.result, 'Wrong unit system target fault');
        break;
      case 'lookup':
      case 'constructor':
        assert.equal(trace.op, fault.kind === 'lookup' ? 'unit_system.lookup' : 'unit_system.construct', 'Wrong unit system error fault');
        assert('error' in trace.result && trace.result.error.code === 'ValueError', 'Expected a stock unit system error');
        break;
      case 'default':
      case 'reading':
        assert.equal(trace.op, fault.kind === 'default' ? 'unit_system.defaults' : 'unit_system.reading', 'Wrong unit system value fault');
        assert('ok' in trace.result, 'Expected a stock unit system result');
        break;
    }
  }
}

function receiptWideFields(receipt: unknown) {
  const wide = (value: unknown) => typeof value === 'bigint' && !wireInteger(value);
  const records = new Map<unknown, 'value' | 'ok'>();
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
      const outcome = object(observation.result, 'recorded result');
      if (!wide(args.value) && !wide(outcome.ok)) continue;
      if (observation.op === 'unit_system.reading') checkBatchMessage(observation, runId, 'unit-system');
      else checkUnitMessage(observation, runId);
      if (wide(args.value)) records.set(args, 'value');
      if (wide(outcome.ok)) records.set(outcome, 'ok');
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
    writeFileSync(pending, `${stringifyExactJson(receipt, receiptWideFields(receipt))}\n`, { flag: 'wx', mode: 0o600 });
    renameSync(pending, output);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

function approvedConditionStock(approved: ConditionApproval, stock: ConditionStock) {
  assert.equal(stock.upstream, approved.upstream, 'Wrong upstream pin');
  assert.equal(stock.testSha256, approved.testSha256, 'Wrong test digest');
  assert.equal(stockContentSha256(stock.observationJsonl, stock.runId), approved.stockContentSha256, 'Wrong reviewed stock content');
  assert.equal(sha256(stock.observationJsonl), stock.observationSha256, 'Wrong stock observation digest');
  return { upstream: approved.upstream, testSha256: approved.testSha256, stockObservationSha256: stock.observationSha256 };
}

function verifyConditionControl(approved: ReturnType<typeof approvedConditionStock>, stock: ConditionStock,
  control: ConditionStrictRun, kind: Control) {
  const probe = kind === 'caught-core' ? 'Caught Core import' : 'Caught binding error';
  const { observationJsonl, runId } = control;
  assert(observationJsonl.endsWith('\n'), `${probe}: missing terminal record`);
  const start = observationJsonl.lastIndexOf('\n', observationJsonl.length - 2) + 1;
  const end = readBatchMessage(observationJsonl.slice(start), runId, 'conditions');
  assert(end.kind === 'end' && end.status === 1 && control.exitCode === 1, `${probe} did not invalidate pytest`);
  assert.deepEqual(end, control.observations.at(-1), `${probe}: terminal record differs from captured evidence`);
  assert.deepEqual(end.imports, kind === 'caught-core' ? [conditionProbe.core] : [], `${probe}: wrong imports`);
  assert.deepEqual(end.errors, kind === 'caught-binding' ? [conditionProbe.binding] : [], `${probe}: wrong binding errors`);

  // Only the deliberate terminal marker may differ. Apply regular clean
  // accounting to every original phase, call and raw reply in the control.
  const taken = { ...end, status: 0, imports: [], errors: [] };
  verifyCleanConditionEvidence(approved, stock, {
    ...control, exitCode: 0, observationJsonl: `${observationJsonl.slice(0, start)}${JSON.stringify(taken)}\n`,
  });
}

function verifyCompletedConditions(batch: CompletedConditionRuns, approval: ConditionApproval) {
  const { stock, clean, caughtCore, caughtBinding, faults } = batch;
  assert(caughtBinding, 'Missing caught binding control');
  const runs = [clean, caughtCore, caughtBinding, ...faults.map(({ run }) => run)];
  checkDistinctRunIds(stock, ...runs);
  assert.match(clean.revision, /^[a-f0-9]{40}$/u, 'Missing committed condition revision');
  const instances = new Set<string>();
  for (const run of runs) {
    uuid(run.rustInstance);
    assert(!instances.has(run.rustInstance), 'Reused condition Rust instance');
    instances.add(run.rustInstance);
    assert.equal(run.revision, clean.revision, 'Wrong condition candidate revision');
    assert.match(run.rustImage, /^sha256:[a-f0-9]{64}$/u, 'Wrong condition Rust image identity');
    assert.match(run.pythonImage, /^sha256:[a-f0-9]{64}$/u, 'Wrong condition pytest image identity');
    assert.equal(run.pythonImage, clean.pythonImage, 'Wrong condition pytest image');
  }
  for (const control of [caughtCore, caughtBinding]) {
    assert.equal(control.rustImage, clean.rustImage, 'Condition control used the wrong Rust image');
  }
  assert.equal(new Set([clean.rustImage, ...faults.map(({ run }) => run.rustImage)]).size,
    faults.length + 1, 'Reused condition Rust fault image');
  const approvedStock = approvedConditionStock(approval, stock);
  const coverage = verifyCleanConditionEvidence(approvedStock, stock, clean);
  verifyConditionControl(approvedStock, stock, caughtCore, 'caught-core');
  verifyConditionControl(approvedStock, stock, caughtBinding, 'caught-binding');
  const baseline = { ...accountConditionObservations(stock, 'stock'), runId: stock.runId };
  const plans = new Map(approval.faultManifest.faults.map(plan => [plan.name, plan]));
  const attempts = faults.map(({ name, run, sources }) => {
    const plan = plans.get(name);
    assert(plan, `Unapproved condition fault: ${name}`);
    return { ...accountConditionObservations(run, 'strict', plan.expectedFailures),
      name, runId: run.runId, exchanges: run.exchanges, sources };
  });
  verifyConditionFaults(approval.faultManifest, baseline, clean.runId, attempts);
  return coverage;
}

export function publishCompletedBatch(output: string, complete: () => Promise<CompletedBatchRuns>): Promise<void>;
export function publishCompletedBatch(output: string, complete: () => Promise<CompletedConditionRuns>, approval: ConditionApproval): Promise<void>;
export function publishCompletedBatch(output: string, complete: () => Promise<CompletedBatchRuns | CompletedConditionRuns>, approval?: ConditionApproval) {
  return publishBatch(output, async () => {
    const batch = await complete();
    if ('suite' in batch && batch.suite === 'conditions') {
      assert(approval, 'Missing independent condition approval');
      return { ...batch, coverage: verifyCompletedConditions(batch, approval), approved: approval };
    }
    assert(!approval, 'Condition approval requires condition runs');
    checkDistinctRunIds(batch.stock, batch.clean, batch.caughtCore,
      ...(batch.caughtBinding ? [batch.caughtBinding] : []), ...batch.faults.map(({ run }) => run));
    return batch;
  });
}

type RunInputs = { candidate: string; stockTrace?: string; upstream?: string };
function batchPlan<S extends Suite>(suite: S, revision: string, pythonImage: string, rustImage: string): RelayPlan & { suite: S } {
  return { suite, revision, pythonImage, rustImage, runId: crypto.randomUUID(), rustInstance: crypto.randomUUID(), timeoutMs: 120_000 };
}

function stockFile(stockTrace: string) {
  return new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(readFileSync(stockTrace));
}

function stockIdentity(observationJsonl: string) {
  const runId = object(JSON.parse(observationJsonl.split('\n', 1)[0]), 'stock inventory').run_id;
  assert(typeof runId === 'string', 'Missing stock run identity');
  uuid(runId);
  return runId;
}

async function run({ candidate, stockTrace, upstream, suite }: RunInputs & { suite: OtherSuite }) {
  const info = suiteInfo(suite);
  const { target, testDigest } = info;
  const planFile = { units: 'unit-plan.json', template: 'template-plan.json', scaling: 'scaling-plan.json', 'unit-system': 'unit-system-plan.json' }[suite];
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
      ? { observations: stockFile(stockTrace), extrasLockSha256: undefined }
      : captureStock(scratch, stockSource, newRunId, suite);
    const firstLine = observationJsonl.split('\n', 1)[0];
    const runId = stockTrace ? stockIdentity(observationJsonl) : newRunId;
    assert.equal(stockContentSha256(observationJsonl, runId, manifest.cohort), manifest.stockContentSha256, 'Wrong reviewed stock content');
    const inventory = readBatchMessage(firstLine, runId, suite);
    assert(inventory.kind === 'inventory' && inventory.cases.length === info.cases, 'Wrong pinned test inventory size');
    assert.equal(Boolean(manifest.cohort), suite === 'unit-system', 'Missing or unexpected reviewed cohort');
    const cases = manifest.cohort?.filter(enrolled) ?? inventory.cases.map(({ node_id: nodeId }) => {
      assert(nodeId.startsWith(`${target}::`), 'Wrong upstream test path');
      return { nodeId, credit: suite === 'units' && nodeId.startsWith(`${target}::test_all_converters[`) ? 'metadata' as const : 'behavior' as const };
    });
    assert.equal(cases.filter(item => item.credit === 'metadata').length, info.metadata, 'Wrong pinned metadata case count');
    const coverage = manifest.cohort && verifyCohortInventory(manifest.cohort, inventory.cases.map(row => row.node_id), cases.map(row => row.nodeId));
    if (suite === 'unit-system') {
      assert.deepEqual(coverage, { behavior: 187, metadata: 23, deferred: [
        target + '::test_imperial_deprecated_log_warning',
      ], outside: [] }, 'Wrong unit system coverage or async deferral');
    }
    const stock = { runId, upstream: pin.commit, testSha256: testDigest, exitCode: 0, observationJsonl };
    const approved = { suite, revision, upstream: pin.commit, testSha256: testDigest, stockObservationSha256: sha256(observationJsonl),
      cases, cohort: manifest.cohort, catalog: manifest.catalog, tolerance: manifest.tolerance, fault: manifest.faults[0] };
    const expected = checkStock(approved, stock);
    assert.equal(expected.length, info.calls, 'Wrong pinned call count');
    // Match asserted detail. Preserve all other detail verbatim in the evidence.
    const errorDetails = manifest.errorDetails ?? expected.filter(item => item.node_id.startsWith(`${target}::test_convert_invalid_unit[`) && 'error' in item.result)
      .map(item => ({ nodeId: item.node_id, seq: item.seq, pattern: 'is not a recognized .* unit' }));
    approveMutants(suite, manifest.faults, expected);
    const pytest = buildPytest(join(scratch, 'pytest'), stockSource, suite);
    const cleanImage = buildRust(join(scratch, 'clean'), candidate, revision, suite);
    const attempt = (rustImage: string, control?: Control) => {
      const plan = batchPlan(suite, revision, pytest.image, rustImage);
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
      const expected = suite === 'scaling' ? 'invalid scaling input number' :
        suite === 'unit-system' ? 'unrepresentable unit system label: object' : 'unsupported template input: object';
      assert.deepEqual(end.errors, [expected], 'Did not observe the caught binding error');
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
      test: target, testDigest, upstream: pin.commit, coverage,
      stockRuntime: { python: pin.python, pytest: '9.2.0', lockSha256: pin.lockSha256, extrasLockSha256 },
      pytest, rust: cleanImage, stock: { ...stock, observationSha256: approved.stockObservationSha256,
        capture: stockTrace ? 'external' : 'local-pinned' }, clean, caughtCore, caughtBinding, faults };
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

async function runConditions({ candidate, stockTrace, upstream }: RunInputs, approval: ConditionApproval) {
  const suite = 'conditions' as const;
  const { target, testDigest } = suiteInfo(suite);
  const scratch = mkdtempSync(join(tmpdir(), 'ha-strict-batch-'));
  try {
    let stockSource = upstream;
    const getStockSource = () => stockSource ??= prepareUpstream(scratch);
    const newRunId = crypto.randomUUID();
    const { observations: observationJsonl, extrasLockSha256 } = stockTrace
      ? { observations: stockFile(stockTrace), extrasLockSha256: undefined }
      : captureStock(scratch, getStockSource(), newRunId, suite);
    const stock: ConditionStock & { capture: 'external' | 'local-pinned' } = {
      runId: stockTrace ? stockIdentity(observationJsonl) : newRunId, exitCode: 0, upstream: pin.commit,
      testSha256: testDigest, observationJsonl, observationSha256: sha256(observationJsonl),
      capture: stockTrace ? 'external' : 'local-pinned',
    };
    const approvedStock = approvedConditionStock(approval, stock);
    accountConditionObservations(stock, 'stock');

    const revision = committedHead(candidate);
    const pytest = buildPytest(join(scratch, 'pytest'), getStockSource(), suite);
    const rust = buildRust(join(scratch, 'clean'), candidate, revision, suite);
    const before: ConditionSourceHashes | undefined = rust.sources;
    assert(before, 'Missing measured original condition source digests');
    assert.deepEqual(before, approval.faultManifest.originalSources, 'Wrong original condition source digests from staging');
    const attempt = (image: string, control?: Control) => {
      const plan = batchPlan(suite, revision, pytest.image, image);
      return relayStrictBatch(plan, launchContainers(plan, control), () => {});
    };
    const clean = await attempt(rust.image);
    verifyCleanConditionEvidence(approvedStock, stock, clean);
    const caughtCore = await attempt(rust.image, 'caught-core');
    verifyConditionControl(approvedStock, stock, caughtCore, 'caught-core');
    const caughtBinding = await attempt(rust.image, 'caught-binding');
    verifyConditionControl(approvedStock, stock, caughtBinding, 'caught-binding');
    const stagedFaults = [];
    const images = new Set([rust.image]);
    for (const fault of approval.faultManifest.faults) {
      const artifact = buildRust(join(scratch, `fault-${fault.name}`), candidate, revision, suite, fault.mutation);
      assert(artifact.sources, `Missing staged source digests for ${fault.name}`);
      assert(!images.has(artifact.image), 'Reused condition Rust fault image');
      images.add(artifact.image);
      stagedFaults.push({ name: fault.name, run: await attempt(artifact.image), staged: artifact.sources });
    }
    const { sources: after } = stageRust(join(scratch, 'restored'), candidate, revision, suite);
    assert(after, 'Missing measured restored condition source digests');
    const faults = stagedFaults.map(({ name, run, staged }) => ({ name, run, sources: { before, staged, after } }));
    return { suite, revision, tree: committedTree(candidate, revision), test: target, testDigest,
      upstream: pin.commit, stockRuntime: { python: pin.python, pytest: '9.2.0', lockSha256: pin.lockSha256, extrasLockSha256 },
      pytest, rust, stock, clean, caughtCore, caughtBinding, faults };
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
  const suite = selectExecutableSuite(values.suite ?? 'units');
  const output = resolve(values.output ?? 'strict-batch-result.json');
  assert(![candidate, stockTrace, upstream].some(input => input && resolve(input) === output), 'Batch output must be separate from inputs');
  if (suite === 'conditions') {
    const approval = { upstream: pin.commit, testSha256: suiteInfo(suite).testDigest, stockContentSha256: conditionStockSha256,
      faultManifest: conditionFaultManifest() };
    await publishCompletedBatch(output, () => runConditions({ candidate, stockTrace, upstream }, approval), approval);
  } else {
    await publishCompletedBatch(output, () => run({ candidate, stockTrace, upstream, suite }));
  }
  console.log(`Verified isolated ${suite} batch: ${output}`);
}
