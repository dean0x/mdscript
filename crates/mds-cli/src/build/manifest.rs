//! Typed records for the build manifest.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use super::admit::{file_identity, resolve_dir_as_created};
use super::config::ProjectConfig;
use crate::output::WriteTarget;
use crate::write::{write_compiled, write_proven_output, Inputs};

use base64::{engine::general_purpose::STANDARD, Engine};
use mds::MdsError;
use serde::{de::IgnoredAny, ser::Error, Deserialize, Serialize, Serializer};
use serde_json::ser::{CharEscape, Formatter, PrettyFormatter};

pub(super) mod limits {
    pub(in crate::build) const MAX_FILE_SIZE: u64 = mds::MAX_FILE_SIZE;
    pub(in crate::build) const MAX_OUTPUTS: usize = 100_000;
    pub(in crate::build) const MAX_INPUTS_PER_OUTPUT: usize = 10_000;
    pub(in crate::build) const MAX_REMOTE_PER_OUTPUT: usize = 512;
    pub(in crate::build) const MAX_KEY_BYTES: usize = 4_096;
    pub(in crate::build) const MAX_PAGE_LABEL_BYTES: usize = 1_024;
    pub(in crate::build) const MAX_TEMPLATE_BYTES: usize = 8_192;
    pub(in crate::build) const MAX_RECORDED_OUTPUT_BYTES: u64 = 52_428_800;
    // The vars pre-pass permits depth 64 below each root member. A recorded
    // value is four levels below `variants`: variant, variables, name, value.
    pub(in crate::build) const MAX_RECORDED_VALUE_DEPTH: usize = 64 - 4;
}

pub(super) const MANIFEST_VERSION: u32 = 1;
pub(super) const DEFAULT_VARIANT: &str = "default";

pub(super) fn check_variant_names<T>(
    named: bool,
    variants: &BTreeMap<String, T>,
) -> Result<(), (&'static str, &'static str)> {
    if variants.len() > super::config::MAX_VARIANTS {
        return Err(("variants", "exceeds the entry count limit"));
    }
    if named
        && !variants
            .keys()
            .all(|name| super::config::valid_variant_name(name))
    {
        return Err(("variants", "invalid variant name"));
    }
    Ok(())
}

/// Destination and canonical base of an opted-in run.
pub(super) struct ManifestTarget {
    pub(super) target: WriteTarget,
    pub(super) base: PathBuf,
    pub(super) manifest: Manifest,
    from_config: bool,
}

impl ManifestTarget {
    pub(super) fn for_single(
        path: Option<&Path>,
        config: Option<&ProjectConfig>,
        entry: Option<&Path>,
        to_stream: bool,
        variants: bool,
    ) -> miette::Result<Option<Self>> {
        let Some(target) = Self::select_target(path, config, to_stream)? else {
            return Ok(None);
        };
        let (base, base_kind) = match (config, entry) {
            (Some(config), _) => (config.dir.clone(), RunBase::Config),
            (None, Some(path)) => (
                resolve_dir_as_created(mds::effective_parent(path))
                    .ok_or_else(|| io("cannot resolve the manifest base"))?,
                RunBase::Entry,
            ),
            (None, None) => (
                resolve_dir_as_created(Path::new("."))
                    .ok_or_else(|| io("cannot resolve the manifest base"))?,
                RunBase::Cwd,
            ),
        };
        let mode = if entry.is_some() {
            RunMode::File
        } else {
            RunMode::Stdin
        };
        Ok(Some(Self::new(
            target, base, base_kind, mode, config, variants,
        )))
    }

    pub(super) fn for_directory(
        path: Option<&Path>,
        config: Option<&ProjectConfig>,
        canonical_dir: &Path,
        variants: bool,
    ) -> Result<Option<Self>, MdsError> {
        let Some(target) = Self::select_target(path, config, false)? else {
            return Ok(None);
        };
        let (base, base_kind) = config.map_or_else(
            || (canonical_dir.to_path_buf(), RunBase::Directory),
            |config| (config.dir.clone(), RunBase::Config),
        );
        Ok(Some(Self::new(
            target,
            base,
            base_kind,
            RunMode::Directory,
            config,
            variants,
        )))
    }

