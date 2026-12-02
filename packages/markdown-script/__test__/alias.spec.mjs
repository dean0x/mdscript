// Smoke test: the markdown-script alias re-exports the full public API of
// @mdscript/mds, as the same objects, for ESM import and CommonJS require.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const mds = await import('@mdscript/mds');
const mdsKeys = Object.keys(mds).sort();

function assertSameExports(alias, label) {
  assert.deepEqual(Object.keys(alias).filter((key) => key !== 'module.exports').sort(), mdsKeys, `${label}: export names`);
  for (const key of mdsKeys) {
    assert.equal(alias[key], mds[key], `${label}: ${key} is not the same object`);
  }
}

test('@mdscript/mds has a non-empty export list (non-vacuity control)', () => {
  for (const name of ['init', 'compile', 'compileFile', 'check', 'lint', 'getBackend']) {
    assert.ok(mdsKeys.includes(name), `@mdscript/mds does not export ${name}`);
  }
});

test('ESM import gives the same exports as @mdscript/mds', async () => {
  assertSameExports(await import('markdown-script'), 'import');
});

test('CommonJS require gives the same exports as @mdscript/mds', () => {
  assertSameExports(require('markdown-script'), 'require');
});

test('the comparison detects a changed export (positive control)', () => {
  const changed = { ...mds, compile: () => '' };
  assert.throws(() => assertSameExports(changed, 'control'), /compile is not the same object/);
  const missing = { ...mds };
  delete missing.lint;
  assert.throws(() => assertSameExports(missing, 'control'), /export names/);
});

test('the alias compiles a template after init()', async () => {
  const alias = require('markdown-script');
  await alias.init();
  const result = alias.compile('Hello {{name}}!', { vars: { name: 'MDS' } });
  assert.equal(result.output, 'Hello MDS!\n');
});
