import { expect, test } from 'bun:test';
import { verifyReport } from './check';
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
