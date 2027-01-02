import { strict as assert } from 'node:assert';
import { isDeepStrictEqual } from 'node:util';
import { assertRawConditionResult, conditionResultDifference, orderedConditionResult } from './condition-evidence';
import { conditionsTarget } from './conditions-cohort';
import { type Exchange, type Failure, sha256 } from './evidence';
import { stringifyExactJson } from './exact-json';
import { matchingReply, readOrderedConditionMessage, uuid } from './protocol';

export type ConditionFaultName = 'defaults' | 'path' | 'operator' | 'children';
type SourceDigests = Readonly<Record<string, string>>;
export type ConditionFailedCall = { nodeId: string; failure: Failure };

export type ConditionFaultPlan = {
  name: ConditionFaultName;
  mutation: { path: string; before: string; after: string; sourceSha256: string };
  mutantSourceSha256: string;
  witness: ConditionFailedCall & { seq: number };
  changedCount: number;
  // Hash the ordered [node ID, sequence, result digest] rows. Each result
  // digest covers exact parsed JSON values and the raw result's object key order.
  changedSha256: string;
  expectedFailures: readonly ConditionFailedCall[];
};

export type ConditionFaultManifest = {
  originalSources: SourceDigests;
  faults: readonly ConditionFaultPlan[];
};

type AccountedConditionRun = {
  runId: string;
  phaseCount: number;
  callLines: readonly string[];
  failures: readonly ConditionFailedCall[];
};

export type ConditionFaultAttempt = AccountedConditionRun & {
  name: string;
  exchanges: readonly Exchange[];
  // Measured by trusted staging, never taken from a fault receipt.
  sources: { before: SourceDigests; staged: SourceDigests; after: SourceDigests };
};

const model = 'crates/ha-automation/src/condition/config/model.rs';
const parse = 'crates/ha-automation/src/condition/config/parse.rs';
const names = ['defaults', 'path', 'operator', 'children'] as const satisfies readonly ConditionFaultName[];

function failedCall(test: string, line: number): ConditionFailedCall {
  return { nodeId: `${conditionsTarget}::test_condition_${test}`,
    failure: { type: 'AssertionError', path: conditionsTarget, line } };
}

function failedCalls(line: number, tests: readonly string[]) {
  return tests.map(test => failedCall(test, line));
}

