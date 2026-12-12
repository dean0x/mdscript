//! Directory watch keeps each source's last walk for use in incremental runs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use mds::{MdsError, PageReadSet, ReadLog};

use super::{
    held_after_look, pause_before_late_look, read_empty, BatchCtx, CompileFailure, DirWatchState,
};
use crate::build::{
    readset::{self, HeldModules, ProofFailure, ProtectedPaths},
    CompileOutput, OutputKind,
};
use crate::output::{is_partial, output_path_for, RootPaths, WriteTarget};

#[derive(Default)]
pub(super) struct DirReadHistory(BTreeMap<PathBuf, SourceReads>);

struct SourceReads {
    paths: Arc<PageReadSet>,
    complete: bool,
}

impl DirReadHistory {
    fn dir_source_reads(&self, source: &Path) -> Result<&Arc<PageReadSet>, CompileFailure> {
        self.0
            .get(source)
            .map(|record| &record.paths)
            .ok_or_else(|| miette::Report::new(MdsError::Internal).into())
    }

    // A proved module can add edges for a consumer outside this batch. Keep
    // those edges until that consumer's next walk can replace the record.
    fn keep_proved_modules(
        &mut self,
        proofs: &HashMap<&str, readset::ModuleProof<'_>>,
        gone: &BTreeSet<PathBuf>,
        roots: RootPaths<'_>,
    ) -> Result<(), MdsError> {
        let live_reads = self.0.iter().filter_map(|(source, record)| {
            (!gone.contains(source)).then_some((source.as_path(), record.paths.as_ref()))
        });
        readset::check_module_proof_roots(proofs, live_reads, roots)?;
        for (source, record) in &mut self.0 {
            if !gone.contains(source) {
                readset::inherit_module_proofs(&mut record.paths, proofs)?;
            }
        }
        Ok(())
    }

    pub(super) fn retain_dir_reads(&mut self, root: &Path, deps: &HashMap<PathBuf, Vec<PathBuf>>) {
        let reachable: std::collections::HashSet<_> = deps
            .iter()
            .filter(|(source, _)| super::names_a_source(root, source))
            .flat_map(|(_, paths)| paths)
            .collect();
        self.0
            .retain(|source, _| super::names_a_source(root, source) || reachable.contains(source));
    }

    pub(super) fn forget_dir_reads(&mut self, source: &Path) {
        self.0.remove(source);
    }
}

pub(super) enum WalkOutcome {
    Ready(PageReadSet),
    Held(BTreeSet<PathBuf>),
    Refused(Vec<(PathBuf, miette::Report)>),
}

/// Walk first, then settle observations. A late empty read takes precedence over
/// both a refusal and an apparently complete graph with edges missing.
pub(super) fn collect_dir_reads(
    sources: &BTreeSet<PathBuf>,
    gone: &BTreeSet<PathBuf>,
    ctx: &BatchCtx<'_>,
    state: &mut DirWatchState,
    startup: bool,
) -> WalkOutcome {
    let mut union = PageReadSet::new();
    let mut reports = Vec::new();
    let mut refused = false;
    for (source, record) in &state.admission_reads.0 {
        if !sources.contains(source) && !gone.contains(source) {
            refused |= !record.complete;
            if let Err(error) = readset::merge_run_reads(&mut union, &record.paths) {
                reports.push((source.clone(), error.into()));
                return WalkOutcome::Refused(reports);
            }
        }
    }

    let mut pending = BTreeMap::new();
    let mut listing_memo = readset::run_listing_memo();
    let mut observations = Vec::new();
    let mut emptied = BTreeSet::new();
    for source in sources {
        let log = Arc::new(ReadLog::new());
        let walked = ctx.watch_root.dir_source_route(source).map(|path| {
            let fs = super::watch_source_fs(source, &log);
            readset::walk_build_read_set(fs, &path, ctx.vars.map.as_ref(), &mut listing_memo)
        });
        if !startup {
            pause_before_late_look();
            emptied.extend(read_empty(&log, &state.last_mtimes));
        }
        let (paths, report, complete) = match walked {
            Ok(Ok((paths, result))) => {
                let complete = result.is_ok();
                (paths, result.err().map(miette::Report::new), complete)
            }
            Ok(Err(_)) => (PageReadSet::new(), None, false),
            Err(report) => (PageReadSet::new(), Some(report), false),
        };
        if let Err(error) = readset::merge_run_reads(&mut union, &paths) {
            // Leave no partial run that can later be mistaken for a complete one.
            if let Some(emptied) = held_after_look(&mut state.hold, emptied) {
                return WalkOutcome::Held(emptied);
            }
            for source in sources {
                state.admission_reads.0.insert(
                    source.clone(),
                    SourceReads {
                        paths: Arc::new(PageReadSet::new()),
                        complete: false,
                    },
                );
            }
            reports.push((source.clone(), error.into()));
            return WalkOutcome::Refused(reports);
        }
        refused |= !complete;
        let listing_failure = log.listing_fault();
        observations.push((
            source.clone(),
            super::pages::PageWatch::from_dir_walk(
                &paths,
                &log,
                complete,
                listing_failure.as_ref().map(|(path, _)| path.as_path()),
            ),
            report,
            listing_failure,
        ));
        pending.insert(
            source.clone(),
            SourceReads {
                paths: Arc::new(paths),
                complete,
            },
        );
    }
    if let Some(emptied) = held_after_look(&mut state.hold, emptied) {
        return WalkOutcome::Held(emptied);
    }
    for (source, watch, error, listing_failure) in observations {
        let Some(record) = pending.get(&source) else {
            continue;
        };
        // On a stopped run, the preflight can be the only observation of a newly
        // found dependency. On success, the compile replaces these observations.
        let edges = state.forward_deps.entry(source.clone()).or_default();
        let mut seen: BTreeSet<PathBuf> = edges.iter().cloned().collect();
        seen.extend(
            record
                .paths
                .modules()
                .map(PathBuf::from)
                .filter(|p| p != &source),
        );
        seen.extend(watch.paths().cloned());
        edges.clear();
        edges.extend(seen);
        state.note_dir_walk_observations(&source, watch);
        if let Some(error) = state.watch_walk_report(&source, error, listing_failure) {
            reports.push((source, error));
        }
    }
    state.admission_reads.0.extend(pending);
    if refused {
        WalkOutcome::Refused(reports)
    } else {
        WalkOutcome::Ready(union)
    }
}

