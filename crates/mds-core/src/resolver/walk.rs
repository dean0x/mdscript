//! Bounded directory scans for page collections.

use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path};
use std::sync::Arc;

use super::page::{page_id, relative_under, PageRegistry};
#[cfg(not(target_arch = "wasm32"))]
use super::read_set::PageReadSet;
use super::read_set::{ReadClass, SetRef};
use super::{MemBudget, Part};
use crate::data::path::{normalize_bundle_root, normalize_directory};
use crate::limits::MAX_PAGE_COLLECTION_OPERATIONS;
use crate::{
    DirEntry, DirEntryKind, FileSystem, MdsError, Value, MAX_PAGE_DEPTH, MAX_PAGE_WALK_ENTRIES,
};

type Listing = Arc<Vec<DirEntry>>;

pub(super) struct CollectionBudget(usize);

impl Default for CollectionBudget {
    fn default() -> Self {
        Self(MAX_PAGE_COLLECTION_OPERATIONS)
    }
}

impl CollectionBudget {
    pub(super) fn charge(&mut self) -> Result<(), MdsError> {
        self.0 = self.0.checked_sub(1).ok_or_else(|| {
            MdsError::resource_limit(format!(
                "page walk exceeds limit of {MAX_PAGE_COLLECTION_OPERATIONS} collection operations per compile"
            ))
        })?;
        Ok(())
    }
}

// Native watch and check --pages use these observations.
const OBSERVE: bool = cfg!(not(target_arch = "wasm32"));

type CheckCollection = fn(
    &dyn FileSystem,
    &crate::data::graph::Node<'_>,
    &mut PageRegistry,
    &mut MemBudget,
    &mut Vec<String>,
) -> Result<(), MdsError>;

pub(super) struct PageCheck {
    // Only the opt-in check entry points reference the warning code.
    pub(super) visit: CheckCollection,
    pub(super) warnings: Vec<String>,
}

impl PageCheck {
    pub(super) fn new() -> Self {
        Self {
            visit: Self::check_collection,
            warnings: Vec::new(),
        }
    }

    fn check_collection(
        fs: &dyn FileSystem,
        node: &crate::data::graph::Node<'_>,
        registry: &mut PageRegistry,
        mem: &mut MemBudget,
        warnings: &mut Vec<String>,
    ) -> Result<(), MdsError> {
        let crate::data::decl::Source::Collection { pages, root } = &node.entry.source else {
            return Ok(());
        };
        let mark = mem.mark();
        let (items, walk) =
            Walk::read_collection(fs, node.dir, pages, root.as_deref(), registry, mem)?;
        let mut warn = |text: String| {
            mem.charge(
                Part::Buffers,
                text.capacity().checked_add(2 * size_of::<String>()),
            )?;
            warnings.push(text);
            Ok::<(), MdsError>(())
        };
        for (path, reason) in walk.skipped {
            warn(format!("page-skipped: {path}: {reason}"))?;
        }
        if items.is_empty() {
            let path = crate::escape_path_for_message(pages);
            let location = crate::error::data_location(node.module, Some(&node.entry.name), None);
            warn(format!("empty-collection: {location}: {path}"))?;
        }
        for item in items {
            let Value::Object(fields) = &*item else {
                return Err(MdsError::internal());
            };
            if !matches!(fields.get("status"), Some(Value::String(status)) if status == "deprecated")
            {
                continue;
            }
            let Some(Value::String(path)) = fields.get("path") else {
                return Err(MdsError::internal());
            };
            let path = crate::escape_path_for_message(path);
            let replacement = match fields.get("meta") {
                Some(Value::Object(meta)) => meta.get("superseded_by"),
                _ => None,
            };
            let warning = match replacement {
                Some(value) => {
                    let value = value.to_string();
                    let value = crate::escape_path_for_message(&value);
                    format!("page-deprecated: {path}; superseded_by: {value}")
                }
                None => format!("page-deprecated: {path}"),
            };
            warn(warning)?;
        }
        mem.release_to(mark);
        Ok(())
    }
}

