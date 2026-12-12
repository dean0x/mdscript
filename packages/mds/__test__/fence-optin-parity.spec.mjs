import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { test } from 'node:test';

const MDS_URL = new URL('../dist/node.js', import.meta.url).href;
const ADDON = new URL('../../../crates/mds-napi/mds-napi.node', import.meta.url);

// Backend choice happens at module load, so each leg needs its own process.
function runLeg(backend, sources) {
  if (backend === 'native' && !existsSync(ADDON)) {
    throw new Error('Native addon missing. Run npm run build:native -w @mdscript/mds-napi.');
  }
  const script = `
    const mds = await import(${JSON.stringify(MDS_URL)});
    const sources = ${JSON.stringify(sources)};
    await mds.init();
    const outcomes = sources.map((source) => {
      try {
        const result = mds.compile(source);
        return result.kind === 'markdown' ? { output: result.output } : { kind: result.kind };
      } catch (error) {
        return { code: error.code, message: error.message };
      }
    });
    console.log(JSON.stringify({ backend: mds.getBackend(), outcomes }));
  `;
  const proc = spawnSync(process.execPath, ['--input-type=module', '-e', script], {
    env: { ...process.env, MDS_BACKEND: backend },
    encoding: 'utf8',
    timeout: 60000,
  });
  if (proc.error) throw proc.error;
  assert.equal(proc.status, 0, `${backend} leg failed:\n${proc.stderr}`);
  const result = JSON.parse(proc.stdout);
  assert.equal(result.backend, backend);
  return result.outcomes;
}

test('native and WASM omit body comments and keep fence look-alikes', () => {
  const source = readFileSync(new URL('./fixtures/fence_optin.mds', import.meta.url), 'utf8');
  const expected = readFileSync(new URL('./fixtures/fence_optin.expected.md', import.meta.url), 'utf8')
    .replaceAll('\r\n', '\n');
  const sources = [source, source.replace(' +mds', '')];
  const native = runLeg('native', sources);

  assert.deepEqual(runLeg('wasm', sources), native, 'backend output differs');
  const [{ output }, { output: unmarked }] = native;
  assert.equal(output, expected, 'output differs from the shared expected file');
  assert.ok(!output.includes('Skip this note'), 'the body comment must not reach output');
  assert.notEqual(output, unmarked);
  assert.ok(unmarked.includes('  @if 1 == 2:\n'));
  assert.ok(output.includes('```text\nfence selected arm\n@# Keep this fence text\n```\n'));
});

test('native and WASM refuse an invisible prefix but keep a visible indent', () => {
  const visible = 'Before\n \t@# Note\nAfter\n';
  const hidden = visible.replace('@#', `${String.fromCodePoint(0x200b)}@#`);
  const sources = [hidden, visible];
  const native = runLeg('native', sources);

  assert.deepEqual(runLeg('wasm', sources), native);
  assert.deepEqual(native, [
    { code: 'mds::syntax', message: 'syntax error: invalid invisible prefix before a comment marker' },
    { output: visible },
  ]);
});
