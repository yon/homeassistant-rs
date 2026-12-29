import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import pin from '../manifest.json';
import { digest, extract } from './judge';
import { propertyFaults, type PropertyFault } from './properties';

const read = (path: string) => readFileSync(join(import.meta.dir, path), 'utf8');

const mutations = {
  dictionary: ['state.rs', [
    '            "last_reported": isoformat(self.last_reported.unwrap_or(self.last_updated)),',
    '            "last_reported": isoformat(self.last_reported),',
  ], ''],
  domain: ['entity_id.rs', '        &self.domain\n', `        "${propertyFaults.domain}"\n`],
  objectId: ['entity_id.rs', '        &self.object_id\n', `        "${propertyFaults.objectId}"\n`],
  fallbackName: ['state.rs', `Cow::Owned(self.entity_id.object_id().replace('_', " "))`,
    `Cow::Borrowed("${propertyFaults.fallbackName}")`],
  friendlyName: ['state.rs', 'Cow::Borrowed(name)', `Cow::Borrowed("${propertyFaults.friendlyName}")`],
} satisfies Record<'dictionary' | PropertyFault, [string, string | string[], string]>;

function build(dir: string, kind: 'python'|'rust', mutate = false) {
  copyFileSync(join(import.meta.dir, `${kind}.Dockerfile`), join(dir, 'Dockerfile'));
  execFileSync('docker', ['build', ...(mutate ? ['--build-arg', 'MUTANT=1'] : []), '--iidfile', `${dir}.id`, dir], {stdio: 'inherit'});
  const id = readFileSync(`${dir}.id`, 'utf8').trim();
  assert.match(id, /^sha256:[a-f0-9]{64}$/);
  return id;
}

export function pythonImage(dir: string) {
  mkdirSync(dir);
  const lock = read('../requirements.lock');
  assert.equal(digest(lock), pin.lockSha256);
  const packages = lock.split(/\n(?=\S)/).filter(s => /^(pytest|pluggy|iniconfig|packaging|pygments)==/.test(s));
  assert.equal(packages.length, 5);
  writeFileSync(join(dir, 'requirements.txt'), packages.join('\n') + '\n');
  const source = execFileSync('curl', ['-fsSL', '--max-time', '60',
    `https://raw.githubusercontent.com/home-assistant/core/${pin.commit}/tests/test_core.py`], {encoding:'utf8'});
  const test = extract(source);
  writeFileSync(join(dir, 'test_core.py'), test);
  writeFileSync(join(dir, 'binding.py'), read('binding.py'));
  return {image: build(dir, 'python'), test: digest(test), binding: digest(read('binding.py'))};
}

export function checkedAdapter(candidate: string) {
  const adapter = read('../../crates/ha-core/examples/state_dict.rs');
  assert.equal(digest(candidate), digest(adapter), 'Candidate changed the trusted State adapter');
  return adapter;
}

// Read only committed Rust sources. The candidate cannot provide a build script,
// Dockerfile, manifest, test, verdict or dependency resolution.
export function rustImage(dir: string, repo: string, revision: string, fault?: keyof typeof mutations) {
  const git = (...args: string[]) => execFileSync('git', ['-C', repo, ...args], {encoding:'utf8'});
  const root = 'crates/ha-core';
  mkdirSync(dir);
  const workspace = read('../../Cargo.toml').replace(/members = \[[^\]]*\]/, 'members = ["crates/ha-core"]');
  assert.equal(git('show', `${revision}:Cargo.toml`), read('../../Cargo.toml'));
  writeFileSync(join(dir, 'Cargo.toml'), workspace);
  writeFileSync(join(dir, 'Cargo.lock'), read('core.lock'));
  const files = git('ls-tree', '-rz', '--name-only', revision, '--', `${root}/src`, `${root}/examples/state_dict.rs`, `${root}/Cargo.toml`);
  const adapter = 'crates/ha-core/examples/state_dict.rs';
  const trusted = checkedAdapter(git('show', `${revision}:${adapter}`));
  const mutation = fault ? mutations[fault] : undefined;
  let applied = false;
  for (const path of files.split('\0').filter(Boolean)) {
    assert.match(path, /^crates\/ha-core\/(Cargo\.toml|(?:src|examples)\/[\w/]+\.rs)$/);
    let text = path === adapter ? trusted : git('show', `${revision}:${path}`);
    if (path.endsWith('Cargo.toml')) assert.equal(text, read(`../../${path}`));
    if (mutation && path === `${root}/src/${mutation[0]}`) {
      const [, before, after] = mutation;
      if (typeof before === 'string') {
        assert.equal(text.split(before).length, 2, `Update the reviewed mutation: ${before}`);
        text = text.replace(before, after);
      } else {
        const lines = text.split('\n');
        const matches = lines.flatMap((line, i) => before.includes(line) ? [i] : []);
        assert.equal(matches.length, 1, `Update the reviewed mutation: ${before.join(' or ')}`);
        lines.splice(matches[0], 1);
        text = lines.join('\n');
      }
      assert(!applied, 'Repeated mutation target');
      applied = true;
    }
    mkdirSync(join(dir, path, '..'), {recursive:true});
    writeFileSync(join(dir, path), text);
  }
  assert.equal(applied, Boolean(fault), `Missing mutation target: ${fault}`);
  writeFileSync(join(dir,root,'examples/state_property.rs'), read('state_property.rs'));
  return build(dir, 'rust', applied);
}
