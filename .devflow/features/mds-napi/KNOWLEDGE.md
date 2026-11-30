---
feature: mds-napi
name: MDS Native Node.js Bindings (mds-napi)
description: "Use when changing mds-napi exports, the step API (compileStep, send, NetRequest), option parsing, error codes or wire format. Keywords: napi-rs, compileStep, send, NetRequest, netLimits, allowMethods, invalid_options."
category: component-patterns
directories: ["crates/mds-napi/"]
referencedFiles:
  - crates/mds-napi/src/lib.rs
  - crates/mds-napi/src/net.rs
  - crates/mds-napi/src/pool.rs
  - crates/mds-napi/Cargo.toml
  - crates/mds-napi/README.md
  - crates/mds-napi/__test__/index.spec.mjs
  - crates/mds-napi/__test__/net.spec.mjs
  - crates/mds-napi/__test__/fixtures/step-core.json
  - crates/mds-napi/__test__/fixtures/messages.mds
  - crates/mds-napi/__test__/fixtures/mixed.mds
  - scripts/musl-load-probe.cjs
created: 2026-06-26
updated: 2026-11-30
---

# MDS Native Node.js Bindings (mds-napi)

## Rules

- **KB-AP-1** Do not build the compile or lint wire object by hand with `serde_json::json!()`: call the core `to_canonical_json`, or the shape drifts from the WASM binding.
- **KB-AP-2** Do not parse a `rules` severity locally (put it in quotes and parse it as JSON, or match the words by hand): call `mds::parse_rule_severities`, or escapes decode before the check.
- **KB-AP-3** Do not expose `compileMessages` or `compileMessagesFile` again: they are deleted, and the `AC-API-05` tests fail.
- **KB-AP-4** Do not return `Object<'env>` from a `#[napi]` function for a dynamic object: return `serde_json::Value`.
- **KB-AP-5** Do not unwrap a `send` item with `ClassInstance::<NetRequest>::from_napi_value` before `NetRequest::instance_of`: the unwrap alone accepts a wrapped object of another class.
- **KB-AP-6** Do not add, remove or rename an addon export without a change to `EXPECTED_EXPORTS` in `scripts/musl-load-probe.cjs`: the Alpine release job stops; the `Alpine load probe` test pins it.
- **KB-AP-7** Do not raise the workspace `napi` feature past `napi4` (for example to `napi8` for the type-tag check): `napi6` and up read a BigInt as a BigInt, the option walk stops its refusal, and napi and WASM differ.
- **KB-AP-8** Do not test a local build made with `napi build --platform`: the test harness loads the base `mds-napi.node` and runs a stale binary.
- **KB-AP-9** Do not put the converter text in the error of a step input (`network`, `state`): `step_json` gives fixed text, because the converter text can show an option value.
- **KB-INV-1** Each `#[napi]` export runs its core call inside `run_catching`; the workspace panic strategy stays `unwind`, and the `debug-panics` feature never ships.
- **KB-INV-2** The sync exports take no `network` key, so a URL data entry fails with `mds::network_denied`; only `compileStep` and `compileFileStep` take `network`.
- **KB-INV-3** The step exports need `network` with its `runKey`; `send` and `checkNetwork` read the sender option, which refuses `runKey` (`mds::RunKeyRule::Refused`).
- **KB-INV-4** The step key lists are the sync key lists in the same order, then `network`: the Rust test `the_step_key_lists_are_the_sync_lists_then_network` pins it.
- **KB-INV-5** `send` checks all its arguments before it queues a round; the round runs on `SEND_POOL`, never on a libuv thread, and each job settles exactly once.
- **KB-INV-6** The addon step output is the core output: `fixtures/step-core.json` is pinned by the Rust test `the_step_fixture_is_the_core_output`, and `net.spec.mjs` compares the addon with it.
- **KB-INV-7** A host reads the network limits from `netLimits`, which copies the core constants; the addon and its hosts keep no copy of a limit.
- **KB-INV-8** `compileFile`, `checkFile` and `lintFile` name a path that is not `.mds` as the caller typed it (test `F-CF8`).
- **KB-INV-9** The napi `send` sender option narrows only the allow list and the method grant: `allowImports` is decided at the compile step, and `send` does not repeat that check.
- **KB-INV-10** The real send bound is rounds at one time times requests in flight for each round, not the worker count alone: the test `eight rounds hold 64 connections and the ninth waits` pins it.
- **KB-AP-10** Do not add a `netLimits` key without, in the same change, `DRIVER_LIMIT_KEYS` in `packages/mds/src/backend/contract.ts`, the fixture `limits`, the Rust `core_outputs` and the `netLimits` key test: the `packages/mds` parity tests fail.
- **KB-AP-11** Do not show the `NetRequest.body` bytes to a sink other than the sender: the getter is not enumerable and `toJSON` keeps the template form; test `TP-142` pins it.
- **KB-INV-11** napi `send` keeps no session record of effect requests: it calls `mds_fetch::send_round`, not `mds_fetch::Driver`. The JS driver keeps the record.
- **KB-INV-12** `send` gives `method-refused` to a request whose method its own `allowMethods` does not hold, before the name lookup, and opens no connection (test `TP-133`).
- **KB-INV-13** `send` sets an own, non-enumerable `mayHaveSent` (`boolean[]`, in `requests` order) on its result array and on a rejected `Error`: `false` means no HTTP write started (a deadline that passed, a local refusal, a pool refusal before dispatch), `true` means the request can have reached the server. The JS driver records an effect outcome only for `true`, and reads an absent value as `true`. A sync argument error has no `mayHaveSent`.

