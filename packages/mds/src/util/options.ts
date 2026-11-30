import type {
  CheckFileOptions,
  CheckOptions,
  CompileAsyncOptions,
  CompileFileOptions,
  CompileOptions,
  CompileStepOptions,
  LintFileOptions,
  LintOptions,
  NetworkOptions,
  StepNetworkOptions,
} from '../types.js';
import { sanitizeControlCharsWire } from './path-chars.js';

// ── keysOf helper ──────────────────────────────────────────────────────────────

/**
 * String keys of `T` whose non-nullable type is not `never`.
 *
 * Used to exclude `basePath?: never` marker fields from the {@link keysOf}
 * witness requirement. Those fields exist only to prevent structural
 * assignability of string-surface options to file-surface option types at
 * compile time; they carry no runtime meaning and must not appear in the
 * recognised-key list that {@link assertKnownKeys} enforces.
 */
type RuntimeKeys<T extends object> = {
  [K in keyof T & string]: [NonNullable<T[K]>] extends [never] ? never : K;
}[keyof T & string];

/**
 * Returns the keys of `T` as a readonly string array.
 *
 * The `witness` parameter must supply `true` for every runtime key of `T`
 * (i.e. every key whose non-nullable type is not `never`) — this binds the
 * returned list to the interface at compile time. If `T` gains a new key the
 * witness literal must be updated; failing to do so is a compile error, not a
 * silent omission.
 *
 * Keys typed as `?: never` (structural-subtyping blockers) are excluded from
 * the witness requirement via {@link RuntimeKeys}.
 *
 * @example
 * ```typescript
 * keysOf<LintOptions>({ basePath: true, vars: true, rules: true })
 * // → readonly ['basePath', 'vars', 'rules']
 * ```
 */
function keysOf<T extends object>(witness: Record<RuntimeKeys<T>, true>): readonly string[] {
  return Object.keys(witness);
}

// ── Public method name union ───────────────────────────────────────────────────

/**
 * All public wrapper method names that accept an options object.
 *
 * The literal union is the compile-time guard for {@link assertKnownKeys}: any
 * call site that passes a method name not in this union is a type error, so a
 * newly-added method that is not yet registered is caught at build time rather
 * than silently disabling validation.
 */
export type MethodName =
  | 'compile'
  | 'compileAsync'
  | 'compileStep'
  | 'check'
  | 'compileFile'
  | 'checkFile'
  | 'lint'
  | 'lintFile'
  | 'lintVirtual';

// ── Options-for-method map ─────────────────────────────────────────────────────

/**
 * Maps each {@link MethodName} to its corresponding public option interface.
 *
 * Used as the constraint for the generic parameter of {@link forwardOpts}, binding
 * the options type and method name at the call site so the compiler rejects
 * mismatches (e.g. passing `CompileOptions` to a `'checkFile'` call).
 */
type OptionsFor = {
  compile:      CompileOptions;
  compileAsync: CompileAsyncOptions;
  compileStep:  CompileStepOptions;
  check:        CheckOptions;
  compileFile: CompileFileOptions;
  checkFile:   CheckFileOptions;
  lint:        LintOptions;
  lintFile:    LintFileOptions;
  lintVirtual: LintFileOptions;
};

// ── Per-method key table ───────────────────────────────────────────────────────

/**
 * Allowed option keys per public wrapper method.
 *
 * Each list is derived via {@link keysOf} from the corresponding public option
 * interface, binding the table to the interface at compile time. When a method's
 * accepted options change, the witness object in the {@link keysOf} call must be
 * updated, or the call becomes a type error.
 *
 * CONSTRAINT: key ORDER within each witness literal is load-bearing — it
 * determines the `recognised keys are: …` list that {@link assertKnownKeys}
 * emits. Do not reorder; order changes are caught by the U-OV-14 / U-OV-31
 * wrapper-vs-napi strictEqual message comparisons (not hardcoded strings).
 *
 * Reconciliation against napi option parsers (`crates/mds-napi/src/lib.rs`):
 * - `compile` / `check`: `basePath` is now in the public types (#180 fix) and in
 *   the key list; napi's `parse_compile_opts` / `parse_check_opts` accept it.
 * - `compileFile` / `checkFile`: `basePath` is NOT in the key list. When a caller
 *   passes `basePath` on these methods the wrapper emits a purpose-built rejection via
 *   {@link BASEPATH_REJECTORS}'s error factory — the backend never receives it.
 *   See {@link getBasePathError} and issue #74.
 * - `lint`: key list matches napi exactly.
 * - `lintFile` / `lintVirtual`: `basePath` is NOT in the key list. When a caller
 *   passes a non-undefined `basePath`, the wrapper emits a purpose-built rejection via
 *   {@link BASEPATH_REJECTORS} — the backend never receives it. `undefined` is treated
 *   as "key absent" for parity with compileFile/checkFile.
 * - `compileAsync` / `compileStep`: the `compile` keys, then `network`, the list of napi
 *   `compileStep`. `compileFile`: the napi `compileFile` keys, then `network`, the list
 *   of napi `compileFileStep`. Only these three methods accept `network`; each other
 *   method refuses it as an unknown key, so a compile with no network option never sends.
 * - `compileAsync` / `compileFile`: then `session`, a key of the host only
 *   ({@link HOST_KEYS}). The napi list does not name it, so the message of an unknown
 *   key of these two methods is the napi message with `, session` at the end.
 */
