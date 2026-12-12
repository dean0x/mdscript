//! Prove a directory run's page and module reads before it can publish outputs.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mds::{
    DependencyDir, MdsError, NativeFs, PageReadSet, PageWalkMemo, Value, MAX_PAGE_WALK_ENTRIES,
};

use crate::output::{io_cause, safe_inline, safe_path, Panicked, RootPaths, WriteTarget};

pub(crate) type ReadSetWalk = (PageReadSet, Result<(), MdsError>);

const MAX_RUN_READ_PATHS: usize = 100_000;
const MAX_RUN_READ_PATH_BYTES: usize = 32 * 1024 * 1024;
const MAX_RUN_HELD_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// Keep the result and the observations separate. A panic returns neither.
pub(crate) fn walk_read_set(
    fs: NativeFs,
    path: &Path,
    vars: Option<&HashMap<String, Value>>,
    overlay: Option<&HashMap<String, String>>,
) -> Result<ReadSetWalk, Panicked> {
    crate::output::catch_panic(std::panic::AssertUnwindSafe(|| {
        mds::page_read_set_native_fs(fs, path, vars, overlay)
    }))
}

pub(crate) fn run_listing_memo() -> PageWalkMemo {
    PageWalkMemo::new(MAX_RUN_READ_PATHS, MAX_RUN_READ_PATH_BYTES)
}

pub(crate) fn walk_build_read_set(
    fs: NativeFs,
    path: &Path,
    vars: Option<&HashMap<String, Value>>,
    memo: &mut PageWalkMemo,
) -> Result<ReadSetWalk, Panicked> {
    crate::output::catch_panic(std::panic::AssertUnwindSafe(|| {
        mds::page_read_set_native_fs_with_memo(fs, path, vars, None, memo)
    }))
}

pub(crate) fn merge_run_reads(run: &mut PageReadSet, source: &PageReadSet) -> Result<(), MdsError> {
    run.merge_capped(source, MAX_RUN_READ_PATHS, MAX_RUN_READ_PATH_BYTES)
}

/// Possible Markdown targets that the initial graph check did not read as modules.
#[derive(Default)]
pub(crate) struct UnprovedModuleTargets<'a>(HashMap<PathBuf, UnprovedModuleTarget<'a>>);

struct UnprovedModuleTarget<'a> {
    shown: PathBuf,
    source: &'a Path,
    other_source: Option<&'a Path>,
}

impl<'a> UnprovedModuleTargets<'a> {
    pub(crate) fn note_unproved_module_target(
        &mut self,
        key: &Path,
        source: &'a Path,
        shown: PathBuf,
    ) {
        let entry = self
            .0
            .entry(key.to_path_buf())
            .or_insert(UnprovedModuleTarget {
                shown,
                source,
                other_source: None,
            });
        if entry.source != source {
            entry.other_source = Some(source);
        }
    }

    /// Index the new conflicts once, then find an active source whose graph uses one.
    pub(crate) fn check_late_module_reads<'b>(
        &self,
        proofs: &HashMap<&str, ModuleProof<'_>>,
        sources: impl IntoIterator<Item = (&'b Path, &'b PageReadSet)>,
    ) -> Result<(), MdsError> {
        if self.0.is_empty() {
            return Ok(());
        }
        let mut conflicts = HashMap::new();
        for (&key, proof) in proofs {
            let mut targets = proof
                .paths
                .modules()
                .filter_map(|module| self.0.get(Path::new(module)));
            if let Some(first) = targets.next() {
                // Each source has one Markdown target. Keep a second distinct path
                // in case the first target belongs to the consumer itself.
                conflicts.insert(key, (first, targets.next()));
            }
        }
        if conflicts.is_empty() {
            return Ok(());
        }
        for (source, reads) in sources {
            for (first, second) in reads.modules().filter_map(|key| conflicts.get(key)) {
                let conflict = if first.source != source {
                    Some((*first, first.source))
                } else if let Some(other) = first.other_source {
                    Some((*first, other))
                } else {
                    second.map(|target| (target, target.source))
                };
                if let Some((target, generator)) = conflict {
                    return Err(MdsError::Io {
                        message: format!(
                            "{} reads {}, which {} generates. Build the generator first, or build in two runs.",
                            safe_path(source),
                            safe_path(&target.shown),
                            safe_path(generator),
                        ),
                    });
                }
            }
        }
        Ok(())
    }
}

