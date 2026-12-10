---
feature: mds-cli
name: MDS CLI (mds-cli)
description: "Use when you change build, check, watch, init or cache clear, their paths, mds.json, exit codes, entry-overwrite checks or the build manifest. Keywords: mds-cli, --manifest, build.manifest, record_values."
category: component-patterns
directories: ["crates/mds-cli/"]
referencedFiles:
  - crates/mds-cli/src/main.rs
  - crates/mds-cli/src/input.rs
  - crates/mds-cli/src/build.rs
  - crates/mds-cli/src/build
  - crates/mds-cli/src/build/cache.rs
  - crates/mds-cli/src/build/manifest.rs
  - crates/mds-cli/src/build/record.rs
  - crates/mds-cli/tests/cli_manifest.rs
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
  - crates/mds-cli/Cargo.toml
created: 2026-06-26
updated: 2026-12-08
---

# MDS CLI (mds-cli)

## Rules

- **KB-AP-1** Never `expect`/index the walk result for a walked file's pin: a missing entry must fail only that file through `walked_pin`'s `Result` (see Walked entries and source readers).
- **KB-AP-2** Never name the canonical absolute path in a `read_canonical_source` refusal: it can leak a hostile ancestor name; use the typed path via `safe_path`.
- **KB-INV-1** A directory rewrite (`fmt`, `lint --fix`) lands in the directory held before the replace, whatever the path leads to by then (see Gotchas).
- **KB-AP-3** Never copy the method-grant text into the CLI: `parse_methods` shows `mds::METHOD_GRANT_GRAMMAR`, the one owner of that text; a copy drifts from `Method`.
- **KB-AP-4** Never construct a `NetRun` with `repeated = false` for a run that compiles more than one template: an effect method then skips its separate grant (`--allow-repeated-methods`).
- **KB-AP-5** Never add a network flag to `mds watch`, `check`, `lint` or `fmt`: they keep the network off, and clap refuses `--allow-net` and `--allow-methods` there as a usage error (exit 2).
- **KB-AP-6** Never add or remove a `reason` site in `build/net.rs` without its `PATH_FREE_ERRORS` count in `tests/print_discipline.rs`: the count is exact and the test fails.
- **KB-AP-7** A test listener for a request with a body must read the body (`common::read_request`); if not, its close resets the connection before the client reads the answer.
- **KB-INV-2** `mds.json` `network` can only narrow the flag grant: it never opens the network and never changes the method grant, the separate grant or `--strict-origins`.
- **KB-INV-3** Only `mds build --cache` uses the disk cache for responses. `mds cache clear` has its own `--cache-dir`; `watch`, `check`, `lint` and `fmt` take no cache flags.
- **KB-INV-4** Route cache file access through `write.rs` with the checked folder anchor. Keep entry replacement and key creation in their separate private write tiers.
- **KB-INV-5** Every build mode passes its compile result to `NetRun::finish_cache_compile`: held cache entries are stored only on success, never after an error or panic. A new build path must call it too.
- **KB-INV-6** `is_temporary_name` and the Windows `create_temporary_file` constructor in `write.rs` define the temporary name together. `mds cache clear` removes a regular file with that exact name only. Change both together.
- **KB-INV-7** `ReadLog::digests` keys are canonical paths (verbatim prefix on Windows): compare them only with the canonical manifest base, through `relativize`. `ReadLog::sizes` keeps display form and never serves a manifest comparison.
- **KB-AP-8** Never insert a directory record before its limit checks: `DirectoryRecord::artifacts` checks counts, key bytes, template bytes and the running `encoded_size_floor` first, so a refused record leaves the state unchanged.
- **KB-INV-8** Every manifest limit refusal is `MdsError::ResourceLimit`, exit 3. A size-floor refusal ends the run (`WriteOutcome::Stop`) and keeps the prior manifest.
- **KB-INV-9** A config-selected manifest path ends in `.json` (any case), has no `.git` component, and replaces an existing file only if it is a prior MDS manifest, proven in the anchored write (`write_proven_output`). A `--manifest <path>` value takes any name.
- **KB-INV-10** Manifest config resolution fails closed: if `manifest_config_path` or a `file_identity` call cannot resolve a path, the build refuses. Never skip a conflict check on a resolution error.
- **KB-INV-11** A response that follows a redirect from a request holding a secret keeps its body and header hashes as `unrecorded`, for the whole chain and for every answer of that method in the compile.
- **KB-INV-12** The vars-file hash is recorded only if every key of the vars file is named in `record_values`. One unnamed key makes it `unrecorded`; a `--set` variable that is not a file key does not.

## Overview

The `mds` binary has seven top-level subcommands: `build`, `cache`, `check`, `fmt`, `lint`, `watch` and `init`. The CLI resolves inputs, routes outputs, loads config and delegates compilation to `mds-core`. The result kind sets the output extension: `.md` for Markdown and `.json` for messages. There is no `--format` flag. Only `mds build --allow-net` can send requests. Only `mds build --cache` can reuse or store responses. Only `mds build` can write a manifest (`--manifest` or `build.manifest`).

The CLI supports both single-file and directory modes for `build`, `check`, `fmt`, `lint`, and `watch`. Directory mode recursively compiles/processes all non-partial `.mds` files under a root, mirrors the subtree into an optional `--out-dir`, and (for `build`/`check`) continues on error with a final summary.

