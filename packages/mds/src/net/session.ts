/**
 * Network sessions: the run key and the effect record of a repeated build.
 *
 * A session object has no field. Its run key and its record live in a map that only
 * this module reads, so no JSON, inspect or error text of a session can show them. One
 * module holds the map, so a session of one entry serves the other entry too.
 */
import type { NetSession, NetworkOptions, StepNetworkOptions } from '../types.js';
import { invalidOptions } from '../util/options.js';
import { EffectRecord, makeRunKey } from './driver.js';

/** The state of one session: its run key, made at the first network compile, and its record. */
export interface SessionState {
  runKey: string | undefined;
  readonly record: EffectRecord;
}

/** The state of each session that {@link makeNetSession} made. */
const sessions = new WeakMap<object, SessionState>();

/**
 * Make a network session for the compiles of one repeated build, such as a watch or a
 * dev server: give it as the `session` option of each `compileAsync` or `compileFile`
 * call of the build. See {@link NetSession}.
 */
export function makeNetSession(): NetSession {
  const session = Object.freeze({});
  sessions.set(session, { runKey: undefined, record: new EffectRecord() });
  return session as unknown as NetSession;
}

/**
 * The state of the `session` option `value`, or `undefined` when the option is absent
 * (`undefined` or `null`). Throws `mds::invalid_options` for each other value that
 * {@link makeNetSession} did not make, and for a session when the `network` option of
 * the same compile is absent (`undefined` or `null`).
 */
export function sessionOf(value: unknown, network: unknown): SessionState | undefined {
  if (value == null) return undefined;
  const state = typeof value === 'object' ? sessions.get(value) : undefined;
  if (state === undefined) {
    const kind = Array.isArray(value) ? 'array' : typeof value;
    throw invalidOptions(`invalid options: session must be a value of createNetSession(), got ${kind}`);
  }
  if (network == null) throw invalidOptions('invalid options: session needs a network option');
  return state;
}

/** The run of one loop driver call: the network option of the steps and of the sender, and the record. */
export interface NetworkRun {
  /** The network option of the sender. */
  readonly network: NetworkOptions;
  /** The network option of each step: {@link network} with the run key. */
  readonly stepNetwork: StepNetworkOptions;
  /** The effect record of the session, or `undefined` with no session. */
  readonly record: EffectRecord | undefined;
}

/**
 * The run of a loop driver call with the network option `network` and the session
 * `session`. With no session, the run key is new for the call. With a session, the
 * calls share the run key of the session, so an unchanged request keeps its ID, and the
 * network option has the repeated-build mark after the keys of the caller, so no value
 * of the caller clears it.
 */
export function networkRun(network: NetworkOptions, session: SessionState | undefined): NetworkRun {
  if (session === undefined) {
    return { network, stepNetwork: { ...network, runKey: makeRunKey() }, record: undefined };
  }
  const marked: NetworkOptions = { ...network, repeatedBuild: true };
  session.runKey ??= makeRunKey();
  return { network: marked, stepNetwork: { ...marked, runKey: session.runKey }, record: session.record };
}
