---
feature: mds-cli
name: MDS CLI (mds-cli)
description: "Use when you change build, diff, check --pages, watch, mds.json, exit codes, the manifest, --locked, run admission, or OKF page collections. Keywords: readset, PageReadSet, walked collection, rule 3, GitRunner."
category: component-patterns
directories: ["crates/mds-cli/src", "crates/mds-cli/src/build", "crates/mds-cli/src/watch", "crates/mds-cli/tests"]
referencedFiles:
  - crates/mds-cli/src/main.rs
  - crates/mds-cli/src/input.rs
  - crates/mds-cli/src/build.rs
  - crates/mds-cli/src/build
  - crates/mds-cli/src/build/cache.rs
  - crates/mds-cli/src/build/manifest.rs
  - crates/mds-cli/src/build/record.rs
  - crates/mds-cli/src/build/lock.rs
  - crates/mds-cli/src/build/tokens.rs
  - crates/mds-cli/tests/cli_tokens.rs
  - crates/mds-cli/tests/cli_manifest.rs
  - crates/mds-cli/tests/cli_lock.rs
  - crates/mds-cli/tests/panic_hook.rs
  - crates/mds-cli/src/write.rs
  - crates/mds-cli/src/output.rs
  - crates/mds-cli/src/watch.rs
  - crates/mds-cli/tests/cli_build.rs
  - crates/mds-cli/tests/dir_build.rs
  - crates/mds-cli/tests/forbidden_paths.rs
  - crates/mds-cli/tests/intrinsic_output.rs
  - crates/mds-cli/tests/cli_watch.rs
  - crates/mds-cli/tests/cli_net.rs
  - crates/mds-cli/tests/common/mod.rs
  - crates/mds-cli/tests/print_discipline.rs
  - crates/mds-cli/src/diff.rs
  - crates/mds-cli/src/git.rs
  - crates/mds-cli/tests/cli_diff_rev.rs
  - crates/mds-cli/tests/git_fixture/mod.rs
  - crates/mds-cli/src/build/vars.rs
  - crates/mds-cli/src/build/config.rs
  - crates/mds-cli/src/build/out_paths.rs
  - crates/mds-cli/tests/cli_diff.rs
  - crates/mds-cli/tests/cli_variants.rs
  - crates/mds-cli/tests/broken_pipe.rs
  - crates/mds-cli/tests/path_labels.rs
  - crates/mds-cli/src/build/directory.rs
  - crates/mds-cli/src/build/readset.rs
  - crates/mds-cli/src/watch/admission.rs
  - crates/mds-cli/src/watch/pages.rs
  - crates/mds-cli/src/watch/pages/collections.rs
  - crates/mds-cli/tests/cli_commands.rs
  - crates/mds-cli/tests/cli_pages.rs
  - crates/mds-cli/tests/cli_watch_truncate.rs
  - crates/mds-cli/Cargo.toml
created: 2026-06-26
updated: 2026-12-12
---

# MDS CLI (mds-cli)

## Rules

- **KB-AP-1** Never `expect`/index the walk result for a walked file's pin: a missing entry must give an error through `walked_pin`'s `Result` (a failed file for check, fmt and lint; a stopped run for build) (see Walked entries and source readers).
- **KB-AP-2** Never name the canonical absolute path in a `read_canonical_source` refusal: it can leak a hostile ancestor name; use the typed path via `safe_path`.
- **KB-INV-1** A directory rewrite (`fmt`, `lint --fix`) lands in the directory held before the replace, whatever the path leads to by then (see Gotchas).
- **KB-AP-3** Never copy the method-grant text into the CLI: `parse_methods` shows `mds::METHOD_GRANT_GRAMMAR`, the one owner of that text; a copy drifts from `Method`.
- **KB-AP-4** Never construct a `NetRun` with `repeated = false` for a run that compiles more than one template, or for any variant build: an effect method then skips its separate grant (`--allow-repeated-methods`).
- **KB-AP-5** Never add a network flag to `mds watch`, `check`, `lint` or `fmt`: they keep the network off, and clap refuses `--allow-net` and `--allow-methods` there as a usage error (exit 2).
- **KB-AP-6** Never add or remove a `reason` site in `build/net.rs` without its `PATH_FREE_ERRORS` count in `tests/print_discipline.rs`: the count is exact and the test fails.
- **KB-AP-7** A test listener for a request with a body must read the body (`common::read_request`); if not, its close resets the connection before the client reads the answer.
- **KB-INV-2** `mds.json` `network` can only narrow the flag grant: it never opens the network and never changes the method grant, the separate grant or `--strict-origins`.
- **KB-INV-3** Only `mds build --cache` stores responses in the disk cache, and `mds diff --from-cache` reads it. `mds cache clear` has its own `--cache-dir`; `watch`, `check`, `lint` and `fmt` take no cache flags.
- **KB-INV-4** Route cache file access through `write.rs` with the checked folder anchor. Keep entry replacement and key creation in their separate private write tiers.
- **KB-INV-5** Every build mode passes the compile result and the main output budget check to `NetRun::finish_cache_compile`. A failed compile, panic, budget breach or single-file output-route resolution error (before the cache decision) discards that file's held entries. A new build path must call it too.
- **KB-INV-6** `is_temporary_name` and the Windows `create_temporary_file` constructor in `write.rs` define the temporary name together. `mds cache clear` removes a regular file with that exact name only. Change both together.
- **KB-INV-7** `ReadLog::digests` keys are canonical paths (verbatim prefix on Windows): compare them only with the canonical manifest base, through `relativize`. `ReadLog::sizes` keeps display form and never serves a manifest comparison.
- **KB-AP-8** Never insert a directory record before its limit checks: `DirectoryRecord::artifacts` checks counts, key bytes, template bytes and the running `encoded_size_floor` first, so a refused record leaves the state unchanged.
- **KB-INV-8** Every manifest limit refusal is `MdsError::ResourceLimit`, exit 3. A size-floor refusal ends the run (`WriteOutcome::Stop`) and keeps the prior manifest.
- **KB-INV-9** A config-selected manifest path ends in `.json` (any case), has no `.git` component, and replaces an existing file only if it is a prior MDS manifest, proven in the anchored write (`write_proven_output`). A `--manifest <path>` value takes any name.
- **KB-INV-10** Manifest config resolution fails closed: if `manifest_config_path` or a `file_identity` call cannot resolve a path, the build refuses. Never skip a conflict check on a resolution error.
- **KB-INV-11** A response that follows a redirect from a request holding a secret keeps its body and header hashes as `unrecorded`, for the whole chain and for every answer of that method in the compile.
- **KB-INV-12** The vars-file hash is recorded only if every key of the vars file is named in `record_values`. One unnamed key makes it `unrecorded`; a `--set` variable that is not a file key does not.
- **KB-INV-13** `EXIT_CODES_BY_RANK` in `output.rs` is the one order of exit codes (lowest to highest: 0, 5, 4, 1, 2, 3, 101). Add a code there, never as a new `match` arm. `exit_code` maps `TokenBudget` to 5.
- **KB-INV-14** `mds build --locked` writes nothing (no output, sidecar, manifest, stale removal or cache file) and opens the cache read-only: a store request and the compile finish write nothing. It conflicts with `--allow-methods` and needs `--offline` with `--cache`.
- **KB-INV-15** The lock compare decodes the current manifest through the writer encode and the one JSON parse the recorded file takes. Never compare in-memory records or enable `float_roundtrip` (a test pins the parse).
- **KB-INV-16** `variables()` checks each recorded value against `MAX_RECORDED_VALUE_DEPTH` when both build routes build the variant: exit 3 before compile, network work and any write. The final encode check is a backstop.
- **KB-INV-17** The Windows regular-file opener in `write.rs` opens without following a reparse point. The end-of-file probe of a capped read uses the bounded retry. The capped read and the output check share one open-handle check helper.
- **KB-INV-18** `mds watch` never enforces `build.token_budget`: it writes the output, then `build::tokens::warn_over_budget` prints one `warning:` line per over-budget output. `--quiet` hides it and exit codes stay as they were. `mds build` is the gate (exit 5). A new watch write path must call the helper.
- **KB-AP-9** Never let the lock reader open a path named in a recorded record, or print parser text: keys are labels, and a refusal is fixed text with exit 2.
- **KB-AP-10** Never name a method like a call on the compile path (for example `start`): the `panic_hook.rs` gate follows calls by name, so it makes a false edge to that method. `RunRecord::finish_run` has its own name for this reason: the compile path calls `finish`.
- **KB-AP-11** Never add a subcommand without its rows in the four gate tables: a closed-stream row per stream in `broken_pipe.rs`, a catch in `panic_hook.rs`, a `LABEL_TABLE` row that matches spec §7.10, and a floor in `print_discipline.rs` (see Gate tables for a new subcommand).
- **KB-INV-19** The merge order of a variable is: vars file, then variant, then `--set`, then `--set-string`. `RuntimeVars::with_variant` never replaces a name that came from a flag. One key in both `--set` and `--set-string` is `mds::var_conflict`, exit 1, before any compile or write, in `build`, variant builds and `diff`.
- **KB-INV-20** `valid_variant_name` and `MAX_VARIANTS` in `build/config.rs` own the variant name rules and the variant count limit. The config loader, the manifest writer and the lock decoder all call them. A name is also a folder name, so never relax the rule without the path checks.
- **KB-INV-21** Use `--all-variants` with a manifest path (`--manifest` or `build.manifest`) or `--locked`. A named selection in that case gives exit 2 before a compile. A variant build needs `--out-dir` or `build.output_dir`. Only a file input with one selected variant can use `-o <file>` or `-o -` instead. Invalid output options give exit 2 before a compile, a network request, or a write.
- **KB-INV-22** A lock run decodes the recorded `run` (`mode`, `base`, `variants`) and compares it with the current run first. A mismatch is exit 2 (`mds::io`), never a lock difference. A plain manifest holds the one variant `default`; a variant named `default` never matches it.
- **KB-INV-23** `mds diff` (variants or `--rev`) compares the compiled text as built and writes nothing: no output, sidecar, manifest or cache file. Exit 0 is equal, exit 4 is different. Only the terminal display escapes the text; a pipe gets the original lines.
- **KB-INV-24** `mds diff --from-cache` opens an existing cache read-only and never creates a folder or a key. It sends no request and takes no `--allow-net` flag. A cache miss is exit 2.
- **KB-INV-25** Every Git call of `mds diff --rev` goes through `GitRunner` (no shell) after `validate_revision` has passed both revisions, and under one phase deadline with output and count caps. A failed call kills and reaps the direct child, then waits a short reader grace and detaches the reader (see Revision diff).
- **KB-AP-12** Never trust a green local sweep for CI: the CI Rust jobs float on stable, so a lint added after the local compiler (for example `byte_char_slices`) fails CI only. Update stable and run clippy with `-D warnings` before a push.
- **KB-INV-26** A directory build or watch batch writes and removes nothing until every read-set preflight, rule 3 and the generator proof pass. A preflight failure stops the run (see Run admission).
- **KB-INV-27** Rule 3 compares resolved paths, never text: resolved path, case-insensitive name, and device and inode on Unix.
- **KB-AP-13** Never add a build path that compiles a directory source before the run admission: it can read a file that the same run then replaces.
- **KB-INV-28** `mds watch` keeps an old output that another source reads, and prints one `kept` note per path.
- **KB-INV-29** A page record key (`pages` in the manifest and lock) must also be a key of `inputs` of the same output.
- **KB-INV-30** The read set holds walked directories and listed candidates as two classes. An output, `.map` sidecar or manifest path that replaces a listed candidate, adds a page candidate, or creates a directory inside a walked collection is refused (`mds::io`, exit 2) in single build, directory build, variants and watch (see Collection admission).
- **KB-INV-31** `RunOutputEntries` counts each possible new output once per path against the page-walk entry limit of each walked collection above it. A breach is `ResourceLimit` (exit 3) before any write; the test names the limit, never a number.
- **KB-INV-32** The watch arms each collection directory once per path (non-recursive). After each arm, `reconcile` compares directory names and read stamps per source. A listing fault is reported once while it lasts (see Watch for collections).
- **KB-INV-33** `mds check --pages` passes `CheckOptions::with_pages(true)` to every check route (stdin, file, directory). Only that mode reports `page-skipped`, `empty-collection` and `page-deprecated`; a plain check keeps a collection entry pending and reads no page (see Check pages).
- **KB-AP-14** Never match a diagnostic with `contains` on its full text in a test: miette wraps long text, and a Windows path moves the wrap point. Use `common::diagnostic_contains`, which drops whitespace and the frame bar before it compares.

