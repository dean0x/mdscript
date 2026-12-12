//! Build subcommand implementation and shared compilation helpers.
//!
//! This module re-exports the helpers other CLI modules use.
//! Build children use `super::child::item` to refer to items in sibling modules.
mod admit;
mod cache;
mod config;
mod directory;
mod entry;
mod flags;
mod lock;
mod manifest;
mod net;
mod out_paths;
pub(crate) mod readset;
pub(crate) mod record;
mod single;
mod source_map;
mod stdio;
mod tokens;
mod vars;

use std::collections::HashMap;
use std::ffi::OsString;
use std::num::NonZeroU64;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mds::{CompiledOutput, MdsError};
use miette::Result;

pub(crate) use admit::{admit_output, resolve_dir_as_created, EntryPaths};
#[cfg(test)]
pub(crate) use config::BuildConfig;
#[cfg(test)]
pub(crate) use config::MdsConfig;
pub(crate) use config::{
    compile_inputs, load_config, parse_config, run_reads, source_inputs, ProjectConfig,
};
pub(crate) use entry::{auto_detect_mds_file, resolve_input};
pub(crate) use manifest::check_relative_key;
pub(crate) use net::{NetFlags, NetRun};
pub(crate) use out_paths::{
    reject_forbidden_output_flags, resolve_output_path_for_kind, OutputKind,
};
#[cfg(test)]
pub(crate) use source_map::map_path_for;
pub(crate) use stdio::{read_stdin, write_output};
pub(crate) use tokens::warn_over_budget;
pub(crate) use vars::{
    build_runtime_vars, build_runtime_vars_for_variants, build_runtime_vars_logged,
    emit_duplicate_var_warnings, emit_duplicate_vars_file_warnings, parse_key_value,
    vars_file_error, RuntimeVarArgs, RuntimeVars,
};

/// The current build does not match the lock manifest.
#[derive(Debug)]
pub(crate) struct LockMismatch;

impl std::fmt::Display for LockMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("build does not match the lock manifest")
    }
}

impl std::error::Error for LockMismatch {}

impl miette::Diagnostic for LockMismatch {
    fn code(&self) -> Option<Box<dyn std::fmt::Display + '_>> {
        Some(Box::new("mds::lock_mismatch"))
    }
}

/// The compiled output exceeds its token budget.
#[derive(Debug)]
struct TokenBudget {
    label: String,
    estimate: u64,
    budget: NonZeroU64,
}

impl std::fmt::Display for TokenBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: token estimate of {} exceeds the budget of {}",
            self.label, self.estimate, self.budget
        )
    }
}

impl std::error::Error for TokenBudget {}

impl miette::Diagnostic for TokenBudget {
    fn code(&self) -> Option<Box<dyn std::fmt::Display + '_>> {
        Some(Box::new("mds::token_budget"))
    }
}

/// Map an error to a categorized exit code.
///
/// Exit codes:
/// - 0: success (never returned here — handled by happy path)
/// - 1: logical or syntax error (invalid data, undefined variable, arity mismatch, recursion)
/// - 2: I/O error, file-system error, denied network access or a network failure
/// - 3: resource limit exceeded (output too large, too many iterations)
/// - 4: lock mismatch
/// - 5: token budget breach
/// - 101: internal compiler error
///
/// Reports without a recognized diagnostic, such as `miette::miette!()` messages, exit 1.
pub(crate) fn exit_code(err: &miette::Error) -> i32 {
    if err.downcast_ref::<LockMismatch>().is_some() {
        return crate::output::DIFFERENCE_EXIT;
    }
    if err.downcast_ref::<TokenBudget>().is_some() {
        return crate::output::TOKEN_BUDGET_EXIT;
    }

    // AD-211-5: `StdinRelabeledError` is a render-only wrapper around an `MdsError`.
    // It must be unwrapped here or wrapping an error to fix its DISPLAY label would
    // silently change its EXIT CODE (a wrapped FileNotFound would fall through to 1
    // instead of 2). The label swap is not allowed to have behavioural side effects.
    let mds_err = err.downcast_ref::<MdsError>().or_else(|| {
        err.downcast_ref::<crate::output::StdinRelabeledError>()
            .map(crate::output::StdinRelabeledError::inner)
    });
    if let Some(mds_err) = mds_err {
        match mds_err {
            MdsError::Io { .. }
            | MdsError::FileNotFound { .. }
            | MdsError::NotMdsFile { .. }
            | MdsError::NetworkDenied { .. }
            | MdsError::Network { .. }
            | MdsError::InvalidOptions { .. } => 2,
            MdsError::ResourceLimit { .. } => 3,
            MdsError::Internal => crate::output::PANIC_EXIT,
            // R4: --set/--set-string collision is a usage error over runtime
            // VARIABLES — the logical/content error class (exit 1).  Explicit
            // arm so the classification is a decision, not an accident of the
            // fall-through below.
            MdsError::VarConflict { .. } | MdsError::Data { .. } => 1,
            _ => 1,
        }
    } else {
        1
    }
}

pub(crate) fn run_cache_clear(directory: Option<&Path>, quiet: bool) -> Result<()> {
    Ok(cache::run_clear(directory, quiet)?)
}

// ── Input-validation helpers ──────────────────────────────────────────────────

