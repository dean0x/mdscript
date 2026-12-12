/**
 * Backend contract parity tests for @mdscript/mds.
 * Tests: U-BC1 through U-BC20
 *
 * Shape tests use stub backends. Conversion parity tests require current native
 * and WASM builds and fail if either backend is absent.
 */
import { test, describe, before } from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { mkdtemp, mkdir, writeFile, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { compileFileOutcomes } from './helpers.mjs';
import {
  assertResultShape,
  readNetLimits,
  readWasmNetLimits,
  validateBackendMethods,
  BASE_METHODS,
  DRIVER_LIMIT_KEYS,
  NAPI_NET_CLASSES,
  NAPI_NET_METHODS,
  NODE_METHODS,
  WASM_EXPORTS,
  WASM_LIMIT_KEYS,
  WASM_NET_EXPORTS,
} from '../dist/backend/contract.js';
import { createWasmBackend, initWasmNode, validateWasmShape } from '../dist/backend/wasm.js';
import { createNativeBackend } from '../dist/backend/native.js';
import { buildModulesMap } from '../dist/util/module-scanner.js';
import { roundState } from '../dist/net/driver.js';
import { wasmRequest } from '../dist/net/request.js';

// Both live backends must reject the same unsupported value at the same field.
test('native and WASM conversion errors share their code and field prefix', async () => {
  const require = createRequire(import.meta.url);
  const native = createNativeBackend(require('../../../crates/mds-napi/mds-napi.node'));
  const wasm = createWasmBackend(await initWasmNode());
  const prefix = 'invalid options.vars: ';
  const summarize = (backend, bad) => {
    let error;
    try {
      backend.compile('ok', { vars: { bad } });
    } catch (caught) {
      error = caught;
    }
    assert.ok(error instanceof Error, 'the unsupported value must reach the converter');
    return [error.code, error.message.slice(0, prefix.length)];
  };
  // #479: a BigInt outside the i64/u64 range is refused by both backends.
  for (const bad of [Symbol('unsupported'), 2n ** 70n]) {
    assert.deepEqual(
      [summarize(native, bad), summarize(wasm, bad)],
      Array.from({ length: 2 }, () => ['mds::invalid_options', prefix]),
    );
  }
  const assertClean = (backend) => assert.equal(
    backend.compile('{{value}}', { vars: { value: 'ok' } }).output,
    'ok\n',
  );
  assertClean(native);
  assertClean(wasm);
  assert.throws(
    () => assertClean({ compile: () => ({ output: 'wrong' }) }),
    assert.AssertionError,
  );
});

test('napi and WASM return the same page records apart from the path form', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'mds-page-result-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  await writeFile(path.join(root, '.mdsroot'), '');
  const entry = path.join(root, 'main.mds');
  const page = '---\ntype: Rule\nstatus: review\n---\nBody\n';
  await writeFile(path.join(root, 'note.md'), page);
  const napi = createRequire(import.meta.url)('../../../crates/mds-napi/mds-napi.node');
  const wasm = await initWasmNode();
  for (const body of ['{{note.type}}\n', '@message user:\n{{note.type}}\n@end\n']) {
    await writeFile(entry, '@import "./note.md" as note\n' + body);
    const native = await napi.compileFile(entry);
    const { entryFilename: filename, modules, aliases } = await buildModulesMap(entry, wasm, true);
    const source = modules[filename];
    delete modules[filename];
    const virtual = wasm.compile(source, { filename, modules, moduleAliases: aliases });
    assert.deepEqual(virtual.pages, [{ path: 'note.md', id: 'note', type: 'Rule', status: 'review' }]);
    assert.deepEqual(native.pages, [{ ...virtual.pages[0], path: native.dependencies[0] }]);
    assert.ok(path.isAbsolute(native.pages[0].path));
  }
  assert.equal(Object.hasOwn(napi.compile('No page\n'), 'pages'), false);
  assert.equal(Object.hasOwn(wasm.compile('No page\n'), 'pages'), false);
});

test('the WASM scanner refuses a Markdown marker or header error before a body scan', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'mds-page-marker-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  await writeFile(path.join(root, '.mdsroot'), '');
  const entry = path.join(root, 'main.mds');
  const note = path.join(root, 'note.md');
  await writeFile(entry, '@import "./note.md" as note\nOK\n');
  const napi = createRequire(import.meta.url)('../../../crates/mds-napi/mds-napi.node');
  const wasm = await initWasmNode();
  const scanned = [];
  const scanner = {
    ...wasm,
    scanImportRecords(source, asBase) {
      scanned.push(source);
      return wasm.scanImportRecords(source, asBase);
    },
  };
  const summarize = ({ code, message }) => ({ code, message });
  for (const [header, code] of [
    ['title: "A\ntype: mds\nB"\ntype: Rule', 'mds::import'],
    ['type: mds # note', 'mds::import'],
    ['type: mds\ntitle: [', 'mds::yaml'],
  ]) {
    const source = `---\n${header}\n---\n@import "./absent.mds" as child\n`;
    await writeFile(note, source);
    scanned.length = 0;
    let expected;
    assert.throws(() => napi.compileFile(entry), (err) => {
      expected = summarize(err);
      return err.code === code;
    });
    await assert.rejects(() => buildModulesMap(entry, scanner, true), expected);
    assert.deepEqual(scanned, ['@import "./note.md" as note\nOK\n']);
  }
  const control = '---\ntype: mds\n---\nBody\n';
  await writeFile(note, control);
  const { modules } = await buildModulesMap(entry, scanner, true);
  assert.equal(modules['note.md'], control);
  assert.ok(scanned.includes(control));
});

test('napi lintVirtual caps page keys and UTF-8 bytes separately from modules', () => {
  const { lintVirtual } = createRequire(import.meta.url)('../../../crates/mds-napi/mds-napi.node');
  const modules = { 'main.mds': 'OK\n' };
  const pages = Object.fromEntries(Array.from({ length: 1024 }, (_, i) => [`p${i}.md`, 'Page']));
  assert.ok(Array.isArray(lintVirtual({ ...modules, ...pages }, 'main.mds').files));
  assert.throws(() => lintVirtual({ ...modules, ...pages, 'extra.md': '' }, 'main.mds'), {
    code: 'mds::resource_limit', message: 'modules exceeds maximum page file count of 1024 (1025 provided)',
  });
  const marked = Object.fromEntries(Array.from({ length: 257 }, (_, i) => [`m${i}.md`, '---\ntype: mds\n---\n']));
  assert.throws(() => lintVirtual({ ...modules, ...marked }, 'main.mds'), {
    code: 'mds::resource_limit', message: 'modules exceeds maximum module count of 257 (258 provided)',
  });

  const text = 'é'.repeat(4 * 1024 * 1024);
  const full = { ...modules, 'a.md': text, 'b.md': text, 'c.md': text, 'd.md': text };
  assert.ok(Array.isArray(lintVirtual(full, 'main.mds').files));
  assert.throws(() => lintVirtual({ ...full, 'd.md': text + 'x' }, 'main.mds'), {
    code: 'mds::resource_limit', message: 'modules page aggregate size exceeds maximum of 33554432 bytes',
  });
});

