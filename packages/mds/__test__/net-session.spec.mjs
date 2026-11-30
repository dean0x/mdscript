/**
 * Network sessions of `@mdscript/mds`: `createNetSession` and the `session` option of
 * `compileFile` and `compileAsync`, on both backends, and the effect record of the JS
 * driver. Tests: TP-136 and TP-103 (JS parts; the core path of the plugins), and the
 * session object.
 *
 * The Node entry runs the native backend in this process. The WASM backend runs in this
 * process through `createWasmBackend` (the Node sender), the browser entry (the `fetch`
 * sender) and a second Node entry with `MDS_BACKEND=wasm`. Each listener binds
 * 127.0.0.1:0 in this process. Every listener ends in a `finally` block or `t.after`.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import util from 'node:util';
import * as node from '../dist/node.js';
import * as browser from '../dist/browser.js';
import { initWasmNode, createWasmBackend } from '../dist/backend/wasm.js';
import { createNativeBackend } from '../dist/backend/native.js';
import { readNetLimits, DRIVER_LIMIT_KEYS } from '../dist/backend/contract.js';
import { EffectRecord, groupRound, recordRound } from '../dist/net/driver.js';
import { now } from '../dist/net/transport.js';

const require = createRequire(import.meta.url);
const addon = require('../../../crates/mds-napi/mds-napi.node');
await node.init();
const wasm = await initWasmNode();
browser._initWithModuleForTesting(wasm);
const wasmNode = createWasmBackend(wasm, { kind: 'node' });
const limits = readNetLimits(addon.netLimits(), DRIVER_LIMIT_KEYS);

/** Load a separate Node entry with the WASM file backend. */
async function wasmFileEntry() {
  const previous = process.env.MDS_BACKEND;
  process.env.MDS_BACKEND = 'wasm';
  try {
    const entry = await import('../dist/node.js?wasm-session');
    await entry.init();
    assert.equal(entry.getBackend(), 'wasm');
    return entry;
  } finally {
    if (previous === undefined) delete process.env.MDS_BACKEND;
    else process.env.MDS_BACKEND = previous;
  }
}
const wasmEntry = await wasmFileEntry();

/** The compileAsync of each surface that runs in this process. */
const ASYNC_SURFACES = [
  ['the Node entry (native)', (source, options) => node.compileAsync(source, options)],
  ['the WASM backend (Node sender)', (source, options) => wasmNode.compileAsync(source, options)],
  ['the browser entry (fetch sender)', (source, options) => browser.compileAsync(source, options)],
];

/** The compileFile of each backend. */
const FILE_SURFACES = [
  ['native', (file, options) => node.compileFile(file, options)],
  ['wasm', (file, options) => wasmEntry.compileFile(file, options)],
];

/** Declare a POST at `url` with a JSON body that holds the runtime value `v`. */
const postDecl = (name, url) => `  ${name}:\n    url: "${url}"\n    method: POST\n    body: {v: '{{v}}'}\n`;
const postEntry = (url) => `---\ndata:\n${postDecl('a', url)}---\n{{a.n}}\n`;

/** The network option of a POST at `server`, with the separate grant when `repeated`. */
const postNetwork = (server, repeated = true) => ({
  allow: [server.origin],
  allowMethods: ['POST'],
  ...(repeated ? { allowRepeatedMethods: true } : {}),
});

/** The error that `promise` rejects with. */
async function rejection(promise) {
  try {
    await promise;
  } catch (err) {
    return err;
  }
  assert.fail('expected a rejection');
}

/** The error that `fn` throws. */
function thrown(fn) {
  try {
    fn();
  } catch (err) {
    return err;
  }
  assert.fail('expected a throw');
}

/**
 * An HTTP listener on 127.0.0.1:0 that reads the body of each request, keeps its method
 * and its body as UTF-8 text, and calls `answer`. It counts its connections.
 */
