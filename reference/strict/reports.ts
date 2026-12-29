import { strict as assert } from 'node:assert';
import { lstatSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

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
  read('reference-result.json');
  const runs = new Set<string>();
  for (const name of ['dependency', 'noBinding', 'missing', 'good', 'broken', 'repaired', 'caught']) {
    const attempt = strict[name];
    const run = attempt?.run;
    assert(typeof run === 'string' && run.trim(), `Missing run: ${name}`);
    assert(!runs.has(run), `Duplicate run: ${name}`);
    runs.add(run);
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
    const expected = {...strict.receipt, run, artifact, instance:attempt.instance};
    assert.equal(attempt.request, strict.receipt.request, `Foreign request: ${name}`);
    assert.deepEqual(attempt.receipt, expected, `Foreign receipt: ${name}`);
  }
  assert.deepEqual(strict.receipt, strict.good.receipt, 'Foreign receipt: summary');
}

if (import.meta.main) requireReports('.');