// #483: both backends refuse a BigInt in `vars` or `rules`, and the values that pass
// the depth and count limits convert alike. Each case runs on both live backends,
// and the test compares the two outcomes, the full message included. The cases that
// differ by design pin the result of each backend.
describe('#483: native and WASM convert vars and rules alike', () => {
  const require = createRequire(import.meta.url);
  let native;
  let wasm;
  before(async () => {
    native = createNativeBackend(require('../../../crates/mds-napi/mds-napi.node'));
    wasm = createWasmBackend(await initWasmNode());
  });
  const outcome = (backend, field, value, source = 'ok') => {
    try {
      return field === 'vars'
        ? { output: backend.compile(source, { vars: value }).output }
        : { version: backend.lint(source, { rules: value }).version };
    } catch (err) {
      return { code: err.code, message: err.message };
    }
  };
  // `make` builds a new value for each backend, so that a getter counts its own reads.
  const outcomes = (field, make, source) =>
    [native, wasm].map((backend) => outcome(backend, field, make(), source));
  const refusal = (field, detail) => ({
    code: 'mds::invalid_options',
    message: `invalid options.${field}: InvalidArg, ${detail}`,
  });
  const bigintDetail = 'typeof BigInt value could not be deserialized';
  const depthDetail = 'value nesting exceeds maximum depth of 1024';
  const countDetail = 'value has more than 1000000 entries';
  const nested = (levels) => {
    let value = 0;
    for (let level = 0; level < levels; level += 1) value = { value };
    return value;
  };

  for (const field of ['vars', 'rules']) {
    for (const [label, make] of [
      ['a BigInt value', () => ({ bad: 1n })],
      ['a BigInt in an array', () => ({ bad: [1, [2n]] })],
      ['a large BigInt in a nested object', () => ({ bad: { inner: { deep: 2n ** 70n } } })],
    ]) {
      test(`${field} holding ${label} is refused with one full message on both backends`, () => {
        const expected = refusal(field, bigintDetail);
        assert.deepEqual(outcomes(field, make), [expected, expected]);
      });
    }

    test(`${field} set to a BigInt is refused on both backends, each in its own words`, () => {
      // napi checks the type of the option before its walk and names a BigInt
      // "unknown". The WASM walk checks the BigInt first, the root included.
      assert.deepEqual(outcomes(field, () => 1n), [
        { code: 'mds::invalid_options', message: `options.${field} must be a plain object, got unknown` },
        refusal(field, bigintDetail),
      ]);
    });

    test(`${field} with a getter that gives a BigInt on its first read is refused on both backends`, () => {
      const make = () => {
        let reads = 0;
        return { get bad() { reads += 1; return reads === 1 ? 1n : 'off'; } };
      };
      const expected = refusal(field, bigintDetail);
      assert.deepEqual(outcomes(field, make), [expected, expected]);
    });

    test(`${field} with a getter that gives a string first and a BigInt later: native refuses it, WASM reads it once`, () => {
      const counted = () => {
        const state = { reads: 0 };
        const value = { get bad() { state.reads += 1; return state.reads === 1 ? 'off' : 1n; } };
        return { state, value };
      };
      const onNative = counted();
      assert.deepEqual(
        outcome(native, field, onNative.value),
        refusal(field, 'a value changed while it was read and could not be deserialized'),
      );
      const onWasm = counted();
      outcome(wasm, field, onWasm.value);
      assert.equal(onWasm.state.reads, 1, 'WASM must read each value once');
    });

    test(`${field} with a read that throws: WASM gives a coded error, native passes the exception through`, () => {
      const boom = new Error('boom');
      const getter = () => ({ get bad() { throw boom; } });
      const proxy = () => new Proxy({}, { ownKeys() { throw boom; } });
      for (const make of [getter, proxy]) {
        const [onNative, onWasm] = outcomes(field, make);
        assert.deepEqual(onNative, { code: undefined, message: 'boom' });
        assert.deepEqual(onWasm, refusal(field, 'a value could not be read'));
      }
    });

    test(`${field} nested past 1024 levels, or holding itself, is refused on both backends`, () => {
      const expected = refusal(field, depthDetail);
      const cyclic = () => {
        const value = {};
        value.self = value;
        return value;
      };
      assert.deepEqual(outcomes(field, () => nested(1025)), [expected, expected]);
      assert.deepEqual(outcomes(field, cyclic), [expected, expected]);
    });

    test(`${field} nested 1024 levels deep passes the depth check on both backends`, () => {
      const [onNative, onWasm] = outcomes(field, () => nested(1024));
      assert.notDeepEqual(onNative, refusal(field, depthDetail));
      assert.deepEqual(onWasm, onNative);
    });

    test(`${field} with more than 1000000 values is refused on both backends`, () => {
      const expected = refusal(field, countDetail);
      assert.deepEqual(outcomes(field, () => ({ bad: new Array(1_000_001).fill(0) })), [expected, expected]);
      const [onNative, onWasm] = outcomes(field, () => ({ bad: new Array(999_998).fill(0) }));
      assert.notDeepEqual(onNative, expected);
      assert.deepEqual(onWasm, onNative);
    });

    test(`${field} holding a Map with a BigInt is read as an empty object on both backends`, () => {
      // A Map has no own enumerable keys: neither backend reads its entries or
      // refuses the BigInt in one.
      const entry = () => new Map([['a', 1n]]);
      const clean = field === 'vars' ? { output: 'ok\n' } : { version: 1 };
      assert.deepEqual(outcomes(field, entry), [clean, clean]);
      // As a value inside `vars` or `rules`, the Map is an empty object. Under
      // `rules`, an object is not a severity string.
      const nestedMap = field === 'vars'
        ? clean
        : { code: 'mds::invalid_options', message: 'options.rules["m"] must be a severity string, got object' };
      assert.deepEqual(outcomes(field, () => ({ m: entry() })), [nestedMap, nestedMap]);
      if (field === 'vars') {
        const [onNative, onWasm] = outcomes(field, () => ({ m: entry() }), '{{m.a}}');
        assert.deepEqual(onWasm, onNative);
        assert.equal(onWasm.code, 'mds::syntax', 'the entry is not a field of the value');
      }
    });

    test(`${field} with an inherited BigInt key: native refuses it, WASM reads own keys only`, () => {
      assert.deepEqual(outcomes(field, () => Object.create({ bad: 1n })), [
        refusal(field, bigintDetail),
        field === 'vars' ? { output: 'ok\n' } : { version: 1 },
      ]);
    });

    // A typed array and an ArrayBuffer go through the WASM copy as they are, so that
    // serde_wasm_bindgen refuses them by their type. Neither backend reads an item.
    const byteArrayTail = 'invalid type: byte array, expected any valid JSON value';
    const byteArrayOnNative = refusal(field, byteArrayTail);
    const byteArrayOnWasm = {
      code: 'mds::invalid_options',
      message: `invalid options.${field}: Error: ${byteArrayTail}`,
    };

    test(`${field} holding a typed array or an ArrayBuffer is refused as a byte array, each backend in its own words`, () => {
      for (const make of [() => ({ bad: new Uint8Array(2) }), () => ({ bad: new ArrayBuffer(2) })]) {
        assert.deepEqual(outcomes(field, make), [byteArrayOnNative, byteArrayOnWasm]);
      }
    });

    test(`${field} holding a typed array with its own iterator is refused as a byte array and the iterator never runs`, () => {
      for (const [backend, expected] of [[native, byteArrayOnNative], [wasm, byteArrayOnWasm]]) {
        let reads = 0;
        const view = new Uint8Array(2);
        Object.defineProperty(view, Symbol.iterator, {
          value: function* () {
            reads += 1;
            yield 1n;
          },
        });
        assert.deepEqual(outcome(backend, field, { bad: view }), expected);
        assert.equal(reads, 0, 'neither backend may read an item of a typed array');
      }
    });

    test(`${field} holding a DataView: native refuses it as a byte array, WASM copies it as an object with no keys`, () => {
      const [onNative, onWasm] = outcomes(field, () => ({ bad: new DataView(new ArrayBuffer(2)) }));
      assert.deepEqual(onNative, byteArrayOnNative);
      // Under `rules`, an object is not a severity string.
      assert.deepEqual(onWasm, field === 'vars'
        ? { output: 'ok\n' }
        : { code: 'mds::invalid_options', message: 'options.rules["bad"] must be a severity string, got object' });
    });

    test(`${field} holding a BigInt64Array is refused on both backends, so that no BigInt reaches the compiler as a number`, () => {
      const [onNative, onWasm] = outcomes(field, () => ({ x: new BigInt64Array([1n]) }));
      // The text after the prefix is the own text of each converter. The native one
      // is a napi message, so that only its code and prefix are pinned.
      assert.equal(onNative.code, 'mds::invalid_options');
      assert.ok(onNative.message.startsWith(`invalid options.${field}: InvalidArg, `), onNative.message);
      assert.deepEqual(onWasm, {
        code: 'mds::invalid_options',
        message: `invalid options.${field}: Error: invalid type: JsValue(BigInt64Array), expected any valid JSON value`,
      });
    });
  }

  test('clean vars and rules give the same result on both backends', () => {
    const vars = {
      v: { s: 'x', n: 2.5, i: -3, t: true, f: false, z: null, o: { b: 'deep' }, a: [1, 'two', true, [4]] },
    };
    const source = '{{v.s}}|{{v.n}}|{{v.i}}|{{v.t}}|{{v.f}}|{{v.o.b}}\n' +
      '@for item in v.a:\n- {{item}}\n@end\n@if v.z == null:\nnull ok\n@end\n';
    const rendered = { output: 'x|2.5|-3|true|false|deep\n- 1\n- two\n- true\n- 4\nnull ok\n' };
    assert.deepEqual(outcomes('vars', () => vars, source), [rendered, rendered]);
    const linted = { version: 1 };
    assert.deepEqual(outcomes('rules', () => ({ 'unused-variable': 'off' })), [linted, linted]);
  });
});