/// Validate `path` for single-file fmt/lint: a forbidden path character is
/// refused first (→ `mds::io`, exit 2, #265), then existence is checked (→
/// `mds::file_not_found`, exit 2) and then the `.mds` extension (→
/// `mds::not_mds`, exit 2).
///
/// Every error names the path as the user typed it, escaped with
/// [`mds::escape_path_for_message`] (#417). The refusal comes first and is worded
/// like `NativeFs::check_symlink`'s, so a hostile file argument reports the same
/// error whether or not the file exists.
///
/// Existence-before-extension ordering is required so that a user pointing at a
/// non-existent path without `.mds` receives a "file not found" error rather than
/// the confusing "not an MDS file" error (C4/F6).
pub(crate) fn ensure_existing_mds_file(path: &Path) -> Result<(), MdsError> {
    crate::output::reject_forbidden_output_path("path", path.as_os_str())?;
    let lossy = path.to_string_lossy();
    let shown = mds::escape_path_for_message(&lossy);
    let exists = path.try_exists().map_err(|e| MdsError::Io {
        message: format!(
            "cannot check {shown}: {}",
            crate::output::safe_inline(crate::output::io_cause(&e))
        ),
    })?;
    if !exists {
        return Err(MdsError::FileNotFound {
            path: shown.into_owned(),
            span: None,
            src: None,
        });
    }
    if path.extension().and_then(|e| e.to_str()) != Some("mds") {
        return Err(MdsError::not_mds_file(shown.into_owned()));
    }
    Ok(())
}

// ── Shared compile-and-write helper (used by build and watch) ─────────────────

/// The compiled output content and its transitive dependency list.
///
/// Returned by [`compile_to_content`] so the watch loop can compare content before
/// deciding whether to write (content-based dedup — see watch.rs).
pub(crate) struct CompileOutput {
    /// The compiled string ready to write (markdown or pretty JSON depending on kind).
    pub(crate) content: String,
    /// The output kind (derived intrinsically from the compiled output).
    pub(crate) kind: OutputKind,
    /// Transitive dependency paths (empty when no `@import`s), as the compiler reports
    /// them (`CompileResult.dependencies`). `mds watch` alone reads them, and keys them by
    /// path itself (#390, #409).
    pub(crate) dependencies: Vec<String>,
    /// Source map if `opts.source_map` was `true` and the compilation produced one.
    pub(crate) source_map: Option<mds::SourceMap>,
    remote_inputs: Vec<mds::RemoteInput>,
    pub(crate) pages: Vec<mds::PageRecord>,
    pub(crate) watch_paths: Vec<String>,
    pub(crate) dependency_dirs: Vec<mds::DependencyDir>,
}

/// Serialize `CompiledOutput` to the CLI wire format.
///
/// - Markdown: the rendered string as-is (moved, no copy).
/// - Messages: pretty-printed JSON array of `{role,content}` with a trailing newline (AC-FUNC-09).
///
/// Takes ownership so the markdown arm avoids an up-to-10 MiB clone (issue 2).
fn serialize_output(output: CompiledOutput) -> Result<String> {
    match output {
        CompiledOutput::Markdown(s) => Ok(s),
        CompiledOutput::Messages(msgs) => messages_json(&msgs).map_err(|e| {
            miette::miette!(
                "failed to serialize messages to JSON: {}",
                crate::output::safe_inline(&e)
            )
        }),
        // `CompiledOutput` is `#[non_exhaustive]`; update this match when new variants land.
        _ => unreachable!("unknown CompiledOutput variant"),
    }
}

/// `messages` as a messages output is written: `serde_json`'s pretty form and a newline.
/// A directory build writes a stale `.json` back through it to show that mds wrote the
/// file before it removes it (#160).
pub(crate) fn messages_json(messages: &[impl serde::Serialize]) -> serde_json::Result<String> {
    let mut json = serde_json::to_string_pretty(messages)?;
    json.push('\n');
    Ok(json)
}

/// Compile `input` and return the content + kind + deps WITHOUT writing any output.
///
/// The output kind (Markdown vs Messages) is determined intrinsically from the compiled
/// result — the caller does not specify it. This is the pure "compile" step used by the
/// watch loop for content-based dedup.
///
/// `mds build` calls this for a file argument. With `net`, step compiles send the
/// requests of the URL entries; with `None`, the network stays off.
///
/// # PF-004 compliance
/// All file reads go through the resolver of `mds::compile_native_fs`,
/// `mds::compile_step_native_fs` or the string compiles, which enforces MAX_FILE_SIZE.
/// Stdin input is read through `read_stdin` which enforces the same cap.
/// There is no bare `std::fs::read_to_string`.
pub(crate) fn compile_to_content(
    input: &Path,
    runtime_vars: Option<HashMap<String, mds::Value>>,
    quiet: bool,
    opts: mds::CompileOptions,
    net: Option<&NetRun>,
    mut capture: Option<&mut record::CompileCapture>,
) -> Result<CompileOutput> {
    let log = capture.as_ref().map(|capture| capture.log.clone());
    let fs = || match &log {
        Some(log) => mds::NativeFs::new().with_read_log(log.clone()),
        None => mds::NativeFs::new(),
    };
    if input == Path::new("-") {
        let source = read_stdin()?;
        if let Some(capture) = capture.as_deref_mut() {
            capture.stdin = Some(manifest::Sha256(manifest::hash_bytes(source.as_bytes())));
        }
        let result = net::compile_source_text(
            fs,
            &source,
            runtime_vars,
            opts,
            net,
            record::observer(capture),
        )
        .map_err(|e| crate::output::relabel_stdin_error(&e, &source))?;
        return compiled_content(result, quiet);
    }
    compile_pinned_to_content(|| Ok(fs()), input, runtime_vars, quiet, opts, net, capture)
}

