import { strict as assert } from 'node:assert';
import { test } from 'bun:test';
import { type ConditionFaultAttempt, type ConditionFaultManifest, type ConditionFaultName,
  conditionFaultManifest, verifyConditionFaults } from './conditions-faults';
import { sha256 } from './evidence';
import { matchingReply, readBatchMessage } from './protocol';

const model = 'crates/ha-automation/src/condition/config/model.rs';
const parse = 'crates/ha-automation/src/condition/config/parse.rs';
const testFile = 'tests/helpers/test_config_validation.py';
const names = ['defaults', 'path', 'operator', 'children'] as const;

// These pins were independently derived from the four saved production runs
// and the staged anchor check. They do not read the current candidate's output.
test('pins the four historical witnesses, complete reply deltas, failures and source edits', () => {
  const { originalSources, faults } = conditionFaultManifest();
  assert.deepEqual(originalSources, {
    [model]: '592abf9462c048b6b9b25692a9d1226ee832744db38c45e3bf38c574c947a0e7',
    [parse]: '001d85a1963f48e890fc60d4b0707e7b64910f72958114f020e6c73ca4d3e54f',
  });
  const evidence = faults.map(({ name, mutation, witness, mutantSourceSha256, changedCount, changedSha256, expectedFailures }) => {
    assert(mutation.path === model || mutation.path === parse);
    assert.equal(mutation.sourceSha256, originalSources[mutation.path]);
    assert.equal(witness.failure.path, testFile);
    assert.equal(witness.failure.type, 'AssertionError');
    assert(witness.nodeId.startsWith(`${testFile}::`));
    return [name, mutation.path, witness.nodeId.slice(testFile.length + 2), witness.seq, witness.failure.line,
      mutantSourceSha256, changedCount, changedSha256, expectedFailures.length,
      sha256(JSON.stringify(expectedFailures.map(({ nodeId, failure }) => [nodeId, failure.type, failure.path, failure.line]))),
      sha256(JSON.stringify([mutation.before, mutation.after]))];
  });
  assert.deepEqual(evidence, [
    ['defaults', model, 'test_condition_shorthand[single]', 1, 2913,
      '17b32f757bde915ca87e8b5a686e8a6f1cb0c5df097e8ac55405960617a7fc60', 100,
      'ba1b645c30fc9d325c3e4fcc733d1c09676e581c43cbbfa3dd0566f2b3db6cba', 8,
      '1a15dcb4ff64e9244c63231e555067e16f239bccbb59e821590920d9ac445084',
      '445d63eea3df4cb99229a1c6f2dec4f07154d1ff51aa36461891271102992658'],
    ['path', parse, 'test_condition_shorthand_invalid[not_single_child]', 1, 3228,
      'f917c41a7901ca7d38e71ae186c4f9ae694a48f5e13351134d5e49f718e9399c', 5,
      'ea5b0442812a1169235222863360d51852d1aff5495ff31c81fd411cf3d27e70', 5,
      '497756e2979825628e30575f52f8d1f7ba835f10d6b1184d565ed88a0ff26564',
      '4598bf1dde6db024110efab2a92d9be9dddad0bd77d3b8f57eb72e2aa09eac9f'],
    ['operator', parse, 'test_condition_shorthand_same_as_long_form[or-single_child-condition]', 1, 3318,
      '15134c044d91966cda73bba48c0506c4c9f1363f6c4b7f777a0d278daeb74eea', 34,
      '63d96d1d428971bbabfefdcac0aa6a19dc3a1f497ff8afe6bdb9f874137b33c3', 20,
      '7b0bb308c966acf85ffa49b2e75b50de2c0eb95d45a154ac5dd8833072b15f96',
      '7f2e82be67972d2414611fc4ae99588ab095ec708ffc2f06cbf22be2c94d33c3'],
    ['children', parse, 'test_condition_shorthand_invalid_same_as_long_form[or-invalid_children-condition]', 1, 3377,
      '8c73982b7d7313d53c2e6a90f10e24052a6dd9fa69b5ba0ec24bc62baa1bd414', 3,
      '78c90146bee20df5265a0ce1906a294d48f9ce5aa88679d8b2d6276a2cde0af6', 3,
      'd7f3e1f87f88a2eba20bd7ce3a5f511b6b217f63e636dd575acf8b34eaf15e01',
      'fa5ebebb7ecb12db93f0932869baf55dc1c299d8573e4f5197dbcae0aba3291a'],
  ]);
});