/// Cache of completed collection listings for one read-admission run.
///
/// Share this memo only among preflights of the same run. Compile walks open
/// their own listings and do not use this cache.
#[non_exhaustive]
#[derive(Debug)]
pub struct PageWalkMemo {
    #[cfg(not(target_arch = "wasm32"))]
    listings: BTreeMap<String, Listing>,
    #[cfg(not(target_arch = "wasm32"))]
    paths: usize,
    #[cfg(not(target_arch = "wasm32"))]
    bytes: usize,
    #[cfg(not(target_arch = "wasm32"))]
    limits: (usize, usize),
}

impl PageWalkMemo {
    /// Set the maximum number of retained directory and entry names, and their bytes.
    #[must_use]
    pub fn new(max_paths: usize, max_bytes: usize) -> Self {
        #[cfg(target_arch = "wasm32")]
        let _ = (max_paths, max_bytes);
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            listings: BTreeMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            paths: 0,
            #[cfg(not(target_arch = "wasm32"))]
            bytes: 0,
            #[cfg(not(target_arch = "wasm32"))]
            limits: (max_paths, max_bytes),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn insert_complete(&mut self, listings: BTreeMap<String, Listing>) -> Result<(), MdsError> {
        let mut paths = self.paths;
        let mut bytes = self.bytes;
        let limit =
            || MdsError::resource_limit("run collection listings exceed their path or byte limit");
        for (key, entries) in &listings {
            paths = paths
                .checked_add(1 + entries.len())
                .filter(|&n| n <= self.limits.0)
                .ok_or_else(limit)?;
            bytes = bytes.checked_add(key.len()).ok_or_else(limit)?;
            for entry in entries.iter() {
                bytes = bytes.checked_add(entry.name.len()).ok_or_else(limit)?;
            }
            if bytes > self.limits.1 {
                return Err(limit());
            }
        }
        self.listings.extend(listings);
        self.paths = paths;
        self.bytes = bytes;
        Ok(())
    }
}

// The key is made only from the current listing's directory and exact child name.
struct Candidate {
    dir: String,
    name: String,
    key: String,
}

#[derive(Default)]
pub(super) struct Walk {
    candidates: BTreeMap<String, Candidate>,
    pub(super) directories: Vec<(String, Vec<String>)>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) entry_count: usize,
    pub(super) skipped: Vec<(String, &'static str)>,
}

impl Walk {
    pub(super) fn read_collection(
        fs: &dyn FileSystem,
        base: &str,
        pages: &str,
        root: Option<&str>,
        registry: &mut PageRegistry,
        mem: &mut MemBudget,
    ) -> Result<(Vec<Arc<Value>>, Self), MdsError> {
        let dir = normalize_directory(fs, base, pages)?;
        let explicit = root
            .map(|root| explicit_root(fs, base, &dir, root))
            .transpose()?;
        let mut scan = Scan::new(fs, mem, None, None, Some(&mut registry.collection_budget));
        scan.enter(&dir, &dir, 0)?;
        #[cfg(not(target_arch = "wasm32"))]
        {
            scan.walk.entry_count = MAX_PAGE_WALK_ENTRIES - scan.remaining;
        }
        let mut walk = scan.walk;
        // All ids gain the same ancestor prefix, so it cannot change their order.
        let root = match explicit {
            Some(root) => root,
            None => registry.bundle_root_from_dir(fs, dir, mem, None, &|key| fs.read(key))?,
        };
        mem.charge(
            Part::Temp,
            walk.candidates.len().checked_mul(size_of::<Arc<Value>>()),
        )?;
        let mut items = Vec::with_capacity(walk.candidates.len());
        for candidate in std::mem::take(&mut walk.candidates).into_values() {
            match registry.listed_page(
                fs,
                &candidate.dir,
                &candidate.name,
                &candidate.key,
                &root,
                mem,
            )? {
                Ok(value) => items.push(value),
                Err(reason) if OBSERVE => {
                    let path = crate::source_path::display_path_for(fs, &candidate.key);
                    walk.skipped.push((path, reason));
                }
                Err(_) => {}
            }
        }
        Ok((items, walk))
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) struct ListingPreflight<'a> {
    pub fs: &'a dyn FileSystem,
    pub registry: &'a mut PageRegistry,
    pub set: &'a mut PageReadSet,
    pub memo: Option<&'a mut PageWalkMemo>,
    pub read_text: &'a dyn Fn(&str) -> Result<String, MdsError>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ListingPreflight<'_> {
    pub(super) fn collect(
        &mut self,
        base: &str,
        pages: &str,
        root: Option<&str>,
        mem: &mut MemBudget,
    ) -> Result<(), MdsError> {
        let dir = crate::data::path::directory_key(self.fs, base, pages, |fs, dir, relative| {
            self.set.start_in_dir(dir, relative, mem)?;
            fs.normalize_list_dir(dir, relative)
        })?;
        self.set.clear_attempt();
        if let Some(root) = root {
            explicit_root(self.fs, base, &dir, root)?;
        }
        let mut scan = Scan::new(self.fs, mem, Some(self.set), self.memo.as_deref_mut(), None);
        scan.enter(&dir, &dir, 0)?;
        let entries = MAX_PAGE_WALK_ENTRIES - scan.remaining;
        if let Some(set) = &mut scan.set {
            set.start(&dir, scan.mem)?;
            set.complete_collection_root(entries)?;
        }
        if root.is_none() {
            self.registry.bundle_root_from_dir(
                self.fs,
                dir,
                scan.mem,
                scan.set.as_deref_mut(),
                self.read_text,
            )?;
        }
        if let Some(memo) = scan.memo {
            memo.insert_complete(scan.new_listings)?;
        }
        Ok(())
    }
}

fn explicit_root(
    fs: &dyn FileSystem,
    base: &str,
    dir: &str,
    root: &str,
) -> Result<String, MdsError> {
    let refused = || {
        MdsError::data(
            root,
            None,
            None,
            "root must be the collection directory or an ancestor inside the project root",
            None,
        )
    };
    let key = normalize_bundle_root(fs, base, root).map_err(|err| match err {
        MdsError::ResourceLimit { .. } => err,
        _ => refused(),
    })?;
    if relative_under(dir, &key).is_none() {
        return Err(refused());
    }
    Ok(key)
}

struct Scan<'a> {
    fs: &'a dyn FileSystem,
    mem: &'a mut MemBudget,
    set: Option<SetRef<'a>>,
    #[cfg(not(target_arch = "wasm32"))]
    memo: Option<&'a mut PageWalkMemo>,
    #[cfg(not(target_arch = "wasm32"))]
    new_listings: BTreeMap<String, Listing>,
    remaining: usize,
    budget: Option<&'a mut CollectionBudget>,
    folded: HashSet<String>,
    walk: Walk,
}

impl<'a> Scan<'a> {
    fn new(
        fs: &'a dyn FileSystem,
        mem: &'a mut MemBudget,
        set: Option<SetRef<'a>>,
        memo: Option<&'a mut PageWalkMemo>,
        budget: Option<&'a mut CollectionBudget>,
    ) -> Self {
        #[cfg(target_arch = "wasm32")]
        let _ = memo;
        Self {
            fs,
            mem,
            set,
            #[cfg(not(target_arch = "wasm32"))]
            memo,
            #[cfg(not(target_arch = "wasm32"))]
            new_listings: BTreeMap::new(),
            remaining: MAX_PAGE_WALK_ENTRIES,
            budget,
            folded: HashSet::new(),
            walk: Walk::default(),
        }
    }

