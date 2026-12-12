//! Native directory records for build and watch consumers.

use crate::evaluator::budget::MemBudget;
use crate::MdsError;

#[cfg(not(target_arch = "wasm32"))]
use crate::{evaluator::budget::Part, MAX_PAGE_WALK_ENTRIES};
#[cfg(not(target_arch = "wasm32"))]
use indexmap::IndexMap;

/// A directory entered by a page collection walk.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDir {
    path: String,
    names: Vec<String>,
    #[cfg(not(target_arch = "wasm32"))]
    collection_entries: Option<usize>,
}

impl DependencyDir {
    /// Create a directory record from its dependency path and sorted names.
    #[must_use]
    pub fn new(path: String, names: Vec<String>) -> Self {
        Self {
            path,
            names,
            #[cfg(not(target_arch = "wasm32"))]
            collection_entries: None,
        }
    }

    /// The total number of children listed in this tree, if a collection starts here.
    /// This count includes assets, skipped names and every entered subdirectory's children.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn collection_entries(&self) -> Option<usize> {
        self.collection_entries
    }

    /// The directory path, in the same form as [`crate::CompileResult::dependencies`].
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The sorted names that the walk would read or enter, as listed.
    #[must_use]
    pub fn names(&self) -> &[String] {
        &self.names
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct DirectoryObservation {
    names: Vec<String>,
    collection_entries: Option<usize>,
}

/// Observations from one walk, in postorder.
#[derive(Default)]
pub(crate) struct WalkDirectories {
    #[cfg(not(target_arch = "wasm32"))]
    entries: Vec<(String, Vec<String>)>,
    #[cfg(not(target_arch = "wasm32"))]
    collection_entries: usize,
}

impl WalkDirectories {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn record(
        &mut self,
        dir: &str,
        names: Vec<String>,
        at_root: bool,
        remaining: usize,
        mem: &mut MemBudget,
    ) -> Result<(), MdsError> {
        mem.charge(
            Part::Temp,
            dir.len()
                .checked_add(2 * size_of::<(String, Vec<String>)>()),
        )?;
        self.entries.push((dir.to_owned(), names));
        if at_root {
            self.collection_entries = MAX_PAGE_WALK_ENTRIES - remaining;
        }
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(crate) fn record(
        &mut self,
        _: &str,
        _: Vec<String>,
        _: bool,
        _: usize,
        _: &mut MemBudget,
    ) -> Result<(), MdsError> {
        Ok(())
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.entries
            .iter()
            .map(|(dir, names)| (dir.as_str(), names.as_slice()))
    }
}

/// Directory observations from all walks in one compile.
#[derive(Default)]
pub(crate) struct WalkedDirectories {
    #[cfg(not(target_arch = "wasm32"))]
    entries: IndexMap<String, DirectoryObservation>,
}

impl WalkedDirectories {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn merge(
        &mut self,
        walk: WalkDirectories,
        mem: &mut MemBudget,
    ) -> Result<(), MdsError> {
        let total = walk.entries.len();
        for (index, (dir, names)) in walk.entries.into_iter().enumerate() {
            // The root comes last in postorder.
            let collection_entries = (index + 1 == total).then_some(walk.collection_entries);
            if let Some(prior) = self.entries.get_mut(&dir) {
                // Keep the first names, even if another walk starts here.
                prior.collection_entries = prior.collection_entries.max(collection_entries);
            } else {
                let bytes = dir
                    .len()
                    .checked_add(2 * size_of::<(String, DirectoryObservation)>())
                    .and_then(|base| {
                        names.iter().try_fold(base, |bytes, name| {
                            bytes
                                .checked_add(name.len())?
                                .checked_add(2 * size_of::<String>())
                        })
                    });
                mem.charge(Part::Buffers, bytes)?;
                self.entries.insert(
                    dir,
                    DirectoryObservation {
                        names,
                        collection_entries,
                    },
                );
            }
        }
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(crate) fn merge(&mut self, _: WalkDirectories, _: &mut MemBudget) -> Result<(), MdsError> {
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn take(&mut self, path_form: fn(&str) -> String) -> Vec<DependencyDir> {
        std::mem::take(&mut self.entries)
            .into_iter()
            .map(|(dir, observation)| DependencyDir {
                path: path_form(&dir),
                names: observation.names,
                collection_entries: observation.collection_entries,
            })
            .collect()
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(crate) fn take(&mut self, _: fn(&str) -> String) -> Vec<DependencyDir> {
        Vec::new()
    }
}