export const METHOD_KEYS: Readonly<Record<MethodName, readonly string[]>> = {
  compile:      keysOf<CompileOptions>({ basePath: true, vars: true, sourceMap: true, sourcesContent: true }),
  compileAsync: keysOf<CompileAsyncOptions>({ basePath: true, vars: true, sourceMap: true, sourcesContent: true, network: true, session: true }),
  compileStep:  keysOf<CompileStepOptions>({ basePath: true, vars: true, sourceMap: true, sourcesContent: true, network: true }),
  check:        keysOf<CheckOptions>({ basePath: true, vars: true }),
  compileFile:  keysOf<CompileFileOptions>({ vars: true, sourceMap: true, sourcesContent: true, network: true, session: true }),
  checkFile:    keysOf<CheckFileOptions>({ vars: true }),
  lint:         keysOf<LintOptions>({ basePath: true, vars: true, rules: true }),
  lintFile:     keysOf<LintFileOptions>({ vars: true, rules: true }),
  lintVirtual:  keysOf<LintFileOptions>({ vars: true, rules: true }),
};

/** A key that the wrapper reads itself: see {@link HOST_KEYS}. */
type HostKey = 'session';

/**
 * The keys that the wrapper reads itself and never forwards to a backend: the network
 * session of the loop drivers. {@link forwardOpts} skips them.
 */
const HOST_KEYS: ReadonlySet<string> = new Set<HostKey>(['session']);

/**
 * The keys of a {@link NetworkOptions}, in the order of the core list
 * (`NetworkKeys::JS`): the `recognised keys are:` list of an unknown network key.
 */
export const NETWORK_KEYS: readonly string[] = keysOf<NetworkOptions>({
  allow: true,
  allowImports: true,
  secrets: true,
  allowMethods: true,
  repeatedBuild: true,
  allowRepeatedMethods: true,
  strictOrigins: true,
});

/** The count of grant keys (`allow`, `allowImports`, `secrets`) before `runKey` in the core list. */
const KEYS_BEFORE_RUN_KEY = 3;

/**
 * The keys of a {@link StepNetworkOptions}, in the order of the core list: the grant
 * keys of {@link NETWORK_KEYS}, then `runKey`, then its method and origin keys.
 */
export const STEP_NETWORK_KEYS: readonly string[] = [
  ...NETWORK_KEYS.slice(0, KEYS_BEFORE_RUN_KEY),
  ...keysOf<Omit<StepNetworkOptions, keyof NetworkOptions>>({ runKey: true }),
  ...NETWORK_KEYS.slice(KEYS_BEFORE_RUN_KEY),
];

/**
 * The key list of the `network` option of each method that accepts it. The loop
 * drivers (`compileAsync`, `compileFile`) make their own run key, so a `runKey` there
 * is an unknown key.
 */
const NETWORK_KEYS_OF: ReadonlyMap<MethodName, readonly string[]> = new Map([
  ['compileAsync', NETWORK_KEYS],
  ['compileStep',  STEP_NETWORK_KEYS],
  ['compileFile',  NETWORK_KEYS],
] as const);

// ── basePath error factory for file-surface methods ────────────────────────────

/**
 * Build the `mds::invalid_options` error for `basePath` on file-surface methods.
 *
 * Message is byte-identical to napi `parse_file_opts` / `parse_check_file_opts`
 * (crates/mds-napi/src/lib.rs). The wrapper emits this error BEFORE backend
 * dispatch, so napi never produces this message for a public `compileFile` /
 * `checkFile` call. Keep the two in lockstep — editing either alone will fail
 * the runtime cross-surface message-parity test (U-OV-27).
 */
function makeFileBasePathError(): Error & { code: string } {
  const err = new Error(
    'option "basePath" is not valid for compileFile/checkFile; ' +
    'the base directory is derived from the file path',
  ) as Error & { code: string };
  err.code = 'mds::invalid_options';
  return err;
}

