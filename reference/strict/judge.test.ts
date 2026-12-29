import { expect, test } from 'bun:test';
import { execFileSync, spawnSync } from 'node:child_process';

import { checkCases, checkEvidence, extract } from './judge';
import pin from '../manifest.json';

const image = (index: number) => `sha256:${String(index).padStart(64, '0')}`;
const receipt = { lane: 'strict', operation: 'State.as_dict', run: 'run', request: 'request', artifact: image(0), revision: 'rev', instance: 'container' };
const raw = {
  "entity_id": "happy.happy",
  "state": "on",
  "attributes": {
    "pig": "dog"
  },
  "last_changed": "1984-12-08T12:00:00",
  "last_reported": "1984-12-08T12:00:00",
  "last_updated": "1984-12-08T12:00:00",
  "context": {
    "id": "01ARZ3NDEKTSV4RRFFQ69G5FAV",
    "parent_id": null,
    "user_id": null
  }
};
const evidence = { receipt, raw, presented: raw };
const ids = ['case[a]', 'case[b]'];
const phases = ids.flatMap(id => ['setup', 'call', 'teardown'].map(when => [id, when, 'passed', false]));

test('accept each exact case once with complete matching observations', () => {
  checkCases(ids, phases);
  checkEvidence(receipt, raw, evidence);
});
for (const [reason, rows] of Object.entries({
  xfail: phases.with(1, [ids[0], 'call', 'skipped', true]), empty: [], omittedParameter: phases.slice(0, 3), duplicate: [...phases, ...phases],
  missingTeardown: phases.slice(0, -1), skip: phases.with(1, [ids[0], 'call', 'skipped', false]),
  xpass: phases.with(1, [ids[0], 'call', 'passed', true]),
})) test(`reject ${reason}`, () => expect(() => checkCases(ids, rows)).toThrow());

test('identify a replaced parameter even when the count is right', () => {
  const first = phases.slice(0, 3);
  expect(() => checkCases(ids, [...first, ...first])).toThrow('case[b]');
});

test('matching wrong outputs still disagree with stock', () => {
  const wrong = { ...raw, state: 'off' };
  expect(() => checkEvidence(receipt, raw, {receipt, raw: wrong, presented: wrong})).toThrow();
});

test('reject evidence from another run or build', () => {
  for (const field of Object.keys(receipt)) {
    expect(() => checkEvidence(receipt, raw, { ...evidence, receipt: { ...receipt, [field]: 'other' } })).toThrow();
  }
});

test('reject repaired, missing and altered output even when assertions pass', () => {
  for (const change of [{ raw: { context: raw.context } }, { raw: undefined }, { presented: {} },
    { presented: { ...raw, context: { user_id: 'null' } } }]) {
    expect(() => checkEvidence(receipt, raw, { ...evidence, ...change })).toThrow();
  }
});

test('reject a changed upstream file before exporting an assertion', () => {
  expect(() => extract(`def ${pin.test.split('::')[1]}(): pass`)).toThrow(/source digest/);
});

import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { checkedAdapter } from './images';
import { requireReports } from './reports';

test('a candidate cannot repair parent_id in the Rust process adapter', () => {
  const adapter = readFileSync(join(import.meta.dir, '../../crates/ha-core/examples/state_dict.rs'), 'utf8');
  const repair = adapter.replace('&state.as_naive_dict()',
    '&{ let mut dict = state.as_naive_dict(); dict["context"]["parent_id"] = Value::Null; dict }');
  expect(() => checkedAdapter(repair)).toThrow('trusted State adapter');
});

for (const name of ['strict-result.json', 'reference-result.json']) {
  test(`reject a lone ${name} before uploading`, () => {
    const dir = mkdtempSync(join(tmpdir(), 'evidence-'));
    try {
      writeFileSync(join(dir, name), '{}');
      expect(() => requireReports(dir)).toThrow(/ENOENT/);
    } finally { rmSync(dir, {recursive:true, force:true}); }
  });
}

