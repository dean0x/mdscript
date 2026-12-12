//! Read a lock manifest without following any path from its records.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use mds::MdsError;
use serde::{de::DeserializeOwned, Deserialize, Deserializer};
use serde_json::Value as Json;

use super::manifest::{
    canonical_bytes, check_key_bytes, check_relative_key, check_variant_names, hash_bytes, limits,
    ConfigRecord, DigestRecord, Manifest, ManifestTarget, OutputRecord, PageRecord, RemoteRecord,
    Run, Sha256, Unrecorded, VariableRecord, Variant, MANIFEST_VERSION,
};
use crate::output::{safe_inline, safe_path, WriteTarget};
use crate::write::{read_capped, CappedRead, PrivateIo};

/// Read the selected target and refuse a manifest that does not describe this run shape.
/// Only the caller's target can reach the file system. The records are data for comparison.
#[must_use = "a locked build must stop when the manifest cannot be read"]
pub(super) fn read_manifest(target: &WriteTarget, expected: &Run) -> Result<Manifest, MdsError> {
    let fail = |(field, reason): FieldError| MdsError::Io {
        message: format!("manifest {}: {field}: {reason}", safe_path(&target.shown)),
    };
    let bytes = match read_capped(target, limits::MAX_FILE_SIZE) {
        Ok(Some(CappedRead::Bytes { bytes, .. })) => bytes,
        Ok(Some(CappedRead::TooLarge)) => return Err(fail(("file", BYTE_LIMIT))),
        Ok(None) => {
            return Err(MdsError::Io {
                message: format!("manifest not found: {}", safe_path(&target.shown)),
            });
        }
        Err(PrivateIo::Link | PrivateIo::NotAFile) => {
            return Err(fail((
                "file",
                "expected a regular file, not a symlink or special file",
            )));
        }
        Err(_) => return Err(fail(("file", "cannot read file"))),
    };
    let json = std::str::from_utf8(&bytes).map_err(|_| fail(("file", "expected UTF-8 JSON")))?;
    let invalid_json = || fail(("root", "invalid JSON object"));
    {
        let scan = mds::load_vars_str_reporting_duplicates(json).map_err(|_| invalid_json())?;
        if !scan.duplicate_keys.is_empty() || scan.duplicate_keys_omitted != 0 {
            return Err(fail(("root", "duplicate keys")));
        }
    }

    // Check the version before the version-specific schema. Do not print parser errors.
    let doc: Json = serde_json::from_str(json).map_err(|_| invalid_json())?;
    let version = doc
        .get("manifest_version")
        .and_then(Json::as_u64)
        .ok_or_else(|| fail(("manifest_version", "expected an unsigned integer")))?;
    if version != u64::from(MANIFEST_VERSION) {
        return Err(MdsError::Io {
            message: format!(
                "manifest {}: manifest_version: expected {}, found {}",
                safe_path(&target.shown),
                safe_inline(MANIFEST_VERSION),
                safe_inline(version),
            ),
        });
    }
    let manifest = decode_manifest(doc, expected).map_err(&fail)?;
    if manifest.variants.is_empty() {
        return Err(fail(("variants", "expected at least one variant")));
    }
    Ok(manifest)
}

/// A lock check uses only targets supplied by the current build for disk reads.
pub(super) struct LockCheck {
    recorded: Manifest,
    variants: BTreeMap<String, VariantDisk>,
}

#[derive(Default)]
pub(super) struct VariantDisk {
    disk: BTreeMap<String, Option<Sha256>>,
    failed_entries: BTreeSet<String>,
}

impl LockCheck {
    pub(super) fn load_if_locked(
        locked: bool,
        target: Option<&ManifestTarget>,
    ) -> Result<Option<Self>, MdsError> {
        if !locked {
            return Ok(None);
        }
        let target =
            target.ok_or_else(|| MdsError::invalid_options("--locked requires a manifest path"))?;
        let recorded = read_manifest(&target.target, &target.manifest.run)?;
        Ok(Some(Self {
            recorded,
            variants: BTreeMap::new(),
        }))
    }

    pub(super) fn for_variant(&mut self, name: &str) -> &mut VariantDisk {
        self.variants.entry(name.to_owned()).or_default()
    }
}

impl VariantDisk {
    /// A failed source is still present. Its output kind and sidecars are unknown.
    pub(super) fn note_failed_entry(&mut self, canonical: &Path, base: &Path) {
        if let super::manifest::RelativePath::Key(key) =
            super::manifest::relativize(canonical, base)
        {
            self.failed_entries.insert(key);
        }
    }

    /// Report an unreadable output but continue to check the other targets.
    pub(super) fn read_output(&mut self, key: String, target: &WriteTarget) {
        let reason = match read_capped(target, limits::MAX_RECORDED_OUTPUT_BYTES) {
            Ok(Some(CappedRead::Bytes { bytes, .. })) => {
                self.disk.insert(key, Some(Sha256(hash_bytes(&bytes))));
                return;
            }
            Ok(None) => {
                self.disk.insert(key, None);
                return;
            }
            Ok(Some(CappedRead::TooLarge)) => "exceeds the output byte limit",
            Err(_) => "cannot read output",
        };
        crate::output::eprint_io_failure(MdsError::Io {
            message: format!("{}: {reason}", safe_path(&target.shown)),
        });
    }
}

