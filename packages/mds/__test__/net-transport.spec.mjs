/**
 * The JS sender of the WASM backend (`dist/net/transport.js`) and the JS round of the
 * driver, on Node. Tests: TP-91, TP-92, TP-110 (JS part), TP-123, TP-124, TP-125, and
 * the secret header and origin checks of the sender (AC-35).
 *
 * Each listener binds 127.0.0.1:0 in this process, and each name lookup is injected:
 * no test reaches another host. The `fetch` sender runs on the Node `fetch`; no real
 * browser runs. Every listener, timer and child process ends in a `finally` block.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { execFile } from 'node:child_process';
import http from 'node:http';
import net from 'node:net';
import zlib from 'node:zlib';
import { initWasmNode, createWasmBackend } from '../dist/backend/wasm.js';
import { readWasmNetLimits, DRIVER_LIMIT_KEYS } from '../dist/backend/contract.js';
import { now, sendRequest } from '../dist/net/transport.js';
import { groupRound } from '../dist/net/driver.js';
import { pkgRoot } from './helpers.mjs';

const require = createRequire(import.meta.url);
const addon = require('../../../crates/mds-napi/mds-napi.node');
const CORE = require('../../../crates/mds-napi/__test__/fixtures/step-core.json');
const wasm = await initWasmNode();
const limits = readWasmNetLimits(wasm.netLimits());
const core = { checkNetwork: (network, url, address) => wasm.checkNetwork(network, url, address), limits };

/** The user agent of every sender: mds-fetch and the version of the release. */
const USER_AGENT = `mds-fetch/${require('../package.json').version}`;

/** The run key of the step calls of these tests. */
const RUN_KEY = '0123456789abcdef'.repeat(4);
/** The planted value of a secret. */
const PLANTED = CORE.inputs.secretValue;
const SENDERS = ['node', 'fetch'];
const START = Object.freeze({ responses: {} });

/** One URL entry `a` at `url`, rendered as `{{a.n}}`. */
const entry = (url) => `---\ndata:\n  a:\n    url: "${url}"\n---\n{{a.n}}\n`;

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

const errorForm = (err) => ({ code: err.code, message: err.message, help: err.help ?? null });