test('native and WASM import refusals share code, message, span and importer source', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'mds-not-mds-parity-'));
  try {
    await mkdir(path.join(root, 'sub'));
    await writeFile(path.join(root, '.mdsroot'), '');
    const entry = path.join(root, 'a.mds');
    const importer = path.join(root, 'sub', 'b.mds');
    const entrySource = '@import "./sub/b.mds" as b\nEntry\n';
    const targetSource = '@import "./never.mds"\n';
    const directives = [
      ['alias import', '@import "./c.txt" as c'],
      ['merge import', '@import "./c.txt"'],
      ['selective import', '@import { f } from "./c.txt"'],
      ['named re-export', '@export f from "./c.txt"'],
      ['wildcard re-export', '@export * from "./c.txt"'],
      ['extends', '@extends "./c.txt"'],
      ['include namespace import', '@import "./c.txt" as c\n@include c'],
    ];
    await writeFile(entry, entrySource);
    await writeFile(path.join(root, 'sub', 'c.txt'), targetSource);
    await writeFile(path.join(root, 'sub', 'c.mds'), '@define f():\nOK\n@end\nBody\n');
    const cases = directives.flatMap(([label, directive]) => [
      [label, directive, 'c.txt', 'mds::not_mds', 'not an MDS file: ./c.txt'],
      [label, directive.replace('c.txt', 'missing.mds'), 'missing.mds', 'mds::file_not_found', 'file not found: ./missing.mds'],
    ]);
    for (const [label, directive, target, code, message] of cases) {
      await t.test(`${label}: ${code}`, async () => {
        const prefix = label === 'extends' ? '\n'.repeat(112) : '# Importer é\n'.repeat(8);
        const source = `${prefix}${directive}\n`;
        await writeFile(importer, source.replace(target, 'c.mds'));
        const cleanNative = await compileFileOutcomes('native', [entry]);
        const cleanWasm = await compileFileOutcomes('wasm', [entry]);
        assert.ok(Object.hasOwn(cleanNative[0], 'output'), 'the native control must compile');
        assert.deepEqual(cleanWasm, cleanNative, 'the valid target must compile on both backends');
        await writeFile(importer, source);
        const [native] = await compileFileOutcomes('native', [entry]);
        const [wasm] = await compileFileOutcomes('wasm', [entry]);
        const sources = { 'a.mds': entrySource, 'sub/b.mds': source, 'sub/c.txt': targetSource };
        const line = directive.split('\n')[0];
        const summarize = (err) => {
          // The JS error has no source-name field. Identify the source by its unique
          // byte slice instead of assuming that an in-bounds span belongs to b.mds.
          const files = Object.entries(sources).filter(([, text]) => err.span != null &&
            Buffer.from(text).subarray(err.span.offset, err.span.offset + err.span.length).toString() === line,
          ).map(([file]) => file);
          return [err.code, err.message, err.span?.offset ?? null, err.span?.length ?? null, files];
        };
        const expected = [code, message, Buffer.byteLength(prefix), Buffer.byteLength(line), ['sub/b.mds']];
        // Compare WASM directly with native, then pin the reference to the importer.
        assert.deepEqual([summarize(wasm), summarize(native)], [summarize(native), expected], label);
      });
    }
    await t.test('intermediate extends: mds::not_mds', async () => {
      const base = path.join(root, 'sub', 'c.mds');
      const importerSource = '@extends "./c.mds"\n';
      const directive = '@extends "./d.txt"';
      const prefix = '\n'.repeat(23);
      const source = `${prefix}${directive}\n`;
      await writeFile(importer, importerSource);
      await writeFile(path.join(root, 'sub', 'd.txt'), targetSource);
      await writeFile(path.join(root, 'sub', 'd.mds'), 'Body\n');
      await writeFile(base, source.replace('d.txt', 'd.mds'));
      const cleanNative = await compileFileOutcomes('native', [entry]);
      const cleanWasm = await compileFileOutcomes('wasm', [entry]);
      assert.ok(Object.hasOwn(cleanNative[0], 'output'), 'the intermediate-base control must compile');
      assert.deepEqual(cleanWasm, cleanNative, 'the intermediate-base control must match on both backends');
      await writeFile(base, source);
      const [native] = await compileFileOutcomes('native', [entry]);
      const [wasm] = await compileFileOutcomes('wasm', [entry]);
      const sources = {
        'a.mds': entrySource, 'sub/b.mds': importerSource,
        'sub/c.mds': source, 'sub/d.txt': targetSource,
      };
      const summarize = (err) => {
        const files = Object.entries(sources).filter(([, text]) => err.span != null &&
          Buffer.from(text).subarray(err.span.offset, err.span.offset + err.span.length).toString() === directive,
        ).map(([file]) => file);
        return [err.code, err.message, err.span?.offset ?? null, err.span?.length ?? null, files];
      };
      const expected = ['mds::not_mds', 'not an MDS file: ./d.txt', Buffer.byteLength(prefix), Buffer.byteLength(directive), ['sub/c.mds']];
      assert.deepEqual(wasm, native, 'the complete intermediate-base errors must match');
      assert.deepEqual([summarize(wasm), summarize(native)], [summarize(native), expected]);
    });
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test('native and WASM nested frontmatter failures keep their code and no outer span', async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'mds-frontmatter-parity-'));
  try {
    await mkdir(path.join(root, 'sub'));
    await writeFile(path.join(root, '.mdsroot'), '');
    const entry = path.join(root, 'a.mds');
    const importer = path.join(root, 'sub', 'b.mds');
    await writeFile(entry, '\n\n@import "./sub/b.mds" as b\nEntry\n');
    await writeFile(path.join(root, 'sub', 'c.txt'), 'Text\n');
    await writeFile(path.join(root, 'sub', 'c.mds'), 'Body\n');
    for (const [target, code, message] of [
      ['c.mds', null, null],
      ['missing.mds', 'mds::import', 'import error: file not found: "./missing.mds" (in frontmatter imports[0])'],
      ['c.txt', 'mds::not_mds', 'not an MDS file: ./c.txt'],
    ]) {
      await writeFile(importer, `---\nimports:\n  - path: ./${target}\n    as: c\n---\nBody\n`);
      const [native] = await compileFileOutcomes('native', [entry]);
      const [wasm] = await compileFileOutcomes('wasm', [entry]);
      if (code === null) {
        assert.deepEqual([wasm, native], [native, { output: '\n\nEntry\n' }], 'the valid target must compile');
      } else {
        const summarize = (err) => [err.code, err.message, err.span?.offset ?? null, err.span?.length ?? null];
        const expected = [code, message, null, null];
        assert.deepEqual([summarize(wasm), summarize(native)], [summarize(native), expected], target);
      }
    }
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test('native and WASM compileFile agree at 255–259 total modules in flat and nested graphs', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'mds-module-count-parity-'));
  try {
    await writeFile(path.join(root, '.mdsroot'), '');
    const cases = [];
    for (const nested of [false, true]) {
      for (const total of [255, 256, 257, 258, 259]) {
        const label = `${nested ? 'nested' : 'flat'}-${total}`;
        const dir = path.join(root, label);
        await mkdir(dir);
        const imports = (start) => Array.from({ length: total - start }, (_, i) => {
          const id = start + i;
          return `@import "./m${id}.mds" as m${id}\n`;
        }).join('');
        for (let i = 1; i < total; i++) {
          // Two modules stay in flight while the nested graph resolves its leaves.
          const source = nested && i === 1 ? `${imports(2)}Branch\n` : 'Leaf\n';
          await writeFile(path.join(dir, `m${i}.mds`), source);
        }
        const entry = path.join(dir, 'entry.mds');
        await writeFile(entry, `${nested ? '@import "./m1.mds" as m1\n' : imports(1)}OK\n`);
        cases.push({ label, entry, total });
      }
    }
    // The helper forces each public backend and fails if that backend is absent.
    const files = cases.map(({ entry }) => entry);
    const native = await compileFileOutcomes('native', files);
    const wasm = await compileFileOutcomes('wasm', files);
    const sharedMessage = native[cases.findIndex(({ total }) => total === 258)].message;
    assert.equal(typeof sharedMessage, 'string', 'native must refuse the first graph above the cap');
    for (const [i, { label, total }] of cases.entries()) {
      await t.test(label, () => {
        const expected = total <= 257 ? { output: 'OK\n' } : {
          code: 'mds::resource_limit', message: sharedMessage, help: null, span: null,
        };
        assert.deepEqual([wasm[i], native[i]], [native[i], expected], label);
      });
    }
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test('native and WASM compileFile agree on the compile memory limit and the frontmatter allowance', async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'mds-memory-parity-'));
  try {
    await writeFile(path.join(root, '.mdsroot'), '');
    // A frontmatter scalar of 1 MiB, with its key and newline.
    const x = 'a'.repeat(1024 * 1024 - 'x: \n'.length);
    const frontmatter = `---\nx: ${x}\n---\n`;
    // Functions f1 to fD: each body has 49 lines of x, then the length of the next call.
    const nested = (depth) => frontmatter + Array.from({ length: depth }, (_, i) => {
      const next = i + 1 < depth ? `{{length(f${i + 2}())}}\n` : '';
      return `@define f${i + 1}():\n${'{{x}}\n'.repeat(49)}${next}@end\n`;
    }).join('') + '{{length(f1())}}\n';
    // 66 aliases expand an 800 KB scalar past the 50 MiB parse allowance.
    const aliases = Array.from({ length: 66 }, () => '*a').join(', ');
    const overAllowance = `---\na: &a ${'x'.repeat(800_000)}\nb: [${aliases}]\n---\nHi\n`;
    // The inner body loses its last newline. The outer body ends in that length.
    const lines = 49 * (x.length + 1);
    const limit = (message) => ({
      code: 'mds::resource_limit', message: `resource limit exceeded: ${message}`, help: null, span: null,
    });
    const cases = [
      ['depth-2.mds', nested(2), { output: `${frontmatter}${lines + String(lines - 1).length}\n` }],
      ['depth-5.mds', nested(5), limit('compile memory exceeds maximum of 209715200 bytes')],
      ['frontmatter.mds', overAllowance, limit('frontmatter YAML expands beyond maximum of 52428800 bytes')],
    ];
    const files = [];
    for (const [name, source] of cases) {
      files.push(path.join(root, name));
      await writeFile(files.at(-1), source);
    }
    // The helper forces each public backend and fails if that backend is absent.
    const native = await compileFileOutcomes('native', files);
    const wasm = await compileFileOutcomes('wasm', files);
    // A WASM trap has no error code, so the expected errors also prove that WASM
    // returned an error object.
    assert.deepEqual([wasm, native], [native, cases.map(([, , expected]) => expected)]);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

// ---------------------------------------------------------------------------
// Method manifest assertions (AC-API-09)
// ---------------------------------------------------------------------------

describe('backend contract — method manifest', () => {
  test('U-BC1: BASE_METHODS contains compile, check, lint', () => {
    assert.deepEqual(
      [...BASE_METHODS].sort(),
      ['check', 'compile', 'lint'],
    );
  });

  test('U-BC2: NODE_METHODS contains compileFile, checkFile, lintFile', () => {
    assert.deepEqual(
      [...NODE_METHODS].sort(),
      ['checkFile', 'compileFile', 'lintFile'],
    );
  });

  test('U-BC3: WASM_EXPORTS contains BASE_METHODS plus lintVirtual, scanImportRecords, preflightModule, preflightData and the step API', () => {
    const expected = [
      ...BASE_METHODS,
      'lintVirtual',
      'scanImportRecords',
      'preflightModule',
      'preflightData',
      'compileStep',
      'checkNetwork',
      'netLimits',
    ].sort();
    assert.deepEqual([...WASM_EXPORTS].sort(), expected);
  });

  test('U-BC3b: the step API lists name the napi and WASM exports that the network driver calls', () => {
    assert.deepEqual([...NAPI_NET_METHODS], ['compileStep', 'compileFileStep', 'send', 'checkNetwork', 'netLimits']);
    assert.deepEqual([...NAPI_NET_CLASSES], ['NetRequest']);
    assert.deepEqual([...WASM_NET_EXPORTS], ['compileStep', 'checkNetwork', 'netLimits']);
    for (const name of WASM_NET_EXPORTS) assert.ok(WASM_EXPORTS.includes(name), `WASM_EXPORTS holds ${name}`);
  });

  test('U-BC3c: the live addon and WASM module export every name of the step API lists', async () => {
    const require = createRequire(import.meta.url);
    const addon = require('../../../crates/mds-napi/mds-napi.node');
    const wasm = await initWasmNode();
    for (const name of [...NAPI_NET_METHODS, ...NAPI_NET_CLASSES]) {
      assert.equal(typeof addon[name], 'function', `the addon exports ${name}`);
    }
    for (const name of WASM_NET_EXPORTS) assert.equal(typeof wasm[name], 'function', `the WASM module exports ${name}`);
  });

  test('U-BC3d: a WASM module without a step export is refused at load', async () => {
    const wasm = { ...(await initWasmNode()) };
    // Control: the complete module passes.
    assert.doesNotThrow(() => validateWasmShape(wasm));
    for (const name of WASM_NET_EXPORTS) {
      const { [name]: _missing, ...incomplete } = wasm;
      assert.throws(
        () => validateWasmShape(incomplete),
        (err) => err instanceof Error && err.message.includes(`"${name}"`),
        `a missing ${name} is refused at load`,
      );
    }
  });

  test('U-BC3a: WASM_EXPORTS does NOT include compileMessages', () => {
    assert.ok(
      !WASM_EXPORTS.includes('compileMessages'),
      'WASM_EXPORTS must not include compileMessages after intrinsic-output refactor',
    );
  });
});

// ---------------------------------------------------------------------------
// validateBackendMethods
// ---------------------------------------------------------------------------

describe('backend contract — validateBackendMethods', () => {
  test('U-BC4: validateBackendMethods passes for a complete stub', () => {
    const stub = {
      compile: () => {},
      check: () => {},
      lint: () => {},
    };
    assert.doesNotThrow(() => validateBackendMethods(stub, BASE_METHODS, 'test stub'));
  });

  test('U-BC5: validateBackendMethods throws when a method is missing', () => {
    const stub = { compile: () => {} }; // missing check and lint
    assert.throws(
      () => validateBackendMethods(stub, BASE_METHODS, 'test stub'),
      (err) => {
        assert.ok(err instanceof Error);
        // First missing method in iteration order; must name the missing method.
        assert.ok(
          err.message.includes('check') || err.message.includes('lint'),
          `error must name a missing method, got: ${err.message}`,
        );
        assert.ok(
          err.message.includes('test stub'),
          `error must name the context, got: ${err.message}`,
        );
        return true;
      },
    );
  });

  test('U-BC6: validateBackendMethods tolerates extra methods beyond the manifest', () => {
    const stub = {
      compile: () => {},
      check: () => {},
      lint: () => {},
      extraMethod: () => {},
    };
    assert.doesNotThrow(() => validateBackendMethods(stub, BASE_METHODS, 'test stub'));
  });

  test('U-BC7: validateBackendMethods throws when a property exists but is not a function', () => {
    const stub = {
      compile: () => {},
      check: 42, // wrong type — missing lint too, but check is found first
    };
    assert.throws(
      () => validateBackendMethods(stub, BASE_METHODS, 'test stub'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(err.message.includes('check'), `expected "check" in message, got: ${err.message}`);
        return true;
      },
    );
  });
});

// ---------------------------------------------------------------------------
// assertResultShape — compile / kind='markdown' (AC-API-10)
// ---------------------------------------------------------------------------

describe('backend contract — assertResultShape compile kind=markdown', () => {
  test('U-BC8: compile kind=markdown — valid result passes', () => {
    assert.doesNotThrow(() =>
      assertResultShape({ kind: 'markdown', output: 'hello', warnings: [], dependencies: [] }, 'compile'),
    );
  });

  test('U-BC8a: compile kind=markdown — valid result with extra fields passes', () => {
    assert.doesNotThrow(() =>
      assertResultShape(
        { kind: 'markdown', output: 'hello', warnings: [], dependencies: [], extra: 'ignored' },
        'compile',
      ),
    );
  });

  test('U-BC8b: compile kind=markdown — wrong-typed output (number) is rejected (AC-API-11)', () => {
    assert.throws(
      () => assertResultShape({ kind: 'markdown', output: 42, warnings: [], dependencies: [] }, 'compile'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(err.message.includes('output'), `expected "output" in error, got: ${err.message}`);
        assert.ok(err.message.includes('compile'), `expected "compile" in error, got: ${err.message}`);
        assert.equal(/** @type {any} */ (err).code, 'mds::invalid_backend_result');
        return true;
      },
    );
  });

  test('U-BC8c: compile kind=markdown — missing dependencies is rejected', () => {
    assert.throws(
      () => assertResultShape({ kind: 'markdown', output: 'hello', warnings: [] }, 'compile'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(
          err.message.includes('dependencies'),
          `expected "dependencies" in error, got: ${err.message}`,
        );
        return true;
      },
    );
  });

  test('U-BC8d: compile kind=markdown — missing warnings is rejected', () => {
    assert.throws(
      () => assertResultShape({ kind: 'markdown', output: 'hello', dependencies: [] }, 'compile'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(err.message.includes('warnings'), `expected "warnings" in error, got: ${err.message}`);
        return true;
      },
    );
  });

  test('U-BC8e: compile kind=markdown — inactive field "messages" present is rejected (AC-API-10)', () => {
    assert.throws(
      () => assertResultShape(
        { kind: 'markdown', output: 'hello', messages: [], warnings: [], dependencies: [] },
        'compile',
      ),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(
          err.message.includes('messages') || err.message.includes('inactive'),
          `expected inactive-field error, got: ${err.message}`,
        );
        assert.equal(/** @type {any} */ (err).code, 'mds::invalid_backend_result');
        return true;
      },
    );
  });
});

