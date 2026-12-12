//! Reconcile collection membership without opening candidate bodies.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::Observation;

use mds::{DirEntry, DirEntryKind, NativeFs, PageReadSet, MAX_PAGE_WALK_ENTRIES};

#[derive(Debug, Default)]
pub(super) struct Collections(BTreeMap<PathBuf, Directory>);

#[derive(Debug, Default)]
struct Directory {
    expected: Option<BTreeSet<OsString>>,
    seen: Option<BTreeMap<OsString, DirEntryKind>>,
    candidate_stamps: BTreeMap<OsString, Observation>,
    absent: bool,
    observed_fault: Option<String>,
    reported_fault: Option<String>,
}

impl Collections {
    pub(super) fn remember_listing(&mut self, path: PathBuf, names: &[String]) {
        self.0.insert(
            path,
            Directory {
                expected: Some(names.iter().map(OsString::from).collect()),
                ..Directory::default()
            },
        );
    }

    pub(super) fn from_preflight(reads: &PageReadSet, complete: bool) -> Self {
        let mut dirs: BTreeMap<_, _> = reads
            .walked_directories()
            .map(|(key, _)| {
                (
                    PathBuf::from(key),
                    Directory {
                        expected: complete.then(BTreeSet::new),
                        ..Directory::default()
                    },
                )
            })
            .collect();
        if complete {
            for key in reads
                .listed_candidates()
                .chain(reads.walked_directories().map(|(key, _)| key))
            {
                let path = Path::new(key);
                if let Some(names) = path
                    .parent()
                    .and_then(|p| dirs.get_mut(p))
                    .and_then(|dir| dir.expected.as_mut())
                {
                    if let Some(name) = path.file_name() {
                        names.insert(name.to_owned());
                    }
                }
            }
        }
        Self(dirs)
    }

    pub(super) fn track_directory(&mut self, path: PathBuf) {
        self.0.entry(path).or_default();
    }

    pub(super) fn extend_new(&mut self, other: Self) {
        for (path, listing) in other.0 {
            self.0.entry(path).or_insert(listing);
        }
    }

    pub(super) fn no_directories(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.0.keys()
    }

    pub(super) fn touches(&self, path: &Path) -> bool {
        self.0.contains_key(path)
            || path
                .parent()
                .is_some_and(|parent| self.0.contains_key(parent))
    }

    /// Share the walk's entry budget across each tree, not across each directory.
    /// A separately declared collection under a skipped name has its own budget.
    pub(super) fn reconcile(&mut self) -> bool {
        let mut changed = false;
        let mut trees = HashMap::new();
        let mut remaining = Vec::new();
        for (path, dir) in &mut self.0 {
            let tree = path
                .parent()
                .and_then(|parent| trees.get(parent))
                .copied()
                .filter(|_| {
                    path.file_name().is_some_and(|name| {
                        DirEntry::new(name, DirEntryKind::Directory).is_page_walk_entry()
                    })
                })
                .unwrap_or_else(|| {
                    remaining.push(Some(MAX_PAGE_WALK_ENTRIES));
                    remaining.len() - 1
                });
            trees.insert(path.as_path(), tree);
            if let Some(budget) = remaining[tree] {
                let (different, left) = dir.compare_listing(path, budget);
                remaining[tree] = left;
                changed |= different;
            }
        }
        changed
    }

    /// Consume the fault that already stopped a rebuild. Leave all successful
    /// listing and candidate observations at their prior baseline.
    pub(super) fn report_fault(&mut self, path: &Path, observation: String) -> bool {
        let dir = self.0.entry(path.to_path_buf()).or_default();
        if dir.reported_fault.as_ref() == Some(&observation) {
            return false;
        }
        dir.reported_fault = Some(observation);
        true
    }

    pub(super) fn has_reported_fault(&self) -> bool {
        self.0.values().any(|dir| dir.reported_fault.is_some())
    }
}

impl Directory {
    fn note_fault(&mut self, observation: String) -> bool {
        let changed = self.observed_fault.as_ref() != Some(&observation)
            && self.reported_fault.as_ref() != Some(&observation);
        self.observed_fault = Some(observation);
        self.absent = false;
        changed
    }

    fn clear_fault(&mut self) -> bool {
        let observed = self.observed_fault.take();
        // A successful watch listing cannot disprove a fault under a different budget.
        if observed.is_some() && observed == self.reported_fault {
            self.reported_fault = None;
            return true;
        }
        false
    }

    fn compare_listing(&mut self, path: &Path, budget: usize) -> (bool, Option<usize>) {
        match NativeFs::observe_page_directory(path, budget) {
            Ok(Some(entries)) => {
                let left = budget - entries.len();
                (self.compare_entries(path, entries), Some(left))
            }
            Ok(None) => {
                let recovered = self.clear_fault();
                let changed =
                    recovered || (!self.absent && (self.expected.is_some() || self.seen.is_some()));
                self.absent = true;
                (changed, Some(budget))
            }
            Err(error) => (self.note_fault(error.to_string()), None),
        }
    }

    fn compare_entries(&mut self, path: &Path, entries: Vec<DirEntry>) -> bool {
        let mut relevant = BTreeSet::new();
        let mut seen = BTreeMap::new();
        let mut stamps = BTreeMap::new();
        for entry in entries {
            if entry.is_page_walk_entry() {
                relevant.insert(entry.name.clone());
                if entry.kind == DirEntryKind::File {
                    stamps.insert(
                        entry.name.clone(),
                        Observation::look(&path.join(&entry.name), false),
                    );
                }
            }
            if !entry.name.as_encoded_bytes().starts_with(b".") {
                seen.insert(entry.name, entry.kind);
            }
        }
        let recovered = self.clear_fault();
        let changed = self
            .expected
            .as_ref()
            .is_some_and(|names| names != &relevant)
            || self.seen.as_ref().is_some_and(|old| {
                old.iter().any(|(name, kind)| match seen.get(name) {
                    None => true,
                    Some(now) => kind != now && relevant.contains(name),
                })
            })
            || self
                .candidate_stamps
                .iter()
                .any(|(name, stamp)| stamps.get(name) != Some(stamp))
            || self.absent
            || recovered;
        self.expected = Some(relevant);
        self.seen = Some(seen);
        self.candidate_stamps = stamps;
        self.absent = false;
        changed
    }
}
