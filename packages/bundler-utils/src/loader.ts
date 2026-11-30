import type { BuildMode, MdsApi, MdsPluginOptions } from './types.js';
import { LazyInit } from './lazy-init.js';
import { createMdsTransformer } from './transform.js';
import { formatMdsError } from './errors.js';

/**
 * Type guard that narrows `unknown` to `MdsApi` by checking the presence and
 * type of the two required functions, and the type of the optional
 * `createNetSession` when it is present. Existence checks are sufficient here —
 * full arity/return-shape probing has diminishing returns for an internal peer
 * dep whose contract is documented in types.ts.
 */
function isMdsApi(m: unknown): m is MdsApi {
  if (m === null || typeof m !== 'object') return false;
  const r = m as Record<string, unknown>;
  return (
    typeof r['compileFile'] === 'function' &&
    (r['createNetSession'] === undefined || typeof r['createNetSession'] === 'function') &&
    typeof r['init'] === 'function'
  );
}

// WORKAROUND: When compiled to CJS, TypeScript rewrites `import()` to
// `require()`, breaking ESM-only packages like `@mdscript/mds`. This wrapper
// preserves native `import()` by creating a new Function at runtime — the
// compiler cannot see through the string literal.
// See: https://github.com/microsoft/TypeScript/issues/43329
//
// The wrapper is intentionally parameter-less (calls `import('@mdscript/mds')`
// directly) so that no arbitrary module ID can be passed through
// new Function — eliminating the latent code-loading vector.
//
// CSP caveat: new Function() is functionally equivalent to eval() for
// Content Security Policy purposes. Environments with `unsafe-eval` blocked
// will reject this call. Webpack/Rspack loaders run in Node.js (no CSP by
// default), so this is safe for the intended use case.
// eslint-disable-next-line @typescript-eslint/no-implied-eval
const esmImport: () => Promise<unknown> = new Function(
  'return import("@mdscript/mds")',
) as () => Promise<unknown>;

/** The watch flag of a webpack or rspack compiler: `true` from `compiler.watch()` on. */
interface CompilerWatchFlag {
  watchMode?: boolean | undefined;
}

// Hand-rolled rather than `import type { LoaderContext } from 'webpack'` because
// webpack/rspack use a CJS `export =` shape that is awkward to import in a
// pure-ESM package. This structural subset captures exactly what the loader uses.
export interface LoaderContext {
  resourcePath: string;
  async(): (err: Error | null, content?: string) => void;
  addDependency(dep: string): void;
  emitWarning(err: Error): void;
  getOptions(): MdsPluginOptions;
  /**
   * The compiler of the compile, which webpack and rspack set: the source of the build
   * mode. `root` is the top compiler; a child compiler of a plugin is not the root.
   */
  _compiler?: (CompilerWatchFlag & { root?: CompilerWatchFlag | undefined }) | undefined;
}

type Transformer = ReturnType<typeof createMdsTransformer>;

/**
 * The build mode of a loader call. Only a compile whose compiler and root compiler both
 * have the watch flag `false` is a one-time build. A child compiler does not copy the
 * watch flag of its parent, so the root compiler decides too. An absent compiler, root
 * or flag gives `'repeated'`.
 */
function loaderMode(context: LoaderContext): BuildMode {
  const compiler = context._compiler;
  return compiler?.watchMode === false && compiler.root?.watchMode === false ? 'once' : 'repeated';
}

export interface MdsLoaderApi {
  /**
   * The loader function to export as the default from a webpack/rspack loader
   * package. Must be called with `this` bound to the LoaderContext.
   */
  loader(this: LoaderContext): Promise<void>;
  /**
   * Reset singleton state for testing. Call in beforeEach/afterEach to avoid
   * module-level singleton state leaking across tests (edge case E-singleton).
   */
  _resetForTesting(): void;
  /**
   * Inject a pre-built transformer for testing without going through the real
   * @mdscript/mds import. Allows tests to provide a mock transformer. Pass null
   * to tear down the injected transformer (equivalent to calling _resetForTesting).
   *
   * NOTE: this helper is intentionally UN-gated (no NODE_ENV check) — webpack
   * and rspack loaders expose it unconditionally, matching the original
   * webpack-loader behavior. Do not add a NODE_ENV==='test' gate here.
   */
  _setTransformerForTesting(t: Transformer | null): void;
}

/**
 * Factory that creates an independent MDS loader instance. Each call returns a
 * new set of `{loader, _resetForTesting, _setTransformerForTesting}` that close
 * over their own independent state — their own lazy-init singleton and their own
 * injected-transformer slot. Calling `createMdsLoader()` twice yields two
 * non-interfering loader instances.
 *
 * ### Options semantics
 * Options are captured from the first call. Subsequent calls with different
 * options emit a warning but continue using the original options. This matches
 * webpack/rspack semantics where loaders are stateless functions invoked per-file
 * and options come from the bundler config.
 *
 * ### Build mode
 * Each call reads its build mode from its compiler (see `loaderMode`). The instance
 * keeps one transformer for each mode, each made with the first options, so the
 * calls of a watch share one network session, and a watch after a one-time build in
 * the same process does not use the transformer of the one-time build.
 *
 * ### CJS shim
 * The `new Function('return import("@mdscript/mds")')` CJS dynamic-import shim
 * is enclosed inside this factory, so each factory call shares the module-level
 * shim but the lazy-init state is independent per call.
 */