// ---------------------------------------------------------------------------
// assertResultShape — compile / kind='messages' (AC-API-10)
// ---------------------------------------------------------------------------

describe('backend contract — assertResultShape compile kind=messages', () => {
  test('U-BC8f: compile kind=messages — valid result passes', () => {
    assert.doesNotThrow(() =>
      assertResultShape(
        { kind: 'messages', messages: [{ role: 'user', content: 'hi' }], warnings: [], dependencies: [] },
        'compile',
      ),
    );
  });

  test('U-BC8g: compile kind=messages — non-array messages is rejected (AC-API-11)', () => {
    assert.throws(
      () => assertResultShape(
        { kind: 'messages', messages: 'not-an-array', warnings: [], dependencies: [] },
        'compile',
      ),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(err.message.includes('messages'));
        assert.equal(/** @type {any} */ (err).code, 'mds::invalid_backend_result');
        return true;
      },
    );
  });

  test('U-BC8h: compile kind=messages — inactive field "output" present is rejected (AC-API-10)', () => {
    assert.throws(
      () => assertResultShape(
        { kind: 'messages', output: 'oops', messages: [], warnings: [], dependencies: [] },
        'compile',
      ),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(
          err.message.includes('output') || err.message.includes('inactive'),
          `expected inactive-field error, got: ${err.message}`,
        );
        assert.equal(/** @type {any} */ (err).code, 'mds::invalid_backend_result');
        return true;
      },
    );
  });

  test('U-BC8i: compile — unknown kind is rejected (AC-API-10)', () => {
    assert.throws(
      () => assertResultShape({ kind: 'unknown', warnings: [], dependencies: [] }, 'compile'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.equal(/** @type {any} */ (err).code, 'mds::invalid_backend_result');
        return true;
      },
    );
  });

  test('U-BC8j: compile — missing kind field is rejected (AC-API-10)', () => {
    assert.throws(
      () => assertResultShape({ output: 'hello', warnings: [], dependencies: [] }, 'compile'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.equal(/** @type {any} */ (err).code, 'mds::invalid_backend_result');
        return true;
      },
    );
  });
});

