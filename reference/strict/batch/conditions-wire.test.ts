import { expect, test } from 'bun:test';
import { strict as assert } from 'node:assert';
import { verifyOrderedConditionCalls } from './condition-evidence';
import type { Call } from './evidence';
import { bindRustReply, readBatchMessage, rustRequest } from './protocol';
import { selectSuite } from './suites';

const runId = '00000000-0000-4000-8000-000000000001';
const requestId = '00000000-0000-4000-8000-000000000002';
const stockId = '00000000-0000-4000-8000-000000000003';
const op = 'condition.normalize';
const node = 'tests/helpers/test_config_validation.py::test_condition_shorthand';
const scriptNode = `${node}[action_custom_condition_with_or]`;
const templateNode = `${node}_same_as_long_form[and-children-condition]`;
const invalidNode = `${node}_invalid_same_as_long_form[or-invalid_children-condition]`;

// The approved script call carries custom condition data unchanged. Add an opaque
// field to that captured input to expose JS index ordering, number rounding and
// a quoted "args" decoy. The wide integer is the first one JS cannot represent.
const draft = String.raw`[{"condition":"light.is_on","or":[{"condition":"state","entity_id":"light.a","state":"on"}],"opaque":{"2":{"z":20.0,"a":9007199254740993,"zero":-0.0},"1":"escaped \"args\": }"}}]`;
const scriptArgs = `{ "schema": "script", "input": ${draft} }`;
const scriptResult = `{"ok":{"value":${draft},"templates":[]}}`;
const templateArgs = '{"schema":"condition","input":{"and":[{"condition":"state","entity_id":"light.a","state":"on"},{"condition":"template","value_template":"{{ 1 }}"}]}}';
const templateResult = '{"ok":{"value":{"condition":"and","conditions":[{"condition":"state","entity_id":["light.a"],"state":"on","match":"all"},{"condition":"template","value_template":"{{ 1 }}"}]},"templates":[{"path":["conditions",1,"value_template"],"source":"{{ 1 }}"}]}}';
const invalidArgs = '{"schema":"condition","input":{"or":[{"condition":"template","value_template":"{{ bad"},{"condition":"state","entity_id":"light.a"}]}}';
const diagnostics = `{"error":{"code":"ValidationError","errors":[{"code":null,"message":"invalid template (TemplateSyntaxError: unexpected end of template, expected 'end of print statement'.)","path":["or",0,"value_template"]},{"code":"required","message":"required key not provided","path":["or",1,"state"]}]}}`;

function identity(nodeId: string, index: number) {
  return { v: 1 as const, run_id: runId, case_id: `${runId}:${index}`, node_id: nodeId, phase: 'call' as const, seq: 1 };
}

function callLine(args: string, id = identity(scriptNode, 304), operation = op, extra = '') {
  // The args member is deliberately followed by other envelope members.
  return `${JSON.stringify({ ...id, kind: 'call' }).slice(0, -1)},"args":${args},"op":${JSON.stringify(operation)}${extra}}`;
}

function readConditionRecord(line: string) {
  // Exercise the relay's wire reader without selecting or launching an executable suite.
  return readBatchMessage(line, runId, selectSuite('conditions'));
}

function parsedCall(line: string) {
  const call = readConditionRecord(line);
  if (call.kind !== 'call') throw new Error('Expected a condition call');
  return call;
}

function traceLine(line: string, result: string) {
  return `${line.replace('"kind":"call"', '"kind":"trace"').slice(0, -1)},"result":${result}}`;
}

function rustLine(result: string, id = requestId) {
  return `{"request_id":"${id}","result":${result}}`;
}

function replyLine(call: Call, result: string) {
  const { v, run_id, case_id, seq } = call;
  return `${JSON.stringify({ v, run_id, kind: 'reply', case_id, seq }).slice(0, -1)},"result":${result}}`;
}

