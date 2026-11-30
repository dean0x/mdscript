/**
 * The network option of `@mdscript/mds`: `compileAsync`, `compileStep`, `compileFile`
 * with `network`, and the request objects, on both entries and both backends.
 * Tests: TP-84, TP-89, TP-93, TP-94, TP-96, TP-99, TP-101, TP-102, TP-104 (the strict
 * part), TP-116, TP-118, TP-119, TP-121, TP-130 and TP-142 (JS parts).
 *
 * The Node entry runs the native backend in this process. The WASM backend runs in
 * this process through `createWasmBackend` (the Node sender) and the browser entry
 * (the `fetch` sender), and the Node entry with `MDS_BACKEND=wasm` runs in a child
 * process. Each listener binds 127.0.0.1:0 in this process. Every listener, timer and
 * child process ends in a `finally` block.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { execFile } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import util from 'node:util';
import * as node from '../dist/node.js';
import * as browser from '../dist/browser.js';
import { initWasmNode, createWasmBackend } from '../dist/backend/wasm.js';
import { createNativeBackend } from '../dist/backend/native.js';
import { now, sendRequest } from '../dist/net/transport.js';
import { readWasmNetLimits } from '../dist/backend/contract.js';
import { pkgRoot } from './helpers.mjs';

const require = createRequire(import.meta.url);
const addon = require('../../../crates/mds-napi/mds-napi.node');
const CORE = require('../../../crates/mds-napi/__test__/fixtures/step-core.json');
await node.init();
const wasm = await initWasmNode();
browser._initWithModuleForTesting(wasm);
const wasmNode = createWasmBackend(wasm, { kind: 'node' });

/** The run key and the secret value that the tests plant. */
const RUN_KEY = CORE.inputs.runKey;
const PLANTED = CORE.inputs.secretValue;
const START = Object.freeze({ responses: {} });

/** The compileAsync of each surface that runs in this process. */
const ASYNC_SURFACES = [
  ['the Node entry (native)', (source, options) => node.compileAsync(source, options)],
  ['the WASM backend (Node sender)', (source, options) => wasmNode.compileAsync(source, options)],
  ['the browser entry (fetch sender)', (source, options) => browser.compileAsync(source, options)],
];

/** The compileStep of each backend that runs in this process. */
const STEP_SURFACES = [
  ['the Node entry (native)', (source, options, state) => node.compileStep(source, options, state)],
  ['the browser entry (WASM)', (source, options, state) => browser.compileStep(source, options, state)],
];

/** One URL entry `a` at `url`, rendered as `{{a.n}}`. */
const entry = (url) => `---\ndata:\n  a:\n    url: "${url}"\n---\n{{a.n}}\n`;

const base64 = (text) => Buffer.from(text, 'utf8').toString('base64');
const ok = (text) => ({ status: 200, headers: [], body: base64(text) });
const errorForm = (err) => ({ code: err.code, message: err.message, help: err.help ?? null });

/** The error that `fn` throws. */
function thrown(fn) {
  try {
    fn();
  } catch (err) {
    return err;
  }
  assert.fail('expected a throw');
}

/** The error that `promise` rejects with. */
async function rejection(promise) {
  try {
    await promise;
  } catch (err) {
    return err;
  }
  assert.fail('expected a rejection');
}

/** The state that answers each request of the need step `need` with `answer`. */
function answerEach(need, answer, state = START) {
  const responses = { ...state.responses };
  for (const request of need.requests) responses[request.id] = answer;
  return { responses };
}

/** A temp directory with `files` (name to text), removed by the caller. */
function project(files) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'mds-js-net-'));
  for (const [name, text] of Object.entries(files)) fs.writeFileSync(path.join(dir, name), text);
  return dir;
}

/** Answer with HTTP `status` and the body `text`. */
function reply(res, text = '{"n": 1}', status = 200) {
  res.writeHead(status, { 'content-length': Buffer.byteLength(text), connection: 'close' });
  res.end(text);
}