// ---------------------------------------------------------------------------
// assertResultShape — check
// ---------------------------------------------------------------------------

describe('backend contract — assertResultShape check', () => {
  test('U-BC9: check — valid result passes', () => {
    assert.doesNotThrow(() => assertResultShape({ warnings: [] }, 'check'));
  });

  test('U-BC9a: check — valid result with extra fields passes', () => {
    assert.doesNotThrow(() =>
      assertResultShape({ warnings: [], extra: true }, 'check'),
    );
  });

  test('U-BC9b: check — missing warnings is rejected (AC-API-11)', () => {
    assert.throws(
      () => assertResultShape({}, 'check'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(err.message.includes('warnings'), `expected "warnings" in error, got: ${err.message}`);
        assert.equal(/** @type {any} */ (err).code, 'mds::invalid_backend_result');
        return true;
      },
    );
  });
});

// ---------------------------------------------------------------------------
// assertResultShape — lint
// ---------------------------------------------------------------------------

describe('backend contract — assertResultShape lint', () => {
  test('U-BC9c: lint — valid result passes', () => {
    assert.doesNotThrow(() =>
      assertResultShape({ version: 1, files: [], truncated: false }, 'lint'),
    );
  });

  test('U-BC9d: lint — valid result with file entries and extra fields passes', () => {
    assert.doesNotThrow(() =>
      assertResultShape(
        {
          version: 1,
          files: [{ file: 'foo.mds', diagnostics: [] }],
          truncated: false,
          extra: 'ignored',
        },
        'lint',
      ),
    );
  });

  test('U-BC9e: lint — missing version is rejected', () => {
    assert.throws(
      () => assertResultShape({ files: [], truncated: false }, 'lint'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(err.message.includes('version'), `expected "version" in error, got: ${err.message}`);
        assert.equal(/** @type {any} */ (err).code, 'mds::invalid_backend_result');
        return true;
      },
    );
  });

  test('U-BC9f: lint — non-array files is rejected', () => {
    assert.throws(
      () => assertResultShape({ version: 1, files: 'bad', truncated: false }, 'lint'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(err.message.includes('files'), `expected "files" in error, got: ${err.message}`);
        assert.equal(/** @type {any} */ (err).code, 'mds::invalid_backend_result');
        return true;
      },
    );
  });

  test('U-BC9g: lint — missing truncated is rejected', () => {
    assert.throws(
      () => assertResultShape({ version: 1, files: [] }, 'lint'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(err.message.includes('truncated'), `expected "truncated" in error, got: ${err.message}`);
        assert.equal(/** @type {any} */ (err).code, 'mds::invalid_backend_result');
        return true;
      },
    );
  });
});

