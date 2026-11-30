/**
 * Tests of the step API of the native addon: `compileStep`, `compileFileStep`, the
 * request class `NetRequest`, `send`, `checkNetwork` and `netLimits`.
 *
 * Run with: node --test __test__/net.spec.mjs
 * (requires Node.js 22+ for node:test runner)
 *
 * Every listener is a server on 127.0.0.1:0 in this process, and no test reaches
 * another host. A test that plants a secret value or a run key checks that the value
 * is absent first, with a fixed message, before an assertion can print the text.
 *
 * `fixtures/step-core.json` is the output of the core for fixed inputs. The Rust test
 * `the_step_fixture_is_the_core_output` (crates/mds-napi/src/net.rs) builds it from the
 * core types and compares it with the file, so a comparison with it here compares the
 * addon with the core.
 */

import { createRequire } from 'node:module';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import os from 'node:os';
import fs from 'node:fs';
import util from 'node:util';
import http from 'node:http';
import net from 'node:net';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);

// Load the base addon file by name, as index.spec.mjs does (the loader chain is the
// territory of scripts/verify-napi-names.mjs).
const ADDON_PATH = path.join(__dirname, '..', 'mds-napi.node');
if (!fs.existsSync(ADDON_PATH)) {
  // THROW, never skip: a skipped suite reads as green while it tests nothing.
  throw new Error(
    `mds-napi addon not built: ${ADDON_PATH} is missing. Build it with: ` +
      'npm run build:native -w @mdscript/mds-napi',
  );
}
const addon = require('../mds-napi.node');
const {
  compile,
  compileFile,
  check,
  checkFile,
  lint,
  lintFile,
  compileStep,
  compileFileStep,
  send,
  checkNetwork,
  netLimits,
  NetRequest,
} = addon;

/** The output of the core for the inputs of the file. */
const CORE = JSON.parse(fs.readFileSync(path.join(__dirname, 'fixtures', 'step-core.json'), 'utf8'));

/** The run key of every step test. */
const RUN_KEY = CORE.inputs.runKey;

/** The planted secret value of the secret `TOKEN`. */
const PLANTED = CORE.inputs.secretValue;

/** The shared encoder vector file of the Rust, napi, Python and WASM step tests. */
const VECTORS = JSON.parse(
  fs.readFileSync(
    path.join(__dirname, '..', '..', 'mds-core', 'tests', 'fixtures', 'encode-vectors.json'),
    'utf8',
  ),
);

/** The start state of a step compile. */
const START = Object.freeze({ responses: {} });

/** The base64 text of a body. */
const base64 = (text) => Buffer.from(text, 'utf8').toString('base64');

/** An HTTP 200 answer of the state form with the JSON body `text`. */
const ok = (text) => ({ status: 200, headers: [], body: base64(text) });

/** One URL entry `a` at `url` in the map form (an `http` URL needs it), rendered as `{{a.n}}`. */
const entry = (url) => `---\ndata:\n  a:\n    url: "${url}"\n---\n{{a.n}}\n`;

/** Two URL entries of one level. */
const TWO = '---\ndata:\n  a: https://a.example/a\n  b: https://b.example/b\n---\n{{a.n}}{{b.n}}\n';

/** The `network` option of a step function: the allow list and the run key. */
const stepNetwork = (allow) => ({ allow, runKey: RUN_KEY });

/** The known keys of the `network` option of a step function, in the order of the core. */
const STEP_KEYS = 'allow, allowImports, secrets, runKey, allowMethods, repeatedBuild, allowRepeatedMethods, strictOrigins';

/** The known keys of a sender option (`send`, `checkNetwork`): the step keys with no `runKey`. */
const SENDER_KEYS = 'allow, allowImports, secrets, allowMethods, repeatedBuild, allowRepeatedMethods, strictOrigins';

/**
 * The planted body marker of the body tests. It comes from `vars`, never from the source,
 * so a source text in a message can not show it.
 */
const BODY_MARKER = 'planted-napi-body-marker';

/** One POST entry `a` at `url` whose JSON body holds the runtime variable `v`, rendered as `{{a.n}}`. */
const postEntry = (url) => `---\ndata:\n  a:\n    url: "${url}"\n    method: POST\n    body: {v: '{{v}}'}\n---\n{{a.n}}\n`;

/** The error that `fn` throws. */
function thrown(fn) {
  try {
    fn();
  } catch (err) {
    return err;
  }
  assert.fail('expected a throw');
}

/** Assert that `fn` throws `mds::invalid_options` with exactly `message`. */
function assertOptionsError(fn, message) {
  const err = thrown(fn);
  assert.equal(err.code, 'mds::invalid_options');
  assert.equal(err.message, message);
}

/** The state that answers each request of the need step `need` with `answer`. */
function answerEach(need, answer) {
  const responses = {};
  for (const request of need.requests) responses[request.id] = answer;
  return { responses };
}

/** The need form of a request object from its getters, in the key order of `like`. */
const wireForm = (request, like) => Object.fromEntries(Object.keys(like).map((key) => [key, request[key]]));

/** The code, the message and the help of an error, as the fixture holds them. */
const errorForm = (err) => ({ code: err.code, message: err.message, help: err.help ?? null });

/** A temp directory with `files` (name to text), removed by the caller. */
function project(files) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'mds-napi-net-'));
  for (const [name, text] of Object.entries(files)) fs.writeFileSync(path.join(dir, name), text);
  return dir;
}

// ---------------------------------------------------------------------------
// compileStep, compileFileStep and NetRequest
// ---------------------------------------------------------------------------

