//! OKF page syntax, per-compile page inputs and the `.md` marker check.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use indexmap::IndexMap;
use serde_yaml_ng::Value as Yaml;

use super::frontmatter::{parse_frontmatter_yaml, parse_frontmatter_yaml_with, Allowance};
use super::module::{has_type_mds_frontmatter, key_extension, key_filename, ModuleRef};
use super::read_set::{PageReadSet, ReadClass};
use crate::data::DataLabel;
use crate::error::MdsError;
use crate::evaluator::budget::{table_bytes, value_bytes, MemBudget, Part};
use crate::fs::{FileSystem, SYMLINK_IMPORT_PREFIX};
use crate::limits::{
    MAX_FILE_SIZE, MAX_PAGE_BYTES_PER_COMPILE, MAX_PAGE_FILES, MAX_TRAVERSAL_DEPTH,
};
use crate::source_path::display_path_for;
use crate::value::{check_data_text_preserving_crlf, Value};

#[derive(Clone, Copy)]
enum FenceError {
    NoOpener,
    NoCloser,
}

impl FenceError {
    fn reason(self) -> &'static str {
        match self {
            Self::NoOpener => "missing opening frontmatter fence",
            Self::NoCloser => "unclosed frontmatter (missing closing ---)",
        }
    }
}

fn strip_opening_fence(source: &str) -> Option<&str> {
    source
        .strip_prefix("---\n")
        .or_else(|| source.strip_prefix("---\r\n"))
}

/// Borrow the YAML and body from the original text. Neither slice needs a copy.
fn split_frontmatter(source: &str) -> Result<(&str, &str), FenceError> {
    let rest = strip_opening_fence(source).ok_or(FenceError::NoOpener)?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if matches!(line, "---" | "---\n" | "---\r\n") {
            return Ok((&rest[..offset], &rest[offset + line.len()..]));
        }
        offset += line.len();
    }
    Err(FenceError::NoCloser)
}

/// Check that a `.md` file's line marker agrees with its YAML `type`.
///
/// Call this before any lex or import scan. Use the resolved key's extension.
/// A key with another extension needs no agreement check. For an unmarked file,
/// a broken header gives no verdict; let the page reader report its own error.
///
/// # Errors
///
/// A disagreement gives `mds::import` with the escaped path as typed. A broken
/// header on a line-marked file gives the module's header error. A resource
/// refusal from the YAML parser applies to marked and unmarked files.
pub fn check_marker_agreement(module: ModuleRef<'_>, source: &str) -> Result<(), MdsError> {
    if key_extension(module.key) != Some("md") {
        return Ok(());
    }
    let line_marked = has_type_mds_frontmatter(source);
    let (raw, _) = match split_frontmatter(source) {
        Ok(parts) => parts,
        Err(err) if line_marked => return Err(MdsError::syntax(err.reason())),
        Err(_) => return Ok(()),
    };
    match parse_frontmatter_yaml(raw) {
        Ok(yaml) => {
            let yaml_marked = yaml
                .as_mapping()
                .and_then(|map| map.get("type"))
                .is_some_and(|value| matches!(value, Yaml::String(s) if s == "mds"));
            if line_marked == yaml_marked {
                return Ok(());
            }
            Err(MdsError::import_error(format!(
                "{}: ambiguous module marker",
                crate::escape_path_for_message(module.typed),
            )))
        }
        Err(MdsError::YamlError { .. }) if !line_marked => Ok(()),
        Err(err) => Err(err),
    }
}

/// Whether this edge accepts a page in place of a module.
#[derive(Clone, Copy)]
pub(super) enum ImportForm {
    Entry,
    Module,
    BodyAlias,
}

impl ImportForm {
    pub(super) fn allows_page(self, module: ModuleRef<'_>) -> Result<(), MdsError> {
        match self {
            Self::BodyAlias => Ok(()),
            Self::Module => Err(MdsError::page_import_form(module.typed)),
            Self::Entry => Err(MdsError::not_mds_file(
                crate::escape_path_for_message(module.typed).into_owned(),
            )),
        }
    }
}