impl LockCheck {
    pub(super) fn finish(
        &self,
        current: &Manifest,
    ) -> Result<Option<super::LockMismatch>, MdsError> {
        // Apply the writer's limits, then use the same parse as for the recorded
        // manifest. The JSON parser can round a decimal differently from --set.
        let doc =
            serde_json::from_slice(&canonical_bytes(current)?).map_err(|_| MdsError::Internal)?;
        let current = decode_manifest(doc, &current.run).map_err(|_| MdsError::Internal)?;
        let mut diff = Differences::default();
        match (&self.recorded.config, &current.config) {
            (Some(old), Some(new)) if old.path != new.path || old.sha256 != new.sha256 => {
                diff.line(
                    "input",
                    &new.path,
                    format_args!(
                        "recorded {} ({}), current {} ({})",
                        old.path, old.sha256, new.path, new.sha256
                    ),
                );
            }
            (None, Some(new)) => {
                diff.line("added input", &new.path, "recorded absent, current present")
            }
            (Some(old), None) => diff.line(
                "removed input",
                &old.path,
                "recorded present, current absent",
            ),
            _ => {}
        }
        let empty = Variant::default();
        for (name, new) in &current.variants {
            let old = self.recorded.variants.get(name).unwrap_or_else(|| {
                diff.line("added variant", name, "recorded absent, current present");
                &empty
            });
            diff.variant(
                old,
                new,
                self.variants.get(name),
                current.run.variants.then_some(name.as_str()),
            );
        }
        for name in self.recorded.variants.keys() {
            if !current.variants.contains_key(name) && !self.variants.contains_key(name) {
                diff.line("removed variant", name, "recorded present, current absent");
            }
        }
        if self.recorded.mds_version != current.mds_version {
            crate::output::ewriteln!(
                "warning: recorded mds version differs from the current version"
            );
        }
        if diff.0 {
            crate::output::ewriteln!(
                "help: run the build without --locked to refresh the outputs and manifest"
            );
        }
        Ok(diff.0.then_some(super::LockMismatch))
    }
}

#[derive(Default)]
struct Differences(bool);

impl Differences {
    fn line(
        &mut self,
        kind: &'static str,
        key: impl std::fmt::Display,
        detail: impl std::fmt::Display,
    ) {
        self.0 = true;
        crate::output::ewriteln!(
            "{} {}: {}",
            safe_inline(kind),
            safe_inline(key),
            safe_inline(detail)
        );
    }

    fn variant(
        &mut self,
        old: &Variant,
        new: &Variant,
        check: Option<&VariantDisk>,
        variant: Option<&str>,
    ) {
        for (key, current) in &new.outputs {
            let recorded = old.outputs.get(key);
            let on_disk = check.and_then(|check| check.disk.get(key));
            let disk_hash = on_disk.and_then(Option::as_ref);
            if on_disk == Some(&None) {
                if let Some(recorded) = recorded {
                    self.line(
                        "output missing",
                        key,
                        format_args!("recorded {}, on disk absent", recorded.sha256),
                    );
                } else {
                    self.line("output missing", key, "recorded absent, on disk absent");
                }
            }
            if let Some(recorded) = recorded {
                self.output(key, recorded, current, disk_hash);
            } else {
                self.line("added output", key, "recorded absent, current present");
                if let Some(hash) = disk_hash.filter(|hash| **hash != current.sha256) {
                    self.line(
                        "output",
                        key,
                        format_args!(
                            "recorded absent, rebuilt {}, on disk {hash}",
                            current.sha256
                        ),
                    );
                }
            }
        }
        for (key, record) in &old.outputs {
            if !new.outputs.contains_key(key)
                && !check.is_some_and(|check| check.failed_entries.contains(&record.entry))
            {
                self.line("removed output", key, "recorded present, current absent");
            }
        }
        self.variables(old, new, variant);
    }

    fn variables(&mut self, old: &Variant, new: &Variant, variant: Option<&str>) {
        let scoped = |name: &str| match variant {
            Some(variant) => format!("{variant}/{name}"),
            None => name.to_owned(),
        };
        for (name, record) in &new.variables {
            match old.variables.get(name) {
                Some(previous) if previous != record => {
                    self.line("variable", scoped(name), "recorded and current differ")
                }
                None => self.line(
                    "variable added",
                    scoped(name),
                    "recorded absent, current present",
                ),
                _ => {}
            }
        }
        for name in old
            .variables
            .keys()
            .filter(|name| !new.variables.contains_key(*name))
        {
            self.line(
                "variable removed",
                scoped(name),
                "recorded present, current absent",
            );
        }
        if old.vars_file != new.vars_file {
            self.line(
                "variable",
                scoped("vars_file"),
                "recorded and current differ",
            );
        }
    }