async function start(server, extra) {
  let connections = 0;
  const sockets = new Set();
  server.on('connection', (socket) => {
    connections += 1;
    sockets.add(socket);
    socket.on('error', () => {});
    socket.on('close', () => sockets.delete(socket));
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  return {
    ...extra,
    port,
    origin: `http://127.0.0.1:${port}`,
    connections: () => connections,
    async close() {
      for (const socket of sockets) socket.destroy();
      await new Promise((resolve) => server.close(resolve));
    },
  };
}

/** An HTTP listener on 127.0.0.1:0 that counts connections and keeps the request paths. */
async function listen(handle = (_req, res) => reply(res)) {
  const paths = [];
  const server = http.createServer((req, res) => {
    paths.push(req.url);
    handle(req, res);
  });
  return start(server, { paths });
}

/** A TCP listener on 127.0.0.1:0 that accepts each connection and never answers. */
async function listenSilent() {
  return start(net.createServer(() => {}), {});
}

/**
 * A TCP listener on 127.0.0.1:0 that keeps the first bytes of each connection and
 * answers them with plain text, so a TLS handshake fails.
 */
async function listenNotTls() {
  const received = [];
  const server = net.createServer((socket) => {
    socket.once('data', (chunk) => {
      received.push(chunk);
      socket.end('HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n');
    });
  });
  return start(server, { received: () => Buffer.concat(received) });
}

/**
 * Run `calls` on the Node entry with the WASM backend, in a child process, at most
 * 30 s. Each call is `{ method, input, options }`; each outcome is the output and the
 * remote inputs of the result, or the code, message and help of the error.
 */
async function wasmEntry(calls) {
  const script = `
    import * as mds from './dist/node.js';
    await mds.init();
    const outcomes = [];
    for (const call of JSON.parse(process.env.MDS_TEST_CALLS)) {
      try {
        const result = await mds[call.method](call.input, call.options);
        outcomes.push({ output: result.output, remoteInputs: result.remoteInputs ?? null });
      } catch (err) {
        outcomes.push({ code: err.code, message: err.message, help: err.help ?? null });
      }
    }
    process.stdout.write(JSON.stringify({ backend: mds.getBackend(), outcomes }));
  `;
  const env = { ...process.env, MDS_BACKEND: 'wasm', MDS_TEST_CALLS: JSON.stringify(calls) };
  let child;
  try {
    const stdout = await new Promise((resolve, reject) => {
      child = execFile(
        process.execPath,
        ['--input-type=module', '-e', script],
        { cwd: pkgRoot, env, timeout: 30000, killSignal: 'SIGKILL', encoding: 'utf8' },
        (error, out, stderr) => (error ? reject(Object.assign(error, { stderr })) : resolve(out)),
      );
    });
    const result = JSON.parse(stdout);
    assert.equal(result.backend, 'wasm', 'the child runs the WASM backend');
    return result.outcomes;
  } finally {
    child?.kill('SIGKILL');
  }
}

// ---------------------------------------------------------------------------
// TP-84 and TP-93: no network option, no connection
// ---------------------------------------------------------------------------

test('TP-84 (JS part): with no network option no method opens a connection; control: with it, each sends once', async () => {
  const server = await listen();
  const dir = project({ 'main.mds': entry(`${server.origin}/a`) });
  try {
    assert.equal(node.getBackend(), 'native');
    const source = entry(`${server.origin}/a`);
    const main = path.join(dir, 'main.mds');
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      for (const options of [undefined, {}, { network: null }, { network: undefined }]) {
        const err = await rejection(compileAsync(source, options));
        assert.equal(err.code, 'mds::network_denied', `${name}: ${JSON.stringify(options)}`);
      }
    }
    assert.equal((await rejection(node.compileFile(main))).code, 'mds::network_denied');
    const outcomes = await wasmEntry([
      { method: 'compileAsync', input: source },
      { method: 'compileFile', input: main },
    ]);
    assert.deepEqual(outcomes.map((outcome) => outcome.code), ['mds::network_denied', 'mds::network_denied']);
    assert.equal(server.connections(), 0, 'no option opens no connection');

    // Control: with the option, each surface sends once.
    const network = { allow: [server.origin] };
    let expected = 0;
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      assert.equal((await compileAsync(source, { network })).output, '1\n', name);
      expected += 1;
      assert.equal(server.connections(), expected, name);
    }
    assert.equal((await node.compileFile(main, { network })).output, '1\n');
    const controls = await wasmEntry([
      { method: 'compileAsync', input: source, options: { network } },
      { method: 'compileFile', input: main, options: { network } },
    ]);
    assert.deepEqual(controls.map((outcome) => outcome.output), ['1\n', '1\n']);
    assert.equal(server.connections(), expected + 3);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
    await server.close();
  }
});

test('TP-93 (JS part): a sync compile of an HTTP entry fails network_denied with no connection, and a timer runs while compileAsync waits', async () => {
  const slow = await listen((_req, res) => {
    setTimeout(() => reply(res), 300);
  });
  let ticks = 0;
  const timer = setInterval(() => {
    ticks += 1;
  }, 20);
  try {
    const source = entry(`${slow.origin}/a`);
    assert.equal(thrown(() => node.compile(source)).code, 'mds::network_denied');
    assert.equal(thrown(() => browser.compile(source)).code, 'mds::network_denied');
    assert.equal(slow.connections(), 0);
    // While each driver waits on the slow listener, the event loop runs the timer.
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      const before = ticks;
      assert.equal((await compileAsync(source, { network: { allow: [slow.origin] } })).output, '1\n', name);
      assert.ok(ticks - before >= 3, `${name}: the timer fired ${ticks - before} times`);
    }
    assert.equal(slow.connections(), ASYNC_SURFACES.length);
  } finally {
    clearInterval(timer);
    await slow.close();
  }
});

// ---------------------------------------------------------------------------
// TP-94: compileAsync renders on each entry and backend
// ---------------------------------------------------------------------------

