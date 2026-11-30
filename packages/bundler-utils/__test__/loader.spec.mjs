/**
 * Unit tests for createMdsLoader() factory (bundler-utils/src/loader.ts).
 *
 * Coverage:
 *  T-C3: factory shape, per-instance isolation, real-import() CJS path
 *  T-C5: vars forwarding, options-changed warning, identical-options no-warning
 *  T-P3: init() called once across N transforms (warm reuse)
 *  #405: the build mode of a loader context (the watch flag of the compiler)
 *
 * All tests are cross-OS (no watcher, no filesystem events). The build mode tests bind
 * a listener on 127.0.0.1:0 in this process.
 */
import { test, describe, beforeEach, afterEach } from 'node:test';
import assert from 'node:assert/strict';
import { rmSync } from 'node:fs';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createMdsLoader } from '../dist/index.js';
import { REPEATED_REFUSAL, exportOf, listen, postEntry, postNetwork, project } from './net-harness.mjs';

const __dirname = dirname(fileURLToPath(import.meta.url));
const SIMPLE_MDS = resolve(__dirname, '../../mds/__test__/fixtures/simple.mds');

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/**
 * Build a minimal LoaderContext mock suitable for the loader function.
 */
function createLoaderContext(resourcePath, overrides = {}) {
  const addedDeps = [];
  const emittedWarnings = [];
  let callbackResult = null;

  const ctx = {
    resourcePath,
    getOptions() { return {}; },
    addDependency(dep) { addedDeps.push(dep); },
    emitWarning(err) { emittedWarnings.push(err); },
    async() {
      return (err, content) => {
        callbackResult = { err, content };
      };
    },
    get addedDeps() { return addedDeps; },
    get emittedWarnings() { return emittedWarnings; },
    get callbackResult() { return callbackResult; },
    ...overrides,
  };
  return ctx;
}

/**
 * Build a minimal mock MdsApi.
 * @param {object} [overrides]
 * @returns {{ mdsApi: object, initCallCount: () => number, compileCallCount: () => number }}
 */
function createMockMdsApi(overrides = {}) {
  let initCalls = 0;
  let compileCalls = 0;

  const mdsApi = {
    async init() { initCalls++; },
    async compileFile(path, _options) {
      compileCalls++;
      return {
        kind: 'markdown',
        output: `compiled:${path}`,
        warnings: [],
        dependencies: [],
      };
    },
    ...overrides,
  };

  return {
    mdsApi,
    initCallCount() { return initCalls; },
    compileCallCount() { return compileCalls; },
  };
}

// ---------------------------------------------------------------------------
// T-C3: Factory shape and per-instance isolation
// ---------------------------------------------------------------------------
describe('createMdsLoader — T-C3: factory shape', () => {
  test('factory returns object with exactly loader, _resetForTesting, _setTransformerForTesting', () => {
    const instance = createMdsLoader();
    const keys = Object.keys(instance).sort();
    assert.deepEqual(
      keys,
      ['_resetForTesting', '_setTransformerForTesting', 'loader'].sort(),
      'factory must return exactly these three keys',
    );
    assert.equal(typeof instance.loader, 'function', 'loader must be a function');
    assert.equal(typeof instance._resetForTesting, 'function', '_resetForTesting must be a function');
    assert.equal(typeof instance._setTransformerForTesting, 'function', '_setTransformerForTesting must be a function');
  });

  test('two factory instances with distinct mock transformers do NOT cross-contaminate', async () => {
    const { loader: loaderA, _setTransformerForTesting: setA, _resetForTesting: resetA } = createMdsLoader();
    const { loader: loaderB, _setTransformerForTesting: setB, _resetForTesting: resetB } = createMdsLoader();

    const sentinelA = {
      shouldTransform() { return true; },
      async transform(_id) {
        return { code: 'export default "sentinel-A";', warnings: [], dependencies: [] };
      },
    };
    const sentinelB = {
      shouldTransform() { return true; },
      async transform(_id) {
        return { code: 'export default "sentinel-B";', warnings: [], dependencies: [] };
      },
    };

    setA(sentinelA);
    setB(sentinelB);

    const ctxA = createLoaderContext(SIMPLE_MDS);
    const ctxB = createLoaderContext(SIMPLE_MDS);
    await loaderA.call(ctxA);
    await loaderB.call(ctxB);

    assert.ok(
      ctxA.callbackResult.content.includes('sentinel-A'),
      `loaderA should use sentinelA, got: ${ctxA.callbackResult.content}`,
    );
    assert.ok(
      ctxB.callbackResult.content.includes('sentinel-B'),
      `loaderB should use sentinelB, got: ${ctxB.callbackResult.content}`,
    );
    assert.ok(
      !ctxA.callbackResult.content.includes('sentinel-B'),
      'loaderA must NOT see sentinelB output',
    );
    assert.ok(
      !ctxB.callbackResult.content.includes('sentinel-A'),
      'loaderB must NOT see sentinelA output',
    );

    resetA();
    resetB();
  });

  test('T-C3 real-import() CJS path: compiles simple.mds without injected transformer', async () => {
    // This test exercises the moved new Function() shim in loader.ts.
    // No mock transformer is injected — the real @mdscript/mds must be loaded
    // dynamically via the CJS-safe esmImport wrapper.
    // FALLBACK GATE: if this test fails, the factory extraction is broken and
    // the fallback (duplicate source in rspack-loader) must be taken instead.
    const { loader, _resetForTesting } = createMdsLoader();
    _resetForTesting();

    const ctx = createLoaderContext(SIMPLE_MDS);
    await loader.call(ctx);

    assert.equal(ctx.callbackResult.err, null, 'real-import() path must not error');
    assert.ok(
      typeof ctx.callbackResult.content === 'string' &&
        ctx.callbackResult.content.includes('export default'),
      `real-import() path must return compiled JS module, got: ${ctx.callbackResult.content}`,
    );

    _resetForTesting();
  });
});

