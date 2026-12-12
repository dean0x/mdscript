/**
 * Source Map v3 document appended to a {@link MarkdownResult} when
 * `sourceMap: true` is passed to a compile function.
 *
 * All bindings and the CLI produce compliant SMv3. The `file` key is absent
 * for binding results (the caller-supplied entry identity names the entry in
 * `sources`: `sources[0]`, unless the entry `@extends` a base, whose chain root comes
 * first);
 * the CLI writes the sidecar path. `sourcesContent` is present only when
 * `sourcesContent: true` was requested.
 *
 * @see https://sourcemaps.info/spec.html
 */
export interface SourceMapV3 {
  /** Always `3`. */
  version: 3;
  /**
   * Source file paths. Binding results name the entry by the caller-supplied entry
   * identity: `sources[0]`, unless the entry `@extends` a base, whose chain root comes
   * first.
   */
  sources: string[];
  /**
   * Original source text for each entry in `sources`, index-aligned.
   * Present only when `sourcesContent: true` was requested.
   *
   * **Privacy warning**: embedding `sourcesContent` includes the full original
   * template text — including any hardcoded secrets or PII — in the map.
   * Only use `--embed-sources` / `sourcesContent: true` in trusted environments.
   */
  sourcesContent?: (string | null)[];
  /** Symbol names referenced by segments (typically empty for MDS). */
  names: string[];
  /** Base64-VLQ encoded segment mapping string. */
  mappings: string;
}

/** A single structured message produced by a `@message` block. */
export interface Message {
  /** The role string (e.g. `"system"`, `"user"`, `"assistant"`). */
  role: string;
  /** The rendered body text of the message (trimmed). */
  content: string;
}

/**
 * Compile result when the source compiled to Markdown output.
 * The `output` field carries the rendered string. The `messages` field is absent.
 */
export interface MarkdownResult {
  kind: 'markdown';
  /** Rendered Markdown output. */
  output: string;
  /** Non-fatal diagnostic messages produced during compilation. */
  warnings: string[];
  /**
   * Imported modules in resolution order. Then local data files, then pages and
   * bundle indexes, each in first-read order. The entry is absent and each file occurs once.
   * A data entry that a runtime variable replaces adds no path.
   * Native paths are absolute and canonical. WASM paths are virtual keys, which
   * are project-root-relative POSIX paths for `compileFile`.
   * These are untrusted functional references. Resolve relative `compileFile` paths
   * against the project root before filesystem use.
   */
  dependencies: string[];
  /**
   * Source Map v3 document. Present only when `sourceMap: true` was passed
   * to the compile function. Absent (not `null`) when not requested.
   */
  sourceMap?: SourceMapV3;
  /**
   * The URL data entries that the compile filled, in template form. Present only when
   * the compile filled one or more.
   */
  remoteInputs?: RemoteInput[];
  /** Pages in first-read order. Absent if the compile reads no page. */
  pages?: PageRecord[];
}

/**
 * Compile result when the source compiled to structured chat messages.
 * The `messages` field carries the array. The `output` field is absent.
 */
export interface MessagesResult {
  kind: 'messages';
  /** Structured chat messages produced from `@message` blocks. */
  messages: Message[];
  /** Non-fatal diagnostic messages produced during compilation. */
  warnings: string[];
  /**
   * Imported modules in resolution order. Then local data files, then pages and
   * bundle indexes, each in first-read order. The entry is absent and each file occurs once.
   * A data entry that a runtime variable replaces adds no path.
   * Native paths are absolute and canonical. WASM paths are virtual keys, which
   * are project-root-relative POSIX paths for `compileFile`.
   * These are untrusted functional references. Resolve relative `compileFile` paths
   * against the project root before filesystem use.
   */
  dependencies: string[];
  /**
   * The URL data entries that the compile filled, in template form. Present only when
   * the compile filled one or more.
   */
  remoteInputs?: RemoteInput[];
  /** Pages in first-read order. Absent if the compile reads no page. */
  pages?: PageRecord[];
}

/**
 * A URL data entry that a compile filled, in template form: the module that declares
 * it, the entry name, the URL as declared (with its `{{…}}` text) and the origin. It
 * holds no expanded URL, no header and no response text.
 */
