import type {
  BackendType,
  CheckFileOptions,
  CheckOptions,
  CheckResult,
  CompileAsyncOptions,
  CompileFileOptions,
  CompileOptions,
  CompileResult,
  CompileStepOptions,
  FetchStateJson,
  InitOptions,
  LintFileOptions,
  LintOptions,
  LintResult,
  MdsBaseBackend,
  MdsNodeBackend,
  NetSession,
  StepResult,
} from './types.js';
import { assertResultShape } from './backend/contract.js';
import { initWasmNode, createWasmBackend, driveWasm, fileOpts, wasmStep } from './backend/wasm.js';
import type { WasmModule, WasmTransport } from './backend/wasm.js';
import { buildModulesMap, restoreDataRefusal } from './util/module-scanner.js';
import { assertKnownKeys, forwardOpts, getBasePathError } from './util/options.js';
import { makeNetSession, sessionOf } from './net/session.js';

// Read MDS_BACKEND at module scope — sync, deterministic, no I/O.
const rawBackend = process.env['MDS_BACKEND'];
const forceBackend: BackendType | undefined =
  rawBackend === 'native' || rawBackend === 'wasm' ? rawBackend : undefined;
if (rawBackend !== undefined && forceBackend === undefined) {
  console.warn(`@mdscript/mds: ignoring unknown MDS_BACKEND value "${rawBackend}"; expected "native" or "wasm"`);
}

/** The sender of the WASM backend on Node: `node:https` and `node:http`. */
const NODE_TRANSPORT: WasmTransport = Object.freeze({ kind: 'node' });

// ---------------------------------------------------------------------------
// Module-level lazy-init state (no TLA)
// ---------------------------------------------------------------------------

let backend: MdsNodeBackend | undefined;
let initPromise: Promise<void> | null = null;

// ---------------------------------------------------------------------------
// Test reset
// ---------------------------------------------------------------------------

/**
 * Reset all singleton state for testing.
 *
 * FOR TESTING ONLY.
 *
 * @internal
 */
export function _resetForTesting(): void {
  backend = undefined;
  initPromise = null;
}

// ---------------------------------------------------------------------------
// File-ops wrapper
// ---------------------------------------------------------------------------

/**
 * Wrap a MdsBaseBackend with file-based compile/check operations, producing
 * a MdsNodeBackend. The wasmModule is captured so compileFile/checkFile/lintFile can
 * hand it to buildModulesMap, whose file pre-scanner calls its scanImportRecords(),
 * preflightModule() and preflightData() exports. Only compileFile reads data files:
 * checkFile and lintFile read none, as on the native backend.
 *
 * buildModulesMap is imported here (Node-only), not in wasm.ts, so that
 * wasm.ts remains browser-safe.
 */