/// Compile a native entry with the filesystem and entry pin that `fs` gives each
/// compile. With `net`, step compiles send the requests of the URL entries.
pub(crate) fn compile_pinned_to_content(
    fs: impl Fn() -> Result<mds::NativeFs, MdsError>,
    input: &Path,
    runtime_vars: Option<HashMap<String, mds::Value>>,
    quiet: bool,
    opts: mds::CompileOptions,
    net: Option<&NetRun>,
    capture: Option<&mut record::CompileCapture>,
) -> Result<CompileOutput> {
    let result = net::compile_native(
        fs,
        input,
        runtime_vars,
        opts,
        net,
        record::observer(capture),
    )
    .map_err(miette::Error::from)?;
    compiled_content(result, quiet)
}

/// Compile a native entry through the caller's filesystem and entry pin, with the
/// network off: `mds watch` compiles its entry and every source through it once it has
/// checked that the path it compiles still leads to the file it watches. A URL entry
/// with no runtime value fails with `mds::network_denied`.
///
/// The watch paths never emit maps, so they pass `mds::CompileOptions::default()`.
pub(crate) fn compile_native_to_content(
    fs: mds::NativeFs,
    input: &Path,
    runtime_vars: Option<HashMap<String, mds::Value>>,
    quiet: bool,
    opts: mds::CompileOptions,
) -> Result<CompileOutput> {
    let result =
        mds::compile_native_fs(fs, input, runtime_vars, opts).map_err(miette::Error::from)?;
    compiled_content(result, quiet)
}

/// Compile a revision entry without access to the working tree.
pub(crate) fn compile_virtual_to_content(
    files: crate::git::RevisionFiles,
    key: &str,
    runtime_vars: Option<HashMap<String, mds::Value>>,
    quiet: bool,
    net: Option<&NetRun>,
) -> Result<CompileOutput> {
    compiled_content(net::compile_virtual(files, key, runtime_vars, net)?, quiet)
}

/// Emit compile warnings and convert a core result to the CLI output format.
fn compiled_content(result: mds::CompileResult, quiet: bool) -> Result<CompileOutput> {
    if !quiet {
        for w in &result.warnings {
            crate::output::eprint_warning(w);
        }
    }

    let kind = OutputKind::from(&result.output);
    let source_map = result.source_map;
    // Move result.output into serialize_output so the Markdown arm avoids a clone
    // (the kind was already derived from the borrow above — issue 2).
    let content = serialize_output(result.output)?;
    Ok(CompileOutput {
        content,
        kind,
        dependencies: result.dependencies,
        source_map,
        remote_inputs: result.remote_inputs,
        pages: result.pages,
        watch_paths: result.watch_paths,
        dependency_dirs: result.dependency_dirs,
    })
}

// ── Build args struct ─────────────────────────────────────────────────────────

pub(crate) struct BuildArgs {
    pub(crate) input: Option<PathBuf>,
    /// `-o/--output` as given; [`reject_forbidden_output_flags`] turns it into text.
    pub(crate) output: Option<OsString>,
    pub(crate) out_dir: Option<PathBuf>,
    pub(crate) manifest: Option<PathBuf>,
    pub(crate) locked: bool,
    pub(crate) tokens: bool,
    pub(crate) variant_names: Vec<String>,
    pub(crate) all_variants: bool,
    pub(crate) vars: Option<PathBuf>,
    pub(crate) set_vars: Vec<(String, String)>,
    pub(crate) set_string_vars: Vec<(String, String)>,
    pub(crate) quiet: bool,
    /// `--source-map` CLI flag (requires `mds build`).
    pub(crate) source_map: bool,
    /// `--no-source-map` CLI flag (overrides `build.source_map` from mds.json).
    pub(crate) no_source_map: bool,
    /// `--inline` CLI flag: embed map as data URI comment in the output file.
    pub(crate) inline: bool,
    /// `--embed-sources` CLI flag: include source text in sourcesContent[].
    pub(crate) embed_sources: bool,
    /// `--allow-net`, `--allow-net-imports`, `--secret`, `--tls-root`, `--allow-methods`,
    /// `--allow-repeated-methods` and `--strict-origins`.
    pub(crate) net: NetFlags,
}