/// Check the marker and the existing module gate before any MDS parse.
/// Return true only when an edge accepts the input as a page.
pub(super) fn is_page_target(
    module: ModuleRef<'_>,
    source: &str,
    form: ImportForm,
) -> Result<bool, MdsError> {
    check_marker_agreement(module, source)?;
    match super::check_module_type(module, source) {
        Ok(()) => Ok(false),
        Err(err)
            if matches!(form, ImportForm::Entry) || key_extension(module.key) != Some("md") =>
        {
            Err(err)
        }
        Err(_) => form.allows_page(module).map(|()| true),
    }
}

/// The parts of a page that do not depend on its bundle root.
#[derive(Clone)]
pub(super) struct PageContent {
    path: String,
    kind: String,
    status: String,
    tags: Value,
    meta: Value,
    body: String,
}

impl PageContent {
    fn payload_bytes(&self) -> Option<usize> {
        self.path
            .capacity()
            .checked_add(self.kind.capacity())?
            .checked_add(self.status.capacity())?
            .checked_add(self.body.capacity())?
            .checked_add(value_bytes(&self.tags)?)?
            .checked_add(value_bytes(&self.meta)?)
    }

    pub(super) fn into_value(self, id: String) -> Value {
        Value::Object(HashMap::from([
            ("id".to_owned(), Value::String(id)),
            ("path".to_owned(), Value::String(self.path)),
            ("type".to_owned(), Value::String(self.kind)),
            ("status".to_owned(), Value::String(self.status)),
            ("tags".to_owned(), self.tags),
            ("meta".to_owned(), self.meta),
            ("body".to_owned(), Value::String(self.body)),
        ]))
    }
}

/// Decode a page from an open input's text. The caller owns the retained bytes.
pub(super) fn read_page(
    fs: &dyn FileSystem,
    module: ModuleRef<'_>,
    source: &str,
    mem: &mut MemBudget,
) -> Result<PageContent, MdsError> {
    match decode_page(fs, module.key, source, false, mem)? {
        Ok(content) => Ok(content),
        Err(reason) => Err(MdsError::import_error(format!(
            "{} is not an OKF page: {reason}",
            crate::escape_path_for_message(&display_path_for(fs, module.key)),
        ))),
    }
}

fn decode_page(
    fs: &dyn FileSystem,
    key: &str,
    source: &str,
    listed: bool,
    mem: &mut MemBudget,
) -> Result<Result<PageContent, &'static str>, MdsError> {
    let (raw, body) = match split_frontmatter(source) {
        Ok(parts) => parts,
        Err(err) => return Ok(Err(err.reason())),
    };
    let path = display_path_for(fs, key);
    let label = DataLabel::page(&path);
    let (yaml, spent) =
        parse_frontmatter_yaml_with(raw, Allowance::in_compile(mem)).map_err(|err| match err {
            MdsError::YamlError { .. } => label.syntax("YAML"),
            other => other,
        })?;
    let Some(map) = yaml.as_mapping() else {
        return Ok(Err("frontmatter must be a mapping"));
    };
    if listed {
        let line_marked = has_type_mds_frontmatter(source);
        let yaml_marked = matches!(map.get("type"), Some(Yaml::String(s)) if s == "mds");
        if line_marked != yaml_marked {
            return Ok(Err("ambiguous module marker"));
        }
        if yaml_marked {
            return Ok(Err("MDS module"));
        }
    }
    if !matches!(map.get("type"), Some(Yaml::String(s)) if !s.is_empty()) {
        return Ok(Err("type must be a non-empty string"));
    }
    let status = map.get("status");
    if status.is_some_and(|v| v.is_mapping() || v.is_sequence()) {
        return Err(label.error(Some("status"), "status must be a scalar"));
    }
    check_data_text_preserving_crlf(body, label, "body")?;

    // Bound the live YAML, converted metadata and projected members together.
    let mark = mem.mark();
    mem.charge(
        Part::Temp,
        spent.checked_mul(3).and_then(|n| n.checked_add(body.len())),
    )?;
    let page = page_content(path, body, &yaml, status);
    drop(yaml);
    mem.release_to(mark);
    page.map(Ok)
}

