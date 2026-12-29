import { strict as assert } from 'node:assert';

const integer = /^-?(?:0|[1-9][0-9]*)$/u;
const min = -(1n << 63n);
const max = (1n << 64n) - 1n;

export function wireInteger(value: unknown): value is bigint {
  return typeof value === 'bigint' && value >= min && value <= max;
}

export function parseExactJson(source: string, integers: 'wire' | 'lossless' = 'wire'): unknown {
  return JSON.parse(source, (_key: string, value: unknown, context?: { source?: string }) => {
    if (typeof value !== 'number' || Number.isSafeInteger(value) ||
        (Number.isFinite(value) && !Number.isInteger(value))) return value;
    const token = context?.source;
    assert(typeof token === 'string', 'Unsupported integer: original JSON token unavailable');
    // A decimal or exponent token is a floating result, even if its JS value is integral.
    if (!integer.test(token)) return value;
    const exact = BigInt(token);
    assert(integers === 'lossless' || wireInteger(exact), 'Unsupported JSON integer outside the Rust integer range');
    return exact;
  });
}

function rawNumber(token: string): unknown {
  const raw = Reflect.get(JSON, 'rawJSON');
  assert(typeof raw === 'function', 'Unsupported number: exact JSON serialization unavailable');
  return Reflect.apply(raw, JSON, [token]);
}

export function stringifyExactJson(value: unknown, wideInputs?: ReadonlySet<unknown>): string {
  return JSON.stringify(value, function (this: unknown, key, field: unknown) {
    if (Object.is(field, -0)) return rawNumber('-0.0');
    if (typeof field === 'number' && Number.isInteger(field) && !Number.isSafeInteger(field)) {
      const token = field.toString();
      // These are floats, even when their shortest decimal spelling is an integer.
      if (integer.test(token)) return rawNumber(`${token}.0`);
    }
    if (typeof field !== 'bigint') return field;
    assert(wireInteger(field) || (key === 'value' && wideInputs?.has(this)), 'Unsupported JSON integer outside the Rust integer range');
    return rawNumber(field.toString());
  });
}
