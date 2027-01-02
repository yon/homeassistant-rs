import { strict as assert } from 'node:assert';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const [stockPath] = Bun.argv.slice(2);
assert(stockPath && Bun.argv.length === 3, 'Pass the genuine, unmodified condition stock JSONL capture');
const raw = readFileSync(stockPath);
const text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(raw);
assert(text.endsWith('\n'), 'Expected the stock capture record terminator');
const legacy = text.slice(0, -1).split('\n').map(line => JSON.stringify(JSON.parse(line))).join('\n') + '\n';
assert(!raw.equals(Buffer.from(legacy)), 'Use the original stock capture, not the old reserialized export');

const scratch = mkdtempSync(join(tmpdir(), 'ha-condition-stock-bytes-'));
try {
  const trace = join(scratch, 'stock.jsonl');
  const receipt = join(scratch, 'receipt.json');
  const lock = join(scratch, '.receipt.json.lock');
  const marker = 'STOCK_ACCEPTED_BEFORE_BUILD';
  // The only executable on PATH marks the candidate lookup and stops the runner.
  writeFileSync(join(scratch, 'git'), `#!/bin/sh\nprintf '%s\n' '${marker}' >&2\nexit 91\n`, { mode: 0o700 });

  function check(bytes: Uint8Array | string) {
    writeFileSync(trace, bytes);
    writeFileSync(receipt, '{"stale":true}\n');
    const result = Bun.spawnSync([process.execPath, join(import.meta.dir, 'run.ts'), '--suite', 'conditions',
      '--candidate', scratch, '--upstream', scratch, '--stock-trace', trace, '--output', receipt], {
      env: { ...process.env, PATH: scratch }, timeout: 5_000,
    });
    assert.equal(result.exitCode, 1);
    assert.equal(result.stdout.toString(), '');
    assert(!existsSync(receipt), 'Failed run left a receipt');
    assert(!existsSync(lock), 'Failed run left the writer locked');
    const stderr = result.stderr.toString();
    return { reachedCandidate: stderr.includes(marker), rejectedStock: stderr.includes('Wrong reviewed stock content') };
  }

  const rejected = { reachedCandidate: false, rejectedStock: true };
  assert.deepEqual({ original: check(raw), legacyReserialized: check(legacy), oneExtraSpace: check(` ${text}`) }, {
    original: { reachedCandidate: true, rejectedStock: false },
    legacyReserialized: rejected,
    oneExtraSpace: rejected,
  });
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