function wrapWithFileOps(
  base: MdsBaseBackend,
  wasmModule: WasmModule,
  transport: WasmTransport,
): MdsNodeBackend {
  /**
   * Build the modules map for a file entry point and extract the entry source,
   * removing it from the map. WASM's build_modules() treats `modules` as extra
   * dependencies and inserts the entry source separately under `filename` — if
   * the entry key is still present in `modules`, it throws mds::filename_collision.
   * `readData` is true only for a compile.
   */
  async function prepareFileArgs(
    path: string,
    options: CompileFileOptions | undefined,
    readData: boolean,
  ): Promise<{
    source: string;
    opts: ReturnType<typeof fileOpts>;
    dataRefusals: ReadonlyMap<string, unknown>;
  }> {
    const { entryFilename, modules, aliases, dataRefusals } = await buildModulesMap(path, wasmModule, readData);
    const source = modules[entryFilename];
    if (source === undefined) {
      throw new Error(
        `buildModulesMap did not populate entry file "${entryFilename}" in modules map`,
      );
    }
    delete modules[entryFilename];
    return { source, opts: fileOpts(entryFilename, modules, aliases, options), dataRefusals };
  }

  return {
    ...base,

    async compileFile(path: string, options?: CompileFileOptions): Promise<CompileResult> {
      // Defense in depth (PF-004): the public compileFile wrapper already rejects
      // basePath synchronously, but guard here so any future internal caller that
      // bypasses the public wrapper cannot get the original silent-drop semantics.
      if (options != null) {
        const bpErr = getBasePathError(options, 'compileFile');
        if (bpErr != null) throw bpErr;
      }
      const session = sessionOf(options?.session, options?.network);
      const { source, opts, dataRefusals } = await prepareFileArgs(path, options, true);
      const network = options?.network;
      if (network != null) {
        // One scan: each round compiles the same module map again (known limit).
        return driveWasm(wasmModule, transport, network, session, (stepNetwork, state) => {
          try {
            return wasmStep(wasmModule, source, { ...opts, network: stepNetwork }, state);
          } catch (err) {
            throw restoreDataRefusal(err, dataRefusals);
          }
        });
      }
      let result: unknown;
      try {
        result = wasmModule.compile(source, opts);
      } catch (err) {
        // A data file the scan refused is not in the map. The engine reports it absent
        // where native reads it; give native's refusal back instead.
        throw restoreDataRefusal(err, dataRefusals);
      }
      assertResultShape(result, 'compile');
      return result as CompileResult;
    },

    async checkFile(path: string, options?: CheckFileOptions): Promise<CheckResult> {
      // Defense in depth (PF-004): same contract as compileFile — guard before
      // prepareFileArgs so any future internal caller cannot bypass the check.
      if (options != null) {
        const bpErr = getBasePathError(options, 'checkFile');
        if (bpErr != null) throw bpErr;
      }
      // CheckFileOptions is a structural subset of CompileFileOptions (only vars, no
      // sourceMap/sourcesContent), so the cast is safe: prepareFileArgs calls
      // fileOpts which uses forwardOpts over METHOD_KEYS.compileFile; the absent
      // fields resolve as undefined and are excluded by forwardOpts's != null check.
      // A check reads no data file.
      const { source, opts } = await prepareFileArgs(path, options as CompileFileOptions | undefined, false);
      const result: unknown = wasmModule.check(source, opts);
      assertResultShape(result, 'check');
      return result as CheckResult;
    },

    async lintFile(path: string, options?: LintFileOptions): Promise<LintResult> {
      // Defense in depth (PF-004): same contract as compileFile above — guard before
      // the WASM call so any future internal caller that bypasses the public wrapper
      // cannot get the silent-drop semantics of forwardOpts (basePath absent from
      // METHOD_KEYS.lintFile).
      if (options != null) {
        const bpErr = getBasePathError(options, 'lintFile');
        if (bpErr != null) throw bpErr;
      }
      // Use buildModulesMap so the WASM check gate can resolve @import chains,
      // matching the behaviour of the native lintFile (which uses NativeFs).
      // Note: entryFilename is project-root-relative (e.g. "templates/foo.mds"),
      // not just the basename — this differs from the native backend's filename
      // in the canonical JSON. Use lintVirtual for byte-identical cross-surface
      // comparison.
      // A lint reads no data file.
      const { entryFilename, modules, aliases } = await buildModulesMap(path, wasmModule, false);
      const entrySource = modules[entryFilename];
      if (entrySource === undefined) {
        throw new Error(
          `buildModulesMap did not populate entry file "${entryFilename}" in modules map`,
        );
      }
      // Build a copy of modules without the entry (lint() inserts it separately).
      const extraModules: Record<string, string> = { ...modules };
      delete extraModules[entryFilename];
      // forwardOpts uses METHOD_KEYS.lintFile (vars, rules) as the single key source.
      // filename and extraModules are WASM-internal keys absent from METHOD_KEYS.
      // Spread forwarded first so filename and modules are always last — a future key
      // added to METHOD_KEYS.lintFile can never silently clobber them (avoids PF-004).
      const forwarded = forwardOpts(options, 'lintFile') as {
        vars?: Record<string, unknown>;
        rules?: Record<string, string>;
      } | undefined;
      const lintOpts = {
        ...forwarded,
        filename: entryFilename,
        ...(Object.keys(extraModules).length > 0 ? { modules: extraModules } : undefined),
        // The keys imports reach a module by other than its own (#414).
        ...(Object.keys(aliases).length > 0 ? { moduleAliases: aliases } : undefined),
      };
      const result: unknown = wasmModule.lint(entrySource, lintOpts);
      assertResultShape(result, 'lint');
      return result as LintResult;
    },
  };
}

// ---------------------------------------------------------------------------
// Backend loaders (decomposed from ensureBackend)
// ---------------------------------------------------------------------------

/**
 * Try to load the native (napi) backend. Returns null on failure.
 * Captures the error for diagnostics without throwing.
 */
async function loadNativeBackend(): Promise<{ backend: MdsNodeBackend; error: null } | { backend: null; error: Error }> {
  try {
    const { createRequire } = await import('node:module');
    const require = createRequire(import.meta.url);
    const addon = require('@mdscript/mds-napi') as object;
    const { createNativeBackend } = await import('./backend/native.js');
    const b = createNativeBackend(addon as Parameters<typeof createNativeBackend>[0]);
    return { backend: b, error: null };
  } catch (err) {
    return { backend: null, error: err instanceof Error ? err : new Error(String(err)) };
  }
}

