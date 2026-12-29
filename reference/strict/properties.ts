export const propertyFaults = {
  domain: 'broken_domain',
  objectId: 'broken_object_id',
  fallbackName: 'broken fallback name',
  friendlyName: 'broken friendly name',
} as const;
export type PropertyFault = keyof typeof propertyFaults;

// Unchanged functions in HA 2026.12.4 tests/test_core.py:1586-1610.
// The assertions supply literal expectations, including the local `name` string.
function property(test: string, line: number, field: 'domain'|'object_id'|'name', entity: string,
  expected: string, fault: PropertyFault, attributes: Record<string,string> = {}) {
  return {id:`tests/test_core.py::test_state_${test}`, line, operation:`State.${field}`,
    request:[field, entity, 'world', attributes], expected, fault};
}

export const properties = [
  property('domain', 1589, 'domain', 'some_domain.hello', 'some_domain', 'domain'),
  property('object_id', 1595, 'object_id', 'domain.hello', 'hello', 'objectId'),
  property('name_if_no_friendly_name_attr', 1601, 'name', 'domain.hello_world', 'hello world', 'fallbackName'),
  property('name_if_friendly_name_attr', 1610, 'name', 'domain.hello_world', 'Some Unique Name', 'friendlyName',
    {friendly_name:'Some Unique Name'}),
];
