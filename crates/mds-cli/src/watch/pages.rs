//! Read-time observations for page inputs. The session's merged baseline is not proof
//! that each importer read the version on disk when its directory watch was armed.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::{graph_key, graph_keys, watch_parent_key, FileStamp, StampMap};
use crate::build::CompileOutput;

mod collections;
use collections::Collections;

pub(super) type ListingFailure = (PathBuf, String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Observation {
    Absent,
    Present(FileStamp),
    OtherFileType,
    Fault(ErrorKind),
}

impl Observation {
    fn look(path: &Path, check_read_access: bool) -> Self {
        let metadata = std::fs::symlink_metadata(path).and_then(|meta| {
            // A stat can succeed for a file the compiler cannot read. Check access only
            // after a compiler I/O error or when checking if a known fault persists.
            if check_read_access && meta.is_file() {
                check_readable(path)?;
            }
            Ok(meta)
        });
        match metadata {
            Ok(meta) if meta.is_file() => Self::Present((meta.modified().ok(), Some(meta.len()))),
            Ok(_) => Self::OtherFileType,
            Err(e) => match e.kind() {
                ErrorKind::NotFound | ErrorKind::NotADirectory => Self::Absent,
                kind => Self::Fault(kind),
            },
        }
    }
}

#[cfg(unix)]
fn check_readable(path: &Path) -> std::io::Result<()> {
    use rustix::fs::{accessat, Access, AtFlags, CWD};

    accessat(CWD, path, Access::READ_OK, AtFlags::EACCESS).map_err(Into::into)
}

#[cfg(windows)]
fn check_readable(path: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    std::fs::File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map(drop)
}

/// The dependencies and absent probes of one successful native compile, as watch keys.
#[derive(Debug, Default)]
pub(super) struct WatchInputs {
    pub(super) deps: Vec<PathBuf>,
    pub(super) pages: PageWatch,
}

impl WatchInputs {
    pub(super) fn from_compile(compiled: &CompileOutput, reads: &mds::ReadLog) -> Self {
        if compiled.pages.is_empty()
            && compiled.watch_paths.is_empty()
            && compiled.dependency_dirs.is_empty()
        {
            return Self {
                deps: graph_keys(&compiled.dependencies),
                pages: PageWatch::default(),
            };
        }
        let pages: HashSet<&str> = compiled
            .pages
            .iter()
            .map(|page| page.path.as_str())
            .collect();
        let mut result = Self::default();
        result
            .deps
            .reserve(compiled.dependencies.len() + compiled.watch_paths.len());
        for dep in &compiled.dependencies {
            let path = Path::new(dep);
            if pages.contains(dep.as_str())
                || ((!pages.is_empty() || !compiled.dependency_dirs.is_empty())
                    && path
                        .file_name()
                        .is_some_and(|name| name.eq_ignore_ascii_case("index.md")))
            {
                let read_key = page_read_key(dep);
                let key = PathBuf::from(read_key.as_ref());
                if let Some((mtime, size)) = reads.stamp(&read_key) {
                    result.pages.paths.insert(
                        key.clone(),
                        TrackedInput::new(Observation::Present((mtime, Some(size)))),
                    );
                }
                result.deps.push(key);
            } else {
                result.deps.push(graph_key(path));
            }
        }
        for probe in &compiled.watch_paths {
            let key = PathBuf::from(page_read_key(probe).as_ref());
            result
                .pages
                .paths
                .entry(key.clone())
                .or_insert_with(|| TrackedInput::new(Observation::Absent));
            result.deps.push(key);
        }
        for dir in &compiled.dependency_dirs {
            let path = PathBuf::from(page_read_key(dir.path()).as_ref());
            // Candidates that did not become page values still have read stamps.
            for name in dir.names() {
                let key = path.join(name);
                if let Some((mtime, size)) = key.to_str().and_then(|key| reads.stamp(key)) {
                    if !result.pages.contains(&key) {
                        result.pages.paths.insert(
                            key.clone(),
                            TrackedInput::new(Observation::Present((mtime, Some(size)))),
                        );
                        result.deps.push(key);
                    }
                }
            }
            result.pages.collections.remember_listing(path, dir.names());
        }
        result
    }
}

// The compiler already resolved the parent. Do not resolve the path again: it can now
// name a different file, or no file. Restore the Windows prefix of the read-log key.
#[cfg(not(windows))]
fn page_read_key(path: &str) -> Cow<'_, str> {
    Cow::Borrowed(path)
}

#[cfg(windows)]
fn page_read_key(path: &str) -> Cow<'_, str> {
    use std::path::{Component, Prefix};

    match Path::new(path).components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) => Cow::Owned(format!(r"\\?\{path}")),
            Prefix::UNC(..) => Cow::Owned(format!(r"\\?\UNC\{}", &path[2..])),
            _ => Cow::Borrowed(path),
        },
        _ => Cow::Borrowed(path),
    }
}

#[derive(Debug)]
struct TrackedInput {
    read: Observation,
    seen: Observation,
}

impl TrackedInput {
    fn new(read: Observation) -> Self {
        Self { read, seen: read }
    }
}

/// One importer's last read observations, and the states already reconciled since that
/// read. Keep them on failure so edits can still reach the importer.
#[derive(Debug, Default)]
pub(super) struct PageWatch {
    paths: BTreeMap<PathBuf, TrackedInput>,
    reported_fault: Option<String>,
    collections: Collections,
}

