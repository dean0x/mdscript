import type {
  BackendType,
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
  MdsErrorSpan,
  NetworkOptions,
  StepNetworkOptions,
  StepResult,
} from '../types.js';
import { assertResultShape, readWasmNetLimits, validateBackendMethods, WASM_EXPORTS } from './contract.js';
import { forwardOpts } from '../util/options.js';
import { drive, groupRound, recordRound, START_STATE, stepResult } from '../net/driver.js';
import { wasmRequest } from '../net/request.js';
import { networkRun, sessionOf } from '../net/session.js';
import type { SessionState } from '../net/session.js';
import { sendRequest } from '../net/transport.js';
import type { LookupFunction, SendDeps, SenderKind } from '../net/transport.js';

/**
 * An import path of a module as the engine's `scanImportRecords` reports it: the path
 * as written, the directive it is written in, and the context the resolver adds to an
 * error that resolving it raises (#414). A `data` record names a local data file.
 * A `pages` record names a collection directory. Both come after module records
 * and have no frontmatter index or span.
 */
export interface ImportRecord {
  readonly path: string;
  readonly kind: 'extends' | 'frontmatter' | 'import' | 'export-from' | 'data' | 'pages';
  /** A frontmatter import's position in the `imports:` list: `(in frontmatter imports[<i>])`. */
  readonly frontmatterIndex: number | null;
  /**
   * For `@extends` and `@import`, the span a `mds::file_not_found` error for the path carries.
   * A missing data file of the imported module carries this span too.
   */
  readonly span: MdsErrorSpan | null;
}

/**
 * Shape of the WASM module exports (built with wasm-pack) that @mdscript/mds calls:
 * compile, check, lint, lintVirtual, and scanImportRecords, preflightModule and
 * preflightData, the three the Node file pre-scanner calls. options shapes mirror the
 * Rust wasm-bindgen signatures.
 *
 * Exported so callers can type-annotate pre-loaded modules passed to
 * createWasmBackend().
 */
export interface WasmModule {
  compile(source: string, options?: {
    filename?: string;
    modules?: Record<string, string>;
    /** Other keys an import may reach a module by: the key it resolves to → the module's key. */
    moduleAliases?: Record<string, string>;
    vars?: Record<string, unknown>;
    sourceMap?: boolean;
    sourcesContent?: boolean;
  }): unknown;
  check(source: string, options?: {
    filename?: string;
    modules?: Record<string, string>;
    moduleAliases?: Record<string, string>;
    vars?: Record<string, unknown>;
  }): unknown;
  /** Lint a source string. Returns the canonical lint JSON object. */
  lint(source: string, options?: {
    filename?: string;
    modules?: Record<string, string>;
    moduleAliases?: Record<string, string>;
    vars?: Record<string, unknown>;
    rules?: Record<string, string>;
  }): unknown;
  /** Lint a multi-module virtual filesystem. Returns the canonical lint JSON object. */
  lintVirtual(modules: Record<string, string>, entry: string, options?: {
    vars?: Record<string, unknown>;
    rules?: Record<string, string>;
  }): unknown;
  /**
   * The import paths of `source`, each with its record: the directive it is written in
   * and the context the resolver adds to an error that resolving it raises
   * (`mds::scan_import_records`), in the order the resolver resolves them — with the
   * `@extends` base after the imports for a module reached as the base of another
   * (`asBase`), before them otherwise — then local data files, then collection
   * directories. Each of the last two groups keeps declaration order.
   */
  scanImportRecords(source: string, asBase: boolean): ImportRecord[];
  /**
   * A module file's text, checked as the native backend checks every file it reads:
   * throws `mds::resource_limit` over 10 MiB and `mds::io` for invalid UTF-8, naming
   * the file by `display` (`mds::check_module_bytes`). Then it checks marker agreement
   * for `.md` files. It refuses an ambiguous marker or a broken marked header before
   * the body scan. It then checks the module type (`mds::check_module_type`).
   * `display` is the on-disk path below the project root. `typed` is the path as typed.
   * The caller limits the bytes before WASM copies them. The scanner reads at most
   * `MAX_FILE_SIZE + 1` bytes of a file (#428).
   */
  preflightModule(bytes: Uint8Array, display: string, typed: string): string;
  /**
   * A local data file's text, checked as the native backend checks the data files it
   * reads (#405): throws `mds::resource_limit` over 10 MiB and `mds::io` for invalid UTF-8,
   * naming the file by `display`, its path below the project root (`mds::check_module_bytes`).
   * It runs no file type check: a data file is not an MDS file. The caller bounds the
   * bytes, as for `preflightModule`.
   */
  preflightData(bytes: Uint8Array, display: string): string;
  /**
   * One step compile: the `compile` options and `network` (with its run key), and the
   * fetch state. Returns the step form: `{ kind: 'need', requests, bodyBytesLeft }` or
   * `{ kind: 'done', result }`.
   */
  compileStep(source: string, options: object, state: unknown): unknown;
  /**
   * Check a network option with no run key, and with `url`, `address` or `method` a
   * request URL, a resolved address of it or its method. Returns `null` when each check
   * passes, else `'origin-refused'`, `'method-refused'` or `'address-refused'`. Throws
   * `mds::invalid_options` on a bad option.
   */
  checkNetwork(network: unknown, url?: string, address?: { ip: string; port: number }, method?: string): unknown;
  /** The network limits of the core: the driver limits and the transport caps. */
  netLimits(): unknown;
  default?: (input?: unknown) => Promise<void>;
}

