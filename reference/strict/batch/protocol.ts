import { strict as assert } from 'node:assert';
import type { Call, Observation, Reply, Result, Trace } from './evidence';
import { finiteWireNumber, parseExactJson, stringifyExactJson, wireInteger } from './exact-json';
import { type Suite, suiteInfo } from './suites';
import { templateArguments, templateSuccess } from './template-wire';
import { unitSystemArgs, unitSystemResult } from './unit-system-wire';

export type RecordValue = Record<string, unknown>;
type BatchMessage = Call | Observation | Reply;
type WireSuite = Suite | 'conditions';
type ConditionPath = (number | string)[];
type ConditionResult =
  | { ok: { value: unknown; templates: { path: ConditionPath; source: string }[] } }
  | { error: { code: 'ValidationError'; errors: { path: ConditionPath; message: string; code: string | null }[] } };
type ConditionArgs = ReturnType<typeof conditionArguments>;
type ConditionInvocation = Readonly<{ op: typeof conditionOperation; phase: 'call'; args: ConditionArgs }>;
type ConditionMessage =
  | (Omit<Extract<Call, { case_id: string }>, keyof ConditionInvocation> & ConditionInvocation)
  | (Omit<Trace, 'result' | keyof ConditionInvocation> & ConditionInvocation & { result: ConditionResult })
  | (Omit<Reply, 'result' | 'case_id'> & { case_id: string; result: ConditionResult })
  | Exclude<Observation, Trace>;

export const conditionOperation = 'condition.normalize';
// Only the validated call from the wire reader can carry the original argument bytes.
const conditionSources = new WeakMap<Call, string>();

export const phases = ['setup', 'call', 'teardown'] as const;
export const operations = ['units.convert', 'units.ratio', 'units.factory', 'units.allow_none'] as const;
export const finite = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value);

const decimal = (value: unknown): value is string =>
  typeof value === 'string' && /^-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?$/u.test(value) && Number.isFinite(Number(value));

function scalingArguments(op: unknown, args: RecordValue) {
  const count = op === 'scaling.states' || op === 'scaling.int_states';
  assert(count || op === 'scaling.scale' || op === 'scaling.scale_to_int', 'Unknown operation for scaling batch');
  shape(args, count ? 'source' : 'source target value', 'scaling arguments');
  for (const range of count ? [args.source] : [args.source, args.target]) {
    assert(Array.isArray(range) && range.length === 2 && range.every(decimal), 'Invalid scaling range');
  }
  if (!count) assert(decimal(args.value), 'Invalid scaling input number');
}

function scalingSuccess(value: unknown) {
  const number = object(value, 'scaling numeric result');
  shape(number, 'kind value', 'scaling numeric result');
  const { kind, value: text } = number;
  if (kind === 'float') assert(decimal(text), 'Invalid scaling numeric result');
  else {
    assert(kind === 'int' && typeof text === 'string' && /^(?:0|-?[1-9][0-9]{0,18})$/u.test(text), 'Invalid scaling numeric result');
    const integer = BigInt(text);
    assert(integer >= -(1n << 63n) && integer < (1n << 63n), 'Invalid scaling numeric result');
  }
}

export function object(value: unknown, label: string): RecordValue {
  assert(value !== null && typeof value === 'object' && !Array.isArray(value), `Invalid ${label}`);
  return value as RecordValue;
}

export function shape(value: RecordValue, fields: string, label: string) {
  assert.deepEqual(Object.keys(value).sort(), fields.split(' ').sort(), `Invalid ${label} fields`);
}

function text(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0;
}

function strings(value: unknown): value is string[] {
  return Array.isArray(value) && value.every(item => typeof item === 'string');
}

export function uuid(value: string) {
  assert.match(value, /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/, 'Invalid run id');
}

export function conditionScope({ v, run_id, case_id, seq }: RecordValue) {
  assert.equal(v, 1, 'Unexpected condition evidence version');
  assert(typeof run_id === 'string', 'Missing condition run id');
  uuid(run_id);
  assert(typeof case_id === 'string' && case_id.startsWith(`${run_id}:`), 'Wrong condition case identity');
  const index = case_id.slice(run_id.length + 1);
  assert(/^[1-9][0-9]*$/u.test(index), 'Invalid condition case index');
  assert(typeof seq === 'number' && Number.isSafeInteger(seq) && seq > 0, 'Invalid condition sequence');
  return { run_id, case_id, index, seq };
}

