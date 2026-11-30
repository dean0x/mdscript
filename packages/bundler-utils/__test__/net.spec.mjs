/**
 * The bundler adapters give the `network` option of the plugin to `compileFile` (#405).
 * Tests: TP-84, TP-96 and TP-99 (bundler parts), TP-120, and the build mode of each
 * adapter: TP-103 (vite part), TP-136 (plugin part) and TP-137.
 *
 * Each leg of TP-84 to TP-120 runs the vite and rollup plugins and the webpack and rspack
 * loaders on real @mdscript/mds under one backend, in its own child process: the backend
 * is chosen once per process (the harness of data-deps.spec.mjs). Each listener binds
 * 127.0.0.1:0 in this process, so the child runs asynchronously: a sync spawn stops the
 * event loop of this process, and then no listener can answer. The build mode tests run
 * real Vite, Rollup, webpack and rspack builds in this process, with the default backend.
 * Every listener, temp directory, child process and dev server ends in a `finally` block.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createMdsTransformer, formatMdsError } from '../dist/index.js';
import { REPEATED_REFUSAL, exportOf, listen, postEntry, postNetwork, project, reply } from './net-harness.mjs';

const __dirname = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(__dirname, '../../..');
const urlOf = (relative) => pathToFileURL(join(REPO_ROOT, relative)).href;
const URLS = {
  mds: urlOf('packages/mds/dist/node.js'),
  vite: urlOf('packages/vite-plugin/dist/index.js'),
  rollup: urlOf('packages/rollup-plugin/dist/index.js'),
  webpack: urlOf('packages/webpack-loader/dist/index.js'),
  rspack: urlOf('packages/rspack-loader/dist/index.js'),
};
const ADAPTERS = ['vite', 'rollup', 'webpack', 'rspack'];
const BACKENDS = ['native', 'wasm'];

/** The text of a compile with a URL entry and no network option. */
const DENIED = 'network access denied for data entries:';
/** The text of the refusals of a narrower grant. */
const NOT_LISTED = 'allow-list: the origin is not in the allow list';
const NOT_OPTED_IN = 'import-opt-in: a network entry of an imported module needs the import opt-in';
const UNKNOWN_KEY =
  'invalid options: network: unknown option key "allowImport"; recognised keys are: allow, allowImports, secrets, ' +
  'allowMethods, repeatedBuild, allowRepeatedMethods, strictOrigins';

/**
 * The child script. For each call `{ entry, options }`, it runs the four adapters on
 * `entry` with the plugin options `options`, and keeps the module code and the watched
 * files of each adapter, or the message and the stack of its error.
 */
const CHILD = `
  const urls = JSON.parse(process.env.MDS_TEST_URLS);
  const mds = await import(urls.mds);
  await mds.init();
  const plugins = { vite: (await import(urls.vite)).default, rollup: (await import(urls.rollup)).default };
  const loaders = { webpack: await import(urls.webpack), rspack: await import(urls.rspack) };
  const failure = (err) => ({ error: String(err && err.message), stack: String(err && err.stack) });
  const outcomes = [];
  for (const call of JSON.parse(process.env.MDS_TEST_CALLS)) {
    const outcome = {};
    for (const name of ['vite', 'rollup']) {
      const watched = [];
      const ctx = {
        warn() {},
        addWatchFile(id) { watched.push(id); },
        error(message) { throw new Error(message); },
      };
      try {
        const plugin = plugins[name](call.options);
        await plugin.buildStart.call(ctx);
        const result = await plugin.transform.call(ctx, '', call.entry);
        outcome[name] = { code: result.code, watched };
      } catch (err) {
        outcome[name] = failure(err);
      }
    }
    for (const name of ['webpack', 'rspack']) {
      const loader = loaders[name];
      loader._resetForTesting();
      const watched = [];
      let result = { error: 'the loader gave no result' };
      await loader.default.call({
        resourcePath: call.entry,
        getOptions() { return call.options === undefined ? {} : call.options; },
        addDependency(dep) { watched.push(dep); },
        emitWarning() {},
        async() { return (err, code) => { result = err ? failure(err) : { code, watched }; }; },
      });
      outcome[name] = result;
    }
    outcomes.push(outcome);
  }
  process.stdout.write(JSON.stringify({ backend: mds.getBackend(), outcomes }));
`;

/**
 * Run `calls` through the four adapters with `backend`, in a child process, at most
 * 60 s. Return one outcome for each call: the result of each adapter by name.
 */