// ---------------------------------------------------------------------------
// Node.js init state
// ---------------------------------------------------------------------------

// Promise cached BEFORE async work starts — prevents double-init race.
let cachedNodePromise: Promise<WasmModule> | null = null;
const MAX_INIT_RETRIES = 3;
let nodeFailures = 0;

// ---------------------------------------------------------------------------
// Browser init state
// ---------------------------------------------------------------------------

let cachedBrowserPromise: Promise<WasmModule> | null = null;
const MAX_BROWSER_RETRIES = 3;
let browserFailures = 0;

// ---------------------------------------------------------------------------
// Test reset
// ---------------------------------------------------------------------------

/**
 * Reset all singleton state, optionally pre-seeding failure counters.
 *
 * FOR TESTING ONLY — allows integration tests to exercise the retry-exhaustion
 * path without spawning a subprocess or driving N actual failures.
 *
 * @param failures - Node.js failures to pre-seed. Defaults to 0 (full reset).
 *                   Pass MAX_INIT_RETRIES (3) to simulate Node.js exhaustion.
 * @param browserFailuresCount - Browser failures to pre-seed. Defaults to 0.
 *                   Pass MAX_BROWSER_RETRIES (3) to simulate browser exhaustion.
 * @internal
 */
export function _resetForTesting(failures = 0, browserFailuresCount = 0): void {
  cachedNodePromise = null;
  nodeFailures = failures;
  cachedBrowserPromise = null;
  browserFailures = browserFailuresCount;
}

// ---------------------------------------------------------------------------
// Shape validation helper
// ---------------------------------------------------------------------------

/**
 * Attempt to load a single WASM candidate path (Node.js only).
 *
 * Returns the loaded module on success, or null if the candidate is not found
 * (MODULE_NOT_FOUND). Throws if the loaded module does not match the expected
 * WasmModule shape (a missing WASM_EXPORTS member). Re-throws unexpected
 * errors (OOM, corrupted WASM, init failures) so the caller can surface them
 * rather than silently discarding them.
 */