export interface RemoteInput {
  module: string;
  entry: string;
  template: string;
  origin: string;
}

/** A page that the compile read. A bundle index has no record. */
export interface PageRecord {
  /** The verbatim dependency path: a native absolute canonical path or a virtual map key. */
  path: string;
  /** The page ID from its first use, wire-escaped. */
  id: string;
  /** The page type, wire-escaped. */
  type: string;
  /** The page status, wire-escaped. */
  status: string;
}

/**
 * Discriminated union of all possible compile outputs.
 * Branch on `result.kind` to narrow to `MarkdownResult` or `MessagesResult`.
 */
export type CompileResult = MarkdownResult | MessagesResult;

/** Result of a successful check (validate-only) operation. */
export interface CheckResult {
  /** Non-fatal diagnostic messages produced during validation. */
  warnings: string[];
}

/**
 * Options for check-only operations (no source-map generation).
 * Accepted by {@link MdsBaseBackend.check}.
 *
 * `basePath` is added here so that {@link CompileOptions} inherits it
 * via `extends CheckOptions`. Both compile and check resolve `@import` directives
 * against this directory when the source string is not backed by a file path.
 * The WASM backend rejects a non-null `basePath` at runtime (no filesystem access);
 * set `MDS_BACKEND=native` to use the native backend with import resolution.
 */
export interface CheckOptions {
  /** Runtime variables made available for interpolation in the template. */
  vars?: Record<string, unknown> | undefined;
  /**
   * Base directory for resolving `@import` directives in the source string.
   * Defaults to the process cwd when omitted.
   *
   * **Caution:** omitting `basePath` resolves imports against the process cwd,
   * which succeeds silently but resolves against the wrong directory if the
   * source string was not loaded from cwd. Provide an explicit path when the
   * source contains `@import` or `@extends`.
   * An explicit `undefined` has the same effect as an omitted key: imports resolve
   * against the process cwd, subject to the same import path checks.
   *
   * **WASM backend:** rejected at runtime with `mds::invalid_options` -- the WASM
   * backend has no filesystem access. Set `MDS_BACKEND=native` to force the native
   * backend.
   */
  basePath?: string | undefined;
}

/**
 * Options for compile operations.
 *
 * Extends {@link CheckOptions}: check accepts a strict subset of compile's options.
 * The `vars` and `basePath` fields are inherited from {@link CheckOptions}.
 */
export interface CompileOptions extends CheckOptions {
  /**
   * When `true`, appends a {@link SourceMapV3} document to the result as
   * `result.sourceMap`. Ignored for `@message`-mode templates (no renderable
   * output means no mappable positions). Defaults to `false`.
   */
  sourceMap?: boolean | undefined;
  /**
   * When `true`, embeds the original source text in `sourceMap.sourcesContent`.
   * Requires `sourceMap: true`; passing `sourcesContent: true` without
   * `sourceMap: true` is an error (`mds::invalid_options`).
   *
   * **Privacy warning**: the embedded text contains the full template source,
   * including any hardcoded values. Only use in trusted environments.
   * Defaults to `false`.
   */
  sourcesContent?: boolean | undefined;
}

/**
 * Options for `compileFile()` (Node.js entry only).
 *
 * `CompileFileOptions` deliberately does NOT extend `CompileOptions`. After
 * `CompileOptions` gained `basePath`, inheriting it here would silently add a
 * field that is not valid for file-surface operations (the base directory is
 * derived from the file path). The fields are declared directly so that adding
 * a new string-surface option never implicitly appears on the file surface.
 */
