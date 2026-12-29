import { expect, test } from 'bun:test';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { runCase, verifyReport } from './check';
import pin from './manifest.json';

// pytest exits successfully for skips. Verify case identity as well as counts.
const report = `<testsuites><testsuite errors="0" failures="0" skipped="0" tests="1">
<testcase classname="tests.test_core" name="test_state_as_dict" time="0.064" />
</testsuite></testsuites>`;

test('accept exactly the required upstream assertion', () => {
  verifyReport(report, pin.test);
});

for (const [reason, xml] of Object.entries({
  outsideSuite: report.replace('</testsuites>', '<testcase name="extra" /></testsuites>'),
  suiteError: report.replace('</testsuite>', '<error /></testsuite>'),
  truncated: report.slice(0, -10),
  commentedOut: '<!--' + report + '-->',
  misleadingAttribute: report.replace(' name="test_state_as_dict"', ' name="wrong" other=\' name="test_state_as_dict"\''),
  hiddenSkip: report.replace('/>', '><skipped /></testcase>'),
  empty: '<testsuites/>',
  skipped: report.replace('skipped="0"', 'skipped="1"'),
  failed: report.replace('failures="0"', 'failures="1"'),
  wrongCase: report.replace('test_state_as_dict', 'test_state_as_dict_json'),
  wrongModule: report.replace('tests.test_core', 'tests.test_other'),
  unexpectedCase: report.replace('</testsuite>', '<testcase name="extra" /></testsuite>'),
})) {
  test(`reject ${reason}`, () => expect(() => verifyReport(xml, pin.test)).toThrow());
}

function inScratch(check: (dir: string) => void) {
  const dir = mkdtempSync(join(tmpdir(), 'reference-test-'));
  try {
    check(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test('a failed prerequisite invalidates the previous stable result', () => {
  inScratch(dir => {
    const previous = join(dir, 'reference-result.json');
    writeFileSync(previous, '{"outcome":"passed"}');
    writeFileSync(join(dir, 'bun'), '#!/bin/sh\necho "$1" > invoked\nexit 1\n', { mode: 0o700 });
    const make = Bun.spawnSync(['make', '-f', join(import.meta.dir, '../Makefile'), 'reference-check'], {
      cwd: dir, env: { PATH: `${dir}:/usr/bin:/bin` },
    });
    expect(make.exitCode).not.toBe(0);
    expect(readFileSync(join(dir, 'invoked'), 'utf8').trim()).toBe('test');
    expect(existsSync(previous)).toBe(false);
  });
});

test('only an ordinary pytest pass qualifies, even when XPASS exits successfully', () => {
  inScratch(dir => {
    const pytest = readFileSync(join(import.meta.dir, 'requirements.lock'), 'utf8').match(/^pytest==\S+/m)?.[0];
    if (!pytest) throw Error('Missing locked pytest');
    const stock = (...args: string[]) => execFileSync('uv', [
      '--no-config', 'run', '--no-project', '--isolated', '--python', pin.python, '--with', pytest,
      'python', '-s', '-B', ...args,
    ], { cwd: dir, encoding: 'utf8', stdio: 'pipe' });
    const run = (marker: string) => {
      writeFileSync(join(dir, 'test_sample.py'), `import pytest\n${marker}\ndef test_sample():\n    assert True\n`);
      runCase(stock, join(dir, 'result.xml'), 'test_sample.py::test_sample');
    };
    run('');
    expect(() => run('@pytest.mark.xfail(strict=False)')).toThrow(/XPASS/);
  });
}, 60_000);
