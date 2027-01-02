import { expect, test } from 'bun:test';
import { strict as assert } from 'node:assert';
import * as evidence from './evidence';

// Compare saved calls only. Registered conditions must stay unavailable to the runner.
// The lines stay serialized through the comparison boundary so source field order is visible.
type Compare = (stock: readonly string[], presented: readonly string[], raw: readonly evidence.Exchange[]) => void;

function comparison(): Compare {
  const compare: unknown = Reflect.get(evidence, 'verifyOrderedConditionCalls');
  assert(typeof compare === 'function', 'Missing shared ordered condition comparison');
  return compare as Compare;
}

const stockId = '7e0a8f8e-994f-4610-aa33-a212f87c3560';
const strictId = '45d4dee1-63fb-4567-85e1-b284642a7c9a';
const file = 'tests/helpers/test_config_validation.py';

// Two complete long/short pairs from the pinned 2026.12.4 stock, presented and
// raw captures. Keep the captured source order and values. The raw peer's
// diagnostic member names arrive in a different order from Python's.
const validChildren = '[{"condition":"state","entity_id":"light.a","state":"on"},{"condition":"template","value_template":"{{ 1 }}"}]';
const invalidChildren = '[{"condition":"template","value_template":"{{ bad"},{"condition":"state","entity_id":"light.a"}]';
const longOr = `{"condition":"or","conditions":${invalidChildren}}`;
const validValue = '{"condition":"and","conditions":[{"condition":"state","entity_id":["light.a"],"state":"on","match":"all"},{"condition":"template","value_template":"{{ 1 }}"}]}';
const templates = '[{"path":["conditions",1,"value_template"],"source":"{{ 1 }}"}]';
const success = (value: string) => `{"ok":{"value":${value},"templates":${templates}}}`;
const validResult = success(validValue);

function invalidResult(key: string, raw = false, reversed = false): string {
  const path = (suffix: string) => `["${key}",${suffix}]`;
  const diagnostic = (where: string, message: string, code: string | null) => raw
    ? `{"code":${JSON.stringify(code)},"message":${JSON.stringify(message)},"path":${where}}`
    : `{"path":${where},"message":${JSON.stringify(message)},"code":${JSON.stringify(code)}}`;
  const entries = [
    diagnostic(path('0,"value_template"'), "invalid template (TemplateSyntaxError: unexpected end of template, expected 'end of print statement'.)", null),
    diagnostic(path('1,"state"'), 'required key not provided', 'required'),
  ];
  return `{"error":{"code":"ValidationError","errors":[${(reversed ? entries.toReversed() : entries).join(',')}]}}`;
}

function fixture() {
  const samples = [
    [363, 'test_condition_shorthand_same_as_long_form[and-children-condition]', 1, `{"and":${validChildren}}`, validResult, validResult],
    [363, 'test_condition_shorthand_same_as_long_form[and-children-condition]', 2,
      `{"condition":"and","conditions":${validChildren}}`, validResult, validResult],
    [425, 'test_condition_shorthand_invalid_same_as_long_form[or-invalid_children-condition]', 1,
      `{"or":${invalidChildren}}`, invalidResult('or'), invalidResult('or', true)],
    [425, 'test_condition_shorthand_invalid_same_as_long_form[or-invalid_children-condition]', 2,
      longOr, invalidResult('conditions'), invalidResult('conditions', true)],
  ] as const;
  const stock: string[] = [];
  const presented: string[] = [];
  const raw: evidence.Exchange[] = [];
  for (const [index, suffix, seq, input, result, rawResult] of samples) {
    const scope = (run_id: string) => ({ v: 1, run_id, case_id: `${run_id}:${index}`, seq });
    const invocation = (runId: string, kind: 'call' | 'trace') =>
      `${JSON.stringify({ ...scope(runId), kind, node_id: `${file}::${suffix}`, phase: 'call', op: 'condition.normalize' }).slice(0, -1)},"args":{"schema":"condition","input":${input}}`;
    stock.push(`${invocation(stockId, 'trace')},"result":${result}}`);
    presented.push(`${invocation(strictId, 'trace')},"result":${result}}`);
    raw.push({
      requestLine: `${invocation(strictId, 'call')}}`,
      replyLine: `${JSON.stringify({ ...scope(strictId), kind: 'reply' }).slice(0, -1)},"result":${rawResult}}`,
    });
  }
  return { stock, presented, raw };
}

