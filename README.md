# MDS - Markdown Script

[![CI](https://github.com/dean0x/mdscript/actions/workflows/ci.yml/badge.svg)](https://github.com/dean0x/mdscript/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/mds-cli.svg)](https://crates.io/crates/mds-cli)
[![npm](https://img.shields.io/npm/v/@mdscript/mds.svg)](https://www.npmjs.com/package/@mdscript/mds)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

LLM prompts grow into copy-pasted walls of text that drift across agents, models, and environments. MDS gives you variables, functions, imports, and conditionals so you can write prompts once and compose them everywhere, compiled to clean Markdown.

Built for AI engineers who manage prompt libraries across agents, models, and environments.

## Quick Start

**Install the CLI** (Rust):

```bash
cargo install mds-cli
```

**Or install via npm** (Node or browser):

```bash
npm install @mdscript/mds
```

**Create and compile a starter template**:

```bash
mds init                       # creates hello.mds
mds build hello.mds            # compiles to hello.md
mds build hello.mds -o -       # stdout
```

**For multi-file prompt libraries**, templates compose via `@import` — for example:

```
---
model: claude-sonnet
tools: [search, calculator]
---

@import "./safety.mds" as guard
@import "./personas.mds" as persona

{{persona.code_reviewer("TypeScript")}}

{{guard.safety_rules()}}

## Available Tools

@for tool in tools:
- **{{tool}}**
@end

@if model == "claude-sonnet":
Use extended thinking for complex tasks.
@end
```

See [`examples/prompt-library/`](examples/prompt-library/) for a complete reusable
prompt library using `@export`/`@import` (personas, formatting, guardrails). If
imports from cross-directory libraries are rejected with a containment error, see
[Project root](#project-root).

Unlike general-purpose template engines, MDS is Markdown-native: no delimiters to escape, no runtime to configure. The compiler catches undefined variables, import cycles, and arity mismatches at build time, not in production.

### Local data files

The frontmatter key `data:` binds the content of a local `.json`, `.yaml` or `.yml` file to a
name:

```mds
---
data:
  team: ./team.json
---
@for member in team.members:
- {{member.name}}
@end
```

Each path starts with `./` or `../` and stays inside the [project root](#project-root). A runtime
variable with the same name (`--set team=...`, `--vars`) replaces the entry, and then MDS reads
no file. `mds check`, `mds lint` and `mds fmt` read no data file. A URL entry sends a `GET` or
`HEAD` request only with a network grant, to the listed origins only: `mds build --allow-net
<origins>`, or the `network` option of a library or a bundler plugin ([URL data entries in the
libraries](#url-data-entries-in-the-libraries)). Elsewhere, give it a runtime value. A request
map can also use `POST`, `PUT`, `PATCH`, `DELETE` or `OPTIONS`, with a JSON or text `body`. Each
of these effect methods also needs the method grant (`--allow-methods`, `allowMethods`). An
effect request waits for the other requests of the compile, follows no redirect and is sent
once. It is allowed in the entry module only. A build that compiles again (a directory build, a
bundler dev or watch build) also needs `--allow-repeated-methods` or `allowRepeatedMethods`. See
[spec §4.12](spec.md#412-data-sources-data) for the forms, the conversion rules, the network
rules and the limits.

### OKF knowledge pages

Use an [Open Knowledge Format page](spec.md#okf-page-imports) as prompt input.
For example, put this text in `knowledge/approval.md`:

```markdown
---
type: Rule
title: Approval policy
---
Ask for approval before you publish.
```

Import the page from a template:

```mds
@import "./knowledge/approval.md" as rule

## {{rule.meta.title}}

{{trim(rule.body)}}
```

MDS inserts the body as literal text. It does not run directives from the page.
A page alias also gives `id`, `path`, `type`, `status`, `tags` and `meta`.
Use `mds check` to check the import. Use `mds build` to produce the prompt.

To use more than one page, declare a [collection](spec.md#okf-page-collections):

```mds
---
data:
  rules:
    pages: ./knowledge
    root: ./knowledge
---
@for rule in rules:
- {{rule.id}}: {{rule.meta.title}}
@end
```

Save this template beside `knowledge/`. The list sorts by ID. The `root` sets where each ID starts.
If an index template collects its own directory, set `root` so the build can write `index.md`.
Use `mds check --pages` to inspect collections. Plain `mds check` does not open collection directories.
Use `mds watch` to update the prompt when collection pages change or appear.
Keep page outputs outside the directories they collect. For example, use `mds build . --out-dir dist`.

For `@mdscript/mds` file compiles, collections require the native backend.
The raw WASM binding can use a virtual collection from `options.modules`.
On wasm32, custom Rust filesystem backends must list names in byte order. Native walks sort the list.
See the [filesystem contract](spec.md#okf-page-collections).

## Features

- **Variables**: YAML frontmatter or runtime `--set KEY=VALUE` flags
- **Conditionals**: `@if`/`@elseif`/`@else:`/`@end` with negation and equality comparisons.
  Add `+mds` as the last info word of a code fence to evaluate conditional lines inside it.
  Other fence info words that start with `+` and a letter are [reserved](spec.md#conditionals-inside-a-fence).
  Set [`indented-directives: true`](spec.md#indented-directives) in a file's frontmatter to evaluate indented conditionals outside fences.
- **[Comments](spec.md#comments)**: Start a body line with `@#` at column 0 outside code fences.
  Put comments below the final `---` if the file has frontmatter. MDS omits them from compiled Markdown and message JSON.
  Embedded sources and diagnostic frames can show them. Do not put secrets in comments.
- **Loops**: `@for item in list:` iteration over arrays and objects
- **Functions**: `@define` reusable blocks with parameters
- **Imports/Exports**: modular prompt libraries with alias, merge, and selective imports
- **Local data**: bind `.json`, `.yaml` or `.yml` files to names with a `data:` frontmatter mapping (see [Local data files](#local-data-files))
- **Messages**: `@message role: … @end` blocks compile to a JSON `[{role, content}]` array (`.json`); all other templates compile to Markdown (`.md`) — output format is intrinsic to the template content
- **Security**: path traversal guards, symlink rejection, file size limits
- **Rich errors**: source-span diagnostics with line/column context

## CLI Reference

```
mds build [FILE|DIR] [OPTIONS]  Compile an MDS template or directory to Markdown / JSON
mds diff FILE --variant OLD --variant NEW  Compare two compiled variants
mds diff FILE --rev OLD --rev NEW          Compare two compiled Git revisions
mds watch [FILE|DIR] [OPTIONS]  Watch and auto-recompile on save
mds check [FILE|DIR] [OPTIONS]  Validate without rendering (--pages inspects OKF collections)
mds fmt [FILE|DIR] [OPTIONS]    Reformat MDS file(s) in place (opinionated, safety-gated)
mds lint [FILE|DIR] [OPTIONS]   Static-analysis lint (14 rules; --fix, --format json)
mds init [FILENAME]             Create a starter MDS file
mds cache clear [--cache-dir <DIR>]  Remove recognized response cache entries

Global options:
  -q, --quiet                 Suppress status and diagnostic output; errors always print; exit codes unaffected

Build/Watch options:
  -o, --output <PATH>         Output file, or "-" for stdout (build and single-file watch only;
                              rejected in directory watch mode — use --out-dir instead)
  --out-dir <DIR>             Output directory (build/single-file watch: <stem>.md or <stem>.json;
                              dir-mode watch: mirrors source subtree)
  --vars <FILE>               JSON file with variable overrides (reloaded each rebuild)
                              A key repeated at any depth warns with its path; the last value wins.
  --set KEY=VALUE             Set a single variable (repeatable); value coerced to number/bool/null/array when possible
                              Repeating a key warns; the last value wins.
  --set-string KEY=VALUE      Set a single variable as a string, bypassing type coercion (repeatable)
                              Repeating a key warns; the last value wins.
  --source-map                Write a Source Map v3 sidecar (<output-file>.map, e.g. -o out.md → out.md.map); output is
                              byte-identical to a no-flag build. Ignored for messages-mode
                              templates (no renderable output). See ⚠ privacy note below.
  --inline                    Embed the source map as a sourceMappingURL data-URI comment
                              at the end of the output; no sidecar is written.
                              Requires --source-map.
  --no-source-map             Suppress source-map generation for this invocation, even when
                              build.source_map=true is set in mds.json.
  --embed-sources             Include original source text in the map's sourcesContent field.
                              Requires --source-map. ⚠ Embeds full template text — avoid if
                              templates contain secrets or PII.

Build-only options:
  --manifest <PATH>           Write a build manifest to PATH, or read it with --locked.
  --locked                    Check the build against the manifest. See "Know what you ship".
  --variant <NAME>            Build a named variant from mds.json. Repeat to select more than one.
  --all-variants              Build every variant. Use for variant manifests and lock checks.
  --tokens                    Report an approximate token count for each output on stderr.
  --allow-net <ORIGINS>       Send GET and HEAD requests to these origins only (comma-separated)
  --allow-net-imports         Let URL entries of imported modules send too. Requires --allow-net
  --secret NAME=env:VAR@ORIGIN  A host secret for a header, sent to ORIGIN only (repeatable).
                              Requires --allow-net
  --tls-root <FILE>           Extra PEM trust roots (repeatable). Requires --allow-net
  --allow-methods <METHODS>   Let the entry module send these effect methods: POST, PUT, PATCH,
                              DELETE, OPTIONS (comma-separated). Requires --allow-net
  --allow-repeated-methods    Let a directory or variant build send the methods of --allow-methods.
                              The run sends an unchanged effect request once. Requires --allow-methods
  --strict-origins            Refuse a request with a secret header or an effect method that
                              uses a runtime value or a value of another origin.
                              Requires --allow-net
  --cache                     Use the disk response cache. Off by default. Requires --allow-net
  --refresh                   Skip entries from earlier runs. Requires --cache. Conflicts with --offline
  --offline                   Use fresh entries and send no requests. Requires --cache. Conflicts with --refresh
  --cache-dir <DIR>           Use this folder for entries. Requires --cache

Watch-only options:
  --clear                     Clear terminal before the first line each rebuild prints
                              (only when stderr is a TTY)
  --debounce <MS>             Quiet period in milliseconds before a rebuild (default: 100).
                              Each file change restarts the window, so a save burst longer
                              than MS still coalesces into a single rebuild. The window is
                              capped at max(10 × MS, 1000) ms, so a file written to
                              continuously still rebuilds. 0 disables coalescing (every
                              event rebuilds). Values above 60000 are clamped. At any
                              value, a rebuild waits while a watched file is empty after
                              having had content (as during a truncate-then-write save)
                              until it is written, or for about 1000 ms, after which the
                              empty file is compiled — longer only while a debounce window
                              opened before then is still collecting events, by at most
                              that window's cap.
  --poll-interval <MS>        Liveness-probe interval in milliseconds (default: 1000).
                              0 disables self-heal (native events only). Clamped to ≥50ms.
                              The watcher self-heals after a watched dir/root is deleted and
                              recreated; --poll-interval controls how quickly it detects recovery.

Fmt options:
  --check                     Read-only: exit non-zero if any file would change; never writes
  --diff                      Read-only: print a unified diff of pending changes; never writes
                              (colorized only when stdout is a terminal). Combines with --check —
                              --diff controls what's printed, --check controls the exit code.

Exit codes:
  0   Success (or clean Ctrl+C in watch mode; or a clean `fmt --check` / `fmt --diff` preview)
  1   Template error (syntax, undefined variable, arity mismatch), or `fmt --check` found a
      file that would change
  2   I/O error (file not found, not an MDS file, a source that cannot be read, an output
      that cannot be written, an output directory that cannot be created, a stale `.map`
      sidecar or `.json` that cannot be read or removed, stdin that cannot be read or is not
      UTF-8), or invalid CLI argument (clap parse error)
  3   Resource limit exceeded (stdin over 10 MiB included; a directory run exits 3 when
      any of its files exceeds one)
  4   `mds build --locked` found a difference from the manifest
  5   An output of `mds build` is over `build.token_budget`
  101 Internal compiler error: a panic, a bug in mds. It wins over every other code. A panic
      while one file of a directory run or a watch session compiles fails that file alone:
      the run goes on, and `mds watch` keeps watching; both exit 101 when they end

When a run has more than one result, the higher rank wins: 101 > 3 > 2 > 1 > 4 > 5 > 0.
```

A closed pipe never changes the exit code of `mds build`, `mds check`, `mds fmt`, `mds init` or
`mds lint`: `mds build page.mds -o - | head -n 1` exits 0 once `head` has read its line, and a
closed stderr does not stop a write. The failures listed under exit code 2 give exit code 2
unless a higher-ranked code applies. CLI write, delete and stdin failures report `mds::io`.
In directory mode, `mds check`, `mds fmt` and `mds lint` continue after an individual file error.
If a [directory build or watch read check](spec.md#directory-build-and-watch-read-checks) fails,
the build or watch batch writes and removes nothing. If the checks pass, a build continues after
an individual compile or write error. A build with `--locked` uses a separate read-only path.
A directory run with only template errors exits 1. If `mds build`, `mds check`, `mds fmt` or
`mds lint` finds a resource limit error, exit 3 takes precedence over exit 2.
`mds lint` exits at least 2 for an I/O failure: a failed `--fix` rewrite, stdin that cannot be
read, and a stdout write that fails other than by a closed pipe. The stdout failure is reported
once, as `mds::io`, and lifts even a clean run (changed in v0.5.0; previously a clean
`mds lint --format json` into such a stdout exited 0). In directory mode each file whose
`--fix --diff` diff it lost counts under `with errors`, as `mds fmt --diff <dir>` counts it
failed. A failed `--fix` rewrite — of a file argument or of a file in a directory — and a stdin
read failure are `mds::io` too. A source over 10 MiB — stdin, a file argument or a file in a
directory — is `mds::resource_limit`, exit 3, in every mode and format, except that
`mds lint --fix --format json -` refuses stdin before reading it; a directory still lints its
other files. A `--vars` file over 10 MiB is `mds::resource_limit`, exit 3, too. A file
argument's `mds.json`, and in directory mode each file's, loads before the file is read, so a
malformed one is that file's `mds::io` error even when the file is also unreadable or over the
cap. Under `--format json`, every exit except a usage error or a panic that ends the run prints
exactly one JSON document on stdout — the error document for a failure that stops the run,
such as a `--vars` file that cannot load or a directory with nothing to lint — and
`--fix --diff` prints its diffs before it (changed in v0.5.0; these failures printed only on
stderr).

**Never over an MDS module or an input** (changed in v0.5.0; previously such an output replaced the file and exited 0): `mds build` and `mds watch` never write an
output over an MDS module a template can import — a `.mds` file, or a `.md` file whose
frontmatter declares `type: mds` — nor over a file the run reads: the entry, a module it imports, a data file it reads, the `--vars` file or the
`mds.json` in force (`mds build chat.mds --vars chat.json`, a messages template whose output is
`chat.json`) — in directory mode also the `mds.json` nearest each source, which `mds build
<source>` would hold in force. In directory mode, this input rule applies per source: its own compile's entry, imported modules and data files.
The `--vars` file and the `mds.json` files named above count too. It is refused (`mds::io`, `cannot write <file>: refusing to replace an MDS module (an output that declares type: mds is a generated module, and is rebuilt from its source)`
or `… refusing to replace a file this run reads`) and left as it is: `mds build <file>` exits 2,
`mds build <dir>` goes on with the other files and exits 2, and `mds watch` reports it and
keeps watching. Any other file there is written over as before. An output whose own
frontmatter declares `type: mds` — a template that generates a module — is a module itself, so
it rewrites its output on every build and rebuild, and replaces a module written by hand at
that path the same way; it is never written over a file the run reads either.
A generator can replace a module that another source of the same directory run imports.

**Directory read checks.** Before a directory build or watch batch writes output, MDS checks the static import graphs.
If one graph check fails, the build or batch writes and removes nothing, even in a project with no pages.
The same rule applies if an output conflicts with a page or index path, even an absent index path.
Choose a separate output directory if the source and output paths overlap.
MDS checks generated modules before it writes them. Other sources then read the new modules.
The [directory read checks](spec.md#directory-build-and-watch-read-checks) add a second read and parse of each source graph.
A `--locked` build skips these checks and writes nothing.

**Directory mode** (`mds build <dir>` / `mds check <dir>`): every non-partial `.mds` file under the directory is compiled, with two automatic exclusions: directories whose name starts with `.` (e.g. `.git`, `.github`, `.claude`, `.cursor`) and `node_modules` are skipped during traversal. `_`-prefixed files are partials — tracked as dependencies but never emitted to their own output. Output mirrors the source subtree (e.g. `src/a/b/foo.mds` → `dist/a/b/foo.md`). Symlinks are rejected. Checks continue after a file error. A build continues after individual compile or write errors only after the directory read checks pass. The summary is `N built, N failed` or `N passed, N failed`. Any file failure gives a non-zero exit. Under `--quiet`, the summary is suppressed on a fully-successful run but is always emitted when any file fails, so the non-zero exit is never unexplained. If **every** `.mds` file is under a default-excluded directory, the command exits non-zero and prints a diagnostic carrying the skip count — even under `--quiet` — because this is the silent CI green-pass failure mode for prompt-template libraries stored under `.github/prompts/`, `.claude/`, or `.cursor/rules/`. A genuinely empty directory (no `.mds` files anywhere) also exits non-zero (`1`) with `no .mds files found in <dir>; nothing was built` (`…checked` for `check`), likewise even under `--quiet` — an empty tree is treated as a misconfiguration, not a success. (Changed in v0.4.3; previously exited 0.) A directory whose `.mds` files are all `_`-prefixed partials is treated the same way — `build`/`check` exit `1` with `<n> .mds file(s) found in <dir> but all are _-prefixed partials; nothing was built` (`…checked`), even under `--quiet`, while `mds fmt` and `mds lint` are unaffected since they format and lint partials. (Changed in v0.4.3; previously `0 built, 0 failed`, exit 0.) `mds watch <dir>` is the exception: it starts on an empty tree and compiles files created later. When a file's kind changes, `mds build <dir>` with `--out-dir` (or `build.output_dir`) removes the old `.json` only while it holds exactly the messages output mds writes, and never removes the old `.md`; anything else at that name is kept, with a warning. `mds watch <dir>` removes the output of a deleted source, and the old output of a file whose kind changed, only when that session wrote the file and it is unchanged; any other file is kept, with a notice. The output extension is intrinsic: `.md` for Markdown templates, `.json` for templates with `@message` blocks.

`mds fmt <dir>` walks the directory tree and skips symlinks inside it. It rejects a symlink as the directory argument.
It formats `_`-prefixed **partials too**. If one file fails, it continues with the other files and reports a failure summary.

### Cache HTTP responses with `mds build`

Set `cache: 1h` on an eligible `GET` or `HEAD` request map to use a response for up to
one hour. There is no default lifetime. Use `forever` for no age limit, or `off` to
skip the cache. Omit the field on effect methods such as `POST`.

```bash
mds build page.mds --allow-net api.example --cache
mds build page.mds --allow-net api.example --cache --offline
mds cache clear
```

The first build can store a response after the compile succeeds. The offline build sends
nothing and exits 2 if a required request has no fresh entry. The same origin grants apply
in both builds.
Use `--refresh` instead of `--offline` to skip entries from earlier runs. Only `mds build`
uses the response cache. `mds watch`, `mds check`, `mds lint` and `mds fmt` do not accept
cache flags.

`mds cache clear` removes recognized entries and temporary cache files from the per-user
folder. If the build uses `--cache-dir <DIR>`, pass that same flag to `mds cache clear`.
The command reports counts on stderr and keeps other files. See the
[response cache rules](spec.md#response-cache).

### Know what you ship

```bash
mds build page.mds --manifest ship.json
```

The JSON manifest records hashes of the output bytes and eligible input files.
It also lists the ID, type and status of each read OKF page that has an input record.
Use the hashes to detect changes, not to prove origin. The output
hash identifies the bytes for any eval runner. See
`file_routes_record_exact_output_and_raw_entry_bytes` in
[`cli_manifest.rs`](crates/mds-cli/tests/cli_manifest.rs).

```bash
mds build page.mds --manifest ship.json --locked
```

Use `--locked` to check the build and its outputs against the manifest without a file write.
A difference gives exit 4. See `directory_lock_lists_each_kind_of_drift_and_keeps_stale_files`
and `cached_lock_keeps_all_bytes_and_times` in [`cli_lock.rs`](crates/mds-cli/tests/cli_lock.rs).

Set `build.manifest.path` in `mds.json` to select a default destination. See
`config_route_records_each_file_read_and_the_config`.
A stdin build does not read `mds.json`, so it ignores `build.manifest.path`.
Use `--manifest <PATH>` for stdin. See `stdin_without_a_manifest_flag_stays_plain`.
For a directory build, use `mds build . --out-dir dist --manifest ship.json`. See
`directory_records_exact_artifacts_and_each_sources_inputs`.

Add `*.mds text eol=lf` to `.gitattributes` for consistent Git checkouts. The
file input hash distinguishes CRLF from LF. See
`file_routes_record_exact_output_and_raw_entry_bytes` and the
[manifest format and limits](spec.md#712-build-manifest).

```bash
mds build page.mds --tokens
```

`--tokens` prints an approximate count for each main output on stderr, even with `--quiet`.
See `quiet_stdout_prints_only_the_output_and_reports_utf8_bytes_on_stderr` and
`directory_reports_once_per_main_output_and_counts_serialized_messages` in
[`cli_tokens.rs`](crates/mds-cli/tests/cli_tokens.rs).

To set a budget for each main output, add `{"build":{"token_budget":2000}}` to `mds.json`.
`mds watch` writes outputs over the budget and prints one warning after each such write.
`--quiet` suppresses these warnings. Use `mds build` to enforce the budget.
If an estimate exceeds the budget, `mds build` skips that output and its sidecar.
It writes no manifest and exits 5 unless a higher-ranked error applies.
See `budget_breach_keeps_old_output_and_does_not_write_a_sidecar_or_manifest`
and the [budget rules](spec.md#78-mdsjson-project-config).

#### Build and compare named variants

Add named sets of variables to `mds.json`:

```json
{
  "variants": {
    "baseline": {"vars": {"audience": "beginner"}},
    "candidate": {"vars": {"audience": "expert"}}
  }
}
```

```bash
mds build page.mds --variant baseline --out-dir dist
mds build page.mds --all-variants --out-dir dist --manifest ship.json
mds build page.mds --all-variants --out-dir dist --manifest ship.json --locked
mds diff page.mds --variant baseline --variant candidate
```

The first build writes `dist/baseline/page.md`. The second puts both outputs under `dist`, one folder per variant.
Set `--out-dir <folder>` or `build.output_dir` for a variant build.
For a file input with one selected variant, you can use `-o <file>` or `-o -` instead.
Use `--all-variants`, not `--variant`, to record or check a variant manifest, even if the manifest path comes from config.
See `variant_values_override_the_file_and_each_flag_overrides_the_variant`,
`all_variants_record_each_output_and_refresh_the_configured_manifest`, and
`named_variants_refuse_manifest_and_lock_modes_before_any_compile` in
[`cli_variants.rs`](crates/mds-cli/tests/cli_variants.rs).

`mds diff` writes a unified diff to stdout and exits 4 when the compiled outputs differ.
It exits 0 with no patch when they match. For URL data, `--from-cache <ORIGINS>` reads
fresh cache entries and sends no requests. A cache miss exits 2. See
`changed_outputs_print_a_labeled_diff_in_flag_order_without_writes`,
`equal_outputs_exit_zero_without_a_patch`, `a_cache_hit_supplies_both_variants_without_a_new_connection`,
and `a_cache_miss_refuses_the_url_without_a_connection` in [`cli_diff.rs`](crates/mds-cli/tests/cli_diff.rs).

```bash
mds diff page.mds --rev HEAD~1 --rev HEAD
```

Use Git 2.45 or later. This command compares two revisions, not the working tree.
It reads raw Git blobs and writes no build files. Use it to detect drift, not to prove origin.
Use `*.mds text eol=lf` in `.gitattributes` for consistent line endings in working tree builds.
Give your eval runner the compiled `.md` file, not the revision diff.
See `revision_diff_reads_tree_sources_without_writes` and
`revision_diff_uses_raw_blobs_with_different_eol_attributes` in
[`cli_diff_rev.rs`](crates/mds-cli/tests/cli_diff_rev.rs).
See the [diff command rules](spec.md#713-mds-diff) for options and exit codes.

### Live preview with `mds watch`

Watch a single file and recompile whenever it (or any of its imports) changes:

```bash
mds watch system.mds            # recompiles to system.md on every save
mds watch system.mds -o -       # stream output to stdout
mds watch system.mds --clear    # clear terminal before each rebuild
mds watch system.mds --vars vars.json  # with variable overrides
```

Watch an entire directory:

```bash
mds watch src/                  # compile each .mds next to its source
mds watch src/ --out-dir dist   # mirror source subtree under dist/
                                # src/a/b/foo.mds → dist/a/b/foo.md  (not dist/foo.md)
```

`mds watch src/` starts even when `src/` has no `.mds` files yet; files created later are
compiled as they appear (unlike `build`/`check`/`fmt`/`lint`, which exit non-zero on an empty
tree).

> **Changed in v0.4.0:** Directory mode with `--out-dir` or `mds.json output_dir`
> now mirrors the source subtree instead of writing flat stems. Old flat outputs are
> orphaned and must be removed manually.

**Single-file mode** tracks transitive imports: editing any `@import`-ed file triggers a
recompile of the entry. **Directory mode** tracks a reverse-dependency graph: editing a
shared partial rebuilds **all transitive importers** automatically.

- `_`-prefixed files are **partials**: tracked in the dependency graph and their importers
  are rebuilt when edited, but the partial itself never emits its own `.md` output.
- **Data files**: a `.json`, `.yaml` or `.yml` file that a `data:` entry reads is a dependency
  too, in both modes. One edit of it rebuilds each source that reads it once. A data file never
  gets an output of its own.
- **Cross-root imports**: if a file imports a partial located outside the watched root
  (e.g. `../shared/_x.mds`), editing that external partial rebuilds its in-root importers.
  The external file is never compiled to its own output.
- **`.md` modules**: a `.md` file whose frontmatter says `type: mds`, which a source
  imports, is a dependency like a partial, below the directory or outside it. Editing it
  rebuilds its importers at once, under `--poll-interval 0` too, and it never gets an
  output of its own. If the module marker disappears, the importer must accept the file as an OKF page or report an error.
- **OKF pages**: In both modes, a change to an imported page or a new bundle index rebuilds the importer.
  A new page or subdirectory in a collection can also rebuild the importer.
  If a directory batch fails its read checks, watch keeps the outputs and retries on the next change.
  If a previously non-empty file reads empty in preflight, the whole batch waits.
- **Removals**: In directory mode, watch keeps an old output that another source reads, with one notice.
  Otherwise `mds watch` removes only an output it wrote in this session, and only while
  it still holds exactly what was written — when its source is deleted (directory mode), or
  when an edit changes the template's kind and the output moves to `<name>.json` or
  `<name>.md` (both modes; an explicit `-o` keeps its path). A hand-written `todo.json`
  beside `todo.mds`, or an output you edited, is kept, with
  `Kept <file>: not written by this session` or `Kept <file>: changed since it was written`.
  Each file is the output of the source it was last written for: beside their sources
  `a.b.mds` and `a.mds` both write `a.md`, and deleting one keeps the `a.md` written for
  the other, with `Kept <file>: not written by this source`.
  A partial has no output, so a `_p.md` beside a deleted `_p.mds` is left as it is, and
  nothing is printed for it.
  A save that unlinks the source and creates it again within one batch — some editors,
  `git checkout`, `git stash` — is an edit and removes nothing.
- **Change of kind**: when an edit changes the template's kind mid-session, the new kind's
  output is written only where nothing is, or over the file this session wrote there for
  that template while it is unchanged (both modes). A hand-written `chat.md` beside
  `chat.mds` is never overwritten: it is kept with `Kept <file>: not written by this
  session; not overwritten`, the old output stays as it was, and the next save tries
  again. The startup write, and `-o`, write over whatever is there but an MDS module or a
  file the session reads, as `mds build` does.
- **Truncating saves**: an editor that saves by truncating the file and then writing it
  leaves it empty for a moment. While a watched file — the entry, an import, the `--vars`
  file, any source of a watched directory — is empty after having content, rebuilds wait
  (in directory mode, the whole batch waits), at every `--debounce`: nothing is compiled
  or printed until the file is written, so no empty output is published in between. A
  file still empty one second after the watcher first saw it emptied is compiled as it
  is, however many events arrive meanwhile and under `--poll-interval 0` too — later only
  while a debounce window opened before that second ended is still collecting events, by
  at most the window's cap of max(10 × `--debounce`, 1000) ms. A rebuild
  that empties an output it had written with content prints
  `Wrote an empty output: <file>` (not under `--quiet`).
- **Lost events**: when the operating system says it lost events (an overflowed inotify
  queue, a macOS event stream that must rescan), a directory watch looks at once for what
  they would have said — a source created or removed, a watched file or the `--vars` file
  changed — and rebuilds with it, under `--poll-interval 0` too.

- Status lines and warnings go to stderr (pipe-safe). Compiled content only goes to stdout when `-o -`.
- `--quiet` suppresses status lines and the warnings of a compile. Compile errors and failure
  reports still print (`warning: could not remove …`, `warning: failed to watch …`,
  `warning: watch error …`), and the watcher keeps running.
- Ctrl+C exits with code 0 and prints `Stopped watching.` The exit code is 101 when a compile
  panicked during the session: the watcher takes that as a failed compile and keeps watching.
- With `-o -`, a reader that goes away ends the session: `mds watch page.mds -o - | head -n 1`
  prints `Stopped watching (stdout closed).` (not under `--quiet`) and exits 0 at the next write —
  unless that is the startup write and stderr has also failed for another reason than a closed
  pipe: the session was not watching yet, so it exits 2, as the other commands do.
  A stdout write that fails for another reason is reported as `mds::io` — once however many writes
  in a row it fails, and again if stdout fails anew after a write has landed — and watching
  continues; the next rebuild writes again, even when its output has not changed. A closed stderr
  does not stop the watcher, and once it is watching, no output failure changes its exit code.
- `--vars` file is reloaded from disk on every rebuild; edits to it trigger a recompile.

### Formatting with `mds fmt`

`mds fmt` checks the order and text of directive and comment lines after the permitted whitespace changes.
It also compares compiled output when available. If data is pending or a later compile step fails, it compares token structure.
The mark check cannot detect a comment that moves across ordinary prose. See the [rewrite checks](spec.md#74-mds-fmt).

```bash
mds fmt template.mds            # format a file in place
mds fmt .                       # format every .mds file recursively (partials included)
mds fmt --check template.mds    # exit 1 if the file would change; never writes — for CI
mds fmt --diff template.mds     # print a unified diff of pending changes; never writes
mds fmt --check --diff .        # show diffs for every file that would change; exit 1 if any would
printf '@if ready:   \nGo\n@end\n' | mds fmt -   # format from stdin, write to stdout; creates no file
```

What it normalizes:

- Removes CRs outside raw `@message` and `@define` content.
- Keeps directive and comment lines but trims their trailing whitespace. It also removes CRs from these lines inside raw bodies.
- Sets one final LF. An empty or whitespace-only source gives an empty file.

What it preserves:

- Trailing whitespace on body text, such as two spaces for a Markdown hard line break.
- Interior blank lines in the body, frontmatter and code fences.
- Raw `@message` and `@define` content byte for byte, except for the directive and comment lines above.

Directory mode formats every `.mds` file recursively, **including `_`-prefixed partials**,
continuing past per-file errors and printing a summary
(`N formatted, M unchanged, K failed`, or `N would reformat, M unchanged, K failed` under `--check`). A file
is only written (and its mtime touched) when its content actually changes. Status lines and
summaries go to stderr; `--diff` output and stdin filter-mode content go to stdout; `--quiet`
suppresses status but never errors. A directory with no `.mds` files exits 1 with
`no .mds files found in <dir>; nothing was formatted`, even under `--quiet`.
Reads a `fmt` section from `mds.json`
(`{"fmt": {"sort_frontmatter_keys": true}}`) for forward compatibility — the field doesn't drive
any formatting behavior yet; frontmatter key sorting is deferred to a future version.

### Static analysis with `mds lint`

Check templates for common errors and style problems with 14 rules:

```bash
mds lint template.mds           # lint a single file
mds lint .                      # lint all .mds files recursively (partials included)
mds lint --fix template.mds     # auto-fix fixable issues in place
mds lint --format json .        # machine-readable JSON output (stdout)
mds lint --quiet template.mds   # suppress output; exits 1 on warnings, 2 on errors
mds lint --quiet .              # directory lint: silent on clean/warn-only; summary prints on errors or resource limits
```

Directory mode (`mds lint <dir>`) lints every `.mds` file recursively (partials included) and
prints one summary line to stderr after processing all files:
`N clean, N with warnings, N with errors, N resource-limited`.
A directory with no `.mds` files exits 2 (lint's usage-error code) with
`no .mds files found in <dir>; nothing was linted` on stderr — under `--format json`, the error
document on stdout instead — even under `--quiet`, and prints no summary.
Under `--quiet`, the summary is suppressed when the worst outcome is warnings or clean; it is
always printed when any file has errors or hits a resource limit, so the non-zero exit is never
unexplained in those cases. Two exits are deliberately left unexplained under `--quiet`, because
in both the signal is status output rather than an error: a warn-only run (`mds lint --quiet
<dir>`) exits 1 with no diagnostics or summary on stderr, and `mds lint --fix --check --quiet
<dir>` with pending fixes exits 1 with zero stderr bytes. One known limitation: the depth-limit
warning for directory trees deeper than 64 levels is emitted regardless of `--quiet`. The JSON
stdout envelope is unchanged in directory mode (no `"summary"` key added).

Rules (configure via `mds.json` `lint.rules`; severities differ per rule):

| Rule | Severity | Description |
|------|----------|-------------|
| `unused-variable` | warn | Frontmatter variable defined but never referenced in the body |
| `unused-import` | warn | `@import` that is never referenced (Tier B: report-only in practice — no `fix_removals` wired; a file with imports is never structural-standalone) |
| `unused-function` | warn | `@define` function that is never called (Tier B: auto-fixed only for standalone files) |
| `shadow-variable` | off/info | Inner-scope variable shadows an outer-scope variable (must be enabled via `mds.json`) |
| `empty-block` | warn | A block body has no content other than whitespace or comments. `--fix` keeps blocks whose removal would delete a comment. |
| `legacy-interpolation` | warn | Single-brace `{x}` syntax from MDS v0.x; migrates to `{{x}}` automatically (auto-fixable) |
| `literal-directive` | warn | Literal conditional lines and `@#` comment look-alikes (report-only). The `mds` fence label suppresses the rule in that fence. See the [rule catalog](spec.md#8-lint-rule-catalog). |
| `insecure-data-origin` | warn | A request map of a URL data entry names an `http://` URL (report-only) |
| `literal-credential-header` | warn | A URL data entry sets a credential header such as `X-Auth-Token` to literal text; use the secret form (report-only) |
| `cross-origin-reference` | warn | A URL data entry with a secret header or an effect method uses a URL entry of another origin or a runtime value; the strict origin option refuses the same use (report-only) |
| `redundant-else` | warn | `@else` body is structurally identical to the `@if`/`@elseif` then-body |
| `unreachable-branch` | **error** | Branch condition is always-true or always-false (auto-fixable) |
| `duplicate-import` | **error** | Same file imported more than once (auto-fixable) |
| `duplicate-export` | **error** | Same export name defined more than once (auto-fixable) |

Exit codes: `0` = clean, `1` = warnings only, `2` = errors, analysis failure or I/O failure, `3` = resource limit, `101` = internal compiler error (a panic). With `--quiet`, diagnostics and status output are suppressed (the directory summary still prints when any file has errors or hits a resource limit); exit codes are unaffected. `info`-severity findings (e.g. `shadow-variable`) never raise the exit code regardless of `--quiet`.
JSON output shape: `{"files":[{"file":"…","diagnostics":[…]}],"truncated":false,"version":1}`.

## Project root

The compiler enforces import containment: every resolved import path must stay inside
the **project root**. The root is discovered by walking upward from the template's
directory until a `.git` or `.mdsroot` marker is found. In most repositories the
`.git` directory already serves as the marker.

**When imports are rejected with a containment error**, the likely cause is that the
inferred root is too narrow. This happens when your template sits in a subdirectory
that has its own marker closer to it than the repository's `.git`. To pin the root to
a specific directory, create a `.mdsroot` marker there:

```bash
touch .mdsroot
```

An empty file works. A common pattern is to place `.mdsroot` at the root of a prompt
library that lives inside a larger monorepo, so that templates can freely import from
any directory in the library.

The nearest-ancestor marker wins, regardless of which kind it is — placing `.mdsroot`
in a subdirectory narrows the boundary rather than widening it. If you need a wider
boundary, place `.mdsroot` higher up.

## Bundler Integration

Import `.mds` templates directly in Vite, Rollup, Webpack, and Rspack projects:

```ts
import systemPrompt from './prompts/system.mds';
// systemPrompt is the compiled Markdown string
```

| Package | Bundler | Version |
|---------|---------|---------|
| [`@mdscript/vite-plugin`](packages/vite-plugin/README.md) | Vite | ^5 \|\| ^6 \|\| ^7 \|\| ^8 |
| [`@mdscript/rollup-plugin`](packages/rollup-plugin/README.md) | Rollup | ^3 \|\| ^4 |
| [`@mdscript/webpack-loader`](packages/webpack-loader/README.md) | Webpack | ^5 |
| [`@mdscript/rspack-loader`](packages/rspack-loader/README.md) | Rspack | ^1 |

All plugins require `@mdscript/mds` as a peer dependency and accept `{ vars?: Record<string, unknown>, network?: NetworkOptions }`: `vars` gives runtime template variables, and `network` is the network grant for URL data entries, which the plugin gives to `compileFile`. Without `network`, nothing is sent ('TP-84 (bundler part, …)' in `packages/bundler-utils/__test__/net.spec.mjs`, one of the tests that spec §4.12 "Replay and network access" lists). Only a proven one-time build (for example `vite build` with no watch) is a one-time build. A dev server, a serve, a watch and a build with no mode signal are repeated builds: there an effect method also needs `allowRepeatedMethods`, and each plugin instance keeps one network session, so it sends an unchanged effect request once (the tests that spec §4.12 "Binding hosts", "Bundler build modes", lists). See each package README for configuration details.

Bundler plugins do not watch collection directories. Use `mds watch` to track new collection pages.

TypeScript module declarations (`.mds` → `string | MdsMessage[]`) are provided by `@mdscript/bundler-utils/mds`. The kind is intrinsic to the template content: Markdown templates produce a `string`; templates with `@message` blocks produce an `MdsMessage[]`.

## Library Usage

### TypeScript / JavaScript

```ts
import { init, compile, compileFile, isMdsError } from '@mdscript/mds';

await init();

// Compile a string — result is a discriminated union based on template content
const result = compile('---\nname: World\n---\nHello {{name}}!\n');
if (result.kind === 'markdown') {
  console.log(result.output);      // string
} else {
  console.log(result.messages);    // { role: string; content: string }[]
}

// Override variables at runtime
const result2 = compile(source, { vars: { env: 'production' } });

// Compile a file (resolves @import directives)
const fileResult = await compileFile('./prompts/system.mds');
if (fileResult.kind === 'markdown') {
  console.log(fileResult.output, fileResult.dependencies);
} else {
  console.log(fileResult.messages, fileResult.dependencies);
}

// Source Map v3 (Markdown templates only)
const smResult = compile(source, { sourceMap: true });
if (smResult.kind === 'markdown' && smResult.sourceMap) {
  console.log(smResult.sourceMap.version);   // 3
  console.log(smResult.sourceMap.mappings);  // Base64-VLQ string
}
// ⚠ Privacy: sourcesContent embeds the full template source — only use in trusted environments.
const smWithContent = compile(source, { sourceMap: true, sourcesContent: true });

// Error handling
try {
  compile('Hello {{undefined_var}}!');
} catch (err) {
  if (isMdsError(err)) console.error(err.code, err.span);
}
```

`@mdscript/mds` uses a native addon on Node.js with an automatic WASM fallback, and runs in the browser via WASM.

### URL data entries in the libraries

The `network` option is the network grant of a library call. Without it, nothing is sent, and a
URL data entry with no runtime value fails with `mds::network_denied` (the TP-84 tests that spec
§4.12 "Replay and network access" lists). The core checks the option (the tests that spec §4.12
"JSON forms of the step API", "Network option", lists). It checks each request and each response
(the tests that spec §4.12 "Network access" lists). The option opens the network to the origins
of its `allow` list, and `allowImports` opens it to a URL entry of an imported module (the tests
that spec §4.12 "Network access", "Allow list" and "Import opt-in", list). A smaller `allow` list
or `allowImports: false` narrows it (the TP-99 and TP-121 tests that spec §4.12 "Binding hosts"
lists).

| Key (JS) | Key (Python) | Value |
|----------|--------------|-------|
| `allow` | `allow` | 1 to 64 allow items, such as `api.example` or `http://127.0.0.1:8080`. Required |
| `allowImports` | `allow_imports` | The opt-in for a URL entry of an imported module or an `@extends` base. `false` when absent |
| `secrets` | `secrets` | At most 16 host secrets: `{ NAME: { value, origin } }`. A value goes only into a secret header of a request to its one `https` origin (the tests that spec §4.12 "Network access", "Secrets", lists) |
| `runKey` | `run_key` | The step functions only: 64 lower-case hex digits |
| `allowMethods` | `allow_methods` | The method grant: 0 to 5 effect methods (`POST`, `PUT`, `PATCH`, `DELETE`, `OPTIONS`), each named once. `GET` and `HEAD` need no grant (the tests that spec §4.12 "Network access", "Methods", lists) |
| `repeatedBuild` | none | The mark of a repeated build, `false` when absent. A compile with a `session` always has it |
| `allowRepeatedMethods` | none | The separate grant of the effect methods in a repeated build, `false` when absent |
| `strictOrigins` | `strict_origins` | The strict origin option, `false` when absent (the tests that spec §4.12 "Network access", "Strict origins", lists) |

| Surface | The library sends the requests | Your code sends the requests |
|---------|--------------------------------|------------------------------|
| `@mdscript/mds` | `compileAsync(source, { network, session? })`; on Node also `compileFile(path, { network, session? })` | `compileStep(source, { network: { …, runKey } }, state)` |
| `@mdscript/mds-napi` | none | `compileStep`, `compileFileStep`, `send` |
| `@mdscript/mds-wasm` | none | `compileStep` |
| Python `markdown-script` | `compile`, `compile_file`, `compile_virtual` with `network=` | `compile_step(source, network=…, state=…)` |
| Bundler plugins | the `network` plugin option | none |

```ts
import { init, compileAsync, compileStep, createNetSession } from '@mdscript/mds';

await init();

const source = '---\ndata:\n  user: https://api.example/user\n---\nHi {{user.name}}!\n';

// The library sends the requests and compiles again until the result is done.
const result = await compileAsync(source, { network: { allow: ['api.example'] } });

// The step API: your code sends each request. Make one random run key for each compile,
// keep it for every step of that compile, and never log it or show it.
const runKey = Array.from(crypto.getRandomValues(new Uint8Array(32)), (b) =>
  b.toString(16).padStart(2, '0'),
).join('');
let step = compileStep(source, { network: { allow: ['api.example'], runKey } });
// step.kind === 'need': send step.requests, add each response under its request ID to
// the state, and call compileStep again with the same options and the new state.

// A host that compiles again and again (a watch or a dev server) keeps one network session.
// An effect method then needs allowRepeatedMethods, and an unchanged effect request is sent
// once in the session: the later compiles get its recorded answer.
const session = createNetSession();
const network = { allow: ['api.example'], allowMethods: ['POST'], allowRepeatedMethods: true };
await compileAsync(source, { network, session });
```

```python
import markdown_script

source = "---\ndata:\n  user: https://api.example/user\n---\nHi {{user.name}}!\n"
r = markdown_script.compile(source, network={"allow": ["api.example"]})
```

The Python call releases the GIL for the whole request loop
(`test_tp94_python_part_another_python_thread_runs_while_the_compile_waits` in
`crates/mds-python/tests/test_net.py`). In a browser, `compileAsync` sends
through `fetch`: the server must allow CORS and answer the preflight request of a JSON body or
of `PUT`, `PATCH`, `DELETE` and `OPTIONS`, a redirect fails, and a secret in the compile is
visible to the user of the page. The libraries have no TLS root option; a private certificate
authority needs `mds build --tls-root`. See spec §4.12 "Binding hosts" for the fetch state
form, the run key rules and the other limits.

### Rust

```rust
let output = mds::compile(Path::new("template.mds"), None)?;
let output = mds::compile_str("---\nname: World\n---\nHello {{name}}!\n")?;
let formatted = mds::format_str("Hello   {{name}}!\n")?;
```

## Examples

Runnable templates, a Node.js API demo, and Vite/Rollup/Webpack/Rspack integration apps
live in [`examples/`](examples/).

## Language Reference

See [spec.md](spec.md) for the full MDS v0.4.0 language specification.

## Contributing

Contributions are welcome! See [CONTRIBUTING.md](CONTRIBUTING.md) for the local
workflow and quality gates. By participating you agree to the
[Contributor Covenant 2.1](CODE_OF_CONDUCT.md).

## Security

Please report vulnerabilities privately via GitHub's
[private vulnerability reporting](https://github.com/dean0x/mdscript/security/advisories/new),
not public issues. See [SECURITY.md](SECURITY.md) for the security model, built-in
resource limits, and supported versions.

## License

MIT. See [LICENSE](LICENSE).
