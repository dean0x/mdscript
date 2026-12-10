//! Check directory arguments, collect source files, and write each compiled output.

use std::path::{Path, PathBuf};

use miette::Result;

#[cfg(doc)]
use super::config::compile_inputs;
use super::config::{load_config, run_reads, source_inputs, ProjectConfig};
use super::flags::{effective_build_flags, warn_build_flags};
use super::lock::LockCheck;
use super::manifest::{check_vars_config, manifest_config_path, size_error, ManifestTarget};
use super::net::NetRun;
use super::out_paths::{variant_output_base, OutputKind};
use super::record::{ArtifactError, CompileRecord, DirectoryRecord};
use super::single::BuildRun;
use super::source_map::write_sidecar_map;
use super::tokens::{CheckedOutput, TokenCheck};
use super::vars::{build_runtime_vars_for_manifest, RuntimeVarArgs};
use super::{build_runtime_vars, emit_duplicate_var_warnings, run_build_directory, CompileOutput};
use crate::output::{
    collect_mds_files_detailed, output_path_for, probe_and_remove_stale, resolve_output_base,
    stale_output, OutputBase, RootPaths, WalkResult, WriteTarget,
};
use crate::write::{write_compiled, write_compiled_and_look, Beside};

pub(super) fn build_directory_mode(
    input: PathBuf,
    args: RuntimeVarArgs,
    run: BuildRun,
) -> Result<()> {
    if let Some(selection) = &run.variants {
        let canonical_dir = crate::input::resolve_directory_argument(&input)?;
        let config = load_config(&input)?;
        let selected = selection.resolve(&run, config.as_ref())?;
        if run.output.is_some() {
            return Err(mds::MdsError::invalid_options(
                "build directory mode does not support -o/--output; use --out-dir",
            )
            .into());
        }
        let setup = setup_walk(
            &input,
            canonical_dir,
            run.out_dir.as_ref(),
            args.vars.as_deref(),
            &config,
            false,
        )?;
        let flags = effective_build_flags(
            config.as_ref(),
            run.flag_source_map,
            run.no_source_map,
            run.flag_embed_sources,
        );
        warn_build_flags(&flags, false, run.quiet);
        return super::run_variants(selected, args, &run, config.as_ref(), |name, vars, net| {
            let base = variant_output_base(
                &setup.output_base,
                super::EntryPaths {
                    canonical: &setup.canonical_dir,
                    typed: &input,
                },
                name,
            );
            let writer = DirectoryWriter {
                output_base: &base,
                quiet: run.quiet,
                source_map: flags.use_source_map,
                inline: run.inline,
                tokens: TokenCheck::for_build(run.tokens, config.as_ref()),
                empty_count: 0,
                manifest: None,
                lock: None,
            };
            run_build_directory(
                &input,
                &setup,
                vars.vars,
                writer,
                flags.use_embed_sources,
                net,
            )
        });
    }
    let BuildRun {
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
        net: net_flags,
        variants: _,
    } = run;
    // Reject -o/--output in directory mode: output goes to files, not a single destination.
    if output.is_some() {
        return Err(miette::miette!(
            "build directory mode does not support -o/--output; \
             use --out-dir to specify an output directory"
        ));
    }
    // #413: the one directory-argument check every directory-mode subcommand makes
    // (a symlink, the filesystem root, a forbidden character — all `mds::io`).
    let canonical_dir = crate::input::resolve_directory_argument(&input)?;
    let dir_config = load_config(&input)?;
    let target =
        ManifestTarget::for_directory(manifest.as_deref(), dir_config.as_ref(), &canonical_dir)?;
    let lock = LockCheck::load_if_locked(locked, target.as_ref())?;
    let vars = if target.is_some() {
        build_runtime_vars_for_manifest(args)?
    } else {
        build_runtime_vars(args)?
    };
    emit_duplicate_var_warnings(&vars, quiet);
    let flags = effective_build_flags(
        dir_config.as_ref(),
        flag_source_map,
        no_source_map,
        flag_embed_sources,
    );
    warn_build_flags(&flags, false, quiet);
    let mut setup = setup_walk(
        &input,
        canonical_dir,
        out_dir.as_ref(),
        vars.vars_file.as_deref(),
        &dir_config,
        locked,
    )?;
    let manifest = target
        .map(|target| {
            let config = dir_config.as_ref();
            let allow = config
                .and_then(|c| c.config.build.manifest.as_ref())
                .map_or(&[][..], |m| m.record_values.as_slice());
            let config_file = manifest_config_path(config)?;
            setup.reads.extend(config_file.iter().cloned());
            setup.reads.extend(net_flags.tls_roots.iter().cloned());
            let manifest = DirectoryRecord::new(target, &vars, allow, &setup.reads)?;
            check_vars_config(manifest.vars_file.as_deref(), config_file.as_deref())?;
            if let Some(path) = &manifest.vars_file {
                setup.reads.push(path.clone());
            }
            manifest.target.check_distinct(
                setup.reads.iter().map(PathBuf::as_path),
                "manifest path conflicts with an input file",
            )?;
            check_manifest_paths(&manifest.target, &input, &setup)?;
            setup.reads.push(manifest.target.target.path.clone());
            Ok::<_, mds::MdsError>(manifest)
        })
        .transpose()?;
    // One grant covers every source. The run needs the repeated-effect grant, and
    // the shared driver sends an unchanged effect request once.
    let net = NetRun::from_flags(&net_flags, dir_config.as_ref(), true, locked)?;
    let writer = DirectoryWriter {
        output_base: &setup.output_base,
        quiet,
        source_map: flags.use_source_map,
        inline,
        tokens: TokenCheck::for_build(tokens, dir_config.as_ref()),
        empty_count: 0,
        manifest,
        lock,
    };
    let verdict = run_build_directory(
        &input,
        &setup,
        vars.vars,
        writer,
        flags.use_embed_sources,
        net.as_ref(),
    );
    NetRun::print_cache_notes(net.as_ref(), quiet);
    let verdict = verdict?;
    if verdict != 0 {
        crate::output::exit(verdict);
    }
    Ok(())
}

