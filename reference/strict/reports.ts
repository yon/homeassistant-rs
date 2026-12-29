import { strict as assert } from 'node:assert';
import { lstatSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import pin from '../manifest.json';
import { checkCases, digest } from './judge';
import { properties } from './properties';

// The upload action accepts any matching file. We require the complete pair.
export function requireReports(dir: string) {
  function read(name: string) {
    const path = join(dir, name);
    assert(lstatSync(path).isFile(), `Missing report: ${name}`);
    const report = JSON.parse(readFileSync(path, 'utf8'));
    assert(report, `Invalid report: ${name}`);
    return report;
  }
  const strict = read('strict-result.json');
  const stock = read('reference-result.json');
  const runs = new Set<string>();
  const processes = new Set<string>();
  function unique(seen: Set<string>, label: string, value: string, id: string) {
    assert(typeof value === 'string' && value.trim(), `Missing ${label}: ${id}`);
    assert(!seen.has(value), `Duplicate ${label}: ${id}`);
    seen.add(value);
  }
  for (const name of ['dependency', 'noBinding', 'missing', 'good', 'broken', 'repaired', 'caught']) {
    const attempt = strict[name];
    const run = attempt?.run;
    unique(runs, 'run', run, name);
    assert.equal(run, strict.runs?.[name], `Foreign run: ${name}`);
    // The two preflight probes stop before pytest. A missing endpoint returns no receipt.
    const preflight = name === 'dependency' || name === 'noBinding';
    if (!preflight) {
      assert.deepEqual(attempt.imports, name === 'caught' ? ['homeassistant'] : [], `Unexpected imports: ${name}`);
    }
    if (preflight || name === 'missing') {
      assert(!Object.hasOwn(attempt, 'receipt'), `Unexpected receipt: ${name}`);
      continue;
    }
    const artifact = name === 'broken' || name === 'repaired' ? strict.mutant : strict.receipt.artifact;
    unique(processes, 'process', attempt.instance, name);
    const expected = {...strict.receipt, run, artifact, instance:attempt.instance};
    assert.equal(attempt.request, strict.receipt.request, `Foreign request: ${name}`);
    assert.deepEqual(attempt.receipt, expected, `Foreign receipt: ${name}`);
  }
  assert.deepEqual(strict.receipt, strict.good.receipt, 'Foreign receipt: summary');
  const ids = properties.map(p => p.id);
  assert.deepEqual(stock.properties, ids, 'Wrong stock inventory');
  assert.deepEqual(strict.properties?.map((p: {id:string}) => p.id), ids, 'Wrong strict inventory');
  assert.equal(strict.propertyRuns?.length, ids.length);
  assert.notEqual(strict.mutant, strict.receipt.artifact);
  for (const [i, {id,operation,request,expected,line}] of properties.entries()) {
    for (const kind of ['good', 'broken'] as const) {
      const attempt = strict.properties[i][kind];
      const {run,instance} = attempt;
      unique(runs, 'run', run, id);
      unique(processes, 'process', instance, id);
      assert.equal(run, strict.propertyRuns[i][kind], `Foreign run: ${id}`);
      assert.deepEqual(attempt.ids, [id]);
      assert.equal(attempt.python, pin.python);
      assert.deepEqual(attempt.imports, [], `Unexpected imports: ${id}`);
      const hash = digest(JSON.stringify(request));
      assert.equal(attempt.request, hash, `Foreign request: ${id}`);
      const artifact = kind === 'broken' ? strict.mutant : strict.receipt.artifact;
      assert.deepEqual(attempt.receipt, {...strict.receipt, operation, artifact, run, instance, request:hash},
        `Foreign receipt: ${id}`);
      if (kind === 'broken') {
        assert.equal(attempt.status, 1);
        assert.deepEqual(attempt.failure, ['AssertionError',id.split('::')[1],line], `Wrong failure: ${id}`);
        assert.deepEqual(attempt.phases, ['setup','call','teardown'].map(p => [id,p,p==='call'?'failed':'passed',false]));
        assert.equal(attempt.raw, 'broken', `Mutation did not reach ${id}`);
      } else {
        assert.equal(attempt.status, 0);
        assert.equal(attempt.failure, null);
        checkCases([id], attempt.phases);
        assert.equal(attempt.raw, expected, `Rust output disagrees with ${id}`);
      }
      assert.equal(attempt.presented, attempt.raw, `Adapter changed ${id}`);
    }
  }
}

if (import.meta.main) requireReports('.');
