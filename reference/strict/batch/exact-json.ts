import { strict as assert } from 'node:assert';

const integer = /^-?(?:0|[1-9][0-9]*)$/u;
const min = -(1n << 63n);
const max = (1n << 64n) - 1n;

// Only safe whole floats need a box. A primitive number already represents
// other floats (including -0), and bigint represents wider integer tokens.
class ExactFloat {
  constructor(readonly value: number) {
    Object.freeze(this);
  }
}

export type { ExactFloat };

export function wireInteger(value: unknown): value is bigint {
  return typeof value === 'bigint' && value >= min && value <= max;
}

export function finiteWireNumber(value: unknown): boolean {
  return value instanceof ExactFloat || (typeof value === 'number' && Number.isFinite(value));
}

export function finiteFloat(value: unknown): number | undefined {
  if (value instanceof ExactFloat) return value.value;
  if (typeof value === 'number' && Number.isFinite(value) && (!Number.isSafeInteger(value) || Object.is(value, -0))) return value;
  return undefined;
}

export function parseExactJson(source: string, integers: 'wire' | 'lossless' = 'wire'): unknown {
  return JSON.parse(source, (_key: string, value: unknown, context?: { source?: string }) => {
    if (typeof value !== 'number') return value;
    const token = context?.source;
    assert(typeof token === 'string', 'Unsupported number: original JSON token unavailable');
    if (integer.test(token)) {
      // A bare -0 is integer zero. Only floating zero has an observable sign.
      if (Number.isSafeInteger(value)) return value === 0 ? 0 : value;
      const exact = BigInt(token);
      assert(integers === 'lossless' || wireInteger(exact), 'Unsupported JSON integer outside the Rust integer range');
      return exact;
    }
    assert(Number.isFinite(value), 'Unsupported nonfinite JSON number');
    return Number.isSafeInteger(value) && !Object.is(value, -0) ? new ExactFloat(value) : value;
  });
}

function rawNumber(token: string): unknown {
  const raw = Reflect.get(JSON, 'rawJSON');
  assert(typeof raw === 'function', 'Unsupported number: exact JSON serialization unavailable');
  return Reflect.apply(raw, JSON, [token]);
}

export function stringifyExactJson(value: unknown, wideFields?: ReadonlyMap<unknown, 'value' | 'ok'>): string {
  return JSON.stringify(value, function (this: unknown, key, field: unknown) {
    if (field instanceof ExactFloat) return rawNumber(`${field.value}.0`);
    if (Object.is(field, -0)) return rawNumber('-0.0');
    if (typeof field === 'number' && Number.isInteger(field) && !Number.isSafeInteger(field)) {
      const token = field.toString();
      // These are floats, even when their shortest decimal spelling is an integer.
      if (integer.test(token)) return rawNumber(`${token}.0`);
    }
    if (typeof field !== 'bigint') return field;
    assert(wireInteger(field) || wideFields?.get(this) === key, 'Unsupported JSON integer outside the Rust integer range');
    return rawNumber(field.toString());
  });
}