    fn list(&mut self, dir: &str) -> Result<Listing, MdsError> {
        if let Some(set) = &mut self.set {
            set.start(dir, self.mem)?;
        }
        #[cfg(target_arch = "wasm32")]
        let cached = None;
        #[cfg(not(target_arch = "wasm32"))]
        let cached = self
            .memo
            .as_ref()
            .and_then(|memo| memo.listings.get(dir))
            .cloned();
        let entries = if let Some(listing) = cached {
            listing
        } else {
            if let Some(budget) = &mut self.budget {
                budget.charge()?;
            }
            let listing = self.fs.list_dir(dir, self.remaining)?;
            if listing.len() > self.remaining {
                return Err(entry_limit());
            }
            // Include names that will be skipped. The listing remains live during descent.
            for entry in &listing {
                self.mem.charge(
                    Part::Temp,
                    entry.name.len().checked_add(size_of::<DirEntry>()),
                )?;
            }
            #[cfg(not(target_arch = "wasm32"))]
            let listing = {
                let mut listing = listing;
                listing.sort_unstable_by(|a, b| a.name.cmp(&b.name));
                listing
            };
            #[cfg(target_arch = "wasm32")]
            require_sorted_listing(&listing)?;
            let listing = Arc::new(listing);
            #[cfg(not(target_arch = "wasm32"))]
            if self.memo.is_some() {
                self.mem.charge(
                    Part::Temp,
                    dir.len().checked_add(2 * size_of::<(String, Listing)>()),
                )?;
                self.new_listings
                    .insert(dir.to_owned(), Arc::clone(&listing));
            }
            listing
        };
        self.remaining = self
            .remaining
            .checked_sub(entries.len())
            .ok_or_else(entry_limit)?;
        if let Some(set) = &mut self.set {
            set.complete_directory(entries.len())?;
        }
        Ok(entries)
    }

