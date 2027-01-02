import { expect, test } from 'bun:test';
import type { Call } from './evidence';
import { bindRustReply, readBatchMessage, rustRequest } from './protocol';
import { selectSuite } from './suites';

const runId = '00000000-0000-4000-8000-000000000001';
const requestId = '00000000-0000-4000-8000-000000000002';
const op = 'condition.normalize';
const node = 'tests/helpers/test_config_validation.py::test_condition_shorthand';
const scriptNode = `${node}[action_custom_condition_with_or]`;
const templateNode = `${node}_same_as_long_form[and-children-condition]`;
const invalidNode = `${node}_invalid_same_as_long_form[or-invalid_children-condition]`;

// The approved script call carries custom condition data unchanged. Add an opaque
// field to that captured input to expose JS index ordering, number rounding and
// a quoted "args" decoy. The wide integer is the first one JS cannot represent.
const draft = String.raw`[{"condition":"light.is_on","or":[{"condition":"state","entity_id":"light.a","state":"on"}],"opaque":{"2":{"z":20.0,"a":9007199254740993},"1":"escaped \"args\": }"}}]`;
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

function readConditionRecord(line: string): ReturnType<typeof readBatchMessage> {
  // Exercise the relay's wire reader without selecting or launching an executable suite.
  return Reflect.apply(readBatchMessage, undefined, [line, runId, selectSuite('conditions')]);
}

function rustLine(result: string, id = requestId) {
  return `{"request_id":"${id}","result":${result}}`;
}

function replyLine(call: Call, result: string) {
  const { v, run_id, case_id, seq } = call;
  return `${JSON.stringify({ v, run_id, kind: 'reply', case_id, seq }).slice(0, -1)},"result":${result}}`;
}

test('the Rust request keeps opaque condition arguments byte for byte and omits pytest identity', () => {
  const call = readConditionRecord(callLine(scriptArgs));
  if (call.kind !== 'call') throw new Error('Expected a condition call');
  expect(rustRequest(call, requestId)).toBe(`{"request_id":"${requestId}","op":"${op}","args":${scriptArgs}}`);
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