pub(crate) struct ModuleProof<'a> {
    shown: &'a Path,
    paths: PageReadSet,
}

/// The root bounds import resolution and ancestor index probes. Check it
/// before a proof can change any consumer's admission.
pub(crate) fn check_module_proof_roots<'a>(
    proofs: &HashMap<&str, ModuleProof<'_>>,
    sources: impl IntoIterator<Item = (&'a Path, &'a PageReadSet)>,
    roots: RootPaths<'_>,
) -> Result<(), MdsError> {
    for (consumer, paths) in sources {
        for proof in paths.modules().filter_map(|key| proofs.get(key)) {
            let consumer_root = paths.project_root().ok_or(MdsError::Internal)?;
            if proof.paths.project_root().ok_or(MdsError::Internal)? != consumer_root {
                return Err(MdsError::Io {
                    message: format!(
                        "{} and generated module {} have different project roots. Build the generator first, or build in two runs.",
                        safe_path(&roots.shown_below(consumer)),
                        safe_path(proof.shown),
                    ),
                });
            }
        }
    }
    Ok(())
}

/// Extend a source's admission only with checked proofs of its imports.
pub(crate) fn inherit_module_proofs(
    paths: &mut Arc<PageReadSet>,
    proofs: &HashMap<&str, ModuleProof<'_>>,
) -> Result<(), MdsError> {
    let mut matching = paths.modules().filter_map(|key| proofs.get(key));
    let Some(first) = matching.next() else {
        return Ok(());
    };
    let mut inherited = PageReadSet::new();
    for proof in std::iter::once(first).chain(matching) {
        merge_run_reads(&mut inherited, &proof.paths)?;
    }
    let paths = Arc::get_mut(paths).ok_or(MdsError::Internal)?;
    merge_run_reads(paths, &inherited)
}

/// Index the exact module names for comparison with resolved output paths.
pub(crate) fn module_keys(reads: &PageReadSet) -> HashMap<&std::ffi::OsStr, &str> {
    reads
        .modules()
        .map(|key| (std::ffi::OsStr::new(key), key))
        .collect()
}

/// Resolve outputs against the directory entries observed by the collection walk.
#[derive(Default)]
struct WalkedPaths {
    roots: HashMap<PathBuf, usize>,
    entered: HashSet<PathBuf>,
}

enum WalkedTarget {
    Clear(PathLook),
    Protected(&'static str),
}

impl WalkedPaths {
    fn contains_ancestor(&self, path: &Path) -> bool {
        path.ancestors().any(|dir| self.roots.contains_key(dir))
    }

    fn inspect_write(&self, target: &WriteTarget) -> Result<WalkedTarget, MdsError> {
        let refused = || target_error(target, "cannot resolve a write against a walked collection");
        let below = crate::write::Below::of(target).map_err(|_| refused())?;
        let mut creates_directory = false;
        let parent = super::admit::resolve_write_parent(&below, |created| {
            creates_directory |= self.contains_ancestor(mds::effective_parent(created));
        })
        .map_err(|_| refused())?;
        if creates_directory {
            return Ok(WalkedTarget::Protected(
                "would create a directory inside a walked collection",
            ));
        }
        // A canonical parent has a verbatim Windows prefix. Resolve the original
        // leaf first, or the new prefix can change the name the writer opens.
        #[cfg(windows)]
        let name = crate::write::opened_name(&target.path).ok_or_else(refused)?;
        #[cfg(unix)]
        let name = below.name;
        let found = look_up_leaf(parent.join(name), |e| {
            e.kind() == std::io::ErrorKind::NotFound
        })
        .map_err(|_| refused())?;
        if found.path.file_name().is_some_and(page_candidate_name)
            && self.contains_ancestor(mds::effective_parent(&found.path))
        {
            return Ok(WalkedTarget::Protected(
                "would write a page candidate inside a walked collection",
            ));
        }
        Ok(WalkedTarget::Clear(found))
    }