    fn enter(&mut self, dir: &str, root: &str, depth: usize) -> Result<(), MdsError> {
        if depth > MAX_PAGE_DEPTH {
            return Err(MdsError::resource_limit(
                "page walk exceeds maximum directory depth",
            ));
        }
        let entries = self.list(dir)?;
        let mut names = Vec::new();
        let mut previous = None;
        for entry in entries.iter() {
            if previous == Some(&entry.name) {
                return Err(MdsError::io("directory listing returned a duplicate name"));
            }
            previous = Some(&entry.name);
            if skip_name(entry.name.as_encoded_bytes()) {
                continue;
            }
            let skip = match entry.kind {
                DirEntryKind::Symlink => Some("symbolic link"),
                DirEntryKind::Other => Some("special file"),
                _ => None,
            };
            if let Some(reason) = skip {
                if OBSERVE && self.set.is_none() {
                    let parent = crate::source_path::display_path_for(self.fs, dir);
                    let parent = crate::escape_path_for_message(&parent);
                    let shown = format!("{parent}/{}", escaped_name(entry));
                    self.mem.charge(
                        Part::Temp,
                        shown.len().checked_add(2 * size_of::<(String, &str)>()),
                    )?;
                    self.walk.skipped.push((shown, reason));
                }
                continue;
            }
            if !entry.is_page_walk_entry() {
                continue;
            }
            let name = checked_name(entry)?;
            // The backends list through the verified canonical parent. Append only
            // one exact component, with no new lookup of a child by a typed path.
            self.mem.charge(
                Part::Temp,
                dir.len()
                    .checked_add(name.len())
                    .and_then(|n| n.checked_add(1)),
            )?;
            let key = child_key(dir, name);
            if relative_under(&key, dir).is_none_or(str::is_empty) {
                return Err(MdsError::io("listed path is outside its parent directory"));
            }
            if OBSERVE && self.set.is_none() {
                self.mem
                    .charge(Part::Temp, name.len().checked_add(2 * size_of::<String>()))?;
                names.push(name.to_owned());
            }
            if entry.kind == DirEntryKind::Directory {
                self.enter(&key, root, depth + 1)?;
            } else {
                self.candidate(dir, name, key, root)?;
            }
        }
        if OBSERVE && self.set.is_none() {
            self.mem.charge(
                Part::Temp,
                dir.len()
                    .checked_add(2 * size_of::<(String, Vec<String>)>()),
            )?;
            self.walk.directories.push((dir.to_owned(), names));
        }
        Ok(())
    }