test('TP-94 (JS part): compileAsync renders on the Node and browser entries with the native and WASM backends', async () => {
  // The listener answers only the path /a, with a fixed body. Each other path gets 404,
  // so a compile that asks for another path fails.
  const server = await listen((req, res) => (req.url === '/a' ? reply(res, '{"n": "/a"}') : reply(res, '', 404)));
  try {
    const source = entry(`${server.origin}/a`);
    const network = { allow: [server.origin] };
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      const result = await compileAsync(source, { network, vars: { unused: 1 } });
      assert.equal(result.kind, 'markdown', name);
      assert.equal(result.output, '/a\n', name);
    }
    const [child] = await wasmEntry([{ method: 'compileAsync', input: source, options: { network } }]);
    assert.equal(child.output, '/a\n');
    assert.equal(server.connections(), ASYNC_SURFACES.length + 1);
    assert.deepEqual(server.paths, Array(ASYNC_SURFACES.length + 1).fill('/a'));
  } finally {
    await server.close();
  }
});

test('compileAsync renders the HEAD envelope on all three surfaces', { timeout: 5000 }, async () => {
  const methods = [];
  const server = await listen((req, res) => {
    methods.push(req.method);
    if (req.method !== 'HEAD') {
      res.writeHead(202, { 'content-type': 'application/json', 'content-length': 4, connection: 'close' });
      res.end('null');
      return;
    }
    res.writeHead(202, { 'content-length': 100, connection: 'close' });
    res.end();
  });
  try {
    const source = `---\ndata:\n  a: {url: "${server.origin}/a", method: HEAD, envelope: true}\n---\n` +
      '{{a.status}} {{a.headers.content_length}}\n@if a.body == null:\nnull body\n@else:\nbody is not null\n@end\n';
    const network = { allow: [server.origin] };
    for (const [index, [name, compileAsync]] of ASYNC_SURFACES.entries()) {
      const result = await compileAsync(source, { network });
      assert.equal(methods[index], 'HEAD', name);
      assert.equal(result.output, '202 100\nnull body\n', name);
    }
    assert.equal(server.connections(), ASYNC_SURFACES.length);
  } finally {
    await server.close();
  }
});

// ---------------------------------------------------------------------------
// TP-89: no sink shows a secret value or the run key
// ---------------------------------------------------------------------------

/** A backend whose step calls are seen: each run key and each fetch state. */
function seenBackend(kind, t) {
  const seen = { keys: [], states: [] };
  const watch = (stepCall) => (input, options, state) => {
    seen.keys.push(options?.network?.runKey);
    seen.states.push(state);
    return stepCall(input, options, state);
  };
  if (kind === 'native') {
    const backend = createNativeBackend({
      ...addon,
      compileStep: watch(addon.compileStep),
      compileFileStep: watch(addon.compileFileStep),
      NetRequest: addon.NetRequest,
    });
    return { backend, seen };
  }
  // The Node file wrapper uses this same WASM module, not the backend below.
  const compileStep = wasm.compileStep;
  wasm.compileStep = watch(compileStep);
  t.after(() => { wasm.compileStep = compileStep; });
  return { backend: createWasmBackend(wasm, { kind: 'node' }), seen };
}

for (const kind of ['native', 'wasm']) {
  test(`TP-89 (JS part, ${kind}): no request list, inspect form, state, result or error shows a secret value or the run key`, async (t) => {
    const plain = await listen();
    const notTls = await listenNotTls();
    try {
      // A secret origin uses https, and no backend takes an extra trust root, so the
      // request of the secret goes to a listener that answers the handshake with text.
      const secretOrigin = `https://127.0.0.1:${notTls.port}`;
      const secrets = { TOKEN: { value: PLANTED, origin: secretOrigin } };
      const allow = [plain.origin, secretOrigin];
      const secretSource =
        `---\ndata:\n  a:\n    url: "${secretOrigin}/items/{{id}}"\n    headers:\n` +
        "      Authorization: {secret: TOKEN, prefix: 'Bearer '}\n---\n{{a.n}}\n";
      const stepOptions = { vars: { id: '7' }, network: { allow, secrets, runKey: RUN_KEY } };
      const { backend, seen } = seenBackend(kind, t);

      const need = backend.compileStep(secretSource, stepOptions);
      const [request] = need.requests;
      const failed = await rejection(backend.compileAsync(secretSource, { vars: { id: '7' }, network: { allow, secrets } }));
      const done = await backend.compileAsync(entry(`${plain.origin}/a`), { network: { allow, secrets } });
      const denied = thrown(() =>
        backend.compileStep(entry(`${plain.origin}/a`), { network: { ...stepOptions.network, allow: [secretOrigin] } }),
      );
      const loopKeys = seen.keys.slice(1, -1);
      const texts = [
        JSON.stringify(need),
        JSON.stringify(request),
        JSON.stringify({ ...request }),
        JSON.stringify(Object.keys(request)),
        util.inspect(need, { depth: null }),
        util.inspect(need, { depth: null, showHidden: true, getters: true }),
        util.inspect(request, { showHidden: true }),
        JSON.stringify([request.url, request.headers]),
        JSON.stringify(seen.states),
        JSON.stringify(done),
        notTls.received().toString('latin1'),
        ...[failed, denied].map((err) => `${err.message} ${err.help ?? ''} ${err.stack ?? ''}`),
      ];
      // The planted values and the run keys of the loop are absent, checked first,
      // with fixed messages.
      for (const text of texts) {
        assert.equal(text.includes(PLANTED), false, 'a sink holds no secret value');
        assert.equal(text.includes(RUN_KEY), false, 'a sink holds no planted run key');
        for (const key of loopKeys) assert.equal(text.includes(key), false, 'a sink holds no run key of the loop');
      }

      // Controls: the scan finds the planted values where they are, the inspect form is
      // the template form, the loop made a new key for each call, and each call reached
      // its listener.
      const optionsText = JSON.stringify(stepOptions);
      assert.ok(optionsText.includes(PLANTED) && optionsText.includes(RUN_KEY), 'the scan finds a planted value');
      assert.deepEqual(JSON.parse(JSON.stringify(request)), {
        id: request.id,
        method: 'GET',
        template: `${secretOrigin}/items/{{id}}`,
        origin: secretOrigin,
      });
      assert.equal(util.inspect(request), util.inspect(request.toJSON()));
      assert.deepEqual(request.headers, [{ name: 'Authorization', secret: 'TOKEN', prefix: 'Bearer ' }]);
      assert.equal(request.url, `${secretOrigin}/items/7`);
      assert.equal(loopKeys.length, 4, 'two step calls for each of the two loop calls');
      for (const key of loopKeys) assert.equal(/^[0-9a-f]{64}$/.test(key), true, 'a loop run key is 64 hex digits');
      assert.equal(new Set(loopKeys).size, 2, 'each call makes one new run key');
      assert.equal(failed.code, 'mds::network');
      assert.ok(failed.message.endsWith('the TLS handshake failed'), failed.message);
      assert.equal(notTls.connections(), 1);
      assert.ok(notTls.received().length > 0, 'the listener gets the handshake');
      assert.equal(done.output, '1\n');
      assert.equal(plain.connections(), 1);
      assert.equal(denied.code, 'mds::network_denied');
    } finally {
      await plain.close();
      await notTls.close();
    }
  });
}