fn page_content(
    path: String,
    body: &str,
    yaml: &Yaml,
    raw_status: Option<&Yaml>,
) -> Result<PageContent, MdsError> {
    let Value::Object(meta) = Value::from_data_yaml(yaml, DataLabel::page(&path))? else {
        return Err(MdsError::internal());
    };
    let Some(Value::String(kind)) = meta.get("type") else {
        return Err(MdsError::internal());
    };
    let status = match meta.get("status") {
        None | Some(Value::Null) => "stable".to_owned(),
        Some(Value::String(s)) if s.is_empty() => "stable".to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Boolean(b)) => b.to_string(),
        Some(Value::Number(n)) => match raw_status {
            Some(Yaml::Number(raw)) => raw.to_string(),
            _ => n.to_string(),
        },
        _ => return Err(MdsError::internal()),
    };
    let tags = match meta.get("tags") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(s)) if s.is_empty() => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(value) => vec![value.clone()],
    };
    Ok(PageContent {
        path,
        kind: kind.clone(),
        status,
        tags: Value::Array(tags),
        meta: Value::Object(meta),
        body: body.to_owned(),
    })
}

struct PageFile {
    content: PageContent,
    payload_bytes: usize,
    bytes: usize,
    // A preflight import can reserve the first root before any value is built.
    values: IndexMap<String, Option<Arc<Value>>>,
}

enum Input {
    Page(Box<PageFile>),
    Index { fence: bool, bytes: usize },
    Skipped { reason: &'static str, bytes: usize },
}

enum Probe {
    Absent(String),
    Plain,
    Fence,
}

/// One memo for the graph walk and the compile pass. Keys are resolved file keys.
#[derive(Default)]
pub(super) struct PageRegistry {
    inputs: IndexMap<String, Input>,
    probes: IndexMap<String, Probe>,
    bytes: usize,
    charge: usize,
    pub(super) collection_budget: super::walk::CollectionBudget,
}

impl PageRegistry {
    pub(super) fn has_page_inputs(&self) -> bool {
        self.inputs
            .values()
            .any(|input| matches!(input, Input::Page(_)))
    }

    /// Check the memo before import dispatch starts a read.
    pub(super) fn contains_page(&self, key: &str) -> bool {
        matches!(self.inputs.get(key), Some(Input::Page(_)))
    }

    /// Parse the text from import dispatch. Do not keep it as a module source.
    pub(super) fn remember_page(
        &mut self,
        fs: &dyn FileSystem,
        module: ModuleRef<'_>,
        source: String,
        mem: &mut MemBudget,
    ) -> Result<(), MdsError> {
        if matches!(key_filename(module.key), "index.md" | "log.md") {
            let path = display_path_for(fs, module.key);
            return Err(MdsError::import_error(format!(
                "{} is not an OKF page: index.md and log.md are not pages",
                crate::escape_path_for_message(&path),
            )));
        }
        // On a case-insensitive volume an index probe can resolve to a page
        // such as Index.md. Replace that memo without counting the file twice.
        let index_bytes = match self.inputs.get(module.key) {
            Some(Input::Page(_)) => return Ok(()),
            Some(Input::Index { bytes, .. } | Input::Skipped { bytes, .. }) => Some(*bytes),
            None => None,
        };
        let bytes = next_page_bytes(
            self.inputs.len() - usize::from(index_bytes.is_some()),
            self.bytes - index_bytes.unwrap_or_default(),
            module.key,
            source.len(),
        )?;
        let mark = mem.mark();
        mem.charge(Part::Temp, Some(source.capacity()))?;
        let content = read_page(fs, module, &source, mem);
        let len = source.len();
        drop(source);
        mem.release_to(mark);
        let content = content?;
        self.keep_page(module.key, content, len, bytes, mem)
    }

