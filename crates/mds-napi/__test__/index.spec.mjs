/**
 * Integration tests for the mds-napi native Node.js addon.
 *
 * Run with: node --test __test__/index.spec.mjs
 * (requires Node.js 22+ for node:test runner)
 */

import { createRequire } from 'node:module';
import { spawnSync } from 'node:child_process';
import { test, describe } from 'node:test';
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import os from 'node:os';
import fs from 'node:fs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);

// Load the native addon from the built .node file. The raw require of the base
// filename (bypassing the index.js loader chain) is a deliberate contract — the
// loader chain is A3-gate territory (scripts/verify-napi-names.mjs).
const ADDON_PATH = path.join(__dirname, '..', 'mds-napi.node');
if (!fs.existsSync(ADDON_PATH)) {
  // THROW, never skip (PF-013): a skipped suite reads as green while testing nothing.
  throw new Error(
    `mds-napi addon not built: ${ADDON_PATH} is missing. Build it with: ` +
      'npm run build:native -w @mdscript/mds-napi (requires the Rust toolchain). ' +
      'Note: `napi build --platform` writes a platform-suffixed .node file this ' +
      'harness does NOT load (PF-035).',
  );
}
const addon = require('../mds-napi.node');
const { compile, compileFile, check, checkFile } = addon;

// ---------------------------------------------------------------------------
// CLI helper for AC-P1-24 cross-surface differential (P-L-4).
// Resolution order: MDS_CLI_BIN env var > freshest release/debug build > null.
// ---------------------------------------------------------------------------

/** Absolute path to the repository root (three levels above this test file). */
const REPO_ROOT = path.resolve(__dirname, '../../..');

/** Return the absolute path to the `mds` CLI binary, or null if none can be found. */
function findMdsCli() {
  const envBin = process.env.MDS_CLI_BIN;
  if (envBin) {
    if (!fs.existsSync(envBin)) throw new Error(`MDS_CLI_BIN=${envBin} does not exist`);
    return envBin;
  }
  const exe = process.platform === 'win32' ? 'mds.exe' : 'mds';
  const candidates = ['release', 'debug']
    .map((profile) => path.join(REPO_ROOT, 'target', profile, exe))
    .filter(fs.existsSync);
  if (!candidates.length) return null;
  return candidates.reduce((a, b) =>
    fs.statSync(a).mtimeMs >= fs.statSync(b).mtimeMs ? a : b,
  );
}

// Fixture directory.
const FIXTURES = path.join(__dirname, 'fixtures');
const SIMPLE_MDS = path.join(FIXTURES, 'simple.mds');
const VAR_MDS = path.join(FIXTURES, 'var.mds');
const IMPORT_PROVIDER_MDS = path.join(FIXTURES, 'import_provider.mds');
const IMPORT_CONSUMER_MDS = path.join(FIXTURES, 'import_consumer.mds');
const MESSAGES_MDS = path.join(FIXTURES, 'messages.mds');
const MIXED_MDS = path.join(FIXTURES, 'mixed.mds');

// ── Compile tests ─────────────────────────────────────────────────────────────

describe('compile', () => {
  test('F-C1: basic compile, no options', () => {
    const result = compile('Hello World!\n');
    assert.equal(result.kind, 'markdown');
    assert.equal(result.output, 'Hello World!\n');
    assert.ok(Array.isArray(result.warnings));
    assert.ok(Array.isArray(result.dependencies));
  });

  test('F-C2: compile with null options', () => {
    const result = compile('Hello World!\n', null);
    assert.equal(result.kind, 'markdown');
    assert.equal(result.output, 'Hello World!\n');
  });

  test('F-C3: compile with undefined options', () => {
    const result = compile('Hello World!\n', undefined);
    assert.equal(result.kind, 'markdown');
    assert.equal(result.output, 'Hello World!\n');
  });

  test('F-C4: compile with empty options object', () => {
    const result = compile('Hello World!\n', {});
    assert.equal(result.kind, 'markdown');
    assert.equal(result.output, 'Hello World!\n');
  });

  test('F-C5: compile with frontmatter vars', () => {
    const source = '---\nname: Alice\n---\nHello {{name}}!\n';
    const result = compile(source);
    assert.equal(result.kind, 'markdown');
    assert.ok(result.output.includes('Hello Alice!'), `expected "Hello Alice!" in: ${result.output}`);
  });

  test('F-C6: compile with runtime vars', () => {
    const source = 'Hello {{name}}!\n';
    const result = compile(source, { vars: { name: 'Bob' } });
    assert.equal(result.kind, 'markdown');
    assert.equal(result.output, 'Hello Bob!\n');
  });

  test('F-C7: runtime vars override frontmatter', () => {
    const source = '---\nname: Alice\n---\nHello {{name}}!\n';
    const result = compile(source, { vars: { name: 'Override' } });
    assert.equal(result.kind, 'markdown');
    assert.ok(result.output.includes('Hello Override!'), `got: ${result.output}`);
  });

  test('F-C8: compile with basePath for import resolution', () => {
    const source = `@import { greet } from "./import_provider.mds"\n\n{{greet("Test")}}\n`;
    const result = compile(source, { basePath: FIXTURES });
    assert.equal(result.kind, 'markdown');
    assert.ok(result.output.includes('Hello Test!'), `got: ${result.output}`);
  });

  test('F-C9: empty source compiles successfully', () => {
    const result = compile('');
    assert.equal(result.kind, 'markdown');
    assert.equal(result.output, '');
    assert.deepEqual(result.warnings, []);
    assert.deepEqual(result.dependencies, []);
  });

  test('the addon refuses an invisible comment prefix but accepts a visible indent', () => {
    const visible = ' \t@# Note\nAfter\n';
    const hidden = visible.replace('@#', `${String.fromCodePoint(0x200b)}@#`);
    assert.equal(compile(visible).output, visible);
    for (const run of [compile, check, addon.lint]) {
      assert.throws(() => run(hidden), {
        code: 'mds::syntax',
        message: 'syntax error: invalid invisible prefix before a comment marker',
      });
    }
  });

  test('the addon refuses a comment before CRLF frontmatter', () => {
    const header = '---\r\nname: Ada\r\n---\r\nHello {{name}}!\r\n';
    assert.equal(compile(header).output, '---\nname: Ada\n---\nHello Ada!\n');
    for (const run of [compile, check, addon.lint]) {
      assert.throws(() => run(`@# Note\r\n${header}`), {
        code: 'mds::syntax',
        message: 'syntax error: comments cannot precede frontmatter',
      });
    }
  });
});

// ── CompileFile tests ─────────────────────────────────────────────────────────