// ---------------------------------------------------------------------------
// TP-96: a response value in a failed URL
// ---------------------------------------------------------------------------

test('TP-96 (JS part): a response value in a next URL that gets 404 is absent from each error', async () => {
  const MARKER = 'marker-from-response-405';
  const first = await listen((_req, res) => reply(res, `{"x": "${MARKER}"}`));
  const second = await listen((_req, res) => reply(res, '', 404));
  try {
    const template = `${second.origin}/b/{{a.x}}`;
    const source = `---\ndata:\n  a:\n    url: "${first.origin}/a"\n  b:\n    url: "${template}"\n---\n{{b.n}}\n`;
    const network = { allow: [first.origin, second.origin] };
    const errors = [];
    for (const [, compileAsync] of ASYNC_SURFACES) errors.push(await rejection(compileAsync(source, { network })));
    // Check for the value first, with fixed messages.
    for (const err of errors) {
      assert.equal(`${err.message} ${err.help ?? ''} ${err.stack ?? ''}`.includes(MARKER), false, 'an error shows no response value');
    }
    for (const err of errors) {
      assert.equal(err.code, 'mds::network');
      assert.ok(err.message.includes(`URL "${template}"`), 'the error names the URL template');
    }
    // Control: the second listener got the value in its path.
    assert.deepEqual(second.paths, Array(ASYNC_SURFACES.length).fill(`/b/${MARKER}`));
  } finally {
    await first.close();
    await second.close();
  }
});

// ---------------------------------------------------------------------------
// TP-99 and TP-121: the grant narrows what a compile sends
// ---------------------------------------------------------------------------

test('TP-99 (JS part): a narrower allow list refuses with no connection, and an unknown network key fails on each method', async () => {
  const server = await listen();
  try {
    const source = entry(`${server.origin}/a`);
    const narrow = { allow: [`http://127.0.0.1:${server.port + 1}`] };
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      const err = await rejection(compileAsync(source, { network: narrow }));
      assert.equal(err.code, 'mds::network_denied', name);
      assert.ok(err.message.endsWith('allow-list: the origin is not in the allow list'), name);
    }
    const typo = { allow: [server.origin], allowImport: true };
    const unknown = 'invalid options: network: unknown option key "allowImport"; recognised keys are:';
    const effectKeys = 'allowMethods, repeatedBuild, allowRepeatedMethods, strictOrigins';
    for (const fn of [
      () => node.compileAsync(source, { network: typo }),
      () => browser.compileAsync(source, { network: typo }),
      () => node.compileFile('/nonexistent.mds', { network: typo }),
    ]) {
      assert.equal(thrown(fn).message, `${unknown} allow, allowImports, secrets, ${effectKeys}`);
    }
    for (const [name, compileStep] of STEP_SURFACES) {
      const err = thrown(() => compileStep(source, { network: { ...typo, runKey: RUN_KEY } }));
      assert.equal(err.message, `${unknown} allow, allowImports, secrets, runKey, ${effectKeys}`, name);
    }
    assert.equal(server.connections(), 0);
    // Control: the wider grant sends once on each surface.
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      assert.equal((await compileAsync(source, { network: { allow: [server.origin] } })).output, '1\n', name);
    }
    assert.equal(server.connections(), ASYNC_SURFACES.length);
  } finally {
    await server.close();
  }
});

