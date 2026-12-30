import { expect, test } from 'bun:test';
import { type BatchEvidence, type Call, type Observation, type Result, type StrictRun, type Trace, sha256, verifyBatchEvidence } from './evidence';

const file = 'tests/util/test_unit_system.py';
const behavior = `${file}::test_get_metric_converted_unit_[wind_speed-m/s-km/h]`;
const membership = `${file}::test_metric_converted_units[area]`;
const failure = { type: 'AssertionError', path: file, line: 710 };
const revision = '1c33dde7d42ccc3c4d24c3ac2ca863d6b6159caf';
const upstream = 'cd52891c1d391d0dcb625381e3a9462a06baab25';
const testSha256 = '71ad46755342801a1938df13b6eb50d656c0a73d0921406a31add2039fe1442c';
const runId = (digit: string) => `10000000-0000-4000-8000-${digit.repeat(12)}`;
const image = (digit: string) => `sha256:${digit.repeat(64)}`;

// Reduced from the captured metric area and wind cases. The strict catalog
// orders its labels; the stock set does not. Moving ha in the reduced catalog
// models the same fault at different positions in the strict loop.
const results = { 'm²': null, 'cm²': null, ac: 'ha', ha: null };
type Unit = keyof typeof results;
const stockOrder = ['ac', 'm²', 'cm²', 'ha'] as const;
const cleanOrder = ['m²', 'cm²', 'ha', 'ac'] as const;
const area = (unit: Unit) => ({ system: 'metric', device_class: 'area', original_unit: unit });
const changed = { ok: 'ac' };

function fixture(cleanLabels: readonly Unit[], faultLabels: readonly Unit[]): BatchEvidence {
  const catalog = { enums: {}, sensor_units: { area: [...cleanLabels] } };
  const cohort = [{ nodeId: behavior, credit: 'behavior' }, { nodeId: membership, credit: 'metadata' }] as const;

  function wire(id: string, labels: readonly Unit[], mutant: boolean) {
    const envelope = { v: 1 as const, run_id: id };
    const cases = cohort.map(({ nodeId }, index) => ({ node_id: nodeId, case_id: `${id}:${index + 1}` }));
    function trace(item: typeof cases[number], seq: number, args: Trace['args'], result: Result): Trace {
      return { ...envelope, ...item, kind: 'trace', phase: 'call', seq, op: 'unit_system.converted_unit', args, result };
    }
    const traces = [
      trace(cases[0], 1, { system: 'metric', device_class: 'wind_speed', original_unit: 'm/s' }, { ok: 'km/h' }),
      ...labels.map((unit, index) => trace(cases[1], index + 1, area(unit), mutant && unit === 'ha' ? changed : { ok: results[unit] })),
    ];
    const exitCode = mutant ? 1 : 0;
    const observations: Observation[] = [{ ...envelope, kind: 'inventory', cases }];
    for (const item of cases) {
      const phase = { ...envelope, ...item, kind: 'phase' as const, outcome: 'passed' as const, xfail: false };
      observations.push({ ...phase, phase: 'setup' }, ...traces.filter(row => row.node_id === item.node_id),
        mutant && item.node_id === membership
          ? { ...phase, phase: 'call', outcome: 'failed', failure }
          : { ...phase, phase: 'call' },
        { ...phase, phase: 'teardown' });
    }
    observations.push({ ...envelope, kind: 'end', status: exitCode, imports: [], errors: [] });

    function exchange(call: Call, result: Result) {
      const reply = { ...envelope, kind: 'reply', case_id: call.case_id, seq: call.seq, result };
      return { requestLine: JSON.stringify(call), replyLine: JSON.stringify(reply) };
    }
    const bootstrap = exchange({
      ...envelope, kind: 'call', case_id: null, node_id: null, seq: 0, phase: 'collection', op: 'unit_system.catalog', args: {},
    }, { ok: catalog });
    return {
      observations,
      observationJsonl: observations.map(row => `${JSON.stringify(row)}\n`).join(''),
      exchanges: [bootstrap, ...traces.map(({ result, ...row }) => exchange({ ...row, kind: 'call' }, result))],
      exitCode,
    };
  }

  function strict(id: string, labelOrder: readonly Unit[], mutant: boolean): StrictRun {
    return { ...wire(runId(id), labelOrder, mutant), runId: runId(id), revision, pythonImage: image('1'),
      rustImage: image(id), rustInstance: runId(mutant ? '5' : '4') };
  }
  const { observationJsonl } = wire(runId('1'), stockOrder, false);
  return {
    approved: {
      suite: 'unit-system', revision, upstream, testSha256, stockObservationSha256: sha256(observationJsonl),
      cases: cohort, cohort, catalog: { ...catalog, sensor_units: { area: [...cleanLabels].sort() } }, tolerance: [],
      fault: { nodeId: membership, seq: 0, failure, changed, membershipInput: area('ha') },
    },
    stock: { runId: runId('1'), upstream, testSha256, exitCode: 0, observationJsonl },
    clean: strict('2', cleanLabels, false),
    fault: strict('3', faultLabels, true),
  };
}

test.each([
  { position: 'first', clean: ['ha', 'm²', 'cm²', 'ac'], fault: ['ha'] },
  { position: 'middle', clean: cleanOrder, fault: ['m²', 'cm²', 'ha'] },
  { position: 'last', clean: ['m²', 'cm²', 'ac', 'ha'], fault: ['m²', 'cm²', 'ac', 'ha'] },
] satisfies ReadonlyArray<{ position: string; clean: readonly Unit[]; fault: readonly Unit[] }>)(
  'membership can stop at the $position strict call even when stock visits units in another order',
  ({ clean, fault }) => {
    expect(verifyBatchEvidence(fixture(clean, fault))).toEqual({ behaviorCases: 1, metadataCases: 1, calls: 5, faultCases: 1 });
  },
);

test.each([
  { change: 'all preceding calls are missing', calls: ['ha'] },
  { change: 'a preceding call is skipped after a valid start', calls: ['m²', 'ha'] },
  { change: 'preceding calls are reordered', calls: ['cm²', 'm²', 'ha'] },
  { change: 'a call from after the assertion replaces a preceding call', calls: ['m²', 'ac', 'ha'] },
  { change: 'a preceding call appears twice', calls: ['m²', 'm²', 'ha'] },
] satisfies ReadonlyArray<{ change: string; calls: readonly Unit[] }>)(
  'membership fault is rejected when $change even if raw and presented records agree',
  ({ calls }) => {
    expect(() => verifyBatchEvidence(fixture(cleanOrder, calls))).toThrow(/membership/i);
  },
);