## Overview

`crates/mds-napi/` is the native Node.js addon built with napi-rs. `src/lib.rs` exports the sync functions `compile`, `compileFile`, `check`, `checkFile`, `lint`, `lintFile` and `lintVirtual`. `src/net.rs` exports the step API of URL data entries: `compileStep`, `compileFileStep`, `send`, `checkNetwork`, `netLimits` and the class `NetRequest`. `src/pool.rs` is the sender thread pool of `send` (not exported). The full export list is pinned by the `Alpine load probe` test in `__test__/index.spec.mjs` (see KB-AP-6). All compilation, lint and fetch-state logic lives in `mds-core`, and the sender is `mds-fetch`; the napi layer handles FFI marshaling, options parsing, resource-limit enforcement and structured error throwing. The module rustdoc at the top of `src/lib.rs` now lists all sync exports and points to the `net` module.

`compile`/`compileFile` and `lint`/`lintFile`/`lintVirtual` all build their return value by calling **`.to_canonical_json()`** on the core result type (`mds::CompileResult` / `mds::LintResult`) rather than constructing the JSON by hand. This is the single authoritative wire-format implementation shared byte-for-byte with the WASM binding (AC-API-13). `build_canonical_result` is now a thin one-line wrapper around `CompileResult::to_canonical_json()` — the wire shape itself (field names, absent-vs-null policy) is defined in `mds-core`, not in this crate. Lint results additionally run through `mds::attach_lint_warnings` to splice in the binding-only `lint_warnings` field. For the lint JSON shape and rule/severity/fix-edit semantics in depth, see the **mds-lint** feature knowledge — this file covers only the napi-specific FFI plumbing around it.

## Core Responsibilities

- Expose `compile`, `compileFile`, `check`, `checkFile`, `lint`, `lintFile`, `lintVirtual` to Node.js as native functions
- Expose the step API (`compileStep`, `compileFileStep`, `send`, `checkNetwork`, `netLimits`, class `NetRequest`): convert the JS values, call the core step functions, wrap each request of a need step in a `NetRequest`, and run `send` rounds on the addon pool with `mds-fetch`
- Delegate wire-format construction to `mds::CompileResult::to_canonical_json` / `mds::LintResult::to_canonical_json` — never build the JSON object by hand at this layer
- Marshal Rust errors into JS errors with `.code`, `.help`, `.span` properties
- Enforce the 10 MiB source size limit before mds-core, plus `lintVirtual`'s 257-entry module-map bound and aggregate-size cap
- Validate and parse the optional `opts` object per export (`basePath`, `vars` for `compile`/`check`; `vars` only for the `*File` variants; `vars` + `rules` for the lint exports)
- Parse every `rules` severity value through mds-core's shared `parse_rule_severities`/`Severity::from_str` — never re-implement severity parsing locally
- Does NOT implement any compilation or lint logic itself

## Standard Structure

### Exported napi functions

```rust
// Returns serde_json::Value (discriminated union)
#[napi] pub fn compile(env: Env, source: String, opts: Option<Object>) -> napi::Result<serde_json::Value>
#[napi(js_name = "compileFile")] pub fn compile_file(env: Env, path: String, opts: Option<Object>) -> napi::Result<serde_json::Value>

// Returns CheckResult { warnings: Vec<String> }
#[napi] pub fn check(env: Env, source: String, opts: Option<Object>) -> napi::Result<CheckResult>
#[napi(js_name = "checkFile")] pub fn check_file(env: Env, path: String, opts: Option<Object>) -> napi::Result<CheckResult>

// Returns serde_json::Value (canonical lint JSON, mds-lint feature covers the shape)
#[napi] pub fn lint(env: Env, source: String, opts: Option<Object>) -> napi::Result<serde_json::Value>
#[napi(js_name = "lintFile")] pub fn lint_file(env: Env, path: String, opts: Option<Object>) -> napi::Result<serde_json::Value>
#[napi(js_name = "lintVirtual")] pub fn lint_virtual(env: Env, modules: serde_json::Value, entry: String, opts: Option<Object>) -> napi::Result<serde_json::Value>

// src/net.rs — the step API. StepValue = Either<serde_json::Value (done form), NeedStep>
#[napi(js_name = "compileStep")] pub fn compile_step(env: Env, source: String, opts: Option<Object>, state: Unknown) -> napi::Result<StepValue>
#[napi(js_name = "compileFileStep")] pub fn compile_file_step(env: Env, path: String, opts: Option<Object>, state: Unknown) -> napi::Result<StepValue>
#[napi(js_name = "checkNetwork")] pub fn check_network(env: Env, network: Unknown) -> napi::Result<Null>
#[napi(ts_args_type = "...", ts_return_type = "Promise<...>")] pub fn send(env: Env, requests: Unknown, network: Unknown, state: Unknown, deadline_ms: f64) -> napi::Result<sys::napi_value>
#[napi(js_name = "netLimits")] pub fn net_limits() -> NetLimits
```

