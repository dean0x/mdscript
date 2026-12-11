/**
 * Shared backend contract for @mdscript/mds.
 *
 * This module is the single source of truth for:
 *   1. The canonical set of method names each backend must expose.
 *   2. Runtime method-presence validation.
 *   3. Shallow per-call return-shape validation for compile/check results.
 *
 * Design constraints (AC-PERF-04):
 *   - Validation is shallow (top-level field types only) and O(1) — no array traversal.
 *   - NEVER iterate or index elements of warnings/dependencies/messages arrays.
 *     Array.isArray() is the only permitted operation on those fields.
 *   - Extra fields on a valid result are tolerated (zero behavior change).
 *   - Errors use the `mds::` code prefix consistent with the rest of the package.
 */

// ---------------------------------------------------------------------------
// Canonical method manifest
// ---------------------------------------------------------------------------

/**
 * Base backend methods — shared by the browser-safe MdsBaseBackend and all
 * Node.js backends. The WASM module exports them too (WASM_EXPORTS).
 * compile and check are the only synchronous source-string operations.
 * lint is a source-string lint operation available on all backends.
 */
export const BASE_METHODS = ['compile', 'check', 'lint'] as const;

/**
 * Node-only file-based methods. These extend BASE_METHODS on MdsNodeBackend
 * and on the native addon (NapiAddon).
 */
export const NODE_METHODS = ['compileFile', 'checkFile', 'lintFile'] as const;

/**
 * The step API of the native addon that the network driver calls: one step compile of
 * a source or a file, one round of sends on the sender pool of the addon, the option
 * check and the network limits of the core.
 */
export const NAPI_NET_METHODS = ['compileStep', 'compileFileStep', 'send', 'checkNetwork', 'netLimits'] as const;

/**
 * The request class of the native addon. Its prototype gets the template-form
 * `inspect` hook once at load.
 */
export const NAPI_NET_CLASSES = ['NetRequest'] as const;

/**
 * The step API of the WASM module that the network driver and the transport call: one
 * step compile, the option, origin and address check of the core, and the network
 * limits of the core.
 */
export const WASM_NET_EXPORTS = ['compileStep', 'checkNetwork', 'netLimits'] as const;

/**
 * WASM module exports @mdscript/mds calls — BASE_METHODS, lintVirtual for
 * multi-module lint, the three calls the JS-side file pre-scanner makes
 * (scanImportRecords, preflightModule, preflightData), and WASM_NET_EXPORTS. The module
 * may export more (the @mdscript/mds-wasm package also exports scanImports); only these
 * are required.
 */
export const WASM_EXPORTS = [
  ...BASE_METHODS,
  'lintVirtual',
  'scanImportRecords',
  'preflightModule',
  'preflightData',
  ...WASM_NET_EXPORTS,
] as const;

export type BaseMethodName = (typeof BASE_METHODS)[number];
export type NodeMethodName = (typeof NODE_METHODS)[number];
export type WasmExportName = (typeof WASM_EXPORTS)[number];

// ---------------------------------------------------------------------------
// Network limits
// ---------------------------------------------------------------------------

/**
 * The network limits of the core that the round driver reads from `netLimits()` of
 * each backend, so that this package keeps no copy of them: the round and send limits,
 * the cap of one request body, and the two bounds of the effect record of a network
 * session (requests and answer bytes).
 */
export const DRIVER_LIMIT_KEYS = [
  'requestTimeoutMs',
  'compileDeadlineMs',
  'maxParallelSends',
  'maxRequestsPerCompile',
  'maxResponseBytes',
  'maxRequestBodyBytes',
  'maxEffectSendsPerSession',
  'maxEffectRecordBytes',
] as const;

/**
 * The network limits that the WASM `netLimits()` gives: the driver limits, the header
 * cap and the address cap of the JS transport, and the body total of one compile.
 */
export const WASM_LIMIT_KEYS = [
  ...DRIVER_LIMIT_KEYS,
  'maxResponseHeaderBytes',
  'maxResolvedAddrs',
  'maxResponseBodyBytesPerCompile',
] as const;

export type DriverLimitName = (typeof DRIVER_LIMIT_KEYS)[number];
export type WasmLimitName = (typeof WASM_LIMIT_KEYS)[number];

/** Network limits by name, each a positive integer. */
export type NetLimits<K extends string = DriverLimitName> = Readonly<Record<K, number>>;

/**
 * Read the limits `keys` of a `netLimits()` value. Each must be a positive safe
 * integer; any other value throws `mds::invalid_backend_result`, so the driver never
 * runs with a missing or broken bound.
 */