test('the Rust request keeps opaque condition arguments byte for byte and omits pytest identity', () => {
  const call = parsedCall(callLine(scriptArgs));
  const schema: 'condition' | 'condition_action' | 'conditions' | 'script' = call.args.schema;
  // Type checks only. Mutating checked arguments would let metadata diverge from the original bytes.
  void (() => {
    // @ts-expect-error The checked schema is readonly.
    call.args.schema = 'condition';
    // @ts-expect-error The captured input reference is readonly.
    call.args.input = null;
  });
  expect(schema).toBe('script');
  expect(rustRequest(call, requestId)).toBe(`{"request_id":"${requestId}","op":"${op}","args":${scriptArgs}}`);
});

test('editing nested checked arguments cannot change the view of what Rust receives', () => {
  const call = parsedCall(callLine(scriptArgs));
  const input = call.args.input;
  assert(Array.isArray(input));
  const item: unknown = input[0];
  assert(item && typeof item === 'object' && 'or' in item && 'opaque' in item);
  const { or, opaque } = item;
  assert(Array.isArray(or));
  assert(opaque && typeof opaque === 'object' && '2' in opaque);
  const wide = opaque['2'];
  assert(wide && typeof wide === 'object' && 'a' in wide && 'zero' in wide);
  const originalChild: unknown = or[0];
  expect(originalChild).toEqual({ condition: 'state', entity_id: 'light.a', state: 'on' });
  expect(wide.a).toBe(9007199254740993n);
  expect(wide.zero).toBe(-0);

  Reflect.set(or, 0, { condition: 'state', entity_id: 'light.b', state: 'off' });
  Reflect.set(wide, 'a', 9007199254740992n);

  expect(rustRequest(call, requestId)).toBe(`{"request_id":"${requestId}","op":"${op}","args":${scriptArgs}}`);
  expect({ child: or[0], wide: wide.a }).toEqual({ child: originalChild, wide: 9007199254740993n });
});

test.each([
  ['opaque script success', scriptNode, 304, scriptArgs, scriptResult],
  ['template locations', templateNode, 363, templateArgs, templateResult],
  ['ordered validation errors', invalidNode, 425, invalidArgs, diagnostics],
] as const)('the Rust reply preserves exact result bytes for %s', (_name, nodeId, index, args, result) => {
  // Isolate reply binding so an unsupported inbound call cannot mask these failures.
  const call: Call = { ...identity(nodeId, index), kind: 'call', op, args: JSON.parse(args) };
  expect(bindRustReply(rustLine(result), requestId, call)).toBe(replyLine(call, result));
});

test('the shared reader recognizes a condition trace with the returned validation errors', () => {
  const id = identity(invalidNode, 425);
  const trace = `${JSON.stringify({ ...id, kind: 'trace', op }).slice(0, -1)},"args":${invalidArgs},"result":${diagnostics}}`;
  expect(readConditionRecord(trace)).toEqual(JSON.parse(trace));
});

test.each([
  ['missing input', callLine('{"schema":"script"}')],
  ['unknown schema', callLine('{"schema":"future","input":null}')],
  ['duplicate opaque key after unescaping', callLine(scriptArgs.replace('"1":', String.raw`"\u0032":`))],
  ['a valid unit operation on the condition wire', callLine('{"converter":"ApparentPowerConverter","from":"mVA","to":"VA"}', undefined, 'units.ratio')],
  ['a result supplied by the caller', callLine(scriptArgs, undefined, op, `,"result":${scriptResult}`)],
] as const)('the shared reader rejects %s before making a Rust request', (_name, line) => {
  expect(() => readConditionRecord(line)).toThrow();
});