const id = (number: number) => `00000000-0000-0000-0000-00000000000${number}`;
const node = (name: string) => `${testFile}::test_${name}`;
const ok = (value: object) => ({ ok: { value, templates: [] } });
const validation = (...errors: { path: (string | number)[]; message: string; code: string | null }[]) =>
  ({ error: { code: 'ValidationError', errors } });
const required = (...path: (string | number)[]) => ({ code: 'required', message: 'required key not provided', path });
const invalidTemplate = (key: string) => ({ code: null,
  message: "invalid template (TemplateSyntaxError: unexpected end of template, expected 'end of print statement'.)",
  path: [key, 0, 'value_template'],
});

// Reduce the saved stock and mutant shorthand receipts to one witness per fault.
// Nest two invalid OR children under the singleton NOT so moving its index
// still leaves two diagnostics whose order can be tested independently.
const state = { condition: 'state', entity_id: 'light.a', state: 'on' };
const normalizedState = { ...state, entity_id: [state.entity_id], match: 'all' };
const missingState = { condition: state.condition, entity_id: state.entity_id };
const pathInput = [{ not: { or: [missingState, missingState] } }];
const pathResult = (extraIndex: number[]) => validation(
  required(0, 'not', ...extraIndex, 'or', 0, 'state'), required(0, 'not', ...extraIndex, 'or', 1, 'state'));
const children = [{ condition: 'template', value_template: '{{ bad' }, missingState];
const childErrors = (key: string) => validation(invalidTemplate(key), required(key, 1, 'state'));
const group = (condition: string) => ({ condition, conditions: [normalizedState] });
const peer = { condition: 'and', conditions: [] };
const schedule = [
  { name: 'defaults', index: 1, seq: 1, schema: 'conditions', input: state, stock: ok([normalizedState]) },
  { name: 'path', index: 2, seq: 1, schema: 'conditions', input: pathInput, stock: pathResult([]) },
  { name: 'operator', index: 3, seq: 1, schema: 'condition', input: { or: state }, stock: ok(group('or')) },
  { name: 'children', index: 4, seq: 1, schema: 'condition', input: { or: children }, stock: childErrors('or') },
  { name: 'children', index: 4, seq: 2, schema: 'condition',
    input: { condition: 'or', conditions: children }, stock: childErrors('conditions') },
  { name: 'unaffected', index: 5, seq: 1, schema: 'conditions', input: [{ condition: [] }], stock: ok([peer]) },
];
const faultResults = {
  defaults: ok([{ ...normalizedState, entity_id: state.entity_id }]),
  path: pathResult([0]),
  operator: ok(group('and')),
  children: validation(invalidTemplate('or')),
};
const successOrder = [['ok'], ['value', 'templates']];
const errorOrder = [['error'], ['code', 'errors']];
const stateOrder = ['condition', 'entity_id', 'state', 'match'];
const issueOrder = ['code', 'message', 'path'];
const faultResultOrders = {
  defaults: [...successOrder, stateOrder],
  path: [...errorOrder, issueOrder, issueOrder],
  operator: [...successOrder, ['condition', 'conditions'], stateOrder],
  children: [...errorOrder, issueOrder],
};