async function tryLoadCandidate(
  candidate: string,
  require: NodeRequire,
  wasmUrl: InitOptions['wasmUrl'],
): Promise<WasmModule | null> {
  let mod: unknown;
  try {
    mod = require(candidate);
  } catch (err) {
    if (isModuleNotFound(err)) return null;
    throw err;
  }

  // Validate the module shape before trusting it as WasmModule.
  // validateWasmShape throws with an actionable message naming the missing member,
  // which the caller captures as lastError for the final diagnostic.
  validateWasmShape(mod);

  // Browser targets expose a default() initializer; nodejs targets do not.
  if (typeof mod.default === 'function') {
    await mod.default(wasmUrl);
  }
  return mod;
}

/** Returns true when an error indicates the required path simply does not exist. */
function isModuleNotFound(err: unknown): boolean {
  return (
    err instanceof Error &&
    (err as NodeJS.ErrnoException).code === 'MODULE_NOT_FOUND'
  );
}

/**
 * Validate that a dynamically loaded module matches the WasmModule shape.
 *
 * Delegates to the shared validateBackendMethods from contract.ts so the
 * canonical method manifest (WASM_EXPORTS) is the single source of truth.
 *
 * Exported so tests can exercise shape validation directly without going
 * through the full WASM init path.
 */
export function validateWasmShape(mod: unknown): asserts mod is WasmModule {
  validateBackendMethods(
    mod,
    WASM_EXPORTS,
    'WASM module',
  );
}

// ---------------------------------------------------------------------------
// Node.js init
// ---------------------------------------------------------------------------

/**
 * Initialize the WASM backend for Node.js environments.
 *
 * Idempotent — safe to call multiple times. Concurrent calls share the same
 * promise. If initialization fails, the cached promise is cleared so subsequent
 * calls can retry, up to MAX_INIT_RETRIES times. After exhaustion, every call
 * throws immediately without re-attempting.
 *
 * Does NOT import node:module at module scope — the import is deferred to this
 * async function so that the module can be imported in environments where
 * node:module is unavailable.
 */
export async function initWasmNode(options?: InitOptions): Promise<WasmModule> {
  if (cachedNodePromise !== null) {
    return cachedNodePromise;
  }
  if (nodeFailures >= MAX_INIT_RETRIES) {
    throw new Error(
      `@mdscript/mds: WASM backend failed to initialize after ${MAX_INIT_RETRIES} attempts. Check that the WASM module is built and accessible.`,
    );
  }
  cachedNodePromise = _initNode(options).catch((err) => {
    // Reset so a subsequent call can retry after a transient failure.
    nodeFailures += 1;
    cachedNodePromise = null;
    throw err;
  });
  return cachedNodePromise;
}

/**
 * Internal Node.js initialization: locate and load the WASM module from known
 * candidate paths. Tries each path in order, stopping at the first success.
 *
 * @internal
 */
async function _initNode(options?: InitOptions): Promise<WasmModule> {
  // Deferred import — not at module scope so browser-targeting bundlers can
  // tree-shake this function and avoid bundling node:module.
  const { createRequire } = await import('node:module');
  const require = createRequire(import.meta.url);

  const candidates: readonly string[] = [
    // Workspace dev path: pkg is built next to the mds-wasm crate. Tried first so
    // local development and CI use the freshly built artifact without a publish.
    new URL('../../../../crates/mds-wasm/pkg/mds_wasm.js', import.meta.url).pathname,
    // Published package: resolved for installed consumers via @mdscript/mds's
    // dependency on @mdscript/mds-wasm. Skipped silently (MODULE_NOT_FOUND) in dev
    // when only the workspace path above is present.
    '@mdscript/mds-wasm',
  ];

  let lastError: Error | undefined;
  for (const candidate of candidates) {
    try {
      const mod = await tryLoadCandidate(candidate, require, options?.wasmUrl);
      if (mod !== null) {
        return mod;
      }
    } catch (err) {
      // tryLoadCandidate re-throws non-MODULE_NOT_FOUND errors — capture the
      // last one so the diagnostic message can include it.
      lastError = err instanceof Error ? err : new Error(String(err));
    }
  }

  const cause = lastError !== undefined ? ` Caused by: ${lastError.message}` : '';
  throw new Error(
    `@mdscript/mds: failed to load WASM module. Build it first with: wasm-pack build crates/mds-wasm --target nodejs --out-dir pkg${cause}`,
  );
}

