import { strict as assert } from 'node:assert';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { sha256 } from './evidence';
import { stockContentSha256 } from './run';
import { captureStock } from './stock';
import { selectSuite, suiteInfo } from './suites';
import scalingPlan from './scaling-plan.json';
import templatePlan from './template-plan.json';
import unitPlan from './unit-plan.json';
import unitSystemPlan from './unit-system-plan.json';

const plans = { units: unitPlan, template: templatePlan, scaling: scalingPlan, 'unit-system': unitSystemPlan };
const plainOrjsonLoaded = 'HA_STOCK_PLAIN_ORJSON_EXECUTED';

function checkRedirect(upstream: string, suite: keyof typeof plans) {
  const scratch = mkdtempSync(join(tmpdir(), 'ha-stock-redirect-'));
  try {
    const runId = randomUUID();
    const { target, testDigest } = suiteInfo(suite);
    const { observations } = captureStock(scratch, upstream, runId, suite);
    assert.equal(stockContentSha256(observations, runId, suite === 'unit-system' ? unitSystemPlan.cohort : undefined),
      plans[suite].stockContentSha256);

    const source = join(scratch, 'stock');
    const venv = join(scratch, 'stock-env');
    const python = join(venv, 'bin/python');
    const env = { PATH: `${venv}/bin:/usr/bin:/bin`, TMPDIR: scratch, UV_OFFLINE: '1' };
    const probe = (code: string) => execFileSync(python, ['-IB', '-c', code], { cwd: source, env, encoding: 'utf8' }).trim();
    const distributionFile = (name: string, path: string) => probe('from importlib.metadata import distribution; ' +
      `print(distribution(${JSON.stringify(name)}).locate_file(${JSON.stringify(path)}))`);
    const resolvedOrigin = () => probe('import sys; from importlib.util import find_spec; ' +
      'print(find_spec("orjson").origin); assert "orjson" not in sys.modules');
    const redirectOrigin = distributionFile('meteorjson-orjson', '_meteorjson_orjson/orjson/__init__.py');
    assert.equal(resolvedOrigin(), redirectOrigin);
    assert.equal(probe('import orjson, meteorjson; print(orjson is meteorjson)'), 'True');

    // Model a broken install: the redirect distribution still has its metadata,
    // but Python cannot see its installed startup file. Both real JSON packages remain.
    const startup = distributionFile('meteorjson-orjson', 'meteorjson_orjson_startup.pth');
    renameSync(startup, join(scratch, 'inactive-startup.pth'));
    const plainOrigin = distributionFile('orjson', 'orjson/__init__.py');
    assert.notEqual(plainOrigin, redirectOrigin);
    assert.equal(resolvedOrigin(), plainOrigin);
    // A fresh inode protects uv's cache. The marker catches dynamic imports that importtime can miss.
    renameSync(plainOrigin, join(scratch, 'inactive-orjson-init.py'));
    writeFileSync(plainOrigin, `import sys\nprint(${JSON.stringify(plainOrjsonLoaded)}, file=sys.stderr)\n`, {
      flag: 'wx',
    });

    const result = spawnSync(python, ['-IB', '-X', 'importtime', join(import.meta.dir, 'plugin.py'),
      '--lane', 'stock', '--run-id', randomUUID(), '--root', source, '--', target], {
      cwd: source, env, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024, timeout: 300_000,
    });
    assert.ifError(result.error);
    assert.equal(result.signal, null);
    assert.equal(sha256(readFileSync(join(source, target))), testDigest);
    const records = result.stdout.trim().split('\n').filter(Boolean).map(line => JSON.parse(line));
    const inventory = records.find(record => record.kind === 'inventory');
    console.log(`${suite}: approved stock passed; broken redirect exit ${result.status}, collected ${inventory?.cases.length ?? 0}`);
    assert.notEqual(result.status, 0, `${suite} stock accepted plain orjson`);
    assert.match(`${result.stderr}\n${result.stdout}`, /Upstream JSON redirect is not active/i);
    assert(!records.some(record => record.kind !== 'end'), 'Stock emitted test evidence without a verified redirect');
    assert.doesNotMatch(result.stderr, /^import time:[^\n]*\|\s*homeassistant(?:\.|\s|$)/m);
    assert.deepEqual(result.stderr.split('\n').filter(line => line === plainOrjsonLoaded), [],
      `${suite} stock executed the non-redirected loader before rejecting it`);
    assert.deepEqual(result.stderr.match(/^import time:[^\n]*\|[ \t]*orjson(?:\.[^\s]+)?[ \t]*$/gm) ?? [],
      [], `${suite} stock loaded orjson before rejecting the broken redirect`);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

const upstream = Bun.argv[2];
assert(upstream && Bun.argv.length === 3, 'Pass a Git checkout containing the pinned upstream commit');
const failures: unknown[] = [];
for (const suite of ['units', 'template', 'scaling', 'unit-system'] as const) {
  try {
    checkRedirect(upstream, selectSuite(suite));
  } catch (error) {
    failures.push(error);
  }
}
if (failures.length) throw new AggregateError(failures, 'Stock JSON redirect checks failed');