test.each([
  ['a fabricated scalar success', '{"ok":null}'],
  ['a malformed template path', '{"ok":{"value":{},"templates":[{"path":[-1],"source":"{{ 1 }}"}]}}'],
  ['an empty validation error', '{"error":{"code":"ValidationError","errors":[]}}'],
  ['a binding failure', '{"error":{"code":"BindingError","detail":"condition args must be an object"}}'],
  ['an unsupported result', '{"error":{"code":"Unsupported","path":["enabled"],"feature":"template syntax"}}'],
  ['an incomplete validation', '{"error":{"code":"IncompleteValidation","errors":[{"path":["or"],"message":"not a valid option","code":"extra_keys_not_allowed"}],"unsupported":{"path":["and",0],"feature":"numeric_state condition outside draft validation"}}}'],
] as const)('the shared reply binder refuses %s', (_name, raw) => {
  const call: Call = { ...identity(scriptNode, 304), kind: 'call', op, args: { schema: 'script', input: [] } };
  expect(() => bindRustReply(rustLine(raw), requestId, call)).toThrow();
});

test('a genuine condition result cannot be copied from a different Rust request', () => {
  const call: Call = { ...identity(scriptNode, 304), kind: 'call', op, args: JSON.parse(scriptArgs) };
  expect(() => bindRustReply(rustLine(scriptResult, runId), requestId, call)).toThrow(/request identity/i);
});

const actionArgs = templateArgs.replace('"schema":"condition"', '"schema":"condition_action"');
const templateValue = '[{"condition":"template","value_template":"{{ 1 }}"}]';
const listArgs = `{"schema":"conditions","input":${templateValue}}`;
const marker = '{"path":[0,"value_template"],"source":"{{ 1 }}"}';
const success = (value: string, templates = '') => `{"ok":{"value":${value},"templates":[${templates}]}}`;

function compareAtBoundary(line: string, stock: string, shown: string, raw: string) {
  verifyOrderedConditionCalls(
    [traceLine(line.replaceAll(runId, stockId), stock)],
    [traceLine(line, shown)],
    [{ requestLine: line, replyLine: replyLine(parsedCall(line), raw) }],
  );
}

test.each([
  ['condition', callLine(templateArgs, identity(templateNode, 363)), templateResult],
  ['condition_action', callLine(actionArgs, identity(templateNode, 363)), templateResult],
  ['conditions', callLine(listArgs, identity(templateNode, 363)), success(templateValue, marker)],
  ['script with signed zero in opaque data', callLine(scriptArgs), scriptResult],
] as const)('the binder, reader and saved comparison accept %s without rewriting result bytes', (_name, line, raw) => {
  const bound = bindRustReply(rustLine(raw), requestId, parsedCall(line));
  expect(bound).toBe(replyLine(parsedCall(line), raw));
  expect(readConditionRecord(bound).kind).toBe('reply');
  expect(readConditionRecord(traceLine(line, raw)).kind).toBe('trace');
  compareAtBoundary(line, raw, raw, raw);
});

const listSchemas = ['conditions', 'script'] as const;

test.each(listSchemas)('%s keeps arbitrary values inside an opaque object member', schema => {
  // Extend the captured custom condition with values that are forbidden only as immediate list members.
  const value = draft.replace('"opaque":{', '"opaque":{"items":[null,[],false,20.0,"text",{}],');
  const args = `{ "schema": "${schema}", "input": ${value} }`;
  const line = callLine(args);
  const call = parsedCall(line);
  const raw = success(value);
  expect(rustRequest(call, requestId)).toBe(`{"request_id":"${requestId}","op":"${op}","args":${args}}`);
  const bound = bindRustReply(rustLine(raw), requestId, call);
  expect(bound).toBe(replyLine(call, raw));
  expect(readConditionRecord(bound).kind).toBe('reply');
  expect(readConditionRecord(traceLine(line, raw)).kind).toBe('trace');
  compareAtBoundary(line, raw, raw, raw);
});