    fn keep_page(
        &mut self,
        key: &str,
        content: PageContent,
        len: usize,
        bytes: usize,
        mem: &mut MemBudget,
    ) -> Result<(), MdsError> {
        let payload_bytes = content
            .payload_bytes()
            .ok_or_else(MdsError::compile_memory_exceeded)?;
        let slot_bytes = if self.inputs.contains_key(key) {
            Some(0)
        } else {
            input_bytes(key)
        };
        self.charge += mem.charge(
            Part::Buffers,
            slot_bytes.and_then(|n| {
                n.checked_add(size_of::<PageFile>())?
                    .checked_add(payload_bytes)
            }),
        )?;
        let input = Input::Page(Box::new(PageFile {
            content,
            payload_bytes,
            bytes: len,
            values: IndexMap::new(),
        }));
        if let Some(slot) = self.inputs.get_mut(key) {
            *slot = input;
        } else {
            self.inputs.insert(key.to_owned(), input);
        }
        self.bytes = bytes;
        Ok(())
    }

    /// Use the listing identity even when an import already supplied the bytes.
    pub(super) fn listed_page(
        &mut self,
        fs: &dyn FileSystem,
        dir: &str,
        name: &str,
        key: &str,
        root: &str,
        mem: &mut MemBudget,
    ) -> Result<Result<Arc<Value>, &'static str>, MdsError> {
        self.collection_budget.charge()?;
        match self.inputs.get(key) {
            Some(Input::Page(_) | Input::Skipped { .. }) => {
                check_listed_key(&fs.verify_listed(dir, name)?, key)?;
            }
            _ => self.first_listed_read(fs, dir, name, key, mem)?,
        }
        if let Some(Input::Skipped { reason, .. }) = self.inputs.get(key) {
            return Ok(Err(reason));
        }
        self.replay(key, root, mem).map(Ok)
    }

    fn first_listed_read(
        &mut self,
        fs: &dyn FileSystem,
        dir: &str,
        name: &str,
        key: &str,
        mem: &mut MemBudget,
    ) -> Result<(), MdsError> {
        let prior = match self.inputs.get(key) {
            Some(Input::Index { bytes, .. }) => Some(*bytes),
            _ => None,
        };
        let files = self.inputs.len() - usize::from(prior.is_some());
        let bytes = self.bytes - prior.unwrap_or_default();
        next_page_bytes(files, bytes, key, 0)?;
        let (returned, source) = fs.read_listed(dir, name)?;
        check_listed_key(&returned, key)?;
        let len = source.len();
        let bytes = next_page_bytes(files, bytes, key, len)?;
        let mark = mem.mark();
        mem.charge(Part::Temp, Some(source.capacity()))?;
        let decoded = decode_page(fs, key, &source, true, mem);
        drop(source);
        mem.release_to(mark);
        match decoded? {
            Ok(content) => self.keep_page(key, content, len, bytes, mem),
            Err(reason) => {
                if prior.is_none() {
                    self.charge += mem.charge(Part::Buffers, input_bytes(key))?;
                }
                self.inputs
                    .insert(key.to_owned(), Input::Skipped { reason, bytes: len });
                self.bytes = bytes;
                Ok(())
            }
        }
    }

    /// Mark the first use without allocating a second copy of the page value.
    pub(super) fn remember_import_root(
        &mut self,
        key: &str,
        root: String,
        mem: &mut MemBudget,
    ) -> Result<(), MdsError> {
        let Some(Input::Page(file)) = self.inputs.get_mut(key) else {
            return Err(MdsError::internal());
        };
        if file.values.is_empty() {
            self.charge += mem.charge(Part::Buffers, root_slot_bytes(root.capacity()))?;
            file.values.insert(root, None);
        }
        Ok(())
    }