export function conditionArguments(args: RecordValue) {
  shape(args, 'schema input', 'condition arguments');
  const { schema, input } = args;
  assert(schema === 'condition' || schema === 'conditions' || schema === 'condition_action' || schema === 'script',
    'Unknown condition schema');
  return { schema, input } as const;
}

function freezeConditionInput(input: unknown): void {
  if (input === null || typeof input !== 'object') return;
  for (const child of Object.values(input)) freezeConditionInput(child);
  Object.freeze(input);
}

function conditionPath(path: unknown): ConditionPath {
  assert(Array.isArray(path) && path.every(part => typeof part === 'string' ||
    (typeof part === 'number' && Number.isSafeInteger(part) && part >= 0 && !Object.is(part, -0))),
  'Invalid condition path');
  return path;
}

function conditionObject(value: unknown): value is RecordValue {
  return value !== null && typeof value === 'object' && !Array.isArray(value) && !finiteWireNumber(value);
}

function conditionChild(value: unknown, part: string | number): unknown {
  if (Array.isArray(value)) {
    assert(typeof part === 'number' && part < value.length && Object.hasOwn(value, part),
      'Invalid condition template array index');
    return value[part];
  }
  assert(conditionObject(value) && typeof part === 'string' && Object.hasOwn(value, part),
    'Invalid condition template member');
  return value[part];
}

export function conditionResult(value: unknown, schema?: ConditionArgs['schema']): ConditionResult {
  const result = object(value, 'condition result');
  if (Object.hasOwn(result, 'ok')) {
    shape(result, 'ok', 'condition result');
    const success = object(result.ok, 'condition success');
    shape(success, 'value templates', 'condition success');
    const expectsList = schema === 'conditions' || schema === 'script';
    const validValue = Array.isArray(success.value)
      ? (schema === undefined || expectsList) && success.value.every(conditionObject)
      : !expectsList && conditionObject(success.value);
    assert(validValue, 'Invalid condition success value for schema');
    assert(Array.isArray(success.templates), 'Invalid condition templates');
    const paths = new Set<string>();
    for (const item of success.templates) {
      const template = object(item, 'condition template');
      shape(template, 'path source', 'condition template');
      const path = conditionPath(template.path);
      const key = JSON.stringify(path);
      assert(path.length > 0 && !paths.has(key), 'Empty or duplicate condition template path');
      paths.add(key);
      assert(typeof template.source === 'string', 'Invalid condition template source');
      assert.equal(path.reduce<unknown>(conditionChild, success.value), template.source,
        'Condition template source does not match value');
    }
  } else {
    shape(result, 'error', 'condition result');
    const error = object(result.error, 'condition error');
    shape(error, 'code errors', 'condition error');
    assert.equal(error.code, 'ValidationError', 'Unexpected condition error code');
    assert(Array.isArray(error.errors) && error.errors.length > 0, 'Missing condition diagnostics');
    const diagnostics = new Set<string>();
    for (const item of error.errors) {
      const diagnostic = object(item, 'condition diagnostic');
      shape(diagnostic, 'path message code', 'condition diagnostic');
      const path = conditionPath(diagnostic.path);
      const { message, code } = diagnostic;
      assert(text(message) && (code === null || typeof code === 'string'),
        'Invalid condition diagnostic');
      const key = JSON.stringify([path, message, code]);
      assert(!diagnostics.has(key), 'Duplicate condition diagnostic');
      diagnostics.add(key);
    }
  }
  return result as ConditionResult;
}

function identity(value: RecordValue) {
  assert(text(value.case_id) && text(value.node_id), 'Missing case or node identity');
}

function invocation(value: RecordValue, checkedUnitInput: boolean, suite: WireSuite) {
  identity(value);
  assert(finite(value.seq) && Number.isSafeInteger(value.seq) && value.seq > 0, 'Invalid case sequence');
  assert(phases.some(phase => phase === value.phase), 'Invalid invocation phase');
  const args = object(value.args, 'arguments');
  if (suite === 'conditions') {
    assert(value.op === conditionOperation && value.phase === 'call', 'Unexpected condition invocation');
    conditionScope(value);
    const { schema } = conditionArguments(args);
    if (value.kind === 'trace') conditionResult(value.result, schema);
    return;
  }
  if (suite === 'template') {
    assert(value.op === 'template.validate', 'Unexpected operation for template batch');
    templateArguments(args);
    return;
  }
  if (suite === 'scaling') {
    scalingArguments(value.op, args);
    return;
  }
  if (suite === 'unit-system') {
    unitSystemArgs(value.op, args);
    return;
  }
  assert(operations.some(op => op === value.op), 'Unknown operation for unit batch');
  shape(args, value.op === 'units.ratio' ? 'converter from to' : 'converter from to value', 'arguments');
  assert(text(args.converter), 'Invalid converter');
  for (const label of [args.from, args.to]) assert(label === null || typeof label === 'string', 'Invalid unit input');
  if (value.op !== 'units.ratio') {
    assert(args.value === null || typeof args.value === 'string' || finiteWireNumber(args.value) || wireInteger(args.value) ||
      (checkedUnitInput && typeof args.value === 'bigint'), 'Invalid reading input');
  }
}