const attempt = (run: string, imports: string[] = [], artifact = receipt.artifact) => ({
  run, imports, instance:run, request:receipt.request, receipt: {...receipt, run, artifact, instance:run},
});
import { properties, propertyFaults } from './properties';
import { digest } from './judge';

// Synthetic receipts follow the existing paired dictionary report. Inputs and
// assertions are those in the pinned State property tests.
const propertyRuns = properties.map(({id}) => ({good:id, broken:id+'-broken'}));
const artifacts = {good:receipt.artifact, dictionary:image(1), properties:properties.map((_, i) => image(i + 2))};
const results = properties.map(({id,operation,request,expected,line,fault}, index) => {
  function sample(broken: boolean) {
    const run = propertyRuns[index][broken ? 'broken':'good'];
    const value = broken ? propertyFaults[fault] : expected;
    const hash = digest(JSON.stringify(request));
    return {run, instance:run, request:hash, ids:[id], imports:[], python:pin.python,
      phases:['setup','call','teardown'].map(p => [id,p,broken && p==='call'?'failed':'passed',false]),
      status:broken ? 1 : 0, failure:broken ? ['AssertionError',id.split('::')[1],line] : null,
      raw:value, presented:value,
      receipt:{...receipt, run, instance:run, request:hash, operation, artifact:broken?artifacts.properties[index]:artifacts.good}};
  }
  return {id, good:sample(false), broken:sample(true)};
});
const first = results[0];
const fallback = results[2].broken;
const objectIdAsName = propertyFaults.objectId.replaceAll('_', ' ');
const changed = (good: object) => results.with(0, {...first, good:{...first.good, ...good}});
const report = {
  artifacts, propertyRuns, properties:results,
  runs: {dependency:'dependency', noBinding:'noBinding', missing:'missing', good:'good',
    broken:'broken', repaired:'repaired', caught:'caught'},
  dependency: {run:'dependency'}, noBinding: {run:'noBinding'}, missing: {run:'missing', imports:[]},
  good: attempt('good'), broken: attempt('broken', [], artifacts.dictionary), repaired: attempt('repaired', [], artifacts.dictionary),
  caught: attempt('caught', ['homeassistant']), receipt: attempt('good').receipt,
};