    /// Serve an import from the memo. A missing key must never cause a second read.
    pub(super) fn replay(
        &mut self,
        key: &str,
        root: &str,
        mem: &mut MemBudget,
    ) -> Result<Arc<Value>, MdsError> {
        let Some(Input::Page(file)) = self.inputs.get_mut(key) else {
            return Err(MdsError::internal());
        };
        let slot = file.values.get_mut(root);
        if let Some(Some(value)) = slot.as_ref() {
            return Ok(Arc::clone(value));
        }
        let relative = page_id(key, root).ok_or_else(MdsError::internal)?;
        // The seven field names use 28 bytes in the outer table.
        let size = (|| {
            let slot_bytes = if slot.is_none() {
                root_slot_bytes(root.len())?
            } else {
                0
            };
            file.payload_bytes
                .checked_add(relative.len())?
                .checked_add(table_bytes(7, size_of::<(String, Value)>())?)?
                .checked_add(28 + size_of::<Value>() + 2 * size_of::<usize>())?
                .checked_add(slot_bytes)
        })();
        self.charge += mem.charge(Part::Buffers, size)?;
        let id = if cfg!(windows) && Path::new(key).is_absolute() {
            relative.replace('\\', "/")
        } else {
            relative.to_owned()
        };
        let value = Arc::new(file.content.clone().into_value(id));
        if let Some(slot) = slot {
            *slot = Some(Arc::clone(&value));
        } else {
            file.values
                .insert(root.to_owned(), Some(Arc::clone(&value)));
        }
        Ok(value)
    }

    /// Find the nearest ancestor with an index fence, or fall back to the project root.
    pub(super) fn bundle_root(
        &mut self,
        fs: &dyn FileSystem,
        key: &str,
        mem: &mut MemBudget,
    ) -> Result<String, MdsError> {
        self.bundle_root_recorded(fs, key, mem, None, &|key| fs.read(key))
    }

    pub(super) fn bundle_root_recorded(
        &mut self,
        fs: &dyn FileSystem,
        key: &str,
        mem: &mut MemBudget,
        read_set: Option<&mut PageReadSet>,
        read_text: &dyn Fn(&str) -> Result<String, MdsError>,
    ) -> Result<String, MdsError> {
        if let Some(root) = fs.source_root() {
            if relative_under(key, &root).is_none() {
                return Err(MdsError::io(format!(
                    "page is outside the project root: {}",
                    crate::escape_path_for_message(&display_path_for(fs, key))
                )));
            }
        }
        self.bundle_root_from_dir(fs, fs.parent_dir(key), mem, read_set, read_text)
    }

    pub(super) fn bundle_root_from_dir(
        &mut self,
        fs: &dyn FileSystem,
        mut dir: String,
        mem: &mut MemBudget,
        mut read_set: Option<&mut PageReadSet>,
        read_text: &dyn Fn(&str) -> Result<String, MdsError>,
    ) -> Result<String, MdsError> {
        let root = fs.source_root();
        // A maximum-depth key can have a probe at the key-space top as well.
        for _ in 0..=MAX_TRAVERSAL_DEPTH {
            let at_root = root.as_deref() == Some(dir.as_str());
            if let Some(root) = &root {
                if !at_root && relative_under(&dir, root).is_none() {
                    return Err(MdsError::internal());
                }
            }
            if self.probe(fs, &dir, mem, read_set.as_deref_mut(), read_text)? || at_root {
                return Ok(dir);
            }
            let parent = fs.parent_dir(&dir);
            if parent.len() >= dir.len() || (parent.is_empty() && Path::new(&dir).has_root()) {
                return Ok(dir);
            }
            dir = parent;
        }
        Err(MdsError::resource_limit(
            "too many ancestor directories for an OKF page",
        ))
    }