type Receipt = ReturnType<typeof fixture>;
function reject(edit: (receipt: Receipt) => void, reason: RegExp) {
  // An unavailable comparator must fail the test, even for rejection cases.
  const compare = comparison();
  const receipt = fixture();
  edit(receipt);
  expect(() => compare(receipt.stock, receipt.presented, receipt.raw)).toThrow(reason);
}

test('ordered condition calls accept both captured forms and preserve raw and presented results', () => {
  const { stock, presented, raw } = fixture();
  comparison()(stock, presented, raw);
});

test('a passing condition case cannot omit its second call from both strict records', () => {
  reject(({ presented, raw }) => {
    presented.pop();
    raw.pop();
  }, /(?:missing|count).*calls/i);
});

test('a presented condition call without a raw exchange is incomplete', () => {
  reject(({ raw }) => { raw.pop(); }, /(?:missing|count).*raw/i);
});

for (const lane of ['raw', 'presented', 'both'] as const) {
  test(`the long condition call cannot precede the short call in ${lane}`, () => {
    reject(({ presented, raw }) => {
      // The first two calls return the same value. Move complete exchanges, not replies.
      if (lane !== 'presented') [raw[0], raw[1]] = [raw[1], raw[0]];
      if (lane !== 'raw') [presented[0], presented[1]] = [presented[1], presented[0]];
    }, /(?:order|sequence)/i);
  });

  test(`whole condition cases cannot trade places in ${lane}`, () => {
    reject(({ presented, raw }) => {
      if (lane !== 'presented') raw.push(...raw.splice(0, 2));
      if (lane !== 'raw') presented.push(...presented.splice(0, 2));
    }, /(?:order|sequence)/i);
  });
}

test('identical results cannot hide raw replies attached to the wrong call', () => {
  reject(({ raw }) => {
    // The short and long valid calls return the same value but have different sequence IDs.
    [raw[0].replyLine, raw[1].replyLine] = [raw[1].replyLine, raw[0].replyLine];
  }, /(?:raw|reply).*(?:identity|scope|seq)|(?:identity|scope|seq).*(?:raw|reply)/i);
});

test('three empty condition records cannot be accepted as a comparison', () => {
  const compare = comparison();
  expect(() => compare([], [], [])).toThrow(/(?:empty|missing|no).*(?:calls|evidence)/i);
});

for (const lane of ['raw', 'presented', 'both'] as const) {
  test(`ordered condition comparison rejects reordered diagnostics in ${lane}`, () => {
    reject(({ presented, raw }) => {
      if (lane !== 'presented') {
        raw[3].replyLine = raw[3].replyLine.replace(invalidResult('conditions', true), invalidResult('conditions', true, true));
      }
      if (lane !== 'raw') presented[3] = presented[3].replace(invalidResult('conditions'), invalidResult('conditions', false, true));
    }, lane === 'both' ? /stock.*(?:result|diagnostic)/i : /raw.*presented|presented.*raw/i);
  });
}

for (const lane of ['raw', 'presented', 'both'] as const) {
  test(`ordered condition comparison rejects reordered source fields in ${lane}`, () => {
    const reversed = `{"conditions":${invalidChildren},"condition":"or"}`;
    reject(({ presented, raw }) => {
      if (lane !== 'presented') raw[3].requestLine = raw[3].requestLine.replace(longOr, reversed);
      if (lane !== 'raw') presented[3] = presented[3].replace(longOr, reversed);
    }, /(?:source|input).*order|order.*(?:source|input)/i);
  });
}

test('ordered condition comparison rejects reordered numeric keys inside a source array', () => {
  // Replace the captured children with a synthetic nested object whose keys JSON.parse would reorder.
  reject(({ stock, presented, raw }) => {
    stock[0] = stock[0].replace(validChildren, '[{"2":1,"1":2}]');
    presented[0] = presented[0].replace(validChildren, '[{"1":2,"2":1}]');
    raw[0].requestLine = raw[0].requestLine.replace(validChildren, '[{"1":2,"2":1}]');
  }, /Wrong presented source input order/);
});