/** The error form with the module label of the message replaced by `M`. */
const withoutModule = (err) => ({ ...errorForm(err), message: err.message.replace(/"[^"]*", entry /, '"M", entry ') });

/** The requests of the first need step of `source` on the WASM backend. */
function requestsOf(source, allow) {
  const step = createWasmBackend(wasm).compileStep(source, { network: { allow, runKey: RUN_KEY } });
  assert.equal(step.kind, 'need');
  return step.requests;
}

/** Send `request` with the JS sender `kind`, a body cap and a deadline `ms` away. */
function send(request, network, { kind, cap = limits.maxResponseBytes, ms = 5000, lookup, fetch } = {}) {
  return sendRequest(request, network, now() + ms, cap, { core, kind, lookup, fetch });
}

/** Answer with HTTP `status`, the `headers` and the body `body` (text or bytes). */
function reply(res, body = '{"n": 1}', headers = {}, status = 200) {
  const bytes = Buffer.isBuffer(body) ? body : Buffer.from(body, 'utf8');
  res.writeHead(status, { 'content-length': bytes.length, connection: 'close', ...headers });
  res.end(bytes);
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

/**
 * An HTTP listener on 127.0.0.1:0. `handle(req, res)` answers each request. The
 * listener counts its connections and keeps the head of each request.
 */
async function listen(handle = (_req, res) => reply(res)) {
  const heads = [];
  const server = http.createServer((req, res) => {
    heads.push({ method: req.method, url: req.url, headers: req.headers });
    handle(req, res);
  });
  return start(server, { heads });
}

/** A TCP listener on 127.0.0.1:0 that accepts each connection and never answers. */
async function listenSilent() {
  return start(net.createServer(() => {}), {});
}

/** A lookup that gives `addresses` and counts its calls. */
function lookupOf(addresses) {
  const lookup = (_host, _options, callback) => {
    lookup.calls += 1;
    callback(null, addresses.map((address) => ({ address, family: net.isIP(address) })));
  };
  lookup.calls = 0;
  return lookup;
}

// ---------------------------------------------------------------------------
// TP-91: what the senders send, and how each answer fails
// ---------------------------------------------------------------------------

for (const kind of SENDERS) {
  test(`TP-91 (${kind}): no cookie and no referer go out, and a redirect, a body past the cap and invalid UTF-8 fail with their codes`, async () => {
    const backend = createWasmBackend(wasm, { kind });
    const other = await listen();
    const server = await listen((req, res) => {
      if (req.url === '/a') reply(res, '{"x": "v"}', { 'set-cookie': 'sid=planted-cookie; Path=/' });
      else if (req.url === '/b/v') reply(res, '{"n": 1}');
      else if (req.url === '/r') reply(res, '', { location: `${other.origin}/x` }, 302);
      else if (req.url === '/z') {
        reply(res, zlib.gzipSync(Buffer.alloc(limits.maxResponseBytes + 1, 0x20)), { 'content-encoding': 'gzip' });
      } else if (req.url === '/u') reply(res, Buffer.from([0x7b, 0xff, 0x7d]));
      else reply(res, '', {}, 404);
    });
    try {
      const network = { allow: [server.origin] };
      // Control: a plain body renders, through two rounds with a cookie on the first.
      const twoLevel =
        `---\ndata:\n  a:\n    url: "${server.origin}/a"\n  b:\n    url: "${server.origin}/b/{{a.x}}"\n---\n{{b.n}}\n`;
      assert.equal((await backend.compileAsync(twoLevel, { network })).output, '1\n');
      assert.deepEqual(server.heads.map((head) => head.url), ['/a', '/b/v']);
      for (const head of server.heads) {
        assert.equal(head.headers.cookie, undefined, 'no cookie goes out');
        assert.equal(head.headers.referer, undefined, 'no referer goes out');
        assert.equal(head.headers.accept, 'application/json, application/yaml, text/plain');
      }
      if (kind === 'node') assert.equal(server.heads[0].headers['accept-encoding'], 'identity');

      // A redirect to another origin: the Node sender gives the 3xx to the core, and
      // the fetch sender fails the request. Neither opens the other origin.
      const redirected = await rejection(backend.compileAsync(entry(`${server.origin}/r`), { network }));
      assert.equal(redirected.code, kind === 'node' ? 'mds::network_denied' : 'mds::network');
      assert.equal(other.connections(), 0, 'the redirect target gets no connection');

      // A gzip body: fetch counts the decoded bytes and fails past the cap; the Node
      // sender asks for no encoding and gives the core the bytes as they came.
      const zipped = await rejection(backend.compileAsync(entry(`${server.origin}/z`), { network }));
      if (kind === 'fetch') {
        assert.equal(zipped.code, 'mds::network');
        assert.ok(zipped.message.endsWith(`the response body exceeds ${limits.maxResponseBytes} bytes`), zipped.message);
      } else {
        assert.notEqual(zipped.code, 'mds::network', 'the Node sender reads the encoded body');
      }

      // Invalid UTF-8 fails in the core with one code for both senders.
      const invalid = await rejection(backend.compileAsync(entry(`${server.origin}/u`), { network }));
      const planted = thrown(() =>
        createWasmBackend(wasm).compileStep(
          entry(`${server.origin}/u`),
          { network: { ...network, runKey: RUN_KEY } },
          { responses: { [requestsOf(entry(`${server.origin}/u`), network.allow)[0].id]: { status: 200, headers: [], body: Buffer.from([0x7b, 0xff, 0x7d]).toString('base64') } } },
        ),
      );
      assert.deepEqual(errorForm(invalid), errorForm(planted));
    } finally {
      await server.close();
      await other.close();
    }
  });
}

test('TP-91 (fetch): an opaque answer fails with protocol and its body is not read', async () => {
  const [request] = requestsOf(entry('https://api.example/a'), ['api.example']);
  let reads = 0;
  // A body that counts its reads. The high-water mark 0 stops a read before the first
  // read call.
  const body = () =>
    new ReadableStream(
      {
        pull(controller) {
          reads += 1;
          controller.enqueue(new Uint8Array([0x7b, 0x7d]));
          controller.close();
        },
      },
      { highWaterMark: 0 },
    );
  for (const type of ['opaque', 'opaqueredirect']) {
    const fetch = async () => ({ type, status: 0, headers: new Headers(), body: body() });
    assert.deepEqual(await send(request, { allow: ['api.example'] }, { kind: 'fetch', fetch }), { failed: 'protocol' });
  }
  assert.equal(reads, 0, 'the body of an opaque answer is not read');
  // Control: the body of a basic answer is read, with the same counter.
  const fetch = async () => ({ type: 'basic', status: 200, headers: new Headers(), body: body() });
  const answer = await send(request, { allow: ['api.example'] }, { kind: 'fetch', fetch });
  assert.equal(answer.status, 200);
  assert.equal(Buffer.from(answer.body, 'base64').toString('utf8'), '{}');
  assert.equal(reads, 1);
});

test('TP-91 (node): the listener gets the user agent mds-fetch and the version of the release', async () => {
  const server = await listen();
  try {
    const network = { allow: [server.origin] };
    const [request] = requestsOf(entry(`${server.origin}/a`), network.allow);
    const answer = await send(request, network, { kind: 'node' });
    assert.equal(answer.status, 200);
    assert.deepEqual(server.heads.map((head) => head.headers['user-agent']), [USER_AGENT]);
  } finally {
    await server.close();
  }
});

test('TP-91 (fetch): the fetch sender sets no user agent, so the browser sends its own', async () => {
  const [request] = requestsOf(entry('https://api.example/a'), ['api.example']);
  const seen = [];
  const fetch = async (_url, init) => {
    const headers = new Headers(init.headers);
    seen.push({ userAgent: headers.get('user-agent'), accept: headers.get('accept') });
    return { type: 'basic', status: 200, headers: new Headers(), body: null };
  };
  const answer = await send(request, { allow: ['api.example'] }, { kind: 'fetch', fetch });
  assert.equal(answer.status, 200);
  // Control: the same double sees the fixed accept header, so it reads the headers that go out.
  assert.deepEqual(seen, [{ userAgent: null, accept: 'application/json, application/yaml, text/plain' }]);
});

test('AC-35: the sender fills a secret header for the origin of its secret only, and a missing or other secret sends nothing', async () => {
  const source =
    '---\ndata:\n  a:\n    url: "https://api.example/a"\n    headers:\n' +
    "      Authorization: {secret: TOKEN, prefix: 'Bearer '}\n---\n{{a.n}}\n";
  const secret = { value: PLANTED, origin: 'api.example' };
  const step = createWasmBackend(wasm).compileStep(source, {
    network: { allow: ['api.example'], secrets: { TOKEN: secret }, runKey: RUN_KEY },
  });
  assert.equal(step.kind, 'need');
  const [request] = step.requests;
  const sent = [];
  const fetch = async (_url, init) => {
    sent.push(new Headers(init.headers).get('authorization'));
    return { type: 'basic', status: 200, headers: new Headers(), body: null };
  };
  // Control: with its secret for this origin, the request goes out once, with the
  // prefix and the value of the secret.
  const answer = await send(request, { allow: ['api.example'], secrets: { TOKEN: secret } }, { kind: 'fetch', fetch });
  assert.equal(answer.status, 200);
  assert.equal(sent.length, 1);
  assert.equal(sent[0] === `Bearer ${PLANTED}`, true, 'the header holds the prefix and the value of the secret');
  // No secret, a secret of another name, a secret on the prototype only, or the secret of
  // another origin: the sender sends nothing.
  const refusals = [
    { allow: ['api.example'] },
    { allow: ['api.example'], secrets: { OTHER: secret } },
    { allow: ['api.example'], secrets: Object.create({ TOKEN: secret }) },
    { allow: ['api.example', 'other.example'], secrets: { TOKEN: { value: PLANTED, origin: 'other.example' } } },
  ];
  for (const network of refusals) {
    assert.deepEqual(await send(request, network, { kind: 'fetch', fetch }), { failed: 'origin-refused' });
  }
  assert.equal(sent.length, 1, 'a missing or other secret sends nothing');
});

test('AC-35: a request whose URL does not parse to its origin is not sent', async () => {
  const [request] = requestsOf(entry('https://api.example/a'), ['api.example']);
  let calls = 0;
  const fetch = async () => {
    calls += 1;
    return { type: 'basic', status: 200, headers: new Headers(), body: null };
  };
  const network = { allow: ['api.example'] };
  // Control: the request of the step goes out once.
  assert.equal((await send(request, network, { kind: 'fetch', fetch })).status, 200);
  assert.equal(calls, 1);
  const { id, method, template, url, headers } = request;
  const other = { id, method, template, origin: 'https://other.example', url, headers };
  assert.deepEqual(await send(other, network, { kind: 'fetch', fetch }), { failed: 'protocol' });
  assert.equal(calls, 1, 'a request whose URL does not have its origin is not sent');
});

// ---------------------------------------------------------------------------
// TP-92 and TP-125: the checked name lookup of the Node sender
// ---------------------------------------------------------------------------

/** Addresses in the refused ranges of the core. */
const REFUSED_ADDRESSES = [
  '0.0.0.0', '10.0.0.1', '100.64.0.1', '127.0.0.1', '169.254.169.254', '172.16.0.1',
  '192.168.0.1', '198.18.0.1', '224.0.0.1', '255.255.255.255',
  '::', '::1', '::ffff:127.0.0.1', '64:ff9b::7f00:1', '2002::1', 'fc00::1', 'fe80::1', 'ff02::1',
];

test('TP-92: each refused address of the injected lookup gives address-refused with no connection, and the napi code and message', async () => {
  const server = await listen();
  try {
    const origin = `http://svc.test:${server.port}`;
    const network = { allow: [origin] };
    const [request] = requestsOf(entry(`${origin}/a`), network.allow);
    for (const address of REFUSED_ADDRESSES) {
      const lookup = lookupOf([address]);
      assert.deepEqual(await send(request, network, { kind: 'node', lookup }), { failed: 'address-refused' }, address);
      assert.equal(lookup.calls, 1, address);
    }
    // One refused address refuses the answer, and an answer past the address cap fails.
    const mixed = lookupOf(['203.0.113.7', '10.0.0.1']);
    assert.deepEqual(await send(request, network, { kind: 'node', lookup: mixed }), { failed: 'address-refused' });
    const many = lookupOf(Array.from({ length: limits.maxResolvedAddrs + 1 }, (_, i) => `203.0.113.${i % 250}`));
    assert.deepEqual(await send(request, network, { kind: 'node', lookup: many }), { failed: 'connect' });
    assert.equal(server.connections(), 0, 'a refused answer opens no connection');

    // The compile error equals the napi error of the same planted failure.
    const backend = createWasmBackend(wasm, { kind: 'node', lookup: lookupOf(['10.0.0.1']) });
    const js = await rejection(backend.compileAsync(entry(`${origin}/a`), { network }));
    const state = { responses: { [request.id]: { failed: 'address-refused' } } };
    const napi = thrown(() => addon.compileStep(entry(`${origin}/a`), { network: { ...network, runKey: RUN_KEY } }, state));
    assert.equal(js.code, 'mds::network_denied');
    // The backends name the source module with their own label; the rest is equal.
    assert.deepEqual(withoutModule(js), withoutModule(napi));
    assert.ok(js.message.endsWith('transport-address: the address is in a refused range'), js.message);
    assert.equal(server.connections(), 0);

    // Control: an address that an IP allow item opens connects once.
    const allowed = { allow: [origin, `http://127.0.0.1:${server.port}`] };
    const control = lookupOf(['127.0.0.1']);
    const answer = await send(request, allowed, { kind: 'node', lookup: control });
    assert.equal(answer.status, 200);
    assert.equal(server.connections(), 1);
  } finally {
    await server.close();
  }
});

test('TP-125: the resolver looks up once, connects to the checked address only, checks an IP host with no lookup, and follows no redirect', async () => {
  const server = await listen((req, res) => {
    if (req.url === '/r') reply(res, '', { location: '/b' }, 302);
    else reply(res);
  });
  try {
    const origin = `http://svc.test:${server.port}`;
    const network = { allow: [origin, `http://127.0.0.1:${server.port}`] };
    const [request] = requestsOf(entry(`${origin}/a`), network.allow);
    // An answer that changes on each call: the first is checked and used, once.
    let calls = 0;
    const changing = (_host, _options, callback) => {
      calls += 1;
      const address = calls === 1 ? '127.0.0.1' : '10.0.0.1';
      callback(null, [{ address, family: 4 }]);
    };
    const answer = await send(request, network, { kind: 'node', lookup: changing });
    assert.equal(answer.status, 200);
    assert.equal(calls, 1, 'one lookup for each request');
    assert.equal(server.connections(), 1);

    // An IP host has no lookup: the core checks the address itself. The item names no
    // port, so the address is refused and nothing connects.
    const noLookup = lookupOf(['127.0.0.1']);
    const [ipRequest] = requestsOf(entry('https://127.0.0.1/a'), ['https://127.0.0.1']);
    assert.deepEqual(
      await send(ipRequest, { allow: ['https://127.0.0.1'] }, { kind: 'node', lookup: noLookup }),
      { failed: 'address-refused' },
    );
    // Control: the IP item with the port connects, also with no lookup.
    const [portRequest] = requestsOf(entry(`http://127.0.0.1:${server.port}/a`), network.allow);
    assert.equal((await send(portRequest, network, { kind: 'node', lookup: noLookup })).status, 200);
    assert.equal(noLookup.calls, 0, 'an IP host gets no lookup');
    assert.equal(server.connections(), 2);

    // A 3xx answer goes to the core as it came: the sender does not follow it.
    const [redirect] = requestsOf(entry(`http://127.0.0.1:${server.port}/r`), network.allow);
    const redirected = await send(redirect, network, { kind: 'node' });
    assert.equal(redirected.status, 302);
    assert.ok(redirected.headers.some(([name, value]) => name === 'location' && value === '/b'));
    assert.deepEqual(server.heads.map((head) => head.url), ['/a', '/a', '/r']);
  } finally {
    await server.close();
  }
});

// ---------------------------------------------------------------------------
// TP-110 (JS part): the second check of the sender
// ---------------------------------------------------------------------------

for (const kind of SENDERS) {
  test(`TP-110 (${kind}): a sender option narrower than the step opens no connection, and the step fails at the allow list`, async () => {
    const server = await listen();
    try {
      const source = entry(`${server.origin}/a`);
      const [request] = requestsOf(source, [server.origin]);
      const narrow = { allow: [`http://127.0.0.1:${server.port + 1}`] };
      const answer = await send(request, narrow, { kind });
      assert.deepEqual(answer, { failed: 'origin-refused' });
      assert.equal(server.connections(), 0);
      const err = thrown(() =>
        createWasmBackend(wasm).compileStep(
          source,
          { network: { allow: [server.origin], runKey: RUN_KEY } },
          { responses: { [request.id]: answer } },
        ),
      );
      assert.equal(err.code, 'mds::network_denied');
      assert.ok(err.message.endsWith('allow-list: the sender refuses an origin that is not in its allow list'), err.message);
      // Control: an equal sender option sends once.
      assert.equal((await send(request, { allow: [server.origin] }, { kind })).status, 200);
      assert.equal(server.connections(), 1);
    } finally {
      await server.close();
    }
  });
}

// ---------------------------------------------------------------------------
// TP-123: the body share, the narrowed deadline and the driver limits
// ---------------------------------------------------------------------------

for (const kind of SENDERS) {
  test(`TP-123 (${kind}): a body of exactly the cap passes, one byte more fails, and the timer fires at the narrowed deadline`, async () => {
    const SHARE = 1000;
    const server = await listen((req, res) => reply(res, Buffer.alloc(req.url === '/exact' ? SHARE : SHARE + 1, 0x20)));
    const silent = await listenSilent();
    try {
      const network = { allow: [server.origin, silent.origin] };
      const [exact] = requestsOf(entry(`${server.origin}/exact`), network.allow);
      const [over] = requestsOf(entry(`${server.origin}/over`), network.allow);
      const passed = await send(exact, network, { kind, cap: SHARE });
      assert.equal(Buffer.from(passed.body, 'base64').length, SHARE);
      assert.deepEqual(await send(over, network, { kind, cap: SHARE }), { failed: 'body-too-large' });

      // The deadline of the round is closer than the request timeout: the request
      // ends at the deadline.
      const [held] = requestsOf(entry(`${silent.origin}/a`), network.allow);
      const begin = now();
      assert.deepEqual(await send(held, network, { kind, ms: 300 }), { failed: 'timeout' });
      const elapsed = now() - begin;
      assert.ok(elapsed >= 250 && elapsed < 3000, `the request ends near the deadline, after ${elapsed} ms`);
      assert.equal(silent.connections(), 1);
      // With no time left, nothing is sent.
      assert.deepEqual(await send(held, network, { kind, ms: 0 }), { failed: 'timeout' });
      assert.equal(silent.connections(), 1);
    } finally {
      await server.close();
      await silent.close();
    }
  });
}

test('TP-123: the driver limits equal the core constants, and a body past a share below the cap fails with the body total', async () => {
  // The driver limits of WASM equal those of napi and of the core fixture.
  const driver = Object.fromEntries(DRIVER_LIMIT_KEYS.map((key) => [key, limits[key]]));
  assert.deepEqual(driver, CORE.outputs.limits);
  assert.deepEqual(addon.netLimits(), CORE.outputs.limits);

  const [request] = requestsOf(entry('https://api.example/a'), ['api.example']);
  const shares = [];
  const tooLarge = async (_request, cap) => {
    shares.push(cap);
    return { failed: 'body-too-large' };
  };
  const round = groupRound(tooLarge, limits);
  // A share below the cap of one response: the round fails with the body total.
  const err = await rejection(round([request], START, limits.maxResponseBytes - 1, now() + 1000));
  assert.equal(err.code, 'mds::resource_limit');
  assert.equal(
    err.message,
    `resource limit exceeded: response bodies exceed ${limits.maxResponseBodyBytesPerCompile} bytes per compile`,
  );
  // Control: at the full cap the failure is the answer of the request.
  const state = await round([request], START, limits.maxResponseBodyBytesPerCompile, now() + 1000);
  assert.deepEqual(state, { responses: { [request.id]: { failed: 'body-too-large' } } });
  assert.deepEqual(shares, [limits.maxResponseBytes - 1, limits.maxResponseBytes]);
});

test('TP-123: a group of parallel sends shares the body bytes left, and each group goes in request order', async () => {
  const source =
    '---\ndata:\n' +
    Array.from({ length: limits.maxParallelSends + 1 }, (_, i) => `  e${i}: https://api.example/e${i}\n`).join('') +
    '---\nx\n';
  const requests = requestsOf(source, ['api.example']);
  assert.equal(requests.length, limits.maxParallelSends + 1);
  const sent = [];
  let inFlight = 0;
  let most = 0;
  const answer = async (request, cap) => {
    inFlight += 1;
    most = Math.max(most, inFlight);
    sent.push({ id: request.id, cap });
    await new Promise((resolve) => setTimeout(resolve, 5));
    inFlight -= 1;
    return { status: 200, headers: [], body: Buffer.alloc(10, 0x20).toString('base64') };
  };
  const left = 8000;
  const state = await groupRound(answer, limits)(requests, START, left, now() + 1000);
  assert.equal(most, limits.maxParallelSends, 'one group at a time');
  assert.deepEqual(Object.keys(state.responses), requests.map((request) => request.id));
  const first = Math.floor(left / limits.maxParallelSends);
  const second = left - limits.maxParallelSends * 10;
  assert.deepEqual(sent.map((s) => s.cap), [...Array(limits.maxParallelSends).fill(first), second]);
});

// ---------------------------------------------------------------------------
// TP-124: no environment proxy
// ---------------------------------------------------------------------------

/** Run `script` in a child Node process with `env`, at most 20 s. */
async function runChild(script, env) {
  let child;
  try {
    return await new Promise((resolve, reject) => {
      child = execFile(
        process.execPath,
        ['--input-type=module', '-e', script],
        { cwd: pkgRoot, env, timeout: 20000, killSignal: 'SIGKILL', encoding: 'utf8' },
        (error, stdout, stderr) => (error ? reject(Object.assign(error, { stderr })) : resolve(stdout)),
      );
    });
  } finally {
    child?.kill('SIGKILL');
  }
}

test('TP-124: with the proxy variables set, the Node sender opens no connection to the proxy', async (t) => {
  const target = await listen();
  const proxy = await listen((_req, res) => reply(res, '', {}, 502));
  try {
    // Control: the proxy listener sees a direct connection.
    await new Promise((resolve, reject) => {
      const socket = net.connect(proxy.port, '127.0.0.1', () => {
        socket.end();
        resolve();
      });
      socket.on('error', reject);
    });
    for (let i = 0; i < 100 && proxy.connections() === 0; i += 1) await new Promise((r) => setTimeout(r, 10));
    assert.equal(proxy.connections(), 1);

    const env = { ...process.env };
    for (const name of Object.keys(env)) if (/^(no_proxy|NO_PROXY)$/.test(name)) delete env[name];
    Object.assign(env, {
      HTTP_PROXY: proxy.origin,
      HTTPS_PROXY: proxy.origin,
      ALL_PROXY: proxy.origin,
      http_proxy: proxy.origin,
      https_proxy: proxy.origin,
      NODE_USE_ENV_PROXY: '1',
      MDS_TEST_ORIGIN: target.origin,
    });
    const compileScript = `
      import { initWasmNode, createWasmBackend } from './dist/backend/wasm.js';
      const origin = process.env.MDS_TEST_ORIGIN;
      const backend = createWasmBackend(await initWasmNode(), { kind: 'node' });
      const source = '---\\ndata:\\n  a:\\n    url: "' + origin + '/a"\\n---\\n{{a.n}}\\n';
      const result = await backend.compileAsync(source, { network: { allow: [origin] } });
      process.stdout.write(result.output);
    `;
    assert.equal(await runChild(compileScript, env), '1\n');
    assert.equal(target.connections(), 1, 'the target accepts one connection');
    assert.equal(proxy.connections(), 1, 'the proxy gets no connection from the sender');

    // The variables reach a request on the default agent of the child process.
    const probeScript = `
      import http from 'node:http';
      await new Promise((resolve) => {
        const req = http.get(process.env.MDS_TEST_ORIGIN + '/probe', (res) => { res.resume(); res.on('end', resolve); });
        req.on('error', resolve);
        req.setTimeout(5000, () => { req.destroy(); resolve(); });
      });
    `;
    await runChild(probeScript, env);
    if (proxy.connections() === 1) {
      t.diagnostic('this Node version does not use the proxy variables for the default agent');
      return;
    }
    assert.equal(proxy.connections(), 2, 'the default agent of the child process uses the proxy');
    assert.equal(target.connections(), 1);
  } finally {
    await target.close();
    await proxy.close();
  }
});
