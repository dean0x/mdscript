/**
 * The bundler adapters give the `network` option of the plugin to `compileFile` (#405).
 * Tests: TP-84, TP-96 and TP-99 (bundler parts) and TP-120.
 *
 * Each leg runs the vite and rollup plugins and the webpack and rspack loaders on real
 * @mdscript/mds under one backend, in its own child process: the backend is chosen once
 * per process (the harness of data-deps.spec.mjs). Each listener binds 127.0.0.1:0 in
 * this process, so the child runs asynchronously: a sync spawn stops the event loop of
 * this process, and then no listener can answer. Every listener, temp directory and
 * child process ends in a `finally` block.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createMdsTransformer, formatMdsError } from '../dist/index.js';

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
  'invalid options: network: unknown option key "allowImport"; recognised keys are: allow, allowImports, secrets';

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

/** Answer with HTTP `status` and the body `text`. */
function reply(res, text = '{"n": 1}', status = 200) {
  res.writeHead(status, { 'content-length': Buffer.byteLength(text), connection: 'close' });
  res.end(text);
}

/** An HTTP listener on 127.0.0.1:0 that counts connections and keeps the request paths. */
async function listen(handle = (_req, res) => reply(res)) {
  const paths = [];
  const server = http.createServer((req, res) => {
    paths.push(req.url);
    handle(req, res);
  });
  let connections = 0;
  const sockets = new Set();
  server.on('connection', (socket) => {
    connections += 1;
    sockets.add(socket);
    socket.on('error', () => {});
    socket.on('close', () => sockets.delete(socket));
  });
  await new Promise((resolveListen) => server.listen(0, '127.0.0.1', resolveListen));
  const { port } = server.address();
  return {
    port,
    paths,
    origin: `http://127.0.0.1:${port}`,
    connections: () => connections,
    async close() {
      for (const socket of sockets) socket.destroy();
      await new Promise((resolveClose) => server.close(resolveClose));
    },
  };
}

/** A project root (`.mdsroot`) with `files` (relative path to text), removed by the caller. */
function project(files) {
  // The OS form of the path, as both backends give it (see data-deps.spec.mjs).
  const dir = realpathSync.native(mkdtempSync(join(tmpdir(), 'mds-bundler-net-')));
  writeFileSync(join(dir, '.mdsroot'), '');
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, name)), { recursive: true });
    writeFileSync(join(dir, name), text);
  }
  return dir;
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