pub(crate) fn run_build(args: BuildArgs) -> Result<()> {
    let BuildArgs {
        input,
        output,
        out_dir,
        manifest,
        locked,
        tokens,
        variant_names,
        all_variants,
        vars,
        set_vars,
        set_string_vars,
        quiet,
        source_map: flag_source_map,
        no_source_map,
        inline,
        embed_sources: flag_embed_sources,
        net,
    } = args;
    if locked && net.cache && !net.offline {
        return Err(MdsError::invalid_options("--locked with --cache requires --offline").into());
    }
    // #265, #390: refuse a hostile output location before anything is read or compiled.
    let output =
        reject_forbidden_output_flags(output.as_deref(), out_dir.as_deref(), manifest.as_deref())?;
    let vars = RuntimeVarArgs {
        vars,
        set_vars,
        set_string_vars,
    };

    // Resolve the input: explicit path, or auto-detect from cwd.
    // When auto-detected, print a "Building {path}" banner so users know which file was selected.
    let (input, auto_detected) = resolve_input(input, "build")?;
    if auto_detected && !quiet {
        crate::output::ewriteln!("Building {}", crate::output::safe_path(&input));
    }

    let variants = if all_variants {
        Some(VariantSelection::All)
    } else if variant_names.is_empty() {
        None
    } else {
        Some(VariantSelection::Named(variant_names))
    };
    if variants.is_some() && input == Path::new("-") {
        return Err(MdsError::invalid_options("variant builds do not support stdin").into());
    }
    let run = single::BuildRun {
        variants,
        output,
        out_dir,
        manifest,
        locked,
        tokens,
        quiet,
        flag_source_map,
        no_source_map,
        inline,
        flag_embed_sources,
        net,
    };

    // Directory mode: compile every non-partial .mds file in the tree.
    if input != Path::new("-") && input.is_dir() {
        return directory::build_directory_mode(input, vars, run);
    }

    single::run_build_single(input, vars, &run)
}

enum VariantSelection {
    Named(Vec<String>),
    All,
}

type SelectedVariants<'a> = Vec<(&'a str, &'a config::VariantConfig)>;

pub(crate) fn named_variant<'a>(
    config: Option<&'a ProjectConfig>,
    name: &str,
) -> Result<(&'a str, &'a config::VariantConfig), MdsError> {
    config
        .and_then(|config| config.config.variants.get_key_value(name))
        .map(|(name, variant)| (name.as_str(), variant))
        .ok_or_else(|| {
            MdsError::invalid_options(&format!(
                "unknown variant '{}'",
                crate::output::safe_inline(name)
            ))
        })
}

impl VariantSelection {
    fn resolve<'a>(
        &self,
        run: &single::BuildRun,
        config: Option<&'a ProjectConfig>,
    ) -> Result<SelectedVariants<'a>> {
        if matches!(self, Self::Named(_))
            && (run.locked
                || run.manifest.is_some()
                || config.is_some_and(|c| c.config.build.manifest.is_some()))
        {
            return Err(MdsError::invalid_options(
                "variant builds require --all-variants with a manifest or --locked",
            )
            .into());
        }
        let variants = config.map(|c| &c.config.variants);
        let selected = match self {
            Self::All => variants
                .into_iter()
                .flatten()
                .map(|(name, variant)| (name.as_str(), variant))
                .collect::<Vec<_>>(),
            Self::Named(names) => {
                if names.len() > config::MAX_VARIANTS {
                    return Err(MdsError::invalid_options("select at most 32 variants").into());
                }
                let mut selected = Vec::with_capacity(names.len());
                let mut seen = std::collections::HashSet::with_capacity(names.len());
                for name in names {
                    let (name, variant) = named_variant(config, name)?;
                    if seen.insert(name) {
                        selected.push((name, variant));
                    }
                }
                selected
            }
        };
        // A lock still compares the recorded set when the last variant is removed.
        if selected.is_empty() && !run.locked {
            return Err(MdsError::invalid_options("no variants are defined in mds.json").into());
        }
        if run.output.is_some() && selected.len() != 1 {
            return Err(MdsError::invalid_options(if selected.is_empty() {
                "-o/--output needs one selected variant; use --out-dir <folder> or build.output_dir"
            } else {
                "multiple variants do not support -o/--output"
            })
            .into());
        }
        Ok(selected)
    }
}

enum BuildPass {
    Finished(i32),
    Stop(MdsError),
}

fn run_variants(
    selected: SelectedVariants<'_>,
    vars: vars::RuntimeVars,
    run: &single::BuildRun,
    config: Option<&ProjectConfig>,
    mut build: impl FnMut(&str, vars::RuntimeVars, Option<&NetRun>) -> Result<BuildPass>,
) -> Result<i32> {
    use crate::output::{eprint_file_failure, higher_ranked_exit_code};

    let net = NetRun::from_flags(&run.net, config, true, run.locked)?;
    let verdict = selected
        .into_iter()
        .try_fold(0, |verdict, (name, variant)| {
            let code = match build(name, vars.with_variant(&variant.vars)?, net.as_ref()) {
                Ok(BuildPass::Finished(code)) => code,
                Ok(BuildPass::Stop(error)) => return Err(error.into()),
                Err(error) => {
                    let code = exit_code(&error);
                    // Retain the exit rank even if a later pass stops the run.
                    eprint_file_failure(error);
                    code
                }
            };
            Ok(higher_ranked_exit_code(verdict, code))
        });
    NetRun::print_cache_notes(net.as_ref(), run.quiet);
    verdict
}

enum DirectoryNet<'a> {
    Local(&'a NetFlags, Option<&'a ProjectConfig>),
    Shared(Option<&'a NetRun>),
}