    fn check_write(&self, target: &WriteTarget) -> Result<PathLook, MdsError> {
        match self.inspect_write(target)? {
            WalkedTarget::Clear(found) => Ok(found),
            WalkedTarget::Protected(reason) => Err(target_error(target, reason)),
        }
    }
}

fn page_candidate_name(name: &std::ffi::OsStr) -> bool {
    crate::write::names_markdown(name)
        && !name.as_encoded_bytes().starts_with(b".")
        && !name.eq_ignore_ascii_case("index.md")
        && !name.eq_ignore_ascii_case("log.md")
}

/// Use the compile's directory observations. Only writes can add entries.
pub(crate) fn guard_collection_outputs<'a>(
    dirs: &[DependencyDir],
    probes: &[String],
    targets: impl IntoIterator<Item = &'a WriteTarget>,
    new_entries: Option<RootPaths<'_>>,
) -> Result<(), MdsError> {
    let mut targets = targets.into_iter().peekable();
    if dirs.is_empty() || targets.peek().is_none() {
        return Ok(());
    }
    let mut walked = WalkedPaths::default();
    for dir in dirs {
        let path = Path::new(dir.path());
        let key = path
            .canonicalize()
            .map_err(|error| look_error(Path::new(path.file_name().unwrap_or_default()), &error))?;
        if let Some(count) = dir.collection_entries() {
            walked.roots.insert(key.clone(), count);
        }
        walked.entered.insert(key);
    }
    let mut probe_names = HashSet::new();
    for probe in probes {
        let path = Path::new(probe);
        let key = look_up_path(path)
            .map_err(|error| look_error(Path::new(path.file_name().unwrap_or_default()), &error))?;
        probe_names.insert(OutputName::of(&key.path));
    }
    let mut entries = RunOutputEntries::default();
    for target in targets {
        let found = walked.check_write(target)?;
        if probe_names.contains(&OutputName::of(&found.path)) {
            return Err(target_error(
                target,
                "refusing to replace an index this compile probes",
            ));
        }
        if let Some(roots) = new_entries {
            entries.count(&found, &walked, roots)?;
        }
    }
    Ok(())
}

/// Count new entries once across every possible target, including variants.
#[derive(Default)]
pub(crate) struct RunOutputEntries {
    new_targets: HashSet<PathBuf>,
    added: HashMap<PathBuf, usize>,
}

impl RunOutputEntries {
    fn count(
        &mut self,
        found: &PathLook,
        walked: &WalkedPaths,
        roots: RootPaths<'_>,
    ) -> Result<(), MdsError> {
        let parent = mds::effective_parent(&found.path);
        if found.exists
            || !walked.entered.contains(parent)
            || !self.new_targets.insert(found.path.clone())
        {
            return Ok(());
        }
        // The core bounds the total entries of each collection, including
        // descendants. An output in a skipped subtree adds nothing to that tree.
        for dir in parent
            .ancestors()
            .take_while(|dir| walked.entered.contains(*dir))
        {
            if let Some(&listed) = walked.roots.get(dir) {
                let added = self.added.entry(dir.to_path_buf()).or_default();
                if listed + *added >= MAX_PAGE_WALK_ENTRIES {
                    let shown = roots
                        .typed_below(dir)
                        .unwrap_or_else(|| PathBuf::from(dir.file_name().unwrap_or_default()));
                    return Err(MdsError::ResourceLimit {
                        message: format!(
                            "page walk of {} exceeds its entry limit when outputs of the run count",
                            safe_path(&shown)
                        ),
                    });
                }
                *added += 1;
            }
        }
        Ok(())
    }
}

/// Paths and, on Unix, file identities that a run may not replace or remove.
/// Module-only keys do not belong to this set. The writer checks its own inputs again.
pub(crate) struct ProtectedPaths {
    walked: WalkedPaths,
    names: HashSet<OutputName>,
    #[cfg(unix)]
    identities: HashSet<(u64, u64)>,
}

impl ProtectedPaths {
    pub(crate) fn from_run_reads(
        reads: &PageReadSet,
        roots: RootPaths<'_>,
    ) -> Result<Self, MdsError> {
        #[cfg(debug_assertions)]
        crate::output::pause_for_marker("MDS_TEST_PAUSE_BEFORE_RUN_READ_LOOKUP");
        Self::look_up_run_reads(reads, roots, look_up_path)
    }