    fn select_target(
        path: Option<&Path>,
        config: Option<&ProjectConfig>,
        to_stream: bool,
    ) -> Result<Option<(WriteTarget, bool)>, MdsError> {
        if let Some(path) = path {
            return Ok(Some((WriteTarget::as_typed(path.to_path_buf()), false)));
        }
        let Some((config, manifest)) =
            config.and_then(|c| c.config.build.manifest.as_ref().map(|m| (c, m)))
        else {
            return Ok(None);
        };
        if to_stream {
            return Err(MdsError::invalid_options(
                "use --manifest <path> when the output is stdout",
            ));
        }
        let path = Path::new(&manifest.path);
        check_config_manifest_name(path)?;
        Ok(Some((
            WriteTarget::below(&config.dir, &config.shown_dir, path),
            true,
        )))
    }

    fn new(
        (target, from_config): (WriteTarget, bool),
        base: PathBuf,
        base_kind: RunBase,
        mode: RunMode,
        config: Option<&ProjectConfig>,
        variants: bool,
    ) -> Self {
        let mut manifest = Manifest::new(Run {
            base: base_kind,
            mode,
            variants,
        });
        manifest.config = config.map(|config| ConfigRecord {
            path: "mds.json".into(),
            sha256: config.manifest_digest(),
        });
        Self {
            target,
            base,
            manifest,
            from_config,
        }
    }

    pub(super) fn output_key(&self, out: &WriteTarget) -> Result<String, MdsError> {
        let map = out.sibling(super::source_map::map_path_for);
        self.check_distinct(
            [out.path.as_path(), map.path.as_path()],
            "manifest path conflicts with an output file",
        )?;
        self.file_key(&out.path, "output is outside the manifest base")
    }

    pub(super) fn check_distinct<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a Path>,
        conflict: &'static str,
    ) -> Result<(), MdsError> {
        check_distinct(&self.target.path, paths, conflict)
    }

    pub(super) fn file_key(&self, path: &Path, outside: &'static str) -> Result<String, MdsError> {
        match relativize(&identity(path)?, &self.base) {
            RelativePath::Key(key) => {
                check_relative_key(&key)?;
                Ok(key)
            }
            RelativePath::Outside => Err(io(outside)),
        }
    }

    pub(super) fn write(self, inputs: &Inputs, quiet: bool) -> Result<(), MdsError> {
        let bytes = canonical_bytes(&self.manifest)?;
        let json = std::str::from_utf8(&bytes).map_err(|_| MdsError::Internal)?;
        if self.from_config {
            write_proven_output(
                &self.target,
                json,
                inputs,
                limits::MAX_FILE_SIZE,
                is_prior_manifest,
            )?;
        } else {
            write_compiled(&self.target, json, inputs)?;
        }
        if !quiet {
            crate::output::ewriteln!(
                "Manifest written to {}",
                crate::output::safe_path(&self.target.shown)
            );
        }
        Ok(())
    }
}

fn check_config_manifest_name(path: &Path) -> Result<(), MdsError> {
    if path.components().any(|part| match part {
        Component::Normal(name) => name
            .as_encoded_bytes()
            .split_first_chunk::<4>()
            .is_some_and(|(head, tail)| {
                head.eq_ignore_ascii_case(b".git")
                    && (tail.is_empty()
                        || cfg!(windows) && tail.iter().all(|b| matches!(b, b'.' | b' ')))
            }),
        _ => false,
    }) {
        return Err(io("build.manifest.path must not contain a .git component"));
    }
    if !path.file_name().is_some_and(|name| {
        let bytes = name.as_encoded_bytes();
        bytes
            .last_chunk::<5>()
            .is_some_and(|end| end.eq_ignore_ascii_case(b".json"))
    }) {
        return Err(io("build.manifest.path must end in .json"));
    }
    Ok(())
}

// The config read follows its final symlink, unlike a write target.
pub(super) fn manifest_config_path(
    config: Option<&ProjectConfig>,
) -> Result<Option<PathBuf>, MdsError> {
    config
        .map(|config| {
            config
                .file()
                .canonicalize()
                .map_err(|_| io("cannot resolve the config for the manifest"))
        })
        .transpose()
}

pub(super) fn check_vars_config(
    vars_file: Option<&Path>,
    config_file: Option<&Path>,
) -> Result<(), MdsError> {
    if let (Some(vars_file), Some(config_file)) = (vars_file, config_file) {
        check_distinct(
            vars_file,
            [config_file],
            "the vars file cannot also be mds.json in a manifest build",
        )?;
    }
    Ok(())
}

// Read only the fields that identify this format. Do not retain record data.
#[derive(Deserialize)]
struct PriorManifest<'a> {
    manifest_version: u32,
    #[serde(rename = "mds_version")]
    _mds_version: &'a str,
    run: Run,
    #[serde(deserialize_with = "prior_variants")]
    variants: BTreeMap<String, IgnoredAny>,
}