    fn candidate(
        &mut self,
        dir: &str,
        name: &str,
        key: String,
        root: &str,
    ) -> Result<(), MdsError> {
        let id = page_id(&key, root).ok_or_else(MdsError::internal)?;
        self.mem
            .charge(Part::Temp, id.len().checked_add(2 * size_of::<String>()))?;
        if !self.folded.insert(id.to_ascii_lowercase()) {
            return Err(MdsError::data(
                id,
                None,
                None,
                "page ids differ only in ASCII case",
                None,
            ));
        }
        if let Some(set) = &mut self.set {
            set.start(&key, self.mem)?;
            set.complete(ReadClass::Candidate)?;
        } else {
            let cost = id
                .len()
                .checked_add(dir.len())
                .and_then(|n| n.checked_add(name.len()))
                .and_then(|n| n.checked_add(2 * size_of::<(String, Candidate)>()));
            self.mem.charge(Part::Temp, cost)?;
            let id = if cfg!(windows) && Path::new(&key).is_absolute() {
                id.replace('\\', "/")
            } else {
                id.to_owned()
            };
            self.walk.candidates.insert(
                id,
                Candidate {
                    dir: dir.to_owned(),
                    name: name.to_owned(),
                    key,
                },
            );
        }
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn directory_observation_bytes(dir: &str, names: &[String]) -> Option<usize> {
    names.iter().try_fold(
        dir.len()
            .checked_add(2 * size_of::<(String, super::DirectoryObservation)>())?,
        |bytes, name| {
            bytes
                .checked_add(name.len())?
                .checked_add(2 * size_of::<String>())
        },
    )
}

#[cfg(any(test, target_arch = "wasm32"))]
fn require_sorted_listing(entries: &[DirEntry]) -> Result<(), MdsError> {
    if !entries.is_sorted_by(|a, b| a.name.as_encoded_bytes() <= b.name.as_encoded_bytes()) {
        return Err(MdsError::io("directory listing is not in byte order"));
    }
    Ok(())
}

fn entry_limit() -> MdsError {
    MdsError::resource_limit("page walk exceeds remaining directory entry budget")
}

impl DirEntry {
    /// Whether a collection walk considers this name and file type.
    #[must_use]
    pub fn is_page_walk_entry(&self) -> bool {
        let raw = self.name.as_encoded_bytes();
        !skip_name(raw)
            && (self.kind == DirEntryKind::Directory
                || (self.kind == DirEntryKind::File && markdown_name(raw)))
    }
}

fn skip_name(raw: &[u8]) -> bool {
    let mut skip = raw;
    if cfg!(windows) {
        let end = raw
            .iter()
            .rposition(|b| !matches!(b, b'.' | b' '))
            .map_or(0, |i| i + 1);
        skip = &raw[..end];
    }
    raw.starts_with(b".")
        || skip.eq_ignore_ascii_case(b"node_modules")
        || raw.eq_ignore_ascii_case(b"index.md")
        || raw.eq_ignore_ascii_case(b"log.md")
}

fn markdown_name(raw: &[u8]) -> bool {
    raw.len() >= 3 && raw[raw.len() - 3..].eq_ignore_ascii_case(b".md")
}

#[cfg(target_arch = "wasm32")]
fn escaped_name(entry: &DirEntry) -> String {
    crate::escape_path_for_message(entry.name.to_str().unwrap_or_default()).into_owned()
}

#[cfg(not(target_arch = "wasm32"))]
fn escaped_name(entry: &DirEntry) -> String {
    entry.name.to_str().map_or_else(
        || format!("{:?}", entry.name),
        |name| crate::escape_path_for_message(name).into_owned(),
    )
}

fn checked_name(entry: &DirEntry) -> Result<&str, MdsError> {
    if let Some(name) = entry.name.to_str() {
        let mut parts = Path::new(name).components();
        if matches!(parts.next(), Some(Component::Normal(part)) if part == name)
            && parts.next().is_none()
            && !(cfg!(windows) && name.contains(':'))
            && !name.chars().any(crate::is_forbidden_path_char)
        {
            return Ok(name);
        }
    }
    Err(MdsError::data(
        &escaped_name(entry),
        None,
        None,
        "invalid collection entry name",
        None,
    ))
}

fn child_key(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else if cfg!(windows) && Path::new(dir).is_absolute() {
        Path::new(dir)
            .join(name)
            .into_os_string()
            .into_string()
            .unwrap_or_default()
    } else if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

#[cfg(test)]
#[path = "walk_tests.rs"]
mod tests;