export interface CompileFileOptions {
  /** Runtime variables made available for interpolation in the template. */
  vars?: Record<string, unknown> | undefined;
  /** When `true`, appends a Source Map v3 document to the result. */
  sourceMap?: boolean | undefined;
  /**
   * When `true`, embeds the original source text in `sourceMap.sourcesContent`.
   * Requires `sourceMap: true`.
   *
   * **Privacy warning**: embeds the full template source. Only use in trusted environments.
   */
  sourcesContent?: boolean | undefined;
  /**
   * The network grant of the compile ({@link NetworkOptions}). With it, `compileFile`
   * sends the requests of the URL data entries and compiles again until the result is
   * done. With no option (`undefined` or `null`), nothing is sent, and a URL data entry
   * with no runtime value fails with `mds::network_denied`.
   */
  network?: NetworkOptions | undefined;
  /**
   * The network session of a repeated build ({@link NetSession}), as in
   * {@link CompileAsyncOptions.session}.
   */
  session?: NetSession | undefined;
  /**
   * Not accepted on file operations: the base directory is derived from the file
   * path. The wrapper treats `undefined` as absent.
   * For other values, including `null`, it throws `mds::invalid_options`.
   */
  basePath?: never;
}

/**
 * Options for `checkFile()` (Node.js entry only).
 *
 * `basePath` is not accepted on file operations: the base directory is derived
 * from the file path. The `basePath?: never` declaration rejects a `CheckOptions`
 * variable because its `basePath` can hold a string.
 * Only `vars` is forwarded to the backend.
 */
export interface CheckFileOptions {
  /** Runtime variables made available for interpolation in the template. */
  vars?: Record<string, unknown> | undefined;
  /**
   * Not accepted on file operations: the base directory is derived from the file
   * path. The wrapper treats `undefined` as absent.
   * For other values, including `null`, it throws `mds::invalid_options`.
   */
  basePath?: never;
}

// ---------------------------------------------------------------------------
// URL data entries: the network option, the step API and the request objects
// ---------------------------------------------------------------------------

/**
 * One host secret of a {@link NetworkOptions}: its value and the allow item of the one
 * origin that it goes to. The origin of a secret is always an `https` origin.
 */
export interface NetworkSecret {
  /** The secret value. It goes only into a header of a request to `origin`. */
  value: string;
  /** The allow item of the one origin of the secret, such as `api.example`. */
  origin: string;
}

/**
 * An effect method: each request method other than GET and HEAD. A request of an
 * effect method can change data on the server, so it needs the method grant
 * (`allowMethods`), and it is sent once, with no retry and no redirect.
 */
export type EffectMethod = 'POST' | 'PUT' | 'PATCH' | 'DELETE' | 'OPTIONS';

/**
 * The network option of a compile: the grant. With no option, nothing is sent. The
 * core checks the option, each request and each response; an option can only narrow
 * what a compile can send.
 */
export interface NetworkOptions {
  /** 1 to 64 allow items, such as `api.example` or `http://127.0.0.1:8080`. */
  allow: readonly string[];
  /** The opt-in for a URL data entry of an imported module. `false` when absent. */
  allowImports?: boolean | undefined;
  /** At most 16 host secrets, by the name that a template header names. */
  secrets?: Readonly<Record<string, NetworkSecret>> | undefined;
  /**
   * The method grant: 0 to 5 effect methods, each named once. GET and HEAD need no
   * grant, so the list can not name them. With no grant, a request of an effect method
   * fails with `mds::network_denied`. An effect method is allowed only in the entry
   * module, and an effect request is sent once, after the other requests of its level.
   */
  allowMethods?: readonly EffectMethod[] | undefined;
  /**
   * The mark of a repeated build: a host that compiles the same template again and
   * again (a watch or a dev server) sets it. In a repeated build, an effect method also
   * needs `allowRepeatedMethods`. A compile with a network session (`session`) always
   * has the mark.
   */
  repeatedBuild?: boolean | undefined;
  /**
   * The separate grant of the effect methods in a repeated build. With a network
   * session, an unchanged effect request gets its recorded answer and is not sent again.
   */
  allowRepeatedMethods?: boolean | undefined;
  /**
   * The strict origin option: a request with a secret header or an effect method fails
   * with `mds::network_denied` when it references a runtime value or a URL entry of
   * another origin. `false` when absent; the lint rule `cross-origin-reference` reports
   * the same references.
   */
  strictOrigins?: boolean | undefined;
}