fn prior_variants<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, IgnoredAny>, D::Error> {
    use serde::de::{Error, MapAccess, Visitor};

    struct Names;
    impl<'de> Visitor<'de> for Names {
        type Value = BTreeMap<String, IgnoredAny>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map of variant names")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut names = BTreeMap::new();
            for _ in 0..super::config::MAX_VARIANTS {
                let Some(name) = map.next_key::<String>()? else {
                    return Ok(names);
                };
                if !super::config::valid_variant_name(&name) || names.contains_key(&name) {
                    return Err(A::Error::custom("invalid or duplicate variant name"));
                }
                names.insert(name, map.next_value()?);
            }
            if map.next_key::<IgnoredAny>()?.is_some() {
                return Err(A::Error::custom("too many variants"));
            }
            Ok(names)
        }
    }

    d.deserialize_map(Names)
}

fn is_prior_manifest(bytes: &[u8]) -> bool {
    bytes.trim_ascii_start().first() == Some(&b'{')
        && serde_json::from_slice::<PriorManifest<'_>>(bytes).is_ok_and(|manifest| {
            manifest.manifest_version == MANIFEST_VERSION
                && !manifest.variants.is_empty()
                && (manifest.run.variants
                    || (manifest.variants.len() == 1
                        && manifest.variants.contains_key(DEFAULT_VARIANT)))
        })
}

pub(super) fn check_distinct<'a>(
    path: &Path,
    paths: impl IntoIterator<Item = &'a Path>,
    conflict: &'static str,
) -> Result<(), MdsError> {
    let expected = identity(path)?;
    for path in paths {
        if identity(path)? == expected {
            return Err(io(conflict));
        }
    }
    Ok(())
}

fn identity(path: &Path) -> Result<PathBuf, MdsError> {
    file_identity(path).ok_or_else(|| io("cannot resolve a file path for the manifest"))
}

fn io(message: &'static str) -> MdsError {
    MdsError::Io {
        message: message.into(),
    }
}

// Field order is the wire order. Put the format version first and sort other fields by name.
#[derive(Serialize)]
pub(super) struct Manifest {
    manifest_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) config: Option<ConfigRecord>,
    pub(super) mds_version: Cow<'static, str>,
    pub(super) run: Run,
    pub(super) variants: BTreeMap<String, Variant>,
}

impl Manifest {
    pub(super) fn new(run: Run) -> Self {
        Self {
            manifest_version: MANIFEST_VERSION,
            config: None,
            mds_version: Cow::Borrowed(env!("CARGO_PKG_VERSION")),
            run,
            variants: BTreeMap::new(),
        }
    }
}

#[derive(Serialize)]
pub(super) struct ConfigRecord {
    pub(super) path: String,
    pub(super) sha256: Sha256,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Run {
    #[serde(deserialize_with = "run_label")]
    pub(super) base: RunBase,
    #[serde(deserialize_with = "run_label")]
    pub(super) mode: RunMode,
    pub(super) variants: bool,
}

// The wire format uses a string, not an externally tagged enum object.
fn run_label<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    T::deserialize(serde::de::value::StringDeserializer::new(
        String::deserialize(d)?,
    ))
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum RunBase {
    Config,
    Directory,
    Entry,
    Cwd,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum RunMode {
    Directory,
    File,
    Stdin,
}

#[derive(Default, Serialize)]
pub(super) struct Variant {
    pub(super) outputs: BTreeMap<String, OutputRecord>,
    pub(super) variables: BTreeMap<String, VariableRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) vars_file: Option<DigestRecord>,
}

#[derive(Serialize)]
pub(super) struct OutputRecord {
    pub(super) bytes: u64,
    pub(super) entry: String,
    pub(super) inputs: BTreeMap<String, Sha256>,
    pub(super) inputs_outside_base: usize,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) pages: BTreeMap<String, PageRecord>,
    pub(super) remote: Vec<RemoteRecord>,
    pub(super) sha256: Sha256,
}

#[derive(Clone, Serialize)]
pub(super) struct PageRecord {
    pub(super) id: String,
    pub(super) status: String,
    #[serde(rename = "type")]
    pub(super) page_type: String,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub(super) struct RemoteRecord {
    pub(super) body: DigestRecord,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) headers: Option<DigestRecord>,
    #[serde(serialize_with = "serialize_method")]
    pub(super) method: mds::Method,
    pub(super) status: u16,
    pub(super) template: String,
}