async function runAdapters(backend, calls) {
  const env = {
    ...process.env,
    MDS_BACKEND: backend,
    MDS_TEST_URLS: JSON.stringify(URLS),
    MDS_TEST_CALLS: JSON.stringify(calls),
  };
  let child;
  try {
    const stdout = await new Promise((resolveRun, reject) => {
      child = execFile(
        process.execPath,
        ['--input-type=module', '-e', CHILD],
        { cwd: REPO_ROOT, env, timeout: 60000, killSignal: 'SIGKILL', encoding: 'utf8' },
        (error, out, stderr) => (error ? reject(Object.assign(error, { stderr })) : resolveRun(out)),
      );
    });
    const result = JSON.parse(stdout);
    // A leg that fell back to the other backend would test one backend twice.
    assert.equal(result.backend, backend, `the ${backend} leg runs the ${backend} backend`);
    return result.outcomes;
  } finally {
    child?.kill('SIGKILL');
  }
}

/** One URL entry `a` at `url`, rendered as `{{a.n}}`. */
const entry = (url) => `---\ndata:\n  a:\n    url: "${url}"\n---\n{{a.n}}\n`;

/** The default export string of an emitted module. */
function defaultExport(code) {
  const line = code.split('\n')[0];
  assert.ok(line.startsWith('export default "'), 'a string default export');
  return JSON.parse(line.slice('export default '.length, -1));
}

/** The emitted `export const metadata = {...};` literal. */
function metadataOf(code) {
  const line = code.split('\n').find((l) => l.startsWith('export const metadata = '));
  assert.ok(line, 'a metadata export line');
  return JSON.parse(line.slice('export const metadata = '.length, -1));
}

/** The error message of each adapter of `outcome`, with no module code. */
function errorsOf(outcome, label) {
  return ADAPTERS.map((name) => {
    const result = outcome[name];
    assert.equal(result.code, undefined, `${label}: ${name} must fail`);
    return { name, message: result.error, stack: result.stack };
  });
}

// ---------------------------------------------------------------------------
// TP-84: no network option, no connection
// ---------------------------------------------------------------------------

for (const backend of BACKENDS) {
  test(`TP-84 (bundler part, ${backend}): with no network option no adapter opens a connection; control: with it, each sends once`, async () => {
    const server = await listen();
    const dir = project({ 'main.mds': `---\ndata:\n  a:\n    url: "${server.origin}/a"\n---\n{{a.n}} {{who}}\n` });
    try {
      const main = join(dir, 'main.mds');
      const shapes = [undefined, {}, { vars: { who: 'Ada' } }, { network: null }];
      const outcomes = await runAdapters(backend, shapes.map((options) => ({ entry: main, options })));
      for (const [index, outcome] of outcomes.entries()) {
        for (const { name, message } of errorsOf(outcome, JSON.stringify(shapes[index]) ?? 'no options')) {
          assert.ok(message.startsWith(DENIED), `${name}: ${message}`);
          assert.ok(message.includes('entry "a"'), `${name}: ${message}`);
        }
      }
      assert.equal(server.connections(), 0, 'no option opens no connection');

      // Control: with the option, each adapter sends once. The vars go with it.
      const network = { allow: [server.origin] };
      const [sent] = await runAdapters(backend, [{ entry: main, options: { vars: { who: 'Ada' }, network } }]);
      for (const name of ADAPTERS) {
        assert.equal(defaultExport(sent[name].code ?? assert.fail(sent[name].error)), '1 Ada\n', name);
      }
      assert.equal(server.connections(), ADAPTERS.length, 'each adapter sends once');
    } finally {
      rmSync(dir, { recursive: true, force: true });
      await server.close();
    }
  });
}

// ---------------------------------------------------------------------------
// TP-96: a response value in a failed URL
// ---------------------------------------------------------------------------

/** A template whose second URL holds a value of the first response, and gets 404. */
async function markerFixture(marker) {
  const first = await listen((_req, res) => reply(res, `{"x": "${marker}"}`));
  const second = await listen((_req, res) => reply(res, '', 404));
  const template = `${second.origin}/b/{{a.x}}`;
  const dir = project({
    'main.mds': `---\ndata:\n  a:\n    url: "${first.origin}/a"\n  b:\n    url: "${template}"\n---\n{{b.n}}\n`,
  });
  return {
    first,
    second,
    template,
    main: join(dir, 'main.mds'),
    network: { allow: [first.origin, second.origin] },
    async close() {
      rmSync(dir, { recursive: true, force: true });
      await first.close();
      await second.close();
    },
  };
}