Two cross-cutting refusal systems now live at the front of every code path, both keyed on comparing **canonical forms**, never raw text (#408-style comparisons):
- **#413** — one shared directory-argument resolver (`input::resolve_directory_argument`) used by all five directory-mode subcommands, replacing five ad hoc per-subcommand checks.
- **#425** — one shared entry-overwrite refusal (`build::admit_output` / `refuse_output_over_entry` / `file_identity`) used by every route that could write a compiled entry's output over the entry file itself, in both `build` and `watch`.

## Core Responsibilities

- Subcommand dispatch: `main.rs` parses args (clap) and calls `run_build` (build.rs), `run_check` (defined in `main.rs`, not build.rs), `run_watch` (watch.rs); `run_init` (main.rs) handles `mds init`
- `input.rs`: the one directory-argument resolver shared by `build`/`check`/`fmt`/`lint`/`watch` (#413)
- `build.rs`: build dispatch, the directory compile loop, and shared helpers (`compile_to_content`, `ensure_existing_mds_file`). The `build/` children handle each input mode, config, variables, output paths and source maps.
- `output.rs`: directory-mode shared machinery (`OutputBase`, `output_path_for`, `collect_mds_files`, `is_partial`, `probe_and_remove_stale`, `canonicalize_out_dir`), forbidden-path-character refusals, atomic writes, display/escape helpers
- `watch.rs`: file/directory watch loop; `WatchedPath`/`Watched` own the typed-vs-canonical duality for every watched path; `compile_and_write`/`CompileWriteOutcome` own the single-file startup route
- Does NOT: implement compiler logic, manage modules, or handle imports

## Standard Structure

### input.rs — `resolve_directory_argument` (#413)

The one directory-argument check `build`, `check`, `fmt`, `lint`, and `watch` (directory mode) all make, replacing what used to be four separate `symlink_metadata` checks (which a trailing `link/` walks straight past) plus `watch`'s own `NativeFs::check_symlink` call (which cannot take a path with no final name, so `mds watch .` used to fail with `file not found: .`).

```rust
// In input.rs
pub(crate) fn resolve_directory_argument(typed: &Path) -> Result<PathBuf, MdsError> {
    let canonical = mds::NativeFs::check_directory(typed).map_err(|e| match e {
        MdsError::ImportError { .. } => refusal(typed, "must not be a symlink"),
        other => other,
    })?;
    if is_filesystem_root(&canonical) {
        return Err(refusal(typed, "must not be the filesystem root"));
    }
    Ok(canonical)
}
```

Behavior, all `mds::io`, exit 2, naming the directory **as typed**, escaped:
- `mds::NativeFs::check_directory` takes `typed` with or without a final path component (`src`, `src/`, `.`, `..`, `link/.`, `sub/..`) and returns the canonical form. It refuses a forbidden path character (#265) as typed or in the canonical form with one shared message.
- A symlinked **final component** is refused as `directory argument must not be a symlink: "<typed>"`. `link/..` names no link (it is the directory above the link's target on Unix), so it is **accepted**.
- The filesystem root, however spelled (`/`, `/..`, `.` in a cwd of `/`), is refused as `directory argument must not be the filesystem root: "<typed>"` — a root stays usable as a project root or cwd (#371); only *walking* one is refused.

`mds watch .` (and `./`, `..`, `sub/..`) now works — this was a `main`-only bug (not a #265 regression) fixed alongside #413; the old KB's "cannot start" gotcha no longer applies.

### build/admit.rs — the #425 entry-overwrite refusal

A `.md` entry that declares `type: mds` compiles to Markdown, and its **default output name is its own name** (stem + `.md`). Before #425, `mds build page.md` (or `-o`/`--out-dir`/`mds.json build.output_dir` naming the entry another way) silently replaced the source with its compiled form, and the next build then failed because the compiled text no longer declares `type: mds`.

```rust
// In build/admit.rs — the entry in the two forms admit_output takes, always
// (typed, canonical) order so the two cannot be passed swapped.
pub(crate) struct EntryPaths<'a> {
    pub(crate) typed: &'a Path,     // names the entry in every refusal
    pub(crate) canonical: &'a Path, // compared with the output, canonical-with-canonical
}

// Admit output_path as the destination of the compiled entry: refuse it when it
// IS the entry (refuse_output_over_entry), then warn on -o extension mismatch.
pub(crate) fn admit_output(
    output_path: Option<&Path>,
    entry: EntryPaths<'_>,
    output_arg: &Option<String>,
    kind: OutputKind,
    quiet: bool,
) -> Result<(), MdsError> {
    refuse_output_over_entry(output_path, entry)?;
    warn_output_extension_mismatch(output_arg, kind, quiet);
    Ok(())
}
```

`refuse_output_over_entry` compares `output` and `entry.canonical` through `file_identity`, **canonical with canonical, never text** — so `-o newdir/../page.md` (a directory that does not exist yet, walked back out of with `..`), a case variant on a case-insensitive volume, or a symlinked directory leading back to the entry are all caught. `file_identity(path)`:

1. Resolves `path`'s directory the way `write_output`'s `create_dir_all` will leave it — `resolve_dir_as_created`, which canonicalizes an existing directory (following symlinks) and, for a directory that does not exist yet, walks it component-by-component the way the write would create it (a `..` after a not-yet-created component pops back to its already-resolved parent, never above the root).
2. Looks the file's **name** up in that resolved directory — so on a case-insensitive volume, `PAGE.md` and `page.md` canonicalize to the same file (the "case-variant lookup" the C18 note refers to), whatever directory-form reached it (`newdir/../PAGE.md` included).
3. A symlinked or not-yet-existing name is kept as-is (the symlink itself is the directory entry a write would replace, not its target).

Every route to a compiled entry's output goes through `admit_output`: `mds build` file mode (`EntryPaths { typed: &input, canonical: &input }` — build only ever holds the typed path, and `file_identity` canonicalizes it itself), and every `mds watch` file-mode route (startup compile, the startup Markdown fallback after a failed compile, and every rebuild). **Directory mode is unaffected** — it only compiles `.mds` files, whose outputs are `.md`/`.json`, never the same name as the source.

### watch.rs — `WatchedPath`/`Watched` (typed-vs-canonical duality, #417/#413)

Replaces the older `WatchRoot`/`WatchEntry`/`compile_entry` split with one type used for the file-mode entry, the directory-mode root, and every source below that root:

```rust
enum Watched { Entry, Root, Source }   // decides how a refusal names the path

struct WatchedPath {
    typed: PathBuf,     // as the user reaches it; every compile and mds.json lookup uses this
    canonical: PathBuf, // what notify reports events under; every identity check uses this
    what: Watched,
}
```

- `ensure_unmoved()` resolves `typed` before each compile. Entries and sources compare canonical parents; the root compares the full canonical directory.
- Every lookup error refuses the compile, including NotFound. Entry and source errors pass through from `NativeFs::check_symlink`.
- A missing root returns FileNotFound with the escaped typed root. Other root lookup errors return `mds::io` with that root and escaped cause.
- A successful lookup with a different root or parent returns `watched {entry|directory|file} now resolves to a different {file|directory}: "<typed>"; restart mds watch to follow it`.
- A case-only file-name change within the same canonical parent is not a move. A save by rename can supply another file identity.
- File mode's `event_is_relevant` also matches an event after a case-only rename (#481). After the canonical lookup, it takes the watched paths in the event's canonical parent and compares `w.canonicalize()` with the event's canonical path, canonical with canonical. It never folds case or compares text. It is a trigger only: `WatchedPath.canonical`, `foi`, the graph keys and the baselines keep the startup spelling. A case-only rename of the parent directory is still refused as a move.
- `compile()` calls `ensure_unmoved()`, then forwards both path forms to `compile_caught`. Errors name the typed path.
- `compile_caught` creates a fresh `NativeFs` with `EntryPin::parent_dir(effective_parent(canonical))`. It calls `build::compile_native_to_content` inside one compile catch.
- `walked(src)` derives the typed source path below the root. An out-of-root dependency keeps its canonical path.
- `compile_source(src, ...)` checks the root, then calls the source's `compile()` for an in-root path.
- An out-of-root dependency calls `compile_caught(src, src, ...)` and receives the same parent pin.
- A directory-mode refusal records that source as errored. The session stays active and retries on a later change.
- The pin compares a parent path, not a file identity. Same-parent replacements remain possible; imported modules keep their path-based lookup limits.

### watch.rs — `compile_and_write`/`CompileWriteOutcome`

```rust
enum CompileWriteOutcome {
    Written(WrittenEntry),      // (Option<PathBuf>, deps, content) — routed and written
    Failed(miette::Report),     // compile or write failure; mds watch reports and keeps watching
}

fn compile_and_write(
    entry: &WatchedPath, output: &Option<String>, out_dir: &Option<PathBuf>,
    config: &Option<(MdsConfig, PathBuf)>, runtime_vars: Option<HashMap<String, mds::Value>>,
    quiet: bool,
) -> Result<CompileWriteOutcome>
```

Compile-then-route: compile first (kind is unknown until then), derive the output path from `kind`, call `admit_output` (the #425 refusal), then write. The **function's own `Err`** (not `CompileWriteOutcome::Failed`) is an output route no rebuild can use — a route that fails to resolve (`mds.json build.output_dir` with `..`) or an output that is the entry itself — and it is fatal at startup (exit 2, nothing written, no stdout fallback). A *compile* or *write* failure is `Failed`, reported and non-fatal: `mds watch` keeps watching through it.

`FileCompileCtx.output_path` is resolved **once at startup** and reused by every rebuild (`None` means stdout, `-o -`, the only way a rebuild writes to stdout). There is no more per-rebuild re-derivation (`FileCompileCtx::rebuild_output_path` — which used to `.unwrap_or(None)` a route failure into a silent stdout fallback — is gone): `rebuild_file` calls `admit_output` again on every rebuild (the entry-overwrite check must be re-run since a route resolved once could later point at the entry after a failed startup compile left the Markdown default in place), but a **route** failure can no longer happen post-startup because the route itself never changes after startup.

### watch.rs — `WorkingDir` (recreated-cwd restore)

```rust
struct WorkingDir { canonical: Option<PathBuf> }
impl WorkingDir {
    fn record() -> Self { /* snapshot cwd at startup */ }
    fn restore_if_recreated(&self) { /* called FIRST by every rebuild */ }
}
```

If the startup working directory exists again at the same canonical path, `restore_if_recreated` calls `set_current_dir` before a rebuild uses relative paths. Source compiles then use `ensure_unmoved`, the entry parent pin and the opened-file comparison. These checks compare separate path lookups. Imported modules and the watch vars path can still read a same-named file from another directory.

### Directory-mode retarget and route refusals

- **Per-source retarget** (directory mode): `compile_source` → `ensure_unmoved` returning `Err` is caught by `compile_one_source`'s `Err` arm — `eprint_error` + `state.record_error(src)` — non-fatal, that one source is skipped until it changes again.
- **Startup output-route refusal, no stdout fallback**: `dir_watch_startup` calls `resolve_output_base(...)?` before the walk or the first compile — an unresolvable route (`mds.json build.output_dir` with `..`) ends `mds watch <dir>` at startup, exit 2, nothing compiled. Directory mode's output base is resolved once and never re-derived, so (unlike the pre-#425 file-mode bug) there was never a stdout-fallback path to close here.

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
- **The repeated-build mark.** `NetRun::from_flags(flags, config, repeated)` takes it. `build/directory.rs` passes `true`: one `NetRun` serves the whole run, so its one driver sends an unchanged effect request once per run. `build/single.rs` passes `false` for the stdin and file modes (KB-AP-4).
- **The method grant covers the entry module only.** An effect method in an imported module fails with `mds::network_denied`, also with `--allow-net-imports`.
- **Commands with no network.** `mds watch`, `check`, `lint` and `fmt` have no network flag. `mds watch` keeps the network off: a URL entry fails each compile with `mds::network_denied`, and the session continues (KB-AP-5).
- `build/net.rs` has no print sites. Build calls `NetRun::print_cache_notes` to send cache notices and warnings through `DiskCache::print_notes`.

### Disk response cache (`build/cache.rs`)

- `--cache` requires `--allow-net`. `--cache-dir <DIR>`, `--refresh` and `--offline` require `--cache` on `build`. The last two conflict. `mds.json` has no cache option. Only a positive TTL or `forever` permits a lookup or store.
- `NetRun::from_flags` opens one `DiskCache` before any compile and gives it to `NetRun::new`. The constructor attaches it to `Driver::with_store`. `cache::offline_refusal` supplies `Driver::with_offline` with `mds::io` (exit 2): `--offline: a request has no fresh cache entry, and the run sends nothing`. A read refusal gives a different error. Refresh treats entries from before this run as stale.
- `DiskCache` derives the per-user folder from an absolute environment path. It never uses the working folder as a fallback. `--cache-dir` changes the entry folder only. The shared directory resolver checks its parent. The key stays in the per-user folder. Invalid setup fails before a connection.
- `private_folder` checks the folder; `read_capped` reads the key and entries. `create_new_private` syncs the new key and never replaces it; `write_private` uses the rename-only tier for entries. On Unix, private writes request mode `0600`, also on the in-place path. Cache folders and the key must belong to the effective user and permit no group or other access. Windows uses path operations and inherited ACLs.
- Entry names use the keyed digest of the request ID. A hit requires a valid MAC before decode, a matching ID and a fresh entry. `decode` checks the tag in constant time (`subtle` `ct_eq`) over the entry domain and the payload, with no full copy of the payload. A link or non-file gives a refusal, not a miss. The store measures usage on its first attempt to hold an entry. The scan skips a name whose metadata read gives `NotFound` (a concurrent clear). A list, folder or other metadata error stops stores for the run. Each compile can hold only the unused part of the run's `STORE_ENTRIES` and `STORE_BYTES` limits. File, stdin and directory builds all pass the compile result to `NetRun::finish_cache_compile`, which calls `DiskCache::finish_compile` outside the per-file panic boundary. It writes the held entries only for `Ok(Ok(_))`. It discards them after an error or panic (KB-INV-5). There is no eviction.
- `mds cache clear` never creates a folder or loads the key. A bounded walk calls `remove_proven` for each lowercase hex digest name or exact platform temporary name (`is_temporary_name` in `write.rs`; KB-INV-6). That check accepts only a regular file with the format tag and version. It needs no MAC. A link, an unrelated file or a partial-prefix name is kept. If the check detects a changed file, the command counts that file as kept and the walk continues. A folder change or a removal error still fails the command. The command reports counts and any walk limit on stderr unless quiet. A closed stream does not change the result.

### Build manifest (`build/manifest.rs`, `build/record.rs`)

`mds build --manifest <path>` or `build.manifest` in `mds.json` (`path`, `record_values`) writes a canonical JSON report of what each output was made from. Only `build` records; the manifest types are in `manifest.rs`, the capture in `record.rs`.

- **Target and base.** `ManifestTarget::for_single` and `for_directory` pick the target: a `--manifest` path wins; else the config path, written below the config directory (`WriteTarget::below`). A config path with stdout output is `invalid_options` (use `--manifest <path>`). The base is the config directory, else the directory root, the entry parent or the cwd, and `run.base` records which. Keys are paths relative to the canonical base, one portable grammar (`check_relative_key`). A path outside the base is counted in `inputs_outside_base`; an output or entry outside it is refused.
- **Config path rules (KB-INV-9).** `load_config` refuses a forbidden character, an absolute path and `..` in `build.manifest.path`, typed or resolved. `check_config_manifest_name` adds the `.json` and `.git` rules. An existing target passes `is_prior_manifest` (JSON object with the format version, `mds_version`, `run`, `variants.default`) within the file-size cap, read in the same directory that receives the write. A typed `--manifest` path uses `write_compiled`.
- **Conflict checks (KB-INV-10).** `check_distinct` compares `file_identity` values, never text. The manifest path must differ from every input, the config, the vars file, TLS root files, cache reads, each output and its `.map` sidecar, and the stale sibling. The vars file must not also be `mds.json` or a compile input. These run before the compile where the paths are known, and again on the files the compile read.
- **Capture.** `CompileCapture` holds a `ReadLog::with_digest` log, the stdin hash and the answers the fetch observer saw. `finish` turns `digests()` into input keys (KB-INV-7), refuses a file that changed between reads (digest `None`), and sorts the remote records. A directory run keeps one `DirectoryRecord`: it never holds output text, only digests, and refuses a file whose digest differs between two compiles.
- **Remote records (KB-INV-11).** The body hash and header hash are `unrecorded` when the request had a secret header or the response chain held a secret. Headers are recorded only for an answer whose request is an envelope input; the hash keeps the envelope headers by lower-case name, in received order for a repeated name, each framed by its length.
- **Variables (KB-INV-12).** A variable is recorded in clear only if its name is in `record_values` or it comes from a variant; else it is `unrecorded`. `build_runtime_vars_for_manifest` reads the vars file through one digest log and keeps its keys before `--set` overrides.
- **Limits (KB-AP-8, KB-INV-8).** `manifest::limits` holds the output, per-output input, per-output remote, key, template and size caps; the `record.rs` unit tests pin each one with an at-cap control. `output_size_floor` is a lower bound of the encoded bytes of one output, and `next_size_floor` adds it to the running floor and refuses above the file-size cap. `canonical_bytes` re-checks with a capped writer, so the exact bytes never exceed the cap. The manifest is written once at the end; any earlier failure keeps the prior file. Message: `Manifest written to <path>` on stderr unless quiet.

### Resource limits and bounded reads

- `MAX_FILE_SIZE` (10 MiB): enforced by `mds-core` for file inputs; enforced in `read_stdin`/`read_stdin_from` for stdin via `mds::read_at_most(reader, MAX_FILE_SIZE + 1, 0)` — reads at most one byte past the cap and never grows its buffer further (#428), so an oversized or still-growing stdin stream is never held in memory whole.
- `MAX_CONFIG_SIZE` (1 MiB): `load_config` opens `mds.json`, reads its `metadata().len()` up front, and if that already exceeds the cap refuses before reading any bytes; otherwise it reads via `mds::read_at_most(&mut file, MAX_CONFIG_SIZE + 1, size)` — same one-byte-over, no-regrow contract (#428).
- `has_sidecar_head`/`verify_then_delete_map` (stale **source-map** sidecar cleanup, not to be confused with `probe_and_remove_stale`'s wrong-extension-sibling cleanup): before deleting an old `.map` file, reads only its first N bytes (the exact length of `{"version":3,"file":<name>,`) via `mds::read_at_most(reader, len, len)` and compares — never opens or reads the whole file, and never opens a non-regular file at all (a FIFO with no writer would block).
- `MAX_TRAVERSAL_DEPTH`: `mds.json` upward walk cap (from `mds-core`)
- `MAX_DEPTH = 64`: local cap in `setup_walk` (`build/directory.rs`) for directory recursion

## Dependency Patterns

File-mode build uses `mds::compile_with_deps`; stdin uses `mds::compile_str_with_deps`. Directory build and watch use `build::compile_native_to_content`, which takes a caller-built `NativeFs` and calls `mds::compile_native_fs`.

### Walked entries and source readers

- `collect_mds_files_detailed` returns `WalkResult`: file paths, their no-follow metadata, and the default-exclusion count.
- `output::walked_pin(walk, file, typed_dir, canonical_dir)` derives the expected canonical key from the same walk. It adds the walked device and inode on Unix. It returns `Result`: a file outside the typed root, or without walk metadata, gives `mds::io` ("missing or invalid walk metadata"), never a panic. Build, check, fmt and lint each fail only that file (per-file failure path, `fail_count`/`FileTally::Error`); the compile-only catch boundaries are unchanged.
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

Exit codes:
- 0: success
- 1: compile/logic error, or `fail_count > 0` in directory mode (`output::exit(1)`). `eprint_file_failure` records the class of each failed file, so a file that fails with an exit-2 or exit-3 error lifts the run to that code (a directory build of effect methods with no separate grant ends `0 built, N failed`, exit 2)
- 2: a clap usage error (a flag with no `requires` partner, or a network flag on a command that has none); `MdsError::NetworkDenied`, `Network` and `InvalidOptions` (every `build/net.rs` refusal); I/O or filesystem error (`MdsError::Io`, `FileNotFound`, `NotMdsFile`) — including (#265) an `-o`/`--out-dir`/`mds.json build.output_dir`/`mds init <filename>` value carrying a forbidden path character (typed or resolved form), a `build.output_dir` with a `..` component, a directory argument that is a symlink or the filesystem root (#413), and the #425 entry-overwrite refusal
- 3: resource limit exceeded (`MdsError::ResourceLimit`), including every manifest count, key, template and size limit (KB-INV-8). A manifest path conflict, a config the manifest cannot resolve and a target that is not a prior manifest are exit 2 (`mds::io`).

`MdsError::NotMdsFile { path }` now holds the path **as the caller typed it**, escaped (#417) — it used to hold the resolved canonical path. `run_build_directory` calls `output::exit(1)` in `build.rs` when `fail_count > 0`.

## Anti-Patterns

- **Using `--format` flag** — deleted; does not exist in the CLI anymore. `intrinsic_output.rs` asserts this.
- **Calling `run_build_messages`/`run_build_markdown`/`read_build_input`/`reject_directory_input`** — all deleted.
- **Using 3-arg `output_path_for`** — the canonical signature is 4-arg with `ext: &str`. Never hardcode an extension.
- **Using `-o` with a directory input** — rejected; use `--out-dir`.
- **Re-implementing a per-subcommand symlink/root check on a directory argument** — always call `input::resolve_directory_argument` instead; a hand-rolled `symlink_metadata` check walks straight past a trailing `link/` and does not know the filesystem-root rule.
- **Text-comparing a typed path with a canonical one** — every identity check in this crate (`WatchedPath::ensure_unmoved`, `refuse_output_over_entry`/`file_identity`) canonicalizes both sides first (#408); a raw string/PartialEq comparison of `typed` against `canonical` is always wrong on a case-insensitive volume or through a symlink.
- **Adding a rebuild-side re-derivation of the output route** — `FileCompileCtx::rebuild_output_path` was deleted because its `.unwrap_or(None)` swallowed a route failure into a silent stdout fallback (#425); the route is resolved once at startup and reused.
- **KB-AP-3: a CLI copy of the method-grant text** — the core constant is public, and the CLI and the core wire parser both show `mds::METHOD_GRANT_GRAMMAR`. A local copy compiles and passes until `Method` gets a new name; then the CLI message names the wrong set. The `build::net` unit test `a_refused_method_item_names_the_flag_and_the_item` pins the full text.
- **KB-AP-4: a wrong repeated-build mark** — a new route that compiles more than one template in one run (a new directory-like mode) must pass `repeated = true` to `NetRun::from_flags`. With `false`, `--allow-methods` alone lets each template send its effect requests, and the user gave no separate grant. `a_directory_build_needs_the_separate_grant` (unit) and `a_directory_build_sends_an_unchanged_effect_request_once_with_the_separate_grant` (`cli_net.rs`) pin the directory route.
- **KB-AP-5: a network flag on a command that never sends** — `mds watch` rebuilds on each save, so an effect request would go again on each save. It has no network flag, and the parser refuses `--allow-net` and `--allow-methods` before any compile. Do not add one; keep the refusal a clap usage error, not a runtime check.

- **KB-AP-8: a record inserted before its checks** — a directory run can hold many outputs, and the manifest has fixed caps. If an insert came first, one oversized output would drop the whole run's report late, at encode time. `DirectoryRecord::artifacts` runs the count, byte and `next_size_floor` checks first, so a refused output changes nothing; the `directory_record_*` unit tests in `record.rs` assert the empty state after each refusal, and `directory_size_floor_accepts_the_limit_but_not_one_more_byte` pins the boundary.

## Gotchas

- KB-INV-7: on Windows a `ReadLog::digests` key carries the verbatim prefix and the manifest base is canonical too; a display-form path (`ReadLog::sizes`, `dependencies`) strips it and would make every input look outside the base. Watch uses `sizes`; the manifest uses `digests`.
- `probe_and_remove_stale` is fire-and-forget (soft-warn on failure, never propagates). A stale sibling is an annoyance, not a correctness bug.
- `canonicalize_out_dir` resolves relative paths against `current_dir` and then canonicalizes; must run BEFORE `resolve_output_base` so later `starts_with` checks are reliable.
- Watch mode derives the extension from `compiled.kind.extension()` after each compile. On deletion (kind unknown) it probes both `.md` and `.json`.
- The `CompileOutput` struct in `build.rs` (content + kind + deps) is a local CLI struct — not the same as `mds::CompiledOutput` (the Rust enum from mds-core).
- `mds.json build.output_dir` rejects `..` components (`mds::io`, exit 2) in both single-file and directory mode, checked in both `load_config` (forbidden characters) and `resolve_output_path_for_kind`/`resolve_output_base` (traversal).
- Forbidden path characters (#265) are refused UP FRONT: `-o`/`--output`/`--out-dir` via `build::reject_forbidden_output_flags`, `mds.json build.output_dir` inside `load_config`, `mds init <filename>` in `main.rs`, and a single-file directory-mode argument via `input::resolve_directory_argument` — all via `output::reject_forbidden_output_path`, a thin CLI wrapper over `mds::reject_forbidden_path` (the scan and message now live in mds-core, not duplicated in the CLI). `-o`/`--out-dir`/`build.output_dir` additionally each run `output::reject_forbidden_resolved_output_path`, which canonicalizes the deepest EXISTING ancestor of the value (`resolve_existing_prefix`) and scans the whole resolved form — a symlink, or a hostile-named working directory above a relative value, is refused before anything is created. The message always names the value **as typed**, never the absolute resolved path.
- `build::ensure_existing_mds_file` — the single-file argument check that runs the typed forbidden-character scan, then `try_exists()`, then the `.mds`-extension check — is called ONLY by `fmt.rs` and `lint.rs`. It does **not** serve `build`/`check`/`watch`'s single-file argument: those rely on `mds-core`'s own resolver checks inside `compile_with_deps`/`compile_str_with_deps` (which raise `FileNotFound`/`NotMdsFile` themselves), and on `input::resolve_directory_argument` in directory mode. (Superseding the old KB's claim that `ensure_existing_mds_file` served all four subcommands.)
- `mds check` never loads `mds.json` (a malformed or hostile config does not fail it). `fmt` loads it only in directory mode.
- `watch::canonicalize_vars_path` runs the typed forbidden-path-character check on `--vars` FIRST, before the `exists()` probe — refused whether or not the vars file exists, and before its directory is ever watched.
- `build::load_config` names `mds.json` in every error by the path `start` REACHES it by (`./mds.json`, `sub/../mds.json`, one `..` per upward step) — never the canonical absolute path — since the config loads before the input is validated and the canonical form could leak a forbidden character from a hostile-named ancestor directory.
- `build::read_stdin` returns only the source string (`Result<String>`), no longer `(String, PathBuf)` — callers pass `None` as the base directory (core anchors `None` at cwd); `lint`'s stdin path passes `Path::new(".")` explicitly instead. A refusal of the working directory shows `"."`, never the absolute cwd.
- Status-line and error-message paths go through `output::safe_path`/`safe_file_display`, which apply `mds::display_native_path` (strips a lossless Windows `\\?\` prefix, #409) then `mds::escape_path_for_message` (WIRE plus `\t`). `output::safe_inline` (general single-line-value escaper) stays WIRE-only, no TAB addition.
- Debounce is a quiet period, not a fixed window (#379, `watch.rs`): the first relevant content event opens a `--debounce` window and every further content event restarts it; bounded by `debounce_cap = max(10 × window, 1s)`, `--debounce` clamped to `MAX_DEBOUNCE_MS = 60_000`, plus `MAX_DEBOUNCE_MESSAGES = 10_000`.
- `write.rs` owns file writes, and `tests/write_funnel.rs` checks for raw write sites. Use the sync tier for source rewrites and the rename-only tier for reproducible outputs. Use the private tiers for cache files (mds-cli KB-INV-4).
- An empty directory, or one with only partial `.mds` files, fails for `build`, `check`, `fmt` and `lint` (#204, #387).
- KB-INV-1: rewrite writer contract (`write.rs` `read_stamped`/`replace_if_unchanged`): a rewrite lands in the directory the writer holds, whatever its path leads to by the replace. `tests/anchored_writes.rs` covers `fmt <dir>` and `lint --fix <dir>` with a folder swapped for a symlink between read and replace (debug-assertions pause hook, Unix only): the held file gets the rewrite, the victim keeps its bytes and entries, and a test-side edit must change the victim snapshot (control). The separate "swapped before its read" tests expect a refusal.
- `tests/panic_hook.rs` `build_entry_points_leave_debug_panics_off` scans the python, napi, wasm (`packages/mds-wasm/package.json`) and release-workflow build inputs, and asserts the wasm input is present so the gate cannot omit it.
- Walk-handshake waits in `tests/common/mod.rs` (`run_after_walk`) derive their poll bounds from `READY_TIMEOUT` (`WALK_POLL`, `WALK_MAX_POLLS`); `after_walk_wait_covers_the_readiness_timeout` pins that.
- KB-AP-6: `PATH_FREE_ERRORS` in `tests/print_discipline.rs` lists, per file and expression, the exact count of error values a message shows with no path helper, each with its reason text. The `net.rs` `reason` entry covers `PolicyError`, `NarrowError` and `mds_fetch::SetupError` text (the `--allow-methods` grant too). A new or removed site fails the test until its count and reason change with it. The counts are per file, so a site moved to another file needs its entry moved too.
- KB-AP-7: the shared listener helpers are in `tests/common/mod.rs`: `read_head` (head up to the blank line, capped), `read_request` (head plus the `Content-Length` body, capped) and `header_value` (case-insensitive header lookup). `cli_net.rs` and `cli_watch.rs` use them. A test that plants a body value takes it from `--set`, not from the source (a source snippet in a diagnostic can show source text), and checks its absence in stdout and stderr first, with fixed failure messages that print no captured text (`assert_no_body_marker`, `a_request_body_value_never_reaches_stderr_or_stdout`).
- A zero-connection count without a sleep loop: `connections_before_probe` (in `cli_watch.rs`, not in `common`) opens a probe connection (first byte `!`) and counts the connections the listener takes before it, in arrival order. Its self-test `connections_before_probe_counts_an_earlier_connection` shows that it counts an earlier closed connection, and `watch_never_sends_an_effect_request` has a control `mds build` that sends the same POST, so its zero count can fail.
- File-mode build holds the typed entry path; watch holds both typed and canonical forms in `WatchedPath`. `file_identity` canonicalizes the entry for output comparison. Directory sources use `.mds`; compiled outputs use `.md` or `.json`.

## Key Files

- `crates/mds-cli/src/main.rs` — clap argument parsing; `run_check`/`run_check_directory`/`run_init` defined here; dispatches to `build::run_build` and `watch::run_watch`; `mod input`, `mod output`
- `crates/mds-cli/src/input.rs` — `resolve_directory_argument` (#413), the one directory-argument resolver for `build`/`check`/`fmt`/`lint`/`watch`
- `crates/mds-cli/src/build.rs` — `run_build`, `run_build_directory`, `compile_to_content`, `ensure_existing_mds_file` (fmt/lint only), `CompileOutput`
- `crates/mds-cli/src/build/admit.rs` — `EntryPaths`, `file_identity`, `resolve_dir_as_created`, `refuse_output_over_entry`, `admit_output` (#425)
- `crates/mds-cli/src/build/config.rs` — `load_config` and config types
- `crates/mds-cli/src/build/directory.rs` — directory build setup and per-file output; makes the one `NetRun` of the run with the repeated-build mark
- `crates/mds-cli/src/build/net.rs` — `NetFlags`, `NetRun::from_flags`, `effective_policy`, `parse_methods`, `compile_native`/`compile_source_text`
- `crates/mds-cli/src/build/cache.rs` — `DiskCache`, entry format, key setup, `offline_refusal` and `run_clear`
- `crates/mds-cli/src/build/manifest.rs` — `ManifestTarget`, manifest types, `check_config_manifest_name`, `is_prior_manifest`, `check_distinct`, limits, `canonical_bytes`, `relativize`
- `crates/mds-cli/src/build/record.rs` — `CompileCapture`, the fetch `observer`, `DirectoryRecord`, `variables`
- `crates/mds-cli/tests/cli_manifest.rs` — manifest integration tests: routes, limits, redirects, config path rules
- `crates/mds-cli/src/write.rs` — private file access and `remove_proven`
- `crates/mds-cli/src/build/entry.rs` — `resolve_input` and `auto_detect_mds_file`
- `crates/mds-cli/src/build/flags.rs` — shared flag and warning logic
- `crates/mds-cli/src/build/out_paths.rs` — `OutputKind` and single-file output-path helpers
- `crates/mds-cli/src/build/single.rs` — file and stdin build modes
- `crates/mds-cli/src/build/source_map.rs` — source map labels, sidecar output, stdout output, `has_sidecar_head` and `verify_then_delete_map`
- `crates/mds-cli/src/build/stdio.rs` — bounded `read_stdin` and `read_stdin_from`, and `write_output`
- `crates/mds-cli/src/build/vars.rs` — runtime variables and duplicate-key warnings
- `crates/mds-cli/src/output.rs` — `OutputBase`, `resolve_output_base`, `output_path_for`, `collect_mds_files`, `is_partial`, `probe_and_remove_stale`, `canonicalize_out_dir`, `output_base_no_ext`, `reject_forbidden_output_path`/`reject_forbidden_resolved_output_path` (thin wrappers over `mds::reject_forbidden_path`), `resolve_existing_prefix`, `safe_path`/`safe_file_display`/`safe_inline`, `atomic_write_file`, `WalkResult`, `walked_pin`
- `crates/mds-cli/src/lint.rs` — `read_source_file`, `read_canonical_source`, pinned report and fix/preview paths
- `crates/mds-cli/src/watch.rs` — `WatchedPath`/`Watched` (typed-vs-canonical duality), `WorkingDir`, `compile_and_write`/`CompileWriteOutcome`, `FileCompileCtx`, `DirWatchState` (`forget`/`forget_graph`), `compile_one_source`, `dir_watch_startup`, `rebuild_dir_batch`/`process_dir_batch_incremental`
- `crates/mds-cli/tests/forbidden_paths.rs` — #265 walker matrix (build/check/fmt/lint/watch), single-file-argument refusals, output-location (typed and resolved) and `mds init` refusals
- `crates/mds-cli/tests/dir_build.rs` — directory-mode integration tests
- `crates/mds-cli/tests/cli_watch.rs` — watch integration tests, including the #425 startup-route-refusal tests (`watch_refuses_at_startup_an_output_route_that_fails`, `watch_startup_route_refusal_controls`) and `watch_never_sends_an_effect_request`
- `crates/mds-cli/tests/cli_net.rs` — `mds build` network tests: effect methods, the method grant refusals, strict origins, the directory build, the commands that never send
- `crates/mds-cli/tests/common/mod.rs` — shared test helpers, including the listener readers `read_head`, `read_request`, `header_value`
- `crates/mds-cli/tests/print_discipline.rs` — the lexical print-discipline gate and its exact `PATH_FREE_ERRORS` counts
- `crates/mds-cli/tests/intrinsic_output.rs` — tests asserting `--format` is rejected

## Related

- Feature: mds-compiler — provides `mds::CompileResult`, `mds::CompiledOutput`, `mds::compile_with_deps`, `mds::NativeFs::check_directory`, `mds::reject_forbidden_path`, `mds::read_at_most`, and the network policy (`NetworkPolicy`, `Method`, `METHOD_GRANT_GRAMMAR`, the repeated-build mark) that `build/net.rs` builds
- [Compiler knowledge base](../mds-compiler/KNOWLEDGE.md) — request cache rules, sender checks and the `Driver` store hook
- `crates/mds-core/src/fs.rs` — `ReadLog` (`with_digest`, `digests`, `sizes`), which the manifest capture reads; `spec.md` §7.12 defines the manifest format
- Feature: mds-napi — parallel consumer of `CompileResult`; uses the same `kind` discriminant
- Feature: bundler-plugins — parallel consumer of the kind-based branch for bundler emitted modules
