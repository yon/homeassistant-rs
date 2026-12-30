import { strict as assert } from 'node:assert';
import { wireInteger } from './exact-json';
import { type RecordValue, object, shape } from './protocol';

const integer = /^(?:0|-?[1-9][0-9]*)$/u;
const decimal = /^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?$/u;
const finiteDecimal = (value: unknown) => typeof value === 'string' && decimal.test(value) && Number.isFinite(Number(value));
const strings = (value: unknown) => Array.isArray(value) && value.every(item => typeof item === 'string');
const nullableText = (value: unknown) => value === null || typeof value === 'string';
const boolean = (value: unknown) => typeof value === 'boolean';

// Check only what was sent. Rust owns the defaults for omitted fields.
function optionalShape(value: RecordValue, required: string, optional: string, label: string) {
  shape(value, [required, ...optional.split(' ').filter(key => Object.hasOwn(value, key))].join(' '), label);
}

function optionalValue(value: RecordValue, key: string, accepts: (field: unknown) => boolean) {
  return !Object.hasOwn(value, key) || accepts(value[key]);
}

function tagged(value: unknown, input: boolean) {
  const tag = object(value, 'template value');
  const { kind, value: payload } = tag;
  shape(tag, kind === 'null' || kind === 'input' ? 'kind' : 'kind value', 'template value');
  switch (kind) {
    case 'null': break;
    case 'input': assert(!input, 'Unexpected template input marker'); break;
    case 'int': assert(typeof payload === 'string' && integer.test(payload), 'Invalid template integer decimal string'); break;
    case 'float':
      assert(finiteDecimal(payload) || payload === 'nan' || payload === 'inf' || payload === '-inf', 'Invalid template float string');
      break;
    case 'bool': assert(typeof payload === 'boolean', 'Invalid template boolean'); break;
    case 'string': assert(typeof payload === 'string', 'Invalid template string'); break;
    case 'enum_member': assert(!input && typeof payload === 'string', 'Invalid template enum member'); break;
    case 'strings': assert(!input && strings(payload), 'Invalid template string list'); break;
    case 'list':
    case 'set':
    case 'dict':
      assert(input && Array.isArray(payload), 'Invalid template input collection');
      for (const item of payload) {
        if (kind === 'dict') {
          assert(Array.isArray(item) && item.length === 2, 'Invalid template dictionary entry');
          inputValue(item[0]);
          inputValue(item[1]);
        } else inputValue(item);
      }
      break;
    default: throw new Error('Unknown template value kind');
  }
}

function inputValue(value: unknown) {
  const input = object(value, 'template input');
  shape(input, Object.hasOwn(input, 'object_id') ? 'display object_id value' : 'display value', 'template input');
  assert(typeof input.display === 'string' && (!Object.hasOwn(input, 'object_id') || typeof input.object_id === 'string'),
    'Invalid template display or object identity');
  tagged(input.value, true);
}

function numericBounds(value: unknown) {
  const bounds = object(value, 'template bounds');
  switch (bounds.kind) {
    case 'unbounded': shape(bounds, 'kind', 'template bounds'); break;
    case 'minimum': shape(bounds, 'kind min', 'template bounds'); break;
    case 'maximum': shape(bounds, 'kind max', 'template bounds'); break;
    case 'inclusive': shape(bounds, 'kind min max', 'template bounds'); break;
    default: throw new Error('Unknown template bounds kind');
  }
  for (const field of ['min', 'max']) {
    if (!Object.hasOwn(bounds, field)) continue;
    const bound = bounds[field];
    if ((Number.isSafeInteger(bound) && !Object.is(bound, -0)) || wireInteger(bound) ||
      (typeof bound === 'string' && integer.test(bound))) continue;
    // Whole JSON floats are boxed by the exact codec, and -0.0 is not integer zero.
    assert(bound !== null && typeof bound === 'object' && !Object.is(bound, -0), 'Template float bound requires a tagged value');
    const tagged = object(bound, 'template float bound');
    shape(tagged, 'float', 'template float bound');
    assert(finiteDecimal(tagged.float), 'Invalid template float bound');
  }
}