test('TP-96 (bundler part): the FormattedError of a next URL that gets 404 holds no response value; control: it names the URL template', async () => {
  const MARKER = 'marker-from-response-405';
  const fixture = await markerFixture(MARKER);
  try {
    const mds = await import('../../mds/dist/node.js');
    const transformer = createMdsTransformer(mds, { network: fixture.network });
    let formatted;
    try {
      await transformer.transform(fixture.main);
      assert.fail('expected a rejection');
    } catch (err) {
      formatted = formatMdsError(err, fixture.main);
    }
    const holds = (text) => text.includes(MARKER);
    // Check for the value first, with fixed messages.
    assert.equal(holds(formatted.message), false, 'the message holds no response value');
    assert.equal(holds(String(formatted.frame ?? '')), false, 'the frame holds no response value');
    assert.equal(holds(JSON.stringify(formatted)), false, 'no field holds a response value');
    // Control: the check finds a planted value, and the message names the template.
    assert.equal(holds(formatted.message + MARKER), true, 'control: the check finds a planted value');
    assert.ok(formatted.message.includes(`URL "${fixture.template}"`), 'the error names the URL template');
    assert.equal(formatted.id, fixture.main);
    // Control: the second listener got the value in its path.
    assert.deepEqual(fixture.second.paths, [`/b/${MARKER}`]);
  } finally {
    await fixture.close();
  }
});

for (const backend of BACKENDS) {
  test(`TP-96 (bundler part, ${backend}): the error of each adapter holds no response value; control: it names the URL template`, async () => {
    const MARKER = 'marker-from-response-405';
    const fixture = await markerFixture(MARKER);
    try {
      const [outcome] = await runAdapters(backend, [{ entry: fixture.main, options: { network: fixture.network } }]);
      const errors = errorsOf(outcome, 'a 404 next URL');
      // Check for the value first, with fixed messages.
      for (const { name, message, stack } of errors) {
        assert.equal(`${message} ${stack}`.includes(MARKER), false, `${name}: an error shows no response value`);
      }
      for (const { name, message } of errors) {
        assert.ok(message.includes(`URL "${fixture.template}"`), `${name}: the error names the URL template`);
      }
      // Control: the second listener got the value in its path, once from each adapter.
      assert.deepEqual(fixture.second.paths, Array(ADAPTERS.length).fill(`/b/${MARKER}`));
    } finally {
      await fixture.close();
    }
  });
}

// ---------------------------------------------------------------------------
// TP-99: the grant narrows what each adapter sends
// ---------------------------------------------------------------------------

for (const backend of BACKENDS) {
  test(`TP-99 (bundler part, ${backend}): a narrower allow list or no import opt-in refuses, and an unknown network key fails; control: the wider grant sends once`, async () => {
    const server = await listen();
    const dir = project({
      'main.mds': entry(`${server.origin}/a`),
      'uses-lib.mds': '@import "./lib.mds" as lib\n@include lib\n',
      'lib.mds': entry(`${server.origin}/lib`),
    });
    try {
      const main = join(dir, 'main.mds');
      const usesLib = join(dir, 'uses-lib.mds');
      const allow = [server.origin];
      const refusals = [
        [{ entry: main, options: { network: { allow: [`http://127.0.0.1:${server.port + 1}`] } } }, NOT_LISTED],
        [{ entry: usesLib, options: { network: { allow } } }, NOT_OPTED_IN],
        [{ entry: usesLib, options: { network: { allow, allowImports: false } } }, NOT_OPTED_IN],
        [{ entry: main, options: { network: { allow, allowImport: true } } }, UNKNOWN_KEY],
      ];
      const outcomes = await runAdapters(backend, refusals.map(([call]) => call));
      for (const [index, outcome] of outcomes.entries()) {
        const [call, text] = refusals[index];
        for (const { name, message } of errorsOf(outcome, JSON.stringify(call.options))) {
          assert.ok(message.includes(text), `${name}: ${message}`);
        }
      }
      assert.equal(server.connections(), 0, 'a refused grant opens no connection');

      // Control: the wider grant sends once from each adapter.
      const [direct, imported] = await runAdapters(backend, [
        { entry: main, options: { network: { allow } } },
        { entry: usesLib, options: { network: { allow, allowImports: true } } },
      ]);
      for (const name of ADAPTERS) {
        assert.equal(defaultExport(direct[name].code ?? assert.fail(direct[name].error)), '1\n', name);
        assert.equal(defaultExport(imported[name].code ?? assert.fail(imported[name].error)), '1\n', name);
      }
      assert.equal(server.connections(), 2 * ADAPTERS.length);
      assert.deepEqual(
        [...server.paths].sort(),
        [...Array(ADAPTERS.length).fill('/a'), ...Array(ADAPTERS.length).fill('/lib')],
      );
    } finally {
      rmSync(dir, { recursive: true, force: true });
      await server.close();
    }
  });
}