async function listenBodies(answer = (_req, res) => answerPost(res)) {
  const requests = [];
  const decoder = new TextDecoder('utf-8');
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on('data', (chunk) => chunks.push(chunk));
    req.on('end', () => {
      requests.push({ method: req.method, body: decoder.decode(Buffer.concat(chunks)) });
      answer(req, res);
    });
  });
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
    requests,
    origin: `http://127.0.0.1:${port}`,
    connections: () => connections,
    posts: () => requests.filter((request) => request.method === 'POST').map((request) => request.body),
    async close() {
      for (const socket of sockets) socket.destroy();
      await new Promise((resolve) => server.close(resolve));
    },
  };
}

function answerPost(res, status = 200, body = '{"n": 1}') {
  res.writeHead(status, { 'content-length': Buffer.byteLength(body), connection: 'close' });
  res.end(body);
}

/** A temp directory with `files` (name to text), removed by the caller. */
function project(files) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'mds-js-session-'));
  for (const [name, text] of Object.entries(files)) fs.writeFileSync(path.join(dir, name), text);
  return dir;
}

// ---------------------------------------------------------------------------
// TP-136 (JS part): the record of a session
// ---------------------------------------------------------------------------

for (const [kind, compileFile] of FILE_SURFACES) {
  test(`TP-136 (JS part, ${kind}): with one session and the separate grant, an unchanged POST is sent once over three compiles, and a changed body once more`, async (t) => {
    const server = await listenBodies();
    t.after(() => server.close());
    const dir = project({ 'main.mds': postEntry(`${server.origin}/a`) });
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    const main = path.join(dir, 'main.mds');
    const session = node.createNetSession();
    const network = postNetwork(server);
    for (let call = 0; call < 3; call += 1) {
      assert.equal((await compileFile(main, { vars: { v: 'one' }, network, session })).output, '1\n');
    }
    assert.deepEqual(server.posts(), ['{"v":"one"}'], 'three compiles send one POST');
    // A changed body is a new request: it is sent once; the first body stays recorded.
    for (const v of ['two', 'two', 'one']) {
      assert.equal((await compileFile(main, { vars: { v }, network, session })).output, '1\n');
    }
    assert.deepEqual(server.posts(), ['{"v":"one"}', '{"v":"two"}']);
    // Control: with no session, each compile sends.
    for (let call = 0; call < 2; call += 1) {
      assert.equal((await compileFile(main, { vars: { v: 'one' }, network })).output, '1\n');
    }
    assert.equal(server.posts().length, 4, 'control: a compile with no session sends each time');
  });
}

test('TP-136 (JS part): a full record fails the limit code with no new connection, on each surface', async () => {
  const count = limits.maxEffectSendsPerSession;
  const server = await listenBodies();
  try {
    const source = postEntry(`${server.origin}/a`);
    const network = postNetwork(server);
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      const session = node.createNetSession();
      for (let index = 0; index < count; index += 1) {
        assert.equal((await compileAsync(source, { vars: { v: `b${index}` }, network, session })).output, '1\n');
      }
      const before = server.connections();
      const err = await rejection(compileAsync(source, { vars: { v: `b${count}` }, network, session }));
      assert.equal(err.code, 'mds::resource_limit', name);
      assert.equal(err.message, `resource limit exceeded: a session sends at most ${count} effect requests`, name);
      assert.equal(server.connections(), before, `${name}: a full record opens no connection`);
      // Control: a recorded request still gets its answer, with no send.
      assert.equal((await compileAsync(source, { vars: { v: 'b0' }, network, session })).output, '1\n', name);
      assert.equal(server.connections(), before, `${name}: a recorded answer opens no connection`);
    }
    assert.equal(server.posts().length, count * ASYNC_SURFACES.length);
  } finally {
    await server.close();
  }
});

test('TP-136 (JS part): two compiles of one session at the same time send one POST, on each surface', async () => {
  const server = await listenBodies();
  try {
    const source = postEntry(`${server.origin}/a`);
    const network = postNetwork(server);
    for (const [name, compileAsync] of ASYNC_SURFACES) {
      const session = node.createNetSession();
      const options = { vars: { v: 'same' }, network, session };
      const results = await Promise.all([compileAsync(source, options), compileAsync(source, options)]);
      assert.deepEqual(results.map((result) => result.output), ['1\n', '1\n'], name);
    }
    assert.equal(server.posts().length, ASYNC_SURFACES.length, 'one POST for each session');
  } finally {
    await server.close();
  }
});