// ---------------------------------------------------------------------------
// T-C5: vars forwarding, options-changed warning, identical-options no-warning
// ---------------------------------------------------------------------------
describe('createMdsLoader — T-C5: options semantics', () => {
  let loaderInstance;

  beforeEach(() => {
    loaderInstance = createMdsLoader();
  });

  afterEach(() => {
    loaderInstance._resetForTesting();
  });

  test('vars forwarded to compileFile verbatim', async () => {
    let capturedVars;

    const { mdsApi } = createMockMdsApi({
      async compileFile(_path, options) {
        capturedVars = options?.vars;
        return { kind: 'markdown', output: 'ok', warnings: [], dependencies: [] };
      },
    });

    // We need to inject the mock MDS API via the transformer for this test.
    // Use _setTransformerForTesting with a transformer built from our mock MDS.
    const { createMdsTransformer } = await import('../dist/index.js');
    const vars = { env: 'production', version: 42 };
    const transformer = createMdsTransformer(mdsApi, { vars });
    loaderInstance._setTransformerForTesting(transformer);

    const ctx = createLoaderContext(SIMPLE_MDS);
    await loaderInstance.loader.call(ctx);

    assert.deepEqual(capturedVars, vars, 'vars must be forwarded verbatim to compileFile');
  });

  test('vars absent from compileFile when not set in options', async () => {
    let capturedOptions;

    const { mdsApi } = createMockMdsApi({
      async compileFile(_path, options) {
        capturedOptions = options;
        return { kind: 'markdown', output: 'ok', warnings: [], dependencies: [] };
      },
    });

    const { createMdsTransformer } = await import('../dist/index.js');
    const transformer = createMdsTransformer(mdsApi); // no vars
    loaderInstance._setTransformerForTesting(transformer);

    const ctx = createLoaderContext(SIMPLE_MDS);
    await loaderInstance.loader.call(ctx);

    // When no vars set, options passed to compileFile should be undefined
    assert.equal(capturedOptions, undefined, 'options should be undefined when no vars set');
  });

  test('options-changed warning fires once on second call with different options', async () => {
    const { loader, _resetForTesting } = createMdsLoader();
    _resetForTesting();

    // First invocation with vars: { env: 'prod' }
    const ctx1 = createLoaderContext(SIMPLE_MDS, {
      getOptions() { return { vars: { env: 'prod' } }; },
    });
    await loader.call(ctx1);
    assert.equal(ctx1.emittedWarnings.length, 0, 'no warning on first call');

    // Second invocation with different options
    const ctx2 = createLoaderContext(SIMPLE_MDS, {
      getOptions() { return { vars: { env: 'dev' } }; },
    });
    await loader.call(ctx2);
    assert.equal(ctx2.emittedWarnings.length, 1, 'should warn once when options differ');
    assert.ok(
      ctx2.emittedWarnings[0].message.includes('options changed between invocations'),
      `warning message should describe the problem, got: ${ctx2.emittedWarnings[0].message}`,
    );

    _resetForTesting();
  });

  test('identical options across calls produce no warning', async () => {
    const { loader, _resetForTesting } = createMdsLoader();
    _resetForTesting();

    const makeCtx = () => createLoaderContext(SIMPLE_MDS, {
      getOptions() { return { vars: { env: 'prod' } }; },
    });

    await loader.call(makeCtx());
    const ctx2 = makeCtx();
    await loader.call(ctx2);
    assert.equal(ctx2.emittedWarnings.length, 0, 'identical options should not warn');

    _resetForTesting();
  });
});