// ---------------------------------------------------------------------------
// Browser init
// ---------------------------------------------------------------------------

/**
 * Initialize the WASM backend for browser environments.
 *
 * Accepts a wasmUrl from InitOptions (required in browser unless the WASM
 * module is bundled with a default export). Does NOT import node:module or
 * node:fs — safe for browser/edge bundlers.
 *
 * Concurrent calls share the same promise. If initialization fails, the cached
 * promise is cleared so the next call can retry (simpler than Node.js — no
 * candidate list, so exhaustion means the wasmUrl itself is wrong).
 */
export async function initWasmBrowser(options?: InitOptions): Promise<WasmModule> {
  if (cachedBrowserPromise !== null) {
    return cachedBrowserPromise;
  }
  if (browserFailures >= MAX_BROWSER_RETRIES) {
    throw new Error(
      `@mdscript/mds: WASM browser backend failed to initialize after ${MAX_BROWSER_RETRIES} attempts. ` +
      `Ensure '@mdscript/mds-wasm' is bundled or provide a valid wasmUrl option.`,
    );
  }
  cachedBrowserPromise = _initBrowser(options).catch((err) => {
    // Reset so a subsequent call can retry after a transient failure.
    browserFailures += 1;
    cachedBrowserPromise = null;
    throw err;
  });
  return cachedBrowserPromise;
}

/**
 * Internal browser initialization: dynamically import the WASM module and
 * call its default initializer with the wasmUrl.
 *
 * @internal
 */
async function _initBrowser(options?: InitOptions): Promise<WasmModule> {
  // Dynamic import — bundler resolves '@mdscript/mds-wasm' or the caller provides
  // the module. In browser environments, the bundler inlines the WASM module at
  // build time. TypeScript cannot resolve the package's browser export at compile
  // time, so the shape is validated with validateWasmShape below.
  let imported: unknown;
  try {
    // eslint-disable-next-line @typescript-eslint/ban-ts-comment
    // @ts-ignore — '@mdscript/mds-wasm' is resolved by the bundler at build time
    imported = await import('@mdscript/mds-wasm');
  } catch (err) {
    throw new Error(
      `@mdscript/mds: failed to load WASM module in browser environment. ` +
      `Ensure '@mdscript/mds-wasm' is bundled or provide a wasmUrl option. Caused by: ${String(err)}`,
    );
  }
  // validateWasmShape throws a descriptive error naming the missing member —
  // no need to catch here; its errors are already actionable.
  validateWasmShape(imported);
  const wasmMod = imported;

  if (typeof wasmMod.default !== 'function') {
    throw new Error(
      '@mdscript/mds: WASM module missing default() initializer. ' +
      'Build with: wasm-pack build crates/mds-wasm --target web --out-dir pkg',
    );
  }

  try {
    await wasmMod.default(options?.wasmUrl);
  } catch (err) {
    // Detect CSP/fetch errors and provide actionable guidance.
    const msg = err instanceof Error ? err.message : String(err);
    if (
      msg.includes('Content Security Policy') ||
      msg.includes('unsafe-eval') ||
      msg.includes('wasm-unsafe-eval') ||
      msg.includes('fetch')
    ) {
      throw new Error(
        `@mdscript/mds: WASM initialization blocked — check your Content Security Policy. ` +
        `Add 'wasm-unsafe-eval' to script-src. Original: ${msg}`,
      );
    }
    throw err;
  }

  return wasmMod;
}

// ---------------------------------------------------------------------------
// Sync factory
// ---------------------------------------------------------------------------

/**
 * Deep-frozen default compile/check options for the common no-vars path.
 * Both the outer object and the nested modules map are frozen so that WASM
 * FFI cannot mutate shared state across calls.
 */
