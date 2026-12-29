import { strict as assert } from 'node:assert';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import pin from '../manifest.json';
import { requireReports } from './reports';
import { pythonImage, rustImage } from './images';
import { checkCases, checkEvidence, digest } from './judge';
import { properties } from './properties';

const isolated = ['run', '--pull=never', '--rm', '--network=none', '--read-only', '--cap-drop=ALL',
  '--security-opt=no-new-privileges', '--pids-limit=32', '--memory=256m', '--tmpfs=/tmp:rw,noexec,size=8m'];

function rejectDependency(image: string, run: string) {
  // Exercise the real preflight with an unexpected transitive distribution.
  const probe = spawnSync('docker', [...isolated, '--name', `pytest-${run}`, '--entrypoint', '/env/bin/python', image, '-IB', '-c', `
import pathlib, runpy, sys
pathlib.Path('/tmp/homeassistant-1.dist-info').mkdir()
pathlib.Path('/tmp/homeassistant-1.dist-info/METADATA').write_text('Name: homeassistant\\nVersion: 1\\n')
sys.path.insert(0, '/tmp')
runpy.run_path('binding.py', run_name='__main__')`], {encoding:'utf8', timeout:30000});
  assert.equal(probe.status, 1);
  assert.match(probe.stderr, /unexpected Python dependency/);
  return {run, status:probe.status, reason:probe.stderr.trim()};
}

// Fault injection only. Keep the binding and exported HA test byte-for-byte intact.
const caughtImport = `import pytest, runpy
main = pytest.main
def attempt(*args, **kwargs):
    try:
        import homeassistant.core
    except ImportError:
        return main(*args, **kwargs)
    raise AssertionError("Python Core was importable")
pytest.main = attempt
runpy.run_path('binding.py', run_name='__main__')`;

async function exercise(image: string, artifact: string | null, context: string, revision: string, run: string,
  options: {fault?: 'repair' | 'import'; property?: typeof properties[number]} = {}) {
  const {fault, property} = options;
  const id = property?.id ?? pin.test;
  const client = `pytest-${run}`;
  const instance = `rust-${crypto.randomUUID()}`;
  const entry = fault === 'import' ? ['--entrypoint', '/env/bin/python', image, '-IB', '-c', caughtImport] : [image];
  const child = spawn('docker', [...isolated, '--name', client, '-i', ...entry, context, "--rust-stdio", id],
    {stdio:['pipe','pipe','inherit'], timeout:60000});
  const exit = new Promise<number|null>((resolve, reject) => {
    child.once('error', reject);
    child.once('close', resolve);
  });
  try {
    const lines = createInterface({input: child.stdout, crlfDelay:Infinity});
    let request: string | undefined;
    let raw, result, receipt;
    for await (const line of lines) {
      const message = JSON.parse(line);
      if (!request) {
        assert(Array.isArray(message.request));
        if (property) assert.deepEqual(message.request, property.request);
        request = JSON.stringify(message.request);
        if (artifact) {
          const endpoint = property ? ['--entrypoint', '/state_property'] : [];
          const output = execFileSync('docker', [...isolated, '--name', instance, '-i', ...endpoint, artifact],
            {input:request, encoding:'utf8', timeout:20000, maxBuffer:65536});
          raw = JSON.parse(output);
          receipt = {lane:'strict', operation:property?.operation ?? 'State.as_dict', run, revision, artifact, instance, request:digest(request)};
          // Negative control only: simulate a helper repairing a broken response.
          const value = fault === 'repair' ? JSON.stringify({...raw, last_reported:raw.last_updated}) : output;
          child.stdin.end(value + '\n');
        } else child.stdin.end();
      } else {
        assert(!result, 'Extra response');
        result = message;
      }
    }
    const status = await exit;
    assert(request && result, 'Missing test evidence');
    assert.equal(result.python, pin.python);
    assert.deepEqual(result.ids,[id]);
    if (fault !== 'import') assert.deepEqual(result.imports, [], 'Unexpected Python Core import');
    return {...result, run, instance, request:digest(request), status, raw, receipt};
  } finally {
    if (child.exitCode === null) spawnSync('docker', ['rm','-f',client,instance], {timeout:10000});
  }
}