// ---------------------------------------------------------------------------
// T-P3: init() called once across N transforms (warm reuse)
// ---------------------------------------------------------------------------
describe('createMdsLoader — T-P3: init warm reuse', () => {
  let loaderInstance;

  beforeEach(() => {
    loaderInstance = createMdsLoader();
  });

  afterEach(() => {
    loaderInstance._resetForTesting();
  });

  test('init() called exactly once across multiple transform() calls', async () => {
    const { mdsApi, initCallCount } = createMockMdsApi();
    const { createMdsTransformer } = await import('../dist/index.js');
    const transformer = createMdsTransformer(mdsApi);
    loaderInstance._setTransformerForTesting(transformer);

    const N = 5;
    for (let i = 0; i < N; i++) {
      const ctx = createLoaderContext(SIMPLE_MDS);
      await loaderInstance.loader.call(ctx);
      assert.equal(ctx.callbackResult.err, null, `call ${i + 1} should not error`);
    }

    assert.equal(initCallCount(), 1, `init() must be called exactly once across ${N} transforms`);
  });
});

// ---------------------------------------------------------------------------
// #405: the build mode — only a compile of a root compiler with no watch is a one-time build
// ---------------------------------------------------------------------------
describe('createMdsLoader — the build mode', () => {
  /**
   * A compiler double with the watch flag `watchMode`. Its root compiler is `root`, or
   * itself when `root` is absent, as webpack and rspack set it.
   */
  function compilerOf(watchMode, root) {
    const compiler = { watchMode };
    compiler.root = root ?? compiler;
    return compiler;
  }

  /**
   * Run `loader` on `file` with the plugin options `options` and the compiler `compiler`
   * (no `_compiler` field when `undefined`). Return the module code, or the error message.
   */
  async function runLoader(loader, file, options, compiler) {
    const ctx = createLoaderContext(file, {
      getOptions() { return options; },
      ...(compiler === undefined ? {} : { _compiler: compiler }),
    });
    await loader.call(ctx);
    const { err, content } = ctx.callbackResult;
    return err ? { error: err.message } : { code: content };
  }

  /** A listener and a project with one POST entry `main.mds`, both ended by `t.after`. */
  async function postFixture(t) {
    const server = await listen();
    t.after(() => server.close());
    const dir = project({ 'main.mds': postEntry(`${server.origin}/a`) });
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    return { server, file: join(dir, 'main.mds') };
  }

  test('a watch, a child compiler of a watch, a compiler with no root and no compiler refuse a POST; control: a root compiler with no watch sends one', async (t) => {
    const { server, file } = await postFixture(t);
    const options = { network: postNetwork(server.origin) };
    const repeated = [
      ['no compiler', undefined],
      ['a watch', compilerOf(true)],
      ['a child compiler of a watch', compilerOf(false, compilerOf(true))],
      ['a compiler with no root', { watchMode: false }],
      ['a compiler with no watch flag', compilerOf(undefined)],
    ];
    for (const [label, compiler] of repeated) {
      const { loader } = createMdsLoader();
      const outcome = await runLoader(loader, file, options, compiler);
      assert.equal(outcome.code, undefined, `${label}: the loader fails`);
      assert.ok(outcome.error.includes(REPEATED_REFUSAL), `${label}: ${outcome.error}`);
    }
    assert.equal(server.connections(), 0, 'a repeated build opens no connection');

    // Control: a root compiler with no watch is a one-time build, and sends one POST.
    const { loader } = createMdsLoader();
    const outcome = await runLoader(loader, file, options, compilerOf(false));
    assert.ok(outcome.code?.includes(exportOf('1\n')), `control: ${outcome.error}`);
    assert.equal(server.posts(), 1, 'control: a one-time build sends one POST');
  });

  test('a loader keeps one network session over the calls of a watch; control: a new loader sends again', async (t) => {
    const { server, file } = await postFixture(t);
    const options = { network: postNetwork(server.origin, true) };
    const { loader } = createMdsLoader();
    for (let call = 1; call <= 3; call += 1) {
      const outcome = await runLoader(loader, file, options, compilerOf(true));
      assert.ok(outcome.code?.includes(exportOf('1\n')), `call ${call}: ${outcome.error}`);
    }
    assert.equal(server.posts(), 1, 'three calls of one watch send one POST');

    // Control: a new loader has its own session, so it sends once more.
    const other = createMdsLoader();
    assert.ok((await runLoader(other.loader, file, options, compilerOf(true))).code?.includes(exportOf('1\n')));
    assert.equal(server.posts(), 2, 'control: a new loader sends again');
  });

  test('a one-time call and then a watch call of one loader: the watch call refuses a POST', async (t) => {
    const { server, file } = await postFixture(t);
    const options = { network: postNetwork(server.origin) };
    const { loader } = createMdsLoader();
    const once = await runLoader(loader, file, options, compilerOf(false));
    assert.ok(once.code?.includes(exportOf('1\n')), `the one-time call compiles: ${once.error}`);
    assert.equal(server.posts(), 1, 'the one-time call sends one POST');

    const watch = await runLoader(loader, file, options, compilerOf(true));
    assert.equal(watch.code, undefined, 'the watch call fails');
    assert.ok(watch.error.includes(REPEATED_REFUSAL), watch.error);
    assert.equal(server.connections(), 1, 'the watch call opens no connection');
  });
});