impl PageWatch {
    pub(super) fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.collections.no_directories()
    }

    pub(super) fn from_dir_walk(
        reads: &mds::PageReadSet,
        log: &mds::ReadLog,
        complete: bool,
        failed_listing: Option<&Path>,
    ) -> Self {
        let mut watch = Self {
            collections: Collections::from_preflight(reads, complete),
            ..Self::default()
        };
        for key in reads.pages().chain(reads.indexes()) {
            if let Some((mtime, size)) = log.stamp(key) {
                watch.paths.insert(
                    PathBuf::from(key),
                    TrackedInput::new(Observation::Present((mtime, Some(size)))),
                );
            }
        }
        for key in reads.absent_probes() {
            watch
                .paths
                .insert(PathBuf::from(key), TrackedInput::new(Observation::Absent));
        }
        // A failed directory open can precede the first listing. Watch that
        // directory as a collection, not as a file that bypasses listing checks.
        if let Some(path) = failed_listing {
            watch.collections.track_directory(path.to_path_buf());
        }
        // Watch the real parent of a failed import without following its final link.
        // The read set retains the original route for the run admission.
        for key in reads.failed_attempts() {
            let path = watch_parent_key(Path::new(key));
            if failed_listing == Some(path.as_path()) {
                continue;
            }
            let observed = Observation::look(&path, false);
            watch
                .paths
                .entry(path)
                .or_insert_with(|| TrackedInput::new(observed));
        }
        watch
    }

    pub(super) fn join_dir_observations(&mut self, other: Self) {
        self.collections.extend_new(other.collections);
        for (path, input) in other.paths {
            self.paths.entry(path).or_insert(input);
        }
    }

    pub(super) fn contains(&self, path: &Path) -> bool {
        self.paths.contains_key(path)
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.paths.keys()
    }

    pub(super) fn collection_dirs(&self) -> impl Iterator<Item = &PathBuf> {
        self.collections.paths()
    }

    pub(super) fn track_failed_walk(&mut self, reads: &mds::ReadLog) {
        for path in reads.listed_directories() {
            self.collections.track_directory(path);
        }
    }

    pub(super) fn collection_event<'a>(
        &mut self,
        paths: impl IntoIterator<Item = &'a PathBuf>,
        rescan: bool,
    ) -> bool {
        if rescan || paths.into_iter().any(|path| self.collections.touches(path)) {
            self.collections.reconcile()
        } else {
            false
        }
    }

    pub(super) fn seed(&self, baseline: &mut StampMap) {
        for (path, observed) in &self.paths {
            let stamp = match observed.read {
                Observation::Absent => (None, None),
                Observation::Present(stamp) => stamp,
                Observation::OtherFileType | Observation::Fault(_) => continue,
            };
            baseline.entry(path.clone()).or_insert(stamp);
        }
    }

    /// Compare like states after arming. Consume each change once, including a fault.
    /// A failed compile will retain these states rather than schedule itself again.
    pub(super) fn reconcile(&mut self) -> bool {
        let mut changed = self.collections.reconcile();
        for (path, observed) in &mut self.paths {
            let now = Observation::look(path, matches!(observed.seen, Observation::Fault(_)));
            if observed.seen != now {
                if matches!(observed.seen, Observation::Fault(_)) {
                    self.reported_fault = None;
                }
                observed.seen = now;
                changed = true;
            }
        }
        changed
    }

    pub(super) fn has_reported_listing_fault(&self) -> bool {
        self.collections.has_reported_fault()
    }

    pub(super) fn has_reported_fault(&self) -> bool {
        self.has_reported_listing_fault()
            || (self.reported_fault.is_some()
                && self.paths.iter().any(|(path, input)| {
                    matches!(input.seen, Observation::Fault(_))
                        && input.seen == Observation::look(path, true)
                }))
    }

    /// Keep the compiler's diagnostic and its path formatting. If a known input has a
    /// lookup fault, report the same I/O refusal only once while that fault persists.
    pub(super) fn report_failure(
        &mut self,
        failure: Option<miette::Report>,
        listing_failure: Option<ListingFailure>,
    ) -> Option<miette::Report> {
        let failure = failure?;
        if !matches!(
            failure.downcast_ref::<mds::MdsError>(),
            Some(mds::MdsError::Io { .. } | mds::MdsError::ResourceLimit { .. })
        ) {
            return Some(failure);
        }
        if let Some((path, fault)) = listing_failure {
            return self
                .collections
                .report_fault(&path, fault)
                .then_some(failure);
        }
        let mut fault = false;
        for (path, observed) in &mut self.paths {
            let now = Observation::look(path, true);
            if matches!(observed.seen, Observation::Fault(_)) && observed.seen != now {
                self.reported_fault = None;
            }
            if matches!(now, Observation::Fault(_)) {
                if observed.seen != now {
                    self.reported_fault = None;
                    observed.seen = now;
                }
                fault = true;
            }
        }
        if fault {
            let message = failure.to_string();
            if self.reported_fault.as_deref() == Some(&message) {
                return None;
            }
            self.reported_fault = Some(message);
        } else {
            self.reported_fault = None;
        }
        Some(failure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_probes_schedule_only_after_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.md");
        let mut watch = PageWatch::default();
        watch
            .paths
            .insert(path.clone(), TrackedInput::new(Observation::Absent));
        for _ in 0..3 {
            assert!(!watch.reconcile());
        }
        std::fs::write(&path, "---\n").unwrap();
        assert!(watch.reconcile());
        assert!(!watch.reconcile());
        std::fs::remove_file(path).unwrap();
        assert!(watch.reconcile());
        assert!(!watch.reconcile());
    }
}