/// A successful admission owns the retirement guard and every held generator compile.
pub(super) struct DirAdmission {
    pub(super) boundary: ProtectedPaths,
    reads: HashMap<PathBuf, Arc<PageReadSet>>,
    text: HeldModules,
    generators: BTreeMap<PathBuf, HeldCompile>,
    /// The compiles of sources whose output this run reads and that write nothing: the
    /// same output path and the same bytes as the session last wrote there.
    unchanged: BTreeMap<PathBuf, WatchCompiled>,
}

/// Whether `source`, whose output this run reads, writes nothing in this batch. A source
/// can be in a batch without a change, for example from an event that the system gives
/// late. Its compile then gives the same output path and the same bytes that the session
/// last wrote there for it, so the write is skipped as unchanged and replaces no file.
/// Such a compile is held in `unchanged`, so the write step sees the same bytes. A failed
/// compile, a change of kind or new bytes returns `false`, and the batch is refused.
fn hold_unchanged_output(
    source: &Path,
    ctx: &BatchCtx<'_>,
    state: &DirWatchState,
    unchanged: &mut BTreeMap<PathBuf, WatchCompiled>,
) -> bool {
    if unchanged.contains_key(source) {
        return true;
    }
    let Ok(reads) = state.admission_reads.dir_source_reads(source) else {
        return false;
    };
    let start = Instant::now();
    let log = Arc::new(ReadLog::new());
    let Ok(compiled) =
        ctx.watch_root
            .compile_source(source, ctx.vars.map.clone(), ctx.quiet, &log, reads)
    else {
        return false;
    };
    let out = output_path_for(
        source,
        ctx.watch_root.root_paths(),
        ctx.output_base,
        compiled.kind.extension(),
    );
    let writes_nothing = state
        .outputs
        .get(source)
        .is_some_and(|last| last.path == out.path)
        && state.record(&out.path, source) == super::Record::Own(&compiled.content);
    if writes_nothing {
        unchanged.insert(source.to_path_buf(), (compiled, log, start));
    }
    writes_nothing
}

pub(super) type WatchCompiled = (CompileOutput, Arc<ReadLog>, Instant);

struct HeldCompile {
    key: String,
    target: WriteTarget,
    result: WatchCompiled,
}

