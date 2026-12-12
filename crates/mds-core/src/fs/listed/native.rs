//! Native listing pins. A path names a handle; only the verified handle grants access.

use super::{not_a_collection_dir, too_many_entries, validate_relative, DirEntry, DirEntryKind};
use crate::fs::{
    checked_text, file_changed, file_too_large, key_of, not_resolved, read_error,
    read_opened_capped, validate_entry_path, Capped, NativeFs,
};
use crate::limits::{MAX_COMPILE_MEMORY, MAX_FILE_SIZE, MAX_PAGE_WALK_ENTRIES};
use crate::MdsError;
use std::collections::{hash_map::Entry, HashMap};
use std::fs::{File, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

pub(in crate::fs) use platform::file_identity;
pub(in crate::fs) type Identity = (u64, u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pin {
    id: Identity,
    kind: DirEntryKind,
}

type Listing = Vec<(DirEntry, Option<Pin>)>;

enum ListingError {
    Io(io::Error),
    Budget(usize),
}

impl ListingError {
    fn diagnostic(&self, display: &str) -> MdsError {
        match self {
            Self::Io(error) => read_error(display, error),
            Self::Budget(budget) => too_many_entries(display, *budget),
        }
    }
}

fn listing_label(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(".")
}

// Per NativeFs, separate from the compile memory budget. Count encoded path
// bytes and the stored (PathBuf, Pin) values, not hash table overhead.
const MAX_LISTING_PIN_BYTES: usize = MAX_COMPILE_MEMORY;

#[derive(Debug, Default)]
pub(in crate::fs) struct ListingPins {
    paths: HashMap<PathBuf, Pin>,
    bytes: usize,
}

impl ListingPins {
    fn install(
        &mut self,
        entries: impl IntoIterator<Item = Result<(PathBuf, Pin), MdsError>>,
        display: &str,
    ) -> Result<(), MdsError> {
        let mut added = HashMap::new();
        let mut bytes = self.bytes;
        for entry in entries {
            let (path, pin) = entry?;
            if let Some(prior) = self.paths.get(&path) {
                if *prior != pin {
                    return Err(file_changed(display));
                }
                continue;
            }
            let cost = path.as_os_str().len() + std::mem::size_of::<(PathBuf, Pin)>();
            match added.entry(path) {
                Entry::Occupied(_) => return Err(file_changed(display)),
                Entry::Vacant(slot) => {
                    bytes = bytes.saturating_add(cost);
                    if bytes > MAX_LISTING_PIN_BYTES {
                        return Err(MdsError::resource_limit(
                            "directory listing pins exceed memory limit",
                        ));
                    }
                    slot.insert(pin);
                }
            }
        }
        self.paths.extend(added);
        self.bytes = bytes;
        Ok(())
    }

    fn get(&self, path: &Path, kind: DirEntryKind, display: &str) -> Result<Identity, MdsError> {
        self.paths
            .get(path)
            .filter(|pin| pin.kind == kind)
            .map(|pin| pin.id)
            .ok_or_else(|| not_resolved(display))
    }
}

// Store only paths made by appending an exact single component, never a spelling
// that Windows or Path::join could resolve as a different path or alternate stream.
fn is_component(path: &Path) -> bool {
    let mut components = path.components();
    matches!(components.next(), Some(Component::Normal(name)) if name == path.as_os_str())
        && components.next().is_none()
        && !(cfg!(windows) && path.as_os_str().as_encoded_bytes().contains(&b':'))
}

impl NativeFs {
    fn listing_failure(&self, path: &Path, display: &str, error: ListingError) -> MdsError {
        if let Some(log) = &self.read_log {
            let mut fault = log
                .listing_fault
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *fault = Some((
                path.to_owned(),
                error.diagnostic(listing_label(path)).to_string(),
            ));
        }
        error.diagnostic(display)
    }

    fn listing_open_failure(&self, path: &Path, display: &str, error: io::Error) -> MdsError {
        if error.kind() == io::ErrorKind::NotFound {
            // The directory observer treats a missing directory as absent.
            return read_error(display, error);
        }
        self.listing_failure(path, display, ListingError::Io(error))
    }

    /// Observe names and kinds in a previously walked canonical directory.
    /// This opens no candidate file and follows no links along the directory path.
    ///
    /// # Errors
    /// Returns an error if the directory cannot be listed within the entry budget.
    pub fn observe_page_directory(
        path: &Path,
        budget: usize,
    ) -> Result<Option<Vec<DirEntry>>, MdsError> {
        let display = listing_label(path);
        let key = path.to_str().ok_or_else(|| not_resolved(display))?;
        crate::fs::reject_forbidden_in_path(path, display)?;
        crate::fs::check_segment_count_named(key, display)?;
        let (file, id) = match platform::open_canonical_directory(path) {
            Ok(opened) => opened,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(read_error(display, error)),
        };
        platform::enumerate(file, id, budget.min(MAX_PAGE_WALK_ENTRIES))
            .map(|entries| Some(entries.into_iter().map(|(entry, _)| entry).collect()))
            .map_err(|error| error.diagnostic(display))
    }

    pub(in crate::fs) fn normalize_native_list_dir(
        &self,
        dir: &str,
        relative: &str,
    ) -> Result<String, MdsError> {
        let (path, canonical, key) = self.collection_dir_key(dir, relative, true)?;
        // Open the original spelling without following the final component, then
        // prove that its canonical key still names the same opened directory.
        crate::fs::check_segment_count_named(&key, relative)?;
        let open_error = |error| self.listing_open_failure(&canonical, relative, error);
        let (_, id) = platform::open_directory(&path).map_err(open_error)?;
        let (_, canonical_id) =
            platform::open_canonical_directory(&canonical).map_err(open_error)?;
        if id != canonical_id {
            return Err(file_changed(relative));
        }
        self.listing_pins
            .lock()
            .map_err(|_| not_resolved(relative))?
            .install(
                [Ok((
                    canonical,
                    Pin {
                        id,
                        kind: DirEntryKind::Directory,
                    },
                ))],
                relative,
            )?;
        Ok(key)
    }

    fn check_listing_root(&self, path: &Path, display: &str) -> Result<(), MdsError> {
        if self
            .root_dir
            .get()
            .is_none_or(|root| !path.starts_with(root))
        {
            return Err(not_resolved(display));
        }
        Ok(())
    }

    pub(in crate::fs) fn normalize_native_bundle_root(
        &self,
        dir: &str,
        relative: &str,
    ) -> Result<String, MdsError> {
        self.collection_dir_key(dir, relative, false)
            .map(|(_, _, key)| key)
    }

    fn collection_dir_key(
        &self,
        dir: &str,
        relative: &str,
        walked: bool,
    ) -> Result<(PathBuf, PathBuf, String), MdsError> {
        validate_entry_path(dir)?;
        validate_relative(relative)?;
        let path: PathBuf = Path::new(dir).join(relative).components().collect();
        let canonical = if path.file_name().is_some() {
            Self::check_symlink_named(&path, relative)?
        } else {
            path.canonicalize()
                .map_err(|e| Self::lookup_error(relative, e))?
        };
        crate::fs::reject_forbidden_in_path(&canonical, relative)?;
        let key = key_of(&canonical, relative)?;
        self.check_listing_root(&canonical, relative)?;
        if walked {
            self.check_listing_admission(&key, relative, true)?;
        }
        let metadata =
            std::fs::symlink_metadata(&canonical).map_err(|e| Self::lookup_error(relative, e))?;
        if !metadata.is_dir() {
            return Err(not_a_collection_dir(relative));
        }
        Ok((path, canonical, key))
    }

    fn check_listing_admission(
        &self,
        key: &str,
        display: &str,
        directory: bool,
    ) -> Result<(), MdsError> {
        if self
            .read_admission
            .as_ref()
            .is_some_and(|set| !set.admits_listing(key, directory))
        {
            return Err(MdsError::io(format!(
                "cannot access {}: the read set changed during the run",
                crate::escape_path_for_message(display),
            )));
        }
        Ok(())
    }

    fn open_pinned_directory(
        &self,
        path: &Path,
        display: &str,
    ) -> Result<(File, Identity), MdsError> {
        self.check_listing_root(path, display)?;
        let expected = self
            .listing_pins
            .lock()
            .map_err(|_| not_resolved(display))?
            .get(path, DirEntryKind::Directory, display)?;
        let (file, opened) = platform::open_canonical_directory(path)
            .map_err(|error| self.listing_open_failure(path, display, error))?;
        if opened != expected {
            return Err(file_changed(display));
        }
        Ok((file, opened))
    }

    pub(in crate::fs) fn list_native_dir(
        &self,
        dir: &str,
        budget: usize,
    ) -> Result<Vec<DirEntry>, MdsError> {
        self.list_after_open(dir, budget, || {})
    }

    fn list_after_open(
        &self,
        dir: &str,
        budget: usize,
        after_open: impl FnOnce(),
    ) -> Result<Vec<DirEntry>, MdsError> {
        let path = Path::new(dir);
        validate_entry_path(dir)?;
        let display = self.display_of(path);
        self.check_listing_admission(dir, &display, true)?;
        crate::fs::check_segment_count_named(dir, &display)?;
        let (file, id) = self.open_pinned_directory(path, &display)?;
        after_open();
        let entries = platform::enumerate(file, id, budget.min(MAX_PAGE_WALK_ENTRIES))
            .map_err(|error| self.listing_failure(path, &display, error))?;
        let children = entries.iter().filter_map(|(entry, pin)| {
            pin.map(|pin| {
                let name = Path::new(&entry.name);
                if !is_component(name) {
                    return Err(file_changed(&display));
                }
                Ok((path.join(name), pin))
            })
        });
        self.listing_pins
            .lock()
            .map_err(|_| not_resolved(&display))?
            .install(children, &display)?;
        if let Some(log) = &self.read_log {
            log.listed_directories
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(path.to_owned());
        }
        Ok(entries.into_iter().map(|(entry, _)| entry).collect())
    }

    fn open_listed(
        &self,
        dir: &str,
        name: &str,
    ) -> Result<(String, File, Metadata, Identity), MdsError> {
        validate_entry_path(dir)?;
        validate_entry_path(name)?;
        if !is_component(Path::new(name)) {
            return Err(not_resolved(name));
        }
        let path = Path::new(dir).join(name);
        let display = self.display_of(&path);
        let key = key_of(&path, &display)?;
        self.check_listing_admission(&key, &display, false)?;
        let expected = self
            .listing_pins
            .lock()
            .map_err(|_| not_resolved(&display))?
            .get(&path, DirEntryKind::File, &display)?;
        let (directory, _) =
            self.open_pinned_directory(Path::new(dir), &self.display_of(Path::new(dir)))?;
        let file = platform::open_candidate(&directory, name, expected)
            .map_err(|e| read_error(&display, e))?;
        let metadata = file.metadata().map_err(|e| read_error(&display, e))?;
        let opened = file_identity(&file, &metadata).map_err(|e| read_error(&display, e))?;
        if opened != expected || !metadata.is_file() {
            return Err(file_changed(&display));
        }
        if let Some(resolved) = self
            .resolved
            .lock()
            .map_err(|_| not_resolved(&display))?
            .get(&key)
        {
            #[cfg(unix)]
            let prior = resolved.observed.or(Some(Ok(resolved.id)));
            #[cfg(windows)]
            let prior = resolved.observed;
            if prior.is_some_and(|id| id != Ok(expected)) {
                return Err(file_changed(&display));
            }
        }
        Ok((key, file, metadata, opened))
    }

    pub(in crate::fs) fn read_native_listed(
        &self,
        dir: &str,
        name: &str,
    ) -> Result<(String, String), MdsError> {
        let (key, file, metadata, id) = self.open_listed(dir, name)?;
        let path = Path::new(&key);
        let display = self.display_of(path);
        let read = read_opened_capped(file, &metadata, MAX_FILE_SIZE)
            .map_err(|e| read_error(&display, e))?;
        let text = match read {
            Capped::Bytes(bytes, stamp) => {
                if let Some(log) = &self.read_log {
                    log.record(&key, &bytes, stamp);
                }
                checked_text(bytes, &display, MAX_FILE_SIZE)?
            }
            Capped::TooLarge(size) => return Err(file_too_large(size, &display, MAX_FILE_SIZE)),
        };
        self.record_resolution(&key, crate::fs::lookup_file_id(&metadata, path), None)?;
        self.record_observed_identity(&key, Ok(id))?;
        Ok((key, text))
    }

    pub(in crate::fs) fn verify_native_listed(
        &self,
        dir: &str,
        name: &str,
    ) -> Result<String, MdsError> {
        self.open_listed(dir, name).map(|(key, ..)| key)
    }
}

fn invalid_listing() -> io::Error {
    io::Error::other("directory entry changed or could not be verified")
}

#[cfg(all(test, any(unix, windows)))]
mod fs_tests {
    use super::*;
    use crate::FileSystem;

    #[test]
    fn fs_lists_the_verified_handle_after_the_path_is_renamed() {
        let temp = tempfile::tempdir().unwrap();
        let pages = temp.path().join("pages");
        std::fs::create_dir(&pages).unwrap();
        std::fs::write(pages.join("opened.md"), "original").unwrap();
        let fs = NativeFs::new();
        let base = fs.anchor_base_dir(temp.path().to_str().unwrap()).unwrap();
        let key = fs.normalize_list_dir(&base, "./pages").unwrap();
        let entries = fs
            .list_after_open(&key, 1, || {
                std::fs::rename(&pages, temp.path().join("old")).unwrap();
                std::fs::create_dir(&pages).unwrap();
                std::fs::write(pages.join("replacement.md"), "replacement").unwrap();
            })
            .unwrap();
        assert_eq!(
            entries,
            vec![DirEntry::new("opened.md", DirEntryKind::File)]
        );
        assert!(fs.read_listed(&key, "opened.md").is_err());
    }
}
