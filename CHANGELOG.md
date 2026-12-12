# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.12.0] — 2026-12-13

### Added

- [MDS line comments](spec.md#comments) (#551). Start a body line with `@#` at column 0 outside code fences.
  MDS omits that line from compiled Markdown and message JSON. Embedded sources can still contain it.
  `mds fmt` keeps comments and applies its whitespace rules. `mds lint --fix` withholds edits that touch comments.
- **Compatibility:** A column-0 `@#` at a body-token boundary outside fences was a syntax error. It is now a comment.
  A comment before frontmatter still gives an error in an MDS source. A marker inside a quoted interpolation argument stays literal.
  At a line start in body text or `+mds` fence content, an [invisible prefix](spec.md#comments) before `@#` now gives `mds::syntax`.
  That form was valid text or code before. Plain fences and all other syntax stay the same.
  The prefix contains only spaces, tabs, and characters from the following set.
  It must contain at least one character from the set:
  - Whitespace other than space, tab and LF.
  - C0 controls other than tab and LF, DEL, and C1 controls.
  - Code points with the Unicode 17.0.0 `Default_Ignorable_Code_Point` property.
- Import individual [OKF pages](spec.md#okf-page-imports) with `@import "./rule.md" as rule` (#567, part 1).
  Use their metadata and literal body in a prompt. Watch rebuilds importers after a page or bundle index changes.
  Compile results and build manifests list the pages that the compile reads. Lock checks compare page records.
- Bind sorted [OKF page collections](spec.md#okf-page-collections) with `pages:` and optional `root:` in `data:` (#567, part 2).
  Use `mds check --pages` to inspect collections. CLI watch tracks new pages and subdirectories.
  Build and watch refuse page output paths inside collections they read.
  The `@mdscript/mds` file API needs the native backend. The raw WASM binding accepts page files in `options.modules`.

### Changed

- **BREAKING:** A compile that binds a page, data file or URL value cannot produce a root Markdown MDS module.
  This rule also applies to a literal module header. Pass the values as runtime variables instead.
- **BREAKING (CLI): `mds build <dir>` and directory watch batches stop before any output write or removal if a static import graph check fails.**
  One syntax error, missing import, unreadable or oversized source, or refused file name is enough.
  The build reports `0 built, N failed` and keeps the exit code for the errors it finds.
  Correct the reported errors and run the build again. Directory watch keeps the last outputs and retries after the next change.
  `mds build --locked` keeps its read-only path.
  See the [directory build and watch read checks](spec.md#directory-build-and-watch-read-checks).
- **BREAKING (CLI): directory builds and watch batches refuse output paths that match a page or `index.md` path they read.**
  The refusal also applies to an `index.md` path that MDS checked but did not find.
  The run reports `mds::io` and writes no outputs. Use `--out-dir` to choose a separate output directory.
- **BREAKING (CLI): a directory build of multiple variants refuses to replace a module the run reads.**
  It reports `mds::io` and writes no outputs. Build the variants separately.
- **BREAKING (CLI): a directory build or watch batch refuses a generated module if its consumer has a different project root.**
  The run reports `mds::io` before any output write.
  Use one project root for the generator and its consumer, or build the generator first.
  A new read of another source's unchecked module output also stops the run with `mds::io` before any write.
  If this happens, build the generator of that module first.
- **BREAKING (CLI): a `.md` import with a line marker that disagrees with YAML `type` fails with `mds::import`.**
  An import lookup fault other than absence now gives `mds::io` and still exits 2.
- **BREAKING (CLI): a module import of a `.md` file without `type: mds` gives `mds::import` (exit 1), not `mds::not_mds` (exit 2).**
  This also applies to `@export … from`, frontmatter `imports:`, and `@extends`.
  Use `@import "<path>" as <name>` to read the file as an OKF page.
  A page used as the entry still gives `mds::not_mds` (exit 2).

## [0.11.0] — 2026-12-11

### Added

- `mds build --variant <NAME>` selects a named set of variables from `mds.json`.
  Use `--all-variants` to build every variant and to record or check a variant manifest.
  See `repeatable_flags_build_each_selected_variant_below_the_cli_output_dir`,
  `all_variants_record_each_output_and_refresh_the_configured_manifest`, and
  `named_variants_refuse_manifest_and_lock_modes_before_any_compile` in
  [`cli_variants.rs`](crates/mds-cli/tests/cli_variants.rs).
- `mds diff <FILE> --variant <OLD> --variant <NEW>` compares compiled outputs without a build output write.
  It writes a unified diff to stdout and exits 4 on a difference. A match exits 0 with no patch.
  See `changed_outputs_print_a_labeled_diff_in_flag_order_without_writes` and
  `equal_outputs_exit_zero_without_a_patch` in [`cli_diff.rs`](crates/mds-cli/tests/cli_diff.rs).
- `mds diff <FILE> --rev <OLD> --rev <NEW>` compares compiled outputs from two Git revisions.
  It requires Git 2.45 or later and leaves the working tree and index as they are.
  See `revision_diff_reads_tree_sources_without_writes` in [`cli_diff_rev.rs`](crates/mds-cli/tests/cli_diff_rev.rs).

### Changed

- `compile_virtual_fs` now accepts `impl FileSystem + 'static`. Existing calls with `VirtualFs` still compile.

## [0.10.0] — 2026-12-11

### Added

- `mds build --manifest <PATH>` writes a JSON record of the build inputs and output
  hashes for file, stdin, and directory builds. Use the hashes to detect changes,
  not to prove origin. See the [build manifest specification](spec.md#712-build-manifest)
  and the `file_routes_record_exact_output_and_raw_entry_bytes`,
  `stdout_and_stdin_record_exact_bytes_and_stdin_data_reads`, and
  `directory_records_exact_artifacts_and_each_sources_inputs` tests in
  [`cli_manifest.rs`](crates/mds-cli/tests/cli_manifest.rs).
- `mds build --locked` checks a build and its outputs against the manifest without a file write.
  A difference gives exit 4. See `directory_lock_lists_each_kind_of_drift_and_keeps_stale_files`
  and `cached_lock_keeps_all_bytes_and_times` in [`cli_lock.rs`](crates/mds-cli/tests/cli_lock.rs).
- `mds build --tokens` reports an approximate count for each main output on stderr.
  See `quiet_stdout_prints_only_the_output_and_reports_utf8_bytes_on_stderr` and
  `directory_reports_once_per_main_output_and_counts_serialized_messages` in
  [`cli_tokens.rs`](crates/mds-cli/tests/cli_tokens.rs).
- For file and directory builds, `mds build` checks the token estimate for each main output
  against `build.token_budget`. `mds watch` writes outputs over the budget and prints one warning
  after each such write, unless `--quiet` is set.
  `mds build -` reads no project config, so it has no budget.
  If an estimate exceeds the budget, the build skips that output and its sidecar.
  The build writes no manifest. Other outputs in a directory build can succeed.
  The breach gives exit 5 unless a higher-ranked error applies. A lock difference outranks it.
  See `budget_breach_keeps_old_output_and_does_not_write_a_sidecar_or_manifest`,
  `directory_budget_breach_leaves_other_outputs_but_no_manifest`, and
  `locked_budget_breach_exits_five_unless_the_lock_differs` in
  [`cli_tokens.rs`](crates/mds-cli/tests/cli_tokens.rs).

### Fixed

- A build manifest accepts up to 60 nested array or object levels in a recorded value.
  The writer refuses a deeper value with exit 3. See `deepest_recorded_value_round_trips`
  and `writer_refuses_a_recorded_value_one_over_the_depth_limit` in
  [`lock.rs`](crates/mds-cli/src/build/lock.rs).

## [0.9.0] — 2026-12-01

### Added

- Optional disk cache for eligible HTTP responses in native `mds build` (#405). Use
  `--allow-net` with `--cache` and set a positive `cache` duration or `forever` on a URL
  entry. Use `--offline` to build without a send, or `--refresh` to skip older entries.
  Use `--cache-dir <DIR>` to select the entry folder. `mds cache clear` removes recognized
  entries. See spec §4.12 "Response cache".
- Effect methods in URL entries (#405). A request map can use `POST`, `PUT`, `PATCH`, `DELETE`
  and `OPTIONS`. Each of these effect methods needs the method grant: `mds build
  --allow-methods <methods>`, or `allowMethods` in the `network` option (Python
  `allow_methods`). `GET` and `HEAD` need no grant. Without the grant, the request fails with
  `mds::network_denied` at `method`. The core checks the method, and each sender checks it
  again before the name lookup. An effect request waits for the other requests that the compile
  derives before it, follows no redirect and is sent once, with no retry. It is allowed in the
  entry module only. See spec §4.12 "Network access".
- Request bodies (#405). A mapping `body` becomes JSON through the serializer, in declaration
  order. A body leaf that is exactly one reference keeps the JSON type of its value. A leaf with
  other text becomes one JSON string. An array or an object at a leaf fails with
  `mds::type_error`, and a body key with `{{` fails with `mds::data`. A string `body` stays
  literal text. The core adds the `content-type` of the body when the request map declares
  none. A body holds at most 1 MiB (`mds::resource_limit`, exit 3). See spec §4.12 "Requests",
  "Request bodies".
- Repeated builds (#405). A build that compiles the same templates again refuses each effect
  method unless the host also gives the separate grant: `mds build --allow-repeated-methods`,
  or `allowRepeatedMethods` in the `network` option. A directory build of `mds build` is a
  repeated build. A step host marks one with `repeatedBuild: true`. With the separate grant, a
  session sends an unchanged effect request once and gives its recorded answer to the later
  compiles. A session records at most 64 effect requests and 10 MiB of answer bodies; past a
  bound, the compile fails with `mds::resource_limit` (exit 3). Python has no repeated-build
  key. `mds watch` keeps the network off and refuses `--allow-methods` as a usage error.
- The strict origin option (#405): `mds build --strict-origins`, `strictOrigins` in the
  `network` option (Python `strict_origins`). With it, a request with a secret header or an
  effect method that uses a runtime value or a URL entry of another origin fails with
  `mds::network_denied` at `reference-origin`. The option is off by default.
- Lint: `cross-origin-reference` reports a URL entry with a secret header or an effect method
  that uses a URL entry of another origin or a runtime value. It warns by default and is never
  fixed.
- `@mdscript/mds`: `createNetSession()` and the `session` option of `compileAsync` and
  `compileFile`. The compiles of one session share one run key and one record of their effect
  requests, and each has the repeated-build mark. The types `EffectMethod` and `NetSession`, the
  `NetRequest.body` field, the network keys `allowMethods`, `repeatedBuild`,
  `allowRepeatedMethods` and `strictOrigins`, and the failure kind `method-refused`.
- napi: the `NetRequest.body` getter (a `Buffer` or `null`, not enumerable), the failure kind
  `method-refused`, and the `netLimits` fields `maxRequestBodyBytes`, `maxEffectSendsPerSession`
  and `maxEffectRecordBytes`. WASM: the `method` argument of `checkNetwork` and the same three
  `netLimits` fields. The need form of a request with a body has a `body` key.
- Python: `Request.body` (`bytes` or `None`) and the network keys `allow_methods` and
  `strict_origins`.
- `@mdscript/bundler-utils`: the types `BuildMode` and `EffectMethod`.
- Rust API: the `Method` variants `Post`, `Put`, `Patch`, `Delete` and `Options`, with
  `Method::parse`, `Method::as_str` and `Method::is_effect`; `Request::body`;
  `NetworkPolicy::with_methods`, `for_repeated_build`, `is_repeated_build`,
  `with_strict_origins`, `narrow_methods` and `check_method`; `TransportFailure::MethodRefused`;
  the `PolicyError` variants `TooManyMethods`, `MethodNeedsNoGrant` and `DuplicateMethod`;
  `NarrowError::MethodNotAllowed`; and the constants `MAX_REQUEST_BODY_BYTES`,
  `MAX_EFFECT_SENDS_PER_SESSION`, `MAX_EFFECT_RECORD_BYTES` and `METHOD_GRANT_GRAMMAR`.

### Changed

- **BREAKING:** `mds check` and all other parse surfaces now reject a `cache:` field on `POST`, `PUT`,
  `PATCH`, `DELETE` and `OPTIONS` with `mds::data` at field `cache` (#405). In v0.8.0, a
  valid `cache:` value on such a request passed `mds check`. Remove the field, even if it
  is `cache: off`.
- A request map can use `POST`, `PUT`, `PATCH`, `DELETE` and `OPTIONS` with the method grant
  (#405).
- The bundler plugins treat a dev server, a serve, a watch and a build with no mode signal as a
  repeated build. Only a proven one-time build is a one-time build (#405).
- `@mdscript/bundler-utils`: `createMdsTransformer(mds, options, mode)` takes the build mode as
  an optional third argument, `'once'` or `'repeated'`. Each other value, an absent one too,
  counts as `'repeated'`. `MdsApi` has the optional member `createNetSession`. Without it, a
  repeated build with a `network` option fails before its compile (#405).

## [0.8.0] — 2026-11-29

### **BREAKING** — Plain reserved frontmatter keys (#405)

- Write `imports`, `type: mds`, and `indented-directives` as plain top-level keys at the start of a line.
  Use block-style frontmatter for these keys. Do not quote the key or put a space before its colon.
  The rule applies to the entry, imported modules, and `@extends` bases.
  If flow-style frontmatter contains one of these keys, MDS reports `mds::yaml`.
- MDS refuses a block sequence under a reserved key if its list items start at column 0.
- MDS refuses a top-level `<<` with a reserved output key in its mapping or sequence of mappings.

### **BREAKING** — `data` is a reserved frontmatter key (#405)

- In an MDS module (a `.mds` file, or a `.md` file with `type: mds`), the top-level frontmatter
  key `data` now declares local data entries. It is no longer a frontmatter variable.
  Rename a frontmatter variable named `data`. A `data` value that is not a valid data mapping
  fails with `mds::data` and the help `` `data` is reserved for data sources; rename the variable ``.
- Write `data` as a plain top-level key at the start of a line, as the other reserved keys.
  A quoted or flow-style `data` key fails with `mds::yaml`: `` write `data:` at the start of a line ``.
- Standalone output and the merged `@extends` frontmatter do not contain the `data` key.
- A runtime variable named `data` stays legal. It declares nothing.

### Added

- Local data sources (#405). A `data:` entry binds the content of a `.json`, `.yaml` or `.yml`
  file to a name in file scope. The path starts with `./` or `../` and stays inside the project
  root. It has no dot-prefixed segment and no `node_modules` segment. A `.json` file uses a
  strict JSON parser. A `.yaml` or `.yml` file uses the bounded frontmatter parser. Then one
  conversion refuses duplicate keys, numbers past ±2^53, numbers that are not finite, a second
  YAML document, and control characters in keys and strings. It changes CRLF in strings to LF.
  Each canonical data file is read once per compile. See spec §4.12.
- A runtime variable with the name of an entry replaces that entry, and MDS reads no file for it.
- URL entries (`https://…` strings and request maps) are checked. Without a network grant, a URL
  entry with no runtime value fails with the new code `mds::network_denied`
  (exit 2).
- The new code `mds::data` (exit 1) reports an invalid declaration or data value. A data file
  that does not parse gives `mds::yaml`, which names the file and the entry and shows no source text.
- New limits (`mds::resource_limit`, exit 3): 10 MiB and 200,000 nodes per data file; 256 data
  files and 32 MiB of data text per compile; 64 entries per module and 256 per compile; 256
  references in the URL, headers and body of one entry; 16 levels of references between entries.
- `mds check`, `mds lint` and `mds fmt`, and the check and lint calls of the Rust API, the
  Python binding, the napi binding and the WASM binding, read no data file. For an entry with no runtime value, `mds check` prints
  `data pending; output was not evaluated: …` and exits 0.
- A `@message` role that depends on a data entry fails with `mds::data`.
- `CompileResult.dependencies` lists the data files that a compile read, after the modules.
  `mds watch` rebuilds when one of them changes.
- `mds build` and `mds watch` do not write an output over a data file that the run reads
  (`mds::io`, exit 2).
- Lint: `unused-variable` reports a data entry that the body never uses. `shadow-variable`
  reports a loop variable or a `@define` parameter with the name of a data entry.
- Rust API: `mds::is_data_path`, `mds::MAX_DATA_FILES`, `mds::MAX_DATA_BYTES`,
  `mds::MAX_DATA_REFS_PER_ENTRY`, the
  `ImportKind::Data` kind of `scan_import_records` (data records come last; `scan_imports` stays
  modules-only), the `MdsError::Data`, `MdsError::NetworkDenied` and `MdsError::DataFileNotFound`
  variants with the constructors `MdsError::data`, `MdsError::network_denied` and
  `MdsError::data_file_not_found`, and the `FileSystem` method `read_data`. The default
  `read_data` fails with `mds::io`. The `VirtualFs` and `NativeFs` `read_data` refuse a key that
  does not end in exactly `.json`, `.yaml` or `.yml` (`mds::import`).
- Bindings: the virtual module maps of the Python `compile_virtual`, `check_virtual` and
  `lint_virtual`, of the WASM `options.modules` and `lintVirtual`, and of the napi `lintVirtual`
  hold data files. A key that ends in exactly `.json`, `.yaml` or `.yml` is a data file. Data
  files have their own bounds: 256 files and 32 MiB of text, apart from the module bounds.
- WASM: the export `preflightData(bytes, display)` checks the bytes of a data file and returns
  its text. `scanImportRecords` lists the local data file of each `data:` entry with the kind
  `data`, after the module records.
- `@mdscript/mds`: the WASM backend of `compileFile` reads local data files with the data path
  rules of the native backend. For the cases that spec §4.12 lists, it gives the same output and
  the same errors as the native backend. The TypeScript
  `kind` of an import record gets `'data'`. The WASM backend reads each data file that a module
  lists, also the file of an entry that a runtime variable or a child entry replaces. Such a file
  counts toward the 256-file and 32 MiB data limits. On POSIX, two data paths with one key can
  name two files, for example `./a.json` and `./sub/../a.json` through a linked `sub`. Then the
  WASM backend refuses the second path, as it refuses two such module imports.
- HTTP `GET` and `HEAD` URL entries in `mds build` (#405). `mds build --allow-net <origins>`
  sends the requests of URL entries to the listed origins only. Without the flag the network
  stays off. Each allow item names one exact origin: `host`, `host:port`,
  `https://host[:port]` or `http://host:port`. `--allow-net-imports` lets the URL entries of
  imported modules and `@extends` bases send. `--secret NAME=env:VAR@ORIGIN` gives a header
  value for one `https` origin, and `--tls-root <file>` adds trust roots. The `network` section
  of `mds.json` (`allow`, `allow_imports`) can only narrow the flags. A refused flag or
  `network` key fails with `mds::invalid_options` (exit 2). See spec §4.12 and §7.2.
- `mds build --allow-net` follows redirects through the allow list, up to 5 per entry. It
  ignores the proxy environment variables and uses TLS 1.2 or 1.3 with the Mozilla roots and the
  `--tls-root` files. Stdin and directory builds send too. `mds watch`, `mds check`, `mds lint`
  and `mds fmt` have no network flags and send nothing. The bindings send only with their
  `network` option (below).
- A request map can set `envelope: true` to bind `{status, headers, body}` for a final status
  from 200 to 599. Without it, a status that is not 2xx fails.
- The new code `mds::network` (exit 2) reports a failed send or a status that is not 2xx. A
  refused request fails with `mds::network_denied` (exit 2) and names the check. A data value in
  a request URL or header that is not a string, a boolean or an exact integer fails with
  `mds::type_error`. Messages show the URL as declared and the origin only.
- New network limits: 64 requests per compile, 512 per `mds build` run and 200 MiB of response
  bodies per compile, of every status (`mds::resource_limit`, exit 3); 16 KiB of response
  headers, 10 MiB of response body, also for a redirect answer, 10 s per request and 30 s of
  network work per compile (`mds::network`, exit 2). See spec §4.1 "Network limits".
- Lint: `insecure-data-origin` reports a request map with an `http://` URL.
  `literal-credential-header` reports a header with literal text when its name contains
  `token`, `secret`, `api-key`, `apikey` or `password`. Both warn by default and are never fixed.
- Rust API: the step compiles `compile_step_native_fs`, `compile_step_virtual_fs` and
  `compile_step_str`, with `FetchContext`, `FetchState`, `Step`, `Request`, `RequestId`,
  `Response`, `TransportFailure`, `NetworkPolicy`, `AllowItem`, `Secret`, `SecretValue` and the
  network limit constants. `FetchState::body_bytes_left` gives the body bytes that a compile can
  still take, and `MdsError::response_bodies_exceeded` gives the error of that total.
  `CompileResult.remote_inputs` lists the bound URL entries in template form. The canonical
  JSON writes `remoteInputs` only when the list is not empty.
- The new crate `mds-fetch` holds the native sender of URL entries and the one round driver
  (`Driver`, `send_round`, `body_share`, `add_group`). `mds-cli`, the napi addon and the Python
  extension depend on it. `mds-core` and the WASM build depend on no network crate.
- The `network` option of the bindings (#405): napi, WASM, Python, `@mdscript/mds` and the
  bundler plugins send the requests of URL entries only with it (the TP-84 tests that spec
  §4.12 "Replay and network access" lists). Its keys are `allow` (1 to 64 allow items),
  `allowImports` (Python `allow_imports`) and `secrets` (at most 16). A smaller `allow` list or
  `allowImports: false` narrows the grant on each surface (the TP-99 and TP-121 tests that spec
  §4.12 "Binding hosts" lists). A bad option fails with `mds::invalid_options` before any read
  or send, and its message names the field, never a value (the tests that spec §4.12 "Binding
  hosts", "Option errors", and §4.12 "JSON forms of the step API", "Network option", list).
- `@mdscript/mds`: `compileAsync(source, options)` on the Node and browser entries, and
  `compileFile(path, { network })` on Node, send the requests and compile again until the
  result is done. `compileStep(source, options, state)` runs one step compile for code that
  sends the requests itself. A request object shows its template form only in
  `JSON.stringify` and `util.inspect` (the tests that spec §4.12 "Binding hosts", "Request
  objects", lists). On the WASM backend, the requests go through `fetch` in a
  browser and through `node:https` on Node. In a browser, the server must allow CORS, a
  redirect fails, and a secret in the compile is visible to the user of the page.
- napi: `compileStep`, `compileFileStep`, `send`, `checkNetwork`, `netLimits` and the class
  `NetRequest`. The `send` pool runs up to 8 rounds per process at once, with up to 8 requests
  in flight per round. This gives up to 8 pool workers, 64 send threads and 64 connections.
  Up to 256 more rounds can wait. These limits do not cap all process threads or name lookup
  threads. See 'eight rounds hold 64 connections and the ninth waits' in
  `crates/mds-napi/__test__/net.spec.mjs`. See `a_full_queue_refuses_a_round_that_then_never_runs`
  in `crates/mds-napi/src/pool.rs` for the queue cap.
- WASM: `compileStep`, `checkNetwork` and `netLimits`.
- Python: `network=` on `compile`, `compile_file` and `compile_virtual` (the GIL is released
  for the whole request loop,
  `test_tp94_python_part_another_python_thread_runs_while_the_compile_waits`), `compile_step`,
  and the classes `Step`, `Request` and `RequestHeader`. A source build now needs a C compiler.
- Bundler plugins: the `network` option, which the plugin gives to `compileFile`. The
  `metadata` and the dependencies of a module hold no URL and no secret name ('TP-120 (native)'
  and 'TP-120 (wasm)' in `packages/bundler-utils/__test__/net.spec.mjs`).
- The step functions take the run key in the network option: `network.runKey` (JS, 64
  lower-case hex digits) and `run_key` (Python). Keep one random run key for every step of one
  compile. Do not log or show it. The JS and Python loop drivers make a new key for each call.
  Each `mds build` run also gets a new key. See the JS tests and the shared Rust driver and CLI
  tests in spec §4.12 "Binding hosts", "Run key".
- One JSON form of the fetch state for every surface: `{"responses": {<request ID>:
  <response>}}`, with each body as base64 text. Each other key fails with
  `mds::invalid_options` (the tests that spec §4.12 "JSON forms of the step API", "Fetch state",
  lists), and each step runs every check again (`every_resume_runs_every_check_again` in
  `crates/mds-core/tests/data_step.rs`).
- Rust API: `NetworkPolicy::check_allow_list`, `TransportFailure::OriginRefused`,
  `FetchState::from_json` and `FetchState::to_json`, `Step::to_canonical_json`,
  `NetworkOptions`, `NetworkKeys`, `RunKeyRule`, `RunKey::parse_hex`, `CheckedUrl::parse` and
  `UrlError`.

### Changed

- Emitted standalone frontmatter keeps the author's blank lines and trailing spaces exactly as written outside removed blocks.
- A request map with an `http://` URL passes the declaration check and reaches the network
  policy. It sends only when an `http://host:port` allow item names its origin (#405).
- A `GET` or `HEAD` request map with a `body` fails with `mds::data`. A `HEAD` request needs
  `envelope: true` (#405).
- MDS checks the `cache` field of a request map. This release keeps no response cache, so
  each compile sends the request again (#405).
- A request map cannot set the headers `Host`, `Content-Length`, `Transfer-Encoding`,
  `Connection`, `Keep-Alive`, `Proxy-Connection`, `TE`, `Trailer` or `Upgrade`. A step compile
  fails with `mds::data` before it sends (#405).
- The core sets the request method; headers that change it are refused. A request map cannot
  set `X-HTTP-Method-Override`, `X-HTTP-Method` or `X-Method-Override`, with the same error (#405).
- The native sender checks the origin of each request against its own allow list before the
  name lookup and the connection
  (`a_narrower_sender_refuses_the_origin_before_any_lookup_or_connection` in
  `crates/mds-fetch/tests/plain.rs`). A sender with a narrower allow list than the step opens no
  connection for a refused origin, and the step fails with `mds::network_denied` at
  `allow-list` (#405; the tests that spec §4.12 "Network access", "Sender allow list", lists).

### Fixed

- If a reserved output key is not plain, MDS reports an error and emits no compiled frontmatter (#405).

## [0.7.0] — 2026-11-23

### Changed

- Optional input fields in `@mdscript/mds` and optional `vars` fields in `@mdscript/bundler-utils` accept explicit `undefined` with `exactOptionalPropertyTypes` (#312).
  File and virtual options still require callers to omit `basePath` in this mode.
  **Type-only compatibility note:** With `exactOptionalPropertyTypes` on, TypeScript can reject assignments of these options to types that disallow explicit `undefined`, with no runtime effect.
- A `NOTICE` file now ships in `@mdscript/mds-wasm`, in the seven `@mdscript/mds-napi` platform packages, and in the `markdown-script` wheels and sdist. It lists the licenses of the Rust crates that each binary contains (#136, #521).
- The `mds-core` and `mds-cli` crates on crates.io now include the `LICENSE` file.

### Removed

- **BREAKING:** Remove `FileOptions` from `@mdscript/mds` (#222). TypeScript reports `TS2305` for imports of this alias.
  Replace `FileOptions` with `CompileFileOptions` in imports and type references.

### Fixed

- The `@mdscript/mds` README and the JavaScript example in `examples/README.md` now call `await init()` before the Node.js entry compiles. The README said that Node.js needs no initialization (#502).
- On POSIX, WASM file APIs can resolve `./link/../z.mds` to the same file as native (#432).
  If `./z.mds` and `./link/../z.mds` refer to different files, WASM reports a path conflict with `mds::import`.
- WASM file APIs now use the same parent and file name as native for an import with a final `/.`, such as `./x.mds/.` (#432).
  If the path refers to a directory, such as `./dir.mds/.`, WASM reports `not a regular file` as native does.
- WASM file API `cannot read` messages show the path below the project root (#432).
- WASM file APIs report `mds::resource_limit` if a short import path resolves through a link to more than 256 segments below the project root (#432).

### Known limits

- For a project at the filesystem root, WASM file APIs refuse `/..` as a path above the project root. Native resolves it to `/`. The `@mdscript/mds` README lists this limit with the other WASM path differences (#424).

### Internal

- CI checks the licenses, bans and sources of the locked Rust dependency graph with cargo-deny on every PR. A separate workflow checks advisories each day and on PRs that change Rust dependencies (#136, #517).
- **Split `resolver.rs` and `build.rs` into child modules (#223, #229).** Build modes share flag and warning logic, sidecar writes, and stdout output. Behaviour does not change.
- Enable `exactOptionalPropertyTypes` in the base TypeScript config. Check the `@mdscript/mds` type fixtures with this flag on and off (#312).
- The lockfile gives each of the six workspaces its own TypeScript 7.0.2 copy. The root copy stays at 6.0.3 because `@napi-rs/cli` requires `^6.0.3` (#364).
- Use `bundler` module resolution for the CommonJS builds of `bundler-utils`, `webpack-loader` and `rspack-loader`. Their CommonJS output does not change (#364).
- The `@mdscript/mds` build clears `dist/` first. `npm test` in that package runs this build before the type fixtures and specs (#312).
- Both `@mdscript/mds` entry points use the shared export list in `public-types.ts`. `export-surface.spec.mjs` checks the export names (#312).
- The `cjs-compat` specs fail in CI if the CommonJS build is absent (#364).
- Remove the TypeScript major version ignore entry from Dependabot (#364).
- The release version check covers workspace member versions in both lockfiles. CI runs it on every PR, and the version bump updates both lockfiles.
- npm and crates.io publish steps receive only the registry inputs that they use. Registry checks run on tag push and manual dispatch.
- CI pins the Rust setup and cache action revisions (#163). The stable channel still selects the current stable compiler.
- The release runbook explains the separate Rust caches for each Python wheel target and container flavor (#351).
- Local WASM builds warn if the tools differ from the CI pins. CI stops on a difference (#206).
- The WASM tool check gives each `--version` call 60 s. The macOS CI job no longer fails at random on a slow first start of `wasm-pack` (#519).
- The WASM size limit stays at 821,000 B. Changes that leave less than 18,851 B of room must state their size cost in the PR (#128).

## [0.6.0] — 2026-11-21

### Added

- Add `+mds` as the last info word of a code fence to evaluate conditional lines. The compiler removes the marker and keeps other content literal (#452).
  In a `+mds` fence, a backslash before `@` keeps the conditional line literal. The output keeps the backslash.
- `literal-directive` warns about conditional lines that stay literal. It offers no automatic fix. `mds lint` now runs 11 rules (was 10) (#452).
- Set `indented-directives: true` in a file's frontmatter to evaluate indented conditional lines outside fences (#452).

### Changed

- Fence info words that start with `+` and an ASCII letter or a non-ASCII character are reserved. Words that contain `+mds` and the split form `+ mds` are also reserved, regardless of ASCII letter case. Only the exact final `+mds` is valid among these forms (#452).
- The top-level frontmatter key `indented-directives` is reserved. It does not enter variable scope or appear in output frontmatter (#452).

### Internal

- **PyPI publish action v1.14.3.** `release.yml` pins `pypa/gh-action-pypi-publish` at `v1.14.3` (was `v1.14.2`) at all three sites: the `rehearse-publish-python` `PIN_REF` and the `publish-python` and `publish-testpypi` steps. v1.14.3 updates the certifi and sigstore releases that the upload and its attestations use. Spec S23 fails `Version gate` when any of the three pins is below `v1.14.3`.

## [0.5.1] — 2026-11-20

### Added

- `mds::ReadLog`, `mds::NativeFs::with_read_log` and `mds::load_vars_file_logged`: record the byte count of each file that a native compile or a `--vars` load reads, a failed one included. A caller can then tell what a read saw without a second look at the file, which a later save can change (#380).

### Fixed

- `mds watch` no longer writes an empty output when a truncating save ends between a rebuild's read and its check for emptied files. The rebuild read the file empty, but the check looked at the file again, found the new content, and let the empty read through: the empty output was written once, with `Wrote an empty output: <file>`. Now the byte count that the read gave decides, so that rebuild waits as the others do, and the rebuild for the save writes the content. This removes the known limit stated for 0.5.0. The same applies to a `--vars` file that the rebuild read empty: it is no longer reported as an error (#380).
- A command given a directory (for example `mds build` or `mds fmt`) visits the files of each directory in name order on every platform. Before, the order came from the file system, and on Linux `mds fmt` of a directory rewrote and reported files in a different order from run to run.

## [0.5.0] — 2026-11-20

### Added

- `mds::EntryPin`, `mds::NativeFs::with_entry_pin`, `mds::compile_native_fs`, `mds::check_native_fs`, and `mds::lint_native_fs`: native entry APIs with an optional expected key, walked identity, or parent directory.
- `mds::is_forbidden_path_char` and `mds::escape_path_for_message`: the forbidden-path-character predicate (`is_control_char`'s 78-codepoint class plus `\n` and `\t` — 80 total) and its message-escaping helper, whose output carries none of the 80 (#265). The predicate is what the resolver, the built-in backends and the CLI now enforce (see **Changed**), and what a custom `FileSystem` backend must apply to the paths it produces itself.
- `mds::display_native_path`: the user-visible form of a filesystem path — strips a Windows verbatim `\\?\` prefix wherever that is lossless, a no-op off Windows. The entry point for displaying a path to a user (the CLI's status lines and error messages go through it); internal comparisons keep the canonical/verbatim form unchanged (#409).
- `impl FromStr for mds::Severity` and `mds::ParseSeverityError`: the one parser for a severity spelling — exactly `off`, `info`, `warn` or `error`, with no case folding, trimming or escape decoding — which the napi, WASM and Python bindings now use for every `rules` value, and through which `Severity`'s serde form now deserializes. `ParseSeverityError` is `#[non_exhaustive]`, implements `Display` and `Error`, and carries no copy of the rejected input; its message is `unknown severity; expected "off", "info", "warn", or "error"` (#175).
- `mds::parse_rule_severities(rules, field)`: a binding's `rules` map — rule name → severity spelling, as a JSON object — read into the severity each rule is set to, through `Severity`'s `FromStr`, with both of its errors worded once: `<field>["<name>"] must be a severity string, got <type>` and `<field>["<name>"]: unknown severity "<value>"; expected "off", "info", "warn", or "error"`, the rule name and the value WIRE-escaped as the message is built. The napi, WASM and Python bindings use it, so all three read a `rules` value and word its error alike, and the CLI reads `mds.json`'s `lint.rules` through it (`lint.rules["<name>"]: …`) (#418, #175).
- `mds::check_module_bytes`, `mds::check_module_type` and the WASM export `preflightModule(bytes, display, typed)`: the checks the native filesystem backend makes on every file it reads, in one place — more than `mds::MAX_FILE_SIZE` bytes is `mds::resource_limit` (`file too large (<n> bytes, max <max> bytes): <display>`), bytes that are not valid UTF-8 are `mds::io` (`invalid UTF-8 in <display>: <reason>`), and otherwise the text is returned, a leading byte-order mark kept; `check_module_type` is the resolver's not-an-MDS-file check (`mds::not_mds`, naming the path as typed). It takes the module as one `mds::ModuleRef` — its resolved key, whose extension is judged, and the path the caller typed to reach it — built in two steps that name their values, `ModuleRef::keyed(key).typed(typed)` (`ModuleRef` is `#[non_exhaustive]`, with readable fields; `mds::ModuleKey` is the first step), so the two paths cannot be passed in each other's place by position. `NativeFs::read` and the resolver call them, and so does `@mdscript/mds`'s WASM-backend file pre-scanner through `preflightModule`, which runs both in the resolver's order, so both backends refuse the same files with the same error (#414, #417).
- `mds::scan_import_records(source, resolve_as)`, with `mds::ImportRecord`, `mds::ImportKind` and `mds::ResolveAs`, and the WASM export `scanImportRecords(source, asBase)`: `scan_imports`' paths in the order the resolver resolves them, each with the directive it is written in and the context the resolver adds to an error that resolving it raises — for `@extends`, `@import` and `@export … from`, the span of the importer's directive line; for a frontmatter import, its index in the `imports:` list (`(in frontmatter imports[<i>])`). A module compiled for itself (`ResolveAs::Standalone`, `asBase` false) lists its `@extends` base first, `scan_imports`' order; one reached as the base of another template (`ResolveAs::Base`, `asBase` true) lists it after its imports, as the resolver resolves a base. The `@extends` base is recorded on its own, even when an import names the same path. `ImportRecord`, `ImportKind` and `ResolveAs` are `#[non_exhaustive]` (obtain records from the function; `ImportKind::name` gives `extends`, `frontmatter`, `import` or `export-from`), and `scan_imports` is now derived from the records. `@mdscript/mds`'s WASM-backend file pre-scanner walks each module's imports through the export, so it reports an import's error in the native backend's terms (#414).
- `mds::VirtualFs::with_aliases`, `mds::compile_virtual_fs`, `mds::check_virtual_fs` and `mds::lint_virtual_fs`, and the WASM `compile`/`check`/`lint` option `moduleAliases` (`Record<string, string>`): other keys an import may reach a module of a virtual filesystem by — the key an import resolves to → the key of the module it names, which becomes the key the import resolves to, so a dependency, a source-map source and a cycle's text name the module by its own key. Every alias and every module key it names is checked as a key an import can resolve to (not empty, no forbidden path character, at most 256 segments, none of them empty, `.` or `..`), every alias must name a module, and no alias may be a module key itself. An alias map is bounded before any alias in it is checked: at most `mds::MAX_MODULE_ALIASES` (65,536) aliases, whose keys and module keys total at most 10 MiB. `with_aliases` returns a `mds::ModuleAliasError` (`#[non_exhaustive]`, `Display` and `Error`, and converts into an `MdsError`): `TooMany` or `TooLarge` past a bound (`mds::resource_limit`), then `Refused` — the alias and the reason, each escaped — for the first offending alias in key order (`mds::io`, `module alias "<alias>": <reason>`). WASM refuses a map past a bound as it reads the option, worded like its `modules` refusals (`options.moduleAliases exceeds maximum alias count of 65536 (<n> provided)`, `options.moduleAliases aggregate size exceeds maximum of 10485760 bytes`), and an offending alias with `mds::invalid_options`, named by its key (`options.moduleAliases["<alias>"]: <reason>`). `compile_virtual_with_deps_opts`, `check_virtual_collecting_warnings` and `lint_virtual` are unchanged: each calls its `*_virtual_fs` counterpart with `VirtualFs::new(modules)`. `@mdscript/mds`'s WASM-backend file pre-scanner passes the aliases it finds (#414).
- `mds::NativeFs::check_directory` and `mds::reject_forbidden_path`: the check the CLI makes on the directory argument of `mds build`, `mds check`, `mds fmt`, `mds lint` and `mds watch`, and the forbidden-path-character refusal mds-core words its path refusals with. `check_directory` takes a path with or without a final name (`.`, `..` and `sub/..` as well as `src`, `src/` and `src/.`) and returns its canonical form: a path with a final name by `check_symlink`'s rule, one without canonicalized as the operating system resolves it, a canonical form carrying a forbidden path character refused with the same message either way, and anything but a directory refused (`mds::io`, `cannot resolve path <path>: not a directory`). `reject_forbidden_path(what, path, typed)` scans `path` and names `typed`, the path as the caller typed it, which it escapes (`mds::io`, `<what> contains forbidden character U+XXXX: "<typed>"`), so a check of a path mds-core never sees, such as the CLI's output locations, refuses it in the same words (#413).
- `mds::read_at_most(reader, limit, size_hint)`: the bounded read behind every size-capped read — mds-core's module files, and the CLI's stdin, `mds.json` and the head of a stale source map — which reads to the end or to `limit` bytes, whichever comes first, into a buffer that never holds more than `limit` bytes; passing one byte over a cap tells a source of exactly the cap from a larger one (#428).
- `mds::lint_str_named(source, base_dir, runtime_vars, config, name)`: lints a source string as `mds::lint_str_with` does, under a file name the caller supplies. `name` is the `file` every finding carries, and a name whose last component starts with `_` is linted as a partial, exactly as `mds::lint` lints a file of that name — `unused-variable`, `unused-import` and `unused-function` do not report it, and it is not standalone. A name carrying a forbidden path character is refused before anything else is checked (`mds::io`, `file name contains forbidden character U+XXXX: "<name>"`, the name escaped). `lint_str_with` is unchanged: it lints under `input.mds` (#179).
- `mds-cli`'s off-by-default `debug-panics` Cargo feature: a CLI built with it prints a panic's message and location, escaped, after the internal-compiler-error text, to diagnose an unexpected panic locally. Like the bindings' feature of the same name, it must never be enabled in a build anyone else runs — a panic message can carry a template author's text and absolute filesystem paths (#389).

### Changed

- `upper()` and `lower()` refuse results above 50 MiB with `mds::builtin`. The messages are `upper() output exceeds maximum size of 52428800 bytes` and `lower() output exceeds maximum size of 52428800 bytes`.
- The compiler reports the output limit at the first byte that crosses it, before any later evaluation error.
- A compile that exceeds 16,000,000 function calls now fails with `mds::resource_limit`. The limit covers all evaluated modules and output modes.
- **BREAKING: a compile has one memory budget of 209,715,200 bytes, four times the 50 MiB output limit (#420).** The budget counts output buffers, values that evaluation makes, imported module text and frontmatter, kept source-map segments, warnings and messages. A compile that keeps more than the budget now fails with `mds::resource_limit` and `resource limit exceeded: compile memory exceeds maximum of 209715200 bytes`. Examples: three or four imported prompts near 50 MiB; a deep `@extends` chain with large frontmatter. The budget also counts syntax trees and the compiler's copy of the runtime variables (#488, below).
- **BREAKING (Rust API): a reused `ModuleCache` keeps counting its cached modules (#420).** The count of the parts that its cached modules keep does not reset between calls, so a cache that lives long eventually refuses calls with the compile memory message. Use a new cache to start a new count.
- **BREAKING (Rust API): a runtime value nested more than 64 levels deep now fails a compile (#420, #488).** YAML and JSON input already refuse such a value, but a `Value` built in Rust and passed as a runtime variable can hold one. Before, a path into it resolved. Now the compile counts its copy of the runtime variables before evaluation, and that count stops at 64 levels. So the compile fails with `mds::resource_limit` and `resource limit exceeded: compile memory exceeds maximum of 209715200 bytes`, not with a depth error. No path into the variable runs. Thus a dot path or a nested `@for` loop past 64 steps into a runtime variable does not get `mds::syntax` or `mds::undefined_var`.
- **BREAKING: frontmatter YAML has a byte allowance of 50 MiB per parse (#420).** Each YAML node spends 192 bytes plus its string or key bytes, so an alias of a long scalar spends the scalar again at each use. Frontmatter that expands past the allowance fails with `mds::resource_limit` and `resource limit exceeded: frontmatter YAML expands beyond maximum of 52428800 bytes`. In a compile, the allowance is the rest of the compile budget when that is smaller, and the error is then the compile memory message.
- **BREAKING (CLI): a failed memory-counter check is `mds::internal`, and the CLI exits 101 for it (#420).** At the end of a compile, the compiler checks its memory count. A failed check is a compiler defect: the compile returns `mds::internal` with `internal compiler error` and no result. `mds build`, `mds check` and `mds lint` exit 101; in a directory batch, the file counts as failed and the run goes on with the next file. The Rust API returns it as the new `MdsError::Internal`.
- **BREAKING: the compile memory budget counts syntax trees and the compiler's copy of the runtime variables (#488).** In a compile or a check, the budget charges an estimate of the syntax tree of each module before the parse. This applies to a cached import, an `@extends` base, the file entry and the string entry. The estimate is 832 bytes per token, plus 184 bytes per byte of directive and interpolation text, plus 16 bytes per source byte. The compiler refuses a module whose estimate does not fit before it builds the tree. The error is `mds::resource_limit` with `resource limit exceeded: compile memory exceeds maximum of 209715200 bytes`. An import scan (`scan_imports`, `scan_import_records` and the WASM file pre-scan of `@mdscript/mds`) charges the same estimate against its own new budget. A scan of a very large or dense module now stops with `mds::resource_limit` and the same message. On the WASM backend the error is coded, not an uncoded trap. For a module compiled alone, a module of the densest syntax (`\{{a` repeated) larger than about 484 KB (484,330 bytes) is refused. Other measured ceilings: about 952 KB (952,385 bytes) of `{{a}}` repeated, 679 KB (678,735 bytes) of the densest measured expression shape, and 5.2 MB (5,229,805 bytes) of prose with one `{{a}}` in each 80 bytes. Prose is limited by the 10 MiB file cap first. A reused `ModuleCache` fills faster, because each module that it caches keeps its estimate until the cache is dropped. The compiler's copy of the runtime variables is also counted, once per compile, and the caller's own map is not. Variables whose copy does not fit fail with the same message. The lexer stage runs before the charge and stays outside the budget: its arrays of characters and byte offsets, and its tokens. It holds 14 bytes per source byte for ASCII prose, and at most 56 bytes per source byte for the densest syntax. On wasm32 the estimate is higher than the memory that it counts, so a compile there is refused earlier.
- **BREAKING: A module with more than 256 `@define` declarations now fails with `mds::resource_limit`.** The message is `resource limit exceeded: module has more than 256 @define declarations`.
- A directory build, watch, check, lint or fmt now reads only the files it found in the project.
- On a rebuild, `mds watch` reports a path lookup error and keeps the session active.
- `--vars` reads a regular file or a named pipe; other file types are refused.
- **BREAKING (Rust API): `NativeFs::read` refuses a key that this instance did not resolve first.** It returns `mds::io` with `cannot read <display>: it was not resolved first`.
- The napi and Python bindings no longer print internal error details to the host's standard error (#436).
- A compile accepts the entry plus at most 256 distinct modules, including modules still being resolved (#427). A nested graph of 258 modules now fails with `mds::resource_limit` and `resource limit exceeded: module count exceeds maximum of 256 modules besides the entry`. The public Rust constructor `mds::module_count_exceeded()` supplies this error.
- The napi, WASM and Python virtual module maps now accept 257 entries: the entry plus 256 other modules (#427). A map with 258 entries fails with `mds::resource_limit` and its own module-map message.
- Python reports an argument's type error before an unknown keyword when both occur in one call (#421).
- Python `scan_imports(source=...)` now reports `scan_imports() missing 1 required positional argument: 'source'`. Pass `source` as a positional argument (#421).
- Python reports a missing or duplicate argument before an unknown keyword when both occur. The missing- and duplicate-argument messages stay unchanged (#421).

- **BREAKING (Rust API): `MdsError::NotMdsFile` gains `span` and `src` fields (#423).** `MdsError::not_mds_file_at` is new; `MdsError::not_mds_file` is now public.

- **BREAKING (Rust API): `FileSystem::normalize` is replaced by the required `FileSystem::resolve_entry`, and `FileSystem::canonicalize` + `FileSystem::set_root` by `FileSystem::anchor_base_dir` (#155).** `normalize(base, relative)` mixed two jobs: with `base == ""` it resolved an entry path (and, on `NativeFs`, anchored the project root), and with a non-empty `base` it resolved an import — a branch no production caller ever used. Entry resolution is now `resolve_entry(path)`; import resolution stays `normalize_in_dir(parent_dir(key), relative)`. Custom backends passed to `ModuleCache::with_fs` must implement `resolve_entry` instead of `normalize` (return the key unchanged for an in-memory backend). The resolver now validates every entry path itself before calling the backend, so a custom backend never receives an empty entry path or one containing a NUL byte. `NativeFs` now enforces the documented 256-segment cap on entry paths and imports (only `VirtualFs` did before). An entry path that is empty or contains a NUL byte now reports `mds::io` (was `mds::import`), with the path escaped in the message; a NUL byte in an `@import` string is still `mds::import`. The base directory of `ModuleCache::resolve_source*` now goes through one call, `anchor_base_dir(dir)`, whose default returns `dir` unchanged; on `NativeFs` it canonicalizes the directory, refuses one whose final component is a symlink, and anchors the project root at the first call (a later call never moves it) — `set_root` anchored the root without the symlink check. `ModuleCache::resolve_key` now validates its key and resolves it through `resolve_entry` like every other entry API: on `NativeFs` a symlinked key is refused, the first key anchors the project root — so containment now applies to the imports of a `resolve_key` entry, where before no root was ever set — and a later key outside that root is refused. `ModuleCache::resolve_virtual_intrinsic`/`_opts`, and with them `compile_virtual`, `check_virtual`, `lint_virtual` and the WASM binding, validate the entry key too: an empty key or one containing a NUL byte is `mds::io` and a key of more than 256 segments is `mds::resource_limit`, even when the module map contains that key. `mds fmt` and `mds lint` report a failure to anchor a file's project root (`mds::io`, exit 2) instead of ignoring it.

- **BREAKING: a path carrying any of the 80 forbidden path characters is refused at input (#265).** The class is `mds::is_forbidden_path_char` — C0 controls including `\n` and `\t`, DEL, C1 controls and the bidi/format hazards (U+061C, U+200E/U+200F, U+2028/U+2029, U+202A–U+202E, U+2066–U+2069, U+FEFF). An import string carrying one — `@import`, `@export … from`, `@extends` or a frontmatter `imports:` path — is `mds::import` (`import path contains forbidden character U+XXXX: "<path>"`); an entry path or virtual entry key (`compile_virtual`, `check_virtual`, `lint_virtual`, `ModuleCache::resolve_key`/`resolve_virtual_intrinsic*`, and so the WASM `filename`), the base directory of a string compile (`compile_str_with`/`check_str_with`/`lint_str_with`, the bindings' `basePath`/`base_path`, `ModuleCache::resolve_source*`), and a path whose resolved canonical form carries one — a symlinked directory leading into a hostile-named directory — are `mds::io`. The resolver runs these checks before any `FileSystem` backend is called, so a custom `with_fs` backend is covered; `NativeFs` also scans every canonical path it resolves, and `NativeFs::check_symlink` refuses such a path as well. The formatter (`format_str_with`/`format_str_named`, and so `mds fmt`) resolves its base directory exactly as `check_str_with` does and fails with the same error when that directory is refused or cannot be resolved, instead of skipping its compile-equivalence check and formatting anyway (`mds fmt -` in a hostile-named working directory exited 0 where `mds check -` exited 2). Every message names the codepoint as `U+XXXX`, shows the path the caller typed escaped with `mds::escape_path_for_message` (never the absolute resolved path), and so carries no forbidden character itself; a NUL byte keeps its own `contains null byte` message. A frontmatter `imports:` path error now names the rule the path actually breaks — `must start with './' or '../'`, `contains null byte` or `contains forbidden character U+XXXX` — instead of reporting `must start with './' or '../'` for all three. A project located under a directory whose name carries a forbidden character now fails entirely, by design. On the CLI: the directory walker still collects a hostile-named file, and that one file fails (`mds::io`, the name shown escaped) while its siblings are processed, with each subcommand's existing per-file exit code (`build`/`check`/`fmt` 1, `lint` 2), and `mds watch` keeps running, naming the file as walked from the directory as typed (`src/…`), as `mds build` does, rather than by its canonical absolute path; `-` (stdin) resolves imports against the working directory, and under `build`, `check`, `lint` and `fmt` a working directory whose path carries one is refused as `resolved path contains forbidden character U+XXXX: "."` (the message used to show the absolute working directory); a `mds lint`/`mds fmt` file argument carrying one is refused before its existence and extension checks, so a missing or non-`.mds` hostile path is `mds::io` rather than `file not found`/`not an MDS file` (whose messages would show it unescaped); `-o`/`--output`, `--out-dir`, `mds.json` `build.output_dir` and `mds init <filename>` carrying one are refused up front, before any input is read (`mds::io`, exit 2), and `-o`/`--output`, `--out-dir` and `build.output_dir` are refused up front as well when the location they resolve to carries one — a symlink, or a working directory above a relative value, leading into a hostile-named directory (`<setting> resolved path contains forbidden character U+XXXX: "<value as written>"`) — so nothing is created or written there and no later status line shows it; CLI status lines escape a `\t` in a path too, like every other forbidden character — the `mds.json` check runs when the config is loaded, so it fails every subcommand that loads `mds.json` (`build`, `watch`, `lint`, and `fmt` in directory mode; `check` does not load it). An `mds.json` load error (`invalid mds.json at …`, `mds.json at … is too large`, `invalid UTF-8 in …`, `cannot read …`) names the file by the path the input leads to it (`./mds.json`, `sub/../mds.json`), escaped, instead of by its canonical absolute path — which, because the config loads before the input is validated, printed a raw TAB from a hostile-named directory above the project. A `build.output_dir` containing a `..` component is now `mds::io`, exit 2 (was exit 1), with the value escaped in the message. `mds watch --vars` reports the real reason a `--vars` path is refused (a forbidden character, a file removed since startup) instead of always saying `--vars file must not be a symlink`, and refuses a `--vars` path carrying a forbidden character before it probes it or watches its directory (directory mode used to watch it first, and its `failed to watch vars directory` warning showed the name with a raw TAB). The napi, WASM and Python bindings throw these errors with the same codes and messages (an `mds::import` message carries the usual `import error: ` prefix), so a `lintVirtual`/`lint_virtual` whose import names a hostile module now throws instead of returning a lint result. A module key a binding's own options error names — a non-string or oversized `modules` entry, and the WASM `filename_collision` — is escaped with `mds::escape_path_for_message` too, in the same `modules["<key>"]` form on all three (napi and WASM showed it raw; Python showed a Rust debug string). `@mdscript/mds`'s WASM backend, whose `compileFile`/`checkFile`/`lintFile` read the entry file and its imports in JS before the engine runs, applies the same class in that pre-scanner before opening any file, and fails with exactly the error the native backend throws for the same input (`help` included, #414): an entry path that is empty, contains a NUL byte or carries a forbidden character is `mds::io`; an import string that is not `./`/`../`-relative, contains a NUL byte or carries a forbidden character is `mds::import` (the pre-scanner used to open a non-relative import and fail with a raw `ENOENT` when it did not exist, and reported a NUL byte or an empty import as an uncoded `security: …` error); a file whose resolved path carries one is `mds::io`.

- **BREAKING (Rust API): `MdsError::NotMdsFile { path }` holds the path as the caller typed it, escaped (#417).** It held the resolved module key — on `NativeFs` the canonical absolute path. `path` is now the entry path or virtual entry key passed to the API (`mds::compile`, `check`, `lint`, `compile_file`, their `_with_deps`, `_collecting_warnings` and `_virtual` variants, `ModuleCache::resolve_path*`, `resolve_key` and `resolve_virtual_intrinsic*`), or the `@import`, `@export … from`, frontmatter `imports:` or `@extends` string as written in the template, passed through `mds::escape_path_for_message`; it is display text, not a path to open. Code that used it to locate the file must resolve the path it passed in itself. Whether a file is an MDS file is still judged on the resolved file.

- **BREAKING (CLI): `mds build`, `mds check`, `mds fmt`, `mds lint` and `mds watch` check a directory argument by one rule, before the walk (#413).** Each refusal is `mds::io`, exit 2, and names the directory as typed, escaped. A directory whose final component is a symbolic link is refused by all five as `directory argument must not be a symlink: "<dir>"`: `build`, `check`, `fmt` and `watch` exited 1 for it (`watch` with `symlinks are not allowed in imports: …`), and all but `watch` walked it with exit 0 when it was typed `link/` or `link/.`, through which the operating system follows the link. The filesystem root as the directory to walk — `/`, a spelling that reaches it such as `/..`, or `.` in a working directory of `/` — is refused as `directory argument must not be the filesystem root: "<dir>"` instead of walked; a root working directory still serves `-` (stdin) and a file argument (#371). A forbidden path character in the directory argument, as typed or in the canonical form a symlinked or hostile-named directory above it resolves to, refuses the run up front (`path contains forbidden character U+XXXX: "<dir>"`, `resolved path contains forbidden character U+XXXX: "<dir>"`) instead of failing every file of the walk one by one. `link/..` names no link and is accepted, as the directory the operating system resolves it to. `mds watch` walks the directory argument as typed for as long as it runs, so before every compile below it, it checks that the argument still resolves to the directory it watches: once a symlink on it — the link of `link/..`, say — is retargeted, the rebuild is refused (`mds::io`, `watched directory now resolves to a different directory: "<dir>"; restart mds watch to follow it`) instead of compiling the other directory's file into the watched one's output. It checks each source's own path the same way: a directory below the argument replaced by a symbolic link after startup — which the walk skips, but a rebuild of a source it already knows would follow — is refused (`mds::io`, `watched file now resolves to a different file: "<dir>/<path below it>"; restart mds watch to follow it`) instead of compiling the file the link leads to.

- **BREAKING (CLI): a closed pipe never changes an exit code, and the I/O failures listed here are `mds::io`, exit 2 (#157).** A closed stdout or stderr — its reader gone, as in `mds build page.mds -o - | head -n 1` — used to end the run with a Rust panic and exit 101: under `mds build` and `mds watch -o -` for stdout, and under `mds build`, `mds check`, `mds fmt`, `mds init`, `mds lint` and `mds watch` for stderr. A directory build stopped at its first status line, so the files after it were never written. Now the run keeps its exit code: with stdout closed it writes nothing more there and finishes, and with stderr closed it drops its diagnostics and still writes every output. Clap's help, version and usage output follow the same rule. `mds watch -o -` whose reader goes away now ends its session with `Stopped watching (stdout closed).` (not under `--quiet`) and exit 0 — or exit 2, as for the other commands, when that happens at the startup write and stderr has also failed for another reason than a closed pipe — and with stderr closed `mds watch` keeps watching. A `mds watch -o -` stdout write that fails for another reason than a closed pipe, which also exited 101, is now `mds::io`, reported once however many writes in a row it fails and again if stdout fails anew after a write has landed; watching continues and the next rebuild writes again, even when its output has not changed. Once watching, no output failure changes `mds watch`'s exit code. Under `build`, `check`, `fmt` and `init` these I/O failures are now `mds::io` errors, exit 2, where they were uncoded errors, exit 1: an output, `.map` sidecar or starter file that cannot be written (a symlink at the destination refused included), an output directory that cannot be created, a stdout write that fails for another reason than a closed pipe (`mds --help` included, which exited 0), and stdin that cannot be read or is not valid UTF-8. A `--vars` file that is a symlink is refused by `mds build`, `mds check` and `mds lint` as `mds watch` refuses it — `mds::io`, `--vars file must not be a symlink: "<path>"`, exit 2 — where all three reported `mds::import` (`symlinks are not allowed in vars file path: …`) and `build` and `check` exited 1. A stale `.map` sidecar, or a stale `.json` left by a format flip and shown to be mds's (#160), that cannot be removed, and a stale `.map` sidecar that cannot be read, is now an `mds::io` error, exit 2, where it was a warning and exit 0. A directory build, `mds check <dir>` or `mds fmt <dir>` still processes the other files and now exits 2 when any file fails with an I/O or file-system error: such a write failure, or the file's own, such as a source that cannot be read, a path carrying a forbidden character, or an `@import` of a file that does not exist (`mds::file_not_found`) — each exited 1 in directory mode, while the same file given alone already exited 2. A run whose failures are only template errors still exits 1. A directory run with a file over a resource limit exits 3, whatever else failed — as that file alone exits, and as `mds lint <dir>` exits — where `build`, `check` and `fmt` exited 1. `mds fmt --diff <dir>` reports a failing stdout once while it keeps failing, not once per file. `mds lint --fix` already exited 2 for a failed rewrite, and now reports it as `mds::io` for a file argument; `mds lint -` reports stdin that cannot be read or is not UTF-8 as `mds::io` (still exit 2). A stdout write of `mds lint` — the JSON report, a diff or the fixed source — that fails for another reason than a closed pipe is now `mds::io`, reported once while it keeps failing, and exits at least 2, where lint ignored it: a clean `mds lint --format json` into such a stdout exited 0. `mds lint --fix --diff <dir>` now counts each file whose diff such a stdout lost under `with errors`, as it counts a file whose rewrite fails and as `mds fmt --diff <dir>` counts it failed. Stdin over the 10 MiB cap is `mds::resource_limit`, exit 3, under `build`, `check` and `fmt` (was exit 1) and `lint` (was exit 2), like a file over the same cap; exactly 10 MiB is still accepted. Its message names the unit the cap is in: `stdin input exceeds maximum size of 10 MiB` (was `10 MB`).

- **BREAKING (CLI): the CLI names a path as it was typed or found, and resolves a relative one only against a working directory that exists (#390).** A relative `-o` or `--out-dir` of `mds build` and `mds watch` is resolved against the working directory; when that cannot be determined — deleted while the shell is still in it, say — the run is now refused before any input is read or anything written (`mds::io`, exit 2, `cannot determine current directory: <reason>`, the words `mds build -` already used for it). A directory build resolved `--out-dir` against `.` instead and reported `cannot create output directory ./out`, a file build reported its failed write, and `mds watch` reported the write and kept watching, failing again on every rebuild; `mds watch` now exits 2 at startup. `mds build -o - --source-map --inline`, whose map's `sources` are relative to the working directory, is refused the same way instead of computing them against `.`; a build that needs no working directory — an output beside an absolute source, or stdout without a source map — still runs there. An `--out-dir` or `-o` that is not valid UTF-8 is refused up front (`mds::io`, exit 2, `--out-dir is not valid UTF-8: "<value>"` or `-o/--output is not valid UTF-8: "<value>"`, each invalid sequence shown as U+FFFD): such an `--out-dir` was created under that name, or failed at its first write where the filesystem refuses such a name, and such a `-o` was refused by the argument parser as a usage error (exit 2, no error code). With no file argument, `build`, `check`, `fmt`, `lint` and `watch` name the one `.mds` file they find in the working directory as the same command given that file name would — `Building page.mds`, `Compiled to ./page.md` — instead of by its absolute path, and a working directory they cannot list is `mds::io`, exit 2, `cannot read directory .: <reason>`, where it was an uncoded error, exit 1 (`lint`: 2), that showed the directory's absolute path. An `mds.json` over its cap now names the cap as `1 MiB`, the unit it is (was `1 MB`). The status lines of `mds build`, `mds lint` and `mds watch` listed here name paths the same way. A directory build's `Compiled to` and `Source map written to` name each output below `--out-dir` exactly as typed — `Compiled to out/page.md`, an out-dir reached through a symlink named by the link — where they showed the out-dir's canonical absolute path. Under `mds.json` `build.output_dir`, `Compiled to`, `Source map written to` and `Removed stale map` name the output below the directory the input reached `mds.json` by, as a config error names `mds.json` itself — `./dist/page.md`, `src/../dist/page.md` — where they showed the canonical path; the warning that `build.source_map` has no effect on stdout names that `mds.json` (`source_map in ./mds.json`) where it showed the config directory's absolute path; the unknown-rule warning of `mds lint` names it the same way (`warning: in ./mds.json: unknown lint rule …`) where it named the bare `mds.json`; and an output directory that cannot be created is named as its output is. `mds lint`'s `Clean:` names a file argument as typed (`Clean: docs/page.mds`), as `Fixed:` does, where it showed the file name alone. `mds watch` names the entry and the directory argument as typed — `Watching sub/page.mds`, `Watching directory .`, an auto-detected entry by its file name — where it showed their canonical absolute paths. It names each output below the same directory as `mds build`, as typed, in these lines: the startup `Compiled to`, a rebuild's `Recompiled`, and, in directory mode, a deleted source's `Removed <output> (source deleted)` and the warning that it could not be removed. An output beside its source or entry was named by its canonical absolute path in all of them, and so was an output under `--out-dir` in directory mode, or under `build.output_dir` in either mode, in `Recompiled`, `Removed` and that warning — such a session printed a typed `Compiled to` beside an absolute `Recompiled`. The file name file mode derives from the entry — beside it, below `--out-dir` or below `build.output_dir` — is the entry's as the filesystem resolves it, which can differ from the name as typed, and so from `mds build`'s, for an entry typed in another case than its name on a case-insensitive volume or by a Windows short name (`mds watch PAGE.mds` → `./page.md`, where `mds build PAGE.mds` prints `./PAGE.md`). `failed to watch directory` and `failed to watch vars directory` name the directory argument, or the entry's or the `--vars` file's directory, as typed, where they showed the canonical path (the first unescaped). A directory watched for a dependency — in `failed to watch directory`, `warning: failed to watch` and `warning: failed to watch external dep dir` — is named below the entry's directory or the directory argument as typed when it lies below it (`./lib`, `src/lib`); one outside both, unless it is the `--vars` file's, has no typed form and keeps the canonical path the compile reports. The text of an error writing an output — `cannot write <path>`, one wording whichever step failed since #160 — and of the error or warning that a stale output of the other kind could not be removed names the output as its `Compiled to` does, in `mds build` and `mds watch` alike, where it named the path written: the canonical path below a directory build's `--out-dir` or below `build.output_dir`, and beside the source or entry in `mds watch`. The cause such a line gives after its path names no path: the file watcher's is shown without the paths it lists (` about ["<path>"]`, an absolute one on Linux), and one that carried a path — tempfile's `at path "<the temporary file>"`, an absolute path, when `mds build`, `mds watch`, `mds fmt`, `mds lint --fix` or `mds init` cannot create a temporary file — is shown by its kind alone. `mds lint <dir>`'s refusal of an entry whose name is not valid UTF-8 (`path is not valid UTF-8: <path>`), and the error listing the `.mds` files a command finds in the working directory when there are several, name each path escaped as a status line does, where a newline in a name started a line of its own inside the error. Spec §7.10 lists these lines, and lines of `mds check`, `mds fmt` and `mds init`, with the form each names a path in.

- **BREAKING (napi, WASM, `mds.json`): a `rules` severity is accepted only as the plain string `off`, `info`, `warn` or `error` (#175).** napi and WASM no longer accept an escaped spelling of it. They validated a value by wrapping it in quotes and parsing it as a JSON string, which decoded any escape sequence in it first, so a value that spelled one of its letters as a backslash, a `u` and that letter's four hex digits configured the rule as though it were the plain spelling. Such a value is now `mds::invalid_options` (`unknown severity`), as it already was on Python, and every binding accepts exactly the four spellings `off`, `info`, `warn` and `error`. `mds.json` reads its `lint.rules` map through the bindings' own reader, `mds::parse_rule_severities`: an unknown value now fails with `invalid mds.json at <path>: lint.rules["<name>"]: unknown severity "<value>"; expected "off", "info", "warn", or "error" at line <l> column <c>`, naming the rule as well as the value, each WIRE-escaped — serde's `unknown variant` message it replaces named the value only — and a value that is not a string is refused as `lint.rules["<name>"] must be a severity string, got <type>`, a value written as a one-key object, `{"warn": null}`, which was read as `warn`, included (#175).

- **BREAKING (CLI): `mds lint --format json` writes exactly one JSON document on every exit except a usage error or a panic that ends the run (exit 101) (#309).** A failure that stops the run before it lints anything is now the error document `{"error":…,"version":1}` on stdout, with nothing about it on stderr, as an analysis failure already was: runtime variables that cannot load (`--vars`), no `.mds` file to auto-detect in the working directory or more than one (`mds::io`, the `message` naming the problem on one line and the `help` holding the way out), stdin that cannot be read or is not valid UTF-8 (`mds::io`, exit 2) or is over the 10 MiB cap (`mds::resource_limit`, exit 3), and a directory with nothing to lint — no `.mds` file, or every one under a default-excluded directory (`mds::io`, exit 2, in the words the human report gives). Each of these printed its error on stderr and nothing on stdout. `mds lint --fix --format json -`, with `--check` or `--diff` too, is still refused, exit 2, but with the error document (`mds::io`) in place of a plain `error:` line on stderr. `--fix --diff --format json` still writes its diffs before the document, and a panic that ends the run (exit 101) still prints none. `mds lint -` in a working directory that cannot be determined — deleted while the shell is still in it — is refused as `cannot determine current directory: <reason>` (`mds::io`, exit 2), the words `mds build -` uses, where it reported `cannot resolve base directory .: <reason>`; under `--format json` that is the error document too. Nothing else changes in `--format human` output, except that a working directory with no `.mds` file, or with several, shows its hint as the report's `help:` line, in every subcommand that auto-detects its file, in place of a second line of the message.

- **BREAKING (CLI): `mds lint --format json` sets `"truncated"` by one rule in every mode (#309).** It is true when the findings an input is left with were capped: its own in a report, those `--fix` leaves, or those a `--fix --check` / `--fix --diff` preview's fix would leave. A directory took the flag from each file's findings before the fix, so `mds lint --fix --format json <dir>` reported `"truncated": true` for a file whose capped set of fixable findings the fix had cleared, where the same file as an argument reported `false`; previews did the same for a file argument and a directory alike. An entry recorded as an error no longer sets it. The `diagnostic cap (1000) reached` notice now prints in a report too — human or JSON, stdin, a file or a directory — not only under `--fix`, before the input's findings; `--quiet` suppresses it, as before. It ends `— re-run --fix to continue` only under `--fix`, which writes its fix; a report and a `--fix --check` / `--fix --diff` preview, which write nothing, end it at `further findings were suppressed`, where the previews used to give the same advice.

- **BREAKING (CLI): `mds lint --fix --format json <file>` prints the error document when the fix cannot be written (#309).** It printed the findings document of the fix it had not written — `{"files":[],"truncated":false,"version":1}` when the fix would have cleared every finding — then the error on stderr, and exited 2. It now prints the error document, `{"error":{"code":"mds::io",…},"version":1}`, as the run's one document, as a directory's entry already recorded such a failure as the entry itself. The error is worded one way for a file argument and for an entry of a directory, under `--format human` and `--format json` alike: `cannot write <file>: <cause>` (`mds::io`, exit 2), the file once, as its `Fixed:` line would name it, whichever step of the write failed. The message named the step (`cannot create temp file for <file>: …`), and a directory's human report wrapped it in a line of its own, `error writing <file>: cannot create temp file for <file>: …`, which named the file twice.

- **BREAKING (CLI): every write stays below its anchor and never follows a symbolic link there, and a failed write is worded one way (#160).** `mds build`, `mds watch`, `mds fmt`, `mds lint --fix` and `mds init` write each file below an anchor — the parent of a file argument or of `-o`, `--out-dir`, a directory argument's root, or, for `build.output_dir`, the directory that contains `mds.json` — which is still resolved by path, so a symlinked out-dir or `-o` directory the user named is followed as before (a directory-mode `--out-dir` to where it pointed when the run started). `mds watch` now checks its out-dir — `--out-dir`, or `build.output_dir` — before each write: one that leads to another directory mid-session, a symlink retargeted or `--out-dir` replaced by a link, was followed or kept at the directory it led to at startup, and is now refused while watching goes on (`cannot write <path>: the output directory now resolves to a different directory; restart mds watch to follow it`), by the write itself when the link is swapped in after that check (on Unix the write compares the directory it opened with the one the check found); and once the out-dir is deleted, or another directory is made in its place, a rebuild writes its output there even when unchanged, where it was skipped as written already. Below the anchor nothing is followed: a directory that is a symlink — planted before the run, such as `out/sub -> ../elsewhere` under `--out-dir out`, or swapped in while `mds fmt <dir>`, `mds lint --fix <dir>` or `mds watch` writes — was written through, and is now refused, `mds::io`, exit 2 (`mds watch` reports it and keeps watching), `cannot write out/sub/x.md: refusing to follow a symlink at out/sub`, with the link's target left untouched. `mds fmt` and `mds lint --fix` now write only over the bytes they read: a file edited between their read and their rewrite, which the rewrite overwrote, is left as edited and the rewrite refused (`mds::io`, exit 2, `cannot write <path>: changed since it was read; not written`), and a directory swapped for another after the read, which made the rewrite land on the other directory's file of the same name, cannot redirect it on Unix, where the rewrite goes into the directory the file was read in (SECURITY.md lists what the comparison cannot see). `mds init` without `--force` now never replaces a file that appears after its existence check, which it replaced: the file is left as it is and refused exactly as one already there at the check is (`<file> already exists (use --force to overwrite)`, exit 1) — on a filesystem without hard links the starter is then written in place into a file created exclusively, which is not all or nothing. `build.output_dir` is the repository's, not a path the user typed: an absolute one, which was written to wherever it named, is now refused before anything is written (`mds.json output_dir '<dir>' must be a relative path`), and a symlink committed among its directories, which was followed, is refused like any other below the anchor. On Unix a FIFO, a socket or a device at an output path, which was replaced by a regular file, is now refused without being opened (`cannot write <path>: not a regular file`). Removals go the same way: a stale `.map` sidecar and, in `mds watch`, a deleted source's output and the old output of a source whose kind changed, which were removed by path — through a symlink below the anchor or a watch out-dir replaced by one, removing the file of that name where it led — are now removed only below their anchor, as a regular file, while their name is still the file checked, unchanged since it was read, and, in `mds watch`, only below the out-dir it checked; a symlink below the anchor or at the file, which was followed or removed, is now refused (`could not remove stale map <path>: refusing to follow a symlink at <directory>`, `refusing to remove a symlink`; `mds::io`, exit 2, and a warning in `mds watch`), and so is, in `mds watch`, a FIFO, a socket or a device at the file's name, which was removed (`not a regular file`). What `mds build <dir>` does with a stale output of the other kind is its own entry below. A replaced file's mode is restored on the new file's own descriptor rather than by path, and only its permission bits, and only from a file the user running mds owns: a sticky bit, which was carried over (a setgid or setuid bit too, for a writer the system lets keep one), is dropped, and a file another user owns — planted at an output path in a shared directory, say — no longer lends the output its mode, which could leave it readable or writable by everyone whatever the umask: the output has the mode a new file is created with. `mds fmt` and `mds lint --fix` now also sync the directory after the rename on Unix: given a file, at once; given a directory, once for each directory, when the run is past the last of its files there, and that directory's `Formatted:` or `Fixed:` lines are shown only then, together — after the lines about the files the run reached in between. A directory that cannot then be synced leaves the rewrite landed and said so, `mds::io`, exit 2, `<path> written, but its directory could not be synced: <cause>` — in place of its `Formatted:` or `Fixed:` line, given a file as in a directory run, the file counted as written. On Unix systems other than Linux each directory on a write's way is now opened to read, so a directory the user may write to and search but not list (`-wx`, a drop box), which took a write, refuses it (`cannot write <path>: Permission denied (os error 13)`); on Linux each is opened for search alone, and such a directory still takes one — a source rewrite there is reported as written but not synced, as its directory cannot be opened to read for the sync. Every failure to write a file, in every subcommand, is now worded `cannot write <path>: <cause>`, the path as the run's status line names it and the cause the operating system's (`Permission denied (os error 13)`), in place of `cannot create temp file for …`, `cannot rename temp file to …`, `cannot create output directory …` and the bare `permission denied`. On Windows a directory symlink or junction below the anchor is refused too; one that another process swaps in during a write is not (SECURITY.md).

- **BREAKING (CLI): `mds watch` removes an output only when this session wrote it and it is unchanged, and an output whose kind changes is written to that kind's file (#160).** Deleting a source in a watched directory removed both `<name>.md` and `<name>.json` of its name, whoever wrote them: a hand-written `notes/todo.json` beside `notes/todo.mds`, a hand-written `msg.md` beside a messages template, a hand-written `_p.md` beside the partial `_p.mds` — whether the source was deleted for good, by a `git checkout` or `git stash`, or by an editor's save that unlinks it and creates it again a batch later. Now only the output the session wrote for that source, and the other kind's of the same name, can go, each only if this session last wrote it for that source and it still holds exactly what was written; anything else there is kept, with one notice saying why — `Kept <output>: not written by this session`, `Kept <output>: not written by this source` or `Kept <output>: changed since it was written` (none under `--quiet`) — and a partial, which has no output, removes nothing. Beside their sources `a.b.mds` and `a.mds` both name their output `a.md` or `a.json`; the session records which source it wrote each file for, so deleting one of them, or changing its kind, never removes or overwrites a file it last wrote for the other. A file kept because the user changed it stays the session's: it is told as changed each time, and once restored to exactly what was written it is removed or replaced by the same rule. The outputs are found by the path the session wrote them to: deleting `a.b.mds` under `--out-dir out` removed `out/a.md`, the output of `a.mds`, and left `out/a.b.md`, and deleting a dependency outside the watched directory removed the output of the source of the same file name inside it (`out/x.md` for `../shared/x.mds`). A source unlinked and created again within one batch is an edit, as before: nothing is removed. A source deleted while a rebuild is under way, after the rebuild found it, is a deleted source too, where it was reported as `file not found` or dropped with its output left and no notice. A change of kind — a template edited into messages, or back — removes the other kind's output by the same rule, where directory mode removed `out/a.md` for `a.b.mds` and an `out/c.md` the user had edited for `c.mds`. `mds watch <file>` kept writing to the output of its startup kind, so a template edited into messages wrote its JSON into `<name>.md`, and back into Markdown wrote it into `<name>.json`; each rebuild now writes to its own kind's output and retires the other one by the same rule. In both modes the output of the new kind is written only where nothing is, or over a file this session wrote there for that source that still holds exactly what it wrote: a hand-written `chat.md` beside `chat.mds`, or any other file there, is kept with `Kept <output>: not written by this session; not overwritten` (or `…: changed since it was written; not overwritten`), the old kind's output stays, and the next save tries again — where directory mode overwrote it. The startup write, and a source's first write, overwrite as before. An explicit `-o` names the output whatever the kind, as before.

- **BREAKING (CLI): `mds build <dir> --out-dir` keeps a stale `.md`, and removes a stale `.json` only when mds wrote it (#160).** When a source's kind had changed since the last build, a directory build with `--out-dir` or `build.output_dir` removed the other kind's file of its name whatever it held: a hand-written `out/x.json` beside the `out/x.md` a Markdown template now writes, or the `out/x.md` of a template edited into messages. Now a stale `.json` is removed only while it holds exactly what mds writes for a messages output — the same bytes, read no further than 10 MiB — and a stale `.md` never; anything else at that name, a symlink, a FIFO or a directory included, is kept with one warning (`warning: kept stale output <path>: not proven to be written by mds`, `warning: kept stale output <path>: mds never removes a Markdown file`; none under `--quiet`), and the build exits 0 — where a live symlink, a FIFO, a socket or a device there was removed, a dangling symlink was left without a word, and a directory there was a warning that it could not be removed. A symlink below the out-dir, which was followed, is refused (`could not remove stale output <path>: refusing to follow a symlink at <directory>`, `mds::io`, exit 2). The stale file is the one beside the output just written — `out/a.b.md`'s is `out/a.b.json` — where a change of kind of `a.b.mds` removed `out/a.json` or `out/a.md`, the outputs of `a.mds`. A stale `.json` that cannot be read is `cannot read stale output <path>: <cause>`, and a proven one whose removal fails is still `could not remove stale output <path>: <cause>` (`mds::io`, exit 2). Beside its sources a directory build looks at no other-kind file: there `a.b.mds` and `a.mds` both name their output `a.md` or `a.json`, and a build that wrote `a.mds`'s `a.json` removed it again once `a.b.mds` compiled to Markdown — `Compiled to src/a.json`, exit 0, and no `src/a.json`.

- **BREAKING (CLI): `mds lint <dir>` counts a source file over the 10 MiB cap as resource-limited under `--format human` and exits 3, as `--format json` and a file argument already did (#309).** The human report read each file before linting it and counted a read refused for size under "with errors" — `0 clean, 0 with warnings, 1 with errors, 0 resource-limited`, exit 2 — though it showed the file's `mds::resource_limit` error. The error shown is unchanged, and the other files are still linted. A file over the cap is now `mds::resource_limit`, exit 3, in every mode and format: a report, `--fix`, `--fix --check` and `--fix --diff`, as a file argument or as a directory's entry. A directory's human report also loads each file's `mds.json` before reading the file now, as a file argument and `--format json` already did, so a configuration that cannot load is reported, `mds::io`, exit 2, for a file that cannot be read or is over the cap as well; a warning about the `mds.json`, such as an unknown rule name, now prints before such a file's error, and prints even when no file under that `mds.json` can be read.

- **BREAKING (CLI): `mds lint --vars <file>` exits 3 for a vars file over the 10 MiB cap (`mds::resource_limit`), as `mds build --vars` does and as `mds lint` does for a source over the cap (#309).** It exited 2.

- **BREAKING: the Node.js floor is 22.12.0 for `@mdscript/mds`, `@mdscript/mds-wasm` and the bundler packages (#483).** The `engines` field was `>=22.0.0`. The WASM binding for Node.js now loads a small ES module with `require`. Node 22.0 to 22.6 fail at load with `Unexpected token 'export'`. Node 22.12.0 is the first Node 22 release where `require` of an ES module is on by default. The packages are `@mdscript/bundler-utils`, `@mdscript/vite-plugin`, `@mdscript/rollup-plugin`, `@mdscript/webpack-loader` and `@mdscript/rspack-loader`. `@mdscript/mds-napi` keeps `>=22.0.0`, because the native addon does not load that module.
- The WASM build gives one codegen unit to every crate (#491). On the same source, the `@mdscript/mds-wasm` binary is 54,972 bytes (6.5%) smaller in CI: 790,820 bytes raw and 329,259 bytes gzipped. The native addon, the Python wheels and the CLI do not change.

### Removed

- **BREAKING (Rust API): `mds::fix::apply_fixes` is removed (#304).** It was deprecated since 0.4.0; use `mds::fix::apply_fixes_incremental`, which applies the same reverify gate batch-first and then retries each edit on its own, so its closure must be `Fn` rather than `FnOnce` and it can return `FixOutcome::PartiallyFixed` (a `_ => {}` arm silently discards that). The six ADR-004 reverify-gate regression tests that ran only through `apply_fixes` now run against `apply_fixes_incremental`.

### Fixed

- A nested `@for` over the variable of an outer loop failed validation with `mds::type_error`, `expected array for @for loop, got null`. Examples are `@for cell in row:` inside `@for row in rows:`, and `@for x in v:` inside `@for k, v in obj:`, also in a `@define` body. These templates now compile, check and lint. An inner loop over the key of `@for k, v in obj:` still fails before evaluation, now with `got string`. If an item is not an array at run time, the evaluation fails as before. The error is `mds::type_error` (for example `got number`), or `mds::syntax` with the key-value hint for an object. This error has no span, as for a `@define` parameter (#489).
- In a source map, a `@define` call in an `@if` or `@elseif` condition, or in a `@for` iterable, moved the segments of the body that follows it. The call also added segments for text that is not output, and a `sources` entry for its file or for a file that its body includes. Examples are `@if f():`, `@if a && f():` and `@for x in split(f(), ","):`. Such a call now adds no segment and no `sources` entry, and the body segments keep their positions. A `@define` call in a call argument now adds no segment of its own either. So `{{ f(g()) }}` maps the body of `f` at the interpolation, and `{{ upper(f()) }}` maps to one segment at the interpolation, as other built-in calls do. The output text does not change (#486).
- `mds watch` on a file missed an edit of the entry or of the `--vars` file after a case-only rename of that file. An example is a rename of `Main.mds` to `main.mds` on a case-insensitive volume, the default on macOS and Windows. With the default `--poll-interval`, the rebuild came one poll tick late. With `--poll-interval 0`, the rebuild did not come. Now the event of the edit starts the rebuild. On a case-sensitive volume, an edit of a different file whose name differs only in case still starts no rebuild (#481).
- Memory for `@define` captures now grows linearly with the number of declarations in a module.
- Python function errors escape unknown keyword names with the shared wire escaper. A lone surrogate appears as U+FFFD characters (#421).
- napi option-conversion failures now throw `mds::invalid_options`, with prefix `invalid options: `, `invalid options.vars: ` or `invalid options.rules: ` (#422). Converter details use the shared wire escaper; a pending JS exception passes through unchanged.
- A BigInt in napi `vars` or `rules` stopped the Node.js process. It now throws `mds::invalid_options`, `invalid options.vars: InvalidArg, typeof BigInt value could not be deserialized` (`options.rules` likewise). A value nested deeper than 1024 levels, or with more than 1,000,000 entries, is refused with the same code and prefix (#479). **BREAKING (WASM): the WASM binding refuses the same values with the same messages (#483).** Before, WASM read a BigInt in the i64/u64 range as a number, so the compile succeeded. WASM had no nesting limit and no count limit. Now no BigInt reaches the compiler as a number on either binding. The two bindings still differ in these cases:
  - `vars: 1n` or `rules: 1n` (the option itself is the BigInt): each binding gives its own text. Native gives `options.vars must be a plain object, got unknown`. WASM gives the BigInt text above.
  - WASM reads each value once. A getter that gives a string first and `1n` later compiles as the string on WASM. Native refuses it with `a value changed while it was read and could not be deserialized`. A getter that gives `1n` on its first read is refused on both bindings.
  - A getter or a Proxy trap that throws gives `mds::invalid_options` on WASM, with `invalid options.vars: InvalidArg, a value could not be read`. Native passes the exception of the caller through.
  - A `Map` is an empty object on both bindings. Before, WASM read its entries.
  - Native refuses a BigInt that an object inherits through its prototype. WASM reads own enumerable keys only, so it does not see that BigInt.
- A not-MDS import error now points at the importer's directive line on native and WASM. An entry error and a frontmatter `imports:` error stay without a location (#423).
- Re-export errors (`@export … from`) for a missing or not-MDS file now point at the importer's directive line (#423). Native and WASM match `@import` errors.
- **Security:** on the native filesystem, an entry, `@import`/`@extends` target or base directory whose resolved path is not valid UTF-8 — reachable through a symbolic link into a directory whose name is not, which Linux allows in a checked-out repository — is refused (`mds::io`, `resolved path is not valid UTF-8: "<path as written>"`). `NativeFs` used to key it by its lossy form, which replaces each invalid sequence with U+FFFD and so names a different, valid-UTF-8 path: every check — symlink, root containment, forbidden characters — ran on the real path, and the file then read was the "twin", which could itself be a symbolic link to any file on the host. The key is now the resolved path's exact UTF-8 form or nothing. `@mdscript/mds`'s WASM backend, whose file pre-scanner follows a symlinked directory since #408, refuses such a path with the same error and never reads the twin either; it refuses as soon as it resolves the directory, before it looks at the file, so of several faults there it can report this one where the native backend reports another (listed with the other remaining differences on `buildModulesMap`) (#414).
- A string compile, check or lint whose base directory is a filesystem root (`/`, or a Windows drive root) failed with `cannot resolve path /: file not found: /` before touching the filesystem — the root has no final path component for the symlink check to inspect — and now resolves from that root, never from the current working directory (#371). Affected: `mds::compile_str_with`/`check_str_with`/`lint_str_with`; CLI stdin (`mds build/check/lint -`), whose base directory is the process's working directory; the napi and Python bindings' `basePath`/`base_path`; and a native `@mdscript/mds` string compile with no `basePath` in a process whose working directory is `/` — the case the release pipeline's Alpine load test hit, since `node:22-alpine` sets no `WORKDIR`. `mds fmt` on a file directly under a filesystem root no longer silently downgrades its safety gate to the weaker structural-equivalence fallback: the compile-and-diff check runs, as for any other file.
- On a case-insensitive volume (the macOS default, and NTFS on Windows), an `@import` or entry path whose case differs from the file's on-disk name — `./Header.mds` for `header.mds`, `mds build Entry.mds` for `entry.mds` — no longer fails with a false `symlinks are not allowed in imports` error. Symlink detection now reads the file type of the final path component instead of comparing its canonical path with the path as written, so a real symbolic link (and, on Windows, a junction) is still refused under any spelling. The module is keyed by its on-disk spelling, so importing one file under two spellings loads it once. The `@mdscript/mds` WASM backend's `compileFile`/`checkFile`/`lintFile` had the same false positive in their JS pre-scanner (`… resolved to unexpected location … — possible symlink`) and now apply the same rule: the final component is judged by its own file type, so a real symlink (and on Windows a junction) is still refused under any spelling; a symlinked parent directory is followed, as the native backend follows it; and containment in the project root is checked on the canonical path. Its virtual filesystem resolves imports by name, so on POSIX an import whose own path names a symlinked directory and leaves it through `..` (`./link/../x.mds`) — which the native backend resolves beside the link's target, and the engine beside the link — is refused (`mds::import`, `import path leaves a symlinked directory through '..', which the WASM backend cannot resolve: "<path>"`) rather than compiled from a file the native backend never reads; Windows applies that `..` lexically on both backends, so there such an import compiles as on native. As on native, one file is one module whatever spelling reaches it — a case variant, or a path through a symlinked directory — keyed by its on-disk path below the project root, the other spellings mapped to it through the engine's `moduleAliases` (#408, #414).
- `@mdscript/mds`'s WASM backend (`compileFile`/`checkFile`/`lintFile`) reports a missing entry file or import — including a case-mismatched spelling on a case-sensitive volume, a directory that does not exist, and a path running through a regular file where a directory is expected — as the native backend does: `mds::file_not_found` with the message `file not found: <path as written>`, with a `span` on the `@import` or `@extends` directive that names a missing module, and a missing frontmatter import as `mds::import`, `import error: file not found: "<path>" (in frontmatter imports[<i>])` (#414). So is every other path it cannot resolve — a symlink loop, a name too long, a directory that cannot be searched — as the native backend reports them, and a file that resolves but cannot be read is `mds::io` (`cannot read <path as written>: <errno name>`, e.g. `EACCES`; the native message names its root-relative path and the OS error text instead). Its JS pre-scanner used to surface Node's raw, uncoded errors (`ENOENT`, `ENOTDIR`, `ELOOP`, `ENAMETOOLONG`, `EACCES`, …), which named the absolute resolved path — with the raw characters of a hostile-named working directory in it. Its own refusals now carry the native error too, keyed on the path as written: a symlinked entry or import is `mds::import` (`symlinks are not allowed in imports: <path>`), an import outside the project root is `mds::import` (`import path escapes project directory: "<path>"`), and a module that is not a regular file is `mds::io` (`cannot read <path>: not a regular file`) — they were uncoded `security: …` errors naming the absolute resolved path. The pre-scanner checks an import's containment before it touches the filesystem, so a MISSING file outside the project root is refused as escaping it where the native backend reports `file not found` (#408).
- On Windows, the `dependencies` of a native compile — the Rust `CompileResult`, the napi and `@mdscript/mds` native-backend `compile()`/`compileFile()` results, and Python's `CompileResult.dependencies` — no longer carry the verbatim `\\?\` prefix that path canonicalization adds: `\\?\C:\…` is reported as `C:\…` and `\\?\UNC\server\share\…` as `\\server\share\…`. A path the conventional form cannot name exactly — longer than `MAX_PATH`, or with a component such as a reserved device name (`CON`, `nul.txt`) or a trailing dot or space — keeps the prefix. `mds watch` keeps comparing dependencies in canonical form. The CLI's own status lines and error messages carried the same prefix whenever a canonicalized `--out-dir` (directory-mode `build`/`watch`) reached a `Compiled to …`, `Removed stale …`, or `atomic_write_file` I/O error message; they now show the conventional form too, through a new public `mds::display_native_path` (a no-op off Windows) that the CLI's single path-display choke-point, `safe_path`, now routes every status-line path through (#409).
- An error raised inside inherited `@extends` content is reported against the file it is written in — the base template or the child — with source maps off and for an extending module reached through `@import`, as it already was with source maps on: an inherited `mds::type_mismatch` carried no span and now carries one on the base, so the serialized error no longer depends on the source-map option. On the native backend, a validation error in inherited content (e.g. an undefined variable in a base default block) also named the base by its absolute path — in the CLI's rendered frame and in `MdsError::source_name()` — and now names it root-relative like every other diagnostic (#114).
- In a messages-mode `@extends` chain, an error in inherited content — orphan text outside every `@message` (`mds::mixed_content`) or a cross-type comparison — is reported against the base template it is written in. The whole chain was evaluated against the child's source, so the span landed on an unrelated line of the child, or, when the base offset ran past the child's end, carried no source at all (#115).
- **Security:** the 50 MiB output cap (`MAX_OUTPUT_SIZE`, 52,428,800 bytes) is checked before every append to an output buffer instead of once a node has finished. A `@for` loop — at the top level, nested, inside a `@define`, a `@block` or a text-mode `@message`, in an `@extends` region or in an imported module — built its entire output before the check could see it, so a small template whose loop output far exceeded the cap first allocated memory for all of it: on the native surfaces memory in proportion to the whole loop rather than to the cap, and on the WASM backend, once the output outgrew linear memory, a WebAssembly trap (`RuntimeError: unreachable`) with no `mds::` code. The loop now stops on the pass whose output would cross the cap, with the same `mds::resource_limit` error (`output exceeds maximum size of 52428800 bytes`, CLI exit 3) on every surface, and a buffer's reserved capacity never grows past the cap either (doubling took it to about twice the cap). `replace()` likewise computes its result's length before allocating it: a call whose result would pass the cap — a one-character search replaced by a long string over many matches — fails with its own `mds::builtin` error (`replace() output exceeds maximum size of 52428800 bytes`) without building the result, where it used to build the whole result, however large, and only then measure it; a result that fits is allocated once, at its exact length. Both messages are unchanged, but a template whose output crosses the cap before evaluation reaches some other error now reports the cap. The cap applies per buffer: function results and imported modules can hold separate buffers. The compile memory budget bounds them together (#415, #420).
- **Security:** a source-mapped compile of an `@extends` chain copied the source text of a region's file once for every spliced region — every top-level node of the root base is a region of its own — so its cost grew with the square of the base's size, and a small template could stall a build, a dev server or a bundler plugin (a base of 262,144 one-line interpolations: 68 s with source maps on, 0.6 s with them off, in a debug build). The source-map builder now registers each file as the module's own shared source text, looks registered files up through a key index, keeps the source remap of an `@include`d module for the whole compile — so K includes of one module, in a loop or at several sites, look its files up once — and stops splicing an included module's segments once the 1,000,000-segment cap has already discarded the map; that compile now takes about 1.2 s, and every emitted source map is byte-identical. A file registered by an `@include` splice now keeps the root-relative display path it was loaded with: the builder used its absolute canonical key as the display name, which a later diagnostic in an `@extends` region of that file would have printed (CWE-209). No released version reached that path — an included module's map never carried a file that owns an `@extends` region — but #412's source-mapped `@include` of an extending module would have (#416).
- An `@include` of an extending module is source-mapped. With source maps on, an imported module that declares `@extends` now records its spliced regions as a direct compile of it does, so each byte it contributes through `@include` maps to the root base, intermediate or child file that wrote it; that text used to carry no mappings at all, while the same `@include` of a standalone module was mapped. Compiled output is unchanged. The importer's map now lists those files and, with `sourcesContent` on, embeds their text, and the `sourcesContent` ceiling covers those files too. The compile memory budget (#488) is reached before that ceiling. The segment-cap warning for an imported module now says what happens — `source map segment cap (1000000 segments) exceeded in imported module '<file>'; text included from it is left unmapped in the source map` — where it said `no source map will be generated` although the importer's map was still produced, and an imported extending module whose map passes the cap now gets it too. For a string compile that `@extends` a base, `sources[0]` is the chain's root base and the string's `input.mds` label follows it, as before; the READMEs said `sources[0]` is always `input.mds` (#412).
- **Security:** `mds::not_mds` (`not an MDS file: …`) named the file by its resolved key, which on the native filesystem is its canonical absolute path — the home directory, the project's location, macOS's `/private` prefix — wherever it was raised: `mds build`, `mds check` and `mds watch` on a file argument; napi's and `@mdscript/mds`'s native-backend `compileFile`/`checkFile` and Python's `compile_file`/`check_file`; and an `@import`, `@export … from`, frontmatter import or `@extends` parent or grandparent naming a file that is not an MDS file (CWE-209). It now names the path as the caller typed it — the entry path as passed, or the string as written in the template — escaped with `mds::escape_path_for_message`, like the other path errors (#265); an import through a virtual filesystem is named as written too, not by the key it normalizes to. `mds watch <file>` now compiles its entry by the path as typed, as `mds build` does, so every error about the entry names it that way; the watched directories, the output path and change detection still use the canonical path, a rebuild is refused (`mds::io`, `watched entry now resolves to a different file: "<path>"; restart mds watch to follow it`) once the path as typed leads to a different file than the one being watched — a symlinked directory on it retargeted — instead of compiling that file, and a `.md` entry that declares `type: mds` still compiles. When the working directory `mds watch` was started in is deleted and recreated at the same path, as a `git checkout` that removes and restores it does, the watcher moves back into it before the next rebuild, so an entry, a directory argument such as `.`, `--vars` or `-o` typed relative to it resolves again; a relative `--vars` or `-o` used to fail every rebuild until `mds watch` was restarted. The file argument check of `mds fmt` and `mds lint`, which already named it as typed, escapes it too in its `file not found`, `not an MDS file` and `cannot check` messages. `@mdscript/mds`'s WASM backend names a non-MDS entry as typed too — its file pre-scanner named it by its key below the project root — with the native error's code, message and help, and, like the native resolver, refuses such a file before following any import-like line in it (it reported the missing import instead): the pre-scanner runs the resolver's own check, `mds::check_module_type`, through the `preflightModule` export, after the bytes checks and before it scans the file for imports (#417).
- **Security:** a `rules` key or severity that napi or WASM names in its options error reached the message raw, so a rule name carrying ESC, LF or a bidi override could inject terminal escapes into, or forge lines in, whatever prints the error (CWE-150, CWE-117). The name and the value are now escaped as the message is built — by `mds::parse_rule_severities`, which reads a `rules` map and words its error for napi, WASM and Python alike — with `mds::sanitize_control_chars_wire`, the WIRE escaper of the diagnostic surfaces, which shows each control character, DEL and bidi/format hazard as a backslash, `u` and its four hex digits and leaves TAB raw. Python's `rules` errors, which showed the name and the value as a Rust debug string, are built by the same function, so all three show them identically. The text of a conversion error that an `mds::invalid_options` message wraps reached the message raw as well, and is now escaped the same way: WASM's `invalid options.rules: …`, `invalid options.vars: …`, `invalid options.modules: …` and `lintVirtual`'s `invalid modules: …`, which quote a Symbol's description, and Python's `invalid rules: …`, `invalid vars: …` and `invalid modules: …`, the `CompileResult(…)`/`LintResult(…)` constructors' `invalid … state: …` and `LintFileReport(…)`'s `diagnostics must be …`, which quote a class name. An unknown option key is escaped the same way in both forms of its message — `unknown option key "<key>"` and `unknown option keys: "<key>", …` — by mds-core's `format_unknown_keys_error` (which napi, WASM and `reject_unknown_json_keys` use) and by `@mdscript/mds`'s own options check, which runs before any backend sees the options; both showed the key raw, and their messages stay byte-identical for any key that is valid Unicode. The `rules` error text of napi and WASM changed to the one wording all three bindings now share, which names the map as their caller writes it — `options.rules` on napi and WASM, `rules` on Python: `<map>["<name>"] must be a severity string, got <type>` and `<map>["<name>"]: unknown severity "<value>"; expected "off", "info", "warn", or "error"`. napi and WASM ended the unknown-severity message with `valid values are "off", "info", "warn", "error"`, and Python's type error read `must be a string`. Apart from that wording, escaping changes a napi or WASM message only where the name or the value holds a character the WIRE escaper escapes, and a Python message also where it holds a character Python's debug string escaped — a quote, a backslash, TAB, a non-ASCII space, a combining mark, or an invisible, private-use or unassigned character (#418).
- `mds watch .` — and `./`, `..` and `sub/..` — watches the directory it resolves to; it failed with `file not found: .`, because `watch` checked a directory argument with the file check, which needs a final path component. Directory mode now takes its argument through the check the other directory-mode subcommands use (see **Changed**). An `mds.json` load error under `mds watch` — `invalid mds.json at …`, `mds.json at … is too large`, `invalid UTF-8 in …`, `cannot read …` — names the file by the path the input reaches it by (`./mds.json`, `sub/../mds.json`), escaped, in file and directory mode alike, as `build`, `fmt` and `lint` already did, instead of by its canonical absolute path (#413).
- `mds build` and `mds watch` no longer write a compiled output over the entry file itself. A `.md` entry that declares `type: mds` compiles to Markdown, and its default output — the entry's name with its extension replaced by `.md` — is the entry: `mds build page.md` replaced the source with its compiled form and exited 0, and the next build failed, since the compiled text no longer declares `type: mds`. `--out-dir` or `mds.json` `build.output_dir` naming the entry's directory did the same, and so did `-o` naming the entry — whatever its extension, `.mds` included, and however it is spelled: through `..` (after a directory that does not exist yet too, as in `-o newdir/../page.md`: the write would create `newdir` and come back out of it), a case variant on a case-insensitive volume, or a symlinked directory leading back to it. Every such output is now refused before anything is written or any directory created (`mds::io`, exit 2, `output would overwrite the entry file: "<entry>"; write it elsewhere with -o <file> or --out-dir <dir>`, the entry named as typed), and the `-o` extension-mismatch warning (`… writing to '<path>' anyway`), which announces a write, is not printed for it; the two paths are compared as the files they name. `mds watch` in file mode refuses it at startup, and on a rebuild — reachable when a failed startup compile left the default path in place — reports the refusal and keeps watching. Directory mode is unaffected: it compiles only `.mds` files, whose outputs are `.md` or `.json`. `mds watch` in file mode also refuses at startup an output route that fails to resolve — `mds.json` `build.output_dir` with a `..` component — with the error `mds build` gives for it (`mds::io`, exit 2, `mds.json output_dir '<dir>' must not contain '..' components`), whether or not the startup compile succeeds, and writes nothing. It used to report the error once and then write every rebuild to stdout (`Recompiled <stdout>`); after a failed startup compile it did not report the route error at all. Directory mode already refused that route at startup (#425).
- `mds build` and `mds watch` no longer write a compiled output, or a `.map` sidecar, over an MDS module: a `.mds` file, or a `.md` file whose frontmatter declares `type: mds`, either of which a template can import. `mds build a.mds` beside a module `a.md`, `-o` naming one (`-o LIB.MD` too, which on a case-insensitive volume names `lib.md`, and on Windows `-o "lib.md."` and `-o "lib.md "`, which name `lib.md` there, and a name in NTFS stream syntax, `-o "lib.mds::$DATA"`, which names `lib.mds` itself — on Windows any file name holding a `:` is now refused, `cannot write <path>: invalid filename`), `-o` naming any `.mds` file (`mds build a.mds -o b.mds`, or a template read from stdin with `-o lib.mds`, which replaced the source), a directory build — beside its sources or below `--out-dir` — and `mds watch` at startup and on every rebuild, in file and directory mode, replaced the module with the compiled output and exited 0, breaking every template that imports it. The module is now refused and left as it is (`mds::io`, `cannot write <path>: refusing to replace an MDS module (an output that declares type: mds is a generated module, and is rebuilt from its source)`, the path as its `Compiled to` line would name it): `mds build` given a file exits 2, given a directory goes on with the other sources and exits 2, and `mds watch` reports the refusal, keeps watching and retries on the next rebuild. An output whose own frontmatter declares `type: mds` — a template that generates a module — is a module itself and replaces one: it rewrites its own output on every build and rebuild, and a module written by hand at its output path too. A `.mds` file at the output path is a module by its name and is never read; a `.md` file there is read just before the rename, in the directory the write walked to, and one that cannot be read is refused too (`cannot write <path>: cannot tell whether it is an MDS module: <cause>`). Nor is an output written over a file the run reads: `mds build chat.mds --vars chat.json` — a messages template, whose output is `chat.json` — replaced the `--vars` file with the compiled messages and exited 0, and `mds watch` did the same at startup and then failed every rebuild reading an array as its vars; `mds.mds` beside `mds.json` replaced the project config; and `-o` naming a `.mds` module the template imports replaced it (now refused as an MDS module) — in file and directory mode, `--out-dir` and stdin input included. A directory build or watch also replaced the `mds.json` nearest a source (`sub/mds.mds`'s messages output `sub/mds.json` under `mds build .`), which `mds build sub/mds.mds` refuses. The entry, the modules its compile imported, the `--vars` file, the `mds.json` in force and, in directory mode, the `mds.json` nearest each source are now compared with the file at the output path just before the rename, by device and inode on Unix — so a hard link to one of them is refused too — and by canonical path on Windows, and a match is refused the same way (`cannot write <path>: refusing to replace a file this run reads`). A hard link to the entry, named by `-o`, used to be written; it is refused now — on Windows only when the entry is a `.md` file that declares `type: mds`, which makes the link a module. Any other file is written over as before (#425). In directory mode, this input rule applies per source: its own compile's entry and imported modules. The `--vars` file and the `mds.json` files named above count too. A generator may replace a module that another source of the same directory run imports. A source compiled before the generator reads the module as it was.
- `@mdscript/mds`'s WASM backend (`compileFile`/`checkFile`/`lintFile`) throws its file pre-scanner's errors with the `help` the native backend attaches to the same error: a missing entry file or import (`mds::file_not_found`) carries `check the file path and ensure the file exists`, as the native error does, and the pre-scanner's `mds::import` and `mds::io` refusals carry none, as the native ones carry none. Each refusal listed here now carries the native error's code and message — they were uncoded, with messages of their own: an entry path or import of more than 256 segments, now counted as written, before `..` could take it out of the project (`mds::resource_limit`, `import path exceeds maximum segment count (256): "<path>"`); an import chain one module deeper than 64, refused where native refuses it (`mds::import`, `import depth exceeds maximum of 64 (possible deep chain)`); a graph of more modules than the engine takes, the entry plus 256 (`mds::resource_limit`, `module count exceeds maximum of 256 modules besides the entry`, which also admits the 257th module it used to refuse); a file over the engine's 10 MiB per-file cap, now checked on its own before the aggregate (`mds::resource_limit`, `file too large (<n> bytes, max 10485760 bytes): <root-relative path>`); an import or entry path ending in `..`, which names no file (`mds::file_not_found`); an import of `./`, which names the importing module's own directory (`mds::io`); and the virtual key refusals of `normalizeVirtualKey`. The native backend now refuses an import ending in `..` (`../`, `./sub/..`) as not found on Windows too, as on every other OS; there it opened the directory the `..` leads to and failed with `mds::io` (`cannot read .: Access is denied. (os error 5)`). The aggregate-size guard — 10 MiB for the entry and its imports together — is the WASM backend's own and has no native counterpart (`mds::resource_limit`, `aggregate module size exceeds maximum of 10485760 bytes`). Of several faults the pre-scanner reports the one the native backend reports: it still reads modules concurrently, but checks them in the native resolver's order — depth first, each module's imports in order — where it used to report whichever read failed first. An entry path typed through a symlinked directory and back out with `..` (`link/../page.mds`) now names the file the native backend compiles — on POSIX the OS applies the `..` after the link — where the pre-scanner resolved it lexically and compiled the file beside the link (on Windows, which collapses `link\..` lexically before it follows the link, both backends compile the file beside the link). One difference is deliberate and documented on `buildModulesMap` with the others that remain: an import of a MISSING file outside the project root is refused as escaping it, where the native backend reports it not found, since the pre-scanner decides containment before it looks at the file. A module whose bytes are not valid UTF-8 is refused with the native `mds::io` error (`invalid UTF-8 in <root-relative path>: <reason>`), an incomplete sequence at the end included — the pre-scanner decoded it with Node's lossy decoder and compiled U+FFFD in place of each invalid sequence; the engine's new `preflightModule` export checks each file's bytes as the native backend does and decodes them, a leading byte-order mark kept. A project rooted at the filesystem root — an entry directly under `/`, or a drive root, with no `.git` or `.mdsroot` marker above it — compiles as on native; it was refused with an uncoded `security: project root cannot be filesystem root`, which a missing entry there got too instead of `file not found`. A refusal raised while an import is resolved now carries the context the native backend gives it: a missing module imported by `@import` or `@extends` points at that directive (`span`: its line, with the byte offset, line and column native reports), and one reached through a frontmatter import is `mds::import`, `import error: file not found: "<path>" (in frontmatter imports[<i>])`; an `mds::import` refusal of a frontmatter import — escaping the project, a symlink — gains ` (in frontmatter imports[<i>])`, as on native. In an `@extends` chain, a base template's own imports are checked before its own `@extends`, the order native resolves a base in, so of several faults there the pre-scanner reports the one native reports. Every module is now keyed by its canonical path below the project root, as the native backend keys it: an entry or import that spells a file in another case than its on-disk name — `MAIN.mds` for `main.mds` on a case-insensitive volume — or reaches it through a symbolically linked directory is the one module the native backend compiles, named by its on-disk path in `dependencies`, `sourceMap.sources`, a lint result's `file` and a cycle's text, where 0.4.4's pre-scanner refused such a spelling as a possible symlink (#408). An import made from a module reached through a symbolically linked directory — its `../x.mds` — resolves from the link's target, as on native; an import whose own path names a linked directory and leaves it through `..` (`./link/../x.mds`) is refused on POSIX (#408), and on Windows compiles the file native compiles. A module's on-disk name is checked for forbidden path characters, as native checks it, however the import spelled it (#414).
- **Security:** a file over the 10 MiB per-file cap (`MAX_FILE_SIZE`) is refused without being held in memory whole. The native filesystem backend read a module — an entry, an `@import`/`@extends` target, the entry `mds::lint` re-reads — whole and only then checked its size, so a module of any size, or a FIFO fed without end, was allocated first; so was a `--vars`/`load_vars_file` file, and the CLI's `mds.json` against its 1 MiB cap. `@mdscript/mds`'s WASM backend checked a module's size when it opened it, then read the whole file, so one that grew after the check was read whole and handed to the engine. Each now takes the size from the opened file — one over the cap is refused unread, as before — and reads no more than one byte past the cap. A module that grows past it while it is read is refused as `file too large (<cap + 1> bytes, …)`; the `--vars` file and `mds.json` keep their own messages (`vars file exceeds maximum size of 10485760 bytes: <path>`, `mds.json at <path> is too large (<n> bytes; maximum is 1 MiB)`), and error codes and texts are otherwise unchanged. A file of exactly the cap still compiles on both backends. A module that is not a regular file — a directory, a FIFO, a device such as `/dev/zero`, a socket — is now refused before it is opened, on both backends, as `mds::io` `cannot read <path>: not a regular file`: the native backend opened it, so an entry or `@import` naming a FIFO nobody writes to blocked `mds build`, `check` and `watch` (the WASM backend blocked opening it too), a device was read to the cap and refused as too large, and a directory failed with the operating system's error text (`EISDIR` on the WASM backend). The CLI reads stdin (`mds build -`, `check -`, `fmt -`, `lint -`) to the same bound, and refuses more with its own message (`stdin input exceeds maximum size of 10 MiB`); it could reserve about 1.6 times the cap. A build without `--source-map` reads only the first bytes of an existing `<output>.map` and deletes it only when they are exactly the ones a sidecar mds wrote for that output starts with (`{"version":3,"file":"<output>",`); it no longer opens one that is not a regular file (a FIFO there blocked the build), and leaves anything else in place with its warning — a map formatted by hand with the same fields, which it used to delete, and a file that is not JSON, which it used to leave without a word (#428).
- An error the CLI renders no longer panics it when part of the error cannot be formatted — a `Display` implementation that returns an error, in the message, code, help, URL or a cause, or a source excerpt that cannot be read once the frame has started. The CLI used to exit 101 with a Rust panic message in place of the error. Now a code, help or URL that cannot be formatted is left out, a message or cause that cannot be formatted reads `(this text could not be formatted)`, and when the frame itself cannot be rendered the error is printed as plain text — its code, message and help, escaped as in the frame (#157).
- **Security:** a panic in the CLI printed Rust's panic message on stderr — `thread 'main' panicked at` with the source file, line and column of the build, then the panic's message, which can carry a template author's text, a raw control character or an absolute filesystem path (CWE-209, CWE-150); with `RUST_BACKTRACE` set, a backtrace followed, unescaped. A panic now prints exactly two fixed lines, `mds: internal compiler error` and where to report it, and the run exits 101 as before; with `RUST_BACKTRACE` set to anything but `0`, the backtrace follows with every line escaped, and still without the message. A panic on a thread other than the one running the command used to end that thread alone, and the command carried on without it; it now ends the process with the same text and exit 101, as does a second panic while the first unwinds, which aborted — a panic in `mds watch`'s file-event callback or Ctrl-C handler, each on a thread of its own, included. A panic compiling one file no longer ends a directory run or a watch session: under `mds build`, `check`, `fmt` and `lint` given a directory, that file counts as failed, the run goes on with the other files, and it exits 101 once it has finished; `mds watch` takes it as a failed compile, keeps watching — the next edit rebuilds — and exits 101 when stopped. Only the compile, format or analysis of a file is caught, never a write. `mds lint --format json` records such a file as the error `{"code": "mds::internal", "message": "internal compiler error", "help": null, "span": null}`, a directory's entry counted under "with errors", and the text is the panic's one report everywhere else (#389).
- A write or a removal by `mds build`, `mds watch`, `mds fmt`, `mds lint --fix` or `mds init` followed a symbolic link below its anchor, and so wrote or removed a file outside the output location. Every write and every removal now stays below its anchor and refuses a link there. The **BREAKING (CLI)** entries for #160 above list each refusal (#160).
- An error message or a status line of the CLI named a path by its canonical absolute form, such as the home directory or the location of the project. A cause from the operating system or from a library could also carry a path, such as the temporary file of a write. The CLI now names a path as it was typed or found, and a cause names no path. The **BREAKING (CLI)** entry for #390 above lists the lines and the form each uses, and spec §7.10 holds the table (#390).
- `mds lint --fix` fixes a partial — a file whose name starts with `_`, as a file argument or in a directory — as it reports it. The fix pipeline lints each candidate source again before it accepts it, and it linted the candidate under the internal name `input.mds`, which is never a partial: `unused-function`, `unused-import` and `unused-variable`, which stay quiet for a partial, then fired on the candidate, and the fix was refused as one that adds a finding (`fix rejected: Reverify produced new untargeted diagnostics: ["unused-variable"]. Edit reverted.`), leaving, say, an unreachable branch in place; `--fix --check` and `--fix --diff` previewed the same refusal. A candidate is now linted under the name the file was linted under, through `mds::lint_str_named` (#179). Stdin, never a partial, is linted as before (#309).
- `mds lint --fix` frames the findings a fix leaves over the fixed source, for a file argument and an entry of a directory alike. Those findings come from linting the fixed source, but the human report framed them over the source as it was read, so one below a removed block showed another line's position and text: a `redundant-else` warning whose `@if` the fix moved from line 9 to line 6 was reported at `x.mds:7:12`, over the padding line that had been line 7. A fix that could not be written showed the findings it would have left the same way; they are now framed over the source it failed to write. The JSON `span` already indexed the fixed source; `mds lint --fix -` already framed its findings over the source it emits; `--fix --check` and `--fix --diff` still show the file's own findings, over the file as read (#309).
- `mds watch <file>` keeps the output its startup compile routed when the startup write fails. A messages template whose `.json` output could not be written at startup — a directory standing at its path, a directory it may not write to — had every later rebuild write its JSON into `<name>.md`, the route of a Markdown output, and `<name>.json` was never written; once the cause is gone the next rebuild now writes `<name>.json`. A startup compile that fails, whose output's kind is unknown, kept that Markdown route for the whole session too, so a template fixed into messages wrote its JSON into `<name>.md`; the first rebuild that compiles now routes the output by its kind, as every later rebuild routes it by its own (#160; an explicit `-o` names it whatever the kind). A route refused as the entry itself (#425) is not kept: a `type: mds` `.md` entry fixed into Markdown, which would write over the entry, and then into messages writes `<name>.json`. A failed startup write — to stdout under `-o -` too — also dropped the dependencies the compile had reported, so an edit to an imported partial did not rebuild the entry until the idle tick recompiled it, and under `--poll-interval 0` not until the entry itself changed; they are kept, so a dependency's directory that cannot be watched now ends the startup, as it does after a startup write that succeeds. Under an explicit `-o`, a failed startup write also repeated the warning that the path's extension contradicts the output's kind, measured against Markdown — a second time for a Markdown output, and wrongly for a messages output written to a `.json` path; the startup compile's warning, for the kind it produced, is now the only one (#257).
- `mds watch <dir>` retries an output its startup could not write. The startup compiled every source a second time to record what each output held, and recorded the output of a source whose write had failed — a directory standing at its path, an output directory it may not write to — as written, so once the cause was gone no rebuild wrote it until the source's content changed; saving the source unchanged now writes it. While the cause remains, every rebuild with a change in the directory compiles that source again and reports the failure again, as it already did after a rebuild whose write failed. Startup compiles each source once — a source whose compile panics prints the internal-compiler-error text once, not twice — and records only the outputs it wrote. A rebuild whose write fails now keeps the dependencies its compile reported, as startup does: it kept those of the compile before it, so a file outside the directory that the edit began to import was not watched, and editing it rebuilt nothing until a source in the directory changed (#257).
- `mds watch <dir>` watches the directory of a dependency outside the directory argument from the rebuild that first reports it — after an edit adds an `@import` of a file in a directory no source imported before — so an edit to that file rebuilds its importer at once. Only the idle tick armed such a directory, so under `--poll-interval 0` an edit to the file rebuilt nothing until a source in the directory changed. Likewise the rebuild after which no source imports from such a directory any more now unwatches it: only the idle tick did, so under `--poll-interval 0` every such directory the session ever imported from stayed watched — on Linux, inotify watches counted against `fs.inotify.max_user_watches` — for as long as it ran. A dependency directory outside the directory argument whose watch failed at startup was also taken for armed when it existed, so neither the idle tick nor a rebuild tried it again and only the idle tick's content check noticed its edits; it is now armed again by the next rebuild or idle tick, and the `failed to watch external dep dir` warning is printed once for as long as its watch keeps failing — again only after a watch of it has succeeded, or after no source imported from it for a rebuild and one does again — where every rebuild that still could not watch it repeated the warning. A rebuild also no longer looks at the directories it already watches: it checked that each still existed, one `stat` per directory per rebuild. `mds watch <file>` now also watches what a rebuild's compile read when that rebuild's output is refused as the entry; the refusal came first, so an edit to a dependency in a directory no earlier compile reported rebuilt nothing (#257).
- `mds watch <dir>` with a `--vars` file outside the directory argument no longer watches that file's directory again on every idle tick, nor the directory argument a second time on the first tick. Watching a path already watched is no no-op: on macOS it restarts the event stream, dropping the events that land meanwhile, and on Windows it opens another handle, never released, that delivers each event once more — one more for every tick of the session. Each directory is now watched once, and again only after it vanished and came back or its watch failed; a directory outside the directory argument that holds both the `--vars` file and a dependency is watched once, and stays watched when no source imports from it any more (#257).
- `mds fmt` and `mds lint --fix` rewrite a source on a macOS filesystem that refuses a full flush of the drive's cache (`F_FULLFSYNC`), such as some network volumes, where every rewrite failed: the file is then synced with a plain `fsync`, as its directory already was. A filesystem that refuses both still fails the rewrite (#160).
- `mds watch` no longer publishes the empty moment of a truncating save. An editor that saves by truncating a file and then writing it leaves the file empty for an instant, and a rebuild in that instant — at `--debounce 0` above all, but at any value — wrote an empty output and printed `Recompiled` for content nobody wrote, or reported an emptied import or `--vars` file as a compile error. A rebuild that finds a watched file — the entry, an import, the `--vars` file, in directory mode any source or dependency — empty where it had content now waits and prints nothing, in directory mode with the whole batch, until the file is written, or until one second after it was first found empty: a deadline no later event or truncation moves, kept under `--poll-interval 0` too. A rebuild already reading when the file was truncated, which read it empty, waits the same way if the file is still empty when the rebuild checks it after the read; one that failed on it reported the emptied import or `--vars` file as an error, then again on every event until the file was written. Known limit: if the save ends between the read and that check, the rebuild can still write the empty output once and print `Wrote an empty output: <file>`; the rebuild for the save's own event then writes the content. A file still empty then is compiled as it is, and a rebuild that empties an output it had written with content prints `Wrote an empty output: <file>` (not under `--quiet`) (#380).
- `mds watch` finds a file that was truncated while a rebuild ran, after the rebuild looked at it. Such a file — read whole before the truncation, or in directory mode not read by the batch — was taken in as empty when the rebuild ended. In directory mode so was the `--vars` file truncated while the session started, after the startup had read it, so the rebuilds of its own events published the empty output or reported the emptied `--vars` file. The next rebuild now finds it emptied and waits (#380).
- `mds watch <dir>` builds the sources that a `--vars` edit left unbuilt. A directory batch that changed the `--vars` file, or was held with one that did, now also compiles the sources created in it, which it left unbuilt. A batch the `--vars` file could not be read for is rebuilt with the next one, so a source created while the file was broken is compiled once it is fixed. A directory batch that changed the `--vars` file now also recompiles the sources whose last compile failed, which it left unbuilt until they were edited again (#380).
- `mds watch <dir>` rebuilds the sources that import an edited `.md` module below the root. Such a module is no longer compiled as a source itself, which wrote an output for it or reported an error for it (#380).
- `mds watch <dir>` rebuilds the sources that import an edited `.md` module from the edit's own event, below the directory argument or outside it. An event named a rebuild only for a `.mds` file, so an edit to a module — a `.md` file whose frontmatter says `type: mds` — rebuilt nothing until the idle tick found it, and under `--poll-interval 0`, which runs no tick, until one of the sources that import it was edited (#380).
- `mds watch <dir>` reports a `.md` module outside the directory argument that is edited into a plain `.md` only through the sources that import it. It was also compiled as a source of its own and refused under its own canonical path, beside the refusal of each importer, in every rebuild with a change that followed. It is no longer compiled, and the edit that makes it a module again still rebuilds its importers (#380).
- `mds watch <dir>` rebuilds with a `--vars` edit whose event was lost. The idle tick's content check looked at every source and dependency but not at the `--vars` file, so an edit to it whose event went undelivered — to an inotify queue overflow, or in the gap of a macOS event-stream restart — left every output compiled with the old values until something else rebuilt it; the tick now finds it as `mds watch <file>` already did, and recompiles every source with the file as it reads. A `--vars` file below the directory argument in a hidden directory or `node_modules/`, or below `--out-dir`, had every event dropped with the other paths there, so editing it rebuilt nothing; its events now rebuild (#380).
- `mds watch <dir>` looks for what it was not told of when the operating system says it lost events. An overflowed inotify queue, or a macOS event stream that must rescan, sends an event that names no path, and the watcher turned it into an empty rebuild and dropped it. A source created, a source removed, a dependency edited or a `--vars` edit in that gap was then found only by the idle tick, and under `--poll-interval 0`, which runs no tick, not at all. Such an event now makes the watcher look at once, as a recovery of the idle tick does, and rebuild with what it finds (#257).
- `mds watch <dir>` keeps watching the dependencies of a source whose compile fails in a rebuild for a `--vars` edit, or is held there because a file it read was emptied mid-save. That rebuild recompiled every source with their dependencies forgotten, so a dependency outside the directory argument that only such a source imported was dropped — its directory unwatched — and the edit that fixed the source was not seen until another change rebuilt it; a rebuild that is no `--vars` edit already kept them. A compile there that failed on a dependency emptied mid-save is now held as any other is, rather than reported (#380).
- On Windows, a write now replaces a file that another program holds open — an editor, a viewer, a virus scanner, the search indexer: a compiled output or `.map` sidecar of `mds build` and `mds watch`, a source `mds fmt` or `mds lint --fix` rewrites, and the starter `mds init --force` writes. The write moved its temporary file over the target with `MoveFileExW` alone, which fails while any other handle is open on the target, even one that shares it for delete, so the write failed (`cannot write <file>: … (os error 5)`), and `mds watch` reported the failure and wrote nothing until the next change. It now renames with the standard library's `rename`, which then replaces the file with POSIX semantics — on Windows 10 1607 and later, on a file system that supports them, such as NTFS — where the program holding it shares it for delete, as most do; one that does not still makes the write fail (#160).
- `mds watch --clear` clears the terminal just before the first line a rebuild prints, in file mode and in directory mode, and not before every rebuild. The clear never wipes a compile warning or a failure report of its own rebuild. A rebuild that prints nothing leaves the screen as it is: one whose output did not change, one held while a file is empty, and a successful rebuild under `--quiet` that writes a file. A held rebuild leaves its clear to the rebuild that ends the hold. Under `-o -` the compiled output on stdout counts as a line, also under `--quiet`. A panic's report is never preceded by a clear and never wiped by one (#380).
- `mds build` without `--source-map` says why it keeps a stale `.map` it does not remove, in the words of the stale outputs it keeps: `warning: kept stale map <path>: not proven to be written by mds` for a regular file that is not a sidecar mds wrote, and `warning: kept stale map <path>: not a regular file` for a directory, a FIFO, a socket or a device, which it never opens. Both were `warning: leaving <path> in place — not a tool-generated SMv3 map (version/file mismatch)`, a reason that was false for a directory or a FIFO (#160).
- `mds::compile`, `compile_file`, `compile_str`, `compile_str_with`, `check`, `check_str`, `check_str_with`, `compile_virtual` and `check_virtual` no longer panic when a write to stderr fails (for example, a pipe whose reader has exited). They print each warning to stderr; a failed write now stops the print, and the call returns its result, with the warnings still in it. The CLI and the bindings were not affected: they use the `*_collecting_warnings` variants, which print nothing (#435).

### Internal

- **Windows Rust CI (#147).** A new `rust-windows` job (`Rust — clippy, test (windows-latest)`) runs `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace --no-fail-fast` (doctests included) on `windows-latest`. It is listed in `scripts/verify-pr-checks.mjs`'s `EXPECTED_CONTEXTS` (Tier A+, now five entries), so the pre-merge verifier requires it, and it becomes the 16th required context in `main`'s branch protection when this change merges (procedure: `RELEASING.md` "Adding a required CI context"). The Windows gaps it surfaced are fixed rather than gated: symlink-creating tests use a cross-platform `make_symlink` helper (skipping only on an unprivileged Windows with `CI` unset, never silently; one copy per test compilation unit), `source_path.rs`'s platform-conditional component comparison is one shared `comp_eq`, and `dir_build.rs`'s `build_file` helper is `#[cfg(unix)]` like its only caller. 26 tests that were `#[cfg(unix)]` without needing to be now run on Windows too: the 24 that were gated only because they create a symlink — `crates/mds-cli/src/output.rs` (2), `crates/mds-cli/tests/{cli_build,cli_commands,cli_fmt,cli_source_map,cli_watch,dir_build,intrinsic_output,security}.rs` (20 across the eight files), `crates/mds-core/src/lib.rs` (1) and `crates/mds-core/tests/api_surface.rs` (1) — plus `cli_fmt.rs`'s `bad_utf8_exits_two`, whose invalid UTF-8 is in the file content, not its name, and `crates/mds-cli/src/lint.rs`'s `sort_key_sanitizes_control_byte_filenames`, whose control-character path is only built in memory. Every `#[cfg(unix)]` gate left in the touched files carries a one-line reason (Unix permission bits, chmod-provoked write failures, `SIGINT`, non-UTF-8 filenames built with `OsStr(ing)Ext`, control-character filenames Windows cannot create).
- **`apply_fixes_incremental` decomposed (#208).** The public function is now a 30-line pipeline over single-purpose private helpers — `precheck` (overlap, then empty plan, then sortedness), `RegressionGate` and `Verdict` (the reverify gate, built once per plan and judged against the full set of targeted rules), `splice_edit` (shared with `apply_plan_unchecked`), `apply_per_edit`, `summarize_rejections` and `fallback_cap_rejected` — with no behaviour change. New pins hold the exact overlap, sortedness, fallback-cap and joined-rejection messages, the per-edit residual semantics, and the batch-success-above-cap path.
- **`unreachable-branch`'s `check_if_block` split into helpers (#235).** `check_primary`, `primary_true_fix`, `primary_false_fix`, `check_elseifs`, `next_boundary`, `elseif_diag`, `constant_elseif_finding`, `exclusive_removal` and `push_or_break` replace one 182-line function; every function in the file is at most 40 lines. Golden tests landed first and pass unchanged: every message, help text, span and fix span for cases A–G, the seen-conditions semantics (three identical conditions yield two duplicate findings) and diagnostic-cap truncation.
- **One evaluation budget per `@extends` chain (#114).** The evaluator's cumulative budgets — loop iterations and message bytes — are one `EvalBudget` threaded through seeded entry points, so an `@extends` chain evaluated region by region spends a single budget, as a module with one body does, with source maps on or off and in messages mode; `splice_skeleton` and `ExtendsComponents::final_body` are deleted.
- **One lint spine and one fix pipeline (#173).** Every input of `mds lint` goes through one function, `lint_input`: stdin, a file argument and each entry of a directory. It replaces the twin directory functions and the separate report, fix and preview bodies of the stdin and file paths. One type, `LintSource` (`Stdin`, `File`, `DirEntry`), gives each input its names: the `file` of its diagnostics, its `files[].file` key in the JSON report, the name a human frame shows and the header of a `--fix --diff`. `--fix` and its `--check` and `--diff` previews run one fix pipeline, `run_fix_pipeline`, with one reverify gate, `ReverifyGate`. Each had its own copy before. The gate keeps the compiled output of the original only when every planned edit leaves the output unchanged. A test now sees the gate refuse a fix that changes the output.
- **`mds lint` shows its results through a `ResultSink` (#309).** Linting an input prints nothing. `lint_input` works out a plain-data `FileReport`, and `render` shows it through `HumanSink` (`--format human`) or `JsonSink` (`--format json`) in `lint_sink.rs`. That file holds every status line and document that lint shows for its inputs. `run_lint` returns the exit code of the run, and `main` exits with it. The single-file and the directory JSON report share one `{files, truncated, version}` builder. Characterization goldens (`tests/lint_golden.rs`) pin the output for stdin, a file and a directory byte for byte, for each format, `--quiet` setting and fix mode. `tests/print_discipline.rs` keeps the writer-macro calls, the stdout writes and the exits of lint out of `lint.rs`.
- **`mds watch` starts in type-checked phases (#256, #429).** File mode and directory mode start through the same phases, in the private modules `file_startup` and `dir_startup`: `arm_pre_read`, `startup_compile`, `arm_deps_and_seed` and `go_live`. Each phase takes the token of the phase before it (`Armed`, `Compiled`, `Seeded`), and only its own phase can make a token, because the fields are private. A startup compile carries the watches it was armed with. So one `Armed` token cannot compile twice, and a `Compiled` token cannot take the watches of another. Both modes share the go-live step and the watch loop (`live::run_session`). `dir_watch_startup` is deleted, and the 400-line body of `run_watch_file` is split into the phases. Behaviour and output do not change.
- **One settle action for every watch failure (#257).** `mds watch` keeps watching through a failed vars read, a compile (a panic included), a refused output route and a failed write. It also holds a rebuild while a watched file is empty. Each site now names a `Settle` action (`Rebaseline`, `MarkErrored` or `Defer`) and hands it to `settle` with the state it applies to (`SettleInto`). Before, eleven sites did this, each with its own code.
- **Debounce and idle-tick scheduling decide on injected instants (#397).** `DebounceWindow` and `TickSchedule` are pure types that take every instant as an argument. Only their drivers, `drain_debounce` and `TickClock`, read the clock and wait on the channel. The cap of a window, its quiet period and the due-first rule of the tick are proved on synthetic instants, not against a real clock. The drivers have tests through the real channel. Behaviour does not change.
- **The CLI prints and exits through one writer and one funnel (#157).** `ewrite!` and `ewriteln!` never panic when stderr fails: a closed pipe is recorded and every later write is dropped, and another failure is recorded for the exit code. `write_stdout` returns a `StdoutOutcome`, which tells a written output, a closed pipe and a failure apart. `output::exit` and, for a panic, `output::exit_after_panic` are the only calls of `std::process::exit`. `tests/print_discipline.rs` fails on a std print macro (`println!`, `print!`, `eprintln!`, `eprint!`, `dbg!`) anywhere in `crates/mds-cli/src`, on `std::process::exit` outside those two functions, on `std::process::abort`, and on a terminal stream handle opened outside the writers.
- **The watch tests fail where they wait, and the lint goldens keep their leaked-path count at zero (#381).** `wait_for_tap` and `wait_for_tap_count` in `tests/common/mod.rs` panic on a timeout, naming the line of the caller and what the pipe held. The helper they replace returned the partial text, so a count assertion built on it could not fail. A watch test that took a count baseline after a fixed sleep now waits for an exact count or for an ordered marker (`ORDER_MARKER_SOURCE`). `no_golden_records_a_leaked_path` holds the counts of leaked paths in every lint golden at zero.
- **Docs.** `spec.md` §4.6 gains a forbidden-characters row and a table of where each check runs, with its error code and the tests that pin it, and states the one residual (a custom `FileSystem` backend's own paths); the §5 error-code rows, §7.2, §7.6, §7.8 and §7.9 follow. `SECURITY.md` describes input refusal alongside output escaping. The `FileSystem` trait's rustdoc "Security Contract" separates what the resolver checks for every backend from what a custom backend must check itself. `mds::scan_imports`' rustdoc states that its output is the raw, unvalidated import strings (#265). `RELEASING.md` documents adding a required CI context (#147); `CLAUDE.md` gains the Windows cross-clippy command and two stale-artifact traps.
- **The watch cap test runs in its own binary and never skips (#397).** `watch_debounce_cap_rebuilds_while_writes_never_stop` moves to `crates/mds-cli/tests/cli_watch_cap.rs` and loses its retry-then-skip path: it requires a rebuild published while the writes go on and the stream's final state, and it judges an upper bound on rebuilds from the writer's measured gaps only when no gap reached half the window, otherwise passing as inconclusive. `watch_debounce_single_rebuild_from_burst` judges "exactly one rebuild" the same way instead of failing a writer-gap precondition on a slow runner. Each run logs one `conclusive`/`inconclusive` line, appended to the file `MDS_TEST_FLAG_LOG` names; `watch-soak.yml` sets it per iteration and tallies the flags apart from passed, failed and skipped.

## [0.4.4] — 2026-09-25

### Changed

- npm packages no longer ship `.js.map`/`.d.ts.map` files; they referenced `src/` files that were never published (about 27% of unpacked size).

### Internal

- Added a pack-contents gate (`scripts/verify-pack-contents.mjs` + spec, wired into the `js` CI job) that fails the build if any publishable package ships a `.map` file or a compiled file containing a `sourceMappingURL` trailer.
- `cli_watch`: `watch_debounce_cap_rebuilds_while_writes_never_stop`'s harness precondition (the writer thread must sustain a sub-200ms write cadence) now retries up to 6 attempts (up from 4) and, when every attempt is still inconclusive, SKIPS with a `SKIPPED (inconclusive harness)` stderr line and a `$GITHUB_STEP_SUMMARY` warning instead of failing the required check — no product behaviour was exercised on that outcome, and every behaviour assertion is unchanged (#397).

## [0.4.3] — 2026-09-17

### Security

- **Frontmatter YAML parsing is bounded (#162).** Adversarial frontmatter can no
  longer exhaust the host through the YAML parser (an abort the JS/Python FFI
  boundary cannot catch). A block over 1 MiB, or one that would expand to more
  than 200,000 YAML nodes (an `&anchor` referenced by many `*alias`es), or one
  nesting flow collections deeper than 1024 levels, is rejected with
  `mds::resource_limit` before the parser materialises or deep-scans it — on the
  CLI, the Rust API, napi, wasm and Python. The deep-nesting guard is checked
  before the parser runs because the parser's own depth limits are reported only
  after an O(depth²) scan is already paid. `mds::compile_str`/`check_str`/`lint_str_with`
  now also reject sources over `MAX_FILE_SIZE` (10 MiB) with `mds::resource_limit`;
  the bindings and the CLI already did. `mds lint` and `scan_imports` no longer
  swallow these errors (and `scan_imports` now reports more than 256 frontmatter
  `imports` entries as `mds::resource_limit` instead of silently omitting them);
  plain YAML syntax errors in those two paths stay best-effort as before.
  Duplicate-key and syntax-error messages are unchanged.

### Changed

- **BREAKING (CLI): `mds build`, `mds check`, `mds fmt` and `mds lint` now exit
  non-zero on a directory that contains no `.mds` files (#204).** `build`/`check`/`fmt`
  exit 1 and `lint` exits 2 (its usage-error code), printing `no .mds files found in
  <dir>; nothing was built` (`…checked` / `…formatted` / `…linted`) on stderr — even
  under `--quiet`, exactly like the existing all-under-excluded-directories diagnostic.
  Previously an empty tree exited 0 with `No .mds files found in <dir>` (silent under
  `--quiet`), so a mistyped or not-yet-populated directory passed CI green. Scripts that
  relied on exit 0 for an empty directory must create at least one `.mds` file or skip
  the call. `mds watch <dir>` is unchanged: it starts on an empty tree and compiles files
  created later. The bare auto-detect form (`mds build` with no argument in a directory
  holding no `.mds` file) already exited non-zero; this aligns the explicit directory form.
- **BREAKING (CLI): `mds build <dir>` and `mds check <dir>` now exit 1 when every
  `.mds` file in the tree is a `_`-prefixed partial (#387).** The walker collects
  partials (they are inputs for `watch`, `fmt` and `lint`) but `build`/`check` never
  compile them, so a partials-only tree used to end `0 built, 0 failed` with exit 0 —
  the same silent green pass #204 closed for the empty tree. It now prints `<n> .mds
  file(s) found in <dir> but all are _-prefixed partials; nothing was built`
  (`…checked`) on stderr, even under `--quiet`, and exits 1. `mds fmt <dir>` and
  `mds lint <dir>` are unchanged: they format and lint partials, so a partials-only
  library is real work for them. `mds watch <dir>` is unchanged and still starts. A
  partials library that is only ever imported from elsewhere should not be passed to
  `build`/`check` on its own.
- **`mds watch --debounce` is now a quiet period with a hard cap (#379).**
  Each content event restarts the window instead of the window expiring at a fixed
  offset from the first event, so a save burst longer than the window coalesces into
  one rebuild; the window is bounded by `max(10 x window, 1 s)` and 10 000 events so a
  file written to continuously still rebuilds and the idle-tick liveness probe cannot
  be starved; raw values are clamped to 60 s (`--debounce 18446744073709551615`
  previously watched forever without ever rebuilding); `--debounce 0` still means no
  coalescing. No new output. Known cost, in both modes: an event that is not the edit
  you care about can still extend an open window, because relevance is not re-derived
  per message inside it — in directory mode every event also *opens* one (events under
  excluded directories are filtered only afterwards), while in file mode the entry's
  parent directory is watched non-recursively, so a sibling scratch write by an editor
  extends a window a real edit has already opened. Either way `npm install` churn or a
  noisy editor can delay a real edit and the idle tick by up to the cap.
- **`TextEdit::new`, `FixLineSpan::range_inclusive` and `FixLineSpan::range_exclusive`
  now panic on a reversed range in every build profile (#220).** The `start <= end` /
  `from <= to` precondition was a debug-only assertion; a release caller passing a
  reversed range got a value the fix planner later skipped in silence. The rustdoc
  `# Panics` sections say so. No in-tree caller constructs a reversed range.

### Fixed

- **Warn on duplicate keys in `--vars` JSON files, at every depth, on every `mds watch` rebuild that writes output (#326).**
  `mds build|check|lint|watch --vars f.json` with a repeated JSON object key (e.g.
  `{"x": 1, "x": 2}`) previously compiled silently with the last value winning —
  `serde_json`'s map deserializer discards the earlier value with no signal. Now every
  subcommand prints `warning: key '<path>' is set more than once in vars file <file>;
  the last value wins` for each duplicate, exit 0, suppressed by `--quiet` (parity with
  the existing `--set`/`--set-string` duplicate-key warning, #200). Duplicates are
  detected at **every depth** and reported with a dotted/bracketed key path mirroring
  `{{a.b}}` interpolation syntax — `x`, `x.a`, `x[2].a` (the array-root form `[0].a`
  is produced only by the internal scanner and pinned by a unit test; both load
  functions reject a non-object root before the scan runs, so a caller of
  `mds::load_vars_file`/`load_vars_str` never sees it). At most 1 000 distinct
  duplicate key paths are listed; beyond that a single tail line reports how many
  more were omitted: `warning: {n} more duplicate keys in vars file <file> are not
  listed`. `mds watch` reloads the vars file from disk on every rebuild,
  so its duplicate keys are re-reported on every rebuild that writes output too —
  including a duplicate introduced mid-session by editing the vars file — while
  `--set`/`--set-string` duplicate warnings keep their existing once-at-startup
  behaviour. New public `mds-core` API:
  `mds::VarsLoad { vars, duplicate_keys, duplicate_keys_omitted }` (`#[non_exhaustive]`)
  and `mds::load_vars_file_reporting_duplicates` /
  `mds::load_vars_str_reporting_duplicates`, implemented as a second, value-free parse
  pass over the same JSON text so the already-parsed `vars` map is never re-derived and
  stays byte-for-byte what the existing parser produced. `load_vars_file`/`load_vars_str`
  are unchanged in every observable way (same signature, same return type, same errors)
  and now delegate to the reporting variants. Known limitations: a key containing a
  literal `.`, `[`, or `]` renders ambiguously in its reported path, and an
  empty-string key renders as an empty segment; the file-load and string-load
  error codes (`mds::invalid_vars` vs `mds::json`) remain deliberately
  un-unified (pre-existing split, unchanged).
- **`mds build` and `mds watch` outputs are written atomically (#227).** Compiled
  artifacts, directory-mode outputs and `.map` sidecars are now written to a temporary
  file in the destination directory and renamed into place — the same primitive
  `mds fmt` and `mds lint --fix` already use — so a crash, kill or write error can never
  leave a truncated file; the previous output survives until the rename. Source rewrites
  keep their fsync-before-rename; compiled outputs and sidecars use rename only
  (regenerable; an unconditional fsync made directory-mode watch startup ~3× slower on
  macOS). A first build into a new file keeps the umask default mode (typically 0644); an
  existing output keeps its mode. Consequences: an output path that is a symlink (live or
  dangling) is refused instead of written through; a destination directory that is not
  writable fails the build even when the file itself is writable; a read-only (0444)
  existing output is replaced, mode preserved; an output path that is not a regular file
  in a writable directory — for example `-o /dev/null` or `/dev/stdout` — is no longer
  accepted (use stdout, i.e. omit `-o`, or `mds check` instead); a FIFO or other special
  file at the output path is replaced by a regular file rather than opened. The spurious
  `cannot get metadata` message that #240 emitted on every first write of a
  not-yet-existing file is gone; a stat failure other than "not found" is now a hard
  error rather than a warning (#225). A new test, `write_funnel.rs`, fails CI on any raw
  `fs::write`/`File::create` in the CLI outside the one justified site (the test-only
  readiness marker in `watch.rs`; `mds init` joined the funnel in #386).
- **Fix stale `lint_str` rustdoc and lint-rule Tier tables (#329).** `mds-core`'s
  `lint_str` rustdoc said "applies the 9 lint rules" after a 10th rule
  (`legacy-interpolation`) had shipped; the Tier tables in `lint/tier.rs` and
  `lint/fix.rs` both omitted `legacy-interpolation` from Tier A. Fixed all three, and
  added a mechanised test (`module_doc_tier_table_matches_rule_tier`) that extracts
  every rule name and tier from both module-doc tables and asserts they match
  `rule_tier` for all 10 known rules, so the tables can't drift again silently.
  `crates/mds-python/tests/test_parity.py:201` still says "9 lint rules" — deliberately
  left as-is here since fixing it would touch the release-surface Python test path;
  tracked for a later step.
- **Release builds no longer panic on a non-boundary import/extends span offset, and a
  missing skeleton block is an internal error instead of silently rendering the base
  default (#220).** `attach_import_span` and the `@extends` child-only-blocks check now
  compute the underline length through the existing char-boundary-safe helper: a byte
  offset that does not land on a UTF-8 character boundary (a compiler defect, not
  something a template can cause) yields a zero-length span with the numeric offset and
  no source snippet, instead of a `byte index … is not a char boundary` panic in
  release. The skeleton-splice walk asserts in every build profile that each `@block`
  placeholder has an effective-blocks entry; release builds used to splice the base
  default in silence — dropping a child's override — where debug builds panicked. The
  three source-map cursor checks in the evaluator and the byte-length check in
  `neutralize_source_for_render` are enforced in release now as well; none can be
  triggered by template input, only by a defect, and the messages carry no source text.
  On the CLI a tripped invariant is a Rust panic (exit code 101); the napi, WASM and
  Python bindings convert it to `mds::internal` as before.
- **`mds init` no longer writes through a symlink at the target path (#386).** The
  starter file is written by the same replace-by-rename primitive as every other CLI
  write (`atomic_write_file`): a symlink at the target — live under `--force`, or
  dangling without it — is refused with `cannot write <path>: refusing to replace a
  symlink` (exit 1) and neither the link nor its target is touched. Previously a
  dangling link was written through (creating its target) and `--force` truncated a
  live link's target in place. `--force` on a regular file still replaces it, now
  atomically with its permission bits preserved; a new file keeps the umask default
  mode. The `init` entry is gone from the `write_funnel.rs` allow-list, so the CLI's
  only remaining raw write is the test-only readiness marker in `watch.rs`.
- **`mds lint <dir>` fails closed on a path it cannot name (#217).** The directory-mode
  `files[].file` key and the sort key are the entry's path relative to the lint root. A
  path that is not valid UTF-8, or that is not under the lint root, previously produced
  a lossy (U+FFFD) or absolute key silently; it is now `mds::io` (`path is not valid
  UTF-8: …` / `path escapes lint root …`) reported before any file is linted — exit 2,
  with the analysis-failure envelope under `--format json`. Such a file already exited 2
  as a per-file error; the difference is that the rest of the tree is no longer linted
  around it and no lossy key is ever emitted.
- **`mds fmt <file>` on a path that is not valid UTF-8 exits 2 (#217).** It was a generic
  error (exit 1); it is an I/O error (`mds::io`) like `mds lint` and `mds build`.
  Directory mode is unchanged (per-file failure, exit 1 with the summary).
- **Source-map `sources[]` anchors fail closed (#217).** An empty project root, or one
  that is not valid UTF-8, can no longer make the containment check vacuous:
  `NativeFs::source_root()` reports no root for a non-UTF-8 root directory, and the
  relativization choke-point treats an unusable root as "not contained" (basename) and
  an unusable `source_map_base` as "anchor on the root" — never as an empty prefix every
  path matches. No change for any UTF-8 root; not reachable from the CLI or the public
  API today (non-UTF-8 entry paths are rejected before compilation) — closed as a latent
  hazard.
- **`mds build`/`mds watch` say so when a source is written flat instead of mirrored
  (#217).** In `--out-dir` mode a source that is not under the build root is written to
  `<out>/<stem>.<ext>` (contained, unchanged) and now prints `warning: <source> is
  outside the build root <root>; its output is written flat as <out> (…)`, not suppressed
  by `--quiet`. No walked source can trigger it; it is a tripwire for a future caller.
  Two degenerate fallbacks that could have joined an absolute path into the output
  directory now use a fixed relative name. `mds watch` no longer probes output paths for
  a vanished out-of-root dependency, which could drop the write-dedup entry of an in-root
  source with the same file name.

### Internal

- **Docs bundle (#327, #328, #313).** `spec.md` gains a "Filesystem constraints" subsection under §4.6 (relative form, NUL bytes, symlink rejection, root containment, path encoding — with error codes and the tests that pin them; `SECURITY.md` points at it), an "Error Codes" registry under §5 (26 `mds-core` codes and 4 binding-only codes with their CLI exit class and surfaces; §7.9 cross-references it), and a `fmt.sort_frontmatter_keys` row in §7.8 marked reserved and inert. `SECURITY.md`'s `debug-panics` roster names the crates that declare it (`mds-napi`, `mds-wasm`, `mds-python` — not `mds-core`) and its release-build claim is scoped to the three build sites it rests on. `RELEASING.md` gains a partial-failure recovery runbook (failed job → what is already irreversible → recovery command). The bug-report template lists the Python package and the Rspack loader. `package-lock.json` was verified consistent (`npm ci`, `npm ls --all`) and left untouched.
- **`atomic_write_file` replace-by-rename contract documented (#226).** The temp-file-then-rename write used by `mds fmt`, `mds lint --fix` and (with #227) `mds build`/`mds watch` outputs and `.map` sidecars gives the target a new inode, so hard links, ACLs, xattrs and owner/group of a pre-existing target are not preserved (permission bits are, on Unix). Stated in spec §7.2 "Output writing", `SECURITY.md`, the helper's rustdoc and `RELEASING.md`.
- Cargo dependency sweep: napi 3.9.0 → 3.12.2, napi-derive 3.5.6 → 3.6.3, napi-build 2.3.2 → 2.4.1 (napi-sys 3.3.0, napi-derive-backend 6.1.2), pyo3 0.29.0 → 0.29.2, clap 4.6.1 → 4.6.6, similar 3.1.1 → 3.2.0, wasm-bindgen 0.2.121 → 0.2.126 (js-sys 0.3.103, wasm-bindgen-futures 0.4.76, wasm-bindgen-test 0.3.76), serde 1.0.228 → 1.0.229, serde_json 1.0.150 → 1.0.151, thiserror 2.0.18 → 2.0.20, libc 0.2.186 → 0.2.189. Supersedes Dependabot #354 #360 #359 #358 #280 #251 #249 #246 #243.
- npm dependency sweep: relaxed the three phantom floor pins to caret ranges — fast-uri 3.1.5 → ^3.1.6 (oldest release patching GHSA-5jgf-p345-68v8, GHSA-fph4-wmhf-6fwf, GHSA-f65p-4m7j-42xc, GHSA-jqff-g426-hqxp), nanoid 3.3.18 → ^3.3.18, js-yaml 4.3.1 → ^4.3.1 (#336); @napi-rs/cli ^3.0.0 → ^3.8.6 (lock 3.7.0 → 3.8.6); vite lock 8.1.5 → 8.2.2; Dependabot `ignore` rules for semver-major bumps of the three phantom pins. Supersedes Dependabot #315 #332 #346 #362 #355 #357 #279.
- GitHub Actions sweep: actions/checkout v6 → v7 (16 call sites: 9 ci.yml + 7 release.yml), actions/setup-node v6 → v7 (6 sites), actions/setup-python v5 → v7 (5 sites, ci.yml only; action runtime node20 → node24), PyO3/maturin-action pin normalized from the v1.51.0 annotated-tag object (`3e2bdf6`) to the commit it points to (`e83996d1`), same version (PF-040); Dependabot `ignore` for typescript semver-major version updates pending the TS 7 migration (#364). Supersedes Dependabot #111, #189, #241, #356; replaces #169.
- Release-surface PR gate: `release.yml` now triggers on `pull_request` events touching `.github/workflows/release.yml`, `.github/actions/**`, `crates/mds-napi/**`, `crates/mds-python/**`, and `scripts/verify-napi-names.mjs`; adds an unguarded `rehearse-publish-python` job (PF-039) that rehearses `publish-python` without uploading — pin shape (both the annotated-tag-object SHA a892a5a6 and the commit SHA dc37677b are rejected as positive controls), GHCR manifest (404 + `MANIFEST_UNKNOWN` body required), bounded `docker pull` (3-attempt loop), and `twine check` from the pinned image with `--network none`, each with a positive control (PF-013, PF-040) — plus a `publish-testpypi` opt-in leg (dispatch-guarded); the rehearsal never invokes `pypa/gh-action-pypi-publish` (the action has no dry-run mode) and is denied `id-token`, both pinned by specs S14/S15; credential and OIDC probes run on `pull_request` events and fail closed on fork/Dependabot PRs (no secrets, no `id-token: write`) with an actionable error; `verify-pr-checks.mjs` requires `Version gate`, `Stage + verify platform packages` and `Rehearse PyPI publish (no upload)` on release-surface PRs and fails closed when the changed-file list cannot be read (#342, #350).
- `verify-pr-checks.mjs` suite keying (D-PR8): the skipped-publish allowance and D-PR7 context attribution are now keyed on the check-run's `check_suite.id` mapping to a `release.yml` workflow run (one bounded `GET /actions/runs?head_sha=` call); the verifier exits 2 when it cannot enumerate the head's workflow runs; 2026-09 branch-protection and check fixtures added (`checks-pr366-e02bcf2.json`, `runs-pr366-e02bcf2.json`, `protection-main-2026-09.json`) (#341).
- `build-napi` per-leg rust-cache key: adds `key: ${{ matrix.settings.target }}` to the `Swatinem/rust-cache` step so each cross-compile leg's target artifacts stay isolated (PF-041; without the key all four ubuntu legs and both macOS legs restored one shared blob, confirmed live in run 34065573775); `build-python`'s existing `key: matrix.target-matrix.manylinux` (#347) unchanged; spec S20 in `release-auth-probe.spec.mjs` pins both and fails `Version gate` if a key is dropped; spec S3 extended to pin the `-z` CARGO_REG_TOKEN guard in executable code; #345 verified that crates.io `GET /api/v1/me` is `AuthCheck::only_cookie()` (HTTP 403 for any API token) and the only token-accepting read route rejects scoped tokens — non-empty guard is the strongest check available, durable fix tracked in #368; #345 closed won't-fix-as-filed (#345 #352).
- Alpine `node:22-alpine` load tests for both musl napi addons gate `publish-crates`: x64 (`linux-x64-musl`) as the last step of `stage-and-verify-napi` (after the staged artifact upload, so the artifact is never suppressed by an x64 failure), arm64 (`linux-arm64-musl`) in a new unguarded `load-test-musl-arm64` job on a native `ubuntu-24.04-arm` runner using the `napi-staged` artifact; both use `scripts/musl-load-probe.cjs` in a `docker run --network none` step with a positive control; `publish-crates` blocks on both via `needs:` AND its `if:` conjunct (PF-047); spec S21 in `release-auth-probe.spec.mjs` pins job existence, runner, guard shape, wiring, step order, and run-block byte-equality (#340); the first CI run surfaced #371 (string compile fails when the base directory is a filesystem root — `node:22-alpine` has no `WORKDIR` so the default container cwd is `/`); the gate now runs the container from `/w` (`docker run -w /w`) and the probe asserts its cwd so a dropped flag fails loudly.
- Both musl napi legs (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`) now cross-compile with `napi build … -x` / cargo-zigbuild 0.23.0: the SHA-pinned `taiki-e/install-action` (v2.85.10, `fallback: none`) installs cargo-zigbuild before `Swatinem/rust-cache` (rust-cache deletes `~/.cargo/bin` on save; napi's detector is presence-only and would `cargo install` an unpinned copy mid-build otherwise); the hand-written zig cc wrappers, fake-zig self-check, and both `CARGO_TARGET_*_MUSL_LINKER` exports are deleted; three new steps assert the pinned version (before and after the build) and the no-op detector reads both musl linker vars inside `[ -z ]` guards to confirm none is set; the readelf gate adds `ALLOWED_NEEDED='libc\.so|libgcc_s\.so\.1'` with a planted `libunwind.so.1` control; `mlugg/setup-zig` SHA-pinned (v2.2.1) in the same step; spec S22 in `release-auth-probe.spec.mjs` pins all of the above (#339).
- manual `watch-soak.yml` Linux soak instrument for the cli_watch flake family (#129 #318 #320); `workflow_dispatch` only, not a gate, not a required context, not release-surface
- `cli_watch` harness: every post-spawn write to a watched path goes through `common::write_atomic` (temp + rename, one FS event instead of the truncate-then-write pair whose 0-byte intermediate was compiled at `--debounce 0`); 45 sites converted by a mechanical rule stated in the file's doc comment, with two `// DELIBERATE:` plain-write exceptions whose subject IS the truncate+write pair (#318).
- `cli_watch` harness: the pipe drain thread is now joinable — `PipeTap::finish`/`finish_text` reap the child and then JOIN the drain, so the final stderr read carries a happens-before edge to the child's last write; 13 of 13 post-kill flush sleeps deleted and `ChildGuard` moved to `tests/common` so `finish` can name it (#320).
- `cli_watch` harness: a piped stdout is drained *before* the readiness wait, not after (`spawn_watch_ready` returns the tap as a third element; `spawn_ready_piped_stdout` hands it to the caller). `mds watch -o -` publishes its startup output before it writes the readiness marker, so an undrained pipe filled and blocked the child while the poller waited for a marker that could never arrive — reproduced locally as a deterministic 10s `READY_TIMEOUT` failure on 512 KiB of stdout (#320).
- `cli_watch` harness: the i16–i20 duplicate-vars-warning family waits for the expected warning count with a bounded `wait_for_stderr_count` before asserting it. In directory mode the warning is emitted after the output write, so sampling stderr the instant the artifact appeared could read one warning short (CI runs 34366009518, 34404318888) (#326 #320).
- `cli_watch`: `watch_readiness_handshake_makes_ctrl_c_exit_deterministic` is a two-arm control (20 iterations) proving the `MDS_TEST_READY` handshake, not luck, is what makes a post-SIGINT `status.success()` deterministic — unsynchronized spawn signalled on the `Watching …` line dies by SIGINT; a spawn signalled after the handshake exits 0 and prints `Stopped watching.` (#129).
- `cli_build`: `watch_bare_filename_from_cwd_succeeds` is synchronised on the readiness handshake and reads `hello.md` once, instead of polling the output artifact for up to 10s; the private `ChildGuard` copy is replaced by `common::ChildGuard` and stderr is drained rather than discarded (#318).

## [0.4.2] — 2026-09-03

### Fixed

- **Fix `pypa/gh-action-pypi-publish` pin so PyPI publish succeeds.**
  v0.4.1 published to crates.io (`mds-core`, `mds-cli`) and npm (`@mdscript/*`)
  but did **not** publish `markdown-script` to PyPI. The `Publish to PyPI` step
  failed immediately with:
  ```
  Unable to find image 'ghcr.io/pypa/gh-action-pypi-publish:a892a5a61159132606e93a2fa6f4358831b04d26'
  docker: Error response from daemon: manifest unknown
  ```
  Root cause: `pypa/gh-action-pypi-publish` is a Docker-based composite action.
  It derives its GHCR image tag from `github.action_ref` at runtime. When pinned
  via `@<sha>`, `action_ref` resolves to that SHA — but the GHCR only publishes
  images for tagged releases, not for every commit SHA. The previous pin
  `a892a5a...` was the **annotated tag object** SHA for `v1.14.2` (not the
  underlying commit SHA `dc37677b...`). No GHCR image exists for the annotated
  tag object SHA, so the Docker pull failed. The fix pins to the version tag
  string `v1.14.2` directly; the corresponding GHCR image
  (`sha256:5c2f7030...`, tags: `v1.14.2`, `v1.14`, `v1`) was verified to exist
  via the GitHub Packages API before this change landed. A comment in
  `release.yml` documents why SHA-pinning was not used, to prevent the same
  mistake from recurring. v0.4.2 is therefore the first release to successfully
  publish `markdown-script` to PyPI.

## [0.4.1] — 2026-09-03

### Added

- **Python wheel matrix and PyPI publishing (issue #132).** `release.yml` now
  builds `cp311-abi3` wheels for 7 platforms (manylinux x86\_64 + aarch64,
  musllinux\_1\_2 x86\_64 + aarch64, macOS x86\_64 + arm64, Windows x86\_64) and a
  source distribution via `PyO3/maturin-action` (maturin 1.13.3), then publishes
  the set to PyPI as `markdown-script` via OIDC trusted publishing with PEP 740
  attestations (no long-lived credential). A readelf linkage gate on the Linux
  legs guards against silent glibc contamination on musl targets (PF-038; mirrors
  the existing `build-napi` musl gate). The upload is re-run safe via
  `skip-existing: true` (PF-023). The build job is not ref-guarded and runs in
  the dispatch dry run, so the build + verification gates are exercised before
  any tag push (PF-039). ADR-012: distribution name is `markdown-script`
  (import `markdown_script`); `mdscript` on PyPI is an unrelated project.

## [0.4.0] — 2026-09-01

### Added

- **`--set` / `--set-string` collisions are now a typed error: `mds::var_conflict`,
  exit 1 on every subcommand.** Setting the same variable key with both flags in one
  invocation keeps its message (`variable 'name' is set by both --set and
  --set-string; use only one`) but now carries the `mds::var_conflict` error code and
  exits 1 uniformly — `mds lint` previously exited 2 (its blanket analysis-failure
  code) for this usage error, and `mds lint --format json` printed nothing on stdout;
  it now emits the standard `{"version":1,"error":{"code":"mds::var_conflict",...}}`
  envelope. `build`, `check`, and `watch` keep exit 1, with the code header newly
  visible on stderr.

- **The `mds build <dir>` summary now counts empty outputs.** When a successful
  directory build writes a zero-byte output — a definitions-only module with no body
  text — the summary reads `N built (M empty), K failed` so silent-empty artifacts
  are visible. The clause appears only when at least one output is empty (strictly
  zero bytes): the historical `N built, K failed` form is byte-identical otherwise,
  and `--quiet` behavior is unchanged.

- **`mds build`, `mds check`, `mds lint`, and `mds watch` now warn when a
  variable key is repeated within a single `--set` or `--set-string` group
  (#200).** The last value still wins (unchanged), but a warning is emitted to
  stderr so the collision is visible. Example:
  ```
  warning: variable 'name' is set more than once by --set; the last value wins
  ```
  The warning is suppressed by `--quiet`. Repeating the same key across `--set`
  and `--set-string` in the same invocation remains a hard error (unchanged).

### Changed

- **Diagnostic file paths are now project-root-relative on every surface (CWE-209).**
  On the native filesystem backend (CLI, napi, Python), error messages, diagnostic
  span labels, and source-excerpt headers previously showed the canonicalized
  absolute path of the file involved (e.g. `/home/user/project/src/foo.mds`),
  disclosing the host filesystem layout to anything that captures or serializes
  error output. They now show the same root-relative form that Source Map v3
  `sources[]` already uses (e.g. `src/foo.mds`, resolved against the project root
  located via the `.mdsroot` / `.git` walk-up, basename fallback outside the root).
  Emitted source maps are byte-identical — `sources[]` was already root-relative and
  is untouched; only the diagnostic-facing display changed. Scripts that match
  absolute paths in stderr diagnostics must switch to the relative form.

### Fixed

- **`mds lint --fix` preview modes (`--check`, `--diff`) now exit by residual
  severity.** The preview exit code is now `max(1 if any fixes are pending, severity
  of what would remain after fixing)`: a tree whose only problems would all be
  auto-fixed exits 1, and a tree left with a non-fixable error exits 2 — previously
  `--check` reported exit 1 even when non-fixable errors would remain, and
  `--fix --diff` had no exit-1 floor at all (pending fixes could exit 0). Two
  companion behavior notes: stdin `--fix --check` now renders the pre-fix
  diagnostics on stderr before exiting (previously it printed only
  `Would fix: <stdin>`), and the directory-mode stderr summary buckets
  (clean / warnings / errors) classify each file by its residual in preview mode
  while the diagnostic body (human or JSON) stays pre-fix.

- **The empty-`@include` warning now names the real cause.** A module whose body
  text exists but whose explicit `@export` list omits `prompt` previously produced
  the same "no body text" warning as a genuinely body-less module, pointing authors
  at the wrong fix. The two cases now emit distinct warnings:
  ```
  warning: @include of 'name' produced empty output — module has no body text; to use the module's functions, call them directly: {{name.fn()}}
  ```
  ```
  warning: @include of 'name' produced empty output — module has body text, but its explicit @export list does not export 'prompt'; add `@export prompt` to the module, or call its functions directly: {{name.fn()}}
  ```

- **Missing virtual-module keys now fail with `mds::module_not_found` instead of
  `mds::file_not_found`.** On the virtual-module surfaces — `compile_virtual`,
  `lint_virtual`, and in-template `@import`s resolved against a virtual module map
  (WASM, napi, Python) — a key absent from the map is a caller error against a
  closed map, not an OS file-not-found. The new error reads `module 'key' is not in
  the virtual module map` and its help points at `options.modules` (or switching to
  the native backend for filesystem-backed imports). The native filesystem backend
  keeps `mds::file_not_found` unchanged. Consumers matching `mds::file_not_found` to
  detect a missing virtual module must update to the new code.

- **Bundler watch mode now works under the WASM backend fallback.** The WASM backend
  reports dependency paths root-relative, and `@mdscript/bundler-utils` handed them
  to `addWatchFile` / `addDependency` verbatim, where they resolved against the
  process cwd — so when the native addon was unavailable, edits to imported `.mds`
  partials silently stopped triggering rebuilds. `TransformResult.dependencies` is
  now absolutized at the transform boundary, so watch wiring behaves identically
  under both backends.

- **`mds watch` no longer silently loses a save made during startup (#317).**
  Both watch modes published the first compiled output *before* arming change
  detection. An edit that landed in the gap between "output written" and "watcher
  armed" generated no filesystem event at all: the OS watch did not yet exist, so
  there was nothing to deliver it to. A user who hit Ctrl-S while `mds watch` was
  starting up saw no error, no rebuild, and no output update.

  Whether that edit was merely *late* or lost *permanently* came down to the
  self-heal probe. The probe's first tick rebuilds unconditionally, so on an
  otherwise-idle tree it recovered the edit within one `--poll-interval`. But the
  tick only fired when the watcher went idle for a full interval, and its deadline
  restarted on every message received — so anything producing a steady stream of
  filesystem events in the watched tree starved the tick indefinitely and the save was
  lost for good. That starvation was a separate defect, tracked as #319 and fixed in
  its own entry below; this entry fixes the window that makes it reachable at startup.

  Both startup paths are reordered so that the watch is armed before the file it
  covers is first read. Directory mode arms the recursive root watch before the tree
  is walked; single-file mode arms the entry's and the vars file's directories, and
  snapshots their baseline, before the first compile, then merges in the dependency
  baselines the compile discovers. The three self-write guards that made the old
  ordering safe (`Access`-event filtering, files-of-interest / `.mds` filtering, and
  content-dedup) all still apply, so arming earlier does not reintroduce spurious
  startup rebuilds.

  **Scope.** Arming order covers everything whose location is known before the compile
  runs: any file under the watched root in directory mode, and the entry plus the
  `--vars` file (and anything sharing their directories) in single-file mode. It cannot
  cover a dependency outside those directories — an `@import` of `../shared/_x.mds`.
  Such a file is discovered only by the compile that reads it, so no ordering can arm
  its directory beforehand and an edit made in that window produces no filesystem event
  for anyone. That case is closed by the content backstop described in the #321 entry
  below, which recovers it on the next idle tick in both modes.

  Observed on Linux, where the reads performed during startup generate inotify
  activity; macOS FSEvents does not report reads and did not surface it.

- **`mds watch` no longer loses an edit to a cross-root dependency in directory mode
  (#321).** Editing a file that a watched template `@import`s from outside the watched
  root — a shared partials directory, say — could leave the importer's output stale for
  the rest of the session. No error, no rebuild, no further attempt: the save was gone,
  not late. Reproduced on Linux at roughly one save in five.

  Two independent defects had to line up, and both were present:

  1. **A failed compile discarded the importer's dependency list.** Directory mode
     recomputes which external directories to watch from that list after every batch,
     so clearing it also un-tracked the directory the dependency lives in. Every later
     event from that directory was then rejected as "neither under the root nor in a
     known external dependency directory", and the next idle tick called `unwatch()` on
     it. The trigger is mundane: saving with `O_TRUNC` leaves the file momentarily
     empty, and a watcher that compiles on the truncation rather than on the write
     compiles against nothing and fails. One such compile blinded the watcher to that
     dependency for the rest of the session.
  2. **Nothing ever checked file contents.** Directory mode's idle probe reconciled
     only files that had *appeared* or been *removed* under the root, so its
     `(mtime, size)` snapshot was written on every batch and never once read. A
     cross-root dependency is not in that walk at all, so no diff of it could have
     reported the change even if one had run.

  Both are fixed. A failed compile now keeps the last known dependency list, which only
  ever widens what may trigger a rebuild — never narrows it — and a rebuild whose output
  is unchanged is still suppressed by the existing content dedup. And the idle probe now
  diffs `(mtime, size)` across every tracked source *and dependency*, so a change that
  no filesystem event announced is picked up within one `--poll-interval`.

  For that diff to be sound the baseline has to predate the read whose output was
  published, so both modes now capture it earlier: directory mode before the tree walk,
  and each dependency the instant the compile that discovered it returns. Taken after
  the fact instead, the baseline would record the *post*-edit state and the watcher
  would believe a stale output was current — permanently. Cost is one `stat` per tracked
  file per tick, which is the price single-file mode has always paid, and is
  O(sources + dependencies) rather than O(tree).

- **`mds watch`'s self-heal idle tick can no longer be starved by event traffic (#319).**
  The tick handed `recv_timeout` a fresh `--poll-interval` budget on every message it
  received, so any stream of filesystem events arriving faster than the interval reset
  the countdown before it could expire and the tick never fired at all. That is not an
  exotic condition: inotify reports reads, so the watcher's own compiles produce such a
  stream, as do an editor's scratch files, a dev server, a sync client, or any tool
  polling the tree. Because the tick is the only detector for a change no event can
  announce — the cross-root case above, or a directory recreated as a fresh inode after
  `rmdir` — starving it turned "recovered on the next tick" into "lost permanently".

  The deadline is now an absolute instant: an incoming message shortens the remaining
  wait rather than restarting it. Re-arming it from the moment a tick is *observed*
  bounds the tick from the other side too, so a probe that overruns its own interval
  cannot queue up catch-up ticks — at most one tick per interval, under any load.

- **linux-x64-musl native addon was glibc-linked.** Since v0.1.0 the
  `@mdscript/mds-napi-linux-x64-musl` package needed `libc.so.6`/GLIBC_2.34
  and could not load on Alpine x64 (`@mdscript/mds` silently fell back to WASM;
  `MDS_BACKEND=native` and direct `@mdscript/mds-napi` users got a load error).
  The release build now links that target with zig cc against musl, matching
  aarch64-musl, and a release gate asserts every musl artifact links musl rather
  than glibc.

### Changed — lint JSON wire: `fix_edits[].new_text` is now WIRE-sanitized

`LintDiagnostic.fix_edits[].new_text` in the `"version": 1` JSON envelope is now
WIRE-escaped (hostile C0/C1/bidi/separator/BOM codepoints replaced with their
`\uXXXX` literals) across all four surfaces — CLI, napi, WASM, and Python. Previously
the value was emitted raw, so a template variable name containing a control byte or
bidi override survived verbatim into the JSON.

`fix_edits[].new_text` is a **display preview** of the replacement text; it MUST NOT
be used as a patch payload. Applying fixes is `mds lint --fix`, the functional path,
which reads raw bytes directly from the `LintDiagnostic` struct and is not affected by
this change.

**A consumer breaks if it** treats `fix_edits[].new_text` as a byte-exact patch and
relies on hostile bytes surviving in that field. Clean ASCII values (e.g. `"{{name}}"`)
are byte-identical before and after (the `Cow::Borrowed` fast path; no allocation).

### **BREAKING** — lint JSON wire contract (#202, #203, #211)

#### Lint JSON wire contract (#202, #203, #211)

> This block is the **single wire-change ledger** for the lint JSON envelope.
> Later changes to `mds lint --format json` append here rather than opening a
> parallel section, so a consumer has one place to read.

**Before / after**, for `mds lint - --format json` on a source with one unused
selective import:

```jsonc
// abbreviated — see spec.md for the full schema
// before
{ "files": [ { "diagnostics": [
    { "rule": "duplicate-export", "span": { "length": 7, "offset": 59 } },
    { "rule": "unused-import",    "span": { "length": 7, "offset":  0 } }
  ], "file": "input.mds" } ], "truncated": false, "version": 1 }

// after
{ "files": [ { "diagnostics": [
    { "rule": "unused-import",    "span": { "length": 5, "offset": 10 } },
    { "rule": "duplicate-export", "span": { "length": 7, "offset": 59 } }
  ], "file": "<stdin>" } ], "truncated": false, "version": 1 }
```

**A consumer breaks if it** keys off `files[].file == "input.mds"` for CLI stdin
output, matches `<source>` in a rendered diagnostic frame (stderr only — the JSON
`error.message` field cannot carry source identity; no `MdsError` Display template
interpolates `ctx.file_str`, per AD-211-5), relies on
`diagnostics[]` arriving in rule-execution order, assumes `unused-import`
spans have length 7, relies on the `mds lint <dir>` file-group order being
component-wise (`Path::Ord`), or on Windows assumes `files[].file` values use
the native backslash separator. File groups are now ordered by the byte-wise string
of the relative display path (e.g. `api-utils.mds` sorts before `api/x.mds`
because `'-'` (0x2D) < `'/'` (0x2F)). On Windows, `relative_display` normalises
path separators to forward slashes, so a nested path that previously appeared as
`sub\c.mds` in the JSON now appears as `sub/c.mds`; a consumer that string-matches
or splits on `\` in `files[].file` values will silently fail to match.

**1. Diagnostics are sorted by byte offset (#202).** Within each
`files[].diagnostics` array, diagnostics are ordered by ascending `span.offset`
for results produced by the lint engine; a `LintResult` assembled directly via
`LintResult::new` is emitted in the order the caller supplied.
Previously the order was rule-execution order (implementation-defined).

- Diagnostics without a span sort to the end of their file group.
- Equal-offset diagnostics preserve rule-execution order (stable sort).
- File groups have a defined order: `mds lint <dir>` sorts `files[]` by the
  byte-wise (lexicographic) string comparison of the relative display path — e.g.
  `api-utils.mds` sorts before `api/x.mds` because `'-'` (0x2D) < `'/'` (0x2F).
  This is a CLI directory-mode contract only: the binding surfaces (napi / WASM /
  Python) lint a single entry source, so their `files[]` array never carries more
  than one entry.
- Ordering is established on `LintResult.diagnostics` itself, so the CLI human
  path and the napi / WASM / Python surfaces observe the same order.
- **Truncation is unchanged and is NOT offset-ranked.** When `truncated` is
  `true`, the retained diagnostics are still the first `MAX_DIAGNOSTICS` (1,000)
  in rule-execution order, re-sorted afterwards — not the 1,000 smallest offsets.
- **Sort cost (AC-P1-22):** The sort key is a borrowed tuple `(bool, &str, bool,
  usize)` — zero per-comparison heap allocations. The sort runs at most once per
  `LintResultBuilder::build` call over n <= `MAX_DIAGNOSTICS` (1,000) items.

**2. The stdin source identity is `<stdin>` (CLI only — see below) (#211).** Every CLI context
that names a stdin source now uses the single sentinel `<stdin>`:

- the JSON `files[].file` key (previously `"input.mds"`, the internal VFS key);
- human diagnostic frames for `mds lint -` (previously `input.mds`);
- fix-preview status lines and diff headers (previously bare `stdin`);
- the **analysis-failure envelope** — a stdin source that fails the check gate
  used to render `<source>:L:C`, the resolver's internal label. `mds check -` and
  `mds build -` rendered `<source>` on the same path and now render `<stdin>`
  too, so all four subcommands agree.  Note: the analysis-failure JSON envelope
  shape is `{"version":1,"error":{"code","message","help","span"}}` — it carries
  **no `file` key** (unlike the success envelope which has `files[].file`).  A
  JSON consumer reading `error` results MUST NOT look for a `file` key there.

`mds::STRING_SOURCE_MAP_LABEL` is **unchanged** and remains `"input.mds"`: it is a
virtual-FS entry key, not a display label. The napi, WASM and Python lint APIs
continue to report `"input.mds"` for string-source input. The relabel is applied
only at the CLI output boundary.

**Zero-diagnostic behaviour:** when stdin lint completes with no findings, the
JSON is `{"files":[],"truncated":false,"version":1}` — no file entry. The
`<stdin>` sentinel appears in `files[0].file` only when at least one diagnostic is
emitted. This matches non-stdin zero-diagnostic behaviour and keeps the JSON
identical across the CLI and binding surfaces (napi, WASM, Python) for the clean
case.

**3. `unused-import` spans anchor at the unused name (#203).** For selective
imports (`@import { name1, name2 } from "path"`), the span now covers the unused
name rather than the `@import` keyword, and `span.length` is the name's length
instead of a constant 7. Alias imports (`@import "path" as alias`) are unchanged —
their span still covers the `@import` keyword.

#### New `fix_edits` field on `LintDiagnostic`

`LintDiagnostic` gains an additive `fix_edits` field (null when not fixable;
an array of `{start, end, new_text}` byte-span edit objects when fixable). This
field is present across all binding surfaces: CLI JSON output, napi
(`LintDiagnostic.fix_edits?: …`), WASM, and Python
(`LintDiagnostic.fix_edits: list[dict] | None`).

#### `Fixed: <path>` and `Would fix: <path>` now emitted in JSON directory mode

`mds lint --fix <dir>` (with `--format json`) now emits `Fixed: <path>` to stderr per
fixed file, and `mds lint --fix --check <dir>` (with `--format json`) emits
`Would fix: <path>` per file with pending fixes. Previously both lines appeared only in
`--format human` mode. Both are suppressed under `--quiet`. The JSON document on stdout
is unchanged. **A CI job that asserts zero stderr from these invocations on a non-quiet
run will now receive output when any file is fixed or has fixable issues.**

### **BREAKING** — Error/lint messages now carry `\uXXXX` literals for embedded control bytes (#176)

Across the JS / Python / WASM API surfaces, `err.message`, `err.help`, and lint
`LintDiagnostic.message` / `LintDiagnostic.help` now contain six-character `\uXXXX`
Unicode escape literals (e.g. `\u001B`, `\u007F`, `\u0085`) wherever MDS source
content caused raw C0-minus-`\n`/`\t`, DEL (U+007F), or C1 (U+0080–U+009F) control
bytes to appear in error or diagnostic messages.

**Not affected:** `span.offset`, `span.length`, and `fix_edits` byte ranges are raw
byte offsets and are never sanitized. The `rule` field is a fixed ASCII identifier.
The `"file"` key in lint JSON output is sanitized on the same pass as `message`/`help`.

**Migration:** consumers that test for exact control byte sequences in error or
diagnostic messages must update to check for the `\uXXXX` literal form instead.

### **BREAKING** — Options validation, directory walker, source-map labels, check API (#196)

- **`@mdscript/mds` now rejects unknown option keys** with
  `Error { code: 'mds::invalid_options' }` before forwarding to the backend. Previously
  unrecognized keys were silently passed through (napi and WASM backends would reject
  them, but the universal JS wrapper did not validate). Callers with typos in option
  objects will now get immediate, accurate error messages. (#196)

- **`CheckOptions` is now split from `CompileOptions`** in `@mdscript/mds`.
  `check()` accepts `{ vars?, basePath? }` (via `CheckOptions`); `checkFile()` accepts
  `{ vars? }` only — `CheckFileOptions` declares `basePath?: never`, so passing a non-null
  `basePath` to `checkFile` throws `mds::invalid_options` synchronously. Source-map options
  (`sourceMap`, `sourcesContent`) are not valid for either check call and are rejected with
  `mds::invalid_options`. `CompileOptions` retains `sourceMap`/`sourcesContent`. TS interface
  implementers: `check` narrows to `CheckOptions`; `checkFile` narrows to `CheckFileOptions`
  (amended by #180). TypeScript consumers who guard on `diag.span !== undefined` must
  update to `diag.span !== null` — `help`, `span`, and `fix_edits` on `LintDiagnostic`
  are now required keys typed `... | null`: the wire always emits each key, with `null`
  for the no-value case, and never produces `undefined`. (#196)

- **String-source `sourceMap` label changed from `"<source>"` to `"input.mds"`**
  across all surfaces (CLI, napi, WASM, Python). The `sources[0]` entry in Source Map v3
  output for `compile(src, {sourceMap:true})` / `compile_str*` / WASM `compile` now reads
  `"input.mds"` instead of `"<source>"`. CLI stdin builds use `"<stdin>"` (unchanged).
  Code inspecting `sources[0]` for the string `"<source>"` must be updated. (#196)

- **Directory walker now excludes hidden directories and `node_modules` by default**
  across all subcommands (`mds build`, `mds check`, `mds watch`, `mds fmt`,
  `mds lint`). Directories whose name starts with `.` (e.g. `.git`, `.venv`) and
  `node_modules` are silently skipped during recursive traversal. Templates inside these
  directories are no longer compiled, formatted, or linted in directory mode. (#196)

- **`mds check` summary wording changed** from `N checked` to `N passed, M
  failed`. Scripts parsing CLI output must be updated. (#196)

- **lint `--format json` `"file"` keys are now full relative paths** in directory mode.
  When running `mds lint --format json .`, the `"file"` key in each JSON result is now
  the path relative to the lint root (e.g. `"src/template.mds"`) rather than just the
  basename (e.g. `"template.mds"`). This prevents key collisions when two different
  files have the same filename. (#196)

- **`mds-core::CompileOptions` gained `source_map_base: Option<PathBuf>`**.  Rust code
  that initializes `CompileOptions` with a struct literal must either add
  `source_map_base: None` or use the `..Default::default()` tail.  Binding surfaces
  (napi, Python, WASM) are not affected. (#3)

### **BREAKING** — File-method `basePath` rejection, TypeScript option types, and WASM `basePath` rejection (#180, #213)

#### `compileFile` and `checkFile` now reject `basePath` (#180)

`compileFile(path, options?)` and `checkFile(path, options?)` previously accepted a
`basePath` option and silently discarded it — the option passed the unknown-key
validator but was dropped before the backend was reached, so file resolution always
used the directory containing the path. Both functions now **throw synchronously**
(`Error { code: 'mds::invalid_options' }`) when `basePath` is non-null. The base
directory for file-based operations is always derived from the file path itself.

**Migration:** remove `basePath` from any options object passed to `compileFile` or
`checkFile`. This throw is **synchronous** — `.catch()` on the returned promise does
not receive it; wrap the call in `try/catch`. This is also a **compile-time break**
when a variable typed as `CompileOptions` or `CheckOptions` is passed to these
functions — see the compatibility notes below. Audit all call sites.

#### `FileOptions` no longer extends `CompileOptions` (#213)

`FileOptions` (used by `compileFile`) was previously declared as
`interface FileOptions extends CompileOptions`. This inheritance was an error:
`CompileOptions` now carries `basePath`, which is not valid for file-based
operations. `FileOptions` is now a standalone interface with its own `vars`,
`sourceMap`, and `sourcesContent` fields.

**Compatibility:** this change is a **compile-time break** for code that passes a
`CompileOptions`-typed variable to `compileFile`. After this PR, `CompileOptions`
carries `basePath?: string` while `FileOptions` declares `basePath?: never`;
TypeScript reports `"Types of property 'basePath' are incompatible"` at any such
assignment or call. Code that never reuses a string-surface options variable for
file operations compiles without changes.

**Migration for shared variables:** retype the variable as `FileOptions`, or
destructure only the accepted fields:
```ts
const { vars, sourceMap, sourcesContent } = compileOpts;
compileFile(path, { vars, sourceMap, sourcesContent });
```

#### `checkFile` parameter type changed from `CheckOptions` to `CheckFileOptions` (#213)

`checkFile(path, options?)` previously accepted `CheckOptions`. After this PR,
`CheckOptions` carries a `basePath` field that is not valid for file-based operations;
the parameter is now typed as `CheckFileOptions` — a new interface with only
`vars?: Record<string, unknown>`.

**Compatibility:** this type narrowing is a **compile-time break** for code that
passes a `CheckOptions`-typed variable to `checkFile`. `CheckOptions` carries
`basePath?: string` while `CheckFileOptions` declares `basePath?: never`; TypeScript
reports `"Types of property 'basePath' are incompatible"` at any such call. Code
that never reuses a string-surface variable for `checkFile` compiles without changes.

**Migration for shared variables:** retype the variable as `CheckFileOptions`, or
restrict it to `{ vars?: Record<string, unknown> }` at the call site.

#### `LintFileOptions` gained `basePath?: never` (#213)

`LintFileOptions` (used by `lintFile` and `lintVirtual`) previously had the shape
`{ vars?, rules? }`. It now declares `basePath?: never`.

**Compatibility:** this is a **compile-time break** for code that assigns a variable
whose inferred type includes a `basePath` field to a `LintFileOptions`-typed slot.
For example, passing a `LintOptions`-typed variable directly to `lintFile` or
`lintVirtual` now fails with `TS2322` — `LintOptions.basePath` is `string | undefined`
which is not assignable to `never`. Code that passes a fresh object literal without
`basePath`, or a variable that was already typed as `{ vars?, rules? }`, continues to
compile unchanged.

**Migration:** at each `lintFile` / `lintVirtual` call site that passes a
`LintOptions`-typed variable, either extract a narrowed copy
(`const { basePath: _unused, ...fileOpts } = opts`) or redeclare the variable as
`LintFileOptions` when `basePath` was never meaningful there.

#### WASM backend rejects `basePath` on string-surface methods (#180)

`compile(source, { basePath: '/dir' })` and `check(source, { basePath: '/dir' })`
previously silently ignored `basePath` on the WASM backend. They now throw
`Error { code: 'mds::invalid_options' }`. `lint(source, { basePath: '/dir' })` was
already documented as WASM-unsupported; it now enforces this at runtime too.

**Migration:** switch to the native backend (`MDS_BACKEND=native`) when you need
import resolution with a `basePath` in WASM environments.

### **BREAKING** — Interpolation syntax: `{x}` → `{{x}}` (#236)

Interpolation now uses **double braces**: `{{variable}}`, `{{obj.field}}`,
`{{func("arg")}}`, `{{alias.func()}}`. Single `{` and `}` are always **literal
text** — no escaping needed for lone braces.

#### Interpolation syntax changed (#236)

Templates using the old `{var}` form will no longer interpolate — they will emit
the literal text `{var}` instead. This affects every template that uses variable
substitution, function calls, or dynamic message roles.

**Migration:** run `mds lint --fix` to auto-migrate (the `legacy-interpolation`
lint rule, Tier A, rewrites every `{x}` → `{{x}}` in one pass), then run
`mds fmt` to normalize formatting.

```
# One-command migration for a project:
mds lint --fix && mds fmt
```

#### Escape syntax changed

- Old: `\{` → literal `{`, `\}` → literal `}` — **deleted**; these escapes are
  no longer recognized (single braces are ordinary text and need no escaping).
- New: `\{{` → literal `{{` in output. Use this only when you need `{{` as
  literal text in the output (e.g. inside a Jinja/Python f-string example).

#### `@message {{role}}:` dynamic roles

Dynamic message roles now use double braces: `@message {{role}}:` instead of
`@message {role}:`. Bare-word roles (`@message system:`) are unchanged.

#### `LintDiagnostic` is now `#[non_exhaustive]`; use the constructor, not struct literals

`LintDiagnostic` is marked `#[non_exhaustive]` so future minor releases can add
fields without a breaking change. External Rust crates can no longer construct it
via a struct literal. Use `LintDiagnostic::new(rule, severity, message)` to create
a diagnostic with required fields and all optional fields defaulting to `None`, then
chain the builder methods `with_help`, `with_span`, `with_file`, `with_fix_removals`,
and `with_fix_edits` to set optional fields.

#### Nine additional public types are now `#[non_exhaustive]`; migrate struct literals to constructors

The following types are marked `#[non_exhaustive]` so future minor releases can add
fields without a breaking change. External Rust crates can no longer construct them
via struct literals. Use the named constructor or builder listed for each:

- **`LintResult`** — use `LintResult::new(diagnostics)` (defaults: `truncated=false`, `is_standalone=false`),
  then chain `.truncated()` or `.standalone()` to override.
- **`SerializedError`** — not externally constructable by design; obtain via `MdsError::serialize()`.
- **`SerializedSpan`** — use `SerializedSpan::new(offset, length)`, then chain `.with_line(n)` and/or `.with_column(n)`.
- **`TextEdit`** — use `TextEdit::new(start, end, new_text)`. Previously this type was `pub`
  inside a `pub(crate)` module and was thus unnameable from external crates; this PR re-exports
  it at the crate root, making `mds::TextEdit` accessible for the first time. The `fix_edits`
  field on `LintDiagnostic` (and the corresponding JSON field) was effectively unusable from
  Rust until this change.
- **`FixLineSpan`** — use `FixLineSpan::single(offset)` for single-line removals,
  `FixLineSpan::range_inclusive(from, to)` to remove through the line containing `to`,
  or `FixLineSpan::range_exclusive(from, to)` to keep the line containing `to`.
- **`ByteEdit`** — use `ByteEdit::deletion(start, end, rule)` for pure deletions or
  `ByteEdit::replacement(start, end, rule, text)` for in-place replacements.
- **`RejectedEdit`** — use `RejectedEdit::new(edit, reason)`.
- **`FixPlan`** — use `FixPlan::default()` for an empty plan; its fields are `pub`, so they
  remain directly readable and writable from external crates.
- **`LintConfig`** — use `LintConfig::from_rules_checked(rules)` or `LintConfig::default()` for no overrides.
- **`LintDiagnostic::sanitized_for_render()`** — a new method that returns a sanitized clone
  suitable for miette render boundaries. `mds-cli`'s diagnostic render path now delegates to
  this method instead of assembling sanitized copies itself, keeping the escape logic co-located
  with the struct definition (PF-014).

### **BREAKING** — Strict cross-type comparisons, merged `@extends` frontmatter, interior-verbatim whitespace, filesystem API (#146, #150, #151, #152, #154)

These changes alter observable runtime behavior and compiled output. Templates relying
on the previous (buggy) behavior must be updated.

#### Cross-type comparisons are now errors (#152)

`@if a == b:` or `@if a != b:` where `a` and `b` are different types (e.g. a number
vs. a string, or a boolean vs. null) now raises `mds::type_mismatch` at runtime
instead of silently returning `false` (for `==`) or `true` (for `!=`).

**Migration:** add an explicit conversion before comparing:
- `@if string(count) == "3":` — convert number to string
- `@if count == 3:` — compare number to number literal

#### Cross-flag duplicate keys in `--set` / `--set-string` are now a hard error (#152)

Supplying the same variable key via both `--set KEY=VALUE` and `--set-string KEY=VALUE`
in a single invocation is now rejected at startup with an explicit error.

**Migration:** remove the duplicate key from one flag.

#### `@extends` emits deep-merged frontmatter (#154)

Compiled output for a child template now contains the **deep-merged** frontmatter
(base keys + child keys, child wins on collision, reserved keys `imports`/`type`/`extends`
excluded) rather than only the child's raw frontmatter. Base-only frontmatter keys
now appear in the compiled output.

**Migration:** if your pipeline depends on base frontmatter keys being absent from the
compiled output, strip them downstream or move them to a non-frontmatter location.

#### Interior-verbatim whitespace contract for `@block` bodies and `mds fmt` (#150, #151)

Leading blank lines and interior blank runs inside `@block` bodies and
`mds fmt` output are now preserved verbatim; previously they were collapsed or stripped.
The `mds fmt` blank-line collapsing rule (R3) has been removed to maintain compile
equivalence with the updated evaluator behavior. Only the trailing edge normalizes (to
exactly one final newline). `@message` and `@define` bodies continue to edge-trim —
leading and trailing blank lines are stripped — and are not covered by this contract.

**Migration:** compiled outputs may gain blank lines that were previously collapsed or
stripped; templates relying on this collapse must remove the extra blank lines at the
source level.

#### `FileSystem` trait now requires `normalize_in_dir` and `parent_dir` (#146)

`FileSystem` now requires two new methods — `normalize_in_dir` and `parent_dir` — that
replace the internal `<source>` path-sentinel pattern. String-source `@import`/`@extends`
resolution is now directly directory-anchored: `ctx.base_dir` carries the importing
directory explicitly, with no synthetic filename appended. No behavior change for
`compile`/`check` users; only affects code that implements the `FileSystem` trait
directly via `ModuleCache::with_fs`.

### Added

- **`lint` and `lintVirtual` are now exported from the browser entry point (#215).**
  Previously only `compile` and `check` were available from the WASM/browser surface;
  the underlying WASM module already supported linting but the exports were missing from
  `browser.ts`. Both functions are available after `init()` and follow the same
  unknown-option guard used by `compile`/`check`.

  All eight lint types (`LintDiagnostic`, `LintFileOptions`, `LintFileReport`,
  `LintOptions`, `LintResult`, `LintRuleName`, `LintSpan`, `RuleSeverity`) and the
  `LINT_RULE_NAMES` constant are now exported from the browser entry point as well as
  the Node.js entry point.

- **`SourceMapV3` is now exported from the Node.js and browser entry points.**
  `MarkdownResult.sourceMap` has always been typed as `SourceMapV3`, but the type was
  only re-exported from `index.ts`, which the package `exports` map does not resolve —
  so consumers could receive the value but not name its type. Purely additive.


- **`mds lint <dir>` directory-mode summary (#216).** After linting a directory, one summary
  line is printed to stderr:
  `N clean, N with warnings, N with errors, N resource-limited`
  Under `--quiet`, the summary is suppressed when the worst outcome is warnings only (mirrors
  `mds fmt`); it is always emitted when any file is in the error or resource-limited bucket.
  Scripts or tests that relied on `mds lint <dir>` producing no stderr on a clean tree should
  note that this summary line is now always printed on a clean run (to suppress it, pass
  `--quiet`). The JSON stdout envelope (`{"files":…,"truncated":…,"version":1}`) is unchanged
  — no `"summary"` key is added, so existing consumers of `--format json` are unaffected.
  Exception: `mds lint --fix --check --quiet <dir>` exits 1 with zero stderr bytes when
  pending fixes exist but no file has errors or hits a resource limit — the exit code is
  unexplained on the surface but is intentional and documented in `--help`.

- **`mds lint --fix` adds stderr parity across all three input modes (#216).** Three status
  messages that previously appeared in some modes but not others are now present in all three
  input modes, each suppressed under `--quiet`:
  - **Stdin diagnostic-cap notice**: `mds lint --fix -` on inputs that exceed the diagnostic cap
    now prints `diagnostic cap (N) reached; further findings were suppressed — re-run --fix to
    continue` to stderr. This line did not exist in stdin mode before this release. stdout (the
    fixed source) is unaffected.
  - **`Fixed: <path>` in `--format json` directory mode**: previously emitted only by
    `--format human`; now also printed per fixed file in `--format json`. The JSON document on
    stdout is unchanged.
  - **`Would fix: <path>` in `--format json` directory mode**: same — previously human-only, now
    also printed in JSON mode under `--fix --check`.
  Scripts or tests that assert zero stderr from `mds lint --fix -` or
  `mds lint --fix --format json <dir>` on non-quiet runs should note these additions.

- **Lint rule-name registry, exposed on every surface (#224).** The recognised rule
  names now have one source of truth, derived from each rule module's own name constant.
  - `mds-core`: `KNOWN_LINT_RULES: &[&str]` (the canonical slice),
    `find_unknown_rule_names(&HashMap<String, Severity>) -> Option<UnknownRuleNames>`
    (`None` when every name is recognised), `UnknownRuleNames` (a `#[non_exhaustive]`
    report with a `names() -> &[String]` accessor, always non-empty and sorted), and
    `format_unknown_rule_names_warning(&UnknownRuleNames) -> String`. The formatter takes
    the report type rather than a slice so its non-empty precondition is structural — it
    has no panic path — and it WIRE-escapes each name before interpolating it.
  - `mds-core`: `LintConfig::from_rules_checked(HashMap<String, Severity>) -> (LintConfig,
    Option<UnknownRuleNames>)` — the preferred constructor. It returns the config and the
    unknowns report in one `#[must_use]` call so a caller cannot silently skip detection.
    `LintConfig::from_rules` is **removed in 0.4.0** in its favour (see `### Removed` below).
  - `mds-core`: `attach_lint_warnings(&mut serde_json::Map<String, Value>, Option<String>)`
    — the single definition of the `lint_warnings` wire contract (key name, `string[]`
    shape, absent-when-empty) shared by the napi, WASM, and Python bindings. It takes a
    `&mut Map` rather than a `&mut Value` so the "target is a JSON object" precondition is
    structural rather than a silent no-op on a non-object.
  - `@mdscript/mds` (Node entry point) and browser entry point: `LINT_RULE_NAMES: readonly LintRuleName[]`
    and the `LintRuleName` string-union type. The browser entry point exports `lint`, `lintVirtual`,
    and `LINT_RULE_NAMES`; `lintFile` is intentionally absent (file operations require `node:fs`,
    which is unavailable in browser environments).
  - TypeScript `LintResult` gains `lint_warnings?: string[]`.
  - Python `LintResult` gains a `.lint_warnings` property returning `list[str]` (empty
    when there is nothing to report); the type stub is updated to match.

- **`--set-string KEY=VALUE`** CLI flag for `mds build`, `mds check`, and `mds watch`.
  Sets a variable as a string without type coercion — useful when a value is
  numeric-looking but must stay a string (e.g. `mds build t.mds --set-string id=007`).
  Repeatable. (#152)

- **`mds fmt`** — an opinionated, safety-gated auto-formatter for `.mds` templates. Every
  rewrite is guaranteed compile-equivalent: a runtime safety gate re-compiles the formatted
  source and refuses to write if it would change compiled output (`mds::formatter_invariant`)
  rather than silently corrupting a template. Normalizes CRLF to LF everywhere (including
  inside frontmatter and code fences), strips trailing whitespace on directive lines, and
  ensures exactly one trailing newline — while leaving interior blank lines, blank-line
  structure within frontmatter and code fences, body-text trailing whitespace (Markdown
  hard breaks), and the byte-for-byte content of `@message`/`@define` bodies untouched.
  Supports a single file, a directory (recursive, including `_`-prefixed partials), or
  stdin (`-`, as a filter); `--check` exits non-zero without writing when anything would
  change, and `--diff` prints a unified diff (colorized on a TTY) without writing. New
  public `mds-core` API: `format_str` / `format_str_with`. (#60)

- **Native Python bindings** (`crates/mds-python`, PyO3 + maturin), to be distributed
  as `markdown-script` on PyPI (importable as `markdown_script`). Seven functions — `compile`, `compile_file`,
  `compile_virtual`, `check`, `check_file`, `check_virtual`, and `scan_imports` —
  with idiomatic keyword-only signatures. Results are typed, frozen, and picklable
  (`CompileResult` / `Message` / `Span` / `CheckResult`), and failures raise a native
  `MdsError` carrying `.code` / `.message` / `.help` / `.span`. Ships `.pyi` stubs +
  `py.typed` and exposes `__version__`. Output is byte-identical to the Rust,
  Node.js, and WASM bindings (shared core serializer). Built as an `abi3-py311`
  (`cp311-abi3`) extension; each compile releases the GIL and the module is
  free-threading ready (`gil_used = false`), enabling multi-threaded use.
  Cross-platform wheel matrix and PyPI publishing are a tracked follow-up (#132) —
  for now, install from source: `pip install ./crates/mds-python`. (#59)

- **`mds lint`** — 10-rule static analyzer for `.mds` templates (#61). Available
  across all surfaces (CLI, Rust, napi, WASM, Python). The per-file and
  per-diagnostic canonical JSON payload is byte-identical across all surfaces;
  binding surfaces (napi, WASM, Python) additionally expose a `lint_warnings`
  channel absent from the CLI surface (see #224 in this block).

  **Rules** (individually configurable via `mds.json` `lint.rules` or the
  `rules` API option; severities differ per rule):
  - `unused-variable` (warn): frontmatter key defined but never referenced in the body
  - `unused-import` (warn): `@import` never used in the file (Tier B: auto-fixed only for standalone files)
  - `unused-function` (warn): `@define` function never called in the file (Tier B: auto-fixed only for standalone files)
  - `shadow-variable` (off by default / info when enabled): inner-scope variable shadows an outer-scope variable; must be enabled via `mds.json`
  - `empty-block` (warn): `@if`/`@elseif`/`@else`/`@for`/`@define`/`@message` body is empty or whitespace-only (auto-fixable)
  - `redundant-else` (warn): `@else` body is structurally identical to the `@if`/`@elseif` then-body (Tier C — never auto-fixed)
  - `unreachable-branch` (error): branch condition is always-true or always-false (auto-fixable)
  - `duplicate-import` (error): same file imported more than once (auto-fixable)
  - `duplicate-export` (error): same export name defined more than once (auto-fixable)
  - `legacy-interpolation` (warn): single-brace `{x}` interpolation syntax superseded by `{{x}}` — flags all occurrences requiring migration to the double-brace form (auto-fixable)

  **CLI** (`mds lint`): file, directory, and stdin input modes; `--fix` for
  auto-fixable issues (Tier A always; Tier B for standalone files); `--check`
  and `--diff` preview modes for CI; `--format json` for machine-readable output;
  `--quiet` to suppress warnings; `--vars`/`--set`/`--set-string` for variable
  overrides forwarded to the check gate.

  **Exit codes** (lint-specific): `0` = clean, `1` = warnings only, `2` = errors
  or analysis failure, `3` = resource limit.

  **Canonical JSON shape** (keys alphabetical, BTreeMap order):
  ```json
  {"files":[{"diagnostics":[...],"file":"template.mds"}],"truncated":false,"version":1}
  ```

  **Library API**: new public functions in `mds-core` — `lint`, `lint_str`,
  `lint_str_with`, `lint_virtual`; `LintResult`, `LintDiagnostic`,
  `LintConfig`, `Severity` types.

  **napi** (`@mdscript/mds-napi`): `lint`, `lintFile`, `lintVirtual` exports.

  **WASM** (`@mdscript/mds-wasm`): `lint`, `lintVirtual` exports.

  **Universal TypeScript** (`@mdscript/mds`): `lint()`, `lintFile()`,
  `lintVirtual()` with full TypeScript types (`LintResult`, `LintDiagnostic`,
  `LintSpan`, `LintFileResult`, `LintOptions`, `LintFileOptions`). Both native
  and WASM backends implement the full surface; `lintFile()` on the WASM backend
  uses `buildModulesMap` for `@import` resolution.

  **Python** (`markdown_script`): `lint()`, `lint_file()`, `lint_virtual()` with keyword-only
  `rules` and `base_path` / `vars` options; `LintResult` with `.version`, `.truncated`,
  `.files`, `.to_dict()`, `.to_json()`. Stubs shipped in `_markdown_script.pyi` / `__init__.pyi`.

  **Backend interfaces** (`MdsBaseBackend`, `MdsNodeBackend`): `MdsBaseBackend` gained
  `lint` and `lintVirtual` as required members; `MdsNodeBackend` gained `lintFile`. These
  interfaces are internal to the package — defined in `packages/mds/src/index.ts`, which is
  not listed in the `@mdscript/mds` export map and is removed in this release (see
  `### Removed`). No migration is required for consumers of the published package.

- **Source Map v3** (#62). Compile calls can now produce a [Source Map v3](https://sourcemaps.info/spec.html)
  document alongside the rendered output.

  **CLI** (`mds build`): `--source-map` writes a `<output>.map` sidecar and leaves
  the compiled output byte-identical to a no-flag build (ADR-002). `--inline` embeds
  the map as a `<!--# sourceMappingURL=data:... -->` HTML comment at the end of the
  output; no sidecar is written (requires `--source-map`). `--no-source-map` suppresses
  generation when `build.source_map=true` is set in `mds.json`. `--embed-sources`
  (requires `--source-map`) embeds the original source text as `sourcesContent`.

  **Rust** (`mds-core`): new `compile_str_with_deps_opts`, `compile_with_deps_opts`,
  `compile_virtual_with_deps_opts` functions accept `CompileOptions { source_map: bool,
  include_sources_content: bool }`. `CompileResult` carries `source_map: Option<SourceMap>`.

  **Node.js** (`@mdscript/mds-napi`, `@mdscript/mds`): pass `{ sourceMap: true }` (and
  optionally `{ sourcesContent: true }`) to `compile()` or `compileFile()`. The returned
  result gains a `sourceMap` key when source maps are enabled.

  **WASM** (`@mdscript/mds-wasm`): same `sourceMap`/`sourcesContent` options on `compile()`.

  **Python** (`markdown_script`): `compile()`, `compile_file()`, and `compile_virtual()` accept
  `source_map=True` and `sources_content=True` keyword arguments. Results expose a
  `.source_map` property (`dict | None`).

  **Cross-field invariant**: passing `sourcesContent: true` (or `sources_content=True`)
  without `sourceMap: true` (or `source_map=True`) is rejected on all surfaces — the
  CLI rejects the combination at argument-parse time (clap `requires`; exit code 2);
  the library bindings (napi/WASM/Python) raise `mds::invalid_options`. Messages-mode
  templates silently degrade: `sourceMap` is absent from the result and a warning is
  emitted.

  **⚠ Privacy warning**: `--embed-sources` / `sourcesContent: true` / `sources_content=True`
  includes the full original template source in the map file — including any hardcoded
  secrets or PII. Only use in trusted build environments.

- **Partial fix application** for `mds lint --fix`: when a batch of fixes partially
  applies (some edits are accepted, some are rejected due to post-fix regression),
  the CLI now reports `"N of M fixes applied"` and writes the best accumulated state
  to the file. Previously, a partial batch was all-or-nothing (either all or nothing
  applied). (#196)

- **`type_mismatch` errors now carry a source span** (file + line + column) pointing
  to the `@if` or `@elseif` directive that triggered the comparison. The span is
  propagated through all surfaces (CLI miette code frame, napi `.span`, Python
  `.span`, WASM error object). (#196)

- **Spans on `mds::name_collision` errors** in `@export *` (wildcard), alias-import,
  and merge-import paths. The error now points to the collision site instead of the
  file root. (#196)

- **Spans on unclosed-block errors**: `@if`/`@for`/`@define`/`@message` blocks that
  are never closed now produce `mds::syntax` errors anchored at the opening directive.
  (#196)

- **`\{` escape hint on unclosed interpolation brace**: when the compiler encounters
  an unclosed `{` (brace without a matching `}`), the error now includes the hint
  "to include a literal `{`, escape it as `\{`". (#196)

- **`ArityMismatch` help text**: function-call arity errors now include a help string
  pointing users to check the call site and the `@define` signature. (#196)

- **Per-branch `@elseif` offset** in the AST (`ElseifBranch.offset`): lint diagnostics
  for `empty-block`, `unreachable-branch`, and `duplicate-@elseif` now anchor at the
  `@elseif` directive span rather than the parent `@if` opener. (#196)

- **`format_str_named(source, base_dir, file_name)`** — new public `mds-core` API that
  threads a caller-supplied file name through the formatter so that any `mds::syntax`
  errors emitted during formatting name the file rather than using a generic sentinel.
  `mds-cli`'s `mds fmt` uses this to show the actual file path in error output. (#196)

- **`mds fmt --check` summary now includes unchanged count**: the directory-mode summary
  under `--check` is now `"N would reformat, M unchanged, K failed"` (previously `"N
  would reformat, K failed"`). (#196)

- **napi workspace `build` script**: `crates/mds-napi/package.json` gains a `build`
  script (`napi build --release --no-js`) for local development. (#196)

- **Block-span lint fixes — `--fix` now removes whole blocks** (`@if`/`@for`/`@define`
  spans) for the `empty-block`, `unreachable-branch`, and `unused-function` rules.
  Previously the fixer could only remove a single directive line, leaving the
  matching `@end` orphaned; the reverify gate would catch the resulting parse error and
  decline the fix, making these rules report-only in practice (tracked as limitation
  in #172). The implementation now threads `end_offset` through the AST
  (`IfBlock`, `ForBlock`, `DefineBlock`) and uses a `FixLineSpan` descriptor
  (byte range of the full block) to perform whole-block removal. Containment dedup
  in the planner coalesces overlapping spans and deduplicates identical fix ranges
  across rules. JSON `"fixable"` is now `true` only when an actual `FixLineSpan`
  is deliverable and the tier gate passes. The reverify gate still applies
  fail-closed — if recompile fails, the fix is reported not applied.

- **Per-file `mds.json` discovery in `mds lint` directory mode**: when linting a
  directory, the nearest `mds.json` is now located by walking up from **each input
  file** independently (with a cached walk-up per directory). Previously a single
  config at the lint-root directory was applied to all files. A malformed config in
  a subdirectory now produces a per-file error entry and contributes to exit code 2
  rather than aborting the entire run.

- **`mds::invalid_vars`** — new error code for malformed or non-object `--vars`
  JSON (exits 1). A missing `--vars` file continues to use `mds::file_not_found`
  (exits 2). The two failure modes were previously reported as the same generic error.

- **Python typed lint result classes** (`crates/mds-python`): `LintDiagnostic` and
  `LintFileReport` are now typed, frozen `#[pyclass]` instances. `LintResult.files`
  returns a list of `LintFileReport` objects rather than raw dicts. Stubs
  (`.pyi` files) and the `mypy`/`pyright` typecheck sample are updated accordingly.

- **Python `CompileResult.to_dict()` always includes `"sourceMap"` key**: the key is
  present with value `None` when no source map was generated, and with the map dict
  when one was. `to_json()` stays canonical (omits the key when absent) — the
  asymmetry is intentional and documented.

- **WASM CI size guard raised from 800 K to 850 K**: the branch's core growth
  (span attribution machinery, `end_offset` fields, `FixLineSpan` planner) pushed
  the optimized WASM binary to approximately 808 KB locally. The guard in `ci.yml` was raised
  accordingly. CI-measured size after all wave PRs: 836,126 bytes (Binaryen v129; the
  local wasm-opt v117 bundled by wasm-pack reads roughly 2-3 KB higher).

- **Code of Conduct** (#38): `CODE_OF_CONDUCT.md` at the repository root, using
  Contributor Covenant 2.1 with `deanshrn@gmail.com` as the enforcement contact.
  Linked from `CONTRIBUTING.md` and `README.md`.

- **Source-hygiene CI gate** (#288): `scripts/verify-no-control-bytes.mjs` scans
  every tracked file for hazardous codepoints — C0 control characters (excluding
  TAB and LF), DEL, C1 (at codepoint level, catching UTF-8-encoded NEL U+0085),
  the twelve `Bidi_Control=Yes` characters (Trojan Source / CVE-2021-42574), the
  JavaScript line/paragraph separators U+2028 and U+2029, and U+FEFF (BOM).
  Runs in CI on every pull_request and on tag pushes (release.yml). An opt-in
  pre-commit hook (`scripts/hooks/pre-commit`) is provided; it reads the staged
  blob via `git cat-file`, not the working tree. Also remediates seven live
  U+0085 bytes that had been injected into tracked source by the edit tooling
  (PF-018).

- **Pre-merge check verifier** (#289): `scripts/verify-pr-checks.mjs` guards
  against PF-017 (a cancelled CI run reads as "not failing" to `gh pr merge
  --admin`). It evaluates four tiers: Tier A asserts every required
  branch-protection context is `completed+success`; Tier A+ (`EXPECTED_CONTEXTS`)
  asserts locally-named jobs are present and passing regardless of branch
  protection — absence is FAIL, not advisory (ADR-009, PF-013); Tier B fails on
  any non-required check-run that concluded
  `failure/cancelled/timed_out/action_required/stale`; Tier C (legacy commit
  statuses) is advisory. It emits a `gh pr merge --squash --admin
  --match-head-commit <sha>` command pinned to the verified SHA. Exit 0: Tier A,
  Tier A+, and Tier B pass; exit 1: any Tier A, Tier A+, or Tier B failure, or
  zero check-runs found; exit 2: tool/permission errors.

- **`MdsError::source_name() -> Option<&str>`** — a new method that returns the name embedded
  in the error's `NamedSource`, or `None` for errors without a source (e.g. `MdsError::Io`).
  `source_name()` is domain-neutral; callers that need to detect the string-source analysis
  path should use `MdsError::is_string_source()` rather than comparing the returned name
  against the sentinel value themselves — the internal sentinel is `pub(crate)` and is not
  reachable from downstream crates.

- **`MdsError::is_string_source() -> bool`** — a new predicate that returns `true` when the
  error was produced by the string-source analysis path (`resolve_source_intrinsic`). Use this
  instead of comparing `source_name()` against a bare string literal: the internal sentinel
  (`SOURCE_LABEL`) is `pub(crate)` and is not accessible from downstream crates.


### Changed

- **TypeScript: `LintDiagnostic.help`, `LintDiagnostic.span`, and `LintDiagnostic.fix_edits`
  are now required keys typed `| null`** (`help: string | null`, `span: LintSpan | null`,
  `fix_edits: Array<{start, end, new_text}> | null`). The JSON wire format has always emitted
  all three keys on every diagnostic — `null` (never an absent key) when no hint, span, or
  edits are available — so the optional `?:` declarations were wrong in both directions: they
  admitted an `undefined` arm the runtime never produces and let literals omit keys that are
  always present. This is a semver event for consumers who pattern-matched on
  `diag.span !== undefined` to detect the no-span case; use `diag.span !== null`.

- **`mds build --quiet <dir>` no longer prints its summary line on a fully-successful run (#216).**
  Previously `mds build --quiet <dir>` printed `N built, 0 failed` even when every file
  succeeded. CI jobs that grep for `N built` in their logs should note that this line is now
  suppressed under `--quiet` on a clean run. When any file fails the summary is still always
  printed, so a non-zero exit under `--quiet` is never unexplained. Exit codes are unaffected.

- **`mds lint --quiet` now suppresses the remaining `--fix` status messages (#216).** The
  `fix rejected: <reason>` notice (emitted when the three-tier safety gate refuses a fix and
  leaves the file unchanged) and the `diagnostic cap (N) reached` notice are now suppressed
  under `--quiet` in **all three input modes** — directory, single file, and stdin. Previously
  the apply-path `fix rejected:` notice was ungated in all three modes, so `mds lint --fix
  --quiet` printed it to stderr under directory, single-file, and stdin input alike. The
  preview-path copy (under `--fix --check` or without `--fix`) was already `--quiet`-gated in
  most modes but remained ungated in `--format json` directory mode. The `diagnostic cap (N)
  reached` notice was ungated in single-file and both directory modes; in stdin mode it is newly
  added by this release (stdin previously had no cap notice at all — see Added below).
  Additionally, `Fixed: <path>` and `Would fix: <path>` confirmation lines are newly added to
  `--format json` directory mode — previously these lines appeared only in `--format human`;
  all three new emitters are `--quiet`-gated from the start. Scripts that grep stderr for
  `fix rejected` must drop `--quiet`. Exit codes are unaffected, and error-severity diagnostics
  still print under `--quiet` as always.


- **Unknown lint rule names now emit a warning instead of being silently ignored
  (#224).** Previously an unrecognised rule name in `mds.json`'s `lint.rules` object
  (or in the `rules` option on a binding surface) was silently accepted: the rule had
  no effect and nothing signalled that the key was misconfigured. Now the unknown name
  is reported and linting continues — **exit codes are unchanged**, the JSON envelope on
  stdout is unchanged, and the rule is still not enforced (it does not exist). This
  surfaces typos without hard-failing a config that names a rule added in a newer
  release.
  - **CLI**: the warning goes to **stderr**, never stdout, so `mds lint --format json`
    still writes a single valid JSON document. `--quiet` suppresses it. Singular and
    plural formats (offenders sorted lexicographically):
    - `warning: in mds.json: unknown lint rule 'NAME'; recognised rules are: …; ignoring`
    - `warning: in mds.json: unknown lint rules: 'A', 'B'; recognised rules are: …; ignoring`
  - **napi / WASM / Python**: the warning is surfaced as `lint_warnings: string[]` on
    the lint result. In the JSON wire form and in `to_dict()` / `to_json()` output, the
    key is absent (not `null`, not `[]`) when no warnings occurred. On the Python
    live-object surface, `LintResult.lint_warnings` is a property that always exists
    and returns an empty list when no warnings occurred. The message body is shared with
    the CLI via `mds::format_unknown_rule_names_warning` (AC-224-3 met under amended
    criterion, repo-owner ruling 2026-08-16: shared body, shared recognised-rules list,
    shared sort order; the CLI adds a `"warning: in mds.json: "` provenance prefix that
    the bindings cannot provide because their rules arrive in the caller's options
    object, not a config file). The bindings use the body as-is:
    - Singular: `unknown lint rule 'NAME'; recognised rules are: …; ignoring`
    - Plural:   `unknown lint rules: 'A', 'B'; recognised rules are: …; ignoring`
    The recognised-rules list, sort order, and name wire-escaping are all shared.
    Per-surface parity (PF-007): each surface's format is asserted by its own tests.
  - Only `mds lint` reads `lint.rules`, so only `mds lint` warns. `mds build`,
    `mds fmt <DIR>`, and `watch` read `mds.json` via `load_config` but deserialize
    the `lint` field without calling `load_lint_config` — an accepted D2(a)
    asymmetry, not an oversight (see build.rs:49-51). `mds check` and `mds fmt
    <FILE>` do not call `load_config` at all. The D2(a) invariant is held in CI by
    the `build_unknown_lint_rule_in_mds_json_emits_no_warning` and
    `fmt_unknown_lint_rule_in_mds_json_emits_no_warning` tests in `cli_build.rs`,
    each with a positive-control arm (unknown severity causes non-zero exit, proving
    `load_config` was reached). Those tests mechanically hold the AC-224-14
    watch-path invariant: `watch.rs:822` calls `load_config(...).unwrap_or(None)`;
    because `build` and `mds fmt <DIR>` share the same `load_config` implementation,
    a passing build or dir-fmt proves `load_config` returns `Ok` for configs with
    unknown rule names, so `unwrap_or(None)` cannot collapse `output_dir` to `None`
    on account of an unknown lint rule name alone.
  - Unknown **severity values** continue to hard-fail with `mds::invalid_options`. The
    asymmetry is deliberate: severities are a closed set, rule names grow every release.

- **napi and Python `compileFile` / `compile_file` now emit root-relative
  `sources[]`** in Source Map v3 output. Previously these surfaces emitted the
  absolute filesystem path as `sources[0]` (e.g. `/home/user/project/src/foo.mds`);
  now they emit a slash-separated path relative to the project root found via
  `.mdsroot` / `.git` walk-up (e.g. `src/foo.mds`). The `@mdscript/mds`
  universal package's `compileFile` previously returned different `sources[]`
  depending on which backend `init()` loaded (absolute on native, root-relative via
  `buildModulesMap` on WASM); both backends now produce identical root-relative paths.
  Code that compares `sources[0]` to an absolute path must be updated. (#3)

- **Inline stdout source-map absolute-path leak fixed**: `mds build --source-map
  --inline -o -` and `mds build --source-map -o -` no longer leak absolute filesystem
  paths in the embedded `sourceMappingURL` data-URI; sources are relativized against
  the current working directory. Previously the output path was `None` for stdout
  builds, causing the relativization step to short-circuit and leave absolute paths.
  (#196)

- **`mds build --inline -o -` for stdin input is now allowed**: previously rejected
  with an error. Inline and sidecar source maps now work identically for stdin and
  file inputs. The `sources[0]` label is `"<stdin>"` for stdin builds. (#196)

- **lint `--fix --check` and `--fix --diff` are now honest gated previews**: the
  preview pass runs through the same reverify gate as apply. Fixes that would be
  rejected (overlap, post-fix regression) are reported as `"fix rejected: <reason>"`
  rather than silently shown as `"would fix"`. Directory mode `--fix --check` exits 1
  when any file has fixable issues. (#196)

- **Overlap-rejected fix plans are now surfaced**: when `lint --fix` finds overlapping
  byte ranges (two rules targeting the same span), the plan is no longer silently
  abandoned. The overlap is reported so users know a fix exists but could not be auto-
  applied. (#196)

- **`mds fmt` errors name the file**: formatting errors emitted to stderr now include
  the file path as a prefix (e.g. `"src/foo.mds: formatter_invariant: …"`). Previously
  file context was absent, making batch `mds fmt .` errors hard to trace. (#196)

- **`--vars` JSON errors name the file**: when a `--vars` JSON file is malformed or
  does not contain a top-level object, the error message now includes the file path.
  (#196)

- **stdin `mds lint` code frames**: lint diagnostics for stdin input now include a
  miette code frame with `<stdin>` as the source label. Previously stdin lint
  diagnostics lacked source context. (#196)

- **Bare relative filenames now work** for all subcommands and the `compile_str`
  binding family. Running `mds build foo.mds` (without a `./` prefix) from the file's
  directory previously failed on some platforms because the parent-path resolution
  produced an empty path instead of `.`. Fixed by `effective_parent` in `fs.rs`. (#196)

- **`mds fmt` formatter-invariant gate false positive on trailing blank lines is
  fixed**: templates containing trailing blank lines (e.g. `@if … @end\n\n`) were
  incorrectly rejected by the safety gate with `mds::formatter_invariant` after being
  formatted. The gate now correctly ignores insignificant trailing whitespace. (#196)

- **Lint diagnostic messages now consistently end with a period** (G3 message-copy
  consistency): all `empty-block` and `unreachable-branch` rule messages are
  punctuated uniformly. (#196)

- **Messages-mode source-map warning reworded and deduplicated**: the warning emitted
  when `sourceMap: true` is requested on a messages-mode template now reads "source
  maps are not supported for messages-mode templates (@message blocks); no source map
  will be generated" across all surfaces. The warning is emitted exactly once per
  compilation (previously it could appear twice for some template shapes). (#196)

- **`mds::syntax` error label no longer duplicates the message**: the miette diagnostic
  label was previously set to `{message}` (same as the headline), producing redundant
  output in code-frame renderings. It now reads `"syntax error occurred here"`. (#196)

- **Imported-macro `type_mismatch` errors now point to the defining file**: when a
  type mismatch is raised inside a `@define` body that was imported from another file,
  the error frame now names the helper file and shows the relevant line (e.g.
  `helper.mds:3:5`) rather than pointing at the call site in the importing file.
  Implemented via `FunctionDef.origin` (always-populated, one `Arc::from(source)` per
  module) and `EvalContext.body_origin` (LIFO swap around body evaluation). The
  performance trade-off (one Arc per module instead of zero) is an explicit
  AC-PERF-01 relaxation accepted for span correctness.

- **Parser syntax errors now carry directive-line spans**: approximately 20 previously
  spanless `mds::syntax` errors now include a source span pointing at the directive
  line that caused the error (implemented via `MdsError::or_span`). This affects
  common mistakes such as unclosed strings in frontmatter and malformed directive
  arguments.

- **`ArityMismatch` help now shows the expected signature**: the help text for a
  wrong-argument-count error now includes the function's expected call form (e.g.
  `pair(a, b)` or `f(x, y="admin")`), rendered from the `@define` parameter list.
  Previously it only said to check the call site.

- **`TypeMismatch` help text rewritten**: the help message now distinguishes three
  scenarios — comparing a variable to a literal of a different type (suggests an
  explicit conversion), using a non-boolean value in an `@if` truthiness check (notes
  that any non-null, non-false value is truthy), and confusion from `--set` type
  coercion (suggests `--set-string` to keep a string value byte-for-byte).

- **`--vars` missing file exits 2 with `mds::file_not_found`**: previously a missing
  `--vars` path produced a generic I/O error. It now exits 2 (I/O error) with a
  structured `mds::file_not_found` diagnostic including a help note.

- **Config-sourced `source_map=true` degrades gracefully on stdout output**: when
  `build.source_map=true` is set in `mds.json` and the output is stdout (`-o -`),
  the build now proceeds with exit 0 and a single warning naming the config file
  (suggesting `--no-source-map` or `-o <file>`). Previously this combination produced
  a confusing double-error. An explicit `--source-map -o -` flag combination still
  hard-errors with an extended message (`-o <file>` / `--out-dir` / `--inline` /
  `--no-source-map`).

- **Config `embed_sources=true` without `source_map=true` now warns** at all merge
  sites (mds.json merge, `--vars` merge, CLI flag merge). Previously the warning was
  emitted inconsistently.

- **`mds fmt` and `mds lint` check path existence before checking the `.mds`
  extension**: a path that does not exist now exits 2 with `mds::file_not_found`
  (rather than the "not an MDS file" extension error). `mds lint` preserves the JSON
  envelope for a missing-file error in `--format json` mode.

- **WASM `check()` rejects `sourceMap`, `sourcesContent`, and unknown option keys**
  with `mds::invalid_options`. Previously these keys were silently ignored by the
  WASM backend's `check` function.

- **Python `check()` rejects `source_map` and `sources_content` options** with
  `mds::invalid_options`. These options are valid for `compile()` but not for
  `check()`.

- **Fix-rejection message is now actionable**: when the reverify gate declines a fix
  (because the edited source fails to reparse or produces different output), the
  message now reads "could not verify fix — the edited source did not re-parse
  cleanly (reason); leaving the file unchanged" rather than a generic internal note.

- **`unused-import` documented as report-only in practice**: the JSON `"fixable"` key
  for `unused-import` findings is always `false`. A file that triggers this rule has
  at least one `@import` directive, which makes it non-standalone; Tier B fixes
  require a standalone file, so the fix is never delivered. The rule is worth keeping
  for awareness — it clears as a side effect of applying other fixes (e.g. removing a
  duplicate import that was also the unused one).

- **WASM binary size reduced via wasm-opt flag tuning and rustc toolchain pin**: the wasm job
  now pins rustc to 1.96.0 so the size guard measures code changes rather than compiler drift;
  wasm-opt flags were tuned (`-Oz --flatten --rereloop -Oz --converge --strip-producers`) and
  four tie-free sort sites switched to `sort_unstable`. CI-measured size: 836,126 bytes
  (Binaryen v129) against the 850,000-byte guard.

- **Python distribution renamed: `mdscript` → `markdown-script`; import as `markdown_script` (#292, ADR-012).**
  The PyPI name `mdscript` is held by a genuine dormant 2021 project with a direct
  topical collision (`top_level.txt` is exactly `mdscript`), and there is no PEP 541
  route for reclaiming it. Both the distribution name and the importable module name
  must change together because they were identical before (`mdscript`/`mdscript`). The
  private extension module is renamed from `_mdscript` to `_markdown_script` for
  consistency with the new public package name.

  This rename is pre-publication: `publish = false` in `crates/mds-python/Cargo.toml`
  and there is no PyPI publish step in `release.yml`, so there are zero existing PyPI
  consumers. No deprecation shim or compat alias is provided.

  Migration: `pip install markdown-script` (hyphen), then `import markdown_script` (underscore).

### Deprecated

- **`mds::fix::apply_fixes` is deprecated in favor of `apply_fixes_incremental` (#209).**
  The replacement applies the same ADR-004 three-tier reverify-gate safety contract with a
  batch-first attempt plus a bounded per-edit fallback, salvaging the safe subset of fixes
  when some edits fail the reverify gate rather than refusing the whole batch.

  Two behavioral differences require manual migration:

  - **Closure bound**: `apply_fixes` takes `F: FnOnce`; `apply_fixes_incremental` requires
    `F: Fn` because the reverify closure may be called more than once. A move-once closure
    cannot be migrated mechanically.
  - **New reachable outcome**: `apply_fixes_incremental` can return
    `FixOutcome::PartiallyFixed` when some edits are accepted and some are refused.
    `apply_fixes` never returns `PartiallyFixed`. Because `FixOutcome` is
    `#[non_exhaustive]`, existing wildcard arms compile unchanged, but a wildcard that
    swallows `PartiallyFixed` silently discards partial results.

  Scheduled for removal in v0.5.0; tracked in GitHub issue #304. The six ADR-004
  regression tests pinned only against `apply_fixes` must be ported or retired before
  the v0.5.0 tag (see #304 for the enumerated list with line numbers and the behavior
  each test pins).

### Removed

- **`mds::LintConfig::from_rules` removed (#308).** This function was not present in
  any published release: `crates/mds-core/src/lint/config.rs` did not exist at `v0.3.0`.
  `LintConfig::from_rules_checked` (#224) is the current API for building a `LintConfig`
  from a rule name map.

- **`packages/mds/src/index.ts` removed.** This file was not listed in the package
  `exports` map (which resolves only `./dist/node.js` and `./dist/browser.js`), so no
  supported import path from `@mdscript/mds` is affected. The internal backend interfaces
  it defined — `MdsBackend`, `MdsBaseBackend`, `MdsNodeBackend`, `WasmModule`,
  `initWasmNode`, `initWasmBrowser`, and `createWasmBackend` — were never reachable from
  `@mdscript/mds` via a published import path.

### Fixed

- **`basePath` option is now honored on `compile()`, `check()`, and `lint()` (#180).**
  Previously `basePath` was accepted by the unknown-option validator (so no error was
  thrown) but was silently discarded before reaching the backend: the forwarding builders
  (`compileOpt`/`varsOpt`) never included it in what they passed through. Templates
  containing `@import` or `@extends` directives compiled with a string-source call and a
  `basePath` option would either fail to resolve their imports (native backend) or fail
  silently (WASM backend). The fix adds `basePath` to both `CompileOptions` and
  `CheckOptions` and propagates it to the backend for the string-source methods
  (`compile`, `check`). `compileFile` and `checkFile` deliberately exclude
  `basePath` — the base directory for file operations is derived from the file
  path itself (see the [BREAKING section above](#breaking--file-method-basepath-rejection-typescript-option-types-and-wasm-basepath-rejection-180-213)).

  The WASM backend has no filesystem access and cannot resolve file-relative imports; it
  now **rejects** a non-null `basePath` immediately with `mds::invalid_options` instead
  of silently ignoring it, so misconfigured callers receive an actionable error rather
  than a silent wrong answer. `{basePath: undefined}` is treated as absent on both
  backends (`!= null` check; value-is-intent). To use `basePath` with import resolution,
  set `MDS_BACKEND=native`.


- **`mds build -o build/out.md` with sources in `src/` again emits map-relative
  paths** (e.g. `../src/foo.mds`) in the sidecar `.map` file and inline source map.
  The `source_map_base` field added to `CompileOptions` tells `relativize_source`
  to emit paths relative to the map file's parent directory (as the Source Map v3
  spec requires) rather than root-relative. Without this, a source `src/foo.mds`
  compiled to `build/out.md` with `--source-map` would emit `src/foo.mds` in the
  map instead of the spec-correct `../src/foo.mds`. Root-relative emission
  (`source_map_base: None`) is now the default for all binding surfaces (napi,
  Python, WASM), which never write map files to disk. Map-relative paths are emitted
  only when the sidecar map file is written inside the project root (located via
  `.mdsroot` / `.git` walk-up); when the map lands outside the root, paths remain
  root-relative, and a `..`-escaping reference (a source outside the project root)
  falls back to the basename. (#3)

- **Code fences: tilde (`~~~`), indented, and blockquoted variants are now recognized**
  as passthrough regions. Previously only `` ``` ``-fences that started at column 1
  were treated as code — a `~~~` fence, a `` > ``` `` blockquote fence, or a fence
  indented with spaces/tabs would allow interpolation and directive parsing inside,
  silently corrupting output for affected templates. The lexer now matches any fence
  that starts with `[ \t>]*` followed by three or more matching backticks or tildes.
  (#149)

- **Interpolation errors now suggest `\{`** in the help text when a closed interpolation
  contains an invalid expression (e.g. `{foo bar}` or `{1+2}`). Helps users who intended
  a literal `{` but received a parse error on the expression inside. (#153)

- **Windows: string-source `@import`/`@extends` now resolve relative imports
  correctly.** `std::fs::canonicalize` returns a `\\?\` verbatim extended-length path
  on Windows, and inside a `\\?\` prefix `/` is a literal character, not a path
  separator — so building the in-memory-source base key with
  `format!("{canonical}/<source>")` produced a key that `Path::parent()` could not
  strip back to the base directory, silently resolving relative imports against the
  wrong directory. Fixed by eliminating the synthetic `<source>` key entirely: the
  importing directory is now carried directly as `ctx.base_dir` and passed to
  `FileSystem::normalize_in_dir`, so no synthetic path component is ever constructed
  or decomposed. Fixes napi `compile`/`check(src, { basePath })`, Python
  `compile`/`check(src, base_path=...)`, and CLI `mds build -` / `mds check -`
  (stdin) — all share the same resolution path. POSIX behavior is unchanged. (#133,
  #146)

- **Messages-mode stdout no longer produces a double-error**: previously, when a
  messages-mode template was built with a stdout output path (`-o -`) and
  `source_map=true` (from config), two overlapping errors could fire. The
  messages-mode stdout path now emits exactly one warning.

- **`mds lint --fix --format json <file>` no longer emits `"file": "input.mds"`
  for residual diagnostics.** In single-file mode with both `--fix` and
  `--format json`, the `files[].file` key in the JSON output for residual
  (post-fix) diagnostics was the internal VFS label `"input.mds"` instead of the
  real file basename.  The reverify closure inside `plan_and_apply_fixes` calls
  `lint_str_with`, which sets `diag.file` to `STRING_SOURCE_MAP_LABEL`; the
  resulting residual was not relabeled before `emit_result`.  Fixed by calling
  `set_diag_display_path(&mut residual, filename)` in the `Fixed` and
  `PartiallyFixed` match arms of `run_lint_file`, mirroring the existing relabel
  in directory mode (which was already correct).

- **Python `LintDiagnostic.to_dict()` now conditionally includes `"line"` and `"column"` in the `span` object; `LintResult.files[]` now parses these fields from backing JSON.** Previously `to_dict()` dropped `"line"` and `"column"` unconditionally, emitting only `{"offset": …, "length": …}` in the `span` sub-dict. A caller round-tripping a user-constructed `LintDiagnostic` through `to_dict()` previously received `{"offset": N, "length": M}` and now receives `{"column": …, "length": M, "line": …, "offset": N}` — breaking golden-file assertions and strict JSON-schema validators using `additionalProperties: false`. No built-in lint rule sets `"line"` or `"column"`, so live lint output from the engine is unchanged. `LintResult.files[]` previously hardcoded `line=None` and `column=None` when parsing backing JSON; it now reads the actual values.

### Security

- **Source Map v3 `sources[]` no longer leaks absolute filesystem paths** across
  all surfaces. Previously, `compileFile` on napi and Python emitted the absolute
  filesystem path (e.g. `/home/user/project/src/foo.mds`) as `sources[0]` in the
  generated Source Map v3. Shipped source maps and inline maps embedded with
  `--inline` could expose the full path of the machine that compiled the template,
  a privacy-significant information disclosure. Fixed by the `relativize_source`
  choke-point in `crates/mds-core/src/source_path.rs` (ADR-005 Phase A): all
  surfaces now emit root-relative paths (e.g. `src/foo.mds`) relative to the
  project root (located via `.mdsroot` / `.git` walk-up), and `..`-escaping
  references outside the project root fall back to the basename. (#3)

- **Bundler `metadata.dependencies` no longer embeds absolute host paths in emitted
  bundles.** The `@mdscript/bundler-utils` transform (behind the vite, rollup,
  webpack, and rspack plugins) serialized each compiled template's dependency list
  into the generated module's `metadata.dependencies` literal as absolute filesystem
  paths, so a production bundle could ship the full path layout of the machine that
  built it — reproduced in both vite and rollup builds. The emitted literal now
  carries project-root-relative POSIX paths (the same `.mdsroot` / `.git` root
  walk-up as the `sources[]` fix above), with a basename fallback for paths that
  escape the project root or sit on a foreign drive. Watch wiring is unaffected —
  the dependency paths handed to the bundlers' watch APIs are absolutized
  separately; see the companion entry under Fixed.

- **Control-byte injection hardening (CWE-150 / #176):** Raw C0 / DEL / C1
  control bytes in `.mds` source content could reach terminal stderr and
  JS / Python / WASM API error messages, enabling terminal escape-sequence
  injection. The serialization and diagnostic-render boundaries hardened here are
  `MdsError::serialize()` (inherited by all three binding layers),
  `LintResult::to_canonical_json()` including the `"file"` group key,
  `CompileResult::to_canonical_json()` warnings, and the CLI render path. That is
  an audit list, **not a closed set**: the governing rule is the per-field one
  below, and the residual it leaves is named there. Enumerating boundaries is
  exactly the framing this changelog retires further down.
  The CLI render path (PF-014 redesign) sanitizes the renderer's *source-excerpt*
  input byte-length-preservingly — hostile C0/DEL/C1 bytes become `?` (C0/DEL) or
  NBSP (C1) so span offsets and caret columns stay exact and miette's own SGR
  colour codes survive intact on TTY. `message` and `help` are renderer inputs too,
  but they are `\uXXXX`-escaped rather than length-preserved; only source text
  carries the byte-length invariant. A new
  `MdsError::display_sanitized()` public API is provided for Rust consumers;
  the raw `Display` impl is preserved with an explicit unsafety contract in
  its rustdoc. `span` byte offsets, `fix_edits` byte ranges, and `rule`
  identifiers are deliberate exclusions — they carry position data, not
  terminal-bound text. (#176)

- **CLI error *message* text is now escaped too (#176).** The hardening above
  covered rendered source excerpts, filenames, and the diagnostic wire boundaries, but a
  diagnostic's own message and help text still reached stderr raw. Both CLI error
  families interpolate untrusted input into their messages — compiler errors carry
  template text (`invalid include alias: '<alias>'`) and CLI errors carry `mds.json`
  values and filesystem paths (`mds.json output_dir '<value>' must not contain '..'`)
  — so a hostile `.mds` file or config value could still emit raw ANSI escape
  sequences to a terminal. `mds build`, `check`, `fmt`, `lint`, and `watch` now escape
  each report's message, help, and caret-label text at the single `eprint_error`
  choke-point, *before* the diagnostic renderer runs. The rendered frame is still never
  post-processed, so terminal colour and caret alignment are unaffected, and output for
  well-formed input is byte-for-byte unchanged. (#176)

- **Every CLI print now escapes what it interpolates, and CI enforces it (#176).**
  Warning and status prints scattered across `main.rs`, `build.rs`, `fmt.rs`, `lint.rs`,
  `watch.rs` and `output.rs` interpolated filenames, `mds.json` rule names, `--format`
  arguments and `io::Error` causes into `eprintln!` raw, bypassing the
  `sanitize_control_chars` call that `mds-core`'s `emit_warnings` applies on the primary
  code paths (a PF-004 parallel-path gap). The two most directly reachable:

  - a rule NAME in `mds.json` is an arbitrary JSON object key, and a JSON `\uXXXX`
    escape decodes to a real byte, so any repository could put a raw ESC on a
    developer's stderr — or forge whole `Clean: …` / `0 problems found` status lines —
    just by being linted;
  - the shared directory walker's depth-limit warning named the directory it stopped at,
    so one hostile directory name reached `mds build`, `check`, `fmt`, `lint` and
    `watch` at once.

  All of them now apply the per-field rule below: the warning *body* goes through
  `eprint_warning` (HUMAN), and every value interpolated into it goes through
  `safe_path` / `safe_inline` (WIRE). `watch.rs`'s lifecycle status lines
  (`Watching {}`, `Removed {}`, `warning: could not remove {}: {e}`) — previously
  carved out as a pre-existing gap — are included.

  **This is now a machine-checked invariant, not an enumeration.** A new
  `crates/mds-cli/tests/print_discipline.rs` fails CI if *any* print macro under
  `crates/mds-cli/src/**` interpolates a value that is not passed through one of the
  escape helpers. It applies the same rule to the argument of `eprint_warning`
  (HUMAN-mode escaping alone is not sufficient — it preserves `\n`, which is the
  line-forgery vector), including when the message has been hoisted into a local:
  a bare identifier is traced one hop through its `let` binding and judged the same
  way, and an argument the trace cannot resolve is **reported**, not trusted. Because
  `let`s are matched file-wide, every `for` variable, function parameter and closure
  parameter **poisons** its own name, so a value arriving through one of those is
  reported rather than resolved against an unrelated `let` that happens to share the
  name. It also
  scans `write!` / `writeln!` to a stdout/stderr handle. Deliberate exceptions — the
  compiled artefact written to stdout, `&'static str` labels, integer counters, and
  whole warning strings produced by `mds-core` — live in explicit allowlists with a
  written justification per entry, and a companion test fails if an entry ever stops
  matching. The guard is a **lexical** scanner: it catches accidental reintroduction,
  and its five known limits (name-matched sanitizers, anti-rot-not-anti-reuse
  allowlists, the one-hop single-file trace, name-based stream detection, and the
  `if let` / `while let` / `match`-arm binders the poison set does not model) are stated
  in its own rustdoc rather than implied away. Four successive reviews of this change
  each found a *different* unescaped print; the guard is what ends that.

  The one precondition the guard depends on and cannot check — that `mds-core` WIRE-escapes
  the identifiers its warning producers interpolate, since `mds-cli` prints whole
  warning strings — is now pinned by `crates/mds-cli/tests/producer_discipline.rs` for
  the only producer whose input can carry a hostile character (`resolver.rs`'s
  imported-module filename). The other two producers interpolate an `@include` alias,
  which the parser restricts to `[A-Za-z_][A-Za-z0-9_]*`, so they are upheld by review
  and stated as such rather than claimed to be tested. (#176)

- **The escape mode is chosen per field, not per surface (#176).** Normative in spec
  §7.5: **on the diagnostic surfaces — the `"version": 1` JSON wire, CLI status and
  warning lines, `[file:line:col]` frame headers — untrusted identifiers, filenames and
  error causes are WIRE-escaped, human terminal output included; prose — a diagnostic
  message or help body — stays HUMAN so multi-line frames keep rendering.** The
  rule governs *diagnostic* output; the two carve-outs below are not diagnostics and are
  not escaped at all. The discriminator is whether the
  value is ever legitimately multi-line: a filename, a config key, a `--format`
  argument and an `io::Error` never are, so preserving a raw `\n` in one buys nothing
  and lets it forge a standalone line byte-identical in form to genuine output
  (CWE-117). This supersedes the earlier per-surface framing and the "wire mode at
  exactly four boundaries" enumeration. A new `mds::sanitize_control_chars_wire` and
  `mds::named_source_for_render` are public in `mds-core` for consumers that need to
  apply the same rule.

  **Declared carve-out: functional path references are NOT escaped.** Source-map
  documents (the `mds build --source-map` sidecar, and the `sourceMap` embedded in
  `CompileResult.to_canonical_json()`) emit their `file`, `sources` and `sourcesContent`
  values **verbatim**, as does the `dependencies` array. These are functional references
  that devtools, bundlers and IDEs resolve against the filesystem — rewriting a path to a
  `\uXXXX` literal would point at a path that does not exist, breaking source-map
  resolution and dependency tracking to defend against a pathological filename. That is
  the same product-versus-display distinction that keeps compiled output byte-faithful.
  **Consumers of a source map or of `dependencies` must treat every path in them as
  untrusted** and escape it for whatever destination they render it to; JSON string
  encoding is not that escaping, since a decoded `"\n"` is a real newline again. The CLI
  does not rely on this: its `Compiled to …` and `Source map written to …` lines print
  through `safe_path` and carry the escaped form even though the sidecar does not.
  Specified in spec §7.5 ("Carve-out: functional path references"). (#176)

  **Declared residual.** "Identifier / filename / cause" means the value occupies such a
  *field* — a CLI status line, a `[file:line:col]` frame header, the JSON `file` key. A
  path or identifier interpolated into a diagnostic **message body** is part of prose,
  so it follows the message row and stays HUMAN on terminal surfaces. That applies at
  both message-construction sites: the CLI's `miette::miette!()` reports **and**
  `mds-core`'s `MdsError` message bodies (`fs.rs`'s `cannot read {path}: {e}`,
  `parser_helpers.rs`'s `invalid import alias: '{alias}'`). A `\n` in one of those
  survives into the rendered frame and takes a line there. It is a weaker surface than a
  status line — frame content is indented and `│`-prefixed, and the prefix survives
  `strip()`, so it cannot masquerade as genuine bare status output — and no raw control
  byte reaches the terminal either way. Closing it means WIRE-escaping over a hundred
  `MdsError` construction sites and changing the public message text seen by all three
  binding layers; that is a separate change. Disclosed in spec §7.5 ("Residual: paths and
  identifiers inside a message body") and in the boundary table in
  `crates/mds-core/src/lint/diagnostic.rs`. (#176)

- **Hostile filenames can no longer forge CLI status lines (CWE-117 / #176).** POSIX
  permits a newline inside a filename, and directory-mode commands discover names by
  walking the tree — the user never types them. Filename display used HUMAN mode, which
  preserves newlines by design so that multi-line diagnostic *messages* keep rendering,
  so a file named `evil.mds<LF>Clean: real.mds<LF>OK: all-fine.mds` made
  `mds build`/`lint`/`fmt`/`check` emit attacker-authored lines byte-identical in form
  to genuine status output — unframed, unindented, and indistinguishable. **Diagnostic
  filename fields are now escaped in WIRE mode on every surface that renders one, human
  included** (source-map paths and `dependencies` are the declared carve-out): `safe_path`
  and the status-line printers, and the `[file:line:col]` frame header via a new shared
  `mds::named_source_for_render` builder that `MdsError::at()`, the formatter and the
  lint renderer all call. Message and help text are unchanged (still HUMAN, still
  multi-line). A filename is never legitimately multi-line, so nothing legitimate is
  lost. (#176)

- **Fix-rejection reasons are display-safe by construction (#176).**
  `mds::fix::FixOutcome::Rejected.reason` interpolated an `MdsError`'s deliberately-raw
  `Display` — whose variants embed template text (`syntax error: {message}`) and
  filesystem paths (`file not found: {path}`) — and the CLI prints that value as an
  unframed `fix rejected: {reason}` status line. The embedded error is now escaped in
  WIRE mode at the single construction site in `fix.rs`, so the field is single-line and
  control-byte-free for **every** consumer of the published `mds::fix` API, not just the
  CLI's own print sites. (#176)

- **Widened escape class: bidi / separator / BOM characters (#176).** The
  escaped set now covers characters outside C0 / DEL / C1 that are still
  display-hazardous, on every surface that escapes:
  - **U+061C, U+200E, U+200F, U+202A–U+202E, U+2066–U+2069** — the complete
    Unicode `Bidi_Control=Yes` set (all twelve codepoints), behind Trojan Source
    (CVE-2021-42574). A single U+202E in a filename or diagnostic message
    reverses how the rest of the line renders in any bidi-aware terminal, IDE, or
    code-review UI. U+061C ARABIC LETTER MARK is the only member outside
    U+200E–U+2069 and is easy to miss for exactly that reason.
  - **U+2028, U+2029** — LINE / PARAGRAPH SEPARATOR, which terminate a
    JavaScript string literal.
  - **U+FEFF** — BOM / ZWNBSP, invisible in every renderer.

  Each becomes its uppercase six-character `\uXXXX` literal, exactly like the
  existing C0 / DEL / C1 escapes. Source excerpts inside a rendered diagnostic
  frame are neutralized to a **same-width** substitute instead, preserving the
  byte-length invariant that keeps span offsets and caret columns exact: 1-byte
  C0/DEL → `?`, 2-byte C1 and U+061C → U+00A0, 3-byte bidi controls, separators
  and BOM → U+FFFD. (#176)

- **BREAKING (wire format): machine-readable boundaries now escape `\n` (#176).**
  `MdsError::serialize()`, `LintResult::to_canonical_json()` (message, help, and
  the `"file"` group key), `CompileResult::to_canonical_json()` warnings, and the
  Python typed lint surface now emit `\n` as the six-character `\u000A` literal.
  A raw newline inside a diagnostic string is a line-forging vector: any consumer
  that prints or line-splits the value can be made to render an attacker-authored
  line as a genuine second finding. `\t` is unaffected.

  **Human-render output of diagnostic PROSE is unchanged** — the CLI renderer,
  `MdsError::display_sanitized()`, and warning *bodies* on stderr still preserve
  raw newlines so multi-line diagnostic frames stay readable. Human output of
  diagnostic filenames, identifiers and causes **did** change, by design: under the
  per-field rule above those are WIRE-escaped on every surface that renders a
  diagnostic, human included, so a newline
  in one now renders as the six-character `\u000A` literal instead of forging a
  line. Source-map paths and `dependencies` are unaffected: they are the declared
  carve-out and stay verbatim. See the two entries below.

  **Migration:** consumers that split a `message` / `help` / warning string on
  `\n` will now see a single line containing the literal `\u000A` where a real
  newline used to be. Split on that literal instead, or render the value verbatim.

- **Escaping is one-way — consumers must not un-escape (#176).** The
  transformation is lossy and non-injective by design: a template that literally
  contains the six characters `\u001B` and one containing an actual ESC byte are
  indistinguishable after serialization. **Do not** convert `\uXXXX` sequences
  back into bytes — that reconstitutes the injection the escape prevents. Round-tripping is
  an explicit non-goal; no backslash-escaping will be added to make the mapping
  reversible. Consumers needing original bytes must read them from the source via
  the raw `span` / `fix_edits` byte offsets, which stay unsanitized for this
  purpose. Documented normatively in spec §7.5.

- **`--diff` preview output is TTY-gated (#176).** Applies to both
  `mds lint --fix --diff` and `mds fmt --diff`, which share one renderer.
  Preview diff text is neutralized when stdout is a terminal (where control bytes
  would execute) and emitted **byte-faithful when piped or redirected**, so a
  redirected diff remains applicable. Preview output is not part of the
  `"version": 1` JSON wire format.

## [0.3.0] — 2026-06-28

### **BREAKING** — Intrinsic output format (removes `--format` flag and `compileMessages` API)

Output shape is now **intrinsic to the template** — decided by content, never a flag:

- A template containing any `@message` block → JSON messages array (`.json`).
  Detection is static: a `@message` even inside an `@if` branch that is never taken at
  runtime makes the template a messages template.
- All other templates → Markdown string (`.md`).
- **Mixed content** (loose top-level prose or interpolations alongside `@message` blocks)
  is a hard compile error: `mds::mixed_content`. There is no silent drop or auto-wrap.
- A messages template that yields zero messages at runtime emits `[]`.

**Removed** (breaking):

- CLI `--format` flag — passing it is now an unknown-argument error.
- Rust `compile_messages_str`, `compile_messages_str_with_deps`,
  `compile_messages_virtual`, `compile_messages_virtual_with_deps` (mds-core).
- JS `compileMessages` / `compileMessagesFile` from `@mdscript/mds`, `@mdscript/mds-napi`,
  and `@mdscript/mds-wasm`.
- JS type `CompileMessagesResult` — superseded by the discriminated `CompileResult` union.

**New API** (replacing the above):

- `compile(src, opts?)` / `compileFile(path, opts?)` → discriminated union
  `{ kind:'markdown', output:string, warnings, dependencies }` |
  `{ kind:'messages', messages:Message[], warnings, dependencies }`.
  The inactive payload field (`output` or `messages`) is absent — branch on `kind`.
- Rust `compile_str` / `compile_virtual` / `compile_file` return `CompileResult` with the
  same discriminated shape; use `.into_markdown()` / `.into_messages()` to extract.
- Bundler plugins: importing a `.mds` (or `.md` with `type: mds` frontmatter)
  default-exports a **string** for Markdown templates, a **`Message[]` array** for
  messages templates. The ambient type declaration in `@mdscript/bundler-utils/mds` is
  `string | MdsMessage[]`.

### **BREAKING** — `mds build/check <dir>` directory mode

`mds build` and `mds check` now accept a directory argument:

- Compiles (or validates) every non-partial `.mds` file in the tree recursively.
- Output extension is intrinsic per file (`.md` or `.json`).
- With `--out-dir <out>`, mirrors the source subtree; without it, writes next to source.
- `_`-prefixed files are partials: they are skipped (not compiled to output).
- Symlinked files and symlinked directories inside the tree are skipped; a symlinked
  entry root is rejected at startup with a non-zero exit.
- `-o` is rejected for a directory input.
- Continue-on-error: all files are attempted; summary + non-zero exit if any failed.
- Empty directory: exits 0 with a "no .mds files found" message.
- **Stale-flip cleanup**: when a file's kind changes (Markdown ↔ messages), the old
  sibling output (`.md` or `.json`) is deleted automatically.

### **BREAKING** — `mds watch` output layout change (dir mode)

- **`--out-dir` and `mds.json output_dir` now mirror the source subtree** instead of
  using a flat stem. `src/a/b/foo.mds` now compiles to `out/a/b/foo.md` (was `out/foo.md`).
  Old flat outputs are orphaned on disk — no auto-migration. Users with `--out-dir`
  must delete stale flat outputs manually. Zero published users.
- **`_`-prefixed files are now treated as partials**: they are tracked in the dependency
  graph and trigger rebuilds of their importers, but they no longer emit their own output
  file. Rename any `_`-prefixed files you previously wanted to compile to a name without
  a leading underscore.

### Language features

- `@extends "./base.mds"` + `@block name: … @end` template inheritance — a child template
  extends a base, overriding named `@block` placeholders; only the root base declares block
  names. Frontmatter deep-merges base < child < runtime (arrays replace wholesale). New error
  code `mds::extends`; new limits `MAX_BLOCKS_PER_MODULE` (256) and
  `MAX_FRONTMATTER_MERGE_DEPTH` (64). See spec §4.11.
- `@message role: … @end` blocks for structured chat-message output. Roles may be
  bare words (literal strings) or `{expr}` (evaluated at runtime using the full
  expression grammar). Output kind is intrinsic — see above.

### CLI

- `mds watch` subcommand: watches an `.mds` file (or directory) and auto-recompiles on
  save. Single-file mode tracks transitive `@import` deps — editing any imported file
  triggers a rebuild. Directory mode tracks a **reverse-dependency graph**: editing a
  shared partial recompiles all transitive importers. Full flag parity with `mds build`:
  `-o`, `--out-dir`, `--vars`, `--set`, `--clear` (clears terminal before rebuild when
  stderr is a TTY), `--debounce` (milliseconds, default 100), `--poll-interval`
  (self-heal tick in ms, default 1000; `0` disables). Status/warnings/errors go to
  stderr; compiled content goes to stdout only when `-o -`. Ctrl+C exits cleanly with
  code 0. Depends on `notify 8` and `ctrlc 3.5` (both compatible with MSRV 1.88).
- Internal refactor: shared output-path and directory-traversal logic extracted to
  `crates/mds-cli/src/output.rs` (`output_path_for`, `collect_mds_files`,
  `probe_and_remove_stale`, etc.) to remove duplication across `build.rs` and `watch.rs`.

### Security & resource limits

- `mds watch` now rejects a symlinked entry file, symlinked `--vars` file, or symlinked
  directory target at startup (non-zero exit, symlink message on stderr) — parity with
  `mds build`. Previously `mds watch` called `std::fs::canonicalize` up-front, silently
  following symlinks that `mds build` would reject via the core `NativeFs::check_symlink`
  guard. The fix routes watch startup through the same guard. Symlinked `.mds` source
  files inside a watched directory continue to be skipped at discovery.
- `MAX_MESSAGE_COUNT` (10,000) cap: templates exceeding this limit return a resource
  error rather than allocating unboundedly.
- Cumulative message-content size cap (50 MB): enforced per-compile across all
  `@message` blocks.

### Library API (additions)

- `NativeFs::check_symlink(path: &Path) -> Result<PathBuf, MdsError>` is now `pub`
  (was `pub(crate)`). Canonicalizes `path` and rejects a symlinked final component;
  returns the canonical `PathBuf` for non-symlinks. Callable as
  `mds::NativeFs::check_symlink(path)`.

### Ecosystem

- New package `@mdscript/rspack-loader`: Rspack loader for importing `.mds` templates
  as ES modules. Mirrors `@mdscript/webpack-loader` — delegates to the shared
  `createMdsLoader()` factory in `@mdscript/bundler-utils`, peer-depends on
  `@rspack/core ^1.0.0 || ^2.0.0` (verified against Rspack 1.x and 2.x), and ships
  dual ESM + CJS builds. Published as the 8th coordinated package in the
  `@mdscript` release.
- Verified and hardened HMR behaviour across all four bundler integrations
  (Vite, Rollup, Webpack, Rspack). Each integration now has a documented HMR contract,
  known-limitation notes (AC-E1/E2/E3), and spec-level tests.
- **Vite fix**: `handleHotUpdate` now correctly triggers a full-page reload for `.md`
  files with `type: mds` frontmatter and for files tracked only as transitive `@import`
  dependencies. Previously only bare `.mds` extension files were detected. The fix adds
  a closure-level `transformed` Set with a `canon()` path-normalization helper that
  resolves symlinks (macOS `/tmp` → `/private/tmp`) and strips Vite query suffixes.

## [0.2.0] — 2026-06-06

### Language features

- 18 built-in functions: `upper`, `lower`, `trim`, `trim_start`, `trim_end`,
  `replace`, `split`, `join`, `length`, `contains`, `starts_with`, `ends_with`,
  `repeat`, `substring`, `reverse`, `default`, `number`, `string`
- Default function arguments: `@define greet(name, greeting = "Hello"):`
- Logical operators in conditions: `@if a && b:`, `@if a || b:` with `&&`
  binding tighter than `||`
- Expression support in `@for` and `@if` directives — function calls and
  chained expressions can be used directly in directive arguments
- Frontmatter imports: declare dependencies in YAML frontmatter alongside
  variables, replacing or supplementing `@import` directives in the body

### Performance

- Re-enabled `wasm-opt` with `-Oz` optimization (Binaryen v129) for smaller
  WASM binary output

### Internal

- Consolidated cross-module resource-limit constants into `crates/mds-core/src/limits.rs`
- Split `parser.rs` into focused modules: `parser.rs` (core), `parser_helpers.rs` (helpers), and `parser_tests.rs` (tests)
- Updated all dependencies and CI actions (TypeScript 6, Vite 8, actions v6/v7/v8)

## [0.1.0] — 2026-05-31

First public release of the MDS (Markdown Script) compiler.

### Language features

- Variable interpolation from YAML frontmatter (`{name}`)
- `@if`/`@elseif`/`@else`/`@end` conditionals with full MDS truthiness rules,
  negation (`@if !feature_enabled`), and equality/inequality comparisons against
  string, number, boolean, or null literals (`@if role == "admin"`, `@if count != 0`)
- `@for item in list:` loops over arrays
- `@define` function definitions with parameters and lexical scoping
- `@import` directives: alias (`as ns`), merge, and selective (`{ a, b }`)
- `@export` directives: named, re-export from module, wildcard re-export
- `@include ns` to inline the prompt body of an imported module
- Escaped braces (`\{` produces `{`)
- Frontmatter `type: mds` marker to allow `.md` files as MDS sources
- String literal arguments with single- and double-quote delimiters
- `NaN` and `Infinity` numeric literals are rejected at parse time with a clear error

### Compiler pipeline

- Lexer with token types for all MDS syntax elements
- Recursive-descent parser producing a typed AST
- Module resolver with `Arc<ResolvedModule>` caching and cycle detection
- Semantic validator (undefined variables/functions, arity, type checks)
- Evaluator with `EvalContext` threading (call stack, iteration counting, warnings)
- `mds.json` project config with `build.output_dir`

### CLI (`mds` binary)

- `mds build`: compile `.mds` to Markdown with auto-detection, `--out-dir`, `--set`, `--vars`
- `mds check`: validate without rendering
- `mds init`: create a starter template
- Stdin mode (`mds build -`)
- Categorized exit codes (0 success / 1 template error / 2 I/O error / 3 resource limit)
- Rich miette diagnostics with source spans
- Global `--quiet` flag

### Security & resource limits

- Path traversal prevention for imports and config `output_dir`
- Symlink rejection in import paths
- File size limits (10 MB per file, 1 MB for `mds.json`)
- Resource limits: call depth (128), loop iterations (100 K per loop, 1 M total),
  output size (50 MB), warnings (1000)
- Block nesting depth limit of 64 for `@if`/`@for`/`@define` (guards against
  stack overflow on adversarial input)
- YAML/JSON value nesting depth limit (64 levels)
- Non-UTF-8 paths are rejected at the public API boundary with an explicit error
  rather than producing corrupted output

### Library API (`mds-core` crate, imported as `mds`)

- `compile()`, `compile_str()`, `compile_str_with()`, `compile_file()`: render to `String`
- `check()`, `check_str()`, `check_str_with()`: validate without rendering
- `compile_collecting_warnings()`, `compile_str_collecting_warnings()`: render and
  return `(String, Vec<String>)` for caller-controlled warning output
- `check_collecting_warnings()`, `check_str_collecting_warnings()`: validate and
  return `((), Vec<String>)` for caller-controlled warning output
- `load_vars_file()`: load runtime variables from JSON
- `#[non_exhaustive]` on the public `MdsError` and `Value` enums

### JavaScript / TypeScript packages

- **`@mdscript/mds`**: universal bindings for the MDS compiler
  - Node.js entry auto-selects the native addon (`mds-napi`) with WASM fallback
  - Browser entry via WASM; requires `init()` before use
  - API: `compile`, `check`, `compileFile`, `checkFile`, `getBackend`, `init`, `isMdsError`
  - `isMdsError()` identifies MDS errors by an `Error` instance whose `code` starts with `"mds::"`
  - `MDS_BACKEND` environment variable to force the `native` or `wasm` backend
  - Full TypeScript types with JSDoc
- **Bundler integration**: import `.mds` templates natively in JS/TS bundlers
  - `@mdscript/bundler-utils`: shared transform, frontmatter detection, error
    formatting, and a concurrency-safe `LazyInit<T>` utility
  - `@mdscript/vite-plugin`: Vite transform hook with HMR support (`vite ^5 || ^6`)
  - `@mdscript/rollup-plugin`: Rollup 3/4 transform hook
  - `@mdscript/webpack-loader`: Webpack 5 async loader (ships ESM + CommonJS)
  - All plugins accept `{ vars?: Record<string, unknown> }` for template variables
  - TypeScript module declarations (`.mds` → `string`) via `@mdscript/bundler-utils/mds`

### Tests

- 590 Rust tests (integration, unit, and doc-tests across the workspace) plus the JavaScript package suites

[Unreleased]: https://github.com/dean0x/mdscript/compare/v0.12.0...HEAD
[0.12.0]: https://github.com/dean0x/mdscript/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/dean0x/mdscript/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/dean0x/mdscript/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/dean0x/mdscript/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/dean0x/mdscript/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/dean0x/mdscript/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/dean0x/mdscript/compare/v0.5.1...v0.6.0
[0.5.1]: https://github.com/dean0x/mdscript/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/dean0x/mdscript/compare/v0.4.4...v0.5.0
[0.4.4]: https://github.com/dean0x/mdscript/compare/v0.4.3...v0.4.4
[0.4.3]: https://github.com/dean0x/mdscript/compare/v0.4.2...v0.4.3
[0.4.2]: https://github.com/dean0x/mdscript/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/dean0x/mdscript/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/dean0x/mdscript/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/dean0x/mdscript/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/dean0x/mdscript/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/dean0x/mdscript/releases/tag/v0.1.0
