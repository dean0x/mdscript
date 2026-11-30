/**
 * The round driver of `compileAsync` and of `compileFile` with a network option: one
 * loop for both backends.
 *
 * Each round runs one step compile with every response so far. A `need` step gives
 * the requests to send; the round sends them and adds each response to the state; a
 * `done` step ends the loop. At most `maxRequestsPerCompile + 1` rounds run, and one
 * deadline of `compileDeadlineMs` binds the network work from the first send. The
 * limits come from the `netLimits()` of the backend.
 *
 * The driver makes the run key of the compile and gives it only to the step compile
 * of the backend: no message, request, result or state holds it.
 *
 * In a network session, each round of effect requests goes through the effect record
 * of the session ({@link recordRound}), as the Rust round driver does in a repeated
 * build.
 */
import type { CompileResult, FetchResponseJson, FetchStateJson, NetRequest, StepResult } from '../types.js';
import type { DriverLimitName, NetLimits, WasmLimitName } from '../backend/contract.js';
import { makeShapeError } from '../backend/contract.js';
import { now } from './transport.js';

/** The start state of a step compile: no response. */
export const START_STATE: FetchStateJson = Object.freeze({ responses: Object.freeze({}) });

/** One step compile of a compile, with its run key, for the fetch state `state`. */
export type StepFunction = (state: FetchStateJson) => StepResult;

/**
 * One round: send `requests` before `deadline` ({@link now} time), with
 * `bodyBytesLeft` body bytes left in the state, and give the new state. If given,
 * `noteUnsent` receives each request that did not start a send, even on a round error.
 */
export type RoundFunction = (
  requests: readonly NetRequest[],
  state: FetchStateJson,
  bodyBytesLeft: number,
  deadline: number,
  noteUnsent?: (request: NetRequest) => void,
) => Promise<FetchStateJson>;

/** Send one request. Call `onSend` when its first write starts. */
type SendFunction = (
  request: NetRequest,
  bodyCap: number,
  deadline: number,
  onSend?: () => void,
) => Promise<FetchResponseJson>;

/** An error of the core form: `code` and `message`, with no help. */
function coreError(code: string, message: string): Error & { code: string } {
  return Object.assign(new Error(message), { code });
}

/** The error of a round that can not end: the internal error of the core. */
function internalError(): Error & { code: string } {
  return coreError('mds::internal', 'internal compiler error');
}

/** The body total error of the core, as the Rust round driver gives it. */
function bodiesExceeded(total: number): Error & { code: string } {
  return coreError('mds::resource_limit', `resource limit exceeded: response bodies exceed ${total} bytes per compile`);
}

/**
 * A new run key: 32 random bytes as 64 lower-case hex digits. A loop driver makes one
 * for each call and keeps it for every step of that call.
 */
export function makeRunKey(): string {
  // With no random source there is no run key: no request is made.
  const crypto: Crypto | undefined = globalThis.crypto;
  if (crypto === undefined || typeof crypto.getRandomValues !== 'function') throw internalError();
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
}

/**
 * The step result of `raw`, a step value that has the `step` shape: a frozen copy with
 * each request of a need step read by `request`.
 */
export function stepResult(raw: unknown, request: (raw: unknown) => NetRequest): StepResult {
  const step = raw as Readonly<Record<string, unknown>>;
  if (step['kind'] === 'done') {
    return Object.freeze({ kind: 'done', result: step['result'] as CompileResult });
  }
  return Object.freeze({
    kind: 'need',
    requests: Object.freeze((step['requests'] as readonly unknown[]).map(request)),
    bodyBytesLeft: step['bodyBytesLeft'] as number,
  });
}

/** The fetch state that a backend round gave: an object with a `responses` object. */
export function roundState(raw: unknown): FetchStateJson {
  const responses: unknown = (raw as { responses?: unknown } | null)?.responses;
  if (responses === null || typeof responses !== 'object' || Array.isArray(responses)) {
    throw makeShapeError('step', 'a round must give a state with a "responses" object');
  }
  return raw as FetchStateJson;
}

/**
 * Run step compiles to the end, with `round` for each need step. Gives the compile
 * result of the done step.
 *
 * Rejects with the error of a step or a round, and with `mds::internal` when a step
 * needs nothing and is not done, or when the compile needs more rounds than the core
 * allows.
 */