test('TP-121 (JS part): an HTTP entry of an imported module needs allowImports', async () => {
  const server = await listen();
  const dir = project({
    'main.mds': '@import "./lib.mds" as lib\n@include lib\n',
    'lib.mds': entry(`${server.origin}/lib`),
  });
  try {
    const main = path.join(dir, 'main.mds');
    const network = { allow: [server.origin] };
    const err = await rejection(node.compileFile(main, { network }));
    const [child] = await wasmEntry([{ method: 'compileFile', input: main, options: { network } }]);
    for (const outcome of [err, child]) {
      assert.equal(outcome.code, 'mds::network_denied');
      assert.ok(outcome.message.endsWith('import-opt-in: a network entry of an imported module needs the import opt-in'));
    }
    assert.equal(server.connections(), 0);
    // Control: with allowImports, one connection on each backend.
    const opted = { network: { ...network, allowImports: true } };
    assert.equal((await node.compileFile(main, opted)).output, '1\n');
    assert.equal(server.connections(), 1);
    const [control] = await wasmEntry([{ method: 'compileFile', input: main, options: opted }]);
    assert.equal(control.output, '1\n');
    assert.equal(server.connections(), 2);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
    await server.close();
  }
});

// ---------------------------------------------------------------------------
// TP-116: start and resume
// ---------------------------------------------------------------------------

/** The template form and the sender fields of each request of a need step. */
const requestForms = (step) => step.requests.map((r) => ({ ...r.toJSON(), url: r.url, headers: r.headers }));

test('TP-116 (JS part): start and resume give equal request IDs, request lists and output on both backends, and the output of compileAsync', async () => {
  const server = await listen((req, res) => {
    if (req.url === '/user') reply(res, '{"id": "u1"}');
    else if (req.url === '/users/u1/repos') reply(res, '{"count": 3}');
    else reply(res, '', 404);
  });
  try {
    const source =
      '---\ndata:\n' +
      `  user:\n    url: "${server.origin}/user"\n` +
      `  repos:\n    url: "${server.origin}/users/{{user.id}}/repos"\n` +
      '---\n{{repos.count}}\n';
    const driven = await node.compileAsync(source, { network: { allow: [server.origin] } });
    assert.equal(driven.output, '3\n');
    assert.deepEqual(server.paths, ['/user', '/users/u1/repos']);

    const options = { network: { allow: [server.origin], runKey: RUN_KEY } };
    const runs = STEP_SURFACES.map(([name, compileStep]) => {
      const first = compileStep(source, options);
      assert.deepEqual(requestForms(first), requestForms(compileStep(source, options)), `${name}: start`);
      assert.deepEqual(first.requests.map((r) => r.url), [`${server.origin}/user`], name);
      const afterUser = answerEach(first, ok('{"id": "u1"}'));
      const second = compileStep(source, options, afterUser);
      assert.deepEqual(requestForms(second), requestForms(compileStep(source, options, afterUser)), `${name}: resume`);
      assert.deepEqual(second.requests.map((r) => r.url), [`${server.origin}/users/u1/repos`], name);
      const done = compileStep(source, options, answerEach(second, ok('{"count": 3}'), afterUser));
      assert.equal(done.kind, 'done', name);
      return { first: requestForms(first), second: requestForms(second), result: done.result };
    });
    // The two backends derive the same requests, and the start and resume path gives
    // the result of the driver. A string source has another name on each backend:
    // native names it `<source>`, WASM by its default file name.
    assert.deepEqual(runs[0].result, driven);
    assert.deepEqual(runs[0].result.remoteInputs.map((input) => input.module), ['<source>', '<source>']);
    assert.deepEqual(runs[1].result.remoteInputs.map((input) => input.module), ['input.mds', 'input.mds']);
    const named = (run) => ({
      ...run,
      result: { ...run.result, remoteInputs: run.result.remoteInputs.map((input) => ({ ...input, module: 'M' })) },
    });
    assert.deepEqual(named(runs[0]), named(runs[1]));
  } finally {
    await server.close();
  }
});

// ---------------------------------------------------------------------------
// TP-118: compileFile with the network option
// ---------------------------------------------------------------------------

test('TP-118: compileFile with the network option runs the loop on both backends and lists remoteInputs in template form', async () => {
  const server = await listen((req, res) => reply(res, req.url === '/a' ? '{"x": "v"}' : '{"n": 2}'));
  const template = `${server.origin}/b/{{a.x}}`;
  const dir = project({
    'main.mds': `---\ndata:\n  a:\n    url: "${server.origin}/a"\n  b:\n    url: "${template}"\n---\n{{b.n}}\n`,
  });
  try {
    const main = path.join(dir, 'main.mds');
    const network = { allow: [server.origin] };
    // Control: without the option, the URL entry is refused.
    assert.equal((await rejection(node.compileFile(main))).code, 'mds::network_denied');
    const [denied, child] = await wasmEntry([
      { method: 'compileFile', input: main },
      { method: 'compileFile', input: main, options: { network } },
    ]);
    assert.equal(denied.code, 'mds::network_denied');
    assert.equal(server.connections(), 2, 'only the WASM compile with the option sent');

    const native = await node.compileFile(main, { network });
    for (const result of [native, child]) {
      assert.equal(result.output, '2\n');
      assert.deepEqual(
        result.remoteInputs.map(({ entry: name, template: url, origin }) => ({ name, url, origin })),
        [
          { name: 'a', url: `${server.origin}/a`, origin: server.origin },
          { name: 'b', url: template, origin: server.origin },
        ],
      );
    }
    assert.deepEqual(child.remoteInputs, native.remoteInputs);
    assert.equal(JSON.stringify(native.remoteInputs).includes('/b/v'), false, 'no expanded URL');
    assert.equal(server.connections(), 4);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
    await server.close();
  }
});