// ---------------------------------------------------------------------------
// TP-120: the metadata literal and the dependencies hold no URL and no secret name
// ---------------------------------------------------------------------------

for (const backend of BACKENDS) {
  test(`TP-120 (${backend}): metadata and dependencies hold no URL template, expanded URL or secret name; control: the data file is listed`, async () => {
    const SECRET_NAME = 'SECRET_NAME_405';
    const SECRET_VALUE = 'planted-bundler-secret-value';
    const server = await listen((req, res) => reply(res, req.url === '/a' ? '{"x": "v405"}' : '{"n": 2}'));
    const template = `${server.origin}/b/{{a.x}}`;
    const expanded = `${server.origin}/b/v405`;
    // The vars replay the entry `gh`, so its request is never sent.
    const secretOrigin = `https://127.0.0.1:${server.port}`;
    const dir = project({
      'conf/site.json': '{"name": "Ada"}\n',
      'main.mds':
        '---\ndata:\n  site: ./conf/site.json\n' +
        `  a:\n    url: "${server.origin}/a"\n` +
        `  b:\n    url: "${template}"\n` +
        `  gh:\n    url: "${secretOrigin}/user"\n    headers:\n` +
        `      Authorization: {secret: ${SECRET_NAME}, prefix: 'Bearer '}\n` +
        '---\n{{b.n}} {{site.name}} {{gh.login}}\n',
    });
    try {
      const data = join(dir, 'conf', 'site.json');
      const options = {
        vars: { gh: { login: 'ada' } },
        network: {
          allow: [server.origin, secretOrigin],
          secrets: { [SECRET_NAME]: { value: SECRET_VALUE, origin: secretOrigin } },
        },
      };
      const [outcome] = await runAdapters(backend, [{ entry: join(dir, 'main.mds'), options }]);
      const forbidden = [template, expanded, `127.0.0.1:${server.port}`, SECRET_NAME, SECRET_VALUE];
      const holds = (text) => forbidden.filter((value) => text.includes(value));
      for (const name of ADAPTERS) {
        const result = outcome[name];
        assert.equal(defaultExport(result.code ?? assert.fail(result.error)), '2 Ada ada\n', name);
        const metadata = metadataOf(result.code);
        // Check for the values first, with fixed messages.
        assert.deepEqual(holds(JSON.stringify(metadata)), [], `${name}: the metadata holds no URL or secret name`);
        assert.deepEqual(holds(JSON.stringify(result.watched)), [], `${name}: the dependencies hold no URL or secret name`);
        // Control: the check finds each planted value.
        assert.deepEqual(holds(forbidden.join(' ')), forbidden, 'control: the check finds each planted value');
        // Control: the data file of the same template is listed.
        assert.deepEqual(metadata.dependencies, ['conf/site.json'], `${name}: metadata dependencies`);
        assert.deepEqual(result.watched, [data], `${name}: watched files`);
      }
      // Two requests from each adapter; the replayed entry sends nothing.
      assert.equal(server.connections(), 2 * ADAPTERS.length);
    } finally {
      rmSync(dir, { recursive: true, force: true });
      await server.close();
    }
  });
}

// ---------------------------------------------------------------------------
// TP-103 (vite part), TP-136 (plugin part) and TP-137: the build mode of each adapter
// ---------------------------------------------------------------------------

/** The `require` of the adapter package `name`: it resolves the bundlers of its own dev dependencies. */
const requireOf = (name) => createRequire(join(REPO_ROOT, 'packages', name, 'package.json'));
/** Import `specifier` as the adapter package `name` resolves it. */
const importOf = (name, specifier) => import(pathToFileURL(requireOf(name).resolve(specifier)).href);
/** The CommonJS build of the loader package `name`: webpack and rspack load a loader by its path. */
const loaderPath = (name) => join(REPO_ROOT, 'packages', name, 'dist-cjs', 'index.js');