### Step API and the sender pool (`src/net.rs`, `src/pool.rs`)

The core is the one parser and writer of each step JSON form: the network option (`mds::NetworkOptions::from_json` with `mds::NetworkKeys::JS`), the fetch state (`mds::FetchState::from_json` / `to_json`) and the step form (`mds::Step::to_canonical_json`). The addon does not build these forms.

- **Step loop.** A host calls `compileStep(source, { ...compile keys, network }, { responses: {} })`. The result is `{ kind: "done", result }` (the `compile` result shape) or a `NeedStep` `{ kind: "need", requests, bodyBytesLeft }`. The host sends each request (with `send`, or itself), adds each response under its request ID, and calls again with the same options until the step is `done`. Each call derives the requests again from the source and runs each check again.
- **`step_value`** takes the canonical JSON of a need step and the core `mds::Request` list, and zips them in order into `NetRequest` objects. A length or shape mismatch is `MdsError::Internal`.
- **Grants.** `step_context` reads `network` with `mds::RunKeyRule::Required`; `sender_policy` (used by `send` and `checkNetwork`) reads it with `mds::RunKeyRule::Refused`. No `opts`, an absent `network`, or `network: undefined | null` on a step export throws `mds::invalid_options` with `NO_NETWORK`. The keys of the step `network` option, in the order of the core, are `allow`, `allowImports`, `secrets`, `runKey`, `allowMethods`, `repeatedBuild`, `allowRepeatedMethods`, `strictOrigins`; the sender option has the same keys with no `runKey`. The consts `STEP_KEYS` and `SENDER_KEYS` of `net.spec.mjs` pin both lists in the unknown-key message.
- **Effect methods.** A request method is `GET`, `HEAD`, or an effect method (`POST`, `PUT`, `PATCH`, `DELETE`, `OPTIONS`). The step needs an effect method only when `allowMethods` holds it; else it throws `mds::network_denied` (`method: ...`). The core parses the grant and gives the same error text on `compileStep`, `checkNetwork` and `send` (test `TP-131`). With `repeatedBuild`, an effect method also needs `allowRepeatedMethods`, else `mds::network_denied` (`repeated-build: ...`). The addon does not parse these keys.
- **Option order.** The step exports check the source size, the unknown keys (`COMPILE_STEP_KEYS` / `COMPILE_FILE_STEP_KEYS`), `basePath` (`compileStep` only), `vars`, the source-map options, `network`, then `state`. Each option error throws before the compile starts or the file is read (test `AC-42`).
- **`NetRequest`** is the first `#[napi]` class of the addon; the other structs (`CheckResult`, `NeedStep`, `NetLimits`) are `#[napi(object)]`. It holds the core request and its need form. The getters `id`, `method`, `template` and `origin` and `toJSON()` give the template form. The getters `url`, `headers` and `body` are `enumerable = false` and are for a host that sends the request itself. `body` (`src/net.rs:117`) gives a new `Buffer` copy of `mds::Request::body` at each read, or `null` for a request with no body; only an effect method can have a body. Each getter is on the prototype, so the object has no own property. It has no constructor, so JS code can not make one (test `AC-33`).
- **`send`** checks `requests`, the sender option, the state and `deadlineMs`, and throws at once on an error. It then builds an `mds_fetch::Fetcher`, makes a Promise with `env.create_deferred` (the reason for the `napi4` feature) and submits one `pool::Job` to `SEND_POOL`. A pool thread runs `mds_fetch::send_round` (`round`, `src/net.rs:469`); the settle closure resolves the deferred on the JS thread with the new fetch state JSON. The sender checks its own allow list and its own method grant before the name lookup: a refused origin gets the failure `origin-refused`, a refused method gets `method-refused`, and neither opens a connection (KB-INV-12). A request is sent once, with its body.
- **No effect record in the addon.** `send` calls `mds_fetch::send_round` directly, not `mds_fetch::Driver` (the Python binding uses `Driver`), so it keeps no record of the effect requests that it sent and takes no share of the record bytes (KB-INV-11). The JS driver of `@mdscript/mds` keeps the record of a repeated build and reads its bounds from `netLimits`. A record bound counts only at the stage where it runs: the JS record checks its byte bound after the round, not for each send.
- **Pool.** `SendPool` starts worker threads on demand, up to `mds::MAX_PARALLEL_SENDS`, with a queue bound of `MAX_QUEUED_SENDS`. The real send bound is wider than the worker count: each round sends up to `MAX_PARALLEL_SENDS` requests at one time, so up to 8 rounds run at once per process, with up to 8 pool workers, 64 send threads and 64 connections, and 256 more rounds can wait (test `eight rounds hold 64 connections and the ninth waits`). The bound does not cap all process threads or the name lookup threads. A full queue settles the job with `mds::resource_limit` and sends nothing; a round panic or a thread that can not start settles with `mds::internal`. A job that starts past its deadline answers each request with `TransportFailure::Timeout` and opens no connection. A worker ends when the queue is empty, and gives its place to a new thread after `ROUNDS_PER_WORKER` rounds. A replacement worker drains the jobs that wait after a panic (`a_replacement_drains_jobs_after_a_panic`, `a_worker_is_replaced_after_256_rounds` in `pool.rs`).
- **The sender option narrows only the allow list and the method grant.** `send` and `checkNetwork` read the sender option, so `allowImports` is decided at the compile step (`compileStep`, `compileFileStep`), not at `send`: a request carries no mark of an import (KB-INV-9; test `send does not repeat the compile step import check`).
- **Errors of a Promise.** `create_mds_error` (in `lib.rs`) makes the JS Error of a serialized `MdsError` (`.code`, message, `.help`, `.span`) and does not throw it. `throw_mds_error` throws that object; `rejection` in `net.rs` turns it into the rejection of the `send` Promise, so a rejected round has the same error shape as a thrown core error.
- **`netLimits`** (`src/net.rs:608`) returns `{ requestTimeoutMs, compileDeadlineMs, maxParallelSends, maxRequestsPerCompile, maxResponseBytes, maxRequestBodyBytes, maxEffectSendsPerSession, maxEffectRecordBytes }` from the core constants of the same names (`mds::MAX_REQUEST_BODY_BYTES` and so on). The last two bound the effect record of a host driver. These keys are the `DRIVER_LIMIT_KEYS` of `packages/mds/src/backend/contract.ts`, in the same order; the WASM `netLimits` gives them plus the caps of the JS sender (KB-AP-10).

