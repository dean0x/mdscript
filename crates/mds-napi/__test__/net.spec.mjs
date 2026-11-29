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
  // Control: the getters give the sender fields.
  assert.equal(request.url, 'https://a.example/a');
  assert.deepEqual(request.headers, []);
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
      'invalid options: a fetch state response failure must be one of: timeout, connect, tls, address-refused, origin-refused, body-too-large, headers-too-large, protocol',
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
  assert.equal(kinds.length, 8);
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
    'invalid options: network: unknown option key "extra"; recognised keys are: allow, allowImports, secrets, runKey',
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
  const dir = project({ 'main.mds': entry('https://a.example/a') });
  try {
    const missing = path.join(dir, 'absent.mds');
    assertOptionsError(
      () => compileFileStep(missing, { network: { allow: ['a.example'], runKey: 'short' } }, START),
      'invalid options: network.runKey must be 64 lower-case hex digits',
    );
    // Control: with a good option, the read of the missing file fails.
    const err = thrown(() => compileFileStep(missing, { network: stepNetwork(['a.example']) }, START));
    assert.notEqual(err.code, 'mds::invalid_options');
  } finally {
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
    'invalid options: network: unknown option key "runKey"; recognised keys are: allow, allowImports, secrets',
  );
  assertOptionsError(() => checkNetwork(undefined), 'invalid options: network must be an object, got null');
  assertOptionsError(
    () => checkNetwork({ allow: ['a.example'], allowImports: 'yes' }),
    'invalid options: network.allowImports must be a boolean, got string',
  );
});

test('netLimits gives the network limits of the core', () => {
  assert.deepEqual(netLimits(), CORE.outputs.limits);
  assert.deepEqual(Object.keys(netLimits()), [
    'requestTimeoutMs',
    'compileDeadlineMs',
    'maxParallelSends',
    'maxRequestsPerCompile',
    'maxResponseBytes',
  ]);
});