    fn look_up_run_reads(
        reads: &PageReadSet,
        roots: RootPaths<'_>,
        mut look: impl FnMut(&Path) -> std::io::Result<PathLook>,
    ) -> Result<Self, MdsError> {
        let mut protected = Self {
            walked: WalkedPaths {
                roots: reads
                    .collection_roots()
                    .map(|(key, count)| (PathBuf::from(key), count))
                    .collect(),
                entered: reads
                    .walked_directories()
                    .map(|(key, _)| PathBuf::from(key))
                    .collect(),
            },
            names: HashSet::new(),
            #[cfg(unix)]
            identities: HashSet::new(),
        };
        let mut seen = HashSet::new();
        for key in reads
            .pages()
            .chain(reads.indexes())
            .chain(reads.absent_probes())
            .chain(reads.listed_candidates())
            .chain(reads.walked_directories().map(|(key, _)| key))
            .chain(reads.failed_attempts())
        {
            if !seen.insert(key) {
                continue;
            }
            let path = Path::new(key);
            let found = look(path).map_err(|error| {
                // The union can span project roots; outside the walk, use only the name.
                let typed = roots.typed_below(path);
                let shown = typed
                    .as_deref()
                    .unwrap_or_else(|| Path::new(path.file_name().unwrap_or_default()));
                look_error(shown, &error)
            })?;
            protected.names.insert(OutputName::of(path));
            protected.names.insert(OutputName::of(&found.path));
            #[cfg(unix)]
            if let Some(id) = found.identity {
                protected.identities.insert(id);
            }
        }
        Ok(protected)
    }

    /// Check the target before any output is written. Return the resolved key so the
    /// caller can also detect a generator without a second target lookup.
    #[cfg(test)]
    fn check_run_target(&self, target: &WriteTarget) -> Result<PathBuf, MdsError> {
        self.check_target_with(target, look_up_path)
    }

    #[cfg(test)]
    fn check_target_with(
        &self,
        target: &WriteTarget,
        look: impl FnOnce(&Path) -> std::io::Result<PathLook>,
    ) -> Result<PathBuf, MdsError> {
        self.admitted_target(target, look).map(|found| found.path)
    }

    pub(super) fn check_build_target(
        &self,
        target: &WriteTarget,
        entries: &mut RunOutputEntries,
        roots: RootPaths<'_>,
    ) -> Result<PathBuf, MdsError> {
        let found = self.admitted_target(target, look_up_path)?;
        entries.count(&found, &self.walked, roots)?;
        Ok(found.path)
    }

    fn admitted_target(
        &self,
        target: &WriteTarget,
        look: impl FnOnce(&Path) -> std::io::Result<PathLook>,
    ) -> Result<PathLook, MdsError> {
        self.resolve_run_target(target, look)?
            .ok_or_else(|| target_error(target, "refusing to replace a file this run reads"))
    }

    pub(crate) fn resolve_watch_target(
        &self,
        target: &WriteTarget,
        entries: &mut RunOutputEntries,
        roots: RootPaths<'_>,
    ) -> Result<Option<PathBuf>, MdsError> {
        self.resolve_run_target(target, look_up_path)?
            .map(|found| {
                entries.count(&found, &self.walked, roots)?;
                Ok(found.path)
            })
            .transpose()
    }

    pub(crate) fn protects_retirement(&self, target: &WriteTarget) -> Result<bool, MdsError> {
        if self.walked.roots.is_empty() {
            return self
                .resolve_run_target(target, look_up_path)
                .map(|found| found.is_none());
        }
        Ok(match self.walked.inspect_write(target)? {
            WalkedTarget::Clear(found) => self.protects(&found),
            WalkedTarget::Protected(_) => true,
        })
    }

    fn resolve_run_target(
        &self,
        target: &WriteTarget,
        look: impl FnOnce(&Path) -> std::io::Result<PathLook>,
    ) -> Result<Option<PathLook>, MdsError> {
        let found = if self.walked.roots.is_empty() {
            look(&target.path).map_err(|error| look_error(&target.shown, &error))?
        } else {
            self.walked.check_write(target)?
        };
        Ok((!self.protects(&found)).then_some(found))
    }

    fn protects(&self, found: &PathLook) -> bool {
        let name_matches = self.names.contains(&OutputName::of(&found.path));
        #[cfg(unix)]
        let name_matches = name_matches
            || found
                .identity
                .is_some_and(|id| self.identities.contains(&id));
        name_matches
    }
}

#[derive(Eq, Hash, PartialEq)]
struct OutputName {
    parent: PathBuf,
    name: std::ffi::OsString,
}