/// Compile the non-partial `.mds` files under `dir`.
///
/// An unlocked run keeps each source's read set and the run union. It holds
/// generator outputs until the proofs pass, then publishes them first.
/// The other sources compile and publish one at a time. A locked run skips
/// admission and checks each source without a write.
///
/// Each compile uses its own output directory as its source map base and does not create it.
/// After admission, individual compile failures do not stop the other sources.
///
/// **Summary / quiet contract (AD-216-1):** the summary line is suppressed under
/// `--quiet` on a fully-successful run (`fail_count == 0`).  When any file fails,
/// the summary is always emitted so the non-zero exit is never unexplained.
/// This mirrors the gate used by `mds check` (`main.rs`) and `mds fmt` (`fmt.rs`).
///
/// R5: successful compilations whose written artifact is ZERO bytes (strict
/// `is_empty()`, not trim — messages-mode JSON is never empty, and a
/// whitespace-only markdown body is still content the author wrote).  A
/// definitions-only module compiles to zero bytes silently; "N built" alone
/// implies N useful artifacts (PF-034-adjacent).
/// AD-216-1: mirror the gate used by `mds check` (main.rs) and `mds fmt` (fmt.rs):
/// suppress the summary under --quiet when every file succeeded, so a quiet CI job
/// produces no summary on a clean run. A `--quiet` build with failed files still
/// prints the summary. The highest-ranked finding or failure sets the exit code.
/// R5: the empty clause appears ONLY when empty_count > 0 — the historical
/// `{ok} built, {fail} failed` form is byte-identical otherwise (no golden
/// churn).  The suppression gate itself is unchanged (AD-216-1): empty
/// outputs are informational, not failures, so they do not force the summary
/// through --quiet.
/// Return the verdict so the caller can report cache notes before exit.
fn run_build_directory(
    run: DirectoryCompile<'_>,
    mut writer: directory::DirectoryWriter<'_>,
    network: DirectoryNet<'_>,
    admitted: Option<DirectoryAdmission<'_>>,
    name: &str,
) -> Result<BuildPass> {
    let (dir, setup) = (run.dir, run.setup);
    let sources = setup.sources();
    let mut summary = DirectorySummary::default();
    let quiet = writer.quiet;
    let (local, shared) = match network {
        DirectoryNet::Local(flags, config) => (Some((flags, config)), None),
        DirectoryNet::Shared(net) => (None, net),
    };

    if writer.lock.is_some() {
        let net = local
            .map(|(flags, config)| NetRun::from_flags(flags, config, true, true))
            .transpose()?
            .flatten();
        for &file in &sources {
            let result =
                run.compile_directory_file(file, &mut writer, net.as_ref().or(shared), None)?;
            let outcome = result.map_or_else(|outcome| outcome, |_| directory::WriteOutcome::Built);
            if matches!(outcome, directory::WriteOutcome::Failed) {
                if let Some((lock, record)) = writer.lock.as_mut().zip(writer.manifest.as_ref()) {
                    let relative = file.strip_prefix(dir).map_err(|_| MdsError::Internal)?;
                    lock.note_failed_entry(
                        &setup.canonical_dir.join(relative),
                        &record.target().base,
                    );
                }
            }
            if let Err(error) = summary.add_outcome(outcome) {
                return Ok(BuildPass::Stop(error));
            }
        }
        NetRun::print_cache_notes(net.as_ref(), quiet);
    } else {
        let (mut reads, targets) = if let Some(admitted) = admitted {
            admitted
        } else {
            if local.is_none() {
                return Err(MdsError::Internal.into());
            }
            let reads = match run.preflight_directory(&sources, &mut readset::run_listing_memo()) {
                Ok(reads) => reads,
                Err(verdict) => return Ok(BuildPass::Finished(verdict)),
            };
            let targets = (|| {
                let roots = crate::output::RootPaths {
                    typed: dir,
                    walked: &setup.canonical_dir,
                };
                let boundary =
                    DirectoryBoundary::from_reads(&reads.union, roots).map_err(|e| vec![e])?;
                let mut entries = readset::RunOutputEntries::default();
                boundary.check_manifest(
                    writer.manifest.as_ref().map(|record| record.target()),
                    &mut entries,
                )?;
                DirectoryCompile::admit_directory_targets(
                    dir,
                    &sources,
                    &boundary,
                    writer.output_base,
                    writer.writes_sidecar(),
                    &mut entries,
                )
            })();
            let targets = match targets {
                Ok(targets) => targets,
                Err(errors) => return Ok(BuildPass::Finished(refuse_directory_run(errors))),
            };
            crate::output::pause_after_admission();
            (reads, targets)
        };
        let DirectoryTargets {
            generators,
            unproved_modules,
        } = targets;

        // No writable cache setup before admission and the generator proof.
        let mut net = local
            .map(|(flags, config)| NetRun::from_flags(flags, config, true, !generators.is_empty()))
            .transpose()?
            .flatten();
        let mut held = readset::HeldModules::default();
        let mut outputs = Vec::with_capacity(generators.len());
        if !generators.is_empty() {
            for &file in &sources {
                let Some(key) = generators.get(file) else {
                    continue;
                };
                let admission = reads.build_source_admission(file)?;
                match run.compile_directory_file(
                    file,
                    &mut writer,
                    net.as_ref().or(shared),
                    Some(admission),
                )? {
                    Ok((output, text)) => {
                        if let Err(error) = held.hold_module(
                            key.clone(),
                            &output.target,
                            text,
                            output.sidecar_bytes(),
                        ) {
                            return Ok(BuildPass::Finished(refuse_directory_run([error])));
                        }
                        outputs.push((key.as_str(), output));
                    }
                    Err(outcome) => {
                        if let Err(error) = summary.add_outcome(outcome) {
                            return Ok(BuildPass::Stop(error));
                        }
                    }
                }
            }
            let mut proofs = HashMap::new();
            match held.prove_modules_with(
                &mut reads.union,
                outputs.iter().map(|(key, out)| (*key, &out.target)),
                run.vars.as_ref(),
                |key, paths| {
                    proofs.insert(key, paths);
                },
            ) {
                Ok(()) => {}
                Err(readset::ProofFailure::Refused(error)) => {
                    return Ok(BuildPass::Finished(refuse_directory_run([error])));
                }
                Err(readset::ProofFailure::Panicked(_)) => {
                    incomplete_read_set(1);
                    return Ok(BuildPass::Finished(101));
                }
            }
            if let Err(error) = unproved_modules.check_late_module_reads(
                &proofs,
                reads
                    .by_source
                    .iter()
                    .map(|(&source, paths)| (source, paths.as_ref())),
            ) {
                return Ok(BuildPass::Finished(refuse_directory_run([error])));
            }
            if let Err(error) = readset::check_module_proof_roots(
                &proofs,
                reads
                    .by_source
                    .iter()
                    .map(|(&source, paths)| (source, paths.as_ref())),
                crate::output::RootPaths::as_typed(dir),
            ) {
                return Ok(BuildPass::Finished(refuse_directory_run([error])));
            }
            for admission in reads.by_source.values_mut() {
                if let Err(error) = readset::inherit_module_proofs(admission, &proofs) {
                    return Ok(BuildPass::Finished(refuse_directory_run([error])));
                }
            }
            if let Some((flags, _)) = local {
                net = net
                    .map(|net| net.enable_directory_cache(flags))
                    .transpose()?;
            }
        }
        for (key, output) in outputs {
            let text = held.take_module_text(key).ok_or(MdsError::Internal)?;
            if let Err(error) =
                summary.add_outcome(directory::publish_output(output, text, &mut writer))
            {
                return Ok(BuildPass::Stop(error));
            }
        }
        for file in sources {
            if generators.contains_key(file) {
                continue;
            }
            let admission = reads.build_source_admission(file)?;
            let result = run.compile_directory_file(
                file,
                &mut writer,
                net.as_ref().or(shared),
                Some(admission),
            )?;
            let outcome = match result {
                Ok((output, text)) => directory::publish_output(output, text, &mut writer),
                Err(outcome) => outcome,
            };
            if let Err(error) = summary.add_outcome(outcome) {
                return Ok(BuildPass::Stop(error));
            }
        }
        NetRun::print_cache_notes(net.as_ref(), quiet);
    }

    let DirectorySummary {
        ok_count,
        fail_count,
        mut verdict,
        stale_error,
    } = summary;
    use crate::output::higher_ranked_exit_code;

    let empty_count = writer.empty_count;
    if (!quiet && writer.lock.is_none()) || fail_count > 0 {
        print_directory_summary(ok_count, fail_count, empty_count);
    }

    if let Some(record) = writer.manifest {
        record.finish(name);
    }
    if stale_error {
        verdict = higher_ranked_exit_code(verdict, 2);
    }
    Ok(BuildPass::Finished(verdict))
}

