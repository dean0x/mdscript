/**
 * Tests for @mdscript/vite-plugin. The build mode tests (#405) bind a listener on
 * 127.0.0.1:0 in this process.
 */
import { test, describe } from 'node:test';
import assert from 'node:assert/strict';
import { rmSync } from 'node:fs';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import mdsPlugin, { _setTransformerForTesting } from '../dist/index.js';
import {
  REPEATED_REFUSAL,
  exportOf,
  listen,
  postEntry,
  postNetwork,
  project,
} from '../../bundler-utils/__test__/net-harness.mjs';

// _setTransformerForTesting is gated behind NODE_ENV=test. Set it here so the
// test script stays a plain cross-platform `node --test` (a `NODE_ENV=test`
// prefix is POSIX-only and fails under Windows cmd.exe).
process.env.NODE_ENV = 'test';

const __dirname = dirname(fileURLToPath(import.meta.url));
const SIMPLE_MDS = resolve(__dirname, '../../mds/__test__/fixtures/simple.mds');

// ---------------------------------------------------------------------------
// Test helpers
// ---------------------------------------------------------------------------

function createPluginContext(overrides = {}) {
  const addedWatchFiles = [];
  const warnings = [];

  return {
    warn(msg) { warnings.push(msg); },
    addWatchFile(id) { addedWatchFiles.push(id); },
    get addedWatchFiles() { return addedWatchFiles; },
    get warnings() { return warnings; },
    ...overrides,
  };
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------
describe('mdsPlugin', () => {
  test('plugin has correct name', () => {
    const plugin = mdsPlugin();
    assert.equal(plugin.name, 'mds');
  });

  test('plugin enforces pre', () => {
    const plugin = mdsPlugin();
    assert.equal(plugin.enforce, 'pre');
  });

  test('has transform and buildStart hooks', () => {
    const plugin = mdsPlugin();
    assert.equal(typeof plugin.buildStart, 'function');
    assert.equal(typeof plugin.transform, 'function');
  });

  test('has handleHotUpdate hook', () => {
    const plugin = mdsPlugin();
    assert.equal(typeof plugin.handleHotUpdate, 'function');
  });

  test('transform returns null for non-mds file (before buildStart)', async () => {
    const plugin = mdsPlugin();
    const ctx = createPluginContext();
    const result = await plugin.transform.call(ctx, '', '/path/to/file.ts');
    assert.equal(result, null);
  });

  test('buildStart initializes transformer', async () => {
    const plugin = mdsPlugin();
    const ctx = createPluginContext();
    // Should not throw
    await plugin.buildStart.call(ctx);
    // After buildStart, transform should work for a real .mds fixture
    const result = await plugin.transform.call(ctx, '', SIMPLE_MDS);
    assert.ok(result !== null, 'should not return null for .mds after init');
    assert.ok(result.code.includes('export default'), 'should have export default');
    assert.equal(result.map, null);
  });

  test('transform returns null for non-mds after buildStart', async () => {
    const plugin = mdsPlugin();
    const ctx = createPluginContext();
    await plugin.buildStart.call(ctx);
    const result = await plugin.transform.call(ctx, '', '/path/to/file.ts');
    assert.equal(result, null);
  });

  test('transform calls addWatchFile for each dependency', async () => {
    const CONSUMER_MDS = resolve(__dirname, '../../mds/__test__/fixtures/import_consumer.mds');
    const plugin = mdsPlugin();
    const ctx = createPluginContext();
    await plugin.buildStart.call(ctx);
    await plugin.transform.call(ctx, '', CONSUMER_MDS);
    assert.ok(ctx.addedWatchFiles.length >= 1, 'expected at least one watch file');
  });

  test('handleHotUpdate sends full-reload for .mds file', () => {
    const plugin = mdsPlugin();
    const sentPayloads = [];
    const ctx = {
      file: '/path/to/file.mds',
      server: {
        ws: {
          send(payload) { sentPayloads.push(payload); },
        },
      },
    };
    const result = plugin.handleHotUpdate(ctx);
    assert.deepEqual(sentPayloads, [{ type: 'full-reload' }]);
    assert.deepEqual(result, []);
  });

  test('handleHotUpdate returns undefined for non-mds file', () => {
    const plugin = mdsPlugin();
    const ctx = {
      file: '/path/to/file.ts',
      server: { ws: { send() {} } },
    };
    const result = plugin.handleHotUpdate(ctx);
    assert.equal(result, undefined);
  });

  test('handleHotUpdate strips query params before checking extension', () => {
    const plugin = mdsPlugin();
    const sentPayloads = [];
    const ctx = {
      file: '/path/to/file.mds?t=123',
      server: { ws: { send(p) { sentPayloads.push(p); } } },
    };
    const result = plugin.handleHotUpdate(ctx);
    assert.deepEqual(sentPayloads, [{ type: 'full-reload' }]);
    assert.deepEqual(result, []);
  });

  test('transform throws error with .id when compile fails', async () => {
    const plugin = mdsPlugin();
    const ctx = createPluginContext();
    await plugin.buildStart.call(ctx);

    // Compiling a nonexistent .mds file should throw with .id attached for the
    // Vite error overlay (equivalent to Rollup's this.error behavior).
    const err = await plugin.transform.call(ctx, '', '/nonexistent/path/file.mds').then(
      () => null,
      (e) => e,
    );
    assert.ok(err instanceof Error, 'should throw an Error');
    assert.equal(err.id, '/nonexistent/path/file.mds', 'error should have .id set to the file path');
  });

  test('this.warn called once per compiler warning', async () => {
    // Inject a mock transformer that returns warnings to exercise the
    // for-loop in the plugin that calls this.warn(warning).
    const mockTransformer = {
      shouldTransform(_id) { return true; },
      async transform(_id) {
        return {
          code: 'export default "ok";',
          warnings: ['compiler warning one', 'compiler warning two'],
          dependencies: [],
        };
      },
    };
    _setTransformerForTesting(mockTransformer);

    try {
      const plugin = mdsPlugin();
      const ctx = createPluginContext();
      await plugin.buildStart.call(ctx);
      await plugin.transform.call(ctx, '', SIMPLE_MDS);

      assert.equal(ctx.warnings.length, 2, 'should call this.warn for each compiler warning');
      assert.equal(ctx.warnings[0], 'compiler warning one');
      assert.equal(ctx.warnings[1], 'compiler warning two');
    } finally {
      _setTransformerForTesting(null);
    }
  });

  test('options passed to plugin are available', () => {
    const options = { vars: { env: 'test' } };
    const plugin = mdsPlugin(options);
    assert.ok(plugin, 'plugin should be created with options');
  });
});

// ---------------------------------------------------------------------------
// #405: the build mode — only a build with no watch is a one-time build
// ---------------------------------------------------------------------------
describe('mdsPlugin — the build mode', () => {
  /** One build of `plugin` (buildStart, then a transform of `file`): the module code, or the error message. */
  async function buildOnce(plugin, file) {
    const ctx = createPluginContext();
    await plugin.buildStart.call(ctx);
    try {
      return { code: (await plugin.transform.call(ctx, '', file)).code };
    } catch (err) {
      return { error: String(err?.message) };
    }
  }

  /** A listener and a project with one POST entry `main.mds`, both ended by `t.after`. */
  async function postFixture(t) {
    const server = await listen();
    t.after(() => server.close());
    const dir = project({ 'main.mds': postEntry(`${server.origin}/a`) });
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    return { server, file: join(dir, 'main.mds') };
  }

  test('a dev server, a build watch and a plugin with no resolved config refuse a POST; control: a build with no watch sends one', async (t) => {
    const { server, file } = await postFixture(t);
    const options = { network: postNetwork(server.origin) };
    const repeated = [
      ['no resolved config', undefined],
      ['a dev server', { command: 'serve', build: { watch: null } }],
      ['a build watch', { command: 'build', build: { watch: {} } }],
      ['a config with no command', { build: { watch: null } }],
    ];
    for (const [label, config] of repeated) {
      const plugin = mdsPlugin(options);
      if (config !== undefined) plugin.configResolved(config);
      const outcome = await buildOnce(plugin, file);
      assert.equal(outcome.code, undefined, `${label}: the transform fails`);
      assert.ok(outcome.error.includes(REPEATED_REFUSAL), `${label}: ${outcome.error}`);
    }
    assert.equal(server.connections(), 0, 'a repeated build opens no connection');

    // Control: a build with no watch is a one-time build, and sends one POST.
    const plugin = mdsPlugin(options);
    plugin.configResolved({ command: 'build', build: { watch: null } });
    const outcome = await buildOnce(plugin, file);
    assert.ok(outcome.code?.includes(exportOf('1\n')), `control: ${outcome.error}`);
    assert.equal(server.posts(), 1, 'control: a one-time build sends one POST');
  });

  test('a plugin keeps one network session over the rebuilds of a build watch; control: a new plugin sends again', async (t) => {
    const { server, file } = await postFixture(t);
    const options = { network: postNetwork(server.origin, true) };
    const watch = { command: 'build', build: { watch: {} } };
    const plugin = mdsPlugin(options);
    plugin.configResolved(watch);
    // A build watch runs buildStart again for each rebuild.
    for (let rebuild = 1; rebuild <= 3; rebuild += 1) {
      const outcome = await buildOnce(plugin, file);
      assert.ok(outcome.code?.includes(exportOf('1\n')), `rebuild ${rebuild}: ${outcome.error}`);
    }
    assert.equal(server.posts(), 1, 'three rebuilds of one plugin send one POST');

    // Control: a new plugin has its own session, so it sends once more.
    const other = mdsPlugin(options);
    other.configResolved(watch);
    assert.ok((await buildOnce(other, file)).code?.includes(exportOf('1\n')));
    assert.equal(server.posts(), 2, 'control: a new plugin sends again');
  });
});