/**
 * Build the `mds::invalid_options` error for `basePath` on `lintFile`.
 *
 * Message is byte-identical to napi `parse_lint_file_opts`
 * (crates/mds-napi/src/lib.rs:906-908). Keep in lockstep — U-OV-27 enforces parity.
 */
function makeLintFileBasePathError(): Error & { code: string } {
  const err = new Error(
    'option "basePath" is not valid for lintFile; ' +
    'the base directory is derived from the file path',
  ) as Error & { code: string };
  err.code = 'mds::invalid_options';
  return err;
}

/**
 * Build the `mds::invalid_options` error for `basePath` on `lintVirtual`.
 *
 * Message is byte-identical to napi `parse_lint_virtual_opts`
 * (crates/mds-napi/src/lib.rs:930-933). Keep in lockstep — U-OV-27 enforces parity.
 */
function makeLintVirtualBasePathError(): Error & { code: string } {
  const err = new Error(
    'option "basePath" is not valid for lintVirtual; ' +
    'virtual modules have no file path',
  ) as Error & { code: string };
  err.code = 'mds::invalid_options';
  return err;
}

/**
 * Methods for which `basePath` must be rejected with a purpose-built error rather
 * than the generic "unknown option key" form.
 *
 * Each entry maps a method name to the factory that creates its rejection.
 * Using a Map (not a Set) means a new method can only be added when an error
 * factory is simultaneously provided — widening without a handler is a TypeScript
 * error on the Map literal, not a silent omission.
 *
 * The wrapper emits this error BEFORE dispatch (via {@link getBasePathError});
 * no backend ever receives a `basePath` on these methods. `assertKnownKeys` skips
 * the generic unknown-key path for `basePath` on these methods because they are
 * absent from METHOD_KEYS for those surfaces.
 */
const BASEPATH_REJECTORS: ReadonlyMap<MethodName, () => Error & { code: string }> = new Map([
  ['compileFile',  makeFileBasePathError],
  ['checkFile',    makeFileBasePathError],
  ['lintFile',     makeLintFileBasePathError],
  ['lintVirtual',  makeLintVirtualBasePathError],
] as const);

/**
 * Return the purpose-built `basePath` error for `method` if `options.basePath`
 * is not `undefined` and `method` is in {@link BASEPATH_REJECTORS}, or `undefined`
 * otherwise.
 *
 * Callers throw the returned error synchronously — the same channel as
 * {@link assertKnownKeys} — so that `try { compileFile(f, opts) } catch` captures
 * both unknown-key and basePath errors synchronously. The structural benefit:
 * adding a new method to BASEPATH_REJECTORS requires providing a factory via the
 * Map literal, ensuring the handler is co-located with the set membership.
 *
 * @param options - The caller-supplied options object (non-null).
 * @param method  - Public method name.
 */
export function getBasePathError(
  options: object,
  method: MethodName,
): (Error & { code: string }) | undefined {
  const factory = BASEPATH_REJECTORS.get(method);
  if (!factory) return undefined;
  const basePath = (options as Record<string, unknown>)['basePath'];
  // Reject any non-undefined value (including explicit null) for parity with
  // napi's has_named_property gate, which fires for any present key regardless
  // of value. `undefined` is treated as "key absent" on the wrapper side,
  // matching the forwardOpts != null drop that prevents napi from seeing it.
  return basePath !== undefined ? factory() : undefined;
}

// ── Main validator ─────────────────────────────────────────────────────────────

/**
 * Assert that every key in `options` is in the allowed list for `method`.
 *
 * Uses the same message format as `format_unknown_keys_error` in
 * `crates/mds-core/src/options.rs`. For all methods except `compileFile` and
 * `checkFile`, the wrapper and napi produce byte-identical messages for the same
 * unknown key. For `compileFile` and `checkFile`, `basePath` is absent from
 * METHOD_KEYS for those surfaces and is skipped here — the caller uses
 * {@link getBasePathError} to emit the purpose-built rejection (issue #74).
 *
 * The `method` parameter is typed as the {@link MethodName} literal union —
 * passing an unrecognised method name is a compile-time error, not a silent no-op.
 *
 * Throws `Error & { code: 'mds::invalid_options' }` — satisfies `isMdsError`.
 *
 * For the methods that accept `network`, the keys of a `network` object are checked
 * too, with the message of the core for an unknown network key (prefix
 * `invalid options: network: `), so the wrapper and napi give the same text. A
 * `network` value that is not an object is left to the core check of the backend.
 *
 * @param options - The caller-supplied options object (never null/undefined; guard before calling).
 * @param method  - Public method name, restricted to {@link MethodName} at compile time.
 */