impl DirAdmission {
    pub(super) fn prepare_dir_run(
        mut reads: PageReadSet,
        sources: &BTreeSet<PathBuf>,
        gone: &BTreeSet<PathBuf>,
        ctx: &BatchCtx<'_>,
        state: &mut DirWatchState,
    ) -> Result<Self, CompileFailure> {
        let boundary = ProtectedPaths::from_run_reads(&reads, ctx.watch_root.root_paths())
            .map_err(miette::Report::new)?;
        let modules = readset::module_keys(&reads);
        let mut checked = HashMap::new();
        let mut entries = readset::RunOutputEntries::default();
        let mut candidates = BTreeMap::new();
        let mut unproved_modules = readset::UnprovedModuleTargets::default();
        let mut unchanged = BTreeMap::new();
        let mut read_targets = Vec::new();
        for source in sources.iter().filter(|source| !is_partial(source)) {
            for kind in [OutputKind::Markdown, OutputKind::Messages] {
                let target = output_path_for(
                    source,
                    ctx.watch_root.root_paths(),
                    ctx.output_base,
                    kind.extension(),
                );
                let resolved = match checked.entry(target.path.clone()) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let resolved = boundary
                            .resolve_watch_target(
                                &target,
                                &mut entries,
                                ctx.watch_root.root_paths(),
                            )
                            .map_err(miette::Report::new)?;
                        entry.insert(resolved)
                    }
                };
                let Some(resolved) = resolved else {
                    read_targets.push((source, target));
                    continue;
                };
                if kind == OutputKind::Markdown {
                    if let Some(&key) = modules.get(resolved.as_os_str()) {
                        candidates.insert(source, (key.to_owned(), target));
                    } else {
                        unproved_modules.note_unproved_module_target(
                            resolved,
                            source,
                            target.shown,
                        );
                    }
                }
            }
        }
        for (source, target) in read_targets {
            if hold_unchanged_output(source, ctx, state, &mut unchanged) {
                continue;
            }
            if state
                .outputs
                .get(source)
                .is_some_and(|old| old.path == target.path)
            {
                state.keep_read_output(&target, ctx.quiet);
            }
            return Err(miette::Report::new(readset::target_error(
                &target,
                "refusing to replace a file this run reads",
            ))
            .into());
        }
        crate::output::pause_after_admission();
        let mut text = HeldModules::default();
        let mut generators = BTreeMap::new();
        if !candidates.is_empty() {
            for (source, (key, target)) in candidates {
                let start = Instant::now();
                let log = Arc::new(ReadLog::new());
                let mut compiled = ctx.watch_root.compile_source(
                    source,
                    ctx.vars.map.clone(),
                    ctx.quiet,
                    &log,
                    state.admission_reads.dir_source_reads(source)?,
                )?;
                text.hold_module(
                    key.clone(),
                    &target,
                    std::mem::take(&mut compiled.content),
                    0,
                )
                .map_err(miette::Report::new)?;
                if compiled.kind != OutputKind::Markdown {
                    return Err(miette::Report::new(readset::target_error(
                        &target,
                        "a generated module is not a module",
                    ))
                    .into());
                }
                generators.insert(
                    source.clone(),
                    HeldCompile {
                        key,
                        target,
                        result: (compiled, log, start),
                    },
                );
            }
            let mut proofs = HashMap::new();
            text.prove_modules_with(
                &mut reads,
                generators
                    .values()
                    .map(|entry| (entry.key.as_str(), &entry.target)),
                ctx.vars.map.as_ref(),
                |key, paths| {
                    proofs.insert(key, paths);
                },
            )
            .map_err(|failure| match failure {
                ProofFailure::Refused(error) => CompileFailure::Error(miette::Report::new(error)),
                ProofFailure::Panicked(_) => CompileFailure::Panicked,
            })?;
            unproved_modules
                .check_late_module_reads(
                    &proofs,
                    state
                        .admission_reads
                        .0
                        .iter()
                        .filter_map(|(source, record)| {
                            sources
                                .contains(source)
                                .then_some((source.as_path(), record.paths.as_ref()))
                        }),
                )
                .map_err(miette::Report::new)?;
            state
                .admission_reads
                .keep_proved_modules(&proofs, gone, ctx.watch_root.root_paths())
                .map_err(miette::Report::new)?;
        }
        Ok(Self {
            boundary,
            reads: state
                .admission_reads
                .0
                .iter()
                .map(|(src, record)| (src.clone(), Arc::clone(&record.paths)))
                .collect(),
            text,
            generators,
            unchanged,
        })
    }

    pub(super) fn admitted_dir_source(
        &self,
        source: &Path,
    ) -> Result<&Arc<PageReadSet>, CompileFailure> {
        self.reads
            .get(source)
            .ok_or_else(|| miette::Report::new(MdsError::Internal).into())
    }

    pub(super) fn generator_sources(&self) -> impl Iterator<Item = &PathBuf> {
        self.generators.keys()
    }

    pub(super) fn compile_admitted_source(
        &mut self,
        source: &Path,
        ctx: &BatchCtx<'_>,
        log: &Arc<ReadLog>,
    ) -> Result<WatchCompiled, CompileFailure> {
        if let Some(held) = self.generators.remove(source) {
            let (mut compiled, log, start) = held.result;
            compiled.content = self
                .text
                .take_module_text(&held.key)
                .ok_or_else(|| miette::Report::new(MdsError::Internal))?;
            return Ok((compiled, log, start));
        }
        if let Some(held) = self.unchanged.remove(source) {
            return Ok(held);
        }
        let start = Instant::now();
        let compiled = ctx.watch_root.compile_source(
            source,
            ctx.vars.map.clone(),
            ctx.quiet,
            log,
            self.admitted_dir_source(source)?,
        )?;
        Ok((compiled, Arc::clone(log), start))
    }
}