export function createMdsLoader(): MdsLoaderApi {
  // Per-instance state — independent for each createMdsLoader() call.
  // The transformer of each build mode, made at the first call of that mode.
  const lazies = new Map<BuildMode, LazyInit<Transformer>>();
  // The transformer of _setTransformerForTesting: it serves each call and each mode.
  let injected: LazyInit<Transformer> | null = null;
  // The first-seen options and their serialized form. Set once, at the first call that
  // makes a transformer, so the options-drift check only needs to stringify the
  // incoming options once per invocation rather than serializing both objects.
  let captured: { readonly options: MdsPluginOptions; readonly json: string } | null = null;

  /** The transformer of `mode`, made from the first options `options`. */
  async function loadTransformer(options: MdsPluginOptions, mode: BuildMode): Promise<Transformer> {
    const importResult = esmImport();
    // Runtime validation: esmImport() must return a thenable (Promise-like).
    // new Function() bypasses TypeScript's type checker, so the return type
    // annotation is not enforced at runtime. A non-thenable here would cause
    // a silent hang rather than a clear error. (runtime re-validation of a value the type checker cannot see)
    if (
      importResult === null ||
      typeof importResult !== 'object' ||
      typeof (importResult as { then?: unknown }).then !== 'function'
    ) {
      throw new Error(
        'esmImport() did not return a thenable. The new Function() wrapper is broken in this environment.',
      );
    }
    const mod = await importResult;
    if (!isMdsApi(mod)) {
      throw new Error(
        '@mdscript/mds module shape is unexpected: compileFile and init must be functions, and createNetSession a function when present. ' +
          'Check that the installed version is compatible.',
      );
    }
    return createMdsTransformer(mod, options, mode);
  }

  function getLazy(
    options: MdsPluginOptions,
    mode: BuildMode,
    emitWarning: (err: Error) => void,
  ): LazyInit<Transformer> {
    if (captured !== null && JSON.stringify(options) !== captured.json) {
      emitWarning(
        new Error(
          'mds-loader: options changed between invocations but the transformer singleton ' +
            'was already initialised with the original options. The new options will be ignored. ' +
            'Use separate webpack/rspack processes for different option sets.',
        ),
      );
    }
    if (injected !== null) return injected;
    // Capture the serialized options BEFORE starting the async factory. If the
    // factory rejects, the pending promise of the lazy value is cleared but the lazy
    // value itself and the captured options stay, so a subsequent invocation
    // correctly detects option drift even on a retry path.
    captured ??= { options, json: JSON.stringify(options) };
    const first = captured.options;
    let lazy = lazies.get(mode);
    if (lazy === undefined) {
      lazy = new LazyInit(() => loadTransformer(first, mode));
      lazies.set(mode, lazy);
    }
    // LazyInit retries the factory on each getLazy().get() call after a
    // rejection — there is no internal attempt cap. This is intentional:
    // retry-on-reject lets a transient @mdscript/mds import failure self-heal
    // on the next bundler invocation. The bound is external (one retry per
    // .mds/.md file per build), not an internal tight loop.
    return lazy;
  }

  async function loader(this: LoaderContext): Promise<void> {
    const callback = this.async();
    try {
      const options = this.getOptions();
      const t = await getLazy(options, loaderMode(this), this.emitWarning.bind(this)).get();
      const result = await t.transform(this.resourcePath);
      for (const dep of result.dependencies) {
        this.addDependency(dep);
      }
      for (const warning of result.warnings) {
        this.emitWarning(new Error(warning));
      }
      callback(null, result.code);
    } catch (err) {
      const formatted = formatMdsError(err, this.resourcePath);
      callback(new Error(formatted.message));
    }
  }

  function _resetForTesting(): void {
    for (const lazy of lazies.values()) lazy.reset();
    lazies.clear();
    injected?.reset();
    injected = null;
    captured = null;
  }

  function _setTransformerForTesting(t: Transformer | null): void {
    if (t === null) {
      // Delegate to the single teardown source of truth so both paths stay
      // in sync if new per-instance state is added in the future.
      _resetForTesting();
      return;
    }
    // Inject a pre-built transformer without going through esmImport().
    // The captured options are intentionally left as-is: if a transformer was
    // already live, its serialized options remain; if the instance is fresh,
    // nothing is captured (no real loader invocation yet). Call
    // _resetForTesting() first if you need a clean slate before injection.
    injected = new LazyInit(async () => t);
  }

  return { loader, _resetForTesting, _setTransformerForTesting };
}