    fn output(&mut self, key: &str, old: &OutputRecord, new: &OutputRecord, disk: Option<&Sha256>) {
        if old.sha256 != new.sha256
            || old.bytes != new.bytes
            || disk.is_some_and(|hash| *hash != new.sha256)
        {
            let disk = disk.map_or_else(|| "not read".to_owned(), ToString::to_string);
            self.line(
                "output",
                key,
                format_args!(
                    "recorded {} ({} bytes), rebuilt {} ({} bytes), on disk {disk}",
                    old.sha256, old.bytes, new.sha256, new.bytes
                ),
            );
        }
        if old.entry != new.entry {
            self.line(
                "input entry",
                key,
                format_args!("recorded {}, current {}", old.entry, new.entry),
            );
        }
        if old.inputs_outside_base != new.inputs_outside_base {
            self.line(
                "input count outside base",
                key,
                format_args!(
                    "recorded {}, current {}",
                    old.inputs_outside_base, new.inputs_outside_base
                ),
            );
        }
        self.inputs(key, &old.inputs, &new.inputs);
        self.pages(key, &old.pages, &new.pages);
        self.remotes(key, &old.remote, &new.remote);
    }

    fn inputs(
        &mut self,
        key: &str,
        old: &BTreeMap<String, Sha256>,
        new: &BTreeMap<String, Sha256>,
    ) {
        for (path, digest) in new {
            match old.get(path) {
                Some(previous) if previous != digest => self.line(
                    "input",
                    format_args!("{key} / {path}"),
                    format_args!("recorded {previous}, current {digest}"),
                ),
                None => self.line(
                    "added input",
                    format_args!("{key} / {path}"),
                    format_args!("recorded absent, current {digest}"),
                ),
                _ => {}
            }
        }
        for (path, digest) in old.iter().filter(|(path, _)| !new.contains_key(*path)) {
            self.line(
                "removed input",
                format_args!("{key} / {path}"),
                format_args!("recorded {digest}, current absent"),
            );
        }
    }

    fn pages(
        &mut self,
        key: &str,
        old: &BTreeMap<String, PageRecord>,
        new: &BTreeMap<String, PageRecord>,
    ) {
        for (path, page) in new {
            if let Some(previous) = old.get(path) {
                for (field, changed) in [
                    ("id", previous.id != page.id),
                    ("status", previous.status != page.status),
                    ("type", previous.page_type != page.page_type),
                ] {
                    if changed {
                        self.page_line(key, path, field);
                    }
                }
            } else {
                self.page_line(key, path, "presence");
            }
        }
        for path in old.keys().filter(|path| !new.contains_key(*path)) {
            self.page_line(key, path, "presence");
        }
    }

    fn page_line(&mut self, key: &str, path: &str, field: &'static str) {
        self.line(
            "pages",
            format_args!("{key} / {path} / {field}"),
            "recorded and current differ",
        );
    }

    fn remotes(&mut self, key: &str, old: &[RemoteRecord], new: &[RemoteRecord]) {
        for i in 0..old.len().max(new.len()) {
            let recorded = old.get(i);
            let current = new.get(i);
            if recorded != current {
                self.line(
                    "remote",
                    format_args!("{key} #{}", i + 1),
                    format_args!(
                        "recorded {}, current {}{}",
                        RemoteSummary(recorded),
                        RemoteSummary(current),
                        if recorded
                            .zip(current)
                            .is_some_and(|(a, b)| a.template != b.template)
                        {
                            "; template differs"
                        } else {
                            ""
                        }
                    ),
                );
            }
        }
    }
}

// A manifest may name any version or URL template. Do not copy that text to stderr.
struct RemoteSummary<'a>(Option<&'a RemoteRecord>);

impl std::fmt::Display for RemoteSummary<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Some(record) = self.0 else {
            return f.write_str("absent");
        };
        write!(
            f,
            "{} {} body {}",
            record.method.as_str(),
            record.status,
            record.body
        )?;
        if let Some(headers) = &record.headers {
            write!(f, " headers {headers}")?;
        }
        Ok(())
    }
}

type FieldError = (&'static str, &'static str);
type Checked<T> = Result<T, FieldError>;

const BYTE_LIMIT: &str = "exceeds the byte limit";
const COUNT_LIMIT: &str = "exceeds the entry count limit";
const KEY_LIMIT: &str = "exceeds the key byte limit";
const RUN_SHAPE: &str = "run shape does not match the current build";

// Use the enclosing schema field if Serde refuses a record. Its error may contain
// a key or value from the file. Keep nested records separate to narrow that field.
fn fields<T: DeserializeOwned>(data: Json, field: &'static str) -> Checked<T> {
    if !data.is_object() {
        return Err((field, "invalid fields"));
    }
    serde_json::from_value(data).map_err(|_| (field, "invalid fields"))
}

// An absent optional field is not the same as a present null.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Json>, D::Error> {
    Json::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireManifest {
    #[serde(rename = "manifest_version")]
    _version: serde::de::IgnoredAny,
    #[serde(default, deserialize_with = "present")]
    config: Option<Json>,
    mds_version: String,
    run: Json,
    variants: BTreeMap<String, Json>,
}