test('TP-114: the request getters give the need form of the core, and the request shows its template form only', () => {
  const { source, allow } = CORE.inputs.need;
  const network = {
    allow,
    secrets: { TOKEN: { value: PLANTED, origin: allow[0] } },
    runKey: RUN_KEY,
  };
  const need = compileStep(source, { network }, START);
  const json = JSON.stringify(need);
  const shown = util.inspect(need, { depth: null });
  // An inspect that asks for hidden properties and getters shows the prototype getters
  // too, so the sender fields; the object still holds no secret value and no run key.
  const hidden = util.inspect(need, { depth: null, showHidden: true, getters: true });
  // The secret value and the run key are absent, checked first, with fixed messages.
  for (const text of [json, shown, hidden]) {
    assert.equal(text.includes(PLANTED), false, 'a text of the need step holds no secret value');
    assert.equal(text.includes(RUN_KEY), false, 'a text of the need step holds no run key');
  }
  // Control: the test sees the planted values in the option that it gave.
  assert.equal(JSON.stringify(network).includes(PLANTED), true, 'control: the option holds the secret value');
  assert.equal(JSON.stringify(network).includes(RUN_KEY), true, 'control: the option holds the run key');

  assert.equal(need.kind, 'need');
  assert.equal(need.requests.length, 1);
  const [request] = need.requests;
  assert.ok(request instanceof NetRequest);
  const core = CORE.outputs.need;
  // The core form has the keys id, method, url, template, origin and headers.
  assert.deepEqual(Object.keys(core.requests[0]).sort(), ['headers', 'id', 'method', 'origin', 'template', 'url']);
  const fromGetters = wireForm(
    { ...need, requests: need.requests.map((item) => wireForm(item, core.requests[0])) },
    core,
  );
  assert.deepEqual(fromGetters, core);
  assert.equal(JSON.stringify(fromGetters), JSON.stringify(core), 'the same bytes as the core');

  // toJSON and inspect give the template form only: no expanded path, no header.
  const expanded = new URL(request.url).pathname;
  assert.equal(request.template.includes(expanded), false, 'control: the expanded path is not in the template');
  assert.deepEqual(request.toJSON(), {
    id: core.requests[0].id,
    method: core.requests[0].method,
    template: core.requests[0].template,
    origin: core.requests[0].origin,
  });
  assert.equal(json.includes(expanded), false, 'the JSON text shows no expanded path');
  assert.equal(shown.includes(expanded), false, 'the inspect text shows no expanded path');
  assert.equal(json.includes('Authorization'), false, 'the JSON text shows no header');
  assert.equal(shown.includes('Authorization'), false, 'the inspect text shows no header');
});

test('AC-33: the URL and the headers of a request are not enumerable, and JS can not make a request', () => {
  const need = compileStep(entry('https://a.example/a'), { network: stepNetwork(['a.example']) }, START);
  const [request] = need.requests;
  assert.deepEqual(Object.keys(request), []);
  const enumerated = [];
  for (const key in request) enumerated.push(key);
  assert.equal(enumerated.includes('url'), false);
  assert.equal(enumerated.includes('headers'), false);
  assert.equal(enumerated.includes('body'), false);
  // Control: the getters give the sender fields. A GET request has no body.
  assert.equal(request.url, 'https://a.example/a');
  assert.deepEqual(request.headers, []);
  assert.equal(request.body, null);
  assert.throws(() => new NetRequest());
});

test('TP-75 (napi row): each shared vector gives its request bytes or its code, as the Rust row does', () => {
  const { variable, vectors, sources, allow } = VECTORS;
  assert.equal(vectors.length, 12);
  assert.equal(vectors[0].name, 'abc');
  // Control: the first vector gives bytes in each placement.
  for (const placement of ['path', 'query', 'header']) assert.equal(vectors[0][placement].code, undefined);
  for (const vector of vectors) {
    const value = String.fromCodePoint(...vector.codepoints.map((point) => parseInt(point.slice(2), 16)));
    const options = { vars: { [variable]: value }, network: stepNetwork(allow) };
    for (const placement of ['path', 'query', 'header']) {
      const expected = vector[placement];
      const label = `${vector.name} ${placement}`;
      let step;
      try {
        step = compileStep(sources[placement], options, START);
      } catch (err) {
        assert.equal(err.code, expected.code, label);
        continue;
      }
      assert.equal(expected.code, undefined, `${label}: expected the code`);
      assert.equal(step.kind, 'need', label);
      assert.equal(step.requests.length, 1, label);
      const [request] = step.requests;
      if (placement === 'header') {
        assert.equal(request.headers[0].name, 'X-V', label);
        assert.equal(request.headers[0].value, expected.value, label);
      } else {
        assert.equal(request.url, expected.url, label);
      }
    }
  }
});

test('TP-75 (napi body row): each shared vector with a body row gives its body bytes, as the Rust row does', () => {
  const { variable, vectors, sources, allow, methods } = VECTORS;
  const rows = vectors.filter((vector) => vector.body !== undefined);
  // Control: the rows hold the vector abc, and a vector with no body row is not compiled.
  assert.equal(rows.length, 5);
  assert.equal(rows[0].name, 'abc');
  const network = { ...stepNetwork(allow), allowMethods: methods };
  for (const vector of rows) {
    const value = String.fromCodePoint(...vector.codepoints.map((point) => parseInt(point.slice(2), 16)));
    const step = compileStep(sources.body, { vars: { [variable]: value }, network }, START);
    assert.equal(step.kind, 'need', vector.name);
    assert.equal(step.requests.length, 1, vector.name);
    const [request] = step.requests;
    assert.equal(request.method, 'POST', vector.name);
    assert.ok(Buffer.isBuffer(request.body), `${vector.name}: the body is a Buffer`);
    assert.deepEqual(request.body, Buffer.from(vector.body.text, 'utf8'), vector.name);
  }
});

test('TP-78 (napi part): a state key that is not a request ID fails with the message of every surface', () => {
  const options = { network: stepNetwork(['a.example', 'b.example']) };
  const need = compileStep(TWO, options, START);
  assert.equal(need.requests.length, 2);
  // Control: the exact hex keys complete.
  const done = compileStep(TWO, options, answerEach(need, ok('{"n": 1}')));
  assert.equal(done.kind, 'done');
  assert.equal(done.result.output, '11\n');

  assertOptionsError(
    () => compileStep(TWO, options, { responses: { a: ok('{"n": 1}') } }),
    'invalid options: the fetch state holds a key that is not a request ID',
  );
});

test('TP-90 (napi part): a state with an options field, an unknown response field or an unknown failure kind fails', () => {
  const options = { network: stepNetwork(['a.example', 'b.example']) };
  const need = compileStep(TWO, options, START);
  const state = answerEach(need, ok('{"n": 1}'));
  // Control: an identical resume completes with the same result.
  const first = compileStep(TWO, options, state);
  assert.deepEqual(compileStep(TWO, options, state), first);
  assert.equal(first.result.output, '11\n');

  const id = need.requests[0].id;
  const withResponse = (response) => ({ responses: { ...state.responses, [id]: response } });
  const cases = [
    [
      { ...state, options: { allow: ['c.example'] } },
      'invalid options: the fetch state: unknown option key "options"; recognised keys are: responses',
    ],
    [
      withResponse({ ...ok('{"n": 1}'), cookies: [] }),
      'invalid options: a fetch state response: unknown option key "cookies"; recognised keys are: status, headers, body',
    ],
    [
      withResponse({ failed: 'refused' }),
      'invalid options: a fetch state response failure must be one of: timeout, connect, tls, address-refused, origin-refused, method-refused, body-too-large, headers-too-large, protocol',
    ],
  ];
  for (const [bad, message] of cases) assertOptionsError(() => compileStep(TWO, options, bad), message);
});

