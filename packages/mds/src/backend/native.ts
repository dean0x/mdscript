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
  LintFileOptions,
  LintOptions,
  LintResult,
  MdsNodeBackend,
  NetRequest,
  NetworkOptions,
  StepNetworkOptions,
  StepResult,
} from '../types.js';
import { forwardOpts, getBasePathError } from '../util/options.js';
import {
  assertResultShape,
  makeShapeError,
  readNetLimits,
  validateBackendMethods,
  BASE_METHODS,
  DRIVER_LIMIT_KEYS,
  NAPI_NET_CLASSES,
  NAPI_NET_METHODS,
  NODE_METHODS,
} from './contract.js';
import type { NetLimits } from './contract.js';
import { drive, recordRound, roundState, START_STATE, stepResult } from '../net/driver.js';
import type { RoundFunction } from '../net/driver.js';
import { addInspectHook } from '../net/request.js';
import { networkRun, sessionOf } from '../net/session.js';
import type { SessionState } from '../net/session.js';
import { now } from '../net/transport.js';

/** Options forwarded to the napi addon for source-string compile (accepts basePath). */
type NapiCompileOpts = {
  basePath?: string;
  vars?: Record<string, unknown>;
  sourceMap?: boolean;
  sourcesContent?: boolean;
};

/** Options forwarded to the napi addon for source-string check (accepts basePath). */
type NapiCheckOpts = {
  basePath?: string;
  vars?: Record<string, unknown>;
};

/** Options forwarded to the napi addon for compileFile (no basePath). */
type NapiFileCompileOpts = {
  vars?: Record<string, unknown>;
  sourceMap?: boolean;
  sourcesContent?: boolean;
};

/** Options forwarded to the napi addon for checkFile (no basePath, no sourceMap). */
type NapiFileCheckOpts = {
  vars?: Record<string, unknown>;
};

/** Options forwarded to the napi addon for source-string lint (accepts basePath). */
type NapiLintOpts = { basePath?: string; vars?: Record<string, unknown>; rules?: Record<string, string> };
/** Options forwarded to the napi addon for file-based and virtual lint. */
type NapiLintFileOpts = { vars?: Record<string, unknown>; rules?: Record<string, string> };

/**
 * Shape of the napi addon exports.
 * compile/check accept { basePath?, vars?, sourceMap?, sourcesContent? } for string sources.
 * compileFile accepts { vars?, sourceMap?, sourcesContent? }; checkFile accepts { vars? } only.
 * lint accepts { basePath?, vars?, rules? }; lintFile/lintVirtual accept only
 * { vars?, rules? } — napi rejects `basePath` on both (parse_lint_file_opts /
 * parse_lint_virtual_opts in crates/mds-napi/src/lib.rs).
 */
interface NapiAddon {
  compile(source: string, opts?: NapiCompileOpts): unknown;
  check(source: string, opts?: NapiCheckOpts): unknown;
  compileFile(path: string, opts?: NapiFileCompileOpts): unknown;
  checkFile(path: string, opts?: NapiFileCheckOpts): unknown;
  lint(source: string, opts?: NapiLintOpts): unknown;
  lintFile(path: string, opts?: NapiLintFileOpts): unknown;
  lintVirtual(modules: Record<string, string>, entry: string, opts?: NapiLintFileOpts): unknown;
  /** One step compile of a source: the `compile` options and the step network option. */
  compileStep(source: string, opts: object | undefined, state: unknown): unknown;
  /** One step compile of a file: the `compileFile` options and the step network option. */
  compileFileStep(path: string, opts: object | undefined, state: unknown): unknown;
  /** One round of the requests of a need step, on the sender pool of the addon. */
  send(requests: readonly unknown[], network: unknown, state: unknown, deadlineMs: number): Promise<unknown>;
  /** Check a network option with no run key; throws `mds::invalid_options` on a bad one. */
  checkNetwork(network: unknown): unknown;
  /** The network limits of the core. */
  netLimits(): unknown;
  /** The request class of a need step. JS code can not construct it. */
  NetRequest: abstract new (...args: never[]) => object;
}