### The NetRequest unwrap in `send`

`send` takes `requests` as `Unknown`, not as `Vec<&NetRequest>`, so that each bad item throws `mds::invalid_options` with the fixed text `NOT_REQUESTS`. The order of the two checks in `sent_requests` is the important part:

```rust
// The prototype chain check comes first. It refuses a plain object, an object made
// with Object.create(NetRequest.prototype), and a wrapped object of another class.
if !NetRequest::instance_of(env, &item)? {
    return Err(throw_options_error(env, NOT_REQUESTS));
}
// Only then the unwrap. Alone, it reads the native value of any wrapped object.
let request =
    unsafe { ClassInstance::<NetRequest>::from_napi_value(env.raw(), item.raw()) }
        .map_err(|_| throw_options_error(env, NOT_REQUESTS))?;
requests.push(request.request.clone());
```

Takeaways:
- Keep `instance_of` before `from_napi_value` for each new export that takes a `NetRequest` from JS.
- A request whose prototype was changed to `Object.prototype` also fails (it is no longer an instance). The test `send refuses each argument that is not from a step, and sends nothing` in `net.spec.mjs` has each refused case, and a control request that connects.
- The array length is checked against `MAX_SEND_REQUESTS` (`mds::MAX_REQUESTS_PER_COMPILE`) before any item is read; a longer list throws `mds::resource_limit`.

### build_canonical_result — a thin delegate, not the wire-format authority

```rust
/// Delegates to `mds::CompileResult::to_canonical_json`, which is the single
/// authoritative implementation shared with the WASM binding (AC-API-13: both
/// bindings must produce byte-identical wire output).
fn build_canonical_result(result: mds::CompileResult) -> serde_json::Value {
    result.to_canonical_json()
}
```

Key design decisions:
- `serde_json::Value` implements `ToNapiValue` in napi-rs 3.x via the `serde-json` feature (`napi = { features = ["napi4", "serde-json"] }` at the workspace level). This is the correct owned return type for dynamic objects — it avoids `Object<'env>` lifetime issues.
- The wire shape (field names, which field is absent per variant) lives entirely in `mds-core`'s `to_canonical_json`. Do **not** reintroduce a local `serde_json::json!()` construction here — that was the pre-refactor design and is no longer how this crate builds results.
- The lint exports additionally call `mds::attach_lint_warnings(json.as_object_mut().expect(...), lint_warnings)` after `to_canonical_json()` to splice in the napi-only `lint_warnings: string[]` field when `opts.rules` named an unknown rule.

