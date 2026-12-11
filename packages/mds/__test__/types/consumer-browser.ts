/**
 * Both tsconfig.types.json and tsconfig.types.eopt-off.json check the browser entry.
 * The code below each `@ts-expect-error` must cause a type error in both modes.
 *
 * AC-P3-16: dist/browser.d.ts exports all lint types a TypeScript consumer needs.
 * These types must pass the strict type checks.
 *
 * AC-P3-20 (browser surface): `basePath` IS accepted at the type level on
 * `CompileOptions`, `CheckOptions`, and `LintOptions` from the browser entry.
 * These string-surface types are shared between the Node.js and browser entries
 * (D-TS-01; recorded as ADR-011). The WASM backend rejects a non-null
 * `basePath` at runtime with `mds::invalid_options`; the enforcement is
 * runtime-only, not type-level. Callers who need import resolution must use
 * the Node.js entry with MDS_BACKEND=native.
 *
 * The browser entry exports `LintFileOptions` for virtual lint operations.
 * It does not export `CompileFileOptions`, `CheckFileOptions`, or `MdsBaseBackend`.
 */
import type {
  CheckOptions,
  CompileOptions,
  LintDiagnostic,
  LintFileOptions,
  LintFileReport,
  LintOptions,
  LintResult,
  LintRuleName,
  LintSpan,
  MessagesResult,
  PageRecord,
  RuleSeverity,
  SourceMapV3,
} from '../../dist/browser.js';

declare const messagesWithOptionalPages: MessagesResult;
const _pages: PageRecord[] | undefined = messagesWithOptionalPages.pages;

// @ts-expect-error -- CompileFileOptions is only available in Node.js.
import type { CompileFileOptions } from '../../dist/browser.js';
// @ts-expect-error -- CheckFileOptions is only available in Node.js.
import type { CheckFileOptions } from '../../dist/browser.js';
// @ts-expect-error -- MdsBaseBackend is internal.
import type { MdsBaseBackend } from '../../dist/browser.js';

// ── Positive: basePath accepted on string-surface types (shared with Node) ────
// D-TS-01 / ADR-011: CompileOptions, CheckOptions, and LintOptions carry
// `basePath` on both browser and Node entries. WASM enforces the constraint at
// runtime. These three assignments MUST compile without @ts-expect-error.
const _compileOpts: CompileOptions = { basePath: '/dir', sourceMap: true };
const _checkOpts: CheckOptions = { basePath: '/dir' };
const _lintOpts: LintOptions = { basePath: '/dir', rules: {} };

// ── Negative: basePath NOT accepted on LintFileOptions ────────────────────────
// @ts-expect-error — basePath is intentionally absent from LintFileOptions
const _lintFileOpts: LintFileOptions = { basePath: '/dir' };

// LintFileOptions (basePath?: never) rejects LintOptions (basePath?: string | undefined)
// even when the source is a variable, not a fresh object literal.
declare const _lintSrcVar: LintOptions;
// @ts-expect-error — LintOptions is not assignable to LintFileOptions
const _lintFileFromVar: LintFileOptions = _lintSrcVar;

// ── AC-P3-16: all seven lint types are nameable from the browser entry ────────
const _diagArr: LintDiagnostic[] = [];
// testing-03 (revised): pins LintDiagnostic.help, .span, and .fix_edits as
// REQUIRED `| null` keys on the browser re-export too. Backends always emit
// all three keys (serde_json serializes Option::None as JSON null).
const _diagWithNulls: LintDiagnostic = {
  rule: 'empty-block',
  severity: 'error',
  message: 'empty block',
  help: null,
  fixable: false,
  span: null,
  fix_edits: null,
};
// PF-013 positive control: a literal missing one of the required nullable keys
// must FAIL to typecheck from the browser entry as well. If `fix_edits`
// regresses to optional, tsc reports "Unused '@ts-expect-error' directive".
// @ts-expect-error — `fix_edits` is a required key (fix_edits: Array<...> | null)
const _diagMissingFixEdits: LintDiagnostic = {
  rule: 'empty-block', severity: 'error', message: 'empty block', fixable: false,
  help: null, span: null,
};
const _span: LintSpan = { offset: 0, length: 0 };
const _report: LintFileReport = { file: 'a.mds', diagnostics: _diagArr };
const _result: LintResult = { version: 1, files: [_report], truncated: false };
const _severity: RuleSeverity = 'error';
const _ruleName: LintRuleName = 'empty-block';

// SourceMapV3 must also be nameable from the browser entry — compile({sourceMap:true})
// is supported there, so consumers need the result type.
const _sourceMap: SourceMapV3 = { version: 3, sources: ['input.mds'], names: [], mappings: '' };

void _compileOpts; void _checkOpts; void _lintOpts; void _lintFileOpts; void _lintFileFromVar;
void _diagArr; void _diagWithNulls; void _diagMissingFixEdits; void _span; void _report; void _result; void _severity; void _ruleName;
void _sourceMap;
