import { strict as assert } from 'node:assert';
import { finiteWireNumber } from './exact-json';
import { type RecordValue, object, shape } from './protocol';

const builtin = (value: unknown) => value === 'metric' || value === 'us_customary';
const label = (value: unknown) => value === null || typeof value === 'string';
const reading = (value: unknown) => finiteWireNumber(value) || typeof value === 'bigint' || typeof value === 'boolean';
const fields = 'accumulated_precipitation area length mass pressure temperature volume wind_speed';

function defaults(value: unknown) {
  const parsed = object(value, 'unit system defaults');
  shape(parsed, fields, 'unit system defaults');
  assert(Object.values(parsed).every(value => typeof value === 'string'), 'Invalid default unit label');
}

export function unitSystemArgs(op: unknown, args: RecordValue) {
  switch (op) {
    case 'unit_system.converted_unit':
      shape(args, 'system device_class original_unit', 'target lookup');
      assert(builtin(args.system) && label(args.device_class) && label(args.original_unit), 'Invalid target lookup');
      break;
    case 'unit_system.lookup':
      shape(args, 'key', 'unit system key');
      assert(label(args.key), 'Invalid unit system key');
      break;
    case 'unit_system.construct':
      shape(args, 'defaults', 'custom unit system');
      defaults(args.defaults);
      break;
    case 'unit_system.default':
    case 'unit_system.defaults':
    case 'unit_system.reading':
      shape(args, op === 'unit_system.reading' ? 'system field from value' : op === 'unit_system.default' ? 'system field' : 'system', 'unit system operation');
      assert(builtin(args.system), 'Invalid built-in unit system');
      if (op !== 'unit_system.defaults') assert(fields.split(' ').some(field => args.field === field), 'Invalid unit system field');
      if (op === 'unit_system.reading') {
        assert(typeof args.from === 'string' && (label(args.value) || reading(args.value)),
          'Invalid unit system reading');
      }
      break;
    default:
      throw new Error('Operation does not match the selected batch');
  }
}

export function unitSystemResult(parsed: RecordValue, op: unknown) {
  if (Object.hasOwn(parsed, 'error')) {
    const { code } = object(parsed.error, 'unit system error');
    assert(op === undefined || code === 'BindingError' ||
      ((op === 'unit_system.lookup' || op === 'unit_system.construct') && code === 'ValueError') ||
      (op === 'unit_system.reading' && (code === 'TypeError' || code === 'HomeAssistantError')), 'Wrong unit system error code');
    return;
  }
  const { ok } = parsed;
  switch (op) {
    case 'unit_system.catalog': {
      const catalog = object(ok, 'unit system catalog');
      shape(catalog, 'enums sensor_units', 'unit system catalog');
      for (const members of Object.values(object(catalog.enums, 'unit system enums'))) {
        assert(Object.values(object(members, 'enum members')).every(value => typeof value === 'string'), 'Invalid enum member');
      }
      for (const labels of Object.values(object(catalog.sensor_units, 'sensor unit lists'))) {
        assert(Array.isArray(labels) && labels.every(value => typeof value === 'string') && new Set(labels).size === labels.length,
          'Invalid sensor unit list');
      }
      break;
    }
    case 'unit_system.construct':
    case 'unit_system.defaults':
      defaults(ok);
      break;
    case 'unit_system.lookup':
      assert(builtin(ok), 'Invalid unit system lookup reply');
      break;
    case 'unit_system.default':
      assert(typeof ok === 'string', 'Invalid default unit reply');
      break;
    case 'unit_system.converted_unit':
      assert(label(ok), 'Invalid target lookup reply');
      break;
    case 'unit_system.reading':
      assert(reading(ok), 'Invalid reading reply');
      break;
    default:
      // The relay validates the operation-specific shape once paired with its request.
      if (!label(ok) && !reading(ok)) defaults(ok);
  }
}