/** Read the addon's own delivery flags. Without valid flags, delivery is unknown. */
function noteNativeUnsent(
  raw: unknown,
  requests: readonly NetRequest[],
  noteUnsent: ((request: NetRequest) => void) | undefined,
): void {
  if (noteUnsent === undefined || typeof raw !== 'object' || raw === null) return;
  const flags: unknown = Object.getOwnPropertyDescriptor(raw, 'mayHaveSent')?.value;
  if (!Array.isArray(flags) || flags.length !== requests.length) return;
  const delivery = requests.map((_request, index): unknown => Object.getOwnPropertyDescriptor(flags, index)?.value);
  if (!delivery.every((flag) => typeof flag === 'boolean')) return;
  for (const [index, request] of requests.entries()) {
    if (delivery[index] === false) noteUnsent(request);
  }
}

/**
 * The step API of a native backend: the step compiles, the option check, and the round
 * driver with the sender pool of the addon. With a session, the effect rounds go
 * through the record of the session.
 */
function nativeNet(addon: NapiAddon): {
  step(raw: unknown): StepResult;
  drive(
    network: NetworkOptions,
    session: SessionState | undefined,
    step: (stepNetwork: StepNetworkOptions, state: FetchStateJson) => unknown,
  ): Promise<CompileResult>;
} {
  let limits: NetLimits | undefined;
  const nativeRequest = (raw: unknown): NetRequest => {
    // `send` takes only the requests that a step of the addon made.
    if (!(raw instanceof addon.NetRequest)) throw makeShapeError('request', 'a request must be a NetRequest');
    return raw as NetRequest;
  };
  const step = (raw: unknown): StepResult => {
    assertResultShape(raw, 'step');
    return stepResult(raw, nativeRequest);
  };
  return {
    step,
    async drive(network, session, compileStep) {
      limits ??= readNetLimits(addon.netLimits(), DRIVER_LIMIT_KEYS);
      const run = networkRun(network, session);
      const send: RoundFunction = async (requests, state, _bodyBytesLeft, deadline, noteUnsent) => {
        let raw: unknown;
        try {
          raw = await addon.send(requests, run.network, state, Math.max(0, Math.floor(deadline - now())));
        } catch (error) {
          noteNativeUnsent(error, requests, noteUnsent);
          throw error;
        }
        noteNativeUnsent(raw, requests, noteUnsent);
        return roundState(raw);
      };
      return drive(
        (state) => step(compileStep(run.stepNetwork, state)),
        run.record === undefined ? send : recordRound(send, run.record, limits),
        limits,
      );
    },
  };
}

/**
 * Create a native (napi) backend adapter from an injected addon.
 *
 * The addon is injected rather than imported directly so callers can test
 * with a mock and the module remains environment-agnostic.
 *
 * On creation, validates that the addon exposes the full set of base + node
 * methods from the canonical manifest. Per-call return-shape validation guards
 * against native-layer ABI drift.
 */