const deadlineBackends = [
  ['native', (ms) => createNativeBackend({ ...addon, netLimits: () => ({ ...addon.netLimits(), compileDeadlineMs: ms }) })],
  ...['node', 'fetch'].map((kind) => [`WASM ${kind}`, (ms) => createWasmBackend({
    ...wasm, netLimits: () => ({ ...wasm.netLimits(), compileDeadlineMs: ms }),
  }, { kind })]),
];

for (const [name, backend] of deadlineBackends) {
  test(`${name}: a POST past its deadline in the queue can send later`, { timeout: 5000 }, async (t) => {
    const received = Promise.withResolvers();
    const server = await listenBodies((req, res) => {
      if (req.url === '/a') received.resolve(res);
      else answerPost(res);
    });
    t.after(() => server.close());
    const session = node.createNetSession();
    const options = { vars: { v: 'one' }, network: postNetwork(server), session };
    const compile = (path, ms) => backend(ms).compileAsync(postEntry(`${server.origin}/${path}`), options);
    let time = 10;
    const clock = t.mock.method(performance, 'now', () => time);
    try {
      const first = compile('a', 2000);
      const res = await Promise.race([received.promise, first.then(() => assert.fail('the first POST must wait'))]);
      const queued = rejection(compile('b', 100));
      time += 101;
      answerPost(res);
      assert.equal((await first).output, '1\n');
      assert.match((await queued).message, /the request timed out$/);
      assert.equal(server.posts().length, 1);
      assert.equal((await compile('b', 2000)).output, '1\n');
      assert.equal(server.posts().length, 2);
    } finally {
      clock.mock.restore();
    }
  });

  test(`${name}: a POST that reaches the server before timeout stays in the record`, { timeout: 5000 }, async (t) => {
    const server = await listenBodies(() => {});
    t.after(() => server.close());
    const session = node.createNetSession();
    const options = { vars: { v: 'one' }, network: postNetwork(server), session };
    const compile = (ms) => backend(ms).compileAsync(postEntry(`${server.origin}/b`), options);
    const err = await rejection(compile(500));
    assert.match(err.message, /the request timed out$/);
    assert.equal(server.posts().length, 1, 'the listener got the POST');
    assert.equal((await rejection(compile(1000))).message, err.message);
    assert.equal(server.posts().length, 1);
  });
}

for (const [name, backend] of [
  ['native', createNativeBackend(addon)],
  ['WASM Node', createWasmBackend(wasm, {
    kind: 'node', lookup: (_hostname, _options, callback) => callback(null, [{ address: '127.0.0.1', family: 4 }]),
  })],
]) {
  test(`${name}: a local address refusal does not use a record entry`, { timeout: 5000 }, async (t) => {
    const server = await listenBodies();
    t.after(() => server.close());
    const local = new URL(server.origin);
    local.hostname = 'localhost';
    const source = postEntry(`${local.origin}/a`);
    const session = node.createNetSession();
    const network = { ...postNetwork(server), allow: [local.origin] };
    const compile = (grant) => backend.compileAsync(source, { vars: { v: 'one' }, network: grant, session });
    assert.match((await rejection(compile(network))).message, /transport-address: the address is in a refused range$/);
    assert.equal(server.posts().length, 0);
    const allowed = { ...network, allow: [local.origin, server.origin, `http://[::1]:${local.port}`] };
    assert.equal((await compile(allowed)).output, '1\n');
    assert.equal(server.posts().length, 1);
  });

  test(`${name}: an HTTP refusal stays in the record`, { timeout: 5000 }, async (t) => {
    let status = 403;
    const server = await listenBodies((_req, res) => answerPost(res, status));
    t.after(() => server.close());
    const source = postEntry(`${server.origin}/a`);
    const options = { vars: { v: 'one' }, network: postNetwork(server), session: node.createNetSession() };
    const err = await rejection(backend.compileAsync(source, options));
    assert.match(err.message, /the server answered with HTTP status 403$/);
    assert.equal(server.posts().length, 1);
    status = 200;
    assert.equal((await rejection(backend.compileAsync(source, options))).message, err.message);
    assert.equal(server.posts().length, 1);
  });
}