// ---------------------------------------------------------------------------
// assertResultShape — step results and remoteInputs; readNetLimits
// ---------------------------------------------------------------------------

/** Assert that `fn` throws mds::invalid_backend_result and names `field`. */
function assertShapeError(fn, field) {
  assert.throws(fn, (err) => {
    assert.equal(err.code, 'mds::invalid_backend_result');
    assert.ok(err.message.includes(field), `the message names ${field}`);
    return true;
  });
}

describe('backend contract — assertResultShape step and readNetLimits', () => {
  const markdown = { kind: 'markdown', output: '', warnings: [], dependencies: [] };

  test('U-BC21: a done step with a compile result and a need step pass', () => {
    assert.doesNotThrow(() => assertResultShape({ kind: 'done', result: markdown }, 'step'));
    assert.doesNotThrow(() => assertResultShape({ kind: 'need', requests: [], bodyBytesLeft: 0 }, 'step'));
  });

  test('U-BC21a: a step with an unknown kind, a bad done result or a bad need field is refused', () => {
    assertShapeError(() => assertResultShape({ kind: 'waiting' }, 'step'), '"kind"');
    assertShapeError(() => assertResultShape({ kind: 'done', result: { kind: 'markdown' } }, 'step'), 'output');
    assertShapeError(() => assertResultShape({ kind: 'need', requests: {}, bodyBytesLeft: 1 }, 'step'), 'requests');
    for (const left of [-1, 1.5, '1', undefined]) {
      assertShapeError(() => assertResultShape({ kind: 'need', requests: [], bodyBytesLeft: left }, 'step'), 'bodyBytesLeft');
    }
  });

  test('U-BC21b: remoteInputs is optional on a compile result, and must be an array when present', () => {
    assert.doesNotThrow(() => assertResultShape({ ...markdown, remoteInputs: [] }, 'compile'));
    const messages = { kind: 'messages', messages: [], warnings: [], dependencies: [] };
    assert.doesNotThrow(() => assertResultShape({ ...messages, remoteInputs: [] }, 'compile'));
    assertShapeError(() => assertResultShape({ ...markdown, remoteInputs: {} }, 'compile'), 'remoteInputs');
    assertShapeError(() => assertResultShape({ ...messages, remoteInputs: 'x' }, 'compile'), 'remoteInputs');
  });

  test('pages is optional on both compile results and must be an array when present', () => {
    const messages = { kind: 'messages', messages: [], warnings: [], dependencies: [] };
    const page = { path: 'note.md', id: 'note', type: 'Rule', status: 'review' };
    for (const result of [markdown, messages]) {
      assert.doesNotThrow(() => assertResultShape(result, 'compile'));
      assert.doesNotThrow(() => assertResultShape({ ...result, pages: [page] }, 'compile'));
      assertShapeError(() => assertResultShape({ ...result, pages: page }, 'compile'), 'pages');
    }
  });

  test('U-BC22: readNetLimits reads each limit as a positive integer and refuses each other value', () => {
    const limits = Object.fromEntries(DRIVER_LIMIT_KEYS.map((key, i) => [key, i + 1]));
    assert.deepEqual(readNetLimits({ ...limits, extra: 'kept out' }, DRIVER_LIMIT_KEYS), limits);
    assert.ok(Object.isFrozen(readNetLimits(limits, DRIVER_LIMIT_KEYS)));
    assertShapeError(() => readNetLimits(null, DRIVER_LIMIT_KEYS), 'netLimits');
    for (const bad of [0, -1, 1.5, '8', undefined, Number.NaN]) {
      assertShapeError(() => readNetLimits({ ...limits, maxParallelSends: bad }, DRIVER_LIMIT_KEYS), 'maxParallelSends');
    }
    // The WASM list holds the driver list, the two transport caps and the body total.
    assert.deepEqual([...WASM_LIMIT_KEYS], [
      ...DRIVER_LIMIT_KEYS,
      'maxResponseHeaderBytes',
      'maxResolvedAddrs',
      'maxResponseBodyBytesPerCompile',
    ]);
    assertShapeError(() => readNetLimits(limits, WASM_LIMIT_KEYS), 'maxResponseHeaderBytes');
  });

  test('U-BC22b: readWasmNetLimits reads the WASM limits and the user agent, and refuses each other user agent', () => {
    const limits = Object.fromEntries(WASM_LIMIT_KEYS.map((key, i) => [key, i + 1]));
    const userAgent = 'mds-fetch/1.2.3-rc.1+b5';
    const read = readWasmNetLimits({ ...limits, userAgent, extra: 'kept out' });
    assert.deepEqual(read, { ...limits, userAgent });
    assert.ok(Object.isFrozen(read));
    assertShapeError(() => readWasmNetLimits({ userAgent }), 'requestTimeoutMs');
    const refused = [
      undefined, null, 7, '', 'mds-fetch', 'mds-fetch/', '/1.0.0', 'mds fetch/1.0.0',
      'mds-fetch/1.0.0 extra', 'mds-fetch/1.0.0\r\nx-extra: 1', `mds-fetch/${'1'.repeat(65)}`,
    ];
    for (const bad of refused) {
      assertShapeError(() => readWasmNetLimits({ ...limits, userAgent: bad }), 'userAgent');
    }
  });

  test('U-BC22a: the live napi and WASM limits read, and the driver limits of both equal the core fixture', async () => {
    const require = createRequire(import.meta.url);
    const addon = require('../../../crates/mds-napi/mds-napi.node');
    const core = require('../../../crates/mds-napi/__test__/fixtures/step-core.json');
    const napi = readNetLimits(addon.netLimits(), DRIVER_LIMIT_KEYS);
    const wasm = readWasmNetLimits((await initWasmNode()).netLimits());
    assert.deepEqual(napi, core.outputs.limits);
    assert.deepEqual(Object.fromEntries(DRIVER_LIMIT_KEYS.map((key) => [key, wasm[key]])), core.outputs.limits);
    // The body total holds more than one full share of each parallel send.
    assert.ok(wasm.maxResponseBodyBytesPerCompile >= wasm.maxResponseBytes * wasm.maxParallelSends);
    // The user agent is mds-fetch and the version of the release.
    assert.equal(wasm.userAgent, `mds-fetch/${require('../package.json').version}`);
  });
});