/** The outcome of `run`: the module code that it gives, or its error message. */
async function outcomeOf(run) {
  try {
    return { code: await run() };
  } catch (err) {
    return { error: String(err?.message) };
  }
}

/**
 * A Vite dev server on `dir` with the plugin options `options`. It opens no port, no
 * socket server and no file watcher: a test changes a file and asks for the module again.
 */
async function viteDevServer(vite, dir, options) {
  const { default: mdsPlugin } = await import(URLS.vite);
  return vite.createServer({
    root: dir,
    configFile: false,
    cacheDir: join(dir, '.vite'),
    logLevel: 'silent',
    appType: 'custom',
    plugins: [mdsPlugin(options)],
    optimizeDeps: { noDiscovery: true, include: [] },
    server: { middlewareMode: true, ws: false, watch: null },
  });
}

/** Write `text` to `file`, and ask the dev server `dev` for `/main.mds` again. */
function devTransform(dev, file, text) {
  writeFileSync(file, text);
  dev.moduleGraph.invalidateAll();
  return outcomeOf(async () => {
    const result = await dev.transformRequest('/main.mds');
    if (result == null) throw new Error('the dev server gave no module');
    return result.code;
  });
}

/** A one-time Vite build of `main` with the plugin options `options`. It writes no file. */
async function viteBuild(vite, dir, main, options) {
  const { default: mdsPlugin } = await import(URLS.vite);
  await vite.build({
    root: dir,
    configFile: false,
    cacheDir: join(dir, '.vite'),
    logLevel: 'silent',
    plugins: [mdsPlugin(options)],
    build: { write: false, rolldownOptions: { input: main } },
  });
}

/** A one-time Rollup build of `main` with the plugin options `options`. It writes no file. */
async function rollupBuild(main, options) {
  const { rollup } = requireOf('rollup-plugin')('rollup');
  const { default: mdsPlugin } = await import(URLS.rollup);
  const bundle = await rollup({ input: main, plugins: [mdsPlugin(options)], onwarn() {} });
  try {
    await bundle.generate({ format: 'es' });
  } finally {
    await bundle.close();
  }
}

/** The config of a one-time webpack or rspack build of `main` with the loader package `name`. */
function loaderConfig(dir, main, name, options) {
  return {
    context: dir,
    entry: main,
    mode: 'none',
    devtool: false,
    target: 'node',
    output: { path: join(dir, `out-${name}`) },
    module: { rules: [{ test: /\.mds$/, use: [{ loader: loaderPath(name), options }] }] },
  };
}

/** Run the webpack or rspack `compiler` once, then close it. Reject when the build has errors. */
async function runOnce(compiler) {
  try {
    const stats = await new Promise((done, fail) => compiler.run((err, result) => (err ? fail(err) : done(result))));
    if (stats.hasErrors()) throw new Error(stats.toString({ all: false, errors: true }));
  } finally {
    await new Promise((done) => compiler.close(() => done()));
  }
}

/**
 * Run the loader module `loader` once on `entry` with the loader options `options` and
 * the compiler `compiler` (no `_compiler` field when `undefined`): the module code, or
 * the error message. The loader state is reset first.
 */
async function loaderOutcome(loader, entry, options, compiler) {
  loader._resetForTesting();
  let outcome = { error: 'the loader gave no result' };
  await loader.default.call({
    resourcePath: entry,
    getOptions() { return options; },
    addDependency() {},
    emitWarning() {},
    async() { return (err, code) => { outcome = err ? { error: err.message } : { code }; }; },
    ...(compiler === undefined ? {} : { _compiler: compiler }),
  });
  return outcome;
}

test('TP-103 (vite part): a Vite dev server refuses a POST on each of three changes and opens no connection; control: a one-time Vite build sends one POST', async () => {
  const vite = await importOf('vite-plugin', 'vite');
  const server = await listen();
  const url = `${server.origin}/a`;
  const dir = project({ 'main.mds': postEntry(url) });
  const main = join(dir, 'main.mds');
  const options = { network: postNetwork(server.origin) };
  let dev;
  try {
    dev = await viteDevServer(vite, dir, options);
    for (let change = 1; change <= 3; change += 1) {
      const outcome = await devTransform(dev, main, postEntry(url, ` change ${change}`));
      assert.equal(outcome.code, undefined, `change ${change}: the transform fails`);
      assert.ok(outcome.error.includes(REPEATED_REFUSAL), `change ${change}: ${outcome.error}`);
    }
    assert.equal(server.connections(), 0, 'a dev server with no separate grant opens no connection');

    // Control: the same plugin options in a one-time build send one POST.
    await viteBuild(vite, dir, main, options);
    assert.equal(server.posts(), 1, 'control: a one-time build sends one POST');
  } finally {
    await dev?.close();
    rmSync(dir, { recursive: true, force: true });
    await server.close();
  }
});

