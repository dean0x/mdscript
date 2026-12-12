//! Check directory arguments, collect source files, and write each compiled output.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use miette::Result;

#[cfg(doc)]
use super::config::compile_inputs;
use super::config::{load_config, run_reads, source_inputs, ProjectConfig};
use super::flags::{effective_build_flags, warn_build_flags};
use super::lock::{LockCheck, VariantDisk};
use super::manifest::{
    check_vars_config, manifest_config_path, size_error, ManifestTarget, DEFAULT_VARIANT,
};
use super::out_paths::{variant_output_base, OutputKind, VariantOutputDir};
use super::record::{ArtifactError, CompileRecord, DirectoryRecord, RunRecord};
use super::single::BuildRun;
use super::source_map::write_sidecar_map;
use super::tokens::{CheckedOutput, TokenCheck};
use super::vars::{RuntimeVarArgs, RuntimeVars};
use super::{
    readset, refuse_directory_run, run_build_directory, run_variants, BuildPass, CompileOutput,
    DirectoryAdmission, DirectoryBoundary, DirectoryCompile, DirectoryNet, SelectedVariants,
};
use crate::output::{
    collect_mds_files_detailed, output_path_for, probe_and_remove_stale, resolve_output_base,
    stale_output, OutputBase, RootPaths, WalkResult, WriteTarget,
};
use crate::write::{write_compiled, write_compiled_and_look, Beside, Inputs};

pub(super) fn build_directory_mode(
    input: PathBuf,
    args: RuntimeVarArgs,
    run: BuildRun,
) -> Result<()> {
    if run.variants.is_none() && run.output.is_some() {
        return Err(miette::miette!(
            "build directory mode does not support -o/--output; \
             use --out-dir to specify an output directory"
        ));
    }
    let canonical_dir = crate::input::resolve_directory_argument(&input)?;
    let config = load_config(&input)?;
    let selected = run
        .variants
        .as_ref()
        .map(|selection| selection.resolve(&run, config.as_ref()))
        .transpose()?;
    if run.output.is_some() {
        return Err(mds::MdsError::invalid_options(
            "build directory mode does not support -o/--output; use --out-dir to specify an output directory",
        ).into());
    }
    // Resolve the output base before the walk. Only plain builds can write next to a source.
    let output_base = resolve_output_base(run.out_dir.as_ref(), &config)?;
    let variants = selected
        .map(|selected| VariantOutputDir::require(&output_base, false).map(|dir| (selected, dir)))
        .transpose()?;
    let target = ManifestTarget::for_directory(
        run.manifest.as_deref(),
        config.as_ref(),
        &canonical_dir,
        run.all_variants(),
    )?;
    let mut lock = LockCheck::load_if_locked(run.locked, target.as_ref())?;
    let mut record = target.map(RunRecord::new);
    let vars = run.load_vars(args, record.is_some())?;
    let flags = effective_build_flags(
        config.as_ref(),
        run.flag_source_map,
        run.no_source_map,
        run.flag_embed_sources,
    );
    warn_build_flags(&flags, false, run.quiet);
    let mut setup = setup_walk(
        &input,
        canonical_dir,
        &output_base,
        vars.vars_file.as_deref(),
        &config,
        run.locked,
    )?;
    if let Some(record) = &mut record {
        let config_file = manifest_config_path(config.as_ref())?;
        let vars_file = vars.manifest.as_ref().and_then(|vars| vars.file.as_ref());
        check_vars_config(vars_file.map(|f| f.path.as_path()), config_file.as_deref())?;
        setup.reads.extend(config_file);
        setup.reads.extend(run.net.tls_roots.iter().cloned());
        setup.reads.extend(vars_file.map(|f| f.path.clone()));
        record.target.check_distinct(
            setup
                .reads
                .iter()
                .chain(&setup.walk.files)
                .map(PathBuf::as_path),
            "manifest path conflicts with an input file",
        )?;
        record.protect(setup.reads.iter().cloned());
        setup.reads.push(record.target.target.path.clone());
    }

    let mut admissions = match &variants {
        Some((selected, dir)) if !run.locked && selected.len() > 1 => admit_directory_variants(
            &input,
            &setup,
            (selected, dir),
            &vars,
            record.as_ref().map(|record| &record.target),
            flags.use_source_map && !run.inline,
        )?,
        _ => HashMap::new(),
    };
    let allow = config
        .as_ref()
        .and_then(|c| c.config.build.manifest.as_ref())
        .map_or(&[][..], |m| m.record_values.as_slice());
    let mut build =
        |name: &str, base: &OutputBase, vars: RuntimeVars, network: DirectoryNet<'_>, admitted| {
            let disk = lock.as_mut().map(|lock| lock.for_variant(name));
            let manifest = record
                .as_mut()
                .map(|record| {
                    check_manifest_paths(&record.target, &input, &setup, base)?;
                    DirectoryRecord::new(record, &vars, allow)
                })
                .transpose()?;
            let writer = DirectoryWriter {
                output_base: base,
                quiet: run.quiet,
                source_map: flags.use_source_map,
                inline: run.inline,
                tokens: TokenCheck::for_build(run.tokens, config.as_ref()),
                empty_count: 0,
                manifest,
                lock: disk,
            };
            run_build_directory(
                DirectoryCompile {
                    dir: &input,
                    setup: &setup,
                    vars: vars.vars,
                    embed_sources: flags.use_embed_sources,
                },
                writer,
                network,
                admitted,
                name,
            )
        };
    let verdict = match variants {
        Some((selected, dir)) if run.locked || selected.len() > 1 => {
            run_variants(selected, vars, &run, config.as_ref(), |name, vars, net| {
                let base = variant_output_base(&dir, name);
                build(
                    name,
                    &base,
                    vars,
                    DirectoryNet::Shared(net),
                    admissions.remove(name),
                )
            })?
        }
        selection => {
            let (name, base, vars) = match selection {
                Some((selected, dir)) => {
                    let (name, variant) = selected.first().ok_or(mds::MdsError::Internal)?;
                    (
                        *name,
                        variant_output_base(&dir, name),
                        vars.with_variant(&variant.vars)?,
                    )
                }
                None => (DEFAULT_VARIANT, output_base, vars),
            };
            match build(
                name,
                &base,
                vars,
                DirectoryNet::Local(&run.net, config.as_ref()),
                None,
            )? {
                BuildPass::Finished(verdict) => verdict,
                BuildPass::Stop(error) => return Err(error.into()),
            }
        }
    };
    let verdict = if let Some(record) = record {
        record.finish_run(lock, verdict, run.quiet)?
    } else {
        verdict
    };
    if verdict != 0 {
        crate::output::exit(verdict);
    }
    Ok(())
}