for (const [name, partial] of [['a pool refusal', false], ['a partial round', true]]) {
  test(`native: ${name} lets an untouched POST send later`, { timeout: 5000 }, async (t) => {
    const server = await listenBodies();
    t.after(() => server.close());
    const urlA = `${server.origin}/a`;
    const urlB = `${server.origin}/b`;
    const pair = `---\ndata:\n${postDecl('a', urlA)}${postDecl('b', urlB)}---\n{{a.n}} {{b.n}}\n`;
    const broken = Object.assign(new Error('internal compiler error'), { code: 'mds::internal' });
    let first = true;
    const backend = createNativeBackend({
      ...addon,
      async send(requests, ...args) {
        if (!first) return addon.send(requests, ...args);
        first = false;
        assert.equal(requests.length, 2);
        const delivery = requests.map((request) => partial && request.url === urlA);
        if (partial) await addon.send(requests.filter((_request, index) => delivery[index]), ...args);
        throw Object.defineProperty(broken, 'mayHaveSent', { value: delivery });
      },
    });
    const options = { vars: { v: 'one' }, network: postNetwork(server), session: node.createNetSession() };
    const compile = (source) => backend.compileAsync(source, options);
    await assert.rejects(compile(pair), { code: broken.code, message: broken.message });
    assert.equal(server.posts().length, Number(partial));
    if (partial) await assert.rejects(compile(postEntry(urlA)), { code: broken.code, message: broken.message });
    else assert.equal((await compile(postEntry(urlA))).output, '1\n');
    assert.equal(server.posts().length, 1);
    assert.equal((await compile(postEntry(urlB))).output, '1\n');
    assert.equal(server.posts().length, 2);
  });
}

// ---------------------------------------------------------------------------
// TP-103 (JS part): a session is a repeated build
// ---------------------------------------------------------------------------

test('TP-103 (JS part): a session compile refuses an effect method with no separate grant, and a user value can not clear the mark', async () => {
  const server = await listenBodies();
  const dir = project({ 'main.mds': postEntry(`${server.origin}/a`) });
  try {
    const source = postEntry(`${server.origin}/a`);
    const main = path.join(dir, 'main.mds');
    const vars = { v: 'abc' };
    const ungranted = [postNetwork(server, false), { ...postNetwork(server, false), repeatedBuild: false }];
    const calls = [
      ...ASYNC_SURFACES,
      ...FILE_SURFACES.map(([kind, compileFile]) => [`compileFile (${kind})`, (_source, options) => compileFile(main, options)]),
    ];
    for (const [name, compile] of calls) {
      for (const network of ungranted) {
        const err = await rejection(compile(source, { vars, network, session: node.createNetSession() }));
        assert.equal(err.code, 'mds::network_denied', name);
        assert.ok(err.message.endsWith('repeated-build: an effect method in a repeated build needs its separate grant'), name);
      }
    }
    assert.equal(server.connections(), 0, 'a refused repeated build opens no connection');
    // Control: with the separate grant, each call sends one POST.
    for (const [name, compile] of calls) {
      const options = { vars, network: postNetwork(server), session: node.createNetSession() };
      assert.equal((await compile(source, options)).output, '1\n', name);
    }
    assert.equal(server.posts().length, calls.length);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
    await server.close();
  }
});

// ---------------------------------------------------------------------------
// The session object
// ---------------------------------------------------------------------------