/**
 * The network option of `compileStep`: a {@link NetworkOptions} and the run key.
 *
 * `runKey` is 64 lower-case hex digits. Make one random key for each compile, and keep
 * it for every step of that compile: the request IDs of a compile depend on it. Never
 * log the run key or show it to a user.
 */
export interface StepNetworkOptions extends NetworkOptions {
  runKey: string;
}

/** The brand of a {@link NetSession}: no value of another type has it. */
declare const netSessionBrand: unique symbol;

/**
 * A network session: the record of the effect requests of a repeated build. Make one
 * with `createNetSession()` and give it as the `session` option of each compile of the
 * repeated build. The compiles of one session share one run key, and an unchanged
 * effect request gets its recorded answer from memory, with no send. A changed method,
 * URL, header or body is a new request, which is sent once.
 *
 * A session records at most 64 effect requests and 10 MiB of their answer bodies; past
 * a bound, a new effect request fails with `mds::resource_limit` and is not sent. The
 * record keeps a failed answer too. A session has no field: its JSON is `{}`.
 */
export interface NetSession {
  readonly [netSessionBrand]: true;
}

/**
 * Options of `compileAsync`: the {@link CompileOptions} and the network grant.
 * With `network`, `compileAsync` sends the requests of the URL data entries and compiles
 * again until the result is done. With no option, nothing is sent.
 */
export interface CompileAsyncOptions extends CompileOptions {
  network?: NetworkOptions | undefined;
  /**
   * The network session of a repeated build ({@link NetSession}). With it, the network
   * option has the repeated-build mark (`repeatedBuild: true`), whatever its own value.
   * A session with no `network` (`undefined` or `null`) fails with
   * `mds::invalid_options` at once.
   */
  session?: NetSession | undefined;
}

/** Options of `compileStep`: the {@link CompileOptions} and the network option, with its run key. */
export interface CompileStepOptions extends CompileOptions {
  network: StepNetworkOptions;
}

/**
 * The failure kind of a request that got no HTTP answer, in the fetch state.
 * `method-refused` is the answer of a sender whose own method grant does not allow the
 * method of the request: the sender opens no connection.
 */
export type TransportFailureKind =
  | 'timeout'
  | 'connect'
  | 'tls'
  | 'address-refused'
  | 'origin-refused'
  | 'method-refused'
  | 'body-too-large'
  | 'headers-too-large'
  | 'protocol';

/**
 * One response of the fetch state: an HTTP answer, or the failure kind of a request
 * with no HTTP answer.
 *
 * An HTTP answer has a status from 100 to 599, the headers in received order as
 * `[name, value]` pairs (a value has one character from U+0000 to U+00FF for each byte)
 * and the body as RFC 4648 base64 text with padding.
 */
export type FetchResponseJson =
  | {
      status: number;
      headers: ReadonlyArray<readonly [string, string]>;
      body: string;
    }
  | { failed: TransportFailureKind };

/**
 * The fetch state of a step compile: the responses of the host, by request ID (64
 * lower-case hex digits). The start state is `{ responses: {} }`. Each other key is
 * refused with `mds::invalid_options`, and every check runs again on each step.
 */
export interface FetchStateJson {
  responses: Readonly<Record<string, FetchResponseJson>>;
}

/**
 * One header of a {@link NetRequest}: a text header, or a secret header as its
 * descriptor (the secret name and the literal prefix). A request holds no secret value.
 */
export type NetRequestHeader =
  | { readonly name: string; readonly value: string }
  | { readonly name: string; readonly secret: string; readonly prefix: string };

/** The template form of a {@link NetRequest}: the form that `toJSON` and `inspect` give. */
export interface NetRequestTemplate {
  /** The request ID: 64 lower-case hex digits. */
  id: string;
  method: 'GET' | 'HEAD' | EffectMethod;
  /** The URL as declared, with its `{{…}}` text. */
  template: string;
  origin: string;
}

/**
 * One request of a `need` step. `JSON.stringify` and `util.inspect` give the template
 * form only. `url` (the expanded URL), `headers` and `body` are for the host that sends
 * the request, and are not enumerable: show them to no other sink.
 */