impl OutputName {
    fn of(path: &Path) -> Self {
        Self {
            parent: mds::effective_parent(path).to_path_buf(),
            name: path.file_name().unwrap_or_default().to_ascii_lowercase(),
        }
    }
}

struct PathLook {
    path: PathBuf,
    exists: bool,
    #[cfg(unix)]
    identity: Option<(u64, u64)>,
}

fn look_up_leaf(
    path: PathBuf,
    absent: impl Fn(&std::io::Error) -> bool,
) -> std::io::Result<PathLook> {
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => Some(meta),
        Err(error) if absent(&error) => None,
        Err(error) => return Err(error),
    };
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        meta.as_ref()
            .filter(|meta| meta.is_file())
            .map(|meta| (meta.dev(), meta.ino()))
    };
    // A link at the target is not followed by the writer.
    let path = if meta
        .as_ref()
        .is_some_and(|meta| !meta.file_type().is_symlink())
    {
        match path.canonicalize() {
            Ok(canonical) => canonical,
            Err(error) if absent(&error) => path,
            Err(error) => return Err(error),
        }
    } else {
        path
    };
    Ok(PathLook {
        path,
        exists: meta.is_some(),
        #[cfg(unix)]
        identity,
    })
}

fn look_up_path(path: &Path) -> std::io::Result<PathLook> {
    let invalid = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
    let parent =
        super::admit::resolve_dir_as_created(mds::effective_parent(path)).ok_or_else(invalid)?;
    let path = parent.join(path.file_name().ok_or_else(invalid)?);
    #[cfg(unix)]
    {
        look_up_leaf(path, absent_path)
    }
    #[cfg(windows)]
    {
        let path = match path.canonicalize() {
            Ok(canonical) => canonical,
            Err(error) if absent_path(&error) => path,
            Err(error) => return Err(error),
        };
        Ok(PathLook {
            path,
            exists: false,
        })
    }
}

fn absent_path(error: &std::io::Error) -> bool {
    // A name the filesystem cannot hold names no file. The live writer still
    // reports it if the compile actually selects that target.
    #[cfg(unix)]
    let too_long = error.raw_os_error() == Some(rustix::io::Errno::NAMETOOLONG.raw_os_error());
    #[cfg(windows)]
    let too_long = error.raw_os_error() == Some(206); // ERROR_FILENAME_EXCED_RANGE
    too_long
        || matches!(
            error.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        )
}

fn look_error(shown: &Path, error: &std::io::Error) -> MdsError {
    MdsError::Io {
        message: format!(
            "cannot check {}: {}",
            safe_path(shown),
            safe_inline(io_cause(error))
        ),
    }
}

pub(crate) fn target_error(target: &WriteTarget, reason: &'static str) -> MdsError {
    MdsError::Io {
        message: format!(
            "cannot write {}: {}",
            safe_path(&target.shown),
            safe_inline(reason)
        ),
    }
}

/// Hold the final text once. Proof walks borrow this map as the module overlay.
#[derive(Default)]
pub(crate) struct HeldModules {
    texts: HashMap<String, String>,
    bytes: usize,
}

impl HeldModules {
    pub(crate) fn hold_module(
        &mut self,
        key: String,
        target: &WriteTarget,
        text: String,
        sidecar_bytes: usize,
    ) -> Result<(), MdsError> {
        if !crate::write::declares_a_module(&text) {
            return Err(target_error(target, "a generated module is not a module"));
        }
        let bytes = charge_held_bytes(self.bytes, text.len(), MAX_RUN_HELD_OUTPUT_BYTES)?;
        let bytes = charge_held_bytes(bytes, sidecar_bytes, MAX_RUN_HELD_OUTPUT_BYTES)?;
        let std::collections::hash_map::Entry::Vacant(entry) = self.texts.entry(key) else {
            return Err(target_error(
                target,
                "more than one source generates this module",
            ));
        };
        entry.insert(text);
        self.bytes = bytes;
        Ok(())
    }

    pub(crate) fn take_module_text(&mut self, key: &str) -> Option<String> {
        // This is a run-wide charge. A publish does not grant a new hold.
        self.texts.remove(key)
    }