/** Load a separate Node entry with the WASM file backend. */
async function wasmFileEntry() {
  const previous = process.env.MDS_BACKEND;
  process.env.MDS_BACKEND = 'wasm';
  try {
    const entry = await import('../dist/node.js?wasm');
    await entry.init();
    assert.equal(entry.getBackend(), 'wasm');
    return entry;
  } finally {
    if (previous === undefined) delete process.env.MDS_BACKEND;
    else process.env.MDS_BACKEND = previous;
  }
}

for (const kind of ['native', 'wasm']) {
  test(`${kind}: compileFile keeps one fresh key per call`, async (t) => {
    const server = await listen();
    t.after(() => server.close());
    const dir = project({ 'main.mds': entry(`${server.origin}/a`) });
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    const { backend, seen } = seenBackend(kind, t);
    const fileBackend = kind === 'wasm' ? await wasmFileEntry() : backend;
    const main = path.join(dir, 'main.mds');
    const network = { allow: [server.origin] };
    const keysByCall = [];
    for (let call = 0; call < 2; call += 1) {
      const result = await fileBackend.compileFile(main, { network });
      assert.ok(result.output === '1\n', 'the file compile renders the response');
      const keys = seen.keys.splice(0);
      assert.ok(keys.length === 2, 'each file compile has a need step and a done step');
      assert.ok(keys.every((key) => typeof key === 'string' && /^[0-9a-f]{64}$/.test(key)), 'each step has a run key');
      assert.ok(keys[0] === keys[1], 'the steps of one call use the same run key');
      keysByCall.push(keys[0]);
    }
    assert.ok(keysByCall[0] !== keysByCall[1], 'each call uses a new run key');
    assert.deepEqual(server.paths, ['/a', '/a']);
  });
}

// ---------------------------------------------------------------------------
// TP-119: the errors of the core
// ---------------------------------------------------------------------------

/** The fixture form of `core` with the port of `server` and the module label `label`. */
function withServer(core, server, label = '<source>') {
  return {
    ...core,
    message: core.message.replaceAll('127.0.0.1:9', `127.0.0.1:${server.port}`).replaceAll('"<source>"', `"${label}"`),
  };
}

function assertErrorParity(nativeError, wasmError, fixture, server, label) {
  const native = errorForm(nativeError);
  const wasm = errorForm(wasmError);
  assert.deepEqual(native, withServer(fixture, server, '<source>'), label);
  assert.deepEqual(wasm, withServer(fixture, server, 'input.mds'), label);
  assert.deepEqual({ ...wasm, message: wasm.message.replace('"input.mds", entry ', '"<source>", entry ') }, native, label);
}

test('TP-119 (JS part): denied and timeout errors match the core on both backends', async () => {
  const silent = await listenSilent();
  try {
    const source = entry(`${silent.origin}/a`);
    const unlisted = { allow: ['http://127.0.0.1:1'] };
    const nativeDenied = await rejection(node.compileAsync(source, { network: unlisted }));
    for (const [name, compileAsync] of ASYNC_SURFACES.slice(1)) {
      const wasmDenied = await rejection(compileAsync(source, { network: unlisted }));
      assertErrorParity(nativeDenied, wasmDenied, CORE.outputs.denied, silent, name);
    }
    assert.equal(silent.connections(), 0);

    // The JS sender answers a silent listener with the fixed failure kind.
    const network = { allow: [silent.origin] };
    const options = { network: { ...network, runKey: RUN_KEY } };
    const need = browser.compileStep(source, options);
    assert.equal(need.kind, 'need');
    const core = { checkNetwork: (n, u, a, m) => wasm.checkNetwork(n, u, a, m), limits: readWasmNetLimits(wasm.netLimits()) };
    for (const kind of ['node', 'fetch']) {
      const answer = await sendRequest(need.requests[0], network, now() + 300, 1000, { core, kind });
      assert.deepEqual(answer, { failed: 'timeout' }, kind);
      const state = answerEach(need, answer);
      const wasmTimeout = thrown(() => browser.compileStep(source, options, state));
      const napiTimeout = thrown(() => addon.compileStep(source, options, state));
      assertErrorParity(napiTimeout, wasmTimeout, CORE.outputs.refusals.timeout, silent, kind);
    }
    assert.equal(silent.connections(), 2);
  } finally {
    await silent.close();
  }
});