pub(super) struct DirectoryWalk {
    pub(super) walk: WalkResult,
    pub(super) canonical_dir: PathBuf,
    reads: Vec<PathBuf>,
}

impl DirectoryWalk {
    pub(super) fn sources(&self) -> Vec<&Path> {
        self.walk
            .files
            .iter()
            .map(PathBuf::as_path)
            .filter(|file| !crate::output::is_partial(file))
            .collect()
    }
}

/// Check every variant against the same union before the shared cache or any output can be written.
fn admit_directory_variants<'a, 'config>(
    input: &Path,
    setup: &'a DirectoryWalk,
    (selected, dir): (&SelectedVariants<'config>, &VariantOutputDir<'_>),
    vars: &RuntimeVars,
    manifest: Option<&ManifestTarget>,
    sidecars: bool,
) -> Result<HashMap<&'config str, DirectoryAdmission<'a>>> {
    let sources = setup.sources();
    let mut union = mds::PageReadSet::new();
    let mut passes = Vec::with_capacity(selected.len());
    let mut memo = readset::run_listing_memo();
    for &(name, variant) in selected {
        let pass = DirectoryCompile {
            dir: input,
            setup,
            vars: vars.with_variant(&variant.vars)?.vars,
            embed_sources: false,
        };
        let mut reads = pass
            .preflight_directory(&sources, &mut memo)
            .unwrap_or_else(|code| crate::output::exit(code));
        if let Err(error) = readset::merge_run_reads(&mut union, &std::mem::take(&mut reads.union))
        {
            crate::output::exit(refuse_directory_run([error]));
        }
        passes.push((name, reads));
    }
    let roots = RootPaths {
        typed: input,
        walked: &setup.canonical_dir,
    };
    let boundary = DirectoryBoundary::from_reads(&union, roots)
        .unwrap_or_else(|error| crate::output::exit(refuse_directory_run([error])));
    let mut entries = readset::RunOutputEntries::default();
    if let Err(errors) = boundary.check_manifest(manifest, &mut entries) {
        crate::output::exit(refuse_directory_run(errors));
    }
    let mut admissions = HashMap::with_capacity(passes.len());
    for (name, reads) in passes {
        let base = variant_output_base(dir, name);
        let targets = DirectoryCompile::admit_directory_targets(
            input,
            &sources,
            &boundary,
            &base,
            sidecars,
            &mut entries,
        )
        .unwrap_or_else(|errors| crate::output::exit(refuse_directory_run(errors)));
        // A generator proof for one variant does not prove the reads of another.
        if !targets.generators.is_empty() {
            let error = mds::MdsError::Io {
                message: "multiple directory variants cannot replace a module read by the run"
                    .into(),
            };
            crate::output::exit(refuse_directory_run([error]));
        }
        admissions.insert(name, (reads, targets));
    }
    crate::output::pause_after_admission();
    Ok(admissions)
}