fn serialize_method<S: Serializer>(method: &mds::Method, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(method.as_str())
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(untagged)]
pub(super) enum DigestRecord {
    Digest(Sha256),
    Hidden(Unrecorded),
}

impl std::fmt::Display for DigestRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Digest(hash) => std::fmt::Display::fmt(hash, f),
            Self::Hidden(_) => f.write_str(Unrecorded::TEXT),
        }
    }
}

#[derive(PartialEq, Serialize)]
#[serde(untagged)]
pub(super) enum VariableRecord {
    Recorded {
        #[serde(serialize_with = "serialize_value")]
        value: mds::Value,
    },
    Hidden(Unrecorded),
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Unrecorded {
    Unrecorded,
}

impl Unrecorded {
    pub(super) const TEXT: &'static str = "unrecorded";
}

impl Serialize for Unrecorded {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(Self::TEXT)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Sha256(pub(super) [u8; 32]);

impl Sha256 {
    const PREFIX: &'static str = "sha256-";
    const BASE64_LEN: usize = 44;

    #[must_use]
    pub(super) fn from_sri(text: &str) -> Option<Self> {
        let encoded = text.strip_prefix(Self::PREFIX)?;
        if encoded.len() != Self::BASE64_LEN {
            return None;
        }
        let mut digest = [0; 32];
        let len = STANDARD.decode_slice(encoded, &mut digest).ok()?;
        (len == digest.len()).then_some(Self(digest))
    }
}

impl std::fmt::Display for Sha256 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", Self::PREFIX, STANDARD.encode(self.0))
    }
}

impl Serialize for Sha256 {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

#[must_use]
pub(super) fn hash_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hash = [0; 32];
    hash.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
    hash
}

fn serialize_value<S: Serializer>(value: &mds::Value, s: S) -> Result<S::Ok, S::Error> {
    ValueRef(value).serialize(s)
}

struct ValueRef<'a>(&'a mds::Value);

impl Serialize for ValueRef<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            mds::Value::Null => s.serialize_unit(),
            mds::Value::Boolean(value) => s.serialize_bool(*value),
            mds::Value::String(value) => s.serialize_str(value),
            mds::Value::Number(value) => {
                if !value.is_finite() {
                    return Err(S::Error::custom("manifest value is not finite"));
                }
                const MAX_EXACT_INT: f64 = 9_007_199_254_740_992.0;
                if value.abs() <= MAX_EXACT_INT && value.fract() == 0.0 {
                    s.serialize_i64(*value as i64)
                } else {
                    s.serialize_f64(*value)
                }
            }
            mds::Value::Array(values) => s.collect_seq(values.iter().map(Self)),
            mds::Value::Object(values) => values
                .iter()
                .map(|(key, value)| (key, Self(value)))
                .collect::<BTreeMap<_, _>>()
                .serialize(s),
            _ => Err(S::Error::custom("unsupported manifest value")),
        }
    }
}

#[must_use = "encode errors must be reported before the manifest write"]
pub(super) fn canonical_bytes(manifest: &Manifest) -> Result<Vec<u8>, MdsError> {
    validate(manifest)?;
    let mut bytes = CappedBytes(Vec::new());
    manifest
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut bytes,
            CanonicalJson(PrettyFormatter::with_indent(b"  ")),
        ))
        .map_err(|err| {
            if err.io_error_kind() == Some(io::ErrorKind::FileTooLarge) {
                size_error()
            } else {
                MdsError::Io {
                    message: "cannot encode manifest value".into(),
                }
            }
        })?;
    bytes.write_all(b"\n").map_err(|_| size_error())?;
    Ok(bytes.0)
}

fn validate(manifest: &Manifest) -> Result<(), MdsError> {
    if let Some(config) = &manifest.config {
        check_relative_key(&config.path)?;
    }
    check_variant_names(manifest.run.variants, &manifest.variants)
        .map_err(|(_, reason)| io(reason))?;
    let mut output_count = 0usize;
    for (name, variant) in &manifest.variants {
        check_key_bytes(name)?;
        output_count = output_count.saturating_add(variant.outputs.len());
        check_output_count(output_count)?;
        for (name, record) in &variant.variables {
            check_key_bytes(name)?;
            if let VariableRecord::Recorded { value } = record {
                check_value_depth(value, 0)?;
            }
        }
        for (path, out) in &variant.outputs {
            check_relative_key(path)?;
            check_relative_key(&out.entry)?;
            check_output_size(out.bytes)?;
            check_per_output_counts(out.inputs.len(), out.remote.len(), out.pages.len())?;
            for path in out.inputs.keys() {
                check_relative_key(path)?;
            }
            check_pages(&out.inputs, &out.pages)?;
            for remote in &out.remote {
                check_template_bytes(&remote.template)?;
            }
        }
    }
    Ok(())
}

