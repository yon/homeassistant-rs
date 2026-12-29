import { strict as assert } from 'node:assert';
import { lstatSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

// The upload action accepts any matching file. We require the complete pair.
export function requireReports(dir: string) {
  for (const name of ['strict-result.json', 'reference-result.json']) {
    const path = join(dir, name);
    assert(lstatSync(path).isFile(), `Missing report: ${name}`);
    assert(JSON.parse(readFileSync(path, 'utf8')), `Invalid report: ${name}`);
  }
}

if (import.meta.main) requireReports('.');