const DEFAULT_COMPILE_OPTS = Object.freeze({
  filename: 'input.mds',
  modules: Object.freeze({} as Record<string, string>),
});

/**
 * Extended options accepted by the internal WASM `compile` entry point.
 *
 * Extends `Omit<CompileOptions, 'basePath'>`, not `CompileOptions`
 * directly. After `CompileOptions` gained `basePath` (fix #180), inheriting it
 * here would silently widen the internal WASM input type. The WASM module has no
 * filesystem access, so `basePath` is explicitly excluded from this internal type.
 * The basePath guard in `createWasmBackend.compile/check/lint` fires BEFORE this
 * type is used, so no runtime leak is possible (avoids PF-004).
 *
 * `filename` and `modules` are WASM-internal: callers who go through
 * `createWasmBackend` directly (e.g. `wrapWithFileOps`, CF-SM1 test) and supply
 * these keys explicitly get the expected WASM behaviour. No public method accepts them.
 */
interface _WasmCompileInput extends Omit<CompileOptions, 'basePath'> {
  filename?: string;
  modules?: Record<string, string>;
}

/** Build the options object for compile, merging vars and source-map options when present. */
function compileOpts(
  options?: _WasmCompileInput,
): {
  filename: string;
  modules: Record<string, string>;
  vars?: Record<string, unknown>;
  sourceMap?: boolean;
  sourcesContent?: boolean;
} {
  // Forward compile-surface keys via METHOD_KEYS.compile, which is derived
  // from CompileOptions. METHOD_KEYS.compile includes basePath, but forwardOpts only
  // forwards keys whose value is != null; the caller (throwWasmBasePathError) already
  // threw when basePath was non-null, so it is never present in the forwarded object.
  // Using 'compile' (not 'compileFile') keeps the key list tied to CompileOptions so
  // a future key added to that interface automatically propagates here — eliminating
  // the PF-004 / #180 topology where this function forwarded via the file-surface list
  // and silently dropped a string-surface-only key (avoids PF-004).
  const extra = forwardOpts(options, 'compile');
  const filename = options?.filename ?? DEFAULT_COMPILE_OPTS.filename;
  const modules = options?.modules ?? DEFAULT_COMPILE_OPTS.modules;
  if (extra == null && filename === DEFAULT_COMPILE_OPTS.filename && modules === DEFAULT_COMPILE_OPTS.modules) {
    return DEFAULT_COMPILE_OPTS;
  }
  return { filename, modules, ...extra };
}

/** Build the options object for check, merging vars when present. */
function checkOpts(
  options?: CheckOptions,
): { filename: string; modules: Record<string, string>; vars?: Record<string, unknown> } {
  // Uses METHOD_KEYS.check (not 'checkFile') — same rationale as compileOpts above:
  // the key list stays tied to CheckOptions so a future field propagates automatically.
  // basePath is excluded by forwardOpts's != null filter (caller already threw).
  const extra = forwardOpts(options, 'check');
  return extra != null
    ? { filename: DEFAULT_COMPILE_OPTS.filename, modules: DEFAULT_COMPILE_OPTS.modules, ...extra }
    : DEFAULT_COMPILE_OPTS;
}

/**
 * Build the options object for compileFile, merging vars and source-map options when
 * present, and the pre-scanner's module aliases when there are any (#414).
 */
export function fileOpts(
  entryFilename: string,
  modules: Record<string, string>,
  moduleAliases: Record<string, string>,
  options?: CompileFileOptions,
): {
  filename: string;
  modules: Record<string, string>;
  moduleAliases?: Record<string, string>;
  vars?: Record<string, unknown>;
  sourceMap?: boolean;
  sourcesContent?: boolean;
} {
  // Use forwardOpts for the user-visible keys (vars, sourceMap, sourcesContent)
  // so METHOD_KEYS.compileFile is the single authoritative source for what is forwarded.
  // Spread first, so a key added to METHOD_KEYS.compileFile can never clobber the
  // WASM-internal ones (avoids PF-004).
  const extra = forwardOpts(options, 'compileFile');
  return {
    ...extra,
    filename: entryFilename,
    modules,
    ...(Object.keys(moduleAliases).length > 0 ? { moduleAliases } : undefined),
  };
}

