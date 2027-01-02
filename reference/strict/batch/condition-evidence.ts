import { strict as assert } from 'node:assert';
import type { Exchange } from './evidence';
import { matchingReply, object, readOrderedJson, shape, uuid } from './protocol';

function conditionScope({ v, run_id, case_id, seq }: Record<string, unknown>) {
  assert.equal(v, 1, 'Unexpected condition evidence version');
  assert(typeof run_id === 'string', 'Missing condition run id');
  uuid(run_id);
  assert(typeof case_id === 'string' && case_id.startsWith(`${run_id}:`), 'Wrong condition case identity');
  const index = case_id.slice(run_id.length + 1);
  assert(/^[1-9][0-9]*$/u.test(index), 'Invalid condition case index');
  assert(typeof seq === 'number' && Number.isSafeInteger(seq) && seq > 0, 'Invalid condition sequence');
  return { run_id, case_id, index, seq };
}

function checkPath(path: unknown) {
  assert(Array.isArray(path) && path.every(part => typeof part === 'string' ||
    (Number.isSafeInteger(part) && part >= 0)), 'Invalid condition path');
}

function conditionResult(value: unknown) {
  const result = object(value, 'condition result');
  if (Object.hasOwn(result, 'ok')) {
    shape(result, 'ok', 'condition result');
    const success = object(result.ok, 'condition success');
    shape(success, 'value templates', 'condition success');
    assert(Array.isArray(success.templates), 'Invalid condition templates');
    for (const item of success.templates) {
      const template = object(item, 'condition template');
      shape(template, 'path source', 'condition template');
      checkPath(template.path);
      assert(typeof template.source === 'string', 'Invalid condition template source');
    }
  } else {
    shape(result, 'error', 'condition result');
    const error = object(result.error, 'condition error');
    shape(error, 'code errors', 'condition error');
    assert.equal(error.code, 'ValidationError', 'Unexpected condition error code');
    assert(Array.isArray(error.errors) && error.errors.length > 0, 'Missing condition diagnostics');
    for (const item of error.errors) {
      const diagnostic = object(item, 'condition diagnostic');
      shape(diagnostic, 'path message code', 'condition diagnostic');
      checkPath(diagnostic.path);
      assert(typeof diagnostic.message === 'string' && (diagnostic.code === null || typeof diagnostic.code === 'string'),
        'Invalid condition diagnostic');
    }
  }
  return result;
}

function conditionCall(line: string, kind: 'call' | 'trace') {
  const { value, keyOrder } = readOrderedJson(line);
  const record = object(value, 'condition invocation');
  shape(record, `v run_id kind case_id node_id seq phase op args${kind === 'trace' ? ' result' : ''}`, 'condition invocation');
  assert(record.kind === kind && record.op === 'condition.normalize' && record.phase === 'call', 'Unexpected condition invocation');
  const { node_id } = record;
  assert(typeof node_id === 'string' && node_id.length > 0, 'Missing condition node id');
  const args = object(record.args, 'condition arguments');
  shape(args, 'schema input', 'condition arguments');
  const { schema, input } = args;
  assert(['condition', 'conditions', 'condition_action', 'script'].some(name => schema === name), 'Unknown condition schema');
  return { ...conditionScope(record), node_id, schema, input, inputOrder: keyOrder(input),
    result: kind === 'trace' ? conditionResult(record.result) : undefined };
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
    const reply = object(readOrderedJson(replyLine).value, 'condition reply');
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
    const rawResult = conditionResult(reply.result);
    assert.deepEqual(rawResult, actual.result, `Raw result differs from presented result: ${where}`);
    assert.deepEqual(actual.result, expected.result, `Wrong stock result: ${where}`);
  }
}