export async function drive(
  step: StepFunction,
  round: RoundFunction,
  limits: NetLimits<DriverLimitName>,
): Promise<CompileResult> {
  let state = START_STATE;
  let deadline: number | undefined;
  for (let rounds = 0; rounds <= limits.maxRequestsPerCompile; rounds++) {
    const result = step(state);
    if (result.kind === 'done') return result.result;
    // A round that needs nothing and is not done can not end.
    if (result.requests.length === 0) throw internalError();
    deadline ??= now() + limits.compileDeadlineMs;
    state = await round(result.requests, state, result.bodyBytesLeft, deadline);
  }
  // The core needs at most one round per request of a compile and one more.
  throw internalError();
}

/** The raw byte count of base64 text with padding. */
function base64Bytes(text: string): number {
  let padding = 0;
  if (text.endsWith('==')) padding = 2;
  else if (text.endsWith('=')) padding = 1;
  return (text.length / 4) * 3 - padding;
}

/** The raw body bytes of `answer`: zero for a failed send. */
function answerBytes(answer: FetchResponseJson): number {
  return 'body' in answer ? base64Bytes(answer.body) : 0;
}

/** The methods that need no method grant. A request of each other method is an effect request. */
const READ_METHODS: ReadonlySet<string> = new Set(['GET', 'HEAD']);

/** The code and message of an error that a round of effect requests ended with. */
interface RecordedError {
  readonly code: string;
  readonly message: string;
}

/** The recorded outcome of one effect send: its answer, a failure too, or the error of its round. */
type EffectOutcome = { readonly answer: FetchResponseJson } | { readonly error: RecordedError };

/**
 * The effect requests that one network session sent: the outcome of each send by
 * request ID, and the raw body bytes of the recorded answers. The bounds come from
 * `netLimits`: `maxEffectSendsPerSession` outcomes and `maxEffectRecordBytes` bytes.
 * The rounds of effect requests of a session run one at a time
 * ({@link EffectRecord.exclusive}), so two compiles of one session can not send one
 * request twice.
 */
export class EffectRecord {
  readonly #outcomes = new Map<string, EffectOutcome>();
  #bytes = 0;
  #tail: Promise<void> = Promise.resolve();

  /** The count of recorded outcomes. */
  get size(): number {
    return this.#outcomes.size;
  }