    fn probe(
        &mut self,
        fs: &dyn FileSystem,
        dir: &str,
        mem: &mut MemBudget,
        mut read_set: Option<&mut PageReadSet>,
        read_text: &dyn Fn(&str) -> Result<String, MdsError>,
    ) -> Result<bool, MdsError> {
        if let Some(probe) = self.probes.get(dir) {
            return Ok(matches!(probe, Probe::Fence));
        }
        let path = if dir.is_empty() {
            "index.md".to_owned()
        } else if Path::new(dir).is_absolute() {
            Path::new(dir)
                .join("index.md")
                .into_os_string()
                .into_string()
                .map_err(|_| MdsError::internal())?
        } else {
            format!("{dir}/index.md")
        };
        if let Some(set) = &mut read_set {
            set.start(&path, mem)?;
        }
        let read = fs
            .normalize_in_dir(dir, "index.md")
            .and_then(|key| self.read_index(key, mem, read_set.as_deref_mut(), read_text));
        let (probe, path_bytes) = match read {
            Ok(true) => (Probe::Fence, 0),
            Ok(false) => (Probe::Plain, 0),
            Err(MdsError::FileNotFound { .. } | MdsError::ModuleNotFound { .. }) => {
                if let Some(set) = read_set {
                    set.start(&path, mem)?;
                    set.complete(ReadClass::AbsentProbe)?;
                }
                let len = path.capacity();
                (Probe::Absent(path), len)
            }
            Err(err) => return Err(index_error(fs, &path, err)),
        };
        let size = dir
            .len()
            .checked_add(path_bytes)
            .and_then(|n| n.checked_add(2 * size_of::<(String, Probe)>()));
        self.charge += mem.charge(Part::Buffers, size)?;
        let fence = matches!(probe, Probe::Fence);
        self.probes.insert(dir.to_owned(), probe);
        Ok(fence)
    }

    /// Read an index once, independent of import replay. Keep its decision, not its body.
    fn read_index(
        &mut self,
        key: String,
        mem: &mut MemBudget,
        mut read_set: Option<&mut PageReadSet>,
        read_text: &dyn Fn(&str) -> Result<String, MdsError>,
    ) -> Result<bool, MdsError> {
        if let Some(set) = &mut read_set {
            set.start(&key, mem)?;
        }
        if let Some(input) = self.inputs.get(&key) {
            if let Some(set) = read_set {
                set.complete(ReadClass::Index)?;
            }
            // A valid page already proves the opening fence.
            return Ok(match input {
                Input::Page(_) => true,
                Input::Index { fence, .. } => *fence,
                Input::Skipped { .. } => false,
            });
        }
        let source = read_text(&key)?;
        if let Some(set) = read_set {
            set.complete(ReadClass::Index)?;
        }
        let len = source.len();
        let bytes = self.next_bytes(&key, len)?;
        let mark = mem.mark();
        mem.charge(Part::Temp, Some(source.capacity()))?;
        let fence = source == "---" || strip_opening_fence(&source).is_some();
        drop(source);
        mem.release_to(mark);
        self.charge += mem.charge(Part::Buffers, input_bytes(&key))?;
        self.inputs.insert(key, Input::Index { fence, bytes: len });
        self.bytes = bytes;
        Ok(fence)
    }

    fn next_bytes(&self, key: &str, len: usize) -> Result<usize, MdsError> {
        next_page_bytes(self.inputs.len(), self.bytes, key, len)
    }

    pub(super) fn read_inputs(&self) -> impl Iterator<Item = (&str, usize)> {
        self.inputs.iter().map(|(key, input)| {
            let bytes = match input {
                Input::Page(file) => file.bytes,
                Input::Index { bytes, .. } | Input::Skipped { bytes, .. } => *bytes,
            };
            (key.as_str(), bytes)
        })
    }