function fixture() {
  const beforeSource = 'original model';
  const beforeParse = 'original parser';
  const originalSources = { [model]: sha256(beforeSource), [parse]: sha256(beforeParse) };
  const makeRuns = (runId: string, fault?: ConditionFaultName) => {
    const capture = schedule.map(({ name, index, seq, schema, input, stock }) => {
      const scope = { v: 1, run_id: runId, case_id: `${runId}:${index}`, seq };
      const call = { ...scope, node_id: node(name), phase: 'call', op: 'condition.normalize',
        args: { schema, input } };
      const result = fault && name === fault && seq === 1 ? faultResults[fault] : stock;
      return { trace: JSON.stringify({ ...call, kind: 'trace', result }), exchange: {
        requestLine: JSON.stringify({ ...call, kind: 'call' }), replyLine: JSON.stringify({ ...scope, kind: 'reply', result }),
      } };
    });
    return { runId, callLines: capture.map(row => row.trace), exchanges: capture.map(row => row.exchange), phaseCount: 15 };
  };
  const faultPlans = names.map((name, index) => {
    const witness = { nodeId: node(name), seq: 1, failure: { type: 'AssertionError', path: testFile, line: index + 21 } };
    const path = name === 'defaults' ? model : parse;
    const after = `broken ${name}`;
    const mutation = { path, before: path === model ? beforeSource : beforeParse, after, sourceSha256: originalSources[path] };
    const resultDigest = sha256(JSON.stringify([faultResultOrders[name], faultResults[name]]));
    return { name, mutation, witness, mutantSourceSha256: sha256(after), changedCount: 1,
      changedSha256: sha256(JSON.stringify([[node(name), 1, resultDigest]])),
      expectedFailures: [{ nodeId: witness.nodeId, failure: witness.failure }] };
  });
  const manifest: ConditionFaultManifest = { originalSources, faults: faultPlans };
  const stock = { ...makeRuns(id(0)), failures: [] };
  const cleanRunId = id(1);
  const attempts = faultPlans.map(({ name, expectedFailures, mutation, mutantSourceSha256 }, index) => ({
    ...makeRuns(id(index + 2), name), name, failures: expectedFailures, sources: {
      before: originalSources, staged: { ...originalSources, [mutation.path]: mutantSourceSha256 }, after: originalSources,
    },
  }));
  return { manifest, stock, cleanRunId, attempts };
}

function changeResult(line: string, value: unknown) {
  const original = JSON.parse(line);
  return JSON.stringify({ ...original, result: value });
}

function replaceResult(attempt: ConditionFaultAttempt, index: number, value: unknown, presented = true) {
  const { callLines, exchanges } = attempt;
  return { ...attempt, callLines: callLines.map((line, offset) =>
    presented && index === offset ? changeResult(line, value) : line), exchanges: exchanges.map((exchange, offset) =>
    index === offset ? { ...exchange, replyLine: changeResult(exchange.replyLine, value) } : exchange) };
}

function rejects(change: (attempt: ConditionFaultAttempt) => ConditionFaultAttempt, reason: RegExp, index = 0) {
  const { manifest, stock, cleanRunId, attempts } = fixture();
  const modified = attempts.map((attempt, offset) => offset === index ? change(attempt) : attempt);
  assert.throws(() => verifyConditionFaults(manifest, stock, cleanRunId, modified), reason);
}

test('accepts all four independently accounted fault runs with the exact captured replies', () => {
  const { manifest, stock, cleanRunId, attempts } = fixture();
  verifyConditionFaults(manifest, stock, cleanRunId, attempts);
});

test('the fault test receipts use the approved condition wire', () => {
  const { attempts } = fixture();
  for (const { runId, exchanges, callLines } of attempts) {
    for (const [offset, { requestLine, replyLine }] of exchanges.entries()) {
      const call = readBatchMessage(requestLine, runId, 'conditions');
      const reply = readBatchMessage(replyLine, runId, 'conditions');
      const trace = readBatchMessage(callLines[offset], runId, 'conditions');
      assert(call.kind === 'call' && reply.kind === 'reply' && trace.kind === 'trace');
      matchingReply(call, reply);
      assert.deepEqual(reply.result, trace.result);
    }
  }
});