/**
 * Throw `mds::invalid_options` when a caller passes `basePath` to a WASM-backend
 * string-surface method (compile, check, lint).
 *
 * The WASM backend has no filesystem access, so a non-null `basePath` cannot
 * be honoured. Throwing instead of silently ignoring surfaces the misconfiguration
 * rather than linting / compiling a partially-resolved module graph (avoids PF-004).
 *
 * The error message MUST NOT contain "filename" or "modules" (internal WASM
 * keys the public API never exposes). Verified by a PF-013-controlled negative
 * assertion: the raw wasmModule.compile call DOES contain those strings,
 * proving the negative assertion can detect the leak if the guard is removed.
 */
function throwWasmBasePathError(): never {
  const err = new Error(
    'option "basePath" is not supported by the WASM backend (no filesystem access); ' +
    'set MDS_BACKEND=native to use the native backend',
  ) as Error & { code: string };
  err.code = 'mds::invalid_options';
  throw err;
}

// ---------------------------------------------------------------------------
// Step API and round driver
// ---------------------------------------------------------------------------

/**
 * The sender of a WASM backend: `fetch` (the browser entry) or `node` (the Node entry),
 * with the test-only replacements of the name lookup and of `fetch`. The public API
 * has no such option.
 */
export interface WasmTransport {
  readonly kind: SenderKind;
  /** Test only: the name lookup of the Node sender. */
  readonly lookup?: LookupFunction | undefined;
  /** Test only: the `fetch` of the fetch sender. */
  readonly fetch?: typeof fetch | undefined;
}

/** The sender of the browser entry. */
const FETCH_TRANSPORT: WasmTransport = Object.freeze({ kind: 'fetch' });

/** The options of a WASM step compile: the defaults of `compile`, then `options`. */
function stepOpts(options: object | undefined): object {
  return { filename: DEFAULT_COMPILE_OPTS.filename, modules: DEFAULT_COMPILE_OPTS.modules, ...options };
}

/**
 * One WASM step compile of `source` with the WASM step options `options` and the
 * fetch state `state`. Each request of a need step becomes a request object. The cap of
 * a request body comes from `netLimits`, read once and only for a request with a body.
 */
export function wasmStep(wasmModule: WasmModule, source: string, options: object, state: unknown): StepResult {
  const raw: unknown = wasmModule.compileStep(source, options, state);
  assertResultShape(raw, 'step');
  let bodyCap: number | undefined;
  const cap = (): number => (bodyCap ??= readWasmNetLimits(wasmModule.netLimits()).maxRequestBodyBytes);
  return stepResult(raw, (request) => wasmRequest(request, cap));
}

/**
 * Run the round driver of the WASM backend for the loop network option `network`:
 * `step` runs one step compile with the run key option, and the JS sender of
 * `transport` sends each round. The run key is new for each call; with a session, it
 * is the run key of the session, and the effect rounds go through its record.
 */
export async function driveWasm(
  wasmModule: WasmModule,
  transport: WasmTransport,
  network: NetworkOptions,
  session: SessionState | undefined,
  step: (stepNetwork: StepNetworkOptions, state: FetchStateJson) => StepResult,
): Promise<CompileResult> {
  const limits = readWasmNetLimits(wasmModule.netLimits());
  const deps: SendDeps = {
    core: {
      checkNetwork: (option, url, address, method) => wasmModule.checkNetwork(option, url, address, method),
      limits,
    },
    kind: transport.kind,
    lookup: transport.lookup,
    fetch: transport.fetch,
  };
  const run = networkRun(network, session);
  const send = groupRound(
    (request, bodyCap, deadline, onSend) => sendRequest(request, run.network, deadline, bodyCap, deps, onSend),
    limits,
  );
  return drive(
    (state) => step(run.stepNetwork, state),
    run.record === undefined ? send : recordRound(send, run.record, limits),
    limits,
  );
}