test('a session shows no field and no run key, and keeps one run key for every step of every compile', async () => {
  const server = await listenBodies();
  try {
    const keys = [];
    const watch = (stepCall) => (input, options, state) => {
      keys.push(options?.network?.runKey);
      return stepCall(input, options, state);
    };
    const backend = createNativeBackend({ ...addon, compileStep: watch(addon.compileStep), NetRequest: addon.NetRequest });
    const session = node.createNetSession();
    const source = postEntry(`${server.origin}/a`);
    for (const v of ['one', 'two']) {
      assert.equal((await backend.compileAsync(source, { vars: { v }, network: postNetwork(server), session })).output, '1\n');
    }
    const texts = [
      JSON.stringify(session),
      JSON.stringify({ ...session }),
      JSON.stringify(Object.getOwnPropertyNames(session)),
      String(Reflect.ownKeys(session).length),
      util.inspect(session),
      util.inspect(session, { showHidden: true, depth: null, getters: true }),
    ];
    // The run key is absent, checked first, with a fixed message.
    for (const text of texts) {
      for (const key of new Set(keys)) assert.equal(text.includes(key), false, 'a session text holds no run key');
    }
    assert.equal(JSON.stringify(session), '{}');
    assert.deepEqual({ ...session }, {});
    assert.equal(Reflect.ownKeys(session).length, 0, 'a session has no own property');
    assert.ok(Object.isFrozen(session));
    // Controls: the steps saw one run key of 64 hex digits, and the scan finds it in a
    // text that holds it.
    assert.equal(keys.length, 4, 'two compiles of two steps each');
    assert.equal(new Set(keys).size, 1, 'one run key for every step of every compile');
    assert.equal(/^[0-9a-f]{64}$/.test(keys[0]), true);
    assert.equal(JSON.stringify({ keys }).includes(keys[0]), true, 'control: the scan finds the key');
    // Each session has its own run key.
    const [first] = keys;
    keys.length = 0;
    await backend.compileAsync(source, { vars: { v: 'one' }, network: postNetwork(server), session: node.createNetSession() });
    assert.equal(keys.length, 2);
    assert.equal(keys[0], keys[1], 'the steps of one compile share the key');
    assert.notEqual(keys[0], first, 'a new session has a new run key');
  } finally {
    await server.close();
  }
});

test('a session of the Node entry serves the browser entry, and a value that is not a session is refused at once', async () => {
  const network = { allow: ['api.example'] };
  // Control: a session of either entry passes on both entries.
  for (const session of [node.createNetSession(), browser.createNetSession()]) {
    assert.equal(JSON.stringify(session), '{}');
    assert.equal((await browser.compileAsync('a\n', { network, session })).output, 'a\n');
    assert.equal((await node.compileAsync('a\n', { network, session })).output, 'a\n');
  }
  const session = node.createNetSession();
  const fakes = [
    [{}, 'object'],
    [Object.create(Object.getPrototypeOf(session)), 'object'],
    [{ ...session }, 'object'],
    [[], 'array'],
    ['session', 'string'],
  ];
  const calls = [
    ['browser compileAsync', (options) => browser.compileAsync('', options)],
    ['node compileAsync', (options) => node.compileAsync('', options)],
    ['wasm compileAsync', (options) => wasmNode.compileAsync('', options)],
    ['node compileFile (native)', (options) => node.compileFile('/nonexistent.mds', options)],
    ['node compileFile (wasm)', (options) => wasmEntry.compileFile('/nonexistent.mds', options)],
  ];
  for (const [fake, kind] of fakes) {
    for (const [name, call] of calls) {
      // thrown: the error comes before any Promise exists, with or without a network option.
      for (const options of [{ network, session: fake }, { session: fake }]) {
        const err = thrown(() => call(options));
        assert.equal(err.code, 'mds::invalid_options', name);
        assert.equal(err.message, `invalid options: session must be a value of createNetSession(), got ${kind}`, name);
      }
    }
  }
});