export function result(value: unknown, catalog = false, suite: Suite = 'units', op?: unknown): Result {
  const parsed = object(value, 'result');
  if (Object.hasOwn(parsed, 'ok')) {
    shape(parsed, 'ok', 'result');
    if (suite === 'unit-system') {
      unitSystemResult(parsed, catalog ? 'unit_system.catalog' : op);
    } else if (catalog) {
      const contents = object(parsed.ok, 'catalog');
      shape(contents, 'converters enums', 'catalog');
      const enums = object(contents.enums, 'enums');
      const converters = object(contents.converters, 'converters');
      for (const members of Object.values(enums)) assert(strings(Object.values(object(members, 'enum members'))), 'Invalid enum value');
      for (const item of Object.values(converters)) {
        const converter = object(item, 'converter');
        shape(converter, 'valid_units', 'converter');
        assert(Array.isArray(converter.valid_units) && converter.valid_units.every(unit => unit === null || typeof unit === 'string'),
          'Invalid catalog unit');
      }
    } else if (suite === 'template') {
      templateSuccess(parsed.ok);
    } else if (suite === 'scaling') {
      scalingSuccess(parsed.ok);
    } else if (parsed.ok !== null && !finiteWireNumber(parsed.ok) && !wireInteger(parsed.ok)) {
      assert(typeof parsed.ok === 'object', 'Invalid numeric result type or unsupported integer result');
      const marker = object(parsed.ok, 'nonfinite marker');
      shape(marker, '$float', 'nonfinite marker');
      assert(['NaN', 'Infinity', '-Infinity'].some(name => name === marker.$float), 'Invalid nonfinite marker');
    }
  } else {
    assert(!catalog, 'Missing successful catalog reply');
    shape(parsed, 'error', 'result');
    const error = object(parsed.error, 'error result');
    shape(error, 'code detail', 'error result');
    assert(text(error.code) && typeof error.detail === 'string', 'Invalid typed error');
    if (suite === 'unit-system') unitSystemResult(parsed, op);
    return { error: { code: error.code, detail: error.detail } };
  }
  return { ok: parsed.ok };
}

export function readMessage(line: string, runId: string): Call | Observation | Reply {
  return checkMessage(parseExactJson(line), runId);
}

// Wider integers may travel only in a validated conversion's reading input.
// The endpoint decides whether that input can be used by the prepared plan.
export function readUnitMessage(line: string, runId: string): Call | Observation | Reply {
  return checkUnitMessage(parseExactJson(line, 'lossless'), runId);
}

export function checkUnitMessage(message: unknown, runId: string): Call | Observation | Reply {
  return checkMessage(message, runId, true);
}

function parseUniqueJson(
  source: string, integers: 'wire' | 'lossless' = 'wire', sourceKeys?: Set<string>[], capture?: { args?: string },
): unknown {
  const value = parseExactJson(source, integers);
  // Syntax is already checked. In valid JSON, only an object key is followed
  // by a colon. Consume whole strings so punctuation inside them is ignored.
  const objects: Set<string>[] = [];
  let argsStart: number | undefined;
  for (const match of source.matchAll(/("(?:[^"\\]|\\.)*")([ \t\r\n]*:)?|[{}]/gu)) {
    const [token, quoted, colon] = match;
    if (token === '{') {
      const keys = new Set<string>();
      objects.push(keys);
      sourceKeys?.push(keys);
    } else if (token === '}') {
      if (capture && argsStart !== undefined && objects.length === 2) {
        capture.args = source.slice(argsStart, match.index + 1);
        argsStart = undefined;
      }
      objects.pop();
    } else if (colon) {
      const keys = objects.at(-1);
      assert(keys, 'Missing JSON object for key');
      const key: string = JSON.parse(quoted);
      assert(!keys.has(key), `Duplicate JSON key ${JSON.stringify(key)}`);
      keys.add(key);
      // Syntax and key identity are already checked; copy the complete top-level
      // args object when its closing brace is reached, without reserializing it.
      if (capture && objects.length === 1 && key === 'args') {
        let start = match.index + token.length;
        while (/[ \t\r\n]/u.test(source.charAt(start))) start += 1;
        if (source[start] === '{') argsStart = start;
      }
    }
  }
  return value;
}

