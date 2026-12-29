import { expect, test } from 'bun:test';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { runCase, runStockCases, verifyReport } from './check';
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

const propertyIds = [
  'tests/test_core.py::test_state_domain',
  'tests/test_core.py::test_state_object_id',
  'tests/test_core.py::test_state_name_if_no_friendly_name_attr',
  'tests/test_core.py::test_state_name_if_friendly_name_attr',
];

function stockReports(seen: string[], skip?: string) {
  return (...args: string[]) => {
    const node = args.at(-1)!;
    seen.push(node);
    const xml = args.find(arg => arg.startsWith('--junitxml='))!.slice('--junitxml='.length);
    writeFileSync(xml, report.replace('test_state_as_dict', node.split('::')[1]));
    // A missing call must invalidate even an apparently passing XML report.
    writeFileSync(`${xml}.calls.json`, JSON.stringify(node === skip ? [] : [[node, 'passed', false]]));
    return '';
  };
}

test('stable runs the dictionary and reports all four State property passes in order', () => {
  inScratch(dir => {
    const seen: string[] = [];
    const result = runStockCases(stockReports(seen), dir);
    expect(result).toEqual({ test: pin.test, properties: propertyIds });
    expect(seen).toEqual([pin.test, ...propertyIds]);
  });
});

test('stable rejects a missing property call even after the other cases pass', () => {
  inScratch(dir => {
    expect(() => runStockCases(stockReports([], propertyIds.at(-1)), dir)).toThrow(/ordinary pytest pass/);
  });
});

test('release candidates run and report only the dictionary case', () => {
  inScratch(dir => {
    const seen: string[] = [];
    expect(runStockCases(stockReports(seen), dir, pin.commit)).toEqual({ test: pin.test });
    expect(seen).toEqual([pin.test]);
  });
});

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