export interface NetRequest {
  readonly id: string;
  /** The method. Each method other than GET and HEAD is an {@link EffectMethod}. */
  readonly method: 'GET' | 'HEAD' | EffectMethod;
  readonly template: string;
  readonly origin: string;
  /** The expanded URL to send. */
  readonly url: string;
  /** The headers to send, in declaration order. */
  readonly headers: readonly NetRequestHeader[];
  /**
   * The body bytes to send, or `null` for a request with no body. Only a request of an
   * effect method can have a body. The native backend gives a `Buffer`.
   */
  readonly body: Uint8Array | null;
  toJSON(): NetRequestTemplate;
}

/**
 * The result of one `compileStep`: the compile result, or the requests that the
 * compile needs and the body bytes that the state can still take. A host that sends
 * the requests in parallel gives each send a share of `bodyBytesLeft`.
 */
export type StepResult =
  | { kind: 'done'; result: CompileResult }
  | { kind: 'need'; requests: readonly NetRequest[]; bodyBytesLeft: number };

// ---------------------------------------------------------------------------
// Lint types
// ---------------------------------------------------------------------------

/** Byte-range span locating a lint diagnostic within its source file. */
export interface LintSpan {
  /** Byte offset from the start of the source string. */
  offset: number;
  /** Byte length of the diagnostic span. */
  length: number;
}

/** A single lint finding produced by a lint rule. */
export interface LintDiagnostic {
  /** Rule identifier (e.g. `"unused-variable"`, `"duplicate-import"`). */
  rule: string;
  /** Severity level: `"error"`, `"warn"`, or `"info"`. */
  severity: 'error' | 'warn' | 'info';
  /** Human-readable description of the finding. */
  message: string;
  /**
   * Guidance on how to resolve the finding. Always present on the wire —
   * backends serialize `Option::None` as JSON `null` — so the value is
   * `null` (never `undefined`) when the rule emits no hint.
   */
  help: string | null;
  /** Whether the lint engine can auto-fix this diagnostic (`--fix`). */
  fixable: boolean;
  /**
   * Source location of the finding. Always present on the wire; `null`
   * (never `undefined`) when the rule produces no source span.
   */
  span: LintSpan | null;
  /**
   * Byte-range replacement edits the fix engine would apply. Each edit is
   * `{ start, end, new_text }` with byte offsets into the source. Always
   * present on the wire; `null` (never `undefined`) when the engine has no
   * auto-fix edits for this diagnostic.
   */
  fix_edits: Array<{ start: number; end: number; new_text: string }> | null;
}

/**
 * Severity value accepted for a per-rule override in `LintOptions.rules` /
 * `LintFileOptions.rules`. Mirrors the Rust `Severity` enum serialization:
 * `"off"` silences the rule; `"info"` / `"warn"` / `"error"` set its level.
 */
export type RuleSeverity = 'error' | 'warn' | 'info' | 'off';

/**
 * Union of all recognised lint rule names.
 *
 * D-224-1 (2026-08-12 ruling): passing a key outside this set is NOT an error.
 * The engine emits a warning (see {@link LintResult.lint_warnings}) and lint
 * continues — the unknown rule is not enforced, but the caller is told. The
 * asymmetry with unknown severity values (which are hard errors) is deliberate:
 * severity is a closed set, but rule names grow every release, so hard-failing
 * would break configs that name a rule added in a newer binary.
 */
export type LintRuleName =
  | 'cross-origin-reference'
  | 'duplicate-export'
  | 'duplicate-import'
  | 'empty-block'
  | 'insecure-data-origin'
  | 'legacy-interpolation'
  | 'literal-credential-header'
  | 'literal-directive'
  | 'redundant-else'
  | 'shadow-variable'
  | 'unreachable-branch'
  | 'unused-function'
  | 'unused-import'
  | 'unused-variable';

/**
 * All recognised lint rule names, sorted alphabetically.
 *
 * D-224-2: this array is a manual mirror of the Rust `KNOWN_LINT_RULES`
 * registry (composed from each rule module's own `RULE` const). The TS mirror
 * is guarded in one direction only — a new rule must be added here manually
 * after landing in `mds-core`. Drift is a named residual (avoids PF-015).
 *
 * `rules` keys not found here emit a warning (see {@link LintResult.lint_warnings})
 * and lint continues — unknown names are ignored by the engine after the warning.
 */
