import { strict as assert } from 'node:assert';

const suites = {
  units: {
    target: 'tests/util/test_unit_conversion.py',
    testDigest: '0b87360d1615392e3a5acf018fb8553651df8c3a0e63df1cde34b5846a19177d',
    cases: 256, metadata: 31, calls: 2590, coreProbe: 'homeassistant.core', catalog: 'units.catalog',
  },
  template: {
    target: 'tests/components/template/test_validators.py',
    testDigest: 'c67a1050b00b6091ea19e5732d32c8ab1d80b7dc01a22c9b14ab4d8a89eebaf8',
    // The template binding provides an annotation-only homeassistant.core module.
    cases: 879, metadata: 0, calls: 881, coreProbe: 'homeassistant.config', catalog: null,
  },
  'unit-system': {
    target: 'tests/util/test_unit_system.py',
    testDigest: '71ad46755342801a1938df13b6eb50d656c0a73d0921406a31add2039fe1442c',
    cases: 211, metadata: 23, calls: 427, coreProbe: 'homeassistant.config', catalog: 'unit_system.catalog',
  },
  scaling: {
    target: 'tests/util/test_scaling.py',
    testDigest: '9dcce215b15992bd8db450112d0f02413eeb092d30d520b4e70c2f55f881f742',
    cases: 60, metadata: 0, calls: 87, coreProbe: 'homeassistant.core', catalog: null,
  },
} as const;

export type Suite = keyof typeof suites;

export function selectSuite(suite: string): Suite {
  assert(suite === 'units' || suite === 'template' || suite === 'scaling' || suite === 'unit-system', 'Unknown batch suite');
  return suite;
}

export const suiteInfo = (suite: Suite) => suites[selectSuite(suite)];