function jsonKeyOrder(value: unknown, sourceKeys: readonly Set<string>[]) {
  const orders = new WeakMap<object, readonly string[]>();
  let index = 0;
  function visit(item: unknown, record: (object: RecordValue) => readonly string[]) {
    if (Array.isArray(item)) {
      for (const child of item) visit(child, record);
    } else if (item !== null && typeof item === 'object' && !finiteWireNumber(item)) {
      const entry = object(item, 'ordered JSON object');
      for (const name of record(entry)) visit(entry[name], record);
    }
  }
  // Visit keys in source order, including numeric names that Object.keys would reorder.
  visit(value, (entry) => {
    const keys = [...sourceKeys[index++]];
    orders.set(entry, keys);
    return keys;
  });
  assert.equal(index, sourceKeys.length, 'Incomplete ordered JSON');
  return (part: unknown) => {
    const keys: (readonly string[])[] = [];
    visit(part, (entry) => {
      const order = orders.get(entry);
      assert(order, 'Missing source key order');
      keys.push(order);
      return order;
    });
    return keys;
  };
}

export function readOrderedJson(source: string) {
  const sourceKeys: Set<string>[] = [];
  const value = parseUniqueJson(source, 'lossless', sourceKeys);
  return { value, keyOrder: jsonKeyOrder(value, sourceKeys) };
}

function readConditionMessage(line: string, runId: string, sourceKeys?: Set<string>[]) {
  const capture: { args?: string } = {};
  const message = checkMessage(parseUniqueJson(line, 'lossless', sourceKeys, capture), runId, false, 'conditions');
  if (message.kind === 'call') {
    assert(capture.args !== undefined, 'Missing source condition arguments');
    freezeConditionInput(message.args);
    Object.freeze(message);
    conditionSources.set(message, capture.args);
  }
  return message;
}

export function readOrderedConditionMessage(line: string, runId: string) {
  const sourceKeys: Set<string>[] = [];
  const value = readConditionMessage(line, runId, sourceKeys);
  return { value, keyOrder: jsonKeyOrder(value, sourceKeys) };
}

export function readBatchMessage(line: string, runId: string, suite: 'conditions'): ConditionMessage;
export function readBatchMessage(line: string, runId: string, suite: Suite): BatchMessage;
export function readBatchMessage(line: string, runId: string, suite: WireSuite): BatchMessage | ConditionMessage {
  if (suite === 'conditions') return readConditionMessage(line, runId);
  if (suite === 'units') return readUnitMessage(line, runId);
  // The household shape permits wide integers only in readings. Replies
  // without an op are checked again against their paired request.
  const integers = suite === 'unit-system' ? 'lossless' : 'wire';
  return checkMessage(parseUniqueJson(line, integers), runId, false, suite);
}

export function checkBatchMessage(message: unknown, runId: string, suite: Suite): Call | Observation | Reply {
  return checkMessage(message, runId, suite === 'units', suite);
}