// ---------------------------------------------------------------------------
// Performance: O(1) validation — no per-element array traversal (AC-PERF-04)
// ---------------------------------------------------------------------------

describe('backend contract — O(1) array validation (AC-PERF-04)', () => {
  test('U-BC11: assertResultShape does not iterate 10k-element warnings array', () => {
    // Proxy wraps the large array. If assertResultShape accesses any element
    // (numeric index), the counter increments. The requirement is zero accesses.
    let elementAccessCount = 0;
    const bigWarnings = new Proxy(new Array(10_000).fill('w'), {
      get(target, prop) {
        if (typeof prop === 'string' && /^\d+$/.test(prop)) {
          elementAccessCount += 1;
        }
        return Reflect.get(target, prop);
      },
    });

    assertResultShape(
      { kind: 'markdown', output: 'ok', warnings: bigWarnings, dependencies: [] },
      'compile',
    );
    assert.equal(
      elementAccessCount,
      0,
      `assertResultShape must not access array elements; accessed ${elementAccessCount} element(s)`,
    );
  });

  test('U-BC12: assertResultShape does not iterate 10k-element messages array', () => {
    let elementAccessCount = 0;
    const bigMessages = new Proxy(new Array(10_000).fill({ role: 'user', content: 'hi' }), {
      get(target, prop) {
        if (typeof prop === 'string' && /^\d+$/.test(prop)) {
          elementAccessCount += 1;
        }
        return Reflect.get(target, prop);
      },
    });

    assertResultShape(
      { kind: 'messages', messages: bigMessages, warnings: [], dependencies: [] },
      'compile',
    );
    assert.equal(
      elementAccessCount,
      0,
      `assertResultShape must not access array elements; accessed ${elementAccessCount} element(s)`,
    );
  });

  test('U-BC12a: assertResultShape does not iterate 10k-element dependencies array', () => {
    let elementAccessCount = 0;
    const bigDeps = new Proxy(new Array(10_000).fill('/path/dep.mds'), {
      get(target, prop) {
        if (typeof prop === 'string' && /^\d+$/.test(prop)) {
          elementAccessCount += 1;
        }
        return Reflect.get(target, prop);
      },
    });

    assertResultShape(
      { kind: 'markdown', output: 'ok', warnings: [], dependencies: bigDeps },
      'compile',
    );
    assert.equal(
      elementAccessCount,
      0,
      `assertResultShape must not access array elements (deps); accessed ${elementAccessCount} element(s)`,
    );
  });
});

// ---------------------------------------------------------------------------
// Backend stub parity — both backends expose exactly the manifest method set (AC-API-09)
// ---------------------------------------------------------------------------

describe('backend contract — parity: WASM backend exposes BASE_METHODS (AC-API-09)', () => {
  // Build a minimal stub WasmModule for createWasmBackend, which calls only these.
  // Stubs return valid discriminated-union shapes.
  const validMarkdownResult = { kind: 'markdown', output: '', warnings: [], dependencies: [] };
  const validCheckResult = { warnings: [] };
  const validLintResult = { version: 1, files: [], truncated: false };

  const stubWasmModule = {
    compile: () => validMarkdownResult,
    check: () => validCheckResult,
    lint: () => validLintResult,
    lintVirtual: () => validLintResult,
  };

  const wasmBackend = createWasmBackend(stubWasmModule);

  test('U-BC13: WASM backend exposes every BASE_METHODS name as a function (includes lint)', () => {
    for (const method of BASE_METHODS) {
      assert.equal(
        typeof (/** @type {any} */ (wasmBackend))[method],
        'function',
        `WASM backend must have method "${method}"`,
      );
    }
  });

  test('U-BC13a: WASM backend does NOT expose NODE_METHODS (file ops are JS-side via wrapWithFileOps)', () => {
    for (const method of NODE_METHODS) {
      assert.notEqual(
        typeof (/** @type {any} */ (wasmBackend))[method],
        'function',
        `MdsBaseBackend (WASM) must not have file-op "${method}" before wrapWithFileOps`,
      );
    }
  });

  test('U-BC13b: WASM backend does NOT expose compileMessages (AC-API-12)', () => {
    assert.notEqual(
      typeof (/** @type {any} */ (wasmBackend))['compileMessages'],
      'function',
      'WASM backend must not have compileMessages after intrinsic-output refactor',
    );
  });

  test('U-BC13c: WASM backend compile returns valid kind=markdown result from stub', () => {
    const result = wasmBackend.compile('');
    assert.equal(result.kind, 'markdown');
    assertResultShape(result, 'compile');
  });
});

function nativeAddonStub(overrides = {}) {
  const validMarkdownResult = { kind: 'markdown', output: '', warnings: [], dependencies: [] };
  const validCheckResult = { warnings: [] };
  const validLintResult = { version: 1, files: [], truncated: false };

  return {
    compile: () => validMarkdownResult,
    check: () => validCheckResult,
    compileFile: () => validMarkdownResult,
    checkFile: () => validCheckResult,
    lint: () => validLintResult,
    lintFile: () => validLintResult,
    lintVirtual: () => validLintResult,
    compileStep: () => ({ kind: 'done', result: validMarkdownResult }),
    compileFileStep: () => ({ kind: 'done', result: validMarkdownResult }),
    send: () => Promise.resolve({ responses: {} }),
    checkNetwork: () => null,
    netLimits: () => ({}),
    NetRequest: class NetRequest {},
    ...overrides,
  };
}