    pub(super) fn absent_paths(&self) -> impl Iterator<Item = &str> {
        self.probes.values().filter_map(|probe| match probe {
            Probe::Absent(path) => Some(path.as_str()),
            _ => None,
        })
    }

    pub(super) fn records(&self) -> impl Iterator<Item = (&str, &str, &str, &str)> {
        self.inputs.iter().filter_map(|(key, input)| {
            let Input::Page(file) = input else {
                return None;
            };
            let (_, value) = file.values.first()?;
            let Value::Object(members) = value.as_deref()? else {
                return None;
            };
            let Value::String(id) = members.get("id")? else {
                return None;
            };
            Some((
                key.as_str(),
                id.as_str(),
                file.content.kind.as_str(),
                file.content.status.as_str(),
            ))
        })
    }

    pub(super) fn retained_bytes(&self) -> usize {
        self.charge
    }

    /// Drop the memo and its charge together. Call before values escape on a refused graph.
    pub(super) fn clear(&mut self, mem: &mut MemBudget) {
        let charge = self.charge;
        *self = Self::default();
        mem.release_buffers(charge);
    }
}

fn check_listed_key(returned: &str, key: &str) -> Result<(), MdsError> {
    if returned == key {
        Ok(())
    } else {
        Err(MdsError::io(format!(
            "directory backend returned a different key for {}",
            crate::escape_path_for_message(key_filename(key)),
        )))
    }
}

fn root_slot_bytes(root: usize) -> Option<usize> {
    root.checked_add(2 * size_of::<(String, Option<Arc<Value>>)>())
}

fn input_bytes(key: &str) -> Option<usize> {
    key.len().checked_add(2 * size_of::<(String, Input)>())
}

fn next_page_bytes(files: usize, total: usize, key: &str, len: usize) -> Result<usize, MdsError> {
    if files >= MAX_PAGE_FILES {
        return Err(MdsError::resource_limit(format!(
            "too many OKF page inputs (max {MAX_PAGE_FILES} files)"
        )));
    }
    if len as u64 > MAX_FILE_SIZE {
        return Err(MdsError::resource_limit(format!(
            "OKF page input exceeds {MAX_FILE_SIZE} bytes: {}",
            crate::escape_path_for_message(key_filename(key))
        )));
    }
    total
        .checked_add(len)
        .filter(|&n| n <= MAX_PAGE_BYTES_PER_COMPILE)
        .ok_or_else(|| {
            MdsError::resource_limit(format!(
                "OKF page inputs exceed {MAX_PAGE_BYTES_PER_COMPILE} bytes per compile"
            ))
        })
}

pub(super) fn page_id<'a>(key: &'a str, root: &str) -> Option<&'a str> {
    let path = relative_under(key, root)?;
    let end = path.len().checked_sub(3)?;
    if path.as_bytes()[end..].eq_ignore_ascii_case(b".md") && end != 0 {
        path.get(..end)
    } else {
        None
    }
}

pub(super) fn relative_under<'a>(key: &'a str, root: &str) -> Option<&'a str> {
    if key == root {
        Some("")
    } else if root.is_empty() {
        Some(key)
    } else if Path::new(key).is_absolute() {
        Path::new(key).strip_prefix(root).ok()?.to_str()
    } else {
        key.strip_prefix(root)?.strip_prefix('/')
    }
}

fn index_error(fs: &dyn FileSystem, path: &str, err: MdsError) -> MdsError {
    let path = || crate::escape_path_for_message(&display_path_for(fs, path)).into_owned();
    match err {
        MdsError::ImportError { message, .. } if message.starts_with(SYMLINK_IMPORT_PREFIX) => {
            MdsError::io(format!(
                "cannot probe {}: a symbolic link is not an index file",
                path()
            ))
        }
        MdsError::Io { message } => MdsError::io(format!("cannot probe {}: {message}", path())),
        other => other,
    }
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
