import { expect, test } from 'bun:test';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { schedule } from './schedule';
import { buildImage, probe } from './container';

test('the unprivileged watch user can load the real stock checker', () => {
  const image = buildImage();
  const output = execFileSync('docker', ['run', '--rm', '--network=none', '--entrypoint', 'bun', image,
    '-e', 'import { runStockCases } from "/checker/check.ts"; console.log(typeof runStockCases)'],
    {encoding:'utf8', timeout:30_000});
  expect(output.trim()).toBe('function');
}, 600_000);

test('two busy nights cover dev, the newest release and different older releases', () => {
  const tags = Array.from({ length: 31 }, (_, i) => `2027.1.${i}`);
  const completed = new Set<string>();
  for (const day of [20_000, 20_001]) {
    const queue = schedule(tags, 'dev', day * 86_400_000);
    expect(queue.toSorted()).toEqual([...tags, 'dev'].sort());
    let minutes = 5; // baseline
    const nightly = [];
    for (const ref of queue) {
      if (minutes >= 155) break;
      nightly.push(ref);
      completed.add(ref);
      minutes += 5;
    }
    expect(nightly).toContain('dev');
    expect(nightly).toContain('2027.1.30');
  }
  expect(completed.size).toBe(32);
  expect(schedule([], 'dev', 0)).toEqual(['dev']);
  expect(schedule(['next'], 'dev', 0).sort()).toEqual(['dev', 'next']);
});

test('successive checks cannot share scratch files or write the checker or earlier locks', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'watch-fixture-'));
  try {
    const lock = join(dir, 'saved.lock');
    await Bun.write(join(dir, 'check.ts'), `
      import { accessSync, constants, existsSync } from 'node:fs';
      const writable = (path: string) => {
        try { accessSync(path, constants.W_OK); return true; } catch { return false; }
      };
      const observation = { prior: existsSync('/tmp/marker'), checker: writable(import.meta.path),
        saved: existsSync(${JSON.stringify(lock)}) };
      await Bun.write('/tmp/marker', 'present');
      const lockSha256 = new Bun.CryptoHasher('sha256').update(Bun.argv[3]).digest('hex');
      await Bun.write('reference-candidate.json', JSON.stringify({ observation, lockSha256 }));
      await Bun.write('reference-candidate.lock', Bun.argv[3].startsWith('3') ? 'wrong' : Bun.argv[3]);
    `);
    for (const file of ['manifest.json', 'requirements.lock', 'strict/properties.ts']) await Bun.write(join(dir, file), '{}');
    const image = buildImage(dir);
    for (const commit of ['1'.repeat(40), '2'.repeat(40)]) {
      const output = probe(image, commit, 30_000);
      expect(output.result.observation).toEqual({ prior: false, checker: false, saved: false });
      expect(output.lock).toBe(commit);
      if (commit.startsWith('1')) await Bun.write(lock, output.lock);
    }
    expect(() => probe(image, '3'.repeat(40), 30_000)).toThrow('digest');
    expect(await Bun.file(lock).text()).toBe('1'.repeat(40));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}, 180_000);