export function readNetLimits<K extends string>(value: unknown, keys: readonly K[]): NetLimits<K> {
  if (value === null || typeof value !== 'object') {
    throw makeShapeError('netLimits', 'result is not an object');
  }
  const limits = {} as Record<K, number>;
  for (const key of keys) {
    const limit: unknown = (value as Record<string, unknown>)[key];
    if (typeof limit !== 'number' || !Number.isSafeInteger(limit) || limit <= 0) {
      throw makeShapeError('netLimits', `"${key}" must be a positive integer`);
    }
    limits[key] = limit;
  }
  return Object.freeze(limits);
}

/**
 * What the WASM `netLimits()` gives: the limits of {@link WASM_LIMIT_KEYS} and the
 * `User-Agent` text of the JS senders, so that this package keeps no copy of it.
 */
export type WasmNetLimits = NetLimits<WasmLimitName> & { readonly userAgent: string };

/**
 * The form of the user agent: a product name, `/` and a version, each of 1 to 64
 * letters, digits, `.` or `-` (the version can also have `+`).
 */
const USER_AGENT_FORM = /^[A-Za-z0-9.-]{1,64}\/[A-Za-z0-9.+-]{1,64}$/;

/**
 * Read a WASM `netLimits()` value: each limit of {@link WASM_LIMIT_KEYS} as
 * {@link readNetLimits} reads it, and `userAgent` as a product name and a version. Any
 * other value throws `mds::invalid_backend_result`, so a sender never sends a missing
 * or malformed user agent.
 */
export function readWasmNetLimits(value: unknown): WasmNetLimits {
  const limits = readNetLimits(value, WASM_LIMIT_KEYS);
  const userAgent: unknown = (value as Record<string, unknown>).userAgent;
  if (typeof userAgent !== 'string' || !USER_AGENT_FORM.test(userAgent)) {
    throw makeShapeError('netLimits', '"userAgent" must be a product name and a version');
  }
  return Object.freeze({ ...limits, userAgent });
}

// ---------------------------------------------------------------------------
// Method-presence validator
// ---------------------------------------------------------------------------

/**
 * Assert that every name in `methodNames` is a function on `obj`.
 *
 * Throws on the first missing or non-function member. The throw style matches
 * the historical validateWasmShape: a plain `Error` with an actionable message
 * naming the first missing member (not an `mds::` code error, because this
 * check fires before the backend is trusted to produce compiler errors).
 *
 * @param obj         - The object to inspect (typically an addon or wasm module).
 * @param methodNames - Names that must exist as functions on `obj`.
 * @param context     - Short label for the error message, e.g. "WASM module" or "native addon".
 */
export function validateBackendMethods(
  obj: unknown,
  methodNames: readonly string[],
  context: string,
): void {
  const m = obj as Record<string, unknown>;
  for (const name of methodNames) {
    if (typeof m[name] !== 'function') {
      throw new Error(
        `@mdscript/mds: ${context} is missing required export "${name}".`,
      );
    }
  }
}

// ---------------------------------------------------------------------------
// Return-shape kinds
// ---------------------------------------------------------------------------

/**
 * The result shapes produced by backend methods.
 * Used as a discriminant for assertResultShape.
 *
 * 'compile' covers both MarkdownResult and MessagesResult — the function
 * branches on `result.kind` to validate the correct shape variant.
 * 'lint' validates the canonical lint JSON shape (version/files/truncated).
 * 'step' validates a step: a done step with a compile result, or a need step.
 */
export type ResultKind = 'compile' | 'check' | 'lint' | 'step';

// ---------------------------------------------------------------------------
// Shallow return-shape validator (AC-PERF-04 — O(1), no element access)
// ---------------------------------------------------------------------------

/**
 * Assert that `result` has the correct top-level field types for the given `kind`.
 *
 * Validation is SHALLOW and O(1): only top-level field types are checked.
 * Array elements are NEVER accessed (DoS-safe). A Proxy wrapping warnings,
 * dependencies, or messages must observe zero numeric-index reads.
 *
 * For kind='compile', branches on `result.kind`:
 *   kind='markdown': assert output is string; assert messages is absent; assert
 *                    warnings and dependencies are arrays.
 *   kind='messages': assert messages is array; assert output is absent; assert
 *                    warnings and dependencies are arrays.
 *   unknown/missing kind: throws mds::invalid_backend_result.
 *
 * For kind='check':
 *   assert warnings is array.
 *
 * For kind='lint':
 *   assert version is number; assert files is array; assert truncated is boolean.
 *
 * For kind='step':
 *   kind='done': assert result has the 'compile' shape.
 *   kind='need': assert requests is an array; assert bodyBytesLeft is an integer of 0
 *                or more.
 *
 * For kind='compile', optional remoteInputs and pages fields must be arrays.
 * Extra fields on a valid result are silently tolerated.
 * Throws an Error with code `mds::invalid_backend_result` on mismatch.
 */