test('a session with no network option is refused at once on each entry; control: the same session with a network option compiles', async (t) => {
  const network = { allow: ['api.example'] };
  const dir = project({ 'main.mds': 'a\n' });
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const main = path.join(dir, 'main.mds');
  const calls = [
    ['browser compileAsync', (options) => browser.compileAsync('a\n', options)],
    ['node compileAsync', (options) => node.compileAsync('a\n', options)],
    ['wasm compileAsync', (options) => wasmNode.compileAsync('a\n', options)],
    ['node compileFile (native)', (options) => node.compileFile(main, options)],
    ['node compileFile (wasm)', (options) => wasmEntry.compileFile(main, options)],
  ];
  for (const [name, call] of calls) {
    const session = node.createNetSession();
    // thrown: the error comes before any Promise exists, for an absent and a null network.
    for (const options of [{ session }, { session, network: undefined }, { session, network: null }]) {
      const err = thrown(() => call(options));
      assert.equal(err.code, 'mds::invalid_options', name);
      assert.equal(err.message, 'invalid options: session needs a network option', name);
    }
    // Control: the same session and the same call with a network option compile.
    assert.equal((await call({ network, session })).output, 'a\n', name);
  }
});

// ---------------------------------------------------------------------------
// The effect record of the JS driver: the bounds and the recorded failures
// ---------------------------------------------------------------------------

/** A request of an effect method with the ID `id`: the record reads `id` and `method`. */
const effectRequest = (id, method = 'POST') => ({ id: id.padEnd(64, '0'), method });

/** A round that answers each request with `answer(request)` and counts its calls. */
function countedRound(answer) {
  const round = async (requests, state) => {
    round.calls += 1;
    const responses = { ...state.responses };
    for (const request of requests) responses[request.id] = answer(request);
    return { responses };
  };
  round.calls = 0;
  return round;
}

const START = Object.freeze({ responses: {} });
const bytes = (count) => ({ status: 200, headers: [], body: Buffer.alloc(count, 0x20).toString('base64') });

test('the record takes answers up to its byte bound, and one byte more fails the limit code; the request is then not sent again', async () => {
  const small = { ...limits, maxEffectRecordBytes: 10 };
  const inner = countedRound((request) => bytes(request.id.startsWith('a') ? 10 : 1));
  const round = recordRound(inner, new EffectRecord(), small);
  // At the bound: 10 bytes enter the record.
  const first = await round([effectRequest('a')], START, 1000, now() + 1000);
  assert.equal(Object.keys(first.responses).length, 1);
  // One byte more: the limit code, after the send.
  const err = await rejection(round([effectRequest('b')], START, 1000, now() + 1000));
  assert.equal(err.code, 'mds::resource_limit');
  assert.equal(err.message, 'resource limit exceeded: a session records at most 10 bytes of effect answers');
  assert.equal(inner.calls, 2);
  // The refused request keeps its error: no send. The recorded one keeps its answer.
  const again = await rejection(round([effectRequest('b')], START, 1000, now() + 1000));
  assert.equal(again.message, err.message);
  const replayed = await round([effectRequest('a')], START, 1000, now() + 1000);
  assert.deepEqual(replayed, first);
  assert.equal(inner.calls, 2, 'a recorded outcome needs no send');
});

test('a two-byte answer does not fit in one byte of record space', { timeout: 5000 }, async (t) => {
  const bodies = { '/a': '123456789', '/b': '12', '/c': '1' };
  const server = await listenBodies((req, res) => answerPost(res, 200, bodies[req.url]));
  t.after(() => server.close());
  const backend = createWasmBackend({
    ...wasm, netLimits: () => ({ ...wasm.netLimits(), maxEffectRecordBytes: 10 }),
  }, { kind: 'node' });
  const options = { vars: { v: 'one' }, network: postNetwork(server), session: node.createNetSession() };
  const compile = (route) => backend.compileAsync(postEntry(`${server.origin}${route}`).replace('{{a.n}}', '{{a}}'), options);
  assert.equal((await compile('/a')).output, '123456789\n');
  await assert.rejects(compile('/b'), {
    code: 'mds::resource_limit',
    message: 'resource limit exceeded: a session records at most 10 bytes of effect answers',
  });
  assert.equal(server.posts().length, 2, 'the listener got the POST for the two-byte answer');
  assert.equal((await compile('/c')).output, '1\n');
  assert.equal(server.posts().length, 3, 'the one-byte answer fits after the refusal');
});

