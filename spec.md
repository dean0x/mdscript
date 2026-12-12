# MDS Language Specification (v0.4)

## 1. Overview

MDS (Markdown Script) is a domain-specific language for composing, reusing, and compiling LLM prompts.

- **Input**: `.mds` files (Markdown-native syntax with lightweight directives)
- **Output**: Compiled Markdown (`.md`) or a JSON messages array (`.json`) — determined intrinsically by template content (see §4.10)
- **Compiler**: Rust
- **Audience**: Prompt engineers, AI developers

---

## 2. Design Principles

1. Looks like Markdown, not code
2. Minimal new syntax: leverage existing conventions (YAML frontmatter, `@` directives)
3. Composable: imports, functions, modules
4. Deterministic: the same input produces the same output. The input includes the sources, the
   runtime variables and the local data files that `data:` entries name (§4.12). With
   `mds build --allow-net` (§7.2), the responses of URL entries are also inputs. This includes
   responses from the disk cache.
5. Fail fast: clear errors with file:line:col, no partial output

---

## 3. File Format

- Extension: `.mds`
- Encoding: UTF-8
- Structure: optional frontmatter → directives/content (order-independent for directives)

---

## 4. Syntax

### 4.1 Variables (YAML Frontmatter)

```mds
---
name: Alice
items: [apple, banana]
premium: true
count: 3
config:
  debug: false
  greeting: Hello
---
```

**Rules:**

- Standard YAML between `---` fences at file start
- Types supported: string, number, boolean, array, object (nested YAML mappings)
- Runtime vars (CLI `--vars vars.json`) override frontmatter values
- Object values support dot-notation field access: `{{config.key}}`, `{{a.b.c}}`
- Objects cannot be interpolated directly; access a specific field instead
- The top-level key `data` declares local data entries in an MDS module (§4.12). It is not a variable there.

#### Reserved output keys

Write `imports`, `type` (when its YAML value is `mds`), `indented-directives`, and `data` as plain top-level block keys.
Put each key at the start of a line, without quotes or a space before the colon.
Follow the colon with a space, a tab, or the end of the line.
See [Indented directives](#indented-directives) for the Boolean value rule.
`plain_reserved_keys_are_removed_without_changing_other_bytes` checks `imports`, `type` and `indented-directives`.
`strip_reserved_keys_preserves_colons_in_plain_keys` checks keys such as `imports:label`.
`frontmatter_without_reserved_keys_keeps_its_bytes` confirms that `type: post` stays in standalone output.
For `data`, `plain_data_headers_do_not_reach_output` checks a block value, a block value with a column-0 comment, and a one-line flow value.
`non_plain_data_key_forms_return_the_fixed_form_error` checks the form message `` write `data:` at the start of a line ``.
Both tests are in `crates/mds-core/tests/data_output.rs`.

MDS reports `mds::yaml` for a non-plain reserved key in parsed frontmatter.
Examples include quoted keys, explicit YAML keys, and reserved keys in flow-style frontmatter.
`reserved_keys_in_non_plain_forms_return_fixed_errors` checks `imports` and `type`.
`flow_frontmatter_refuses_imports_even_when_the_strip_matches` checks the flow rule apart from the value comparison.
A block mapping can have a flow mapping as its first key.
`block_frontmatter_accepts_a_flow_mapping_as_its_first_key` checks this form.
MDS refuses an unindented sequence under a reserved key.
`column_zero_sequence_under_a_reserved_key_returns_the_key_form_error` checks this refusal.
`indented_directives_yaml_agreement_covers_all_module_kinds` checks `indented-directives`.
The [syntax errors for indented directives](#indented-directives) take precedence over the YAML form check.

MDS does not apply `<<` merges.
It treats `<<` as ordinary metadata (`merge_metadata_with_only_ordinary_keys_keeps_its_bytes`).
A top-level `<<` whose mapping contains a reserved key gets the same form error (`merge_metadata_refuses_reserved_keys`).
This rule also applies to sequences of mappings (`merge_metadata_refuses_reserved_keys_in_a_sequence`) and aliases to mappings (`merge_metadata_refuses_reserved_keys_in_an_alias`).

The YAML that remains after removal must match the original mapping without its reserved output keys.
If it does not, MDS reports `mds::yaml` and returns no compiled output.
`reserved_keys_in_non_plain_forms_return_fixed_errors` checks the messages that name the key and show its plain form.
`a_strip_that_changes_only_other_yaml_returns_a_generic_error` checks the general form message.

The rule applies to entry modules, imported modules, and `@extends` bases, in Markdown and messages modes.
`every_module_kind_reports_the_same_error_in_both_output_modes` checks this for `imports` with compile, check, and lint.

- `build`, `check`, `lint`, `lint --fix`, and `fmt` report the form error. See
  `build_and_check_refuse_quoted_imports_in_every_module_kind`,
  `lint_and_fix_refuse_quoted_imports_in_every_module_kind`, and
  `fmt_refuses_quoted_imports_in_every_module_kind`.
- `fmt` returns the form error without a fallback. See `format_str_returns_the_same_frontmatter_form_error_as_compile`.
- For a quoted `imports` key, Node.js and Python compile, check, and lint report the same code and message.
  WASM compile and check also report them. See `compile, check and lint report the same quoted imports error`,
  `test_compile_check_and_lint_report_the_same_quoted_imports_error`, and
  `compile_and_check_report_the_same_quoted_imports_error`.

**Resource limits:**

| Limit | Value |
|-------|-------|
| `MAX_FRONTMATTER_SIZE` | 1 MiB per frontmatter block |
| `MAX_FRONTMATTER_NODES` | 200,000 YAML nodes per block, counted during parsing so alias expansion stops before the tree is built |
| `MAX_FRONTMATTER_FLOW_DEPTH` | 1024 levels of flow-collection (`[`/`{`) nesting, checked before the parser scans (bounds libyaml's O(depth²) flow scan) |
| `MAX_FILE_SIZE` | 10 MiB per source, including strings passed to the string APIs |
| `MAX_OUTPUT_SIZE` | 50 MiB per evaluation output buffer. The compiler reports the output limit at the first byte that crosses it. |
| `MAX_COMPILE_MEMORY` | 209,715,200 bytes (four times `MAX_OUTPUT_SIZE`) per compile. One budget counts output buffers by capacity, values that evaluation makes, an estimate of the syntax tree of each module, the compiler's copy of the runtime variables, retained module text and frontmatter trees (the merged trees of `@extends` bases included), kept source-map segments, warnings, messages and the finalize output. Exactly the budget passes. Above it the compile fails with `resource limit exceeded: compile memory exceeds maximum of 209715200 bytes`. §5 "Compile memory budget" names what the budget does not count. |
| Frontmatter byte allowance | 50 MiB (52,428,800 bytes) per frontmatter parse, or the rest of the compile budget when that is smaller. Each YAML node spends 192 bytes plus its string or key bytes before it is built, so an alias of a long scalar spends the scalar again at each use. The one exception is the bytes of a `!tag`: the parser spends them after it copies the tag. Past 50 MiB the parse fails with `resource limit exceeded: frontmatter YAML expands beyond maximum of 52428800 bytes`; past a smaller rest of the budget, with the compile memory message. Lint and the import scans parse with the 50 MiB allowance. |
| `MAX_MODULE_COUNT` | 256; counts every distinct module besides the entry, even before its resolution completes. Binding virtual maps accept at most 257 module entries, with separate caps for data and pages. |

Exceeding one of these returns `mds::resource_limit` (exit 3). YAML the parser
itself refuses — syntax errors, duplicate keys, nesting deeper than 128 levels,
its alias-repetition limit — returns `mds::yaml`, as does value nesting deeper
than 64 levels. The frontmatter bounds are pinned by the `parse_frontmatter_yaml` tests in
`crates/mds-core/src/resolver/frontmatter.rs` and by the
`yaml_parse_sites_are_funnelled` test.

**Local data limits:**

| Limit | Value and stage |
|-------|-----------------|
| `MAX_DATA_FILE_BYTES` | 10 MiB per data file, at input admission |
| `MAX_DATA_NODES_PER_FILE` | 200,000 nodes per data file, during parsing |
| `MAX_DATA_FILES` | 256 distinct data files per compile, at input admission |
| `MAX_DATA_ENTRIES_PER_MODULE` | 64 entries per module, during declaration analysis |
| `MAX_DATA_ENTRIES_PER_COMPILE` | 256 entries across modules per compile, at declaration admission |
| `MAX_DATA_REFS_PER_ENTRY` | 256 references in the URL, headers and body of one entry, during declaration analysis |
| `MAX_DATA_LEVELS` | 16 levels in the data dependency graph, before file reads |
| `MAX_DATA_BYTES_PER_COMPILE` | 32 MiB of source text across distinct data files, at input admission |

A dense data file can reach the node cap at about 1 to 2 MiB, before the file byte cap.
Dense data can also reach the compile memory budget before the 32 MiB aggregate
(`assert_data_items_share_one_limit` in `crates/mds-core/tests/memory_bound.rs`).
Sparse data, such as a few long strings, can reach a byte cap before the node cap.
Each file read needs an entry, and the entry cap counts entries before reads. Thus many
small files reach the entry cap first, at the same count as the file cap
(`crates/mds-core/tests/data_limits.rs`).
`MAX_DATA_FILES` cannot bind before the 256 entry cap in a compile.
`distinct_file_cap_passes_and_the_entry_cap_binds_before_the_file_cap` in `data_limits.rs` shows this.
The unit test `data_file_cap_refuses_a_new_file_past_the_cap` in `crates/mds-core/src/resolver/module_scope.rs` checks the file cap itself.
The entry, reference and level caps depend on declarations, not on data density.

Each limit fails with `mds::resource_limit` (exit 3). After the prefix `resource limit exceeded: `, the messages are:
`file too large (<n> bytes, max 10485760 bytes): <file>`,
`data file JSON node count exceeds maximum of 200000`
(YAML: `data file YAML node count exceeds maximum of 200000 (anchors expanded by aliases count once per expansion)`),
`"<module>": too many data entries (max 64 per module)`,
`too many data entries (max 256 per compile)`,
`"<module>", entry "<entry>": too many references (max 256 per entry)`,
`too many data files (max 256 per compile)`,
`data dependency graph exceeds 16 levels` and
`data files exceed 33554432 bytes per compile`.
`crates/mds-core/tests/data_limits.rs` has an at-cap and an over-cap test for each limit.
For the file count, the over-cap case is the unit test above.
A YAML data file also has the flow-nesting guard of frontmatter (1024 levels, `mds::resource_limit`).
A data value nested deeper than 64 levels fails with `mds::data`
(`data_value_depth_accepts_the_cap_and_refuses_one_more_level` in `crates/mds-core/src/data/convert_tests.rs`).

**Request header limits:**

| Limit | Value and stage |
|-------|-----------------|
| `MAX_REQUEST_HEADERS` | 32 headers in the request map of one entry, during declaration analysis |
| `MAX_HEADER_VALUE_BYTES` | 8 KiB (8192 bytes) per request header value: the expanded text, or the literal prefix and the secret value, checked before each append |

These two values are choices of this release. 32 headers is above the header count of usual
API requests. 8 KiB is the header field limit of usual HTTP servers, so a longer value
fails at the server. Together they bound the declared header text of one request to 256 KiB.
For a request with a body and no declared `content-type`, the core adds that one header after
the count (§4.12 "Requests", "Request bodies"), so such a request can send 33 headers.
Each fails with `mds::resource_limit`:
`"<module>", entry "<entry>", field "headers": too many headers (max 32 per request)` and
`"<module>", entry "<entry>", field "<header>": header value exceeds the maximum length of 8192 bytes`
(`header_count_cap_admits_exactly_the_cap` in `crates/mds-core/src/data/decl_tests.rs`,
`the_header_value_cap_admits_exactly_the_cap` in `crates/mds-core/src/data/encode_tests.rs`).

**Request body limit:**

| Limit | Value and stage |
|-------|-----------------|
| `MAX_REQUEST_BODY_BYTES` | 1 MiB (1,048,576 bytes) per request body: the JSON text that the serializer writes for a mapping body, escapes included, or the text of a literal string body. The encoder checks it before each write |

The body depth (64 levels, `mds::data`) and the reference cap of an entry bind first, at
declaration. For a body with no reference, the frontmatter byte cap (1 MiB) binds before this
cap, unless escapes make the JSON text longer than the YAML text. For a body with references
this cap binds, because one data value can hold up to the data file cap. The compile memory
budget binds last. The limit fails with `mds::resource_limit` when the core derives the
request, so the request is never sent:
`"<module>", entry "<entry>", field "body": request body exceeds the maximum length of 1048576 bytes`
(`the_body_cap_admits_exactly_the_cap_and_refuses_one_more_byte` in
`crates/mds-core/src/data/encode_tests.rs`,
`request_body_cap_passes_a_body_at_the_cap_and_refuses_one_more_byte` in
`crates/mds-core/tests/data_limits.rs`, `a_body_at_the_value_depth_cap_passes_and_one_more_level_fails`
in `crates/mds-core/src/data/decl_tests.rs`).

**Network limits** (§4.12 "Network access"):

| Limit | Value and stage |
|-------|-----------------|
| `MAX_REQUESTS_PER_COMPILE` | 64 request identities per compile, counted on each derive, before the compile returns a request. Thus a compile has at most 65 rounds |
| `MAX_REQUESTS_PER_RUN` | 512 sent requests per `mds build` run, over all of its compiles, counted before each round sends |
| `MAX_REDIRECTS` | 5 redirects per entry, counted on each derive, before the next hop request |
| `MAX_URL_BYTES` | 8 KiB (8192 bytes) per expanded URL and per redirect `location` |
| `MAX_RESPONSE_HEADER_BYTES` | 16 KiB of status line and headers per response, counted as they arrive |
| `MAX_RESPONSE_BYTES` | 10 MiB of body per response of every status, as received. The sender reads at most one byte more, and the core checks the length again before it follows a redirect or converts a body |
| `MAX_RESPONSE_BODY_BYTES_PER_COMPILE` | 200 MiB (209,715,200 bytes, the compile memory budget) of raw response bodies per compile, of every status, counted as each response enters the fetch state. In each round driver (`mds build`, the napi `send`, the Python driver and the `@mdscript/mds` driver), each send of a group reads at most its share of the bytes left |
| `REQUEST_TIMEOUT` | 10 s per request, from the name lookup to the end of the body |
| `COMPILE_DEADLINE` | 30 s of network work per compile, from its first send |
| `MAX_PARALLEL_SENDS` | 8 requests in flight at one time in one compile |
| `MAX_RESOLVED_ADDRS` | 64 addresses per name lookup |
| `MAX_ALLOW_ITEMS` | 64 items per allow list, when the host makes the policy |
| `MAX_SECRETS` | 16 host secrets per policy, when the host makes the policy |
| `MAX_ALLOW_METHODS` | 5 effect methods per method grant, when the host makes the policy. The count binds before the `GET` and `HEAD` check and before the repeat check |
| `MAX_EFFECT_SENDS_PER_SESSION` | 64 effect requests that one session records (§4.12 "Network access", "Session record"), counted before a new effect request is sent. A recorded answer does not count again |
| `MAX_EFFECT_RECORD_BYTES` | 10 MiB (10,485,760 bytes) of raw answer bodies that one session records, of every status |

These bounds bind in this order:

- In one compile, the per-compile request cap binds before the per-run cap. A directory build of
  many files can reach the per-run cap.
- Each redirect hop is also a request identity. Thus the per-compile cap can bind before the
  redirect cap when many entries redirect.
- The header cap binds before the body cap, because the headers come first. For a `location`
  value, the URL cap binds before the header cap. A dense body can reach the node cap or the
  compile memory budget before the body cap, as a data file can.
- When less than 10 s of the compile deadline is left, the deadline binds before the request
  timeout. With no time left, the request is not sent and fails as a timeout.
- In a session, the record count binds first for answers smaller than 160 KiB on average, and
  the record byte total binds first for larger answers. The per-run cap counts sends only, so a
  recorded answer takes no slot of it. A 65th effect request fails with `mds::resource_limit`
  (`a session sends at most 64 effect requests`) before it is sent. An answer that takes the
  record past its byte total fails with `mds::resource_limit` (`a session records at most
  10485760 bytes of effect answers`). Tests: `the_session_record_refuses_effect_request_65_before_any_send`,
  `the_session_record_holds_at_most_10_mib_of_answer_bodies` and
  `a_recorded_answer_takes_no_slot_of_the_run_cap` in `crates/mds-fetch/tests/drive.rs`, and
  'TP-136 (JS part): a full record fails the limit code with no new connection, on each surface'
  and 'the record takes answers up to its byte bound, and one byte more fails the limit code;
  the request is then not sent again' in `packages/mds/__test__/net-session.spec.mjs`.
- The body total counts every body that the host gives, before a step compile reads it. The
  body of a redirect answer and of an error answer count too. For the bodies that entries
  convert, the 32 MiB data total (`MAX_DATA_BYTES_PER_COMPILE`) binds first, in the next step
  compile.
- Each round driver (`mds build`, the napi `send`, the Python driver and the `@mdscript/mds`
  driver) sends a group of at most 8 requests at one time, and each send of the group gets an
  equal share of the body bytes left, at most 10 MiB. A body past a share that is less than
  10 MiB fails with the body total error, also when the other bodies of the group are smaller.
  The Rust drivers share one implementation in `mds-fetch`; the `@mdscript/mds` driver applies
  the same rule ('TP-123: a group of parallel sends shares the body bytes left, and each group
  goes in request order' in `packages/mds/__test__/net-transport.spec.mjs`).
- The napi `send` pool runs at most 8 rounds at one time per process, with up to 8 requests in
  flight per round. It uses up to 8 pool workers, 64 send threads and 64 connections. Up to 256
  more rounds can wait in the queue. These limits do not cap all process threads or name lookup
  threads (§4.12 "Binding hosts").
- The browser `fetch` sender counts the body bytes after decode and can not detect the header
  cap (§4.12 "Known limits").

The request caps, the redirect cap and the body total fail with `mds::resource_limit` (exit 3):
`too many requests (max 64 per compile)`, `<request>: too many redirects (max 5 per entry)`,
`one run sends at most 512 requests` and `response bodies exceed 209715200 bytes per compile`.
`<request>` is the request location of §4.12 "Errors of a request". A response past a byte
cap, a timeout and a lookup past the address cap fail the request with `mds::network` (exit 2):
`the response body exceeds 10485760 bytes`, `the response headers exceed 16384 bytes`,
`the request timed out` and `the connection failed`. The body cap applies to a redirect answer
too. An allow list or a secret list past its cap is a host input error: `mds build` reports it as
`mds::invalid_options` (exit 2). Tests: `the_request_cap_binds_before_a_new_request_is_added`,
`redirect_chains_take_the_hop_cap`, `the_fetch_state_counts_every_body_against_one_total`,
`the_core_body_cap_binds_at_the_cap_and_fails_one_byte_over` and
`response_bodies_count_against_the_data_total_of_a_compile` in `crates/mds-core/src/data/`,
`the_run_cap_refuses_request_513`, `each_send_reads_at_most_its_share_of_the_bytes_left` and
`a_body_past_its_share_fails_with_the_body_total_error` in `crates/mds-fetch/tests/drive.rs`, and
`the_body_cap_passes_at_the_cap_and_fails_one_byte_over`,
`response_headers_past_the_cap_fail`, `a_lookup_answer_past_the_cap_fails` and
`a_silent_server_times_out_at_the_narrowed_deadline` in `crates/mds-fetch/tests/plain.rs`.

---

### 4.2 Interpolation

```mds
Hello {{name}}!
```

**Rules:**

- Double braces: `{{identifier}}` or dot path `{{obj.field}}`
- Valid interpolation: a valid identifier (`[a-zA-Z_][a-zA-Z0-9_]*`), dot path (`{{config.key}}`, `{{a.b.c}}`), or function call
- A single `{` or `}` is always literal text — no escaping needed for lone braces
- Escaping: `\{{` produces a literal `{{` in output (no `\}}` escape — a lone `}}` is just two `}` characters)
- Non-recursive: interpolated values are never re-scanned — the output of `{{x}}` is always plain text, never further interpreted as MDS
- Escape adjacency: `\` immediately before `{{` is claimed by the `\{{` escape — `\{{x}}` emits literal `{{` followed by the text `x}}`. To get a backslash followed by an interpolated value, write `\ {{x}}` (backslash, space, then `{{x}}`).
- Fences pass through as literal text unless they opt in to [conditionals](#conditionals-inside-a-fence).
- Undefined variable → compilation error (not silent empty string)

**Migration from single-brace syntax:** run `mds lint --fix` (applies the `legacy-interpolation` rule to auto-convert `{x}` → `{{x}}`), then `mds fmt` to normalize formatting.

**Fence out-of-scope:**
- 4-space indented code blocks (CommonMark style, without fence markers) are **not** recognized as passthrough regions — interpolation IS parsed inside them.
- Leaving a blockquote does not implicitly close a blockquoted fence: `> ``` ... content without > prefix ... > ` ``` `` — the fence closes only on an explicit matching closer (`> ` `` ` or `> ~~~`). Without an explicit closer the fence extends to end-of-file.
- **Unclosed code fence is a hard error** (`mds::syntax "unclosed code fence"`): a fence that is never closed by end-of-file causes compilation to fail rather than silently extend to end-of-file.

---

### Comments

Start a body line with `@#` at column 0, outside code fences. Column 0 means byte 0 of the file or the byte after LF.
The marker must start a body token. It is not a comment inside frontmatter or an open interpolation.
MDS skips the whole line, through its LF or to the end of the file. A CR in the comment, also in CRLF, does not reach the output.
The comment adds no blank line and removes no other line. The usual output edge rules still apply (§5).

The lexer stores only the byte range. The parser adds no node. A file with only comments compiles like an empty file.
The compiler still checks the 10 MiB source limit before tokenization.
Each comment costs one token and no expression bytes in the tree estimate.

```mds
First line.
@# This note stays in the source.
Second line.
```

Comments can occur in entry files and in `@import`, `@include` and `@extends` modules.
Use them in `@if`, `@elseif`, `@else:`, `@for`, `@define`, `@message` and `@block` bodies.
They can occur before `@extends`, between child blocks and between messages. They do not cause a mixed-content error.
An `@import` or `@extends` inside a comment adds no dependency. Import scans ignore it.
An `@include` inside a comment does not expand, even for an alias in scope.

**Literal text.** An ASCII space or tab indent keeps `@#` literal, even with `indented-directives: true`.
So do `>` quote markers and list markers such as `- `.
A bare CR, U+0085, U+2028 or U+2029 inside a text line does not start a comment line.
The marker stays literal in plain and `+mds` fences. It stays string content in a quoted multiline interpolation argument.
An [OKF page](#okf-page-imports) supplies data, not MDS source. A line that starts with `@#` in its body stays literal.
HTML comments are not MDS comments. There is no inline or block comment form.
A future block form can use a keyword directive with `@end`. There is no comment-specific hint for forms such as `@//`.

To emit a literal `@#` at column 0, define `at: "@"` in frontmatter and use `{{at}}#`:

```mds
---
at: "@"
---
{{at}}# This line reaches the output.
```

**Syntax errors and compatibility.** A column-0 `@#` at a body-token boundary outside fences was an unknown directive. It is now a comment.
At a body line start or the start of a line in `+mds` fence content, an invisible prefix before `@#` gives `mds::syntax`.
This line was valid text or code before. The prefix contains only spaces, tabs, and the invisible characters listed below.
It must contain at least one of these invisible characters:

- Whitespace other than space, tab and LF.
- C0 controls other than tab and LF, DEL, and C1 controls.
- All code points with the `Default_Ignorable_Code_Point` property in [Unicode 17.0.0](https://www.unicode.org/Public/17.0.0/ucd/DerivedCoreProperties.txt).

The error message has fixed text. Plain fences and the rules for conditional directives do not change.
An exact `---` line after a prefix of comments and optional blank lines gives `mds::syntax` in an MDS source, as before.
The fence line can end in LF or EOF, with one optional CR before either. Prefix blank lines can contain only spaces, tabs and CRs.
This also applies to a Markdown thematic break. Use `***` instead. A prefix of blank lines alone does not trigger this error.
Frontmatter must start at byte 0. Put `@#` below the final `---`. YAML `#` comments can reach standalone output (§5).
A `.md` file with a comment above its `type: mds` header is plain Markdown (§10.2). No other syntax changes.

**Output and source maps.** An MDS comment does not reach the compiled Markdown or message JSON.
HTML comments (`<!-- ... -->`) pass through to the compiled output.
In a Markdown source map, a comment has no segment. Later output maps to the actual source lines, so the map can show a gap.
Without embedded sources, the map omits the comment text. With `--embed-sources`, `sourcesContent` contains the full source.
If you also use `--inline`, the output file contains that map. Messages still give a warning instead of a source map.
The source file and diagnostic frames can show comment text. Do not put secrets in comments.

**Tools.** `mds fmt` keeps comments, removes CRs, trims their trailing whitespace and applies the normal file-end rule (§7.4).
`mds lint --fix` leaves comment bytes and line ends intact (§7.5).
`literal-directive` can report comment look-alikes but has no fix for them (§8).
`mds check` accepts valid comments. `mds watch` recompiles a comment-only source edit without a change to the compiled Markdown or message JSON.
Reviewers check [`mds diff`](#713-mds-diff) for changes to compiled output. They check the source diff for changes to comments.
A comment-only revision gives exit 0 and no patch. A difference in compiled bytes gives exit 4.
Equal variant output also gives exit 0 and no patch. A comment-only edit still changes the manifest input hash (§7.12).

---

### 4.3 Conditionals

```mds
@if premium:
Thanks for being premium!
@end
```

With else:

```mds
@if premium:
Premium content here.
@else:
Free tier content here.
@end
```

**Negation** (`!`):

```mds
@if !debug_mode:
Production content here.
@end
```

**Equality comparison** (`==` / `!=`):

```mds
@if role == "admin":
Admin panel content.
@elseif role == "mod":
Moderator controls.
@else:
Regular user view.
@end
```

Comparison RHS must be a string, number, boolean, or null literal:

```mds
@if count == 0:
No results found.
@end

@if active == true:
Service is active.
@end

@if status != "disabled":
Feature is available.
@end
```

Single-quoted string literals are equally valid in comparisons:

```mds
@if role == 'admin':
Admin panel content.
@end

@if status != 'disabled':
Feature is available.
@end
```

Escape sequences (`\\`, `\"`, `\'`) are supported inside both single- and double-quoted comparison literals, matching function argument strings (see §4.5).

**`@elseif`** chains:

```mds
@if tier == "enterprise":
Enterprise features.
@elseif tier == "pro":
Pro features.
@elseif tier == "starter":
Starter features.
@else:
Free tier.
@end
```

**Rules:**

- Condition forms:
  - Truthy check: `@if var:` or `@if config.debug:`
  - Negation: `@if !var:` or `@if !config.debug:`
  - Equality: `@if var == "value":` / `@if var != "value":` (both double and single quotes are valid: `@if var == 'value':`)
  - Logical AND: `@if a && b:` — true when both operands are truthy (short-circuits on first false)
  - Logical OR: `@if a || b:` — true when any operand is truthy (short-circuits on first true)
  - Compound: `@if a && b || c:` — `||` has lower precedence than `&&`; operators inside quoted strings are not parsed as operators
  - Maximum 16 leaf operands per logical expression
- Falsy values: `false`, `null`, empty string `""`, empty array `[]`, empty object `{}`, `0`, `NaN`
- Everything else is truthy
- Equality is **strict**, no type coercion: comparing values of different types (e.g. `@if count == "3":` when `count` is the number `3`) is a **runtime error** (`mds::type_mismatch`). Convert explicitly: `@if string(count) == "3":` or `@if count == 3:`
- `NaN == NaN` is false (IEEE 754)
- `@elseif` branches are evaluated in order; first matching branch wins (short-circuit)
- `@elseif` must appear before `@else:`; `@else:` cannot be followed by `@elseif`
- Cannot combine negation with comparison: `@if !var == "x":` is a parse error. Use `@if var != "x":` instead
- `@if !!var:` (double negation) is a parse error
- Maximum 256 `@elseif` branches per `@if` block
- Nesting: plain `@end`, resolved by innermost matching

**Comparison semantics — type × operator:**

| LHS type | RHS type | `==` | `!=` | Notes |
|----------|----------|------|------|-------|
| string | string | structural | structural | `"3" == "3"` → true |
| number | number | IEEE 754 | IEEE 754 | `NaN == NaN` → false |
| boolean | boolean | structural | structural | |
| null | null | true | false | |
| any | **different type** | **error** | **error** | `mds::type_mismatch` — no implicit coercion |

**Truthiness vs equality — key distinction:**

| Value | `@if` (truthy check) | `@if x == false:` (equality) |
|-------|----------------------|-------------------------------|
| `false` | falsy | true (same type, same value) |
| `""` | falsy | — (must compare with `""` literal) |
| `0` | falsy | — (must compare with `0` literal) |
| `"0"` | **truthy** (non-empty string) | requires `x == "0"` |
| `"false"` | **truthy** (non-empty string) | requires `x == "false"` |

**`--set-string` truthiness footgun:** `--set-string count=0` sets `count` to the string `"0"`, not the number `0`. The string `"0"` is truthy (`@if count:` is true) even though the number `0` is falsy. Similarly, `--set-string flag=false` sets `flag` to the string `"false"` which is truthy. Compare with string literals explicitly when using `--set-string`: `@if count == "0":`.

#### Conditionals inside a fence

Add `+mds` as the last or only word of a backtick or tilde fence's info string.
Only the exact ASCII word opts in. Separate info words with spaces or tabs.
The compiler removes the marker and its adjacent blanks from the opener.

````mds
```txt +mds
@if upper("dev") == "DEV":
Debug mode is on.
@else:
Debug mode is off.
@end
```
````

- Use `@if`, `@elseif`, `@else:` and `@end` on their own lines. Spaces and tabs can precede them.
  Conditions use the same expressions as outside the fence, with function calls permitted.
- The compiler removes the directive lines and keeps the selected content with its indent.
  Text in that content stays literal, such as `{{x}}`, `\{{` and other directives such as `@include`.
  An inner opener with its own marker stays literal. Conditional lines after it still belong to the outer fence.
- The lexer checks the four keywords without regard to ASCII letter case. An ASCII letter,
  digit, underscore or hyphen after a keyword makes it part of a longer word, such as `@endnote`.
  Invalid forms such as `@Else:`, `@end.` and `@if(x):` cause syntax errors.
  The indent before a conditional cannot contain other whitespace or control characters.
  A backslash before the `@` makes the line literal. The compiler keeps the backslash in selected content.
  To show a conditional line as text without a prefix, omit `+mds`.
- Close each in-fence `@if` before the fence closes.
  The compiler limits total block depth to 64. Outer blocks and in-fence `@if` blocks count together.
  At the closer, an open conditional causes a syntax error at the innermost open `@if`.
  If the fence does not close, the compiler reports the unclosed fence at its opener instead.
- An in-fence `@elseif`, `@else:` or `@end` cannot continue or close a block outside the fence.
  It causes a syntax error at its own line if there is no open `@if` in that fence.
  An outer `@if` can enclose a complete fence.
- A marked opener cannot have a blockquote prefix or a control character in its info string.
  An embedded carriage return counts as a control character, but a CRLF line end does not.

**Reserved info words:** On any fence opener, a word that starts with `+` and an ASCII letter
or a non-ASCII character causes a syntax error. So does a word that contains `+mds` in any ASCII
letter case, or a `+` word just before `mds` in any ASCII letter case. The only exception is
the exact final marker. Words such as `+5`, `+=` and `++` stay valid.

#### Indented directives

Set `indented-directives: true` in a file's own YAML frontmatter to enable indented directives outside fences.
Only `@if`, `@elseif`, `@else:` and `@end` can use this opt-in. Use ASCII spaces or tabs for the indent.
Four or more spaces also count. If the key is absent or `false`, indented conditional lines are text, not directives.

The key does not affect `>`-prefixed lines or unmarked fences. Other indented `@` lines are not directives.
An `@#` line with an ASCII space or tab indent stays literal. See [Comments](#comments).
Markdown list structure does not affect these directives. Outside fences, an indented `@end` closes the innermost open MDS block of any kind.
An indented conditional in an invalid form, such as `@else` without its colon, causes a syntax error under this opt-in.

Use the [reserved output key form](#reserved-output-keys) with an unquoted lowercase Boolean.
Write the key only once. Put at least one space or tab after the colon. Spaces and tabs can follow the value.
If you add a comment, put a space or tab before it.
A quoted value, a blank before the colon or a repeated key line causes `mds::syntax` at that line.
See `indented_directives_malformed_key_reports_the_original_line` and `indented_directives_duplicate_key_reports_the_second_line`.
If the key in parsed YAML does not match the source line and Boolean value, MDS reports `mds::yaml`.
See `indented_directives_yaml_agreement_covers_all_module_kinds`.

The key does not pass through `@extends`, `@import` or `@include`. This also applies to imported `@define` bodies.
This top-level key is reserved. It does not enter variable scope or appear in standalone or merged output frontmatter.
The `unused-variable` rule does not report it.

---

### 4.4 Loops

```mds
@for item in items:
- {{item}}
@end
```

Key-value iteration over objects:

```mds
@for key, value in config:
{{key}} = {{value}}
@end
```

**Rules:**

- `@for item in iterable:` iterates over arrays; the iterable can be a variable name or dot path (`config.items`)
- `@for key, value in obj:` iterates over object entries in sorted key order
- Loop variables are block-scoped to the `@for...@end`
- Loop variable shadows any outer variable with the same name
- Iterating over a non-array with single variable → compilation error (use `key, value` for objects)
- Iterating with `key, value` over a non-object → compilation error

---

### 4.5 Functions

Definition:

```mds
@define greet(name):
Hello {{name}}, welcome!
@end
```

With default arguments:

```mds
@define greet(name = "World"):
Hello {{name}}!
@end

{{greet()}}
{{greet("Alice")}}
```

Invocation:

```mds
{{greet("Alice")}}
```

**Rules:**

- Functions are pure text templates (no side effects)
- Arguments are positional
- Functions can call other functions; direct recursion is rejected at compile time, and indirect call chains are bounded by a maximum call depth of 128
- Function body has its own scope; params shadow outer vars
- Parameters may have default values: `@define name(param = default):` — defaults are string, number, boolean, or null literals
- Required parameters must appear before optional (defaulted) parameters
- String arguments accept both double-quoted (`"value"`) and single-quoted (`'value'`) literals; both support `\\`, `\"`, and `\'` escape sequences
- Literal argument types: strings `"x"`, numbers `42`, `-1.5`, booleans `true`/`false`, null

**Built-in functions:**

MDS provides 18 built-in functions that can be called without `@define`:

| Function | Args | Description |
|----------|------|-------------|
| `upper(s)` | 1 | Convert a string to uppercase. A result above 50 MiB fails with `mds::builtin`: `upper() output exceeds maximum size of 52428800 bytes`. |
| `lower(s)` | 1 | Convert a string to lowercase. A result above 50 MiB fails with `mds::builtin`: `lower() output exceeds maximum size of 52428800 bytes`. |
| `trim(s)` | 1 | Strip leading/trailing whitespace |
| `replace(s, from, to)` | 3 | Literal string replacement |
| `split(s, sep)` | 2 | Split string into array |
| `starts_with(s, prefix)` | 2 | Returns true/false |
| `ends_with(s, suffix)` | 2 | Returns true/false |
| `contains(s_or_arr, needle)` | 2 | Works on string and array |
| `slice(s_or_arr, start[, end])` | 2–3 | Extract substring (char indices) or sub-array; clamps to bounds |
| `join(arr, sep)` | 2 | Join array of strings |
| `length(s_or_arr)` | 1 | String character count or array element count |
| `first(arr)` | 1 | First element or null for empty |
| `last(arr)` | 1 | Last element or null for empty |
| `reverse(s_or_arr)` | 1 | Reverse string (by Unicode scalar value) or array. Note: string reversal operates on Unicode scalar values, not grapheme clusters — combining diacriticals and multi-codepoint sequences (e.g. flag emoji) will not reverse correctly |
| `sort(arr)` | 1 | Sort homogeneous array (strings or numbers) |
| `unique(arr)` | 1 | Deduplicate (order-preserving) |
| `string(v)` | 1 | Convert any value to string |
| `number(v)` | 1 | Convert string/boolean/null to number |

User-defined functions shadow built-ins with the same name.

---

### 4.6 Imports

MDS supports three import styles:

**Alias import** - puts module exports under an alias:

```mds
@import "./utils.mds" as utils

{{utils.greet("Alice")}}
```

**Merge import** - exports merge directly into current scope:

```mds
@import "./base.mds"

{{greet("Alice")}}
```

**Selective import** - pick specific exports by name:

```mds
@import { greet, farewell } from "./utils.mds"

{{greet("Alice")}}
{{farewell("Alice")}}
```

**Rules:**

- Relative paths only (no bare module names)
- For a module, `as alias` namespaces all exports: access via `{{alias.name}}`.
- Without alias (merge): exports enter current scope (name collision → compilation error)
- Selective: only listed names are brought into scope
- A body alias import can also bind an [OKF page](#okf-page-imports).
- Merge, selective, re-export, frontmatter imports and `@extends` require a module.
- Circular imports → compilation error
- Resolved import paths stay inside the project root (see §5 Project Root and "Filesystem constraints" below); a path that escapes it is a compilation error
- Module imports can import other files. Page imports do not have imports of their own.

#### OKF page imports

MDS accepts individual pages from [Open Knowledge Format (OKF) v0.3](https://github.com/open-knowledge-format/open-knowledge-format/blob/527e81a/SPEC.md).
Use a body alias import for a page. The `.md` extension and the names `index.md` and `log.md` are case-sensitive.

```mds
@import "./knowledge/rules/approval.md" as rule

# {{rule.meta.title}}

{{trim(rule.body)}}
```

A page starts on its first line with exactly `---`, with no byte order mark.
The next exact `---` line closes the header. Both fence lines accept CRLF.
The header must be a YAML mapping with a non-empty string `type`.
`index.md` and `log.md` are not pages. The OKF §6.3 `references/` directory is a convention, not a requirement or a special import location.

| Member | Value |
|---|---|
| `id` | The path relative to the bundle root, with `/` separators and no `.md` suffix. |
| `path` | The native path relative to the project root, or the resolved key in a virtual module map. This member is not the provenance `path`. |
| `type` | The page type from `meta.type`. |
| `status` | `stable` if the field is absent, null or an empty string. Other strings stay as given. A number or Boolean uses the YAML parser's text form, not the original spelling. A mapping or list fails with `mds::data`. |
| `tags` | An empty list if the field is absent, null or an empty string. A list keeps its elements. Any other value becomes one list element. `"a, b"` is one tag. |
| `meta` | The full header as a mapping, with the [data conversion rules](#conversion). This includes the original fields, without the `status` and `tags` defaults. |
| `body` | The text after the line break of the closing fence, with CRLF and the last line break intact. A closing fence at end of file has an empty body. |

MDS does not interpret any directive or interpolation in the body. It does not follow links in the page.
For Markdown output, the normal output rules remove CR and trim the end (§5).
Use `{{trim(rule.body)}}` to remove white space at both edges before insertion.
Source maps do not map inserted values to lines in the page.
The alias must not use a reserved name or the name of a variable, function, data entry or alias in its scope.
A runtime variable with the same name also gives `mds::name_collision`.

MDS starts at the page's directory and uses the nearest ancestor whose `index.md` first line is exactly `---`.
It accepts LF, CRLF or end of file after that line. It tests only the first line, not the index YAML.
If the file system ignores case, the probe can find a page such as `Index.md`. The file can serve both roles.
It checks up to and includes the [project root](#project-root). If no index qualifies, it uses the project root.
For a native file with no `.git` or `.mdsroot` marker, that is the entry file's directory.
Each directory's index probe runs at most once per compile.

A missing native page gives `mds::file_not_found`. A missing virtual key gives `mds::module_not_found`.
Only a missing path or a non-directory parent counts as absence at a native or Node WASM import or index lookup.
Other lookup faults give `mds::io` (exit 2). An index that is a directory, link, special file or not UTF-8 also gives `mds::io`.
A final symbolic link on an import still gives `mds::import`. On Unix, a native or Node WASM `.md` read of a path that becomes a pipe gives `mds::io` without a wait.

A bad page shape gives `mds::import` with the reason. A page YAML parse error gives `mds::yaml`.
Page text follows the data character class (§4.12). It applies to the body and to all header keys and strings at every depth.
TAB, LF and CRLF are allowed; a CR by itself is not. A character refusal gives `mds::data`.
Page parse and conversion errors identify the escaped page path. A conversion error identifies the field when applicable, but shows no value.
These errors point to the import directive, not to a line in the page.
An import form that requires a module refuses a page with `mds::import` and the help `a page is data; use @import "<path>" as <name>`.
A page cannot be the entry (`mds::not_mds`). See [module marker agreement](#102-frontmatter-detection) for `.md` files.

The [shared page caps](#okf-page-collections) are 1,024 distinct page inputs and 32 MiB in total, with 10 MiB per file. Read indexes count too.
These caps also apply in the static graph check. Absent indexes do not count. Pages do not use the module count.
Within one compile, MDS reuses each page read from its graph check. Retained page content and values count against the compile memory budget.
A cap refusal gives `mds::resource_limit` (exit 3).
See [virtual module maps](#virtual-module-maps) for the binding limits and [compile results](#dependencies-and-import-records) for provenance.

#### Filesystem constraints

The resolver applies the rules below to the paths it opens — the entry file, each
`@import` target (body directives and frontmatter `imports:` entries alike), and the
base directory of a string compile — on the native filesystem backend (`NativeFs`:
the CLI, the Rust API, and the file-path entry points of the napi and Python
bindings). The in-memory backend (`VirtualFs`: `compile_virtual`, `check_virtual`,
`lint_virtual`, and the WASM binding) has no symlinks and no host paths; the NUL-byte,
forbidden-character, empty-path and segment-count rules apply to its entry keys and
import paths alike, and the containment rule to its import paths. A `VirtualFs` may
also carry aliases (`VirtualFs::with_aliases`, and so `compile_virtual_fs`,
`check_virtual_fs`, `lint_virtual_fs` and the WASM `moduleAliases` option): other
keys an import may resolve to, each mapped to the key of the module it names, which
becomes the key the import resolves to. Every alias and every key it names is
checked as a key an import can resolve to, and the map is bounded (§5 `mds::io`,
`mds::resource_limit`; #414). Each rule is a compilation error, reported with the
code shown.

| Constraint | Rule | Code and message |
|---|---|---|
| Relative form | An import path starts with `./` or `../`; bare module names and absolute paths are refused before any filesystem access. | `mds::import` — `import path must be relative (start with './' or '../'): "<path>"` |
| Empty path | An empty import path is refused. An empty entry path is refused by the resolver before the backend is called, on every entry API: the file-path APIs, `ModuleCache::resolve_path*`, `resolve_key` and `resolve_virtual_intrinsic*`, and the entry key of `compile_virtual`, `check_virtual` and `lint_virtual`. | Import: `mds::import` — `import path is empty`. Entry: `mds::io` — `entry path is empty` |
| NUL bytes | A path containing U+0000 is refused before it reaches the operating system. An entry path containing it is refused by the resolver before the backend is called, on every entry API listed for an empty path, so a custom `FileSystem` backend is covered too. | Import: `mds::import` — `import path contains null byte`. Entry: `mds::io` — `entry path contains null byte: "<path>"` (the path escaped per §7.5) |
| Forbidden characters | A path carrying any of the 80 codepoints of `mds::is_forbidden_path_char` is refused: every C0 control including TAB (U+0009) and LF (U+000A), DEL, every C1 control, U+061C, U+200E, U+200F, U+202A–U+202E, U+2066–U+2069, U+2028, U+2029 and U+FEFF. An import path, an entry path or virtual entry key (every entry API listed for an empty path) and a base directory are each refused by the resolver before any backend is called, so a custom `FileSystem` backend is covered too; the `name` that `mds::lint_str_named` lints a string under is refused too, before anything else is checked; on the native filesystem a resolved canonical path carrying one anywhere — an entry, import or base directory reached through a symbolic link into a hostile-named directory, or a project located under one — is refused as well. U+0000 keeps its own message (row above). Each message names the codepoint and shows the path as the caller wrote it, escaped with `mds::escape_path_for_message`, so it carries no forbidden character itself and never the absolute resolved path. Where each check runs is listed under "Forbidden-character enforcement" below. | Import: `mds::import` — `import path contains forbidden character U+XXXX: "<path>"` (a frontmatter `imports:` entry: `imports[<n>]: invalid path "<path>": contains forbidden character U+XXXX`). Entry: `mds::io` — `entry path contains forbidden character U+XXXX: "<path>"`. Base directory: `mds::io` — `base directory contains forbidden character U+XXXX: "<path>"`. File name (`mds::lint_str_named`): `mds::io` — `file name contains forbidden character U+XXXX: "<name>"`. Resolved path: `mds::io` — `resolved path contains forbidden character U+XXXX: "<path as written>"` |
| Symlink rejection | A path whose final component is a symbolic link is refused. The check canonicalizes the parent directory, joins the file name as written, and refuses the result when its own file type (not followed) is a symbolic link — on Windows also a junction or any other name-surrogate reparse point; it then canonicalizes it, and a result outside the canonical parent is refused too. A name that differs from the on-disk name only in case, on a case-insensitive volume, is not a link: it resolves as the operating system resolves it, and the module is keyed by its on-disk spelling, so every spelling of one file is one module. Symbolic links in parent directories are followed, and the resolved path is then subject to the containment rule. Applies to the entry file (a `ModuleCache::resolve_key` key included), each import target, and a base directory passed to `ModuleCache::resolve_source*` (through `FileSystem::anchor_base_dir`, before the project root is anchored there); the CLI applies the same check to the `--vars` file, and to the directory argument of `mds build`, `mds check`, `mds fmt`, `mds lint` and `mds watch` before it is walked — typed with or without a trailing `/` or `/.`, through which the operating system would follow the link — refusing a symlinked one as `mds::io`, `directory argument must not be a symlink: "<path>"`, exit 2 (#413). The string-compile functions (`compile_str_with`, `check_str_with`, `lint_str_with`, `lint_str_named` and the bindings' `basePath`/`base_path`) resolve their base directory to its canonical form first, so a symbolic link there is followed rather than refused, and the resolved directory anchors containment. | `mds::import` — `symlinks are not allowed in imports: <path>`. Directory argument (CLI): `mds::io` — `directory argument must not be a symlink: "<path>"`. `--vars` file (CLI, every command that takes it): `mds::io` — `--vars file must not be a symlink: "<path>"` (#157) |
| Root containment | After resolution the canonical path must lie inside the project root (§5 Project Root). A `..` sequence or a symlinked parent that leads outside the root is refused; on the virtual backend, `..` above the virtual root is refused. | `mds::import` — `import path escapes project directory: "<path>"` |
| Path encoding | An entry path or base directory that is not valid UTF-8 is refused at the public API boundary rather than converted lossily. On the native filesystem a resolved canonical path that is not valid UTF-8 — an entry, import or base directory reached through a symbolic link into a directory whose name is not — is refused as well, never keyed by its lossy form (which would name a different file). On the CLI this is exit 2 (§7.9), and a `-o` or `--out-dir` (`mds build`, `mds watch`) that is not valid UTF-8 is refused before any input is read or anything is created (#390). | `mds::io` — `path is not valid UTF-8` (entry path), `base_dir path is not valid UTF-8` (base directory), `resolved path is not valid UTF-8: "<path as written>"` (resolved path), or `-o/--output is not valid UTF-8: "<value>"` and `--out-dir is not valid UTF-8: "<value>"` (CLI; U+FFFD for each invalid sequence) |
| Segment count | An import path of more than 256 segments is refused on both backends (on the virtual backend it is counted after it resolves against the importing directory), as is an entry file path resolved through `FileSystem::resolve_entry`. | `mds::resource_limit` — `import path exceeds maximum segment count (256)` |
| Data file path | The path of a `data:` file entry (§4.12) follows the import path rules above: empty path, NUL bytes, forbidden characters, symlink rejection, root containment and segment count. It also starts with `./` or `../`, ends with exactly `.json`, `.yaml` or `.yml` (ASCII lower case), and holds no `{{`. No segment starts with `.` other than `.` and `..`, and no segment is `node_modules` in any ASCII case. The segment rules run again on the resolved key below the project root. On Windows a trailing dot or space of a segment does not hide `node_modules`. The native read opens the file without a wait on a named pipe, checks that the open file is the regular file that resolution found, and reads at most 10 MiB of UTF-8. The shared vector table `crates/mds-core/tests/fixtures/data-path-vectors.json` drives `native_paths_follow_the_shared_portable_table` in `crates/mds-core/src/data/path_tests.rs`. The Windows forms run only in the Windows CI job (`windows_data_refuses_trailing_dot_and_short_name_forms`). | `mds::import` — `data path "<path>": <reason>`, for example `must start with './' or '../'`, `expected the .json, .yaml or .yml extension`, `dot-prefixed segments are not allowed` or `node_modules segments are not allowed`. The rules shared with imports keep the messages of their rows. A `{{` in a file path fails before this check, at declaration: `mds::data`, field `path`, `` file paths cannot contain `{{` `` (`file_paths_do_not_accept_references_or_their_escape` in `crates/mds-core/src/data/decl_tests.rs`). An absent native file is `mds::file_not_found`; a virtual miss is `mds::module_not_found` (`data file '<key>' is not in the virtual module map`) |

Enforced by `validate_relative_import`, `validate_entry_path`, `check_segment_count`,
`NativeFs::check_symlink`, `NativeFs::anchor_base_dir` and `NativeFs::check_path_traversal`
(`crates/mds-core/src/fs.rs`), `validate_import_path` and `resolve_entry_key`
(`crates/mds-core/src/resolver/import_paths.rs`) and `path_to_str` / `resolve_base_dir`
(`crates/mds-core/src/lib.rs`); pinned by the `native_resolve_entry_*`,
`native_normalize_in_dir_*`, `native_anchor_base_dir_*`, `native_resolve_key_*`,
`vfs_resolve_entry_*`, `vfs_normalize_in_dir_*` and `case_*` tests,
`symlinked_base_dir_refused_by_resolve_source_followed_by_string_api` and (Windows)
`junction_final_component_is_refused` in `fs.rs`,
`case_mismatched_entry_and_import_are_not_symlink_errors` in
`crates/mds-cli/tests/security.rs`,
`custom_backend_entry_validation_runs_before_backend`,
`virtual_entry_apis_validate_the_entry_key` and `nul_in_entry_path_is_io_error` in
`crates/mds-core/tests/api_surface.rs`, `symlink_import_rejected` and
`path_traversal_import_rejected` in `crates/mds-cli/tests/security.rs`, and the
`*_rejects_non_utf8_*` tests in `crates/mds-core/tests/api_surface.rs`. Directory-mode
commands additionally skip symlinked entries inside the tree (§7.2).

##### Forbidden-character enforcement

`mds::is_forbidden_path_char` (#265) is checked where each input enters, before any
filesystem backend is called:

| Input | Checked by | Code |
|---|---|---|
| An import path — a body directive (`@import`, `@extends`, …) or a frontmatter `imports:` entry | `validate_import_path` in the resolver, for every backend, and `validate_relative_import` again in both built-in backends' `normalize_in_dir`; the frontmatter parser classifies the path with the same `import_path_violation` | `mds::import` |
| An entry path or virtual entry key (every entry API listed for an empty path, so the WASM `filename` too) | `validate_entry_path` in the resolver (`resolve_entry_key`), for every backend, and again in both built-in backends' `resolve_entry` | `mds::io` |
| The base directory of a string compile (`compile_str_with`, `check_str_with`, `lint_str_with`, `lint_str_named`, the bindings' `basePath`/`base_path`) and of the formatter's safety gate (`format_str_with`/`format_str_named`, so `mds fmt`) | `resolve_base_dir`, on the form as given and on its canonical form | `mds::io` |
| The `name` of `lint_str_named`: the file name a string is linted under, which labels every finding and is never opened | `reject_forbidden_path_chars` (`file name`), the first check of `lint_str_named`, before the base directory or the source is looked at; the message names the codepoint and the name escaped | `mds::io` |
| The working directory — the base directory of `mds build`, `mds check`, `mds lint` and `mds fmt` reading `-` (stdin), and of a string compile given none | `resolve_base_dir`, on the working directory; the message names it `"."` (`resolved path contains forbidden character U+XXXX: "."`), never its absolute path | `mds::io` |
| A base directory passed to `ModuleCache::resolve_source*` | the resolver, for every backend, and `NativeFs::anchor_base_dir` again | `mds::io` |
| A resolved canonical path | `NativeFs`, on every path it canonicalizes — entry, import and base directory — scanned whole, not only its final component | `mds::io` |
| A file the CLI opens itself — a `mds lint`/`mds fmt` file argument, the `--vars` file | `NativeFs::check_symlink`, on the path as given and on its canonical form (`path contains forbidden character U+XXXX: "<path>"`); a `mds lint`/`mds fmt` file argument is refused with the same message before its existence and `.mds`-extension checks, so a missing or non-`.mds` hostile path reports it too, and `mds watch` refuses a `--vars` path the same way before it probes it or watches its directory | `mds::io` |
| The directory argument of `mds build`, `mds check`, `mds fmt`, `mds lint` and `mds watch` | the CLI, before the directory is walked, whatever spelling reaches it (`.`, `..` and `sub/..` included): on the path as typed (`path contains forbidden character U+XXXX: "<path>"`) and on its canonical form — a symlinked or hostile-named directory above it (`resolved path contains forbidden character U+XXXX: "<path as typed>"`), so no file of the tree is read; a file inside the walked tree whose own path below the argument carries one still fails on its own (§7.2) (#413) | `mds::io`, exit 2 |
| `-o`/`--output` and `--out-dir` (`mds build`, `mds watch`); `mds.json` `build.output_dir`, checked when the config is loaded — by `build`, `watch`, `lint` and directory-mode `fmt`, not by `check`, which does not read `mds.json`; `mds init <filename>` | the CLI, before any input is read or any file is written — `-o`, `--out-dir` and `build.output_dir` both as written and in the form they resolve to (a symlink, or a working directory above a relative value, leading into a hostile-named directory: `<setting> resolved path contains forbidden character U+XXXX: "<value as written>"`; a location that does not exist yet is resolved through its deepest existing ancestor) | `mds::io`, exit 2 |
| The entry path and imports of `@mdscript/mds`'s `compileFile`/`checkFile`/`lintFile` on the WASM backend | the package's JS pre-scanner (`packages/mds/src/util/path-chars.ts`, used by `module-scanner.ts`), before it opens any file: the entry path and each import string as written, then each resolved path — with the same codes and messages as the native backend | `mds::import` / `mds::io` |

A path that a custom `FileSystem` backend passed to `ModuleCache::with_fs` produces
itself — a key it rewrites, a link it follows — is not in that list. The
resolver still refuses every caller-supplied path above before calling such a backend,
but it never sees the backend's own paths, so a custom backend MUST apply
`mds::is_forbidden_path_char` to them itself (the `FileSystem` trait's "Security
Contract" in `crates/mds-core/src/fs.rs`).

Pinned by `forbidden_path_char_class_is_exactly_80` and
`escape_path_for_message_leaves_no_forbidden_char` in
`crates/mds-core/src/lint/diagnostic.rs`, `validate_import_path_refuses_every_forbidden_char`
in `crates/mds-core/src/resolver_tests.rs`, `normalize_in_dir_refuses_every_forbidden_char`,
`resolve_entry_refuses_every_forbidden_char`, `native_anchor_base_dir_refuses_forbidden_chars`
and `native_canonical_path_through_a_hostile_directory_is_refused` in `fs.rs`, the tests
in `crates/mds-core/tests/forbidden_path_chars.rs` (import, entry-key, base-directory,
custom-backend and symlinked-hostile-directory cases) and
`crates/mds-cli/tests/forbidden_paths.rs` (the directory-walker matrix over `build`,
`check`, `fmt`, `lint` and `watch`, directory and single-file arguments, the output
locations and `mds init`), `a_name_with_a_forbidden_character_is_refused_with_the_io_code`
in `crates/mds-core/tests/lint_named.rs` (all 80 codepoints in the `lint_str_named`
name), and U-FP1–U-FP5 in `packages/mds/__test__/forbidden-path-chars.spec.mjs`,
which compare the JS pre-scanner with the native and WASM engines over all 80
codepoints.

---

### 4.7 Exports

MDS supports three export styles:

**Named export** - export a locally defined symbol:

```mds
@define greet(name):
Hello {{name}}!
@end

@export greet
```

**Re-export from** - re-export a symbol from another module without importing it locally:

```mds
@export greet from "./greetings.mds"
@export farewell from "./greetings.mds"
```

**Wildcard re-export** - re-export everything from another module:

```mds
@export * from "./formatting.mds"
```

**Rules:**

- Only exported symbols are visible to importers
- If no `@export` directives exist: everything is exported (default-public)
- Once any `@export` is present: only explicitly exported symbols are visible
- Exportable: functions, the prompt body (as `prompt`)
- `@export from` does not bring the symbol into the current file's scope
- `@export *` re-exports all exports from the target module
- Name collisions across wildcard re-exports → compilation error

---

### 4.8 Includes

```mds
@import "./header.mds" as header

@include header
```

**Rules:**

- Renders an imported module's compiled prompt body inline
- Every module with text content has an implicit `prompt` export
- `@include alias` renders that module's prompt body at the include site
- For a page alias, use `{{alias.body}}`. `@include` accepts only module aliases.
- Module must be imported first via `@import`
- A module with only function definitions and no body text → `@include` produces empty string (warning)

---

### 4.9 Module System Summary

A complete barrel/index file example:

```mds
# prompts/greetings.mds
@define hello(name):
Hello {{name}}!
@end

@define welcome(name, role):
Welcome {{name}}, you're joining as {{role}}.
@end

@export hello
@export welcome
```

```mds
# prompts/formatting.mds
@define bullet_list(items):
@for item in items:
- {{item}}
@end
@end

@define numbered_list(items):
@for item in items:
1. {{item}}
@end
@end

@export bullet_list
@export numbered_list
```

```mds
# prompts/index.mds - barrel file
@export * from "./greetings.mds"
@export * from "./formatting.mds"
```

```mds
# main.mds - consumer
---
user: Alice
tools: [search, code, browse]
---

@import "./prompts/index.mds" as prompts

{{prompts.hello(user)}}

You have access to:
{{prompts.bullet_list(tools)}}
```

Output:
```markdown
---
user: Alice
tools: [search, code, browse]
---


Hello Alice!

You have access to:
- search
- code
- browse
```

---

### 4.10 Messages (@message)

`@message` blocks structure a template as a sequence of chat messages, enabling output as a JSON array instead of plain text.

```mds
@message system:
You are a helpful assistant.
@end

@message user:
Hello!
@end
```

**Role forms:**

| Form | Meaning |
|------|---------|
| `@message system:` | Bare word — the role is the literal string `"system"` |
| `@message {{role}}:` | Expression — the role is evaluated at runtime from the variable |

```mds
---
role: assistant
---

@message {{role}}:
This role comes from the variable.
@end
```

**Intrinsic output shape:**

Output format is decided by the template content, not a flag. A template containing
any `@message` block compiles to a JSON array; all other templates compile to Markdown.
Detection is **static**: the presence of a `@message` block anywhere in the parse tree
(even inside an `@if` branch that is never taken at runtime) makes the template a
messages template.

| Kind | When | Output |
|------|------|--------|
| Markdown | No `@message` blocks anywhere in template | Plain text / Markdown string |
| Messages | Any `@message` block present (anywhere, even dead-coded) | Pretty-printed `[{role, content}, …]` JSON array |

```mds
# Source (messages template — contains @message blocks):
@message system:
You are a helpful assistant.
@end

@message user:
Hello!
@end

# Compiled output (messages kind):
[
  { "role": "system", "content": "You are a helpful assistant." },
  { "role": "user",   "content": "Hello!" }
]
```

A messages template that produces zero messages at runtime emits `[]` — this is
valid, not an error.

**Mixed content is a hard compile error:**

Loose top-level prose or interpolations alongside `@message` blocks — content that
would be rendered in the Markdown path — are rejected with `mds::mixed_content`
rather than silently dropped or auto-wrapped. There is no "text mode" that renders
`@message` bodies inline; the template kind is fixed at compile time.

**Rules:**

- Role must be a non-empty string; an empty or whitespace-only bare-word role is
  a parse error
- Bare-word roles are always literal strings — they never look up variables
- Dynamic roles (`{{expr}}`) must evaluate to a non-empty, non-whitespace string at
  runtime: a non-string value → type error; a string that trims to empty →
  type error (the same rejection applies at runtime as at parse time)
- Outer whitespace of the body is trimmed; inner whitespace is preserved
- Empty bodies (trims to empty string) are silently skipped
- Frontmatter is excluded from message content
- Nested `@message` blocks are a parse error
- Top-level prose/interpolations alongside `@message` blocks → `mds::mixed_content` compile error
- A top-level `@include` in a messages template emits a warning (included module bodies are not surfaced as messages — compose with `@message` blocks directly)
- `@if` and `@for` around `@message` blocks work normally; the same iterable rules apply (see §4.4)

**Control flow inside @message:**

```mds
---
admin: true
tools: [search, code]
---

@message system:
@if admin:
You have admin privileges.
@end
Available tools:
@for tool in tools:
- {{tool}}
@end
@end
```

**Resource limits:**

| Limit | Value |
|-------|-------|
| `MAX_MESSAGE_COUNT` | 10,000 messages per compilation |
| Cumulative content size | 50 MB total across all message bodies |

Exceeding either limit returns a `resource_limit` error rather than allowing runaway memory use.

---

### 4.11 Template Inheritance (@extends / @block)

Template inheritance lets a **child** template reuse a **base** template's skeleton while selectively overriding named regions.

#### Overview

A **base** template defines named placeholder regions with `@block name:` ... `@end`. It compiles standalone; its block bodies serve as defaults.

A **child** template declares `@extends "./base.mds"` and then provides `@block name:` ... `@end` overrides. The child must contain **only** block overrides (plus optional blank lines) — any other content is a compile error.

The compiler splices overridden blocks into the base skeleton, validates and evaluates the merged result as a single unit.

#### Syntax

```mds
# base.mds — defines three placeholder blocks
You are a {{role}} assistant.

@block instructions:
Analyze data carefully.
@end

@block tools:
@end

@block output_format:
Respond in plain text.
@end
```

```mds
# child.mds — overrides instructions and tools; inherits output_format default
---
role: data analysis
---
@extends "./base.mds"
@block instructions:
Perform statistical analysis.
@end
@block tools:
You have access to: Python, R
@end
```

Compiled output:

```
---
role: data analysis
---
You are a data analysis assistant.

Perform statistical analysis.

You have access to: Python, R

Respond in plain text.
```

The blank lines between sections come from the base skeleton (the blank line between each `@end` and the next `@block` directive is part of the skeleton and is carried through verbatim).

#### Rules

**Directive placement:**

- `@extends` must be the first directive after the optional frontmatter — only one `@extends` is allowed
- `@block name:` ... `@end` declares a named region in the base, or overrides it in a child
- `@block` is top-level only; it cannot appear inside `@if`, `@for`, `@define`, `@message`, or another `@block`

**Child body constraints:**

- A child template may contain only `@block` overrides (plus blank lines between them)
- Any other content (text, `@import`, `@if`, etc.) outside a block override is a compile error
- A child may override a block multiple times — last definition wins (per parse order)

**Block ownership and scope:**

- Block names must be declared in the **root base** template; a child cannot introduce new block names
- Blocks share the merged scope — all frontmatter variables, functions, and imports are available inside any block body
- Block name collides with `@define` → `mds::name_collision`; duplicate `@block` in the same module → `mds::name_collision`

**Frontmatter merging:**

- Frontmatter from all ancestors is deep-merged in order: base < intermediate < child < runtime vars
- Nested mappings are merged key-by-key; arrays replace wholesale; scalars: child wins
- The merge excludes top-level `imports`, `type`, `extends`, `indented-directives`, and `data`. See
  `deep_merge_yaml_reserves_every_reserved_output_key`, `deep_merge_yaml_reserved_keys_excluded`,
  and `indented_directives_never_merges_as_a_top_level_key`.
- Per-file `imports:` entries in frontmatter are each resolved against their own file's location
- `data:` entries (§4.12) merge by name, in chain order. A child entry replaces the whole base entry
  of the same name, and MDS does not read the file of the replaced entry
  (`child_replaces_the_whole_entry_and_the_base_file_is_not_read`).
  Each file path resolves against the directory of the file that declares it
  (`inherited_files_use_the_directory_of_each_declaration`).
  References, the graph checks and the name collision checks use the merged scope
  (`inherited_references_see_the_child_scope_before_any_data_read`,
  `collisions_use_frontmatter_and_import_aliases_from_the_chain`).
  These tests are in `crates/mds-core/tests/data_extends.rs`.
  The output has no `data` key (`extends_merges_info_but_omits_both_data_headers` in `crates/mds-core/tests/data_output.rs`).
- The compiled output contains the **deep-merged** frontmatter. It includes base-only and child-only keys.
  The child wins when keys collide. See `f4_extends_emits_deep_merged_frontmatter`.
- If the merged map still contains a reserved output key at the top level, MDS reports `mds::internal`.
  A nested key of the same name can stay. See `merged_frontmatter_refuses_a_reserved_top_level_key`
  and `merged_frontmatter_keeps_a_nested_reserved_name`.

**Standalone and `@extends` output:**

Each file follows the [reserved output key form](#reserved-output-keys) before MDS emits frontmatter.

| Template type | Emitted frontmatter |
|---------------|---------------------|
| **Standalone** | Raw source YAML after removal of plain reserved output key blocks. See [Frontmatter Preservation](#frontmatter-preservation). |
| **`@extends` child** | MDS emits the checked YAML from the serializer without further key removal. See `extends_emits_the_checked_merged_frontmatter_bytes`. |

Runtime `--set`/`--set-string` variables do not alter the emitted frontmatter in either case — they affect only the compiled body.

**Intrinsic output with inheritance:**

Output kind follows the same intrinsic rule as §4.10: a template (or any base it
extends) containing a `@message` block anywhere produces a messages array; otherwise
the compiled output is Markdown. `@block` bodies render in the merged base skeleton;
`@message` blocks inside `@block` bodies participate in the messages array.

Example — messages template via inheritance (base contains `@message` inside `@block`):

```mds
# base.mds
@block context:
@message system:
You are a {{role}} assistant.
No additional context.
@end
@end
```

```mds
# child.mds
---
role: research
---
@extends "./base.mds"
@block context:
@message system:
You are a {{role}} assistant.
Focus on peer-reviewed sources.
@end
@end
```

Compiled output (messages kind — intrinsic because `@message` is present):

```json
[
  { "role": "system", "content": "You are a research assistant.\nFocus on peer-reviewed sources." }
]
```

**Whitespace contract:**

Block bodies follow the **interior-verbatim with trailing-edge normalization** contract:
- Leading blank lines and interior blank runs inside a block body are preserved verbatim.
- Only the trailing edge is normalized: trailing whitespace is stripped and exactly one final newline is appended; `\r` is stripped unconditionally.
- This differs from `@message` and `@define` bodies, which still edge-trim (`.trim()`) — they strip leading and trailing blank lines. Block bodies do not.

For the base skeleton:
- Skeleton whitespace around a spliced block carries through to the output verbatim, except that `@end` consumes the single newline immediately following it. A blank line between two `@block` declarations in the base renders as one blank line between the corresponding bodies in the output; back-to-back `@block` declarations (no separating blank line) render with no separator between bodies.
- Spacing before and after a spliced block is determined by the surrounding base skeleton, not the block body.

**Error codes:**

| Error | Trigger | Code |
|-------|---------|------|
| E1 | `@extends` not first directive | `mds::extends` |
| E2 | Two `@extends` in one file | `mds::extends` |
| E3 | Child content outside `@block` overrides | `mds::extends` |
| E4 | Child overrides a block not declared by the root base | `mds::extends` |
| E5 | Circular inheritance (A→B→A, or self-extension) | `mds::circular_import` |
| E7 | `@block` name collides with `@define` | `mds::name_collision` |
| E8 | Duplicate `@block` in same module | `mds::name_collision` |
| E9 | `@block` nested inside another `@block` | `mds::syntax` |
| E10 | Base file not found | `mds::file_not_found` |

**Resource limits:**

| Limit | Value |
|-------|-------|
| `MAX_BLOCKS_PER_MODULE` | 256 blocks per module |
| `MAX_DEFINES_PER_MODULE` | 256 `@define` declarations per module |
| `MAX_FRONTMATTER_MERGE_DEPTH` | 64 levels of nested YAML merging |

---

### 4.12 Data Sources (`data:`)

The top-level frontmatter key `data` declares data entries in an MDS module: a `.mds` file, or a
`.md` file with `type: mds`. Each entry binds one name in the file scope of its module (§6).
In a plain `.md` file, `data` stays an ordinary frontmatter variable
(`plain_markdown_keeps_data_as_a_frontmatter_variable` in `crates/mds-core/src/resolver/module_scope.rs`,
`typed_markdown_uses_the_mds_data_scope` in `crates/mds-core/tests/data_resolve.rs`).

```mds
---
data:
  settings: ./settings.json
  rows: ../shared/rows.yml
---
Hello {{settings.name}}!
@for row in rows:
- {{row.title}}
@end
```

`build_binds_json_and_yaml_entries_to_the_expected_bytes` in `crates/mds-cli/tests/cli_data.rs`
compiles `.json`, `.yaml` and `.yml` entries.

#### Entry forms

The value of `data` is a mapping. Each key is an entry name. Each value has one of four forms:

| Form | Example | In this release |
|------|---------|-----------------|
| Local file | `./settings.json`, `../shared/rows.yml` | MDS reads and converts the file. |
| URL | `https://example.com/items/{{id}}` | MDS checks the declaration. A host with a network grant ("Replay and network access" below) sends a `GET` request. |
| Request map | `{url: "https://example.com/items", method: HEAD, envelope: true}` | MDS checks the declaration. A host with a network grant sends a `GET` or `HEAD` request. A `POST`, `PUT`, `PATCH`, `DELETE` or `OPTIONS` request also needs the method grant of the host ("Network access" below). |
| Page collection | `{pages: ./knowledge, root: ./knowledge}` | MDS binds a list of OKF page values. See [OKF page collections](#okf-page-collections). |

- A string that starts with `./` or `../` is a local file entry. The path rules are in §4.6
  "Filesystem constraints", row "Data file path".
- Templates can output any `.json`, `.yaml` or `.yml` file that the path rules allow below the project root, the nearest directory with `.git` or `.mdsroot` (§5 Project Root).
- A string with a URI scheme is a URL entry. The scheme must be the literal `https`
  (`expected the literal https scheme`). The authority is literal and has no trailing host dot.
  The URL has no backslash and no fragment. A query needs a path.
- The strict URL parser reads the literal URL of each URL entry and request map. Each reference
  counts as the shortest text that it can give: one byte in a path segment, none in the query.
  A host that is not a canonical name or address (for example `127.1`, `2130706433` or an
  upper-case letter), a bad port, or a URL longer than 8192 bytes (`mds::resource_limit`) fails
  at declaration. These rules also apply to an entry that replay satisfies.
- A request map has the fields `url` (required), `method`, `headers`, `body`, `cache`, `accept`
  and `envelope`. The `url` of a request map can also have the literal `http` scheme. Such a URL
  passes the declaration check and reaches the policy, which sends it only when an
  `http://host:port` allow item names its origin ("Network access" below). `method` is
  `GET` (the default), `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE` or `OPTIONS`. `accept` is `json`
  (the default), `yaml` or `text`. `cache` is a count with the unit `s`, `m`, `h` or `d`, or
  `forever`, or `off`. It sets the lifetime of a response in the optional disk cache for
  `mds build` ("Response cache" below). The parser refuses a `cache` field on `POST`, `PUT`,
  `PATCH`, `DELETE` and `OPTIONS` on every surface, even with `cache: off`.
  The error is `mds::data` at field `cache`: `an effect request cannot be cached`.
  `envelope` is `true` or `false` (the default).
  A header name is a literal token. A header value is a string, or a map of `secret` (an
  identifier) and `prefix` (literal header text: visible ASCII characters and spaces). A `body`
  is a mapping or a literal string, with no YAML tags ("Requests", "Request bodies" below).
  Another field fails (`unknown request field`).
- A `GET` or `HEAD` request cannot have a body. A `HEAD` request requires `envelope: true`.
- The headers `Authorization`, `Proxy-Authorization`, `Cookie` and `X-Api-Key`, in any letter
  case, take the secret form only (`use the secret form for this header`).
- Any other value fails with `mds::data`: `expected a dot-relative path, an HTTPS URL, a request map or a collection map`.
  The help is `` `data` is reserved for data sources; rename the variable ``. A `data` value that
  is not a mapping fails with the same help (`expected a mapping of data entries`).

Tests: `unknown_forms_have_rename_help`, `both_url_forms_require_a_literal_https_origin`,
`exact_method_accept_and_cache_grammars`, `effect_methods_refuse_any_cache_field_in_either_order`,
`header_grammar_keeps_names_and_secret_parts_literal`,
`http_is_accepted_in_the_request_map_form_only`, `get_and_head_requests_cannot_have_a_body`,
`head_requires_the_envelope`, `credential_headers_take_the_secret_form_only`,
`literal_url_goes_through_the_strict_parser` and
`literal_url_at_the_length_cap_passes_and_one_byte_over_fails` in
`crates/mds-core/src/data/decl_tests.rs`, and `request_map_rules_run_before_replay` in
`crates/mds-core/tests/data_resolve.rs`.

#### OKF page collections

A collection binds a list of [page values](#okf-page-imports). Use a loop to read the items.

```mds
---
data:
  rules:
    pages: ./knowledge/rules
    root: ./knowledge
---
@for rule in rules:
@if contains(rule.tags, stage):
- {{rule.meta.title}}
@end
@end
```

For example, `mds build rules.mds --set stage=release` selects pages with the `release` tag.
There is no `where` field. A collection item cannot supply a `@message` role.
See `build_selects_collection_by_cli_stage` in `cli_pages.rs` and `a_collection_item_cannot_supply_a_message_role` in `data_role.rs`.

- `pages` is required. `root` is optional. MDS refuses other keys, including `url`, with `mds::data`.
- Both values are directory paths relative to the module that declares them. Use `./` or `../`.
  The data path rules in §4.6 apply, except that a directory needs no file extension.
  A `pages` path to a file gives `mds::data`; a missing directory gives `mds::file_not_found`.
- `root` must resolve to the collection directory or an ancestor inside the project root.
  An invalid root gives `mds::data`; a resource refusal keeps its code. With `root`, MDS skips the collection's index probes.
  Without it, MDS starts the [index search](#okf-page-imports) at the collection directory.
  An `index.md` below that directory does not set a new root for the pages below it.
- A collection counts as one data entry against the module and compile entry limits. A page alias does not count.
  A runtime value with the entry's name replaces the collection. MDS does not list its directory or read its pages for that entry.
  A URL, header or request body reference cannot use a collection entry as its source.

See `collection_compile_distinguishes_files_from_missing_directories`, `compile_walk_reads_pages_in_id_order_and_checks_the_explicit_root`,
`runtime_replacement_does_not_list_or_read_an_existing_collection` and `url_references_to_collections_fail_before_request_derivation` in `pages_walk.rs`.
See `module_entry_cap_counts_a_collection_but_not_a_page_alias` and `compile_entry_cap_counts_a_collection_but_not_a_page_alias` in `data_limits.rs`.

**Walk and order.** MDS visits entries in their raw name order, before it reads candidate text.
It skips names that start with `.` and names equal to `node_modules`, `index.md` or `log.md` in any ASCII case.
On Windows it ignores final dots and spaces for the `node_modules` comparison.
It does not enter links or read special files. It ignores regular files that do not end in `.md` in any ASCII case.
These filters do not need UTF-8 text. A candidate or a directory to enter must have a valid UTF-8 name and obey the path character rules in §4.6.
An invalid name gives `mds::data` and shows the escaped name.

A candidate with no complete frontmatter fence, no mapping header or no non-empty string `type` does not become an item.
MDS also skips an MDS module or a candidate with an ambiguous module marker.
A YAML parse error gives `mds::yaml`. A page character or value conversion error gives `mds::data`.
The list sorts by the UTF-8 bytes of `id` with `/` separators, without Unicode normalization.
If two candidate IDs match after ASCII case folding, MDS gives `mds::data` before it reads the candidates.
See `build_sorts_collection_ids_by_bytes` in `cli_pages.rs`, `native_and_virtual_items_use_the_same_id_order` in `resolver/walk_tests.rs`,
and `compile_walk_refuses_case_collisions_before_candidate_reads` and `compile_walk_propagates_page_yaml_and_character_errors` in `pages_walk.rs`.

**Limits and reuse.** One walk can inspect up to 10,000 entries across the collection tree, with skipped entries included.
The depth limit is 16 below the collection directory, at depth zero.
One compile or `check --pages` permits 10,001 operations across all its collections.
Each directory listing, listed read and listed verification uses one operation before access.
A repeat walk uses the same allowance. A check of a page already in the registry also counts.
Imports and collections share the [page file and byte caps](#okf-page-imports).
A candidate that MDS reads but does not use as an item still counts. It is a dependency but has no page record.
A page read only by a collection needs a first read in that walk. For a page already in the registry, the walk verifies its listed identity before reuse.
An alias reuses the page bytes from the static graph check. Each use gets the ID for its own root.
The one provenance record for a page keeps the ID of its first use. Collection reads follow sorted ID order; earlier reads retain their positions.

The registry keeps its memory charge while it keeps the page values. Each retained list copy also costs memory before allocation.
An over-cap walk or list copy gives `mds::resource_limit` (exit 3). A late graph refusal keeps its original error before any collection binds.
MDS drops the registry content and its charge together on that path.
See `aggregate_entries_include_skipped_assets_and_bound_the_next_listing` and `a_depth_of_sixteen_is_allowed_and_seventeen_is_refused` in `resolver/walk_tests.rs`.
See `a_collection_and_an_import_read_each_page_once_and_keep_distinct_ids`, `both_collection_roots_bind_their_ids_and_the_first_supplies_provenance`
and `overlapping_collections_pay_for_each_copy_on_a_valid_graph` in `pages_walk.rs`.
See `late_graph_refusal_precedes_collection_binding_and_releases_page_bytes` in `resolver/page_tests.rs`.

**Rust filesystem contract.** `FileSystem::normalize_list_dir` resolves the collection directory and pins its identity on mutable backends.
`normalize_bundle_root` resolves an explicit root without a listing; its default delegates to `normalize_list_dir`.
`list_dir` returns immediate children with raw names and kinds. Construct entries with `DirEntry::new`.
The caller supplies the remaining entry budget. The backend inspects at most that budget plus one and does not return a partial list.
On wasm32, the backend MUST return names in byte order (`OsStr::as_encoded_bytes`).
The wasm32 walk refuses an unsorted list with `mds::io`. Native walks sort the list.
`read_listed` opens a listed regular file without link traversal, checks its identity, then returns its key and UTF-8 text.
`verify_listed` returns the verified key without a byte read and checks the identity of an earlier read when one exists.
The defaults of `normalize_list_dir`, `list_dir`, `read_listed` and `verify_listed` refuse with `mds::io`.
`VirtualFs` implements collection access over the keys in its map.

`NativeFs` pins the root by handle identity. It lists child directories from handles that match their listed identity, without link traversal at the child.
It checks canonical containment. It checks a candidate's regular file type and listed identity on the open handle before the byte read.
On Unix it uses device and inode and does not wait on a FIFO. On Windows the pins use file identity, not just the path.
The Windows listing treats reparse points as links. A missing or changed pin gives `mds::io`.
See `native_root_replacement_after_normalization_is_refused`, `native_ordinary_replacement_of_listed_directory_is_refused`,
`native_candidate_read_refuses_replacement_and_logs_only_the_accepted_read` and `native_verification_checks_import_identity_without_reading_bytes` in `pages_walk.rs`.

#### Entry names

An entry name is an identifier (`data entry name must be an identifier`). The names `prompt`,
`imports`, `type`, `extends`, `data` and `indented-directives` are reserved
(`data entry name is reserved`). An entry name that is also a frontmatter variable or an import
alias in scope fails with `mds::name_collision`. This applies also when a runtime variable replays
the entry (`names_must_be_non_reserved_identifiers` and `names_cannot_hide_frontmatter_or_aliases`
in `decl_tests.rs`, `declarations_cannot_claim_frontmatter_or_import_alias_names_even_with_replay`
in `data_resolve.rs`). A runtime variable named `data` is legal. It is a variable, not a
declaration (`runtime_data_mapping_is_not_a_declaration` in `data_resolve.rs`,
`a_runtime_data_variable_defines_no_entry` in `crates/mds-cli/tests/cli_data.rs`).

#### References and the data graph

A URL, a header value or a body string can contain references: `{{name}}` or `{{name.field}}`.
A reference names an entry, a frontmatter variable or a runtime variable. It is an identifier or
a dotted path of at most 32 segments. `\{{` writes a literal `{{`. A file path cannot contain `{{`
(`` file paths cannot contain `{{` ``). An unquoted `{{…}}` in YAML is a flow map with one map key
and a null value. MDS refuses that shape with the help `` quote the value that contains `{{…}}` ``.
One entry holds at most 256 references in its URL, headers and body together. One more fails
with `mds::resource_limit` before the graph check below
(`reference_cap_counts_the_fields_of_one_entry_and_binds_before_the_graph_check` in
`crates/mds-core/tests/data_limits.rs`).
Tests: `references_accept_only_identifier_paths_within_the_segment_limit`,
`bare_flow_reference_shape_gets_quote_help` and `file_paths_do_not_accept_references_or_their_escape`
in `decl_tests.rs`.

The references make a graph of entries. MDS checks the graph of every module before it reads a
local data file (`graph_errors_precede_local_data_reads` in `crates/mds-core/tests/data_graph.rs`,
`graph_errors_in_a_later_module_precede_local_data_reads` in `data_resolve.rs`):

- An unknown name fails with `mds::data` (`unknown data reference name "<name>"`,
  `graph_refuses_an_unknown_root_in_the_declaring_module` in `crates/mds-core/src/data/graph_tests.rs`).
- A cycle fails with `mds::data` (`blocked by a data dependency cycle`,
  `graph_refuses_self_and_two_node_cycles`).
- A graph deeper than 16 levels fails with `mds::resource_limit`
  (`public_check_accepts_sixteen_levels_and_refuses_seventeen` in `data_graph.rs`).

MDS inserts a data value once and does not scan it again. Thus a `{{unknown}}` in a data value
is literal text in the output, and a data value adds no module edge
(`data_values_are_text_and_do_not_add_module_edges` in `data_resolve.rs`).

#### Replay and network access

A runtime variable with the name of an entry replays that entry: `--vars`, `--set`,
`--set-string`, or the `vars` of a binding. The replay value replaces the entry in every module of
the compile, and MDS reads nothing for it (`replay_replaces_the_entry_in_the_root_and_in_imported_modules`
in `data_resolve.rs`, `replay_through_vars_file_set_and_set_string_reads_no_file` in `cli_data.rs`).
The declaration checks above still apply to a replayed entry (`replay_cannot_skip_static_validation`
in `graph_tests.rs`), and so do the type checks of the body (`replay_keeps_static_type_checks` in
`crates/mds-core/tests/data_tooling.rs`). The data rules below apply only to a file that MDS reads.

Without a network grant, a URL entry with no replay value fails with
`mds::network_denied` (exit 2), for example:

```text
network access denied for data entries: "main.mds", entry "web"; "main.mds", entry "api"
```

The help is `provide a runtime value for each entry to replay it without network access`. The
list holds each URL entry with no replay value once: modules in the order they first resolve, and
entries in declaration order. The denial comes before any local data read
(`url_frontier_precedes_local_reads_and_follows_module_then_declaration_order` in `data_tooling.rs`,
`frontier_lists_a_shared_base_entry_once_in_declaring_module_order` in `data_tooling.rs`,
`frontier_keeps_module_and_declaration_order` in `graph_tests.rs`,
`build_denies_network_entries_without_replay_and_opens_no_connection` in `cli_data.rs`).

Three inputs give a network grant: `mds build --allow-net` (§7.2), the Rust step API ("Step
compiles" below) and the `network` option of a binding ("Binding hosts" below). The Rust compile
functions, `mds watch`, `mds check`, `mds lint`, `mds fmt` and each binding call with no
`network` option send no request: they refuse a URL entry with no replay value with
`mds::network_denied`, as above. For the bindings, the tests are 'TP-84 (JS part): with no network
option no method opens a connection; control: with it, each sends once' in
`packages/mds/__test__/net.spec.mjs`, 'TP-84 and TP-93 (napi part): a sync compile of an HTTP
entry fails network_denied with zero connections' in `crates/mds-napi/__test__/net.spec.mjs`,
`test_tp84_python_part_with_no_network_option_no_compile_connects` in
`crates/mds-python/tests/test_net.py`, `without_a_network_option_no_export_asks_for_a_request`
in `crates/mds-wasm/tests/web.rs` and 'TP-84 (bundler part, …)' in
`packages/bundler-utils/__test__/net.spec.mjs`.

#### Network access

A host gives a network grant as a `NetworkPolicy`: an allow list, the import opt-in and the
host secrets. The core checks each request against it before the request leaves the compile:

- **Allow list.** It has 1 to 64 items. An item is `host`, `host:port`, `https://host[:port]` or
  `http://host:port`. An item with no scheme is `https`. The host follows the strict URL parser:
  a lower-case name or a canonical IP address, with no trailing dot. An item has no path, no
  query, no fragment and no wildcard. An `http` item needs its scheme and a port. An item allows
  exactly one origin: the same scheme, host and port. The default port and no port are equal. A
  name never matches a subdomain (`allow_items_name_one_exact_origin`,
  `allow_items_refuse_every_other_form` and `allow_items_match_the_exact_host_scheme_and_port`
  in `crates/mds-core/src/data/policy_tests.rs`).
- **Import opt-in.** A URL entry of an imported module or of an `@extends` base sends only with
  the import opt-in. The allow list applies first
  (`origins_need_the_allow_list_then_the_import_opt_in`,
  `a_url_entry_of_an_imported_module_needs_the_import_opt_in` in `step_tests.rs`).
- **Methods.** `GET` and `HEAD` need no method grant. `POST`, `PUT`, `PATCH`, `DELETE` and
  `OPTIONS` are effect methods: a request of one can change data on the server. Each effect
  method needs the method grant of the host: a list of 0 to 5 effect methods, each named once
  (`--allow-methods`, `allowMethods`, Python `allow_methods`). The list checks bind in this
  order: more than 5 methods, then `GET` or `HEAD` in the list, then a method that the list
  names twice. A request of an effect method that the grant does not hold fails with
  `mds::network_denied` (`method`, `the method is not in the method grant of the host`)
  (`each_effect_method_needs_the_method_grant` and `the_method_list_checks_bind_in_order` in
  `policy_tests.rs`, `an_effect_method_needs_the_method_grant` in
  `crates/mds-cli/tests/cli_net.rs`).
- **Effect requests.** A need step holds effect requests only when it holds no other request.
  Thus an effect request waits for each other request that the compile derives before it, and
  when one of them fails, the compile fails and the effect request is not sent
  (`an_effect_request_waits_for_every_other_request` and
  `sixty_four_requests_with_effect_requests_stay_within_the_round_bound` in `step_tests.rs`,
  `an_effect_request_waits_for_the_other_requests_of_its_level` in `cli_net.rs`, 'TP-102 (JS
  part): a level with a POST and a failing GET sends no POST; control: after a good GET the POST
  goes last' in `packages/mds/__test__/net.spec.mjs`,
  `compile_step_gives_the_post_of_a_level_after_its_get` in `crates/mds-wasm/tests/web.rs`). An
  effect request follows no redirect ("Redirects" below). The Rust driver sends it once, with no
  retry (`an_effect_request_is_sent_once_with_no_retry` in `crates/mds-fetch/tests/drive.rs`,
  `an_effect_request_follows_no_redirect_and_is_not_sent_again` in `cli_net.rs`), and so does
  the JS driver ('TP-101 (JS part): a POST entry needs allowMethods; with it each surface sends
  one POST with its body, and a reset is not sent again' in `packages/mds/__test__/net.spec.mjs`).
- **Entry module.** An effect method is allowed in the entry module only. In a step compile, an
  effect entry of an imported module or of an `@extends` base fails with `mds::network_denied`
  (`method`, `an effect method is allowed in the entry module only`). This applies also with the
  import opt-in and the method grant, and also when replay satisfies the entry
  (`an_effect_method_in_an_imported_module_is_refused` in `crates/mds-core/tests/data_step.rs`
  and in `cli_net.rs`,
  `test_tp105_python_part_a_delete_entry_in_an_imported_module_is_refused` in
  `crates/mds-python/tests/test_net.py`). A secret header of such a module fails with `mds::data`
  ("Step compiles" below).
- **Repeated builds.** A host marks its policy as the policy of a repeated build when it
  runs a directory or variant build of `mds build` (§7.2), or starts a
  compile of `@mdscript/mds` with a network session ("Binding hosts" below), which the bundler
  plugins use in each build that is not a proven one-time build. A step host sets the mark with
  `repeatedBuild: true`. In a repeated build, an effect method also needs the separate grant
  (`--allow-repeated-methods`, `allowRepeatedMethods`). Without it, the request fails with
  `mds::network_denied` (`repeated-build`, `an effect method in a repeated build needs its
  separate grant`). This check binds before the method grant check. The separate grant opens no
  method that the method grant does not hold, and with no mark it has no effect
  (`a_repeated_build_refuses_effect_methods_without_the_second_grant` in `policy_tests.rs`,
  `the_network_option_builds_the_method_grant_and_the_repeated_build_mark` in `wire_tests.rs`).
  Python has no repeated-build key. `mds watch` keeps the network off (§7.2).
- **Session record.** With the separate grant, a host driver records the outcome of an effect
  request that may have reached the server. A session is one `mds build` run in the Rust driver,
  or one network session of the JS driver ("Binding hosts" below). A request with a recorded
  identity gets its recorded answer or error from memory. The driver does not send it again.
  If the driver did not start a send, it reports the error but does not record the request.
  A later compile can send that request. A change to the method, URL, headers or body gives
  a new request identity. A session records at most 64 effect requests and 10 MiB of answer
  bodies (§4.1 "Network limits"). The record lives in memory only ("Known limits" below).
  Tests: `a_repeated_build_gets_the_recorded_answer_of_an_unchanged_effect_request`,
  `a_changed_body_sends_the_effect_request_once_more` and
  `a_post_that_expires_at_the_record_can_send_in_the_next_compile` in
  `crates/mds-fetch/tests/drive.rs`, and the session deadline and refusal tests in
  `packages/mds/__test__/net-session.spec.mjs`.
- **Strict origins.** The strict origin option of a host (`--strict-origins`, `strictOrigins`,
  Python `strict_origins`) is off by default. With it, a request with a secret header or an
  effect method can reference frontmatter values, local data entries and the URL entries of
  its own literal origin only. A reference to a runtime value (a replayed entry too) or to a URL
  entry of another origin fails with `mds::network_denied` (`reference-origin`, `a secret or
  effect request references a value of another origin or a runtime value`). The check reads
  the declarations, so the compile sends no request first. It reads direct references only: a
  value that passes through an entry of the same origin is not traced. The lint rule
  `cross-origin-reference` (§7.5) reports the same references. Tests:
  `a_strict_effect_request_refuses_a_value_of_another_origin` and
  `a_strict_secret_or_effect_request_refuses_a_runtime_value` in `data_step.rs`,
  `strict_origins_refuse_a_cross_origin_effect_request_before_any_send` in `cli_net.rs`, and
  'TP-104 (JS part, strict): a DELETE that uses a value of another origin fails before any send;
  control: the same origin sends once' in `packages/mds/__test__/net.spec.mjs`.
- **Narrowing.** A host can make a narrower policy from a wider one. Each item must permit no
  request that the wider list refuses, and the import opt-in can be on only when the wider
  policy has it. An IP address item with a port can open a refused address (below), so it needs
  a port in the wider item too (`narrowing_never_widens_a_policy`,
  `narrowing_cannot_add_the_port_that_opens_an_address`). A narrower method grant holds only
  methods of the wider grant. A narrower policy can not get the separate grant, and it keeps the
  repeated-build mark (`narrow_can_not_add_a_method_or_the_second_grant`).
- **Secrets.** A host secret has a name (an identifier), a value (one or more visible ASCII
  characters) and one `https` origin. A policy has at most 16, each with its own name. A secret
  header of the entry module (`{secret: NAME, prefix: …}`) binds only to a secret of that name
  and of that exact origin. Else the request fails with `mds::network_denied`
  (`secret-binding`). A secret value fills a header value only, never a URL, a body or the
  output (`secrets_bind_to_their_name_and_origin_only`, `a_host_secret_is_only_a_header_value`).
- **Response check.** A response that holds the exact bytes of a host secret value, in a string
  or a key of the converted value, in an envelope header or in a redirect `location`, fails with
  `mds::network_denied` (`response-check`, `the response holds the value of a host secret`).
  The check finds exact bytes only: a changed form of the value, such as base64, percent
  encoding or a value split over two strings, is not found
  (`a_secret_value_in_an_envelope_header_fails_the_response_check`).

The sender checks each address that a name lookup gives before it connects. An address in a
refused range fails the request with `mds::network_denied` (`transport-address`). The refused
IPv4 ranges are `0.0.0.0/8`, `10.0.0.0/8`, `100.64.0.0/10`, `127.0.0.0/8`, `169.254.0.0/16`,
`172.16.0.0/12`, `192.0.0.0/24`, `192.168.0.0/16`, `198.18.0.0/15`, `224.0.0.0/4`,
`240.0.0.0/4` and `255.255.255.255/32`. The refused IPv6 ranges are `::/96` (it holds `::`
and `::1`), `::ffff:0:0/96`, `::ffff:0:0:0/96`, `64:ff9b::/96`, `64:ff9b:1::/48`, `2001::/32`,
`2002::/16`, `fc00::/7`, `fe80::/10`, `fec0::/10` and `ff00::/8`. An
address in a refused range passes only when an allow item is that exact IP address with that
exact port. Thus a name can never open such an address that no allow item names
(`address_table_refuses_both_edges_of_each_range`,
`only_an_exact_ip_item_with_its_port_opens_a_refused_address`).

**Sender allow list.** A sender has its own policy, and it checks the origin of each request
against its own allow list (`NetworkPolicy::check_allow_list`) before the name lookup and before
any connection. This applies to the Rust sender of `mds-fetch` (the CLI, the napi `send` and the
Python driver) and to the JS sender of `@mdscript/mds` ("Binding hosts" below). A sender whose
allow list is narrower than the grant of the step opens no connection for a refused origin. It
answers the request with the failure `origin-refused`, and the next step fails with
`mds::network_denied` (`allow-list`, `the sender refuses an origin that is not in its allow
list`). Tests: `the_allow_list_check_refuses_another_host_port_or_scheme` in `policy_tests.rs`,
`an_origin_refused_answer_is_denied_at_the_allow_list_layer` in
`crates/mds-core/tests/data_step.rs`,
`a_narrower_sender_refuses_the_origin_before_any_lookup_or_connection` in
`crates/mds-fetch/tests/plain.rs`, 'TP-110 (napi part): a sender narrower than the step opens no
connection, and the step fails at the allow list' in `crates/mds-napi/__test__/net.spec.mjs`, and
'TP-110 (fetch)' and 'TP-110 (node)' in `packages/mds/__test__/net-transport.spec.mjs`.

##### Response cache

**Scope.** The disk cache is off by default. Only native `mds build --cache` uses it to
read or store responses. Use `--allow-net` with `--cache`. `mds.json` has no cache key.
`mds watch`, `mds check`, `mds lint` and `mds fmt` do not read the cache or accept cache
flags. Python, napi, WASM and `@mdscript/mds` do not use this cache. The `cache` field has
no effect on response reuse on those surfaces or on a build without `--cache`.

**Rules.** An absent `cache` field, `off` or any zero duration such as `0s` disables reuse
and storage for the request. There is no default lifetime. A positive duration limits the
age of a hit. `forever` has no age limit. A request with a secret header and each redirect
hop have the rule `off`. In one round, entries with the same request ID use one request
and one response. The strictest rule applies: `off` wins, then the shortest positive
duration, then `forever`.

**Folders.** The per-user folder depends on the platform:

| Platform | Per-user folder |
|----------|-----------------|
| Linux and other Unix systems except macOS | `$XDG_CACHE_HOME/mds` if `XDG_CACHE_HOME` is set and not empty, or `$HOME/.cache/mds` otherwise |
| macOS | `$HOME/Library/Caches/mds` |
| Windows | `%LOCALAPPDATA%\mds` |

The selected environment variable must contain an absolute path with no forbidden path
character (§4.6). An unset, empty or invalid selected value gives `mds::io`, exit 2.
The cache does not use the current folder as a fallback. On Unix, if MDS creates the base,
it uses the default directory mode. Below that base, MDS creates only the `mds` folder
with mode `0700`, subject to the umask. On Unix, the per-user folder must belong to the
effective user. Its mode bits must give no permissions to the group or other users. If you
own the folder, set its mode to `0700`. If another user owns it, ask that user to remove it.
Keep any files you need before you remove the folder.

Use `--cache-dir <DIR>` to select a different entry folder. The path must be valid UTF-8
and have no forbidden path character (§4.6). Its last component must name a folder, not
`.` or `..`. The shared directory resolver checks its parent. The parent must exist and
must not be a symlink or the filesystem root. It anchors folder access.
The entry folder itself must not be a symlink. The user must be able to list and access its entries.
A cache build creates the folder if necessary, except under `--locked` (§7.12).
See `locked_cache_miss_does_not_create_cache_folders`.
The same Unix owner and mode checks apply to this folder. The key always stays at
`<per-user>/key`. It must be a regular file of 32 bytes, not a symbolic link. On Unix,
the key must belong to the effective user. Its mode bits must give no permissions to the
group or other users.

The mode checks for both cache folders and the key do not cover access that an inherited
access control list (ACL) gives. Restrict that access yourself. If a folder or the key does
not pass its checks, the build exits 2 (`mds::io`) before any connection. Windows has no
Unix mode checks. The files take the folder ACL, and the file operations use paths on
Windows (see §7.2 "Output writing").

**Hits.** The core checks the request policy first. The sender then checks its own origin
and method grants before a cache lookup. The reader uses the checked folder as its anchor
and checks the entry MAC before it decodes the entry. The stored request ID must match
the current ID. If the entry is absent, invalid, too large or stale, the lookup gives a
silent miss. A fetch time in the future is stale. A symbolic link or a non-regular file
at the entry name gives a read refusal (`mds::io`, exit 2), not a miss.

A hit counts toward the compile's response body total. It does not take a send slot from
the run limit or open a connection. It does not repeat the address or TLS checks of a send.
With `--offline`, these same policy and read checks apply. An admitted request with no
hit fails the round, even if its rule is `off` or it is an effect request. The build opens
no connection. The error is `mds::io`, exit 2:
`--offline: a request has no fresh cache entry, and the run sends nothing`.
`--refresh` skips entries from before this build run. The run can store new responses
and use them in later compiles of the same run.

**Stores.** At a successful compiler step (`Done`), the driver gives eligible responses
to the CLI. The CLI holds them in memory until the compile succeeds and the output meets its token budget (§7.8).
If the compile fails or panics, or the output exceeds its budget, the CLI discards those entries.
See `a_budget_breach_discards_only_the_failed_outputs_cache_entries` in `crates/mds-cli/tests/cli_tokens.rs`.
If a single-file build cannot resolve the output route before the cache decision,
it discards that file's held responses. A later output admission refusal does not undo a store.
A hit does not cause a write. The response must be a `2xx` answer for a request
with an active cache rule. The driver omits responses if any `Cache-Control` header has a
`no-store` directive, in any letter case or among other directives. It also omits a
response if its body or a retained header contains the exact value of a host secret.

The file stores the format tag and version, request ID, fetch time, status, response
headers that the envelope permits, body and MAC. It omits `Set-Cookie` and `Set-Cookie2`.
The entry has no separate fields for the expanded URL or the request headers. The request
ID can reveal details about the expanded URL, request header values and request body to a
reader. The entry name is the lowercase hex HMAC of the request ID. The private write rules
are in §7.2.

**Store limit.** At the first eligible store, the run measures the folder once. The
budget is 4,096 entries and 1 GiB of entry bytes. The scan counts regular files with
64 lowercase hex digits as names and adds their sizes. The budget is not a total disk
limit. It does not count temporary file bytes. A scan that reaches 4,160 names counts
as full.
A compile holds entries only up to the unused part of this budget. If the next entry
would exceed either limit, the compile stops its store attempts. The run charges each
successful write against the budget, even a replacement. If the refused entry would
still exceed either limit after the writes, the run stops all further stores. A full
cache gives one notice. A store failure gives one warning per run and does not fail the
build.
`--quiet` suppresses both. The cache does not evict entries. Stale entries stay on disk
until removal. Use `mds cache clear` (§7.11) to remove recognized entries and recover
space from temporary files that have the cache format prefix.

**Known limit.** Each run sets its budget from the folder totals at its first eligible store.
If *N* runs share one folder at the same time, they can exceed each cap by at most *N*
times the initial free budget.

Tests in `crates/mds-cli/tests/cli_cache.rs`: `default_cache_ignores_the_project_entry`,
`the_cache_needs_both_a_flag_and_a_positive_rule`,
`the_strictest_shared_rule_can_turn_a_hit_into_one_send`, `only_enabled_builds_read_the_cache`,
`offline_still_requires_the_cached_origin`, `offline_refuses_a_link_or_pipe_at_the_entry_name`,
`offline_misses_when_missing_or_stale_and_hits_when_fresh`,
`offline_refuses_uncached_get_and_single_file_post`,
`offline_refuses_a_directory_post_with_both_grants`,
`refresh_sends_once_and_both_files_get_the_new_response`,
`changed_entry_bytes_are_misses_at_the_real_entry_name`,
`a_later_success_does_not_store_a_failed_files_response`,
`only_eligible_successes_leave_cache_entries`,
`a_secret_header_request_does_not_store_but_a_plain_request_does`,
`response_body_and_header_secrets_block_storage`, `the_stored_file_contains_only_permitted_response_data`,
`no_store_in_a_list_of_directives_prevents_a_store`,
`the_active_user_base_refuses_absent_or_unsuitable_values`,
`cache_setup_refuses_unsuitable_keys_and_user_folders`,
`an_existing_project_folder_must_be_private`, `a_project_cache_uses_the_per_user_key_on_every_platform`,
`entry_and_byte_limits_each_prevent_the_next_store`, `more_names_than_the_store_walk_limit_count_as_full`
and `a_read_only_cache_warns_once_and_keeps_the_render`.
The driver checks are in `crates/mds-fetch/tests/cache_hook.rs`, which includes
`the_sender_refuses_a_cached_origin_before_lookup` and
`no_store_as_one_directive_in_any_case_prevents_a_store`.

#### Requests

The core expands the URL and the header values of an entry in one pass over the literal
template. The place of each reference comes from the template, never from a value. A value is
inserted once and never scanned again. A reference value becomes text by this table:

| Value | Text |
|-------|------|
| String | The string |
| `true`, `false` | `true`, `false` |
| An integer from -2^53 to 2^53 | Its decimal digits, with no exponent and no fraction |
| Another number, `null`, an array, an object | Fails with `mds::type_error` |

Then the text goes through the encoder of its place:

| Place | Rule |
|-------|------|
| URL path segment (before the first literal `?`) | Each byte outside `A-Z`, `a-z`, `0-9`, `-`, `.`, `_` and `~` becomes `%XX` (upper-case hex). Empty text, `.` and `..` fail with `mds::data` |
| URL query (after the first literal `?`) | The same byte rule, so `&`, `=`, `+` and `#` cannot add or cut a parameter |
| Header value | Bytes 0x20 to 0x7E only. Other text fails with `mds::data`. It is never encoded |

Tests: `scalars_become_text_only_as_strings_booleans_and_exact_integers`,
`each_placement_encoder_gives_the_exact_bytes_or_its_refusal` and
`placement_comes_from_the_literal_template_never_from_a_value` in
`crates/mds-core/src/data/encode_tests.rs`, and `each_value_source_gives_the_same_request_bytes_or_refusal`
in `step_tests.rs`.

**Request bodies.** Only a request of an effect method can have a body. The core builds the body
once, after the headers:

- A mapping body becomes one JSON value, with its keys in declaration order. A literal number, a
  boolean and `null` keep their JSON type. A literal number must be finite, and an integer in it
  has an absolute value of at most 2^53 (`mds::data`, field `body`). A key cannot contain `{{`,
  so a key is never a reference (`mds::data`, `` a body key cannot contain `{{` ``). A body nests
  at most 64 levels (`mds::data`).
- A string leaf that is exactly one reference takes the value with its JSON type: a string, a
  finite number, a boolean or `null`. An array, an object or a number that is not finite fails
  with `mds::type_error`, and the message names the field `body`. A leaf with other text becomes
  one JSON string: each reference in it becomes text by the value table above, with no
  percent-encoding, and `\{{` writes `{{`. The core writes a number in decimal digits with no
  exponent, for example `1e21` as `1000000000000000000000`.
- A string body is literal text with no reference (`mds::data`, `a string body cannot contain
  references`). `\{{` writes `{{`. MDS has no form encoding.
- The serializer writes the body once, with the 1 MiB cap of §4.1 "Request body limit".
- For a body with no declared `content-type` header, in any letter case, the core adds
  `content-type: application/json` for a mapping body or `content-type: text/plain;
  charset=utf-8` for a string body. A declared `content-type` stays the only one. The Rust
  sender adds no `content-type` of its own
  (`an_effect_request_with_no_body_sends_no_content_type` in `crates/mds-fetch/tests/plain.rs`).

Tests: `get_and_head_requests_cannot_have_a_body`, `a_mapping_body_keeps_its_tree_in_declaration_order`,
`a_body_key_cannot_contain_a_reference`, `a_body_number_must_be_finite_and_an_integer_at_most_2_to_the_53`
and `only_string_leaves_in_url_headers_and_body_produce_references` in `decl_tests.rs`;
`a_whole_leaf_reference_keeps_the_type_of_its_value`, `a_leaf_with_other_text_becomes_one_json_string`,
`an_array_or_object_at_a_body_leaf_fails_with_the_type_error` and
`literal_body_nodes_serialize_as_written` in `encode_tests.rs`;
`the_need_form_holds_the_body_of_a_request_with_a_body` in `crates/mds-core/src/data/wire_tests.rs`.
The Rust sender, the Node sender and the `fetch` sender send the same method, content type and
body bytes for each effect method (`each_effect_method_sends_its_method_and_its_body_once`
in `crates/mds-fetch/tests/plain.rs`, 'TP-134 (JS part): each effect method reaches the listener
with its body bytes, equal on the Node, fetch and native senders' in
`packages/mds/__test__/net-transport.spec.mjs`).

The strict URL parser then reads the expanded URL. A request carries the method, the URL, the
`accept` format, the headers in declaration order and the body. Every sender adds
`Accept: application/json, application/yaml, text/plain`. The Rust sender of `mds-fetch` (the CLI,
napi and Python) and the Node sender of `@mdscript/mds` also add `User-Agent: mds-fetch/<version>`.
The browser `fetch` sender sets no `User-Agent`: the browser sends its own, so a cross-origin GET
with no declared header needs no OPTIONS request first. The Rust sender and the Node sender also add
`Accept-Encoding: identity`. The `fetch` sender leaves that header to the platform ("Known limits"
below). The Node sender gets the `User-Agent` text from the WASM `netLimits`. See
`net_limits_are_the_core_constants` in `crates/mds-wasm/tests/web.rs`. For Rust sender headers, see
`a_request_sends_the_fixed_and_the_declared_headers` in `crates/mds-fetch/tests/plain.rs`.

JS sender tests in `packages/mds/__test__/net-transport.spec.mjs`:
- 'TP-91 (node): the listener gets the user agent mds-fetch and the version of the release'
- 'TP-91: fetch passes the five fixed options and an abort signal' checks that the sender sets no
  `User-Agent`. It uses a `fetch` double.
- The Node and `fetch` variants of 'a plain body renders and a redirect and invalid UTF-8 fail
  with their codes' check `Accept`. The Node variant also checks `Accept-Encoding`.

A request cannot set the headers `Host`, `Content-Length`, `Transfer-Encoding`, `Connection`,
`Keep-Alive`, `Proxy-Connection`, `TE`, `Trailer` and `Upgrade`, in any letter case and in any
value form. The sender writes the host from the URL, so a request reaches only the origin that
the allow list and the secret origins check. The core sets the request method; headers that
change it are refused: `X-HTTP-Method-Override`, `X-HTTP-Method` and `X-Method-Override`, in
the same way. A step compile fails with `mds::data`
(`a request cannot set this header`) before any request exists
(`a_request_cannot_set_a_sender_header` in `step_tests.rs`).

**Request identity.** Each request has a `RequestId`: the SHA-256 digest of a canonical text,
written as 64 lower-case hex digits. The text is a sequence of fields, each its byte length as
a u64 big-endian number and then its bytes: the version tag `mds-request-1`, the method, the
URL, the format (`json`, `yaml` or `text`), the header count, each header key in byte order, and
the body bytes. The body field is empty for a request with no body. A text header key is its
lower-case name, NUL, `t`, and then the name and the text
as netstrings. A secret header key has `s`, the name, the secret name, the prefix and the hex
HMAC-SHA-256 of the secret value under the `RunKey` of the run. Thus equal requests share one
ID, any change of a part changes it, and the ID never shows a secret value
(`the_id_is_the_digest_of_the_canonical_text`, `each_request_part_changes_the_id`,
`the_run_key_changes_only_secret_request_ids`, `the_body_bytes_are_part_of_the_id` and
`a_request_with_no_body_keeps_its_fixed_id` in `crates/mds-core/src/data/request_tests.rs`).

A request ID is not a redaction. The input to its SHA-256 digest includes the expanded URL,
each text header value and the body. Only a secret header value uses an HMAC under the run key.
A reader with the logged ID and the template can check a guessed low-entropy value against the
ID.

**Redirects.** The sender follows no redirect. A `301`, `302`, `303`, `307` or `308` answer
to an effect request is not a redirect: it binds with the envelope and fails without it, as a
status that is not 2xx, and the core derives no next request
(`an_effect_request_follows_no_redirect` in `step_tests.rs` and in
`crates/mds-fetch/tests/plain.rs`, 'TP-132 (JS part, …): a POST answered 302 is not followed,
and the step fails or binds the status' in `packages/mds/__test__/net-transport.spec.mjs`). For a
`GET` or `HEAD` request, such an answer goes back to the core, which checks the hop and derives
the next request:

- The answer has exactly one `location` header. It is an absolute URL or an absolute path, and
  the strict URL parser reads it. Else the request fails with `mds::network_denied`
  (`redirect-check` or `url-parser`).
- A chain has at most 5 hops (`mds::resource_limit`). A hop from `https` to `http` fails, and so
  does a hop to an origin that the allow list does not name (`redirect-check`).
- A hop to another origin drops every secret header and the headers `Authorization`,
  `Proxy-Authorization`, `Cookie` and `X-Api-Key`. A hop keeps the method.
- Each hop is a new request with its own identity, so the request cap counts it.

A `300` or `304` answer is not a redirect: it binds with the envelope and fails without it.

Tests: `redirect_hops_stay_on_the_allow_list_and_never_drop_to_http`,
`cross_origin_hops_drop_secret_and_credential_headers` in `policy_tests.rs`, and
`each_redirect_hop_passes_the_hop_checks`, `each_redirect_status_runs_the_hop_checks` and
`a_hop_to_another_origin_drops_the_secret_header` in `step_tests.rs`.

#### Errors of a request

A refused request fails with `mds::network_denied`, and a failed send with `mds::network`, both
exit 2. The message starts with the request location: the module, the entry, the URL as
declared and the origin, escaped. A refusal then names the check and its reason:

```text
network access denied for data entries: "main.mds", entry "u", URL "https://api.example/items/{{id}}", origin "https://api.example": allow-list: the origin is not in the allow list
```

The checks are `allow-list`, `import-opt-in`, `url-parser`, `redirect-check`,
`secret-binding`, `transport-address`, `response-check`, `method`, `repeated-build` and
`reference-origin`. Each check has its own fixed help. A `response-check` refusal ends with the
secret name, as ` (secret "NAME")`. A transport failure gives `network error in <request>:
<reason>`. The message never holds the expanded URL, a header value, a body byte, a secret
value or response text (`layer_names_are_distinct_kebab_case_words` in `policy_tests.rs`,
`a_response_value_in_a_failed_url_never_reaches_stderr` and
`a_request_body_value_never_reaches_stderr_or_stdout` in `crates/mds-cli/tests/cli_net.rs`,
`a_request_body_reaches_the_needed_request_list_only` and
`an_effect_method_refusal_has_the_fixed_help_of_its_check` in
`crates/mds-core/tests/net_sinks.rs`).

#### Step compiles

The Rust API sends requests through a host loop: `compile_step_native_fs`, `compile_step_virtual_fs`
and `compile_step_str`. Each takes the arguments of its compile function plus a `FetchContext`
(the `NetworkPolicy` and a per-run `RunKey`) and a `FetchState`. It returns `Step::Done` with the
`CompileResult`, or `Step::Need` with the requests that the compile needs:

- A host starts with an empty `FetchState::new()`. On `Step::Need` it sends each request once,
  adds each answer with `FetchState::with_response(id, response)` and calls the same function
  again with the new state. A chain of entries needs one round per level and one more
  (`a_two_level_chain_needs_one_round_per_level_and_one_more` in `step_tests.rs`).
- Each call is a fresh compile with a fresh budget. It derives every request again and runs every
  check again, so a narrower policy on a later call takes effect.
- An imported module and an `@extends` base are modules other than the entry module, so their URL
  entries need the import opt-in of the policy (`import-opt-in`), cannot use an effect method
  (`mds::network_denied`, "Network access" above, "Entry module") and cannot use a secret header
  (`mds::data`, `a secret header is allowed in the entry module only`)
  (`a_base_url_entry_reads_a_child_frontmatter_variable` and
  `an_extends_base_cannot_use_a_secret_header` in `crates/mds-core/src/data/step_tests.rs`).
  The secret header rule also applies to an entry that replay satisfies, in a step compile and in
  a plain compile (`a_replayed_secret_header_is_allowed_in_the_entry_module_only` in
  `step_tests.rs` and in `crates/mds-core/tests/data_resolve.rs`).
- The state holds responses only, keyed by `RequestId` (64 lower-case hex digits). A second
  response for one ID fails with `mds::invalid_options`
  (`the fetch state already holds a response for this request`). More than 64 responses fail
  with `mds::resource_limit`, and so does a body that takes the raw bodies of the state past
  200 MiB (§4.1 "Network limits"). `FetchState::body_bytes_left` gives the body bytes that the
  state can still take, so that a host can cap its reads. A host read past its share gives
  `MdsError::response_bodies_exceeded`, the error of the total. A response that the compile
  did not request fails with `mds::invalid_options` (§5).
- A host gives a failure as a fixed `TransportFailure` kind. `AddressRefused` fails with
  `mds::network_denied` (`transport-address`), `OriginRefused` with `mds::network_denied`
  (`allow-list`, "Network access" above), `MethodRefused` with `mds::network_denied`
  (`method`, `the sender refuses a method that its own grant does not allow`,
  `a_method_refused_answer_is_denied_at_the_method_layer` in
  `crates/mds-core/tests/data_step.rs`), and each other kind with `mds::network`. napi and
  Python give the same code, message and help for each kind ('AC-38: each failure kind of a
  planted state gives the code, the message and the help of the core' in
  `crates/mds-napi/__test__/net.spec.mjs`,
  `test_ac38_each_failure_kind_of_a_planted_state_gives_the_error_of_the_core` in
  `crates/mds-python/tests/test_net.py`). WASM and `@mdscript/mds` use the same core mapping
  by design, and 'TP-119 (JS part)' in `packages/mds/__test__/net.spec.mjs` checks two kinds
  there.
- `CompileResult.remote_inputs` lists each bound URL entry as its module, entry, URL as declared
  and origin, never the expanded URL. `dependencies` never lists a URL. The canonical JSON writes
  `remoteInputs` only when the list is not empty, with each field WIRE-escaped (§7.5).
- A message, a help, a warning, a `Debug` view and a result field show the URL as declared and
  the origin only. They never show the expanded path or query, a header value, a body byte, a
  secret value or response text. A data rule error of a response body names the entry, without
  the key path that a data file error names (§4.12 "Conversion"). `Debug` of a `Request` shows
  its ID, method, URL as declared, origin, header names and body length
  (`debug_output_of_a_request_shows_the_body_length_only` in `request_tests.rs`).

Tests: `crates/mds-core/tests/data_step.rs` and `crates/mds-core/tests/net_sinks.rs`.

#### JSON forms of the step API

The core is the one parser and serializer of three JSON forms: the fetch state, the step form and
the network option. napi, WASM, Python and `@mdscript/mds` read and write each form through the
core (`a_host_runs_the_compile_through_the_json_forms` in `crates/mds-core/tests/data_step.rs`).
Each refusal is `mds::invalid_options`. Its message names the field, and it never shows a value,
a request ID or the run key.

- **Fetch state.** `{"responses": {"<request ID>": <response>}}`. The start state is
  `{"responses": {}}`. A key is a request ID: 64 lower-case hex digits. An HTTP answer is
  `{"status": <n>, "headers": [["<name>", "<value>"], …], "body": "<base64>"}`: a status from
  100 to 599, the headers in received order, and the body as RFC 4648 base64 text with padding
  and zero pad bits. A header value has one character from U+0000 to U+00FF for each byte, so
  each byte of a header and of a body crosses intact. A request with no HTTP answer is
  `{"failed": "<kind>"}`, where the kind is `timeout`, `connect`, `tls`, `address-refused`,
  `origin-refused`, `method-refused`, `body-too-large`, `headers-too-large` or `protocol`. Each response goes
  through `FetchState::with_response`, so the response caps and the 200 MiB body total apply,
  and a body past the bytes left fails before it is decoded. Any other key or form fails, at
  any level, also an `options` field: for example `invalid options: the fetch state holds a key
  that is not a request ID` and `invalid options: the fetch state: unknown option key "options";
  recognised keys are: responses`. Tests: `the_state_form_round_trips_each_response_kind`,
  `the_state_form_refuses_a_bad_status_or_body`, `the_state_form_refuses_an_unknown_key_or_kind`,
  `the_state_form_refuses_each_other_shape`, `a_state_key_that_is_not_a_request_id_is_refused`
  and `the_state_parse_applies_the_state_caps` in `crates/mds-core/src/data/wire_tests.rs`;
  'TP-78 (napi part)' and 'TP-90 (napi part)' in `crates/mds-napi/__test__/net.spec.mjs`,
  `test_tp78_python_part_a_state_key_that_is_not_a_request_id_fails` and
  `test_tp90_python_part_a_state_with_an_unknown_field_or_failure_kind_fails` in
  `crates/mds-python/tests/test_net.py`, and `compile_step_refuses_a_state_key_that_is_not_a_request_id`
  and `compile_step_refuses_an_unknown_state_field_or_failure_kind` in `crates/mds-wasm/tests/web.rs`.
- **Step form.** `{"kind": "done", "result": <result>}`, where `result` is the canonical JSON of
  the compile result, or `{"kind": "need", "requests": [<request>, …], "bodyBytesLeft": <n>}`.
  A request is `{"id", "method", "url", "template", "origin", "headers"}`: the request ID, the
  method name (`GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE` or `OPTIONS`), the expanded URL,
  the URL as declared, the origin and the headers in declaration order. A request with a body
  also has `"body"`: the body bytes as base64 text. A request with no body has no `body` key.
  A text header is `{"name", "value"}`. A secret header is `{"name", "secret", "prefix"}`:
  the secret name and the literal prefix, never the value. `template` and `origin` are
  wire-escaped (§7.5). `bodyBytesLeft` is the body bytes that the state can still take. A need
  holds effect requests only when it holds no other request. The request list is for the sender
  only: the expanded URL, the header values and the body reach no other sink. Tests:
  `the_need_form_holds_the_request_fields_and_the_secret_descriptor_only`,
  `the_need_form_holds_the_body_of_a_request_with_a_body` and
  `the_need_form_gives_the_body_bytes_left_of_its_state` in `wire_tests.rs`, and
  `the_need_form_holds_the_expanded_url_in_its_url_field_only` and
  `a_request_body_reaches_the_needed_request_list_only` in `crates/mds-core/tests/net_sinks.rs`.
- **Network option.** In the JS spelling (napi, WASM and `@mdscript/mds`):
  `{"allow": ["api.example"], "allowImports": false, "secrets": {"TOKEN": {"value": "…",
  "origin": "api.example"}}, "runKey": "<64 lower-case hex digits>", "allowMethods": ["POST"],
  "repeatedBuild": false, "allowRepeatedMethods": false, "strictOrigins": false}`. The Python
  spelling is `allow`, `allow_imports`, `secrets`, `run_key`, `allow_methods` and
  `strict_origins`. `allow` is required and holds 1 to 64 allow
  items ("Network access" above). `allowImports` is the import opt-in, false when absent.
  `secrets` holds at most 16 host secrets, and the `origin` of a secret is the allow item of its
  one `https` origin. `allowMethods` is the method grant: an array of 0 to 5 effect method
  names, in upper case. `repeatedBuild` is the repeated-build mark, `allowRepeatedMethods` its
  separate grant and `strictOrigins` the strict origin option ("Network access" above). Each of
  the three is a boolean, false when absent. Python has no repeated build, so it refuses
  `repeated_build` and `allow_repeated_methods` as unknown keys. A step function requires the
  run key. A loop driver makes its own run key,
  so it refuses `runKey` as an unknown key. A message names the field path, such as
  `network.allow[2]` or `network.secrets.NAME.origin`, never a secret value, an allow item or the
  run key: for example `invalid options: network needs the key "runKey"`,
  `invalid options: network.runKey must be 64 lower-case hex digits`,
  `invalid options: network.allowMethods[1]: expected POST, PUT, PATCH, DELETE or OPTIONS`,
  `invalid options: network.allowMethods: GET and HEAD need no method grant` and
  `invalid options: network: unknown option key "x"; recognised keys are: allow, allowImports,
  secrets, runKey, allowMethods, repeatedBuild, allowRepeatedMethods, strictOrigins`. Tests:
  `the_network_option_builds_the_grant_that_it_states`,
  `the_network_option_names_an_unknown_key_in_the_spelling_of_its_surface`,
  `each_network_option_error_names_its_field_path_and_no_value`,
  `the_network_option_builds_the_method_grant_and_the_repeated_build_mark` and
  `each_method_option_error_names_its_field_path_and_no_value` in `wire_tests.rs`, and
  'TP-131 (napi part): a method grant of six items, with GET, with a repeated name or an unknown
  name fails on each export' in `crates/mds-napi/__test__/net.spec.mjs`,
  `test_tp131_python_part_the_method_grant_list_rules_and_no_repeated_build_key` in
  `crates/mds-python/tests/test_net.py` and 'U-OV-38: the network manifests hold the effect keys
  in core order, and a bad method grant throws at once on both backends (TP-131)' in
  `packages/mds/__test__/options-validation.spec.mjs`.

The shared encoder vectors give the same request bytes or the same refusal code on each surface
(`each_shared_vector_gives_its_request_bytes_or_its_code` in `data_step.rs`, 'TP-75 (napi row)'
in `crates/mds-napi/__test__/net.spec.mjs`,
`test_tp75_python_row_each_shared_vector_gives_its_request_bytes_or_its_code` in `test_net.py`,
`compile_step_gives_each_shared_vector_its_request_bytes_or_its_code` in `web.rs`). Their body
rows give the same body bytes in the Rust core, napi and Python
(`each_shared_body_vector_gives_its_body_bytes` in `data_step.rs`, 'TP-75 (napi body row)' in
`crates/mds-napi/__test__/net.spec.mjs`,
`test_tp75_python_body_row_each_shared_vector_with_a_body_row_gives_its_body_bytes` in
`test_net.py`).

#### Binding hosts

The `network` option opens the network on napi, WASM, Python, `@mdscript/mds` and the bundler
plugins. It is the whole grant of a binding: a binding reads no `mds.json` network section and
has no TLS root option ("Known limits" below). With no option (absent, `undefined` or `null`, or
Python `None`), nothing is sent ("Replay and network access" above). A smaller `allow` list or
`allowImports: false` narrows the grant on each surface ('TP-99 (JS part)' and 'TP-121 (JS part)'
in `packages/mds/__test__/net.spec.mjs`, 'TP-99 (napi part)' and 'TP-121 (napi part)' in
`crates/mds-napi/__test__/net.spec.mjs`,
`test_tp99_python_part_a_narrower_grant_refuses_and_an_unknown_network_key_fails` and
`test_tp121_python_part_an_http_entry_of_an_imported_module_needs_allow_imports` in
`test_net.py`, and 'TP-99 (bundler part, …)' in `packages/bundler-utils/__test__/net.spec.mjs`).

| Surface | Loop driver: the binding sends | Step API: the host sends |
|---------|--------------------------------|--------------------------|
| `@mdscript/mds`, Node and browser entries | `compileAsync(source, { network, session? })`; on Node also `compileFile(path, { network, session? })`; `createNetSession()` | `compileStep(source, { network: { …, runKey } }, state?)` |
| napi (`@mdscript/mds-napi`) | none | `compileStep`, `compileFileStep`, `send`, `checkNetwork`, `netLimits` |
| WASM (`@mdscript/mds-wasm`) | none | `compileStep`, `checkNetwork`, `netLimits` |
| Python (`markdown-script`) | `compile`, `compile_file` and `compile_virtual` with `network=` | `compile_step(source, *, network=…, state=…)` |
| Bundler plugins | the `network` plugin option, given to `compileFile` | none |

- **Other calls.** On napi, WASM and `@mdscript/mds`, `compile`, `check`, `lint` and their file
  and virtual forms other than `compileFile` refuse `network` as an unknown option key
  (`mds::invalid_options`). In Python, the check, lint and scan functions refuse the `network`
  keyword. In such a call, a URL entry with no replay value fails with `mds::network_denied`.
  Tests: 'TP-130: compileFile, compileAsync and compileStep throw a bad network option at once,
  and the other methods refuse the key' in `packages/mds/__test__/net.spec.mjs`, 'TP-122 (napi
  part): the known-key lists hold network and its keys in one order' in
  `crates/mds-napi/__test__/net.spec.mjs`, `without_a_network_option_no_export_asks_for_a_request`
  in `web.rs` and `test_tp122_check_lint_and_scan_refuse_the_network_keyword` in
  `crates/mds-python/tests/test_contract.py`.
- **Option errors.** `compileFile`, `compileAsync` and `compileStep` of `@mdscript/mds` throw a
  bad network option synchronously, before the Promise exists and before any read or send
  ('TP-130'). The napi `compileFileStep` and the Python `compile_file` refuse a bad option before
  they read the file ('AC-42: compileFileStep refuses a bad network option before it reads the
  file' in `crates/mds-napi/__test__/net.spec.mjs`,
  `test_ac42_compile_file_refuses_a_bad_network_option_before_it_reads_the_file` in
  `test_net.py`).
- **Start and resume.** A step function takes the compile options, the network option with its
  run key, and the fetch state. `@mdscript/mds` and Python use the start state when no state is
  given. The napi and WASM exports have no default state: give `{ responses: {} }` at the start.
  Each call is a fresh compile, as
  in "Step compiles" above: it derives every request again and runs every check again. A start
  and resume run gives the same request IDs, request lists and output as the loop driver
  ('TP-116 (JS part)' in `packages/mds/__test__/net.spec.mjs`, 'TP-116 (napi part)' in
  `crates/mds-napi/__test__/net.spec.mjs`,
  `test_tp116_python_part_start_and_resume_give_equal_requests_and_the_driver_output` in
  `test_net.py`, and in the Rust core
  `a_two_level_template_gives_equal_requests_and_output_through_start_and_resume` in
  `crates/mds-core/tests/data_step.rs`).
- **Run key.** The step functions take the run key in the network option: `network.runKey` on
  napi, WASM and `@mdscript/mds` (64 lower-case hex digits), and `run_key` in Python. The ID of
  a request with a secret header depends on the run key ("Request identity" above).
  The loop drivers make a new random run key for each call and use it for every step of that
  call. For `compileAsync`, see 'TP-89 (JS part, …)' in `packages/mds/__test__/net.spec.mjs`.
  For `compileFile`, see 'native: compileFile keeps one fresh key per call' and
  'wasm: compileFile keeps one fresh key per call' in the same file.
  Python uses the shared Rust driver for each call with `network=`.
  The test `fresh_runs_change_only_the_secret_request_id` in `crates/mds-fetch/tests/drive.rs`
  checks the driver's key scope, not the Python API.
  The CLI uses one key per `mds build` run. See `two_cli_runs_get_distinct_secret_request_ids`
  in `crates/mds-cli/src/build/net.rs`.

  If you call a step function, keep the same run key for each step of one compile.
  A new key changes the ID of each request with a secret header. The core refuses a response
  under the old ID with `mds::invalid_options`. See
  `a_response_that_the_compile_did_not_request_fails` in `step_tests.rs`. The run key is
  sensitive. The bindings put it
  in no log, no message, no help, no warning, no result, no envelope, no request list, no JSON
  form and no `toJSON`, `inspect` or `repr` output. A caller must also keep it out of each such
  place. Tests: `the_run_key_reaches_no_sink` in `net_sinks.rs`,
  `compile_step_shows_no_run_key_and_no_secret_value` in `web.rs`, 'TP-89 (napi part) and the
  run key' and 'the run key is absent from the message of a bad run key and of a refused option'
  in `crates/mds-napi/__test__/net.spec.mjs`,
  `test_the_run_key_is_absent_from_the_message_of_a_bad_run_key_and_of_a_refused_option` and
  `test_tp89_python_part_no_request_result_or_error_shows_a_secret_value_or_the_run_key` in
  `test_net.py`, and 'TP-89 (JS part, native)' and 'TP-89 (JS part, wasm)' in
  `packages/mds/__test__/net.spec.mjs`. The JS tests also show that each JS loop call makes one
  new key.
- **Network sessions.** `createNetSession()` of `@mdscript/mds` (Node and browser entries)
  makes a network session. Give it as the `session` option of `compileAsync` and `compileFile`.
  A compile with a session has the repeated-build mark, whatever `repeatedBuild` holds. The
  compiles of one session share one run key and one record of their effect requests ("Network
  access" above, "Session record"). Two compiles of one session at the same time send an
  unchanged effect request once. A session shows no field and no run key: its JSON is `{}`. A
  value that is not a session fails with `mds::invalid_options` at once, and a session with no
  `network` fails the same way. A session of the Node entry also serves the browser entry.
  `compileStep` has no `session` option. Tests in `packages/mds/__test__/net-session.spec.mjs`:
  'TP-103 (JS part): a session compile refuses an effect method with no separate grant, and a
  user value can not clear the mark', 'TP-136 (JS part): two compiles of one session at the same
  time send one POST, on each surface', 'a session shows no field and no run key, and keeps one
  run key for every step of every compile', 'a session of the Node entry serves the browser
  entry, and a value that is not a session is refused at once' and 'a session with no network
  option is refused at once on each entry; control: the same session with a network option
  compiles'.
- **Bundler build modes.** Each plugin instance and each loader instance reads the build mode
  of its bundler. Only a proven one-time build is a one-time build: a Vite build (`command:
  'build'`) with no `build.watch`, a Rollup build whose `this.meta.watchMode` is `false`, and a
  webpack or rspack build whose compiler and root compiler both have `watchMode: false`. Each
  other build is a repeated build: a dev server, a serve, a watch, and a build with no mode
  signal. In a repeated build with `network`, the instance makes one network session at its
  first transform and gives it to each compile, so an effect method needs
  `allowRepeatedMethods`, and the instance sends an unchanged effect request once. The plugin
  gives `network` to `compileFile` as given. Tests: 'TP-103 (vite part): a Vite dev server
  refuses a POST on each of three changes and opens no connection; control: a one-time Vite
  build sends one POST', 'TP-136 (plugin part): with the separate grant, a Vite dev server sends
  one POST over three changes; control: a new dev server sends again' and 'TP-137: Rollup in
  watch mode and each loader in a watch or with no compiler refuse a POST and open no
  connection; control: a one-time build of each sends one POST' in
  `packages/bundler-utils/__test__/net.spec.mjs`, and the build mode tests in
  `packages/vite-plugin/__test__/plugin.spec.mjs`, `packages/rollup-plugin/__test__/watch.spec.mjs`
  and `packages/bundler-utils/__test__/loader.spec.mjs`.
- **Step hosts.** The step functions of napi, WASM and `@mdscript/mds` take `repeatedBuild` and
  `allowRepeatedMethods` in the network option. The core can not detect a repeated loop: a host
  that runs its own repeated loop sets `repeatedBuild` itself and keeps its own record. The napi
  `send` keeps no record. Python has no repeated-build key, so its loop driver never uses a
  record.
- **Request objects.** A JS request (the napi `NetRequest`, and each request of the WASM backend
  of `@mdscript/mds`) gives the fields `id`, `method`, `template` and `origin`. `url` (the
  expanded URL), `headers` and `body` are not enumerable. `body` is the body bytes, or `null` for
  a request with no body: a `Buffer` on napi, and a new `Uint8Array` copy for each read on the
  WASM backend of `@mdscript/mds`. In Python, `Request.body` is `bytes` or `None`. `toJSON()`
  gives the template form
  `{ id, method, template, origin }`. In `@mdscript/mds`, `util.inspect` gives the same form; on
  the raw napi addon, a default `util.inspect` shows no field, because each getter is on the
  prototype. JS code can not construct a `NetRequest`.
  The raw `compileStep` export of `@mdscript/mds-wasm` gives the plain step form, and
  `@mdscript/mds` makes each request object from it. In Python, `Step`, `Request` and
  `RequestHeader` are frozen and Python code can not make them. `repr` of a `Request` shows the
  template form only, and `repr` of a text `RequestHeader` shows no value. No request object
  holds a secret value. Tests: 'TP-114: the request getters give the need form of the core, and
  the request shows its template form only' and 'AC-33: the URL and the headers of a request are
  not enumerable, and JS can not make a request' in `crates/mds-napi/__test__/net.spec.mjs`,
  'TP-89 (JS part, …)' in `packages/mds/__test__/net.spec.mjs`, and
  `test_need_step_gives_the_need_form_of_the_core_and_its_repr_shows_the_template_form` and
  `test_the_step_classes_are_frozen_and_python_can_not_make_a_request` in `test_net.py`. A body
  is absent from the JSON, `inspect`, `repr` and error texts, and only the `body` field holds
  it ('TP-142 (napi part): the body marker is absent from the JSON, inspect and error texts, and
  the body getter holds it' in `crates/mds-napi/__test__/net.spec.mjs`, 'TP-142 (JS part): a body
  marker is absent from the JSON, inspect and error texts of both backends; control: the body
  getter holds it' in `packages/mds/__test__/net.spec.mjs`,
  `test_tp142_python_part_the_body_marker_is_absent_from_each_repr_and_error_and_the_body_holds_it`
  in `test_net.py`).
- **Errors.** `mds::network` and `mds::network_denied` reach napi, WASM, Python and
  `@mdscript/mds` with the code, message and help of the core. A message shows the URL as
  declared and the origin only ('TP-119 (JS part)' and 'TP-96 (JS part)' in
  `packages/mds/__test__/net.spec.mjs`, 'TP-119 (napi part)' and 'TP-96 (napi part)' in
  `crates/mds-napi/__test__/net.spec.mjs`,
  `test_tp119_python_part_an_unlisted_host_and_a_silent_listener_give_the_core_errors` and
  `test_tp96_python_part_a_response_value_in_a_next_url_that_gets_404_is_absent_from_the_error`
  in `test_net.py`, and 'TP-96 (bundler part, …)' in `packages/bundler-utils/__test__/net.spec.mjs`).
  `remoteInputs` lists each bound URL entry in template form ('TP-118: compileFile with the
  network option runs the loop on both backends and lists remoteInputs in template form'). The
  bundler `metadata` and `dependencies` hold no URL and no secret name ('TP-120 (native)' and
  'TP-120 (wasm)' in `packages/bundler-utils/__test__/net.spec.mjs`).

**napi `send`.** `send(requests, network, state, deadlineMs)` sends one round of a need step
with the Rust sender and gives a Promise of the new fetch state. It takes at most 64
`NetRequest` objects from a need step (`requests must be an array of the requests of a need step`,
`one send takes at most 64 requests`). If an argument is invalid, `send` throws before it
creates a Promise or opens a connection. `deadlineMs` is from 0 to 30,000. Each request can read
at most its share of the body bytes left. See §4.1 "Network limits".

`network` is the sender option: the network option with no `runKey`. The sender option narrows
the allow list and the method grant. A request carries no mark that names it as a request from
an import. Narrow `allowImports` at the compile step, not at `send`. See 'send does not repeat
the compile step import check' in `crates/mds-napi/__test__/net.spec.mjs`. A sender option whose
method grant does not hold the method of a request answers it with `method-refused` and opens no
connection, and the next step fails at `method` ('TP-133 (napi part): a sender with no POST
grant gets method-refused with zero connections, and the step fails at method' in the same
file).

The addon uses its own pool, not the libuv pool. The pool runs at most 8 rounds at once per
process, with up to 8 requests in flight per round. This gives up to 8 pool workers, 64 send
threads and 64 connections. Up to 256 more rounds can wait. These limits do not cap all process
threads or name lookup threads. A round past the queue cap sends nothing and rejects with
`mds::resource_limit` (`resource limit exceeded: the native sender queues at most 256 rounds`).
If a round waits past its deadline, each request gets `timeout` and opens no connection.

Pool tests in `crates/mds-napi/src/pool.rs`:
- `a_full_queue_refuses_a_round_that_then_never_runs`
- `at_most_the_worker_count_of_rounds_run_at_once`
- `a_round_past_its_deadline_starts_expired`

Addon tests in `crates/mds-napi/__test__/net.spec.mjs`:
- 'eight rounds hold 64 connections and the ninth waits'
- 'TP-117 (napi part): with eight sends held, a ninth makes no connection until one ends'
- 'TP-93 (napi part): a timer fires while a slow listener holds a send'
- 'send refuses each argument that is not from a step, and sends nothing'
- 'a send past its deadline opens no connection, and a state rule of the core rejects its Promise'

**Python driver.** With `network=`, `compile`, `compile_file` and `compile_virtual` run the round
driver of `mds-fetch` with the Rust sender and release the GIL for the whole request loop
(`test_tp94_python_part_another_python_thread_runs_while_the_compile_waits` in `test_net.py`). The
driver has no deadline option: the request timeout and the compile deadline of §4.1 apply.
`compile_step` gives a `Step`: `kind`, `result` for a done step, and `requests` and
`body_bytes_left` for a need step. A `compile_step` host sends each request itself.

**`@mdscript/mds` driver.** `compileAsync` and `compileFile` with `network` run one round driver
on both backends. At most 65 rounds run. The first send starts one 30 s deadline for the compile's
network work. A need step with no requests fails with `mds::internal` before the driver calls the
sender. The driver reads its limits from `netLimits()` of the backend. It sends each round in
sets of up to 8 requests, with the body share of §4.1 "Network limits".

Tests in `packages/mds/__test__/net-transport.spec.mjs`:
- 'TP-123: drive stops at the round cap'
- 'TP-123: empty need never calls round'
- 'TP-123: the first send starts one deadline'
- 'TP-123: the driver limits equal the core constants, and a body past a share below the cap fails
  with the body total'
- 'TP-123: a group of parallel sends shares the body bytes left, and each group goes in request order'

The native backend sends each round with the napi `send`. The WASM backend sends with the JS
sender below. `compileAsync` keeps the event loop free while it waits. See 'TP-93 (JS part): a
sync compile of an HTTP entry fails network_denied with no connection, and a timer runs while
compileAsync waits' in `packages/mds/__test__/net.spec.mjs`.

**JS sender.** The JS sender of the WASM backend keeps no network rule of its own, by design.
Before a send, it asks the core (the WASM `checkNetwork`) about the method of the request: a
refused method answers `method-refused`, with no lookup and no connection ('TP-133 (JS part,
…): a sender grant with no POST gets method-refused with no lookup or connection, and the step
fails at method' in `packages/mds/__test__/net-transport.spec.mjs`). It also asks about the
origin of the request and about the origin of each secret of the request. A refusal answers
the request with `origin-refused` and opens no connection ('AC-35: the sender fills a secret header for the origin
of its secret only, and a missing or other secret sends nothing' in
`packages/mds/__test__/net-transport.spec.mjs` for a secret, and 'TP-110 (fetch)' and
'TP-110 (node)' in the same file for the origin of the request). A URL
that the WHATWG parser of the platform does not read as the origin of the request answers
`protocol` ('AC-35: a request whose URL does not parse to its origin is not sent' in the same
file). Each platform error becomes a failure kind, never text. The sender
has two transports:

- **Browser entry: `fetch`.** Each request has the fixed options `credentials: 'omit'`,
  `cache: 'no-store'`, `referrerPolicy: 'no-referrer'`, `mode: 'cors'` and `redirect: 'error'`,
  and an `AbortSignal` timeout. The sender counts the body bytes and stops when the count
  passes the cap. If the answer is opaque, the sender returns `protocol` and reads no body.
  Tests in `packages/mds/__test__/net-transport.spec.mjs`: 'TP-91 (fetch): an opaque answer
  fails with protocol and its body is not read' and 'TP-123 (fetch)'. The test 'TP-91: fetch
  passes the five fixed options and an abort signal' uses a `fetch` double. It confirms the
  options that the sender passes, not browser behavior.
- **Node entry with the WASM backend: `node:https`**, or `node:http` for an `http://host:port`
  item. Each request gets a new agent with `keepAlive: false`. The sender uses no environment
  proxy. It uses the Node bundled root certificates, TLS 1.2 or later, and the core response
  header cap. The sender looks up a name once per request. It checks each address with the core
  and connects to the first address only. For an IP host, the core checks the address with no
  lookup. The sender gives a 3xx response to the core, which checks the hop.

  Tests in `packages/mds/__test__/net-transport.spec.mjs`:
  - 'TP-91: node rejects a TLS version below 1.2' and
    'TP-91: node maps header overflow to headers-too-large' use local connections.
  - 'TP-91: the per-request agent options disable keepAlive' checks the options builder, not
    connection reuse on the wire.
  - TP-92, TP-125 and TP-124 check address refusal, lookup and redirect behavior, and proxy bypass,
    respectively.

Both JS senders have these tests in `packages/mds/__test__/net-transport.spec.mjs`:
- 'TP-91 (node): a partial body times out' and 'TP-91 (fetch): a partial body times out'
- 'TP-91 (node): a reset partial body gives connect' and
  'TP-91 (fetch): a reset partial body gives connect'
- 'TP-91 (node): HEAD sends the declared method and reads no body' and
  'TP-91 (fetch): HEAD sends the declared method and reads no body'

#### Status envelope

The value of a URL entry is the converted response body. A status that is not 2xx fails with
`mds::network` (`the server answered with HTTP status <n>`). A request map with `envelope: true`
binds `{status, headers, body}` for any final status from 200 to 599:

- `status` is the number. `body` is the converted body, and `null` for a `HEAD` request.
- A header name becomes lower case, and each `-` becomes `_`, so `{{a.headers.x_rate_limit}}`
  reads `X-Rate-Limit`. A name that is then not an identifier is dropped. `set-cookie` and
  `set-cookie2` are dropped.
- A repeated header joins its values with `, `, in received order. Two different names that give
  the same key fail with `mds::data` (`two response header names give the same envelope key`).
- A header value follows the character rule of data strings below. A value that breaks it fails
  with `mds::data`. The message names the field `headers`, never a header name or value.
- For a `GET` or `HEAD` request, a redirect is followed as without the envelope, and the
  envelope holds the final answer. An effect request follows no redirect, so its envelope can
  hold a 3xx status ("Requests", "Redirects" above).
- One response can bind a body entry and an envelope entry of the same request.

Tests: `envelope_tests.rs` in `crates/mds-core/src/data/`, and
`a_status_that_is_not_2xx_binds_only_with_the_envelope`,
`the_envelope_binds_a_status_from_200_to_599_only`, `a_head_envelope_has_a_null_body` and
`one_response_binds_a_body_entry_and_an_envelope_entry` in `crates/mds-core/src/data/step_tests.rs`.
The test 'compileAsync renders the HEAD envelope on all three surfaces' covers the native
backend and the WASM backend with each JS sender. The test runs on Node in
`packages/mds/__test__/net.spec.mjs`.

#### Conversion

The extension of the resolved file selects the parser.

- `.json`: the strict JSON parser `serde_json`. It accepts JSON syntax only. A YAML comment in a
  `.json` file is a syntax error. A key can be longer than 1,024 characters. Escaped surrogate
  pairs decode to one character. `-0` keeps its sign. `1e400` fails with `mds::data`, because it is
  not a finite number.
  Tests: `syntax_errors_name_the_data_file_and_entry_without_source_text` in
  `crates/mds-core/tests/data_convert.rs`; `json_key_past_1024_characters_preserves_the_value`,
  `json_surrogate_pair_preserves_the_value`, `json_minus_zero_preserves_the_sign` and
  `both_parsers_refuse_a_json_exponent_out_of_range` in `crates/mds-core/src/data/corpus_tests.rs`.
- `.yaml` and `.yml`: the bounded YAML parser of frontmatter (§4.1), with the same flow-nesting and
  alias bounds. It accepts YAML syntax, tags included. A tag does not change the value:
  `!local 42` is the number 42 (`one_document_only_and_yaml_tags_are_accepted` in
  `crates/mds-core/src/data/convert_tests.rs`, `data_uses_bounded_format_parsers` in `data_convert.rs`).

Then one conversion applies the data rules to both formats:

- The file is UTF-8. MDS removes one leading BOM (U+FEFF). A second BOM fails
  (`utf8_and_one_leading_bom_apply_to_every_format`).
- A file holds one value. A second YAML document fails (`one_document_only_and_yaml_tags_are_accepted`).
- A duplicate key fails, also after JSON escapes decode (`duplicate JSON object key`,
  `data_json_refuses_duplicate_decoded_keys` in `corpus_tests.rs`).
- Numbers past ±2^53 are refused, of any type: an integer or a float below -2^53 or above 2^53 fails
  with `number exceeds the allowed range of -2^53 to 2^53`. -2^53 and 2^53 pass. MDS checks the
  value before it rounds it
  (`data_numbers_refuse_integers_past_the_limit_before_rounding`, `data_numbers_refuse_finite_floats_past_the_limit`,
  `data_numbers_refuse_integers_outside_the_64_bit_range` and
  `data_numbers_refuse_integers_that_parse_as_floats_in_both_formats` in `convert_tests.rs`).
  Frontmatter keeps its own number rule: `9007199254740993` in frontmatter becomes
  `9007199254740992` (`frontmatter_keeps_its_number_policy` in `data_convert.rs`,
  `frontmatter_numbers_past_the_data_limit_keep_their_values` in `convert_tests.rs`).
- A number that is not finite fails: JSON `1e400`, YAML `.inf`, `-.inf` and `.nan`
  (`non_finite_yaml_numbers_fail`).
- A CRLF in a string value becomes LF. A lone CR fails, and so does a CR in a key
  (`only_crlf_in_values_normalizes_to_lf`, `converts_crlf_only_in_string_values` in `data_convert.rs`).
- A key or a string value that contains a character of the diagnostic escape class of §7.5 after
  decode fails. The class is a C0 control other than TAB and LF, DEL, a C1 control, U+061C,
  U+200E, U+200F, U+2028, U+2029, U+202A to U+202E, U+2066 to U+2069 and U+FEFF. The tests use
  U+001B, U+202E and U+2028. The message names the entry and the escaped key path (`forbidden character in a data string or key`,
  `class_checks_use_decoded_keys_and_values`, `decoded_keys_and_values_refuse_disallowed_characters`
  in `data_convert.rs`).
- A value nested deeper than 64 levels fails
  (`data_value_depth_accepts_the_cap_and_refuses_one_more_level`).

These rules apply to the text of a data file only. A runtime value keeps the rules of runtime
variables. The rules do not remove zero-width or tag characters. They make no claim about the
meaning of the text in a prompt.

#### Errors

A data file that does not parse fails with `mds::yaml`, for JSON too. The message names the file
below the project root and the entry, escaped. It shows no source text and has no span:

```text
YAML parse error: data file "settings.json", entry "settings": invalid JSON data
```

A YAML file gives `invalid YAML data` in the same form
(`syntax_errors_name_the_data_file_and_entry_without_source_text` in `data_convert.rs`,
`syntax_diagnostic_wire_escapes_the_file_and_entry_labels` in `convert_tests.rs`).

A value that breaks a data rule, and an invalid declaration, fail with `mds::data`. The message is
`data error in "<module>", entry "<entry>", field "<field>": <reason>`, without the parts that do
not apply (`diagnostics_escape_names_and_fields_but_do_not_show_values` in `decl_tests.rs`). The
YAML parser also reports a duplicate key, a raw control character, a second document and its
recursion limits. MDS reports these as `mds::data` with the reason `invalid YAML data`
(`decoded_keys_and_values_refuse_disallowed_characters`). The limits in §4.1 "Local data limits"
fail with `mds::resource_limit`.

#### Reads and the per-compile memo

MDS reads, parses and converts each canonical data file once per compile. All entries that name
the same file, through any module or alias, share the one value. A second use charges no data bytes
again (`one_canonical_file_is_read_once_across_three_modules` in
`crates/mds-core/src/resolver/module_scope.rs`,
`canonical_memo_does_not_charge_data_bytes_again_for_an_alias_or_another_module` in `data_resolve.rs`).
The native backend opens the file without a wait on a named pipe. It checks that the open file is
the regular file that resolution found before it reads the first byte
(`data_open_refuses_a_pipe_after_the_pre_open_type_check` in `crates/mds-core/src/fs.rs`,
`native_data_refuses_final_links_and_directory_links_outside_the_root` in
`crates/mds-core/tests/data_paths.rs`). A native file that does not exist fails with
`mds::file_not_found`. A key that is not in a virtual module map fails with `mds::module_not_found`:
`data file '<key>' is not in the virtual module map`, with the help
``add the data file to `options.modules` or use the native backend``
(`native_and_virtual_data_misses_name_the_file` in `data_paths.rs`). A `FileSystem` backend that
does not implement `read_data` refuses every data read with `mds::io`:
`this file system does not read data files`. It never reads a data file as a module
(`backend_without_data_support_never_falls_back_to_module_read` in `data_paths.rs`).

#### The `@message` role

A `@message` role must not depend on a data entry or a page value. A role that does fails with `mds::data`:

```text
data error in "main.mds": @message role must not depend on a data entry
```

The help is `write a literal role, or select a literal role with @if`. The message names the file
that contains the role, which is the base file for a role in an `@extends` base. The rule is
conservative. It applies in a scope with data entries, a page alias, or a function, namespace or prompt that can return data.
In such a scope, these roles count as data:

- a page member or a variable or field of a data entry, also when a runtime value replays the entry;
- a loop variable over a data value, as an item, a key or a value;
- a built-in call with an argument that counts as data;
- any call of a `@define` function or an imported function, and any qualified call such as
  `{{roles.make()}}`, whatever the function returns;
- the `prompt` of a module that declares data, from `@import { prompt } from "…"`.

A literal role passes. Tests in
`crates/mds-core/tests/data_role.rs`: `a_data_field_cannot_supply_a_role`,
`a_replayed_entry_keeps_its_provenance`, `an_array_item_keeps_the_iterables_provenance`,
`a_builtin_call_keeps_argument_provenance`, `a_function_from_a_module_with_data_cannot_supply_a_role`,
`an_imported_prompt_from_a_module_with_data_cannot_supply_a_role` and
`an_extends_base_function_over_data_cannot_supply_a_role`.

#### Dependencies and import records

`CompileResult.dependencies` lists imported modules first, in depth-first resolution order.
Then it lists local data files in first-read order, followed by pages and read `index.md` files in first-read order.
Each file occurs once, in the first group that contains it. The entry, runtime replays, URL entries and absent probes add nothing.
A virtual compile lists resolved keys. A native compile lists absolute paths.
See `dependencies_list_modules_then_data_then_page_reads_once` in `crates/mds-core/tests/pages.rs`.

`CompileResult.pages` lists each page once, in first-read order. The `id` comes from the first use.
Rust records have `path`, `id`, `page_type` and `status`. The JSON field for `page_type` is `type`.
Record `path` uses the `dependencies` form, not the page member's project-relative path.
See §7.5 for the JSON field rules.
An index probe has no page record. Canonical JSON omits `pages` if it is empty.
Python's `CompileResult.pages` getter returns an empty list if the compile reads no page.
Its `to_dict()` and `to_json()` results both omit the empty field.
Rust also gives `watch_paths` for absent `index.md` probes and `dependency_dirs` for directories the collection walk entered.
Each `DependencyDir` gives the directory path and the sorted names of candidates and subdirectories that the walk used.
These fields and the canonical read keys stay out of the JSON. `PageReadSet` and read admission are also Rust-only APIs.
See `compile_reports_each_walked_directory_and_its_sorted_names` in `pages_walk.rs`.

The `@mdscript/mds` WASM file scanner passes each unmarked Markdown import and its read ancestor indexes to the resolver.
It does not scan the page body for imports. The scanner applies its own 1,024-file and 32 MiB caps to these inputs.

`scan_import_records` lists module records, then `ImportKind::Data` (`"data"`) for local data files,
then `ImportKind::Pages` (`"pages"`) for collection directories, in both `ResolveAs` orders.
Each of the two data record kinds gives the path as written, once per path in declaration order, with no span or frontmatter index.
A module record of the same path stays separate. The scan lists neither URL entries nor collection contents.
The scan does not know the file type, so it also lists the entries of a plain `.md` file.
A declaration error omits both data record kinds. The compile reports that error.
See `scan_import_records_leave_data_declaration_errors_to_the_compile` in `crates/mds-core/src/lib.rs`.
`scan_imports` lists modules only (`test_d9_scan_imports_lists_modules_only` in `test_data.py`).

#### Check, lint and format read no data file entries

`check`, `lint`, `lint --fix` and `fmt` read no `data:` file entry, on the CLI and in the Rust API.
Check and lint resolve page imports, including their index probes. A missing or invalid page can fail the check or lint.
The format check can read imported pages to compare output. If it has no output to compare, it can use the structural check instead (§7.4).
The same applies to `check_virtual`, `lint_virtual` and the other check and lint calls of the
Python binding. It also applies to `check`, `checkFile`, `lint`, `lintFile` and `lintVirtual` of
the napi binding, and to `check`, `lint` and `lintVirtual` of the WASM binding. An entry that no
runtime value replays is pending: the checks treat it as defined,
with an unknown type. When any entry is pending, the check evaluates no module of the compile. It
returns one warning that names the pending entries:

```text
data pending; output was not evaluated: "main.mds", entry "rows"; "main.mds", entry "other"
```

`mds check` prints this line to stderr with no `warning:` prefix, and exits 0. A data file that is
absent or does not parse does not fail a check or a lint. An undefined variable still fails.
`mds fmt` formats the file through its structural gate (§7.4).
Tests: `tooling_reads_no_data_file` in `cli_data.rs`; `tooling_checks_pending_variables_without_opening_data`,
`pending_data_suppresses_evaluation_even_in_earlier_imports` and
`selective_prompt_import_has_unknown_value_until_replay` in `data_tooling.rs`;
`test_d5_check_calls_read_no_data_file_and_warn_once` and `test_d6_lint_calls_read_no_data_file`
in `test_data.py`; `D-6: check, checkFile, lint, lintFile and lintVirtual read no data file` in
`crates/mds-napi/__test__/index.spec.mjs`; `check_and_lint_read_no_data_file` in
`crates/mds-wasm/tests/web.rs`. The evaluator refuses a read of a pending entry with `mds::internal`
(`evaluator_refuses_pending_variable_reads` in `crates/mds-core/src/evaluator.rs`).
For `@mdscript/mds`, `checkFile` on the WASM backend gives the same result as the native backend
(U-WCF15 in `packages/mds/__test__/wasm-compileFile.spec.mjs`).
Plain check, lint and format do not walk collections. `mds check --pages` and the Rust warning APIs with `CheckOptions::new().with_pages(true)` opt in.
See [the CLI check](#73-mds-check). The binding check and lint APIs do not have this option.

#### Virtual module maps

`compile_virtual`, `check_virtual` and `lint_virtual` in Python, the WASM `options.modules` map, and
the napi `lintVirtual` map hold module, data and page text. A key is a data file when
`mds::is_data_path` accepts it: the key ends in exactly `.json`, `.yaml` or `.yml`.
A `.md` key without a line marker (§10.2) counts as a page file, even if it is unused or is a bundle index.
Other keys count as modules. The bindings check the map in this order:

1. More than 1,537 entries in total:
   `<field> exceeds maximum entry count of 1537 (<n> provided)`.
2. More than 257 module keys, the entry included:
   `<field> exceeds maximum module count of 257 (<n> provided)`.
3. More than 256 data keys (`mds::MAX_DATA_FILES`):
   `<field> exceeds maximum data file count of 256 (<n> provided)`.
4. More than 1,024 page keys (`mds::MAX_PAGE_FILES`):
   `<field> exceeds maximum page file count of 1024 (<n> provided)`.
5. Each value: at most 10 MiB (`<field>["<key>"] exceeds maximum size of 10485760 bytes
   (<n> bytes provided)`). MDS counts UTF-8 bytes. The module total is at most 10 MiB
   (`<field> aggregate size exceeds maximum of 10485760 bytes`). Data and pages each have a 32 MiB
   total (`<field> data aggregate size exceeds maximum of 33554432 bytes` and
   `<field> page aggregate size exceeds maximum of 33554432 bytes`).

A cap refusal gives `mds::resource_limit`. `<field>` is `options.modules` for WASM calls that take
modules in options. It is `modules` for napi `lintVirtual`, WASM `lintVirtual` and the Python calls.
For a Python `dict` with more than 513 keys, MDS checks counts before it converts the mapping.
The count check examines `.md` text only to classify it.
Tests: `virtual_map_counts_modules_and_data_files_apart` and
`virtual_map_bounds_module_and_data_bytes_apart` in `crates/mds-wasm/tests/web.rs`;
'lintVirtual counts modules and data files apart (#405)' and
'lintVirtual bounds module and data bytes apart (#405)' in `crates/mds-napi/__test__/index.spec.mjs`;
`test_d15_map_holds_the_entry_256_modules_and_256_data_files` to
`test_d18_map_bounds_module_and_data_text_apart` in `test_data.py`.

The WASM export `preflightData(bytes, display)` checks the bytes of one data file as the native
backend does, and returns its text. More than 10 MiB fails with `mds::resource_limit`
(`file too large (<n> bytes, max 10485760 bytes): <display>`). Bytes that are not UTF-8 fail with
`mds::io` (`invalid UTF-8 in <display>: <reason>`). It runs no file type check
(`preflight_data_returns_the_text_or_the_native_error` in `web.rs`).

The WASM `scanImportRecords` lists the local data file of each `data:` entry with the kind `data`,
after the module records, as `mds::scan_import_records` does (`scan_import_records_list_data_records`
in `web.rs`). The WASM backend of `@mdscript/mds` reads these files for `compileFile` with the data
path rules of the native backend. Its output and its errors are equal to those of the native
backend for a data file that it reads, a missing data file, a missing data file of an imported
module, a base entry that a child entry replaces, a missing data file of a base entry that no child
entry replaces (through one `@extends` base, a chain of two and an import of the child), and a
`node_modules` segment reached through a symbolic link (U-WCF15 in
`packages/mds/__test__/wasm-compileFile.spec.mjs`). They are also equal for each row of the shared
data path vector table (on Windows also its Windows rows), a symbolic link as the final component, a
linked directory outside the project root, a named pipe, a file over 10 MiB, an entry with more
than 256 references, more than 256 data entries in one compile, more than 32 MiB of data text in
one compile, a refused data path whose key a later path resolves to (in both orders, also through a
case variant on a case-insensitive volume), a missing data file whose path has a `\` separator and,
on a case-insensitive volume, a resolved key with no data extension
(`packages/mds/__test__/data-scanner.spec.mjs`). The napi `compile` and `compileFile`, and the WASM
`compile` with an `options.modules` map, bind data
('D-1: compile and compileFile bind .json, .yaml and .yml data to the same output' in
`index.spec.mjs`, `compile_binds_json_and_yaml_data_from_the_modules_map` in `web.rs`).

**Collections on WASM.** The `@mdscript/mds` WASM backend refuses `compileFile` when its file scanner finds a `pages` record.
The code is `mds::io`: `page collections need the native backend, or list the page files in options.modules`.
This happens before read-ahead for that module, not before the scanner reads the module itself.
Other modules can already have reads in progress. `checkFile` and `lintFile` omit the `pages` record.

The raw WASM binding accepts collection page text in `options.modules`. It finds directories from map keys.
This is not an option of the `@mdscript/mds` file API. Python `compile_virtual` also supports collections.
The napi `compile` with `basePath` and `compileFile` read a native directory.
See `collection_modules_match_the_core_result` in `crates/mds-wasm/tests/web.rs`.
The test `the WASM binding with options.modules yields the same items as the native file compile` in `wasm-backend.spec.mjs` compares the two results.
Bundler plugins do not register watches for collection directories. Use CLI watch to track new collection pages.

#### Known limits

- A `.json` file and a `.yaml` or `.yml` file use different parsers. The same text can give a
  value in one format and an error in the other. For example, a YAML comment is valid in a `.yaml`
  file and a syntax error in a `.json` file.
- A data file counts toward the compile memory budget (§5). Dense data can reach that budget before
  the 32 MiB data limit (`assert_data_items_share_one_limit` in `crates/mds-core/tests/memory_bound.rs`).
- The WASM backend of `@mdscript/mds` reads each local data file that a module lists before the
  compile starts. This includes the file of an entry that a runtime variable or a child entry
  replaces, which the native backend does not read. Such a file counts toward the 256-file and
  32 MiB data limits.
- On POSIX, two data paths with one key can name two files, for example `./a.json` and
  `./sub/../a.json` through a linked `sub`. The WASM backend of `@mdscript/mds` refuses the second
  path with `mds::import`, as it refuses two such module imports. The native backend reads both
  files ('two data paths with one key that name two files are refused on the WASM backend, never
  bound to one file' in `packages/mds/__test__/data-scanner.spec.mjs`).
- A refused data path can have the key that a later path resolves to, for example
  `./missing/../a.json` and `./lnk/a.json` through a link `lnk` to `.`. The WASM backend of
  `@mdscript/mds` never binds the file of the later path to the refused path. When the compile
  binds the refused path, the WASM backend gives the native refusal. When a runtime variable or a
  child entry replaces the refused entry, the WASM backend refuses the later path with
  `mds::import`. The native backend reads its file ('a refused data path is never bound to the file
  of a later path whose canonical key is its key' in `packages/mds/__test__/data-scanner.spec.mjs`).
- On POSIX, the WASM backend of `@mdscript/mds` refuses a data file whose name starts with `\` or
  has `:` as its second byte, for example `./\x.json` or `./a:b.json` in the project root. It gives
  `mds::import` (`data path "<path>": escapes project directory`), because the WASM engine checks a
  data key with no project root. The native backend reads these files ('known limit: the WASM
  backend refuses the POSIX data files named \x.json and a:b.json, which native reads' in
  `packages/mds/__test__/data-scanner.spec.mjs`).
- On Windows, the WASM backend of `@mdscript/mds` compares the volume serial number and the file
  index of each opened module or data file with those of the located file. The native backend
  compares the final path of the opened handle. Thus, if a regular file replaces the file at the
  same path between the lookup and the open, the WASM backend refuses it with `mds::io` (`the file
  changed while it was opened`), and the native backend reads it. The WASM backend never reads
  another file.
- In a browser, the JS sender checks no address, because the browser shows no address. The
  server must allow CORS, and a secret in a browser compile is visible to the user of the page.
- The browser `fetch` sender reports a redirect as a `connect` failure (`mds::network`).
  `fetch` gives no 3xx response to the sender. The Node sender gives the 3xx response to the
  core, which checks the hop. See the Node and `fetch` variants of 'a plain body renders and a
  redirect and invalid UTF-8 fail with their codes' in `packages/mds/__test__/net-transport.spec.mjs`.
  The `fetch` variant runs on Node, not in a browser.
- The browser `fetch` sender can not detect response headers past the 16 KiB cap, because
  `fetch` gives no header size.
- The browser `fetch` sender counts the body bytes after the platform decodes the body.
  The Rust and Node senders ask for an uncompressed body and count the bytes as they arrive.
  See 'TP-91: node gives the core the encoded gzip body' in `packages/mds/__test__/net-transport.spec.mjs`.
  This test covers the Node sender with the WASM backend.
- The browser `fetch` sender gives the response headers in sorted name order, because the
  `fetch` `Headers` object keeps no received order.
- The Node sender uses the Node bundled root certificates (`tls.rootCertificates`), not the
  Mozilla list of the Rust sender. The two lists can differ by a few roots.
- On Node, the name lookup of the Node sender uses the libuv thread pool, so a slow lookup can
  wait for a pool thread. The request timeout bounds the wait.
- The bindings have no TLS root option, so a server with a private certificate authority needs
  `mds build --tls-root`. The bindings read no `mds.json` network section: the `network` option
  is the grant.
- The fetch state carries each body as base64 text, about 4/3 of the raw size. The 200 MiB body
  total counts the raw bytes.
- On the WASM backend of `@mdscript/mds`, `compileFile` with `network` scans the module files
  once for each call, and each round compiles the same module map. The native surfaces read the
  files again in each round.
- A host of a step function picks its own run key. A fixed run key gives the same ID to the same
  secret request in each run, so make one random run key for each run.
- A string source has the module name `<source>` on the native backend of `@mdscript/mds` and
  `input.mds` on the WASM backend. This name also shows in the messages and in `remoteInputs`
  ('TP-116 (JS part)' in `packages/mds/__test__/net.spec.mjs`).
- `mds watch` keeps the network off. A URL entry with no replay value, an effect entry too,
  fails with `mds::network_denied` there, and the parser refuses `--allow-methods` on
  `mds watch` with exit 2 (`watch_never_sends_an_effect_request` in
  `crates/mds-cli/tests/cli_watch.rs`).
- The effect requests of one round go out in parallel, at most 8 at a time, in the derive order
  of the need step. A failure of one does not stop the others of that round.
- A one-time bundler build can send an effect request once for each compile of the template:
  for example once in a client pass and once in a server pass, and once in each worker
  process. With effect methods, the output of a build can depend on the state of the server.
- The session record lives in memory only. A new process, a new `mds build` run, a new network
  session and a new plugin instance send an effect request again.
- The Rust driver caps each effect send at its share of the record bytes left. The JS driver
  checks the record total after it reads the answers and before it stores them. A round whose
  answers fit the total but exceed a share fails in the Rust driver and passes in the JS driver.
- If a native round gives the JS driver no delivery information, the JS driver treats its
  requests as possible sends.
- The strict origin option is off by default. Without it, the lint rule
  `cross-origin-reference` warns and the compile sends. The strict check and the lint rule read
  direct references only. The lint rule can not tell a runtime variable from a name that the
  host never sets, so it reports both as a runtime value.
- A string body is literal text only. MDS has no form encoding of a body.
- `mds.json` has no key for the method grant, its separate grant or the strict origin option:
  only the flags of `mds build` set them.
- In a browser, a JSON body and the methods `PUT`, `PATCH`, `DELETE` and `OPTIONS` make the
  browser send a CORS preflight request first, so the server must answer it.

---

## 5. Compilation Model

| Phase | Description | Errors |
|-------|-------------|--------|
| 1. Parse | Tokenize → AST (frontmatter, directives, text nodes) | Syntax errors (unexpected token, unclosed block) |
| 2. Resolve | Recursively load imports, build dependency graph | File not found, circular import |
| 3. Validate | Check all references, types, arity | Undefined var/function, type mismatch, wrong arg count |
| 4. Evaluate | Execute directives (expand loops, resolve conditions, call functions) | Iterate non-array, recursion detected, resource limit |
| 5. Render | Flatten evaluated tree → final Markdown string | (none expected) |

A compile permits at most 16,000,000 function calls across all evaluated modules
and `@extends` regions. This limit includes built-ins and calls through an alias.
The next call fails with `mds::resource_limit`. The limit applies to all output modes.

**Compile memory budget (#420, #488).** A compile or a check has one memory budget of
209,715,200 bytes (`MAX_COMPILE_MEMORY`, four times the 50 MiB output limit). The budget
counts these parts:

- output buffers, by capacity;
- values that evaluation makes: call and built-in results, argument copies, computed
  loop iterables, loop and call frames, and rendered interpolations;
- the text of each module that the compile reads, while that module resolves;
- local data (§4.12): the data declarations of each module, the text of each data file while
  it converts, and the converted value of each distinct data file, once per compile
  (`conversion_releases_temporary_bytes_and_keeps_only_value_bytes` in
  `crates/mds-core/src/data/convert_tests.rs`). A second use of the same file does not charge
  its data bytes again
  (`canonical_memo_does_not_charge_data_bytes_again_for_an_alias_or_another_module` in
  `crates/mds-core/tests/data_resolve.rs`);
- an estimate of the syntax tree of each module that the compile parses: a cached
  import, an `@extends` base, the file entry and the string entry ("Syntax tree
  estimate" below);
- the compiler's copy of the runtime variables that the caller supplies, once per
  compile ("Runtime variables" below);
- the parts that a cached module keeps: its source text, its prompt text, its syntax
  tree estimate, its frontmatter text and tree, its captured scope layers and its
  source-map fragments. The merged frontmatter tree of an `@extends` base is one of
  these parts;
- kept source-map segments, warnings, messages and the finalize output.

A part that modules share is counted once, for the module that makes it. The compiler
counts a part before it allocates it. A few allocations are counted directly after they
are made; each of them is one allocation that an existing cap bounds. Exactly the budget
passes. The next charge fails with `mds::resource_limit` and the message
`resource limit exceeded: compile memory exceeds maximum of 209715200 bytes`, with no
help and no span. The message does not name the part. The budget applies to every output
mode and every surface. Each compile starts a new count, but a reused `ModuleCache`
(Rust API) keeps the count of its cached modules until it is dropped, so a cache that
lives long eventually refuses calls. Each frontmatter parse in a compile spends its own
byte allowance from the budget (§4.1).

**Syntax tree estimate.** The estimate of a module is
`tokens × 832 + expression bytes × 184 + source bytes × 16` bytes (`TREE_PER_TOKEN`,
`TREE_PER_EXPR_BYTE` and `TREE_PER_TEXT_BYTE`), in checked arithmetic. Expression bytes
are the text of each directive line and each interpolation. The compiler charges the
estimate after the lexer and before the parse. Thus the compiler refuses a module whose
estimate does not fit before it builds the tree. An import scan (`scan_imports`,
`scan_import_records` and the WASM file pre-scan of `@mdscript/mds`) charges the same
estimate against its own new budget, and stops with the same error when the estimate
does not fit. A cached module keeps its estimate
charged, and the entry holds its estimate until it resolves. A module that a compile
resolves first as an `@extends` base and then as an import keeps one estimate. The
estimate counts the tokens during the parse, the syntax tree, and the copy of a
`@define` or `@block` body that the compiler keeps. Its factors are measured on a
64-bit host: for each of the 66 source shapes that `crates/mds-core/tests/memory_bound.rs`
measures, the estimate is at least the peak heap of a compile and at least the bytes
that a cached module keeps. On wasm32 the estimate is higher than the memory that it
counts, so a compile there is refused earlier.

The table gives the largest source of each shape for a module compiled alone, with no
runtime variables, when the budget counts only its estimate and its read text. A larger
source of the same shape is refused.
Other parts, such as the output, also take budget, so the real ceiling is a little
lower. A reused `ModuleCache` fills faster: each module that it caches keeps its
estimate until the cache is dropped. So the sources of all the modules that it caches
in its life share about the same ceiling.

| Source shape | One compile | Reused `ModuleCache`, all cached sources |
|---|---|---|
| The densest syntax, `\{{a` repeated | 484,330 bytes | 484,610 bytes |
| `{{a}}` repeated | 952,385 bytes | 956,729 bytes |
| The densest measured expression shape (alternating fence content and directives) | 616,935 bytes | 618,527 bytes |
| Prose with one `{{a}}` in each 80 bytes | 5,229,805 bytes | 5,237,969 bytes |
| Prose | 10,485,760 bytes: the 10 MiB file cap applies first, and the budget alone admits 12,336,188 | 12,336,188 bytes |

**Runtime variables.** The compiler makes its own copy of the runtime variables that the
caller supplies. The budget counts that copy once per compile, at the start of the root
resolution: its table, the name text and each value. The caller's own map is outside the
budget. A copy that does not fit fails the compile with the compile memory message. The
count stops at 64 levels of value nesting. YAML and JSON input refuse a deeper value,
but a `Value` built in Rust can hold one. A runtime variable nested deeper than 64 levels
thus fails with the compile memory message, not with a depth error. Two copies are not
counted. On a cache hit at the root of a reused `ModuleCache`, the compiler makes a copy
and frees it before it returns. On a reused `ModuleCache`, a copy that a cached function
captures stays alive after its compile, and only the compile that made it counts it.

At the end of a compile, the compiler checks its memory count: no evaluation value stays
counted, and no counter went below zero. When the check fails, the compile returns
`mds::internal` with the message `internal compiler error` instead of a result, and the
module is not cached. A failed check is a compiler defect. `mds build` and `mds check`
exit 101 for it (§7.9), and so does `mds lint`, whose check gate compiles the source
(§7.5). In a directory batch, the file counts as failed, and the run goes on with the
next file. `mds fmt` does not exit 101 for it: when the safety gate's compile of the
original source fails the check, the gate compares the tokens of the two sources, as it
does for any compile error after the parse (§7.4). A live `mds watch` session keeps its
exit code, as it does for every rebuild error.

The budget does not count these stages:

- the lexer stage of each source: its array of characters (`Vec<char>`), its array of
  byte offsets (`byte_offsets`) and the tokens that it makes. This stage ends before
  the compiler charges the syntax tree estimate. It grows with the source text, which is
  at most 10 MiB per source. On a 64-bit host it holds 14 bytes per source byte for
  ASCII prose, and at most 56 bytes per source byte for the densest syntax;
- the caller's own map of runtime variables (the compiler's copy is counted);
- the line table of a source map;
- the YAML event buffer of one frontmatter parse, whose input is at most 1 MiB;
- the YAML event buffer of one YAML data file parse, whose input the 10 MiB data file cap
  bounds;
- the conversion of a result into the host types of a binding (napi, WASM, Python);
- the old buffer that a reallocation holds for one instant when it moves a buffer;
- resolver warnings, the message and warning lists, and the call stack, which their
  count caps bound.

A host thus needs memory for the budget, plus these stages, plus the largest allocation
that is counted after it is made. On napi, WASM and Python, add the conversion of the
result. `crates/mds-core/tests/memory_bound.rs` measures the peak heap of compiles that
reach the budget. It allows each of them at most 8 MiB above the budget, plus one 1 MiB
output pass for a compile that writes output. A module of the densest syntax whose
estimate does not fit grows the heap by at most 56 bytes per source byte, because the
compiler does not build its tree. The test's `assert_syntax_tree_peaks` checks the estimate
against the 62 source shapes, and the lexer stage against the 56-byte bound for the
densest syntax, two tokens for each four source bytes. Its data case,
`assert_data_items_share_one_limit`, reads JSON data files only.

### Project Root

The compiler establishes a project root once per compilation. The root is used for two purposes: enforcing import containment (a resolved path that escapes it is a compilation error) and computing relative paths in Source Map v3 `sources[]` entries (see §7.5).

**Discovery.** Starting from a base directory, the compiler walks upward, examining each ancestor level for the presence of a `.git` or `.mdsroot` marker. The nearest ancestor directory that holds either marker becomes the project root.

Two base directories are possible:

- For a file compile, the walk starts from the directory containing the compiled file.
- For a string compile that provides an explicit base directory (the `basePath` option in the JavaScript API; the `base_path` parameter in the Python binding), the walk starts from that base directory.

**`.git` and `.mdsroot` are not ordered relative to each other.** The rule is nearest-ancestor: whichever marker appears in the closest ancestor wins. A consequence: placing a `.mdsroot` in a subdirectory that is nearer to the input than an existing `.git` narrows the containment boundary — files above that `.mdsroot` but still inside the repository are then outside the project root, and imports to them are rejected.

**Marker, not configuration.** The contents of `.mdsroot` are never read. An empty file works; a directory named `.mdsroot` also works.

**Depth limit.** The walk ascends at most 256 directory levels. If no marker is found within that range, the starting directory itself becomes the project root, silently.

**`mds.json` discovery is a separate, independent walk** (see §7.8). It shares only the 256-level depth limit. Finding (or not finding) `mds.json` has no effect on the project root, and project-root resolution has no effect on `mds.json` discovery.

### Frontmatter Preservation

For standalone Markdown output, MDS removes the [plain reserved output keys](#reserved-output-keys) and their blocks.
MDS removes each key line and the indented and blank lines that follow it.
A YAML-only line break (U+0085, U+2028, or U+2029) can end a removed key line.
`reserved_keys_preserve_fields_after_yaml_only_line_breaks` checks that the next field stays.
A YAML `#` comment at the start of a line does not end the block. It stays in standalone Markdown output.
For a source-only note, put an [MDS comment](#comments) below the final `---`.
`plain_reserved_keys_are_removed_without_changing_other_bytes` checks this rule.
MDS reports `mds::yaml` if those lines cannot stay as comments without a change to the original mapping.
`folded_import_path_cannot_leave_a_scalar_line_in_output` and
`single_quoted_flow_import_path_cannot_leave_a_scalar_line_in_output` check this refusal.
MDS keeps the remaining lines byte for byte. With no reserved keys, it keeps the original frontmatter content.
See `reserved_strip_preserves_kept_line_bytes` and `frontmatter_without_reserved_keys_keeps_its_bytes`.

- MDS puts the retained YAML before the body, between `---` fences. See `frontmatter_preserved_in_str_output`.
- If nothing but whitespace remains, MDS omits the fences. See `frontmatter_type_mds_only_no_fences`.
- Runtime variable overrides affect the body but do not alter the output frontmatter. See `frontmatter_runtime_override_doesnt_alter_output`.
- Only the root module contributes standalone output frontmatter. See `frontmatter_imported_module_not_emitted`.
- For `@extends`, MDS emits the [deep-merged mapping](#411-template-inheritance-extends--block) instead. See `f4_extends_emits_deep_merged_frontmatter`.
- A `data` header never reaches the output: not in a standalone module, not in a `.md` file with `type: mds`, and not in a merged `@extends` mapping. A column-0 comment in its block stays, as for the other reserved keys. See `plain_data_headers_do_not_reach_output`, `markdown_with_mds_type_strips_data` and `extends_merges_info_but_omits_both_data_headers` in `crates/mds-core/tests/data_output.rs`.

To produce an OKF page, use a non-empty string `type`, such as `Rule`, in the `.mds` header.
For example, a header with `type: Rule`, `title: X` and a `data:` entry emits the fences, `type` and `title`, but not `data:`.
For an OKF §6.2 subdirectory `index.md`, use only reserved keys in the template header. A header with only `data:` emits no frontmatter.
If the index template collects its own directory, set an explicit `root`, for example `{pages: ./, root: ./}`.
Without `root`, the collection probes that `index.md` and the build refuses to write it (`mds::io`, exit 2).
See `collection_index_output_requires_an_explicit_root` in `crates/mds-cli/tests/cli_pages.rs`.
See `a_generated_page_has_a_fence_and_a_valid_page_header` and `a_generated_subdirectory_index_has_no_frontmatter` in `crates/mds-cli/tests/cli_pages.rs`.
See the [manual OKF output check](RELEASING.md#check-okf-output) for the release procedure.

If a compile binds a page, data file or URL value, MDS refuses root Markdown output that qualifies as an MDS module.
MDS reports `mds::data` even if the module header is literal.
To produce a module, pass the values as runtime variables instead.
See `a_data_file_binding_refuses_a_literal_module_header` in `crates/mds-core/tests/data_output.rs`.

### Error Format

```
mds::undefined_var

  × undefined variable 'username'
   ╭─[src/welcome.mds:1:7]
 1 │ Hello {{username}}!
   ·        ────┬────
   ·            ╰── not defined
   ╰────
  help: define 'username' in frontmatter or imports
```

Errors include a diagnostic code (`mds::*`), file path, line number, column, a visual span, and a contextual explanation. Compilation fails fast on first error; no partial output.

### Error Codes

Each `MdsError` the compiler produces, and each error a binding synthesises at its
boundary, carries a `code` of the form `mds::<name>`. On the CLI the code is the first
line of the rendered diagnostic (above) and the `error.code` field of the
`mds lint --format json` envelope; on napi and WASM it is `err.code`; on Python it is
`MdsError.code`; in `@mdscript/mds` it is the `code` property `isMdsError()` checks.
Codes are stable identifiers a consumer may branch on; renaming or removing one is a
breaking change.

"Exit" is the CLI exit class (§7.9) for `mds build`, `mds check`, `mds fmt` and
`mds watch` startup — 1 template or content error, 2 I/O error, file-system error, or
network access denied or a network failure, 3 resource limit, 101 internal compiler error — followed by the `mds lint` code, which
reports analysis failures as 2 except for the two carve-outs shown. The CLI's own stream
and I/O failures are described below the table.

| Code | Meaning | Raised by | Exit | Surfaces |
|---|---|---|---|---|
| `mds::syntax` | Parse error: unexpected token, unclosed block, malformed directive | parser | 1 / 2 | all |
| `mds::undefined_var` | Variable not defined in frontmatter, imports or runtime vars | validator, evaluator | 1 / 2 | all |
| `mds::undefined_fn` | Function not defined with `@define` or imported | validator | 1 / 2 | all |
| `mds::arity` | Wrong number of arguments in a call | validator | 1 / 2 | all |
| `mds::builtin` | A built-in function rejected its arguments at runtime | evaluator | 1 / 2 | all |
| `mds::type_error` | `@for` over a value that is not an array; or a data value in a request URL or header, or in a body leaf with other text, that is not a string, a boolean or an exact integer up to 2^53 (null, an array, an object or another number); or a value that is exactly one body leaf and is an array, an object or a number that is not finite (§4.12 "Requests", "Request bodies"). The data message names the project-relative module, the entry and the field, escaped, with no source span | evaluator, resolver | 1 / 2 | all |
| `mds::type_mismatch` | Cross-type `==` / `!=` comparison | evaluator | 1 / 2 | all |
| `mds::circular_import` | Import graph contains a cycle | resolver | 1 / 2 | all |
| `mds::file_not_found` | Entry file, import target or local data file (§4.12) does not exist, or a path component above it does not exist or is not a directory. `NativeFs` reports other lookup failures as `mds::io`. | `NativeFs`, CLI input check; `@mdscript/mds`'s WASM-backend file pre-scanner | 2 / 2 | CLI, Rust, napi, Python, `@mdscript/mds` |
| `mds::import` | An `@import` the resolver refuses: not `./`/`../`-relative, empty, NUL byte, a forbidden path character, symlinked final component, escapes the project root, or another import-directive violation (§4.6 "Filesystem constraints"). Also a local data file path that breaks the data path rules (`data path "<path>": <reason>`, §4.6 row "Data file path"). The `@mdscript/mds` WASM backend also reports this code if one virtual name would refer to two different files. | resolver, `NativeFs`, `VirtualFs`, `@mdscript/mds` WASM-backend pre-scanner | 1 / 2 | all |
| `mds::name_collision` | A merge import or definition redefines a name already in scope; a data entry has the name of a frontmatter variable or an import alias in scope, also under replay (§4.12) | resolver | 1 / 2 | all |
| `mds::not_mds` | An entry is neither a `.mds` file nor a `.md` module, or a module edge names a file with another extension. For a `.md` target, see §4.6. The message shows the escaped path as typed, not the resolved key. A body directive has a span on its line. An entry or a frontmatter import has no span. | resolver; `mds fmt`/`mds lint` file-argument check; `@mdscript/mds` WASM-backend pre-scanner | 2 / 2 | all |
| `mds::io` | Filesystem or I/O failure; a path or base directory that is not valid UTF-8; an entry path or virtual entry key that is empty or contains a NUL byte; an entry path, entry key, base directory, resolved canonical path or `lint_str_named` file name carrying a forbidden path character (§4.6); a `VirtualFs::with_aliases` alias refused — the alias, or the module key it names, not a normalized module key, the alias a module key itself, or the module key naming no module (`module alias "<alias>": <reason>`, #414); a `FileSystem` backend with no data support asked for a data file (`this file system does not read data files`, §4.12); on the CLI also a `--vars` file that is a symlink, a directory argument that is a symlink or the filesystem root (#413), an output path that is the entry file itself, or an output that would replace an MDS module or a file the run reads — the entry, an imported module, a data file that the compile read (§4.12), the `--vars` file or the `mds.json` in force, and in directory mode the `mds.json` nearest the source (#425), a `-o`/`--out-dir`/`build.output_dir`/`mds init` path carrying a forbidden path character (for `-o`/`--out-dir`/`build.output_dir`, as written or as resolved), a `-o`/`--out-dir` value that is not valid UTF-8, a working directory that cannot be determined when a relative `-o`/`--out-dir`, a source map's base or `mds lint -`'s base needs it (`cannot determine current directory: <reason>`, the words mds-core uses when a string compile given no base directory cannot determine it, #390), a working directory that auto-detection cannot list (`cannot read directory .: <reason>`, #390), a `build.output_dir` that is absolute or contains `..`, a `lint --fix` rewrite refused by the compile-equivalence check, an `mds fmt` or `mds lint --fix` rewrite of a file that changed after it was read (`"<path>" changed since it was read; not written`, §7.4, #160), the stream and I/O failures listed below the table (#157), and an `mds watch` file-mode rebuild refused because the entry's path as typed now leads to a different file than the one being watched (a symlinked directory on it retargeted: `watched entry now resolves to a different file: "<path>"; restart mds watch to follow it`, #417), or a directory-mode rebuild refused because the directory argument, or a source below it, as typed now leads to a different directory or file than the one being watched (`watched directory now resolves to a different directory: "<dir>"; restart mds watch to follow it`, `watched file now resolves to a different file: "<dir>/<path below it>"; restart mds watch to follow it`; §7.2, #413), or a write below its out-dir refused because the out-dir as typed now leads to a different directory than the one the session started with (`cannot write <path>: the output directory now resolves to a different directory; restart mds watch to follow it`; §7.2, #160) | `mds-core` API boundary, resolver, `NativeFs`, `VirtualFs`, CLI, `@mdscript/mds` WASM-backend pre-scanner | 2 / 2 | all |
| `mds::resource_limit` | A documented limit exceeded (§4.1 resource-limits table, `SECURITY.md`), CLI stdin over 10 MiB included; bindings also raise it before compilation for oversized sources, module and alias maps, and their counts (as `VirtualFs::with_aliases` does for an alias map), with separate counts and totals for the data files of a module map (§4.12 "Virtual module maps"); `@mdscript/mds`'s WASM-backend pre-scanner raises the native error for a path over the segment cap, a file over the size cap and a module over the module count, and one of its own for modules that together pass 10 MiB. The WASM file APIs also report this code if the resolved path of an alias target has more than 256 segments below the project root. This applies even to a short import path. | evaluator, resolver, `VirtualFs`, bindings, `@mdscript/mds` WASM-backend pre-scanner | 3 / 3 | all |
| `mds::yaml` | Frontmatter YAML the parser refuses (syntax, duplicate keys, nesting beyond the parser's limits — §4.1), or a [reserved output key form error](#reserved-output-keys). Also, a syntax error in a YAML or JSON data file. For a data file, the message names the project-relative file and the entry, escaped, without source text. | resolver | 1 / 2 | all |
| `mds::json` | Malformed JSON, or a non-object root, in `load_vars_str` and other JSON sites except data files | `mds-core` vars API | 1 / 2 | Rust, CLI |
| `mds::data` | Invalid data declaration or a data value that violates the data rules, such as a duplicate key or a number outside the supported range. The message names the project-relative module and, where applicable, the entry and field. These labels are escaped. The error has no source span. | resolver | 1 / 2 | CLI, Rust, napi, WASM, Python |
| `mds::network_denied` | A compile needs a network data entry with no replay value. The message names the entries and their project-relative modules, escaped, with no source span; the help is the replay help. Also a step compile that refuses a request (§4.12 "Step compiles"): the message names the module, the entry, the URL as declared and the origin, escaped, then the check (`allow-list`, `import-opt-in`, `url-parser`, `redirect-check`, `secret-binding`, `transport-address`, `response-check`, `method`, `repeated-build` or `reference-origin`) and its fixed reason, and a secret by name only. The help is fixed text for each check. The Rust constructor is `MdsError::network_refused`. | resolver | 2 / 2 | CLI, Rust, napi, WASM, Python |
| `mds::network` | A request of a network data entry failed in transport, or its answer has a status that is not 2xx and the entry has no status envelope (`the server answered with HTTP status <n>`). The message names the project-relative module, the entry, the URL as declared and the origin, escaped, with no source span. It never holds the expanded URL, a header value or a body. | resolver | 2 / 2 | CLI, Rust, napi, WASM, Python, `@mdscript/mds` |
| `mds::invalid_vars` | `--vars` file is malformed JSON or not an object (`load_vars_file`) | `mds-core` vars API | 1 / 2 | CLI, Rust |
| `mds::var_conflict` | Same key given to both `--set` and `--set-string`. Variant builds and `mds diff` also exit 1 before a compile. | CLI | 1 / 1 | CLI |
| `mds::module_not_found` | Virtual backend: a key absent from the module map. For a data file: `data file '<key>' is not in the virtual module map` (§4.12) | `VirtualFs`, `@mdscript/mds` WASM backend | 1 / 2 | napi, WASM, Python, Rust, `@mdscript/mds` |
| `mds::recursion` | A `@define` calls itself, directly or indirectly | evaluator | 1 / 2 | all |
| `mds::export` | `@export` of a name that is not defined, or an invalid re-export | resolver | 1 / 2 | all |
| `mds::extends` | Template inheritance error (E1–E10, §4.11) | resolver | 1 / 2 | all |
| `mds::mixed_content` | Content outside `@message` blocks in a messages template | evaluator | 1 / 2 | all |
| `mds::expected_markdown` | Rust API only: `CompileResult::into_markdown()` on a messages result | `mds-core` API | n/a | Rust |
| `mds::expected_messages` | Rust API only: `CompileResult::into_messages()` on a markdown result | `mds-core` API | n/a | Rust |
| `mds::formatter_invariant` | The formatter's rewrite failed the compile-equivalence gate — a formatter defect; nothing is written | formatter | 1 / n/a | CLI (`fmt`), Rust |
| `mds::internal` | A lexer step that does not advance or a failed memory-counter check at the end of a compile (§5 "Compile memory budget"), or an evaluator read of a pending data entry, which the check calls never do (§4.12). Each gives `internal compiler error` with no help and no span. Also: a panic caught at a binding boundary, or a result that could not be serialised; the raw payload is attached as `detail` only under the off-by-default `debug-panics` feature (`SECURITY.md`). On the CLI, also the error `mds lint --format json` records for an input whose analysis panicked, with the fixed message `internal compiler error` and nothing of the panic (§5 "Panics on the CLI") | lexer (the progress check); resolver (the counter check); napi, WASM, Python; `mds lint` | 101 / 101 | all |
| `mds::invalid_options` | Malformed or type-incorrect options: unknown keys, wrong types, `basePath` on file methods or on the WASM backend, source-map options on `check`, an empty `basePath`, a WASM `moduleAliases` entry that is not a normalized module key or names no module (`options.moduleAliases["<alias>"]: <reason>`). In the core, a step compile whose fetch state holds a response that the compile did not request (`invalid options: the fetch state holds a response that this compile did not request`), and a second response for one request ID in a fetch state (`invalid options: the fetch state already holds a response for this request`), fixed text with no source span (§4.12 "Step compiles"). In the bindings, a `network` option or a fetch state that the JSON forms refuse, and a bad `requests` or `deadlineMs` argument of the napi `send`; the message names the field, never a value or the run key (§4.12 "JSON forms of the step API", "Binding hosts"). In `mds build`, a network flag or a `network` key of `mds.json` that the policy refuses: an allow item, a `--secret` value, a `--tls-root` file that is not a PEM list of valid roots, or a `network` section that is wider than the flags (§7.2, §7.8). The message names the flag or the field, never a secret value | napi, WASM, Python, `@mdscript/mds`; resolver (step compile); CLI (`mds build`) | 2 / n/a | napi, WASM, Python, `@mdscript/mds`, Rust, CLI |
| `mds::lock_mismatch` | The build or its outputs differ from the manifest (§7.12). See `lock_mismatch_has_a_diagnostic_code_and_exits_with_4`. | `mds build --locked` | 4 / n/a | CLI |
| `mds::token_budget` | The output estimate exceeds `build.token_budget` (§7.8): `<output>: token estimate of <estimate> exceeds the budget of <budget>`. See `budget_breach_keeps_old_output_and_does_not_write_a_sidecar_or_manifest`. | `mds build` | 5 / n/a | CLI |
| `mds::filename_collision` | `options.modules` already contains the entry `filename` | WASM (surfaced through `@mdscript/mds`) | n/a | WASM, `@mdscript/mds` |
| `mds::invalid_backend_result` | The selected backend returned a result of an unexpected shape | `@mdscript/mds` | n/a | `@mdscript/mds` |

CLI-authored errors that are not `MdsError`s — an unreadable, oversized or malformed
`mds.json`, `mds init` refusing a `..` path — carry no `mds::` code, and they exit 1
under `build`/`check`/`fmt`. `mds lint` wraps an `mds.json` failure as `mds::io` (exit 2)
for a file argument, for stdin and for each entry of a directory, so under `lint` the
error has a code. A `build.output_dir` that is absolute or
contains a `..` component or a forbidden path character, a `-o`/`--out-dir` value
or `mds init` filename containing a forbidden path character, a `-o`/`--out-dir` value
that is not valid UTF-8, a relative output location with no working directory to
resolve it against, and a working directory that auto-detection cannot list, are `mds::io`
(exit 2) instead (#390).

In `mds build`, an invalid `variants` config or an unknown variant name gives `mds::invalid_options` (exit 2).
See §7.8 and `stdin_and_unknown_variant_names_fail_before_any_compile`.
For `mds diff`, exit 4 means that the outputs differ. It is not an `mds::lock_mismatch` diagnostic.
See `changed_outputs_print_a_labeled_diff_in_flag_order_without_writes` (§7.13).

Other manifest errors in `mds build` (§7.12):

- `mds::invalid_options`: `--manifest -` or a config-only manifest path with `-o -`.
  See `refuses_dash_and_a_config_only_path_for_stdout`.
- `mds::io`: a refused path, a file conflict or different hashes for the same input file.
  See `refuses_forbidden_and_non_relative_config_paths_before_write`,
  `refuses_a_manifest_read_as_data_before_an_output_write` and
  `directory_refuses_different_source_digests_for_one_input`.
- `mds::resource_limit`: a manifest size or count limit, a recorded output size limit, or a recorded value depth limit.
  See `writer_rejects_size_after_escape_expansion`, `manifest_count_limit_exits_with_code_3`,
  `final_messages_bytes_over_the_cap_are_not_written`, and `writer_refuses_a_recorded_value_one_over_the_depth_limit`.

**Streams and I/O failures on the CLI (#157).** Under `mds build`, `mds check`,
`mds fmt`, `mds init` and `mds lint`, and for clap's own help, version and usage output:

- A closed stdout or stderr — the pipe's reader is gone — never changes the exit code.
  With stdout closed, the run writes nothing more to stdout and finishes; with stderr
  closed, it drops its diagnostics and still writes every output.
- These I/O failures are `mds::io` and exit at least 2 (a resource limit keeps its 3):
  an output, `.map` sidecar or starter file that cannot be written, a symlink at the
  destination or below a write's anchor refused (§7.2), an output directory that
  cannot be created, a stale sidecar, or a stale `.json` output shown to be mds's, that
  cannot be removed or whose removal is refused (§7.2), a stale sidecar or `.json`
  output that cannot be read, a stdout write that fails for
  any other reason than a closed
  pipe — reported once however many writes in a row it fails, and again if stdout
  fails anew after a write has landed —
  and stdin that cannot be read or is not valid UTF-8. In directory mode,
  `mds check`, `mds fmt` and `mds lint` continue after an individual file error.
  If a failed stdout write loses a file's `--diff` output, that file counts as failed
  (`with errors` under `mds lint`), as it does after a failed rewrite (§7.4, §7.5).
  The `mds.json` errors above are not in this list. A failed `mds lint --fix`
  rewrite gives `mds::io` in every mode, in one wording (§7.5).
- If a [directory build or watch read check](#directory-build-and-watch-read-checks)
  fails, the build or watch batch writes and removes nothing.
  This includes an unreadable or oversized source, a refused file name, a syntax error,
  or a missing import. If the checks pass, a build continues after an individual compile
  or write error. `mds build --locked` uses a separate read-only path (§7.12).
- If a directory run of `build`, `check`, `fmt` or `lint` finds a resource limit error,
  exit 3 takes precedence over exit 2 (§7.9). A resource limit error in an individual
  check, format, lint or post-check compile does not stop the other files.
  A live `mds watch` session keeps its exit code whatever one of its rebuilds reports.
- Stdin over the 10 MiB cap is `mds::resource_limit`, exit 3, under `build`, `check`,
  `fmt` and `lint`; exactly 10 MiB is accepted. `mds lint --fix --format json -` refuses
  stdin before reading it (§7.5). Under `mds lint` a source file over the cap is
  `mds::resource_limit` too, as a file argument or a directory's entry, in every mode and
  format, unless its `mds.json` cannot load, which is reported first; a directory still
  lints its other files and exits 3 (§7.5).
- On Unix the Rust runtime treats EBADF on a standard stream — a descriptor that is
  not open for the direction used — as success: a write to it is dropped, and a read
  from it is end of input. Such a stream is therefore not reported as a failure.

Under `mds watch` (#157), a closed stderr only drops the status lines: the session keeps
watching. With `-o -`, stdout is the session's product, so a reader that is gone ends the
session: the write that finds the pipe closed — the startup write or a rebuild's — is
followed by `Stopped watching (stdout closed).` on stderr (not under `--quiet`) and exit
0. A stdout write that fails for another reason is `mds::io`, reported once however many
writes in a row it fails, and again if stdout fails anew after a write has landed; watching
continues. The lost content is not recorded as written, so the next rebuild writes it
again even when its output has not changed — saving the source unchanged retries it.
Neither is an output file whose write fails — at a directory watch's startup too (#257) —
so once the cause is gone a rebuild writes it even when the source has not changed.
Once the session is live — its startup
compile finished and every watch armed — an output failure, whether a rebuild's output
file or stdout write or a stderr that fails other than by a closed pipe, is reported
where stderr still works and does not change the exit code: Ctrl+C exits 0. A session
that ends before it is live — at a startup error, or at a startup write that finds
stdout's reader gone — exits by the rules above, so a stderr that failed other than by a
closed pipe lifts its exit code to at least 2.

**Panics on the CLI (#389).** A panic in `mds` is an internal compiler error. Stderr
gets exactly two lines, `mds: internal compiler error` and `note: this is a bug in mds;
please report it at <repository>/issues` (the repository `mds-cli`'s manifest names),
and the run exits 101. The panic's message and source location are never shown. A panic
compiling one file of a batch — a file of `mds build`, `mds check`, `mds fmt` or
`mds lint` given a directory, and any compile of an `mds watch` session — fails that
file alone: only the compile, format or analysis of the file is caught, never a write
or delete of an output. The file counts as failed in the run's summary (`mds lint`:
under "with errors"), the run goes on with the other files, and it exits 101 when it
has finished. `mds watch` takes it as a failed compile and keeps watching — the
next edit rebuilds — and exits 101 when it is stopped. The text is the panic's one
report: no error line names the file, and the only error object made of it is
`mds lint --format json`'s — a directory's entry
`{"file": …, "error": {"code": "mds::internal", "message": "internal compiler error",
"help": null, "span": null}}`, or, for a panic in the `--fix` pipeline of a file
argument, the run's error document `{"version": 1, "error": {…}}` with the same error.
A panic on a thread other than the one running the
command ends the process at once with the same text and exit 101, and so does a second
panic while the first is still unwinding — a destructor that panics, or the panic Rust
raises when an unwind reaches a function that cannot unwind. Ending the process at once
runs no destructors, so an output being written at that moment can be left part-way:
its temporary file (`.mds-tmp-….tmp`) can stay beside it, and stdout's reader can get
part of the product. A panic on the command's own thread otherwise unwinds to the end
of the run, which removes such a temporary file on the way. 101 wins over every other
exit code: a closed pipe, an I/O failure and `mds watch`'s rule once live change
nothing. The panic is recorded before the text is written, and the text is written once
with its write error ignored, so with stderr closed or failing — or held by another
thread's write, if the run ends first — the run still exits 101. With `RUST_BACKTRACE`
set to anything but `0`, a `stack backtrace:` line and the panicking thread's frames
follow the text, from where the panic hook captured them; `full` shows the same frames
with each frame's address added. Each line is WIRE-escaped; the message is still not
shown. A panic that cannot unwind at all and follows no other (an undefined-behaviour
check that a build with debug assertions compiles in) on the command's own thread
prints the text, and then the process aborts. Only a build with `mds-cli`'s
never-shipped `debug-panics` feature (`SECURITY.md`) prints the message and location,
after the text. A build with debug assertions — `cargo install --debug`, or a profile
that turns them on — also holds a test-only trigger that panics on purpose when
`MDS_TEST_PANIC` is `main`, `thread`, `compile:<file stem>`, `notify` or `ctrlc`; a
release build compiles it out unless its profile turns debug assertions on. Such a build
holds eight more test-only hooks, compiled out in the same way: the pauses
`MDS_TEST_PAUSE_BEFORE_REPLACE`, `MDS_TEST_PAUSE_AFTER_WALK`,
`MDS_TEST_PAUSE_AFTER_BATCH_SPLIT`, `MDS_TEST_PAUSE_AFTER_LOOK`,
`MDS_TEST_PAUSE_AFTER_READ`, `MDS_TEST_PAUSE_BEFORE_LATE_LOOK` and
`MDS_TEST_PAUSE_BEFORE_WATCH_COMPILE`, each of which stops a write,
a directory command or a rebuild at one point until a test lets it go, and the readiness marker `MDS_TEST_READY`,
the file `mds watch` creates once it is watching. `tests/panic_hook.rs` pins that each is
compiled only under `cfg(debug_assertions)` and has an empty release stub.

The `mds::syntax`-through-`mds::formatter_invariant` rows correspond one-to-one to the
`MdsError` variants in `crates/mds-core/src/error.rs`; the last four are synthesised
by the bindings and do not exist in `mds-core`.

---

## 6. Scoping Rules

1. **File scope**: frontmatter vars visible everywhere in that file. The entries of a `data:` mapping (§4.12) are in file scope too.
2. **Runtime override**: `--vars` JSON values override frontmatter vars of the same name. A runtime value with the name of a data entry replays that entry in every module of the compile, and MDS reads nothing for it (§4.12 "Replay and network access").
3. **Block scope**: `@for` loop vars scoped to their `@for...@end` block
4. **Function scope**: params scoped to function body, shadow outer vars
5. **Import scope**: namespaced (aliased) or merged (unaliased), never implicit leaking
6. **Shadowing**: inner scope wins, no warning (intentional override). Teams that want visibility into shadowed variables can enable the opt-in `shadow-variable` lint (info severity, default-off) in `mds.json`.

---

## 7. CLI Interface

### 7.1 Commands

| Command | Purpose |
|---------|---------|
| `mds build [FILE\|DIR]` | Compile a template or directory. Select named variants with `--variant` or `--all-variants` (§7.2). Use `--manifest` to record the build or `--locked` to check it (§7.12). |
| `mds diff <FILE> --variant <OLD> --variant <NEW>` | Compare the compiled outputs of two named variants (§7.13). |
| `mds diff <FILE> --rev <OLD> --rev <NEW>` | Compare the compiled outputs of two Git revisions (§7.13). |
| `mds check [FILE\|DIR]` | Validate a template or directory without rendering |
| `mds fmt [FILE\|DIR]` | Auto-format `.mds` templates in place (safety-gated) |
| `mds lint [FILE\|DIR]` | Static-analysis lint of `.mds` templates |
| `mds init [FILENAME]` | Create a starter `.mds` file |
| `mds cache clear [--cache-dir <DIR>]` | Remove recognized response cache entries |

### 7.2 `mds build`

Output extension is **intrinsic**: markdown templates → `.md`; messages templates → `.json`.

```bash
mds build                                  # Auto-detect single .mds in current dir
mds build template.mds                     # Markdown → template.md; messages → template.json
mds build template.mds -o output.md        # Compile to a specific path (warns if ext contradicts kind)
mds build template.mds -o -               # Compile to stdout (kind-appropriate bytes)
mds build template.mds --out-dir dist      # Markdown → dist/template.md; messages → dist/template.json
mds build template.mds --vars vars.json    # With variable overrides from JSON file
mds build template.mds --set name=Alice    # Set a single variable
mds build template.mds --set name=Alice --set count=3  # Multiple variables
mds build template.mds --source-map        # Generate a source-map sidecar (.md.map)
echo "Hello {{name}}!" | mds build -         # Compile from stdin → stdout
mds build src/                             # Compile every non-partial .mds in the tree (next to source)
mds build src/ --out-dir dist              # Mirror subtree: src/a/b.mds → dist/a/b.md (or .json)
mds build template.mds --manifest ship.json
mds build . --out-dir dist --manifest ship.json
mds build template.mds -o - --manifest ship.json
mds build template.mds --variant baseline --out-dir dist
mds build template.mds --all-variants --out-dir dist --manifest ship.json
```

**Variants.** Use `--variant <NAME>` to select variants from `mds.json` (§7.8).
Repeat the flag to select more than one. Use `--all-variants` instead to select every variant.
A plain build does not apply variant values. See `plain_build_uses_the_base_output_and_ignores_variant_values`.

A variant build needs `--out-dir <folder>` or `build.output_dir`.
The build puts each variant below `<out>/<variant>/` and keeps the source subtree in directory mode.
For a file input with one selected variant, `-o <file>` or `-o -` can set the output instead.
A directory input or a selection of more than one variant does not accept `-o`.
These option errors report `mds::invalid_options` and exit 2 before a compile, a network request, or a write.
See `all_variants_build_below_the_configured_output_dir`,
`repeatable_flags_build_each_selected_variant_below_the_cli_output_dir`,
`one_variant_refuses_an_implicit_output_folder`,
`multiple_variants_require_a_directory_and_refuse_an_explicit_file`,
`variant_directory_build_refuses_an_explicit_output_file`,
`one_variant_accepts_an_explicit_output_file`, and `one_variant_accepts_stdout_for_a_file_input`.

Variant `vars` override `--vars` values. Either CLI flag, `--set` or `--set-string`, can override a variant value.
If both flags specify the same key, the command reports `mds::var_conflict` and exits 1 before a compile or write.
This rule applies to plain builds, variant builds, and `mds diff`.
See `variant_values_override_the_file_and_each_flag_overrides_the_variant` and
`variant_build_rejects_a_key_in_both_flags_before_compile_or_write`.
Stdin with either variant flag and an unknown variant name give exit 2 before a compile.
`--all-variants` with no variants gives exit 2, except that `--locked` checks for removed variants (§7.12).
See `stdin_and_unknown_variant_names_fail_before_any_compile`, `all_variants_needs_at_least_one_variant`,
and `lock_reports_added_and_removed_variants_without_writes`.

**Subset rule.** For a variant build with `--manifest`, a configured `build.manifest.path`, or `--locked`,
use `--all-variants`. In these cases `--variant` gives exit 2 before a compile, even if it names every variant.
See `named_variants_refuse_manifest_and_lock_modes_before_any_compile` and
`all_variants_record_each_output_and_refresh_the_configured_manifest`.
These build tests are in [`cli_variants.rs`](crates/mds-cli/tests/cli_variants.rs).

**Directory mode** (`mds build <dir>`):

With `--locked`, use the rules in §7.12 instead of the write and cleanup rules below.
A lock check can report a removed output if the directory contains no sources.
See `locked_directory_does_not_remove_a_stale_output` and `a_removed_output_key_is_not_opened`.

- Compiles every non-partial `.mds` file in the tree (recursively).
- `_`-prefixed files are partials and are skipped (not compiled to output).
- Symlinked files and symlinked directories inside the tree are skipped.
- The directory argument itself is checked before the walk, by the same rule in `mds build`, `mds check`, `mds fmt`, `mds lint` and `mds watch` (#413), each failure `mds::io`, exit 2, naming the directory as typed: one whose final component is a symlink — typed with or without a trailing `/` or `/.` — is refused (`directory argument must not be a symlink: "<dir>"`); the filesystem root as the directory to walk is refused, whatever spelling reaches it — `/`, `/..`, or `.` in a working directory of `/` (`directory argument must not be the filesystem root: "<dir>"`) — while a root working directory still serves `-` (stdin) and a file argument (#371); and a forbidden path character in it, as typed or in its canonical form, is refused (§4.6). `.`, `./`, `..` and `sub/..` are the directory they resolve to, and `link/..` — which names no link — is accepted as the directory the operating system resolves it to (on Unix, the one above the link's target). `mds watch` walks the directory argument as typed for as long as it runs, so before every compile below it, it checks that the argument still resolves to the directory it watches; once it does not — a symlink on it, such as the link of `link/..`, retargeted — the rebuild is refused (`mds::io`, `watched directory now resolves to a different directory: "<dir>"; restart mds watch to follow it`) and nothing is written. It checks each source's own path the same way: once a directory below the argument is replaced by a symbolic link — which the walk skips, but a rebuild of a source it already knows would follow — that source's rebuild is refused (`mds::io`, `watched file now resolves to a different file: "<dir>/<path below it>"; restart mds watch to follow it`) and nothing is written. When the working directory `mds watch` was started in is deleted and recreated at the same path, it moves back into it before the next rebuild, so `.`, like any path typed relative to it, resolves again.
- Output extension per file is intrinsic (`.md` or `.json`).
- With `--out-dir <out>`, mirrors the source subtree under `<out>/`; without it, writes next to source. A source that is not under the build root (not reachable for a walked tree; defence in depth) is written flat as `<out>/<stem>.<ext>` with a warning naming both paths; the warning is not suppressed by `--quiet`.
- `-o` is rejected for a directory input.
- After the [directory read checks](#directory-build-and-watch-read-checks), a compile or write error can fail one file without a stop to the run. The summary counts built and failed files. If all files succeed, `--quiet` suppresses it. A template error gives exit 1. An I/O error gives exit 2. A resource limit gives exit 3. A token budget breach gives exit 5. The highest rank wins (§7.9). See `directory_budget_breach_leaves_other_outputs_but_no_manifest` and `directory_template_error_outranks_a_budget_breach` in `crates/mds-cli/tests/cli_tokens.rs`. Directory runs of `mds check` and `mds fmt` use the same failure classes, except for the token budget. For `mds lint`, see §7.5.
- A source path with a forbidden character (§4.6) gives `mds::io` and shows the escaped name. If the static graph check refuses that source, the build or watch batch writes and removes nothing. `mds watch` stays live. Directory `mds check`, `mds fmt` and `mds lint` still process the other files and exit 2.
- When the directory contains no `.mds` files at all, exits 1 with `no .mds files found in <dir>; nothing was built` on stderr — emitted even under `--quiet`, like the all-excluded diagnostic — so an empty tree cannot pass a CI gate silently. (Changed in v0.4.3; previously exited 0.) `mds watch <dir>` is unaffected: it starts on an empty tree and compiles files created later.
- When the directory contains `.mds` files but every one of them is a `_`-prefixed partial, exits 1 with `<n> .mds file(s) found in <dir> but all are _-prefixed partials; nothing was built` on stderr — emitted even under `--quiet`, the same bypass as the two diagnostics above. (Changed in v0.4.3; previously `0 built, 0 failed`, exit 0.) `mds fmt <dir>` and `mds lint <dir>` are unaffected: they format and lint partials, so a partials-only tree is real work for them. `mds watch <dir>` is unaffected: it still starts.
- **Stale-flip cleanup**: when a file's kind changes (e.g., markdown → messages), `mds build` looks at the old kind's output of the name it just wrote — `out/a.b.md`'s is `out/a.b.json`, never one named from the source, so `a.b.mds` never touches `a.mds`'s `out/a.json` or `out/a.md` — in every output of an out-dir (`--out-dir` or `build.output_dir`), and beside the source at none (#160): there that name can be a hand-written file or another source's output — `a.b.mds` and `a.mds` both name theirs `a.md` or `a.json` beside them — so a build beside its sources never removes, or warns about, an output it wrote. A stale `.json` is removed only while it holds exactly what mds writes for a messages output: read no further than 10 MiB, parsed as an array of messages each with exactly `role` and `content`, and written back the way a messages output is written to the same bytes; then it is removed below its anchor and only as a regular file (see **Removals** below). A stale `.md` is never removed — nothing in Markdown shows that mds wrote it. Anything else at that name — a `.json` holding other bytes, a symlink, live or dangling, a directory, a FIFO — and every stale `.md` is kept, with one warning naming it as its output is named (`warning: kept stale output <path>: not proven to be written by mds`, `warning: kept stale output <path>: mds never removes a Markdown file`; none under `--quiet`), and the exit is unchanged; a partial, which has no output, looks at nothing. A stale `.json` that cannot be read, and one shown to be mds's whose removal fails or is refused, is an error, not a warning: it is reported as `mds::io` and the run exits 2, though the file itself was built and is not counted as failed (#157). The proof is the content: a file holding exactly a messages output, copied there by hand, is removed as mds's own. `mds watch` removes the old-kind output only by the rule in **What `mds watch` removes** below, in file and directory mode alike, and reports one it cannot remove as a warning.
- stdin (`mds build -`) with `--out-dir`: the fallback output name is `output.md` (markdown) or `output.json` (messages).

**Options:**

| Option | Description |
|--------|-------------|
| `-o, --output <PATH>` | Output file path, or `-` for stdout. Mutually exclusive with `--out-dir`. Rejected for directory input. Warns if the extension contradicts the template kind — once the write is certain, so not for an output refused as the entry file itself (#425). A path carrying a forbidden path character (§4.6) is refused before any input is read (`mds::io`, exit 2). A relative path is resolved against the working directory, so when that cannot be determined — deleted while the shell is still in it, say — it is refused before any input is read (`mds::io`, exit 2, `cannot determine current directory: <reason>`, #390); so is `-o -` with `--source-map --inline`, whose map's `sources` are relative to the working directory. A value that is not valid UTF-8 is refused before any input is read, as `--out-dir` is (`mds::io`, exit 2, `-o/--output is not valid UTF-8: "<value>"`, #390). |
| `--out-dir <DIR>` | Output directory. Mirrors subtree (dir mode) or writes `<stem>.<ext>` inside it (file mode). Created if absent, when the output is written — never for an output refused as the entry file itself (#425). A path carrying a forbidden path character (§4.6) is refused before any input is read (`mds::io`, exit 2), as is a path that is not valid UTF-8 (`--out-dir is not valid UTF-8: "<value>"`, #390) and a relative path when the working directory cannot be determined (`cannot determine current directory: <reason>`, #390) — never resolved against `.` instead. |
| `--manifest <PATH>` | Set the manifest path instead of `build.manifest.path` (§7.12). Write the manifest, or read it with `--locked`. Use a file path, not `-`. For stdin or `-o -`, use the flag to select a manifest. See `manifest_status_names_the_path_as_typed_or_below_the_config_as_reached`, `refuses_dash_and_a_config_only_path_for_stdout`, `stdout_and_stdin_record_exact_bytes_and_stdin_data_reads`, and `locked_reads_the_configured_manifest_unless_the_flag_sets_the_path`. |
| `--locked` | Check the build and its outputs against the manifest (§7.12). Do not write build output, sidecars, the manifest or cache files. Do not use `--allow-methods`. If you use `--cache`, also use `--offline`. See `cached_lock_keeps_all_bytes_and_times`, `locked_stdout_compares_the_rebuild_without_writing_stdout`, and `lock_refuses_effect_methods_and_cache_without_offline`. |
| `--variant <NAME>` | Build a named variant from `mds.json`. Repeat the flag to select more than one. Do not use it with `--all-variants`. See **Variants** and **Subset rule** above. |
| `--all-variants` | Build every variant from `mds.json`. Use this option for a variant manifest or lock check. See **Subset rule** above. |
| `--tokens` | Report an approximate token count for each output on stderr. See **Token estimates** below. |
| `--vars <FILE>` | JSON file with runtime variable overrides. A key repeated at any depth warns with its dotted/bracketed path (e.g. `x.a`, `x[2].a`); the last value wins. |
| `--set KEY=VALUE` | Set a single variable. Repeatable. Values are coerced to boolean, number, null, or array when possible. Repeating a key emits a warning; the last value wins. |
| `--set-string KEY=VALUE` | Set a single variable as a **string**, bypassing type coercion. Repeatable. Use when the value must remain a string (e.g. a numeric-looking ID). Repeating a key emits a warning; the last value wins. |
| `--source-map` | Generate a source-map sidecar (`<output>.map`, e.g. `-o out.md` → `out.md.map`). Ignored for messages-mode templates (a warning is emitted and no source map is produced). Conflicts with `--no-source-map`. Also enabled globally via `build.source_map = true` in `mds.json`. |
| `--no-source-map` | Disable source-map generation. Overrides `build.source_map = true` in `mds.json`. Conflicts with `--source-map`. |
| `--inline` | Embed the source map as a data-URI comment in the compiled output instead of a sidecar. Requires `--source-map`. |
| `--embed-sources` | Embed full source text in `sourcesContent[]`, with [MDS comments](#comments). With `--inline`, the map goes in the output file. Requires `--source-map`. |
| `-q, --quiet` | Suppress status messages on stderr on a successful run. The directory-mode summary is suppressed on a fully-successful run; it is still emitted when any file fails. (The directory-depth warning is emitted regardless of `--quiet`. `--quiet` suppresses the warning that keeps a stale output or sidecar; one that cannot be read or removed is an error, and `--quiet` never suppresses an error.) |
| `--allow-net <ORIGINS>` | Send the requests of URL data entries to these origins (§4.12 "Network access"). A comma-separated list of 1 to 64 allow items: `host`, `host:port`, `https://host[:port]` or `http://host:port`. Without this flag the network stays off, whatever `mds.json` holds, and a URL entry with no runtime value fails with `mds::network_denied`. A refused item fails with `mds::invalid_options` (exit 2) before the compile starts: `--allow-net item "<item>": <reason>`. |
| `--allow-net-imports` | Let the URL entries of imported modules and `@extends` bases send. Requires `--allow-net`. |
| `--secret NAME=env:VAR@ORIGIN` | Give the host secret `NAME` with the value of the environment variable `VAR`, for requests to the `https` origin `ORIGIN` only (§4.12 "Network access"). Repeatable, at most 16. Requires `--allow-net`. A message names the index, `NAME` and `VAR`, never the value or the flag text: for example `--secret[0] "TOKEN": the environment variable API_TOKEN is not set` (`mds::invalid_options`, exit 2). In a directory build, each `.mds` file of the tree that is not a partial compiles as its own entry module with the same network flags, so each such file can use the secret header form (`{secret: NAME, prefix: …}`). |
| `--tls-root <FILE>` | Add the certificates of a PEM file to the trust roots. Repeatable. Requires `--allow-net`. A forbidden path character and a final symlink are refused, and the file must be a regular file of at most 1 MiB (`mds::io`, exit 2; a larger file is `mds::resource_limit`, exit 3). A file that is not PEM, holds no certificate or holds a root that is not a valid trust anchor fails with `mds::invalid_options` (exit 2) and names the file. |
| `--allow-methods <METHODS>` | The method grant (§4.12 "Network access", "Methods"): let the URL entries of the entry module send these effect methods. A comma-separated or repeated list of 1 to 5 of `POST`, `PUT`, `PATCH`, `DELETE` and `OPTIONS`, each named once, in upper case. `GET` and `HEAD` need no grant. Requires `--allow-net`. A refused list fails with `mds::invalid_options` (exit 2) before the compile starts, and the message names the flag and at most one item: for example `--allow-methods item "TRACE": expected POST, PUT, PATCH, DELETE or OPTIONS` or `--allow-methods: GET and HEAD need no method grant`. |
| `--allow-repeated-methods` | Let a directory or variant build send the methods of `--allow-methods`. The flag has no effect on a plain single-file or stdin build. Requires `--allow-methods`. See **Network access** below. |
| `--strict-origins` | The strict origin option (§4.12 "Network access", "Strict origins"): refuse a request with a secret header or an effect method that references a runtime value or a URL entry of another origin. Requires `--allow-net`. |
| `--cache` | Use the disk response cache for eligible URL entries with a cache rule (§4.12). Off by default. Requires `--allow-net`. |
| `--refresh` | Skip cache entries from before this run. Requires `--cache`. Conflicts with `--offline`. |
| `--offline` | Use fresh cache entries and send no requests. Requires `--cache`. Conflicts with `--refresh`. |
| `--cache-dir <DIR>` | Use this folder for entries instead of the per-user folder. Requires `--cache`. |

An invalid combination of these flags is a usage error (exit 2).
See `build_help_lists_the_cache_flags_and_an_example` and
`cache_flags_require_their_grants_and_offline_conflicts_with_refresh` in
`crates/mds-cli/tests/cli_net.rs`, and `tooling_refuses_each_cache_flag_after_a_valid_build`
in `crates/mds-cli/tests/cli_cache.rs`.

**Token estimates** (`--tokens`). For each compiled main output, `mds build` writes
`Tokens: <output> ~N (approximate: UTF-8 bytes / 4)` to stderr, even with `--quiet`.
For output to stdout, the report uses the label `stdout`. It adds nothing to stdout.
The estimate divides the final main output's UTF-8 byte count by four and rounds up.
This includes the serialized messages JSON or an inline source map, but not a separate `.map` sidecar.
The estimate is not a model token count. For the budget, see §7.8.

See `quiet_stdout_prints_only_the_output_and_reports_utf8_bytes_on_stderr`,
`directory_reports_once_per_main_output_and_counts_serialized_messages`,
`inline_map_counts_as_part_of_the_main_output`, and
`budget_breach_keeps_old_output_and_does_not_write_a_sidecar_or_manifest`
in `crates/mds-cli/tests/cli_tokens.rs`.

**Network access** (`--allow-net`):

- `mds build` sends the requests of URL data entries only with `--allow-net`. The `network`
  section of `mds.json` (§7.8) can only narrow the flags. `mds watch`, `mds check`, `mds lint`
  and `mds fmt` have no network flags, so the parser refuses them there, and they send nothing.
- Each compile runs step compiles (§4.12 "Step compiles"). A round sends its requests in groups
  of at most 8 at a time. Each request is sent once, with no retry. One 30 s deadline binds the
  network work of a compile from its first send, and one run sends at most 512 requests over all
  of its files (§4.1 "Network limits"). A directory build uses one grant and one count for all of
  its files. Stdin builds send too.
- A directory or variant build is a repeated build (§4.12 "Network access", "Repeated builds").
  This includes a build of one variant. Without `--allow-repeated-methods`, an effect request
  fails at `repeated-build` and the run does not send it. With the grant, one session serves all files
  and variants, so the run sends an unchanged effect request once. For variants, see
  `all_variants_share_one_effect_send_and_need_the_separate_grant` in `crates/mds-cli/tests/cli_variants.rs`.
  Each compile handles its own cache entries. A budget breach does not store that compile's response.
  See `a_budget_breach_discards_its_cache_response_and_the_next_variant_can_store_it`.
- The sender ignores the proxy environment variables (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`,
  `NO_PROXY`, in upper or lower case). It uses TLS 1.2 or 1.3 and always checks the certificate. The
  trust roots are the Mozilla list and the `--tls-root` files, never the roots of the system or
  of the environment.
- A refused request fails with `mds::network_denied`, and a failed send with `mds::network`, both
  exit 2 (§4.12 "Errors of a request"). The run prints no request text.

Tests: `crates/mds-cli/tests/cli_net.rs` (`no_flag_opens_no_connection_whatever_mds_json_allows`,
`mds_json_can_only_narrow_the_flag`, `a_redirect_to_an_unlisted_origin_fails_with_no_connection`,
`an_echoed_secret_stops_the_chain_and_tls_needs_the_host_root`,
`an_unlisted_origin_is_denied_and_no_answer_is_a_network_failure`,
`an_imported_url_entry_needs_the_import_opt_in`, `proxy_variables_change_no_target`,
`stdin_and_directory_builds_send`, `tooling_never_sends_and_refuses_the_network_flags`,
`an_effect_method_needs_the_method_grant`,
`an_effect_request_follows_no_redirect_and_is_not_sent_again`,
`an_effect_request_waits_for_the_other_requests_of_its_level`,
`strict_origins_refuse_a_cross_origin_effect_request_before_any_send`,
`an_effect_method_in_an_imported_module_is_refused`,
`a_refused_method_grant_names_the_flag_and_one_item_at_most`,
`a_directory_build_sends_an_unchanged_effect_request_once_with_the_separate_grant` and
`a_request_body_value_never_reaches_stderr_or_stdout`), and `watch_never_sends_an_effect_request`
in `crates/mds-cli/tests/cli_watch.rs`.

**Output path resolution** (precedence order, highest first):

1. `-o -` → stdout
2. `-o <path>` → exact path (extension determined by caller; compiler warns on mismatch)
3. Stdin input with no `-o`/`--out-dir` → stdout
4. `--out-dir <dir>` → `<dir>/<stem>.<ext>` (file mode) or `<dir>/<rel/path>.<ext>` (dir mode)
5. `mds.json` `build.output_dir` → `<config_dir>/<output_dir>/<stem>.<ext>`
6. Default → `<source_dir>/<stem>.<ext>`

In all paths, `<ext>` is `md` for Markdown templates and `json` for messages templates.

**Status lines.** `Compiled to`, `Source map written to` and `Removed stale map` name each file as the user named it, never by a canonical or absolute path they did not type (#390). Under route 4 the output is named below `--out-dir` exactly as typed — `mds build src --out-dir out` prints `Compiled to out/a/b.md`, an out-dir reached through a symlink is named by the link, and an absolute one is shown as typed; in directory mode without it, below the directory argument as typed (`src/a/b.md`). Under route 5 it is named below the directory the input reached `mds.json` by, one `..` per step up, as a config error names `mds.json` itself: `mds build page.mds` prints `Compiled to ./dist/page.md`, `mds build src` with `mds.json` beside `src` prints `Compiled to src/../dist/b.md`. Routes 2 and 6 name the output by the path they build from what was typed (`-o out.md` → `out.md`, `mds build page.mds` → `./page.md`). The warning that `build.source_map` has no effect when writing to stdout names that `mds.json` the same way (`warning: source_map in ./mds.json has no effect …`), and an output directory that cannot be created is named as its output is. `mds watch` announces the entry and the directory argument as typed — `Watching page.mds`, `Watching directory .`, an auto-detected entry by its file name — though it matches the events it watches for against their canonical paths, and names each output the same way in these lines: the startup `Compiled to`, a rebuild's `Recompiled` (`Recompiled ./page.md (0 deps) in 3ms`; `Recompiled <stdout> …` under `-o -`) and `Wrote an empty output: ./page.md` and, in directory mode, a deleted source's `Removed <output> (source deleted)` and the warning that it could not be removed. The text of an error writing an output, of the error or warning that a stale output of the other kind could not be removed, and of the warning that keeps one, names the output as these lines do, in `mds build` and `mds watch` alike, and the cause after it names no path (§7.10). An output beside its source is named beside the entry as typed in file mode (`mds watch page.mds` → `./page.md`) and below the directory argument as typed in directory mode (`mds watch .` → `./a/b.md`). The file name file mode derives from the entry — beside it, below `--out-dir` or below `build.output_dir` — is the entry's as the filesystem resolves it, which can differ from the name as typed, and so from the one `mds build` derives, for an entry typed in another case than its name on a case-insensitive volume or by a Windows short name (`mds watch PAGE.mds` → `./page.md`, where `mds build PAGE.mds` prints `./PAGE.md`). The table in §7.10 lists these lines with the tests that pin each.

A route that fails to resolve — route 5 with a `build.output_dir` that is absolute or contains `..` (§7.8) — is refused by `mds build` and `mds watch` alike (`mds::io`, exit 2, `mds.json output_dir '<dir>' must be a relative path` or `mds.json output_dir '<dir>' must not contain '..' components`), and nothing is written. `mds watch` resolves its route once, at startup, and every rebuild writes where it resolved, so it refuses such a route at startup, in file and directory mode — in file mode whether or not the startup compile succeeds (a failed compile is reported before the refusal; without `-o` the route of each kind is resolved, whichever kind the startup compile produced, and every rebuild takes the route of the kind it compiles to — after a failed startup compile, which leaves the kind unknown, and when an edit changes the kind, then writing there only as **What `mds watch` writes after a change of kind** below allows — unless that route is refused as the entry itself (below), #257, #160) — and never falls back to stdout: under `mds watch`, only `-o -` writes to stdout. A relative `-o` or `--out-dir` is resolved against the working directory, which must exist: when it cannot be determined, `mds build` and `mds watch` alike refuse the run before any input is read (`mds::io`, exit 2, `cannot determine current directory: <reason>`) — `mds watch` at startup, in file and directory mode, where it used to report the failed write and fail again on every rebuild — and nothing is written; the location is never resolved against `.` instead (#390).

Whichever route resolves it, an output that is the entry file itself is refused before anything is written or any directory created — `mds::io`, exit 2, `output would overwrite the entry file: "<entry>"; write it elsewhere with -o <file> or --out-dir <dir>`, the entry named as typed (#425) — and without the `-o` extension-mismatch warning, which announces a write. The two paths are compared as the files they name, canonical with canonical, so another spelling of the entry — through `..`, a case variant on a case-insensitive volume, or a symlinked directory leading back to it — is the entry too. An output whose directory does not exist yet is resolved as the write will create it: a created directory is a plain one, so `-o newdir/../page.md` is `page.md`, and a symlink after the `..` is followed; a symlink at the output path itself is refused by the write (below), and a hard link to the entry is another name for it, not the entry's path: one to a `.md` entry that declares `type: mds` names an MDS module, and either is a file the run reads, which the write refuses (below) — on Windows, which compares paths, one to a `.mds` entry is replaced by the rename, so it is written and the entry keeps its content. Route 6 reaches the entry for a `.md` entry that declares `type: mds` and compiles to Markdown, as do routes 4 and 5 naming the entry's directory; route 2 can name any entry. `mds watch` in file mode refuses the same output at startup (exit 2) and, on a rebuild, reports the refusal and keeps watching. Directory mode compiles only `.mds` files, whose outputs are `.md` or `.json`, so no output there is its own entry.

**Checks at the write (#425).** `mds build` and `mds watch` refuse to write a compiled output or `.map` sidecar over an MDS module — a `.mds` file, or a `.md` file whose frontmatter declares `type: mds` (§10.2), either of which a template can import — nor over a file the run reads: the entry, the modules its compile imported, the data files its compile read (§4.12), the `--vars` file and the `mds.json` in force — and, in directory mode, also the `mds.json` nearest each source, the one `mds build <source>` would hold in force, which a directory run never reads but never writes over either (so `mds build .` refuses `sub/mds.mds`'s messages output `sub/mds.json` as `mds build sub/mds.mds` does). The inputs for this check also include pages and indexes the compile reads. In directory mode, this check uses the source's own inputs, the `--vars` file and the `mds.json` files named above. So `mds build chat.mds --vars chat.json`, whose messages output is `chat.json`, a messages template `chat.mds` whose data entry reads `./chat.json`, and `mds.mds` beside `mds.json` are refused (for data files: `build_never_writes_over_a_data_file_it_reads` in `crates/mds-cli/tests/cli_data.rs`, with the default output and with `-o`; `directory_build_never_writes_over_a_data_file_its_source_reads` in the same file, for a directory build; `watch_never_writes_over_a_data_file_its_entry_reads` in `crates/mds-cli/tests/cli_watch.rs`), as is `-o` naming a module the template imports and `-o` naming any `.mds` file, imported or not (only `-o` can name one: no other route ends in `.mds`). An output whose own frontmatter declares `type: mds` — a template that generates a module — is a module itself and may replace one: it rewrites its own output in `mds build` and `mds watch` alike, and replaces a module written by hand at its output path the same way. It is judged by its text, as the file at the output path is, and is still never written over a file the run reads. A generator can replace a module that another source of the same directory run imports. See [Directory build and watch read checks](#directory-build-and-watch-read-checks). Just before the rename (below), the file at the output path is looked at in the directory the write is in, without following a symlink. A regular `.mds` file there is a module by its name alone — mds-core imports any `.mds` file — and is never read. A regular `.md` file there (each extension taken in any case: on a case-insensitive volume `-o LIB.MD` names the file `lib.md`, and `-o LIB.MDS` the file `lib.mds`) is read as opened in that directory — on Unix from the descriptor the write walked to, never by path; on Windows by path — past its first line only when that line is a frontmatter fence, and then no further than the end of its frontmatter (the first `---` after it that begins a line — all the module check looks at), nor than 10 MiB: a fence that does not close by then is no module; one that cannot be read is refused (`cannot write <path>: cannot tell whether it is an MDS module: <cause>`, the read's cause last), since nothing tells it is no module. Any regular file there is compared with each file the run reads, looked up by its path at that moment, so a file an editor has replaced since it was read is the one compared: on Unix by device and inode, so a hard link to one of them is that file; on Windows, whose standard library gives no file index, by canonical path, so a hard link to one is another file there and is written over by the rename (the other name keeps its content); a target whose canonical path cannot be had, but that is not gone, is refused there with the cause, as a look that fails is on Unix. On Windows the file at the output path is judged by the name of the file it opens: Windows drops the dots and spaces a path's last component ends in, so `-o "lib.md."` and `-o "lib.md "` write `lib.md` and are judged as `lib.md`; an output whose file name holds a `:` — NTFS stream syntax, so `-o "lib.mds::$DATA"` names the file `lib.mds` itself and `-o "lib.md:x"` a stream of `lib.md` — is refused there before anything is written (`cannot write <path>: invalid filename`), as is any write, rewrite or removal of such a name (on Unix a `:` is an ordinary character). A module is refused `cannot write <path>: refusing to replace an MDS module (an output that declares type: mds is a generated module, and is rebuilt from its source)` — the way out, which an `mds::io` error has no help line of its own to carry, ends the cause — a file the run reads `cannot write <path>: refusing to replace a file this run reads` — `mds::io`, the path as its `Compiled to` line would name it — and the file is left as it is, with no temporary file left behind. The refusal comes at the write, after the directories the write needs have been made, and removes none: `-o nd/../lib.md`, with `nd` not there yet and `lib.md` a module or a file the run reads, is refused and leaves an empty `nd`, except on Windows, which resolves `..` in a path by its text, so that `nd` is never made (the entry's refusal, above, comes before any directory is made). `mds build` given a file exits 2; given a directory it goes on with the other sources and exits 2; `mds watch` reports the refusal at startup or on the rebuild, in file and directory mode, and keeps watching — a refused write is retried by the next rebuild of that source, and does not change how the session ends (§5 "Streams and I/O failures"). The refusal comes at the write, after the `-o` extension-mismatch warning, which is printed as before. An unmarked `.md` file does not count as a module at the write. The check errs toward keeping a file: a `.md` file whose frontmatter declares `type: mds` is refused even when no import could load it — its frontmatter is not valid YAML, its closing line is `----`, it is larger than the 10 MiB a module may be, or it is not valid UTF-8 (judged with each invalid byte replaced) — since it declares itself a module, and replacing it would lose it. A module or a file the run reads put at the output path in the instant between that look and the rename is replaced.

**Output writing.** Compiled outputs and `.map` sidecars written by `mds build` and `mds watch`, `.mds` sources rewritten by `mds fmt` and `mds lint --fix`, and the starter file written by `mds init`, are written to a temporary file in the target's directory and then renamed over the target: on a local filesystem a crash or kill of the run, or a full disk, never leaves a truncated file behind (excepted, on a filesystem without hard links: `mds init` without `--force`, §7.6, and `mds watch`'s write of a source's output after a change of kind, below — each is written in place into a file created exclusively, which a crash or kill while it is written can leave partly written; a write that fails, a full disk included, removes that file again while its name is still the file it created). A network or FUSE filesystem can report a full disk only when the file is closed, which the write does not check: there a compiled output, a sidecar or the starter file — which are not synced (below) — can be renamed into place truncated. Every write is made below an **anchor** — the parent of a file argument or of `-o`, `--out-dir`, a directory argument's root, or, for `build.output_dir`, the directory that contains `mds.json` — which is resolved by path, so a symlinked anchor the user named is followed (a symlinked directory argument is refused before anything is written). The parent of a file argument or of `-o`, and a single file's `--out-dir`, are resolved as typed; a directory-mode `--out-dir`, and the entry's directory or the directory argument of `mds watch`, are resolved once, when the run starts, so a symlink among them is followed to where it pointed then. `mds watch` holds its out-dir — `--out-dir`, or `build.output_dir` below the directory that contains `mds.json` — to the directory it resolved at startup: before each write below it, the path as typed (for `build.output_dir`, the directory `mds.json` was reached by) is resolved again as the write would create it, and when it now leads to a different directory — a symlink on it retargeted, or the out-dir replaced by a link — the write is refused (`cannot write <path>: the output directory now resolves to a different directory; restart mds watch to follow it`), nothing is written, and watching continues (#160). The check goes by path, and so does the write's open of its anchor, so the check also finds the directory the write is anchored at — the out-dir, the nearest directory above it once it has been deleted (the out-dir is then created below that one without following a symlink), or, for `build.output_dir`, the directory that contains `mds.json`, below which `build.output_dir`'s own directories lie, where a link, one put in place of the out-dir included, is refused as below — and the write refuses an anchor it opens that is another directory, and one gone by then, which it does not make again, in the same words: on Unix it compares the directory it opened, so a link swapped onto the path between the check and the write is refused, not followed. A deleted out-dir is created again by the next write below it, and another directory made in its place is written into; neither holds the outputs the session wrote, so a rebuild writes its output there even when it has not changed (a directory made where the old one was can be taken for it: on Windows, which tells the two apart by their creation time alone, one made under the same name moments after the old one moved away, and on a Unix filesystem that keeps no birth time, one given the deleted directory's inode number). `build.output_dir` is the repository's, not a path the user typed: its own directories lie below the anchor. Nothing below the anchor is followed (#160): a directory between the anchor and the target that is a symlink — planted before the run, swapped in while it runs, or committed as `build.output_dir` — is refused, naming the file as the user knows it and, after the cause, that directory (`cannot write out/sub/x.md: refusing to follow a symlink at out/sub`), and so is a symlink at the target, live or dangling (`cannot write <path>: refusing to replace a symlink`); nothing is written through either, and the link is left in place. A symlink that appears at the target while the write runs is replaced by the rename, never written through. `mds build` and `mds watch` create a missing anchor, by path — one that is a symlink leading nowhere is reported as a missing directory, and nothing is created — and the directories below it; `mds fmt`, `mds lint --fix` and `mds init` create no directory. On Unix the walk below the anchor goes from one open directory to the next without following a symlink, and the temporary file is created, given a replaced file's permission bits (below) and renamed in the last one. On Linux each directory on the way, the anchor included, is opened for search alone, so a directory the user may write to and search but not list (mode `-wx`, a drop box) takes a write, as it did before #160; other Unix systems, which offer mds no such open, open each to read, so there such a directory refuses the write (`cannot write <path>: Permission denied (os error 13)`). **Windows residual:** Windows has no such walk in the standard library: each directory below the anchor is checked and refused when it is a symlink or a junction (another reparse point, such as a cloud-sync placeholder, is written to), and the write then goes by path, so a directory replaced by a link between that check and the write — by another process, during the write — is followed; the anchor `mds watch` checked is compared by path there, just before that walk, so a link swapped onto the out-dir's path after the comparison is followed too. Because the output is created as a sibling temporary file and renamed into place, the destination must be a regular-file path inside a writable directory: on Unix a device file such as `/dev/null`, a FIFO or a socket at the target is refused without being opened (`cannot write <path>: not a regular file`) and left in place — write to stdout instead — and a target that names a directory, an existing one or a path ending in a separator such as `-o dist/`, is refused, leaving nothing behind. Source rewrites (`fmt`, `lint --fix`) are additionally fsynced before the rename — on Apple platforms with a full flush of the drive's cache (`F_FULLFSYNC`), and with a plain `fsync` on a filesystem that refuses that, such as some network volumes — and on Unix their directory after it, where the filesystem can sync a directory (one that refuses it does not fail a rewrite that landed). A file argument's rewrite syncs its directory as it lands; a directory run — `mds fmt <dir>`, `mds lint --fix <dir>` — syncs each directory once, when it is past the last of its files there, and shows the `Formatted:` or `Fixed:` lines of the rewrites in it only after that sync, so a status line shown still means the rewrite is durable (§7.4, §7.5). A directory that cannot be synced otherwise — its sync fails, or it cannot be opened to read for it, as a directory the user may write to but not list cannot, so on Linux a rewrite there always comes to this — leaves the rewrite landed and said so: `<path> written, but its directory could not be synced: <cause>` is reported, `mds::io`, exit 2 — in place of the `Formatted:` or `Fixed:` line that names the file, for a file argument as in a directory run, once for each rewrite in that directory — and a directory run counts the file as what it now holds (#160). Compiled outputs, sidecars and the starter file rely on the rename alone — they are regenerable, and an unconditional fsync made directory-mode startup several times slower on macOS. Because the rename gives the target a new inode, a pre-existing target's hard links (other links keep the old content), ACLs, extended attributes, and owner/group are not preserved; permission bits are preserved on Unix — the read, write and execute bits alone, never a setuid, setgid or sticky bit, and only from a file the user running mds owns: a file another user owns, in a shared directory say, lends none, and the new file has the mode a new file is created with (`0666` narrowed by the umask) (#160). This is enforced for the CLI's write sites by `crates/mds-cli/tests/write_funnel.rs`. A write that fails is `mds::io`, exit 2 (#157), worded `cannot write <path>: <cause>` whichever step failed — an output directory that cannot be created included — with the path as the output's `Compiled to` line names it and the operating system's cause; so are the refusals above and a stale `.map` sidecar that cannot be read or removed. Output to stdout (`-o -`, or stdin input with no `-o`) is written and flushed at once: a reader that has gone away (a closed pipe) ends it without an error and the exit code stands; any other stdout failure is `mds::io`, exit 2.

#### Directory build and watch read checks

A directory build with `--locked` takes the [read-only lock path](#712-build-manifest) first and skips the checks below.
Other directory builds, directory-watch startup, and each directory-watch batch use this order:

1. MDS checks the static import graph before the first compile. It reads modules, imported pages and ancestor indexes.
   For collections it lists directories and checks index probes, but does not read candidate bodies for the listing.
   It keeps listed candidates, entered directories and index probes in distinct classes in the read set.
   It reads no local data entry file and sends no request. It combines the paths from all sources into one read set.
   See `preflight_lists_winners_without_reading_candidate_bodies` in `pages_walk.rs`.
   A watch batch checks its affected sources and uses the last read sets of sources outside the batch.
2. If any graph check fails, stops early, or gives no read record, the run or batch writes and removes nothing.
   The initial check keeps its error code, and a refused build reports zero built outputs. This also applies to projects with no pages.
3. MDS checks possible output paths against pages, read and absent index paths, listed candidates, entered directories and recorded read attempts.
   It applies the [walked-root rule](#walked-root-rule) to those paths too. A conflict gives `mds::io` (exit 2) before the first write.
   It includes the Markdown and messages targets, even when a source will produce only the other kind.
   For a build it also checks possible sidecars and the manifest target. Directory watch checks old outputs separately before removal.
4. A source whose Markdown target is a read module is a generator. MDS compiles generators against the modules on disk and holds their outputs in memory.
   MDS checks the import graph of each held module with all held texts in place of the disk files.
   A held output that is not a module or a failed proof gives `mds::io` before any output write.
   The proof can add module paths, but cannot add unproved pages, index reads, index probes, listed candidates or walked directories.
   If the proof adds a module read for a source, MDS checks whether another source in the run can write that module.
   If the initial check did not select that generator, MDS refuses the run with `mds::io` (build exit 2).
   The run writes and removes nothing.
   Build that generator first, or build in two runs.
   If a held module and one of its consumers have different project roots, MDS also refuses the run with `mds::io` (build exit 2).
   The run writes and removes nothing. Use the same project root for both, or build the generator first.
5. MDS publishes the checked generators first. The other sources compile against the modules then on disk.
   Each compile uses its own read set, not the run union. A consumer also uses the proofs of the generated modules that its graph check read.
   A compile refuses an unproved module, page, index, collection listing or candidate with `mds::io` before that access.
   A collection directory does not by itself admit a candidate. The refused compile writes no output.
   See `dir_build_collection_only_page_is_admitted` and `dir_build_collection_refuses_a_candidate_added_after_admission` in `dir_build.rs`.

A directory build of multiple variants combines the reads of all variants before any file write.
Each compile uses the read set for its own source and variant.
If a possible output would replace a module that the run reads, MDS refuses the build with `mds::io` (exit 2).
Build the variants separately if they need to replace such a module.

The merged read set can hold up to 100,000 paths and 32 MiB of path bytes.
The run can hold up to 64 MiB of generator output, with sidecars included.
MDS checks each cap before it adds to the set or hold. A cap refusal gives `mds::resource_limit` (exit 3) and writes nothing.

The preflight and compile each read and parse the source graph. The extra proof checks each held module once more.
Normal preflights can reuse a completed listing by canonical directory within the run. Each preflight still applies its own walk limits and root rules.
Proofs with held module text and compiles do not use that memo.
Each compile walks its collections again within the [shared operation limit](#okf-page-collections).
Generators that the initial check finds use the old module texts, also in a chain. The run does not stage ordinary outputs.
A later compile or write failure can leave earlier outputs in place. The live writer still checks that source's own inputs.
If another process changes a target after the run-wide path check, only the live writer's checks apply at the write.

##### Walked-root rule

For a single file, `mds build` and `mds watch` check file targets against the directories in the compile result.
Directory build and watch check possible targets against the collection roots from the run read set before the first write.
The check resolves the output path as the writer does. It refuses an unresolved target, a page candidate below a walked root,
or a target whose write would create a directory below such a root. This includes targets below a directory that does not yet exist.
For this rule, a candidate name ends in `.md` in any ASCII case, does not start with `.`, and is not `index.md` or `log.md` in any ASCII case.
Index read and probe paths have separate checks. See `build_refuses_collection_candidate_outputs`, `build_checks_the_collection_at_the_resolved_output_parent` and `collection_index_output_requires_an_explicit_root` in `cli_pages.rs`.

For each collection tree, admission adds distinct new targets in entered directories to the count of listed entries.
Directory runs count both Markdown and messages targets, even if a compile does not use one or fails later.
Single-file commands count the target for the compiled output. Build also counts applicable map and manifest targets.
Watch does not write source maps. A replacement of an existing file adds no entry.
If the total exceeds 10,000, admission gives `mds::resource_limit` before the first write of the run or rebuild.
A build or a file watch exits with code 3 for this error.
See `dir_build_collection_counts_possible_outputs_at_the_walk_cap` in `dir_build.rs` and `watch_collection_counts_possible_outputs_before_startup_writes` in `cli_watch.rs`.

**Private cache writes.** A response entry uses the same write path as a compiled output
and needs no sync. MDS syncs a new key and never replaces a key. On Unix, new
cache folders use mode `0700` and new files use mode `0600`, subject to the umask. A new
entry does not copy the permissions of the file it replaces. The `0600` mode also applies
if the key write must create the file in place. On Unix, the key must belong to the
effective user and have no group or other permissions. On Windows, the files take the
folder ACL instead. A cache build keeps its key and the entries it uses separate from its compiled outputs and sidecars.
The key location and checks are in §4.12 "Response cache".

**Removals.** A stale output of the other kind (stale-flip cleanup above, and its `mds watch` twin), a stale `.map` sidecar (a build of a file argument without `--source-map`, or with `--inline`; a directory run, which writes sidecars, does not look for one) and, in `mds watch`, a deleted source's output are removed below their anchor as a write is made there, and only once the file is shown to be the one to remove (#160). A file whose name the file system cannot hold — longer than a name may be there — is not there: there is nothing to remove, and nothing to report. Nothing below the anchor is followed: a directory between the anchor and the file that is a symlink is refused, naming the file and the link as the user knows them (`could not remove stale output out/sub/x.json: refusing to follow a symlink at out/sub`), and nothing is removed through it. A symlink at the file itself, live or dangling, is never removed, nor followed: mds writes none. A stale output of `mds build` keeps it with the warning a hand-written one gets (stale-flip cleanup above); a stale `.map` and `mds watch` refuse it (`refusing to remove a symlink`). Anything else that is not a regular file — a directory, a FIFO, a socket or a device — is left without being opened: a stale output of `mds build` and a stale `.map` keep the warning a hand-written one gets, and `mds watch` reports it (`not a regular file`). The warning for a stale `.map` that `mds build` keeps is `warning: kept stale map <path>: not proven to be written by mds` for a regular file that is not a sidecar mds wrote, and `warning: kept stale map <path>: not a regular file` for a directory, a FIFO, a socket or a device, the path as the map's `Removed stale map` line would name it, and none under `--quiet`. `mds watch` checks its out-dir before a removal below it as before a write, and refuses one the out-dir as typed now leads elsewhere from, in the same words (`the output directory now resolves to a different directory; restart mds watch to follow it`). On Unix the file is opened in the directory the walk reached, without following a symlink and never waiting on a FIFO, read by the check that proves it — a stale sidecar's first bytes, a stale `.json` of `mds build` whole (no more than 10 MiB), or in `mds watch` the whole of what the session wrote there — and removed from that directory only while its name is still the file opened, unchanged — the same device and inode, size, and modification and status-change times — looked at again just before the removal: a file put in its place after it was opened, and the same file written over after it was read, are left (`changed while it was checked`); only one put there, or an edit made, in the instant between that last look and the removal would be removed instead, as would an edit that keeps the file's size and times on a filesystem whose clock is coarser than the time between the read and the edit (one-second timestamps, say). **Windows residual:** each directory below the anchor is checked as for a write, and the file is then removed by path, so a directory replaced by a link between that check and the removal is followed; the file is proven, closed, and looked at again by path — the same size, and modification and creation times, or it is left (`changed while it was checked`) — before it is removed by its name, so a file put at that name after that look, or one with the same size and times, is removed in its place. In `mds build`, a stale `.json` output shown to be mds's, or a stale sidecar, that is not removed — refused below its anchor, a symlink at the sidecar, or the removal failed — and one that cannot be looked at or read are `mds::io`, exit 2 (`could not remove stale output <path>: <cause>`, `cannot read stale output <path>: <cause>`, `could not remove stale map <path>: <cause>`, `cannot read stale map <path>: <cause>`); in `mds watch` each of these is a warning, and watching goes on.

**What `mds watch` removes.** A watch session removes only an output it wrote itself for that source, and only while that file is unchanged (#160). When a source in a watched directory is deleted, the output the session last wrote for it and the other kind's output of the same name — found by the path the session wrote to, never derived from the source's name, so below an out-dir `a.b.mds`'s are `a.b.md` and `a.b.json`, never `a.md`, and a dependency outside the watched directory has none — are each removed, with `Removed <output> (source deleted)`, only if this session last wrote that file for that source and it still holds exactly the bytes it wrote there; a partial has no output and removes nothing. A source the session never wrote an output for — its compile, or every write, failed for the whole session — removes nothing either: a file where a write would put its outputs is kept, with the notice below. Beside their sources `a.b.mds` and `a.mds` both name their output `a.md` or `a.json`, so the session records for each file it writes the source it wrote it for: deleting one of the two never removes a file the session last wrote for the other. When a rebuild changes a source's kind — a template edited into messages, or back — and writes the new kind's output, the old kind's output the session last wrote for that source is removed by the same rule, without a status line, in file mode as in directory mode. A file the rule does not let it remove is kept, with one notice saying why: `Kept <output>: not written by this session` — a hand-written file, one an earlier session or `mds build` left, or one in an out-dir made since the session last wrote there — `Kept <output>: not written by this source` — one the session last wrote for another source — or `Kept <output>: changed since it was written`; `--quiet` prints none of them. The session keeps its record of a file it wrote until the file is removed, it writes another source's output there, or the source is deleted: a file kept because it was changed is told as changed each time, and restored to exactly the bytes the session wrote there it is the session's own again. A source unlinked and created again within one batch, as an editor's save, a branch checkout or `git stash` may do, is an edit and removes nothing. A source deleted while a rebuild is under way — found there by the rebuild, then gone before or while it is compiled — is a deleted source all the same: its outputs follow this rule, and no compile error is reported for it. The proof is the content: a file holding exactly the bytes the session wrote there, copied back by hand say, is removed as the session's own. An output named by an explicit `-o` is never removed.

In directory mode, removal after a source deletion or a change of output kind also uses the run read set and the walked-root rule.
Watch keeps a protected output even if its bytes match what the session wrote.
See `watch_collection_keeps_a_retired_candidate` in `crates/mds-cli/tests/cli_watch.rs`.
Watch prints `<output> kept: another source reads it` once for that path, unless `--quiet` is set.

**What `mds watch` writes after a change of kind.** When a rebuild compiles a source to the other kind than the output the session last wrote for it — a template edited into messages, or back — in file mode without `-o` as in directory mode, the output of the new kind is written only where nothing is, or over a file this session last wrote there for that source that still holds exactly the bytes it wrote (#160), whatever the source now compiles to — the same bytes included. The write gives its file that name only where nothing has it at that moment, so a file that appears after the session looked is not replaced either, and the session's own file is replaced only while it is still that file, unchanged. Anything else there — a hand-written file, one an earlier session or `mds build` left, one the session wrote for another source, one changed since the session wrote it, a symlink, a directory — is kept, with one notice, `Kept <output>: not written by this session; not overwritten`, `Kept <output>: not written by this source; not overwritten` or `Kept <output>: changed since it was written; not overwritten` (`--quiet` prints none of them); the old kind's output is kept as it was, nothing else is reported, and watching goes on. A file the session wrote there that it cannot read again — one whose mode no longer lets the user read it, say — is neither its own nor changed, as nothing tells which: the write fails, reported as any failed write is (`cannot write <path>: <cause>`, the read's cause), the file is left as it is, and watching goes on. The next save tries again: once the file is gone, the output is written, and the old kind's output removed by the rule above. The session's first write for a source — at startup, for a source created while it runs, or after a startup compile or write that failed — and every write under `-o`, which names the output whatever the kind, write over whatever is there, as `mds build` does.

**When a watched file is momentarily empty.** An editor that saves by truncating a file and then writing it leaves the file empty in between, and a rebuild in that moment would publish an empty output nobody wrote (#380). So at every `--debounce`, a rebuild that finds a watched file — the entry, a file it imports or includes, the `--vars` file, in directory mode any source of the directory or a dependency of one — empty where it last saw bytes is held: nothing is compiled, written or printed, and in directory mode the whole batch waits, other sources changed meanwhile included. The hold ends at the first rebuild that finds the file written, which then rebuilds once for what was written, or one second after the rebuild that first found the file empty, whatever events, truncations or ticks came meanwhile — that deadline never moves, and is kept under `--poll-interval 0` too; it is that hold's alone: once the hold has ended, a file found emptied again — by a later rebuild's look, or after the look of the rebuild that found the file written — starts a hold of its own, with a deadline of its own, one second after the rebuild that found it; a debounce window already collecting events when it comes finishes first, so the held rebuild can run later by at most that window's cap. If a previously non-empty file reads empty after the batch look, the same hold applies unless its deadline has ended. In directory mode, an empty read in preflight or in the `--vars` load holds the whole batch. If only a later compile reads the file empty, the hold applies to that source. The hold applies whether the read led to an error or not. The byte count that the read gave decides, not the file as it is when the rebuild checks: a save that ends between the read and the check is held too. A file the watcher has not seen with bytes — one the failing edit itself starts to import, say — holds nothing, and the failure is reported; and in directory mode a file the hold finds emptied is rebuilt with the batch that ends it, whether or not its own events came. A file that a held rebuild read empty stays among the files each rebuild looks at while the hold lasts, so the rebuild its own truncation event starts is held too, a file outside the directory that the source imported for the first time included. A source that drops an import of a file that is still empty waits as well, for that file to be written or for the deadline. A file truncated while a rebuild runs, after it looked — read whole before the truncation, or in directory mode not read by the batch — is still found emptied by the next rebuild, which is held; so is, in directory mode, the `--vars` file truncated while the session starts, after the startup read it. What the watcher compares with is taken before the files it describes are read, so no rebuild takes the empty file for the one it saw. A file still empty then is compiled as it is: an entry left empty is published as an empty output, an emptied `--vars` file is reported as the error it is, and an emptied import is compiled as it is — an `@include`d module gives an empty string with a warning (§4.8), and an import that no longer defines what the source uses is reported as any error is. A rebuild that writes an output empty over the non-empty one the session wrote there prints `Wrote an empty output: <output>` once (not under `--quiet`). A file empty when the session starts is compiled at once, and a file left empty after its hold is compiled at once on its next change.

**Data files in `mds watch`.** A data file that a compile reads (§4.12) is in its `dependencies`, and `mds watch` watches it as it watches an imported module. One edit of it gives one rebuild of each source that reads it, and a data file has no output of its own (`watch_rebuilds_once_when_a_data_file_changes` in `crates/mds-cli/tests/cli_watch.rs`).

**OKF pages in `mds watch`.** In file and directory mode, watch tracks imported pages and the `index.md` paths checked for a bundle root.
A page edit or a new index rebuilds its importers. An index that stays absent does not cause a rebuild.
When watch arms a directory, it compares each path with what each importer read or found absent.
Each read has its own modification time and size from the open file before its first byte read.
Thus a change between the read and the arm can cause a rebuild without a file event.
An edit that keeps both the modification time and size can escape this comparison.
A lookup fault other than absence causes one rebuild and one report for that fault. An unchanged fault does not repeat them.

For collections, watch arms one non-recursive watch per entered directory path. It reuses the recursive watch at the directory-watch root.
A new candidate or eligible subdirectory can rebuild the importer. The next walk registers the new directory.
An edit of an unrelated asset or dot file does not trigger a collection rebuild. A non-dot deletion can trigger one, even for an asset.
At startup and after a rebuild, watch lists the entered directories again and compares each source's relevant names and its own candidate read stamps.
This reconcile shares the entry budget across each tree. A name or stamp change schedules a rebuild even without an event from that interval.
An unchanged listing fault does not repeat its report or rebuild. A fault can hold a directory batch until repair.
See `watch_collection_reconciles_the_arm_window`, `watch_collection_rebuilds_for_new_pages_in_both_modes`,
and `watch_collection_reports_a_persistent_listing_fault_once` in `cli_watch.rs`.
See `watch_collection_ignores_asset_edits_but_rebuilds_for_a_delete` and
`watch_collection_holds_an_unrelated_source_until_listing_recovers` in `watch.rs`.

**Directory watch after a refusal.** If a graph check or target check refuses a batch, watch writes and removes nothing.
The session stays live. It retries those sources and pending removals on the next real change.

### 7.3 `mds check`

```bash
mds check                                  # Auto-detect single .mds in current dir
mds check template.mds                     # Validate a specific file
mds check template.mds --set name=Alice    # Validate with variable overrides
mds check template.mds --pages             # Inspect OKF page collections
echo "@if flag:" | mds check -             # Validate from stdin
mds check src/                             # Validate every non-partial .mds in the tree
```

Exits 0 if all templates are valid, non-zero on any error. `mds check` reads no data file (§4.12). For a template with a data entry that no runtime value replays, it evaluates no output and prints one line to stderr before its `OK:` line, with no `warning:` prefix: `data pending; output was not evaluated: "main.mds", entry "rows"; "main.mds", entry "other"`. It then exits 0 (`tooling_reads_no_data_file` in `crates/mds-cli/tests/cli_data.rs`). Same `--vars`/`--set`/`--set-string`/`--quiet` options as `mds build`. Directory mode skips partials and symlinks as `mds build <dir>` does (§7.2). The same three cases with nothing to process (empty tree, all-excluded, and partials-only) exit 1 with `…; nothing was checked`. The check continues after an individual file error and writes no output files. In directory mode the summary line is `N passed, N failed`, emitted under the same `--quiet` rule as `mds build <dir>` (§7.2): suppressed on a fully-successful run, emitted when any file fails.

Use `--pages` to inspect collections that have no runtime replacement. Plain `mds check` skips collection walks.
This option does not bind collection values. A pending entry still prevents output evaluation.
The check reads no local data entry file and sends no HTTP request.
It reports a page or walk error with its normal error code. It can also report these warnings:

| Warning | Condition |
|---|---|
| `page-skipped` | An entry the walk skips with a reason, such as a link, a special file or a candidate with no valid page header. |
| `empty-collection` | No candidate became a page item. |
| `page-deprecated` | A page has `status: deprecated`. The warning includes `superseded_by` when that key is present. |

See the `check_pages_*` tests and `plain_check_skips_a_bad_collection_page_but_check_pages_refuses_it` in `crates/mds-cli/tests/cli_commands.rs`.

### 7.4 `mds fmt`

```bash
mds fmt template.mds                       # Format a single file in place
mds fmt src/                               # Format all .mds files under src/
echo "template content" | mds fmt -       # Format from stdin, write to stdout
mds fmt template.mds --check              # Exit non-zero if file would change
mds fmt template.mds --diff               # Print unified diff without writing
```

`mds fmt` removes CRs (R1), trims trailing whitespace from directive and [comment](#comments) lines (R4), and sets one final LF (R2).
An empty or whitespace-only source gives 0 bytes. The formatter keeps interior blank lines and body-text trailing whitespace.
It keeps raw `@message` and `@define` content byte for byte, but applies R1 and R4 to directive and comment lines in those bodies.
It applies R1 to frontmatter and code fences outside that raw content.

**Rewrite checks.** The formatter checks that the rewrite tokenizes and has the same sequence of directive and comment marks.
For that comparison, it removes CRs, trims both edges of directive lines, and trims only the end of comment lines.
The mark check cannot detect a comment that moves across ordinary prose. The rewrite itself copies lines in place.

The formatter compares compiled output when the original compiles to an output. Otherwise it can compare token structure.
The structural check applies when data is pending or a later compile step fails, for example when a runtime variable is absent.
The gate reads no data file (§4.12). A data file that is absent or invalid does not stop a format.
See `pending_output_requires_structural_equivalence` and `tooling_reads_no_data_file`.
An original syntax error or a frontmatter form error stops the format. A failed rewrite check gives `mds::formatter_invariant`.
For the compile check, the formatter resolves the base directory as `mds check` does.
If it refuses the directory (§4.6) or cannot resolve it, `mds fmt` gives `mds::io` (exit 2).

A failed rewrite gives `mds::io`, exit 2. In directory mode, a source read or rewrite failure counts that file as failed. The formatter continues with the other files. See §5 "Streams and I/O failures" for the exit codes. `--diff` output and stdin filter-mode output follow §5 "Streams and I/O failures": into a closed pipe they end without an error and the exit code stands (`--check` still exits 1 when a file would change), and any other stdout failure is `mds::io`, exit 2 (#157). In directory mode that failure is reported once while stdout keeps failing, and every file whose diff it lost counts as failed.

In directory mode the files are formatted in the walk's order, and each directory a rewrite lands in is synced once, when the run is past the last of the walk's files there (§7.2 "Output writing", #160). The `Formatted:` lines of that directory's rewrites are shown only once it is synced, together, in the order the files were formatted, while every error about a file — one that cannot be read or formatted, a rewrite that fails, a diff lost — is shown as the run reaches the file. So a `Formatted:` line comes after the lines about the files the walk reached between it and the last file of its directory: its directory's later files and the files of a subdirectory walked in between. When that sync fails, `<path> written, but its directory could not be synced: <cause>` (`mds::io`) takes the place of each of those `Formatted:` lines; the files count as formatted, and the run exits 2. Given a file, its directory is synced as the rewrite lands, and its `Formatted:` line is shown only after that: when the sync fails, the same error takes its place and the run exits 2.

A rewrite writes only over the bytes it formatted (#160): the file is read again below its anchor (§7.2 "Output writing"), without following a symlink, and must hold those bytes; it is then replaced in the directory it was read in, whatever that directory's path leads to by then, and only if, looked at again just before the rename, it is still the file read — on Unix the same device and inode, size, and modification and status-change times; on Windows the same size, and modification and creation times. A file edited after it was read, or gone, is left as it is and the rewrite is refused, `mds::io`, exit 2 (`cannot write <path>: changed since it was read; not written`, the path as typed), with no temporary file left. What the comparison cannot see: an edit that lands between it and the rename; on a filesystem whose clock is coarser than the time between two writes, an edit that keeps the file's size and times; and, on Windows, which has no descriptor-relative walk in the standard library, a change made between a look by path and the replace, which also goes by path, and an edit that keeps the file's size and sets its modification time back.

| Option | Description |
|--------|-------------|
| `--check` | Exit non-zero without writing if any file would change. |
| `--diff` | Print a unified diff of proposed changes without writing. |
| `-q, --quiet` | Suppress per-file status messages and the directory summary on a successful run. The summary is still emitted when any file fails to format. Exception: under `--check`, a run where files would reformat but none failed exits 1 with no summary — the would-reformat count is treated as status output and is suppressed by `--quiet` (mirrors the same rule for `mds lint --fix --check`). (Three notices bypass `--quiet`: the directory-depth warning, the all-files-excluded diagnostic, and the empty-tree diagnostic `no .mds files found in <dir>; nothing was formatted` — both diagnostics exit 1.) |

### 7.5 `mds lint`

```bash
mds lint                                   # Auto-detect single .mds in current dir
mds lint template.mds                      # Lint a single file
mds lint src/                              # Lint all .mds files recursively (incl. partials)
mds lint --fix template.mds                # Auto-fix fixable issues in place
mds lint --fix --check template.mds        # Preview --fix: exit = max(1, residual severity); never writes
mds lint --fix --diff template.mds         # Preview --fix: print unified diff without writing (same exit rule)
mds lint --format json template.mds        # Machine-readable JSON output (stdout)
mds lint --quiet template.mds              # Suppress warnings; exit 2 on errors only
cat template.mds | mds lint -             # Lint from stdin
cat template.mds | mds lint --fix -       # Fix from stdin, write fixed source to stdout
```

**Channel discipline:**
- Human-readable diagnostics → **stderr** (via miette).
- `--format json` output → **stdout**: exactly one JSON document, with one trailing newline, on every exit but a usage error the argument parser reports or a panic that ends the run (exit 101; see "One JSON document on every exit" below).
- Directory-mode summary → **stderr** (in both human and JSON format modes; stdout remains a single clean JSON document in JSON mode, except under `--fix --diff` which also writes the unified diff to stdout).
- `--quiet` suppresses warning-severity and info human diagnostics, NOT errors.

**Data files.** `mds lint` and `mds lint --fix` read no data file (§4.12). A data file that is absent or does not parse fails no lint and no `--fix` run (`tooling_reads_no_data_file` in `crates/mds-cli/tests/cli_data.rs`). The rules see each data entry as a declaration of its own kind (§8 "Data entries").

**Options:**

| Option | Description |
|--------|-------------|
| `--fix` | Apply eligible fixes in place. Tier B fixes require a standalone file. Both Tier A and Tier B fixes must pass the checks below. |
| `--check` | With `--fix`, write nothing. If a fix is pending, exit with `max(1, residual severity)`. If none is pending, exit with the severity of the original findings. Diagnostics show the original findings in both cases. |
| `--diff` | With `--fix`, print a unified diff of pending changes. Write no file. Use the same exit rule as `--check`. |
| `--format <FORMAT>` | Output format: `human` (default, stderr) or `json` (stdout). |
| `--vars <FILE>` | JSON file with runtime variable overrides (forwarded to the check gate). A key repeated at any depth warns with its dotted/bracketed path; the last value wins. |
| `--set KEY=VALUE` | Set a single variable. Repeatable. Type coercion applies. Repeating a key emits a warning; the last value wins. |
| `--set-string KEY=VALUE` | Set a single variable as a string, bypassing type coercion. Repeatable. Repeating a key emits a warning; the last value wins. |
| `-q, --quiet` | Suppress warning/info human diagnostics and the directory summary on clean/warn-only runs; errors still print and the summary still appears when error- or resource-limited files are present. (The directory-depth warning — fires on trees deeper than MAX_DEPTH=64 — is emitted regardless of `--quiet`.) |

**Comment protection.** If one edit of a diagnostic touches a comment or its line end, the planner withholds all edits of that diagnostic.
An insertion at the end of a comment without LF touches it. An insertion after a comment's LF does not, unless another comment starts there.
If the source exceeds the file limit or cannot tokenize, the planner withholds all eligible edits.
The fix gate compares the exact comment bytes in order, with line ends, for the batch and for each fallback edit.
It refuses a candidate over the file limit or a comparison in which either source cannot tokenize.

`empty-block` still reports a block that has only comments. If its fix would remove a comment, the planner withholds the fix.
In JSON, `fixable` still means a fix exists, not that the current run can apply it.
If the planner withholds every eligible fix for comment protection, the CLI gives `fix rejected: No eligible fix can be verified to preserve comments.`
`--quiet` hides that reason. A partial plan has no separate note for withheld fixes. The findings for those fixes remain.
Under `--fix --check`, a withheld fix does not count as pending. An info-only run with no pending fix exits 0.

**Directory mode** (`mds lint <dir>`):

- Lints every `.mds` file recursively (including `_`-prefixed partials).
- Accumulate-and-continue: per-file errors do not abort the run.
- Each file's nearest `mds.json` loads before the file is read, in either format, as for
  a file argument: a configuration that cannot load is the file's failure (`mds::io`,
  "with errors") even when the file is also unreadable or over the size cap (#309).
- Before any file is linted, every entry is named relative to the lint root; a path that is not valid UTF-8 or that escapes the lint root is an I/O error (`mds::io`, exit 2) for the whole run — no lossy or absolute `file` key is ever emitted. The message names the path escaped as a status line names one, so a newline or other forbidden character in the name shows as its `\uXXXX` literal (#390).
- After processing all files, emits one summary line to stderr:
  `N clean, N with warnings, N with errors, N resource-limited`
  Each file falls in exactly one bucket, so the four counts always sum to the number of
  `.mds` files the walker collected. A `--fix --check` or `--fix --diff` preview counts each
  file as its fix would leave it: a file whose pending fix would clear every finding counts
  as clean, though the preview shows the pending fix (`Would fix:` under `--check`, the
  diff under `--diff`) and the file's own findings (#309).
  - "Clean" — no findings.
  - "With warnings" — warning-severity findings only.
  - "With errors" — error-severity lint findings **or** a per-file analysis failure
    (source read, config load, or lint call failure) **or** a failure of the file's own
    output: a `--fix` rewrite that fails, or a `--fix --diff` diff lost to a stdout that
    fails other than by a closed pipe (§5 "Streams and I/O failures"; `mds fmt <dir>`
    counts such a file as failed, §7.4). These populations are deliberately merged,
    matching the way `mds build`'s "failed" count merges them.
  - "Resource-limited" — files refused with `mds::resource_limit`: a source over the
    10 MiB file cap, in every mode and format, or one over another documented limit (for
    example, exceeding `MAX_BLOCKS_PER_MODULE`). These are counted here, never under
    "with errors"; the file's failure is reported as the entry's, and the directory exits
    3. Before v0.5.0, `--format human` counted a source over the file cap under "with
    errors" and exited 2 (#309).
- Under `--quiet`, the summary is suppressed when the worst outcome is warnings only
  (mirrors `mds fmt`'s contract).  When any file is in the error or resource-limited
  bucket, the summary is always emitted so the non-zero exit is never unexplained.
  **Exception:** `mds lint --fix --check --quiet <dir>` exits 1 with zero
  stderr bytes when pending fixes exist but no file is in the error or
  resource-limited bucket — the `--fix --check` pending-fix signal is treated as
  status output and is suppressed by `--quiet` alongside the summary line.
- A directory with no `.mds` files at all exits 2 (the usage-error code) with
  `no .mds files found in <dir>; nothing was linted` on stderr; a directory whose
  every `.mds` file lies under a default-excluded directory exits 2 with a
  diagnostic carrying the skip count. Both bypass `--quiet` and print no summary
  line. Under `--format json` each is the error document on stdout instead —
  `mds::io`, its message the words above — with nothing on stderr (#309); before
  v0.5.0 it printed the words on stderr and nothing on stdout.
- The JSON stdout envelope (`{"files":…,"truncated":…,"version":1}`) is unchanged
  regardless of `--quiet` or directory mode — no `"summary"` key is added.

**`--quiet` and `--fix` status messages:** `fix rejected: <reason>`, `Partially fixed:`,
`Would fix:`, and the `diagnostic cap (N) reached` notice are status output gated by
`--quiet` in **all three input modes** (directory, single file, stdin). `Fixed: <path>` is
gated by `--quiet` in single-file and directory modes (both `--format human` and `--format
json`); stdin writes fixed source to stdout rather than writing back to a file, so no
path-bearing `Fixed:` line appears there. All of these status messages go to **stderr**
regardless of `--format`; the JSON stdout envelope is unaffected. Error-severity diagnostics
and the exit code are unaffected by `--quiet`.

The `diagnostic cap (N) reached` notice is printed when an input's own findings stop at the
cap, in a report as well as under `--fix`, `--fix --check` and `--fix --diff`, before
anything else about that input — a directory's entry prefixed with its path (#309). It
describes the findings the input was linted with, so it also prints when `--fix` clears the
capped set and `"truncated"` is `false`. A report and a preview print
`diagnostic cap (1000) reached; further findings were suppressed`; under `--fix`, which
writes its fix, the notice adds `— re-run --fix to continue`, since a re-run lints the fixed
source past the findings the cap stopped.

**A `--fix` rewrite that fails** is `mds::io`, worded `cannot write <file>: <cause>` for a
file argument and for a directory's entry, in either format: the file once, as its
`Fixed:` line would name it, then the cause, which names no path — whichever step of the
write failed (#309). It counts under "with errors" and the run exits 2. A human report
shows the findings the fix would have left, framed over the source it could not write, and
then the error. Under `--format json` the failure is the input's one record and no
findings are listed for it: a directory's entry is `{"file":…,"error":…}`, and a file
argument's document is the error envelope `{"version":1,"error":…}` — never the success
envelope of a fix that was not written.

**A `--fix` rewrite writes only over the bytes it fixed** (#160), as `mds fmt` does
(§7.4): the file is read again below its anchor without following a symlink, must hold the
bytes the fix was made from, and is replaced in the directory it was read in only if,
looked at again just before the rename, it is still the file read. A file edited after it
was read, or gone, is left as it is and the rewrite fails as above, worded `cannot write
<file>: changed since it was read; not written`; §7.4 lists what that comparison cannot see. The analysis
`mds::lint` makes reads the file itself, separately; what the fix writes is checked
against the text the CLI read and fixed.

**Order of a directory `--fix` run** (#160): the entries are linted and fixed in the order
of their sorted keys, and each directory a fix lands in is synced once, when the run is
past the last entry there (§7.2 "Output writing"). An entry's cap notice, findings and
errors are shown as the run reaches it; the `Fixed:` and `Partially fixed:` lines of a
directory's fixes only once it is synced, together, in the entries' order — so after the
lines about the entries the run reaches between each one and the last entry of its
directory: that directory's later entries and those of a subdirectory sorted in between.
The JSON document's `files[]` keep their order. When that sync fails, `<file> written, but
its directory could not be synced: <cause>` (`mds::io`, on stderr in both formats) takes
the place of each of those lines; each entry's record holds the findings its file is left
with, it counts by them, and the run exits at least 2. Given a file, its directory is
synced as the fix lands, and its `Fixed:` or `Partially fixed:` line is shown only after
that: when the sync fails, the same error takes its place, and the run exits at least 2.

**Names in status lines:** `Clean:`, `Fixed:`, `Partially fixed:` and `Would fix:` name a
file argument as typed — `mds lint docs/page.mds` prints `Clean: docs/page.mds`, and an
absolute argument is shown as typed — and a directory's entry by the walk's path below the
directory argument as typed (`src/a.mds`); stdin is `<stdin>` (#390). `Clean:` is printed
for a file argument's clean human report only, never for stdin or a directory's entries,
and `--quiet` suppresses it. The JSON `file` key is unchanged: a file argument's file name,
a directory entry's path relative to the directory argument. The table in §7.10 lists these
lines with the tests that pin each.

**Exit codes** (lint-specific; differ from `mds build`/`mds check`):

| Code | Meaning |
|------|---------|
| `0` | Clean — no warning- or error-severity findings (`info` findings never raise exit code) |
| `1` | Warning-severity findings only (no errors) |
| `2` | Any error-severity finding, analysis failure (parse/resolve/IO/config), or usage error |
| `3` | Resource limit exceeded |
| `101` | Internal compiler error: a panic (§5 "Panics on the CLI", #389), or a failed memory-counter check (`mds::internal`, §5 "Compile memory budget") — wins over every other code |

With `--fix`, residual post-fix findings determine the exit code.

**Config discovery in directory mode**: when linting a directory, `mds lint` locates
the nearest `mds.json` by walking up from **each input file** independently (cached
per directory, so a shared parent is not re-read). This means nested subdirectories
can each carry their own rule overrides. A malformed config for one subtree produces
a per-file error entry (with no diagnostics) and contributes to exit code 2 without
aborting analysis of the rest of the tree. This differs from `mds build` directory
mode, which uses a single config located from the directory argument.

**JSON output format** (`--format json`):

```json
{
  "files": [
    {
      "diagnostics": [
        {
          "fix_edits": null,
          "fixable": false,
          "help": "Remove the frontmatter key or reference it in the template body.",
          "message": "Variable 'foo' is defined in frontmatter but never referenced in the body.",
          "rule": "unused-variable",
          "severity": "warn",
          "span": { "length": 3, "offset": 4 }
        }
      ],
      "file": "template.mds"
    }
  ],
  "truncated": false,
  "version": 1
}
```

Keys are in alphabetical order (BTreeMap serialization). Within each `files[].diagnostics` array, diagnostics are ordered by ascending `span.offset`; span-less diagnostics sort last; equal-offset ties preserve rule-execution order (stable sort). (The CLI and binding surfaces always produce results through `LintResultBuilder`; a `LintResult` assembled directly via `LintResult::new` preserves caller-supplied order instead.) In directory mode, `files[].file` is the forward-slash-separated path relative to the lint root (e.g. `src/template.mds`), and the `files[]` array is ordered by the byte-wise string comparison of that relative display path (e.g. `api-utils.mds` sorts before `api/x.mds` because `'-'` (0x2D) < `'/'` (0x2F)). `"truncated": true` when the findings an input is left with were capped by the per-file diagnostic cap of 1,000 (#309): its own findings in a report, the findings `--fix` leaves, and under `--fix --check` / `--fix --diff` the findings the fix would leave — so a preview whose fix would clear a capped set of fixable findings reports `false` while it lists the input's own capped findings. A directory's document is `true` when that holds for any of its entries; an entry recorded as an error carries no findings and does not set it. `"span"` is JSON `null` for diagnostics that lack a source location. When linting from stdin (`mds lint -`), `files[].file` is `"<stdin>"`.

**`lint_warnings` field (binding surfaces only):** The napi, WASM, and Python binding surfaces include an optional top-level `"lint_warnings"` key in the returned result object when non-fatal warnings were produced during linting (for example, unknown rule names in `mds.json`). In the JSON wire form (napi, WASM, and Python `to_dict()` / `to_json()`) the key is absent (not `null`, not `[]`) when no warnings occurred; on the Python live-object surface, `LintResult.lint_warnings` is a property that always exists and returns an empty list when no warnings occurred. In alphabetical key order `"lint_warnings"` sorts between `"files"` and `"truncated"`. The CLI does **not** include `"lint_warnings"` in its `--format json` stdout envelope — it writes warnings to stderr so the JSON stdout remains valid and parseable without modification.

A file that produces a per-file analysis failure in directory mode (malformed config, I/O error) emits a `{"file":"…","error":{"code":"…","message":"…","help":"…","span":…}}` entry without a `"diagnostics"` key and contributes to exit code 2. A file whose analysis panicked emits the same entry with the error `{"code":"mds::internal","message":"internal compiler error","help":null,"span":null}`, counts under "with errors", and the run exits 101 (§5 "Panics on the CLI"). When a stdin source fails the check gate before linting begins, the CLI emits an analysis-failure envelope to stdout: `{"version":1,"error":{"code":"…","message":"…","help":"…","span":…}}`. This envelope carries no `"files"` or `"truncated"` key, and no `"file"` key (unlike the success envelope above). A file argument whose `--fix` rewrite fails gets the same envelope with its `mds::io` error; a directory's entry whose rewrite fails is the error entry above (#309). A rewrite that lands in a directory that cannot then be synced (§7.2 "Output writing") is not one that fails: the input's record holds the findings its file is left with, and the failed sync is reported on stderr, `mds::io`, exit 2 (#160). A JSON consumer MUST handle both the success envelope and the analysis-failure envelope and MUST NOT assume a `"file"` key is present in error results.

**One JSON document on every exit.** Under `--format json`, a run of `mds lint` prints exactly one JSON document on stdout whatever its exit code, except for a usage error the argument parser reports (exit 2, usage text on stderr) and a panic that ends the run (exit 101, §5 "Panics on the CLI" — one in a directory entry's analysis or in an input's `--fix` pipeline is caught and recorded in the document instead). The document is the findings envelope above or, for a failure that stops the run before it lints anything, the analysis-failure envelope `{"version":1,"error":…}`, with nothing about that failure on stderr (#309). Such failures include runtime variables that cannot load (`--vars`; a file over the 10 MiB cap is `mds::resource_limit`, exit 3); auto-detection finding no `.mds` file in the working directory, or more than one (`mds::io`; the `message` names the problem on one line — `no .mds files found in current directory`, `multiple .mds files found: a.mds, b.mds` — and the `help` holds the way out: `run 'mds init' to create a starter template`, `specify which file, e.g. 'mds lint a.mds'`; a human report of the same failure, in every subcommand that auto-detects its file, shows it as the `help:` line); an `mds.json` that cannot load for stdin or a file argument (a directory records it as the entry's failure); stdin that cannot be read or is not valid UTF-8 (`mds::io`, exit 2) or is over the 10 MiB cap (`mds::resource_limit`, exit 3); a working directory that cannot be determined for a stdin source (`cannot determine current directory: <reason>`, `mds::io`, exit 2 — the words `mds build -` uses); a directory argument that is refused (§7.2) or has nothing to lint (above); and stdin under `--fix`. `mds lint --fix --format json -`, and its `--fix --check` and `--fix --diff` previews, are refused before stdin is read — stdin under `--fix` is a filter whose product is the source on stdout — with the analysis-failure envelope: `mds::io`, ``--fix --format json with stdin input is not supported; use `mds lint --fix -` for filter mode or `mds lint --format json` for JSON output``, exit 2. A file argument's or a directory entry's own failure is recorded in the one document as described above. Status lines, warnings and a directory's summary still go to stderr. Two outputs are not one document: `--fix --diff` writes its unified diffs to stdout first, one per file with a pending fix, and then the one document; and a stdout that is closed or fails cannot carry the document — a closed pipe ends the output without an error, and any other failure is reported on stderr as `mds::io` (§5 "Streams and I/O failures"). (Changed in v0.5.0: these failures printed their error on stderr and nothing on stdout, and stdin under `--fix --format json` was refused with a plain `error:` line on stderr.)

#### Sanitization invariant (v1)

Under `"version": 1`, the following guarantees are normative. The prior behavior of
passing raw control bytes through to JSON is superseded.

The **escaped class** is:

| Codepoints | Why |
|------------|-----|
| C0 (U+0000–U+001F) except `\t` (U+0009) | Terminal escape-sequence injection (CWE-150) |
| `\n` (U+000A) | Line forging in any consumer that prints or line-splits the value |
| DEL (U+007F) | Interpreted as a destructive backspace by some terminals |
| C1 (U+0080–U+009F) | Terminal control, incl. NEL (U+0085) |
| U+061C, U+200E, U+200F, U+202A–U+202E, U+2066–U+2069 | The complete Unicode `Bidi_Control=Yes` set (12 codepoints) — they visually reorder the line (Trojan Source, CVE-2021-42574). U+061C ARABIC LETTER MARK is the only member outside U+200E–U+2069. |
| U+2028, U+2029 | Terminate a JavaScript string literal |
| U+FEFF | Invisible BOM / ZWNBSP — hides or splits content |

Each is replaced with its six-character `\uXXXX` literal (uppercase hex) before
serialization. `\t` (U+0009) is the sole exemption from the C0 range: it is never
escaped, in either mode.

| Field | Invariant |
|-------|-----------|
| `message`, `help` | Every codepoint in the escaped class above is replaced with its six-character `\uXXXX` literal before serialization. |
| `file` | Sanitized on the same pass as `message`/`help`. Hostile filenames cannot inject control, bidi, or separator characters into this JSON output. A filename occupying one of the **diagnostic** `file` fields — this JSON key, a CLI status line, or a `[file:line:col]` frame header — is escaped with the **full** class including `\n` on each of those, human surfaces included, because it is always rendered on a single line and POSIX permits a newline inside a filename. Two path positions are outside that rule and are **not** escaped: a path interpolated into a diagnostic *message body*, which is prose (see "Residual" below), and a path in a source map or in `CompileResult.dependencies`, which is a functional reference (see "Carve-out" below). |
| `rule` | Fixed ASCII identifier; never contains control bytes by construction. Not sanitized. |
| `lint_warnings` | Binding-surface-only field (absent from the CLI's `--format json` stdout). Each element is a human-readable warning string whose interpolated user-supplied values (rule names from the caller's `rules` option) are WIRE-escaped via the full escaped class during construction, before the string is formed. The surrounding template text is static ASCII and contains no codepoints in the escaped class. |
| `span`, `fix_edits[].start`/`end` | **Raw byte offsets** into the source the finding was linted from — deliberately not sanitized. These are numeric position values and index that source's bytes, not an escaped rendering of them. For a report or a preview that source is the input as read; a finding `--fix` leaves was linted from the fixed source, so its offsets index the fixed source (#309). |
| `fix_edits[].new_text` | WIRE-sanitized. This field is a **display preview** of the replacement text; consumers MUST NOT apply it as a patch payload. Applying fixes is `mds lint --fix`, the functional path, which reads raw bytes directly from the internal `LintDiagnostic` struct and never serializes via this JSON field. |

This invariant applies across all surfaces that emit `"version": 1` JSON: CLI
(`mds lint --format json`), napi (`lintVirtual` / `lint` / `lintFile`), WASM
(`lintVirtual` / `lint`), and Python (`lint_virtual` / `lint` / `lint_file`).
All four surfaces emit byte-identical values on the fields they share, with two exceptions. First, `"lint_warnings"` is a binding-surface-only key: it is absent from the CLI's `--format json` output (the CLI writes unknown-rule warnings to stderr instead). Second, the `"file"` key takes different values by surface and input method: `mds lint -` (CLI) relabels `"input.mds"` to `"<stdin>"` at the output boundary; the string-source `lint()` entrypoint on napi, WASM, and Python retains `"input.mds"`; `lintVirtual` (napi/WASM) and `lint_virtual` (Python) emit the caller-supplied entry key instead. The fields `message`, `help`, `rule`, `severity`, `span`, and `fix_edits` share the same Rust serializer across all surfaces and are designed to be byte-identical, but no live cross-surface differential test currently compares these fields between the CLI and binding surfaces on a source that produces findings — the existing parity test uses a clean source with no diagnostics. For source maps, the same stdin-relabeling asymmetry applies: `mds build -` (CLI) replaces the internal `"input.mds"` entry with `"<stdin>"` in `sources[]`; binding surface string-source compiles carry `"input.mds"` in `sources[]` (`sources[0]`, unless the string `@extends` a base: the chain's root base comes first, as in a compile of the same file), and virtual-FS compiles carry the caller-supplied entry key.

##### Mode is chosen per field, not per surface

The escape class above is fixed. The only thing that varies is whether `\n` is escaped
with it, and that choice is **normatively a property of the field, not of the output
surface**:

> **On the diagnostic surfaces — the `"version": 1` JSON wire, CLI status and warning
> lines, and `[file:line:col]` frame headers — untrusted identifiers, filenames, and
> error causes are escaped in WIRE mode, human terminal output included. Prose — a
> diagnostic message body or help body — is escaped in HUMAN mode on terminal surfaces,
> so that multi-line frames keep rendering.**

The rule governs *diagnostic* output. Two categories of output are named carve-outs and
are not escaped at all, because escaping them would destroy their function rather than
protect it: the command's **product** (compiled template output) and **functional path
references** (source-map `file`/`sources`, `CompileResult.dependencies`). Both are
listed in the table below and the second is specified under "Carve-out" further down.

The discriminator is whether the value is ever *legitimately* multi-line. A filename, a
config key, a `--format` argument, an `io::Error` cause, and a fix-rejection reason are
each displayed on exactly one line, so preserving a raw `\n` in one buys nothing and
lets it forge a standalone line that is byte-identical in form to genuine output
(CWE-117). A diagnostic body genuinely is multi-line, so escaping its newlines would
break the frame.

This rule supersedes any per-surface reading of the earlier "human escapes the class
minus `\n`" formulation: `\n` is escaped on all machine-readable boundaries listed
above, **and** on every identifier / filename / cause field of a diagnostic, on every
surface that renders one — human terminal output included. It says nothing about the
two carve-outs, which are not diagnostics.

Applied, that means:

| Value | Mode | Because |
|-------|------|---------|
| `message`, `help`, warning bodies, `LabeledSpan` text | HUMAN on terminal surfaces, WIRE on the JSON wire | Prose; legitimately multi-line in a rendered frame |
| A filename or path in a diagnostic `file` **field**: the JSON `file` key, a CLI status line, a `[file:line:col]` frame header | WIRE on every surface that renders one; a CLI status line also escapes `\t` (`mds::escape_path_for_message`, the whole forbidden-path class of §4.6) | Single-line by construction; POSIX permits `\n` in a filename and the user never types it |
| `mds.json` rule names and config values, the `rules` keys and severity values a binding's options error names (napi, WASM, Python), an unknown option key (napi, WASM and the `@mdscript/mds` wrapper), `--format` arguments | WIRE on every surface that renders one; mds-core words the `rules` error of all three bindings, and the CLI's `mds.json` `lint.rules` error, with `parse_rule_severities` (#418, #175), and each surface escapes the name, value or key identically | Single-line identifiers. WIRE applies in all rendering contexts — including when a rule name appears inside a warning body (e.g., the unknown-rule-names warning), the name is WIRE-escaped, not HUMAN. This row takes precedence over the residual row below for `mds.json`-sourced values. |
| `io::Error` / `MdsError` causes interpolated into a CLI status or warning line, and the conversion error a binding's `mds::invalid_options` message wraps (`invalid options.rules: …`, Python's `invalid vars: …`) | WIRE on every surface that renders one | Single-line, and they embed paths of their own — or, for a conversion error, text of the caller's own (a symbol description, a class name) |
| A path, identifier or cause interpolated into a diagnostic **message body** | HUMAN on terminal surfaces, WIRE on the JSON wire | Follows the message row above — it is part of prose. This is the **residual** below: it is not covered by the WIRE rows. Exception: `mds.json` rule names and config values that appear inside a warning body are governed by the WIRE row above, not this residual — the more specific row takes precedence. |
| Compiled template output (`mds build -o -`) | not escaped | It is the command's product, not a diagnostic; redirects must stay byte-faithful |
| Source-map `file` / `sources` / `sourcesContent`, `CompileResult.dependencies`, and `pages[].path` | not escaped | Functional references, not display text; escaping would break resolution. This is the **carve-out** below |
| Compile result `pages[].id`, `pages[].type`, `pages[].status` | WIRE in canonical JSON | Page labels, not functional paths |

Source excerpts embedded in a rendered diagnostic frame are neutralized
byte-length-preservingly instead of escaped, so span offsets and caret columns stay
exact. The substitute is chosen per UTF-8 width: 1-byte C0/DEL → `?`; 2-byte C1 and
U+061C → U+00A0; 3-byte bidi controls, separators and BOM → U+FFFD.

On the CLI this is enforced at a single choke-point: every diagnostic printed to
stderr — compiler errors and CLI-authored errors alike — has its message, help, and
caret-label text escaped **before** the diagnostic renderer runs. The rendered frame is
never post-processed, so the renderer's own terminal styling is left intact and caret
columns stay aligned.

##### Residual: paths and identifiers inside a message body

The rule above is per field, and a value interpolated into a diagnostic **message body**
is part of that body. It is therefore escaped in HUMAN mode on terminal surfaces, which
preserves `\n`. Two construction sites produce such messages:

- **CLI `miette::miette!()` messages**, which interpolate `mds.json` values and
  filesystem paths.
- **`mds-core` `MdsError` message bodies**, which interpolate `io::Error` causes — the
  operating system's own text, `{e}` in `cannot resolve path {path}: {e}` in
  `crates/mds-core/src/fs.rs` — and template identifiers (`invalid import alias:
  '{alias}'` in `parser_helpers.rs`, `'{name}' is not exported from '{path}'` in
  `resolver/imports.rs`). The paths they name are checked first: an entry, import,
  base-directory or vars-file path carrying a forbidden character of §4.6 — `\n`
  among them — is refused, named escaped, before any other message can name it, and
  the native backend's module-read refusals (`cannot read`, `invalid UTF-8 in`,
  `file too large`) escape their path where they are built as well.

Both are **known residuals, not closed boundaries**, and they are the same defect at two
different construction sites. A hostile path or identifier containing `\n` survives into
the rendered frame and occupies a line of its own there.

The residual is a *weaker* surface than a status line, and deliberately so: everything
inside a rendered frame is indented and `│`-prefixed by the renderer, and that prefix
survives `strip()`, so forged frame content cannot masquerade as a bare CLI status line
the way an unescaped filename in a `Clean: …` line could. No raw control byte reaches
the terminal from either path — HUMAN mode still escapes the whole class except `\n`.

Closing it would mean WIRE-escaping every untrusted interpolation at every `MdsError`
and `miette!()` construction site — over a hundred in `mds-core` alone — and changing
the public `MdsError` message text seen by all three binding layers. That is a larger,
separately-specified change; until it is made, this section is the disclosure, not a
gap someone forgot.

##### Carve-out: functional path references (source maps, `dependencies`)

Source-map documents, `CompileResult.dependencies` and `pages[].path` are outside the
per-field rule. These positions get their values verbatim, with no escape or replacement:

- the sidecar written by `mds build --source-map` (`<output>.map`): its `file` key,
  every entry of `sources`, and every entry of `sourcesContent`;
- the `sourceMap` object embedded in `CompileResult::to_canonical_json()`, and hence in
  the napi / WASM / Python compile results;
- the `dependencies` array of `CompileResult::to_canonical_json()` (§4.12);
- the `path` in each canonical JSON `pages` record.

Emitted verbatim means not escaped. It does not mean byte-identical to the internal
module key: on Windows a native `dependencies` entry is the conventional spelling of the
canonical path (`C:\…`, not `\\?\C:\…`) wherever that names the same file — a lossless
respelling, not an escape (pinned on the Windows CI leg by
`windows_dependencies_carry_no_verbatim_prefix` in `crates/mds-core/tests/api_surface.rs`,
and on every platform by the `verbatim` unit tests in `crates/mds-core/src/verbatim.rs`).

The CLI's own **display text** — `file` per the per-field rule above — gets the same
respelling through a separate mechanism, `mds::display_native_path` (a no-op off
Windows): the diagnostic `file` field is WIRE-escaped for control/bidi/separator
characters as the table above describes, and independently of that, any path a CLI
status line or error message shows (the directory in a `warning: failed to watch
external dep dir`, say, when it lies outside the entry's directory and the directory
argument, so that it has no typed form and keeps the canonical path the compile reports)
is passed through `display_native_path` before display, at the CLI's
`safe_path` choke-point. The two are orthogonal: escaping defends against a hostile
filename, `display_native_path` respells a canonicalization artefact that is not
hostile, just platform-specific.

These are **functional references, not display text**. Source Map v3 `file` and
`sources` are resolved against the filesystem by devtools, bundlers and IDEs;
`dependencies` is a watch/rebuild input for the bundler plugins. Rewriting a path to a
`\uXXXX` literal would produce a path that does not exist, breaking source-map
resolution and dependency tracking in order to defend against a pathological filename.
That is the same product-versus-display distinction that keeps compiled output
unescaped: escaping the artefact corrupts the artefact.

Consequently, and normatively:

> **Consumers of a source map or of `dependencies` MUST treat every path they contain
> as untrusted input.** A path produced by a custom `FileSystem` backend may contain any
> byte that backend's keys permit, including C0 control characters, `\n`, bidi controls
> and U+FEFF; the built-in backends refuse those characters at input (#265, below), but a
> consumer cannot tell which backend produced a map. A consumer that prints such a path
> to a terminal, writes it into a log line, or interpolates it into HTML must escape it
> for that destination itself. JSON string encoding is *not* that escaping: it makes the
> document parseable, and a decoded `"\n"` is a real newline again.

The CLI does not rely on this contract for its own output: the `Compiled to …` and
`Source map written to …` status lines print the path through `safe_path`, so they carry
the WIRE-escaped form even though the sidecar they name does not.

Since #265 the resolver, both built-in backends (`NativeFs`, `VirtualFs`), the CLI and
`@mdscript/mds`'s WASM-backend file pre-scanner MUST refuse every forbidden path
character (`mds::is_forbidden_path_char`: C0 including `\n` and `\t`, DEL, C1 and the
bidi/format hazards) at input — import strings with `mds::import`; entry paths, entry
keys, base directories, resolved canonical paths and the CLI's output locations with
`mds::io` — at the points listed in §4.6 "Forbidden-character enforcement". A path one
of the built-in backends resolves therefore carries none of them. The carve-out still
stands as written — the paths are emitted verbatim — and the MUST above still binds
consumers, because the one residual is a custom `FileSystem` backend passed to
`ModuleCache::with_fs`: the resolver refuses every caller-supplied path before calling
it, but a path the backend produces itself is checked only if that backend applies
`mds::is_forbidden_path_char`, as its contract requires.

##### Escaping is one-way

The transformation is **lossy and non-injective, by design**. A template that
literally contains the six characters `\`, `u`, `0`, `0`, `1`, `B` and a template
containing an actual ESC byte both serialize to the identical six-character
string `\u001B`;
after serialization they are indistinguishable.

Consumers **MUST NOT** un-escape `\uXXXX` sequences back into bytes. Doing so
reconstitutes exactly the injection this invariant prevents — an attacker who
controls a diagnostic message controls what a naive un-escaper writes to your
terminal. The escape exists for display, not for transport.

Round-tripping is an explicit **non-goal**: no backslash-escaping (`\` → `\\`)
will be added to make the mapping reversible, in this or any later wire version. A
consumer that needs the original bytes must read them from the source file using the
raw `span` / `fix_edits` byte offsets, which are deliberately left unsanitized for
precisely this purpose.

##### `--diff` preview output (`mds lint --fix --diff` and `mds fmt --diff`)

Preview output is diff text, not a diagnostic field, and is governed separately: it
is neutralized when stdout is a TTY (where control bytes would execute), and emitted
**byte-faithful when stdout is piped or redirected** (where the diff must remain
applicable). It is not part of the `"version": 1` JSON wire format.

### 7.6 `mds init`

```bash
mds init                                   # Creates hello.mds in current directory
mds init my-prompt.mds                     # Creates my-prompt.mds
mds init my-prompt.mds --force             # Overwrite if file already exists
```

Creates a compilable starter template. Path traversal (e.g. `../escaped.mds`) is rejected. A filename carrying a forbidden path character (§4.6) is refused before anything is written (`mds::io`, exit 2). The file is written through the replace-by-rename primitive of §7.2 "Output writing": a symlink at the target — live or dangling under `--force`, dangling without it — is refused (`mds::io`, exit 2, `cannot write <path>: refusing to replace a symlink`) rather than written through, and a write that fails is `mds::io`, exit 2 (#157); `--force` replaces a regular file atomically, preserving its permission bits as §7.2 "Output writing" says. Without `--force` the starter never replaces a file (#160): a file at the target — there when `mds init` looks, a live symlink included, or appearing between that look and the write — is left as it is and refused, `<file> already exists (use --force to overwrite)`, exit 1, with no temporary file left. The starter is given its name only where nothing has it at that moment — by a rename that never replaces (`renameat2` with `RENAME_NOREPLACE` on Linux and Android, `renameatx_np` with `RENAME_EXCL` on Apple platforms), else, where the platform, the kernel or the filesystem has no such rename, by a hard link (`linkat`) with the temporary name then removed, and on Windows by a move without `MOVEFILE_REPLACE_EXISTING`. On a filesystem without hard links the starter is written in place into a file created exclusively (`O_CREAT | O_EXCL | O_NOFOLLOW`): still never over another file, but not atomic — a write that fails part-way removes the file again while its name is still the file it created, but a crash or kill while it is written can leave it partly written, which `mds init --force` replaces.

### 7.7 Auto-Detection

When no `FILE` argument is given to `mds build`, `mds check`, `mds fmt`, `mds lint` or `mds watch`, the compiler scans the current directory for `.mds` files:

- **Exactly one found** → compile that file, named by its file name as it was found — `mds build` announces `Building page.mds`, `mds watch` `Watching page.mds` — exactly as the same command given `page.mds` would name it, never by the directory's absolute path (#390).
- **Zero found** → error with hint to run `mds init`.
- **Multiple found** → error listing the files with a hint to specify one.
- **The directory cannot be listed** → `mds::io`, exit 2, `cannot read directory .: <reason>`, naming it `.` (#390; was an uncoded error, exit 1 — `mds lint`: 2 — that showed its absolute path).

### 7.8 `mds.json` Project Config

Place `mds.json` in the repository root or any ancestor directory of the input file. The CLI discovers it by walking upward from the input — this discovery walk is independent of the project-root resolution described in §5, and the two walks do not influence each other. Relative paths inside `mds.json` (such as `build.output_dir`) resolve against the directory that contains `mds.json`, not against the project root.

```json
{
  "build": {
    "output_dir": "dist"
  },
  "lint": {
    "rules": {
      "unused-variable": "warn",
      "unused-import": "off"
    }
  }
}
```

| Field | Type | Description |
|-------|------|-------------|
| `build.output_dir` | string | Relative path to output directory, below the directory that contains `mds.json`. Must be a relative path — an absolute one, a root or a drive, is refused (#160) — and must not contain `..` components or a forbidden path character (#265); each is refused with `mds::io`, exit 2. The value is the repository's, not a path the user typed, so its directories are not followed through a symlink: one that is a symlink is refused when an output is written below it (§7.2). |
| `build.source_map` | bool | Enable source-map generation for all builds (equivalent to `--source-map`). Ignored for messages-mode templates. Default: `false`. |
| `build.embed_sources` | bool | Embed source file contents in `sourcesContent[]` (equivalent to `--embed-sources`). Has no effect when `build.source_map` is `false`. Default: `false`. |
| `build.manifest` | object | Write a manifest for `mds build` (§7.12). Set `path` to a relative file path below `mds.json`. Do not use `..` or forbidden path characters. A stdin build does not read `mds.json`, so it ignores `build.manifest.path`. Use `--manifest <PATH>` for stdin. See `stdin_without_a_manifest_flag_stays_plain`. Optional `record_values` lists up to 256 variable names. Each name has a limit of 128 bytes. The object rejects unknown fields. See `config_route_records_each_file_read_and_the_config`, `manifest_config_rejects_unknown_fields_and_invalid_types`, `manifest_config_caps_the_count_and_byte_length_of_names`, and `refuses_forbidden_and_non_relative_config_paths_before_write`. |
| `build.token_budget` | integer | Maximum token estimate for each main output of a file or directory build (§7.2). `mds watch` writes outputs over the budget and warns after each such write, unless `--quiet` is set. Use an integer from 1 to 18446744073709551615. If this key is absent, there is no budget. If `mds build`, `mds watch`, `mds lint`, or `mds fmt <dir>` loads an invalid value, it exits 2. See `token_budget_config_accepts_positive_integers_and_old_configs` and `token_budget_config_refuses_invalid_values_with_exit_2`. |
| `variants` | object | Named sets of runtime variables for `mds build` and `mds diff`. See **Variant config** below. |
| `lint.rules` | object | Per-rule severity overrides for `mds lint`. Keys are rule names; values are `"off"`, `"info"`, `"warn"`, or `"error"`. Any other value fails config loading (exit 1; under `mds lint` an `mds::io` error, exit 2, §5), naming the rule and the value as the bindings name a `rules` value — `lint.rules["<name>"]: unknown severity "<value>"; expected "off", "info", "warn", or "error"`, or `lint.rules["<name>"] must be a severity string, got <type>` for a value that is not a string — each WIRE-escaped (§7.5). An unknown rule name emits a warning naming it and listing the rules this build recognises, the config still loads, and lint continues — the unknown rule is not enforced (forward compat: a config naming a rule added in a newer release warns instead of failing on an older binary). Under `mds lint`, the warning goes to stderr, names `mds.json` as the run reached it (`warning: in ./mds.json: …`, `sub/../mds.json`, as a config error names it) and is suppressed by `--quiet`; `mds build`, `mds watch` and directory-mode `mds fmt` also read this file but do not emit the unknown-rule warning, and `mds check` does not read it. On the `lint` API surfaces it is returned in `lint_warnings`. |
| `fmt.sort_frontmatter_keys` | bool | **Reserved — accepted, currently inert.** The key is parsed and type-checked (a non-boolean value is a hard config-load error, like any other field) so that `{"fmt": {"sort_frontmatter_keys": true}}` is valid today, but it drives no formatting behaviour in this version: `mds fmt` does not sort frontmatter keys and there is no matching CLI flag. Frontmatter key sorting is deferred to a future version; when it ships, this key will control it without a breaking `mds.json` schema change. Default: `true`. Pinned by `fmt_config_valid_section_loads_cleanly` and `fmt_config_malformed_bool_field_fails_loading` in `crates/mds-cli/src/build/config.rs`. |
| `network.allow` | array of strings | A narrower allow list for `mds build --allow-net` (§7.2). Each item has the grammar of `--allow-net` and is parsed when the config loads; a refused item fails config loading (exit 1, `network.allow[<index>]: <reason>`). Each item must permit no request that the `--allow-net` list refuses; else `mds build` fails with `mds::invalid_options`, exit 2, before the compile starts (`./mds.json network.allow[<index>]: the item permits a request that the --allow-net list refuses`). Default: the `--allow-net` list. |
| `network.allow_imports` | bool | The import opt-in for `mds build --allow-net`. `true` needs `--allow-net-imports`; else `mds build` fails with `mds::invalid_options`, exit 2 (`./mds.json network.allow_imports: true needs --allow-net-imports`). `false` turns the opt-in off. Default: the value of `--allow-net-imports`. |

The `network` section can only narrow the flags. Without `--allow-net`, the network stays off,
whatever the section holds. Another key in `network` fails config loading (exit 1), so the
section has no key for the method grant, its separate grant or the strict origin option: only
the flags set them (§7.2). `mds watch`,
`mds check`, `mds lint` and `mds fmt` send nothing, so the section has no effect on them.

**Variant config.** `variants` maps up to 32 unique names to objects of the form `{"vars": {"name": "value"}}`.
Each variant needs a `vars` object of MDS values. Use `{}` for no overrides. A variant does not take a vars file.
The variant object accepts no other keys. A name must match `[a-z0-9][a-z0-9_-]{0,63}`.
The names `con`, `prn`, `aux`, `nul`, `com0` through `com9` and `lpt0` through `lpt9` are reserved.
If the config has no `variants` key, it defines no variants. An invalid variant config gives `mds::invalid_options` (exit 2).
See `variants_config_refuses_invalid_names_and_caps_the_count` and
`variants_config_requires_strict_variant_objects_and_object_vars` in `crates/mds-cli/src/build/config.rs`.

**Token budget.** `mds build` checks each main output's estimate before it writes that output.
It checks the budget even without `--tokens`. An estimate equal to the budget passes.
See `directory_budget_breach_leaves_other_outputs_but_no_manifest` in `crates/mds-cli/tests/cli_tokens.rs`.
On a breach, the build writes neither the affected output nor its `.map` sidecar.
The build leaves any prior manifest unchanged. A directory build continues with the other files.
See `budget_breach_keeps_old_output_and_does_not_write_a_sidecar_or_manifest` and
`a_breach_preserves_the_configured_manifest_and_recorded_files` in `crates/mds-cli/tests/cli_tokens.rs`.

Stdin has no project config, so `mds build -` can report an estimate but has no budget.
See `stdin_reports_tokens_without_a_project_budget`.

If no higher-ranked error applies, a breach gives exit 5 (§7.9).
With `--locked`, the build still compares against the manifest. If it finds a difference, exit 4 outranks exit 5.
See `locked_budget_breach_exits_five_unless_the_lock_differs`.

`mds watch` uses the same estimate on the bytes it writes, in file and directory mode.
After each write over the budget, it prints one line on stderr:
`warning: <output>: token estimate of <estimate> exceeds the budget of <budget>`.
`--quiet` suppresses the warning. A breach does not change the exit code.
See `watch_file_mode_warns_once_per_output_over_budget`,
`watch_directory_mode_warns_once_per_output_over_budget`, and
`watch_quiet_suppresses_budget_warnings_in_both_modes` in `crates/mds-cli/tests/cli_watch.rs`.

An unknown key in `build` gives no message. If you misspell `token_budget`, there is no budget.
See `token_budget_config_accepts_positive_integers_and_old_configs` in `crates/mds-cli/src/build/config.rs`
for the config check that accepts an unknown `build` key without a budget.

Maximum config file size: 1 MiB (1,048,576 bytes).

### 7.9 Exit Codes

**`mds build`, `mds check`, `mds fmt`, `mds init`:**

| Code | Meaning |
|------|---------|
| `0` | Success |
| `1` | Template error (syntax, undefined variable, arity mismatch, recursion, etc.); in directory mode, also "nothing to process" (no `.mds` files, all under default-excluded directories, or — `build`/`check` only — nothing but `_`-prefixed partials). See §7.2 for directory failures. |
| `2` | I/O or file-system error (file not found, not an MDS file, I/O failure, a path that is not valid UTF-8, a path carrying a forbidden path character — §4.6); also an output location (`-o`, `--out-dir`, `build.output_dir`) or `mds init` filename carrying one, a `-o`/`--out-dir` value that is not valid UTF-8, a relative `-o`/`--out-dir` when the working directory cannot be determined, and a working directory that auto-detection cannot list (§7.2, §7.7, #390), a `build.output_dir` that is absolute or contains `..`, a directory argument that is a symlink or the filesystem root (§7.2), an output that is the entry file itself, and one that would replace an MDS module or a file the run reads (§7.2). The CLI's I/O failures listed in §5 "Streams and I/O failures" are `mds::io`, exit 2: an output, `.map` sidecar or starter file that cannot be written (a symlink at the destination included), an output directory that cannot be created, a stale sidecar, or a stale `.json` output shown to be mds's, that cannot be removed or whose removal is refused (§7.2), a stale sidecar or `.json` output that cannot be read, a stdout write that fails other than by a closed pipe, and stdin that cannot be read or is not valid UTF-8 (#157). For directory runs, see §5 "Streams and I/O failures" and [Directory build and watch read checks](#directory-build-and-watch-read-checks). (Changed in v0.5.0: these exited 1, a directory run whose failed files included one of this row's errors exited 1, and a stale sibling or sidecar that could not be removed, or a stale sidecar that could not be read, only warned.) |
| `3` | Resource limit exceeded (output too large, too many iterations, message count exceeds `MAX_MESSAGE_COUNT` (10,000), cumulative message content exceeds 50 MB, frontmatter over 1 MiB, over 200,000 YAML nodes, deeper than 1024 flow-nesting levels or past its byte allowance, compile memory over its budget, or stdin over 10 MiB — changed in v0.5.0; previously exit 1). The same code applies to individual file errors in directory mode, as it does in `mds lint <dir>` (changed in v0.5.0; previously exit 1). See §5 "Streams and I/O failures" for when the run continues. |
| `4` | A difference in `mds build --locked` (`mds::lock_mismatch`, §7.12). See `lock_mismatch_has_a_diagnostic_code_and_exits_with_4`. |
| `5` | A token budget breach in `mds build` (`mds::token_budget`, §7.8). See `budget_breach_keeps_old_output_and_does_not_write_a_sidecar_or_manifest`. |
| `101` | Internal compiler error: a panic (§5 "Panics on the CLI", #389), or a failed memory-counter check under `mds build` or `mds check` (`mds::internal`, §5 "Compile memory budget") — wins over every other code |

The empty-directory rule for exit 1 does not apply to `mds build --locked`.
It checks for removed outputs instead (§7.12, `a_removed_output_key_is_not_opened`).

If more than one code applies to a batch run, the highest rank wins: `101 > 3 > 2 > 1 > 4 > 5 > 0`.
See `each_pair_of_exit_codes_gives_the_higher_rank` in `crates/mds-cli/src/output.rs`,
`a_directory_output_read_failure_outranks_a_lock_difference` in `crates/mds-cli/tests/cli_lock.rs`,
and `directory_template_error_outranks_a_budget_breach` in `crates/mds-cli/tests/cli_tokens.rs`.

| Rank (7 is highest) | Code |
|---|---|
| 7 | `101` |
| 6 | `3` |
| 5 | `2` |
| 4 | `1` |
| 3 | `4` |
| 2 | `5` |
| 1 | `0` |

For data sources, `mds::data` is a content error (exit 1).
A data file that does not parse is `mds::yaml` (exit 1, `tooling_reads_no_data_file` in `crates/mds-cli/tests/cli_data.rs`).
`mds::network_denied` and `mds::network` have exit 2. A data limit or a network limit has exit 3 (`mds::resource_limit`).
A network flag of `mds build`, or a `network` key of `mds.json`, that the policy refuses is `mds::invalid_options`, exit 2 (§7.2, §7.8).
An output refused over a data file that the run reads is `mds::io`, exit 2 (§7.2, `build_never_writes_over_a_data_file_it_reads`).
A cache setup error, a cache read refusal or an offline miss is `mds::io`, exit 2 (§4.12).
For build manifest errors and tests, see §5 "Error Codes" and §7.12.
For `mds cache clear`, see §7.11. For `mds diff`, see §7.13.

A closed stdout or stderr pipe never changes any of these codes (§5 "Streams and I/O failures").

**`mds lint`** (see §7.5 for per-code meaning):

| Code | Meaning |
|------|---------|
| `0` | Clean — no warning- or error-severity findings |
| `1` | Warning-severity findings only (no errors) |
| `2` | Error-severity finding, analysis failure, or usage error (including a directory with nothing to lint, stdin under `--fix --format json`, or a directory entry whose path is not valid UTF-8); also an I/O failure (#157): a `--fix` rewrite that fails, a stdout write that fails other than by a closed pipe — which lifts a clean or warning-only run to 2 — stdin that cannot be read or is not valid UTF-8, and a working directory that cannot be determined for stdin, each `mds::io` (a rewrite failure in the one wording of §7.5). Under `--format json` each is reported in the run's one JSON document (§7.5), except a usage error the argument parser reports and a stdout write that fails, which are reported on stderr |
| `3` | Resource limit exceeded (stdin over 10 MiB included — changed in v0.5.0; previously exit 2); a source file over 10 MiB in every mode and format, a directory's entry included, unless its `mds.json` cannot load (§7.5) (changed in v0.5.0 for a directory under `--format human`; previously exit 2, #309); a `--vars` file over 10 MiB (changed in v0.5.0; previously exit 2, #309) |
| `101` | Internal compiler error: a panic (§5 "Panics on the CLI", #389), or a failed memory-counter check (`mds::internal`, §5 "Compile memory budget") — wins over every other code |

The code-by-code classification behind these tables is the "Error Codes" registry in §5.

### 7.10 Path labels

The table lists lines of `mds build`, `mds check`, `mds fmt`, `mds lint`, `mds watch` and `mds init` that name a path, the form each names it in, and the tests that pin that form (#390). A row marked **carve-out** names a path in another form than the lines beside it, for the reason it gives, and its tests pin that form as it stands. In each error and warning the table lists, the cause after the path — the operating system's, the file watcher's or tempfile's — names no path: one that carried a path is shown by its kind alone (`permission denied`), and the file watcher's without the paths it lists. The table also lists the diff headers and the lock warning and help line. The warning and help line name no path. A line the table does not list is outside it: among others, the refusals of a directory argument and of a symlink below a write's anchor (§7.2) and of a forbidden path character (§4.6), the errors that name `mds.json`, the source frame of a compile error `mds lint` reports, and `mds lint`'s `fix rejected:` and diagnostic-cap notices.

The forms:

- **As typed** — the path exactly as the user typed it, relative or absolute: `..` kept (`sub/../sub/page.mds`), a symlink named by the link.
- **Below *X* as typed** — *X* as typed, joined with the path below it: with `mds build src --out-dir out`, the output of `src/a/b.mds` is `out/a/b.md`; with `mds build .`, it is `./a/b.md`.
- **Below `mds.json` as reached** — the directory the input reached `mds.json` by, `.` beside it and one `..` per step up (`src/..`), joined with `build.output_dir` as written in `mds.json`. Nothing is collapsed. (An absolute `output_dir` is refused, §7.8.)
- **Beside the file as typed** — the file's directory as typed, `.` for a bare file name, joined with the output's name: `mds build x.mds` → `./x.md`, `mds build src/a.mds` → `src/a.md`.

On Windows a `/` the user typed stays `/`, and the parts `mds` joins to it take `\` (`mds build src --out-dir out` → `out\a\b.md`). The rows marked Windows pin that their lines carry no verbatim `\\?\` prefix.

| Command | Line | Form | Pinned by |
|---|---|---|---|
| `mds build`, `mds fmt` | the banner of an input auto-detection found: `Building <file>`, `Formatting <file>` | its file name, as found: `Building page.mds` | `auto_detection_names_the_file_as_found_in_the_working_directory` |
| `mds build` | `Compiled to` for a file argument with no `-o`, `--out-dir` or `build.output_dir` | beside the file as typed: `./x.md`, `src/a.md` | `no_listed_build_check_or_lint_run_names_the_working_directory` |
| `mds build` | `Compiled to` under `-o <path>` | as typed: `o2/y.md` | `no_listed_build_check_or_lint_run_names_the_working_directory` |
| `mds build` | `Compiled to` under `--out-dir`, for a file argument or stdin | below `--out-dir` as typed: `o1/x.md`; stdin's output `o3/output.md` | `no_listed_build_check_or_lint_run_names_the_working_directory` |
| `mds build` | `Compiled to` for a directory argument | below the directory argument as typed: `src/sub/b.md` | `no_listed_build_check_or_lint_run_names_the_working_directory` |
| `mds build` | `Compiled to` for a directory argument under `--out-dir` | below `--out-dir` as typed, one reached through a symlink by the link and an absolute one as typed: `out/sub/page.md`, `alias-link/sub/page.md` | `compiled_to_under_a_relative_out_dir_names_the_out_dir_as_typed`, `compiled_to_under_a_symlinked_out_dir_names_the_link_not_its_target`, `dir_build_out_dir_status_line_names_the_out_dir_as_typed` |
| `mds build` | `Compiled to` under `mds.json` `build.output_dir` | below `mds.json` as reached: `./dist/page.md`, `src/../dist/sub/deep.md`, `src/sub/../../dist/deep.md` | `a_config_output_dir_is_named_through_the_directory_mds_json_was_reached_by` |
| `mds build` | `Source map written to` | as its output is named, with `.map`: `./x.md.map`, `out/sub/page.md.map`, `./dist/page.md.map` | `source_map_lines_under_an_out_dir_name_the_out_dir_as_typed`, `a_config_output_dir_names_the_map_written_and_the_stale_map_removed`, `no_listed_build_check_or_lint_run_names_the_working_directory` |
| `mds build` | `Removed stale map` | as its output is named, with `.map`: `./dist/page.md.map` | `a_config_output_dir_names_the_map_written_and_the_stale_map_removed` |
| `mds build` | `Manifest written to <path>` | The flag path as typed, or the configured path below `mds.json` as reached: `src/../ship.json`. The line goes to stderr. `--quiet` suppresses it. | `manifest_status_names_the_path_as_typed_or_below_the_config_as_reached` |
| `mds diff --variant` | Unified diff headers on stdout (§7.13) | The entry path as typed, then the variant name in parentheses. The command escapes each field. | `changed_outputs_print_a_labeled_diff_in_flag_order_without_writes`, `labeled_diff_escapes_both_label_fields_in_terminal_and_pipe_modes` |
| `mds diff --rev` | Unified diff headers on stdout (§7.13) | The entry path and revision text as typed, with the revision in parentheses. The command escapes each field. | `revision_diff_reads_tree_sources_without_writes`, `labeled_diff_escapes_both_label_fields_in_terminal_and_pipe_modes` |
| `mds diff --rev` | `Differences: <file>` or `No differences: <file>` on stderr | The entry path as typed. | `revision_diff_reads_tree_sources_without_writes`, `revision_diff_uses_raw_blobs_with_different_eol_attributes` |
| `mds build --locked` | `manifest not found: <path>` | The flag path as typed: `lock.json`. | `missing_manifest_is_refused_before_compile_in_both_routes` |
| `mds build --locked` | Output difference lines, for example `output missing <key>: …` | A key relative to the manifest base, with `/` on each platform: `out/missing.md`. | `directory_lock_lists_each_kind_of_drift_and_keeps_stale_files` |
| `mds build --locked` | `help: run the build without --locked to refresh the outputs and manifest` | No path. | `directory_lock_lists_each_kind_of_drift_and_keeps_stale_files` |
| `mds build --locked` | `warning: recorded mds version differs from the current version` | No path. | `version_only_drift_warns_and_succeeds` |
| `mds build` | `cannot write <path>` for an output whose directory cannot be created | as its `Compiled to` would name the output: `out/sub/page.md`, `./dist/page.md` | `an_output_directory_that_cannot_be_created_is_named_as_its_output_is` |
| `mds build` | `warning: source_map in <mds.json> has no effect …` | `mds.json` as reached: `./mds.json`, `src/../mds.json` | `the_config_source_map_warning_names_mds_json_as_reached` |
| `mds build` | the `[<file>:<line>:<column>]` header of a compile error's source frame | the source's path relative to the project root (§5): `sub/err_test.mds` | `r3_error_frame_names_root_relative_path_for_subdir_file` |
| `mds build` | the text of an error writing an output — `cannot write <path>: …`, whichever step of the write failed — and of the warning `kept stale output <path>: …`, as of `could not remove stale output <path>: …` and `cannot read stale output <path>: …` | as its `Compiled to` names the output, below a directory argument's `--out-dir` and below `build.output_dir` too: `out/a.md`, `./dist/p.md`, `src/../dist/q.md`, `o5/y.md`; the cause is the operating system's and names no temporary file: `cannot write ro/y.md: Permission denied (os error 13)` | `an_error_writing_an_output_names_it_as_its_status_line_does` |
| `mds check` | `OK: <file>` | as typed: `OK: src/a.mds`; stdin `OK: <stdin>` | `no_listed_build_check_or_lint_run_names_the_working_directory` |
| `mds fmt` | `Formatted:`, `Unchanged:`, `Would reformat:` | a file argument as typed; a directory's entry, which only `Formatted:` names, below the directory argument as typed: `Formatted: src/inner/b.mds`; stdin `<stdin>` | `fmt_names_a_file_argument_as_typed_and_a_directory_s_entries_below_it` |
| `mds fmt` | the `---` and `+++` header of a `--diff` | as the status lines name the input | `fmt_names_a_file_argument_as_typed_and_a_directory_s_entries_below_it` |
| `mds lint` | `Clean:` | a file argument as typed: `Clean: sub/page.mds` | `clean_names_a_file_argument_as_typed`, `no_listed_build_check_or_lint_run_names_the_working_directory` |
| `mds lint` | `Fixed:`, `Partially fixed:`, `Would fix:` | a file argument as typed; a directory's entry below the directory argument as typed: `Fixed: fix/deep/f.mds`; stdin `<stdin>` | `lint_names_a_file_argument_as_typed_and_its_findings_by_its_file_name`, `a_partial_fix_of_a_file_is_announced_after_the_findings_it_leaves`, `no_listed_build_check_or_lint_run_names_the_working_directory` |
| `mds lint` | the `---` and `+++` header of a `--fix --diff` | as the status lines name the input | `lint_names_a_file_argument_as_typed_and_its_findings_by_its_file_name` |
| `mds lint` | the `[<file>:<line>:<column>]` header of the source frame of a rule's finding, and the JSON `file` key | a file argument's file name: `warn.mds` for `sub/warn.mds`; a directory's entry's path relative to the directory argument, `/`-separated on every OS: `deep/warn.mds`; stdin `<stdin>` | `lint_names_a_file_argument_as_typed_and_its_findings_by_its_file_name`, `no_listed_build_check_or_lint_run_names_the_working_directory` |
| `mds lint` | `warning: in <mds.json>: unknown lint rule …` | `mds.json` as reached, the way the input led to it, as a config error names it: `./mds.json` for `mds lint .`, `sub/../mds.json` for `mds lint sub`, and a nested `mds.json` of a directory run below the directory argument as typed: `./sub/mds.json` | `unknown_rule_warning_names_the_mds_json_as_the_input_reached_it` |
| `mds watch` | `Watching <entry>` | as typed, `..` kept and a symlinked directory named by the link; an auto-detected entry by its file name | `watching_names_the_entry_and_the_directory_as_typed`, `watching_names_a_path_reached_through_a_symlink_by_the_link` |
| `mds watch` | `Watching directory <dir>` | as typed, `.`, `./`, `..` and `sub/..` included | `watching_names_the_entry_and_the_directory_as_typed`, `watching_names_a_path_reached_through_a_symlink_by_the_link`, `watch_dot_forms_watch_the_canonical_directory` |
| `mds watch` | `Compiled to` at startup | as `mds build` names the output: `sub/page.md`, `./x.md`, `src/a.md`, `o2/page.md`, `o3/y.md`, `./dist/p.md` | `watch_startup_names_an_out_dir_and_a_config_output_dir_as_build_does`, `recompiled_and_removed_name_each_output_as_typed` |
| `mds watch` | `Recompiled <output>` | as its `Compiled to`; `<stdout>` under `-o -` | `recompiled_and_removed_name_each_output_as_typed`, `watching_names_a_path_reached_through_a_symlink_by_the_link` |
| `mds watch` | `Wrote an empty output: <output>` | as its `Recompiled`: `e1/page.md`, `./page.md`, `o3/sub/a.md` | `an_emptied_output_is_named_as_its_recompiled_line_names_it` |
| `mds watch` | `Removed <output> (source deleted)` | as its `Compiled to` | `recompiled_and_removed_name_each_output_as_typed`, `removed_names_the_output_as_typed_when_the_vars_file_changes_in_the_same_batch` |
| `mds watch` | `warning: could not remove <output>` | as its `Compiled to` | `an_output_that_cannot_be_removed_is_named_as_typed` |
| `mds watch` | `Kept <output>: not written by this session`, `Kept <output>: not written by this source`, `Kept <output>: changed since it was written` — after a change of kind, each followed by `; not overwritten` | as its `Compiled to` would: `notes/todo.json`, `out/c.md`, `./chat.md`, `notes/chat.md`, `src/chat.json`, `notes/a.md`, `out/page.md` | `watch_keeps_the_hand_written_siblings_of_a_deleted_source`, `watch_keeps_an_output_edited_since_the_session_wrote_it`, `watch_removes_the_old_output_of_a_changed_kind_only_when_it_wrote_it`, `watch_writes_a_file_whose_kind_changed_to_that_kinds_output`, `watch_never_writes_over_a_file_it_did_not_write_when_the_kind_changes`, `watch_never_writes_over_a_file_that_appears_while_a_change_of_kind_is_written`, `watch_never_removes_the_output_of_a_source_that_is_still_there`, `watch_never_replaces_the_output_of_another_source_when_the_kind_changes`, `watch_names_a_file_it_wrote_then_the_user_changed_as_changed`, `watch_replaces_its_own_file_once_the_user_restores_it_when_the_kind_changes`, `watch_tells_an_old_kind_output_in_a_remade_out_dir_is_kept` |
| `mds watch` | **carve-out:** the file name of an output derived from the entry, beside it or below `--out-dir` | the entry's name as the volume holds it, which can differ from the name as typed — for an entry typed in another case on a case-insensitive volume, say: `mds watch PAGE.mds` → `./page.md`, where `mds build PAGE.mds` names `./PAGE.md` | `an_entry_typed_in_another_case_names_its_output_by_the_name_on_disk` |
| `mds watch` | `failed to watch directory <dir>` and `warning: failed to watch <dir>`, for the directory argument, the entry's directory, or a directory below either | as typed; a directory below either, below it as typed: `./lib`, `src/lib` | `a_watched_directory_is_named_as_the_user_typed_it` |
| `mds watch` | `warning: failed to watch vars directory <dir>` | the `--vars` file's directory as typed: `nodir`; `.` for a bare file name | `a_vars_directory_that_cannot_be_watched_is_named_as_typed`, `a_watched_directory_is_named_as_the_user_typed_it` |
| `mds watch` | **carve-out:** `failed to watch directory <dir>`, `warning: failed to watch <dir>` and `warning: failed to watch external dep dir <dir>`, for a dependency's directory outside the entry's directory and the directory argument, unless it is the `--vars` file's | the canonical path the compile reports, since no path the user typed leads to it | `a_watched_directory_is_named_as_the_user_typed_it` |
| `mds watch` | the text of an error writing an output — `cannot write <path>: …` and the write's other errors — and `warning: could not remove stale output <path>: …` | as its `Compiled to`, beside the entry and beside a directory argument's source too: `w1/page.md`, `d1/a.md`, `o2/y.md`; a stale output below `--out-dir` as typed: `o5/a.md` | `watch_names_an_output_as_its_status_line_does_in_an_error_writing_it` |
| `mds init` | `Created <file>`, its `Try: mds build <file>` hint, and `<file> already exists` | as typed; `hello.mds` with no argument | `init_names_the_file_it_creates_as_typed` |
| `mds build`, `mds watch` | the refusal of a relative `-o` or `--out-dir` where the working directory cannot be determined: `cannot determine current directory: <reason>` | names no path | `a_relative_output_location_is_refused_where_the_working_directory_is_gone`, `watch_with_a_relative_out_dir_stops_at_startup_where_the_working_directory_is_gone` |
| `mds build`, `mds check`, `mds fmt`, `mds lint`, `mds watch` | auto-detection in a working directory that cannot be listed: `cannot read directory .: <reason>` | `.` | `auto_detection_in_a_working_directory_it_cannot_list_names_it_as_a_dot` |
| `mds build` (Windows) | `Compiled to` and `Source map written to` below an `--out-dir` that exists | below `--out-dir` as typed, with no verbatim `\\?\` prefix | `compiled_to_and_map_lines_under_an_existing_out_dir_carry_no_verbatim_prefix`, `dir_build_out_dir_status_line_has_no_verbatim_prefix_on_windows` |
| `mds watch` (Windows) | `Watching`, `Watching directory` and `Recompiled` | as typed, with no verbatim `\\?\` prefix | `watch_banner_and_recompiled_lines_carry_no_verbatim_prefix` |

The `failed to watch` lines print only when the file watcher refuses a directory, which these tests have no way to make it do for a directory that exists, so their rule is pinned by a unit test of the function that names the directory — and `crates/mds-cli/tests/print_discipline.rs` checks that each of them names it through that function — and the cause after the colon by a unit test of the function that drops the paths the watcher lists. The `--vars` file's directory is pinned by a run as well, whole line and cause included, its bare-file-name arm on macOS only: its watcher refuses the empty path that stands for the working directory, where the Linux and Windows watchers watch the working directory instead. The case-variant row's test runs where the volume does not tell case apart (macOS by default), and each Windows row's tests on Windows only. `crates/mds-cli/tests/path_labels.rs` checks that every row cites at least one test, that each test the table cites is defined in exactly one file and not marked ignored, and that the table cites, row by row, the tests that file lists for it.

### 7.11 `mds cache clear`

```bash
mds cache clear
mds cache clear --cache-dir .mds-cache
```

The command clears the per-user entry folder by default. `--cache-dir <DIR>` selects a
folder under the rules in §4.12 "Response cache". The command does not require
`--allow-net` or `--cache`. It does not read or create a key. If the folder is absent,
the command does not create it.

The command removes only regular files that start with the cache format tag and version.
It checks names with 64 lowercase hex digits and the platform's temporary file names:

- Unix: `.mds-tmp-<16 lowercase hex digits>.tmp`
- Windows: `.mds-tmp-<6 ASCII letters or digits>.tmp`

It skips symbolic links and does not check the entry MAC. It keeps the key and other
files. It keeps temporary files without the full prefix. If the command detects a change
when it checks a file, it counts that file as kept. The walk checks at most 8,192 names.

On success, stderr gives `removed N cache entries; kept M files`. The counts cover only
the names that the walk checks. An absent folder gives zero counts. At the walk limit,
stderr also gives `notice: the response cache clear walk reached its limit (8192 names)`.
`--quiet` suppresses the counts and notice. The command writes nothing to stdout.

Success exits 0. The walk limit does not change this code. A folder, list or removal
error exits 2 (`mds::io`). A closed stdout or stderr pipe does not change the exit code.

Tests in `crates/mds-cli/tests/cli_cache.rs`: `clear_removes_entries_but_keeps_the_key_and_other_files`,
`clear_keeps_a_link_with_an_entry_name`, `clear_reports_when_the_walk_stops_at_its_limit`,
`cache_dir_refuses_a_link_for_build_and_clear` and `cache_dir_refuses_a_root_for_build_and_clear`.
Tests in `crates/mds-cli/tests/broken_pipe.rs`:
`cache_clear_with_stdout_closed_exits_0_and_removes_the_entry` and
`cache_clear_with_stderr_closed_exits_0_and_removes_the_entry`.

### 7.12 Build manifest

Use `mds build --manifest <PATH>` or set `build.manifest.path` in `mds.json` (§7.8).
A stdin build does not read `mds.json`, so it ignores `build.manifest.path`.
Use `--manifest <PATH>` for stdin. See `stdin_without_a_manifest_flag_stays_plain`.
If neither applies, the build writes no manifest. See `plain_build_keeps_its_output_and_writes_no_manifest`.
`mds watch` does not write a manifest. See `watch_writes_no_manifest_with_a_configured_path`.

Use the manifest to detect changes in recorded bytes. It does not prove their origin.
Each manifest write replaces the file as a whole. If a source fails to compile, the build
keeps the prior manifest. A directory build can still write outputs for sources that succeed.
If stdout closes before `mds` can write its output, `mds` keeps the prior manifest.
See `the_next_manifest_replaces_the_previous_output_records`,
`directory_writes_other_outputs_and_keeps_the_previous_manifest_on_failure`, and
`a_closed_stdout_keeps_the_previous_manifest`.

**Path rules.** The manifest path cannot also name an output or a file the build reads.
This rule also applies to a file that `--tls-root` names.
An output path must be below the manifest base. `mds` refuses forbidden characters (§4.6)
in the typed or resolved manifest path. These refusals exit 2. See
`refuses_known_collisions_before_compile_and_preserves_files`,
`refuses_a_manifest_at_a_tls_root_path`,
`refuses_a_manifest_read_as_data_before_an_output_write`, `refuses_output_outside_the_base`,
`refuses_forbidden_and_non_relative_config_paths_before_write`, and
`a_resolved_forbidden_manifest_path_refuses_the_build`.

For a destination from `build.manifest.path`, use a relative path with no `..` or `.git` component.
End the file name in `.json`. The `.git` and `.json` checks do not distinguish ASCII letter case.
If the file exists, `mds` replaces it only if it fits the manifest size limit and has the MDS manifest format.
These refusals report `mds::io` and exit 2. These rules do not apply to a path from `--manifest`.
See `config_manifest_accepts_only_json_names`, `config_manifest_refuses_git_components`,
`config_manifest_keeps_unrelated_json`, `config_manifest_keeps_an_oversized_report`,
`config_manifest_creates_and_replaces_a_report`, and `typed_manifest_accepts_a_non_json_name_and_replaces_a_file`.

If two directory outputs have the same manifest key, `mds` refuses the second output.
The build reports `mds::io` (exit 2) and writes no manifest.
See `directory_manifest_refuses_duplicate_output_keys`.

**Format.** The file contains UTF-8 JSON with two-space indents and a final LF.
`manifest_version` comes first and has value `1`. Other object keys use byte order.
The format uses JSON escapes for forbidden path characters in string values.
See `canonical_manifest_matches_golden_bytes` and
`canonical_values_escape_forbidden_characters_and_sort_objects`.

| Field | Contents | Test |
|---|---|---|
| `mds_version` | Version of `mds` that wrote the file. | `canonical_manifest_matches_golden_bytes` |
| `config` | If a config applies, its `path` (`mds.json`) and `sha256`. | `config_route_records_each_file_read_and_the_config` |
| `run` | `mode` is `file`, `directory` or `stdin`. `base` is `config` if a config applies. Otherwise it is `entry` (source folder), `directory` (directory argument) or `cwd` (stdin). `variants` is `true` for `--all-variants` and `false` for a plain build. | `canonical_manifest_matches_golden_bytes`, `config_route_records_each_file_read_and_the_config`, `file_routes_record_exact_output_and_raw_entry_bytes`, `directory_records_exact_artifacts_and_each_sources_inputs`, `stdout_and_stdin_record_exact_bytes_and_stdin_data_reads`, `all_variants_record_each_output_and_refresh_the_configured_manifest` |
| `variants` | A plain build has only `default`. A variant manifest has one entry for each name from `mds.json`. Each entry has `outputs`, `variables` and, if the build uses `--vars`, `vars_file`. | `canonical_manifest_matches_golden_bytes`, `hidden_vars_have_no_value_or_hash_unless_named_in_config`, `all_variants_record_each_output_and_refresh_the_configured_manifest`, `a_variant_override_does_not_allow_a_vars_file_hash` |
| `outputs` | Maps relative paths or `stdout` to records with `bytes`, `entry`, `inputs`, `inputs_outside_base`, optional `pages`, `remote` and `sha256`. Each sidecar has its own record. An inline map is part of the main output bytes. | `canonical_manifest_matches_golden_bytes`, `stdout_and_stdin_record_exact_bytes_and_stdin_data_reads`, `maps_and_messages_are_hashed_as_written` |
| `inputs` | Relative paths and raw file hashes for each output's compile. The stdin key is `stdin`. Each input outside the base only adds to `inputs_outside_base`. | `config_route_records_each_file_read_and_the_config`, `stdout_and_stdin_record_exact_bytes_and_stdin_data_reads`, `an_input_outside_the_manifest_base_is_counted_only` |
| `pages` | Maps each OKF page's `inputs` key to its first-use `id`, normalized `status` and `type`. The record has no page body or other metadata. A bundle-root `index.md` is only an input. If there are no in-base pages, the field is absent. | `manifest_pages_use_input_keys_and_keep_only_page_labels` |
| `remote` | HTTP answer records with the declared URL `template`, `method`, `status` and `body` hash. A cache replay of the same answer gives the same record. | `remote_records_keep_templates_and_match_cache_replay` |

For each output, the manifest has one HTTP answer record per request ID. It adds
`headers` only to a record whose answer supplies an envelope. The hash uses the headers
that the envelope keeps.
If body and envelope entries use the same request, its record has `headers`.
See `remote_records_keep_templates_and_match_cache_replay`.
If a GET and a HEAD use the same URL, a body-only GET does not get the HEAD envelope's
header hash. See `only_the_envelope_method_records_headers_for_one_url`.
After a cross-origin redirect, only the answer that supplies the envelope gets `headers`.
See `only_the_final_answer_records_headers_after_a_cross_origin_redirect`.
The join uses request IDs in memory only. See `one_response_binds_a_body_entry_and_an_envelope_entry`
and `remote_records_keep_templates_and_match_cache_replay`.

File keys are relative to the base and use `/` on all platforms. See
`relative_paths_use_components_and_forward_slashes` and
`directory_records_exact_artifacts_and_each_sources_inputs`.
Hashes use `sha256-` plus the standard Base64 form of the SHA-256 digest. The output
hash uses the exact bytes that `mds` emits. The file input hash uses the exact bytes
that `mds` reads. CRLF and LF give different input hashes. For consistent Git checkouts,
add `*.mds text eol=lf` to `.gitattributes`. See
`canonical_manifest_matches_golden_bytes` and `file_routes_record_exact_output_and_raw_entry_bytes`.

**Values.** `variables` records runtime variable names. If the effective value comes from
variant `vars` or `record_values` names the variable, its record is `{"value": ...}`.
Otherwise its record is `"unrecorded"`, with no hash. A flag override of a variant value
uses `"unrecorded"` unless `record_values` names it. See
`a_flag_override_is_hidden_but_an_unoverridden_variant_value_is_clear`.

`vars_file` gives a hash only if `record_values` names every key in that file.
This rule includes keys with overrides from a variant. Otherwise `vars_file` is `"unrecorded"`.
The vars file has no entry in `inputs`. See `a_variant_override_does_not_allow_a_vars_file_hash`.
If the vars file resolves to `mds.json`, `mds` exits 2 before the compile.
If a compile reads the vars file, `mds` exits 2 and writes no output from that compile.
Neither refusal writes a manifest. The rules also apply if `record_values` names every key.
See `manifest_refuses_the_config_as_a_vars_file` and
`manifest_refuses_the_vars_file_as_a_compile_input`.

The `body` and any `headers` hash use `"unrecorded"` for a request with a secret header or
an answer with a host secret value. If a GET or HEAD request with such a header gets a 3xx answer,
hashes for that method use `"unrecorded"` for the full compile. This includes a shared answer
after a redirect. See `remote_digests_hide_secret_requests_and_answers`,
`remote_digests_stay_unrecorded_after_a_cross_origin_redirect`, and
`shared_remote_answer_stays_unrecorded_after_a_cross_origin_redirect`.

**Size limits.** The manifest file has a 10 MiB limit after JSON escaping. Each
recorded output has a 50 MiB limit on its final bytes, including an inline map or
messages JSON. These limits give `mds::resource_limit` (exit 3). See
`writer_rejects_size_after_escape_expansion`, `recorded_output_cap_is_the_core_output_cap`,
and `final_messages_bytes_over_the_cap_are_not_written`.

**Directory record limits.** The count ceiling is 100,000 output records, independent of the 10 MiB limit.
The size limit can apply at a lower count. Each output has a separate ceiling of 10,000 inputs and 512 remote records.
Each input key has a 4,096-byte limit. Each URL template has an 8,192-byte limit.
Each page key must match an input key. The page hash comes from that compile's recorded read in `inputs`.
The page record does not compute or store a second hash. `--manifest` does not change the compiled bytes.
Each page `id` has a 4,096-byte limit. The writer records `type` or `status` over 1,024 bytes as `unrecorded`.
Page records count toward the size limit. With short keys and labels, about 40 outputs with 1,024 pages each can fit.
The actual capacity depends on the full JSON size, not a fixed page record count.
If two directory compiles read different bytes from the same page, the build reports `a file changed between directory compiles`.
It keeps the prior manifest. See `manifest_page_labels_apply_the_byte_limit_per_field`.
`mds` checks these limits before it adds the output and any sidecar to the manifest.
If a count or byte limit fails, `mds` reports `mds::resource_limit` (exit 3) and writes no manifest.
See `directory_record_stops_at_the_output_count_limit`,
`directory_record_refuses_an_output_over_the_input_count_limit`,
`directory_record_refuses_an_output_over_the_remote_count_limit`,
`directory_record_checks_input_key_bytes_before_insert`, and
`directory_record_checks_template_bytes_before_insert`.

Before `mds` adds the output and any sidecar, it checks a lower bound on the manifest size.
If this bound exceeds 10 MiB, `mds` skips all remaining files and variants and leaves any prior manifest unchanged.
The final file size check still includes JSON escapes and white space.
See `directory_record_refuses_a_batch_that_exceeds_the_size_budget`,
`directory_manifest_size_limit_stops_the_run_and_keeps_the_report`, and
`directory_manifest_size_limit_skips_later_variants`.

**Recorded value limit.** A recorded value can have up to 60 nested array or object levels.
For a deeper value, `mds` reports `mds::resource_limit` (exit 3) before it compiles, sends any requests, or writes any files.
See `single_recorded_value_depth_limit_preserves_artifacts` and `directory_recorded_value_depth_limit_preserves_artifacts`.

**Lock check.** Use `mds build --locked` with the same build options and manifest path.
If neither `--manifest` nor `build.manifest.path` supplies a path, `mds` exits 2.
If the file is missing, `mds` gives `manifest not found: <path>` and exits 2 before the compile.
See `locked_reads_the_configured_manifest_unless_the_flag_sets_the_path`,
`missing_manifest_is_refused_before_compile_in_both_routes`, and `refuses_missing_manifest_with_escaped_path`.

The reader applies the 10 MiB manifest cap before it parses JSON. It refuses an unknown
`manifest_version` or a different `run.mode`, `run.base`, or `run.variants` with exit 2.
It gives fixed text for invalid JSON, duplicate keys, unknown fields, invalid hashes, and invalid path keys.
It also refuses more page records than inputs, unknown page fields, a page key absent from `inputs`, or a page field over its byte limit.
See `refuses_invalid_page_records_without_echo`.
See `applies_file_byte_limit_before_the_json_prepass`, `refuses_unknown_manifest_version_before_the_versioned_fields`,
`refuses_different_run_shape`, `refuses_invalid_json_and_duplicate_keys_without_echo`,
`refuses_unknown_fields_at_each_record_level`, `refuses_bad_hashes_in_each_hash_field`, and
`refuses_bad_path_keys_without_echo`.

A plain lock check refuses a variant manifest, and `--all-variants --locked` refuses a plain manifest.
This also applies to a variant named `default`. See `a_variant_named_default_does_not_match_a_plain_lock_in_either_direction`.
For a variant manifest, the lock compares variants by name. An added or removed variant is a difference (exit 4).
The lock reports removals even if the current config defines no variants. See
`lock_reports_added_and_removed_variants_without_writes`. If one variant fails to compile, the lock still
checks variants that succeed. See `lock_keeps_checks_for_a_successful_variant_if_another_fails`.
A failed build of a variant does not replace the manifest. See `a_failed_variant_cannot_replace_the_manifest_of_a_successful_run`.

`mds` recompiles in memory and compares the output, input, page, HTTP answer and variable records.
It also compares the bytes on disk at the current build's output paths with the rebuilt bytes.
If an edit changes only a comment, the input hash changes. Without source maps, the output hash stays the same.
The lock check reports input drift and exits 4. See `a_comment_only_edit_causes_input_drift_but_keeps_the_output_hash`.
With source maps, line positions or embedded source can change. An inline map is part of the main output hash.
A path found only in the old manifest is a label, not a file to open.
For `stdout`, the check compares the rebuilt record and emits no compiled bytes.
See `matching_disk_and_manifest_edits_do_not_match_the_rebuild`, `a_removed_output_key_is_not_opened`,
`locked_stdout_compares_the_rebuild_without_writing_stdout`,
`live_remote_drift_is_reported_even_when_rendered_text_does_not_change`, and
`variable_drift_names_the_variable_without_either_value`.

The check lists differences on stderr by key: `output`, `output missing`, `input`, `pages`, `remote`, and `variable`.
The lines show hashes, counts or whether a record is present, as applicable. They identify added and removed records.
A `pages` line gives the output key, the page key and the field that differs, but no page value.
See `lock_accepts_page_records_and_reports_page_field_drift_without_values` and
`lock_compares_absent_page_records_in_both_directions`.
On a difference, stderr can show output, input, and HTTP body and header hashes.
Share the log of a locked build only with people who may see the manifest.
If one source fails, the check still reports removed outputs of other sources.
See `a_compile_failure_does_not_hide_an_unrelated_removed_output`.
Variable lines name the variable or `vars_file` but show no values. An `unrecorded` value has no hash to compare.
The list ends with one `help:` line (§7.10). See `directory_lock_lists_each_kind_of_drift_and_keeps_stale_files`,
`live_remote_drift_is_reported_even_when_rendered_text_does_not_change`,
`variable_drift_names_the_variable_without_either_value`, and `hidden_vars_have_no_value_or_hash_unless_named_in_config`.

A match exits 0 unless an error applies. A change only to `mds_version` gives a warning and counts as a match.
A missing output counts as a difference, even if its output directory is absent. A difference gives `mds::lock_mismatch` (exit 4).
An unreadable disk output or one over 50 MiB gives exit 2 (§7.9).
For a token budget breach during a lock check, see §7.8 and `locked_budget_breach_exits_five_unless_the_lock_differs`.
See `cached_lock_keeps_all_bytes_and_times`, `version_only_drift_warns_and_succeeds`,
`directory_lock_lists_each_kind_of_drift_and_keeps_stale_files`,
`reads_the_exact_output_cap_but_refuses_one_extra_byte`, and `a_directory_output_read_failure_outranks_a_lock_difference`.

The check does not write outputs, sidecars, the manifest or cache files. It does not remove stale outputs.
With `--cache --offline`, it does not create cache folders or a key.
If a cache folder or key is absent, there is no cache to replay. A request with no cache entry exits 2.
Without `--cache`, a lock check can fetch fresh answers if the network flags permit it.
For an envelope, a change to a recorded header hash also counts as a difference.
Use `--cache --offline` to compare with a cached answer instead.
See `remote_records_keep_templates_and_match_cache_replay`, `cached_lock_keeps_all_bytes_and_times`, `locked_directory_does_not_remove_a_stale_output`,
`locked_cache_miss_does_not_create_cache_folders`, `locked_cache_miss_does_not_replace_a_missing_or_invalid_key`, and
`live_remote_drift_is_reported_even_when_rendered_text_does_not_change`.

The manifest tests are in `crates/mds-cli/tests/cli_manifest.rs` and `crates/mds-cli/tests/cli_watch.rs`.
The lock integration tests are in `crates/mds-cli/tests/cli_lock.rs`.
The variant manifest and lock tests are in `crates/mds-cli/tests/cli_variants.rs`.
The format and reader unit tests are in `crates/mds-cli/src/build/manifest.rs` and `crates/mds-cli/src/build/lock.rs`.
The record limit tests are in `crates/mds-cli/src/build/record.rs`. The exit code tests are in `crates/mds-cli/src/build.rs`.

### 7.13 `mds diff`

```bash
mds diff template.mds --variant baseline --variant candidate
mds diff template.mds --rev HEAD~1 --rev HEAD
```

Give a file entry and exactly two `--variant` flags or exactly two `--rev` flags.
Do not mix the flags. Do not use stdin or a directory.
The first flag names the old output and the second names the new output.
Both compiles use the applicable variable order from §7.2. The command writes no build output or manifest.
For a variant comparison, each compile checks its static import graph before it reads pages or modules.
It refuses new read paths that this check did not prove. A revision comparison reads only its Git tree.
Use the comparison to detect drift, not to prove origin.
See `exactly_two_variant_flags_are_required`, `diff_rejects_stdin_and_directories`,
`changed_outputs_print_a_labeled_diff_in_flag_order_without_writes`, and
`exactly_two_revision_flags_are_required_and_conflict_with_variants`.

If the compiled bytes differ, `mds diff` writes a unified diff to stdout.
The `---` and `+++` labels use `<file> (<variant>)` or `<file> (<revision>)`.
The command escapes each field. See §7.10.
A terminal shows each changed line even if two different bytes have the same display form.
A pipe keeps the original line content. See `labeled_diff_shows_changes_with_the_same_terminal_display`.
Use `--quiet` to omit the status on stderr, not the patch or errors. See
`changed_outputs_print_a_labeled_diff_in_flag_order_without_writes`,
`a_compile_error_does_not_print_a_patch`, and
`labeled_diff_escapes_both_label_fields_in_terminal_and_pipe_modes`.

The diff search has a five-second limit and can return an approximate edit sequence.
The limit does not cover the compile, input preparation, or patch output.
See `labeled_diff_has_a_time_bound_for_large_different_outputs`.

For URL data, use `--from-cache <ORIGINS>` with the origin syntax of `--allow-net` (§7.2).
Use `--cache-dir <DIR>` to select a cache folder instead of the per-user folder.
This mode reads fresh entries from an existing response cache and sends no requests.
It does not create a cache folder on a miss. `--allow-net` and `--allow-methods` are not valid diff flags.
See `clap_refuses_flags_that_grant_network_sends`, `a_cache_hit_supplies_both_variants_without_a_new_connection`,
and `a_cache_miss_refuses_the_url_without_a_connection`.
The diff cannot supply a secret header. See `offline_diff_refuses_a_secret_header_without_a_connection`.

#### Revision comparison

`--rev` compares two Git revisions, not a revision and the working tree.
Each side reads the entry, its dependencies, and the nearest `mds.json` from its own tree.
The command reads raw blobs. It does not apply checkout filters.
It does not write build files, change the working tree or index, or create a checkout in a temporary folder.
See `revision_diff_reads_tree_sources_without_writes` and `revision_diff_uses_raw_blobs_with_different_eol_attributes`.
For consistent line endings in working tree builds, add `*.mds text eol=lf` to `.gitattributes` (§7.12).

Use Git 2.45 or later on `PATH`. The command uses read-only Git plumbing and does not start a shell.
Git does not prompt or fetch missing objects. `mds` does not display Git stderr.
See `git_probe_requires_lazy_fetch_switch` and `revision_diff_does_not_fetch_a_missing_partial_clone_blob`.
The command refuses invalid revision text before it starts Git. A revision takes at most 256 bytes.
See `git_revision_check_refuses_invalid_text_before_git` and `control_and_oversize_revisions_report_escaped_bounded_text`.

The 16 MiB limit counts all tree listing bytes for each revision.
The 10,000-file limit counts regular files with a `.mds`, `.md`, `.json`, `.yaml`, or `.yml` suffix.
This count includes oversized files but excludes symlinks and submodules.
The command checks each eligible blob's size before it requests the content.
If a blob exceeds 10 MiB, the command does not request its content.
If an entry, import, data file, or nearest `mds.json` lookup needs that blob, the command returns exit 2.
Other file limits for data and config still apply.
The 64 MiB total per revision counts only the content of eligible UTF-8 files at or below 10 MiB.
Each batch response header has a 128-byte limit. Git reads for both revisions share one 30-second limit.
On a Git read failure, the command stops the direct child and waits for it to exit.
Cleanup allows up to two more seconds for the reader to finish. After that, the command returns exit 2.
See `git_reader_error_kills_and_reaps_the_direct_child`,
`git_timeout_kills_and_reaps_child_with_or_without_stdout`, and `git_timeout_bounds_reader_cleanup`.
For the byte and file limits, see `revision_diff_refuses_a_tree_over_its_file_or_listing_limit`,
`revision_diff_refuses_retained_text_over_64_mib_per_revision`,
`git_batch_header_checks_object_and_byte_cap`, `git_batch_counts_only_kept_text_bytes`,
`revision_diff_skips_an_unused_oversize_blob`, `an_entry_over_the_limit_fails`,
`revision_diff_names_an_oversize_import`, `revision_diff_names_an_oversize_data_file`,
and `revision_diff_refuses_an_oversize_nearest_config`.

Git read errors give exit 2. These messages do not include Git output:

| Condition | Message |
|---|---|
| Git executable is not on `PATH` | `git executable not found` |
| Git does not accept the option that prevents fetches | `git 2.45 or later is required` |
| A required blob is not present | `git object is missing` |
| A tree listing exceeds the byte limit | `git output exceeds its byte limit` |
| A tree has too many eligible files | `git revision tree exceeds its file limit` |
| A file that the comparison needs exceeds the blob byte limit | `git blob exceeds its byte limit: <escaped key>` |
| The blobs exceed the total byte limit | `git revision blobs exceed their total byte limit` |
| The Git phase exceeds its time limit | `git phase exceeded its time limit` |

See `git_not_on_path_has_a_fixed_error` and the Git tests above.
For URL data in revision mode, `--from-cache` uses each tree's network config.
See `cache_replay_uses_each_tree_config_without_a_new_request`.

#### Exit codes

| Code | Meaning | Test |
|---|---|---|
| `0` | The compiled bytes match. No patch. | `equal_outputs_exit_zero_without_a_patch` |
| `1` | Template error or variable flag conflict. No patch. | `a_compile_error_does_not_print_a_patch`, `diff_rejects_a_key_in_both_flags_before_compile_or_write` |
| `2` | Usage or I/O error, including an offline cache miss. | `exactly_two_variant_flags_are_required`, `a_cache_miss_refuses_the_url_without_a_connection`, `a_batch_run_ignores_a_closed_stdout_and_reports_any_other_failure` |
| `3` | Compile resource limit. | Shared exit mapping: `exit_code_distinguishes_data_network_and_limit_failures` |
| `4` | The compiled bytes differ. | `changed_outputs_print_a_labeled_diff_in_flag_order_without_writes` |
| `101` | Internal compiler error. | Shared exit mapping: `exit_code_maps_internal_failures_to_101` |

If both compiles fail, the higher rank in §7.9 wins. See `two_failed_compiles_return_the_higher_exit_code_in_either_order`.
A closed stdout or stderr pipe does not change the exit code. See
`diff_with_stdout_closed_exits_4`, `diff_with_stderr_closed_exits_4`,
`revision_diff_with_stdout_closed_exits_4`, and `revision_diff_with_stderr_closed_exits_4`
in [`broken_pipe.rs`](crates/mds-cli/tests/broken_pipe.rs).
The revision route returns 101 with no patch on a compile panic. See
`revision_diff_compile_panics_do_not_print_a_patch` in [`panic_hook.rs`](crates/mds-cli/tests/panic_hook.rs).
The integration tests are in [`cli_diff.rs`](crates/mds-cli/tests/cli_diff.rs) and
[`cli_diff_rev.rs`](crates/mds-cli/tests/cli_diff_rev.rs). The Git unit tests are in [`git.rs`](crates/mds-cli/src/git.rs).
The renderer and stream tests are in [`output.rs`](crates/mds-cli/src/output.rs).
The shared compiler exit tests are in [`build.rs`](crates/mds-cli/src/build.rs).

---

## 8. Lint Rule Catalog

Rules default to the severities shown below — **not all rules default to `warn`**. Override per rule in `mds.json` or via the `rules` option (library API). Severity values: `"warn"`, `"error"`, `"info"`, `"off"`.

| Rule | Default Severity | Fixable | Tier | Description |
|------|-----------------|---------|------|-------------|
| `unused-variable` | warn | no | C | A frontmatter variable or a data entry (§4.12) is defined but never referenced in the template body. |
| `unused-import` | warn | suggestion¹ | B | An `@import` statement imports a name that the file does not use. Use of a page member counts as use of its alias. |
| `unused-function` | warn | suggestion¹ | B | A `@define` function is defined but never called in the file. |
| `shadow-variable` | info (default-off²) | no | C | A variable declared in an inner scope (e.g. `@for`) shadows an outer-scope variable or data entry of the same name. |
| `empty-block` | warn | yes (A)³ | A | An `@if`, `@elseif`, `@else`, `@for`, `@define` or `@message` body has no content other than whitespace or comments. The fix must preserve comments (§7.5). |
| `redundant-else` | warn | no | C | An `@else` block whose body is structurally identical to the preceding `@if`/`@elseif` then-body (detected via structural equality). Tier C — never auto-fixed. |
| `unreachable-branch` | **error** | yes (A)³ | A | A branch condition (`@if`/`@elseif`) is always-true (with later branches) or always-false, making some code dead. |
| `duplicate-import` | **error** | yes (A) | A | The same file is imported more than once in a single file (modulo alias). |
| `duplicate-export` | **error** | yes (A) | A | The same export name is defined more than once in a single file. |
| `legacy-interpolation` | warn | yes (A) | A | A legacy `{x}` interpolation can use `{{x}}` instead. |
| `literal-directive` | warn | no | C | A conditional line stays literal without the indent opt-in, or in an unmarked fence with `@if …:` before `@end`. The rule also reports literal [comment look-alikes](#comments). It skips fences with `mds` as the first info word. |
| `insecure-data-origin` | warn | no | C | A request map of a URL data entry (§4.12) names an `http://` URL. The http scheme does not encrypt the request or the response. The rule reads the declarations only and sends no request. |
| `literal-credential-header` | warn | no | C | A URL data entry (§4.12) sets a header to literal text, and the lower-case header name contains `token`, `secret`, `api-key`, `apikey` or `password`. A value with a `{{…}}` reference is not reported. The message names the entry and the header, never the value. Use the secret form `{secret: NAME, prefix: ''}`. |
| `cross-origin-reference` | warn | no | C | A URL data entry (§4.12) with a secret header or an effect method (any method but GET and HEAD) references a URL entry of the module with another literal origin, or a name that is not a frontmatter key or an entry of the module (a runtime value). The rule reads direct references only, and it reports a name that the host never sets as a runtime value. The message names the entries and the variable, never a value. The strict origin option of a host refuses the same references in a step compile with `mds::network_denied` at the `reference-origin` check. |

¹ **`unused-import` is report-only in practice**: `fixable` is always `false` for this rule. A file that triggers `unused-import` contains at least one `@import` directive, making it non-*structural-standalone* (see below); Tier B fixes require a structural-standalone file. The rule is still useful — the warning clears as a side effect of applying other fixes (e.g. removing a duplicate import that was also the unused one). To silence it, set `"unused-import": "off"` in `mds.json`.

² **`shadow-variable` is default-off**: it emits at `info` severity but is suppressed at the `info` level by default (only shown when explicitly enabled via `mds.json`). `info`-severity findings never affect the exit code.

³ **Tier A block-spanning fixes**: The fix planner uses `end_offset` (threaded into `IfBlock`, `ForBlock`, `DefineBlock` AST nodes) to perform whole-block removal — the complete span from the opening directive through the matching `@end`. The reverify gate still applies fail-closed: if the resulting source does not recompile cleanly or produces different output, the fix is reported but not written to disk. Previously (before the `end_offset` work landed) the planner could only remove the opening directive line, leaving `@end` orphaned and causing the gate to always refuse; that limitation is now resolved.

**Comment look-alikes.** `literal-directive` checks literal text and code content, not interpolation contents.
It reports `@#` after an ASCII indent, quote markers, or a bare CR, U+0085, U+2028 or U+2029 within literal text.
It also recognizes the invisible prefix characters in [Comments](#comments) where the marker stays literal.
In fences, it checks comment look-alikes with or without `+mds`. The `mds` label still exempts the fence.
A comment look-alike does not need an `@if` and `@end` pair to get a warning in an unmarked fence.
The rule reports at most one comment look-alike per physical source line, within the diagnostic cap.
Its span covers that line without its LF or CRLF. The message and help use fixed text. There is no fix.

A list item such as `- @#` does not get this warning.
A prefix that an interpolation supplies at runtime does not get this warning either.
An interpolation later on a line does not hide a literal prefix that the rule can see.

**Tier concepts:**

- **Structural-standalone** (gates Tier B `--fix`): a file with no `@import`, `@extends`, or use as a partial target. A file that triggers `unused-import` is, by definition, not structural-standalone.
- **Compile-clean** (gates the output-equality reverify for Tier B): a file that compiles successfully without any runtime `--vars`. The reverify checks that removing the unused import or function produces byte-identical compiled output.

**Tier A** fixes always apply (`--fix`) and are gated by a post-fix reverify (recompile-success + no-new-diagnostics + output byte-equality). The reverify lints the fixed source under the file's own name, so a partial's fixed source is checked as a partial and its findings compare with the original's (#309). **Tier B** fixes apply only when the file is structural-standalone. **Tier C** rules are report-only — never auto-fixed.

**Data entries.** The lint rules see each `data:` entry (§4.12) as a declaration of its own kind, not as a frontmatter variable. No lint reads a data file.

- `unused-variable` skips the frontmatter keys `imports`, `type`, `extends`, `prompt`, `data` and `indented-directives` (`data_entries_are_facts_of_their_own_kind_with_key_offsets` in `crates/mds-core/src/lint/facts.rs`). For an entry that the body never references, it reports `Data entry '<name>' is declared in frontmatter but never referenced in the body.`, with the help `Remove the data entry or reference it in the template body.` A partial and a file with `@extends` do not get this finding. A reference in a URL, a header or a body of another entry counts as a use (`lint_reports_an_unused_data_entry_with_partial_and_extends_exemptions` and `lint_counts_a_data_reference_as_a_use` in `crates/mds-core/tests/data_role.rs`).
- `shadow-variable` reports a `@for` loop variable, a `@for` key variable or a `@define` parameter with the name of a data entry, for example `Variable 'settings' (@for loop variable) shadows an outer data entry with the same name.` For a parameter, the kind text is `@define parameter` (`lint_reports_a_loop_variable_that_shadows_a_data_entry` in `data_role.rs`, `a_define_param_named_like_a_data_entry_is_a_shadow_pair` in `facts.rs`).

---

## 9. Complete Example

### Input: `welcome.mds`

```mds
---
name: Alice
items: [apple, banana]
tier: premium
count: 2
debug: false
---

@import "./footer.mds" as footer

@define list(items):
@for item in items:
- {{item}}
@end
@end

Hello {{name}}!

Your items:
{{list(items)}}

@if tier == "premium":
Thanks for being a premium member!
@elseif tier == "pro":
Thanks for being a pro member!
@else:
Upgrade for premium features.
@end

@if !debug:
You have {{count}} items.
@end

@include footer
```

### Output: `welcome.md`

```markdown
---
name: Alice
items: [apple, banana]
tier: premium
count: 2
debug: false
---
Hello Alice!

Your items:
- apple
- banana

Thanks for being a premium member!

You have 2 items.

[footer content here]
```

---

## 10. Editor Integration

### 10.1 File Association

MDS files use the `.mds` extension. To get Markdown syntax highlighting immediately, configure your editor to treat `.mds` as Markdown:

**VS Code** (`settings.json`):
```json
"files.associations": { "*.mds": "markdown" }
```

**Neovim** (`init.lua`):
```lua
vim.filetype.add({ extension = { mds = "markdown" } })
```

**Vim** (`~/.vimrc`):
```vim
autocmd BufNewFile,BufRead *.mds setfiletype markdown
```

**Emacs** (`init.el`):
```elisp
(add-to-list 'auto-mode-alist '("\\.mds\\'" . markdown-mode))
```

**Zed** (`settings.json`):
```json
"file_types": { "Markdown": ["mds"] }
```

**Helix** (`languages.toml`):
```toml
[[language]]
name = "markdown"
file-types = ["md", "markdown", "mds"]
```

**Sublime Text** - create `MDS.sublime-settings` in `Packages/User/`:
```json
{ "extensions": ["mds"] }
```

**JetBrains IDEs** (IntelliJ, WebStorm, PyCharm): Settings → Editor → File Types → Markdown → add `*.mds` pattern.

### 10.2 Frontmatter Detection

The MDS compiler also accepts `.md` files that contain MDS directives. To explicitly mark a `.md` file as MDS, add `type: mds` to the frontmatter:

```mds
---
type: mds
name: Alice
---

Hello {{name}}!
```

The `.mds` extension identifies a module. For a `.md` module, use an unindented `type: mds` line.
The line also accepts `type: 'mds'` or `type: "mds"`, but not a comment after the value.

For a resolved `.md` entry, import, re-export or `@extends` base, MDS compares the line marker with the YAML value at `type`.
A difference gives `mds::import` with `ambiguous module marker`.
A malformed header on a line-marked file reports its header error. A parser limit gives `mds::resource_limit`.
The native resolver and the Node WASM file scanner make this check before they scan the body for imports.
If neither marker identifies a module, a [page alias import](#okf-page-imports) or a [page collection](#okf-page-collections) can accept the file as a page.

The bundler plugins use a separate regex on the first 512 bytes to decide whether to transform a `.md` entry.
That early check can select different files. It does not replace the compiler's marker check.

The opening `---` must start at byte 0. Put [MDS comments](#comments) below the final `---`.
A `.md` file with a comment above the header is plain Markdown.
As an entry, it gives `mds::not_mds` (exit 2). As an import, it gives `mds::import` (exit 1).
An alias import cannot read it as an [OKF page](#okf-page-imports) either. A page also needs `---` at byte 0.
The file does not get the MDS module protection against output replacement (§7.2).

### 10.3 MDS-Specific Highlighting (Roadmap)

File association gives standard Markdown highlighting, but `@` directives and `{{var}}` interpolation appear as plain text. Full MDS highlighting requires dedicated editor support:

**Phase 1 - TextMate injection grammar (VS Code, Sublime Text)**

A VS Code extension adds `mds.tmLanguage.json` to the Markdown grammar scope.
It marks directive keywords such as `@import`, `@if` and `@end`, and interpolations such as `{{var}}`.
It marks `@#` as a comment only at column 0 in the body, outside fences and open interpolations.

**Phase 2 - Tree-sitter grammar (Neovim, Helix, Zed)**

A `tree-sitter-mds` grammar that extends Markdown parsing. Provides structural parsing, enabling code folding, text object selections, and indentation rules in addition to highlighting.

**Phase 3 - LSP server**

A language server (Rust) providing diagnostics, completions, go-to-definition for `@import` paths, hover info for variables, and validation errors. Works across all editors that support LSP.

**Markdown Preview**: The recommended approach is to compile `.mds` → `.md` and preview the output. The CLI supports this: `mds build input.mds -o - | less` or pipe to any Markdown viewer. (`mds build` without `-o -` writes `input.md` beside the source and emits only a status line on stderr.)

---

## 11. Out of Scope

These are intentionally deferred to keep the language simple and the compiler focused:

- TypeScript/JS *language* features (note: runtime bindings for calling the compiler from JS/TS *are* provided via the `@mdscript/mds` npm package; this item refers to in-template scripting, which is out of scope)
- Unbounded recursion: direct recursion is rejected; indirect chains are capped at depth 128 (see §4.5)
- Macros, async functions, streaming
- URL-based imports (remote modules). A `data:` URL entry (§4.12) names data, not a module. Only a host with a network grant (§4.12 "Replay and network access") fetches it; elsewhere a URL entry needs a replay value.
- Function calls in `@if` conditions (e.g. `@if length(items) == 0:`) — not supported
- Function calls in `@for` iterables (e.g. `@for item in split(csv, ","):`) — not supported
- Parenthesized sub-expressions in conditions (e.g. `@if (a || b) && c:`) — not supported
- Negative indexing in `slice()` — clamped to 0 instead
- Array element indexing (`{items[0]}`) — not supported

---

## 12. Grammar Summary

```
file            := frontmatter? ((blank_line | comment_line)* extends)? body
blank_line      := <zero or more whitespace characters other than LF> LF
body            := (directive | text | comment_line)*
comment_line    := "@#" <bytes up to but not including LF> (LF | EOF)
                   (* at column 0, at a body-token boundary, outside fences; see Comments *)
frontmatter     := "---\n" yaml_content "---\n"
indented_key    := "indented-directives:" [ \t]+ ("true" | "false") ([ \t]+ "#" <rest of line>)? [ \t]*
                   (* optional top-level line in yaml_content; see §4.3 *)
data_key        := "data:" <YAML mapping of entry names to sources>
                   (* optional top-level key in yaml_content of an MDS module; see §4.12 *)
data_entry      := identifier ":" (data_path | data_url | request_map | collection_map)
data_path       := ("./" | "../") <path with no "{{"> (".json" | ".yaml" | ".yml")
data_url        := "https://" <literal authority> <path and query; can contain data_ref>
request_map     := <YAML mapping with "url" and the other request fields of §4.12>
collection_map  := <YAML mapping with "pages" and optional "root" directory paths; see §4.12>
data_ref        := "{{" ws dot_path ws "}}"   (* at most 32 segments; "\{{" is a literal "{{" *)
extends         := "@extends" quoted_path
directive       := import | export | define | include | if_block | for_block | message_block | block

import          := alias_import | merge_import | selective_import
alias_import    := "@import" quoted_path "as" identifier
merge_import    := "@import" quoted_path
selective_import := "@import" "{" identifier_list "}" "from" quoted_path

export          := named_export | reexport | wildcard_reexport
named_export    := "@export" identifier
reexport        := "@export" identifier "from" quoted_path
wildcard_reexport := "@export" "*" "from" quoted_path

define          := "@define" identifier "(" params? "):" body "@end"
params          := param ("," param)*
param           := identifier | identifier "=" cond_value
include         := "@include" identifier
if_block        := "@if" condition ":" body ("@elseif" condition ":" body)* ("@else:" body)? "@end"
condition       := or_expr
or_expr         := and_expr ("||" and_expr)*
and_expr        := simple_cond ("&&" simple_cond)*
simple_cond     := "!" dot_path | dot_path ("==" | "!=") cond_value | dot_path
cond_value      := quoted_string | number | "true" | "false" | "null"
number          := "-"? [0-9]+ ("." [0-9]+)?   (* not NaN or Infinity; those are rejected at parse time *)
for_block       := "@for" loop_vars "in" dot_path ":" body "@end"
loop_vars       := identifier | identifier "," identifier
message_block   := "@message" role ":" body "@end"
block           := "@block" identifier ":" body "@end"
                   (* grammar is context-free; `@block` is additionally constrained to top-level only by the parser — see §4.11 Rules *)
role            := bare_role | "{{" message_role_expr "}}"
bare_role       := <any non-empty text up to the trailing ":"> (* literal string; no identifier validation *)
message_role_expr := qualified_call | member_access | function_call | identifier

text          := (raw_text | interpolation | escaped_open)*
raw_text      := <any run containing no "{{" and no "\{{"; single "{"/"}" is ordinary text>
interpolation := "{{" ws (qualified_call | member_access | function_call | identifier) ws "}}"
escaped_open  := "\{{"        (* emits literal "{{" *)
fence_marker  := "+mds"       (* exact last or only word of a fence info string; see §4.3 *)
qualified_call  := identifier "." identifier "(" arguments? ")"
member_access   := identifier ("." identifier)+
function_call   := identifier "(" arguments? ")"
arguments       := argument ("," argument)*
argument        := quoted_string | number | "true" | "false" | "null" | function_call | member_access | identifier
dot_path        := identifier ("." identifier)*
identifier      := [a-zA-Z_][a-zA-Z0-9_]*
identifier_list := identifier ("," identifier)*
quoted_string   := "\"" dq_chars "\"" | "'" sq_chars "'"
dq_chars        := (escape_seq | [^"\\])*
sq_chars        := (escape_seq | [^'\\])*
escape_seq      := "\\\\" | "\\\"" | "\\'"
quoted_path     := "\"" path_chars "\""
```

---

## 13. Status

v0.4.0 - Breaking change release. **Interpolation syntax changed from `{x}` to `{{x}}`** — single `{`/`}` are now always literal text, and `\{{` is the escape for a literal `{{`; run `mds lint --fix` to auto-migrate legacy templates (the `legacy-interpolation` lint rule). `@message {{role}}:` dynamic role syntax updated to use double braces; new `fix_edits` field on `LintDiagnostic` across all binding surfaces. Code fences now correctly recognize tilde fences (`~~~`), indented fences, and blockquoted fences (e.g. `> ``` ...`) as passthrough regions — interpolation and directives are not parsed inside them (#149). Interior whitespace in block bodies and `mds fmt` output now follows the **interior-verbatim with trailing-edge normalization** contract — leading blank lines and interior blank runs are preserved verbatim; only the trailing edge normalizes to one final newline. (`@message` and `@define` bodies still edge-trim via `.trim()` — they strip leading and trailing blank lines.) The `mds fmt` blank-line collapsing rule (R3) has been removed (#150, #151). Cross-type equality comparisons (`string == number`, `boolean != null`, etc.) are now a runtime error (`mds::type_mismatch`) instead of silently returning `false`/`true` — both sides must be the same type (#152). A new `--set-string` CLI flag forces a variable to remain a string regardless of its value, bypassing type coercion; using a key in both `--set` and `--set-string` is now a hard error (#152). `@extends` children now emit the **deep-merged** frontmatter (base < child, reserved keys excluded) instead of only the child's raw frontmatter — base-only keys appear in the compiled output (#154).

v0.3.0 - Auto-formatter (`mds fmt`), intrinsic output format (Markdown vs JSON messages decided by content not a flag), native Python bindings (PyO3).

v0.2.0 - Language enrichment release. Adds built-in functions (18 functions for string, array, and type-conversion operations), default function arguments, and logical operators (`&&`, `||`) in `@if` conditions with short-circuit evaluation and operator-precedence semantics.

v0.1.0 - Initial public release. The core compiler is feature-complete as described in this specification, including negation in `@if` conditions (`!dot_path`), equality/inequality comparisons (`==`, `!=`), the `@elseif` directive, and `NaN`/`Infinity` rejection at parse time.