// ---------------------------------------------------------------------------
// TP-130: option errors throw before any read or send
// ---------------------------------------------------------------------------

test('TP-130: compileFile, compileAsync and compileStep throw a bad network option at once, and the other methods refuse the key', async () => {
  const server = await listen();
  const dir = project({ 'main.mds': entry(`${server.origin}/a`) });
  try {
    const main = path.join(dir, 'main.mds');
    const source = entry(`${server.origin}/a`);
    const bad = [
      [{ allow: [7] }, 'an allow item that is not text'],
      [{ allow: 'x' }, 'an allow value that is not a list'],
      [{ allow: [server.origin], runKey: RUN_KEY }, 'a run key on a loop driver'],
      [{ allow: [server.origin], secrets: { T: { value: 'v' } } }, 'a secret with no origin'],
      ['all', 'a value that is not an object'],
    ];
    for (const [network, label] of bad) {
      for (const [name, fn] of [
        ['node compileFile', () => node.compileFile(main, { network })],
        ['node compileAsync', () => node.compileAsync(source, { network })],
        ['browser compileAsync', () => browser.compileAsync(source, { network })],
      ]) {
        // assert.throws: the error comes before the Promise exists.
        assert.throws(fn, (err) => err.code === 'mds::invalid_options', `${name}: ${label}`);
      }
    }
    for (const [name, compileStep] of STEP_SURFACES) {
      for (const [options, state] of [
        [{ network: { allow: [server.origin] } }, undefined],
        [{ network: { allow: [server.origin], runKey: 'short' } }, undefined],
        [{}, undefined],
        [{ network: { allow: [server.origin], runKey: RUN_KEY } }, { responses: { x: { failed: 'timeout' } } }],
      ]) {
        assert.throws(() => compileStep(source, options, state), (err) => err.code === 'mds::invalid_options', name);
      }
    }
    // Each other method refuses the network key as an unknown key.
    const network = { allow: [server.origin] };
    for (const [name, fn] of [
      ['compile', () => node.compile(source, { network })],
      ['check', () => node.check(source, { network })],
      ['lint', () => node.lint(source, { network })],
      ['lintVirtual', () => node.lintVirtual({ 'a.mds': source }, 'a.mds', { network })],
      ['checkFile', () => node.checkFile(main, { network })],
      ['lintFile', () => node.lintFile(main, { network })],
      ['browser compile', () => browser.compile(source, { network })],
      ['browser check', () => browser.check(source, { network })],
      ['browser lint', () => browser.lint(source, { network })],
    ]) {
      assert.throws(
        fn,
        (err) => err.code === 'mds::invalid_options' && err.message.startsWith('unknown option key "network"; '),
        name,
      );
    }
    assert.equal(server.connections(), 0, 'no option error sends');
    // Control: the good option sends once.
    assert.equal((await node.compileFile(main, { network })).output, '1\n');
    assert.equal(server.connections(), 1);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
    await server.close();
  }
});

// ---------------------------------------------------------------------------
// TP-101, TP-102, TP-104 and TP-142: effect methods on both backends
// ---------------------------------------------------------------------------

/** One POST entry `a` at `url` with a JSON body that holds the runtime value `v`. */
const postEntry = (url) => `---\ndata:\n  a:\n    url: "${url}"\n    method: POST\n    body: {v: '{{v}}'}\n---\n{{a.n}}\n`;

/** A body marker that a test plants through `vars`. */
const BODY_MARKER = 'planted-js-body-marker';

/**
 * An HTTP listener on 127.0.0.1:0 that reads the body of each request and keeps its
 * method, path, content type and body as UTF-8 text. `handle(req, res)` answers.
 */
async function listenBodies(handle = (_req, res) => reply(res)) {
  const requests = [];
  const decoder = new TextDecoder('utf-8');
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on('data', (chunk) => chunks.push(chunk));
    req.on('end', () => {
      const contentType = req.headers['content-type'] ?? null;
      requests.push({ method: req.method, url: req.url, contentType, body: decoder.decode(Buffer.concat(chunks)) });
      handle(req, res);
    });
  });
  return start(server, { requests });
}

test('TP-101 (JS part): a POST entry needs allowMethods; with it each surface sends one POST with its body, and a reset is not sent again', async () => {
  const server = await listenBodies((req, res) => (req.url === '/reset' ? req.socket.destroy() : reply(res)));
  try {
    const vars = { v: 'abc' };
    const source = postEntry(`${server.origin}/a`);
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      const err = await rejection(compileAsync(source, { vars, network: { allow: [server.origin] } }));
      assert.equal(err.code, 'mds::network_denied', name);
      assert.ok(err.message.endsWith('method: the method is not in the method grant of the host'), name);
    }
    assert.equal(server.connections(), 0, 'a refused method opens no connection');

    // Control: with the method grant, each surface sends one POST with the body bytes.
    const network = { allow: [server.origin], allowMethods: ['POST'] };
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      assert.equal((await compileAsync(source, { vars, network })).output, '1\n', name);
    }
    const sent = { method: 'POST', url: '/a', contentType: 'application/json', body: '{"v":"abc"}' };
    assert.deepEqual(server.requests, Array(ASYNC_SURFACES.length).fill(sent));
    assert.equal(server.connections(), ASYNC_SURFACES.length);

    // A POST whose connection resets fails the compile and is not sent again.
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      const before = server.connections();
      const err = await rejection(compileAsync(postEntry(`${server.origin}/reset`), { vars, network }));
      assert.equal(err.code, 'mds::network', name);
      assert.equal(server.connections(), before + 1, `${name}: one connection, no retry`);
    }
  } finally {
    await server.close();
  }
});