## Overview

The `mds` binary has these top-level subcommands: `build`, `cache`, `check`, `diff`, `fmt`, `lint`, `watch` and `init`. The CLI resolves inputs, routes outputs, loads config and delegates compilation to `mds-core`. The result kind sets the output extension: `.md` for Markdown and `.json` for messages. There is no `--format` flag. Only `mds build --allow-net` can send requests. Only `mds build --cache` can store responses; `mds build --cache` and `mds diff --from-cache` can reuse them. Only `mds build` can write a manifest (`--manifest` or `build.manifest`) or check one (`--locked`). Named variants (`variants` in `mds.json`) feed `mds build` and `mds diff --variant`. Only `mds diff --rev` runs `git`, and only to read.

The CLI supports both single-file and directory modes for `build`, `check`, `fmt`, `lint`, and `watch`. Directory mode recursively compiles/processes all non-partial `.mds` files under a root, mirrors the subtree into an optional `--out-dir`, and (for `build`/`check`) continues on error with a final summary. A directory `build` first passes a run admission (see Run admission): a preflight failure stops the run before any write, so the continue-on-error summary holds only after admission passes. Pages of an OKF knowledge base that a source reads are inputs of the run: the read set covers them.

Two cross-cutting refusal systems now live at the front of every code path, both keyed on comparing **canonical forms**, never raw text (#408-style comparisons):
- **#413** — one shared directory-argument resolver (`input::resolve_directory_argument`) used by all five directory-mode subcommands, replacing five ad hoc per-subcommand checks.
- **#425** — one shared entry-overwrite refusal (`build::admit_output` / `refuse_output_over_entry` / `file_identity`) used by every route that could write a compiled entry's output over the entry file itself, in both `build` and `watch`.

## Core Responsibilities

- Subcommand dispatch: `main.rs` parses args (clap) and calls `run_build` (build.rs), `run_check` (defined in `main.rs`, not build.rs), `run_watch` (watch.rs); `run_init` (main.rs) handles `mds init`
- `diff.rs`: `run_diff` for `mds diff` (two variants or two revisions, no writes); `main.rs` parses its flags and checks for exactly two `--variant` or two `--rev` flags. `git.rs`: the Git plumbing for `--rev`
- `input.rs`: the one directory-argument resolver shared by `build`/`check`/`fmt`/`lint`/`watch` (#413)
- `build.rs`: build dispatch, the directory compile loop, and shared helpers (`compile_to_content`, `ensure_existing_mds_file`, `compile_pinned_to_content`, `DirectorySummary`, `print_directory_summary`). The `build/` children handle each input mode, config, variables, output paths and source maps.
- `build/readset.rs`: the read set of a run (`walk_read_set`, `PageReadSet`), rule 3 (`DirectoryBoundary`, `ProtectedPaths`), the generator proof (`HeldModules`) and the run caps. `build.rs` and `diff.rs` call it; `watch/admission.rs` and `watch/pages.rs` do the same work for `mds watch`
- `output.rs`: directory-mode shared machinery (`OutputBase`, `output_path_for`, `collect_mds_files`, `is_partial`, `probe_and_remove_stale`, `canonicalize_out_dir`), forbidden-path-character refusals, atomic writes, display/escape helpers
- `watch.rs`: file/directory watch loop; `WatchedPath`/`Watched` own the typed-vs-canonical duality for every watched path; `compile_and_write`/`CompileWriteOutcome` own the single-file startup route. `watch/admission.rs` (run admission per batch) and `watch/pages.rs` (page stamps) are its children
- Does NOT: implement compiler logic, manage modules, or handle imports

## Standard Structure

### input.rs — `resolve_directory_argument` (#413)

The one directory-argument check for `build`, `check`, `fmt`, `lint` and `watch` (directory mode). It replaced four separate `symlink_metadata` checks (a trailing `link/` walks past them) and `watch`'s `NativeFs::check_symlink` call (it cannot take a path with no final name, so `mds watch .` failed). Behavior, all `mds::io`, exit 2, naming the directory **as typed**, escaped:
- `mds::NativeFs::check_directory` takes `typed` with or without a final component (`src`, `src/`, `.`, `..`, `link/.`, `sub/..`) and returns the canonical form. It refuses a forbidden path character (#265), typed or canonical, with one message.
- A symlinked **final component** is refused (`directory argument must not be a symlink: "<typed>"`). `link/..` names no link, so it is **accepted**.
- The filesystem root, however spelled, is refused (`directory argument must not be the filesystem root: "<typed>"`). A root stays usable as a project root or cwd (#371); only *walking* one is refused.

### build/admit.rs — the #425 entry-overwrite refusal

A `.md` entry that declares `type: mds` compiles to Markdown, and its default output name is its own name. Before #425, `mds build page.md` (or `-o`/`--out-dir`/`build.output_dir` naming the entry another way) replaced the source with its compiled form, and the next build failed.

`admit_output(output_path, EntryPaths { typed, canonical }, output_arg, kind, quiet)` calls `refuse_output_over_entry`, then warns on an `-o` extension mismatch. `EntryPaths` is always in (typed, canonical) order: typed names the entry in every refusal; canonical is compared with the output.

`refuse_output_over_entry` compares through `file_identity`, **canonical with canonical, never text**. It catches `-o newdir/../page.md` (a directory not created yet, walked back out of), a case variant on a case-insensitive volume, and a symlinked directory that leads back to the entry. `file_identity(path)`:
1. Resolves the directory the way `write_output`'s `create_dir_all` leaves it (`resolve_dir_as_created`): an existing directory is canonicalized; a not-yet-created one is walked component by component (a `..` pops to its resolved parent, never above the root).
2. Looks the file **name** up in that directory, so `PAGE.md` and `page.md` give one identity on a case-insensitive volume.
3. Keeps a symlinked or absent name as it is (the link is the entry a write replaces).

Every route to a compiled entry's output goes through `admit_output`: `mds build` file mode (`EntryPaths { typed: &input, canonical: &input }`; `file_identity` canonicalizes it) and every `mds watch` file-mode route (startup compile, the startup Markdown fallback, every rebuild). **Directory mode has its own check**: it compiles `.mds` files, whose outputs are `.md`/`.json`, so this entry check does not apply. A directory run needs rule 3 of the run admission instead (see Run admission).

### watch.rs — `WatchedPath`/`Watched` (typed-vs-canonical duality, #417/#413)

One type serves the file-mode entry, the directory-mode root and every source below it. `enum Watched { Entry, Root, Source }` decides how a refusal names the path. `WatchedPath { typed, canonical, what }`: `typed` is how the user reaches the path (every compile and `mds.json` lookup uses it); `canonical` is what notify reports events under (every identity check uses it).

- `ensure_unmoved()` resolves `typed` before each compile. Entries and sources compare canonical parents; the root compares the full canonical directory. Every lookup error refuses the compile, NotFound included. A missing root gives FileNotFound with the escaped typed root. A different root or parent gives `watched {entry|directory|file} now resolves to a different {file|directory}: "<typed>"; restart mds watch to follow it`.
- A case-only file-name change within the same canonical parent is not a move. A save by rename can supply another file identity.
- File mode's `event_is_relevant` also matches an event after a case-only rename (#481): it takes the watched paths in the event's canonical parent and compares `w.canonicalize()` with the event's canonical path. It never folds case or compares text. It is a trigger only: `WatchedPath.canonical`, `foi`, the graph keys and the baselines keep the startup spelling. A case-only rename of the parent directory is still refused as a move.
- `compile()` calls `ensure_unmoved()`, then `compile_caught` with both path forms. `compile_caught` makes a fresh `NativeFs` with `EntryPin::parent_dir(effective_parent(canonical))` and calls `build::compile_native_to_content` inside one compile catch. Errors name the typed path.
- `walked(src)` derives the typed source path below the root; an out-of-root dependency keeps its canonical path and calls `compile_caught(src, src, ...)` with the same parent pin. `compile_source` checks the root, then calls the source's `compile()`.
- A directory-mode refusal records that source as errored. The session stays active and retries on a later change.
- The pin compares a parent path, not a file identity. Same-parent replacements remain possible; imported modules keep their path-based lookup limits.

### watch.rs — `compile_and_write`/`CompileWriteOutcome`

`CompileWriteOutcome` is `Written(WrittenEntry)` or `Failed(miette::Report)`. `compile_and_write` compiles first (the kind is unknown until then), derives the output path from `kind`, calls `admit_output`, then writes. The **function's own `Err`** (not `Failed`) is an output route no rebuild can use: a route that fails to resolve (`build.output_dir` with `..`) or an output that is the entry itself. It is fatal at startup (exit 2, nothing written, no stdout fallback). A *compile* or *write* failure is `Failed`: reported, and `mds watch` keeps watching.

`FileCompileCtx.output_path` is resolved **once at startup** and reused by every rebuild (`None` means stdout, `-o -`). The old per-rebuild re-derivation (`rebuild_output_path`, which turned a route failure into a silent stdout fallback) is gone. `rebuild_file` still calls `admit_output` on every rebuild, because a failed startup compile can leave the Markdown default in place.

### watch.rs — `WorkingDir` (recreated-cwd restore)

`WorkingDir::record()` snapshots the cwd at startup; `restore_if_recreated()` runs FIRST in every rebuild. If the startup directory exists again at the same canonical path, it calls `set_current_dir` before a rebuild uses relative paths. Source compiles then use `ensure_unmoved`, the entry parent pin and the opened-file comparison. These compare separate path lookups: imported modules and the watch vars path can still read a same-named file from another directory.

### Directory-mode retarget and route refusals

- **Per-source retarget**: `ensure_unmoved` returning `Err` in `compile_source` is caught by `compile_one_source`'s `Err` arm (`eprint_error` + `state.record_error(src)`): non-fatal, that source is skipped until it changes again.
- **Startup output-route refusal, no stdout fallback**: `dir_watch_startup` calls `resolve_output_base(...)?` before the walk. An unresolvable route ends `mds watch <dir>` at startup, exit 2, nothing compiled. The base is resolved once and never re-derived.

### Run admission (`build/readset.rs`, `build.rs`; KB-INV-26, KB-INV-27, KB-AP-13)

A directory `build` proves the whole run safe before it writes or removes one file. A source can read pages (OKF knowledge pages), a read `index.md`, a missing file it probed, or a file whose read failed. A write over any of these would change what the run reads. The order is fixed:

1. `--locked` first: a locked run skips admission and checks each source with no write.
2. **Read-set preflight.** `DirectoryCompile::preflight_directory` calls `readset::walk_build_read_set` for every source with the same pinned `NativeFs` as the compile and one run listing memo (`run_listing_memo`), so a directory listing is read once for the run. `walk_read_set` (no memo) serves `mds diff` and the generator proof. Each is the one catch of its core call (`mds::page_read_set_native_fs_with_memo`, `mds::page_read_set_native_fs`); the `panic_hook.rs` gate lists both in `READ_SET_CATCHES`.
3. **Rule 2.** Any preflight failure: the run writes and removes nothing. It prints `note: no output written: the read set of the run is incomplete` and `0 built, N failed`. A preflight panic gives exit 101. The exit code is the highest-ranked code of the reported errors.
4. **Rule 3.** `DirectoryBoundary` and `ProtectedPaths` refuse an output path or `.map` path that matches a page, a read `index.md`, an absent probe or a failed attempt. The manifest path gets the same check. The match uses the resolved path, the case-insensitive name, and device and inode on Unix (KB-INV-27). The error is `mds::io`: "refusing to replace a file this run reads".
5. **Generator proof.** A source whose Markdown target is a module that the run reads is a generator. Its compile is held (`HeldModules`) and proved against the union of all read sets. The proof refuses: held text that is not an MDS module ("a generated module is not a module"; `write::declares_a_module` decides), a read the run did not check, a different project root for the proof and the consumer (`check_module_proof_roots`), and a new module read that another source can generate but the first check did not select (`check_late_module_reads`). A generator reads modules as they were at run start, so a chain of generators sees older text.
6. **Compile under read admission.** Each other source compiles and publishes one at a time.

- **Caps.** `MAX_RUN_READ_PATHS`, `MAX_RUN_READ_PATH_BYTES` and `MAX_RUN_HELD_OUTPUT_BYTES` in `readset.rs` bound the run. A breach is `ResourceLimit`, exit 3.
- **Cache.** `NetRun::enable_directory_cache` opens a writable cache only after the proof. Before it, the cache is locked or read-only.
- **Variants.** A multi-variant directory build calls `admit_directory_variants`: one union for all variants, and a generator in any variant is refused. A single variant keeps the generator proof.
- **Write split.** `write_file` is now `record_output` (up to the lock branch and the budget check) and `publish_output` (the write and the stale removal). `DirectoryNet` is `Local` or `Shared`.
- **`mds diff`, working tree.** `walk_read_set` plus read admission run for each compile (`compile_pinned_to_content`). `--rev` reads only Git trees and needs none.
- **Test pause.** The debug hook `MDS_TEST_PAUSE_AFTER_ADMISSION` (`pause_after_admission`) sits beside `MDS_TEST_PAUSE_AFTER_WALK`; `panic_hook.rs` has needles for both. Tests: `dir_build.rs`, `cli_pages.rs`.

### Collection admission (`build/readset.rs`; KB-INV-30, KB-INV-31)

An OKF collection entry (`pages` with a `root`) makes the compile list a directory tree. The read set keeps two classes that rule 3 must not merge: **walked directories** (`walked_directories`, `collection_roots` with their listed entry counts) and **listed candidates** (`listed_candidates`: the names the walk saw, whether or not a page was read). A page is a third, separate class.

- **Walked-root rule.** `WalkedPaths::inspect_write` resolves the output parent the way the writer will (`resolve_write_parent`), then refuses: a new directory below a walked root ("would create a directory inside a walked collection"), and a leaf whose name is a page candidate (`page_candidate_name`: a Markdown name that is not dot-led, `index.md` or `log.md`) in a walked directory ("would write a page candidate inside a walked collection"). A listed candidate that exists is also a protected name (`ProtectedPaths`), so a replace is refused as "refusing to replace a file this run reads". `index.md` and `log.md` are not candidates; the index and absent-probe classes cover the files the compile read or probed.
- **Same rule on every route.** Directory build: `DirectoryBoundary::from_reads` then `admit_directory_targets` and `check_manifest`, all with one `RunOutputEntries`. Variants: the union covers each variant's output base (`dir_build_collection_protects_outputs_of_all_variants`). Single build: `guard_collection_outputs` runs on the dependency directories of the compile it will publish, for the output, its `.map` sidecar and the manifest target, and also refuses an output over an index the compile probed. Watch: `resolve_watch_target` and `protects_retirement` (see Watch for collections).
- **Walk cap.** The core bounds the entries of each collection tree (`MAX_PAGE_WALK_ENTRIES`). `RunOutputEntries::count` adds one for every possible new output that does not exist yet and sits in an entered directory: the `.md` and `.json` output and the `.map` of each, whichever kind the compile yields. A path counts once. A tree that would pass the limit when the outputs are added is `ResourceLimit`, "page walk of <dir> exceeds its entry limit when outputs of the run count", exit 3, before any write (`dir_build_collection_counts_possible_outputs_at_the_walk_cap`, in each source order).
- **Late candidate.** A candidate added after the admission is a read-set change: the compile ends with `mds::io` "the read set changed during the run" and the run writes nothing (`dir_build_collection_refuses_a_candidate_added_after_admission`, with the `MDS_TEST_PAUSE_AFTER_ADMISSION` hook).
- **Compiler side.** How the walk lists, skips and orders pages belongs to the mds-compiler KB; the CLI only reads the sets it returns.

### Check pages (`main.rs`; KB-INV-33)

`mds check --pages` ("inspect page collections without reading data files or URLs") builds `mds::CheckOptions::new().with_pages(pages)` once and passes it to `check_str_collecting_warnings_opts` (stdin), `check_collecting_warnings_opts` (file) and `check_native_fs_opts` (each directory file, inside the `catch_compile` boundary). The three warnings come from the core; the CLI prints them through `eprint_warning` unless `--quiet`, which hides them. A bad page is exit 1 under `--pages` and passes without it (`plain_check_skips_a_bad_collection_page_but_check_pages_refuses_it`); an empty or skipped collection stays exit 0. `--pages` reads no data file and opens no connection (`check_pages_reads_neither_broken_data_nor_remote_data`). The warning rules are in the mds-compiler KB. Tests: `cli_commands.rs`; `broken_pipe.rs` runs `check --pages -` so a closed stderr has a warning to print.

### Watch admission and page inputs (`watch/admission.rs`, `watch/pages.rs`; KB-INV-28)

- **Admission per batch.** `collect_dir_reads` walks the read set of each source into `DirReadHistory`; its `WalkOutcome` is `Ready`, `Held` or `Refused`. `DirAdmission::prepare_dir_run` runs at startup and in every batch with the same rules as the build (rule 3, generator proof, `HeldModules`). A refused startup or batch writes and removes nothing. The sources count as errored, the watch stays live, and the deletions carry to the next real change.
- **Page stamps.** `PageWatch` and `WatchInputs::from_compile` record a stamp (`Observation`: `Absent`, `Present`, `OtherFileType`, `Fault`) for each page, read `index.md`, absent probe and failed attempt. After the watch arms, `reconcile` compares the stamps and schedules the importer when one changes. A persistent fault is reported once (`has_reported_fault`, `report_failure`).
- **Kept outputs.** `retire_admitted_output` and `keep_read_output` keep an old output that another source reads. The watch prints `<output> kept: another source reads it` once for each path, unless `--quiet`.
- **Graph edges.** Page inputs are edges of the dependency graph, also under an excluded directory.
- **Test hook.** `MDS_TEST_PAUSE_BEFORE_LATE_LOOK`; tests in `cli_watch_truncate.rs` and `cli_watch.rs`.

### Watch for collections (`watch/pages/collections.rs`; KB-INV-32)

Each source keeps a `PageWatch`; its private `Collections` map holds one `Directory` for each directory the walk entered. A page edit alone is not enough for a collection: a new, renamed or deleted page changes the listing, and no read stamp exists for a file never read.

- **Seed.** `Collections::from_preflight` takes the expected names of each walked directory from the read set (only when the walk is `complete`); `remember_listing` takes the names a compile listed; `track_directory` adds a directory whose first open failed, so a fault is watched as a collection and not as a file. `join_dir_observations` keeps the first record of a directory (`extend_new`).
- **Arm once.** `collection_dirs()` joins `dirs_to_watch` at file startup, in every file rebuild (`next_dirs`) and in the directory-mode arm. Each directory gets one non-recursive `watcher.watch`; the `watched_dirs` and `armed_dirs` sets skip a path that is armed already. A second `watch()` on an armed path is not a no-op on macOS and Windows, so never call it again to refresh.
- **Reconcile after arm.** A change between the read and the arm raises no event, so after each arm `reconcile` lists each directory again (`NativeFs::observe_page_directory`) and compares per source: the expected page-walk names, the kind of each seen name (a dot-led name is ignored), and a stamp for each candidate file (`Observation::look`; a candidate body is never opened). A change schedules that source; a vanished directory is a change once. Only the delta schedules a rebuild, so an asset edit does not (`watch_collection_ignores_asset_edits_but_rebuilds_for_a_delete`).
- **Events.** `collection_event(paths, rescan)` reconciles only when an event path is a tracked directory or sits directly in one, or when the watcher asks for a rescan. File mode tests it after `event_is_relevant`; directory mode runs it for every source's `PageWatch` and fills `reconcile_pages`.
- **Entry budget.** `reconcile` gives each tree one `MAX_PAGE_WALK_ENTRIES` budget, shared by the directories below it that the walk enters; a collection under a skipped name has its own.
- **Listing fault.** A listing error is stored as `ListingFault { observation, reported }`. `reconcile` records it with `reported = false` and schedules the source; the rebuild fails with the same error, and `report_failure` (with the `ListingFailure` from `reads.listing_fault()`) prints it once. The same observation stays silent until it changes, and a source with a reported listing fault is left out of the batch the held-deletion carry takes over (`has_reported_listing_fault`; `watch_collection_reports_a_persistent_listing_fault_once`).
- **Admission.** The watch resolves each target through `ProtectedPaths::resolve_watch_target`, so the walked-root rule and the walk cap of Collection admission hold in startup and in every batch (`watch_collection_refuses_outputs_before_the_first_write`, `watch_collection_counts_possible_outputs_before_startup_writes`). A retirement of a candidate is kept (KB-INV-28; `watch_collection_keeps_a_retired_candidate`).

### build/net.rs — the network flags of `mds build` (#405)

The flag fields are in `main.rs` (`Commands::Build`). `NetFlags` keeps them as typed. Clap applies each `requires`; a missing flag is a usage error (exit 2).

| Flag | Requires | Effect |
|---|---|---|
| `--allow-net=<ORIGINS>` | — | GET and HEAD to the listed origins. Without it the network is off, whatever `mds.json` holds. |
| `--allow-methods=<METHODS>` | `--allow-net` | The method grant of the entry module: POST, PUT, PATCH, DELETE or OPTIONS (comma-separated or repeatable). An effect request follows no redirect and is sent once. |
| `--allow-repeated-methods` | `--allow-methods` | The separate grant of a directory build. A single-file build accepts it, and it has no effect there. |
| `--strict-origins` | `--allow-net` | Refuses, before any send, a request with a `--secret` header or an effect method that uses a runtime value or a URL entry of another origin. |

`effective_policy(flags, config, repeated)` makes the policy in this order: `NetworkPolicy::new` → `with_imports` → `with_methods(parse_methods(..)?)` → `with_strict_origins` → (with `repeated`) `for_repeated_build(flags.repeated_methods)` → secrets → the `mds.json` `network` narrowing. The core narrowing keeps the method grant, the repeated-build mark and the strict option; `mds.json` has no key for methods (KB-INV-2).

- **Names in the CLI, list rules in the core.** `parse_methods` parses each item with `Method::parse` (exact upper-case name only). An unknown item gives `--allow-methods item "<item>": ` followed by `mds::METHOD_GRANT_GRAMMAR`, with the item through `safe_inline`, so a message shows one item at most. The list rules (count, no GET or HEAD, no repeat) stay in `NetworkPolicy::with_methods`; its `PolicyError` shows as `--allow-methods: <reason>`. Both are `mds::invalid_options` (exit 2). The grammar constant is public in mds-core (`data/policy.rs`); the core wire parser uses the same constant (KB-AP-3).
- **The repeated-build mark.** `NetRun::from_flags(flags, config, repeated, locked)` takes it (`locked` opens the cache read-only). `build/directory.rs` passes `true`: one `NetRun` serves the whole run, so its one driver sends an unchanged effect request once per run. `run_variants` also passes `true`, so a variant build of one file with one variant needs the separate grant. `build/single.rs` passes `false` for the plain stdin and file modes only (KB-AP-4).
- **The method grant covers the entry module only.** An effect method in an imported module fails with `mds::network_denied`, also with `--allow-net-imports`.
- **Commands with no network.** `mds watch`, `check`, `lint` and `fmt` have no network flag. `mds watch` keeps the network off: a URL entry fails each compile with `mds::network_denied`, and the session continues (KB-AP-5).
- `build/net.rs` has no print sites: `NetRun::print_cache_notes` sends cache notices through `DiskCache::print_notes`.

### Disk response cache (`build/cache.rs`)

- `--cache` requires `--allow-net`. `--cache-dir <DIR>`, `--refresh` and `--offline` require `--cache` on `build`. The last two conflict. `mds.json` has no cache option. Only a positive TTL or `forever` permits a lookup or store.
- `NetRun::from_flags` opens one `DiskCache` before any compile and gives it to `NetRun::new`. The constructor attaches it to `Driver::with_store`. `cache::offline_refusal` supplies `Driver::with_offline` with `mds::io` (exit 2): `--offline: a request has no fresh cache entry, and the run sends nothing`. A read refusal gives a different error. Refresh treats entries from before this run as stale.
- `DiskCache` derives the per-user folder from an absolute environment path. It never uses the working folder as a fallback. `--cache-dir` changes the entry folder only. The shared directory resolver checks its parent. The key stays in the per-user folder. Invalid setup fails before a connection.
- `private_folder` checks the folder; `read_capped` reads the key and entries. `create_new_private` syncs the new key and never replaces it; `write_private` uses the rename-only tier for entries. On Unix, private writes request mode `0600`, also on the in-place path. Cache folders and the key must belong to the effective user and permit no group or other access. Windows uses path operations and inherited ACLs.
- Entry names use the keyed digest of the request ID. A hit requires a valid MAC before decode, a matching ID and a fresh entry. `decode` checks the tag in constant time (`subtle` `ct_eq`) over the entry domain and the payload, with no full copy of the payload. A link or non-file gives a refusal, not a miss. The store measures usage on its first attempt to hold an entry. The scan skips a name whose metadata read gives `NotFound` (a concurrent clear). A list, folder or other metadata error stops stores for the run. Each compile can hold only the unused part of the run's `STORE_ENTRIES` and `STORE_BYTES` limits. File, stdin and directory builds all pass the compile result to `NetRun::finish_cache_compile`, which calls `DiskCache::finish_compile` outside the per-file panic boundary. It writes held entries only if the compile and its main output budget check both succeed (KB-INV-5). A read-only cache writes none (KB-INV-14). There is no eviction.
- `mds cache clear` never creates a folder or loads the key. A bounded walk calls `remove_proven` for each lowercase hex digest name or exact platform temporary name (`is_temporary_name` in `write.rs`; KB-INV-6). That check accepts only a regular file with the format tag and version. It needs no MAC. A link, an unrelated file or a partial-prefix name is kept. If the check detects a changed file, the command counts that file as kept and the walk continues. A folder change or a removal error still fails the command. The command reports counts and any walk limit on stderr unless quiet. A closed stream does not change the result.

### Build manifest (`build/manifest.rs`, `build/record.rs`)

`mds build --manifest <path>` or `build.manifest` in `mds.json` (`path`, `record_values`) writes a canonical JSON report of what each output was made from. Only `build` records; the manifest types are in `manifest.rs`, the capture in `record.rs`.

- **Target and base.** `ManifestTarget::for_single` and `for_directory` pick the target: a `--manifest` path wins; else the config path, written below the config directory (`WriteTarget::below`). A config path with stdout output is `invalid_options` (use `--manifest <path>`). The base is the config directory, else the directory root, the entry parent or the cwd, and `run.base` records which. Keys are paths relative to the canonical base, one portable grammar (`check_relative_key`). A path outside the base is counted in `inputs_outside_base`; an output or entry outside it is refused.
- **Config path rules (KB-INV-9).** `load_config` refuses a forbidden character, an absolute path and `..` in `build.manifest.path`, typed or resolved. `check_config_manifest_name` adds the `.json` and `.git` rules. An existing target passes `is_prior_manifest` (JSON object with the format version, `mds_version`, `run`, and either `run.variants` with valid names or the one variant `default`) within the file-size cap, read in the same directory that receives the write. A typed `--manifest` path uses `write_compiled`.
- **Conflict checks (KB-INV-10).** `check_distinct` compares `file_identity` values, never text. The manifest path must differ from every input, the config, the vars file, TLS root files, cache reads, each output and its `.map` sidecar, and the stale sibling. The vars file must not also be `mds.json` or a compile input. These run before the compile where the paths are known, and again on the files the compile read.
- **Capture.** `CompileCapture` holds a `ReadLog::with_digest` log, the stdin hash and the answers the fetch observer saw. `finish` turns `digests()` into input keys (KB-INV-7), refuses a file that changed between reads (digest `None`), and sorts the remote records. A directory run keeps one `DirectoryRecord`: it never holds output text, only digests, and refuses a file whose digest differs between two compiles.
- **Remote records (KB-INV-11).** The body hash and header hash are `unrecorded` when the request had a secret header or the response chain held a secret. Headers are recorded only for an answer whose request is an envelope input; the hash keeps the envelope headers by lower-case name, in received order for a repeated name, each framed by its length.
- **Pages (KB-INV-29).** Each output has a `pages` map of the OKF pages it read: `id`, `status` and `type` per page. The map is omitted when empty, and each key must be in `inputs` (`check_pages`). A label longer than `limits::MAX_PAGE_LABEL_BYTES` is recorded as `unrecorded`. `output_size_floor` and `check_per_output_counts` count pages. `CompileCapture::finish` takes `Option<&CompileOutput>` in place of remote inputs, and `record_pages` needs the digest of the canonical read. `CompileOutput` also carries `pages` and `watch_paths`. Tests: `cli_pages.rs`, `cli_manifest.rs`.
- **Variables (KB-INV-12).** A variable is recorded in clear only if its name is in `record_values` or it comes from a variant; else it is `unrecorded`. It checks value depth (KB-INV-16). `build_runtime_vars_for_manifest` reads the vars file through one digest log and keeps its keys before `--set` overrides.
- **Limits (KB-AP-8, KB-INV-8).** `manifest::limits` holds the output, per-output input, per-output remote, key, template and size caps; the `record.rs` unit tests pin each one with an at-cap control. `output_size_floor` is a lower bound of the encoded bytes of one output, and `next_size_floor` adds it to the running floor and refuses above the file-size cap. `canonical_bytes` re-checks with a capped writer, so the exact bytes never exceed the cap. The manifest is written once at the end; any earlier failure keeps the prior file. Message: `Manifest written to <path>` on stderr unless quiet.

### Lock check (`build/lock.rs`)

`mds build --locked` rebuilds in memory and compares the result with the manifest of the same target (`--manifest` wins, else `build.manifest.path`; none gives exit 2). `LockCheck::load_if_locked` reads it before any compile (`read_manifest`: size cap, UTF-8, duplicate keys, version, then `decode_manifest` against the current `run`; KB-AP-9). `read_output` hashes the file at each output path. A missing file is a difference; an unreadable or over-cap file is reported at once (exit 2) and the check goes on. `finish` compares config, outputs, inputs, remote answers and variables (KB-INV-15) and prints one stderr line per difference (a variable line names the variable, never a value), then one `help:` line. A line can show output, input, and HTTP body and header hashes; the log is for people who may see the manifest (`SECURITY.md`, spec §7.12). `decode_pages` reads the `pages` map, and the compare prints one line for each changed page field (`pages ... key / path / field`). It returns `LockMismatch` only for a difference; a changed `mds_version` alone warns. See KB-INV-13 (exit 4 rank) and KB-INV-14.

### Named variants (`build/config.rs`, `build/vars.rs`, `build.rs`, `build/out_paths.rs`)

- **Config.** `variants` is a top-level `mds.json` key. `deserialize_variants` refuses a bad name (`valid_variant_name`), a repeated name or key, an object with a field other than `vars`, a `vars` value that is not an object, and a count above `MAX_VARIANTS`. `load_config` gives `mds::invalid_options` (exit 2) for the `invalid variants config:` prefix. Pinned by the `variants_config_*` tests in `config.rs` (KB-INV-20).
- **Selection.** `--variant NAME` (repeatable) and `--all-variants` conflict in clap. `run_build` refuses stdin. `VariantSelection::resolve` refuses an unknown name, a named selection that violates the subset rule, or `-o` without exactly one selected variant. An empty `--all-variants` is valid only with `--locked`, so the lock can compare the recorded set. A repeated name builds once. A build with no variant flag ignores `variants` (`plain_build_uses_the_base_output_and_ignores_variant_values`).
- **Output folders.** Both build modes use `VariantOutputDir::require` to check the output folder (KB-INV-21). Directory mode refuses `-o`. `variant_output_base` adds the name to that folder and increases `below_anchor` by one. The write stays below the same anchor (`a_variant_folder_cannot_redirect_a_write_outside_the_output_base`). The directory walk excludes the base output folder and all its variant subfolders.
- **Variables (KB-INV-19).** The base is built once with a source per name (`VarSource`: `File`, `Set`, `SetString`). `with_variant` clones it and adds a variant value only for a name not from a flag. Pinned by `variant_values_override_the_file_and_each_flag_overrides_the_variant`.
- **Run loop.** `run_variants` makes one `NetRun` (repeated = true) and calls the route once per variant. A failed variant does not stop the next; `higher_ranked_exit_code` keeps the highest.
- **Manifest and lock (KB-INV-21, KB-INV-22).** A variant run records `run.variants` true and `variants.<name>`; a plain run records `variants.default`. A variant value is recorded in clear. A flag that overrides it hides it unless `record_values` names it, and a variant value never allows the vars-file hash. `LockCheck::for_variant(name)` gives each variant its own disk view; `finish` prints `added variant` or `removed variant`, and scopes a variable line as `variant/name`. `finish_run` writes only when the verdict is 0 and no lock is on, so a failed variant keeps the prior manifest. A file that changes between two variant compiles is `mds::io`.

### `mds diff` (`diff.rs`)

`mds diff FILE --variant OLD --variant NEW` (or `--rev OLD --rev NEW`, see Revision diff) compiles one file twice and prints a unified diff. The two flag kinds conflict in clap. `main.rs` checks for exactly two of the chosen kind (`invalid_options`).

- **Inputs.** `run_diff` refuses stdin and a directory (`diff requires a file entry`). It merges variables like a build (`build_runtime_vars_for_variants(args, false)`); the variant route then calls `with_variant` per side and needs both names in `mds.json`.
- **No writes (KB-INV-23).** It calls `compile_pinned_to_content` with default options and no capture, after `walk_read_set` for a working-tree compile (see Run admission). The only stdout is the patch (`write_stdout`). The status line (`No differences:` or `Differences:`, entry through `safe_path`) goes to stderr, and `--quiet` hides it.
- **Exit codes.** 0 equal, `DIFFERENCE_EXIT` (4) different. Both compiles always run. A compile failure prints no patch; if both fail, `higher_ranked_exit_code` picks the higher (`two_failed_compiles_return_the_higher_exit_code_in_either_order`). A closed pipe does not change the code.
- **Text and display.** `render_unified_diff_labeled` diffs the original lines. Only `colorize_unified_diff` escapes, and only hunk lines on a terminal, so two lines that differ in bytes but look the same still show as a changed pair (`labeled_diff_shows_changes_with_the_same_terminal_display`). `render_unified_diff` (`fmt --diff`, `lint --diff`) escapes before it diffs and has no time bound: never use it here. Labels are `<entry> (<variant>)` from `variant_diff_label`, each field escaped.
- **Time bound.** The labeled render sets a search deadline in `render_unified_diff_in_mode`. After it the result is an approximate edit sequence (`labeled_diff_has_a_time_bound_for_large_different_outputs`). The bound does not cover the compile or the output.
- **`--from-cache` (KB-INV-24).** `--from-cache ORIGINS` becomes the allow list of a `NetFlags` with `cache` and `offline` on; `--cache-dir` needs it. `NetRun::from_flags(.., repeated = true, read_only = true)` opens `DiskCache` read-only: a missing folder or key is `None` and nothing is created. With no `--from-cache` there is no `NetRun` and URL data is refused. A request with no fresh entry is the `--offline` refusal (exit 2). A secret header is refused: there is no `--secret`. `finish_cache_compile` and `take_cache_reads` run after each compile, also after a failure. Tests: `cli_diff.rs` (`a_cache_hit_supplies_both_variants_without_a_new_connection`, `a_cache_miss_refuses_the_url_without_a_connection`, `offline_diff_refuses_a_secret_header_without_a_connection`).

### Revision diff (`git.rs`, `diff.rs`; KB-INV-25)

`mds diff FILE --rev OLD --rev NEW` compares the entry as each revision holds it. It needs no checkout and reads no working-tree source. Labels are `diff_label(entry, rev)`; exits, display and `--from-cache` work as for variants. `GitRunner::read_revisions` returns the repo root and one `RevisionFiles` per revision. Each `RevisionFiles` holds the retained text and the keys of oversized files.

- **Check, then spawn.** `compare_revisions` checks both revision texts before it starts Git. It refuses empty text, a leading `-`, index entries, and control or forbidden characters. It caps the length at `MAX_REVISION_BYTES` and shows an escaped preview in the error. The dash and index-entry tests use an empty `PATH` to check the order.
- **Command shape.** `GitRunner::run_git` starts Git directly with `--no-lazy-fetch` and `-C <dir>` when it needs a directory. It turns off the Git file monitor. It sets `GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`, `GIT_NO_REPLACE_OBJECTS`, `GIT_NO_LAZY_FETCH` and the `GIT_TRACE*` switches to 0. It removes `GIT_REDIRECT_*` and every `GIT_TRACE_*` name (any case), so Git opens no trace file and keeps its handles. Stderr is null, so Git text never reaches the terminal. The first call is a `git version` probe with `--no-lazy-fetch`: it refuses Git older than 2.45. Then come `rev-parse --verify --end-of-options <rev>^{commit}` per side, `rev-parse --show-toplevel`, and per side `ls-tree -r -z --full-tree` and `cat-file --batch-command`. The batch uses `info` for each eligible key and `contents` only for blobs within the per-file cap. A missing blob in a partial clone is an error, never a fetch (`revision_diff_does_not_fetch_a_missing_partial_clone_blob`). Tests need Git 2.45 or later; a CI step checks the version.
- **Bounds.** One `GitRunner` has one deadline, `GIT_PHASE_BOUND`, for all calls. `collect_child` reads stdout in a worker thread and the caller waits with `recv_timeout`. On any failure it kills the direct child and waits for it, then `finish_reader` waits at most `READER_GRACE` for the worker and detaches it: a helper process can keep the pipe open after the child exits. `MAX_TREE_BYTES` counts the full listing. `MAX_BLOB_COUNT` counts all eligible files, even oversized files. `MAX_TOTAL_BLOB_BYTES` counts only retained UTF-8 text. Each response header has a `MAX_BATCH_HEADER_BYTES` cap. A read of an oversized key gives `MdsError::Io` (exit 2) with the escaped key. Pinned by `git_batch_header_checks_object_and_byte_cap`, `git_batch_counts_only_kept_text_bytes`, `git_batch_does_not_request_oversize_contents`, and the revision diff tests.
- **Tree filter.** `parse_tree` keeps regular files whose name ends in `.mds`, `.md`, `.json`, `.yaml` or `.yml`; it skips symlinks and submodules. Each name passes `check_relative_key`; a bad name is refused with escaped text (`a_bidi_tree_name_is_refused_with_escaped_text`). A blob that is not UTF-8 is left out. Blobs are raw bytes, so eol attributes change nothing (`revision_diff_uses_raw_blobs_with_different_eol_attributes`).
- **Compile route.** `revision_location` takes the nearest existing parent directory, so the entry need not exist in the working tree. `revision_entry_key` makes the entry key from the typed path below the repo root; a directory link in the working tree cannot move it (`a_working_tree_directory_link_does_not_redirect_the_revision_entry`). `compile_revision` passes `RevisionFiles` to `compile_virtual_to_content`. The plain and cache routes use the same files. `RevisionFiles` delegates to `VirtualFs` and gives a size error for an oversized entry, import, or data file. `compile_revision` is the one catch of this route. Pinned by `revision_diff_reads_tree_sources_without_writes`.
- **Config per tree.** `revision_net` looks for `mds.json` from the entry's folder up to the tree root in `RevisionFiles`. It tries the parent only when the key is absent. An oversized nearest config gives a size error. `parse_config(bytes, shown)` in `build/config.rs` parses bytes and opens no path (`shown` is an escaped label, not a path; same size cap and errors as `load_config`). Only its `network` section goes to `NetRun::from_network_config`; other keys have no effect, but an invalid file is still refused. So each side has its own network policy and cache replay (`cache_replay_uses_each_tree_config_without_a_new_request`).

### Gate tables for a new subcommand (KB-AP-11)

Four tests in `crates/mds-cli/tests/` scan the crate. A new subcommand fails each until it has its row, so add the rows in the same change:

- **`broken_pipe.rs`.** `every_subcommand_has_a_row_for_each_closed_stream` reads the subcommands from `main.rs`. The `Cell` table needs a stdout row and a stderr row for each, with a test that uses `assert_closing_keeps_the_verdict` and an open-stream control (`open_contains`). The `diff` rows expect 4 and have a variant fixture and a revision fixture (`DIFF_REV_ARGS`, built with `git_fixture::Repo`).
- **`panic_hook.rs`.** `COMPILE_CATCHES` lists (file, `fn`) of each catch; `each_catch_wraps_one_compile_call_and_nothing_else` checks that a catch holds one compile call and that nothing it reaches writes. `diff.rs` has `compile_variant` and `compile_revision`; `revision_diff_compile_panics_do_not_print_a_patch` is the matching run test. The walk follows calls by name (KB-AP-10).
- **`path_labels.rs`.** `LABEL_TABLE` has one row per row of the spec §7.10 table, in order, with the tests that row cites; `the_spec_s_path_label_table_cites_exactly_these_tests` compares both. The `mds diff` rows cite the label tests; the revision rows cite `revision_diff_reads_tree_sources_without_writes` and the raw-blob test.
- **`print_discipline.rs`.** `SITE_FLOORS` has a floor of print sites for each printing file (`diff.rs` has one; `git.rs` prints nothing and has a floor of 0). A new printing file needs a floor, or a reason in `FLOORS_PENDING`.

### Resource limits and bounded reads

- `MAX_FILE_SIZE`: `mds-core` enforces it for file inputs. `read_stdin`/`read_stdin_from` use `mds::read_at_most(reader, MAX_FILE_SIZE + 1, 0)`: one byte past the cap and no further growth (#428), so an oversized stream is never held whole.
- `MAX_CONFIG_SIZE`: `load_config` reads the `metadata().len()` of `mds.json` first and refuses above the cap before any read; else it reads `mds::read_at_most(&mut file, MAX_CONFIG_SIZE + 1, size)`, same contract (#428).
- `has_sidecar_head`/`verify_then_delete_map` (stale **source-map** cleanup, not `probe_and_remove_stale`): before deleting an old `.map`, read only its first bytes (the length of `{"version":3,"file":<name>,`) via `mds::read_at_most(reader, len, len)` and compare. Never read the whole file or open a non-regular file (a FIFO with no writer would block).
- `MAX_TRAVERSAL_DEPTH`: `mds.json` upward walk cap (from `mds-core`)
- `MAX_DEPTH = 64`: local cap in `setup_walk` (`build/directory.rs`) for directory recursion

## Dependency Patterns

File-mode build uses `mds::compile_with_deps`; stdin uses `mds::compile_str_with_deps`. Directory build and watch use `build::compile_native_to_content`, which takes a caller-built `NativeFs` and calls `mds::compile_native_fs`.

### Walked entries and source readers

- `collect_mds_files_detailed` returns `WalkResult`: file paths, their no-follow metadata, and the default-exclusion count.
- `output::walked_pin(walk, file, typed_dir, canonical_dir)` derives the expected canonical key from the same walk. It adds the walked device and inode on Unix. It returns `Result`: a file outside the typed root, or without walk metadata, gives `mds::io` ("missing or invalid walk metadata"), never a panic. Check, fmt and lint each fail only that file (per-file failure path, `fail_count`/`FileTally::Error`); the compile-only catch boundaries are unchanged. Build does the same only after the run admission passes: a source that fails the read-set preflight stops the whole build run with no write (rule 2, see Run admission).
- Directory build and check pass `NativeFs::with_entry_pin(walked_pin(...))` to `compile_native_fs` and `check_native_fs`, respectively.
- Directory lint reports use `lint_native_fs` with that pin. Core lint applies its rules to the check gate's entry text; it performs no entry re-read.
- Directory fmt and lint fix/preview paths pass the pin through `lint::read_source_file` to `read_canonical_source`.
- `read_canonical_source` anchors the display root, resolves the entry, then reads its key through the same `NativeFs`. It returns any anchor error. A resolve refusal (`FileNotFound`, `ImportError`, `Io`) names the **typed** path via `safe_path`, never the canonical absolute path; variants and exit codes are unchanged. It serves fmt and lint JSON output too.
- A walked entry must match its expected key and, on Unix, its walked device and inode. A different result returns `mds::io`.
- A save by rename during a directory command can fail that file; the next run can accept it. Windows accepts same-path regular-file replacements.
- Watch uses `EntryPin::parent_dir`, not the walk's full-key or identity pin, so saves by rename remain valid.
- `load_vars_file_reporting_duplicates` uses `VarsFile::resolve` and the shared verified capped reader. Regular files receive the opened-file comparison.
- A vars named pipe must be a FIFO at lookup and open. Its identity is not compared; the 10 MiB cap still applies.
- Other vars types and type mismatches return the fixed changed-file `mds::io` error. Process substitution remains valid on macOS.
- Config and output-sidecar reads have their own bounded readers; they do not pass through the module resolver.

## Error Handling

Exit codes (`build::exit_code` maps an error; `output::final_exit_code` ranks the result):
- 0: success. A `--locked` match, or a change only to `mds_version` (a warning), exits 0 if no error applies. `mds diff` exits 0 when the two outputs are equal.
- 1: compile/logic error, and `mds::var_conflict` (`--set` and `--set-string` with one key) on every subcommand that takes the flags. A directory build ranks file failures via `higher_ranked_exit_code` (KB-INV-13). `eprint_file_failure` also records I/O, resource-limit and internal failures in the output state.
- 2: a clap usage error (a flag with no `requires` partner, a network flag on a command that has none, `--locked` with `--allow-methods`); `MdsError::NetworkDenied`, `Network` and `InvalidOptions` (every `build/net.rs` refusal, and `--locked` with `--cache` and no `--offline`); I/O or filesystem error (`Io`, `FileNotFound`, `NotMdsFile`), including (#265) a forbidden path character in an output value (typed or resolved), a `build.output_dir` with `..`, a directory argument that is a symlink or the filesystem root (#413), the #425 entry-overwrite refusal, the rule 3 refusal ("refusing to replace a file this run reads"), a read-set lookup that fails for a reason other than absence (`look_error` in `readset.rs` gives `mds::io`; a missing file stays `mds::file_not_found`; both exit 2), a forbidden-name or unreadable source in a directory build (the preflight stops the run: `0 built, 1 failed`, no output), and every `--locked` manifest read refusal (missing file, wrong shape, invalid JSON, a run shape that differs from the current build) or unreadable output. Every variant refusal is exit 2 too: an invalid `variants` config, an unknown name, stdin, a named selection with a manifest or `--locked`, and `mds diff` with stdin, a directory, a cache miss, or any Git failure (bad revision, no Git, time limit, cap).
- 3: `MdsError::ResourceLimit`, including every manifest count, key, template, size and value-depth limit (KB-INV-8). The run read-path and held-byte caps (`MAX_RUN_READ_PATHS`, `MAX_RUN_READ_PATH_BYTES`, `MAX_RUN_HELD_OUTPUT_BYTES`) are exit 3 too, as are the manifest page limits and the walk-cap count of possible new outputs (KB-INV-31). A walked-root refusal is exit 2 (KB-INV-30). A manifest path conflict, a config the manifest cannot resolve and a target that is not a prior manifest are exit 2 (`mds::io`).
- 4: `LockMismatch` (`mds::lock_mismatch`): the `--locked` build differs from the manifest (KB-INV-13). `mds diff` also uses 4 (`DIFFERENCE_EXIT`) when the two outputs differ.
- 5: `TokenBudget` (`mds::token_budget`): the final main output estimate exceeds `build.token_budget`. A lock difference outranks the breach. See `locked_budget_breach_exits_five_unless_the_lock_differs`. `mds watch` does not give this code (KB-INV-18). An invalid `build.token_budget` fails config load with exit 2 for each command that loads `mds.json` (`build`, `watch`, `lint`, `fmt <dir>`); `cli_tokens.rs` has one `*_rejects_an_invalid_token_budget` test for each.
- 101: internal compiler error or panic (`PANIC_EXIT`).

`MdsError::NotMdsFile { path }` holds the path **as the caller typed it**, escaped (#417).

## Anti-Patterns

- **Using `--format`, 3-arg `output_path_for`, or `-o` with a directory input**: `--format` is deleted (`intrinsic_output.rs` asserts it); `output_path_for` takes `ext: &str`, never a hardcoded extension; use `--out-dir` for a directory.
- **Re-implementing a symlink/root check on a directory argument**: call `input::resolve_directory_argument`; a hand-rolled `symlink_metadata` check walks past a trailing `link/` and does not know the root rule.
- **Text-comparing a typed path with a canonical one**: every identity check (`WatchedPath::ensure_unmoved`, `file_identity`) canonicalizes both sides first (#408); a text comparison is wrong on a case-insensitive volume or through a symlink.
- **A rebuild-side re-derivation of the output route**: the old `rebuild_output_path` turned a route failure into a silent stdout fallback (#425). The route is resolved once at startup.
- **KB-AP-3: a CLI copy of the method-grant text**: the CLI and the core wire parser both show `mds::METHOD_GRANT_GRAMMAR`. A copy passes until `Method` gets a new name. The `build::net` unit test `a_refused_method_item_names_the_flag_and_the_item` pins the full text.
- **KB-AP-4: a wrong repeated-build mark**: a route that compiles more than one template per run must pass `repeated = true` to `NetRun::from_flags`. With `false`, `--allow-methods` alone lets each template send its effect requests with no separate grant. `a_directory_build_needs_the_separate_grant` (unit) and `a_directory_build_sends_an_unchanged_effect_request_once_with_the_separate_grant` (`cli_net.rs`) pin the directory route.
- **KB-AP-5: a network flag on a command that never sends**: `mds watch` rebuilds on each save, so an effect request would go on each save. The parser refuses `--allow-net` and `--allow-methods` before any compile. Keep it a clap usage error, not a runtime check.
- **KB-AP-8: a record inserted before its checks**: one oversized output would drop the whole run's report late, at encode time. `DirectoryRecord::artifacts` runs the count, byte and `next_size_floor` checks first; the `directory_record_*` unit tests in `record.rs` assert the empty state after each refusal, and `directory_size_floor_accepts_the_limit_but_not_one_more_byte` pins the boundary.
- **KB-AP-9: a lock reader that follows a record**: `read_manifest` reads only the `WriteTarget` the build gives it. Output keys in the recorded manifest are labels: `a_removed_output_key_is_not_opened` pins that. Every refusal is fixed text with no parser echo (`refuses_invalid_json_and_duplicate_keys_without_echo`), so a hostile manifest cannot reach the terminal.
- **KB-AP-10: a helper named like a compile-path call**: the `panic_hook.rs` gate (`each_catch_wraps_one_compile_call_and_nothing_else`) follows calls by name, not by type. A method of mds-cli named like a call on the compile path (for example `start`) gives a false edge, and the gate then blames a write that no catch reaches. Rename the method; do not widen the gate. The compile path calls `CompileCapture::finish` and `LockCheck::finish`, so the method that writes the manifest after the run is `RunRecord::finish_run`: a method named `finish` would put that write inside every catch.
- **KB-AP-13: a directory source compiled before the run admission**: a build path that compiles a source first can publish an output over a page, a read `index.md` or a generator input that a later source reads. Every unlocked directory route goes through the preflight, rule 3 and the generator proof (see Run admission). Add a new route behind `admit_directory_targets`, never beside it.
- **KB-AP-11: a subcommand with no gate rows**: the gates scan the crate, so a new subcommand fails four tests until it joins their tables (see Gate tables for a new subcommand). Do not skip a row with an allowance; add the test the row names.
- **KB-AP-14: a wrapped diagnostic matched as one string**: miette breaks a long message across lines and puts a frame bar before each; a Windows path is longer and moves the break, so `stderr.contains("<full text>")` passes on macOS and Linux and fails only in the Windows job. `common::diagnostic_contains(stderr, text)` removes all whitespace and the `│` frame bar from both sides, then compares. Use it for any message that holds a path or is long. A short `mds::code` name can still use `contains`. The helper treats text as one run of characters, so two messages that differ only by spacing match: pin such a pair by another assertion (a file check or an exit code). It is `#[allow(dead_code)]` in the shared module, as each test crate uses a part of it.

## Gotchas

- KB-INV-7: on Windows a `ReadLog::digests` key carries the verbatim prefix and the manifest base is canonical too; a display-form path (`ReadLog::sizes`, `dependencies`) strips it and makes every input look outside the base. Watch uses `sizes`; the manifest uses `digests`.
- KB-INV-13: `EXIT_CODES_BY_RANK` in `output.rs` orders the codes, lowest first: 0, 5, 4, 1, 2, 3, 101. `higher_ranked_exit_code` keeps the higher rank, and a code outside the table ranks as 0. `exit_code` maps the `mds::token_budget` diagnostic to 5. The `Batch` policy folds recorded I/O, resource and internal failures into the verdict: an unreadable output (2) outranks a lock difference (4) (`a_directory_output_read_failure_outranks_a_lock_difference`), and a failed file (1) outranks 4, so with `fail_count > 0` a directory lock run returns the failure count and no `LockMismatch`. `verdict_of` in `main.rs` does not print `LockMismatch`: the comparison printed its lines and one `help:` line already.
- KB-INV-14: `--locked` writes nothing (see the Rules bullet). It conflicts with `--allow-methods` (clap) and with `--cache` unless `--offline` is set. `DiskCache::open(.., read_only)` returns `Option`: `None` (no folder or key) means no store; a missing key is never created (`read_key`, not `load_key`). The `DiskCache` keeps the flag: `hold_entry` and `finish_compile` return at once (`a_read_only_store_does_not_write_cache_files`). An empty or partials-only directory is no exit-1 error here: the last outputs may be gone. A source that fails to compile is noted with `note_failed_entry`, so its recorded outputs do not show as removed.
- KB-INV-15: `LockCheck::finish` encodes the current manifest with the writer (`canonical_bytes`, so the writer limits apply), parses it with `serde_json` and decodes it with the same `decode_manifest` as the recorded file. Do not compare in-memory records: a decimal can round differently there. The crate does not enable `float_roundtrip`: both sides take the same parse, as other surfaces do. `recorded_decimal_values_round_trip_without_drift` and `recorded_decimal_parse_uses_shared_defaults` pin it.
- KB-INV-16: `limits::MAX_RECORDED_VALUE_DEPTH` is the vars pre-pass depth minus the four manifest levels above a value (variant, variables, name, value). `record::variables` returns a `Result` and calls `check_value_depth` on each value it records; `DirectoryRecord::new` passes the error on. A deeper value gives exit 3 before compile, network work and any write: prior artifacts stay. The encode check in `manifest.rs` is a backstop. `single_recorded_value_depth_limit_preserves_artifacts` and `directory_recorded_value_depth_limit_preserves_artifacts` pin it.
- KB-INV-17: on Windows, `open_regular` in `write.rs` checks the symlink status, then calls `open_regular_no_follow` (reparse-point flag, symlink refused in the opened metadata). The capped read and `write_proven_output` share that helper. `read_opened_capped` takes any reader and confirms end of file at the cap with `mds::read_at_most(.., 1, 0)` (the bounded retry of the data read): a file that grows after the size check gives `TooLarge`. `a_capped_read_checks_the_end_of_the_file` and `a_capped_read_retries_an_interruption_at_the_cap` pin it.
- KB-INV-19: `var_conflict` is typed (`MdsError::VarConflict`) and its check runs before the vars file is read, so a conflict reads no file. `lint` has its own carve-out for it in `do_lint`.
- KB-INV-21: the subset rule tests a named selection only. `--variant` that names every variant is still refused. A config with `build.manifest` forces `--all-variants` on every variant build.
- KB-AP-12: the Rust clippy and test jobs in `.github/workflows/ci.yml` use `toolchain: stable`, so they take each new compiler release; a local toolchain that lags passes the same code. The `byte_char_slices` lint (a byte-character array where a byte string fits) failed CI on the Git delimiter in `git.rs` and not locally, and the fix was a byte string. Some jobs pin a toolchain on purpose (the wasm job, the lowest supported version), so a green pinned job says nothing about stable. A cfg-gated test arm is compiled out of the other platform's job in the same way.
- KB-INV-22: a lock of a variant build against a plain manifest (or the reverse) stops in `decode_manifest` with a refusal and no difference lines.
- `probe_and_remove_stale` is fire-and-forget (soft-warn on failure): a stale sibling is no correctness bug.
- `canonicalize_out_dir` must run BEFORE `resolve_output_base` so later `starts_with` checks hold.
- Watch derives the extension from `compiled.kind.extension()` after each compile. On deletion (kind unknown) it probes both `.md` and `.json`.
- `CompileOutput` in `build.rs` (content, kind, deps) is a local struct, not `mds::CompiledOutput`.
- `build.output_dir` rejects `..` in single-file and directory mode (`mds::io`, exit 2): forbidden characters in `load_config`, traversal in `resolve_output_path_for_kind`/`resolve_output_base`.
- Forbidden path characters (#265) are refused UP FRONT: `-o`/`--output`/`--out-dir`/`--manifest` via `build::reject_forbidden_output_flags`, `build.output_dir` in `load_config`, `mds init <filename>` in `main.rs`, a directory argument via `input::resolve_directory_argument`, all through `output::reject_forbidden_output_path` (a thin wrapper over `mds::reject_forbidden_path`). `-o`/`--out-dir`/`build.output_dir` also run `reject_forbidden_resolved_output_path`, which canonicalizes the deepest EXISTING ancestor (`resolve_existing_prefix`) and scans the resolved form, so a symlink or hostile-named working directory is refused before anything is created. The message names the value **as typed**. The per-file refusal of a hostile-named source is different: the walker still collects the file, but rule 2 of the run admission stops the writes in `build` and `watch` (see Run admission); `forbidden_paths.rs` covers it.
- `build::ensure_existing_mds_file` (typed forbidden-character scan, `try_exists()`, `.mds` check) serves ONLY `fmt.rs` and `lint.rs`. `build`/`check`/`watch` rely on mds-core's resolver checks inside `compile_with_deps`/`compile_str_with_deps`, and on `resolve_directory_argument` in directory mode.
- `mds check` never loads `mds.json`. `fmt` loads it only in directory mode.
- `watch::canonicalize_vars_path` checks `--vars` for forbidden characters BEFORE the `exists()` probe.
- `build::load_config` names `mds.json` in every error by the path `start` REACHES it by (`./mds.json`, `sub/../mds.json`), never the canonical path: the config loads before the input is validated, and the canonical form could leak a forbidden character from a hostile ancestor name.
- `build::read_stdin` returns only the source string; callers pass `None` as the base directory (core anchors it at cwd); `lint`'s stdin path passes `Path::new(".")`.
- Status-line and error paths go through `output::safe_path`/`safe_file_display` (`mds::display_native_path` strips a lossless Windows `\\?\` prefix, #409, then `mds::escape_path_for_message`). `output::safe_inline` stays WIRE-only, with no TAB addition.
- Debounce is a quiet period (#379, `watch.rs`): the first relevant event opens a `--debounce` window and each further event restarts it, bounded by `debounce_cap`, `MAX_DEBOUNCE_MS` and `MAX_DEBOUNCE_MESSAGES`.
- `write.rs` owns file writes; `tests/write_funnel.rs` checks for raw write sites. Use the sync tier for source rewrites, the rename-only tier for reproducible outputs, the private tiers for cache files (KB-INV-4).
- An empty directory, or one with only partial `.mds` files, fails for `build`, `check`, `fmt` and `lint` (#204, #387), except a `--locked` build.
- KB-INV-1: rewrite writer contract (`write.rs` `read_stamped`/`replace_if_unchanged`). `tests/anchored_writes.rs` covers `fmt <dir>` and `lint --fix <dir>` with a folder swapped for a symlink between read and replace (debug-assertions pause hook, Unix only): the held file gets the rewrite, the victim keeps its bytes, and a test-side edit must change the victim snapshot (control). The "swapped before its read" tests expect a refusal.
- Gate tables, changed by the run admission. `COMPILE_CATCHES` in `panic_hook.rs` lists `compile_directory_file` of `build.rs` (no longer `run_build_directory`), and `READ_SET_CATCHES` names `walk_read_set` and `walk_build_read_set` of `build/readset.rs`, each with its core call. The check catch now calls `mds::check_native_fs_opts`. The `build.rs` print-site floor in `SITE_FLOORS` of `print_discipline.rs` changed: read the number from the table.
- KB-INV-26: the admission stops the run before any write, so a preflight failure leaves the old outputs and the old manifest as they were. Debug pauses `MDS_TEST_PAUSE_AFTER_WALK` and `MDS_TEST_PAUSE_AFTER_ADMISSION` let a test change a file between the steps.
- KB-INV-27: rule 3 never compares path text. It uses the resolved path, the case-insensitive name, and device and inode on Unix, so a case variant or a second name of one file is still refused.
- KB-INV-28: a watch rebuild that would delete an output stops when another source still reads that file as a page or a module. The note appears once for each path (`cli_watch.rs`).
- KB-INV-30: a candidate name that the walk listed protects itself even when no page was read from it. A new directory below a walked root is refused as well, because it would change the listing the run read. Every test of this rule runs each source order (reader first, writer first), because the refusal must not depend on the order in which the run compiles (`dir_build_collection_refuses_candidate_in_each_source_order`).
- KB-INV-31: the count adds the possible outputs of every kind, not the one the compile yields: a generator that fails to compile still counts, so the same run is refused in each source order. `cli_pages.rs` (`build_refuses_collection_candidate_outputs`) holds the single-build cases; the single build checks names only, with no walk cap count.
- KB-INV-32: arm-before-read is not enough for a collection, because a name added after the listing and before the arm leaves no event and no stamp. `reconcile` after each arm covers that window (`watch_collection_reconciles_the_arm_window`).
- KB-INV-29: `check_pages` (`manifest.rs`) refuses a page key that is not in `inputs` of the same output.
- `tests/panic_hook.rs` `build_entry_points_leave_debug_panics_off` scans the python, napi, wasm (`packages/mds-wasm/package.json`) and release-workflow build inputs, and asserts the wasm input is present so the gate cannot omit it.
- `run_after_walk` (`tests/common/mod.rs`) takes its poll bounds from `READY_TIMEOUT`; `after_walk_wait_covers_the_readiness_timeout` pins that.
- KB-AP-6: `PATH_FREE_ERRORS` in `tests/print_discipline.rs` lists, per file and expression, the exact count of error values a message shows with no path helper, with its reason text (the `net.rs` `reason` entry covers `PolicyError`, `NarrowError` and `mds_fetch::SetupError`). A new or removed site fails the test until its count and reason change. Counts are per file: a moved site needs its entry moved. `SITE_FLOORS` lists a floor of print sites per `build/` file (`lock.rs` has one).
- KB-AP-7: the listener helpers in `tests/common/mod.rs` are `read_head`, `read_request` (head plus the `Content-Length` body) and `header_value`; `cli_net.rs` and `cli_watch.rs` use them. A test that plants a body value takes it from `--set` (a diagnostic can show source text) and checks its absence in stdout and stderr first, with fixed failure messages that print no captured text (`assert_no_body_marker`).
- A zero-connection count without a sleep loop: `connections_before_probe` (`cli_watch.rs`) opens a probe connection (first byte `!`) and counts the connections before it. Its self-test `connections_before_probe_counts_an_earlier_connection` and the control `mds build` in `watch_never_sends_an_effect_request` show the zero count can fail.
- KB-INV-18: `warn_over_budget` (`build/tokens.rs`, re-exported by `build.rs`) runs only after a successful write, with the bytes written and the same estimate as `mds build`. `watch.rs` calls it at four write sites: file startup (`compile_and_write`), file rebuild, directory startup and directory rebuild. A rebuild that keeps the old output (`Rewritten::Kept`) or fails to write prints no warning. Pinned by `watch_file_mode_warns_once_per_output_over_budget`, `watch_directory_mode_warns_once_per_output_over_budget` and `watch_quiet_suppresses_budget_warnings_in_both_modes` in `cli_watch.rs`.

## Key Files

- `crates/mds-cli/src/main.rs` — clap parsing; `run_check`/`run_check_directory`/`run_init`; `verdict_of`; dispatch to `build::run_build`, `diff::run_diff` and `watch::run_watch`
- `crates/mds-cli/src/diff.rs` — `DiffArgs`, `DiffSides`, `run_diff`, `compile_variant`, `compile_revision` (the two catches of `mds diff`), `revision_net`
- `crates/mds-cli/src/git.rs` — `validate_revision`, `GitRunner`, `parse_tree`, `read_blobs`; `tests/cli_diff_rev.rs` and `tests/git_fixture/mod.rs` — revision diff tests and the temporary repo
- `crates/mds-cli/src/input.rs` — `resolve_directory_argument` (#413)
- `crates/mds-cli/src/build.rs` — `run_build`, `run_build_directory`, `preflight_directory`, `record_output`/`publish_output`, `compile_pinned_to_content`, `compile_to_content`, `exit_code`, `LockMismatch`, `ensure_existing_mds_file` (fmt, lint and diff), `CompileOutput`, `VariantSelection`, `named_variant`, `run_variants`
- `crates/mds-cli/src/build/admit.rs` — `EntryPaths`, `file_identity`, `resolve_dir_as_created`, `refuse_output_over_entry`, `admit_output` (#425)
- `crates/mds-cli/src/build/config.rs` — `load_config`, `parse_config(bytes, shown)`, config types, `VariantConfig`, `valid_variant_name`, `MAX_VARIANTS`
- `crates/mds-cli/src/build/vars.rs`, `out_paths.rs` — `RuntimeVars::with_variant`, `VarSource`, `build_runtime_vars_for_variants`; `variant_output_base`
- `crates/mds-cli/tests/cli_variants.rs`, `cli_diff.rs` — variant build, manifest and lock tests; `mds diff` tests (labels, exits, cache modes)
- `crates/mds-cli/tests/broken_pipe.rs`, `path_labels.rs` — the closed-stream `Cell` table; `LABEL_TABLE` against spec §7.10
- `crates/mds-cli/src/build/directory.rs` — directory build; makes the one `NetRun` of the run with the repeated-build mark
- `crates/mds-cli/src/build/single.rs` — file and stdin build modes
- `crates/mds-cli/src/build/readset.rs` — `walk_read_set`, `PageReadSet`, `DirectoryBoundary`, `ProtectedPaths`, `HeldModules`, `check_module_proof_roots`, `check_late_module_reads`, the run caps
- `crates/mds-cli/src/watch/admission.rs`, `watch/pages.rs` — `DirReadHistory`, `collect_dir_reads`, `DirAdmission::prepare_dir_run`; `PageWatch`, `WatchInputs`, `Observation`
- `crates/mds-cli/src/watch/pages/collections.rs` — `Collections`, `Directory`, `ListingFault`: the listing and candidate-stamp reconcile of a watched collection
- `crates/mds-cli/tests/cli_commands.rs` — `check --pages` tests; `tests/common/mod.rs` also holds `diagnostic_contains`
- `crates/mds-cli/tests/cli_pages.rs`, `cli_watch_truncate.rs` — OKF page tests (build, manifest, lock); watch tests with the late-look pause
- `crates/mds-cli/src/build/net.rs` — `NetFlags`, `NetRun::from_flags`, `effective_policy`, `parse_methods`
- `crates/mds-cli/src/build/cache.rs` — `DiskCache` (`open` with read-only mode), entry format, key setup, `offline_refusal`, `run_clear`
- `crates/mds-cli/src/build/manifest.rs` — `ManifestTarget`, manifest types, `check_config_manifest_name`, `is_prior_manifest`, `check_distinct`, limits, `check_value_depth`, `canonical_bytes`, `relativize`
- `crates/mds-cli/src/build/record.rs` — `CompileCapture`, the fetch `observer`, `DirectoryRecord`, `variables`
- `crates/mds-cli/src/build/lock.rs` — `read_manifest`, `LockCheck` (`load_if_locked`, `read_output`, `finish`), difference lines
- `crates/mds-cli/src/build/tokens.rs` — token estimate, `TokenCheck` (the `mds build` gate), `warn_over_budget` (the `mds watch` warning); `tests/cli_tokens.rs` has the budget CLI cases
- `crates/mds-cli/src/write.rs` — private file access, `read_capped`, `remove_proven`, the Windows `open_regular`
- `crates/mds-cli/src/build/entry.rs`, `flags.rs`, `out_paths.rs`, `source_map.rs`, `stdio.rs`, `vars.rs` — input resolution, shared flags, `OutputKind`, source map sidecars (`has_sidecar_head`, `verify_then_delete_map`), bounded stdin and `write_output`, runtime variables
- `crates/mds-cli/src/output.rs` — `OutputBase`, `resolve_output_base`, `output_path_for`, `collect_mds_files`, `probe_and_remove_stale`, `canonicalize_out_dir`, the forbidden-path wrappers, `safe_path`/`safe_inline`, `WalkResult`, `walked_pin`, `EXIT_CODES_BY_RANK`, `final_exit_code`
- `crates/mds-cli/src/lint.rs` — `read_source_file`, `read_canonical_source`, pinned report and fix paths
- `crates/mds-cli/src/watch.rs` — `WatchedPath`/`Watched`, `WorkingDir`, `compile_and_write`, `FileCompileCtx`, `DirWatchState`, `dir_watch_startup`
- `crates/mds-cli/tests/cli_manifest.rs`, `cli_lock.rs` — manifest tests (routes, limits, redirects, config path rules); lock tests (drift lines, exit codes, read-only cache)
- `crates/mds-cli/tests/forbidden_paths.rs`, `dir_build.rs`, `cli_watch.rs`, `cli_net.rs`, `common/mod.rs` — #265 matrix, directory builds, watch (including the #425 startup-route tests), network tests, shared helpers
- `crates/mds-cli/tests/print_discipline.rs`, `panic_hook.rs`, `intrinsic_output.rs` — the print gate and its `PATH_FREE_ERRORS`/`SITE_FLOORS`, the panic-catch gate, the `--format` rejection

## Related

- Feature: mds-compiler — provides `mds::CompileResult`, `mds::CompiledOutput`, `mds::compile_with_deps`, `mds::NativeFs::check_directory`, `mds::reject_forbidden_path`, `mds::read_at_most`, and the network policy (`NetworkPolicy`, `Method`, `METHOD_GRANT_GRAMMAR`, the repeated-build mark) that `build/net.rs` builds
- [Compiler knowledge base](../mds-compiler/KNOWLEDGE.md) — request cache rules, sender checks and the `Driver` store hook; the collection walk, the page-check warnings (`page-skipped`, `empty-collection`, `page-deprecated`) and `MAX_PAGE_WALK_ENTRIES`
- `crates/mds-core/src/fs.rs` — `ReadLog` (`with_digest`, `digests`, `sizes`), which the manifest capture reads; `spec.md` §7.12 defines the manifest format
- `spec.md` — §7.2 (variants, subset rule, variable order), §7.8 (variant config), §7.10 (path label table), §7.13 (`mds diff`)
- Feature: mds-napi — parallel consumer of `CompileResult`; uses the same `kind` discriminant
- Feature: bundler-plugins — parallel consumer of the kind-based branch for bundler emitted modules