### Wire shapes

Markdown:
```json
{ "kind": "markdown", "output": "<string>", "warnings": [], "dependencies": [] }
```

Messages:
```json
{ "kind": "messages", "messages": [{"role":"...","content":"..."}], "warnings": [], "dependencies": [] }
```

Check result (unchanged):
```json
{ "warnings": [] }
```

Lint result (see the **mds-lint** feature knowledge for the full diagnostic/fix-edit shape):
```json
{ "version": 1, "files": [{"file": "...", "diagnostics": [...]}], "truncated": false, "lint_warnings": ["..."] }
```
`lint_warnings` is present only when `opts.rules` named an unknown rule; an unknown *severity* value still throws `mds::invalid_options` rather than warning.

### Deleted exports

These must not be re-exposed:
- `compileMessages(source, opts)` — deleted
- `compileMessagesFile(path, opts)` — deleted
- `CompileMessagesResult` struct — deleted

The napi test spec has `AC-API-05` tests that assert `typeof addon.compileMessages === 'undefined'` and same for `compileMessagesFile`.

### Rules/severity parsing — one parser shared by all three bindings (#175, #418)

`extract_rules_direct` no longer parses each severity string itself. It deserializes the `rules` sub-object, then calls the shared core helper:

```rust
// mds-core parses every severity and words the error, the rule name and
// the value escaped, as it does for WASM and Python (#418).
let rules = mds::parse_rule_severities(rules_map, "options.rules")
    .map_err(|message| throw_options_error(env, &message))?;
```