pub(super) fn check_value_depth(value: &mds::Value, parents: usize) -> Result<(), MdsError> {
    let depth = parents
        + usize::from(matches!(
            value,
            mds::Value::Array(_) | mds::Value::Object(_)
        ));
    check_limit(
        depth,
        limits::MAX_RECORDED_VALUE_DEPTH,
        "manifest value depth",
    )?;
    match value {
        mds::Value::Array(values) => values
            .iter()
            .try_for_each(|child| check_value_depth(child, depth)),
        mds::Value::Object(values) => values
            .values()
            .try_for_each(|child| check_value_depth(child, depth)),
        _ => Ok(()),
    }
}

pub(super) fn check_output_count(count: usize) -> Result<(), MdsError> {
    check_limit(count, limits::MAX_OUTPUTS, "manifest output count")
}

fn check_per_output_counts(inputs: usize, remote: usize, pages: usize) -> Result<(), MdsError> {
    check_limit(
        inputs,
        limits::MAX_INPUTS_PER_OUTPUT,
        "manifest input count per output",
    )?;
    check_limit(
        remote,
        limits::MAX_REMOTE_PER_OUTPUT,
        "manifest remote count per output",
    )?;
    check_limit(pages, inputs, "manifest page count per output")
}

fn check_pages(
    inputs: &BTreeMap<String, Sha256>,
    pages: &BTreeMap<String, PageRecord>,
) -> Result<(), MdsError> {
    for (key, page) in pages {
        if !inputs.contains_key(key) {
            return Err(MdsError::Io {
                message: "manifest page key is not in inputs".into(),
            });
        }
        check_key_bytes(&page.id)?;
        for label in [&page.page_type, &page.status] {
            check_limit(
                label.len(),
                limits::MAX_PAGE_LABEL_BYTES,
                "manifest page label bytes",
            )?;
        }
    }
    Ok(())
}

pub(super) fn check_key_bytes(key: &str) -> Result<(), MdsError> {
    check_limit(key.len(), limits::MAX_KEY_BYTES, "manifest key bytes")
}

fn check_template_bytes(template: &str) -> Result<(), MdsError> {
    check_limit(
        template.len(),
        limits::MAX_TEMPLATE_BYTES,
        "manifest template bytes",
    )
}

/// Minimum bytes per output, including the outer key's quotes and colon.
/// The caller adds the key text. Omit separators, whitespace and escape expansion.
#[must_use = "check the record size before adding it to the manifest"]
pub(super) fn output_size_floor(
    entry: &str,
    inputs: &BTreeMap<String, Sha256>,
    pages: &BTreeMap<String, PageRecord>,
    remote: &[RemoteRecord],
) -> Result<usize, MdsError> {
    const DIGEST_BYTES: usize = Sha256::PREFIX.len() + Sha256::BASE64_LEN;
    const OUTPUT_FRAME: usize =
        r#""":{"bytes":0,"entry":"","inputs":{},"inputs_outside_base":0,"remote":[],"sha256":""}"#
            .len();
    const INPUT_FRAME: usize = 5 + DIGEST_BYTES; // Two pairs of quotes and a colon.
    const PAGE_FRAME: usize = r#""":{"id":"","status":"","type":""}"#.len();
    const REMOTE_FRAME: usize =
        r#"{"body":"unrecorded","method":"","status":0,"template":""}"#.len();

    // Bound the sums before they run. Each string has a byte limit as well.
    check_per_output_counts(inputs.len(), remote.len(), pages.len())?;
    let mut size = OUTPUT_FRAME + DIGEST_BYTES + entry.len();
    for key in inputs.keys() {
        check_key_bytes(key)?;
        size += INPUT_FRAME + key.len();
    }
    check_pages(inputs, pages)?;
    if !pages.is_empty() {
        size += r#""pages":{}"#.len();
    }
    for (key, page) in pages {
        size += PAGE_FRAME + key.len() + page.id.len() + page.page_type.len() + page.status.len();
    }
    for item in remote {
        check_template_bytes(&item.template)?;
        size += REMOTE_FRAME + item.method.as_str().len() + item.template.len();
    }
    Ok(size)
}