async function run(dir: string, repo: string) {
  const stock = JSON.parse(readFileSync('reference-result.json','utf8'));
  for (const [key, value] of Object.entries({...pin, track:'stable', outcome:'passed'})) assert.equal(stock[key], value);
  const revision = execFileSync('git',['-C',repo,'rev-parse','HEAD'],{encoding:'utf8'}).trim();
  const binding = pythonImage(join(dir,'python'));
  // Allocate the expected identities before the first probe, independently of its output.
  const runs = {
    dependency:crypto.randomUUID(), noBinding:crypto.randomUUID(), missing:crypto.randomUUID(),
    broken:crypto.randomUUID(), repaired:crypto.randomUUID(), caught:crypto.randomUUID(), good:crypto.randomUUID(),
  };
  const propertyRuns = properties.map(() => ({good:crypto.randomUUID(), broken:crypto.randomUUID()}));
  const dependency = rejectDependency(binding.image, runs.dependency);
  const context = stock.observation.context.id;
  const probe = spawnSync('docker', [...isolated, '--name', `pytest-${runs.noBinding}`, binding.image, context], {encoding:'utf8', timeout:30000});
  assert.equal(probe.status, 1);
  assert.equal(probe.stdout, '');
  assert.match(probe.stderr, /missing Rust binding before collection/);
  const noBinding = {run:runs.noBinding, status:probe.status, reason:probe.stderr.trim()};
  const missing = await exercise(binding.image, null, context, revision, runs.missing);
  assert.equal(missing.status, 1);
  assert.equal(missing.failure[0], 'ConnectionError');
  console.log('Rejected unexpected distribution and missing Rust endpoint.');

  const artifact = rustImage(join(dir,'good'),repo,revision);
  const mutant = rustImage(join(dir,'dictionary'),repo,revision,'dictionary');
  assert.notEqual(mutant, artifact);
  const broken = await exercise(binding.image,mutant,context,revision,runs.broken);
  assert.equal(broken.status,1);
  assert.deepEqual(broken.failure, ['AssertionError','test_state_as_dict',29]);
  assert.deepEqual(broken.phases, ['setup','call','teardown'].map(p => [pin.test,p,p === 'call' ? 'failed':'passed',false]));
  const incomplete = structuredClone(stock.observation);
  delete incomplete.last_reported;
  assert.deepEqual(broken.raw,incomplete);
  assert.deepEqual(broken.presented,incomplete);
  console.log('Omitting last_reported in Rust failed the unchanged dictionary equality assertion.');

  const repaired = await exercise(binding.image,mutant,context,revision,runs.repaired,{fault:'repair'});
  assert.equal(repaired.status,0);
  checkCases([pin.test],repaired.phases);
  assert.deepEqual(repaired.presented,stock.observation);
  assert.throws(() => checkEvidence(repaired.receipt,stock.observation,repaired), /Rust output disagrees/);
  console.log('Rejected an adapter repair even though pytest passed.');

  const caught = await exercise(binding.image,artifact,context,revision,runs.caught,{fault:'import'});
  checkCases([pin.test], caught.phases);
  assert.deepEqual(caught.raw, stock.observation);
  assert.deepEqual(caught.presented, stock.observation);
  assert.equal(caught.status, 1, 'A caught Python Core import must fail the run');
  assert.deepEqual(caught.imports, ['homeassistant']);
  console.log('Rejected a caught Python Core import even though pytest passed.');

  const good = await exercise(binding.image,artifact,context,revision,runs.good);
  assert.equal(good.status,0);
  assert.equal(good.failure,null);
  checkCases([pin.test], good.phases);
  assert.equal(good.request,broken.request);
  const common = {lane:'strict', operation:'State.as_dict', revision, run:runs.good, artifact};
  const receipt = {...common, request:good.request, instance:good.instance};
  checkEvidence(receipt,stock.observation,good);
  assert.throws(() => checkEvidence(receipt,stock.observation,{...good,receipt:broken.receipt}), /Foreign receipt/);
  const propertyMutants = properties.map(({fault}) => rustImage(join(dir,fault),repo,revision,fault));
  const artifacts = {good:artifact, dictionary:mutant, properties:propertyMutants};
  const results = [];
  for (const [i, property] of properties.entries()) {
    const ids = propertyRuns[i];
    results.push({id:property.id,
      broken:await exercise(binding.image, propertyMutants[i], context, revision, ids.broken, {property}),
      good:await exercise(binding.image, artifact, context, revision, ids.good, {property})});
  }
  const report = {pin,binding,runs,receipt,dependency,noBinding,missing,artifacts,broken,repaired,caught,good,
    propertyRuns,properties:results};
  writeFileSync('strict-result.json', JSON.stringify(report,null,2)+'\n');
  try {
    requireReports('.', artifacts);
  } catch (error) {
    rmSync('strict-result.json', {force:true});
    throw error;
  }
  console.log(`${pin.test}: passed with isolated Rust State dictionary output.`);
  for (const {id} of properties) console.log(`${id}: passed against Rust and failed at the expected assertion on mutation.`);
}

if (import.meta.main) {
  rmSync('strict-result.json',{force:true});
  const dir = mkdtempSync(join(tmpdir(),'ha-strict-'));
  try { await run(dir,resolve(Bun.argv[2] ?? '.')); }
  finally { rmSync(dir,{recursive:true,force:true}); }
}