test('the record keeps a failed answer and the error of a failed round, so neither request is sent again', async () => {
  const inner = countedRound(() => ({ failed: 'connect' }));
  const record = new EffectRecord();
  const round = recordRound(inner, record, limits);
  const failed = await round([effectRequest('c')], START, 1000, now() + 1000);
  assert.deepEqual(Object.values(failed.responses), [{ failed: 'connect' }]);
  assert.deepEqual(await round([effectRequest('c')], START, 1000, now() + 1000), failed);
  assert.equal(inner.calls, 1, 'a failed answer is recorded');

  const broken = Object.assign(new Error('response bodies exceed the total'), { code: 'mds::resource_limit' });
  const throwing = recordRound(async () => { throw broken; }, record, limits);
  assert.equal((await rejection(throwing([effectRequest('d'), effectRequest('e', 'PUT')], START, 1000, now() + 1000))).code, broken.code);
  for (const id of ['d', 'e']) {
    const err = await rejection(round([effectRequest(id)], START, 1000, now() + 1000));
    assert.deepEqual({ code: err.code, message: err.message }, { code: broken.code, message: broken.message });
  }
  assert.equal(inner.calls, 1, 'a request of a failed round is not sent again');
});

test('a round does not start another group after its deadline', async (t) => {
  let time = 10;
  t.mock.method(performance, 'now', () => time);
  const calls = [];
  const a = effectRequest('a');
  const b = effectRequest('b');
  const round = groupRound(async (request) => {
    calls.push(request);
    time += 101;
    return bytes(1);
  }, { ...limits, maxParallelSends: 1 });
  const state = await round([a, b], START, 1000, time + 100);
  assert.deepEqual(state.responses, { [a.id]: bytes(1), [b.id]: { failed: 'timeout' } });
  assert.deepEqual(calls, [a]);
});

test('a failed round keeps the record until its other sends end', { timeout: 5000 }, async () => {
  const held = Promise.withResolvers();
  const a = effectRequest('a');
  const b = effectRequest('b');
  const c = effectRequest('c');
  const broken = Object.assign(new Error('internal compiler error'), { code: 'mds::internal' });
  const calls = [];
  const send = async (request, _cap, _deadline, onSend) => {
    calls.push(request);
    if (request === a) throw broken;
    onSend?.();
    if (request === b) await held.promise;
    return bytes(1);
  };
  const round = recordRound(groupRound(send, { ...limits, maxParallelSends: 2 }), new EffectRecord(), limits);
  let ended = false;
  const failed = rejection(round([a, b, c], START, 1000, now() + 3000)).then((err) => {
    ended = true;
    return err;
  });
  const later = round([c], START, 1000, now() + 3000).catch((err) => err);
  const beforeRelease = await new Promise((resolve) => setImmediate(() => resolve(ended)));
  held.resolve();
  assert.equal((await failed).code, broken.code);
  const result = await later;
  assert.equal(beforeRelease, false, 'the round must wait for its other send');
  assert.deepEqual(result.responses, { [c.id]: bytes(1) });
  assert.deepEqual(calls, [a, b, c]);
});

test('the record sends each round of GET and HEAD requests, and refuses a round that mixes them with an effect request', async () => {
  const inner = countedRound(() => bytes(1));
  const round = recordRound(inner, new EffectRecord(), limits);
  for (let call = 0; call < 2; call += 1) await round([effectRequest('g', 'GET'), effectRequest('h', 'HEAD')], START, 1000, now() + 1000);
  assert.equal(inner.calls, 2, 'a round with no effect request goes to the sender each time');
  const err = await rejection(round([effectRequest('g', 'GET'), effectRequest('p')], START, 1000, now() + 1000));
  assert.equal(err.code, 'mds::internal');
  assert.equal(inner.calls, 2);
});