export const LINT_RULE_NAMES: readonly LintRuleName[] = [
  'cross-origin-reference',
  'duplicate-export',
  'duplicate-import',
  'empty-block',
  'insecure-data-origin',
  'legacy-interpolation',
  'literal-credential-header',
  'literal-directive',
  'redundant-else',
  'shadow-variable',
  'unreachable-branch',
  'unused-function',
  'unused-import',
  'unused-variable',
] as const;

/** All diagnostics for a single file in a lint result. */
export interface LintFileReport {
  /** Path or name of the linted file. */
  file: string;
  /** Diagnostics produced for this file. */
  diagnostics: LintDiagnostic[];
}

/**
 * Lint result returned by the napi, WASM, and Python binding surfaces, and
 * by the CLI `--format json` surface. The `files`, `truncated`, and `version`
 * fields are present on every surface. The optional `lint_warnings` field is
 * included in the binding-surface JSON when non-fatal warnings occurred; the
 * CLI writes those warnings to stderr so its JSON stdout remains parseable
 * without modification.
 */
export interface LintResult {
  /** Schema version; always 1 in this release. */
  version: number;
  /** Per-file findings. Empty when the source is clean. */
  files: LintFileReport[];
  /**
   * `true` when the diagnostic count exceeded `MAX_DIAGNOSTICS` (1000) and
   * earlier diagnostics were dropped. Re-run after fixing to surface the rest.
   */
  truncated: boolean;
  /**
   * Non-fatal warnings produced during linting — for example, unknown rule
   * names passed in the `rules` option. Absent (not `[]`) when no warnings
   * occurred. On the CLI surface, these warnings go to stderr instead.
   */
  lint_warnings?: string[];
}

/** Options for source-string lint operations. */
export interface LintOptions {
  /** Runtime variables injected into the check gate (not the lint rules). */
  vars?: Record<string, unknown> | undefined;
  /**
   * Per-rule severity overrides, e.g. `{ 'shadow-variable': 'warn' }`.
   *
   * Keys should be {@link LintRuleName} values. An unrecognised key emits a
   * warning in {@link LintResult.lint_warnings} and lint continues — the
   * unknown rule is not enforced by the engine. `Record<string, …>` is
   * accepted for forward compatibility with future rule names.
   */
  rules?: Record<string, RuleSeverity> | undefined;
  /**
   * Base directory for resolving `@import` directives in the source string.
   * Defaults to the process cwd when omitted.
   *
   * **Caution:** omitting `basePath` resolves imports against the process cwd,
   * which succeeds silently but resolves against the wrong directory if the
   * source string was not loaded from cwd. Provide an explicit path when the
   * source contains `@import` or `@extends`.
   * An explicit `undefined` has the same effect as an omitted key: imports resolve
   * against the process cwd, subject to the same import path checks.
   *
   * The WASM backend **rejects** a non-null `basePath` with
   * `mds::invalid_options` rather than silently ignoring it. This surfaces the
   * misconfiguration instead of linting a partially-resolved module graph.
   * Set `MDS_BACKEND=native` to force the native backend, or use
   * {@link MdsBaseBackend.lintVirtual} with pre-resolved modules.
   */
  basePath?: string | undefined;
}

/** Options for file-based and virtual lint operations. */
export interface LintFileOptions {
  /** Runtime variables injected into the check gate (not the lint rules). */
  vars?: Record<string, unknown> | undefined;
  /**
   * Per-rule severity overrides, e.g. `{ 'shadow-variable': 'warn' }`.
   *
   * Keys should be {@link LintRuleName} values. An unrecognised key emits a
   * warning in {@link LintResult.lint_warnings} and lint continues — the
   * unknown rule is not enforced by the engine. `Record<string, …>` is
   * accepted for forward compatibility with future rule names.
   */
  rules?: Record<string, RuleSeverity> | undefined;
  /**
   * Not accepted: `lintFile` derives the base directory from the file path;
   * `lintVirtual` resolves imports against the caller-supplied module map.
   * The wrapper treats `undefined` as absent.
   * For other values, including `null`, it throws `mds::invalid_options`.
   */
  basePath?: never;
}

