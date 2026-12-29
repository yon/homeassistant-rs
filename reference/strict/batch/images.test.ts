import { expect, test } from 'bun:test';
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