test('TP-136 (plugin part): with the separate grant, a Vite dev server sends one POST over three changes; control: a new dev server sends again', async () => {
  const vite = await importOf('vite-plugin', 'vite');
  const server = await listen();
  const url = `${server.origin}/a`;
  const dir = project({ 'main.mds': postEntry(url) });
  const main = join(dir, 'main.mds');
  const options = { network: postNetwork(server.origin, true) };
  let dev;
  try {
    dev = await viteDevServer(vite, dir, options);
    for (let change = 1; change <= 3; change += 1) {
      const outcome = await devTransform(dev, main, postEntry(url, ` change ${change}`));
      assert.ok(outcome.code?.includes(exportOf(`1 change ${change}\n`)), `change ${change}: ${outcome.error}`);
    }
    assert.equal(server.posts(), 1, 'three changes of one dev server send one POST');
    await dev.close();
    dev = undefined;

    // Control: a new dev server has a new plugin and its own session, so it sends once more.
    dev = await viteDevServer(vite, dir, options);
    const outcome = await devTransform(dev, main, postEntry(url, ' change 4'));
    assert.ok(outcome.code?.includes(exportOf('1 change 4\n')), `control: ${outcome.error}`);
    assert.equal(server.posts(), 2, 'control: a new dev server sends again');
  } finally {
    await dev?.close();
    rmSync(dir, { recursive: true, force: true });
    await server.close();
  }
});

test('TP-137: Rollup in watch mode and each loader in a watch or with no compiler refuse a POST and open no connection; control: a one-time build of each sends one POST', async () => {
  const server = await listen();
  const dir = project({ 'main.mds': postEntry(`${server.origin}/a`) });
  const main = join(dir, 'main.mds');
  const options = { network: postNetwork(server.origin) };
  try {
    const refusals = [];
    const { default: rollupPlugin } = await import(URLS.rollup);
    const plugin = rollupPlugin(options);
    const ctx = {
      meta: { rollupVersion: '4', watchMode: true },
      warn() {},
      addWatchFile() {},
      error(message) { throw new Error(message); },
    };
    await plugin.buildStart.call(ctx);
    refusals.push(['rollup in watch mode', await outcomeOf(async () => (await plugin.transform.call(ctx, '', main)).code)]);
    // A root compiler is its own root (webpack and rspack set it so).
    const watching = { watchMode: true };
    watching.root = watching;
    for (const name of ['webpack', 'rspack']) {
      const loader = await import(URLS[name]);
      try {
        refusals.push([`${name} in a watch`, await loaderOutcome(loader, main, options, watching)]);
        refusals.push([`${name} with no compiler`, await loaderOutcome(loader, main, options, undefined)]);
      } finally {
        loader._resetForTesting();
      }
    }
    for (const [label, outcome] of refusals) {
      assert.equal(outcome.code, undefined, `${label}: the build fails`);
      assert.ok(outcome.error.includes(REPEATED_REFUSAL), `${label}: ${outcome.error}`);
    }
    assert.equal(refusals.length, 5, 'five refused builds');
    assert.equal(server.connections(), 0, 'a refused repeated build opens no connection');

    // Control: a real one-time build of each bundler sends one POST.
    await rollupBuild(main, options);
    assert.equal(server.posts(), 1, 'control: a one-time Rollup build sends one POST');
    const webpack = requireOf('webpack-loader')('webpack');
    await runOnce(webpack(loaderConfig(dir, main, 'webpack-loader', options)));
    assert.equal(server.posts(), 2, 'control: a one-time webpack build sends one POST');
    const { rspack } = await importOf('rspack-loader', '@rspack/core');
    await runOnce(rspack(loaderConfig(dir, main, 'rspack-loader', options)));
    assert.equal(server.posts(), 3, 'control: a one-time rspack build sends one POST');
  } finally {
    rmSync(dir, { recursive: true, force: true });
    await server.close();
  }
});