/// Set up the directory walk and check that it has work.
///
/// **Nothing to build is an error (#204, #387):** when the walk yields no files to
/// compile the run exits 1 with a one-line stderr diagnostic that bypasses `--quiet`.
/// Three shapes, in the order they are checked: the all-excluded count diagnostic
/// (every candidate sits under a default-excluded directory), `no .mds files found
/// in <dir>; nothing was built` (a genuinely empty tree), and the partials-only
/// count diagnostic (#387 — the tree is non-empty but every candidate is a
/// `_`-prefixed partial). All three exit through [`crate::output::exit`]: no `MdsError`
/// variant exists for "nothing to do" and `exit_code` must not grow one for a
/// non-error class.
/// `mds check` mirrors all three with exit 1; `mds fmt` (exit 1) and `mds lint`
/// (exit 2) mirror only the first two — they iterate every file including partials,
/// so a partials-only tree is real work for them, not "nothing to do".
/// `mds watch <dir>` deliberately does NOT error on any of the three.
fn setup_walk(
    dir: &Path,
    canonical_dir: PathBuf,
    output_base: &OutputBase,
    vars_file: Option<&Path>,
    config: &Option<ProjectConfig>,
    locked: bool,
) -> Result<DirectoryWalk> {
    const MAX_DEPTH: usize = 64;

    let reads = run_reads(vars_file, config.as_ref());
    // Compare the resolved paths, then use the same path prefix as the walk.
    let exclude_prefix = match output_base {
        OutputBase::Dir { canonical, .. } => canonical
            .canonicalize()
            .as_deref()
            .unwrap_or(canonical)
            .strip_prefix(&canonical_dir)
            .ok()
            .filter(|relative| !relative.as_os_str().is_empty())
            .map(|relative| dir.join(relative)),
        OutputBase::NextToSource => None,
    };

    let walk = collect_mds_files_detailed(dir, MAX_DEPTH, exclude_prefix.as_deref());
    let files = &walk.files;

    // An empty current walk is valid for a lock check: the last output may be gone.
    if !locked && files.is_empty() {
        if walk.excluded_by_default > 0 {
            // All candidates were inside default-excluded directories.  Emit the
            // diagnostic even under --quiet (avoids a silent CI green pass — avoids
            // PF-004 enforcement gap where the limit is real on one path and absent
            // on another).
            crate::output::ewriteln!(
                "{} .mds file(s) found but all are under default-excluded directories \
                 (hidden dirs, node_modules); nothing was built",
                walk.excluded_by_default
            );
            crate::output::exit(1);
        }
        // #204: an empty tree is "nothing to build", not success.  Same shape as the
        // all-excluded arm above — emitted even under --quiet (a silent green pass on
        // a mistyped or not-yet-populated directory is the CI failure mode this
        // closes) and exit 1, the build/check/fmt "nothing was done" code (spec §7.9).
        // `mds watch <dir>` deliberately still starts on an empty tree: a file created
        // later is a valid flow there.
        crate::output::ewriteln!(
            "no .mds files found in {}; nothing was built",
            crate::output::safe_path(dir)
        );
        crate::output::exit(1);
    }

    // #387: a tree whose only .mds files are partials is "nothing to build" too. The
    // walker collects partials (watch/fmt/lint need them) but this loop skips them, so
    // without this arm the run ends `0 built, 0 failed`, exit 0 — the silent green pass
    // #204 closed for the empty tree. Same shape as the all-excluded arm: count-carrying,
    // emitted even under --quiet, exit 1. fmt and lint operate on partials and keep their
    // behaviour; `mds watch <dir>` still starts.
    if let Some(partials_only_count) = crate::output::partials_only(files).filter(|_| !locked) {
        crate::output::ewriteln!(
            "{partials_only_count} .mds file(s) found in {} but all are _-prefixed partials; \
             nothing was built",
            crate::output::safe_path(dir)
        );
        crate::output::exit(1);
    }
    Ok(DirectoryWalk {
        walk,
        canonical_dir,
        reads,
    })
}