fn print_directory_summary(ok_count: usize, fail_count: usize, empty_count: usize) {
    if empty_count > 0 {
        crate::output::ewriteln!("{ok_count} built ({empty_count} empty), {fail_count} failed");
    } else {
        crate::output::ewriteln!("{ok_count} built, {fail_count} failed");
    }
}

fn incomplete_read_set(failures: usize) {
    crate::output::ewriteln!("note: no output written: the read set of the run is incomplete");
    print_directory_summary(0, failures, 0);
}

fn refuse_directory_run(errors: impl IntoIterator<Item = MdsError>) -> i32 {
    let mut verdict = 0;
    let mut failures = 0;
    for error in errors {
        let report = miette::Report::new(error);
        verdict = crate::output::higher_ranked_exit_code(verdict, exit_code(&report));
        crate::output::eprint_file_failure(report);
        failures += 1;
    }
    incomplete_read_set(failures);
    verdict
}

#[derive(Default)]
struct DirectorySummary {
    ok_count: usize,
    fail_count: usize,
    verdict: i32,
    stale_error: bool,
}

impl DirectorySummary {
    fn add_outcome(&mut self, outcome: directory::WriteOutcome) -> Result<(), MdsError> {
        use crate::output::higher_ranked_exit_code;
        use directory::WriteOutcome;
        match outcome {
            WriteOutcome::Built => self.ok_count += 1,
            WriteOutcome::BuiltWithStaleError => {
                self.ok_count += 1;
                self.stale_error = true;
            }
            WriteOutcome::BudgetBreach(error) => {
                self.verdict = higher_ranked_exit_code(self.verdict, exit_code(&error));
                crate::output::eprint_error(error);
                self.fail_count += 1;
            }
            WriteOutcome::Failed => {
                self.verdict = higher_ranked_exit_code(self.verdict, 1);
                self.fail_count += 1;
            }
            WriteOutcome::Stop(error) => return Err(error),
        }
        Ok(())
    }
}

struct DirectoryCompile<'a> {
    dir: &'a Path,
    setup: &'a directory::DirectoryWalk,
    vars: Option<HashMap<String, mds::Value>>,
    embed_sources: bool,
}

#[derive(Debug, Default)]
struct DirectoryReads<'a> {
    union: mds::PageReadSet,
    by_source: HashMap<&'a Path, Arc<mds::PageReadSet>>,
}

