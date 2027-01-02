import { expect, spyOn, test } from 'bun:test';
import * as childProcess from 'node:child_process';
import * as fs from 'node:fs';
import { launchContainers } from './container';
import { buildPytest, buildRust } from './images';
import type { RelayPlan } from './relay';
import { captureStock } from './stock';
import type { Suite } from './suites';

function relayPlan(suite: Suite): RelayPlan {
  return {
    suite, runId: 'guard-test', rustInstance: 'guard-test',
    revision: 'unused-revision', pythonImage: 'unused-pytest', rustImage: 'unused-rust', timeoutMs: 1000,
  };
}

const entryPoints = [
  ['stock capture', (suite: Suite) => captureStock('unused-scratch', 'unused-stock', 'guard-test', suite)],
  ['Python staging', (suite: Suite) => buildPytest('unused-stage', 'unused-stock', suite)],
  ['Rust staging', (suite: Suite) => buildRust('unused-stage', 'unused-candidate', 'unused-revision', suite)],
  ['container launcher creation', (suite: Suite) => launchContainers(relayPlan(suite))],
] as const;

function observeWithoutEffects<T>(run: () => T) {
  const effects: string[] = [];
  const forbid = (name: string) => () => {
    effects.push(name);
    throw new Error(`Unexpected ${name} before suite rejection`);
  };
  // An exact rejection alone would pass if a helper tried I/O and then
  // caught the failure. Also record the attempt, without touching any inputs.
  const spies = [
    spyOn(fs, 'realpathSync').mockImplementation(Object.assign(
      forbid('path resolution'), { native: forbid('native path resolution') },
    )),
    spyOn(fs, 'readFileSync').mockImplementation(forbid('file read')),
    spyOn(fs, 'mkdirSync').mockImplementation(forbid('directory creation')),
    spyOn(fs, 'writeFileSync').mockImplementation(forbid('file write')),
    spyOn(fs, 'copyFileSync').mockImplementation(forbid('file copy')),
    spyOn(childProcess, 'execFileSync').mockImplementation(forbid('command execution')),
    spyOn(childProcess, 'spawn').mockImplementation(forbid('process start')),
    spyOn(childProcess, 'spawnSync').mockImplementation(forbid('synchronous process start')),
  ];
  try {
    return { effects, result: run(), error: undefined };
  } catch (error) {
    return { effects, result: undefined, error };
  } finally {
    for (const spy of spies) spy.mockRestore();
  }
}

function expectRefusal(run: () => unknown, message: string) {
  const { effects, result, error } = observeWithoutEffects(run);
  expect({ effects, result, error }).toEqual({
    effects: [], result: undefined, error: expect.objectContaining({ message }),
  });
}

for (const [name, call] of entryPoints) {
  test.each(['conditions-typo', 'constructor'] as const)(`${name} rejects %s before doing any work`, (suite) => {
    // JavaScript callers can supply an unsupported name, even an inherited key.
    expectRefusal(() => call(suite as Suite), 'Unknown batch suite');
  });
}

test.each(['units', 'template', 'scaling', 'unit-system', 'conditions'] as const)('%s can create an isolated container launcher without starting it', (suite) => {
  const { effects, result, error } = observeWithoutEffects(() => launchContainers(relayPlan(suite)));
  expect({ effects, launcher: typeof result, error }).toEqual({ effects: [], launcher: 'function', error: undefined });
});

test.each([
  ['caught-core', /name = "homeassistant\.config"/u],
  ['caught-binding', /homeassistant\.helpers\.config_validation[\s\S]*\bCONDITIONS_SCHEMA\b/u],
] as const)('the isolated condition launcher selects its %s pytest probe', (control, probe) => {
  const started = new Error('Captured container command');
  const spawn = spyOn(childProcess, 'spawn').mockImplementation(() => { throw started; });
  try {
    expect(() => launchContainers(relayPlan('conditions'), control)('pytest', 'unused-pytest')).toThrow(started);
    expect(spawn).toHaveBeenCalledTimes(1);
    const [command, args] = spawn.mock.calls[0];
    expect(command).toBe('docker');
    expect(args).toEqual(expect.arrayContaining(['--network=none', '--read-only', '--entrypoint', '/env/bin/python',
      'unused-pytest', 'tests/helpers/test_config_validation.py', expect.stringMatching(probe)]));
  } finally {
    spawn.mockRestore();
  }
});