fn check_manifest_paths(
    manifest: &ManifestTarget,
    dir: &Path,
    setup: &DirectoryWalk,
    output_base: &OutputBase,
) -> Result<(), mds::MdsError> {
    for file in &setup.walk.files {
        if !crate::output::is_partial(file) {
            // Both kinds can be written or probed as stale siblings.
            for kind in [OutputKind::Markdown, OutputKind::Messages] {
                let target = output_path_for(
                    file,
                    RootPaths::as_typed(dir),
                    output_base,
                    kind.extension(),
                );
                manifest.output_key(&target)?;
            }
        }
    }
    Ok(())
}

pub(super) struct DirectoryWriter<'a> {
    pub(super) output_base: &'a OutputBase,
    pub(super) quiet: bool,
    pub(super) source_map: bool,
    inline: bool,
    tokens: TokenCheck,
    pub(super) empty_count: usize,
    pub(super) manifest: Option<DirectoryRecord<'a>>,
    pub(super) lock: Option<&'a mut VariantDisk>,
}

impl DirectoryWriter<'_> {
    pub(super) fn writes_sidecar(&self) -> bool {
        self.source_map && !self.inline
    }

    pub(super) fn prepare_file(
        &self,
        compiled: CompileOutput,
        file: &Path,
        dir: &Path,
        base: &OutputBase,
    ) -> (CheckedOutput, WriteTarget) {
        let target = output_path_for(
            file,
            RootPaths::as_typed(dir),
            base,
            compiled.kind.extension(),
        );
        let checked = self.tokens.check_main_output(
            compiled,
            Some(&target),
            false,
            self.source_map && self.inline,
        );
        (checked, target)
    }
}

pub(super) enum WriteOutcome {
    Built,
    BuiltWithStaleError,
    BudgetBreach(miette::Report),
    Failed,
    Stop(mds::MdsError),
}

/// An output whose record and token budget check are complete.
pub(super) struct RecordedOutput {
    pub(super) target: WriteTarget,
    kind: OutputKind,
    sidecar: Option<String>,
    stale: Option<WriteTarget>,
    inputs: Inputs,
}

impl RecordedOutput {
    pub(super) fn sidecar_bytes(&self) -> usize {
        self.sidecar.as_ref().map_or(0, String::len)
    }
}

