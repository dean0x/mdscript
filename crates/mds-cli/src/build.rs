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
fn compile_pinned_to_content(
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

/// Compile every non-partial `.mds` file under `dir`, streaming one at a time
/// (AC-PERF-02: peak RSS ≈ O(largest single file), not O(total)).
///
/// Each file uses its own output directory as its source map base. The compile does not create that directory.
/// If a compile fails or panics, the loop still processes the other files.
/// All valid files are written; a summary is printed (unless `--quiet` and the run
/// succeeded); non-zero exit when any failed (AC-FUNC-18).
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
    dir: &Path,
    setup: &directory::DirectoryWalk,
    runtime_vars: Option<HashMap<String, mds::Value>>,
    mut writer: directory::DirectoryWriter<'_>,
    embed_sources: bool,
    net: Option<&NetRun>,
    name: &str,
) -> Result<BuildPass> {
    use crate::output::{higher_ranked_exit_code, is_partial, output_base_no_ext};
    use directory::{write_file, WriteOutcome};

    let quiet = writer.quiet;
    let mut ok_count: usize = 0;
    let mut fail_count: usize = 0;
    let mut verdict = 0;
    let mut stale_error = false;

    for file in &setup.walk.files {
        // Skip partials: they contribute to imports but produce no standalone output.
        if is_partial(file) {
            continue;
        }
        let base_no_ext = output_base_no_ext(file, dir, writer.output_base);
        let opts = mds::CompileOptions::default()
            .with_source_map(writer.source_map)
            .with_include_sources_content(embed_sources)
            .with_source_map_base(base_no_ext.parent().map(Path::to_path_buf));
        let mut capture = writer
            .manifest
            .as_ref()
            .map(|_| record::CompileCapture::new());
        let log = capture.as_ref().map(|capture| capture.log.clone());
        // Each round of this source shares its read log and walk pin. A missing pin
        // fails this file alone.
        let fs = || {
            let pin = crate::output::walked_pin(&setup.walk, file, dir, &setup.canonical_dir)?;
            let fs = mds::NativeFs::new().with_entry_pin(pin);
            Ok(match &log {
                Some(log) => fs.with_read_log(log.clone()),
                None => fs,
            })
        };
        let compiled = crate::output::catch_compile(
            file,
            AssertUnwindSafe(|| {
                compile_pinned_to_content(
                    fs,
                    file,
                    runtime_vars.clone(),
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
                .map(|(capture, manifest)| {
                    let bound = compiled
                        .as_ref()
                        .map_or(&[][..], |result| result.remote_inputs.as_slice());
                    manifest.finish_compile(capture, bound)
                })
                .transpose()?;
            let (checked, target) = writer.prepare_file(compiled?, file, dir, writer.output_base);
            Ok((checked, target, record))
        });
        NetRun::finish_cache_compile(net, compiled.as_ref(), |(checked, _, _)| &checked.budget);
        let cache_reads = NetRun::take_cache_reads(net)?;
        let outcome = match compiled {
            Ok(Ok((checked, target, record))) => write_file(
                checked,
                file,
                target,
                setup,
                &mut writer,
                cache_reads,
                record.as_ref(),
            ),
            Ok(Err(e)) => {
                crate::output::eprint_file_failure(e);
                WriteOutcome::Failed
            }
            // The panic hook reported it, and the run will exit 101.
            Err(crate::output::Panicked) => WriteOutcome::Failed,
        };
        match outcome {
            WriteOutcome::Built => ok_count += 1,
            WriteOutcome::BuiltWithStaleError => {
                ok_count += 1;
                stale_error = true;
            }
            WriteOutcome::BudgetBreach(error) => {
                verdict = higher_ranked_exit_code(verdict, exit_code(&error));
                crate::output::eprint_error(error);
                fail_count += 1;
            }
            WriteOutcome::Failed => {
                verdict = higher_ranked_exit_code(verdict, 1);
                fail_count += 1;
                if let Some((lock, record)) = writer.lock.as_mut().zip(writer.manifest.as_ref()) {
                    let relative = file.strip_prefix(dir).map_err(|_| MdsError::Internal)?;
                    lock.note_failed_entry(
                        &setup.canonical_dir.join(relative),
                        &record.target().base,
                    );
                }
            }
            WriteOutcome::Stop(error) => return Ok(BuildPass::Stop(error)),
        }
    }

    let empty_count = writer.empty_count;
    if (!quiet && writer.lock.is_none()) || fail_count > 0 {
        if empty_count > 0 {
            crate::output::ewriteln!("{ok_count} built ({empty_count} empty), {fail_count} failed");
        } else {
            crate::output::ewriteln!("{ok_count} built, {fail_count} failed");
        }
    }

    if let Some(record) = writer.manifest {
        record.finish(name);
    }
    if stale_error {
        verdict = higher_ranked_exit_code(verdict, 2);
    }
    Ok(BuildPass::Finished(verdict))
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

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