test.each(listSchemas)('%s rejects nonobject immediate list members at every result consumer', schema => {
  const line = callLine(`{"schema":"${schema}","input":${templateValue}}`);
  const call = parsedCall(line);
  const accepted = ['null', '[]', '"text"', 'false', '20.0'].flatMap(member => {
    // A valid first member catches first-element-only checks. Matching bad results
    // in all three saved lanes make equality alone insufficient to reject them.
    const raw = success(`${templateValue.slice(0, -1)},${member}]`, marker);
    const consumers = {
      binder: () => bindRustReply(rustLine(raw), requestId, call),
      reply: () => readConditionRecord(replyLine(call, raw)),
      trace: () => readConditionRecord(traceLine(line, raw)),
      comparison: () => compareAtBoundary(line, raw, raw, raw),
    };
    return Object.entries(consumers).flatMap(([name, read]) => {
      try { read(); return [`${name}: ${member}`]; } catch { return []; }
    });
  });
  expect(accepted).toEqual([]);
});

const wrongShape = [
  ['null inside a condition success', templateArgs, success('null')],
  ['a list for condition', templateArgs, success(templateValue, marker)],
  ['a list for condition_action', actionArgs, success(templateValue, marker)],
  ['an object for conditions', listArgs, templateResult],
  ['an object for script', scriptArgs, templateResult],
] as const;

test.each(wrongShape)('paired wire and saved records refuse %s', (_name, args, raw) => {
  const line = callLine(args);
  expect(() => bindRustReply(rustLine(raw), requestId, parsedCall(line))).toThrow();
  expect(() => readConditionRecord(traceLine(line, raw))).toThrow();
  expect(() => compareAtBoundary(line, raw, raw, raw)).toThrow();
});

const diagnostic = '{"path":["or",0,"value_template"],"message":"invalid template","code":null}';
const validation = (errors: string) => `{"error":{"code":"ValidationError","errors":[${errors}]}}`;

test.each([
  ['a marker with an empty path', listArgs, success(templateValue, marker.replace('[0,"value_template"]', '[]'))],
  ['a marker at an absent key', listArgs, success(templateValue, marker.replace('value_template', 'missing'))],
  ['a marker with a different source', listArgs, success(templateValue, marker.replace('{{ 1 }}', '{{ 2 }}'))],
  ['a marker with a non-string source', listArgs, success(templateValue, marker.replace('"{{ 1 }}"', '1'))],
  ['a duplicate marker location', listArgs, success(templateValue, `${marker},${marker}`)],
  ['negative floating zero in a marker path', listArgs, success(templateValue, marker.replace('[0,', '[-0.0,'))],
  ['positive floating zero in a marker path', listArgs, success(templateValue, marker.replace('[0,', '[0.0,'))],
  ['negative floating zero in a diagnostic path', invalidArgs, validation(diagnostic.replace(',0,', ',-0.0,'))],
  ['a duplicate diagnostic', invalidArgs, validation(`${diagnostic},{"code":null,"message":"invalid template","path":["or",0,"value_template"]}`)],
  ['a diagnostic with no message text', invalidArgs, validation(diagnostic.replace('invalid template', ''))],
] as const)('the condition result contract rejects %s at every wire and saved entry', (_name, args, raw) => {
  const line = callLine(args);
  const call = parsedCall(line);
  // Keep the assertions independent so a binder failure cannot mask another accepting consumer.
  const results = [
    () => bindRustReply(rustLine(raw), requestId, call),
    () => readConditionRecord(replyLine(call, raw)),
    () => readConditionRecord(traceLine(line, raw)),
    () => compareAtBoundary(line, raw, raw, raw),
  ].map(check => {
    try { check(); return 'accepted'; } catch { return 'rejected'; }
  });
  expect(results).toEqual(['rejected', 'rejected', 'rejected', 'rejected']);
});

test.each(['stock', 'presented', 'raw'] as const)('saved comparison checks the result shape in the %s lane', lane => {
  const line = callLine(templateArgs, identity(templateNode, 363));
  const result = (name: string) => name === lane ? success('null') : templateResult;
  expect(() => compareAtBoundary(line, result('stock'), result('presented'), result('raw')))
    .toThrow(/condition success/i);
});