describe('compileFile', () => {
  test('F-CF1: compile file', () => {
    const result = compileFile(SIMPLE_MDS);
    assert.equal(result.kind, 'markdown');
    assert.ok(result.output.includes('Hello Alice!'), `got: ${result.output}`);
    assert.ok(result.output.includes('3 items'), `got: ${result.output}`);
  });

  test('F-CF2: compile file with vars', () => {
    const result = compileFile(VAR_MDS, { vars: { name: 'World' } });
    assert.equal(result.kind, 'markdown');
    assert.equal(result.output, 'Hello World!\n');
  });

  test('F-CF3: compile file with imports', () => {
    const result = compileFile(IMPORT_CONSUMER_MDS);
    assert.equal(result.kind, 'markdown');
    assert.ok(result.output.includes('Hello World!'), `got: ${result.output}`);
  });

  test('F-CF4: dependencies are absolute paths', () => {
    const result = compileFile(IMPORT_CONSUMER_MDS);
    assert.ok(result.dependencies.length > 0, 'should have dependencies');
    for (const dep of result.dependencies) {
      assert.ok(path.isAbsolute(dep), `dependency should be absolute: ${dep}`);
    }
  });

  test('F-CF5: nonexistent file throws with code mds::file_not_found', () => {
    assert.throws(
      () => compileFile('/nonexistent/path/file.mds'),
      (err) => {
        assert.ok(err instanceof Error, 'should be an Error');
        assert.equal(err.code, 'mds::file_not_found', `got code: ${err.code}`);
        return true;
      },
    );
  });

  test('F-CF6: relative path resolves from cwd', () => {
    // Derive a relative path from the known absolute fixtures directory so this
    // test is deterministic regardless of which directory the test runner uses.
    const cwd = process.cwd();
    const relativePath = path.relative(cwd, SIMPLE_MDS);
    // If the relative path escapes cwd with "../" segments, the fixture is
    // not reachable as a relative path — assert deterministically instead.
    if (relativePath.startsWith('..')) {
      // The fixture is not reachable as a relative path from this cwd.  The
      // file_not_found error must be thrown (not silently swallowed).
      assert.throws(
        () => compileFile(relativePath),
        (err) => {
          assert.ok(
            err.code === 'mds::file_not_found' || err.code === 'mds::io',
            `expected file_not_found or io, got: ${err.code}`,
          );
          return true;
        },
      );
    } else {
      const result = compileFile(relativePath);
      assert.equal(result.kind, 'markdown');
      assert.ok(result.output.includes('Hello Alice!'), `got: ${result.output}`);
    }
  });

  test('F-CF7: bare filename (no separator, no ./ prefix) resolves from cwd (avoids PF-006)', () => {
    // PF-006: Path::parent() returns Some("") for a bare name like "simple.mds".
    // "".canonicalize() fails with file_not_found unless effective_parent maps it
    // to ".".  This test exercises exactly that path — a bare filename with NO
    // separator character and NO "./" prefix — by chdir-ing into the fixtures
    // directory so the bare name is resolvable.
    // F-CF6 uses path.relative() which always produces a SEPARATOR-CONTAINING
    // relative path (e.g. "../../fixtures/simple.mds"), bypassing the bug entirely.
    // This test is the genuine bare-filename gate.
    const originalCwd = process.cwd();
    try {
      process.chdir(FIXTURES);
      const result = compileFile('simple.mds'); // no separator, no './' prefix
      assert.equal(result.kind, 'markdown', 'F-CF7: kind must be markdown');
      assert.ok(
        result.output.includes('Hello Alice!'),
        `F-CF7: bare-filename compileFile must produce compiled content; got: ${result.output}`,
      );
      // Dependencies must be absolute paths even when the entry was a bare filename.
      for (const dep of result.dependencies) {
        assert.ok(
          path.isAbsolute(dep),
          `F-CF7: dependency must be absolute; got: ${dep}`,
        );
      }
    } finally {
      process.chdir(originalCwd);
    }
  });

  test('F-CF8: a non-MDS entry is named as typed, never by its resolved absolute path (#417)', () => {
    // Every form differs from the canonical path: `sub/..` is built by hand, since
    // path.join would normalize it away, and the temporary directory itself is not
    // canonical on macOS (`/var/…` for `/private/var/…`).
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'mds-napi-notmds-'));
    const originalCwd = process.cwd();
    try {
      fs.mkdirSync(path.join(dir, 'sub'));
      fs.writeFileSync(path.join(dir, 'doc.txt'), 'Hello!\n');
      fs.writeFileSync(path.join(dir, 'page.md'), '---\ntype: mds\n---\nHello!\n');
      const dotted = (name) => [dir, 'sub', '..', name].join(path.sep);
      const canonical = fs.realpathSync(path.join(dir, 'doc.txt'));
      process.chdir(dir);
      for (const typed of ['doc.txt', './sub/../doc.txt', dotted('doc.txt')]) {
        assert.throws(
          () => compileFile(typed),
          (err) => {
            assert.equal(err.code, 'mds::not_mds', `${typed}: ${err.message}`);
            assert.equal(err.message, `not an MDS file: ${typed}`, typed);
            assert.equal(err.help, "use .mds extension or add 'type: mds' to frontmatter", typed);
            assert.ok(!err.message.includes(canonical), `${typed}: resolved path shown: ${err.message}`);
            return true;
          },
        );
        // Control: the same form naming a `type: mds` file compiles.
        const control = typed.replace('doc.txt', 'page.md');
        assert.equal(compileFile(control).output, 'Hello!\n', control);
      }
    } finally {
      process.chdir(originalCwd);
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});

// ── Check tests ───────────────────────────────────────────────────────────────

describe('check', () => {
  test('F-K1: check valid source returns warnings array', () => {
    const result = check('Hello World!\n');
    assert.ok(Array.isArray(result.warnings));
  });

  test('F-K2: check with null options', () => {
    const result = check('Hello World!\n', null);
    assert.ok(Array.isArray(result.warnings));
  });

  test('F-K3: check with undefined options', () => {
    const result = check('Hello World!\n', undefined);
    assert.ok(Array.isArray(result.warnings));
  });

  test('F-K4: check with frontmatter vars is valid', () => {
    const source = '---\nname: Test\n---\nHello {{name}}!\n';
    const result = check(source);
    assert.deepEqual(result.warnings, []);
  });

  test('F-K5: check with runtime vars', () => {
    const source = 'Hello {{name}}!\n';
    const result = check(source, { vars: { name: 'Test' } });
    assert.deepEqual(result.warnings, []);
  });

  test('F-K6: check undefined variable throws', () => {
    assert.throws(
      () => check('Hello {{undefined_var}}!\n'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.equal(err.code, 'mds::undefined_var', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('F-K7: check with basePath', () => {
    const source = `@import { greet } from "./import_provider.mds"\n\n{{greet("Test")}}\n`;
    const result = check(source, { basePath: FIXTURES });
    assert.ok(Array.isArray(result.warnings));
  });

  test('F-K8: checkFile valid file', () => {
    const result = checkFile(SIMPLE_MDS);
    assert.ok(Array.isArray(result.warnings));
    assert.deepEqual(result.warnings, []);
  });

  test('F-K9: checkFile nonexistent throws', () => {
    assert.throws(
      () => checkFile('/nonexistent/path/file.mds'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.equal(err.code, 'mds::file_not_found', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('F-K10: checkFile with vars', () => {
    const result = checkFile(VAR_MDS, { vars: { name: 'World' } });
    assert.deepEqual(result.warnings, []);
  });

  test('F-K11: check result has only warnings property (no output or dependencies)', () => {
    const result = check('Hello World!\n');
    assert.equal(result.output, undefined, 'check result must not have output');
    assert.equal(result.dependencies, undefined, 'check result must not have dependencies');
  });
});

// ── Error shape tests ─────────────────────────────────────────────────────────

describe('error shape', () => {
  test('E-1: error is instanceof Error', () => {
    assert.throws(
      () => compile('Hello {{undefined_var}}!\n'),
      (err) => {
        assert.ok(err instanceof Error, 'should be instanceof Error');
        return true;
      },
    );
  });

  test('E-2: error has code property', () => {
    assert.throws(
      () => compile('Hello {{undefined_var}}!\n'),
      (err) => {
        assert.ok('code' in err, 'should have code property');
        assert.ok(typeof err.code === 'string', `code should be string, got ${typeof err.code}`);
        return true;
      },
    );
  });

  test('E-3: error has message property', () => {
    assert.throws(
      () => compile('Hello {{undefined_var}}!\n'),
      (err) => {
        assert.ok(typeof err.message === 'string', 'should have message');
        assert.ok(err.message.length > 0, 'message should not be empty');
        return true;
      },
    );
  });

  test('E-4: undefined var error has correct code', () => {
    assert.throws(
      () => compile('Hello {{undefined_var}}!\n'),
      (err) => {
        assert.equal(err.code, 'mds::undefined_var', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('E-5: undefined var error has help property', () => {
    assert.throws(
      () => compile('Hello {{undefined_var}}!\n'),
      (err) => {
        // undefined_var always carries a help message from the diagnostic annotation.
        assert.ok('help' in err, 'undefined_var errors should include a help property');
        assert.ok(typeof err.help === 'string', `help should be string, got: ${typeof err.help}`);
        assert.ok(err.help.length > 0, 'help should not be empty');
        return true;
      },
    );
  });

  test('E-6: syntax error has code mds::syntax', () => {
    assert.throws(
      () => compile('@import\n'),
      (err) => {
        assert.equal(err.code, 'mds::syntax', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('E-7: file not found has code mds::file_not_found', () => {
    assert.throws(
      () => compileFile('/no/such/file.mds'),
      (err) => {
        assert.equal(err.code, 'mds::file_not_found', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('E-8: span is object when present', () => {
    assert.throws(
      () => compile('Hello {{undefined_var}}!\n'),
      (err) => {
        // undefined_var errors produced via compile() go through the validator which
        // always attaches a source span (offset + length of the variable name).
        assert.ok(err.span !== undefined, 'undefined_var errors should have a span');
        assert.ok(typeof err.span === 'object' && err.span !== null, 'span should be object');
        assert.ok(typeof err.span.offset === 'number', 'span.offset should be number');
        assert.ok(typeof err.span.length === 'number', 'span.length should be number');
        return true;
      },
    );
  });

  test('E-9: options error has code mds::invalid_options', () => {
    assert.throws(
      () => compile('Hello!\n', { unknownKey: true }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  // D2: type_mismatch_at — cross-type @if comparison now carries a source span
  test('D2: type_mismatch from @if cross-type comparison carries a non-null span', () => {
    const src = '---\nx: 3\n---\n@if x == "3":\nyes\n@end\n';
    assert.throws(
      () => compile(src),
      (err) => {
        assert.equal(err.code, 'mds::type_mismatch', `D2: expected type_mismatch, got: ${err.code}`);
        assert.ok(err.span !== undefined && err.span !== null, 'D2: type_mismatch must carry a span');
        assert.ok(typeof err.span.offset === 'number', 'D2: span.offset must be a number');
        assert.ok(err.span.length > 0, 'D2: span.length must be > 0');
        assert.ok(typeof err.span.line === 'number', `D2: span.line must be a number, got: ${typeof err.span.line}`);
        assert.ok(typeof err.span.column === 'number', `D2: span.column must be a number, got: ${typeof err.span.column}`);
        return true;
      },
    );
  });
});

// ── Options validation tests ──────────────────────────────────────────────────

describe('options validation', () => {
  test('V-1: unknown option key throws mds::invalid_options', () => {
    assert.throws(
      () => compile('Hello!\n', { unknownOption: 'value' }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('V-2: vars as string throws mds::invalid_options', () => {
    assert.throws(
      () => compile('Hello!\n', { vars: 'not-an-object' }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('V-3: empty basePath throws mds::invalid_options', () => {
    assert.throws(
      () => compile('Hello!\n', { basePath: '' }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('V-4: basePath on compileFile throws mds::invalid_options', () => {
    assert.throws(
      () => compileFile(SIMPLE_MDS, { basePath: '/some/path' }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('V-5: basePath on checkFile throws mds::invalid_options', () => {
    assert.throws(
      () => checkFile(SIMPLE_MDS, { basePath: '/some/path' }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('V-6: unknown key on compileFile throws mds::invalid_options', () => {
    assert.throws(
      () => compileFile(SIMPLE_MDS, { unknownKey: true }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('V-7: basePath as number throws mds::invalid_options', () => {
    assert.throws(
      () => compile('Hello!\n', { basePath: 42 }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('V-8: vars as array throws mds::invalid_options', () => {
    assert.throws(
      () => compile('Hello!\n', { vars: ['not', 'an', 'object'] }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        assert.ok(err.message.includes('array'), `expected "array" in message: ${err.message}`);
        return true;
      },
    );
  });

  test('V-9: unknown key on check throws mds::invalid_options', () => {
    assert.throws(
      () => check('Hello!\n', { unknownKey: true }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('V-10: unknown key on checkFile throws mds::invalid_options', () => {
    assert.throws(
      () => checkFile(SIMPLE_MDS, { unknownKey: true }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  // V-11: source-map options are not accepted on the check/checkFile path (ARCH-5).
  // check() does not generate maps; passing sourceMap/sourcesContent is rejected as
  // an unknown key (aligns with Python's check() which has no such parameters).
  test('V-11: sourceMap on check throws mds::invalid_options (not a valid check option)', () => {
    assert.throws(
      () => check('Hello!\n', { sourceMap: true }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
    assert.throws(
      () => check('Hello!\n', { sourcesContent: true }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
    assert.throws(
      () => checkFile(SIMPLE_MDS, { sourceMap: true }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });
});

describe('options conversion errors', () => {
  const hostile = `value${String.fromCharCode(0x1b)}[31m${String.fromCharCode(0x202e)}`;
  const cases = [
    ['Symbol', () => Symbol(hostile)],
    ['Function', () => function unsupported() {}],
  ];
  const fields = [
    ['vars', (value) => compile('ok', { vars: { bad: value } })],
    ['rules', (value) => addon.lint('ok', { rules: { bad: value } })],
  ];

  for (const [field, invoke] of fields) {
    for (const [type, makeValue] of cases) {
      test(`${field} conversion rejects ${type} with a coded field prefix`, () => {
        assert.throws(() => invoke(makeValue()), (err) => {
          assert.equal(err.code, 'mds::invalid_options');
          assert.equal(
            err.message,
            `invalid options.${field}: InvalidArg, typeof ${type} value could not be deserialized`,
          );
          return true;
        });
      });
    }

    test(`${field} conversion preserves a getter exception without a second throw`, () => {
      const original = new Error(`getter ${hostile}`);
      let calls = 0;
      const value = { get bad() { calls += 1; throw original; } };
      const invokeObject = (object) => field === 'vars'
        ? compile('ok', { vars: object })
        : addon.lint('ok', { rules: object });
      assert.throws(() => invokeObject(value), (err) => err === original);
      assert.equal(calls, 1);
      assert.equal(original.code, undefined);
      assert.equal(original.message, `getter ${hostile}`);
      // The same assertion must refuse a value whose getter returns normally.
      assert.throws(
        () => assert.throws(
          () => invokeObject({ get bad() { return field === 'vars' ? 'ok' : 'off'; } }),
          (err) => err === original,
        ),
        assert.AssertionError,
      );
    });
  }

  test('all JSON conversion sites use the coded, wire-escaped error boundary', () => {
    // napi-rs returns fixed text for Symbol and Function values. Rust unit tests
    // cover caller text; this scan checks that every site uses the tested formatter.
    const source = fs.readFileSync(new URL('../src/lib.rs', import.meta.url), 'utf8');
    const assertBoundary = (text) => {
      const calls = [...text.matchAll(
        /option_json\(env, \w+\)\s*\.map_err\(\|e\| conversion_error\(env, "([^"]+)", e\)\)\?/g,
      )].map((match) => match[1]);
      assert.deepEqual(calls, ['invalid options: ', 'invalid options.vars: ', 'invalid options.rules: ']);
      assert.equal([...text.matchAll(/option_json\(env, /g)].length, calls.length);
      const helper = text.slice(text.indexOf('fn conversion_error('), text.indexOf('fn throw_resource_limit('));
      assert.match(helper, /throw_options_error\(env, &conversion_error_message\(prefix, &error\.to_string\(\)\)\)/);
      assert.match(helper, /mds::sanitize_control_chars_wire\(detail\)/);
      // #479: the one from_js_value call runs after the walk, inside the panic boundary.
      assert.equal([...text.matchAll(/\.from_js_value\(/g)].length, 1);
      const converter = text.slice(text.indexOf('fn option_json<'), text.indexOf('fn reject_unreadable_values<'));
      assert.match(
        converter,
        /reject_unreadable_values\(env, value\)\?;\s*mds::host_panic::catching\(AssertUnwindSafe\(\|\| env\.from_js_value\(value\)\)\)/,
      );
    };
    assertBoundary(source);
    assert.throws(
      () => assertBoundary(source.replace('mds::sanitize_control_chars_wire(detail)', 'detail')),
      assert.AssertionError,
    );
    assert.throws(
      () => assertBoundary(source.replace('conversion_error_message(prefix, &error.to_string())', 'error.to_string()')),
      assert.AssertionError,
    );
    assert.throws(
      () => assertBoundary(source.replace(
        'conversion_error(env, "invalid options: ", e)',
        'conversion_error(env, "wrong prefix: ", e)',
      )),
      assert.AssertionError,
    );
    assert.throws(
      () => assertBoundary(source.replace('reject_unreadable_values(env, value)?;', '')),
      assert.AssertionError,
    );
    assert.throws(
      () => assertBoundary(source.replace(
        'let vars_json = option_json(env, val)',
        'let vars_json: serde_json::Value = env.from_js_value(val)',
      )),
      assert.AssertionError,
    );
  });

  // #479: under napi3, napi-rs reads a BigInt as an unknown type and
  // `from_js_value` aborts the process. Each case runs in a child process,
  // so a regression fails this test and does not stop the test runner.
  const runChild = (field, valueSource) => {
    const call = field === 'vars'
      ? `addon.compile('ok', { vars: value })`
      : `addon.lint('ok', { rules: value })`;
    const script =
      `const addon = require(${JSON.stringify(ADDON_PATH)});` +
      `const value = (${valueSource});` +
      `let report;` +
      `try { ${call}; report = { ok: true }; }` +
      `catch (err) { report = { code: err.code, message: err.message }; }` +
      `process.stdout.write(JSON.stringify(report));`;
    const proc = spawnSync(process.execPath, ['-e', script], { encoding: 'utf-8' });
    assert.equal(proc.status, 0, `child must exit 0; signal ${proc.signal}; stderr: ${proc.stderr}`);
    return JSON.parse(proc.stdout);
  };
  const refusal = (field, detail) => ({
    code: 'mds::invalid_options',
    message: `invalid options.${field}: InvalidArg, ${detail}`,
  });
  const bigintDetail = 'typeof BigInt value could not be deserialized';
  const bigintCases = [
    ['a BigInt value', '{ bad: 1n }'],
    ['a BigInt in an array', '{ bad: [1, [2n]] }'],
    ['a large BigInt in a nested object', '{ bad: { inner: { deep: 2n ** 70n } } }'],
  ];
  for (const field of ['vars', 'rules']) {
    for (const [label, valueSource] of bigintCases) {
      test(`#479: ${field} refuses ${label} with mds::invalid_options`, () => {
        assert.deepEqual(runChild(field, valueSource), refusal(field, bigintDetail));
      });
    }

    test(`#479: ${field} refuses a getter that gives a BigInt on the second read`, () => {
      const valueSource =
        `(() => { let reads = 0; return { get bad() { reads += 1; return reads === 1 ? 'off' : 1n; } }; })()`;
      assert.deepEqual(
        runChild(field, valueSource),
        refusal(field, 'a value changed while it was read and could not be deserialized'),
      );
    });

    test(`#479: ${field} accepts a clean value in the child process`, () => {
      const clean = field === 'vars' ? `{ value: 'ok' }` : `{ 'unused-variable': 'off' }`;
      assert.deepEqual(runChild(field, clean), { ok: true });
      assert.throws(
        () => assert.deepEqual(runChild(field, '{ bad: 1n }'), { ok: true }),
        assert.AssertionError,
      );
    });

    test(`#479: ${field} refuses nesting past 1024 levels and more than 1000000 values`, () => {
      const invoke = (value) => {
        try {
          if (field === 'vars') compile('ok', { vars: value });
          else addon.lint('ok', { rules: value });
        } catch (err) {
          return { code: err.code, message: err.message };
        }
        return { ok: true };
      };
      const nested = (levels) => {
        let value = 0;
        for (let level = 0; level < levels; level += 1) value = { value };
        return value;
      };
      const depthRefusal = refusal(field, 'value nesting exceeds maximum depth of 1024');
      assert.deepEqual(invoke(nested(1025)), depthRefusal);
      // At the limit the walk admits the value; core gives its own refusal.
      assert.notDeepEqual(invoke(nested(1024)), depthRefusal);
      const countRefusal = refusal(field, 'value has more than 1000000 entries');
      assert.deepEqual(invoke({ bad: new Array(1_000_001).fill(0) }), countRefusal);
      assert.notDeepEqual(invoke({ bad: new Array(999_998).fill(0) }), countRefusal);
    });
  }

  test('clean vars and rules still compile and lint', () => {
    const assertClean = (result) => assert.equal(result.output, 'ok\n');
    assertClean(compile('{{value}}', { vars: { value: 'ok' } }));
    assert.equal(addon.lint('ok', { rules: { 'unused-variable': 'off' } }).version, 1);
    assert.throws(() => assertClean({ output: 'wrong' }), assert.AssertionError);
  });
});

// ── Resource limit tests ──────────────────────────────────────────────────────

describe('resource limits', () => {
  const MAX_SOURCE_SIZE = 10 * 1024 * 1024; // 10 MiB

  test('R-1: oversized source throws mds::resource_limit', () => {
    const oversized = 'x'.repeat(MAX_SOURCE_SIZE + 1);
    assert.throws(
      () => compile(oversized),
      (err) => {
        assert.equal(err.code, 'mds::resource_limit', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('R-2: oversized source throws mds::resource_limit for check', () => {
    const oversized = 'x'.repeat(MAX_SOURCE_SIZE + 1);
    assert.throws(
      () => check(oversized),
      (err) => {
        assert.equal(err.code, 'mds::resource_limit', `got: ${err.code}`);
        return true;
      },
    );
  });

  test('R-3: source at exactly max size is accepted (not rejected by size guard)', () => {
    // Exactly at the limit must not trigger the resource_limit guard — only
    // sources strictly larger than MAX_SOURCE_SIZE are rejected.
    const atLimit = ' '.repeat(MAX_SOURCE_SIZE);
    try {
      const result = compile(atLimit);
      assert.ok(typeof result.output === 'string', 'output should be a string');
    } catch (e) {
      assert.notEqual(e.code, 'mds::resource_limit', 'size guard must not fire at exactly the limit');
    }
  });
});

// ── Compilation parity tests ──────────────────────────────────────────────────

describe('compilation parity', () => {
  test('P-1: simple.mds compileFile output matches expected', () => {
    const result = compileFile(SIMPLE_MDS);
    assert.equal(result.kind, 'markdown');
    // The simple.mds has frontmatter with name: Alice, count: 3.
    assert.ok(result.output.includes('Hello Alice!'), `expected "Hello Alice!" in: ${result.output}`);
    assert.ok(result.output.includes('3 items'), `expected "3 items" in: ${result.output}`);
  });

  test('P-2: compile and compileFile agree on same source + basePath', () => {
    const source = '---\nname: Alice\ncount: 3\n---\n\nHello {{name}}! You have {{count}} items.\n';
    const compileResult = compile(source, { basePath: FIXTURES });
    const fileResult = compileFile(SIMPLE_MDS);
    assert.equal(compileResult.kind, 'markdown');
    assert.equal(fileResult.kind, 'markdown');
    assert.equal(compileResult.output, fileResult.output);
  });
});

// ── Template inheritance tests (@extends / @block) ────────────────────────────

describe('template inheritance', () => {
  // Helper: create a temp directory with base.mds + child.mds; compile child via compileFile.
  function withInheritanceFixtures(baseContent, childContent, fn) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'mds-inh-'));
    try {
      fs.writeFileSync(path.join(dir, 'base.mds'), baseContent);
      const childPath = path.join(dir, 'child.mds');
      fs.writeFileSync(childPath, childContent);
      return fn(childPath, dir);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  }

  // INH-1: compileFile round-trip — skeleton + override, base in dependencies
  test('INH-1: compileFile inherits base skeleton and applies child overrides', () => {
    const baseContent =
      '---\nrole: general\n---\nYou are a {{role}} assistant.\n@block body:\nDefault body.\n@end\n';
    const childContent =
      '---\nrole: specialist\n---\n@extends "./base.mds"\n@block body:\nOverridden body.\n@end\n';

    withInheritanceFixtures(baseContent, childContent, (childPath, dir) => {
      const result = compileFile(childPath);

      assert.equal(result.kind, 'markdown', 'INH-1: kind must be "markdown"');

      // Output must contain the overridden block and the base skeleton text.
      assert.ok(
        result.output.includes('You are a specialist assistant.'),
        `INH-1: base skeleton text with child role should render; got: ${result.output}`,
      );
      assert.ok(
        result.output.includes('Overridden body.'),
        `INH-1: overridden block body should render; got: ${result.output}`,
      );
      assert.ok(
        !result.output.includes('Default body.'),
        `INH-1: base default body must not appear when overridden; got: ${result.output}`,
      );

      // Base must appear in the dependencies list.
      assert.ok(Array.isArray(result.dependencies), 'INH-1: dependencies must be an array');
      assert.ok(result.dependencies.length > 0, 'INH-1: dependencies must be non-empty');
      const hasBase = result.dependencies.some((d) => d.includes('base.mds'));
      assert.ok(hasBase, `INH-1: base.mds must be in dependencies; got: ${JSON.stringify(result.dependencies)}`);

      assert.ok(typeof result.output === 'string', 'INH-1: output must be a string');
      assert.ok(Array.isArray(result.warnings), 'INH-1: warnings must be an array');
      // messages field must be absent for markdown results (AC-API-13).
      assert.equal(result.messages, undefined, 'INH-1: messages field must be absent for markdown result');
    });
  });

  // INH-2: error code for extends error is mds::extends
  test('INH-2: stray @extends produces mds::extends error code', () => {
    assert.throws(
      () => compile('Some text.\n@extends "./base.mds"\n'),
      (err) => {
        assert.ok(err instanceof Error, 'should be an Error');
        assert.equal(err.code, 'mds::extends', `expected mds::extends, got: ${err.code}`);
        return true;
      },
    );
  });

  // INH-3: C4 regression — undefined var in base default block carries a real span
  // (line/column) rather than undefined when the child does not override the block.
  test('INH-3: undefined var in inherited base default block has code mds::undefined_var and a real span', () => {
    const baseContent = '@block greeting:\nHello {{customer_name}}, welcome.\n@end\n';
    const childContent = '@extends "./base.mds"\n';

    withInheritanceFixtures(baseContent, childContent, (childPath) => {
      assert.throws(
        () => compileFile(childPath),
        (err) => {
          assert.ok(err instanceof Error, 'INH-3: error should be instanceof Error');
          assert.equal(
            err.code,
            'mds::undefined_var',
            `INH-3: expected mds::undefined_var, got: ${err.code}`,
          );
          assert.ok(
            err.span !== undefined && err.span !== null,
            'INH-3: err.span must be present for inherited undefined_var',
          );
          assert.equal(
            typeof err.span.line,
            'number',
            `INH-3: span.line must be a number, got: ${typeof err.span.line}`,
          );
          assert.equal(
            typeof err.span.column,
            'number',
            `INH-3: span.column must be a number, got: ${typeof err.span.column}`,
          );
          return true;
        },
      );
    });
  });

  // INH-4 (#114): a cross-type comparison fails at evaluation time. In the base skeleton
  // it is spanned on the base's `@if` line; in a child override, on the child's.
  // `@if n == 5:` is 11 bytes. Source maps off (the default).
  test('INH-4: an inherited type_mismatch is spanned on the file the comparison is written in', () => {
    const cases = [
      {
        region: 'base skeleton',
        base: '---\nn: hi\n---\n@if n == 5:\nx\n@end\n@block body:\ndefault\n@end\n',
        child: '@extends "./base.mds"\n@block body:\noverride\n@end\n',
        span: { offset: 14, length: 11, line: 4, column: 1 },
      },
      {
        region: 'child override',
        base: '---\nn: hi\n---\n@block body:\ndefault\n@end\n',
        child: '@extends "./base.mds"\n@block body:\n@if n == 5:\nx\n@end\n@end\n',
        span: { offset: 35, length: 11, line: 3, column: 1 },
      },
    ];
    for (const { region, base, child, span } of cases) {
      withInheritanceFixtures(base, child, (childPath) => {
        assert.throws(
          () => compileFile(childPath),
          (err) => {
            assert.equal(err.code, 'mds::type_mismatch', `INH-4 ${region}: code`);
            assert.deepEqual(
              err.span,
              span,
              `INH-4 ${region}: span must underline the @if line in its own file`,
            );
            return true;
          },
        );
      });
    }
  });
});

// ── Intrinsic output shape tests (AC-API-04, AC-API-05, AC-API-13) ────────────
//
// These tests verify the canonical { kind, <active-payload>, warnings, dependencies }
// discriminated-union object that compile/compileFile now return.

describe('intrinsic output shape', () => {
  // K-MD-1: markdown fixture → kind:"markdown", output present, messages absent
  test('K-MD-1: compile on markdown source returns kind:"markdown" with output, no messages', () => {
    const result = compile('Hello World!\n');
    assert.equal(result.kind, 'markdown', 'kind must be "markdown"');
    assert.ok(typeof result.output === 'string', 'output must be a string');
    assert.equal(result.messages, undefined, 'messages key must be absent');
    assert.ok(Array.isArray(result.warnings), 'warnings must be an array');
    assert.ok(Array.isArray(result.dependencies), 'dependencies must be an array');
  });

  // K-MD-2: markdown fixture file → kind:"markdown"
  test('K-MD-2: compileFile on markdown fixture returns kind:"markdown"', () => {
    const result = compileFile(SIMPLE_MDS);
    assert.equal(result.kind, 'markdown');
    assert.ok(typeof result.output === 'string');
    assert.equal(result.messages, undefined, 'messages key must be absent');
  });

  // K-MSG-1: @message fixture string → kind:"messages", messages present, output absent
  test('K-MSG-1: compile on @message source returns kind:"messages" with messages, no output', () => {
    const source = '@message system:\nYou are helpful.\n@end\n@message user:\nHello!\n@end\n';
    const result = compile(source);
    assert.equal(result.kind, 'messages', 'kind must be "messages"');
    assert.ok(Array.isArray(result.messages), 'messages must be an array');
    assert.equal(result.output, undefined, 'output key must be absent');
    assert.ok(Array.isArray(result.warnings), 'warnings must be an array');
    assert.ok(Array.isArray(result.dependencies), 'dependencies must be an array');
    assert.equal(result.messages.length, 2);
    assert.equal(result.messages[0].role, 'system');
    assert.ok(typeof result.messages[0].content === 'string', 'content must be string');
    assert.equal(result.messages[1].role, 'user');
  });

  // K-MSG-2: @message fixture file → kind:"messages"
  test('K-MSG-2: compileFile on @message fixture returns kind:"messages"', () => {
    const result = compileFile(MESSAGES_MDS);
    assert.equal(result.kind, 'messages');
    assert.ok(Array.isArray(result.messages));
    assert.equal(result.output, undefined, 'output key must be absent');
    assert.equal(result.messages.length, 2);
    assert.equal(result.messages[0].role, 'system');
    assert.equal(result.messages[1].role, 'user');
  });

  // K-MSG-3: message objects have role and content, nothing else injected by binding
  test('K-MSG-3: each message object has role and content as strings', () => {
    const source = '@message assistant:\nHello there!\n@end\n';
    const result = compile(source);
    assert.equal(result.kind, 'messages');
    assert.equal(result.messages.length, 1);
    const msg = result.messages[0];
    assert.equal(typeof msg.role, 'string');
    assert.equal(typeof msg.content, 'string');
    assert.equal(msg.role, 'assistant');
    assert.ok(msg.content.includes('Hello there'), `got: ${msg.content}`);
  });

  // K-MIXED-1: mixed content (prose + @message) → mds::mixed_content from compile
  test('K-MIXED-1: compile on mixed-content fixture throws mds::mixed_content', () => {
    assert.throws(
      () => compileFile(MIXED_MDS),
      (err) => {
        assert.ok(err instanceof Error, 'should be an Error');
        assert.equal(err.code, 'mds::mixed_content', `got: ${err.code}`);
        return true;
      },
    );
  });

  // K-MIXED-2: compile (string) on mixed content → mds::mixed_content
  test('K-MIXED-2: compile (string) on mixed content throws mds::mixed_content', () => {
    const source = 'Some prose text.\n\n@message user:\nA message.\n@end\n';
    assert.throws(
      () => compile(source),
      (err) => {
        assert.ok(err instanceof Error, 'should be an Error');
        assert.equal(err.code, 'mds::mixed_content', `got: ${err.code}`);
        return true;
      },
    );
  });

  // K-MIXED-3: check on mixed content → mds::mixed_content
  test('K-MIXED-3: check on mixed-content fixture throws mds::mixed_content', () => {
    assert.throws(
      () => checkFile(MIXED_MDS),
      (err) => {
        assert.ok(err instanceof Error, 'should be an Error');
        assert.equal(err.code, 'mds::mixed_content', `got: ${err.code}`);
        return true;
      },
    );
  });

  // AC-API-05 (negative): compileMessages and compileMessagesFile must not exist
  test('AC-API-05: compileMessages is absent from addon exports', () => {
    assert.equal(
      typeof addon.compileMessages,
      'undefined',
      'addon.compileMessages must not be exported',
    );
  });

  test('AC-API-05: compileMessagesFile is absent from addon exports', () => {
    assert.equal(
      typeof addon.compileMessagesFile,
      'undefined',
      'addon.compileMessagesFile must not be exported',
    );
  });

  // K-VARS-1: vars round-trip through @message content survives FFI
  test('K-VARS-1: vars with special chars survive the FFI round-trip in messages mode', () => {
    const source = '@message user:\n{{data}}\n@end\n';
    const specialValue = 'say "hello"\\ here\nnewline\u{1F600}';
    const result = compile(source, { vars: { data: specialValue } });
    assert.equal(result.kind, 'messages');
    assert.equal(result.messages.length, 1);
    assert.equal(
      result.messages[0].content,
      specialValue,
      `content must be byte-identical after FFI round-trip; got: ${JSON.stringify(result.messages[0].content)}`,
    );
  });

  // K-VARS-2: empty dynamic role via FFI throws (evaluator rejects it)
  test('K-VARS-2: empty dynamic role via FFI throws mds:: error', () => {
    const source = '@message {{role}}:\nHello!\n@end\n';
    assert.throws(
      () => compile(source, { vars: { role: '' } }),
      (err) => {
        assert.ok(err instanceof Error, 'should be Error');
        assert.ok(err.code.startsWith('mds::'), `error code must start with mds::; got: ${err.code}`);
        return true;
      },
    );
  });
});

// ── Lint tests ────────────────────────────────────────────────────────────────

const { lint, lintFile, lintVirtual } = addon;

test('compile, check and lint report the same quoted imports error', () => {
  const plain = '---\nimports: []\n---\nBody\n';
  const quoted = plain.replace('imports:', "'imports':");
  assert.equal(compile(plain).output, 'Body\n');
  for (const run of [compile, check, lint]) {
    assert.throws(() => run(quoted), {
      code: 'mds::yaml',
      message: 'YAML parse error: write `imports:` at the start of a line',
    }, run.name);
  }
});

describe('lint', () => {
  // L-N-1: clean source returns canonical shape
  test('L-N-1: lint on clean source returns version:1, empty files, truncated:false', () => {
    const result = lint('Hello World!\n');
    assert.equal(result.version, 1, 'version must be 1');
    assert.ok(Array.isArray(result.files), 'files must be an array');
    assert.equal(result.files.length, 0, 'clean source should have no file entries');
    assert.equal(result.truncated, false, 'truncated must be false');
  });

  // L-N-2: null/undefined options accepted
  test('L-N-2: lint accepts null options', () => {
    const result = lint('Hello World!\n', null);
    assert.equal(result.version, 1);
  });

  test('L-N-3: lint accepts undefined options', () => {
    const result = lint('Hello World!\n', undefined);
    assert.equal(result.version, 1);
  });

  // L-N-4: unused-variable finding on frontmatter key
  test('L-N-4: lint detects unused frontmatter variable', () => {
    const source = '---\nunused_key: value\n---\nHello!\n';
    const result = lint(source);
    assert.equal(result.version, 1);
    // There should be at least one file entry with a diagnostic for unused-variable.
    const allDiags = result.files.flatMap((f) => f.diagnostics);
    const hasUnused = allDiags.some((d) => d.rule === 'unused-variable');
    assert.ok(hasUnused, `expected unused-variable diagnostic; got: ${JSON.stringify(allDiags)}`);
  });

  // L-N-5: rules option silences a rule
  test('L-N-5: rules option can silence a rule', () => {
    const source = '---\nunused_key: value\n---\nHello!\n';
    const result = lint(source, { rules: { 'unused-variable': 'off' } });
    const allDiags = result.files.flatMap((f) => f.diagnostics);
    const hasUnused = allDiags.some((d) => d.rule === 'unused-variable');
    assert.ok(!hasUnused, `unused-variable should be silenced; got: ${JSON.stringify(allDiags)}`);
  });

  // L-N-6: unknown severity value in rules throws mds::invalid_options
  test('L-N-6: unknown severity value in rules throws mds::invalid_options', () => {
    assert.throws(
      () => lint('Hello!\n', { rules: { 'unused-variable': 'verbose' } }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  // L-N-7: unknown option key throws mds::invalid_options
  test('L-N-7: unknown option key throws mds::invalid_options', () => {
    assert.throws(
      () => lint('Hello!\n', { unknownKey: true }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  // L-N-8: parse error throws (check gate enforced)
  test('L-N-8: lint on invalid source throws with mds:: error code', () => {
    assert.throws(
      () => lint('Hello {{undefined_var}}!\n'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.ok(err.code.startsWith('mds::'), `expected mds:: code, got: ${err.code}`);
        return true;
      },
    );
  });
});

describe('lintFile', () => {
  // L-NF-1: lint a valid file
  test('L-NF-1: lintFile on clean file returns canonical shape', () => {
    const result = lintFile(SIMPLE_MDS);
    assert.equal(result.version, 1);
    assert.ok(Array.isArray(result.files));
    assert.equal(result.truncated, false);
  });

  // L-NF-2: nonexistent file throws mds::file_not_found
  test('L-NF-2: lintFile on nonexistent file throws mds::file_not_found', () => {
    assert.throws(
      () => lintFile('/nonexistent/path/file.mds'),
      (err) => {
        assert.ok(err instanceof Error);
        assert.equal(err.code, 'mds::file_not_found', `got: ${err.code}`);
        return true;
      },
    );
  });

  // L-NF-3: basePath option rejected
  test('L-NF-3: lintFile rejects basePath option', () => {
    assert.throws(
      () => lintFile(SIMPLE_MDS, { basePath: '/some/path' }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        return true;
      },
    );
  });

  // L-NF-4: rules option accepted
  test('L-NF-4: lintFile accepts rules option', () => {
    const result = lintFile(SIMPLE_MDS, { rules: { 'unused-variable': 'off' } });
    assert.equal(result.version, 1);
  });
});

describe('lintVirtual', () => {
  // L-NV-1: clean virtual module
  test('L-NV-1: lintVirtual on clean module returns canonical shape', () => {
    const modules = { 'main.mds': 'Hello World!\n' };
    const result = lintVirtual(modules, 'main.mds');
    assert.equal(result.version, 1);
    assert.ok(Array.isArray(result.files));
    assert.equal(result.truncated, false);
  });

  // L-NV-2: finding in virtual module
  test('L-NV-2: lintVirtual detects lint findings', () => {
    const modules = { 'main.mds': '---\nunused_key: value\n---\nHello!\n' };
    const result = lintVirtual(modules, 'main.mds');
    assert.equal(result.version, 1);
    const allDiags = result.files.flatMap((f) => f.diagnostics);
    const hasUnused = allDiags.some((d) => d.rule === 'unused-variable');
    assert.ok(hasUnused, `expected unused-variable; got: ${JSON.stringify(allDiags)}`);
  });

  // L-NV-3: rules option accepted
  test('L-NV-3: lintVirtual accepts rules option', () => {
    const modules = { 'main.mds': '---\nunused_key: value\n---\nHello!\n' };
    const result = lintVirtual(modules, 'main.mds', { rules: { 'unused-variable': 'off' } });
    const allDiags = result.files.flatMap((f) => f.diagnostics);
    const hasUnused = allDiags.some((d) => d.rule === 'unused-variable');
    assert.ok(!hasUnused, 'unused-variable should be silenced');
  });

  // L-NV-4: basePath option rejected with correct function name
  test('L-NV-4: lintVirtual rejects basePath option', () => {
    const modules = { 'main.mds': 'Hello World!\n' };
    assert.throws(
      () => lintVirtual(modules, 'main.mds', { basePath: '/some/path' }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
        assert.ok(
          err.message.includes('lintVirtual'),
          `expected message to name lintVirtual; got: ${err.message}`,
        );
        assert.ok(
          !err.message.includes('lintFile'),
          `expected message NOT to name lintFile; got: ${err.message}`,
        );
        return true;
      },
    );
  });

  // #265: a module key a message names is escaped — every forbidden path character,
  // TAB included — so a hostile key reaches the error as its six-character escape.
  test('L-NV-5: lintVirtual escapes a hostile module key in its error', () => {
    for (const cp of [0x09, 0x1b, 0x0a, 0x202e]) {
      const key = `x${String.fromCodePoint(cp)}.mds`;
      const escapedKey = `x\\u${cp.toString(16).toUpperCase().padStart(4, '0')}.mds`;
      assert.throws(
        () => lintVirtual({ [key]: 5 }, 'main.mds'),
        (err) => {
          assert.equal(err.code, 'mds::invalid_options', `got: ${err.code}`);
          assert.equal(err.message, `modules["${escapedKey}"] must be a string source`);
          assert.ok(!err.message.includes(String.fromCodePoint(cp)), `raw char: ${err.message}`);
          return true;
        },
      );
    }
    // Control: a clean key is shown as written.
    assert.throws(
      () => lintVirtual({ 'ok.mds': 5 }, 'main.mds'),
      (err) => err.message === 'modules["ok.mds"] must be a string source',
    );
  });

  // R6: missing virtual module emits mds::module_not_found, not mds::file_not_found.
  test('R6-NV: lintVirtual on missing entry emits mds::module_not_found', () => {
    assert.throws(
      () => lintVirtual({ 'other.mds': 'Hello!\n' }, 'main.mds'),
      (err) => {
        assert.equal(
          err.code,
          'mds::module_not_found',
          `R6-NV: expected mds::module_not_found, got: ${err.code}`,
        );
        assert.ok(
          err.message.includes('main.mds'),
          `R6-NV: message must contain the key; got: ${err.message}`,
        );
        return true;
      },
    );
  });
});

// ── Lint parity guard: lint + lintFile produce canonical JSON ─────────────────

describe('lint parity (AC-API-06 guard)', () => {
  // P-L-1: lint and lintFile produce identical JSON for same source
  test('P-L-1: lint and lintFile produce identical JSON for the same file', () => {
    const fileResult = lintFile(SIMPLE_MDS);
    const source = fs.readFileSync(SIMPLE_MDS, 'utf8');
    // lint(source, {basePath: dir}) should produce the same canonical JSON.
    const dir = path.dirname(SIMPLE_MDS);
    const strResult = lint(source, { basePath: dir });
    // Compare JSON serializations — they must be byte-identical.
    assert.equal(
      JSON.stringify(strResult),
      JSON.stringify(fileResult),
      'lint and lintFile must produce identical canonical JSON for the same source',
    );
  });

  // P-L-2: lintVirtual matches checked-in canonical JSON goldens (AC-API-06)
  //
  // These goldens are derived from the Rust core serializer and checked in — not
  // regenerated from the napi binding, so the comparison is non-circular. A drift
  // in the serializer would fail this test before it ships to consumers.
  //
  // Keys are in BTreeMap (alphabetical) order:
  //   {"files":[...],"truncated":false,"version":1}
  test('P-L-2: lintVirtual clean source matches canonical golden', () => {
    const CLEAN_GOLDEN = '{"files":[],"truncated":false,"version":1}';
    const result = lintVirtual({ 'main.mds': 'Hello World!\n' }, 'main.mds');
    assert.equal(
      JSON.stringify(result),
      CLEAN_GOLDEN,
      `napi lintVirtual clean golden mismatch:\n  got:    ${JSON.stringify(result)}\n  expect: ${CLEAN_GOLDEN}`,
    );
  });

  test('P-L-3: lintVirtual unused-variable source matches canonical golden', () => {
    const UNUSED_GOLDEN =
      '{"files":[{"diagnostics":[{"fix_edits":null,"fixable":false,"help":"Remove the frontmatter key or reference it in the template body.",' +
      '"message":"Variable \'unused_key\' is defined in frontmatter but never referenced in the body.",' +
      '"rule":"unused-variable","severity":"warn","span":{"length":10,"offset":4}}],"file":"main.mds"}],"truncated":false,"version":1}';
    const result = lintVirtual(
      { 'main.mds': '---\nunused_key: value\n---\nHello!\n' },
      'main.mds',
    );
    assert.equal(
      JSON.stringify(result),
      UNUSED_GOLDEN,
      `napi lintVirtual unused-variable golden mismatch:\n  got:    ${JSON.stringify(result)}\n  expect: ${UNUSED_GOLDEN}`,
    );
  });

  // P-L-4: AC-P1-24 cross-surface differential: napi lint() and CLI stdin must
  // produce byte-identical diagnostics[] when the file key is excluded.
  //
  // The file key intentionally differs ("input.mds" on napi vs "<stdin>" on CLI
  // stdin) — this is by design (AC-P1-01 / AC-P1-06). Comparing surfaces to each
  // other with the file key stripped is the only comparison that can catch a
  // divergence in diagnostic content, span offsets, or ordering — per-surface
  // goldens (P-L-2, P-L-3) cannot prove cross-surface byte parity (PF-007).
  //
  // The fixture uses rules NOT touched by #203: legacy-interpolation at a low byte
  // offset and duplicate-export at a high offset. run_rules dispatches
  // duplicate-export (5th) BEFORE legacy-interpolation (10th), so without the
  // AD-202-1 offset sort the array order would be reversed. Confirming that both
  // surfaces agree on offset-ascending order proves the sort ran and both surfaces
  // inherited it from LintResultBuilder::build.
  //
  // In CI the CLI is required; locally, if no binary is found, the test warns and
  // exits early (avoids a hard-fail when building only the JS side).
  test('P-L-4: AC-P1-24 cross-surface — napi and CLI diagnostics[] are byte-identical (file key excluded)', () => {
    const mdsCli = findMdsCli();
    if (mdsCli == null) {
      if (process.env.CI) {
        throw new Error(
          'P-L-4: mds CLI binary is required in CI for AC-P1-24 cross-surface parity. ' +
            'Set MDS_CLI_BIN or run `cargo build -p mds-cli`.',
        );
      }
      // Local dev without a built CLI: warn and skip (not a hard failure).
      console.warn(
        'P-L-4: skipping CLI surface — mds binary not found ' +
          '(run `cargo build -p mds-cli` to enable this check)',
      );
      return;
    }

    // Fixture: {name} triggers legacy-interpolation at a low byte offset; duplicate
    // @export greet triggers duplicate-export at a higher offset. Rule-execution order
    // is the REVERSE of offset order — correct sort changes the observed array order.
    const source =
      '@define greet(name):\n  Hello {name}!\n@end\n\n@export greet\n@export greet\n';

    // -- napi surface: string-source lint; file key = "input.mds" --
    const napiResult = lint(source);
    assert.ok(
      napiResult.files.length > 0,
      'P-L-4: fixture must produce at least one file entry from the napi surface',
    );

    // -- CLI surface: stdin lint in JSON mode; file key = "<stdin>" --
    const cliProc = spawnSync(mdsCli, ['lint', '-', '--format', 'json'], {
      input: source,
      encoding: 'utf-8',
    });
    // exit 0 = clean, exit 1 = warn-only findings, exit 2 = at least one error-severity
    // finding. The fixture's duplicate-export rule fires at "error" severity, so exit 2
    // is the expected normal outcome (not a CLI failure).
    assert.ok(
      cliProc.status === 0 || cliProc.status === 1 || cliProc.status === 2,
      `P-L-4: CLI lint exited unexpected status ${cliProc.status}: ${cliProc.stderr}`,
    );
    const cliResult = JSON.parse(cliProc.stdout);
    assert.ok(
      cliResult.files.length > 0,
      'P-L-4: fixture must produce at least one file entry from the CLI surface',
    );

    // Normalize: strip the file key from each files[] entry so the comparison is
    // over diagnostics[], not the deliberately-different source identity.
    function normalizeFiles(result) {
      return result.files.map(({ file: _file, ...rest }) => rest);
    }
    const napiNorm = normalizeFiles(napiResult);
    const cliNorm = normalizeFiles(cliResult);

    // Non-vacuity guard: two empty arrays compare equal and prove nothing (PF-013).
    const totalDiags = napiNorm.reduce((n, f) => n + (f.diagnostics?.length ?? 0), 0);
    assert.ok(
      totalDiags >= 2,
      `P-L-4: AC-P1-24 needs at least two diagnostics for a meaningful cross-surface ` +
        `differential; got ${totalDiags}`,
    );

    // Rule-position pinning: both rules must have fired, and legacy-interpolation must
    // appear BEFORE duplicate-export (proves the AD-202-1 sort reordered against
    // run_rules dispatch order). Delete the sort in LintResultBuilder::build and this fails.
    const rules = napiNorm.flatMap((f) => (f.diagnostics ?? []).map((d) => d.rule));
    const legacyIdx = rules.indexOf('legacy-interpolation');
    const dupIdx = rules.indexOf('duplicate-export');
    assert.ok(
      legacyIdx !== -1,
      `P-L-4: fixture must produce a legacy-interpolation diagnostic; got rules: ${JSON.stringify(rules)}`,
    );
    assert.ok(
      dupIdx !== -1,
      `P-L-4: fixture must produce a duplicate-export diagnostic; got rules: ${JSON.stringify(rules)}`,
    );
    assert.ok(
      legacyIdx < dupIdx,
      `P-L-4: legacy-interpolation (lower offset) must appear before duplicate-export ` +
        `(higher offset); got indices legacy=${legacyIdx} dup=${dupIdx}`,
    );

    // Primary assertion: diagnostics[], spans, rule, severity, fixable are identical
    // across the two surfaces (the cross-surface differential, avoids PF-007).
    assert.deepEqual(
      napiNorm,
      cliNorm,
      'P-L-4: AC-P1-24: napi and CLI diagnostics[] must be identical when ' +
        `file key is excluded.\n  napi: ${JSON.stringify(napiNorm)}\n` +
        `  CLI:  ${JSON.stringify(cliNorm)}`,
    );

    // Separately assert the per-surface file key values (AC-P1-24 / AC-P1-01 / AC-P1-06).
    assert.equal(
      napiResult.files[0].file,
      'input.mds',
      'P-L-4: napi string-source file key must be "input.mds"',
    );
    assert.equal(
      cliResult.files[0].file,
      '<stdin>',
      'P-L-4: CLI stdin file key must be "<stdin>"',
    );
  });
});

// ── #371: filesystem-root base dir ────────────────────────────────────────────

describe('#371: filesystem-root base dir', () => {
  // A base directory that IS the filesystem root must resolve successfully,
  // not fail with "cannot resolve path /: file not found: /" (the cwd trap
  // in NativeFs's base-directory resolution, fixed core-side by NativeFs::canonical_dir).
  // On Windows, "/" resolves to the root of the current drive -- this stays
  // portable without hardcoding a drive letter.
  test('#371: compile/check/lint with basePath "/" succeed', () => {
    const result = compile('Hello World!\n', { basePath: '/' });
    assert.equal(result.kind, 'markdown');
    assert.equal(result.output, 'Hello World!\n');

    assert.doesNotThrow(
      () => check('Hello World!\n', { basePath: '/' }),
      'check with basePath "/" should not throw',
    );

    const lintResult = lint('Hello World!\n', { basePath: '/' });
    assert.deepEqual(lintResult.files, [], `expected no diagnostics, got: ${JSON.stringify(lintResult)}`);
  });

  // Proves the addon itself (not just an explicit basePath option) works
  // when the HOST PROCESS's cwd is the filesystem root -- the exact shape
  // that surfaced #371 in production: `docker run` on `node:22-alpine` sets
  // no WORKDIR, so the process cwd is "/" and the implicit (no basePath)
  // compile path resolves base_dir from cwd.
  test('#371: addon compiles successfully when the process cwd is the filesystem root', () => {
    const script =
      `const addon = require(${JSON.stringify(ADDON_PATH)});` +
      `const result = addon.compile('Hello World!\\n');` +
      `if (result.output !== 'Hello World!\\n') { ` +
      `throw new Error('unexpected output: ' + JSON.stringify(result.output)); }` +
      `process.stdout.write('OK');`;

    const proc = spawnSync(process.execPath, ['-e', script], {
      cwd: '/',
      encoding: 'utf-8',
    });
    assert.equal(
      proc.status,
      0,
      `child process at cwd=/ should exit 0; stderr: ${proc.stderr}`,
    );
    assert.equal(
      proc.stdout,
      'OK',
      `expected 'OK' from child process at cwd=/, got stdout: ${proc.stdout}`,
    );
  });
});

// ── Source map tests ──────────────────────────────────────────────────────────

describe('source maps (F-SM)', () => {
  // F-SM1: sourceMap present in markdown result when sourceMap: true
  test('F-SM1: sourceMap is present in result when sourceMap: true', () => {
    const result = compile('Hello World!\n', { sourceMap: true });
    assert.equal(result.kind, 'markdown');
    assert.ok('sourceMap' in result, 'sourceMap must be present in result');
    const sm = result.sourceMap;
    assert.equal(sm.version, 3, 'sourceMap.version must be 3');
    assert.ok(Array.isArray(sm.sources), 'sourceMap.sources must be an array');
    assert.ok(sm.sources.length > 0, 'sourceMap.sources must be non-empty');
    // String-source uses "input.mds" (STRING_SOURCE_MAP_LABEL) — unified with WASM.
    assert.equal(sm.sources[0], 'input.mds',
      `sources[0] must be "input.mds" after map_source_label fix; got: ${JSON.stringify(sm.sources[0])}`);
    assert.ok(Array.isArray(sm.names), 'sourceMap.names must be an array');
    assert.equal(sm.names.length, 0, 'sourceMap.names must be empty');
    assert.equal(typeof sm.mappings, 'string', 'sourceMap.mappings must be a string');
    assert.ok(sm.mappings.length > 0, 'sourceMap.mappings must be non-empty');
    // file is absent (bindings set file: None)
    assert.ok(!('file' in sm), 'sourceMap.file must be absent for string compilation');
    // sourcesContent absent (not requested)
    assert.ok(!('sourcesContent' in sm), 'sourcesContent must be absent when not requested');
  });

  // F-SM2: sourceMap absent when sourceMap not requested (default)
  test('F-SM2: sourceMap is absent in result by default', () => {
    const result = compile('Hello World!\n');
    assert.ok(!('sourceMap' in result), 'sourceMap must be absent by default');
  });

  // F-SM3: sourcesContent present and index-aligned when requested
  test('F-SM3: sourcesContent present and index-aligned when sourcesContent: true', () => {
    const result = compile('Hello World!\n', { sourceMap: true, sourcesContent: true });
    const sm = result.sourceMap;
    assert.ok('sourcesContent' in sm, 'sourcesContent must be present when requested');
    assert.ok(Array.isArray(sm.sourcesContent), 'sourcesContent must be an array');
    // sourcesContent must be index-aligned with sources
    assert.equal(
      sm.sourcesContent.length,
      sm.sources.length,
      'sourcesContent must have same length as sources',
    );
    for (const sc of sm.sourcesContent) {
      assert.equal(typeof sc, 'string', 'each sourcesContent element must be a string');
    }
  });

  test('the addon skips a CRLF comment and keeps it only in embedded source', () => {
    const source = 'First\r\n@# Map note {{missing}}\r\nLast\r\n';
    const sourceMap = { version: 3, sources: ['input.mds'], names: [], mappings: 'AAAA;AAEA' };
    for (const sourcesContent of [false, true]) {
      const result = compile(source, { sourceMap: true, sourcesContent });
      assert.equal(result.kind, 'markdown');
      assert.equal(result.output, 'First\nLast\n');
      assert.deepEqual(result.sourceMap, sourcesContent ? { ...sourceMap, sourcesContent: [source] } : sourceMap);
    }
  });

  // F-SM4: sourceMap absent for messages-mode (degradation per AC-FUNC-07)
  test('F-SM4: sourceMap absent for messages-mode compilation (degradation)', () => {
    const result = compile('@message user:\nHello!\n@end\n', { sourceMap: true });
    assert.equal(result.kind, 'messages');
    // Messages-mode degrades to source_map: None + a warning
    assert.ok(!('sourceMap' in result), 'sourceMap must be absent for messages result');
    // Warning text may use "source map" (spaces) or "source_map" (underscore)
    assert.ok(
      result.warnings.some((w) => /source.?map/i.test(w)),
      `expected a source-map degradation warning; got: ${JSON.stringify(result.warnings)}`,
    );
  });

  // F-SM5: sourcesContent without sourceMap rejects with mds::invalid_options
  test('F-SM5: sourcesContent without sourceMap rejects with mds::invalid_options', () => {
    assert.throws(
      () => compile('Hello!\n', { sourcesContent: true }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got code: ${err.code}`);
        assert.ok(
          err.message.includes('sourcesContent'),
          `expected message to mention sourcesContent; got: ${err.message}`,
        );
        return true;
      },
    );
    // compileFile also rejects
    assert.throws(
      () => compileFile(SIMPLE_MDS, { sourcesContent: true }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got code: ${err.code}`);
        return true;
      },
    );
  });

  // F-SM6: unknown-key rejection; new keys are valid and not rejected
  test('F-SM6: unknown key rejected; sourceMap and sourcesContent are valid', () => {
    // Unknown key is still rejected
    assert.throws(
      () => compile('Hello!\n', { unknownKey: true }),
      (err) => {
        assert.equal(err.code, 'mds::invalid_options', `got code: ${err.code}`);
        return true;
      },
    );
    // New keys are valid
    assert.doesNotThrow(() => compile('Hello!\n', { sourceMap: false }));
    assert.doesNotThrow(() => compile('Hello!\n', { sourceMap: true, sourcesContent: false }));
  });

  // F-SM7: structural validity of sourceMap from compileFile
  //
  // After the ADR-005 Phase A choke-point fix (source_path.rs::relativize_source),
  // compileFile emits ROOT-RELATIVE paths in sources[] — NOT absolute filesystem
  // paths.  The value is slash-separated relative to the project root (found via
  // .mdsroot / .git walk-up).  The assertion below checks the path ends with the
  // fixture basename; for a stronger cross-surface parity assertion see CF-SM1 in
  // packages/mds/__test__/source-map.spec.mjs.
  test('F-SM7: compileFile produces structurally valid sourceMap with root-relative sources[]', () => {
    const result = compileFile(SIMPLE_MDS, { sourceMap: true });
    assert.equal(result.kind, 'markdown');
    const sm = result.sourceMap;
    assert.equal(sm.version, 3);
    assert.ok(Array.isArray(sm.sources), 'sources must be array');
    assert.ok(sm.sources.length > 0, 'sources must be non-empty');
    assert.equal(typeof sm.mappings, 'string', 'mappings must be string');
    assert.ok(sm.mappings.length > 0, 'mappings must be non-empty');
    // file is absent (bindings do not set file)
    assert.ok(!('file' in sm), 'file must be absent (bindings do not set file)');
    // sources[0] must be root-relative (not an absolute path).
    assert.ok(
      !sm.sources[0].startsWith('/') && !sm.sources[0].match(/^[A-Za-z]:\\/),
      `sources[0] must be root-relative, not an absolute path; got: ${JSON.stringify(sm.sources[0])}`,
    );
    assert.ok(
      sm.sources[0].endsWith('.mds'),
      `sources[0] must end with .mds extension; got: ${JSON.stringify(sm.sources[0])}`,
    );
    // Validate mappings contains only valid Base64-VLQ chars
    assert.ok(
      /^[A-Za-z0-9+/,;]*$/.test(sm.mappings),
      `mappings contains invalid chars: ${sm.mappings}`,
    );
  });
});

// Hex digits of a codepoint (`U+XXXX`'s tail) and the six-character escape text
// (backslash, `u`, four uppercase hex digits) a message shows in its place. Built,
// never written literally (PF-018). Shared by the ESC-injection and #265
// forbidden-path-character suites below.
const hex4 = (cp) => cp.toString(16).toUpperCase().padStart(4, '0');
const escapeText = (cp) => '\\u' + hex4(cp);

// ── T-12/T-13 (E-10/E-11): ESC-injection hardening — napi direct (issue #176 / CWE-150) ────────
//
// Four vectors (E-10..E-13):
//  (E-10) error path: `@include fo<ESC>o` — parser rejects invalid alias, message
//      embeds the raw alias. After fix: err.message has no raw C0/DEL/C1 chars.
//  (E-11) import path: lintVirtual with an import naming a module that contains
//      U+001B — refused at the input boundary (#265) with an mds::import error whose
//      message names the codepoint and shows it escaped. The lint-message coverage the
//      vector used to give lives on in the route-B siblings (frontmatter keys).
//  (E-12) error path with DEL (U+007F) — same as E-10 with a different control char.
//  (E-13) import path with U+0085 (NEL/C1) — same as E-11, C1 coverage.

describe('ESC-injection hardening (issue #176 / CWE-150)', () => {
  // Helper: assert no raw C0 (excl. \t \n), DEL, or C1 chars in a string.
  // Uses charCodeAt (UTF-16 code units); all C0/DEL/C1 codepoints are in BMP so
  // charCodeAt correctly identifies them without surrogate pair handling.
  function assertNoControlChars(s, label) {
    for (let i = 0; i < s.length; i++) {
      const code = s.charCodeAt(i);
      const isC0 = code < 0x20 && code !== 0x09 && code !== 0x0a;
      const isDel = code === 0x7f;
      const isC1 = code >= 0x80 && code <= 0x9f;
      // Bidi controls (Trojan Source, CVE-2021-42574), U+2028/U+2029 (JS string
      // literal terminators), and U+FEFF (invisible BOM) — all escaped by the
      // sanitizers. `\n` is allowed here; wire-mode newline escaping is asserted
      // explicitly by E-15.
      const isFormatHazard =
        code === 0x200e || code === 0x200f ||
        code === 0x2028 || code === 0x2029 ||
        (code >= 0x202a && code <= 0x202e) ||
        (code >= 0x2066 && code <= 0x2069) ||
        code === 0xfeff;
      assert.ok(
        !isC0 && !isDel && !isC1 && !isFormatHazard,
        `${label}: raw hostile char U+${code.toString(16).toUpperCase().padStart(4,'0')} ` +
        `at index ${i} must not appear; got: ${JSON.stringify(s)}`
      );
    }
  }

  // #265 route A: a lintVirtual import naming a module whose name carries `cp` is
  // refused at the input boundary. assert.throws fails when nothing is thrown, so the
  // exact-message assertion below is always reached (PF-013).
  function assertImportRefused(cp, label) {
    const moduleName = `fo${String.fromCodePoint(cp)}o.mds`;
    const modules = {
      [moduleName]: 'hi\n',
      'main.mds': `@import "./${moduleName}"\n@import "./${moduleName}"\n`,
    };
    assert.throws(
      () => lintVirtual(modules, 'main.mds'),
      (err) => {
        assert.equal(err.code, 'mds::import', `${label}: ${err.message}`);
        assert.equal(
          err.message,
          `import error: import path contains forbidden character U+${hex4(cp)}: "./fo${escapeText(cp)}o.mds"`,
          label,
        );
        assertNoControlChars(err.message, `${label}: err.message`);
        return true;
      },
    );
  }

  test('T-12 / E-10: error path — compile error message sanitized for ESC-in-alias', () => {
    const esc = String.fromCharCode(0x1b);
    const source = `@include fo${esc}o\n`;
    try {
      compile(source);
      assert.fail('expected compile to throw');
    } catch (err) {
      const msg = err.message;
      assert.ok(typeof msg === 'string' && msg.length > 0, 'message must be non-empty');
      assertNoControlChars(msg, 'err.message');
      assert.ok(
        msg.includes('\\u001B'),
        `sanitized \\u001B must appear in err.message; got: ${JSON.stringify(msg)}`
      );
    }
  });

  test('T-13 / E-11: import path — ESC in an imported module name is refused with an escaped mds::import error', () => {
    // Mirrors Python E12 (test_e12_lint_virtual_ctrl_in_import_path_is_refused).
    assertImportRefused(0x1b, 'T-13/E-11');
  });

  test('T-13/E-11 (route B): ESC in a frontmatter key sanitizes unused-variable message', () => {
    // Route B sibling of T-13/E-11: same ESC (U+001B) control character, but carried
    // by an UNUSED FRONTMATTER KEY (unused-variable) rather than an import path /
    // module name (duplicate-import). #265 rejects hostile paths/module names at the
    // input boundary, which retired route-A coverage for ESC — a frontmatter key is
    // not a path, so this route stays reachable and keeps message-escaping coverage
    // alive.
    //
    // Written as a YAML double-quoted key with a YAML `\x1B` escape so the .mds
    // source text itself carries no raw control byte (PF-018); serde_yaml_ng decodes
    // the escape into a real ESC codepoint, which unused-variable embeds verbatim in
    // its message before WIRE-sanitization escapes it back out.
    const source = '---\n"a\\x1Bpayload\\x1Bb": 1\n---\nHello\n';
    // Route-B contract check: the constructed .mds source carries no raw ESC byte —
    // only the two-character YAML escape text.
    assert.ok(
      !source.includes(String.fromCharCode(0x1b)),
      'T-13/E-11 (route B): source must carry no raw ESC byte, only the YAML escape',
    );

    const result = lint(source);
    assert.equal(result.version, 1, 'T-13/E-11 (route B): version must be 1');
    const allDiags = result.files.flatMap((f) => f.diagnostics);
    assert.ok(
      allDiags.some((d) => d.rule === 'unused-variable'),
      'T-13/E-11 (route B): expected unused-variable; got rules: ' +
        JSON.stringify(allDiags.map((d) => d.rule)),
    );
    for (const diag of allDiags) {
      if (typeof diag.message === 'string') {
        assertNoControlChars(diag.message, 'T-13/E-11 (route B): diag.message');
      }
    }
    // (2) Positive control (PF-013): the sanitized \u001B literal IS present — proof
    // the raw ESC codepoint really reached the parsed frontmatter key before the
    // WIRE sanitizer escaped it back out.
    assert.ok(
      allDiags.some((d) => typeof d.message === 'string' && d.message.includes('\\u001B')),
      'T-13/E-11 (route B): expected \\u001B in at least one diagnostic message; got: ' +
        JSON.stringify(allDiags.map((d) => d.message)),
    );
    // Escaped, not stripped — the payload text around it survives verbatim.
    assert.ok(
      allDiags.some((d) => typeof d.message === 'string' && d.message.includes('payload')),
      'T-13/E-11 (route B): message body must be preserved verbatim; got: ' +
        JSON.stringify(allDiags.map((d) => d.message)),
    );
  });

  test('E-12: error path — compile error message sanitized for DEL (U+007F) in alias', () => {
    // DEL (U+007F) in @include alias; parser rejects the invalid alias and embeds
    // the raw bytes in the error message. After fix, serialize() sanitizes DEL to \u007F.
    const del = String.fromCharCode(0x7f);
    const source = `@include fo${del}o\n`;
    try {
      compile(source);
      assert.fail('expected compile to throw');
    } catch (err) {
      const msg = err.message;
      assert.ok(typeof msg === 'string' && msg.length > 0, 'E-12: message must be non-empty');
      assertNoControlChars(msg, 'E-12: err.message');
      assert.ok(
        msg.includes('\\u007F'),
        `E-12: sanitized \\u007F must appear in err.message; got: ${JSON.stringify(msg)}`
      );
    }
  });

  test('E-12 (route B): DEL in a frontmatter key sanitizes unused-variable message', () => {
    // Route B sibling of E-12: same DEL (U+007F) control character, but carried by an
    // UNUSED FRONTMATTER KEY (unused-variable) rather than an @include alias (compile
    // error). See T-13/E-11 (route B) above for the full rationale.
    const source = '---\n"a\\x7Fpayload\\x7Fb": 1\n---\nHello\n';
    assert.ok(
      !source.includes(String.fromCharCode(0x7f)),
      'E-12 (route B): source must carry no raw DEL byte, only the YAML escape',
    );

    const result = lint(source);
    assert.equal(result.version, 1, 'E-12 (route B): version must be 1');
    const allDiags = result.files.flatMap((f) => f.diagnostics);
    assert.ok(
      allDiags.some((d) => d.rule === 'unused-variable'),
      'E-12 (route B): expected unused-variable; got rules: ' +
        JSON.stringify(allDiags.map((d) => d.rule)),
    );
    for (const diag of allDiags) {
      if (typeof diag.message === 'string') {
        assertNoControlChars(diag.message, 'E-12 (route B): diag.message');
      }
    }
    assert.ok(
      allDiags.some((d) => typeof d.message === 'string' && d.message.includes('\\u007F')),
      'E-12 (route B): expected \\u007F in at least one diagnostic message; got: ' +
        JSON.stringify(allDiags.map((d) => d.message)),
    );
    assert.ok(
      allDiags.some((d) => typeof d.message === 'string' && d.message.includes('payload')),
      'E-12 (route B): message body must be preserved verbatim; got: ' +
        JSON.stringify(allDiags.map((d) => d.message)),
    );
  });

  test('E-13: import path — U+0085 (NEL/C1) in an imported module name is refused with an escaped mds::import error', () => {
    assertImportRefused(0x85, 'E-13');
  });

  test('E-14: import path — U+202E (RLO) in an imported module name is refused with an escaped mds::import error', () => {
    // Trojan Source (CVE-2021-42574): "fo<RLO>o.mds" would reverse how the rest of
    // the message displays if the codepoint reached it raw.
    assertImportRefused(0x202e, 'E-14');
  });

  test('E-15: lint path — newline in a frontmatter key is escaped to \\u000A on the wire', () => {
    // Log/YAML-key forging: a raw newline inside a diagnostic message lets an
    // attacker forge what reads as a second, independent finding in any
    // line-oriented consumer of the JSON string value. WIRE mode escapes it.
    //
    // Reachability: a newline inside an `@import "..."` path is rejected by the
    // lexer, so that route is vacuous. A YAML *double-quoted* frontmatter key is
    // not: serde_yaml_ng decodes the \n escape into a real newline and
    // unused-variable embeds the decoded key verbatim in its message.
    const source =
      '---\n"a\\nerror[mds::forged]: FAKE\\nb": 1\n---\nHello\n';
    const result = lintVirtual({ 'main.mds': source }, 'main.mds');
    assert.equal(result.version, 1, 'E-15: version must be 1');
    const allDiags = result.files.flatMap((f) => f.diagnostics);
    assert.ok(
      allDiags.some((d) => d.rule === 'unused-variable'),
      'E-15: expected unused-variable; got rules: ' +
        JSON.stringify(allDiags.map((d) => d.rule)),
    );
    for (const diag of allDiags) {
      assert.ok(
        !diag.message.includes('\n'),
        `E-15: raw newline must not survive into the wire message; got: ${JSON.stringify(diag.message)}`,
      );
    }
    assert.ok(
      allDiags.some((d) => d.message.includes('\\u000A')),
      'E-15: expected \\u000A in at least one diagnostic message; got: ' +
        JSON.stringify(allDiags.map((d) => d.message)),
    );
    // Escaped, not stripped — the payload text itself is preserved verbatim.
    assert.ok(
      allDiags.some((d) => d.message.includes('error[mds::forged]')),
      'E-15: message body must be preserved verbatim; got: ' +
        JSON.stringify(allDiags.map((d) => d.message)),
    );
  });
});

// ── AC-224 D8: unknown rule name warning channel on napi ─────────────────────
//
// An unknown rule name in the `rules` option produces a `lint_warnings` array
// in the result rather than hard-failing (D8 / AC-224-1). Known rule names
// produce no `lint_warnings` field (common-case cleanliness).

// ── #265: forbidden path characters in entry paths and base directories ───────
//
// The ESC-injection block above covers import strings (mds::import). An entry path
// — a lintVirtual key, a compileFile/checkFile/lintFile path — and a basePath are
// caller input, not import strings, so a forbidden codepoint there is mds::io.

describe('forbidden path characters in entry paths and base directories (#265)', () => {
  // TAB and LF (the two members outside the display-escape class), C0, DEL, C1,
  // a bidi override and the BOM.
  const HOSTILE = [0x09, 0x0a, 0x1b, 0x7f, 0x85, 0x202e, 0xfeff];

  test('FP-1: a lintVirtual entry key carrying a forbidden codepoint is refused as mds::io', () => {
    for (const cp of HOSTILE) {
      const key = `fo${String.fromCodePoint(cp)}o.mds`;
      assert.throws(
        () => lintVirtual({ [key]: 'hi\n' }, key),
        (err) => {
          assert.equal(err.code, 'mds::io', err.message);
          assert.equal(
            err.message,
            `entry path contains forbidden character U+${hex4(cp)}: "fo${escapeText(cp)}o.mds"`,
          );
          return true;
        },
      );
    }
    // Control: a key with a space and non-ASCII letters lints.
    assert.equal(lintVirtual({ 'a b-ünï.mds': 'hi\n' }, 'a b-ünï.mds').version, 1);
  });

  test('FP-2: compileFile, checkFile and lintFile refuse a forbidden codepoint in the entry path as mds::io', () => {
    for (const cp of HOSTILE) {
      // Never created: the refusal comes before any filesystem lookup, so a
      // missing-file error here would mean the check did not run.
      const typed = path.join(os.tmpdir(), `fo${String.fromCodePoint(cp)}o.mds`);
      const shown = path.join(os.tmpdir(), `fo${escapeText(cp)}o.mds`);
      for (const [name, fn] of [['compileFile', compileFile], ['checkFile', checkFile], ['lintFile', lintFile]]) {
        assert.throws(
          () => fn(typed),
          (err) => {
            assert.equal(err.code, 'mds::io', `${name}: ${err.message}`);
            assert.equal(
              err.message,
              `entry path contains forbidden character U+${hex4(cp)}: "${shown}"`,
              name,
            );
            return true;
          },
        );
      }
    }
  });

  test('FP-3: a basePath carrying a forbidden codepoint is refused as mds::io', () => {
    for (const cp of HOSTILE) {
      const basePath = path.join(os.tmpdir(), `fo${String.fromCodePoint(cp)}o`);
      const shown = path.join(os.tmpdir(), `fo${escapeText(cp)}o`);
      for (const [name, fn] of [['compile', compile], ['check', check], ['lint', lint]]) {
        assert.throws(
          () => fn('Hello\n', { basePath }),
          (err) => {
            assert.equal(err.code, 'mds::io', `${name}: ${err.message}`);
            assert.equal(
              err.message,
              `base directory contains forbidden character U+${hex4(cp)}: "${shown}"`,
              name,
            );
            return true;
          },
        );
      }
    }
    // Control: a clean basePath compiles.
    assert.equal(compile('Hello\n', { basePath: os.tmpdir() }).kind, 'markdown');
  });
});

describe('unknown rule name warning (AC-224 D8)', () => {
  // L-N-WARN-1: lint() with unknown rule name returns lint_warnings array
  test('L-N-WARN-1: lint with unknown rule name returns lint_warnings', () => {
    const result = lint('Hello!\n', { rules: { 'no-such-rule-xyzzy': 'warn' } });
    assert.equal(result.version, 1, 'version must be 1');
    assert.ok(Array.isArray(result.lint_warnings), 'lint_warnings must be an array');
    assert.ok(result.lint_warnings.length > 0, 'lint_warnings must be non-empty');
    assert.ok(
      result.lint_warnings[0].includes('no-such-rule-xyzzy'),
      `lint_warnings[0] must name the unknown rule; got: ${result.lint_warnings[0]}`,
    );
    assert.ok(
      result.lint_warnings[0].includes('recognised rules are') ||
        result.lint_warnings[0].includes('recognized rules are'),
      `lint_warnings[0] must list recognised rules; got: ${result.lint_warnings[0]}`,
    );
  });

  // L-N-WARN-2: lint() with only known rules has no lint_warnings
  test('L-N-WARN-2: lint with only known rules has no lint_warnings', () => {
    const result = lint('Hello!\n', { rules: { 'unused-variable': 'off' } });
    assert.equal(result.version, 1);
    assert.ok(
      result.lint_warnings === undefined || result.lint_warnings.length === 0,
      `lint_warnings must be absent or empty for known rules; got: ${JSON.stringify(result.lint_warnings)}`,
    );
  });

  // L-N-WARN-3: lintFile() with unknown rule name returns lint_warnings
  test('L-N-WARN-3: lintFile with unknown rule name returns lint_warnings', () => {
    const result = lintFile(SIMPLE_MDS, { rules: { 'no-such-rule-xyzzy': 'warn' } });
    assert.equal(result.version, 1);
    assert.ok(Array.isArray(result.lint_warnings), 'lint_warnings must be an array');
    assert.ok(result.lint_warnings.length > 0, 'lint_warnings must be non-empty');
    assert.ok(
      result.lint_warnings[0].includes('no-such-rule-xyzzy'),
      `lint_warnings[0] must name the unknown rule; got: ${result.lint_warnings[0]}`,
    );
  });

  // L-N-WARN-4: lintVirtual() with unknown rule name returns lint_warnings
  test('L-N-WARN-4: lintVirtual with unknown rule name returns lint_warnings', () => {
    const modules = { 'main.mds': 'Hello!\n' };
    const result = lintVirtual(modules, 'main.mds', { rules: { 'no-such-rule-xyzzy': 'error' } });
    assert.equal(result.version, 1);
    assert.ok(Array.isArray(result.lint_warnings), 'lint_warnings must be an array');
    assert.ok(result.lint_warnings.length > 0, 'lint_warnings must be non-empty');
    assert.ok(
      result.lint_warnings[0].includes('no-such-rule-xyzzy'),
      `lint_warnings[0] must name the unknown rule; got: ${result.lint_warnings[0]}`,
    );
  });

  // L-N-WARN-5: lint continues — files[] is still present and correctly shaped
  test('L-N-WARN-5: lint continues when rule name is unknown (files[] present)', () => {
    const result = lint('Hello!\n', { rules: { 'no-such-rule-xyzzy': 'warn' } });
    assert.ok(Array.isArray(result.files), 'files must be an array');
    assert.strictEqual(result.truncated, false, 'truncated must be false');
  });

  // L-N-WARN-ESC: ADR-008 per-surface — lint_warnings must not deliver raw control bytes.
  //
  // The mds-core unit test `warning_wire_escapes_hostile_rule_name` proves the formatter
  // escapes hostile bytes before building the string. This test proves the string that
  // actually reaches a JS consumer through the napi binding carries no raw control byte
  // (negative) and DOES carry the sanitized \\u001B literal (positive control, PF-013).
  //
  // PF-018: the ESC byte is constructed at runtime — never authored as a literal.
  test('L-N-WARN-ESC: hostile rule name (ESC byte) — lint_warnings delivers escaped literal, not raw byte', () => {
    const esc = String.fromCharCode(0x1b); // U+001B — runtime construction only (PF-018)
    const hostileRule = esc + '[31mhostile-rule' + esc + '[0m';
    const result = lint('Hello!\n', { rules: { [hostileRule]: 'warn' } });

    // The call must succeed and expose the warning through lint_warnings (D8 / AC-224-1).
    assert.ok(Array.isArray(result.lint_warnings), 'L-N-WARN-ESC: lint_warnings must be an array');
    assert.ok(result.lint_warnings.length > 0, 'L-N-WARN-ESC: lint_warnings must be non-empty');

    const w0 = result.lint_warnings[0];
    assert.equal(typeof w0, 'string', 'L-N-WARN-ESC: lint_warnings[0] must be a string');

    // Negative: no raw C0 (excl. \\t \\n), DEL, or C1 byte may survive (ADR-008).
    for (let i = 0; i < w0.length; i++) {
      const code = w0.charCodeAt(i);
      const isC0 = code < 0x20 && code !== 0x09 && code !== 0x0a;
      const isDel = code === 0x7f;
      const isC1 = code >= 0x80 && code <= 0x9f;
      assert.ok(
        !isC0 && !isDel && !isC1,
        'L-N-WARN-ESC: raw hostile char U+' + code.toString(16).toUpperCase().padStart(4, '0') +
        ' at index ' + i + ' must not appear in lint_warnings[0]; got: ' + JSON.stringify(w0),
      );
    }

    // Positive control (PF-013/ADR-009): the sanitized literal must be present so
    // the negative above cannot pass merely because the name never reached the message.
    assert.ok(
      w0.includes('\\u001B'),
      'L-N-WARN-ESC: sanitized \\u001B literal must appear in lint_warnings[0]; got: ' +
        JSON.stringify(w0),
    );
  });

  // L-N-RULES-ESC (#418): a rule name or severity the `rules` error names is
  // WIRE-escaped — ESC and LF as the six-character escape text, TAB raw — in the
  // wording mds-core gives every binding; a clean name's message is the control.
  // Hostile characters are built at runtime.
  test('L-N-RULES-ESC: a hostile rule name and severity are escaped in the rules error', () => {
    const ch = (cp) => String.fromCodePoint(cp);
    const hostile = `a${ch(0x1b)}b${ch(0x0a)}c${ch(0x09)}d`;
    const shown = `a${escapeText(0x1b)}b${escapeText(0x0a)}c${ch(0x09)}d`;
    const valid = 'expected "off", "info", "warn", or "error"';
    const cases = [
      [{ [hostile]: 1 }, `options.rules["${shown}"] must be a severity string, got number`],
      [
        { 'unused-variable': hostile },
        `options.rules["unused-variable"]: unknown severity "${shown}"; ${valid}`,
      ],
      [{ 'unused-variable': 1 }, 'options.rules["unused-variable"] must be a severity string, got number'],
    ];
    for (const [rules, expected] of cases) {
      assert.throws(
        () => lint('Hello!\n', { rules }),
        (err) => {
          assert.equal(err.code, 'mds::invalid_options', err.message);
          assert.equal(err.message, expected);
          return true;
        },
      );
    }
  });
});

// ── Frontmatter YAML DoS bounds (#162) ─────────────────────────────────────────
//
// The alias bomb is the sub-1 MiB memory-amplification repro (n = m = 100 000,
// ~700 KB source): under the 1 MiB size cap, so the node budget is what rejects it —
// fast, without materialising the tree. Deep flow-nesting is the second axis, rejected
// by the pre-parse flow-depth guard. Every rejection throws with `err.code ===
// 'mds::resource_limit'` and never echoes the raw hostile bytes (`*a`, the sentinel).
describe('virtual map entry limit', () => {
  for (const imported of [false, true]) {
    test(`lintVirtual accepts 257 entries and refuses 258 (${imported ? 'imported' : 'unused'})`, () => {
      const modules = Object.fromEntries(
        Array.from({ length: 257 }, (_, i) => [`m${i}.mds`, 'Body\n']),
      );
      const imports = Array.from({ length: 256 }, (_, i) =>
        `@import "./m${i + 1}.mds" as m${i + 1}\n`,
      ).join('');
      modules['m0.mds'] = (imported ? imports : '') + 'OK\n';
      assert.ok(Array.isArray(lintVirtual(modules, 'm0.mds').files));
      modules['unused.mds'] = 'Body\n';
      assert.throws(() => lintVirtual(modules, 'm0.mds'), (err) => {
        assert.equal(err.code, 'mds::resource_limit');
        assert.equal(err.message, 'modules exceeds maximum module count of 257 (258 provided)');
        return true;
      });
    });
  }

  /** Assert that lintVirtual refuses `modules` with `mds::resource_limit` and `message`. */
  const assertMapRefused = (modules, message) => {
    assert.throws(() => lintVirtual(modules, 'm0.mds'), (err) => {
      assert.equal(err.code, 'mds::resource_limit');
      assert.equal(err.message, message);
      return true;
    });
  };

  // #405: the entry and 256 modules, and apart from them 256 data files — keys with the
  // exact extension .json, .yaml or .yml. The messages are the WASM and Python ones.
  test('lintVirtual counts modules and data files apart (#405)', () => {
    const modules = Object.fromEntries(
      Array.from({ length: 257 }, (_, i) => [`m${i}.mds`, 'Body\n']),
    );
    for (let i = 0; i < 256; i++) modules[`d${i}.${['json', 'yaml', 'yml'][i % 3]}`] = '1';
    assert.ok(Array.isArray(lintVirtual(modules, 'm0.mds').files));
    assertMapRefused(
      { ...modules, 'd256.json': '1' },
      'modules exceeds maximum data file count of 256 (257 provided)',
    );
    const moduleCount = 'modules exceeds maximum module count of 257 (258 provided)';
    assertMapRefused({ ...modules, 'unused.mds': 'Body\n' }, moduleCount);
    // The extension is compared exactly: a .JSON key is a module key.
    assertMapRefused({ ...modules, 'D.JSON': '1' }, moduleCount);
  });

  test('lintVirtual bounds module and data bytes apart (#405)', () => {
    const MIB = 1024 * 1024;
    const modules = { 'm0.mds': 'OK\n', 'big.mds': 'x'.repeat(10 * MIB - 3) };
    for (let i = 0; i < 4; i++) modules[`d${i}.json`] = 'x'.repeat(8 * MIB);
    assert.ok(Array.isArray(lintVirtual(modules, 'm0.mds').files));
    assertMapRefused(
      { ...modules, 'd0.json': 'x'.repeat(8 * MIB + 1) },
      'modules data aggregate size exceeds maximum of 33554432 bytes',
    );
    assertMapRefused(
      { ...modules, 'big.mds': 'x'.repeat(10 * MIB - 2) },
      'modules aggregate size exceeds maximum of 10485760 bytes',
    );
  });
});

test('native compiles return the same OKF collection as the WASM map fixture', (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'mds-napi-pages-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  // Use the same source and pages as collection_modules_match_the_core_result in web.rs.
  const source = '---\ndata: {rules: {pages: ./rules, root: ./rules}}\n---\n' +
    '@for rule in rules:\n{{rule.id}}: {{rule.meta.title}}\n@end\n';
  fs.mkdirSync(path.join(root, 'rules', 'sub'), { recursive: true });
  fs.writeFileSync(path.join(root, '.mdsroot'), '');
  fs.writeFileSync(path.join(root, 'main.mds'), source);
  fs.writeFileSync(path.join(root, 'rules', 'z.md'), '---\ntype: Rule\ntitle: Last\n---\n');
  fs.writeFileSync(path.join(root, 'rules', 'sub', 'a.md'), '---\ntype: Rule\ntitle: First\nstatus: review\n---\n');

  const disk = compileFile(path.join(root, 'main.mds'));
  const fromString = compile(source, { basePath: root });
  // Match Rust's canonical paths. On Windows, the temp path can use a short name.
  const canonicalRoot = fs.realpathSync.native(root);
  const relative = (file) => path.relative(canonicalRoot, file).split(path.sep).join('/');
  assert.equal(disk.output, 'sub/a: First\nz: Last\n');
  assert.equal(fromString.output, disk.output);
  assert.deepEqual(fromString.pages, disk.pages);
  assert.deepEqual(fromString.dependencies, disk.dependencies);
  assert.deepEqual(disk.pages.map((page) => ({ ...page, path: relative(page.path) })), [
    { path: 'rules/sub/a.md', id: 'sub/a', type: 'Rule', status: 'review' },
    { path: 'rules/z.md', id: 'z', type: 'Rule', status: 'stable' },
  ]);
  assert.deepEqual(disk.dependencies.map(relative), ['rules/sub/a.md', 'rules/z.md']);
});

// ── Local data (#405) ─────────────────────────────────────────────────────────

describe('local data (#405)', () => {
  /** Write `files` into a new project directory, run `fn(dir)`, then remove the directory. */
  const inProject = (files, fn) => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'mds-napi-data-'));
    try {
      fs.writeFileSync(path.join(dir, '.mdsroot'), '');
      for (const [name, text] of Object.entries(files)) fs.writeFileSync(path.join(dir, name), text);
      return fn(dir);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  };
  // The fixture of the WASM test `compile_binds_json_and_yaml_data_from_the_modules_map`.
  const DATA_FIXTURE =
    '---\ndata:\n  cfg: ./cfg.json\n  list: ./list.yaml\n  more: ./more.yml\n---\n' +
    '{{cfg.name}}: {{list.count}} {{more.unit}}\n';
  const MARKER = './fixture-marker.yml';

  test('D-1: compile and compileFile bind .json, .yaml and .yml data to the same output', () => {
    const files = {
      'main.mds': DATA_FIXTURE,
      'cfg.json': '{"name": "Ada"}\n',
      'list.yaml': 'count: 3\n',
      'more.yml': 'unit: items\n',
    };
    inProject(files, (dir) => {
      const fromString = compile(DATA_FIXTURE, { basePath: dir });
      const fromFile = compileFile(path.join(dir, 'main.mds'));
      assert.equal(fromString.output, 'Ada: 3 items\n');
      assert.equal(fromFile.output, fromString.output);
      const names = (result) => result.dependencies.map((d) => path.basename(d));
      assert.deepEqual(names(fromFile), ['cfg.json', 'list.yaml', 'more.yml']);
      assert.deepEqual(names(fromString), names(fromFile));
    });
  });

  test('D-2: a data header is absent from output in every plain form', () => {
    const info = `info: ${MARKER}`;
    const forms = [
      [`data:\n  local: ${MARKER}`, ''],
      [`data:\n# Data comment\n  local: ${MARKER}`, '# Data comment\n'],
      [`data: {local: ${MARKER}}`, ''],
    ];
    inProject({ 'fixture-marker.yml': 'Local' }, (dir) => {
      for (const [header, kept] of forms) {
        const source = `---\n${header}\n${info}\n---\n{{local}}\n`;
        // Control: the marker under the key `info` stays.
        assert.equal(compile(source, { basePath: dir }).output, `---\n${kept}${info}\n---\nLocal\n`, header);
      }
    });
  });

  test('D-3: a quoted or flow data key fails with the fixed form message', () => {
    inProject({ 'fixture-marker.yml': 'Local' }, (dir) => {
      // Control: a quoted `info` key compiles and stays.
      const control = `---\n'info': {local: ${MARKER}}\n---\nBody\n`;
      assert.equal(compile(control, { basePath: dir }).output, control);
      for (const header of [`'data': {local: ${MARKER}}`, `{data: {local: ${MARKER}}}`]) {
        assert.throws(() => compile(`---\n${header}\n---\nBody\n`, { basePath: dir }), (err) => {
          assert.equal(err.code, 'mds::yaml', header);
          assert.equal(err.message, 'YAML parse error: write `data:` at the start of a line', header);
          return true;
        });
      }
    });
  });

  // Text that no data parser accepts: a read of it fails with mds::yaml.
  const BAD_DATA = '[';

  /** Assert that `fn` throws `mds::yaml` with a message that holds `needle`. */
  const assertDataReadFails = (fn, needle) => {
    assert.throws(fn, (err) => {
      assert.equal(err.code, 'mds::yaml', err.message);
      assert.ok(err.message.includes(needle), err.message);
      return true;
    });
  };

  test('D-4: a runtime var with the entry name replays the entry and reads no file', () => {
    const source = '---\ndata:\n  title: ./title.json\n---\nTitle: {{title}}\n';
    inProject({ 'main.mds': source, 'title.json': BAD_DATA }, (dir) => {
      const replay = { vars: { title: 'Replayed' } };
      for (const result of [
        compile(source, { basePath: dir, ...replay }),
        compileFile(path.join(dir, 'main.mds'), replay),
      ]) {
        assert.equal(result.output, 'Title: Replayed\n');
        assert.deepEqual(result.dependencies, []);
      }
      // Control: with no replay, the compile reads the file and fails.
      const needle = 'data file "title.json", entry "title"';
      assertDataReadFails(() => compile(source, { basePath: dir }), needle);
      assertDataReadFails(() => compileFile(path.join(dir, 'main.mds')), needle);
    });
  });

  test('D-5: a runtime var named data defines no entry and reads no file', () => {
    inProject({ 'bad.json': BAD_DATA }, (dir) => {
      const result = compile('{{data.cfg}}\n', {
        basePath: dir,
        vars: { data: { cfg: './bad.json' } },
      });
      assert.equal(result.output, './bad.json\n');
      assert.deepEqual(result.dependencies, []);
      // Control: the same entry in frontmatter reads the file and fails.
      const entry = '---\ndata:\n  cfg: ./bad.json\n---\n{{cfg}}\n';
      assertDataReadFails(() => compile(entry, { basePath: dir }), 'data file "bad.json"');
    });
  });

  // bad.yml does not parse and absent.json does not exist: a read of either fails.
  const PENDING =
    '---\ndata:\n  rows: ./bad.yml\n  other: ./absent.json\n---\n' +
    '@for row in rows:\n{{row.name}}\n@end\n{{other}}\n';
  const PENDING_FILES = { 'main.mds': PENDING, 'bad.yml': BAD_DATA };

  test('D-6: check, checkFile, lint, lintFile and lintVirtual read no data file', () => {
    inProject(PENDING_FILES, (dir) => {
      const main = path.join(dir, 'main.mds');
      for (const result of [check(PENDING, { basePath: dir }), checkFile(main)]) {
        assert.equal(result.warnings.length, 1, JSON.stringify(result.warnings));
        const [warning] = result.warnings;
        assert.ok(warning.startsWith('data pending; output was not evaluated: '), warning);
        assert.ok(warning.includes('entry "rows"') && warning.includes('entry "other"'), warning);
      }
      for (const result of [
        lint(PENDING, { basePath: dir }),
        lintFile(main),
        lintVirtual(PENDING_FILES, 'main.mds'),
      ]) {
        assert.equal(result.version, 1);
        assert.deepEqual(result.files.flatMap((f) => f.diagnostics), []);
      }
      // Controls: the compile calls read bad.yml and fail with mds::yaml, and a
      // misspelled name that is not an entry still fails the check.
      const needle = 'data file "bad.yml", entry "rows"';
      assertDataReadFails(() => compile(PENDING, { basePath: dir }), needle);
      assertDataReadFails(() => compileFile(main), needle);
      const typo = PENDING.replace('{{other}}', '{{typo}}');
      assert.throws(() => check(typo, { basePath: dir }), (err) => {
        assert.equal(err.code, 'mds::undefined_var', err.message);
        return true;
      });
    });
  });
});

describe('resource limits', () => {
  const MAX_FRONTMATTER_SIZE = 1 << 20; // 1 MiB
  const wrapFm = (y) => `---\n${y}---\nHi\n`;
  // Builders mirror the core/CLI ones via string repetition (no MiB-scale literals).
  const aliasBomb = (n, m) =>
    'a: &a [' + 'x, '.repeat(n) + ']\nb: [' + '*a, '.repeat(m) + ']\n';
  const fmOfSize = (bytes) => {
    const PREFIX = 'k: ZZSENTINELZZ';
    return PREFIX + 'x'.repeat(bytes - PREFIX.length - 1) + '\n';
  };
  const nestedFlowSeq = (d) => 'k: ' + '['.repeat(d) + 'x' + ']'.repeat(d) + '\n';

  const bombDoc = wrapFm(aliasBomb(100000, 100000));

  /// Assert `fn()` throws a resource-limit error whose message does not echo hostile bytes.
  const assertResourceLimit = (fn, label) => {
    assert.throws(
      fn,
      (err) => {
        assert.ok(err instanceof Error, `${label}: should be an Error`);
        assert.equal(err.code, 'mds::resource_limit', `${label}: got code ${err.code}`);
        assert.ok(!err.message.includes('*a'), `${label}: message echoes bomb: ${err.message}`);
        assert.ok(
          !err.message.includes('ZZSENTINELZZ'),
          `${label}: message echoes sentinel: ${err.message}`,
        );
        return true;
      },
      label,
    );
  };

  test('R-4: compile rejects the sub-1 MiB alias bomb as a resource limit', () => {
    assert.ok(bombDoc.length < MAX_FRONTMATTER_SIZE + 64, 'bomb source stays near ~700 KB');
    assertResourceLimit(() => compile(bombDoc), 'R-4 compile bomb');
  });

  test('R-5: check rejects the alias bomb as a resource limit', () => {
    assertResourceLimit(() => check(bombDoc), 'R-5 check bomb');
  });

  test('R-6: lint rejects the alias bomb as a resource limit', () => {
    assertResourceLimit(() => lint(bombDoc), 'R-6 lint bomb');
  });

  test('R-7: frontmatter one byte over the size cap is a resource limit', () => {
    assertResourceLimit(
      () => compile(wrapFm(fmOfSize(MAX_FRONTMATTER_SIZE + 1))),
      'R-7 over-cap',
    );
  });

  test('R-8: frontmatter exactly at the size cap is accepted', () => {
    // At-cap control (PF-013): exactly 1 MiB of frontmatter compiles.
    const result = compile(wrapFm(fmOfSize(MAX_FRONTMATTER_SIZE)));
    assert.equal(result.kind, 'markdown', 'at-cap frontmatter must compile');
  });

  test('R-9: a legitimate anchor/alias still compiles', () => {
    // Positive control (PF-013): the bounds must not over-reject valid YAML aliasing.
    const result = compile('---\na: &a [1, 2]\nb: *a\n---\n{{b}}\n');
    assert.equal(result.kind, 'markdown');
    assert.ok(
      result.output.endsWith('1, 2\n'),
      `legit alias must render the anchored sequence; got: ${result.output}`,
    );
  });

  test('napi-DEEP: a deep flow nest trips the flow-depth guard', () => {
    assertResourceLimit(() => compile(wrapFm(nestedFlowSeq(2000))), 'napi-DEEP');
  });
});

// ── Alpine load probe export list ─────────────────────────────────────────────

describe('Alpine load probe', () => {
  test('its export list is the export list of the built addon', () => {
    // The release load test on Alpine compares the addon exports with this list. An
    // export that the list does not name stops that release job, so the list must
    // change in the same change as the exports.
    const probe = fs.readFileSync(path.join(REPO_ROOT, 'scripts', 'musl-load-probe.cjs'), 'utf8');
    const match = /^const EXPECTED_EXPORTS =\s*'([^']+)';$/m.exec(probe);
    assert.ok(match, 'the probe declares EXPECTED_EXPORTS as one quoted list');
    assert.equal(match[1], Object.keys(addon).sort().join(','));
  });
});