    /// Prove all held texts against the same preflight boundary. Only new module
    /// keys may expand the run union. Failed walks cannot supply a proof.
    pub(crate) fn prove_modules_with<'a>(
        &self,
        run: &mut PageReadSet,
        targets: impl IntoIterator<Item = (&'a str, &'a WriteTarget)>,
        vars: Option<&HashMap<String, Value>>,
        mut proved_module: impl FnMut(&'a str, ModuleProof<'a>),
    ) -> Result<(), ProofFailure> {
        let boundary = ProofBoundary::from_run_reads(run);
        let mut proved = PageReadSet::new();
        for (key, target) in targets {
            let proof = walk_read_set(NativeFs::new(), Path::new(key), vars, Some(&self.texts))
                .map_err(ProofFailure::Panicked)?;
            boundary.check_proof(&proof).map_err(|()| {
                ProofFailure::Refused(target_error(
                    target,
                    "a regenerated module reads a page that the run did not check",
                ))
            })?;
            merge_run_reads(&mut proved, &proof.0).map_err(ProofFailure::Refused)?;
            proved_module(
                key,
                ModuleProof {
                    shown: &target.shown,
                    paths: proof.0,
                },
            );
        }
        merge_run_reads(run, &proved).map_err(ProofFailure::Refused)
    }
}

pub(crate) enum ProofFailure {
    Refused(MdsError),
    Panicked(Panicked),
}

fn charge_held_bytes(used: usize, next: usize, cap: usize) -> Result<usize, MdsError> {
    used.checked_add(next)
        .filter(|&bytes| bytes <= cap)
        .ok_or_else(|| MdsError::ResourceLimit {
            message: "held module outputs exceed the run byte limit".into(),
        })
}

struct ProofBoundary<'a> {
    pages: HashSet<&'a str>,
    indexes: HashSet<&'a str>,
    absent: HashSet<&'a str>,
    attempts: HashSet<&'a str>,
    directories: HashSet<&'a str>,
    candidates: HashSet<&'a str>,
}

impl<'a> ProofBoundary<'a> {
    fn from_run_reads(run: &'a PageReadSet) -> Self {
        Self {
            pages: run.pages().collect(),
            indexes: run.indexes().collect(),
            absent: run.absent_probes().collect(),
            attempts: run.failed_attempts().collect(),
            directories: run.walked_directories().map(|(path, _)| path).collect(),
            candidates: run.listed_candidates().collect(),
        }
    }