pub(super) struct DirectoryWalk {
    pub(super) walk: WalkResult,
    pub(super) canonical_dir: PathBuf,
    pub(super) output_base: OutputBase,
    reads: Vec<PathBuf>,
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
    out_dir: Option<&PathBuf>,
    vars_file: Option<&Path>,
    config: &Option<ProjectConfig>,
    locked: bool,
) -> Result<DirectoryWalk> {
    const MAX_DEPTH: usize = 64;

    let reads = run_reads(vars_file, config.as_ref());
    // The out-dir's canonical form keeps the starts_with checks reliable; its shown form
    // is the out-dir as typed (#390).
    let output_base = resolve_output_base(out_dir, config)?;

    // Compare the resolved paths, then use the same path prefix as the walk.
    let exclude_prefix = match &output_base {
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
        output_base,
        reads,
    })
}

fn check_manifest_paths(
    manifest: &ManifestTarget,
    dir: &Path,
    setup: &DirectoryWalk,
) -> Result<(), mds::MdsError> {
    manifest.check_distinct(
        setup.walk.files.iter().map(PathBuf::as_path),
        "manifest path conflicts with an input file",
    )?;
    for file in &setup.walk.files {
        if !crate::output::is_partial(file) {
            // Both kinds can be written or probed as stale siblings.
            for kind in [OutputKind::Markdown, OutputKind::Messages] {
                let target = output_path_for(
                    file,
                    RootPaths::as_typed(dir),
                    &setup.output_base,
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
    pub(super) manifest: Option<DirectoryRecord>,
    pub(super) lock: Option<LockCheck>,
}

impl DirectoryWriter<'_> {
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

/// Write a successful directory compile and report its outcome.
///
/// **I/O failures (#157):** an output directory that cannot be created, an output or
/// `.map` sidecar that cannot be written, and a stale sibling that cannot be read or
/// whose proven removal fails are each reported as one `mds::io` error through
/// [`crate::output::eprint_io_failure`], which records it for the exit code, so the run
/// exits 2 while the other files are still built. A compile that fails is reported
/// through [`crate::output::eprint_file_failure`], which records it the same way when it
/// is an I/O or file-system failure — a source that cannot be read, say — and as a
/// resource limit when it is one, so the run exits 3. All but the stale sibling count
/// their file as failed; its file was built. A run whose failures are only template
/// errors exits 1.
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
pub(super) fn write_file(
    checked: CheckedOutput,
    file: &Path,
    target: WriteTarget,
    setup: &DirectoryWalk,
    writer: &mut DirectoryWriter<'_>,
    cache_reads: Vec<PathBuf>,
    record: Option<&CompileRecord>,
) -> WriteOutcome {
    let DirectoryWriter {
        quiet,
        source_map,
        inline,
        ..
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
        return WriteOutcome::Stop(mds::MdsError::Internal);
    }
    if let Some((manifest, record)) = recording {
        let recorded = (|| {
            manifest.target.check_distinct(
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
                return WriteOutcome::Failed;
            }
            Err(ArtifactError::SizeLimit) => return WriteOutcome::Stop(size_error()),
        }
        inputs = inputs.with_files(record.files().cloned().collect());
    }
    if let Err(breach) = budget {
        return WriteOutcome::BudgetBreach(breach);
    }
    if writer.lock.is_some() {
        return WriteOutcome::Built;
    }
    let inputs = inputs.with_files(cache_reads);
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
                if let Err(e) = probe_and_remove_stale(&target, compiled.kind, quiet) {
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