/**
 * Create a WASM backend instance from a pre-initialized WasmModule.
 *
 * Synchronous factory — mirrors createNativeBackend(addon) pattern.
 * Returns MdsBaseBackend (compile, compileAsync, compileStep, checkNetwork, check,
 * lint, lintVirtual, getBackend) without file operations.
 * File operations (compileFile, checkFile, lintFile) are added in node.ts
 * via wrapWithFileOps().
 *
 * `transport` is the sender of `compileAsync`: `fetch` by default (the browser
 * entry); the Node entry gives `node`.
 */
export function createWasmBackend(
  wasmModule: WasmModule,
  transport: WasmTransport = FETCH_TRANSPORT,
): MdsBaseBackend {
  function compile(source: string, options?: CompileOptions): CompileResult {
    // Reject basePath rather than silently ignoring it (avoids PF-004).
    if (options?.basePath != null) throwWasmBasePathError();
    const result: unknown = wasmModule.compile(source, compileOpts(options));
    assertResultShape(result, 'compile');
    return result as CompileResult;
  }

  return {
    compile,

    compileAsync(source: string, options?: CompileAsyncOptions): Promise<CompileResult> {
      // Each option error throws here, before the Promise exists.
      if (options?.basePath != null) throwWasmBasePathError();
      const session = sessionOf(options?.session, options?.network);
      const network = options?.network;
      if (network == null) return (async () => compile(source, options))();
      wasmModule.checkNetwork(network);
      const forwarded = forwardOpts(options, 'compileAsync');
      return driveWasm(wasmModule, transport, network, session, (stepNetwork, state) =>
        wasmStep(wasmModule, source, stepOpts({ ...forwarded, network: stepNetwork }), state),
      );
    },

    compileStep(source: string, options: CompileStepOptions, state?: FetchStateJson): StepResult {
      // Reject basePath rather than silently ignoring it.
      if (options?.basePath != null) throwWasmBasePathError();
      return wasmStep(
        wasmModule,
        source,
        stepOpts(forwardOpts(options, 'compileStep')),
        state === undefined ? START_STATE : state,
      );
    },

    checkNetwork(network: unknown): void {
      wasmModule.checkNetwork(network);
    },

    check(source: string, options?: CheckOptions): CheckResult {
      // Reject basePath rather than silently ignoring it (avoids PF-004).
      if (options?.basePath != null) throwWasmBasePathError();
      const result: unknown = wasmModule.check(source, checkOpts(options));
      assertResultShape(result, 'check');
      return result as CheckResult;
    },

    lint(source: string, options?: LintOptions): LintResult {
      // Reject basePath rather than silently ignoring it (avoids PF-004).
      if (options?.basePath != null) throwWasmBasePathError();
      // forwardOpts uses METHOD_KEYS.lint (vars, rules only after the guard above
      // ensures basePath is null/undefined and thus excluded by != null check).
      const result: unknown = wasmModule.lint(
        source,
        forwardOpts(options, 'lint'),
      );
      assertResultShape(result, 'lint');
      return result as LintResult;
    },

    lintVirtual(
      modules: Record<string, string>,
      entry: string,
      options?: LintFileOptions,
    ): LintResult {
      // forwardOpts uses METHOD_KEYS.lintVirtual (vars, rules).
      const result: unknown = wasmModule.lintVirtual(
        modules,
        entry,
        forwardOpts(options, 'lintVirtual'),
      );
      assertResultShape(result, 'lint');
      return result as LintResult;
    },

    getBackend(): BackendType {
      return 'wasm';
    },
  };
}