test('AC-38: each failure kind of a planted state gives the code, the message and the help of the core', () => {
  const { source, allow } = CORE.inputs.refusal;
  const options = { network: stepNetwork(allow) };
  const need = compileStep(source, options, START);
  assert.equal(need.requests.length, 1);
  const { id } = need.requests[0];
  const kinds = Object.keys(CORE.outputs.refusals);
  assert.equal(kinds.length, 9);
  for (const kind of kinds) {
    const err = thrown(() => compileStep(source, options, { responses: { [id]: { failed: kind } } }));
    assert.deepEqual(errorForm(err), CORE.outputs.refusals[kind], kind);
  }
  // Control: a 200 answer to the same request completes.
  assert.equal(compileStep(source, options, { responses: { [id]: ok('{"n": 1}') } }).result.output, '1\n');
});

test('AC-38: an origin that is not in the allow list gives the code, the message and the help of the core', () => {
  const { source, allow } = CORE.inputs.denied;
  const err = thrown(() => compileStep(source, { network: stepNetwork(allow) }, START));
  assert.deepEqual(errorForm(err), CORE.outputs.denied);
  // Control: the same source with its origin in the allow list needs its request.
  const granted = compileStep(source, { network: stepNetwork(CORE.inputs.refusal.allow) }, START);
  assert.equal(granted.kind, 'need');
});

test('TP-84 (napi part): with no network option no export asks for a request', () => {
  const source = entry('https://a.example/a');
  assert.equal(thrown(() => compile(source)).code, 'mds::network_denied');
  const granted = { network: stepNetwork(['a.example']) };
  for (const options of [undefined, null, {}, { network: null }, { network: undefined }]) {
    assertOptionsError(() => compileStep(source, options, START), 'options needs the key "network"');
  }
  assertOptionsError(
    () => compileStep(source, { network: { allow: ['a.example'] } }, START),
    'invalid options: network needs the key "runKey"',
  );
  // Control: with the option, the step needs the one request.
  assert.equal(compileStep(source, granted, START).requests.length, 1);
});

test('TP-122 (napi part): the known-key lists hold network and its keys in one order', () => {
  const source = entry('https://a.example/a');
  const granted = { network: stepNetwork(['a.example']) };
  assertOptionsError(
    () => compileStep(source, { ...granted, extra: 1 }, START),
    'unknown option key "extra"; recognised keys are: basePath, vars, sourceMap, sourcesContent, network',
  );
  assertOptionsError(
    () => compileFileStep('main.mds', { ...granted, basePath: '.' }, START),
    'unknown option key "basePath"; recognised keys are: vars, sourceMap, sourcesContent, network',
  );
  assertOptionsError(
    () => compileStep(source, { network: { ...granted.network, extra: 1 } }, START),
    `invalid options: network: unknown option key "extra"; recognised keys are: ${STEP_KEYS}`,
  );
  // `compile` and the other sync exports refuse the network key (their lists do not change).
  assertOptionsError(
    () => compile(source, granted),
    'unknown option key "network"; recognised keys are: basePath, vars, sourceMap, sourcesContent',
  );
  assertOptionsError(
    () => compileFile('main.mds', granted),
    'unknown option key "network"; recognised keys are: vars, sourceMap, sourcesContent',
  );
  for (const call of [
    () => check(source, granted),
    () => checkFile('main.mds', granted),
    () => lint(source, granted),
    () => lintFile('main.mds', granted),
  ]) {
    const err = thrown(call);
    assert.equal(err.code, 'mds::invalid_options');
    assert.ok(err.message.startsWith('unknown option key "network"'));
  }
});