fn decode_manifest(doc: Json, expected: &Run) -> Checked<Manifest> {
    let wire: WireManifest = fields(doc, "root")?;
    let run: Run = fields(wire.run, "run")?;
    for (matches, field) in [
        (run.mode == expected.mode, "run.mode"),
        (run.base == expected.base, "run.base"),
        (run.variants == expected.variants, "run.variants"),
        (
            run.variants || (wire.variants.len() == 1 && wire.variants.contains_key("default")),
            "variants",
        ),
    ] {
        if !matches {
            return Err((field, RUN_SHAPE));
        }
    }
    check_variant_names(run.variants, &wire.variants)?;
    let mut manifest = Manifest::new(run);
    manifest.mds_version = wire.mds_version.into();
    manifest.config = wire.config.map(decode_config).transpose()?;
    let mut output_count = 0;
    for (name, variant) in wire.variants {
        let variant = decode_variant(variant, &mut output_count)?;
        manifest.variants.insert(name, variant);
    }
    Ok(manifest)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireConfig {
    path: String,
    sha256: Json,
}

fn decode_config(data: Json) -> Checked<ConfigRecord> {
    let wire: WireConfig = fields(data, "config")?;
    relative_key(&wire.path, "config.path")?;
    Ok(ConfigRecord {
        path: wire.path,
        sha256: hash(&wire.sha256, "config.sha256")?,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireVariant {
    outputs: BTreeMap<String, Json>,
    variables: BTreeMap<String, Json>,
    #[serde(default, deserialize_with = "present")]
    vars_file: Option<Json>,
}

fn decode_variant(data: Json, output_count: &mut usize) -> Checked<Variant> {
    let wire: WireVariant = fields(data, "variants")?;
    *output_count = output_count.saturating_add(wire.outputs.len());
    if *output_count > limits::MAX_OUTPUTS {
        return Err(("variants.outputs", COUNT_LIMIT));
    }
    Ok(Variant {
        outputs: wire
            .outputs
            .into_iter()
            .map(|(key, data)| {
                relative_key(&key, "variants.outputs")?;
                Ok((key, decode_output(data)?))
            })
            .collect::<Checked<_>>()?,
        variables: wire
            .variables
            .into_iter()
            .map(|(name, data)| {
                name_length(&name, "variants.variables")?;
                Ok((name, decode_variable(data)?))
            })
            .collect::<Checked<_>>()?,
        vars_file: wire
            .vars_file
            .as_ref()
            .map(|data| digest(data, "variants.vars_file"))
            .transpose()?,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireOutput {
    bytes: u64,
    entry: String,
    inputs: BTreeMap<String, Json>,
    inputs_outside_base: usize,
    #[serde(default, deserialize_with = "present")]
    pages: Option<Json>,
    remote: Vec<Json>,
    sha256: Json,
}

fn decode_output(data: Json) -> Checked<OutputRecord> {
    let wire: WireOutput = fields(data, "variants.outputs")?;
    relative_key(&wire.entry, "variants.outputs.entry")?;
    if wire.bytes > limits::MAX_RECORDED_OUTPUT_BYTES {
        return Err(("variants.outputs.bytes", BYTE_LIMIT));
    }
    if wire.inputs.len() > limits::MAX_INPUTS_PER_OUTPUT {
        return Err(("variants.outputs.inputs", COUNT_LIMIT));
    }
    if wire.remote.len() > limits::MAX_REMOTE_PER_OUTPUT {
        return Err(("variants.outputs.remote", COUNT_LIMIT));
    }
    let inputs = wire
        .inputs
        .into_iter()
        .map(|(key, data)| {
            let field = "variants.outputs.inputs";
            relative_key(&key, field)?;
            Ok((key, hash(&data, field)?))
        })
        .collect::<Checked<_>>()?;
    let pages = match wire.pages {
        Some(data) => decode_pages(data, &inputs)?,
        None => BTreeMap::new(),
    };
    Ok(OutputRecord {
        bytes: wire.bytes,
        entry: wire.entry,
        inputs,
        inputs_outside_base: wire.inputs_outside_base,
        pages,
        remote: wire
            .remote
            .into_iter()
            .map(decode_remote)
            .collect::<Checked<_>>()?,
        sha256: hash(&wire.sha256, "variants.outputs.sha256")?,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePage {
    id: String,
    status: String,
    #[serde(rename = "type")]
    page_type: String,
}

fn decode_pages(
    data: Json,
    inputs: &BTreeMap<String, Sha256>,
) -> Checked<BTreeMap<String, PageRecord>> {
    const FIELD: &str = "variants.outputs.pages";
    let pages: BTreeMap<String, Json> = fields(data, FIELD)?;
    if pages.len() > inputs.len() {
        return Err((FIELD, COUNT_LIMIT));
    }
    pages
        .into_iter()
        .map(|(key, data)| {
            // The input decoder already validated the grammar of every input key.
            if !inputs.contains_key(&key) {
                return Err((FIELD, "key is not in inputs"));
            }
            let wire: WirePage = fields(data, FIELD)?;
            name_length(&wire.id, "variants.outputs.pages.id")?;
            for (field, label) in [
                ("variants.outputs.pages.status", &wire.status),
                ("variants.outputs.pages.type", &wire.page_type),
            ] {
                if label.len() > limits::MAX_PAGE_LABEL_BYTES {
                    return Err((field, BYTE_LIMIT));
                }
            }
            Ok((
                key,
                PageRecord {
                    id: wire.id,
                    status: wire.status,
                    page_type: wire.page_type,
                },
            ))
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireRemote {
    body: Json,
    #[serde(default, deserialize_with = "present")]
    headers: Option<Json>,
    method: String,
    status: u16,
    template: String,
}

fn decode_remote(data: Json) -> Checked<RemoteRecord> {
    let wire: WireRemote = fields(data, "variants.outputs.remote")?;
    if wire.template.len() > limits::MAX_TEMPLATE_BYTES {
        return Err(("variants.outputs.remote.template", BYTE_LIMIT));
    }
    let method = mds::Method::parse(&wire.method)
        .ok_or(("variants.outputs.remote.method", "invalid method"))?;
    Ok(RemoteRecord {
        body: digest(&wire.body, "variants.outputs.remote.body")?,
        headers: wire
            .headers
            .as_ref()
            .map(|data| digest(data, "variants.outputs.remote.headers"))
            .transpose()?,
        method,
        status: wire.status,
        template: wire.template,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireVariable {
    value: Json,
}

fn decode_variable(data: Json) -> Checked<VariableRecord> {
    if data.as_str() == Some(Unrecorded::TEXT) {
        return Ok(VariableRecord::Hidden(Unrecorded::Unrecorded));
    }
    let wire: WireVariable = fields(data, "variants.variables")?;
    let value = mds::Value::from_json(wire.value)
        .map_err(|_| ("variants.variables.value", "invalid value"))?;
    super::manifest::check_value_depth(&value, 0)
        .map_err(|_| ("variants.variables.value", "exceeds the depth limit"))?;
    Ok(VariableRecord::Recorded { value })
}

fn digest(data: &Json, field: &'static str) -> Checked<DigestRecord> {
    if data.as_str() == Some(Unrecorded::TEXT) {
        Ok(DigestRecord::Hidden(Unrecorded::Unrecorded))
    } else {
        hash(data, field).map(DigestRecord::Digest)
    }
}

fn hash(data: &Json, field: &'static str) -> Checked<Sha256> {
    data.as_str()
        .and_then(Sha256::from_sri)
        .ok_or((field, "invalid SHA-256 hash"))
}

fn relative_key(key: &str, field: &'static str) -> Checked<()> {
    check_relative_key(key).map_err(|err| match err {
        MdsError::ResourceLimit { .. } => (field, KEY_LIMIT),
        _ => (field, "invalid relative key"),
    })
}

fn name_length(name: &str, field: &'static str) -> Checked<()> {
    // Variable names are not relative paths. Apply the writer's length bound only.
    check_key_bytes(name).map_err(|_| (field, KEY_LIMIT))
}

#[cfg(test)]
mod tests {
    use std::fs;
    #[cfg(unix)]
    use std::path::Path;

    use serde_json::{json, Value};
    use tempfile::tempdir;

    use super::*;
    use crate::build::manifest::{canonical_bytes, limits::*, RunBase, RunMode};
    use crate::output::safe_path;

    const HASH: &str = "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    const OMIT: &str = "fixture-text-must-not-appear";

    fn file_run() -> Run {
        Run {
            base: RunBase::Config,
            mode: RunMode::File,
            variants: false,
        }
    }

    fn output() -> Value {
        json!({"bytes": 0, "entry": "entry.mds", "inputs": {"entry.mds": HASH},
            "inputs_outside_base": 0, "remote": [remote()], "sha256": HASH})
    }

    fn remote() -> Value {
        json!({"body": "unrecorded", "headers": HASH, "method": "GET", "status": 200,
            "template": "https://example.test/resource"})
    }

    fn fixture() -> Value {
        json!({"manifest_version": 1, "mds_version": "0.0.1",
            "config": {"path": "mds.json", "sha256": HASH},
            "run": {"base": "config", "mode": "file", "variants": false},
            "variants": {"default": {"outputs": {"entry.md": output()},
                "variables": {"a variable name": "unrecorded", "b": {"value": null}},
                "vars_file": HASH}}})
    }

    fn load(bytes: impl AsRef<[u8]>) -> Result<Manifest, MdsError> {
        let dir = tempdir().unwrap();
        let path = dir.path().join("lock.json");
        fs::write(&path, bytes).unwrap();
        read_manifest(&WriteTarget::as_typed(path), &file_run())
    }

    fn load_json(value: &Value) -> Result<Manifest, MdsError> {
        load(value.to_string())
    }

    fn assert_refusal(result: Result<Manifest, MdsError>, suffix: &str) {
        let Err(error) = result else {
            panic!("expected manifest refusal: {suffix}");
        };
        let message = error.to_string();
        assert!(
            !message.contains(OMIT),
            "the refusal must not expose manifest text"
        );
        assert_eq!(crate::build::exit_code(&error.into()), 2);
        assert!(
            message.contains("manifest ") && message.contains("lock.json"),
            "expected manifest path"
        );
        assert!(
            message.ends_with(suffix),
            "expected fixed refusal: {suffix}"
        );
    }

    #[test]
    fn plain_manifest_round_trips_through_the_writer() {
        let data = fixture();
        let Ok(read) = load_json(&data) else {
            panic!("expected a plain manifest");
        };
        let bytes = canonical_bytes(&read).unwrap();
        let restored: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(
            restored == data,
            "the reader must keep the writer's record data"
        );
        assert!(load(bytes).is_ok(), "the reader must accept writer bytes");
    }

    fn fixture_with_pages(pages: Value) -> Value {
        let mut data = fixture();
        let output = &mut data["variants"]["default"]["outputs"]["entry.md"];
        output["inputs"]["rule.md"] = json!(HASH);
        output["pages"] = pages;
        data
    }

    #[test]
    fn page_record_at_each_byte_limit_round_trips() {
        let tag = "é".repeat(512);
        let data = fixture_with_pages(json!({
            "rule.md": {"id": "i".repeat(MAX_KEY_BYTES), "type": tag, "status": "unrecorded"}
        }));
        let read = load_json(&data).expect("valid pages must decode");
        let bytes = canonical_bytes(&read).unwrap();
        let restored: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored, data);
    }

    #[test]
    fn refuses_invalid_page_records_without_echo() {
        let page = json!({"id": "rule", "type": "Rule", "status": "stable"});
        let long = format!("{OMIT}{}", "é".repeat(512));
        let mut extra = page.clone();
        extra[OMIT] = json!("extra field");
        let cases = [
            (Value::Null, "pages: invalid fields"),
            (json!({"rule.md": extra}), "pages: invalid fields"),
            (json!({OMIT: page}), "pages: key is not in inputs"),
            (
                json!({"rule.md": page, "entry.mds": page, OMIT: page}),
                "pages: exceeds the entry count limit",
            ),
            (
                json!({"rule.md": {"id": OMIT.repeat(MAX_KEY_BYTES), "type": "Rule", "status": "stable"}}),
                "pages.id: exceeds the key byte limit",
            ),
            (
                json!({"rule.md": {"id": "rule", "type": long, "status": "stable"}}),
                "pages.type: exceeds the byte limit",
            ),
            (
                json!({"rule.md": {"id": "rule", "type": "Rule", "status": long}}),
                "pages.status: exceeds the byte limit",
            ),
        ];
        for (pages, reason) in cases {
            assert_refusal(
                load_json(&fixture_with_pages(pages)),
                &format!("variants.outputs.{reason}"),
            );
        }
    }

    fn with_nested_arrays(depth: usize, leaf: mds::Value) -> Manifest {
        let mut manifest = Manifest::new(file_run());
        let value = (0..depth).fold(leaf, |child, _| mds::Value::Array(vec![child]));
        let mut variant = Variant::default();
        variant
            .variables
            .insert("nested".into(), VariableRecord::Recorded { value });
        manifest.variants.insert("default".into(), variant);
        manifest
    }

    #[test]
    fn deepest_recorded_value_round_trips() {
        let bytes = canonical_bytes(&with_nested_arrays(60, mds::Value::Null)).unwrap();
        let parsed = load(&bytes).expect("reader accepts the writer's depth limit");
        assert!(canonical_bytes(&parsed).is_ok_and(|restored| restored == bytes));
    }

    #[test]
    fn writer_refuses_a_recorded_value_one_over_the_depth_limit() {
        let result = canonical_bytes(&with_nested_arrays(61, mds::Value::Null));
        assert!(
            matches!(result, Err(MdsError::ResourceLimit { .. })),
            "expected a resource limit"
        );

        let mut doc = fixture();
        let value = (0..61).fold(Json::Null, |child, _| Json::Array(vec![child]));
        doc["variants"]["default"]["variables"]["nested"] = json!({"value": value});
        // The vars pre-pass rejects this document before the reader checks value depth.
        assert_refusal(load_json(&doc), "root: invalid JSON object");
    }

    #[test]
    fn the_depth_limit_counts_an_empty_container() {
        for leaf in [json!([]), json!({})] {
            let value = mds::Value::from_json(leaf.clone()).unwrap();
            let at_cap = canonical_bytes(&with_nested_arrays(59, value.clone())).unwrap();
            assert!(load(at_cap).is_ok());
            assert!(matches!(
                canonical_bytes(&with_nested_arrays(60, value)),
                Err(MdsError::ResourceLimit { .. })
            ));

            let mut doc = fixture();
            let nested = (0..60).fold(leaf, |child, _| Json::Array(vec![child]));
            doc["variants"]["default"]["variables"]["nested"] = json!({"value": nested});
            assert_refusal(
                load_json(&doc),
                "variants.variables.value: exceeds the depth limit",
            );
        }
    }

    #[test]
    fn refuses_missing_manifest_with_escaped_path() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(format!(
            "lock{}-missing.json",
            char::from_u32(0x202e).unwrap()
        ));
        let Err(error) = read_manifest(&WriteTarget::as_typed(path.clone()), &file_run()) else {
            panic!("expected missing manifest refusal");
        };
        assert_eq!(
            error.to_string(),
            format!("manifest not found: {}", safe_path(&path))
        );
        assert_eq!(crate::build::exit_code(&error.into()), 2);
        fs::write(&path, fixture().to_string()).unwrap();
        assert!(read_manifest(&WriteTarget::as_typed(path), &file_run()).is_ok());
    }

    #[test]
    fn applies_file_byte_limit_before_the_json_prepass() {
        let mut bytes = fixture().to_string().into_bytes();
        bytes.resize(MAX_FILE_SIZE as usize, b' ');
        assert!(load(&bytes).is_ok(), "manifest at the byte cap must pass");
        bytes.push(b' ');
        assert_refusal(load(bytes), "file: exceeds the byte limit");
    }

    #[cfg(unix)]
    fn make_fifo(path: &Path) {
        assert!(std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap()
            .success());
    }

    #[cfg(unix)]
    fn read_promptly(target: WriteTarget) -> Result<Manifest, MdsError> {
        let (send, recv) = std::sync::mpsc::sync_channel(1);
        let worker =
            std::thread::spawn(move || send.send(read_manifest(&target, &file_run())).is_ok());
        let result = recv
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap_or_else(|_| panic!("the manifest read must not wait for a FIFO"));
        assert!(worker.join().unwrap());
        result
    }

    #[test]
    fn refuses_a_symlink_manifest() {
        let dir = tempdir().unwrap();
        let regular = dir.path().join("regular-lock.json");
        fs::write(&regular, fixture().to_string()).unwrap();
        assert!(read_manifest(&WriteTarget::as_typed(regular.clone()), &file_run()).is_ok());

        let link = dir.path().join("link-lock.json");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&regular, &link).expect("cannot create a test file link");
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&regular, &link)
            .expect("cannot create test file link; check Developer Mode or privileges");
        assert_refusal(
            read_manifest(&WriteTarget::as_typed(link), &file_run()),
            "file: expected a regular file, not a symlink or special file",
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_fifo_manifest() {
        let dir = tempdir().unwrap();
        let fifo = dir.path().join("fifo-lock.json");
        make_fifo(&fifo);
        assert_refusal(
            read_promptly(WriteTarget::as_typed(fifo)),
            "file: expected a regular file, not a symlink or special file",
        );
    }

    #[test]
    fn refuses_bad_path_keys_without_echo() {
        let mut bad_keys = vec![
            "/name".to_string(),
            "a/../b".into(),
            "C:name".into(),
            "//server/share".into(),
            "a//b".into(),
            "a/./b".into(),
            String::new(),
        ];
        bad_keys.push(format!("{OMIT}{}", char::from(27)));
        for key in bad_keys {
            let mut data = fixture();
            data["variants"]["default"]["outputs"] = json!({(key): output()});
            assert_refusal(load_json(&data), "variants.outputs: invalid relative key");
            data["variants"]["default"]["outputs"] = json!({"a/b.md": output()});
            assert!(load_json(&data).is_ok(), "the path key control must pass");
        }
    }

    #[cfg(unix)]
    #[test]
    fn does_not_open_a_file_named_in_a_record() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("lock.json");
        let fifo = dir.path().join("named.mds");
        make_fifo(&fifo);
        let mut data = fixture();
        data["variants"]["default"]["outputs"]["entry.md"]["entry"] = json!(&fifo);
        fs::write(&path, data.to_string()).unwrap();
        let target = WriteTarget::as_typed(path.clone());
        assert_refusal(
            read_promptly(target.clone()),
            "variants.outputs.entry: invalid relative key",
        );
        data["variants"]["default"]["outputs"]["entry.md"]["entry"] = json!("named.mds");
        fs::write(&path, data.to_string()).unwrap();
        assert!(read_promptly(target).is_ok());
    }

    #[test]
    fn refuses_unknown_manifest_version_before_the_versioned_fields() {
        let mut data = fixture();
        data["manifest_version"] = json!(22);
        data[OMIT] = json!(OMIT);
        assert_refusal(load_json(&data), "manifest_version: expected 1, found 22");
    }

    #[test]
    fn refuses_invalid_json_and_duplicate_keys_without_echo() {
        assert_refusal(
            load(format!(r#"{{"{OMIT}":"unterminated"#)),
            "root: invalid JSON object",
        );
        assert_refusal(load([0xff]), "file: expected UTF-8 JSON");
        let duplicate = format!(r#"{{"{OMIT}": 1, "{OMIT}": 2}}"#);
        let bytes = fixture().to_string().replace("null", &duplicate);
        assert_refusal(load(bytes), "root: duplicate keys");
    }

    #[test]
    fn refuses_unknown_fields_at_each_record_level() {
        let mut variants = fixture();
        let variant = &mut variants["variants"]["default"];
        let out = &mut variant["outputs"]["entry.md"];
        out["remote"][0][OMIT] = json!(OMIT);
        assert_refusal(
            load_json(&variants),
            "variants.outputs.remote: invalid fields",
        );
        let mut data = fixture();
        data["variants"]["default"]["outputs"]["entry.md"][OMIT] = json!(OMIT);
        assert_refusal(load_json(&data), "variants.outputs: invalid fields");
        let mut data = fixture();
        data["variants"]["default"]["variables"]["b"][OMIT] = json!(OMIT);
        assert_refusal(load_json(&data), "variants.variables: invalid fields");
        let mut data = fixture();
        data["variants"]["default"][OMIT] = json!(OMIT);
        assert_refusal(load_json(&data), "variants: invalid fields");
        let mut data = fixture();
        data["run"][OMIT] = json!(OMIT);
        assert_refusal(load_json(&data), "run: invalid fields");
        let mut data = fixture();
        data["config"][OMIT] = json!(OMIT);
        assert_refusal(load_json(&data), "config: invalid fields");
        let mut data = fixture();
        data[OMIT] = json!(OMIT);
        assert_refusal(load_json(&data), "root: invalid fields");
    }

    #[test]
    fn refuses_bad_hashes_in_each_hash_field() {
        for (pointer, field) in [
            ("/config/sha256", "config.sha256"),
            ("/variants/default/vars_file", "variants.vars_file"),
            (
                "/variants/default/outputs/entry.md/sha256",
                "variants.outputs.sha256",
            ),
            (
                "/variants/default/outputs/entry.md/inputs/entry.mds",
                "variants.outputs.inputs",
            ),
            (
                "/variants/default/outputs/entry.md/remote/0/body",
                "variants.outputs.remote.body",
            ),
            (
                "/variants/default/outputs/entry.md/remote/0/headers",
                "variants.outputs.remote.headers",
            ),
        ] {
            let mut data = fixture();
            *data.pointer_mut(pointer).unwrap() = json!(OMIT);
            assert_refusal(load_json(&data), &format!("{field}: invalid SHA-256 hash"));
        }
        for bad in [
            HASH.replace('=', "A"),
            HASH.replace('A', "-"),
            HASH.replace('A', ""),
            HASH.replace("A=", "B="),
        ] {
            let mut data = fixture();
            data["config"]["sha256"] = json!(bad);
            assert_refusal(load_json(&data), "config.sha256: invalid SHA-256 hash");
        }
    }

    #[test]
    fn run_mode_and_base_must_be_strings() {
        for (field, label) in [("mode", "file"), ("base", "config")] {
            let mut data = fixture();
            data["run"][field] = json!({(label): null});
            assert_refusal(load_json(&data), "run: invalid fields");
        }
    }

    #[test]
    fn refuses_different_run_shape() {
        for (field, value) in [
            ("mode", json!("directory")),
            ("base", json!("entry")),
            ("variants", json!(true)),
        ] {
            let mut data = fixture();
            data["run"][field] = value;
            assert_refusal(
                load_json(&data),
                &format!("run.{field}: run shape does not match the current build"),
            );
        }
        let mut data = fixture();
        data["variants"]["extra"] = data["variants"]["default"].clone();
        assert_refusal(
            load_json(&data),
            "variants: run shape does not match the current build",
        );
    }

    #[test]
    fn applies_entry_count_limits() {
        let mut data = fixture();
        let out = &mut data["variants"]["default"]["outputs"]["entry.md"];
        out["inputs"] = (0..MAX_INPUTS_PER_OUTPUT)
            .map(|n| (format!("{n}.mds"), json!(HASH)))
            .collect::<serde_json::Map<_, _>>()
            .into();
        out["remote"] = json!(vec![remote(); MAX_REMOTE_PER_OUTPUT]);
        assert!(
            load_json(&data).is_ok(),
            "per-output counts at the caps must pass"
        );
        let out = &mut data["variants"]["default"]["outputs"]["entry.md"];
        out["inputs"]["extra.mds"] = json!(HASH);
        assert_refusal(
            load_json(&data),
            "variants.outputs.inputs: exceeds the entry count limit",
        );
        let out = &mut data["variants"]["default"]["outputs"]["entry.md"];
        out["inputs"] = json!({});
        out["remote"].as_array_mut().unwrap().push(remote());
        assert_refusal(
            load_json(&data),
            "variants.outputs.remote: exceeds the entry count limit",
        );
    }

    #[test]
    fn applies_output_count_limit_before_reading_records() {
        let mut data = fixture();
        // Valid records at this count cannot fit under the byte cap. Use small
        // invalid records so the control can reach the output shape check.
        data["variants"]["default"]["outputs"] = (0..MAX_OUTPUTS)
            .map(|n| (format!("{n}.md"), Value::Null))
            .collect::<serde_json::Map<_, _>>()
            .into();
        assert_refusal(load_json(&data), "variants.outputs: invalid fields");
        data["variants"]["default"]["outputs"]["extra.md"] = Value::Null;
        assert_refusal(
            load_json(&data),
            "variants.outputs: exceeds the entry count limit",
        );
    }

    #[test]
    fn applies_key_template_and_recorded_output_byte_limits() {
        let mut data = fixture();
        let out = &mut data["variants"]["default"]["outputs"]["entry.md"];
        let key = "a".repeat(MAX_KEY_BYTES);
        let template = "é".repeat(MAX_TEMPLATE_BYTES / 2);
        out["entry"] = json!(&key);
        out["remote"][0]["template"] = json!(&template);
        out["bytes"] = json!(MAX_RECORDED_OUTPUT_BYTES);
        assert!(load_json(&data).is_ok(), "lengths at the caps must pass");

        let out_at = "/variants/default/outputs/entry.md";
        for (suffix, value, field) in [
            (
                "entry",
                json!(format!("{key}b")),
                "entry: exceeds the key byte limit",
            ),
            (
                "remote/0/template",
                json!(format!("{template}b")),
                "remote.template: exceeds the byte limit",
            ),
            (
                "bytes",
                json!(MAX_RECORDED_OUTPUT_BYTES + 1),
                "bytes: exceeds the byte limit",
            ),
        ] {
            let mut bad = data.clone();
            *bad.pointer_mut(&format!("{out_at}/{suffix}")).unwrap() = value;
            assert_refusal(load_json(&bad), &format!("variants.outputs.{field}"));
        }
    }
}
