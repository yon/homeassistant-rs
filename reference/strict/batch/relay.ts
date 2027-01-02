import { strict as assert } from 'node:assert';
import { randomUUID } from 'node:crypto';
import type { Exchange, Observation, StrictRun } from './evidence';
import { bindRustReply, readBatchMessage, rustRequest } from './protocol';
import { type Suite, selectExecutableSuite, suiteInfo } from './suites';

export type RelayPlan = Pick<StrictRun, 'runId' | 'revision' | 'pythonImage' | 'rustImage' | 'rustInstance'> & { timeoutMs: number; suite?: Suite };
export type Lane = {
  lines: AsyncIterable<string>;
  write: (line: string) => Promise<void>;
  closeInput: () => void;
  stop: () => Promise<void>;
  exited: Promise<number>;
};
export type Launch = (role: 'pytest' | 'rust', image: string) => Lane;

// Recorded exchanges can survive for diagnosis. Only the resolved, complete
// run can be passed to evidence verification; rejection yields no candidate.
export async function relayStrictBatch(plan: RelayPlan, launch: Launch, record: (exchange: Exchange) => void): Promise<StrictRun> {
  const suite = selectExecutableSuite(plan.suite ?? 'units');
  assert(Number.isSafeInteger(plan.timeoutMs) && plan.timeoutMs > 0 && plan.timeoutMs <= 600_000, 'Invalid batch deadline');
  const abort = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const deadline = new Promise<never>((_resolve, reject) => {
    timer = setTimeout(() => {
      const error = new Error('Batch deadline exceeded');
      abort.abort(error);
      reject(error);
    }, plan.timeoutMs);
  });
  const lanes: Lane[] = [];
  try {
    const pytest = launch('pytest', plan.pythonImage);
    lanes.push(pytest);
    const rust = launch('rust', plan.rustImage);
    lanes.push(rust);
    return await Promise.race([deadline, drive(suite, plan, pytest, rust, record, abort.signal)]);
  } catch (error) {
    abort.abort(error);
    await Promise.allSettled(lanes.map(async lane => lane.stop()));
    throw error;
  } finally {
    clearTimeout(timer);
  }
}

async function drive(suite: Suite, plan: Omit<RelayPlan, 'suite'>, pytest: Lane, rust: Lane, record: (exchange: Exchange) => void, signal: AbortSignal): Promise<StrictRun> {
  const observations: Observation[] = [];
  const observationLines: string[] = [];
  const exchanges: Exchange[] = [];
  const replies = rust.lines[Symbol.asyncIterator]();
  const { catalog } = suiteInfo(suite);
  let ended = false;
  let bootstrapped = false;
  let inventoried = false;
  for await (const line of pytest.lines) {
    signal.throwIfAborted();
    assert(!ended, 'Output followed the pytest end record');
    const message = readBatchMessage(line, plan.runId, suite);
    assert(message.kind !== 'reply', 'Unexpected reply from pytest');
    if (message.kind === 'call') {
      if (message.op === catalog) {
        assert(!bootstrapped && !inventoried, 'Repeated or late catalog request');
        bootstrapped = true;
      } else {
        assert(inventoried, 'Case request before pytest inventory');
      }
      const requestId = randomUUID();
      await rust.write(rustRequest(message, requestId));
      const response = await replies.next();
      signal.throwIfAborted();
      assert(!response.done, 'Rust EOF: missing requested reply');
      const replyLine = bindRustReply(response.value, requestId, message);
      const captured = { requestLine: line, replyLine };
      record(captured);
      exchanges.push(captured);
      await pytest.write(replyLine);
    } else {
      if (message.kind === 'inventory') {
        assert((catalog === null || bootstrapped) && !inventoried && message.cases.length > 0, 'Unexpected or empty pytest inventory');
        inventoried = true;
      } else if (message.kind === 'end') {
        assert(inventoried, 'Pytest ended before completing setup and inventory');
        ended = true;
        rust.closeInput();
        pytest.closeInput();
      } else {
        assert(inventoried, 'Pytest case evidence before inventory');
      }
      observations.push(message);
      observationLines.push(line);
    }
  }
  assert(ended, 'Pytest EOF: missing terminal end record');
  assert((await replies.next()).done, 'Unexpected extra Rust reply');
  const [exitCode, rustExit] = await Promise.all([pytest.exited, rust.exited]);
  assert.equal(rustExit, 0, 'Rust process did not exit successfully');
  const end = observations.at(-1);
  assert(end?.kind === 'end');
  assert.equal(exitCode, end.status, 'Pytest exit status does not match end record');
  const { runId, revision, pythonImage, rustImage, rustInstance } = plan;
  return { runId, revision, pythonImage, rustImage, rustInstance, exitCode, observations,
    observationJsonl: `${observationLines.join('\n')}\n`, exchanges };
}
