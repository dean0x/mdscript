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
 * `bodyBytesLeft` body bytes left in the state, and give the new state.
 */
export type RoundFunction = (
  requests: readonly NetRequest[],
  state: FetchStateJson,
  bodyBytesLeft: number,
  deadline: number,
) => Promise<FetchStateJson>;

/** The send of one request of a round, with the body cap `bodyCap`, before `deadline`. */
export type SendFunction = (request: NetRequest, bodyCap: number, deadline: number) => Promise<FetchResponseJson>;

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

/**
 * The round of the JS sender: groups of `maxParallelSends` requests, each group sent
 * with `Promise.all` and added to the state in request order before the next group
 * starts. Each send of a group reads at most its share of the body bytes left:
 * `min(maxResponseBytes, floor(left / group size))`. A body past a share below the cap
 * of one response would take the compile past its body total, so the round fails with
 * the body total error, as the Rust round driver does.
 */
export function groupRound(send: SendFunction, limits: NetLimits<WasmLimitName>): RoundFunction {
  return async (requests, state, bodyBytesLeft, deadline) => {
    const responses: Record<string, FetchResponseJson> = { ...state.responses };
    let left = bodyBytesLeft;
    for (let start = 0; start < requests.length; start += limits.maxParallelSends) {
      const group = requests.slice(start, start + limits.maxParallelSends);
      const share = Math.min(limits.maxResponseBytes, Math.floor(left / group.length));
      const answers = await Promise.all(group.map((request) => send(request, share, deadline)));
      for (const [index, request] of group.entries()) {
        const answer = answers[index] as FetchResponseJson;
        if (share < limits.maxResponseBytes && 'failed' in answer && answer.failed === 'body-too-large') {
          throw bodiesExceeded(limits.maxResponseBodyBytesPerCompile);
        }
        responses[request.id] = answer;
        if ('body' in answer) left -= base64Bytes(answer.body);
      }
    }
    return { responses };
  };
}