/**
 * Load the WASM backend for Node.js. Always returns a MdsNodeBackend.
 * Throws if the WASM module cannot be loaded.
 */
async function loadWasmNodeBackend(options?: InitOptions): Promise<MdsNodeBackend> {
  const wasmModule = await initWasmNode(options);
  const base = createWasmBackend(wasmModule, NODE_TRANSPORT);
  return wrapWithFileOps(base, wasmModule, NODE_TRANSPORT);
}

// ---------------------------------------------------------------------------
// Lazy init orchestrator
// ---------------------------------------------------------------------------

/**
 * Ensure the backend is initialized, with promise deduplication.
 * Called by init() and is the single source of truth for backend selection.
 */
async function ensureBackend(options?: InitOptions): Promise<void> {
  if (forceBackend === 'wasm') {
    backend = await loadWasmNodeBackend(options);
    return;
  }

  if (forceBackend === 'native') {
    const result = await loadNativeBackend();
    if (result.backend === null) {
      throw new Error(`MDS_BACKEND=native but native addon failed to load: ${result.error.message}`);
    }
    backend = result.backend;
    return;
  }

  // Default: prefer native, fall back to WASM.
  const nativeResult = await loadNativeBackend();
  if (nativeResult.backend !== null) {
    backend = nativeResult.backend;
    return;
  }

  console.warn('@mdscript/mds: native addon unavailable, falling back to WASM');
  try {
    backend = await loadWasmNodeBackend(options);
  } catch (wasmErr) {
    throw new Error(
      `@mdscript/mds: no backend available. Native: ${nativeResult.error.message}. WASM: ${String(wasmErr)}`,
    );
  }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/**
 * Explicitly initialize the backend. Must be called and awaited before any
 * other export (compile, check, compileFile, checkFile, getBackend).
 *
 * Idempotent — safe to call multiple times. Concurrent calls share a single
 * promise, preventing double-initialization races.
 */
export function init(options?: InitOptions): Promise<void> {
  if (backend !== undefined) return Promise.resolve();
  if (initPromise !== null) return initPromise;
  initPromise = ensureBackend(options).catch((err: unknown) => {
    initPromise = null;
    throw err;
  });
  return initPromise;
}

function assertReady(): MdsNodeBackend {
  if (backend === undefined) {
    throw new Error(
      '@mdscript/mds: call await init() before using compile/check/compileFile/checkFile/getBackend',
    );
  }
  return backend;
}

/** Compile an MDS source string. Returns a discriminated-union CompileResult (kind: 'markdown' | 'messages'). Requires init() to have been called and awaited first. */
export function compile(source: string, options?: CompileOptions): CompileResult {
  if (options != null) assertKnownKeys(options, 'compile');
  return assertReady().compile(source, options);
}

/**
 * Compile an MDS source string, with the URL data entries filled from the network.
 * With `options.network`, the requests of the URL data entries are sent, and the
 * source is compiled again until the result is done. With no `network`, nothing is
 * sent: the result is the result of `compile`. Requires init() to have been called and
 * awaited first.
 *
 * Non-async: each option error — an unknown key, `basePath` on the WASM backend, or
 * a bad network option — throws synchronously before any send.
 */
export function compileAsync(source: string, options?: CompileAsyncOptions): Promise<CompileResult> {
  if (options != null) assertKnownKeys(options, 'compileAsync');
  return assertReady().compileAsync(source, options);
}

/**
 * Make a network session for the compiles of one repeated build, such as a watch or a
 * dev server: give it as the `session` option of each `compileAsync` or `compileFile`
 * call of the build. An unchanged effect request then gets its recorded answer, with
 * no send. A session of this entry also serves the browser entry. Needs no init().
 */
export function createNetSession(): NetSession {
  return makeNetSession();
}

/**
 * Run one step compile of an MDS source string: the start (`state` absent) or the
 * resume of a compile with URL data entries. Returns the compile result (`done`), or
 * the requests to send (`need`): add a response for each request to the state, under
 * its request ID, and call again with the same options. `options.network.runKey` is
 * required: make one random key for each compile, and never log it. Requires init() to
 * have been called and awaited first.
 */
export function compileStep(source: string, options: CompileStepOptions, state?: FetchStateJson): StepResult {
  if (options != null) assertKnownKeys(options, 'compileStep');
  return assertReady().compileStep(source, options, state);
}

/** Validate an MDS source string without rendering. Requires init() to have been called and awaited first. */
export function check(source: string, options?: CheckOptions): CheckResult {
  if (options != null) assertKnownKeys(options, 'check');
  return assertReady().check(source, options);
}

/**
 * Compile an MDS file, resolving @import directives relative to the file.
 * Returns a discriminated-union CompileResult. Requires init() to have been called and awaited first.
 * With `options.network`, the URL data entries are filled as `compileAsync` fills them.
 *
 * Non-async: all option-validation errors — unknown keys, basePath, a bad network
 * option and a bad session — throw synchronously before any I/O. Callers using
 * `try { compileFile(f, opts) } catch` capture each of these error classes. `.catch()`
 * on the returned promise does NOT receive option-validation errors.
 */
export function compileFile(path: string, options?: CompileFileOptions): Promise<CompileResult> {
  if (options != null) {
    assertKnownKeys(options, 'compileFile');
    // BASEPATH_REJECTORS: assertKnownKeys skips basePath for file methods (issue #74).
    // Throws synchronously — same channel as assertKnownKeys above.
    // getBasePathError() handles the cast internally via Record<string, unknown>.
    const bpErr = getBasePathError(options, 'compileFile');
    if (bpErr != null) throw bpErr;
  }
  const ready = assertReady();
  // A bad network option or session throws here too, before any read or send.
  if (options?.network != null) ready.checkNetwork(options.network);
  sessionOf(options?.session, options?.network);
  return ready.compileFile(path, options);
}

/**
 * Validate an MDS file without rendering, resolving @import directives relative to the file.
 * Only `vars` is forwarded; `basePath` and source-map options are not applicable to file
 * operations (the base directory is derived from the file path).
 * Requires init() to have been called and awaited first.
 *
 * Same sync-throw contract as compileFile: basePath guard throws synchronously.
 */
export function checkFile(path: string, options?: CheckFileOptions): Promise<CheckResult> {
  if (options != null) {
    assertKnownKeys(options, 'checkFile');
    // Same basePath guard — throws synchronously (same channel as assertKnownKeys).
    // getBasePathError() handles the cast internally via Record<string, unknown>.
    const bpErr = getBasePathError(options, 'checkFile');
    if (bpErr != null) throw bpErr;
  }
  return assertReady().checkFile(path, options);
}

/** Lint an MDS source string. Returns a LintResult with per-rule findings. Requires init() to have been called and awaited first. */
export function lint(source: string, options?: LintOptions): LintResult {
  if (options != null) assertKnownKeys(options, 'lint');
  return assertReady().lint(source, options);
}

/**
 * Lint an MDS file, resolving @import directives relative to the file.
 * Requires init() to have been called and awaited first.
 *
 * Non-async: all option-validation errors — unknown keys and basePath — throw
 * synchronously before any I/O. Callers using `try { lintFile(f, opts) } catch`
 * capture both error classes. `.catch()` on the returned promise does NOT receive
 * option-validation errors.
 */
export function lintFile(path: string, options?: LintFileOptions): Promise<LintResult> {
  if (options != null) {
    assertKnownKeys(options, 'lintFile');
    // BASEPATH_REJECTORS: assertKnownKeys skips basePath for this method.
    // Throws synchronously — same channel as assertKnownKeys above.
    const bpErr = getBasePathError(options, 'lintFile');
    if (bpErr != null) throw bpErr;
  }
  return assertReady().lintFile(path, options);
}

/** Lint a multi-module virtual filesystem. Caller provides the full module map and entry key. Requires init() to have been called and awaited first. */
export function lintVirtual(
  modules: Record<string, string>,
  entry: string,
  options?: LintFileOptions,
): LintResult {
  if (options != null) {
    assertKnownKeys(options, 'lintVirtual');
    // BASEPATH_REJECTORS: assertKnownKeys skips basePath for this method.
    // Throws synchronously — same channel as assertKnownKeys above.
    const bpErr = getBasePathError(options, 'lintVirtual');
    if (bpErr != null) throw bpErr;
  }
  return assertReady().lintVirtual(modules, entry, options);
}

/** Returns which backend is currently active: 'native' or 'wasm'. Requires init() to have been called and awaited first. */
export function getBackend(): BackendType {
  return assertReady().getBackend();
}

export * from './public-types.js';
export type { CheckFileOptions, CompileFileOptions } from './types.js';