  /** The body bytes that the record can still take, with the bound `limit`. */
  bytesLeft(limit: number): number {
    return Math.max(0, limit - this.#bytes);
  }

  /** The recorded outcome of the request `id`, if any. */
  outcome(id: string): EffectOutcome | undefined {
    return this.#outcomes.get(id);
  }

  /** Record `outcome` as the outcome of the send of `id`. */
  add(id: string, outcome: EffectOutcome): void {
    if ('answer' in outcome) this.#bytes += answerBytes(outcome.answer);
    this.#outcomes.set(id, outcome);
  }

  /** Run `task` after each task that an earlier call gave, whatever its result. */
  exclusive<T>(task: () => Promise<T>): Promise<T> {
    const run = this.#tail.then(task);
    this.#tail = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }
}

/** The code and message of `err`, or the internal error for a value that is not a core error. */
function recordedError(err: unknown): RecordedError {
  const { code, message } = (typeof err === 'object' && err !== null ? err : {}) as { code?: unknown; message?: unknown };
  if (typeof code === 'string' && typeof message === 'string') return { code, message };
  const internal = internalError();
  return { code: internal.code, message: internal.message };
}

/**
 * The round of a network session: `round` with the effect record `record`, as the Rust
 * round driver runs a repeated build.
 *
 * A round with no effect request goes to `round`. The core gives the effect requests of
 * a level in a round of their own, so a round with an effect request and another
 * request fails with `mds::internal`. In a round of effect requests, a request that the
 * record holds gets its recorded outcome with no send: an answer, or the error of its
 * round again. The count of `maxEffectSendsPerSession` binds before any send. Keep an
 * outcome only if the request may have reached the server. If the round fails, keep
 * its error for those requests. An answer past the record byte bound keeps the error
 * of that bound, not the body.
 */
export function recordRound(round: RoundFunction, record: EffectRecord, limits: NetLimits<DriverLimitName>): RoundFunction {
  return async (requests, state, bodyBytesLeft, deadline) => {
    const effects = requests.filter((request) => !READ_METHODS.has(request.method)).length;
    if (effects === 0) return round(requests, state, bodyBytesLeft, deadline);
    if (effects !== requests.length) throw internalError();
    return record.exclusive(() => effectRound(round, record, limits, requests, state, bodyBytesLeft, deadline));
  };
}

/** One round of effect requests through the effect record: see {@link recordRound}. */
async function effectRound(
  round: RoundFunction,
  record: EffectRecord,
  limits: NetLimits<DriverLimitName>,
  requests: readonly NetRequest[],
  state: FetchStateJson,
  bodyBytesLeft: number,
  deadline: number,
): Promise<FetchStateJson> {
  const responses: Record<string, FetchResponseJson> = { ...state.responses };
  const fresh: NetRequest[] = [];
  let left = bodyBytesLeft;
  for (const request of requests) {
    const outcome = record.outcome(request.id);
    if (outcome === undefined) {
      fresh.push(request);
    } else if ('error' in outcome) {
      throw coreError(outcome.error.code, outcome.error.message);
    } else {
      responses[request.id] = outcome.answer;
      left -= answerBytes(outcome.answer);
    }
  }
  const replayed: FetchStateJson = { responses };
  // Past the body total, the next step refuses the state with the body total error of
  // the core, so no new request is sent.
  if (fresh.length === 0 || left < 0) return replayed;
  if (record.size + fresh.length > limits.maxEffectSendsPerSession) {
    throw coreError(
      'mds::resource_limit',
      `resource limit exceeded: a session sends at most ${limits.maxEffectSendsPerSession} effect requests`,
    );
  }
  if (deadline <= now()) {
    for (const request of fresh) responses[request.id] = { failed: 'timeout' };
    return replayed;
  }
  const unsent = new Set<NetRequest>();
  let sent: FetchStateJson;
  try {
    sent = await round(fresh, replayed, left, deadline, (request) => unsent.add(request));
  } catch (err) {
    const error = recordedError(err);
    for (const request of fresh) {
      if (!unsent.has(request)) record.add(request.id, { error });
    }
    throw err;
  }
  let failure: RecordedError | undefined;
  for (const request of fresh) {
    const answer = sent.responses[request.id];
    let outcome: EffectOutcome;
    if (answer === undefined) {
      outcome = { error: recordedError(internalError()) };
    } else if (answerBytes(answer) > record.bytesLeft(limits.maxEffectRecordBytes)) {
      const message = `resource limit exceeded: a session records at most ${limits.maxEffectRecordBytes} bytes of effect answers`;
      outcome = { error: { code: 'mds::resource_limit', message } };
    } else {
      outcome = { answer };
    }
    if (!unsent.has(request)) record.add(request.id, outcome);
    if ('error' in outcome) failure ??= outcome.error;
  }
  if (failure !== undefined) throw coreError(failure.code, failure.message);
  return sent;
}

/**
 * The round of the JS sender: groups of `maxParallelSends` requests, each group sent
 * in parallel. Wait for each group to settle before the next group or a round error.
 * Each send of a group reads at most its share of the body bytes left:
 * `min(maxResponseBytes, floor(left / group size))`. A body past a share below the cap
 * of one response would take the compile past its body total, so the round fails with
 * the body total error, as the Rust round driver does.
 */
export function groupRound(send: SendFunction, limits: NetLimits<WasmLimitName>): RoundFunction {
  return async (requests, state, bodyBytesLeft, deadline, noteUnsent) => {
    const responses: Record<string, FetchResponseJson> = { ...state.responses };
    const started = noteUnsent === undefined ? undefined : new Set<NetRequest>();
    let left = bodyBytesLeft;
    try {
      for (let start = 0; start < requests.length; start += limits.maxParallelSends) {
        if (deadline <= now()) {
          for (const request of requests.slice(start)) responses[request.id] = { failed: 'timeout' };
          break;
        }
        const group = requests.slice(start, start + limits.maxParallelSends);
        const share = Math.min(limits.maxResponseBytes, Math.floor(left / group.length));
        const answers = await Promise.allSettled(group.map(async (request) =>
          send(request, share, deadline, started === undefined ? undefined : () => started.add(request)),
        ));
        for (const [index, entry] of answers.entries()) {
          if (entry.status === 'rejected') throw entry.reason;
          const answer = entry.value;
          if (share < limits.maxResponseBytes && 'failed' in answer && answer.failed === 'body-too-large') {
            throw bodiesExceeded(limits.maxResponseBodyBytesPerCompile);
          }
          const request = group[index] as NetRequest;
          responses[request.id] = answer;
          if ('body' in answer) left -= base64Bytes(answer.body);
        }
      }
      return { responses };
    } finally {
      if (noteUnsent !== undefined && started !== undefined) {
        for (const request of requests) {
          if (!started.has(request)) noteUnsent(request);
        }
      }
    }
  };
}