describe('backend contract — network shapes', () => {
  const template = {
    id: 'a'.repeat(64),
    method: 'GET',
    template: 'https://example.test/{{item}}',
    origin: 'https://example.test',
  };
  const url = 'https://example.test/item';
  const headers = [{ name: 'accept', value: 'text/plain' }];
  const rawRequest = { ...template, url, headers };
  const need = (request) => ({ kind: 'need', requests: [request], bodyBytesLeft: 1 });

  /** The body cap of a request in these tests: 8 bytes. */
  const bodyCap = () => 8;

  describe('wasmRequest refuses malformed fields', () => {
    const cases = [
      ['refuses a short id', { id: 'a'.repeat(63) }, '"id"'],
      ['refuses a non-hex digit in the id', { id: 'a'.repeat(63) + 'g' }, '"id"'],
      ['refuses a method that is not a method name', { method: 'TRACE' }, '"method"'],
      ['refuses a method name in lower case', { method: 'post' }, '"method"'],
      ['refuses headers that are not an array', { headers: {} }, '"headers"'],
      ['refuses a header item that is not an object', { headers: ['text'] }, 'a header must be an object'],
      ['refuses a body that is not text', { method: 'POST', body: 7 }, '"body"'],
      ['refuses a body with no padding', { method: 'POST', body: 'YWI' }, '"body"'],
      ['refuses a body with a character outside base64', { method: 'POST', body: 'YW*=' }, '"body"'],
      ['refuses a body past the body cap', { method: 'POST', body: 'MDEyMzQ1Njc4' }, '"body"'],
    ];
    for (const [name, fields, detail] of cases) {
      test(name, () => assertShapeError(() => wasmRequest({ ...rawRequest, ...fields }, bodyCap), detail));
    }
  });

  test('wasmRequest takes each of the seven methods, and a body of exactly the cap', () => {
    for (const method of ['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE', 'OPTIONS']) {
      assert.equal(wasmRequest({ ...rawRequest, method }, bodyCap).method, method);
    }
    const request = wasmRequest({ ...rawRequest, method: 'POST', body: 'MDEyMzQ1Njc=' }, bodyCap);
    assert.deepEqual(request.body, new Uint8Array([0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37]));
  });

  test('WASM step gives a frozen request with only the template fields enumerable', () => {
    const backend = createWasmBackend({ compileStep: () => need(rawRequest) });
    const { requests: [request] } = backend.compileStep('ok');
    assert.ok(Object.isFrozen(request));
    assert.deepEqual({ ...request }, template);
    assert.equal(request.url, url);
    assert.deepEqual(request.headers, headers);
    assert.equal(request.body, null, 'a request with no body key has no body');
    for (const key of ['url', 'headers', 'body']) {
      assert.equal(Object.getOwnPropertyDescriptor(request, key)?.enumerable, false, `${key} is not enumerable`);
    }
  });

  test('WASM step reads the body cap from netLimits only for a request with a body', () => {
    let reads = 0;
    const netLimits = () => {
      reads += 1;
      return { ...Object.fromEntries(WASM_LIMIT_KEYS.map((key) => [key, 8])), userAgent: 'mds-fetch/1.0.0' };
    };
    const plain = createWasmBackend({ compileStep: () => need(rawRequest), netLimits }).compileStep('ok');
    assert.equal(plain.requests[0].body, null);
    assert.equal(reads, 0, 'a request with no body reads no limit');
    const withBody = { ...rawRequest, method: 'POST', body: 'MDEyMzQ1Njc=' };
    const posted = createWasmBackend({ compileStep: () => need(withBody), netLimits }).compileStep('ok');
    assert.equal(posted.requests[0].body.length, 8);
    assert.equal(reads, 1, 'a request with a body reads the cap once');
    const over = { ...withBody, body: 'MDEyMzQ1Njc4' };
    assertShapeError(() => createWasmBackend({ compileStep: () => need(over), netLimits }).compileStep('ok'), '"body"');
  });

  test('native step requires a NetRequest', () => {
    class NetRequest {}
    const step = (request) => createNativeBackend(nativeAddonStub({
      NetRequest,
      compileStep: () => need(request),
    })).compileStep('ok');
    const request = Object.assign(new NetRequest(), rawRequest);
    assert.equal(step(request).requests[0], request);
    assertShapeError(() => step({ ...request }), 'must be a NetRequest');
  });

  test('roundState requires a responses object', () => {
    const state = { responses: {} };
    assert.deepEqual(roundState(state), state);
    for (const bad of [{}, { responses: null }, { responses: [] }]) {
      assertShapeError(() => roundState(bad), '"responses"');
    }
  });

  test('no random source stops the driver before send', async () => {
    const result = { kind: 'markdown', output: 'ok', warnings: [], dependencies: [] };
    const addon = nativeAddonStub({
      netLimits: () => ({
        requestTimeoutMs: 1000,
        compileDeadlineMs: 1000,
        maxParallelSends: 1,
        maxRequestsPerCompile: 1,
        maxResponseBytes: 1,
        maxRequestBodyBytes: 1,
        maxEffectSendsPerSession: 1,
        maxEffectRecordBytes: 1,
      }),
      compileStep: (_source, _options, { responses }) => Object.hasOwn(responses, rawRequest.id)
        ? { kind: 'done', result }
        : need(request),
      send: async () => {
        sends += 1;
        return { responses: { [request.id]: { failed: 'timeout' } } };
      },
    });
    let sends = 0;
    const request = Object.assign(new addon.NetRequest(), rawRequest);
    const backend = createNativeBackend(addon);
    const options = { network: { allow: [template.origin] } };
    const original = Object.getOwnPropertyDescriptor(globalThis, 'crypto');
    const randomSource = { getRandomValues: (bytes) => bytes };
    try {
      Object.defineProperty(globalThis, 'crypto', { configurable: true, value: {} });
      await assert.rejects(backend.compileAsync('ok', options), { code: 'mds::internal' });
      assert.equal(sends, 0);

      Object.defineProperty(globalThis, 'crypto', { configurable: true, value: randomSource });
      assert.deepEqual(await backend.compileAsync('ok', options), result);
      assert.equal(sends, 1);
    } finally {
      if (original === undefined) delete globalThis.crypto;
      else Object.defineProperty(globalThis, 'crypto', original);
    }
  });
});

describe('backend contract — parity: native backend exposes BASE_METHODS + NODE_METHODS (AC-API-09)', () => {
  const stubAddon = nativeAddonStub();
  const nativeBackend = createNativeBackend(stubAddon);

  test('U-BC14g: createNativeBackend throws when a step export of the addon is missing', () => {
    // Control: the complete stub loads.
    assert.doesNotThrow(() => createNativeBackend({ ...stubAddon }));
    for (const name of [...NAPI_NET_METHODS, ...NAPI_NET_CLASSES]) {
      const { [name]: _missing, ...incomplete } = stubAddon;
      assert.throws(
        () => createNativeBackend(incomplete),
        (err) => err instanceof Error && err.message.includes(`"${name}"`),
        `a missing ${name} is refused at load`,
      );
    }
  });

  test('U-BC14: native backend exposes every BASE_METHODS name as a function', () => {
    for (const method of BASE_METHODS) {
      assert.equal(
        typeof (/** @type {any} */ (nativeBackend))[method],
        'function',
        `native backend must have method "${method}"`,
      );
    }
  });

  test('U-BC14a: native backend exposes every NODE_METHODS name as a function', () => {
    for (const method of NODE_METHODS) {
      assert.equal(
        typeof (/** @type {any} */ (nativeBackend))[method],
        'function',
        `native backend must have file-op method "${method}"`,
      );
    }
  });

  test('U-BC14b: createNativeBackend throws when a NODE_METHOD is missing from the addon (AC-API-09)', () => {
    const incompleteAddon = {
      compile: () => validMarkdownResult,
      check: () => validCheckResult,
      // missing compileFile and checkFile
    };
    assert.throws(
      () => createNativeBackend(incompleteAddon),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(
          err.message.includes('native addon'),
          `error must mention "native addon", got: ${err.message}`,
        );
        return true;
      },
    );
  });

  test('U-BC14c: native backend check returns valid result from stub', async () => {
    const result = nativeBackend.check('');
    assertResultShape(result, 'check');
  });

  test('U-BC14d: native backend compileFile returns valid result from stub', async () => {
    const result = await nativeBackend.compileFile('path/to/file.mds');
    assertResultShape(result, 'compile');
  });

  test('U-BC14f: native backend does NOT expose compileMessages or compileMessagesFile (AC-API-12)', () => {
    assert.notEqual(
      typeof (/** @type {any} */ (nativeBackend))['compileMessages'],
      'function',
      'native backend must not have compileMessages',
    );
    assert.notEqual(
      typeof (/** @type {any} */ (nativeBackend))['compileMessagesFile'],
      'function',
      'native backend must not have compileMessagesFile',
    );
  });
});