fn check_limit(actual: usize, max: usize, label: &str) -> Result<(), MdsError> {
    if actual > max {
        return Err(MdsError::ResourceLimit {
            message: format!("{label} exceeds maximum of {max}"),
        });
    }
    Ok(())
}

// Check the exact emitted bytes before an output write.
#[must_use = "oversized output must be refused"]
pub(super) fn check_output_size(bytes: u64) -> Result<(), MdsError> {
    if bytes > limits::MAX_RECORDED_OUTPUT_BYTES {
        return Err(MdsError::ResourceLimit {
            message: format!(
                "manifest output exceeds maximum size of {} bytes",
                limits::MAX_RECORDED_OUTPUT_BYTES
            ),
        });
    }
    Ok(())
}

pub(super) fn size_error() -> MdsError {
    MdsError::ResourceLimit {
        message: format!(
            "manifest exceeds maximum size of {} bytes",
            limits::MAX_FILE_SIZE
        ),
    }
}

struct CappedBytes(Vec<u8>);

impl Write for CappedBytes {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let cap = limits::MAX_FILE_SIZE as usize;
        let len = self.0.len();
        if buf.len() > cap - len {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let needed = len + buf.len();
        if needed > self.0.capacity() {
            let next = (self.0.capacity() * 2).clamp(needed, cap);
            self.0.reserve_exact(next - len);
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct CanonicalJson(PrettyFormatter<'static>);

// Delegate structural whitespace to serde_json and escape only inside JSON strings.
macro_rules! pretty {
    ($($name:ident($($arg:ident : $ty:ty),*)),+ $(,)?) => {$ (
        fn $name<W: ?Sized + Write>(&mut self, writer: &mut W $(, $arg: $ty)*) -> io::Result<()> {
            self.0.$name(writer $(, $arg)*)
        }
    )+};
}

impl Formatter for CanonicalJson {
    pretty!(
        begin_array(),
        end_array(),
        begin_array_value(first: bool),
        end_array_value(),
        begin_object(),
        end_object(),
        begin_object_key(first: bool),
        begin_object_value(),
        end_object_value(),
    );

    fn write_string_fragment<W: ?Sized + Write>(
        &mut self,
        writer: &mut W,
        text: &str,
    ) -> io::Result<()> {
        let mut start = 0;
        for (index, ch) in text
            .char_indices()
            .filter(|&(_, ch)| mds::is_forbidden_path_char(ch))
        {
            writer.write_all(&text.as_bytes()[start..index])?;
            write!(writer, "\\u{:04X}", u32::from(ch))?;
            start = index + ch.len_utf8();
        }
        writer.write_all(&text.as_bytes()[start..])
    }

    fn write_char_escape<W: ?Sized + Write>(
        &mut self,
        writer: &mut W,
        escape: CharEscape,
    ) -> io::Result<()> {
        let byte = match escape {
            CharEscape::Backspace => 0x08,
            CharEscape::Tab => 0x09,
            CharEscape::LineFeed => 0x0a,
            CharEscape::FormFeed => 0x0c,
            CharEscape::CarriageReturn => 0x0d,
            CharEscape::AsciiControl(byte) => byte,
            _ => return self.0.write_char_escape(writer, escape),
        };
        write!(writer, "\\u{byte:04X}")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RelativePath {
    Key(String),
    Outside,
}

/// Compare paths in the same canonical form. Never use a lossy spelling.
#[must_use]
pub(super) fn relativize(canonical: &Path, base: &Path) -> RelativePath {
    let Ok(relative) = canonical.strip_prefix(base) else {
        return RelativePath::Outside;
    };
    let mut key = String::new();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return RelativePath::Outside;
        };
        let Some(part) = part.to_str() else {
            return RelativePath::Outside;
        };
        if !key.is_empty() {
            key.push('/');
        }
        key.push_str(part);
    }
    if key.is_empty() {
        RelativePath::Outside
    } else {
        RelativePath::Key(key)
    }
}

/// Use one portable key grammar on every host, even for keys read on another host.
#[must_use = "invalid manifest keys must be refused"]
pub(crate) fn check_relative_key(key: &str) -> Result<(), MdsError> {
    check_key_bytes(key)?;
    let drive = matches!(key.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', ..]);
    if drive
        || key.contains('\\')
        || key.split('/').any(|part| matches!(part, "" | "." | ".."))
        || key.chars().any(mds::is_forbidden_path_char)
    {
        return Err(MdsError::Io {
            message: "manifest key must be a portable relative path".into(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_build_refuses_a_config_it_cannot_resolve_without_vars() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("main.mds");
        let file = dir.path().join("mds.json");
        std::fs::write(&file, "{}").unwrap();
        let config = super::super::config::load_config(&entry).unwrap().unwrap();
        std::fs::remove_file(&file).unwrap();

        let error = manifest_config_path(Some(&config)).unwrap_err();
        assert!(
            matches!(error, MdsError::Io { message } if message == "cannot resolve the config for the manifest")
        );
    }

    fn manifest() -> Manifest {
        Manifest::new(Run {
            base: RunBase::Config,
            mode: RunMode::File,
            variants: false,
        })
    }

    fn output() -> OutputRecord {
        OutputRecord {
            bytes: 3,
            entry: "src/a.mds".into(),
            inputs: BTreeMap::new(),
            inputs_outside_base: 0,
            pages: BTreeMap::new(),
            remote: Vec::new(),
            sha256: Sha256(hash_bytes(b"abc")),
        }
    }

    fn with_value(value: mds::Value) -> Manifest {
        let mut manifest = manifest();
        manifest
            .variants
            .entry("default".into())
            .or_default()
            .variables
            .insert("value".into(), VariableRecord::Recorded { value });
        manifest
    }

    #[test]
    fn output_size_floor_counts_page_keys_and_labels() {
        let mut out = output();
        out.inputs.insert("rules/a.md".into(), out.sha256);
        let without = output_size_floor(&out.entry, &out.inputs, &out.pages, &out.remote).unwrap();
        out.pages.insert(
            "rules/a.md".into(),
            PageRecord {
                id: "a".into(),
                status: "stable".into(),
                page_type: "Rule".into(),
            },
        );

        let with = output_size_floor(&out.entry, &out.inputs, &out.pages, &out.remote).unwrap();
        assert_eq!(
            with - without,
            r#""pages":{"rules/a.md":{"id":"a","status":"stable","type":"Rule"}}"#.len()
        );
    }

    #[test]
    fn canonical_manifest_matches_golden_bytes() {
        let digest = Sha256(hash_bytes(b"abc"));
        let mut manifest = manifest();
        manifest.config = Some(ConfigRecord {
            path: "mds.json".into(),
            sha256: digest,
        });
        let mut out = output();
        out.inputs.insert("src/z.mds".into(), digest);
        out.inputs.insert("src/a.mds".into(), digest);
        out.remote.push(RemoteRecord {
            body: DigestRecord::Hidden(Unrecorded::Unrecorded),
            headers: None,
            method: mds::Method::Get,
            status: 200,
            template: "https://example.test/{{x}}".into(),
        });
        manifest.variants.insert(
            "default".into(),
            Variant {
                outputs: [("dist/a.md".into(), out)].into(),
                variables: [(
                    "hidden".into(),
                    VariableRecord::Hidden(Unrecorded::Unrecorded),
                )]
                .into(),
                vars_file: Some(DigestRecord::Digest(digest)),
            },
        );
        let expected = r#"{
  "manifest_version": 1,
  "config": {
    "path": "mds.json",
    "sha256": "sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="
  },
  "mds_version": "<version>",
  "run": {
    "base": "config",
    "mode": "file",
    "variants": false
  },
  "variants": {
    "default": {
      "outputs": {
        "dist/a.md": {
          "bytes": 3,
          "entry": "src/a.mds",
          "inputs": {
            "src/a.mds": "sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=",
            "src/z.mds": "sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="
          },
          "inputs_outside_base": 0,
          "remote": [
            {
              "body": "unrecorded",
              "method": "GET",
              "status": 200,
              "template": "https://example.test/{{x}}"
            }
          ],
          "sha256": "sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="
        }
      },
      "variables": {
        "hidden": "unrecorded"
      },
      "vars_file": "sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="
    }
  }
}
"#
        .replace("<version>", env!("CARGO_PKG_VERSION"));
        let actual = canonical_bytes(&manifest).unwrap();
        assert_eq!(actual, expected.as_bytes());
        assert_eq!(canonical_bytes(&manifest).unwrap(), actual);
    }

    #[test]
    fn canonical_values_escape_forbidden_characters_and_sort_objects() {
        let text: String = [0x202e, 0x85, 0x09, 0x0a]
            .into_iter()
            .map(|n| char::from_u32(n).unwrap())
            .collect();
        let manifest = with_value(mds::Value::Object(
            [
                ("z".into(), mds::Value::String(text.clone())),
                ("a".into(), mds::Value::Number(9_007_199_254_740_992.0)),
                (
                    "m".into(),
                    mds::Value::Array(vec![
                        mds::Value::Number(-0.0),
                        mds::Value::Number(2.5),
                        mds::Value::Number(9_007_199_254_740_994.0),
                    ]),
                ),
            ]
            .into(),
        ));
        let bytes = canonical_bytes(&manifest).unwrap();
        let wire = std::str::from_utf8(&bytes).unwrap();
        assert!(
            !text.chars().take(2).any(|ch| wire.contains(ch)),
            "literal forbidden character in manifest"
        );
        assert!(wire.contains(r#""z": "\u202E\u0085\u0009\u000A""#));
        assert!(wire.contains("\"a\": 9007199254740992,"));
        assert!(wire.contains(
            "\n              0,\n              2.5,\n              9007199254740994.0\n"
        ));
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            json["variants"]["default"]["variables"]["value"]["value"]["z"],
            text
        );
    }

    #[test]
    fn canonical_writer_rejects_non_finite_values() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(canonical_bytes(&with_value(mds::Value::Number(value))).is_err());
        }
    }

    #[test]
    fn only_portable_relative_path_keys_are_valid() {
        let forbidden = format!("a{}b", char::from(0x85));
        for key in [
            "",
            ".",
            "..",
            "/",
            "a//b",
            "a/./b",
            "a/../b",
            "a/",
            "C:a",
            "C:/a",
            r"\\server\share",
            r"a\b",
            &forbidden,
        ] {
            assert!(
                check_relative_key(key).is_err(),
                "invalid path key accepted"
            );
        }
        assert!(check_relative_key("a/b").is_ok());
        assert!(check_relative_key(&"a".repeat(limits::MAX_KEY_BYTES)).is_ok());
        assert!(matches!(
            check_relative_key(&"a".repeat(limits::MAX_KEY_BYTES + 1)),
            Err(MdsError::ResourceLimit { .. })
        ));
        let mut manifest = manifest();
        manifest
            .variants
            .entry("default".into())
            .or_default()
            .outputs
            .insert("../out.md".into(), output());
        assert!(
            canonical_bytes(&manifest).is_err(),
            "writer must check its own path keys"
        );
    }

    #[test]
    fn relative_paths_use_components_and_forward_slashes() {
        let base = Path::new("project");
        assert_eq!(
            relativize(&base.join("src").join("a.mds"), base),
            RelativePath::Key("src/a.mds".into())
        );
        assert_eq!(relativize(base, base), RelativePath::Outside);
        assert_eq!(
            relativize(Path::new("project-other/a.mds"), base),
            RelativePath::Outside
        );
    }

    #[cfg(unix)]
    #[test]
    fn unrepresentable_path_is_outside_without_lossy_conversion() {
        use std::os::unix::ffi::OsStrExt;
        let base = Path::new("project");
        assert_eq!(
            relativize(&base.join(std::ffi::OsStr::from_bytes(&[0xff])), base),
            RelativePath::Outside
        );
    }

    #[test]
    fn writer_rejects_size_after_escape_expansion() {
        let marker = char::from(0x85).to_string();
        let too_large = marker.repeat(limits::MAX_FILE_SIZE as usize / 6);
        let err = canonical_bytes(&with_value(mds::Value::String(too_large)))
            .expect_err("reject a manifest over the byte limit");
        assert!(matches!(err, MdsError::ResourceLimit { .. }));
        assert_eq!(crate::build::exit_code(&miette::Report::new(err)), 3);
    }

    #[test]
    fn recorded_output_cap_is_the_core_output_cap() {
        let text = format!("{}\n", "x".repeat(1024 * 1024 - 1));
        let templates = |extra| format!("{extra}{}", "{{chunk}}".repeat(50));
        let compile = |tail| {
            mds::compile_str_collecting_warnings(
                &templates(tail),
                None,
                Some([("chunk".into(), mds::Value::String(text.clone()))].into()),
            )
        };
        let mds::CompiledOutput::Markdown(output) = compile("").unwrap().output else {
            panic!("expected Markdown output");
        };
        assert_eq!(output.len() as u64, limits::MAX_RECORDED_OUTPUT_BYTES);
        let err = compile("x").unwrap_err();
        assert!(matches!(err, MdsError::ResourceLimit { .. }));
        assert_eq!(
            err.to_string(),
            "resource limit exceeded: output exceeds maximum size of 52428800 bytes"
        );
    }
}