export function conditionFaultManifest(): ConditionFaultManifest {
  const originalSources = {
    [model]: '592abf9462c048b6b9b25692a9d1226ee832744db38c45e3bf38c574c947a0e7',
    [parse]: '001d85a1963f48e890fc60d4b0707e7b64910f72958114f020e6c73ca4d3e54f',
  };
  const edit = (path: keyof typeof originalSources, before: string, after: string) =>
    ({ path, before, after, sourceSha256: originalSources[path] });
  return { originalSources, faults: [
      {
        name: 'defaults',
        mutation: edit(model,
          `                    ("entity_id".into(), Literal(json!(spec.entity_ids))),`,
          `                    ("entity_id".into(), Literal(json!(spec.entity_ids.first()))),`),
        mutantSourceSha256: '17b32f757bde915ca87e8b5a686e8a6f1cb0c5df097e8ac55405960617a7fc60',
        witness: { ...failedCall('shorthand[single]', 2913), seq: 1 },
        changedCount: 100,
        changedSha256: 'ba1b645c30fc9d325c3e4fcc733d1c09676e581c43cbbfa3dd0566f2b3db6cba',
        expectedFailures: [
          ...failedCalls(2913, [
            'shorthand[single]',
            'shorthand[or]',
            'shorthand[and]',
            'shorthand[not_single_child]',
            'shorthand[list]',
            'shorthand[nested]',
            'shorthand[action_or]',
            'shorthand[action_list]',
          ]),
        ],
      },
      {
        name: 'path',
        mutation: edit(parse,
          `            _ => self.single(input, path, false).into_iter().collect(),`,
          `            _ if matches!(path.last(), Some(PathPart::Key(name)) if name == "not") => {
                let mut at = path.to_vec();
                at.push(PathPart::Index(0));
                self.single(input, &at, false).into_iter().collect()
            }
            _ => self.single(input, path, false).into_iter().collect(),`),
        mutantSourceSha256: 'f917c41a7901ca7d38e71ae186c4f9ae694a48f5e13351134d5e49f718e9399c',
        witness: { ...failedCall('shorthand_invalid[not_single_child]', 3228), seq: 1 },
        changedCount: 5,
        changedSha256: 'ea5b0442812a1169235222863360d51852d1aff5495ff31c81fd411cf3d27e70',
        expectedFailures: [
          ...failedCalls(3228, [
            'shorthand_invalid[not_single_child]',
          ]),
          ...failedCalls(3377, [
            'shorthand_invalid_same_as_long_form[not-invalid_single_child-condition]',
            'shorthand_invalid_same_as_long_form[not-invalid_single_child-action]',
            'shorthand_invalid_same_as_long_form[not-single_child_not_a_mapping-condition]',
            'shorthand_invalid_same_as_long_form[not-single_child_not_a_mapping-action]',
          ]),
        ],
      },
      {
        name: 'operator',
        mutation: edit(parse,
          `                .find(|(name, _)| map.contains_key(name))
                .map(|(name, op)| (op, name, false))`,
          `                .find(|(name, _)| map.contains_key(name))
                .map(|(name, op)| {
                    let op = if matches!(op, Logic::Or) { Logic::And } else { op };
                    (op, name, false)
                })`),
        mutantSourceSha256: '15134c044d91966cda73bba48c0506c4c9f1363f6c4b7f777a0d278daeb74eea',
        witness: { ...failedCall('shorthand_same_as_long_form[or-single_child-condition]', 3318), seq: 1 },
        changedCount: 34,
        changedSha256: '63d96d1d428971bbabfefdcac0aa6a19dc3a1f497ff8afe6bdb9f874137b33c3',
        expectedFailures: [
          ...failedCalls(2913, [
            'shorthand[or]',
            'shorthand[or_none]',
            'shorthand[nested]',
            'shorthand[action_or]',
          ]),
          ...failedCalls(3318, [
            'shorthand_same_as_long_form[or-single_child-condition]',
            'shorthand_same_as_long_form[or-single_child-action]',
            'shorthand_same_as_long_form[or-no_children-condition]',
            'shorthand_same_as_long_form[or-no_children-action]',
            'shorthand_same_as_long_form[or-empty-condition]',
            'shorthand_same_as_long_form[or-empty-action]',
            'shorthand_same_as_long_form[or-children-condition]',
            'shorthand_same_as_long_form[or-children-action]',
            'shorthand_same_as_long_form[or-nested_shorthand-condition]',
            'shorthand_same_as_long_form[or-nested_shorthand-action]',
            'shorthand_same_as_long_form[or-alias_enabled-condition]',
            'shorthand_same_as_long_form[or-alias_enabled-action]',
            'shorthand_same_as_long_form[or-enabled_template-condition]',
            'shorthand_same_as_long_form[or-enabled_template-action]',
            'shorthand_same_as_long_form[or-note-condition]',
            'shorthand_same_as_long_form[or-note-action]',
          ]),
        ],
      },
      {
        name: 'children',
        mutation: edit(parse,
          `                    if name == child_key {
                        children = Some(parser.list(value, at));
                    }`,
          `                    if name == child_key {
                        let child_errors = parser.errors.len();
                        children = Some(parser.list(value, at));
                        if !explicit && child_key == "or" {
                            parser.errors.truncate(child_errors + 1);
                        }
                    }`),
        mutantSourceSha256: '8c73982b7d7313d53c2e6a90f10e24052a6dd9fa69b5ba0ec24bc62baa1bd414',
        witness: { ...failedCall('shorthand_invalid_same_as_long_form[or-invalid_children-condition]', 3377), seq: 1 },
        changedCount: 3,
        changedSha256: '78c90146bee20df5265a0ce1906a294d48f9ce5aa88679d8b2d6276a2cde0af6',
        expectedFailures: [
          ...failedCalls(3228, [
            'shorthand_invalid[or_two_invalid_children]',
          ]),
          ...failedCalls(3377, [
            'shorthand_invalid_same_as_long_form[or-invalid_children-condition]',
            'shorthand_invalid_same_as_long_form[or-invalid_children-action]',
          ]),
        ],
      },
  ] };
}

function stockCalls(stock: AccountedConditionRun) {
  assert(stock.callLines.length > 0, 'Missing stock condition calls');
  const seenNodes = new Set<string>();
  const seenCases = new Set<string>();
  let previous: { node_id: string; case_id: string; seq: number } | undefined;
  return stock.callLines.map(line => {
    const { value: trace, keyOrder } = readOrderedConditionMessage(line, stock.runId);
    assert(trace.kind === 'trace', 'Unexpected stock condition call record');
    if (trace.node_id === previous?.node_id) {
      assert.equal(trace.case_id, previous.case_id, 'Wrong stock condition case identity');
      assert.equal(trace.seq, previous.seq + 1, 'Wrong stock condition sequence');
    } else {
      assert(!seenNodes.has(trace.node_id) && !seenCases.has(trace.case_id), 'Duplicate stock condition case or wrong order');
      assert.equal(trace.seq, 1, 'Wrong first stock condition sequence');
      seenNodes.add(trace.node_id);
      seenCases.add(trace.case_id);
    }
    previous = trace;
    return { trace, order: keyOrder(trace.args), outcome: orderedConditionResult(trace.result, keyOrder) };
  });
}