    fn check_proof(&self, (seen, result): &ReadSetWalk) -> Result<(), ()> {
        if result.is_ok()
            && seen.pages().all(|path| self.pages.contains(path))
            && seen.indexes().all(|path| self.indexes.contains(path))
            && seen.absent_probes().all(|path| self.absent.contains(path))
            && seen
                .walked_directories()
                .all(|(path, _)| self.directories.contains(path))
            && seen
                .listed_candidates()
                .all(|path| self.candidates.contains(path))
            && seen
                .failed_attempts()
                .all(|path| self.attempts.contains(path))
        {
            Ok(())
        } else {
            Err(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(path: &Path) -> ReadSetWalk {
        walk_read_set(NativeFs::new(), path, None, None).unwrap()
    }

    #[test]
    fn preflight_and_compile_have_separate_read_counts() {
        use std::io::{ErrorKind, Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        static WALK_READS: AtomicUsize = AtomicUsize::new(0);
        static COMPILE_READS: AtomicUsize = AtomicUsize::new(0);
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let entry = root.join("main.mds");
        let source = format!(
            "---\ndata:\n  d: ./data.json\n  r:\n    url: \"{origin}/answer\"\n---\n\
             @import \"./rule.md\" as p\n{{{{p.id}}}} {{{{d.n}}}} {{{{r.n}}}}\n"
        );
        for (name, text) in [
            (".mdsroot", ""),
            ("main.mds", &source),
            ("rule.md", "---\ntype: Rule\n---\nPage\n"),
            ("index.md", "---\ntitle: Bundle\n---\n"),
            ("data.json", "{\"n\":2}"),
        ] {
            std::fs::write(root.join(name), text).unwrap();
        }
        let net = super::super::net::NetRun::from_flags(
            &super::super::net::NetFlags {
                allow: vec![origin],
                ..Default::default()
            },
            None,
            true,
            false,
        )
        .unwrap()
        .unwrap();
        let walk_log = Arc::new(mds::ReadLog::with_digest(|_| {
            WALK_READS.fetch_add(1, Ordering::Relaxed);
            [0; 32]
        }));
        let compile_log = Arc::new(mds::ReadLog::with_digest(|_| {
            COMPILE_READS.fetch_add(1, Ordering::Relaxed);
            [0; 32]
        }));
        let (reads, result) = walk_read_set(
            NativeFs::new().with_read_log(Arc::clone(&walk_log)),
            &entry,
            None,
            None,
        )
        .unwrap();
        result.unwrap();
        let keys = |log: &mds::ReadLog| {
            log.digests()
                .into_iter()
                .map(|(key, _)| Path::new(&key).file_name().unwrap().to_owned())
                .collect::<HashSet<_>>()
        };
        let walked = ["main.mds", "rule.md", "index.md"].map(std::ffi::OsString::from);
        assert_eq!(keys(&walk_log), HashSet::from(walked.clone()));
        assert_eq!(WALK_READS.load(Ordering::Relaxed), walked.len());
        assert_eq!(COMPILE_READS.load(Ordering::Relaxed), 0);
        assert_eq!(server.accept().unwrap_err().kind(), ErrorKind::WouldBlock);

        let serve = std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(5);
            while Instant::now() < end {
                match server.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        stream
                            .set_write_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        let mut head = [0; 4];
                        stream.read_exact(&mut head).unwrap();
                        assert_eq!(&head, b"GET ");
                        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 7\r\n\r\n{\"n\":3}").unwrap();
                        return (server, 1);
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("test server could not accept a request: {error}"),
                }
            }
            (server, 0)
        });
        let reads = Arc::new(reads);
        let result = super::super::compile_pinned_to_content(
            || {
                Ok(NativeFs::new()
                    .with_read_log(Arc::clone(&compile_log))
                    .with_read_admission(Arc::clone(&reads)))
            },
            &entry,
            None,
            true,
            mds::CompileOptions::default(),
            Some(&net),
            None,
        );
        let (server, request_count) = serve.join().unwrap();
        assert_eq!(request_count, 1, "control: compile sends the request");
        assert_eq!(server.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
        assert_eq!(result.unwrap().content, "rule 2 3\n");
        let mut compiled = HashSet::from(walked);
        compiled.insert("data.json".into());
        assert_eq!(keys(&compile_log), compiled);
        // The compile reads each input in the request round and again after the response.
        assert_eq!(COMPILE_READS.load(Ordering::Relaxed), 2 * compiled.len());
        assert_eq!(WALK_READS.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn a_panicked_walk_returns_no_read_record() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("main.mds");
        std::fs::write(&source, "Hello\n").unwrap();
        assert!(walk(&source).1.is_ok(), "control: the source is readable");
        let log = mds::ReadLog::with_digest(|_| panic!("digest failed"));
        let fs = NativeFs::new().with_read_log(std::sync::Arc::new(log));
        assert!(walk_read_set(fs, &source, None, None).is_err());
    }

    #[test]
    fn a_refused_union_keeps_its_old_paths_at_either_cap() {
        let dir = tempfile::tempdir().unwrap();
        let records = ["one.mds", "two.mds"].map(|name| {
            let path = dir.path().join(name);
            std::fs::write(&path, "Hello\n").unwrap();
            let (set, result) = walk(&path);
            result.unwrap();
            set
        });
        let bytes: usize = records[0].modules().map(str::len).sum();
        for (count_cap, byte_cap) in [(1, 2 * bytes), (2, 2 * bytes - 1)] {
            let mut run = PageReadSet::new();
            run.merge_capped(&records[0], count_cap, byte_cap).unwrap();
            let error = run
                .merge_capped(&records[1], count_cap, byte_cap)
                .unwrap_err();
            assert_eq!(error.serialize().code, "mds::resource_limit");
            assert!(run.modules().eq(records[0].modules()));
        }
        let mut run = PageReadSet::new();
        for record in &records {
            run.merge_capped(record, 2, 2 * bytes).unwrap();
        }
        assert_eq!(run.modules().count(), 2);
    }

    #[test]
    fn held_bytes_pass_at_the_cap_and_fail_one_byte_over() {
        let text = "---\ntype: mds\n---\nGenerated\n";
        let target = WriteTarget::as_typed(PathBuf::from("generated.md"));
        let mut held = HeldModules::default();
        let remaining = MAX_RUN_HELD_OUTPUT_BYTES - text.len();
        let hold = |held: &mut HeldModules, sidecar_bytes| {
            held.hold_module("generated.md".into(), &target, text.into(), sidecar_bytes)
        };
        let error = hold(&mut held, remaining + 1).unwrap_err();
        assert_eq!(error.serialize().code, "mds::resource_limit");
        assert!(held.take_module_text("generated.md").is_none());
        hold(&mut held, remaining).unwrap();
        assert_eq!(held.take_module_text("generated.md").as_deref(), Some(text));
    }

    #[test]
    fn rule_three_checks_each_path_once_even_when_two_sources_read_it() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("a.mds");
        let page = dir.path().join("page.md");
        std::fs::write(dir.path().join(".mdsroot"), "").unwrap();
        std::fs::write(&source, "@import \"./page.md\" as p\n").unwrap();
        std::fs::write(&page, "---\ntype: Rule\n---\nText\n").unwrap();
        let (reads, result) = walk(&source);
        result.unwrap();
        let mut run = PageReadSet::new();
        merge_run_reads(&mut run, &reads).unwrap();
        merge_run_reads(&mut run, &reads).unwrap();
        let mut looked = HashSet::new();
        let roots = RootPaths::as_typed(dir.path());
        let protected = ProtectedPaths::look_up_run_reads(&run, roots, |path| {
            assert!(
                looked.insert(path.to_path_buf()),
                "looked twice at {path:?}"
            );
            look_up_path(path)
        })
        .unwrap();
        assert_eq!(looked.len(), 2, "the page and the absent root index");
        let mut count = 0;
        let outcome = protected.check_target_with(&WriteTarget::as_typed(page), |path| {
            count += 1;
            look_up_path(path)
        });
        assert_eq!(count, 1);
        assert_eq!(outcome.unwrap_err().serialize().code, "mds::io");
    }

    #[test]
    fn rule_three_refuses_a_case_variant_of_an_absent_index() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("main.mds");
        let bundle = dir.path().join("kb");
        std::fs::write(dir.path().join(".mdsroot"), "").unwrap();
        std::fs::create_dir(&bundle).unwrap();
        std::fs::write(bundle.join("rule.md"), "---\ntype: Rule\n---\nText\n").unwrap();
        std::fs::write(&source, "@import \"./kb/rule.md\" as p\n").unwrap();
        let (reads, result) = walk(&source);
        result.unwrap();
        let index = bundle.canonicalize().unwrap().join("index.md");
        assert!(reads.absent_probes().any(|key| Path::new(key) == index));

        let protected =
            ProtectedPaths::from_run_reads(&reads, RootPaths::as_typed(dir.path())).unwrap();
        let variant = WriteTarget::as_typed(bundle.join("Index.md"));
        assert!(!variant.path.try_exists().unwrap());
        assert!(
            protected.check_run_target(&variant).is_err_and(|error| {
                error.serialize().code == "mds::io"
                    && error
                        .to_string()
                        .contains("refusing to replace a file this run reads")
            }),
            "a case variant of an absent index must be refused"
        );
        let other = WriteTarget::as_typed(bundle.join("other.md"));
        assert!(protected.check_run_target(&other).is_ok());
    }

    #[test]
    fn proof_needs_each_absent_probe_and_refuses_a_failed_walk() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("main.mds");
        std::fs::write(dir.path().join(".mdsroot"), "").unwrap();
        std::fs::write(dir.path().join("page.md"), "---\ntype: Rule\n---\nText\n").unwrap();
        std::fs::write(&source, "@import \"./page.md\" as p\n").unwrap();
        let proof = walk(&source);
        proof.1.as_ref().unwrap();
        assert_eq!(proof.0.absent_probes().count(), 1);
        assert!(ProofBoundary::from_run_reads(&proof.0)
            .check_proof(&proof)
            .is_ok());
        let mut boundary = ProofBoundary::from_run_reads(&proof.0);
        boundary.absent.clear();
        assert!(
            boundary.check_proof(&proof).is_err(),
            "only the absent probe is unproved"
        );
        std::fs::write(&source, "@import \"./missing.mds\" as m\n").unwrap();
        let failed = walk(&source);
        assert_eq!(failed.0.failed_attempts().count(), 1);
        assert!(ProofBoundary::from_run_reads(&failed.0)
            .check_proof(&failed)
            .is_err());
        let attempt_only = (failed.0, Ok(()));
        let boundary = ProofBoundary::from_run_reads(&proof.0);
        assert!(boundary.check_proof(&attempt_only).is_err());
    }
}
