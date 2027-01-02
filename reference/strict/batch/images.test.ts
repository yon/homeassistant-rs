import { expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { sha256 } from './evidence';
import { applyMutation } from './images';

const path = 'crates/ha-core/src/units/reading.rs';
const before = 'conversion.apply(Reading::try_from(value)?)';
const after = 'conversion.apply(Reading::try_from(value)?).map(|output| output * 2.0)';
const reviewed = `fn convert() { ${before} }`;
const mutation = { path, before, after, sourceSha256: sha256(reviewed) };

test('production drift invalidates a fault even if the old selector still exists', () => {
  expect(applyMutation(path, reviewed, mutation)).toEqual(`fn convert() { ${after} }`);
  expect(() => applyMutation(path, `${reviewed}\n// updated production`, mutation)).toThrow(/source digest/i);
});

test('a reviewed source cannot authorize a missing or ambiguous fault selector', () => {
  for (const source of ['fn convert() {}', `${reviewed}\n${reviewed}`]) {
    expect(() => applyMutation(path, source, { ...mutation, sourceSha256: sha256(source) })).toThrow(/match exactly once/i);
  }
});

const recipe = readFileSync(join(import.meta.dir, 'rust.Dockerfile'), 'utf8')
  .replace(/\\\r?\n/g, ' ').split('\n').map(line => line.trim())
  .filter(line => line && !line.startsWith('#'));
const runtimeStart = recipe.findLastIndex(line => line.startsWith('FROM '));
const buildRecipe = recipe.slice(0, runtimeStart);

test('the networked Rust fetch sees only trusted manifests and the lock', () => {
  const fetch = buildRecipe.findIndex(line => /^RUN .*mbx fetch --locked\b/.test(line));
  expect(fetch).toBeGreaterThan(0);
  const buildInputs = (lines: string[]) => lines.filter(line => /^(COPY|ADD)\s/.test(line));
  expect(buildInputs(buildRecipe.slice(0, fetch))).toEqual(['COPY --from=rust-deps / ./']);
  const sourceExposingRuns = buildRecipe.slice(0, fetch + 1).filter(line => /^RUN .*--mount=/.test(line));
  expect(sourceExposingRuns).toEqual([]);
  expect(buildInputs(buildRecipe.slice(fetch + 1))).toEqual(['COPY crates/ crates/']);
});

test('the selected Rust example compiles with frozen Cargo and no network or remote cache', () => {
  const source = buildRecipe.lastIndexOf('COPY crates/ crates/');
  expect(source).toBeGreaterThan(0);
  const runs = buildRecipe.slice(source + 1).filter(line => line.startsWith('RUN '));
  expect(runs).toHaveLength(1);
  expect(runs[0]).toMatch(/^RUN --network=none /);
  expect(buildRecipe.slice(0, source + 1).join('\n') + '\n' + runs[0])
    .toMatch(/(?:^ENV | )MBX_REMOTE_URL=(?:""|'')(?=\s|$)/m);
  expect(runs[0]).toMatch(/\bmbx build\b.*--frozen\b.*(?:-p|--package)\s+"\$RUST_PACKAGE"/);
  expect(runs[0]).toMatch(/--features serde_json\/raw_value\b.*--example unit_batch\b/);
});

test('the runtime stage receives only the compiled example and keeps the unprivileged entry point', () => {
  expect(recipe[runtimeStart]).toMatch(/^FROM debian:bookworm-slim@sha256:[a-f0-9]{64}$/);
  expect(recipe.slice(runtimeStart + 1)).toEqual([
    'COPY --from=build /build/target/debug/examples/unit_batch /unit_batch',
    'USER 65534:65534',
    'ENTRYPOINT ["/unit_batch"]',
  ]);
});