function checkMessage(message: unknown, runId: string, checkedUnitInput: boolean, suite: 'conditions'): ConditionMessage;
function checkMessage(message: unknown, runId: string, checkedUnitInput?: boolean, suite?: Suite): BatchMessage;
function checkMessage(message: unknown, runId: string, checkedUnitInput = false, suite: WireSuite = 'units'): BatchMessage | ConditionMessage {
  const value = object(message, 'wire message');
  assert(value.v === 1, 'Unexpected batch wire version');
  assert.equal(value.run_id, runId, 'Foreign run id');
  switch (value.kind) {
    case 'call':
    case 'trace': {
      const isTrace = value.kind === 'trace';
      shape(value, `v run_id kind case_id node_id seq phase op args${isTrace ? ' result' : ''}`, 'invocation');
      if (!isTrace && (value.op === 'units.catalog' || value.op === 'unit_system.catalog')) {
        assert(suiteInfo(suite).catalog === value.op, `Unexpected catalog request for ${suite} batch`);
        assert(value.case_id === null && value.node_id === null && value.seq === 0 && value.phase === 'collection',
          'Invalid catalog request');
        assert.deepEqual(value.args, {}, 'Invalid catalog arguments');
      } else {
        invocation(value, checkedUnitInput, suite);
        if (isTrace && suite !== 'conditions') result(value.result, false, suite, value.op);
      }
      break;
    }
    case 'reply':
      shape(value, 'v run_id kind case_id seq result', 'reply');
      assert(value.case_id === null || text(value.case_id), 'Invalid reply case identity');
      assert(suiteInfo(suite).catalog !== null || value.case_id !== null, `Unexpected catalog reply for ${suite} batch`);
      assert(finite(value.seq) && Number.isSafeInteger(value.seq) && value.seq >= 0, 'Invalid reply sequence');
      if (suite === 'conditions') {
        conditionScope(value);
        conditionResult(value.result);
      } else result(value.result, value.case_id === null, suite);
      break;
    case 'inventory':
      shape(value, 'v run_id kind cases', 'inventory');
      assert(Array.isArray(value.cases), 'Invalid inventory');
      for (const item of value.cases) {
        const test = object(item, 'inventory case');
        shape(test, 'case_id node_id', 'inventory case');
        identity(test);
      }
      break;
    case 'phase': {
      shape(value, `v run_id kind case_id node_id phase outcome xfail${Object.hasOwn(value, 'failure') ? ' failure' : ''}`, 'phase');
      identity(value);
      assert(phases.some(phase => phase === value.phase), 'Invalid reported phase');
      assert(['passed', 'failed', 'skipped'].some(outcome => outcome === value.outcome), 'Invalid phase outcome');
      assert(typeof value.xfail === 'boolean', 'Invalid xfail flag');
      if (Object.hasOwn(value, 'failure')) {
        const failure = object(value.failure, 'failure location');
        shape(failure, 'type path line', 'failure location');
        assert(text(failure.type) && text(failure.path) && finite(failure.line) && Number.isSafeInteger(failure.line) && failure.line > 0,
          'Invalid failure location');
      }
      break;
    }
    case 'end':
      shape(value, 'v run_id kind status imports errors', 'end');
      assert(finite(value.status) && Number.isSafeInteger(value.status) && value.status >= 0, 'Invalid end status');
      assert(strings(value.imports) && strings(value.errors), 'Invalid end diagnostics');
      break;
    default:
      throw new Error('Unexpected batch wire record');
  }
  // All fields have been checked for the selected wire tag.
  return value as BatchMessage | ConditionMessage;
}

export function matchingReply(call: Pick<Call, 'case_id' | 'seq'>, reply: Pick<Reply, 'case_id' | 'seq'>) {
  assert.equal(reply.case_id, call.case_id, 'Wrong reply case identity');
  assert.equal(reply.seq, call.seq, 'Wrong reply sequence');
}

export function rustRequest(call: Call, requestId: string): string {
  const { op, args } = call;
  if (op === conditionOperation) {
    const rawArgs = conditionSources.get(call);
    assert(rawArgs !== undefined, 'Missing source condition arguments');
    return `${JSON.stringify({ request_id: requestId, op }).slice(0, -1)},"args":${rawArgs}}`;
  }
  const wideFields = op.startsWith('units.') || op === 'unit_system.reading' ? new Map([[args, 'value' as const]]) : undefined;
  return stringifyExactJson({ request_id: requestId, op, args }, wideFields);
}

export function bindRustReply(line: string, requestId: string, call: Call): string {
  // The endpoint writes a fixed header followed by one JSON value. Parse that
  // value on its own to reject trailing fields and keep its original bytes.
  const header = /^\{"request_id":"([0-9a-f-]+)","result":/u.exec(line);
  assert(header && line.endsWith('}'), 'Invalid Rust reply fields');
  assert.equal(header[1], requestId, 'Wrong Rust reply request identity');
  const rawResult = line.slice(header[0].length, -1);
  if (call.op === conditionOperation) {
    const { schema } = conditionArguments(call.args);
    conditionResult(parseUniqueJson(rawResult, 'lossless'), schema);
  }
  else if (call.op === 'template.validate') result(parseUniqueJson(rawResult), false, 'template');
  else if (call.op.startsWith('scaling.')) result(parseUniqueJson(rawResult), false, 'scaling');
  else if (call.op.startsWith('unit_system.')) {
    const integers = call.op === 'unit_system.reading' ? 'lossless' : 'wire';
    result(parseUniqueJson(rawResult, integers), call.op === 'unit_system.catalog', 'unit-system', call.op);
  }
  else result(parseExactJson(rawResult), call.op === 'units.catalog');
  const { v, run_id, case_id, seq } = call;
  return `${JSON.stringify({ v, run_id, kind: 'reply', case_id, seq }).slice(0, -1)},"result":${rawResult}}`;
}