- `mds::parse_rule_severities(rules, field)` reads every value through `Severity`'s `FromStr` impl and builds both possible error messages once, with the rule name and the offending value WIRE-escaped (control chars, DEL, bidi/format hazards escaped; TAB left raw). `field` is the caller's own label (`"options.rules"` on napi/WASM, `"rules"` on Python, `"lint.rules"` on the CLI's `mds.json` reader) and appears verbatim in the message.
- `Severity::from_str` is a **direct four-arm match** — exactly `off`, `info`, `warn`, `error` — with no case folding, no trimming, and critically **no escape decoding**. Before this change, napi and WASM validated a severity by wrapping it in quotes and parsing it as a JSON string, which decoded any embedded escape sequence *first* — so a value that spelled one of the four words using an escaped-unicode form for one of its letters was silently accepted as if it were the plain spelling. That decode-then-validate path is gone; only the four exact plain-ASCII spellings parse on any binding now. A value that used to sneak through that way is now `mds::invalid_options` (`unknown severity`), matching what Python already enforced.
- The unknown-severity and wrong-type messages are now **worded identically** across napi, WASM, and Python (a deliberate convergence decision made during the v0.5.0 Wave 1.5 review — previously each binding had slightly different wording, e.g. napi/WASM said `valid values are "off", "info", "warn", "error"` where the shared wording now says `expected "off", "info", "warn", or "error"`).
- `format_unknown_keys_error` (used by `reject_unknown_napi_keys`) is likewise a shared mds-core helper: an unknown option key name is now WIRE-escaped in the thrown message on every binding, not shown raw.

### Error codes

Errors thrown at the napi boundary carry a `.code` property:

| Code | Source |
|------|--------|
| `mds::*` (e.g. `mds::syntax`, `mds::mixed_content`, `mds::not_mds`) | from `mds-core` via `throw_mds_error` |
| `mds::internal` | napi-only; unexpected panic caught by `run_catching` |
| `mds::invalid_options` | napi-only; malformed options object, bad `rules`/`vars`/`modules` shape, unknown option/rule key; also a missing or bad `network`, a bad `state`, a `send` item that is not a `NetRequest`, a bad `deadlineMs` |
| `mds::resource_limit` | napi-only; source string, a `lintVirtual` module, or the whole `modules` map exceeds its size/count cap; also too many requests in one `send`, or a full send queue (the Promise rejects) |
| `mds::network_denied`, `mds::network`, ... | from `mds-core` / `mds-fetch`: a URL entry in a sync export, a refused origin or method (also the failure `origin-refused` or `method-refused` in a planted state), an effect method of a repeated build with no `allowRepeatedMethods`, a transport failure. A `send` round error rejects the Promise with the same Error shape (`create_mds_error`) |

The `throw_mds_error` path serializes `MdsError` and attaches `.help` and `.span` properties using raw N-API calls (`raw_create_error`, `raw_set_string_prop`).

### Panic safety

All `#[napi]` functions wrap their `mds-core` call in `run_catching` + `catch_unwind`. The workspace panic strategy must remain `unwind` (see `CLAUDE.md` gotchas). The `debug-panics` Cargo feature gates leak of panic details — it must never ship enabled.

## Dependency Patterns

The napi features are set at the **workspace** level (`napi = { version = "...", default-features = false, features = ["napi4", "serde-json"] }` in the root `Cargo.toml`), not in `crates/mds-napi/Cargo.toml`. `serde-json` gives `serde_json::Value: ToNapiValue`. `napi4` (it includes `napi3`) gives `Env::create_deferred`, so a pool thread can settle the `send` Promise. Keep the level at `napi4` (KB-AP-7). `crates/mds-napi/Cargo.toml` pulls in `napi`, `napi-derive` and `serde_json` via `workspace = true`, `mds-core` (as `mds`) and `mds-fetch` (the shared sender and round driver: `Fetcher`, `send_round`, `add_group`) by path.

Options parsing uses direct napi property access (`obj.get_named_property_unchecked`) rather than bulk deserialization to give precise error messages for each invalid field. `reject_unknown_napi_keys` enumerates all keys and reports all unknown ones at once, via the shared `format_unknown_keys_error`.

## Error Handling

`check` / `checkFile` run full intrinsic dispatch via `mds-core`. They return `mds::mixed_content` for templates with orphan content alongside `@message` blocks.

`compile` / `compileFile` accept `vars` with special characters; these round-trip byte-identical through FFI in both messages and markdown modes (K-VARS-1 test).

KB-INV-8: `compileFile`/`checkFile`/`lintFile` name a not-`.mds` entry (`mds::not_mds`) by the path **as the caller typed it**, never by its resolved canonical absolute path (#417) — regression test id is `F-CF8` in `index.spec.mjs` (renamed from `CF-NOTMDS` during the v0.5.0 Wave 1.5 review for consistency with the sibling wrapper/Python test ids `U-CF10` / `test_e3_not_mds_names_typed_path`).

## Anti-Patterns

- **KB-AP-4 — Returning `Object<'env>` from `#[napi]` for dynamic objects** — use `serde_json::Value` instead; `Object<'env>` has lifetime issues that prevent returning the constructed object
- **KB-AP-1 — Constructing the compile/check/lint wire object by hand with `serde_json::json!()`** — the canonical shape lives in `mds::CompileResult::to_canonical_json`/`mds::LintResult::to_canonical_json`; call that, don't reimplement it here (it would drift from the WASM binding, which shares the same core method). The same holds for the step forms: the core writes the need, done and fetch state JSON.
- **KB-AP-2 — Re-parsing a `rules` severity value locally** (quoting it and running it through a JSON-string parser, or hand-matching the four spellings) — always call `mds::parse_rule_severities`. When caller text is put in quotes and parsed as JSON, the parser decodes the value before it is validated; that is how the pre-#418 escape-decoding bug was introduced
- **KB-AP-3 — Exposing `compileMessages` or `compileMessagesFile`** — deleted; assertions in test spec guard against re-adding them
- **Constructing `CheckResult` with a `dependencies` field** — `CheckResult` has only `warnings`; no deps are returned from check operations
- **KB-AP-5 — An unwrap with no class check.** `ClassInstance::<NetRequest>::from_napi_value` reads the native value of any wrapped object, so it alone accepts an object of another `#[napi]` class. `NetRequest::instance_of` reads the prototype chain and comes first (see "The NetRequest unwrap in `send`"). The `send` test of `net.spec.mjs` sends each refused value and checks that the listener gets no connection; its control is a step request that connects once. The test changes the item, not the product check, to show that the check can fail.
- **KB-AP-9 — Converter text in a step input error.** `step_json` replaces the error text of `option_json` with `invalid {field}: a value is not a JSON value`, because a `network` option holds the `secrets` values and the run key, and the converter text can show a value. A pending JS exception passes through unchanged. Each new step input reads through `step_json`, not through `conversion_error`.
- **KB-AP-10 — A `netLimits` key in one place only.** `packages/mds` reads the napi limits with `readNetLimits(addon.netLimits(), DRIVER_LIMIT_KEYS)` (`backend/native.ts`), and its tests (`backend-contract.spec.mjs`, `net-transport.spec.mjs`) compare the napi and WASM objects with `outputs.limits` of `fixtures/step-core.json`. One change adds the field to `NetLimits` and `net_limits`, the key to `DRIVER_LIMIT_KEYS`, the value to the fixture `limits`, the entry to the Rust `core_outputs` (which pins the fixture), and the name to the `netLimits gives the network limits of the core` test of `net.spec.mjs`, which pins the key order. Then rebuild the addon (KB-AP-8). A key in some of these places only makes a parity test fail.
- **KB-AP-11 — The body in a log or an error.** The body can hold a runtime variable value. `body` is a sender field like `url` and `headers`: not enumerable, not in `toJSON` (`TEMPLATE_FORM` stays `id`, `method`, `template`, `origin`), and not in the step JSON. Test `TP-142` puts a marker in the body through `vars`, checks that the JSON, `util.inspect` and error texts do not hold it with a boolean check, and, as the control, that the getter and the listener get it. A new field of `NetRequest` that holds request data follows the same rule. A test listener reads a body with `TextDecoder` and compares a `Buffer` with `Buffer.equals`.

## Gotchas

- The napi-generated `index.d.ts` is git-ignored; it is regenerated in CI from the `#[napi]` functions' rustdoc comments. If you need to inspect the current type shape or JSDoc wording (e.g. the `sources[0]` note on `compile`), check `crates/mds-napi/__test__/index.spec.mjs` assertions, the rustdoc comment on the export itself, or `packages/mds/src/types.ts` (which mirrors the intended shapes) — don't rely on a locally-generated `index.d.ts` staying in sync with a doc-comment edit until it's regenerated.
- **KB-AP-8 — Local rebuild trap: a stale `.node` file silently serves old behavior.** `npx napi build --platform` writes a *platform-suffixed* addon (`mds-napi.<triple>.node`); the node `--test` harness `require()`s the base `mds-napi.node` by name and will silently keep exercising a stale binary if you build with `--platform`. Rebuild with `npm run build:native -w @mdscript/mds-napi` (`napi build --release --no-js`, no `--platform`) after any Rust change before trusting a local JS test run.
- `basePath` option is accepted by `compile`/`check` but rejected by `compileFile`/`checkFile`/`lintFile`/`lintVirtual` (base directory is derived from the file path, or is meaningless for virtual modules). The relevant `parse_*_opts` function explicitly checks for and rejects `basePath`.
- Empty `basePath` string is rejected (`throw_options_error`).
- `MAX_SOURCE_SIZE` mirrors `mds::MAX_FILE_SIZE` because string APIs bypass the file layer. `lintVirtual` also checks each module's size, `MAX_MODULES_AGGREGATE_SIZE` (10 MiB), and the binding-local `MAX_MODULE_COUNT` (257 entries). The map bound includes unused entries and permits the entry plus 256 other modules (#427). Data file keys (`mds::is_data_path`: `.json`, `.yaml`, `.yml`) are counted apart, against `mds::MAX_DATA_FILES` and the `mds::MAX_DATA_BYTES` text total (`modules exceeds maximum data file count of …`, `modules data aggregate size exceeds maximum of … bytes`); `lintVirtual` reads no data file. A map with 258 entries throws `mds::resource_limit`: `modules exceeds maximum module count of 257 (258 provided)`. WASM and Python apply the same map bound. This input bound is separate from the core graph limit, which counts distinct non-entry modules even before resolution completes.
- **A severity spelling that decodes to a valid word via an escaped-unicode letter is no longer accepted (#175, #418) — this is a breaking behavior change.** Only the exact plain-ASCII spellings `off`/`info`/`warn`/`error` parse; anything else, including a spelling that would have decoded to one of those words under the old JSON-string-quoting validation, is `mds::invalid_options` now.
- **Option conversion errors use `conversion_error` (#422).** All three `from_js_value` sites call it: property-name enumeration, `vars`, and `rules`. Returned failures throw `mds::invalid_options` with prefix `invalid options: `, `invalid options.vars: ` or `invalid options.rules: `, respectively. The helper wire-escapes converter details through `sanitize_control_chars_wire` and delegates to `throw_options_error`. A pending JS exception passes through unchanged, with no second throw. napi-rs typed-argument conversion remains outside this helper and can return uncoded errors.
- **KB-AP-6 — The Alpine probe export list.** The release load test on Alpine (`scripts/musl-load-probe.cjs`, step 6) compares `Object.keys(addon).sort().join(',')` with the one quoted string `EXPECTED_EXPORTS`. `Object.keys` sorts the upper-case class name `NetRequest` first. An export that the list does not name stops that release job, and the job runs only at release time. The test `Alpine load probe` > `its export list is the export list of the built addon` in `__test__/index.spec.mjs` reads the probe with a regex for `const EXPECTED_EXPORTS =` followed by one single-quoted string, and compares it with the built addon. Keep that declaration form, and change the list in the same change as the exports.
- **KB-AP-7 — The napi feature level.** `NetRequest::instance_of` (a prototype chain check) is the class check of `send`; the `napi8` type-tag check is not on. The level stays at `napi4` because `napi6` and up change the BigInt read: under `napi3`/`napi4`, napi-rs reads a BigInt as `ValueType::Unknown`, and `reject_unreadable_values` refuses that type with `typeof BigInt value could not be deserialized` before `from_js_value` (#479). At `napi6` and up a BigInt has its own type, so that arm no longer refuses it and the serde conversion reads it. The WASM binding refuses a BigInt with the same text, so the two bindings would then differ. The `#479` BigInt tests in `index.spec.mjs` cover the refusal.
- **Step exports with no options.** `compileStep(source)` and `compileStep(source, {})` throw `mds::invalid_options` with `options needs the key "network"`; they do not compile with no network. `network: null` and `network: undefined` throw the same error.
- **`send` throws or rejects.** An argument error (a bad item, too many requests, a `network` with `runKey`, a bad state, a negative or `NaN` `deadlineMs`) throws at once and sends nothing. A full queue, a state rule of the core (such as the body total) or a round panic rejects the Promise. The `AC-42` test sets its working directory to a temporary project and uses a relative missing entry: a valid option then gives `mds::file_not_found` with the message `file not found: absent.mds`, so the order check cannot pass by another error. `deadlineMs` is capped at `mds::COMPILE_DEADLINE`; a round that waits in the queue past its deadline gives `timeout` to each request.
- **KB-INV-12 — A new failure kind of the core.** The Rust test table `FAILURES` in `src/net.rs` (row `method-refused` at `src/net.rs:646`) has one row for each `mds::TransportFailure`; `core_outputs` builds `outputs.refusals` of `fixtures/step-core.json` from it, with the code, help and message of each planted failure. A new kind of the core needs a row, the fixture entry, and the new kind list in the `TP-90` message of `net.spec.mjs`, which follows the core text.
- **`index.d.ts` of the class.** `NetRequest.headers`, `NetRequest.body` (`Buffer | null`), `toJSON` and `send` set their TypeScript types with `ts_return_type` / `ts_args_type`, because their Rust types (`serde_json::Value`, `Unknown`, `sys::napi_value`) give no useful type. Change the attribute when the shape changes.

## Key Files

- `crates/mds-napi/src/lib.rs` — the sync `#[napi]` exports, `build_canonical_result`, error helpers (`throw_mds_error`, `create_mds_error`, `throw_options_error`, `throw_resource_limit`), option readers shared with `net.rs`, `COMPILE_KEYS`/`COMPILE_FILE_KEYS`, `option_json`/`reject_unreadable_values`, the `extract_rules_direct`/`parse_rule_severities` call site
- `crates/mds-napi/src/net.rs` — the step API: `compileStep`, `compileFileStep`, `NetRequest` (with the `body` getter), `send`, `checkNetwork`, `netLimits`; Rust tests of the key lists, the `FAILURES` table and the step fixture
- `crates/mds-napi/src/pool.rs` — `SendPool`, `Job`, `MAX_QUEUED_SENDS`, the worker start and retire logic, and its Rust tests
- `crates/mds-napi/Cargo.toml` — the `mds-core` and `mds-fetch` path dependencies; the napi features are set at the workspace level, not here
- `crates/mds-napi/__test__/index.spec.mjs` — intrinsic output shape (K-MD-*, K-MSG-*, K-MIXED-*, K-VARS-*); deleted-export assertions; `F-CF8` (typed not-MDS path); `L-N-RULES-ESC` (rules-error escapes); conversion-error, BigInt and 257/258-entry map controls; the `Alpine load probe` export list test
- `crates/mds-napi/__test__/net.spec.mjs` — the step API tests, each against a listener on `127.0.0.1` in the test process (run first by `npm test`)
- `crates/mds-napi/__test__/fixtures/step-core.json` — the core output for fixed step inputs (with `outputs.limits` and `outputs.refusals`), shared by the Rust fixture test, `net.spec.mjs` and the `packages/mds` limit tests
- `packages/mds/src/backend/contract.ts` — `DRIVER_LIMIT_KEYS`, the key list of the napi `netLimits` (KB-AP-10)
- `scripts/musl-load-probe.cjs` — the Alpine load probe and its `EXPECTED_EXPORTS` list

## Related

- Feature: mds-compiler — `mds::CompileResult`, `mds::CompiledOutput`, `mds::compile_with_deps`, `to_canonical_json`, `parse_rule_severities`, `Severity`/`FromStr`, the step functions (`compile_step_str`, `compile_step_native_fs`), `FetchState`, `NetworkOptions` and `mds-fetch` are the core inputs this crate delegates to
- Feature: mds-lint — the full lint JSON wire shape, rule/severity/fix-edit semantics, and `attach_lint_warnings`; this file covers only the napi FFI plumbing around `lint`/`lintFile`/`lintVirtual`
- Feature: mds-js — the JS package that re-exports these shapes as TypeScript types and drives the step loop (`compileAsync`, `compileStep`) and keeps the effect record of a repeated build (`NetSession`, `createNetSession`); `MarkdownResult`/`MessagesResult`/`LintResult` unions match the wire format exactly
- Feature: bundler-plugins — also consumes `compileFile` return shape via `MdsApi` interface
- Feature: release-pipeline — the Alpine load test that runs `scripts/musl-load-probe.cjs`
- Lessons that shape this crate: escape a value when the message is built, not by a later pass on the rendered text (as `parse_rule_severities` and `format_unknown_keys_error` do); and a fix to one surface (such as a rules-error escape) must be checked on each sibling surface (napi, WASM, Python) that writes the same value
