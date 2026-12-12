//! Lossless directory entries and the bounded virtual directory view.

use super::*;
use std::ffi::OsString;

#[cfg(any(unix, windows))]
mod native;
#[cfg(any(unix, windows))]
pub(super) use native::{file_identity, Identity, ListingPins};

/// The kind of a directory entry, without following links.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirEntryKind {
    /// A regular file.
    File,
    /// A directory.
    Directory,
    /// A link, including a Windows reparse point.
    Symlink,
    /// An entry that is not a regular file, directory or link.
    Other,
}

/// One immediate child returned by [`FileSystem::list_dir`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    /// The unmodified file name, not a full path.
    pub name: OsString,
    /// The kind at the time of the listing.
    pub kind: DirEntryKind,
}

impl DirEntry {
    /// Create an entry from its raw name and kind.
    #[must_use]
    pub fn new(name: impl Into<OsString>, kind: DirEntryKind) -> Self {
        Self {
            name: name.into(),
            kind,
        }
    }
}

pub(super) fn unsupported() -> MdsError {
    MdsError::io("this file system does not list directories")
}

fn too_many_entries(display: &str, budget: usize) -> MdsError {
    MdsError::resource_limit(format!(
        "directory exceeds remaining page walk entry budget ({budget}): {}",
        crate::escape_path_for_message(display),
    ))
}

fn not_a_collection_dir(shown: &str) -> MdsError {
    MdsError::data(
        shown,
        None,
        None,
        "collection path is not a directory",
        None,
    )
}

fn validate_relative(relative: &str) -> Result<(), MdsError> {
    validate_entry_path(relative)?;
    check_segment_count(relative)?;
    if !matches!(
        Path::new(relative).components().next(),
        Some(Component::CurDir | Component::ParentDir)
    ) {
        return Err(MdsError::io(format!(
            "collection path must be relative: {}",
            crate::escape_path_for_message(relative),
        )));
    }
    Ok(())
}

impl VirtualFs {
    pub(super) fn normalize_virtual_list_dir(
        &self,
        dir: &str,
        relative: &str,
    ) -> Result<String, MdsError> {
        validate_relative(relative)?;
        reject_forbidden_path_chars("directory key", dir)?;
        let segments = dir.split('/').filter(|s| !s.is_empty()).collect();
        let key = resolve_relative_segments(segments, relative, true)?;
        if self.modules.contains_key(&key) {
            return Err(not_a_collection_dir(relative));
        }
        if !key.is_empty()
            && !self
                .modules
                .keys()
                .any(|file| Self::directory_suffix(file, &key).is_some())
        {
            return Err(MdsError::file_not_found(relative));
        }
        Ok(key)
    }

    fn directory_suffix<'a>(file: &'a str, dir: &str) -> Option<&'a str> {
        if dir.is_empty() {
            Some(file)
        } else {
            file.strip_prefix(dir)?.strip_prefix('/')
        }
    }

    pub(super) fn list_virtual_dir(
        &self,
        dir: &str,
        budget: usize,
    ) -> Result<Vec<DirEntry>, MdsError> {
        reject_forbidden_path_chars("directory key", dir)?;
        if !dir.is_empty() && module_key_violation(dir).is_some() {
            return Err(not_resolved(dir));
        }
        if self.modules.contains_key(dir) {
            return Err(not_a_directory(dir));
        }
        let mut unique = HashMap::new();
        for suffix in self
            .modules
            .keys()
            .filter_map(|file| Self::directory_suffix(file, dir))
        {
            let (name, kind) = match suffix.split_once('/') {
                Some((name, _)) => (name, DirEntryKind::Directory),
                None => (suffix, DirEntryKind::File),
            };
            let full = unique.len() == budget;
            match unique.entry(name) {
                std::collections::hash_map::Entry::Occupied(entry) => {
                    if *entry.get() != kind {
                        return Err(MdsError::io(format!(
                            "virtual entry is both a file and a directory: {}",
                            crate::escape_path_for_message(name),
                        )));
                    }
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    if full {
                        return Err(too_many_entries(dir, budget));
                    }
                    entry.insert(kind);
                }
            }
        }
        if unique.is_empty() && !dir.is_empty() {
            return Err(MdsError::file_not_found(dir));
        }
        Ok(unique
            .into_iter()
            .map(|(name, kind)| DirEntry::new(name, kind))
            .collect())
    }

    pub(super) fn verify_virtual_listed(&self, dir: &str, name: &str) -> Result<String, MdsError> {
        if name.contains('/') || name.is_empty() || matches!(name, "." | "..") {
            return Err(not_resolved(name));
        }
        let key = if dir.is_empty() {
            name.to_owned()
        } else {
            format!("{dir}/{name}")
        };
        if module_key_violation(&key).is_some() || !self.modules.contains_key(&key) {
            return Err(not_resolved(&key));
        }
        Ok(key)
    }
}