function changedReplies(stock: ReturnType<typeof stockCalls>, attempt: ConditionFaultAttempt) {
  const { name, runId, callLines, exchanges } = attempt;
  assert.equal(callLines.length, stock.length, `${name}: missing or extra presented calls`);
  assert.equal(exchanges.length, stock.length, `${name}: missing or extra raw exchanges`);
  const changes: [nodeId: string, seq: number, resultSha256: string][] = [];
  for (const [offset, { trace: expected, order, outcome }] of stock.entries()) {
    const { requestLine, replyLine } = exchanges[offset];
    const presented = readOrderedConditionMessage(callLines[offset], runId);
    const rawRequest = readOrderedConditionMessage(requestLine, runId);
    const rawReply = readOrderedConditionMessage(replyLine, runId);
    const { value: trace } = presented;
    const { value: request } = rawRequest;
    const { value: reply } = rawReply;
    const where = `${name}: ${expected.node_id} #${expected.seq}`;
    assert(trace.kind === 'trace' && request.kind === 'call' && reply.kind === 'reply', `Unexpected condition exchange: ${where}`);
    const stockCase = expected.case_id.slice(expected.run_id.length);
    for (const [lane, call, keyOrder] of [['presented', trace, presented.keyOrder], ['raw', request, rawRequest.keyOrder]] as const) {
      assert.deepEqual([call.node_id, call.case_id.slice(runId.length), call.seq, call.args.schema],
        [expected.node_id, stockCase, expected.seq, expected.args.schema], `Wrong ${lane} case order, sequence or schema: ${where}`);
      assert.deepEqual(call.args.input, expected.args.input, `Wrong ${lane} source input: ${where}`);
      assert.deepEqual(keyOrder(call.args), order, `Wrong ${lane} source input order: ${where}`);
    }
    matchingReply(request, reply);
    const raw = orderedConditionResult(reply.result, rawReply.keyOrder);
    assertRawConditionResult(raw, orderedConditionResult(trace.result, presented.keyOrder), where);
    if (conditionResultDifference(raw, outcome)) {
      // Python constructs diagnostic objects in its own key order. The digest
      // instead uses Rust's original order and the exact decoded values.
      const digest = sha256(stringifyExactJson([rawReply.keyOrder(reply.result), reply.result]));
      changes.push([request.node_id, request.seq, digest]);
    }
  }
  return changes;
}

// The caller supplies the trusted manifest and independently approved stock.
export function verifyConditionFaults(manifest: ConditionFaultManifest, stock: AccountedConditionRun,
  cleanRunId: string, attempts: readonly ConditionFaultAttempt[]): void {
  const expectedNames = [...names].sort();
  assert.deepEqual(manifest.faults.map(({ name }) => name).sort(), expectedNames, 'Wrong condition fault manifest set');
  assert.deepEqual(attempts.map(({ name }) => name).sort(), expectedNames, 'Wrong condition fault attempt set');
  const runIds = new Set<string>();
  for (const runId of [stock.runId, cleanRunId, ...attempts.map(attempt => attempt.runId)]) {
    uuid(runId);
    assert(!runIds.has(runId), 'Reused condition run id');
    runIds.add(runId);
  }
  assert.deepEqual(stock.failures, [], 'Unexpected stock failure reports');
  assert(Number.isSafeInteger(stock.phaseCount) && stock.phaseCount > 0, 'Invalid stock phase count');
  const baseline = stockCalls(stock);
  const { originalSources } = manifest;
  assert.deepEqual(Object.keys(originalSources).sort(), [model, parse], 'Wrong original source digest paths');
  for (const digest of Object.values(originalSources)) assert.match(digest, /^[a-f0-9]{64}$/u, 'Invalid original source digest');
  const byName = new Map(attempts.map(attempt => [attempt.name, attempt]));
  for (const fault of manifest.faults) {
    const { name, mutation, mutantSourceSha256, witness } = fault;
    const attempt = byName.get(name);
    assert(attempt, `Missing ${name} condition fault`);
    assert(mutation.path === model || mutation.path === parse, `${name}: wrong fault source path`);
    const original = originalSources[mutation.path];
    assert.equal(mutation.sourceSha256, original, `${name}: wrong planned source digest`);
    assert.match(mutantSourceSha256, /^[a-f0-9]{64}$/u, `${name}: invalid mutant source digest`);
    assert.notEqual(mutantSourceSha256, original, `${name}: mutant source digest equals the original`);
    assert.deepEqual(attempt.sources.before, originalSources, `${name}: wrong original source digests`);
    assert.deepEqual(attempt.sources.staged, { ...originalSources, [mutation.path]: mutantSourceSha256 },
      `${name}: wrong staged source digests`);
    assert.deepEqual(attempt.sources.after, originalSources, `${name}: wrong restored source digests`);
    assert.equal(attempt.phaseCount, stock.phaseCount, `${name}: wrong phase count`);
    assert.deepEqual(attempt.failures, fault.expectedFailures, `${name}: wrong failure reports`);
    assert(attempt.failures.some(({ nodeId, failure }) => nodeId === witness.nodeId && isDeepStrictEqual(failure, witness.failure)),
      `${name}: witness missing from failure reports`);
    const changes = changedReplies(baseline, attempt);
    assert.equal(changes.length, fault.changedCount, `${name}: wrong number of changed replies`);
    assert(changes.some(([nodeId, seq]) => nodeId === witness.nodeId && seq === witness.seq), `${name}: witness missing from changed replies`);
    assert.equal(sha256(JSON.stringify(changes)), fault.changedSha256, `${name}: wrong changed replies`);
  }
}
