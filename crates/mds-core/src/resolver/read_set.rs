//! The static walk's input record. It survives a refusal of the walk.

use indexmap::IndexMap;

use super::{MdsError, MemBudget, Part};

#[repr(u8)]
pub(super) enum ReadClass {
    Module = 1,
    Page = 2,
    Index = 4,
    AbsentProbe = 8,
    FailedAttempt = 16,
    WalkedDirectory = 32,
    Candidate = 64,
    CollectionRoot = 128,
}

#[derive(Clone, Copy, Default, Debug)]
struct Observation {
    classes: u8,
    entries: usize,
    tree_entries: usize,
}

/// The paths observed by [`crate::page_read_set_native_fs`].
///
/// A path can have more than one class. For example, a bundle index can also
/// be imported as a module. A failed walk may return a partial record. Use its
/// result to decide whether the record can serve as a read admission.
#[non_exhaustive]
#[derive(Debug, Default)]
pub struct PageReadSet {
    paths: IndexMap<String, Observation>,
    path_bytes: usize,
    pending: Option<String>,
    project_root: Option<String>,
}

impl PageReadSet {
    /// An empty read set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The canonical project root of this walk, if available.
    /// Merges do not change this root.
    #[must_use]
    pub fn project_root(&self) -> Option<&str> {
        self.project_root.as_deref()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn record_project_root(&mut self, root: Option<String>) {
        self.project_root = root;
    }

    /// Canonical keys of the entry and the modules read by the walk.
    pub fn modules(&self) -> impl Iterator<Item = &str> {
        self.keys(ReadClass::Module)
    }

    /// Canonical keys of the pages read by the walk.
    pub fn pages(&self) -> impl Iterator<Item = &str> {
        self.keys(ReadClass::Page)
    }

    /// Canonical keys of the bundle-root indexes read by the walk.
    pub fn indexes(&self) -> impl Iterator<Item = &str> {
        self.keys(ReadClass::Index)
    }

    /// Absolute paths of index probes that found no file.
    pub fn absent_probes(&self) -> impl Iterator<Item = &str> {
        self.keys(ReadClass::AbsentProbe)
    }

    /// Canonical directory keys and the number of entries observed in each.
    pub fn walked_directories(&self) -> impl Iterator<Item = (&str, usize)> {
        self.paths.iter().filter_map(|(key, obs)| {
            (obs.classes & ReadClass::WalkedDirectory as u8 != 0)
                .then_some((key.as_str(), obs.entries))
        })
    }

    /// Canonical collection roots and their total entry counts, across all depths.
    pub fn collection_roots(&self) -> impl Iterator<Item = (&str, usize)> {
        self.paths.iter().filter_map(|(key, obs)| {
            (obs.classes & ReadClass::CollectionRoot as u8 != 0)
                .then_some((key.as_str(), obs.tree_entries))
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn complete_collection_root(&mut self, entries: usize) -> Result<(), MdsError> {
        let key = self.pending.take().ok_or_else(MdsError::internal)?;
        let obs = self.record(key, ReadClass::CollectionRoot);
        obs.tree_entries = obs.tree_entries.max(entries);
        Ok(())
    }

    /// Canonical keys of listed page candidates. The walk did not read their bodies.
    pub fn listed_candidates(&self) -> impl Iterator<Item = &str> {
        self.keys(ReadClass::Candidate)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn complete_directory(&mut self, entries: usize) -> Result<(), MdsError> {
        let key = self.pending.take().ok_or_else(MdsError::internal)?;
        let obs = self.record(key, ReadClass::WalkedDirectory);
        obs.entries = obs.entries.max(entries);
        Ok(())
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn admits_listing(&self, key: &str, directory: bool) -> bool {
        let class = if directory {
            ReadClass::WalkedDirectory
        } else {
            ReadClass::Candidate
        };
        self.paths
            .get(key)
            .is_some_and(|obs| obs.classes & class as u8 != 0)
    }

    /// Paths of unsuccessful reads or lookups. A lookup failure can leave a
    /// path that has not been canonicalized.
    pub fn failed_attempts(&self) -> impl Iterator<Item = &str> {
        self.keys(ReadClass::FailedAttempt)
    }

    /// Add the paths and classes from `other`. Each distinct path counts once,
    /// and its size is the number of UTF-8 bytes in its key.
    ///
    /// # Errors
    /// Returns `mds::resource_limit` if the result would exceed either cap.
    /// A refusal leaves this set unchanged.
    pub fn merge_capped(
        &mut self,
        other: &Self,
        max_paths: usize,
        max_path_bytes: usize,
    ) -> Result<(), MdsError> {
        let cap_error = || MdsError::resource_limit("run read set exceeds its path or byte limit");
        let mut paths = self.paths.len();
        let mut bytes = self.path_bytes;
        if paths > max_paths || bytes > max_path_bytes {
            return Err(cap_error());
        }
        for key in other.paths.keys() {
            if !self.paths.contains_key(key) {
                paths = paths
                    .checked_add(1)
                    .filter(|&n| n <= max_paths)
                    .ok_or_else(cap_error)?;
                bytes = bytes
                    .checked_add(key.len())
                    .filter(|&n| n <= max_path_bytes)
                    .ok_or_else(cap_error)?;
            }
        }
        for (key, &observation) in &other.paths {
            if let Some(current) = self.paths.get_mut(key) {
                current.classes |= observation.classes;
                current.entries = current.entries.max(observation.entries);
                current.tree_entries = current.tree_entries.max(observation.tree_entries);
            } else {
                self.paths.insert(key.clone(), observation);
            }
        }
        self.path_bytes = bytes;
        Ok(())
    }

    pub(crate) fn admits(&self, key: &str) -> bool {
        let admitted = ReadClass::Module as u8 | ReadClass::Page as u8 | ReadClass::Index as u8;
        self.paths
            .get(key)
            .is_some_and(|observation| observation.classes & admitted != 0)
    }

    fn keys(&self, class: ReadClass) -> impl Iterator<Item = &str> {
        let mask = class as u8;
        self.paths.iter().filter_map(move |(key, observation)| {
            (observation.classes & mask != 0).then_some(key.as_str())
        })
    }

    // A failed lookup must keep the route from its module, not from the CLI's cwd.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn start_in_dir(
        &mut self,
        dir: &str,
        relative: &str,
        mem: &mut MemBudget,
    ) -> Result<(), MdsError> {
        let written = std::path::Path::new(dir).join(relative);
        let written: std::path::PathBuf = written.components().collect();
        self.start(written.to_str().ok_or_else(MdsError::internal)?, mem)
    }

    pub(super) fn start(&mut self, key: &str, mem: &mut MemBudget) -> Result<(), MdsError> {
        if self.pending.as_deref() != Some(key) {
            // Charge the key and its possible slot before the lookup or read.
            mem.charge(
                Part::Buffers,
                key.len()
                    .checked_add(2 * size_of::<(String, Observation)>()),
            )?;
            self.pending = Some(key.to_owned());
        }
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn clear_attempt(&mut self) {
        self.pending = None;
    }

    pub(super) fn complete(&mut self, class: ReadClass) -> Result<(), MdsError> {
        let key = self.pending.take().ok_or_else(MdsError::internal)?;
        self.record(key, class);
        Ok(())
    }

    #[cfg(any(test, not(target_arch = "wasm32")))]
    pub(crate) fn finish_walk(&mut self, result: Result<(), MdsError>) -> Result<(), MdsError> {
        if let Some(key) = self.pending.take() {
            self.record(key, ReadClass::FailedAttempt);
            // A successful walk cannot leave a read or lookup incomplete.
            result?;
            return Err(MdsError::internal());
        }
        result
    }

    fn record(&mut self, key: String, class: ReadClass) -> &mut Observation {
        use indexmap::map::Entry;

        let obs = match self.paths.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                // Each stored key owns its bytes, so this sum fits in usize.
                self.path_bytes += entry.key().len();
                entry.insert(Observation::default())
            }
        };
        obs.classes |= class as u8;
        obs
    }
}

// A WASM walk cannot record native read observations.
#[cfg(not(target_arch = "wasm32"))]
pub(super) type SetRef<'a> = &'a mut PageReadSet;

#[cfg(target_arch = "wasm32")]
#[allow(dead_code, reason = "the variant cannot be constructed")]
pub(super) enum SetRef<'a> {
    Never(
        std::convert::Infallible,
        std::marker::PhantomData<&'a mut PageReadSet>,
    ),
}

#[cfg(target_arch = "wasm32")]
impl SetRef<'_> {
    fn never(&self) -> ! {
        match *self {
            Self::Never(never, _) => match never {},
        }
    }

    pub(super) fn start(&mut self, _: &str, _: &mut MemBudget) -> Result<(), MdsError> {
        self.never()
    }

    pub(super) fn start_in_dir(
        &mut self,
        _: &str,
        _: &str,
        _: &mut MemBudget,
    ) -> Result<(), MdsError> {
        self.never()
    }

    pub(super) fn clear_attempt(&mut self) {
        self.never()
    }

    pub(super) fn complete_directory(&mut self, _: usize) -> Result<(), MdsError> {
        self.never()
    }

    pub(super) fn complete(&mut self, _: ReadClass) -> Result<(), MdsError> {
        self.never()
    }
}

// Share bundle-root probes with the native walk without a read set on WASM.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn lend<'s>(slot: &'s mut Option<SetRef<'_>>) -> Option<&'s mut PageReadSet> {
    slot.as_deref_mut()
}

#[cfg(target_arch = "wasm32")]
pub(super) fn lend<'s>(_: &'s mut Option<SetRef<'_>>) -> Option<&'s mut PageReadSet> {
    None
}