test('rejects a missing, duplicate or extra fault attempt even when every supplied run is complete', () => {
  const { manifest, stock, cleanRunId, attempts } = fixture();
  for (const invalid of [attempts.slice(1), [attempts[1], ...attempts.slice(1)], [...attempts, attempts[0]],
    [...attempts.slice(0, 3), { ...attempts[3], name: 'unreviewed' }]]) {
    assert.throws(() => verifyConditionFaults(manifest, stock, cleanRunId, invalid), /fault attempt set/u);
  }
});

test('rejects reuse of stock, clean or another fault identity', () => {
  for (const reused of [id(0), id(1), id(3)]) rejects(attempt => ({ ...attempt, runId: reused }), /reused .*run id/iu);
});

test('requires measured original, exact mutant and restored source digests', () => {
  for (const key of ['before', 'staged', 'after'] as const) {
    for (const path of [model, parse]) rejects(attempt => ({ ...attempt, sources: {
      ...attempt.sources, [key]: { ...attempt.sources[key], [path]: sha256(`wrong ${key} ${path}`) },
    } }), /source digest/u);
  }
});

test('rejects incomplete phase accounting or missing raw calls, including the unchanged second call', () => {
  rejects(attempt => ({ ...attempt, phaseCount: attempt.phaseCount - 1 }), /phase count/u);
  rejects(attempt => ({ ...attempt, exchanges: attempt.exchanges.filter((_, index) => index !== 4) }), /raw exchanges/u, 3);
  rejects(attempt => ({ ...attempt, callLines: attempt.callLines.filter((_, index) => index !== 4) }), /presented calls/u, 3);
});

test('rejects an unexpected or missing failure and the right assertion at the wrong location', () => {
  rejects(attempt => ({ ...attempt, failures: [] }), /failure reports/u);
  rejects(attempt => ({ ...attempt, failures: [...attempt.failures, { ...attempt.failures[0], nodeId: node('unaffected') }] }),
    /failure reports/u);
  for (const [key, value] of [['line', 22], ['path', 'other.py'], ['type', 'BindingError']] as const) {
    rejects(attempt => ({ ...attempt, failures: [{ ...attempt.failures[0], failure: { ...attempt.failures[0].failure, [key]: value } }] }),
      /failure reports/u);
  }
});

const forgedState = ok([{ ...normalizedState, entity_id: ['light.b'] }]);

test('rejects raw reply substitution even when the presented fault result is correct', () => {
  rejects(attempt => replaceResult(attempt, 0, forgedState, false), /raw result differs from presented/iu);
  rejects(attempt => ({ ...attempt, exchanges: attempt.exchanges.map((exchange, index) => index === 0 ? {
    ...exchange, replyLine: exchange.replyLine.replace('"seq":1', '"seq":2'),
  } : exchange) }), /reply sequence/iu);
});

test('rejects a changed source input even when both fault streams present the same input', () => {
  const substitute = (line: string) => {
    const changed = line.replace('"light.a"', '"light.b"');
    assert.notEqual(changed, line);
    return changed;
  };
  rejects(attempt => ({
    ...attempt,
    callLines: attempt.callLines.map((line, index) => index === 0 ? substitute(line) : line),
    exchanges: attempt.exchanges.map((exchange, index) => index === 0
      ? { ...exchange, requestLine: substitute(exchange.requestLine) } : exchange),
  }), /source input/iu);
});

test('rejects fabricated matching raw and presented values, even with the right change count and assertion', () => {
  rejects(attempt => replaceResult(attempt, 0, forgedState), /changed replies/u);
  rejects(attempt => replaceResult(attempt, 0, ok([normalizedState])), /changed replies/u);
  const wrongOrder = validation(...faultResults.path.error.errors.toReversed());
  rejects(attempt => replaceResult(attempt, 1, wrongOrder), /changed replies/u, 1);
});

test('rejects an extra changed peer or second reply even when the designated reply still changes', () => {
  rejects(attempt => replaceResult(attempt, 5, ok([{ ...peer, alias: 'unexpected' }])), /changed replies/u);
  rejects(attempt => replaceResult(attempt, 4, validation(invalidTemplate('conditions'))), /changed replies/u, 3);
});