for (const [reason, change, error] of [
  ['object ID mutation presented as a fallback name failure', {
    properties:results.with(2,{...results[2],broken:{...fallback,
      receipt:{...fallback.receipt,artifact:results[1].broken.receipt.artifact}}})}, 'Foreign receipt'],
  ['object ID fault value transformed by the fallback name rule', {
    properties:results.with(2,{...results[2],broken:{...fallback, raw:objectIdAsName, presented:objectIdAsName}})},
    'Mutation did not reach'],
  ['one mutant reused for two properties', {
    artifacts:{...artifacts,properties:artifacts.properties.with(2,artifacts.properties[1])},
    properties:results.with(2,{...results[2],broken:{...fallback,
      receipt:{...fallback.receipt,artifact:results[1].broken.receipt.artifact}}})}, 'Duplicate artifact'],
  ['the dictionary mutant reused for a property', {
    artifacts:{...artifacts,properties:artifacts.properties.with(2,artifacts.dictionary)}}, 'Duplicate artifact'],
  ['the clean image reused for a property fault', {
    artifacts:{...artifacts,properties:artifacts.properties.with(2,artifacts.good)}}, 'Duplicate artifact'],
  ['a property fault reported with the clean image', {
    properties:results.with(2,{...results[2],broken:{...fallback,
      receipt:{...fallback.receipt,artifact:artifacts.good}}})}, 'Foreign receipt'],
  ['missing property', {properties:results.slice(1)}, 'inventory'],
  ['replaced property', {properties:results.with(0,results[1])}, 'inventory'],
  ['repaired property', {properties:changed({raw:'wrong'})}, 'Rust output'],
  ['altered assertion input', {properties:changed({presented:'wrong'})}, 'Adapter changed'],
  ['wrong property request', {properties:changed({request:'other',
    receipt:{...first.good.receipt,request:'other'}})}, 'Foreign request'],
  ['replacement property run', {properties:changed({run:'foreign',instance:'replacement',
    receipt:{...first.good.receipt,run:'foreign',instance:'replacement'}})}, 'Foreign run'],
  ['skipped property', {properties:changed({phases:first.good.phases.with(1,[first.id,'call','skipped',false])})}, 'outcome'],
  ['unbroken mutant', {properties:results.with(0,{...first, broken:{...first.broken,
    raw:first.good.raw, presented:first.good.raw}})}, 'Mutation'],
  ['cross-case receipt', {properties:changed({receipt:results[1].good.receipt})}, 'Foreign receipt'],
  ['caught import in property', {properties:changed({imports:['homeassistant']})}, 'Unexpected imports'],
  ['same run as dictionary', {properties:changed({run:'good'})}, 'Duplicate run'],
  ['reused property process', {properties:changed({instance:'good',
    receipt:{...first.good.receipt,instance:'good'}})}, 'Duplicate process'],
  ['missing property process', {properties:changed({instance:undefined,
    receipt:{...first.good.receipt,instance:undefined}})}, 'Missing process'],
  ['wrong assertion line', {properties:results.with(0,{...first, broken:{...first.broken,
    failure:['AssertionError','test_state_domain',5]}})}, 'Wrong failure'],
  ['reused control ID', {broken: attempt('good')}, 'Duplicate run'],
  ['absent run ID', {missing: {...report.missing, run:undefined}}, 'Missing run'],
  ['omitted control', {noBinding:undefined}, 'Missing run'],
  ...(['dependency', 'noBinding', 'missing'] as const).map(name =>
    [`a Rust receipt on ${name}`, {[name]:{...report[name], receipt:report.good.receipt}}, 'Unexpected receipt'] as const),
  ['foreign control receipt', {caught: {...report.caught, receipt: report.good.receipt}}, 'Foreign receipt'],
  ['foreign summary receipt', {receipt:report.broken.receipt}, 'Foreign receipt'],
  ['a complete replacement control', {caught:attempt('foreign', ['homeassistant'])}, 'Foreign run'],
  ['a receipt from a different commit', {caught:{...report.caught,
    receipt:{...report.caught.receipt, revision:'foreign'}}}, 'Foreign receipt'],
  ['the clean build in a mutation control', {broken:attempt('broken')}, 'Foreign receipt'],
  ['a different request in a matching run', {repaired:{...report.repaired,
    receipt:{...report.repaired.receipt, request:'foreign'}}}, 'Foreign receipt'],
  ['missing import record', {good: {...report.good, imports:undefined}}, 'Unexpected imports'],
  ['unrecorded fault', {caught: attempt('caught')}, 'Unexpected imports'],
  ['attempted fallback on a clean run', {good: attempt('good', ['homeassistant'])}, 'Unexpected imports'],
] as const) test(`publication rejects ${reason}`, () => {
  const dir = mkdtempSync(join(tmpdir(), 'runs-'));
  function verify(value: unknown) {
    writeFileSync(join(dir, 'strict-result.json'), JSON.stringify(value));
    requireReports(dir);
  }
  try {
    writeFileSync(join(dir, 'reference-result.json'), JSON.stringify({properties:properties.map(p => p.id)}));
    verify(report);
    expect(() => verify({...report, ...change})).toThrow(error);
  } finally { rmSync(dir, {recursive:true, force:true}); }
});

test('an internally consistent replacement artifact cannot override the checker build', () => {
  const dir = mkdtempSync(join(tmpdir(), 'runs-'));
  const replacement = image(9);
  try {
    writeFileSync(join(dir, 'reference-result.json'), JSON.stringify({properties:properties.map(p => p.id)}));
    writeFileSync(join(dir, 'strict-result.json'), JSON.stringify({...report,
      artifacts:{...artifacts, properties:artifacts.properties.with(2,replacement)},
      properties:results.with(2,{...results[2],broken:{...fallback,
        receipt:{...fallback.receipt,artifact:replacement}}}),
    }));
    expect(() => requireReports(dir, artifacts)).toThrow('Foreign artifact manifest');
  } finally { rmSync(dir, {recursive:true, force:true}); }
});

