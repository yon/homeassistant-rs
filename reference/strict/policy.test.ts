import { afterAll, expect, test } from 'bun:test';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const cwd = mkdtempSync(join(tmpdir(), 'strict-policy-'));
afterAll(() => rmSync(cwd, {recursive: true, force: true}));
const git = (args: string[], input = '') => execFileSync('git', args, {cwd, input, encoding: 'utf8'}).trim();
git(['init', '--bare', '-q']);
const original = git(['hash-object', '-w', '--stdin'], 'original');
const edited = git(['hash-object', '-w', '--stdin'], 'edited');
const implementation = ['crates/ha-core/src/nested/state.rs', 'crates/ha-core/Cargo.toml', 'Cargo.toml'];
const checker = ['reference/strict/policy.sh', '.github/workflows/strict-policy.yml', 'crates/ha-core/examples/state_dict.rs', 'Makefile'];
const unrelated = 'crates/ha-core/README.md';

function tree(changed: string[], removed?: string) {
  git(['read-tree', '--empty']);
  const entries = [...implementation, ...checker, unrelated].filter(path => path !== removed)
    .map(path => `100644 ${changed.includes(path) ? edited : original}\t${path}\n`);
  git(['update-index', '--index-info'], entries.join(''));
  return git(['write-tree']);
}
const base = tree([]);
function check(head: string) {
  return spawnSync('bash', [join(import.meta.dir, 'policy.sh'), base, head], {cwd, encoding: 'utf8'});
}

test('allow unchanged trees, unrelated edits and changes to only one side', () => {
  for (const changes of [[], [unrelated], [...implementation, unrelated], [...checker, unrelated]]) {
    expect(check(tree(changes)).status).toBe(0);
  }
});
for (const source of implementation) {
  for (const guard of checker) {
    test(`reject ${source} with ${guard}`, () => {
      const result = check(tree([source, guard]));
      expect(result.status).toBe(1);
      expect(result.stderr).toContain('separate pull requests');
    });
  }
}
test('deleting the policy or implementation still counts as a change', () => {
  expect(check(tree([implementation[0]], checker[0])).status).toBe(1);
  expect(check(tree([checker[1]], implementation[0])).status).toBe(1);
});
test('unavailable tree data fails closed', () => {
  expect(check('f'.repeat(40)).status).not.toBe(0);
});