impl DirectoryReads<'_> {
    fn build_source_admission(&self, file: &Path) -> Result<&Arc<mds::PageReadSet>, MdsError> {
        self.by_source.get(file).ok_or(MdsError::Internal)
    }
}

#[derive(Default)]
struct DirectoryTargets<'a> {
    generators: HashMap<&'a Path, String>,
    unproved_modules: readset::UnprovedModuleTargets<'a>,
}

type DirectoryAdmission<'a> = (DirectoryReads<'a>, DirectoryTargets<'a>);

type RecordedFile =
    std::result::Result<(directory::RecordedOutput, String), directory::WriteOutcome>;

struct DirectoryBoundary<'a> {
    roots: crate::output::RootPaths<'a>,
    paths: readset::ProtectedPaths,
    modules: HashMap<&'a std::ffi::OsStr, &'a str>,
}

impl<'a> DirectoryBoundary<'a> {
    fn from_reads(
        reads: &'a mds::PageReadSet,
        roots: crate::output::RootPaths<'a>,
    ) -> Result<Self, MdsError> {
        Ok(Self {
            paths: readset::ProtectedPaths::from_run_reads(reads, roots)?,
            roots,
            modules: readset::module_keys(reads),
        })
    }

    fn check_manifest(
        &self,
        manifest: Option<&manifest::ManifestTarget>,
        entries: &mut readset::RunOutputEntries,
    ) -> Result<(), Vec<MdsError>> {
        if let Some(manifest) = manifest {
            self.paths
                .check_build_target(&manifest.target, entries, self.roots)
                .map_err(|e| vec![e])?;
        }
        Ok(())
    }
}

