import { strict as assert } from 'node:assert';
import { randomUUID } from 'node:crypto';
import type { Call, Exchange, Observation, StrictRun } from './evidence';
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
type ConditionPlan = RelayPlan & { suite: 'conditions' };
type OtherPlan = RelayPlan & { suite?: Exclude<Suite, 'conditions'> };
type Run<Observed> = Omit<StrictRun, 'observations' | 'observationJsonl'> & {
  observations: readonly Observed[];
  observationJsonl: string;
};
const readCondition = (line: string, runId: string) => readBatchMessage(line, runId, 'conditions');
export type ConditionObservation = Exclude<ReturnType<typeof readCondition>, { kind: 'call' | 'reply' }>;
export type ConditionStrictRun = Run<ConditionObservation>;

// Recorded exchanges can survive for diagnosis. Only the resolved, complete
// run can be passed to evidence verification; rejection yields no candidate.
export function relayStrictBatch(plan: ConditionPlan, launch: Launch, record: (exchange: Exchange) => void): Promise<ConditionStrictRun>;
export function relayStrictBatch(plan: OtherPlan, launch: Launch, record: (exchange: Exchange) => void): Promise<StrictRun>;
export function relayStrictBatch(plan: RelayPlan, launch: Launch, record: (exchange: Exchange) => void): Promise<StrictRun | ConditionStrictRun>;
export async function relayStrictBatch(plan: RelayPlan, launch: Launch, record: (exchange: Exchange) => void): Promise<StrictRun | ConditionStrictRun> {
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
    const drivePlan = { plan, pytest, rust, record, signal: abort.signal, catalog: suiteInfo(suite).catalog };
    const running = suite === 'conditions' ? drive<ConditionObservation>(drivePlan, readCondition)
      : drive<Observation>(drivePlan, (line, runId) => readBatchMessage(line, runId, suite));
    return await Promise.race([deadline, running]);
  } catch (error) {
    abort.abort(error);
    await Promise.allSettled(lanes.map(async lane => lane.stop()));
    throw error;
  } finally {
    clearTimeout(timer);
  }
}

type DrivePlan = { plan: RelayPlan; pytest: Lane; rust: Lane; record: (exchange: Exchange) => void;
  signal: AbortSignal; catalog: ReturnType<typeof suiteInfo>['catalog'] };

async function drive<Observed extends Observation | ConditionObservation>(
  { plan, pytest, rust, record, signal, catalog }: DrivePlan,
  read: (line: string, runId: string) => Observed | Call | { kind: 'reply' },
): Promise<Run<Observed>> {
  const observations: Observed[] = [];
  const observationLines: string[] = [];
  const exchanges: Exchange[] = [];
  const replies = rust.lines[Symbol.asyncIterator]();
  let ended = false;
  let bootstrapped = false;
  let inventoried = false;
  for await (const line of pytest.lines) {
    signal.throwIfAborted();
    assert(!ended, 'Output followed the pytest end record');
    const message = read(line, plan.runId);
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