/** Source location of a compiler error. */
export interface MdsErrorSpan {
  /** Byte offset from the start of the source string. */
  offset: number;
  /** Byte length of the error span. */
  length: number;
  /** 1-based line number of the error, if available. */
  line?: number;
  /** 1-based column number of the error, if available. */
  column?: number;
}

/** Error thrown by the MDS compiler. Use `isMdsError` to identify these. */
export interface MdsError extends Error {
  /** Namespaced error code, e.g. `"mds::undefined_var"`. */
  code: string;
  /** Optional human-readable guidance on how to fix the error. */
  help?: string;
  /** Source location of the error, if available. */
  span?: MdsErrorSpan;
}

/** Discriminant for the active compiler backend. */
export type BackendType = 'native' | 'wasm';

/** Options for explicit WASM backend initialization. */
export interface InitOptions {
  /**
   * Override the WASM module source:
   * - `string` / `URL` — fetched from the network
   * - `Response` — pre-fetched `fetch()` response
   * - `BufferSource` — pre-loaded bytes (e.g. from a bundler asset)
   */
  wasmUrl?: string | URL | Response | BufferSource | undefined;
}

/**
 * Browser-safe backend interface — compile/check/lint/lintVirtual/getBackend.
 * Does not include file operations (which require node:fs).
 *
 * All string-surface methods accept `basePath` via their options type
 * (`CompileOptions` / `CheckOptions` / `LintOptions`). The WASM implementation's
 * runtime contract for `basePath`: a non-null value throws `mds::invalid_options`
 * instead of silently ignoring it.
 */
export interface MdsBaseBackend {
  compile(source: string, options?: CompileOptions): CompileResult;
  /**
   * Compile with the round driver: with `network`, send the requests of the URL data
   * entries and compile again until the result is done. With no `network`, the result
   * of `compile`. An option error throws before the Promise is returned.
   */
  compileAsync(source: string, options?: CompileAsyncOptions): Promise<CompileResult>;
  /**
   * One step compile with the fetch state `state` (the start state when `undefined`).
   * Each error throws.
   */
  compileStep(source: string, options: CompileStepOptions, state?: FetchStateJson): StepResult;
  /**
   * Check the network option of a loop driver (no run key). Throws
   * `mds::invalid_options` on a bad option.
   */
  checkNetwork(network: unknown): void;
  check(source: string, options?: CheckOptions): CheckResult;
  /**
   * Lint an MDS source string.
   * Runs the check gate first; returns a LintResult with per-rule findings.
   */
  lint(source: string, options?: LintOptions): LintResult;
  /**
   * Lint a multi-module virtual filesystem.
   * Caller provides the full module map and entry key.
   */
  lintVirtual(modules: Record<string, string>, entry: string, options?: LintFileOptions): LintResult;
  getBackend(): BackendType;
}

/**
 * Full backend interface for Node.js environments.
 * Extends MdsBaseBackend with file-based compile/check/lint operations.
 */
export interface MdsNodeBackend extends MdsBaseBackend {
  compileFile(path: string, options?: CompileFileOptions): Promise<CompileResult>;
  /**
   * Validate an MDS file without rendering. Only `vars` is forwarded;
   * source-map options and `basePath` are not applicable to file-path operations
   * (the base directory is derived from the file path).
   */
  checkFile(path: string, options?: CheckFileOptions): Promise<CheckResult>;
  /** Lint an MDS file, resolving @import directives relative to the file. */
  lintFile(path: string, options?: LintFileOptions): Promise<LintResult>;
}

/**
 * Type guard that identifies errors thrown by the MDS compiler.
 * Returns `true` when `err` is an `Error` with a string `code` property
 * starting with `'mds::'`.
 */
export function isMdsError(err: unknown): err is MdsError {
  return (
    err instanceof Error &&
    typeof (err as MdsError).code === 'string' &&
    (err as MdsError).code.startsWith('mds::')
  );
}