export function assertResultShape(result: unknown, kind: ResultKind): void {
  if (result === null || typeof result !== 'object') {
    throw makeShapeError(kind, 'result is not an object');
  }

  const r = result as Record<string, unknown>;

  switch (kind) {
    case 'compile': {
      // Branch on the discriminant kind field in the result.
      const resultKind = r['kind'];
      if (resultKind === 'markdown') {
        if (typeof r['output'] !== 'string') {
          throw makeShapeError(kind, `kind='markdown': "output" must be a string, got ${typeof r['output']}`);
        }
        if ('messages' in r) {
          throw makeShapeError(kind, `kind='markdown': inactive field "messages" must be absent`);
        }
        if (!Array.isArray(r['warnings'])) {
          throw makeShapeError(kind, `kind='markdown': "warnings" must be an array`);
        }
        if (!Array.isArray(r['dependencies'])) {
          throw makeShapeError(kind, `kind='markdown': "dependencies" must be an array`);
        }
        // sourceMap is optional on markdown results. When present it must be a
        // non-null object (O(1) — never traverse sources or sourcesContent arrays).
        if ('sourceMap' in r) {
          const sm = r['sourceMap'];
          if (sm === null || typeof sm !== 'object') {
            throw makeShapeError(kind, `kind='markdown': "sourceMap" must be an object when present, got ${sm === null ? 'null' : typeof sm}`);
          }
        }
      } else if (resultKind === 'messages') {
        if (!Array.isArray(r['messages'])) {
          throw makeShapeError(kind, `kind='messages': "messages" must be an array`);
        }
        if ('output' in r) {
          throw makeShapeError(kind, `kind='messages': inactive field "output" must be absent`);
        }
        if (!Array.isArray(r['warnings'])) {
          throw makeShapeError(kind, `kind='messages': "warnings" must be an array`);
        }
        if (!Array.isArray(r['dependencies'])) {
          throw makeShapeError(kind, `kind='messages': "dependencies" must be an array`);
        }
        // sourceMap must be absent for messages results (AC-FUNC-07 degradation).
        if ('sourceMap' in r) {
          throw makeShapeError(kind, `kind='messages': field "sourceMap" must be absent (source maps degrade on message-mode templates)`);
        }
      } else {
        throw makeShapeError(
          kind,
          `unknown or missing "kind" field: expected "markdown" or "messages", got ${JSON.stringify(resultKind)}`,
        );
      }
      // Check optional arrays on both kinds without access to their elements.
      for (const field of ['remoteInputs', 'pages']) {
        if (field in r && !Array.isArray(r[field])) {
          throw makeShapeError(kind, `"${field}" must be an array when present`);
        }
      }
      break;
    }
    case 'step': {
      const stepKind = r['kind'];
      if (stepKind === 'done') {
        assertResultShape(r['result'], 'compile');
      } else if (stepKind === 'need') {
        if (!Array.isArray(r['requests'])) {
          throw makeShapeError(kind, `kind='need': "requests" must be an array`);
        }
        const left = r['bodyBytesLeft'];
        if (typeof left !== 'number' || !Number.isSafeInteger(left) || left < 0) {
          throw makeShapeError(kind, `kind='need': "bodyBytesLeft" must be an integer of 0 or more`);
        }
      } else {
        throw makeShapeError(
          kind,
          `unknown or missing "kind" field: expected "done" or "need", got ${JSON.stringify(stepKind)}`,
        );
      }
      break;
    }
    case 'check': {
      if (!Array.isArray(r['warnings'])) {
        throw makeShapeError(kind, '"warnings" must be an array');
      }
      break;
    }
    case 'lint': {
      // Validate the canonical lint JSON shape: version (number), files (array),
      // truncated (boolean). Validation is shallow (AC-PERF-04 principle):
      // files elements are not iterated.
      if (typeof r['version'] !== 'number') {
        throw makeShapeError(kind, '"version" must be a number');
      }
      if (!Array.isArray(r['files'])) {
        throw makeShapeError(kind, '"files" must be an array');
      }
      if (typeof r['truncated'] !== 'boolean') {
        throw makeShapeError(kind, '"truncated" must be a boolean');
      }
      break;
    }
    default: {
      // Exhaustiveness guard — TypeScript narrows `kind` to `never` here.
      const _exhaustive: never = kind;
      throw new Error(`@mdscript/mds: unknown result kind "${String(_exhaustive)}"`);
    }
  }
}

// ---------------------------------------------------------------------------
// Shape error
// ---------------------------------------------------------------------------

/**
 * The `mds::invalid_backend_result` error of a backend value of `kind` that does not
 * have the expected shape.
 */
export function makeShapeError(kind: ResultKind | 'netLimits' | 'request', detail: string): Error {
  const err = new Error(
    `@mdscript/mds: backend returned unexpected shape for "${kind}": ${detail}`,
  ) as Error & { code: string };
  err.code = 'mds::invalid_backend_result';
  return err;
}