test('AC-42: compileFileStep refuses a bad network option before it reads the file', () => {
  const dir = project({});
  const cwd = process.cwd();
  try {
    process.chdir(dir);
    const missing = 'absent.mds';
    assertOptionsError(
      () => compileFileStep(missing, { network: { allow: ['a.example'], runKey: 'short' } }, START),
      'invalid options: network.runKey must be 64 lower-case hex digits',
    );
    // Control: a valid option reaches the missing entry.
    const err = thrown(() => compileFileStep(missing, { network: stepNetwork(['a.example']) }, START));
    assert.equal(err.code, 'mds::file_not_found');
    assert.equal(err.message, 'file not found: absent.mds');
  } finally {
    process.chdir(cwd);
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('compileFileStep compiles a file entry with planted responses, and lists the URL in template form', () => {
  const dir = project({ 'main.mds': '---\ndata:\n  a: https://a.example/items/{{id}}\n---\n{{a.n}}\n' });
  try {
    const main = path.join(dir, 'main.mds');
    const options = { vars: { id: '7' }, network: stepNetwork(['a.example']) };
    const need = compileFileStep(main, options, START);
    assert.equal(need.kind, 'need');
    assert.equal(need.requests[0].url, 'https://a.example/items/7');
    const done = compileFileStep(main, options, answerEach(need, ok('{"n": 5}')));
    assert.equal(done.kind, 'done');
    assert.equal(done.result.output, '5\n');
    assert.deepEqual(
      done.result.remoteInputs.map((input) => input.template),
      ['https://a.example/items/{{id}}'],
    );
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('the run key is absent from the message of a bad run key and of a refused option', () => {
  const wrong = `${RUN_KEY.slice(0, 63)}G`;
  const source = entry('https://a.example/a');
  const errors = [
    thrown(() => compileStep(source, { network: { allow: ['a.example'], runKey: wrong } }, START)),
    thrown(() => checkNetwork({ allow: ['a.example'], runKey: RUN_KEY })),
    thrown(() => compileStep(source, { network: { allow: [7], runKey: RUN_KEY } }, START)),
  ];
  // Each error is the option error of the addon, so the check below reads its texts.
  for (const err of errors) assert.equal(err.code, 'mds::invalid_options');
  const messages = errors.map((err) => `${err.message} ${err.help ?? ''} ${err.stack ?? ''}`);
  for (const text of messages) {
    assert.equal(text.includes(RUN_KEY), false, 'an error text holds no run key');
    assert.equal(text.includes(RUN_KEY.slice(0, 63)), false, 'an error text holds no part of a run key');
  }
  // Control: the check sees the key in a text that holds it.
  assert.equal(`x ${RUN_KEY} y`.includes(RUN_KEY), true, 'control: the check finds the key');
});

// ---------------------------------------------------------------------------
// checkNetwork and netLimits
// ---------------------------------------------------------------------------

test('checkNetwork accepts a sender option and refuses a run key or a bad option', () => {
  assert.equal(checkNetwork({ allow: ['a.example'], allowImports: true }), null);
  assertOptionsError(
    () => checkNetwork({ allow: ['a.example'], runKey: RUN_KEY }),
    `invalid options: network: unknown option key "runKey"; recognised keys are: ${SENDER_KEYS}`,
  );
  assertOptionsError(() => checkNetwork(undefined), 'invalid options: network must be an object, got null');
  assertOptionsError(
    () => checkNetwork({ allow: ['a.example'], allowImports: 'yes' }),
    'invalid options: network.allowImports must be a boolean, got string',
  );
});

test('TP-131 (napi part): a method grant of six items, with GET, with a repeated name or an unknown name fails on each export', () => {
  const source = postEntry('https://a.example/a');
  const vars = { v: 'abc' };
  const network = (allowMethods) => ({ ...stepNetwork(['a.example']), allowMethods });
  // Control: POST alone parses on each export. No call of this test sends a request.
  const need = compileStep(source, { vars, network: network(['POST']) }, START);
  assert.deepEqual(need.requests.map((request) => request.method), ['POST']);
  assert.equal(checkNetwork({ allow: ['a.example'], allowMethods: ['POST'] }), null);
  const grammar = 'expected POST, PUT, PATCH, DELETE or OPTIONS';
  const cases = [
    [['POST', 'PUT', 'PATCH', 'DELETE', 'OPTIONS', 'POST'], 'network.allowMethods: a method grant has at most 5 methods'],
    [['POST', 'GET'], 'network.allowMethods: GET and HEAD need no method grant'],
    [['PUT', 'PUT'], 'network.allowMethods: a method grant names a method twice'],
    [['POST', 'TRACE'], `network.allowMethods[1]: ${grammar}`],
    [['post'], `network.allowMethods[0]: ${grammar}`],
    ['POST', 'network.allowMethods must be an array, got string'],
  ];
  for (const [allowMethods, text] of cases) {
    const message = `invalid options: ${text}`;
    assertOptionsError(() => compileStep(source, { vars, network: network(allowMethods) }, START), message);
    assertOptionsError(() => checkNetwork({ allow: ['a.example'], allowMethods }), message);
    assertOptionsError(() => send(need.requests, { allow: ['a.example'], allowMethods }, START, DEADLINE_MS), message);
  }
  // The repeated-build mark of a step option refuses an effect method without its separate
  // grant; control: with the separate grant, the step needs the request.
  const repeated = { ...network(['POST']), repeatedBuild: true };
  const err = thrown(() => compileStep(source, { vars, network: repeated }, START));
  assert.equal(err.code, 'mds::network_denied');
  assert.ok(err.message.endsWith('repeated-build: an effect method in a repeated build needs its separate grant'));
  const opened = compileStep(source, { vars, network: { ...repeated, allowRepeatedMethods: true } }, START);
  assert.equal(opened.requests.length, 1);
});

test('netLimits gives the network limits of the core', () => {
  assert.deepEqual(netLimits(), CORE.outputs.limits);
  assert.deepEqual(Object.keys(netLimits()), [
    'requestTimeoutMs',
    'compileDeadlineMs',
    'maxParallelSends',
    'maxRequestsPerCompile',
    'maxResponseBytes',
    'maxRequestBodyBytes',
    'maxEffectSendsPerSession',
    'maxEffectRecordBytes',
  ]);
});

// ---------------------------------------------------------------------------
// send: listeners on 127.0.0.1:0 in this process
// ---------------------------------------------------------------------------

/** The request deadline of a send that a listener answers. */
const DEADLINE_MS = 10000;

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Wait until `check()` is true, at most 5 s. */
async function until(check, label) {
  for (let i = 0; i < 500; i += 1) {
    if (check()) return;
    await sleep(10);
  }
  assert.fail(label);
}

/** Answer a request with HTTP 200 and the JSON body `text`. */
function answer(res, text = '{"n": 1}') {
  res.writeHead(200, { 'content-length': Buffer.byteLength(text), connection: 'close' });
  res.end(text);
}

/**
 * An HTTP listener on 127.0.0.1:0. `handle(req, res)` answers each request (the
 * default answers at once). The listener counts its connections and keeps the
 * `authorization` header of each request.
 */
async function listen(handle = (_req, res) => answer(res)) {
  const authorizations = [];
  const server = http.createServer((req, res) => {
    authorizations.push(req.headers.authorization ?? null);
    handle(req, res);
  });
  return start(server, { authorizations });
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
 * An HTTP listener on 127.0.0.1:0 that reads the body of each request, keeps its method,
 * its content type and its body as UTF-8 text, and then answers HTTP 200 with `{"n": 1}`.
 */
async function listenBodies() {
  const requests = [];
  const decoder = new TextDecoder('utf-8');
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on('data', (chunk) => {
      if (Buffer.isBuffer(chunk)) chunks.push(chunk);
    });
    req.on('end', () => {
      const contentType = req.headers['content-type'] ?? null;
      requests.push({ method: req.method, contentType, body: decoder.decode(Buffer.concat(chunks)) });
      answer(res);
    });
  });
  return start(server, { requests });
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

/** Run the steps of `source` to the end: `send` each need step with `sender`. */
async function runSteps(source, options, sender, deadlineMs = DEADLINE_MS) {
  let state = START;
  for (let round = 0; round <= 64; round += 1) {
    const step = compileStep(source, options, state);
    if (step.kind === 'done') return step;
    state = await send(step.requests, sender, state, deadlineMs);
  }
  assert.fail('a compile needs at most one round per request and one more');
}

/** The message of the core for a failure kind, with the origin of `server`. */
function refusal(kind, server) {
  const core = CORE.outputs.refusals[kind];
  return { ...core, message: core.message.replaceAll('127.0.0.1:9', `127.0.0.1:${server.port}`) };
}

test('send refuses each argument that is not from a step, and sends nothing', async () => {
  const server = await listen();
  try {
    const source = entry(`${server.origin}/a`);
    const need = compileStep(source, { network: stepNetwork([server.origin]) }, START);
    const [request] = need.requests;
    const sender = { allow: [server.origin] };
    const notRequests = 'requests must be an array of the requests of a need step';
    // A wrapped request that is no longer an instance of the class.
    const [unclassed] = compileStep(source, { network: stepNetwork([server.origin]) }, START).requests;
    Object.setPrototypeOf(unclassed, Object.prototype);
    const refused = ['x', null, {}, [{ id: request.id, url: request.url }], [Object.create(NetRequest.prototype)], [unclassed]];
    for (const requests of refused) {
      assertOptionsError(() => send(requests, sender, START, DEADLINE_MS), notRequests);
    }
    const many = thrown(() => send(Array(65).fill(request), sender, START, DEADLINE_MS));
    assert.equal(many.code, 'mds::resource_limit');
    assert.equal(many.message, 'one send takes at most 64 requests');
    for (const deadline of [-1, Number.NaN]) {
      assertOptionsError(() => send([request], sender, START, deadline), 'deadlineMs must be a number of 0 or more');
    }
    assertOptionsError(
      () => send([request], { ...sender, runKey: RUN_KEY }, START, DEADLINE_MS),
      `invalid options: network: unknown option key "runKey"; recognised keys are: ${SENDER_KEYS}`,
    );
    assertOptionsError(
      () => send([request], sender, { responses: { a: ok('{}') } }, DEADLINE_MS),
      'invalid options: the fetch state holds a key that is not a request ID',
    );
    assert.equal(server.connections(), 0, 'no refused call connects');
    // Control: the request of the step, with good arguments, connects once.
    const state = await send([request], sender, START, DEADLINE_MS);
    assert.equal(server.connections(), 1);
    assert.equal(compileStep(source, { network: stepNetwork([server.origin]) }, state).result.output, '1\n');
  } finally {
    await server.close();
  }
});

test('a send past its deadline opens no connection, and a state rule of the core rejects its Promise', async () => {
  const server = await listen();
  try {
    const source = entry(`${server.origin}/a`);
    const [request] = compileStep(source, { network: stepNetwork([server.origin]) }, START).requests;
    const sender = { allow: [server.origin] };
    for (const deadline of [0, -0]) {
      const state = await send([request], sender, START, deadline);
      assert.deepEqual(state, { responses: { [request.id]: { failed: 'timeout' } } });
      assert.deepEqual(state.mayHaveSent, [false]);
      assert.equal(Object.hasOwn(state, 'mayHaveSent'), true);
      assert.equal(Object.prototype.propertyIsEnumerable.call(state, 'mayHaveSent'), false);
    }
    assert.equal(server.connections(), 0, 'a round past its deadline opens no connection');
    // Control: with time left, the round connects.
    const answered = await send([request], sender, START, DEADLINE_MS);
    assert.equal(server.connections(), 1);
    assert.deepEqual(answered.mayHaveSent, [true]);
    const err = await send([request], sender, answered, 0).then(
      () => assert.fail('the Promise rejects'),
      (error) => error,
    );
    assert.ok(err instanceof Error);
    assert.equal(err.code, 'mds::invalid_options');
    assert.equal(err.message, 'invalid options: the fetch state already holds a response for this request');
    assert.deepEqual(err.mayHaveSent, [false]);
    assert.equal(Object.prototype.propertyIsEnumerable.call(err, 'mayHaveSent'), false);
    assert.equal(server.connections(), 1);
  } finally {
    await server.close();
  }
});

test('TP-84 and TP-93 (napi part): a sync compile of an HTTP entry fails network_denied with zero connections', async () => {
  const server = await listen();
  const dir = project({ 'main.mds': entry(`${server.origin}/a`) });
  try {
    const source = entry(`${server.origin}/a`);
    assert.equal(thrown(() => compile(source)).code, 'mds::network_denied');
    assert.equal(thrown(() => compileFile(path.join(dir, 'main.mds'))).code, 'mds::network_denied');
    assert.equal(server.connections(), 0, 'no sync compile connects');
    // Control: the same entry through compileStep and send connects exactly once.
    const done = await runSteps(source, { network: stepNetwork([server.origin]) }, { allow: [server.origin] });
    assert.equal(done.result.output, '1\n');
    assert.equal(server.connections(), 1);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
    await server.close();
  }
});

test('TP-93 (napi part): a timer fires while a slow listener holds a send', async () => {
  const server = await listen((_req, res) => setTimeout(() => answer(res), 300));
  try {
    const source = entry(`${server.origin}/a`);
    const need = compileStep(source, { network: stepNetwork([server.origin]) }, START);
    let ticks = 0;
    const timer = setInterval(() => {
      ticks += 1;
    }, 10);
    let state;
    try {
      const pending = send(need.requests, { allow: [server.origin] }, START, DEADLINE_MS);
      assert.ok(pending instanceof Promise);
      state = await pending;
    } finally {
      clearInterval(timer);
    }
    assert.ok(ticks >= 3, 'the timer fires while the send waits');
    assert.equal(server.connections(), 1);
    assert.equal(compileStep(source, { network: stepNetwork([server.origin]) }, state).result.output, '1\n');
  } finally {
    await server.close();
  }
});

test('TP-117 (napi part): with eight sends held, a ninth makes no connection until one ends', async () => {
  const held = [];
  const server = await listen((_req, res) => held.push(res));
  try {
    const source = entry(`${server.origin}/a`);
    const options = { network: stepNetwork([server.origin]) };
    const need = compileStep(source, options, START);
    const sender = { allow: [server.origin] };
    const sends = [send(need.requests, sender, START, DEADLINE_MS)];
    // Control: one send under the cap connects at once.
    await until(() => server.connections() === 1, 'the first send connects');
    for (let i = 1; i < 8; i += 1) sends.push(send(need.requests, sender, START, DEADLINE_MS));
    await until(() => server.connections() === 8, 'eight sends connect');
    sends.push(send(need.requests, sender, START, DEADLINE_MS));
    await sleep(300);
    assert.equal(server.connections(), 8, 'the ninth send waits for a pool thread');
    answer(held.shift());
    await until(() => server.connections() === 9, 'the ninth send connects when one ends');
    await until(() => held.length === 8, 'the ninth request arrives');
    for (const res of held.splice(0)) answer(res);
    const states = await Promise.all(sends);
    for (const state of states) assert.equal(compileStep(source, options, state).result.output, '1\n');
  } finally {
    await server.close();
  }
});

test('eight rounds hold 64 connections and the ninth waits', { timeout: 15000 }, async () => {
  const held = new Map();
  const server = await listen((req, res) => held.set(req.url, res));
  try {
    const options = { network: stepNetwork([server.origin]) };
    const sender = { allow: [server.origin] };
    const rounds = Array.from({ length: 8 }, (_, round) => {
      const paths = Array.from({ length: 8 }, (_, i) => `/round/${round}/${i}`);
      const data = paths.map((url, i) => `  a${i}:\n    url: "${server.origin}${url}"`).join('\n');
      const output = paths.map((_, i) => `{{a${i}.n}}`).join(',');
      const source = `---\ndata:\n${data}\n---\n${output}\n`;
      const need = compileStep(source, options, START);
      assert.equal(need.kind, 'need');
      assert.equal(need.requests.length, paths.length);
      return { paths, source, requests: need.requests };
    });
    const sendRound = (requests) => {
      const pending = send(requests, sender, START, DEADLINE_MS);
      void pending.catch(() => {}); // The assertions below await each result.
      return pending;
    };
    const running = rounds.map(({ requests }) => sendRound(requests));
    const paths = rounds.flatMap((round) => round.paths);
    await until(() => paths.every((url) => held.has(url)), 'every request in the held rounds arrives');

    const marker = '/ninth';
    const ninthSource = entry(`${server.origin}${marker}`);
    const next = sendRound(compileStep(ninthSource, options, START).requests);
    await sleep(300);
    assert.equal(held.has(marker), false, 'the ninth request waits');
    assert.equal(server.connections(), 64, 'only the eight held rounds connect');

    for (const url of rounds[0].paths) {
      answer(held.get(url), JSON.stringify({ n: url }));
      held.delete(url);
    }
    await until(() => held.has(marker), 'the ninth request arrives after one round ends');
    assert.equal(server.connections(), 65);
    for (const [url, res] of held) answer(res, JSON.stringify({ n: url }));

    const results = Promise.all([...running, next]);
    let settled = false;
    const markSettled = () => { settled = true; };
    void results.then(markSettled, markSettled);
    await until(() => settled, 'all sends settle');
    const states = await results;
    for (const [i, round] of rounds.entries()) {
      assert.equal(compileStep(round.source, options, states[i]).result.output, `${round.paths.join(',')}\n`);
    }
    assert.equal(compileStep(ninthSource, options, states.at(-1)).result.output, `${marker}\n`);
  } finally {
    await server.close();
  }
});

test('TP-110 (napi part): a sender narrower than the step opens no connection, and the step fails at the allow list', async () => {
  const a = await listen();
  const b = await listen();
  try {
    const source = `---\ndata:\n  a:\n    url: "${a.origin}/a"\n  b:\n    url: "${b.origin}/b"\n---\n{{a.n}}{{b.n}}\n`;
    const options = { network: stepNetwork([a.origin, b.origin]) };
    const need = compileStep(source, options, START);
    assert.equal(need.requests.length, 2);
    const state = await send(need.requests, { allow: [b.origin] }, START, DEADLINE_MS);
    assert.equal(a.connections(), 0, 'the refused origin gets no connection');
    assert.equal(b.connections(), 1);
    assert.deepEqual(state.responses[need.requests[0].id], { failed: 'origin-refused' });
    assert.deepEqual(state.mayHaveSent, [false, true]);
    const err = thrown(() => compileStep(source, options, state));
    assert.deepEqual(errorForm(err), refusal('origin-refused', a));
    // The duplicate answer rejects the round. Only the request to B can leave.
    const partial = await send(need.requests, { allow: [b.origin] }, state, DEADLINE_MS).then(
      () => assert.fail('the Promise rejects'),
      (error) => error,
    );
    assert.equal(partial.code, 'mds::invalid_options');
    assert.deepEqual(partial.mayHaveSent, [false, true]);
    assert.equal(a.connections(), 0);
    assert.equal(b.connections(), 2);
    // Control: equal networks send each request once.
    const equal = await send(need.requests, { allow: [a.origin, b.origin] }, START, DEADLINE_MS);
    assert.equal(a.connections(), 1);
    assert.equal(b.connections(), 3);
    assert.equal(compileStep(source, options, equal).result.output, '11\n');
  } finally {
    await a.close();
    await b.close();
  }
});

test('TP-119 (napi part): a silent listener gives mds::network with the message of the core', async () => {
  const silent = await listenSilent();
  try {
    const source = entry(`${silent.origin}/a`);
    const options = { network: stepNetwork([silent.origin]) };
    const need = compileStep(source, options, START);
    const state = await send(need.requests, { allow: [silent.origin] }, START, 300);
    assert.equal(silent.connections(), 1);
    // The answer is the fixed failure kind: no text of the platform is in the state.
    assert.deepEqual(state, { responses: { [need.requests[0].id]: { failed: 'timeout' } } });
    const err = thrown(() => compileStep(source, options, state));
    assert.deepEqual(errorForm(err), refusal('timeout', silent));
  } finally {
    await silent.close();
  }
});

test('TP-99 (napi part): a narrower allow list refuses, and an unknown network key fails on each export', async () => {
  const server = await listen();
  try {
    const source = entry(`${server.origin}/a`);
    const narrow = thrown(() => compileStep(source, { network: stepNetwork(['http://127.0.0.1:1']) }, START));
    assert.equal(narrow.code, 'mds::network_denied');
    assert.ok(narrow.message.endsWith('allow-list: the origin is not in the allow list'));
    const need = compileStep(source, { network: stepNetwork([server.origin]) }, START);
    assertOptionsError(
      () => compileStep(source, { network: { ...stepNetwork([server.origin]), allowImport: true } }, START),
      `invalid options: network: unknown option key "allowImport"; recognised keys are: ${STEP_KEYS}`,
    );
    assertOptionsError(
      () => send(need.requests, { allow: [server.origin], allowImport: true }, START, DEADLINE_MS),
      `invalid options: network: unknown option key "allowImport"; recognised keys are: ${SENDER_KEYS}`,
    );
    assertOptionsError(
      () => checkNetwork({ allow: [server.origin], allowImport: true }),
      `invalid options: network: unknown option key "allowImport"; recognised keys are: ${SENDER_KEYS}`,
    );
    assert.equal(server.connections(), 0);
    // Control: the wider grant sends once.
    const done = await runSteps(source, { network: stepNetwork([server.origin]) }, { allow: [server.origin] });
    assert.equal(done.result.output, '1\n');
    assert.equal(server.connections(), 1);
  } finally {
    await server.close();
  }
});

test('TP-121 (napi part): an HTTP entry of an imported module needs allowImports', async () => {
  const server = await listen();
  const dir = project({
    'main.mds': '@import "./lib.mds" as lib\n@include lib\n',
    'lib.mds': entry(`${server.origin}/lib`),
  });
  try {
    const main = path.join(dir, 'main.mds');
    const err = thrown(() => compileFileStep(main, { network: stepNetwork([server.origin]) }, START));
    assert.equal(err.code, 'mds::network_denied');
    assert.ok(err.message.endsWith('import-opt-in: a network entry of an imported module needs the import opt-in'));
    assert.equal(server.connections(), 0);
    // Control: with allowImports, one connection.
    const options = { network: { ...stepNetwork([server.origin]), allowImports: true } };
    const need = compileFileStep(main, options, START);
    const state = await send(need.requests, { allow: [server.origin], allowImports: true }, START, DEADLINE_MS);
    assert.equal(server.connections(), 1);
    assert.equal(compileFileStep(main, options, state).result.output, '1\n');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
    await server.close();
  }
});

test('send does not repeat the compile step import check', { timeout: 15000 }, async () => {
  const server = await listen();
  const dir = project({
    'main.mds': '@import "./lib.mds" as lib\n@include lib\n',
    'lib.mds': entry(`${server.origin}/lib`),
  });
  try {
    const main = path.join(dir, 'main.mds');
    const network = stepNetwork([server.origin]);
    const denied = thrown(() => compileFileStep(main, { network: { ...network, allowImports: false } }, START));
    assert.equal(denied.code, 'mds::network_denied');
    assert.ok(denied.message.endsWith('import-opt-in: a network entry of an imported module needs the import opt-in'));
    assert.equal(server.connections(), 0);

    const options = { network: { ...network, allowImports: true } };
    const need = compileFileStep(main, options, START);
    assert.equal(need.kind, 'need');
    assert.deepEqual(need.requests.map((request) => request.url), [`${server.origin}/lib`]);
    const state = await send(need.requests, { allow: [server.origin], allowImports: false }, START, DEADLINE_MS);
    assert.equal(server.connections(), 1);
    assert.equal(compileFileStep(main, options, state).result.output, '1\n');
  } finally {
    await server.close();
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('TP-89 (napi part) and the run key: no request list, state, result or error shows a secret value or the run key', async () => {
  const plain = await listen();
  const notTls = await listenNotTls();
  try {
    // A secret origin must use https, and the addon takes no extra trust root, so the
    // request of the secret goes to a listener that answers the handshake with text.
    const secretOrigin = `https://127.0.0.1:${notTls.port}`;
    const secrets = { TOKEN: { value: PLANTED, origin: secretOrigin } };
    const allow = [plain.origin, secretOrigin];
    const options = { vars: { id: '7' }, network: { allow, secrets, runKey: RUN_KEY } };
    const sender = { allow, secrets };
    const secretSource =
      `---\ndata:\n  a:\n    url: "${secretOrigin}/items/{{id}}"\n    headers:\n` +
      "      Authorization: {secret: TOKEN, prefix: 'Bearer '}\n---\n{{a.n}}\n";
    const plainSource = entry(`${plain.origin}/a`);
    const need = compileStep(secretSource, options, START);
    const state = await send(need.requests, sender, START, DEADLINE_MS);
    const failed = thrown(() => compileStep(secretSource, options, state));
    const done = await runSteps(plainSource, options, sender);
    const narrow = { ...options, network: { ...options.network, allow: [secretOrigin] } };
    const denied = thrown(() => compileStep(plainSource, narrow, START));
    const refused = thrown(() => send(need.requests, { ...sender, runKey: RUN_KEY }, START, DEADLINE_MS));
    const texts = [
      JSON.stringify(need),
      util.inspect(need, { depth: null }),
      util.inspect(need, { depth: null, showHidden: true, getters: true }),
      ...need.requests.map((request) => JSON.stringify([request.url, request.headers])),
      JSON.stringify(state),
      JSON.stringify(done),
      notTls.received().toString('latin1'),
      ...[failed, denied, refused].map((err) => `${err.message} ${err.help ?? ''} ${err.stack ?? ''}`),
    ];
    // The secret value and the run key are absent, checked first, with fixed messages.
    for (const text of texts) {
      assert.equal(text.includes(PLANTED), false, 'a sink holds no secret value');
      assert.equal(text.includes(RUN_KEY), false, 'a sink holds no run key');
    }
    // Controls: the scan finds the planted values where they are, the need step holds
    // the secret header, and each call reached its listener.
    const optionsText = JSON.stringify(options);
    assert.ok(optionsText.includes(PLANTED) && optionsText.includes(RUN_KEY), 'the scan finds a planted value');
    assert.deepEqual(need.requests[0].headers, [{ name: 'Authorization', secret: 'TOKEN', prefix: 'Bearer ' }]);
    assert.deepEqual(state, { responses: { [need.requests[0].id]: { failed: 'tls' } } });
    assert.equal(failed.code, 'mds::network');
    assert.equal(notTls.connections(), 1);
    assert.ok(notTls.received().length > 0, 'the listener gets the handshake');
    assert.equal(plain.connections(), 1);
    assert.equal(done.result.output, '1\n');
    assert.equal(denied.code, 'mds::network_denied');
    assert.equal(refused.code, 'mds::invalid_options');
  } finally {
    await plain.close();
    await notTls.close();
  }
});

/** An HTTP listener on 127.0.0.1:0 that answers each path of `bodies` with HTTP 200 and keeps the paths. */
async function listenPaths(bodies) {
  const paths = [];
  const server = http.createServer((req, res) => {
    paths.push(req.url);
    const body = bodies[req.url];
    if (body === undefined) {
      res.writeHead(404, { 'content-length': 0, connection: 'close' });
      res.end();
    } else {
      answer(res, body);
    }
  });
  return start(server, { paths });
}

test('TP-96 (napi part): a response value in a next URL that gets 404 is absent from the error and the request lists', async () => {
  const MARKER = 'marker-from-response-405';
  const first = await listenPaths({ '/a': `{"x": "${MARKER}"}` });
  const second = await listenPaths({});
  try {
    const template = `${second.origin}/b/{{a.x}}`;
    const source = `---\ndata:\n  a:\n    url: "${first.origin}/a"\n  b:\n    url: "${template}"\n---\n{{b.n}}\n`;
    const options = { network: stepNetwork([first.origin, second.origin]) };
    const sender = { allow: [first.origin, second.origin] };
    const firstNeed = compileStep(source, options, START);
    const afterA = await send(firstNeed.requests, sender, START, DEADLINE_MS);
    const secondNeed = compileStep(source, options, afterA);
    const afterB = await send(secondNeed.requests, sender, afterA, DEADLINE_MS);
    const err = thrown(() => compileStep(source, options, afterB));
    // Check for the value first, with fixed messages. The URL getter holds the value,
    // so the request texts below leave it out.
    const texts = [
      `${err.message} ${err.help ?? ''} ${err.stack ?? ''}`,
      JSON.stringify(secondNeed),
      util.inspect(secondNeed, { depth: null }),
    ];
    for (const text of texts) assert.equal(text.includes(MARKER), false, 'a sink shows no response value');
    assert.equal(err.code, 'mds::network');
    assert.ok(err.message.includes(`URL "${template}"`), 'the error names the URL template');
    assert.ok(err.message.endsWith('the server answered with HTTP status 404'), 'the error names the status');
    // Control: the request object and the second listener hold the value.
    assert.equal(secondNeed.requests[0].url, `${second.origin}/b/${MARKER}`);
    assert.deepEqual(second.paths, [`/b/${MARKER}`]);
    assert.deepEqual(first.paths, ['/a']);
  } finally {
    await first.close();
    await second.close();
  }
});

test('TP-116 (napi part): start and resume give equal request IDs and request lists, and the output of the sent run', async () => {
  const server = await listenPaths({ '/user': '{"id": "u1"}', '/users/u1/repos': '{"count": 3}' });
  try {
    const source =
      '---\ndata:\n' +
      `  user:\n    url: "${server.origin}/user"\n` +
      `  repos:\n    url: "${server.origin}/users/{{user.id}}/repos"\n` +
      '---\n{{repos.count}}\n';
    const options = { network: stepNetwork([server.origin]) };
    const sent = await runSteps(source, options, { allow: [server.origin] });
    assert.equal(sent.result.output, '3\n');
    assert.deepEqual(server.paths, ['/user', '/users/u1/repos']);

    const form = (step) => step.requests.map((r) => ({ ...r.toJSON(), url: r.url, headers: r.headers }));
    const first = compileStep(source, options, START);
    assert.deepEqual(form(first), form(compileStep(source, options, START)));
    assert.deepEqual(first.requests.map((r) => r.url), [`${server.origin}/user`]);
    const afterUser = answerEach(first, ok('{"id": "u1"}'));
    const second = compileStep(source, options, afterUser);
    assert.deepEqual(form(second), form(compileStep(source, options, afterUser)));
    assert.deepEqual(second.requests.map((r) => r.url), [`${server.origin}/users/u1/repos`]);
    const state = { responses: { ...afterUser.responses, ...answerEach(second, ok('{"count": 3}')).responses } };
    const done = compileStep(source, options, state);
    assert.equal(done.kind, 'done');
    // The planted start and resume path gives the result of the sent run, field for field.
    assert.deepEqual(done.result, sent.result);
    assert.equal(server.connections(), 2);
  } finally {
    await server.close();
  }
});

// ---------------------------------------------------------------------------
// Effect methods and request bodies
// ---------------------------------------------------------------------------

/** The step option of a POST entry at `server`, with the method grant when `granted`. */
const postOptions = (server, vars, granted = true) => ({
  vars,
  network: granted ? { ...stepNetwork([server.origin]), allowMethods: ['POST'] } : stepNetwork([server.origin]),
});

test('TP-101 (napi part): a POST entry needs allowMethods, and with it one POST sends the body bytes', async () => {
  const server = await listenBodies();
  try {
    const source = postEntry(`${server.origin}/a`);
    const vars = { v: 'abc' };
    const err = thrown(() => compileStep(source, postOptions(server, vars, false), START));
    assert.equal(err.code, 'mds::network_denied');
    assert.ok(err.message.endsWith('method: the method is not in the method grant of the host'));
    assert.equal(server.connections(), 0, 'a refused method opens no connection');
    // Control: with the method grant, the compile sends one POST with the body bytes.
    const sender = { allow: [server.origin], allowMethods: ['POST'] };
    const done = await runSteps(source, postOptions(server, vars), sender);
    assert.equal(done.result.output, '1\n');
    assert.equal(server.connections(), 1);
    assert.deepEqual(server.requests, [{ method: 'POST', contentType: 'application/json', body: '{"v":"abc"}' }]);
  } finally {
    await server.close();
  }
});

test('TP-133 (napi part): a sender with no POST grant gets method-refused with zero connections, and the step fails at method', async () => {
  const server = await listenBodies();
  try {
    const source = postEntry(`${server.origin}/a`);
    const options = postOptions(server, { v: 'abc' });
    const need = compileStep(source, options, START);
    assert.deepEqual(need.requests.map((request) => request.method), ['POST']);
    const state = await send(need.requests, { allow: [server.origin] }, START, DEADLINE_MS);
    assert.equal(server.connections(), 0, 'a sender with a narrower method grant opens no connection');
    assert.deepEqual(state, { responses: { [need.requests[0].id]: { failed: 'method-refused' } } });
    const err = thrown(() => compileStep(source, options, state));
    assert.deepEqual(errorForm(err), refusal('method-refused', server));
    // Control: a sender with the POST grant sends once.
    const sent = await send(need.requests, { allow: [server.origin], allowMethods: ['POST'] }, START, DEADLINE_MS);
    assert.equal(server.connections(), 1);
    assert.equal(compileStep(source, options, sent).result.output, '1\n');
  } finally {
    await server.close();
  }
});

test('TP-142 (napi part): the body marker is absent from the JSON, inspect and error texts, and the body getter holds it', async () => {
  const server = await listenBodies();
  try {
    const source = postEntry(`${server.origin}/a`);
    const vars = { v: BODY_MARKER };
    const need = compileStep(source, postOptions(server, vars), START);
    const [request] = need.requests;
    const ungranted = thrown(() => compileStep(source, postOptions(server, vars, false), START));
    const state = await send(need.requests, { allow: [server.origin] }, START, DEADLINE_MS);
    const senderRefused = thrown(() => compileStep(source, postOptions(server, vars), state));
    const texts = [
      JSON.stringify(need),
      util.inspect(need, { depth: null }),
      JSON.stringify(request),
      util.inspect(request, { depth: null }),
      JSON.stringify(request.headers),
      JSON.stringify(state),
      ...[ungranted, senderRefused].map((err) => `${err.message} ${err.help ?? ''} ${err.stack ?? ''}`),
    ];
    // The body marker is absent, checked first, with a fixed message.
    for (const text of texts) assert.equal(text.includes(BODY_MARKER), false, 'a sink holds no body marker');
    // The body is a sender field: it is not enumerable and not in the template form.
    const enumerated = [];
    for (const key in request) enumerated.push(key);
    assert.equal(enumerated.includes('body'), false, 'the body is not enumerable');
    assert.deepEqual(Object.keys(request.toJSON()).sort(), ['id', 'method', 'origin', 'template']);
    assert.equal(ungranted.code, 'mds::network_denied');
    assert.equal(senderRefused.code, 'mds::network_denied');
    // Controls: the body getter and the listener hold the marker.
    assert.ok(Buffer.isBuffer(request.body), 'the body is a Buffer');
    const inGetter = Buffer.from(`{"v":"${BODY_MARKER}"}`, 'utf8').equals(request.body);
    assert.equal(inGetter, true, 'control: the body getter holds the marker');
    assert.equal(server.connections(), 0, 'the refused sender opens no connection');
    await send(need.requests, { allow: [server.origin], allowMethods: ['POST'] }, START, DEADLINE_MS);
    assert.equal(server.requests.length, 1);
    const inListener = server.requests[0].body.includes(BODY_MARKER);
    assert.equal(inListener, true, 'control: the listener gets the marker');
  } finally {
    await server.close();
  }
});
