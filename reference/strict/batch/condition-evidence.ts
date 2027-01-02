import { strict as assert } from 'node:assert';
import { isDeepStrictEqual } from 'node:util';
import type { Exchange } from './evidence';
import { conditionArguments, conditionOperation, conditionResult, conditionScope, matchingReply, object, readOrderedJson, shape } from './protocol';

export function orderedConditionResult(
  result: ReturnType<typeof conditionResult> | undefined, keyOrder: ReturnType<typeof readOrderedJson>['keyOrder'],
) {
  // Member order matters inside the returned value, not in wire envelopes or diagnostics.
  return { result, returnOrder: result && 'ok' in result ? keyOrder(result.ok.value) : undefined };
}

type OrderedResult = ReturnType<typeof orderedConditionResult>;

export function conditionResultDifference(actual: OrderedResult, expected: OrderedResult) {
  if (!isDeepStrictEqual(actual.result, expected.result)) return 'value';
  if (!isDeepStrictEqual(actual.returnOrder, expected.returnOrder)) return 'order';
  return undefined;
}

export function assertRawConditionResult(raw: OrderedResult, presented: OrderedResult, where: string) {
  const difference = conditionResultDifference(raw, presented);
  assert(difference !== 'value', `Raw result differs from presented result: ${where}`);
  assert(difference !== 'order', `Raw result key order differs from presented result: ${where}`);
}

function conditionCall(line: string, kind: 'call' | 'trace') {
  const { value, keyOrder } = readOrderedJson(line);
  const record = object(value, 'condition invocation');
  shape(record, `v run_id kind case_id node_id seq phase op args${kind === 'trace' ? ' result' : ''}`, 'condition invocation');
  assert(record.kind === kind && record.op === conditionOperation && record.phase === 'call', 'Unexpected condition invocation');
  const { node_id } = record;
  assert(typeof node_id === 'string' && node_id.length > 0, 'Missing condition node id');
  const { schema, input } = conditionArguments(object(record.args, 'condition arguments'));
  const result = kind === 'trace' ? conditionResult(record.result, schema) : undefined;
  return { ...conditionScope(record), node_id, schema, input, inputOrder: keyOrder(input),
    ...orderedConditionResult(result, keyOrder) };
}

// The stock inventory and case phases are checked separately from captured calls.
export function verifyOrderedConditionCalls(stock: readonly string[], presented: readonly string[], raw: readonly Exchange[]): void {
  assert(stock.length > 0, 'Missing stock calls');
  assert.equal(presented.length, stock.length, 'Missing or extra presented calls');
  assert.equal(raw.length, stock.length, 'Missing or extra raw exchanges');
  const seenNodes = new Set<string>();
  const seenCases = new Set<string>();
  let stockRun: string | undefined;
  let strictRun: string | undefined;
  let prev: ReturnType<typeof conditionCall> | undefined;
  for (const [offset, line] of stock.entries()) {
    const expected = conditionCall(line, 'trace');
    const actual = conditionCall(presented[offset], 'trace');
    const { requestLine, replyLine } = raw[offset];
    const request = conditionCall(requestLine, 'call');
    const { value, keyOrder } = readOrderedJson(replyLine);
    const reply = object(value, 'condition reply');
    shape(reply, 'v run_id kind case_id seq result', 'condition reply');
    assert.equal(reply.kind, 'reply', 'Unexpected condition reply');
    const scope = conditionScope(reply);
    const where = `${expected.node_id} #${expected.seq}`;
    stockRun ??= expected.run_id;
    strictRun ??= actual.run_id;
    assert.equal(expected.run_id, stockRun, 'Foreign stock condition run');
    for (const run of [actual.run_id, request.run_id, scope.run_id]) {
      assert.equal(run, strictRun, 'Wrong presented or raw reply run identity');
    }
    if (expected.node_id === prev?.node_id) {
      assert.equal(expected.case_id, prev.case_id, 'Wrong stock condition case identity');
      assert.equal(expected.seq, prev.seq + 1, 'Wrong stock condition sequence');
    } else {
      assert(!seenNodes.has(expected.node_id) && !seenCases.has(expected.case_id), 'Duplicate stock condition case or wrong order');
      assert.equal(expected.seq, 1, 'Wrong first stock condition sequence');
      seenNodes.add(expected.node_id);
      seenCases.add(expected.case_id);
    }
    prev = expected;
    for (const [lane, call] of [['presented', actual], ['raw', request]] as const) {
      assert.deepEqual([call.node_id, call.index, call.seq, call.schema], [expected.node_id, expected.index, expected.seq, expected.schema],
        `Wrong ${lane} case order, sequence or schema: ${where}`);
      assert.deepEqual(call.input, expected.input, `Wrong ${lane} source input: ${where}`);
      assert.deepEqual(call.inputOrder, expected.inputOrder, `Wrong ${lane} source input order: ${where}`);
    }
    matchingReply(request, scope);
    assertRawConditionResult(orderedConditionResult(conditionResult(reply.result, request.schema), keyOrder), actual, where);
    const difference = conditionResultDifference(actual, expected);
    assert(difference !== 'value', `Wrong stock result: ${where}`);
    assert(difference !== 'order', `Wrong stock result key order: ${where}`);
  }
}