export function assertKnownKeys(options: object, method: MethodName): void {
  // hasOwnProperty prevents prototype-chain resolution for callers that bypass
  // the MethodName compile-time union via a runtime cast (e.g. 'toString' as MethodName).
  if (!Object.prototype.hasOwnProperty.call(METHOD_KEYS, method)) return;
  const known = METHOD_KEYS[method];
  const unknowns = Object.keys(options).filter((k) => {
    // basePath is absent from METHOD_KEYS for file-surface methods; skip it here
    // so the generic "unknown option key" path is not taken. The caller uses
    // getBasePathError() to emit the purpose-built rejection (issue #74).
    if (BASEPATH_REJECTORS.has(method) && k === 'basePath') return false;
    return !known.includes(k);
  });
  if (unknowns.length > 0) throw invalidOptions(unknownKeysMessage(unknowns, known));

  const networkKeys = NETWORK_KEYS_OF.get(method);
  if (networkKeys === undefined) return;
  const network: unknown = (options as Record<string, unknown>)['network'];
  if (typeof network !== 'object' || network === null || Array.isArray(network)) return;
  const unknownNetworkKeys = Object.keys(network).filter((k) => !networkKeys.includes(k));
  if (unknownNetworkKeys.length > 0) {
    throw invalidOptions(`invalid options: network: ${unknownKeysMessage(unknownNetworkKeys, networkKeys)}`);
  }
}

/**
 * The message of `format_unknown_keys_error` (`crates/mds-core/src/options.rs`) for
 * `unknowns`, with the `known` list.
 */
function unknownKeysMessage(unknowns: readonly string[], known: readonly string[]): string {
  const recognised = known.join(', ');
  // A key is the caller's text: WIRE-escaped exactly as `format_unknown_keys_error`
  // escapes it, so the two messages stay byte-identical for any key that is valid
  // Unicode (#418). A lone surrogate is shown as is here; napi receives it as U+FFFD.
  const quoted = unknowns.map((k) => `"${sanitizeControlCharsWire(k)}"`);
  return quoted.length === 1
    ? `unknown option key ${quoted[0]}; recognised keys are: ${recognised}`
    : `unknown option keys: ${quoted.join(', ')}; recognised keys are: ${recognised}`;
}

/** An `mds::invalid_options` error with `message`. */
export function invalidOptions(message: string): Error & { code: string } {
  const err = new Error(message) as Error & { code: string };
  err.code = 'mds::invalid_options';
  return err;
}

// ── Option forwarding ──────────────────────────────────────────────────────────

// The `!= null` filter omits keys whose value is undefined.
type DefinedOptional<T> = { [K in keyof T]?: Exclude<T[K], undefined> };

/**
 * Forward `options` to the backend, keeping only the keys listed in
 * {@link METHOD_KEYS} for `method`, other than the keys of the host ({@link HOST_KEYS}).
 *
 * This is the **single authoritative forwarding path** for every public method
 * that takes options. When METHOD_KEYS is updated (e.g. a new key is added to a method's
 * option interface and its {@link keysOf} witness is updated), forwarding picks
 * it up automatically with no additional edit. Per-surface builders that each
 * hardcoded their own key array could drift from METHOD_KEYS without a compile
 * error — the root shape of PF-004 / #180.
 *
 * The generic `M` parameter links `options` to `method` via {@link OptionsFor},
 * so the compiler rejects mismatches (e.g. passing `CompileOptions` to a `'checkFile'` call).
 * The return type matches the backend's optional properties. The cast restores
 * the property types that `Record<string, unknown>` does not track.
 *
 * Returns `undefined` when `options` is nullish or every accepted key is absent,
 * preserving the backend no-options fast path (avoids allocating empty objects
 * on every call).
 *
 * @param options - Caller-supplied options (null/undefined treated as "no options").
 * @param method  - Public method name; selects the key list from METHOD_KEYS.
 */
export function forwardOpts<M extends MethodName>(
  options: OptionsFor[M] | null | undefined,
  method: M,
): DefinedOptional<Omit<OptionsFor[M], HostKey>> | undefined {
  if (options == null) return undefined;
  const keys = METHOD_KEYS[method];
  const src = options as Record<string, unknown>;
  const out: Record<string, unknown> = {};
  let any = false;
  for (const k of keys) {
    if (HOST_KEYS.has(k)) continue;
    const v = src[k];
    if (v != null) {
      out[k] = v;
      any = true;
    }
  }
  return any ? (out as DefinedOptional<Omit<OptionsFor[M], HostKey>>) : undefined;
}
