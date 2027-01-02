import { strict as assert } from 'node:assert';
import { conditionsCohort, conditionsTarget } from './conditions-cohort';
import { entityHelpersCohort } from './entity-helpers-cohort';

const configValidationTestDigest = 'e8cebb6a3656c41a3dee9239581f2fc866b1abe0641cc39f91f867482407059a';

const suites = {
  units: {
    status: 'executable',
    target: 'tests/util/test_unit_conversion.py',
    testDigest: '0b87360d1615392e3a5acf018fb8553651df8c3a0e63df1cde34b5846a19177d',
    cases: 256, metadata: 31, calls: 2590, coreProbe: 'homeassistant.core', catalog: 'units.catalog',
  },
  template: {
    status: 'executable',
    target: 'tests/components/template/test_validators.py',
    testDigest: 'c67a1050b00b6091ea19e5732d32c8ab1d80b7dc01a22c9b14ab4d8a89eebaf8',
    // The template binding provides an annotation-only homeassistant.core module.
    cases: 879, metadata: 0, calls: 881, coreProbe: 'homeassistant.config', catalog: null,
  },
  'unit-system': {
    status: 'executable',
    target: 'tests/util/test_unit_system.py',
    testDigest: '71ad46755342801a1938df13b6eb50d656c0a73d0921406a31add2039fe1442c',
    cases: 211, metadata: 23, calls: 427, coreProbe: 'homeassistant.config', catalog: 'unit_system.catalog',
  },
  scaling: {
    status: 'executable',
    target: 'tests/util/test_scaling.py',
    testDigest: '9dcce215b15992bd8db450112d0f02413eeb092d30d520b4e70c2f55f881f742',
    cases: 60, metadata: 0, calls: 87, coreProbe: 'homeassistant.core', catalog: null,
  },
  conditions: {
    status: 'executable',
    target: conditionsTarget,
    testDigest: configValidationTestDigest,
    cases: conditionsCohort.length, metadata: 0, calls: 303, coreProbe: 'homeassistant.config', catalog: null, cohort: conditionsCohort,
  },
  'entity-helpers': {
    status: 'registered-disabled',
    target: conditionsTarget,
    testDigest: configValidationTestDigest,
    cases: entityHelpersCohort.length, metadata: 0, catalog: null, cohort: entityHelpersCohort,
  },
} as const;

type RegisteredSuite = keyof typeof suites;
export type Suite = {
  [Name in RegisteredSuite]: typeof suites[Name]['status'] extends 'executable' ? Name : never;
}[RegisteredSuite];

function isRegisteredSuite(suite: string): suite is RegisteredSuite {
  return Object.hasOwn(suites, suite);
}

export function selectSuite<Name>(suite: Name): Name & RegisteredSuite {
  assert(typeof suite === 'string', 'Invalid batch suite: expected a string');
  assert(isRegisteredSuite(suite), 'Unknown batch suite');
  return suite;
}

export function suiteInfo<Name extends RegisteredSuite>(suite: Name): typeof suites[Name] {
  return suites[selectSuite(suite)];
}

function isExecutableSuite(suite: RegisteredSuite): suite is Suite {
  return suiteInfo(suite).status === 'executable';
}

export function selectExecutableSuite(suite: string): Suite {
  const name = selectSuite(suite);
  assert(isExecutableSuite(name), `Batch suite ${name} is registered but not yet enabled`);
  return name;
}