test('TP-102 (JS part): a level with a POST and a failing GET sends no POST; control: after a good GET the POST goes last', async () => {
  const server = await listenBodies((req, res) => (req.url === '/missing' ? reply(res, '', 404) : reply(res)));
  try {
    const level = (getPath) =>
      `---\ndata:\n  g:\n    url: "${server.origin}${getPath}"\n  p:\n    url: "${server.origin}/p"\n` +
      "    method: POST\n    body: {v: '{{v}}'}\n---\n{{g.n}} {{p.n}}\n";
    const options = { vars: { v: 'abc' }, network: { allow: [server.origin], allowMethods: ['POST'] } };
    const seen = () => server.requests.splice(0).map(({ method, url }) => `${method} ${url}`);
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      assert.equal((await rejection(compileAsync(level('/missing'), options))).code, 'mds::network', name);
      assert.deepEqual(seen(), ['GET /missing'], `${name}: no POST after the failed GET`);
      // Control: with a good GET, the POST is sent once, after the GET.
      assert.equal((await compileAsync(level('/ok'), options)).output, '1 1\n', name);
      assert.deepEqual(seen(), ['GET /ok', 'POST /p'], `${name}: the POST goes after the GET`);
    }
  } finally {
    await server.close();
  }
});

test('TP-104 (JS part, strict): a DELETE that uses a value of another origin fails before any send; control: the same origin sends once', async () => {
  const one = await listenBodies();
  const two = await listenBodies();
  try {
    const source = (first) =>
      `---\ndata:\n  a:\n    url: "${first.origin}/a"\n  d:\n    url: "${two.origin}/items/{{a.n}}"\n` +
      '    method: DELETE\n---\n{{d.n}}\n';
    const network = { allow: [one.origin, two.origin], allowMethods: ['DELETE'] };
    const strict = { ...network, strictOrigins: true };
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      const err = await rejection(compileAsync(source(one), { network: strict }));
      assert.equal(err.code, 'mds::network_denied', name);
      assert.ok(
        err.message.endsWith('reference-origin: a secret or effect request references a value of another origin or a runtime value'),
        name,
      );
    }
    assert.equal(one.connections() + two.connections(), 0, 'the strict refusal sends nothing');
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      // Control: without the strict option the same DELETE is sent once.
      assert.equal((await compileAsync(source(one), { network })).output, '1\n', name);
      // Control: with the strict option, a value of the same origin sends once.
      assert.equal((await compileAsync(source(two), { network: strict })).output, '1\n', name);
    }
    const deletes = two.requests.filter((request) => request.method === 'DELETE').map((request) => request.url);
    assert.deepEqual(deletes, Array(ASYNC_SURFACES.length * 2).fill('/items/1'));
    assert.equal(one.connections(), ASYNC_SURFACES.length);
  } finally {
    await one.close();
    await two.close();
  }
});

test('TP-142 (JS part): a body marker is absent from the JSON, inspect and error texts of both backends; control: the body getter holds it', async () => {
  const source = postEntry('https://a.example/a');
  const vars = { v: BODY_MARKER };
  const stepNetwork = { allow: ['a.example'], runKey: RUN_KEY };
  const expected = new TextEncoder().encode(`{"v":"${BODY_MARKER}"}`);
  for (const [name, compileStep] of STEP_SURFACES) {
    const need = compileStep(source, { vars, network: { ...stepNetwork, allowMethods: ['POST'] } });
    const [request] = need.requests;
    const refused = thrown(() => compileStep(source, { vars, network: stepNetwork }));
    const texts = [
      JSON.stringify(need),
      JSON.stringify(request),
      JSON.stringify({ ...request }),
      JSON.stringify(Object.keys(request)),
      util.inspect(need, { depth: null }),
      util.inspect(need, { depth: null, showHidden: true, getters: true }),
      util.inspect(request, { showHidden: true }),
      `${refused.message} ${refused.help ?? ''} ${refused.stack ?? ''}`,
    ];
    // The marker is absent, checked first, with a fixed message.
    for (const text of texts) assert.equal(text.includes(BODY_MARKER), false, 'a sink holds no body marker');
    const enumerated = [];
    for (const key in request) enumerated.push(key);
    assert.equal(enumerated.includes('body'), false, `${name}: the body is not enumerable`);
    assert.equal(refused.code, 'mds::network_denied', name);
    // Control: the body getter holds the marker.
    const holds = Buffer.from(expected).equals(Buffer.from(request.body));
    assert.equal(holds, true, `${name}: control: the body getter holds the marker`);
  }
});