type ResultLane = 'stock' | 'presented' | 'raw';
const resultOrder = /(?:result|returned|value).*order|order.*(?:result|returned|value)/i;

function replaceFirstSuccess(receipt: Receipt, lane: ResultLane, result: string) {
  if (lane === 'raw') {
    receipt.raw[0].replyLine = receipt.raw[0].replyLine.replace(validResult, result);
  } else {
    receipt[lane][0] = receipt[lane][0].replace(validResult, result);
  }
}

test('agreement between raw and presented results cannot hide a different stock return key order', () => {
  const moved = validValue.replace('"condition":"and",', '').replace(/\}$/u, ',"condition":"and"}');
  reject(receipt => replaceFirstSuccess(receipt, 'stock', success(moved)), resultOrder);
});

test('ordered condition comparison rejects reordered keys in a presented child inside the return array', () => {
  const moved = validValue.replace('"entity_id":["light.a"],"state":"on"', '"state":"on","entity_id":["light.a"]');
  reject(receipt => replaceFirstSuccess(receipt, 'presented', success(moved)), resultOrder);
});

// Extend the captured child with opaque data. JavaScript enumerates these keys
// in numeric order regardless of their order in the captured JSON.
const withIndexedKeys = validValue.replace('"match":"all"', '"match":"all","opaque":[{"2":"two","1":"one"}]');

test('ordered condition comparison rejects reordered integer-like keys in a nested raw return', () => {
  const moved = withIndexedKeys.replace('"2":"two","1":"one"', '"1":"one","2":"two"');
  reject(receipt => {
    replaceFirstSuccess(receipt, 'stock', success(withIndexedKeys));
    replaceFirstSuccess(receipt, 'presented', success(withIndexedKeys));
    replaceFirstSuccess(receipt, 'raw', success(moved));
  }, resultOrder);
});

test('matching return key order passes despite different envelope and diagnostic member order', () => {
  const receipt = fixture();
  replaceFirstSuccess(receipt, 'stock', success(withIndexedKeys));
  replaceFirstSuccess(receipt, 'presented', success(withIndexedKeys));
  replaceFirstSuccess(receipt, 'raw', `{"ok":{"templates":${templates},"value":${withIndexedKeys}}}`);
  receipt.presented[0] = receipt.presented[0].replace(
    `"v":1,"run_id":"${strictId}"`, `"run_id":"${strictId}","v":1`,
  );
  // The captured errors already put path, message and code in different orders.
  comparison()(receipt.stock, receipt.presented, receipt.raw);
});

for (const [change, expected, actual] of [
  ['rounding an integer above the safe integer limit', '9007199254740993', '9007199254740992'],
  ['changing a whole float to an integer', '20.0', '20'],
] as const) {
  test(`ordered condition comparison rejects ${change} in both strict results`, () => {
    // Edit only the captured result. Keep the tokens as text so JavaScript cannot round them first.
    const result = (token: string) => validResult.replace('"state":"on"', `"state":${token}`);
    reject(({ stock, presented, raw }) => {
      stock[0] = stock[0].replace(validResult, result(expected));
      presented[0] = presented[0].replace(validResult, result(actual));
      raw[0].replyLine = raw[0].replyLine.replace(validResult, result(actual));
    }, /Wrong stock result/);
  });
}

test('equal returned values cannot hide a wrong template location in both strict records', () => {
  reject(({ stock, presented, raw }) => {
    // An alias is plain text even if it happens to equal the template source.
    // Both locations resolve, so only the independent stock result can tell them apart.
    const withAlias = validResult.replace('"condition":"and",', '"condition":"and","alias":"{{ 1 }}",');
    const wrong = withAlias.replace('"path":["conditions",1,"value_template"]', '"path":["alias"]');
    stock[0] = stock[0].replace(validResult, withAlias);
    presented[0] = presented[0].replace(validResult, wrong);
    raw[0].replyLine = raw[0].replyLine.replace(validResult, wrong);
  }, /stock.*(?:result|template)/i);
});