impl DirectoryCompile<'_> {
    fn pinned_directory_fs(&self, file: &Path) -> Result<mds::NativeFs, MdsError> {
        crate::output::walked_pin(&self.setup.walk, file, self.dir, &self.setup.canonical_dir)
            .map(|pin| mds::NativeFs::new().with_entry_pin(pin))
    }

    fn preflight_directory<'a>(
        &self,
        sources: &[&'a Path],
        memo: &mut mds::PageWalkMemo,
    ) -> Result<DirectoryReads<'a>, i32> {
        Self::preflight_directory_with(sources, |file| {
            let fs = self.pinned_directory_fs(file)?;
            Ok(readset::walk_build_read_set(
                fs,
                file,
                self.vars.as_ref(),
                memo,
            ))
        })
    }

    fn preflight_directory_with<'a>(
        sources: &[&'a Path],
        mut preflight: impl FnMut(
            &Path,
        ) -> Result<
            Result<readset::ReadSetWalk, crate::output::Panicked>,
            MdsError,
        >,
    ) -> Result<DirectoryReads<'a>, i32> {
        let mut reads = DirectoryReads::default();
        let mut failures = 0;
        let mut verdict = 0;
        for &file in sources {
            let result = match preflight(file) {
                Ok(Ok((record, result))) => result.and_then(|()| {
                    readset::merge_run_reads(&mut reads.union, &record)?;
                    reads.by_source.insert(file, Arc::new(record));
                    Ok(())
                }),
                Ok(Err(crate::output::Panicked)) => {
                    failures += 1;
                    verdict = crate::output::higher_ranked_exit_code(verdict, 101);
                    continue;
                }
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                failures += 1;
                let report = miette::Report::new(error);
                verdict = crate::output::higher_ranked_exit_code(verdict, exit_code(&report));
                crate::output::eprint_file_failure(report);
            }
        }
        if failures > 0 {
            incomplete_read_set(failures);
            return Err(verdict);
        }
        Ok(reads)
    }

    fn admit_directory_targets<'a>(
        dir: &Path,
        sources: &[&'a Path],
        boundary: &DirectoryBoundary<'_>,
        output_base: &crate::output::OutputBase,
        sidecars: bool,
        entries: &mut readset::RunOutputEntries,
    ) -> Result<DirectoryTargets<'a>, Vec<MdsError>> {
        use crate::output::{output_path_for, RootPaths, WriteTarget};
        use std::collections::hash_map::Entry;

        let mut targets = DirectoryTargets::default();
        let mut checked = HashMap::new();
        let mut errors = Vec::new();
        let mut check = |target: &WriteTarget, source: Option<&'a Path>| {
            let resolved = match checked.entry(target.path.clone()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(
                    match boundary
                        .paths
                        .check_build_target(target, entries, boundary.roots)
                    {
                        Ok(path) => Some(path),
                        Err(error) => {
                            errors.push(error);
                            None
                        }
                    },
                ),
            };
            if let (Some(source), Some(path)) = (source, resolved) {
                if let Some(&key) = boundary.modules.get(path.as_os_str()) {
                    targets.generators.insert(source, key.to_owned());
                } else {
                    targets.unproved_modules.note_unproved_module_target(
                        path,
                        source,
                        target.shown.clone(),
                    );
                }
            }
        };
        for &file in sources {
            for kind in [OutputKind::Markdown, OutputKind::Messages] {
                let target = output_path_for(
                    file,
                    RootPaths::as_typed(dir),
                    output_base,
                    kind.extension(),
                );
                check(&target, (kind == OutputKind::Markdown).then_some(file));
                if sidecars {
                    check(&target.sibling(source_map::map_path_for), None);
                }
            }
        }
        if errors.is_empty() {
            Ok(targets)
        } else {
            Err(errors)
        }
    }

    fn compile_directory_file(
        &self,
        file: &Path,
        writer: &mut directory::DirectoryWriter,
        net: Option<&NetRun>,
        admission: Option<&Arc<mds::PageReadSet>>,
    ) -> Result<RecordedFile> {
        use directory::WriteOutcome;
        let base = crate::output::output_base_no_ext(file, self.dir, writer.output_base);
        let opts = mds::CompileOptions::default()
            .with_source_map(writer.source_map)
            .with_include_sources_content(self.embed_sources)
            .with_source_map_base(base.parent().map(Path::to_path_buf));
        let mut capture = writer
            .manifest
            .as_ref()
            .map(|_| record::CompileCapture::new());
        let log = capture.as_ref().map(|capture| capture.log.clone());
        let runtime_vars = self.vars.clone();
        let quiet = writer.quiet;
        // Each round shares the source's pin, log, and admission. The log contains
        // compile reads only, never the earlier walk or the overlay proof.
        let fs = || {
            let mut fs = self.pinned_directory_fs(file)?;
            if let Some(log) = &log {
                fs = fs.with_read_log(log.clone());
            }
            if let Some(admission) = admission {
                fs = fs.with_read_admission(admission.clone());
            }
            Ok(fs)
        };
        let compiled = crate::output::catch_compile(
            file,
            AssertUnwindSafe(|| {
                compile_pinned_to_content(
                    fs,
                    file,
                    runtime_vars,
                    quiet,
                    opts,
                    net,
                    capture.as_mut(),
                )
            }),
        )
        .map(|compiled| {
            let record = capture
                .zip(writer.manifest.as_ref())
                .map(|(capture, manifest)| manifest.finish_compile(capture, compiled.as_ref().ok()))
                .transpose()?;
            let (checked, target) =
                writer.prepare_file(compiled?, file, self.dir, writer.output_base);
            Ok((checked, target, record))
        });
        NetRun::finish_cache_compile(net, compiled.as_ref(), |(checked, _, _)| &checked.budget);
        let cache_reads = NetRun::take_cache_reads(net)?;
        Ok(match compiled {
            Ok(Ok((checked, target, record))) => directory::record_output(
                checked,
                file,
                target,
                self.setup,
                writer,
                cache_reads,
                record.as_ref(),
            ),
            Ok(Err(error)) => {
                crate::output::eprint_file_failure(error);
                Err(WriteOutcome::Failed)
            }
            // The hook already reported the panic.
            Err(crate::output::Panicked) => Err(WriteOutcome::Failed),
        })
    }
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_preflight_refuses_a_missing_read_record() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("hello.mds");
        std::fs::write(&source, "Hello\n").unwrap();
        let sources = [source.as_path()];
        let control = DirectoryCompile::preflight_directory_with(&sources, |file| {
            Ok(readset::walk_read_set(
                mds::NativeFs::new(),
                file,
                None,
                None,
            ))
        })
        .unwrap();
        assert_eq!(control.union.modules().count(), 1);
        assert_eq!(
            control
                .build_source_admission(&source)
                .unwrap()
                .modules()
                .count(),
            1
        );
        let refused = DirectoryCompile::preflight_directory_with(&sources, |file| {
            let log = mds::ReadLog::with_digest(|_| panic!("read record not returned"));
            let fs = mds::NativeFs::new().with_read_log(std::sync::Arc::new(log));
            Ok(readset::walk_read_set(fs, file, None, None))
        });
        assert_eq!(refused.unwrap_err(), 101);
        assert!(!source.with_extension("md").exists());
    }

    #[test]
    fn lock_mismatch_has_a_diagnostic_code_and_exits_with_4() {
        let report = miette::Report::new(LockMismatch);
        assert_eq!(
            report.code().map(|code| code.to_string()).as_deref(),
            Some("mds::lock_mismatch")
        );
        assert_eq!(exit_code(&report), 4);
    }

    #[test]
    fn exit_code_distinguishes_data_network_and_limit_failures() {
        let errors = [
            (
                MdsError::data("main.mds", None, None, "expected a mapping", None),
                1,
            ),
            (MdsError::network_denied(&[("main.mds", "entries")]), 2),
            (
                MdsError::network(
                    "main.mds",
                    "entries",
                    "https://a.example/",
                    "https://a.example",
                    "request timed out",
                ),
                2,
            ),
            (MdsError::invalid_options("x"), 2),
            (mds::module_count_exceeded(), 3),
        ];
        for (error, expected) in errors {
            let code = error.serialize().code;
            assert_eq!(exit_code(&miette::Report::new(error)), expected, "{code}");
        }
    }

    #[test]
    fn manifest_count_limit_exits_with_code_3() {
        let err = manifest::check_output_count(manifest::limits::MAX_OUTPUTS + 1)
            .expect_err("reject a manifest output count above the limit");
        assert_eq!(exit_code(&miette::Report::new(err)), 3);
    }

    #[test]
    fn exit_code_maps_internal_failures_to_101() {
        let error = MdsError::Internal;
        for report in [
            miette::Report::new(error.clone()),
            crate::output::relabel_stdin_error(&error, ""),
        ] {
            assert_eq!(exit_code(&report), 101);
        }
    }
}