// The stub replaces only Docker. Git input, adapter trust and the staged Rust
// source exercise the real image preparation path; no fake result is published.
const legacyReport = '            "last_reported": isoformat(self.last_reported.unwrap_or(self.last_updated)),';
const requiredReport = '            "last_reported": isoformat(self.last_reported),';
const kept = '            "last_updated": isoformat(self.last_updated),';
function dictionaryBuild(entries: string[], changeAdapter = false) {
  const dir = mkdtempSync(join(tmpdir(), 'strict-dictionary-'));
  try {
    const root = join(import.meta.dir, '../..');
    const staged = join(dir, 'context');
    const core = 'crates/ha-core';
    const state = `${core}/src/state.rs`;
    mkdirSync(join(dir, core, 'src'), {recursive: true});
    mkdirSync(join(dir, core, 'examples'));
    const adapterPath = `${core}/examples/state_dict.rs`;
    for (const path of ['Cargo.toml', `${core}/Cargo.toml`, adapterPath]) {
      const bytes = readFileSync(join(root, path), 'utf8');
      writeFileSync(join(dir, path), changeAdapter && path === adapterPath ? `${bytes}\n` : bytes);
    }
    writeFileSync(join(dir, state), [kept, ...entries].join('\n') + '\n');
    const git = (...args: string[]) => execFileSync('git', args, {cwd: dir});
    git('init', '-q');
    git('add', '.');
    const tree = git('write-tree').toString().trim();
    writeFileSync(join(dir, 'docker'), `#!/bin/sh\nset -eu\n[ "$1:$2:$3:$4" = 'build:--build-arg:MUTANT=1:--iidfile' ]\nprintf '%s\\n' '${image(1)}' > "$5"\n`, {mode: 0o755});
    const run = spawnSync(process.execPath, ['-e',
      `import { rustImage } from './reference/strict/images'; rustImage(${JSON.stringify(staged)}, ${JSON.stringify(dir)}, ${JSON.stringify(tree)}, 'dictionary');`,
    ], {cwd: root, env: {...process.env, PATH: `${dir}:${process.env.PATH}`}, encoding: 'utf8'});
    const output = join(staged, state);
    return {status: run.status, error: run.stderr,
      output: existsSync(output) ? readFileSync(output, 'utf8') : null,
      built: existsSync(`${staged}.id`)};
  } finally {
    rmSync(dir, {recursive: true, force: true});
  }
}

test('reject a candidate adapter with different bytes before building an image', () => {
  const result = dictionaryBuild([legacyReport], true);
  expect(result.error).toContain('Candidate changed the trusted State adapter');
  expect(result.status).toBe(1);
  expect(result.built).toBe(false);
});

for (const [spelling, line] of [['optional', legacyReport], ['required', requiredReport]] as const) {
  test(`remove only the dictionary report entry with the ${spelling} timestamp`, () => {
    const result = dictionaryBuild([line]);
    expect(result.error).toBe('');
    expect(result.status).toBe(0);
    expect(result.output?.split('\n').filter(row => row.trim())).toEqual([kept]);
  });
}

for (const [description, entries] of [
  ['no reviewed report entry', [requiredReport.replace('isoformat', 'other_formatter')]],
  ['a report entry present only in a comment', [legacyReport.replace('"last_reported"', '// "last_reported"')]],
  ['a repeated optional report entry', [legacyReport, legacyReport]],
  ['a repeated required report entry', [requiredReport, requiredReport]],
  ['both reviewed report entries', [legacyReport, requiredReport]],
] as const) {
  test(`refuse a dictionary fault with ${description}`, () => {
    const result = dictionaryBuild([...entries]);
    expect(result.error).toMatch(/Update the reviewed mutation/);
    expect(result.status).toBe(1);
    expect(result.output).toBeNull();
  });
}
