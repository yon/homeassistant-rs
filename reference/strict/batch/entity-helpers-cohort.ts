import type { CohortCase } from './cohort';
import { conditionsCohort, conditionsTarget } from './conditions-cohort';

// Exact #158 node ID suffixes from the pinned stock inventory.
const nodeIds = (suffixes: readonly string[]) => new Set(suffixes.map(id => `${conditionsTarget}::${id}`));
const direct = nodeIds([
  'test_entity_id',
  'test_entity_ids[entity_ids]',
  'test_entity_ids[entity_ids_or_uuids]',
  'test_entity_ids_or_uuids',
  'test_entity_domain',
  'test_entity_ids_non_iterable[bool-entity_ids]',
  'test_entity_ids_non_iterable[bool-entity_ids_or_uuids]',
  'test_entity_ids_non_iterable[bool-comp_entity_ids]',
  'test_entity_ids_non_iterable[bool-comp_entity_ids_or_uuids]',
  'test_entity_ids_non_iterable[bool-entity_domain]',
  'test_entity_ids_non_iterable[bool-entities_domain]',
  'test_entity_ids_non_iterable[int-entity_ids]',
  'test_entity_ids_non_iterable[int-entity_ids_or_uuids]',
  'test_entity_ids_non_iterable[int-comp_entity_ids]',
  'test_entity_ids_non_iterable[int-comp_entity_ids_or_uuids]',
  'test_entity_ids_non_iterable[int-entity_domain]',
  'test_entity_ids_non_iterable[int-entities_domain]',
  'test_entity_ids_non_iterable[float-entity_ids]',
  'test_entity_ids_non_iterable[float-entity_ids_or_uuids]',
  'test_entity_ids_non_iterable[float-comp_entity_ids]',
  'test_entity_ids_non_iterable[float-comp_entity_ids_or_uuids]',
  'test_entity_ids_non_iterable[float-entity_domain]',
  'test_entity_ids_non_iterable[float-entities_domain]',
  'test_entities_domain',
  'test_comp_entity_ids',
  'test_comp_entity_ids_valid[all-comp_entity_ids]',
  'test_comp_entity_ids_valid[all-comp_entity_ids_or_uuids]',
  'test_comp_entity_ids_valid[all_upper-comp_entity_ids]',
  'test_comp_entity_ids_valid[all_upper-comp_entity_ids_or_uuids]',
  'test_comp_entity_ids_valid[none-comp_entity_ids]',
  'test_comp_entity_ids_valid[none-comp_entity_ids_or_uuids]',
  'test_comp_entity_ids_valid[none_mixed_case-comp_entity_ids]',
  'test_comp_entity_ids_valid[none_mixed_case-comp_entity_ids_or_uuids]',
  'test_comp_entity_ids_valid[none_value-comp_entity_ids]',
  'test_comp_entity_ids_valid[none_value-comp_entity_ids_or_uuids]',
  'test_comp_entity_ids_valid[empty_list-comp_entity_ids]',
  'test_comp_entity_ids_valid[empty_list-comp_entity_ids_or_uuids]',
  'test_comp_entity_ids_valid[string-comp_entity_ids]',
  'test_comp_entity_ids_valid[string-comp_entity_ids_or_uuids]',
  'test_comp_entity_ids_valid[string_upper-comp_entity_ids]',
  'test_comp_entity_ids_valid[string_upper-comp_entity_ids_or_uuids]',
  'test_comp_entity_ids_valid[comma_string-comp_entity_ids]',
  'test_comp_entity_ids_valid[comma_string-comp_entity_ids_or_uuids]',
  'test_comp_entity_ids_valid[list-comp_entity_ids]',
  'test_comp_entity_ids_valid[list-comp_entity_ids_or_uuids]',
  'test_comp_entity_ids_invalid_message[comp_entity_ids-string]',
  'test_comp_entity_ids_invalid_message[comp_entity_ids-list]',
  'test_comp_entity_ids_invalid_message[comp_entity_ids-all_in_list]',
  'test_comp_entity_ids_invalid_message[comp_entity_ids-int]',
  'test_comp_entity_ids_invalid_message[comp_entity_ids_or_uuids-string]',
  'test_comp_entity_ids_invalid_message[comp_entity_ids_or_uuids-list]',
  'test_comp_entity_ids_invalid_message[comp_entity_ids_or_uuids-int]',
]);
const deferred = nodeIds([
  'test_comp_entity_ids_invalid_message[entity_service_schema-string]',
  'test_comp_entity_ids_invalid_message[entity_service_schema-list]',
  'test_comp_entity_ids_invalid_message[script_schema-target]',
]);

// Reuse the collection order without carrying over the condition credits.
export const entityHelpersCohort: readonly Readonly<CohortCase>[] = conditionsCohort.map(({ nodeId }) => ({
  nodeId, credit: direct.has(nodeId) ? 'behavior' : deferred.has(nodeId) ? 'deferred' : 'outside',
}));
