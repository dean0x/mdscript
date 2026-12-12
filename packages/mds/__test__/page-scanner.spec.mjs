import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs, { constants } from 'node:fs';
import { chmod, mkdir, mkdtemp, rm, truncate, writeFile } from 'node:fs/promises';
import { syncBuiltinESMExports } from 'node:module';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { buildModulesMap } from '../dist/util/module-scanner.js';
import { errorShape, loadEngines, rejectionOf, symlinkOrSkip, thrownBy } from './helpers.mjs';

const { native, wasm } = await loadEngines();
assert.ok(native && wasm, 'build both engines before running page scanner tests');
const page = '---\ntype: Rule\n---\n';
const entrySource = '@import "./k/rule.md" as rule\n{{rule.id}}\n';
const noModes = process.platform === 'win32' || process.getuid?.() === 0;

async function project(t) {
  const root = await mkdtemp(join(tmpdir(), 'mds-page-scan-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, 'k'));
  await writeFile(join(root, '.mdsroot'), '');
  await writeFile(join(root, 'main.mds'), entrySource);
  await writeFile(join(root, 'k', 'rule.md'), `${page}Body\n`);
  return { root, entry: join(root, 'main.mds'), rule: join(root, 'k', 'rule.md'), index: join(root, 'k', 'index.md') };
}

async function scanCompile(entry, options) {
  const { modules, aliases, entryFilename } = await buildModulesMap(entry, wasm, true, options);
  const source = modules[entryFilename];
  delete modules[entryFilename];
  return wasm.compile(source, { modules, moduleAliases: aliases, filename: entryFilename });
}

function patchFs(t, method, patch) {
  const original = fs.promises[method];
  fs.promises[method] = (...args) => patch(original, ...args);
  syncBuiltinESMExports();
  t.after(() => {
    fs.promises[method] = original;
    syncBuiltinESMExports();
  });
}

function fault(code) {
  return Object.assign(new Error('private filesystem detail'), { code });
}

test('a page body stays literal and only a module body adds an import', async (t) => {
  const { entry, rule } = await project(t);
  const body = '@import "./absent.mds" as x\n';
  await writeFile(entry, '@import "./k/rule.md" as rule\n{{rule.body}}\n');
  await writeFile(rule, page + body);
  const lookups = [];
  patchFs(t, 'lstat', (lstat, name, ...args) => {
    lookups.push(basename(name));
    return lstat(name, ...args);
  });
  const result = await scanCompile(entry);
  assert.equal(result.output, native.compileFile(entry).output);
  assert.equal(result.output.trim(), body.trim());
  assert.ok(lookups.includes('rule.md'));
  assert.ok(!lookups.includes('absent.mds'));
  await writeFile(rule, '---\ntype: mds\n---\n' + body);
  const err = await rejectionOf(scanCompile(entry), 'module with a missing child');
  assert.equal(err.code, 'mds::file_not_found');
  assert.deepEqual(errorShape(err), errorShape(thrownBy(() => native.compileFile(entry), 'native module')));
  assert.ok(lookups.includes('absent.mds'));
});

test('the nearest fenced index stops the probe and is read once for two pages', async (t) => {
  const { root, entry, index } = await project(t);
  await writeFile(index, '---\r\n');
  await mkdir(join(root, 'index.md')); // A probe above the nearest index must not reach this directory.
  await writeFile(join(root, 'k', 'second.md'), page);
  await writeFile(entry, entrySource + '@import "./k/second.md" as second\n{{second.id}}\n');
  const opens = [];
  patchFs(t, 'open', (open, name, ...args) => {
    opens.push(basename(name));
    return open(name, ...args);
  });
  const result = await scanCompile(entry);
  const expected = native.compileFile(entry);
  assert.equal(result.output, 'rule\nsecond\n');
  assert.equal(result.output, expected.output);
  assert.deepEqual(result.pages.map(({ id }) => id), expected.pages.map(({ id }) => id));
  assert.deepEqual(result.dependencies, ['k/rule.md', 'k/index.md', 'k/second.md']);
  assert.equal(opens.filter((name) => name === 'index.md').length, 1);
});

test('an absent or plain index falls back to the project root', async (t) => {
  const { entry, index } = await project(t);
  for (const text of [null, '--- \n']) {
    if (text !== null) await writeFile(index, text);
    const result = await scanCompile(entry);
    assert.equal(result.output, 'k/rule\n');
    assert.equal(result.output, native.compileFile(entry).output);
    assert.deepEqual(result.dependencies, text === null ? ['k/rule.md'] : ['k/rule.md', 'k/index.md']);
  }
});

test('a module alias cannot redirect an absent bundle probe', { skip: process.platform === 'win32' }, async (t) => {
  const { root, entry } = await project(t);
  const nested = join(root, 'other', 'nested');
  await mkdir(nested, { recursive: true });
  await writeFile(join(root, 'other', 'index.md'), '---\ntype: mds\n---\n');
  await symlinkOrSkip(t, nested, join(root, 'k', 'sub'), 'dir');
  const alias = '@import "./k/sub/../index.md" as other\n';
  for (const source of [alias + entrySource, entrySource + alias]) {
    await writeFile(entry, source);
    assert.equal(native.compileFile(entry).output, 'k/rule\n');
    const err = await rejectionOf(scanCompile(entry), 'probe alias conflict');
    assert.equal(err.code, 'mds::import');
    assert.match(err.message, /one module key/);
  }
});

const indexFaults = [
  ['directory', 'mds::io', async (_t, index) => mkdir(index)],
  ['link', 'mds::io', (t, index, rule) => symlinkOrSkip(t, rule, index, 'file')],
  ['FIFO', 'mds::io', (_t, index) => execFileSync('mkfifo', [index])],
  ['size', 'mds::resource_limit', async (_t, index) => {
    await writeFile(index, '');
    await truncate(index, 10 * 1024 * 1024 + 1);
  }],
  ['UTF-8', 'mds::io', (_t, index) => writeFile(index, Buffer.from([0xff]))],
  ['permission', 'mds::io', async (_t, index) => writeFile(index, '---\n', { mode: 0o000 })],
];
for (const [kind, code, plant] of indexFaults) {
  test(`an index ${kind} fault stops both engines`, {
    skip: (kind === 'FIFO' && process.platform === 'win32') || (kind === 'permission' && noModes),
  }, async (t) => {
    const { entry, index, rule } = await project(t);
    if (await plant(t, index, rule) === false) return;
    const err = await rejectionOf(scanCompile(entry), kind);
    const expected = thrownBy(() => native.compileFile(entry), kind);
    assert.equal(expected.code, code);
    assert.equal(err.code, expected.code);
    if (code === 'mds::io') {
      assert.match(err.message, /^cannot probe k\/index\.md: /);
    } else {
      assert.match(err.message, /: k\/index\.md$/);
    }
    assert.doesNotMatch(err.message, /mds-page-scan-/);
    if (kind === 'link') {
      await writeFile(entry, '@import "./k/index.md" as index\n');
      const link = await rejectionOf(scanCompile(entry), 'linked import');
      assert.equal(link.code, 'mds::import');
      assert.deepEqual(errorShape(link), errorShape(thrownBy(() => native.compileFile(entry), 'native linked import')));
    }
  });
}

for (const maxAggregateSize of [undefined, Buffer.byteLength(entrySource)]) {
  const leg = maxAggregateSize === undefined ? 'read-ahead' : 'walk';
  test(`a regular .md file replaced by a FIFO at open fails in the ${leg}`, { skip: process.platform === 'win32' }, async (t) => {
    const { entry, rule } = await project(t);
    const options = { maxAggregateSize };
    assert.equal((await scanCompile(entry, options)).output, 'k/rule\n');
    let opens = 0;
    // A read-ahead must open the regular file to learn that it cannot admit its size.
    const swapAt = maxAggregateSize === undefined ? 1 : 2;
    await writeFile(rule, page + 'X'.repeat(256));
    patchFs(t, 'open', async (open, name, flags, ...args) => {
      if (basename(name) === 'rule.md' && ++opens === swapAt) {
        // Refuse to plant a FIFO if the flag is absent. The test must not hang in RED.
        assert.ok(flags & constants.O_NONBLOCK, 'the .md open must not block');
        await rm(rule);
        execFileSync('mkfifo', [rule]);
      }
      return open(name, flags, ...args);
    });
    const err = await rejectionOf(scanCompile(entry, options), leg);
    assert.equal(opens, swapAt);
    assert.equal(err.code, 'mds::io');
    assert.equal(err.message, 'cannot read k/rule.md: not a regular file');
  });
}

for (const site of ['first lstat', 'lstat after failed open', 'index lstat']) {
  test(`a permission fault at the ${site} is not absence`, async (t) => {
    const { entry } = await project(t);
    let nextLstatFails = site !== 'lstat after failed open';
    if (!nextLstatFails) {
      patchFs(t, 'open', async (open, name, ...args) => {
        if (basename(name) !== 'rule.md') return open(name, ...args);
        nextLstatFails = true;
        throw fault('EIO');
      });
    }
    patchFs(t, 'lstat', async (lstat, name, ...args) => {
      const target = site === 'index lstat' ? 'index.md' : 'rule.md';
      if (basename(name) === target && nextLstatFails) throw fault('EACCES');
      return lstat(name, ...args);
    });
    const err = await rejectionOf(scanCompile(entry), site);
    assert.equal(err.code, 'mds::io');
    assert.match(err.message, /EACCES/);
    assert.doesNotMatch(err.message, /private filesystem detail/);
  });
}

test('an import below an unsearchable parent fails on both engines', { skip: noModes }, async (t) => {
  const { root, entry } = await project(t);
  const dir = join(root, 'k');
  try {
    await chmod(dir, 0o000);
    const err = await rejectionOf(scanCompile(entry), 'inaccessible parent');
    assert.equal(err.code, 'mds::io');
    assert.equal(err.message, 'cannot resolve ./k/rule.md: EACCES');
    assert.equal(thrownBy(() => native.compileFile(entry), 'native lookup').code, err.code);
  } finally {
    await chmod(dir, 0o755);
  }
});

test('the scanner and binding agree at the page count cap and one more', async (t) => {
  const { root, entry } = await project(t);
  const modules = {};
  const imports = [];
  for (let i = 0; i < 1025; i += 1) {
    const key = `p${i}.md`;
    modules[key] = page;
    imports.push(`@import "./${key}" as p${i}\n`);
    await writeFile(join(root, key), page);
  }
  const extra = modules['p1024.md'];
  delete modules['p1024.md'];
  const source = imports.slice(0, 1024).join('');
  await writeFile(entry, source);
  const map = await buildModulesMap(entry, wasm, true, { maxModules: 0 });
  assert.equal(Object.keys(map.modules).length, 1025);
  assert.equal(wasm.compile(source, { modules }).pages.length, 1024);
  modules['p1024.md'] = extra;
  await writeFile(entry, imports.join(''));
  const err = await rejectionOf(buildModulesMap(entry, wasm, true), 'scanner page count');
  assert.match(err.message, /OKF page inputs \(max 1024 files\)/);
  assert.equal(err.code, thrownBy(() => wasm.compile(source, { modules }), 'binding page count').code);
});

test('the scanner and binding count exact page and probe bytes', async (t) => {
  const { root, entry, index } = await project(t);
  const modules = { 'k/index.md': '' };
  const imports = [];
  for (let i = 0; i < 4; i += 1) {
    const key = `k/p${i}.md`;
    const bytes = 8 * 1024 * 1024;
    const text = page + 'é'.repeat((bytes - Buffer.byteLength(page)) / 2);
    // Pad the one odd byte left by the marker.
    modules[key] = text.padEnd(text.length + bytes - Buffer.byteLength(text), 'x');
    imports.push(`@import "./${key}" as p${i}\n`);
    await writeFile(join(root, key), modules[key]);
  }
  const source = imports.join('');
  await writeFile(entry, source);
  await writeFile(index, '');
  const atCap = await buildModulesMap(entry, wasm, true);
  assert.equal(Object.keys(atCap.modules).length, 6);
  assert.equal(wasm.compile('OK\n', { modules }).output, 'OK\n');
  await writeFile(index, 'x');
  modules['k/index.md'] = 'x';
  const err = await rejectionOf(buildModulesMap(entry, wasm, true), 'scanner page bytes');
  assert.match(err.message, /OKF page inputs exceed 33554432 bytes/);
  assert.equal(err.code, thrownBy(() => wasm.compile('OK\n', { modules }), 'binding page bytes').code);
});