function templateTarget(value: unknown) {
  const target = object(value, 'template target');
  assert(target.kind === 'assigned' || target.kind === 'preview', 'Unknown template target kind');
  const field = target.kind === 'assigned' ? 'entity_id' : 'name';
  shape(target, `kind attribute ${field}`, 'template target');
  assert(typeof target.attribute === 'string' && typeof target[field] === 'string', 'Invalid template target value');
}

function templateValidator(value: unknown) {
  const validator = object(value, 'template validator');
  switch (validator.kind) {
    case 'enum':
      optionalShape(validator, 'kind members', 'deprecated on off', 'template enum validator');
      assert(strings(validator.members) && optionalValue(validator, 'deprecated', strings) &&
        optionalValue(validator, 'on', nullableText) && optionalValue(validator, 'off', nullableText),
        'Invalid template enum validator value');
      break;
    case 'boolean':
      optionalShape(validator, 'kind', 'as_true as_false', 'template boolean validator');
      assert(optionalValue(validator, 'as_true', strings) && optionalValue(validator, 'as_false', strings),
        'Invalid template boolean validator value');
      break;
    case 'number':
      optionalShape(validator, 'kind return_type', 'bounds', 'template numeric validator');
      assert(validator.return_type === 'float' || validator.return_type === 'int', 'Invalid template number type');
      if (Object.hasOwn(validator, 'bounds')) numericBounds(validator.bounds);
      break;
    case 'list_of_strings':
      optionalShape(validator, 'kind', 'none_on_empty', 'template list validator');
      assert(optionalValue(validator, 'none_on_empty', boolean), 'Invalid template list validator value');
      break;
    case 'item_in_list':
      optionalShape(validator, 'kind items', 'items_attribute stringify_result', 'template membership validator');
      assert(optionalValue(validator, 'items_attribute', nullableText) && optionalValue(validator, 'stringify_result', boolean),
        'Invalid template membership validator value');
      assert(validator.items === null || Array.isArray(validator.items), 'Invalid template item snapshot');
      if (Array.isArray(validator.items)) validator.items.forEach(inputValue);
      break;
    case 'string':
    case 'url':
      shape(validator, 'kind', 'template validator');
      break;
    default: throw new Error('Unknown template validator kind');
  }
}

export function templateArguments(args: RecordValue) {
  switch (args.op) {
    case 'validate': {
      optionalShape(args, 'op target validator input', 'none_on_unknown_unavailable', 'template validation');
      assert(optionalValue(args, 'none_on_unknown_unavailable', boolean), 'Invalid template absence flag');
      inputValue(args.input);
      templateTarget(args.target);
      templateValidator(args.validator);
      break;
    }
    case 'identifier': {
      const section = Object.hasOwn(args, 'section_unique_id');
      shape(args, `op kind platform config${section ? ' section_unique_id' : ''}`, 'template identifier');
      assert(args.kind === 'display' || args.kind === 'repair', 'Invalid template identifier kind');
      assert(typeof args.platform === 'string' && (!section || args.section_unique_id === null || typeof args.section_unique_id === 'string'), 'Invalid template identifier input');
      const config = object(args.config, 'template entity config');
      assert(Object.keys(config).every(key => ['template_name', 'default_entity_id', 'unique_id'].includes(key)),
        'Invalid template entity config fields');
      assert(Object.values(config).every(field => field === null || typeof field === 'string'), 'Invalid template entity config');
      break;
    }
    default: throw new Error('Unknown template request kind');
  }
}

export function templateSuccess(value: unknown) {
  const outcome = object(value, 'template outcome');
  shape(outcome, 'result diagnostic', 'template outcome');
  assert(outcome.diagnostic === null || typeof outcome.diagnostic === 'string', 'Invalid template diagnostic');
  tagged(outcome.result, false);
}