/// Record a successful directory compile. A lock check also reads the existing outputs.
///
/// A build that writes outputs must pass the directory read checks before this step.
/// Those checks refuse unreadable sources before any output write.
///
/// **I/O failures (#157):** after the read checks, the build can continue after an
/// individual compile or write error. A failed output or `.map` sidecar write,
/// a failed directory creation, and a stale sibling read or removal failure give
/// `mds::io` through [`crate::output::eprint_io_failure`]. A compile error goes
/// through [`crate::output::eprint_file_failure`]. A template error gives exit 1.
/// An I/O error gives exit 2. A resource limit gives exit 3. The highest rank wins.
/// A stale sibling error does not count its file as failed: the output was written.
///
/// Subtree mirroring: with `--out-dir`, mirrors the source subtree into the out-dir
/// with the intrinsic extension per file (AC-FUNC-16). Without `--out-dir`, each
/// output is placed next to its source (AC-FUNC-19).
///
/// Stale-output cleanup: after writing an output, looks at the other kind's output of
/// the same name, left when the source compiled to that kind, and removes it only when
/// mds provably wrote it — a stale `.md` never — keeping anything else with a warning
/// ([`crate::output::probe_and_remove_stale`], #160).
///
/// No output is written over a file the run reads (#425): the source it was compiled
/// from, the modules that compile imported, the `--vars` file `vars` came from, the
/// `mds.json` in force ([`compile_inputs`]) and the `mds.json` nearest that source
/// ([`source_inputs`]).
///
/// Set the map's `file` field from the output path. Core puts the sources in relative form.
/// In inline mode, embed the map in the output. Otherwise, write a separate map if required.
///
/// R5: Check if the final content is empty before the write. Count it only if the output write
/// succeeds. If the sidecar write fails, keep the empty count but skip stale cleanup and report failure.
///
/// The directory write has the same atomic contract as `write_output` (#227).
/// `tests/write_funnel.rs` checks both call sites. The write creates the out-dir and its mirrored
/// directories. It refuses a symlink among them (#160) or an MDS module at the output path (#425).
/// Report write errors as given. The message already names the path.
///
/// Check for stale output only below an out-dir. Next to the source, that path can hold a file
/// the user wrote or an output from a different source. For example, `a.b.mds` and `a.mds` both
/// name their output `a.md` or `a.json` there. Skip cleanup when the write found nothing to remove.
/// If removal fails, count the file as built but record the I/O error for the exit code (#157).
pub(super) fn record_output(
    checked: CheckedOutput,
    file: &Path,
    target: WriteTarget,
    setup: &DirectoryWalk,
    writer: &mut DirectoryWriter<'_>,
    cache_reads: Vec<PathBuf>,
    record: Option<&CompileRecord>,
) -> Result<(RecordedOutput, String), WriteOutcome> {
    let DirectoryWriter {
        source_map, inline, ..
    } = *writer;
    let output_base = writer.output_base;
    let CheckedOutput { compiled, budget } = checked;
    let mut inputs = source_inputs(file, &compiled.dependencies, &setup.reads);
    let final_content = compiled.content;
    let sidecar = if source_map && !inline {
        compiled.source_map.as_ref().map(mds::SourceMap::to_json)
    } else {
        None
    };
    let stale =
        matches!(output_base, OutputBase::Dir { .. }).then(|| stale_output(&target, compiled.kind));
    let recording = writer.manifest.as_mut().zip(record);
    if writer.lock.is_some() && recording.is_none() {
        return Err(WriteOutcome::Stop(mds::MdsError::Internal));
    }
    if let Some((manifest, record)) = recording {
        let recorded = (|| {
            manifest.target().check_distinct(
                stale.iter().map(|target| target.path.as_path()),
                "manifest path conflicts with an output file",
            )?;
            manifest.artifacts(
                record,
                file,
                &target,
                &final_content,
                sidecar.as_deref(),
                &cache_reads,
            )
        })();
        match recorded {
            Ok((key, map_key)) => {
                if let Some(lock) = &mut writer.lock {
                    lock.read_output(key, &target);
                    if let Some(key) = map_key {
                        lock.read_output(key, &target.sibling(super::source_map::map_path_for));
                    }
                }
            }
            Err(ArtifactError::File(error)) => {
                crate::output::eprint_file_failure(error.into());
                return Err(WriteOutcome::Failed);
            }
            Err(ArtifactError::SizeLimit) => return Err(WriteOutcome::Stop(size_error())),
        }
        inputs = inputs.with_files(record.files().cloned().collect());
    }
    if let Err(breach) = budget {
        return Err(WriteOutcome::BudgetBreach(breach));
    }
    Ok((
        RecordedOutput {
            target,
            kind: compiled.kind,
            sidecar,
            stale,
            inputs: inputs.with_files(cache_reads),
        },
        final_content,
    ))
}

pub(super) fn publish_output(
    recorded: RecordedOutput,
    final_content: String,
    writer: &mut DirectoryWriter<'_>,
) -> WriteOutcome {
    if writer.lock.is_some() {
        return WriteOutcome::Stop(mds::MdsError::Internal);
    }
    let RecordedOutput {
        target,
        kind,
        sidecar,
        stale,
        inputs,
    } = recorded;
    let quiet = writer.quiet;
    let written = match &stale {
        Some(stale) => write_compiled_and_look(&target, &final_content, &inputs, stale).map(Some),
        None => write_compiled(&target, &final_content, &inputs).map(|()| None),
    };
    match written {
        Ok(beside) => {
            if final_content.is_empty() {
                writer.empty_count += 1;
            }
            if !quiet {
                crate::output::ewriteln!("Compiled to {}", crate::output::safe_path(&target.shown));
            }

            if let Some(json) = sidecar {
                if let Err(e) = write_sidecar_map(&target, &json, &inputs, quiet) {
                    crate::output::eprint_io_failure(e);
                    return WriteOutcome::Failed;
                }
            }

            if beside == Some(Beside::Something) {
                if let Err(e) = probe_and_remove_stale(&target, kind, quiet) {
                    crate::output::eprint_io_failure(e);
                    return WriteOutcome::BuiltWithStaleError;
                }
            }
            WriteOutcome::Built
        }
        Err(e) => {
            crate::output::eprint_io_failure(e);
            WriteOutcome::Failed
        }
    }
}