export function createNativeBackend(addon: NapiAddon): MdsNodeBackend {
  // Validate addon method presence at construction time using the canonical
  // manifest — catches native-layer ABI drift before any method is called.
  validateBackendMethods(
    addon,
    [...BASE_METHODS, ...NODE_METHODS, ...NAPI_NET_METHODS, ...NAPI_NET_CLASSES],
    'native addon',
  );
  // The napi request class gives the template form to `toJSON`; `util.inspect` gets
  // the same form through this hook.
  addInspectHook(addon.NetRequest.prototype);
  const net = nativeNet(addon);

  function compile(source: string, options?: CompileOptions): CompileResult {
    const result: unknown = addon.compile(source, forwardOpts(options, 'compile'));
    assertResultShape(result, 'compile');
    return result as CompileResult;
  }

  return {
    compile,

    compileAsync(source: string, options?: CompileAsyncOptions): Promise<CompileResult> {
      // A bad session or network option throws here, before the Promise exists.
      const session = sessionOf(options?.session, options?.network);
      const network = options?.network;
      if (network == null) return (async () => compile(source, options))();
      addon.checkNetwork(network);
      const forwarded = forwardOpts(options, 'compileAsync');
      return net.drive(network, session, (stepNetwork, state) =>
        addon.compileStep(source, { ...forwarded, network: stepNetwork }, state),
      );
    },

    compileStep(source: string, options: CompileStepOptions, state?: FetchStateJson): StepResult {
      // `{}` for no options: the addon then refuses the missing network key, as WASM does.
      const opts = forwardOpts(options, 'compileStep') ?? {};
      return net.step(addon.compileStep(source, opts, state === undefined ? START_STATE : state));
    },

    checkNetwork(network: unknown): void {
      addon.checkNetwork(network);
    },

    check(source: string, options?: CheckOptions): CheckResult {
      const result: unknown = addon.check(source, forwardOpts(options, 'check'));
      assertResultShape(result, 'check');
      return result as CheckResult;
    },

    async compileFile(path: string, options?: CompileFileOptions): Promise<CompileResult> {
      // Defense in depth (PF-004): the public compileFile wrapper already rejects
      // basePath, but guard here so a future internal caller obtaining a backend via
      // createNativeBackend(addon) and bypassing the public wrapper cannot get the
      // silent-drop semantics of forwardOpts (basePath absent from METHOD_KEYS.compileFile).
      if (options != null) {
        const bpErr = getBasePathError(options, 'compileFile');
        if (bpErr != null) throw bpErr;
      }
      const session = sessionOf(options?.session, options?.network);
      const forwarded = forwardOpts(options, 'compileFile');
      const network = options?.network;
      if (network != null) {
        return net.drive(network, session, (stepNetwork, state) =>
          addon.compileFileStep(path, { ...forwarded, network: stepNetwork }, state),
        );
      }
      const result: unknown = await addon.compileFile(path, forwarded);
      assertResultShape(result, 'compile');
      return result as CompileResult;
    },

    async checkFile(path: string, options?: CheckFileOptions): Promise<CheckResult> {
      // Defense in depth (PF-004): same contract as compileFile above.
      if (options != null) {
        const bpErr = getBasePathError(options, 'checkFile');
        if (bpErr != null) throw bpErr;
      }
      const result: unknown = await addon.checkFile(path, forwardOpts(options, 'checkFile'));
      assertResultShape(result, 'check');
      return result as CheckResult;
    },

    lint(source: string, options?: LintOptions): LintResult {
      const result: unknown = addon.lint(source, forwardOpts(options, 'lint'));
      assertResultShape(result, 'lint');
      return result as LintResult;
    },

    async lintFile(path: string, options?: LintFileOptions): Promise<LintResult> {
      // Defense in depth (PF-004): same contract as compileFile above — guard before
      // the napi call so any future internal caller that bypasses the public wrapper
      // cannot get the silent-drop semantics of forwardOpts (basePath absent from
      // METHOD_KEYS.lintFile).
      if (options != null) {
        const bpErr = getBasePathError(options, 'lintFile');
        if (bpErr != null) throw bpErr;
      }
      const result: unknown = await addon.lintFile(path, forwardOpts(options, 'lintFile'));
      assertResultShape(result, 'lint');
      return result as LintResult;
    },

    lintVirtual(modules: Record<string, string>, entry: string, options?: LintFileOptions): LintResult {
      // Defense in depth (PF-004): same contract as compileFile above.
      if (options != null) {
        const bpErr = getBasePathError(options, 'lintVirtual');
        if (bpErr != null) throw bpErr;
      }
      const result: unknown = addon.lintVirtual(modules, entry, forwardOpts(options, 'lintVirtual'));
      assertResultShape(result, 'lint');
      return result as LintResult;
    },

    getBackend(): BackendType {
      return 'native';
    },
  };
}
