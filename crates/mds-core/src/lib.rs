//! # MDS — Markdown Script Compiler
//!
//! Compile composable LLM prompt templates from `.mds` files to Markdown.
//!
//! ## Quick Start
//!
//! **In-memory compilation** — compile from a string with no files involved:
//!
//! ```rust
//! let result = mds::compile_str("---\nname: World\n---\nHello {{name}}!\n")?;
//! assert_eq!(result.into_markdown()?, "---\nname: World\n---\nHello World!\n");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! **File-based compilation** — compile a template file to Markdown:
//!
//! ```rust,no_run
//! use std::path::Path;
//! let result = mds::compile(Path::new("template.mds"), None)?;
//! let md = result.into_markdown()?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! **With runtime variables** — load vars from JSON and pass them in:
//!
//! ```rust,no_run
//! use std::path::Path;
//! let vars = mds::load_vars_file(Path::new("vars.json"))?;
//! let result = mds::compile(Path::new("template.mds"), Some(vars))?;
//! let md = result.into_markdown()?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! **Validation only** — check a template without rendering output:
//!
//! ```rust,no_run
//! use std::path::Path;
//! mds::check(Path::new("template.mds"), None)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

pub(crate) mod arity;
pub(crate) mod ast;
pub(crate) mod builtins;
pub(crate) mod data;
pub(crate) mod error;
pub(crate) mod escape_class;
pub(crate) mod evaluator;
pub(crate) mod formatter;
pub(crate) mod fs;
#[doc(hidden)]
pub mod host_panic;
pub(crate) mod lexer;
pub(crate) mod limits;
pub(crate) mod lint;
pub(crate) mod options;
pub(crate) mod parser;
pub(crate) mod resolver;
pub(crate) mod scope;
pub(crate) mod source_path;
pub(crate) mod sourcemap;
pub(crate) mod validator;
pub(crate) mod value;
pub(crate) mod vars_json;
#[cfg(any(windows, test))]
pub(crate) mod verbatim;

pub use data::envelope::envelope_keeps_header;
pub use data::policy::{
    AllowItem, Layer, NarrowError, NetworkPolicy, PolicyError, Refusal, Secret, SecretValue,
    METHOD_GRANT_GRAMMAR,
};
pub use data::request::{
    CacheRule, HeaderValue, Method, Request, RequestHeader, RequestId, RequestIdError, RunKey,
    USER_AGENT,
};
pub use data::step::{FetchContext, FetchState, RemoteInput, Response, Step, TransportFailure};
pub use data::url::{CheckedUrl, Host, Origin, Scheme, UrlError};
pub use data::wire::{NetworkKeys, NetworkOptions, RunKeyRule};
pub use formatter::{format_str, format_str_named, format_str_with};
pub use fs::{
    check_module_bytes, effective_parent, read_at_most, reject_forbidden_path, DirEntry,
    DirEntryKind, EntryPin, FileSystem, ModuleAliasError, NativeFs, ReadLog, VirtualFs,
};
pub use lint::{
    escape_path_for_message, find_unknown_rule_names, fix, format_unknown_rule_names_warning,
    is_forbidden_path_char, named_source_for_render, neutralize_source_for_render,
    sanitize_control_chars, sanitize_control_chars_wire, FixLineSpan, LintConfig, LintDiagnostic,
    LintResult, ParseSeverityError, Severity, TextEdit, UnknownRuleNames, KNOWN_LINT_RULES,
};
pub use options::{
    attach_lint_warnings, format_unknown_keys_error, json_type_name, parse_json_vars,
    parse_rule_severities, reject_unknown_json_keys, VarsError,
};
#[doc(hidden)]
pub use resolver::virtual_modules;
pub use resolver::{
    check_marker_agreement, check_module_type, ModuleCache, ModuleKey, ModuleRef, PageReadSet,
    PageWalkMemo,
};
pub use source_path::relativize_source;
pub use sourcemap::{CompileOptions, InvalidOptionsError, SourceMap, STRING_SOURCE_MAP_LABEL};

/// A single structured message produced by a template containing `@message` blocks.
///
/// Mirrors a chat API message: `{ "role": "system", "content": "..." }`.
///
/// This type is `#[non_exhaustive]`: new fields may be added in minor releases.
/// Obtain values from the compile API; do not construct via struct literal.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Message {
    /// The role string (e.g. `"system"`, `"user"`, `"assistant"`).
    pub role: String,
    /// The rendered body text of the message.
    pub content: String,
}

impl From<evaluator::EvalMessage> for Message {
    fn from(m: evaluator::EvalMessage) -> Self {
        Message {
            role: m.role,
            content: m.content,
        }
    }
}

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use evaluator::budget::{MemBudget, Part};
use resolver::{parse_frontmatter_yaml_with, Allowance};

pub use error::{module_count_exceeded, MdsError, SerializedError, SerializedSpan};
pub use value::Value;

/// The output of a compiled MDS template — either Markdown or structured messages.
///
/// Shape is intrinsic to the template: any `@message` block → Messages, otherwise Markdown.
///
/// This enum is `#[non_exhaustive]`: new variants may be added in minor releases.
/// Exhaustive `match` patterns require a `_ => { ... }` catch-all arm in external crates.
///
/// # JSON shape
/// Serializes as adjacently-tagged: `{"kind":"markdown","value":"..."}` or
/// `{"kind":"messages","value":[...]}`. (Internal tagging cannot represent newtype
/// variants wrapping `String`/`Vec`, so `content`/`value` field is required.)
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "lowercase")]
pub enum CompiledOutput {
    /// Plain Markdown — the template contained no `@message` blocks.
    Markdown(String),
    /// Structured messages — the template contained at least one `@message` block.
    Messages(Vec<Message>),
}

/// One OKF page that the compile read. This record holds no page body or metadata mapping.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PageRecord {
    /// Functional path reference in the same form as [`CompileResult::dependencies`].
    pub path: String,
    /// Bundle-relative ID of the first use, with no `.md` suffix.
    pub id: String,
    /// The value of `type` in the page header.
    #[serde(rename = "type")]
    pub page_type: String,
    /// The normalized status. The default is `stable`.
    pub status: String,
    #[serde(skip)]
    read_key: String,
}

impl PageRecord {
    /// Create a record from its four public values and its canonical read key.
    #[must_use]
    pub fn new(
        path: String,
        id: String,
        page_type: String,
        status: String,
        read_key: String,
    ) -> Self {
        Self {
            path,
            id,
            page_type,
            status,
            read_key,
        }
    }

    /// The resolved file key, in the same form as [`ReadLog::digests`] for native reads.
    #[must_use]
    pub fn read_key(&self) -> &str {
        &self.read_key
    }
}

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

    /// The directory path, in the same form as [`CompileResult::dependencies`].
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

/// The result of compiling an MDS template with full dependency tracking.
///
/// Returned by every `compile*` entry point. The `output` is intrinsic to the
/// template (Markdown or Messages). See [`CompileResult::dependencies`] for
/// the files that the compile uses.
///
/// This type is `#[non_exhaustive]`: new fields may be added in minor releases.
/// Obtain values from the compile API; do not construct via struct literal in
/// external crates.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CompileResult {
    /// The compiled output: Markdown or structured messages, depending on the template.
    pub output: CompiledOutput,
    /// Warnings emitted during compilation (e.g. empty `@include`).
    pub warnings: Vec<String>,
    /// Imported modules in depth-first resolution order, then local data files in
    /// first-read order, then pages and index files in first-read order. The entry
    /// module is not listed. Each file occurs once, even with multiple imports.
    /// A runtime variable that replaces a data entry adds no dependency. No URL
    /// or absent probe is listed.
    ///
    /// A virtual compile reports file keys. A native compile reports the
    /// absolute path of each file, spelled as it is on disk; on Windows the
    /// verbatim `\\?\` prefix that canonicalization adds is dropped (`C:\…`,
    /// `\\server\share\…`) wherever the conventional form names the same file,
    /// and kept on a path it cannot name exactly — one longer than `MAX_PATH`, or
    /// with a component such as a reserved device name or a trailing dot.
    ///
    /// These are **functional path references**, not display text: bundler plugins feed
    /// them straight back into a watcher. They are a named carve-out from the
    /// sanitization rule (spec §7.5, "Carve-out: functional path references") and are
    /// emitted verbatim by [`CompileResult::to_canonical_json`] — a key may contain any
    /// byte a filesystem permits, control characters and `\n` included. Consumers that
    /// display one must escape it themselves; [`sanitize_control_chars_wire`] applies the
    /// same escaping the diagnostic surfaces use.
    pub dependencies: Vec<String>,
    /// Source map for the compiled output.  Present only when
    /// `CompileOptions::source_map` is `true` (AC-API-02: absent, not null, when off).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_map: Option<SourceMap>,
    /// The URL entries that a step compile bound, in bind order, in template form: the
    /// module, the entry, the URL as declared and its origin, never an expanded URL. An
    /// entry of two modules occurs once per module. Empty for a compile that is not a
    /// step compile and for an entry that a runtime variable replays.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remote_inputs: Vec<RemoteInput>,
    /// One record for each page read, in first-read order. Index files are not pages.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<PageRecord>,
    /// Absent bundle-root `index.md` probes, in the same path form as `dependencies`.
    /// Watchers can use these paths to detect a new bundle root. Not serialized.
    #[serde(skip)]
    pub watch_paths: Vec<String>,
    /// Each directory entered by a page collection. Empty on wasm32. Not serialized.
    #[serde(skip)]
    pub dependency_dirs: Vec<DependencyDir>,
}

impl CompileResult {
    fn from_cache(
        cache: &mut ModuleCache,
        output: CompiledOutput,
        warnings: Vec<String>,
        source_map: Option<SourceMap>,
        entry: Option<&str>,
        path_form: fn(&str) -> String,
    ) -> Self {
        Self {
            output,
            warnings,
            dependencies: cache
                .dependency_keys()
                .filter(|key| Some(*key) != entry)
                .map(path_form)
                .collect(),
            source_map,
            remote_inputs: Vec::new(),
            pages: cache
                .page_records()
                .map(|(key, id, page_type, status)| {
                    PageRecord::new(
                        path_form(key),
                        id.to_owned(),
                        page_type.to_owned(),
                        status.to_owned(),
                        key.to_owned(),
                    )
                })
                .collect(),
            watch_paths: cache.absent_page_probes().map(path_form).collect(),
            #[cfg(target_arch = "wasm32")]
            dependency_dirs: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            dependency_dirs: cache
                .take_walked_directories()
                .map(|(path, dir)| DependencyDir {
                    path: path_form(&path),
                    names: dir.names,
                    collection_entries: dir.collection_entries,
                })
                .collect(),
        }
    }

    /// Extract the Markdown string, consuming `self`.
    /// Returns `Err(MdsError::ExpectedMarkdown)` when the output is `Messages`.
    pub fn into_markdown(self) -> Result<String, MdsError> {
        match self.output {
            CompiledOutput::Markdown(s) => Ok(s),
            CompiledOutput::Messages(_) => Err(MdsError::ExpectedMarkdown),
        }
    }

    /// Extract the messages vector, consuming `self`.
    /// Returns `Err(MdsError::ExpectedMessages)` when the output is `Markdown`.
    pub fn into_messages(self) -> Result<Vec<Message>, MdsError> {
        match self.output {
            CompiledOutput::Messages(v) => Ok(v),
            CompiledOutput::Markdown(_) => Err(MdsError::ExpectedMessages),
        }
    }

    /// Build the canonical discriminated-union JS object from this result.
    ///
    /// Produces the `{ kind, <active-payload>, warnings, dependencies }` shape
    /// shared by the NAPI and WASM bindings — a single authoritative implementation
    /// so both wire formats are guaranteed byte-identical.
    ///
    /// Shape:
    /// - Markdown: `{ kind: "markdown", output: <string>, warnings: string[], dependencies: string[] }`
    /// - Messages: `{ kind: "messages", messages: [{role,content},...], warnings: string[], dependencies: string[] }`
    ///
    /// The **inactive payload field is ABSENT** — a markdown result has no `messages`
    /// key; a messages result has no `output` key. The map has only the fields
    /// that the result needs.
    ///
    /// # Sanitization
    ///
    /// `warnings` entries are WIRE-escaped here (spec §7.5): a warning is display text,
    /// and an embedded `\n` would forge an extra warning line in a line-oriented
    /// consumer. `output` / `messages` are the command's **product** and are byte-faithful.
    /// `dependencies` and the embedded `sourceMap` are the **functional path reference**
    /// carve-out — emitted verbatim, so their paths reach the consumer with whatever
    /// bytes the filesystem allowed. See [`CompileResult::dependencies`] and
    /// [`crate::SourceMap`]; consumers that display those paths must escape them.
    /// `remoteInputs` (present only when not empty) is display text: each field of each
    /// `{module, entry, template, origin}` item is WIRE-escaped.
    /// `pages` is present only when not empty. Its `path` stays verbatim like a
    /// dependency, and `id`, `type` and `status` are WIRE-escaped.
    pub fn to_canonical_json(self) -> serde_json::Value {
        // Sanitize warnings at the serialization boundary (issue #176 / CWE-150):
        // warning strings may embed a hostile filename.  WIRE mode — this value is
        // consumed as JSON by the bindings, so an embedded newline could forge an
        // extra warning line downstream.
        let wire = |text: &str| {
            serde_json::Value::String(crate::lint::sanitize_control_chars_wire(text).into_owned())
        };
        let warnings: serde_json::Value = self
            .warnings
            .iter()
            .map(|w| wire(w))
            .collect::<Vec<_>>()
            .into();
        let dependencies: serde_json::Value = self
            .dependencies
            .into_iter()
            .map(serde_json::Value::String)
            .collect::<Vec<_>>()
            .into();
        // Source map: serialize if present; absent (not null) when off (AC-API-02).
        let source_map_val: Option<serde_json::Value> = self
            .source_map
            .map(|sm| serde_json::to_value(sm).unwrap_or(serde_json::Value::Null));
        // Remote inputs: absent when empty, so a compile that is not a step compile keeps
        // its exact shape.
        let remote_inputs: Option<serde_json::Value> =
            (!self.remote_inputs.is_empty()).then(|| {
                self.remote_inputs
                    .iter()
                    .map(|input| {
                        serde_json::json!({
                            "module": wire(&input.module),
                            "entry": wire(&input.entry),
                            "template": wire(&input.template),
                            "origin": wire(&input.origin),
                        })
                    })
                    .collect::<Vec<_>>()
                    .into()
            });

        let (kind, payload_key, payload) = match self.output {
            CompiledOutput::Markdown(text) => ("markdown", "output", text.into()),
            CompiledOutput::Messages(msgs) => {
                let messages = msgs
                    .into_iter()
                    .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
                    .collect::<Vec<_>>();
                ("messages", "messages", messages.into())
            }
        };
        let mut obj = serde_json::Map::new();
        obj.insert("kind".into(), kind.into());
        obj.insert(payload_key.into(), payload);
        obj.insert("warnings".into(), warnings);
        obj.insert("dependencies".into(), dependencies);
        if let Some(sm) = source_map_val {
            obj.insert("sourceMap".into(), sm);
        }
        if let Some(inputs) = remote_inputs {
            obj.insert("remoteInputs".into(), inputs);
        }
        if !self.pages.is_empty() {
            let pages = self
                .pages
                .into_iter()
                .map(|page| {
                    let mut record = serde_json::Map::new();
                    record.insert("path".into(), page.path.into());
                    record.insert("id".into(), wire(&page.id));
                    record.insert("type".into(), wire(&page.page_type));
                    record.insert("status".into(), wire(&page.status));
                    serde_json::Value::Object(record)
                })
                .collect::<Vec<_>>();
            obj.insert("pages".into(), pages.into());
        }
        serde_json::Value::Object(obj)
    }
}

// ── Test-only Markdown-extracting shims ───────────────────────────────────────
//
// The public `compile_*` entry points return a `CompileResult` whose `output` is
// intrinsic (Markdown or Messages). The many markdown-mode unit tests in the
// internal `#[cfg(test)]` modules (parser_tests, resolver_tests, …) predate the
// intrinsic API and assert on a plain `String`. These thin shims preserve the old
// `Result<String, MdsError>` shape — so a markdown template still surfaces compile
// errors via `?`/`unwrap_err`, while `into_markdown()` extracts the rendered string.
#[cfg(test)]
pub(crate) fn compile_str_md(source: &str) -> Result<String, MdsError> {
    compile_str(source).and_then(CompileResult::into_markdown)
}

#[cfg(test)]
pub(crate) fn compile_str_with_md(
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<String, MdsError> {
    compile_str_with(source, base_dir, runtime_vars).and_then(CompileResult::into_markdown)
}

#[cfg(test)]
pub(crate) fn compile_virtual_md(
    modules: HashMap<String, String>,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<String, MdsError> {
    compile_virtual(modules, entry, runtime_vars).and_then(CompileResult::into_markdown)
}

// ── Test-only filesystem helpers ───────────────────────────────────────────────
//
// Shared by `fs.rs`'s and this file's own unit tests (both compiled into this
// crate's `#[cfg(test)]` build); integration-test binaries under `tests/` link
// against the non-test build and cannot see `pub(crate)` items, so they keep
// their own copy (#147).

/// Creates a symlink for a test, tolerating Windows' unprivileged restriction.
///
/// Unix symlink creation needs no special privilege. On Windows it needs
/// either Developer Mode or `SeCreateSymbolicLinkPrivilege` (an elevated
/// process) — GitHub's `windows-latest` runners have Developer Mode enabled,
/// so a failure there is a genuine regression and must panic. Locally,
/// without that privilege, the OS reports `ERROR_PRIVILEGE_NOT_HELD` (raw
/// error 1314); this helper treats exactly that failure as a skip (never a
/// false pass) when the `CI` env var is unset, printing a one-line reason.
/// Returns `false` when the caller should skip the rest of the test.
#[cfg(test)]
pub(crate) fn make_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let result = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let result = if target.is_dir() {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    };
    #[cfg(not(any(unix, windows)))]
    let result = Err(std::io::Error::from(std::io::ErrorKind::Unsupported));

    match result {
        Ok(()) => true,
        Err(err) => {
            #[cfg(windows)]
            {
                const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
                if err.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD)
                    && std::env::var_os("CI").is_none()
                {
                    eprintln!(
                        "skipping: symlink creation needs Developer Mode or an elevated process on Windows"
                    );
                    return false;
                }
            }
            panic!(
                "failed to create symlink {} -> {}: {err}",
                target.display(),
                link.display()
            );
        }
    }
}

/// Maximum file size accepted for compilation (10 MB).
///
/// This is the single source of truth shared by the file resolver and the
/// stdin reader in the CLI binary.
pub const MAX_FILE_SIZE: u64 = limits::MAX_FILE_SIZE;

/// Maximum directory traversal depth for upward directory walks.
///
/// Shared between `find_project_root` in the resolver and `load_config` in the
/// CLI binary — eliminating the duplicate definition.
pub const MAX_TRAVERSAL_DEPTH: usize = limits::MAX_TRAVERSAL_DEPTH;

/// Maximum number of lint diagnostics collected per file before truncation.
///
/// When the `lint_*` entry points accumulate this many diagnostics for a single
/// file, collection stops and `LintResult::truncated` is set to `true`. Re-run
/// after resolving visible findings to surface the rest.
///
/// Pin guard: L-API-5 / AC-API-10.
pub const MAX_DIAGNOSTICS: usize = limits::MAX_DIAGNOSTICS;

/// Maximum number of aliases a [`VirtualFs`] takes: 65,536.
///
/// An alias is another key an import reaches a module by ([`VirtualFs::with_aliases`]);
/// `@mdscript/mds`'s WASM backend passes one for each spelling that reaches a module by
/// other than its on-disk key. Past it, `with_aliases` refuses the map with
/// [`ModuleAliasError::TooMany`] (`mds::resource_limit`) before it checks any alias,
/// and the WASM `moduleAliases` option is refused as it is read (#414).
pub const MAX_MODULE_ALIASES: usize = limits::MAX_MODULE_ALIASES;

/// Maximum number of local data files one compile reads: 256.
///
/// A binding's virtual module map takes the same number of data files, apart from its
/// modules ([`is_data_path`] tells the two kinds apart).
pub const MAX_DATA_FILES: usize = limits::MAX_DATA_FILES;

/// Maximum total size in bytes of the local data files one compile reads: 32 MiB.
///
/// A binding's virtual module map takes the same total of data file text, apart from
/// the total of its module text.
pub const MAX_DATA_BYTES: usize = limits::MAX_DATA_BYTES_PER_COMPILE;

/// Maximum distinct pages and bundle index files one compile admits, apart from
/// the module and data file caps: 1,024.
pub const MAX_PAGE_FILES: usize = limits::MAX_PAGE_FILES;

/// Maximum total source bytes of distinct pages and bundle index files one compile
/// admits: 32 MiB.
pub const MAX_PAGE_BYTES_PER_COMPILE: usize = limits::MAX_PAGE_BYTES_PER_COMPILE;

/// Maximum entries visited in one collection walk, including skipped entries: 10,000.
pub const MAX_PAGE_WALK_ENTRIES: usize = limits::MAX_PAGE_WALK_ENTRIES;

/// Maximum directory depth below a collection root: 16. The root is at depth zero.
pub const MAX_PAGE_DEPTH: usize = limits::MAX_PAGE_DEPTH;

/// Maximum number of references (`{{…}}`) in the URL, headers and body of one data
/// entry: 256.
///
/// One more fails with `mds::resource_limit` during declaration analysis, before the
/// data graph check.
pub const MAX_DATA_REFS_PER_ENTRY: usize = limits::MAX_DATA_REFS_PER_ENTRY;

/// Maximum distinct requests of one compile, redirect hops included: 64.
///
/// The core counts them on each derive, so a host driver loop that sends what the core
/// asks for ends after at most this many rounds plus one.
pub const MAX_REQUESTS_PER_COMPILE: usize = limits::MAX_REQUESTS_PER_COMPILE;

/// Maximum requests that one CLI run sends, over all of its compiles: 512.
pub const MAX_REQUESTS_PER_RUN: usize = limits::MAX_REQUESTS_PER_RUN;

/// Maximum effect requests ([`Method::is_effect`]) that one session of a host driver
/// records: 64.
///
/// A driver gives an unchanged effect request its recorded answer. Past this many
/// recorded requests, a new effect request fails with `mds::resource_limit` before any
/// send.
pub const MAX_EFFECT_SENDS_PER_SESSION: usize = limits::MAX_EFFECT_SENDS_PER_SESSION;

/// Maximum raw body bytes of the answers that one session of a host driver records:
/// 10 MiB.
pub const MAX_EFFECT_RECORD_BYTES: u64 = limits::MAX_EFFECT_RECORD_BYTES;

/// Maximum body bytes of one response that a fetcher reads: 10 MiB.
pub const MAX_RESPONSE_BYTES: u64 = limits::MAX_RESPONSE_BYTES;

/// Maximum bytes of the status line and the headers of one response: 16 KiB.
pub const MAX_RESPONSE_HEADER_BYTES: usize = limits::MAX_RESPONSE_HEADER_BYTES;

/// Maximum time of one request, from the name lookup to the end of the response read: 10 s.
pub const REQUEST_TIMEOUT: std::time::Duration = limits::REQUEST_TIMEOUT;

/// Maximum time of the network work of one compile, over all of its rounds: 30 s.
pub const COMPILE_DEADLINE: std::time::Duration = limits::COMPILE_DEADLINE;

/// Maximum requests in flight at one time in one compile: 8.
pub const MAX_PARALLEL_SENDS: usize = limits::MAX_PARALLEL_SENDS;

/// Maximum addresses that a fetcher takes from one name lookup: 64.
pub const MAX_RESOLVED_ADDRS: usize = limits::MAX_RESOLVED_ADDRS;

/// Maximum bytes of one request body: 1 MiB.
///
/// The core serializes a body and refuses the byte past this cap with
/// `mds::resource_limit`, before the request exists.
pub const MAX_REQUEST_BODY_BYTES: usize = limits::MAX_REQUEST_BODY_BYTES;

/// Whether `path` names a local data file: it ends with `.json`, `.yaml` or `.yml`,
/// compared byte for byte, so `a.JSON` is not a data path.
///
/// A frontmatter `data:` entry must name a path with one of these extensions.
///
/// # Examples
///
/// ```
/// assert!(mds::is_data_path("config/site.json"));
/// assert!(mds::is_data_path("list.yml"));
/// assert!(!mds::is_data_path("site.JSON"));
/// assert!(!mds::is_data_path("page.mds"));
/// ```
#[must_use]
pub fn is_data_path(path: &str) -> bool {
    [".json", ".yaml", ".yml"]
        .iter()
        .any(|ext| path.ends_with(ext))
}

/// Compile an MDS file, returning a [`CompileResult`].
///
/// The output shape is intrinsic to the template: a template containing any
/// `@message` block produces [`CompiledOutput::Messages`], otherwise
/// [`CompiledOutput::Markdown`]. Use [`CompileResult::into_markdown`] /
/// [`CompileResult::into_messages`] to extract the expected variant.
///
/// Warnings (e.g. empty `@include`) are printed to stderr. Pass `runtime_vars`
/// to override or supply variables that aren't defined in frontmatter.
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
/// let result = mds::compile(Path::new("template.mds"), None)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output should be used"]
pub fn compile(
    path: impl AsRef<Path>,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<CompileResult, MdsError> {
    let result = compile_collecting_warnings(path, runtime_vars)?;
    emit_warnings(&result.warnings);
    Ok(result)
}

/// Compile MDS source code from a string, returning a [`CompileResult`].
///
/// Warnings (e.g. empty `@include`) are printed to stderr.
///
/// # Limits
///
/// The source must not exceed `MAX_FILE_SIZE` (10 MiB), and its YAML frontmatter
/// is bounded to 1 MiB, 200,000 nodes, and 1024 levels of flow-collection
/// nesting. Exceeding any of these fails with an `mds::resource_limit` error
/// before the frontmatter parser materialises or deep-scans the input.
///
/// # Examples
///
/// ```rust
/// let result = mds::compile_str("---\ngreeting: Hi\n---\n{{greeting}} there!\n")?;
/// assert_eq!(result.into_markdown()?, "---\ngreeting: Hi\n---\nHi there!\n");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output should be used"]
pub fn compile_str(source: &str) -> Result<CompileResult, MdsError> {
    compile_str_with(source, None, None)
}

/// Compile MDS source code from a string with options, returning a [`CompileResult`].
///
/// Warnings (e.g. empty `@include`) are printed to stderr. `base_dir` sets the
/// root for resolving `@import` paths; defaults to the current directory.
///
/// # Limits
///
/// The source must not exceed `MAX_FILE_SIZE` (10 MiB), and its YAML frontmatter
/// is bounded to 1 MiB, 200,000 nodes, and 1024 levels of flow-collection
/// nesting. Exceeding any of these fails with an `mds::resource_limit` error
/// before the frontmatter parser materialises or deep-scans the input.
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
/// use std::collections::HashMap;
///
/// let vars = HashMap::from([("lang".to_string(), mds::Value::String("Rust".to_string()))]);
/// let result = mds::compile_str_with(
///     "---\nlang: unknown\n---\nI love {{lang}}!\n",
///     Some(Path::new("templates/")),
///     Some(vars),
/// )?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output should be used"]
pub fn compile_str_with(
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<CompileResult, MdsError> {
    let result = compile_str_collecting_warnings(source, base_dir, runtime_vars)?;
    emit_warnings(&result.warnings);
    Ok(result)
}

/// Check (validate) an MDS file without rendering output.
///
/// Returns `Ok(())` if the file is valid, or an error describing the problem.
/// Warnings (e.g. empty `@include`) are printed to stderr.
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
/// mds::check(Path::new("template.mds"), None)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "errors should be handled"]
pub fn check(
    path: impl AsRef<Path>,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<(), MdsError> {
    let path = path.as_ref();
    let path_str = path_to_str(path)?;
    let vars = runtime_vars.unwrap_or_default();
    let mut cache = ModuleCache::tooling(Box::new(NativeFs::new()));
    let mut warnings = vec![];
    cache.resolve_path_intrinsic(path_str, &vars, &mut warnings)?;
    emit_warnings(&warnings);
    Ok(())
}

/// Check (validate) MDS source from a string without rendering output.
///
/// Warnings (e.g. empty `@include`) are printed to stderr.
///
/// # Limits
///
/// The source must not exceed `MAX_FILE_SIZE` (10 MiB), and its YAML frontmatter
/// is bounded to 1 MiB, 200,000 nodes, and 1024 levels of flow-collection
/// nesting. Exceeding any of these fails with an `mds::resource_limit` error
/// before the frontmatter parser materialises or deep-scans the input.
///
/// # Examples
///
/// ```rust
/// // Valid template — no error
/// mds::check_str("---\nname: Test\n---\nHello {{name}}!\n")?;
///
/// // Invalid template — undefined variable
/// assert!(mds::check_str("Hello {{name}}!\n").is_err());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "errors should be handled"]
pub fn check_str(source: &str) -> Result<(), MdsError> {
    check_str_with(source, None, None)
}

/// Resolve an optional base directory to a `String`, falling back to cwd.
///
/// Fails with an explicit error when the path contains non-UTF-8 bytes rather
/// than silently corrupting the string via `display()`.
///
/// This is one of two UTF-8 boundary enforcement points; the other is
/// [`path_to_str`], which handles the entry-point `path` argument.
///
/// Also called by the formatter's safety gate, before either compile, so a base
/// directory refused here fails `format_str_with` with this error exactly as it
/// fails `check_str_with`.
pub(crate) fn resolve_base_dir(base_dir: Option<&Path>) -> Result<String, MdsError> {
    // Canonicalize to an absolute path so NativeFs::anchor_base_dir() always
    // receives a path whose file_name() is non-None.
    //
    // Path::parent() on a bare filename (e.g. "hello.mds") returns Some(""),
    // and effective_parent normalises that to Some("."). Neither "" nor "."
    // survive NativeFs::anchor_base_dir() because check_symlink() calls
    // file_name() on them, which returns None, causing a FileNotFound error.
    // avoids PF-006.
    //
    // #265: a base directory carrying a forbidden path character is refused here,
    // where the form the caller typed is still known — the typed form first, then
    // the canonical one (a symlink can lead into a hostile-named directory), both
    // named by the typed form so no message shows the absolute resolved path.
    match base_dir {
        // None and the empty-string sentinel both mean "current working directory".
        None => current_dir_base(),
        Some(d) if d.as_os_str().is_empty() => current_dir_base(),
        // Canonicalize resolves "." → absolute cwd, relative → absolute, and
        // strips trailing separators so the last component is a real directory name.
        // UTF-8 boundary check runs first so that invalid bytes produce a clear
        // error rather than a confusing "No such file" from canonicalize.
        Some(d) => {
            let typed = d
                .to_str()
                .ok_or_else(|| MdsError::io("base_dir path is not valid UTF-8"))?;
            fs::reject_forbidden_path_chars("base directory", typed)?;
            let canonical = d.canonicalize().map_err(|e| {
                MdsError::io(format!(
                    "cannot resolve base directory {}: {e}",
                    d.display()
                ))
            })?;
            fs::reject_forbidden_in_path(&canonical, typed)?;
            canonical
                .to_str()
                .ok_or_else(|| MdsError::io("base_dir path is not valid UTF-8"))
                .map(str::to_owned)
        }
    }
}

/// The current working directory as the base directory of a string compile.
///
/// The caller typed no path, so a forbidden character in the working directory
/// (#265) is reported against `"."` rather than the absolute directory.
fn current_dir_base() -> Result<String, MdsError> {
    let cwd = std::env::current_dir()
        .map_err(|e| MdsError::io(format!("cannot determine current directory: {e}")))?;
    fs::reject_forbidden_in_path(&cwd, ".")?;
    cwd.to_str()
        .ok_or_else(|| MdsError::io("current directory path is not valid UTF-8"))
        .map(str::to_owned)
}

/// Check (validate) MDS source from a string with options.
///
/// `base_dir` sets the root for resolving `@import` paths; defaults to the
/// current directory.
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
/// mds::check_str_with("---\nenv: dev\n---\nRunning in {env}.\n", Some(Path::new("templates/")), None)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "errors should be handled"]
pub fn check_str_with(
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<(), MdsError> {
    let vars = runtime_vars.unwrap_or_default();
    let dir = resolve_base_dir(base_dir)?;
    let mut cache = ModuleCache::tooling(Box::new(NativeFs::new()));
    let mut warnings = vec![];
    cache.resolve_source_intrinsic(source, &dir, &vars, &mut warnings)?;
    emit_warnings(&warnings);
    Ok(())
}

/// Convert a `Path` to `&str`, returning an explicit error for non-UTF-8 paths.
///
/// Used at the public API boundary before passing the path string to the resolver,
/// which expects `&str` rather than `&Path`. This is one of two UTF-8 boundary
/// enforcement points; the other is [`resolve_base_dir`], which handles the
/// optional `base_dir` argument.
fn path_to_str(path: &Path) -> Result<&str, MdsError> {
    path.to_str()
        .ok_or_else(|| MdsError::io("path is not valid UTF-8"))
}

/// The user-visible form of one native path: on Windows the conventional form
/// of a verbatim path, where that is lossless.
#[cfg(windows)]
pub(crate) fn user_visible_key(key: &str) -> String {
    verbatim::simplify_verbatim(key).unwrap_or_else(|| key.to_owned())
}

/// The user-visible form of one native path: off Windows the path does not change.
#[cfg(not(windows))]
pub(crate) fn user_visible_key(key: &str) -> String {
    key.to_owned()
}

/// The user-visible form of a filesystem path (#409).
///
/// A path that reached the caller through [`FileSystem`] canonicalization — or
/// through any other `Path::canonicalize()` call, such as a CLI `--out-dir`
/// resolution — may be a Windows verbatim path (`\\?\C:\…`,
/// `\\?\UNC\server\share\…`). This rewrites it to the conventional form wherever
/// [`verbatim::simplify_verbatim`] can do that losslessly, and returns the path
/// unchanged otherwise (non-verbatim already, another verbatim form such as
/// `\\?\Volume{…}`, or not representable conventionally — see that function's
/// doc for the exact rules). Off Windows a canonical path is never verbatim, so
/// this is a no-op there and callers can invoke it unconditionally regardless of
/// host platform.
///
/// This is the single, documented entry point for a caller — a CLI status line,
/// an error message, a binding's own diagnostics — that wants to *display* a
/// path to a user. Compile results use the same spelling for their functional
/// paths. Internal comparisons keep the canonical form, not the simplified one.
#[must_use]
#[cfg(windows)]
pub fn display_native_path(path: &Path) -> std::borrow::Cow<'_, Path> {
    match path.to_str().and_then(verbatim::simplify_verbatim) {
        Some(simplified) => std::borrow::Cow::Owned(std::path::PathBuf::from(simplified)),
        None => std::borrow::Cow::Borrowed(path),
    }
}

/// See the `#[cfg(windows)]` variant above: off Windows a canonical path is
/// never verbatim, so this returns `path` unchanged.
#[must_use]
#[cfg(not(windows))]
pub fn display_native_path(path: &Path) -> std::borrow::Cow<'_, Path> {
    std::borrow::Cow::Borrowed(path)
}

/// Print warnings to stderr. Each warning is printed on its own line.
///
/// Sanitizes each warning before printing (issue #176 / CWE-150): warning strings
/// may embed a hostile filename, so control/bidi/separator characters are escaped to
/// `\uXXXX` literals. HUMAN mode — this is terminal output, so `\n` stays raw
/// (the wire counterpart is `CompileResult::to_canonical_json`, which escapes it).
///
/// A failed write (a pipe whose reader has exited, for example) stops the print
/// and is dropped: the warnings are still in the result, and a print failure must
/// not fail or panic a good compile (#435).
fn emit_warnings(warnings: &[String]) {
    use std::io::Write;

    let mut stderr = std::io::stderr().lock();
    for w in warnings {
        if writeln!(stderr, "{}", crate::lint::sanitize_control_chars(w)).is_err() {
            return;
        }
    }
}

/// Compile an MDS file and return a [`CompileResult`] (output, warnings, dependencies).
///
/// Unlike [`compile`], this function does not print warnings to stderr. The caller
/// is responsible for deciding whether to display them (e.g. based on a quiet flag).
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
/// let result = mds::compile_collecting_warnings(Path::new("template.mds"), None)?;
/// for w in &result.warnings { eprintln!("warning: {w}"); }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output, warnings, and dependencies should be used"]
pub fn compile_collecting_warnings(
    path: impl AsRef<Path>,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<CompileResult, MdsError> {
    let path = path.as_ref();
    let path_str = path_to_str(path)?;
    let vars = runtime_vars.unwrap_or_default();
    let mut cache = ModuleCache::compiling(Box::new(NativeFs::new()));
    let mut warnings = vec![];
    let output = cache.resolve_path_intrinsic(path_str, &vars, &mut warnings)?;
    // The intrinsic resolver does NOT insert the entry module into the cache (only
    // imported sub-modules are inserted), so `dependencies()` normally already
    // excludes the entry. Filter the canonical entry key anyway to also drop it in
    // the edge case where a transitive import re-imports the entry. check_symlink
    // mirrors the NativeFs::resolve_entry the resolver already performed — no extra I/O.
    let canonical_entry = NativeFs::check_symlink(path)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path_str.to_owned());
    Ok(CompileResult::from_cache(
        &mut cache,
        output,
        warnings,
        None,
        Some(&canonical_entry),
        user_visible_key,
    ))
}

/// Compile MDS source from a string and return a [`CompileResult`].
///
/// Unlike [`compile_str_with`], this function does not print warnings to stderr. The caller
/// is responsible for deciding whether to display them (e.g. based on a quiet flag).
#[must_use = "the compiled output, warnings, and dependencies should be used"]
pub fn compile_str_collecting_warnings(
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<CompileResult, MdsError> {
    let dir = resolve_base_dir(base_dir)?;
    compile_source_in_dir(source, &dir, runtime_vars)
}

/// Compile against a base directory that `resolve_base_dir` resolved.
fn compile_source_in_dir(
    source: &str,
    dir: &str,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<CompileResult, MdsError> {
    let vars = runtime_vars.unwrap_or_default();
    let mut cache = ModuleCache::compiling(Box::new(NativeFs::new()));
    let mut warnings = vec![];
    let output = cache.resolve_source_intrinsic(source, dir, &vars, &mut warnings)?;
    // resolve_source_intrinsic does not insert the inline source into the modules cache,
    // so cache.dependencies() contains only imported files — no entry-key filtering needed.
    Ok(CompileResult::from_cache(
        &mut cache,
        output,
        warnings,
        None,
        None,
        user_visible_key,
    ))
}

/// The formatter and lint fix can compare only output that tooling can evaluate.
fn tooling_output_in_dir(
    source: &str,
    dir: &str,
    vars: &HashMap<String, Value>,
) -> Result<Option<CompiledOutput>, MdsError> {
    let mut cache = ModuleCache::tooling(Box::new(NativeFs::new()));
    let output = cache.resolve_source_intrinsic(source, dir, vars, &mut Vec::new())?;
    Ok((!cache.has_pending_data()).then_some(output))
}

/// Verify the output of a lint edit without access to data files.
/// Returns `None` when data entries have no replay values.
#[doc(hidden)]
#[must_use = "lint fix must handle pending output and errors"]
pub fn lint_fix_output(
    source: &str,
    base_dir: &Path,
    vars: Option<&HashMap<String, Value>>,
) -> Result<Option<CompiledOutput>, MdsError> {
    let dir = resolve_base_dir(Some(base_dir))?;
    if let Some(vars) = vars {
        tooling_output_in_dir(source, &dir, vars)
    } else {
        tooling_output_in_dir(source, &dir, &HashMap::new())
    }
}

/// Check (validate) an MDS file and return any collected warnings without rendering output.
///
/// Unlike [`check`], this function does not print warnings to stderr. The caller
/// is responsible for deciding whether to display them (e.g. based on a quiet flag).
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
/// let ((), warnings) = mds::check_collecting_warnings(Path::new("template.mds"), None)?;
/// for w in &warnings { eprintln!("warning: {w}"); }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "warnings should be used"]
pub fn check_collecting_warnings(
    path: impl AsRef<Path>,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<((), Vec<String>), MdsError> {
    check_native_fs(NativeFs::new(), path, runtime_vars).map(|warnings| ((), warnings))
}

/// Options for the warning-collecting check APIs.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default)]
pub struct CheckOptions {
    /// Inspect collections for page errors and warnings. Do not bind their values.
    pub pages: bool,
}

impl CheckOptions {
    /// Create options for the default check, which does not open collections.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Enable or disable inspection of page collections.
    #[must_use]
    pub fn with_pages(mut self, pages: bool) -> Self {
        self.pages = pages;
        self
    }
}

/// Like [`check_collecting_warnings`], with optional inspection of page collections.
///
/// # Errors
/// Returns check errors, and with `pages` enabled, collection walk and page errors.
#[must_use = "warnings should be used"]
pub fn check_collecting_warnings_opts(
    path: impl AsRef<Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    options: CheckOptions,
) -> Result<((), Vec<String>), MdsError> {
    check_native_fs_opts(NativeFs::new(), path, runtime_vars, options)
        .map(|warnings| ((), warnings))
}

/// Check a native entry with a caller-built filesystem and return its warnings.
/// Use [`NativeFs::with_entry_pin`] to require a known entry key or parent directory.
///
/// # Errors
/// Returns the same read, resolve, and template errors as [`check_collecting_warnings`].
#[must_use = "warnings should be used"]
pub fn check_native_fs(
    fs: NativeFs,
    entry: impl AsRef<Path>,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<Vec<String>, MdsError> {
    check_native_fs_opts(fs, entry, runtime_vars, CheckOptions::default())
}

/// Like [`check_native_fs`], with optional inspection of page collections.
///
/// # Errors
/// Returns check errors, and with `pages` enabled, collection walk and page errors.
#[must_use = "warnings should be used"]
pub fn check_native_fs_opts(
    fs: NativeFs,
    entry: impl AsRef<Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    options: CheckOptions,
) -> Result<Vec<String>, MdsError> {
    let path_str = path_to_str(entry.as_ref())?;
    let vars = runtime_vars.unwrap_or_default();
    let mut cache = ModuleCache::checking(Box::new(fs), options);
    let mut warnings = vec![];
    // Dispatch on output shape so a messages template's mixed-content check runs
    // during validation; the CompiledOutput itself is discarded.
    cache.resolve_path_intrinsic(path_str, &vars, &mut warnings)?;
    Ok(cache.take_check_warnings(warnings))
}

/// Check (validate) MDS source from a string and return any collected warnings without rendering output.
///
/// Unlike [`check_str_with`], this function does not print warnings to stderr. The caller
/// is responsible for deciding whether to display them (e.g. based on a quiet flag).
///
/// # Examples
///
/// ```rust
/// let ((), warnings) = mds::check_str_collecting_warnings(
///     "---\nname: Test\n---\nHello {name}!\n",
///     None,
///     None,
/// )?;
/// assert!(warnings.is_empty());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "warnings should be used"]
pub fn check_str_collecting_warnings(
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<((), Vec<String>), MdsError> {
    check_str_collecting_warnings_opts(source, base_dir, runtime_vars, CheckOptions::default())
}

/// Like [`check_str_collecting_warnings`], with optional inspection of page collections.
///
/// # Errors
/// Returns check errors, and with `pages` enabled, collection walk and page errors.
#[must_use = "warnings should be used"]
pub fn check_str_collecting_warnings_opts(
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    options: CheckOptions,
) -> Result<((), Vec<String>), MdsError> {
    let vars = runtime_vars.unwrap_or_default();
    let dir = resolve_base_dir(base_dir)?;
    let mut cache = ModuleCache::checking(Box::new(NativeFs::new()), options);
    let mut warnings = vec![];
    cache.resolve_source_intrinsic(source, &dir, &vars, &mut warnings)?;
    Ok(((), cache.take_check_warnings(warnings)))
}

#[derive(Clone, Copy)]
pub(crate) struct ReservedOutputKey {
    pub(crate) name: &'static str,
    // None reserves any value. Some reserves only the given YAML string.
    only_value: Option<&'static str>,
    form_message: &'static str,
}

/// Keys to remove from standalone output. Order sets form-message priority.
///
/// SYNC POINT: also audit `RESERVED_MERGE_KEYS` in `resolver/frontmatter.rs`,
/// `build_scope_from_frontmatter` in `resolver/module_scope.rs`, `RESERVED` in `lint/facts.rs`,
/// `is_scope_key` in `data/resolve.rs` and `RESERVED_NAMES` in `data/decl.rs`.
/// The stripper and its proof share this table. The merge also reserves `extends`.
pub(crate) const RESERVED_OUTPUT_KEYS: &[ReservedOutputKey] = &[
    ReservedOutputKey {
        name: "type",
        only_value: Some("mds"),
        form_message: "write `type:` at the start of a line",
    },
    ReservedOutputKey {
        name: "imports",
        only_value: None,
        form_message: "write `imports:` at the start of a line",
    },
    ReservedOutputKey {
        name: lexer::INDENTED_DIRECTIVES,
        only_value: None,
        form_message: "write `indented-directives:` at the start of a line",
    },
    ReservedOutputKey {
        name: "data",
        only_value: None,
        form_message: "write `data:` at the start of a line",
    },
];
const RESERVED_KEY_FORM: &str = "write reserved frontmatter keys at the start of a line";
const YAML_ONLY_BREAKS: [char; 3] = ['\u{85}', '\u{2028}', '\u{2029}'];
const STRIP_BREAKS: [char; 4] = [
    '\n',
    YAML_ONLY_BREAKS[0],
    YAML_ONLY_BREAKS[1],
    YAML_ONLY_BREAKS[2],
];
const YAML_LINE_BREAKS: [char; 5] = [
    '\r',
    '\n',
    YAML_ONLY_BREAKS[0],
    YAML_ONLY_BREAKS[1],
    YAML_ONLY_BREAKS[2],
];

impl ReservedOutputKey {
    fn reserves(self, value: &serde_yaml_ng::Value) -> bool {
        self.only_value.is_none_or(
            |expected| matches!(value, serde_yaml_ng::Value::String(text) if text == expected),
        )
    }

    fn reserves_in(self, map: &serde_yaml_ng::Mapping) -> bool {
        map.get(self.name).is_some_and(|value| self.reserves(value))
    }

    fn matches_line(self, line: &str) -> bool {
        let Some(value) = line
            .strip_prefix(self.name)
            .and_then(|tail| tail.strip_prefix(':'))
        else {
            return false;
        };
        if !matches!(
            value.as_bytes().first(),
            None | Some(b' ' | b'\t' | b'\r' | b'\n')
        ) {
            return false;
        }
        let Some(expected) = self.only_value else {
            return true;
        };
        let comment = value
            .as_bytes()
            .windows(2)
            .position(|pair| matches!(pair, [b' ' | b'\t', b'#']));
        let value = value[..comment.unwrap_or(value.len())].trim();
        value == expected
            || ['\'', '"'].into_iter().any(|quote| {
                value
                    .strip_prefix(quote)
                    .and_then(|tail| tail.strip_suffix(quote))
                    == Some(expected)
            })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReservedLine {
    Keep,
    Drop,
    BlockComment,
}

/// Classify each slice without changing its bytes, including its line end.
fn reserved_lines<'a>(
    raw: &'a str,
    keys: &'a [ReservedOutputKey],
) -> impl Iterator<Item = (&'a str, ReservedLine)> + Clone {
    raw.split_inclusive(STRIP_BREAKS)
        .scan(false, move |in_block, line| {
            let content = line.trim_end_matches(STRIP_BREAKS);
            let kind = if keys.iter().any(|key| key.matches_line(content)) {
                *in_block = true;
                ReservedLine::Drop
            } else if *in_block && content.starts_with('#') {
                ReservedLine::BlockComment
            } else if content.is_empty() || content.starts_with([' ', '\t', '\r']) {
                if *in_block {
                    ReservedLine::Drop
                } else {
                    ReservedLine::Keep
                }
            } else {
                *in_block = false;
                ReservedLine::Keep
            };
            Some((line, kind))
        })
}

fn strip_reserved_keys<'a>(
    raw: &'a str,
    keys: &'a [ReservedOutputKey],
) -> impl Iterator<Item = &'a str> + Clone {
    kept_reserved_lines(reserved_lines(raw, keys))
}

fn kept_reserved_lines<'a>(
    lines: impl Iterator<Item = (&'a str, ReservedLine)> + Clone,
) -> impl Iterator<Item = &'a str> + Clone {
    lines.filter_map(|(line, kind)| (kind != ReservedLine::Drop).then_some(line))
}

/// Detect a flow mapping after leading comments and YAML node properties.
/// The YAML parse already validated the tokens and the frontmatter byte limit.
fn starts_with_flow_mapping(raw: &str) -> bool {
    for line in raw.split(YAML_LINE_BREAKS) {
        let line = line.trim_start_matches('\u{feff}');
        if line.starts_with('%') {
            continue;
        }
        let line = line
            .strip_prefix("---")
            .filter(|rest| rest.is_empty() || rest.starts_with([' ', '\t']))
            .unwrap_or(line);
        let mut node = line.trim_start_matches([' ', '\t']);
        // A node can have one tag and one anchor, in either order.
        for _ in 0..2 {
            if !node.starts_with(['!', '&']) {
                break;
            }
            node = node
                .split_once([' ', '\t'])
                .map_or("", |(_, rest)| rest.trim_start_matches([' ', '\t']));
        }
        if !node.is_empty() && !node.starts_with('#') {
            return node
                .strip_prefix('{')
                .is_some_and(|rest| !flow_mapping_is_block_key(rest));
        }
    }
    false
}

/// An implicit block key must end on its first YAML line. Find the outer
/// closing brace on that line, not braces in nested mappings or quoted text.
fn flow_mapping_is_block_key(line: &str) -> bool {
    #[derive(Clone, Copy)]
    enum Token {
        Start,
        Plain,
        Tag,
        Anchor,
        Delimited(u8),
    }

    let mut bytes = line.bytes().enumerate().peekable();
    let mut depth = 1usize; // The caller consumed the opening brace.
    let mut token = Token::Start;
    for _ in 0..line.len() {
        let Some((offset, byte)) = bytes.next() else {
            break;
        };
        if let Token::Delimited(end) = token {
            if byte == end {
                token = Token::Start;
            } else if end == b'"' && byte == b'\\' {
                bytes.next();
            }
            continue;
        }
        let next = bytes.peek().map(|&(_, byte)| byte);
        token = match (byte, token) {
            (b'{', _) => {
                depth += 1;
                Token::Start
            }
            (b'}', _) => {
                depth -= 1;
                if depth == 0 {
                    return line[offset + 1..]
                        .trim_start_matches([' ', '\t'])
                        .starts_with(':');
                }
                Token::Start
            }
            (b'[' | b']' | b',', _)
            | (b' ' | b'\t', Token::Tag | Token::Anchor)
            | (b':' | b'?', Token::Start | Token::Anchor) => Token::Start,
            (b' ' | b'\t', _) => token,
            (b':', Token::Plain) if matches!(next, None | Some(b' ' | b'\t')) => Token::Start,
            (b'#', Token::Start) => return false,
            (b'#', Token::Plain) if line[..offset].ends_with([' ', '\t']) => return false,
            (b'!', Token::Start) if next == Some(b'<') => Token::Delimited(b'>'),
            (b'!', Token::Start) => Token::Tag,
            (b'&' | b'*', Token::Start) => Token::Anchor,
            (b'\'' | b'"', Token::Start) => Token::Delimited(byte),
            (_, Token::Tag | Token::Anchor) => token,
            _ => Token::Plain,
        };
    }
    false
}

/// Verify block style and that the strip removes only the reserved keys.
#[must_use = "the caller must propagate a reserved-key proof error"]
pub(crate) fn prove_reserved_strip(
    raw: &str,
    original: Option<&serde_yaml_ng::Mapping>,
    mem: &mut MemBudget,
) -> Result<(), MdsError> {
    if let Some(merge) = original.and_then(|map| map.get("<<")) {
        // The parser resolves aliases and bounds the sequence by its node limit.
        // Check only the immediate mappings, not nested `<<` entries.
        if let Some(key) = RESERVED_OUTPUT_KEYS.iter().find(|key| {
            let holds_key = |map: &serde_yaml_ng::Mapping| key.reserves_in(map);
            merge.as_mapping().is_some_and(holds_key)
                || merge.as_sequence().is_some_and(|items| {
                    items
                        .iter()
                        .filter_map(serde_yaml_ng::Value::as_mapping)
                        .any(holds_key)
                })
        }) {
            return Err(MdsError::yaml_error(key.form_message));
        }
    }
    let lines = reserved_lines(raw, RESERVED_OUTPUT_KEYS);
    // The slices do not overlap, so each total is at most raw.len().
    let (kept_len, comment_len) = lines
        .clone()
        .fold((0, 0), |(kept, comments), (line, kind)| match kind {
            ReservedLine::Keep => (kept + line.len(), comments),
            ReservedLine::Drop => (kept, comments),
            ReservedLine::BlockComment => (kept + line.len(), comments + line.len()),
        });
    let first_reserved = RESERVED_OUTPUT_KEYS
        .iter()
        .find(|key| original.is_some_and(|map| key.reserves_in(map)));
    if kept_len == raw.len() && first_reserved.is_none() {
        return Ok(());
    }

    let form_error =
        || MdsError::yaml_error(first_reserved.map_or(RESERVED_KEY_FORM, |key| key.form_message));
    if starts_with_flow_mapping(raw) {
        return Err(form_error());
    }
    let mark = mem.mark();
    let result = (|| {
        let stripped = if kept_len == raw.len() {
            Cow::Borrowed(raw)
        } else {
            mem.charge(Part::Temp, Some(kept_len))?;
            let mut text = String::with_capacity(kept_len);
            text.extend(kept_reserved_lines(lines.clone()));
            Cow::Owned(text)
        };
        let proof = parse_strip_proof_yaml(&stripped, mem, form_error)?;

        let Some(original) = original else {
            return Err(form_error());
        };
        let proof = match proof {
            serde_yaml_ng::Value::Mapping(map) => map,
            // A document with only white space and comments has no YAML value.
            serde_yaml_ng::Value::Null
                if stripped.split(YAML_LINE_BREAKS).all(|line| {
                    let line = line.trim_start_matches([' ', '\t']);
                    line.is_empty() || line.starts_with('#')
                }) =>
            {
                serde_yaml_ng::Mapping::new()
            }
            _ => return Err(form_error()),
        };

        let mut expected_len = original.len();
        for key in RESERVED_OUTPUT_KEYS {
            let before = original.get(key.name);
            let expected = before.filter(|value| !key.reserves(value));
            if proof.get(key.name) != expected {
                return Err(MdsError::yaml_error(key.form_message));
            }
            expected_len -= usize::from(before.is_some() && expected.is_none());
        }
        if proof.len() != expected_len
            || proof
                .iter()
                .any(|(key, value)| original.get(key) != Some(value))
        {
            return Err(MdsError::yaml_error(RESERVED_KEY_FORM));
        }

        if comment_len != 0 {
            // A kept `#` line could be scalar text in the original YAML.
            let masked_len = raw.len() - comment_len;
            mem.charge(Part::Temp, Some(masked_len))?;
            let mut masked = String::with_capacity(masked_len);
            masked.extend(
                lines.filter_map(|(line, kind)| {
                    (kind != ReservedLine::BlockComment).then_some(line)
                }),
            );
            if parse_strip_proof_yaml(&masked, mem, form_error)?.as_mapping() != Some(original) {
                return Err(form_error());
            }
        }
        Ok(())
    })();
    mem.release_to(mark);
    result
}

fn parse_strip_proof_yaml(
    text: &str,
    mem: &mut MemBudget,
    form_error: impl FnOnce() -> MdsError,
) -> Result<serde_yaml_ng::Value, MdsError> {
    let (yaml, spent) =
        parse_frontmatter_yaml_with(text, Allowance::in_compile(mem)).map_err(|err| match err {
            MdsError::YamlError { .. } => form_error(),
            other => other,
        })?;
    mem.charge(Part::Temp, Some(spent))?;
    Ok(yaml)
}

/// Identify the fixed YAML form messages, not other YAML errors.
#[must_use]
pub(crate) fn is_frontmatter_form_message(message: &str) -> bool {
    message == lexer::FILE_KEY_FORM
        || message == RESERVED_KEY_FORM
        || RESERVED_OUTPUT_KEYS
            .iter()
            .any(|key| message == key.form_message)
}

#[derive(Clone, Copy)]
pub(crate) enum MarkdownFrontmatter<'a> {
    Standalone(&'a str),
    Merged(&'a str),
}

impl<'a> MarkdownFrontmatter<'a> {
    pub(crate) fn text(self) -> &'a str {
        match self {
            Self::Standalone(text) | Self::Merged(text) => text,
        }
    }
}

/// Return fenced frontmatter if it contains non-whitespace content.
///
/// For standalone output, use the same stripper and raw text as [`prove_reserved_strip`].
/// For `@extends` output, use the checked serializer text directly.
pub(crate) fn frontmatter_prefix(frontmatter: MarkdownFrontmatter<'_>) -> Option<String> {
    const FENCE: &str = "---\n";
    let mut prefix = String::with_capacity(frontmatter.text().len() + 2 * FENCE.len() + 1);
    prefix.push_str(FENCE);
    match frontmatter {
        MarkdownFrontmatter::Standalone(raw) => {
            prefix.extend(strip_reserved_keys(raw, RESERVED_OUTPUT_KEYS));
        }
        MarkdownFrontmatter::Merged(text) => prefix.push_str(text),
    }
    if prefix[FENCE.len()..].trim().is_empty() {
        return None;
    }
    if !prefix.ends_with('\n') {
        prefix.push('\n');
    }
    prefix.push_str(FENCE);
    Some(prefix)
}

/// Normalize borrowed output for formatter comparisons.
pub(crate) fn clean_output(s: &str) -> String {
    clean_output_owned(s.to_owned(), 0)
}

/// Normalise output whitespace using the "interior-verbatim with trailing-edge
/// normalisation" contract (#150/#151):
///
/// - Strip every `\r` character (Windows line endings — `\r\n` becomes `\n`).
/// - Trim all trailing whitespace from the very end of the string.
/// - If the result is non-empty, ensure exactly one final `\n`.
/// - Whitespace-only / empty input returns `""`.
///
/// Interior blank-line runs, leading blank lines, and mid-document whitespace-only
/// lines all pass through **verbatim** — only the trailing edge is normalised.
/// For a nonempty body, reserve `extra` bytes for the frontmatter prefix.
///
/// **Formatter dependency**: `mds fmt` (`formatter.rs`) mirrors these exact semantics.
/// `@message` and `@define` body content bypasses this function entirely (evaluated
/// via `.trim()` only — see `collect_single_message` and `invoke_function` in
/// `evaluator.rs`); the formatter marks those as raw-content regions. See
/// `raw_content_spans` in `formatter.rs` for the authoritative region boundary.
pub(crate) fn clean_output_owned(mut s: String, extra: usize) -> String {
    if s.as_bytes().contains(&b'\r') {
        s.retain(|c| c != '\r');
    }
    s.truncate(s.trim_end().len());
    if s.is_empty() {
        return String::new();
    }
    let additional = 1 + extra;
    let final_len = s.len() + additional;
    if s.capacity() / 2 > final_len {
        // Do not keep a large discarded suffix in a small compiled result.
        s.shrink_to(final_len);
    } else {
        s.reserve_exact(additional);
    }
    s.push('\n');
    s
}

/// Compile a module from an in-memory virtual filesystem.
///
/// `modules` is a map of key → source content. `entry` is the key of the
/// module to compile (e.g. `"main.mds"`).
///
/// This is the virtual-filesystem counterpart of [`compile`], suitable for
/// WASM environments and testing where OS filesystem access is unavailable.
///
/// # Examples
///
/// ```rust
/// use std::collections::HashMap;
///
/// let mut modules = HashMap::new();
/// modules.insert("main.mds".to_string(), "---\nname: World\n---\nHello {{name}}!\n".to_string());
///
/// let result = mds::compile_virtual(modules, "main.mds", None)?;
/// assert_eq!(result.into_markdown()?, "---\nname: World\n---\nHello World!\n");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output should be used"]
pub fn compile_virtual(
    modules: HashMap<String, String>,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<CompileResult, MdsError> {
    let result = compile_virtual_collecting_warnings(modules, entry, runtime_vars)?;
    emit_warnings(&result.warnings);
    Ok(result)
}

/// Compile a module from an in-memory virtual filesystem and return the output
/// along with any collected warnings.
///
/// Unlike [`compile_virtual`], this function does not print warnings to stderr.
/// The caller is responsible for deciding whether to display them (e.g. based
/// on a quiet flag).
///
/// This is the virtual-filesystem counterpart of [`compile_collecting_warnings`].
///
/// # Examples
///
/// ```rust
/// use std::collections::HashMap;
///
/// let mut modules = HashMap::new();
/// modules.insert("main.mds".to_string(), "---\nname: World\n---\nHello {{name}}!\n".to_string());
///
/// let result = mds::compile_virtual_collecting_warnings(modules, "main.mds", None)?;
/// assert_eq!(result.into_markdown()?, "---\nname: World\n---\nHello World!\n");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output, warnings, and dependencies should be used"]
pub fn compile_virtual_collecting_warnings(
    modules: HashMap<String, String>,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<CompileResult, MdsError> {
    let vars = runtime_vars.unwrap_or_default();
    let mut cache = ModuleCache::compiling(Box::new(VirtualFs::new(modules)));
    let mut warnings = vec![];
    let output = cache.resolve_virtual_intrinsic(entry, &vars, &mut warnings)?;
    Ok(CompileResult::from_cache(
        &mut cache,
        output,
        warnings,
        None,
        Some(entry),
        str::to_owned,
    ))
}

/// Compile an MDS file and return a [`CompileResult`] with dependency tracking.
///
/// Like [`compile_collecting_warnings`] (and now identical to it): the result
/// includes the list of imported modules (direct and transitive) in depth-first
/// resolution order, with the entry file excluded from `dependencies`.
///
/// Warnings are not printed to stderr; they are returned in `CompileResult::warnings`.
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
///
/// let result = mds::compile_with_deps(Path::new("template.mds"), None)?;
/// for dep in &result.dependencies { println!("dep: {dep}"); }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output, warnings, and dependencies should be used"]
pub fn compile_with_deps(
    path: impl AsRef<Path>,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<CompileResult, MdsError> {
    compile_collecting_warnings(path, runtime_vars)
}

/// Compile MDS source code from a string and return a [`CompileResult`] with
/// dependency tracking.
///
/// Like [`compile_str_collecting_warnings`] (and now identical to it). Because the
/// source is not a file, there is no entry key to exclude — all resolved imports
/// appear in `dependencies`.
///
/// Warnings are not printed to stderr; they are returned in `CompileResult::warnings`.
///
/// # Examples
///
/// ```rust
/// let result = mds::compile_str_with_deps(
///     "---\ngreeting: Hi\n---\n{{greeting}} there!\n",
///     None,
///     None,
/// )?;
/// assert_eq!(result.into_markdown()?, "---\ngreeting: Hi\n---\nHi there!\n");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output, warnings, and dependencies should be used"]
pub fn compile_str_with_deps(
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<CompileResult, MdsError> {
    compile_str_collecting_warnings(source, base_dir, runtime_vars)
}

/// Compile a module from an in-memory virtual filesystem and return a
/// [`CompileResult`] with dependency tracking.
///
/// Like [`compile_virtual_collecting_warnings`] (and now identical to it): the
/// result includes the list of imported modules in depth-first resolution order,
/// with the entry module excluded from `dependencies`.
///
/// Warnings are not printed to stderr; they are returned in `CompileResult::warnings`.
///
/// # Examples
///
/// ```rust
/// use std::collections::HashMap;
///
/// let mut modules = HashMap::new();
/// modules.insert("main.mds".to_string(), "---\nname: World\n---\nHello {{name}}!\n".to_string());
///
/// let result = mds::compile_virtual_with_deps(modules, "main.mds", None)?;
/// assert_eq!(result.into_markdown()?, "---\nname: World\n---\nHello World!\n");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output, warnings, and dependencies should be used"]
pub fn compile_virtual_with_deps(
    modules: HashMap<String, String>,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<CompileResult, MdsError> {
    compile_virtual_collecting_warnings(modules, entry, runtime_vars)
}

// ── Opts-bearing binding seam functions ──────────────────────────────────────
//
// These are the primary entry points for CP5/CP6 (CLI, NAPI, WASM) when source
// maps are requested.  They accept a [`CompileOptions`] and return a
// [`CompileResult`] whose `source_map` field is populated when
// `opts.source_map` is `true`.

/// Compile an MDS file with optional source-map generation.
///
/// Like [`compile_with_deps`] but accepts [`CompileOptions`] for fine-grained
/// control.  When `opts.source_map` is `true`, `result.source_map` contains a
/// Source Map v3 document (AC-API-02: absent, not null, when `source_map: false`).
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
/// let result = mds::compile_with_deps_opts(Path::new("t.mds"), None, mds::CompileOptions::default().with_source_map(true))?;
/// if let Some(sm) = result.source_map { println!("{}", sm.to_json()); }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output, warnings, and dependencies should be used"]
pub fn compile_with_deps_opts(
    path: impl AsRef<Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
) -> Result<CompileResult, MdsError> {
    compile_native_fs(NativeFs::new(), path, runtime_vars, opts)
}

/// Compile a native entry with a caller-built filesystem.
/// Use [`NativeFs::with_entry_pin`] to require a known entry key or parent directory.
///
/// # Errors
/// Returns the same read, resolve, and template errors as [`compile_with_deps_opts`].
#[must_use = "the compiled output, warnings, and dependencies should be used"]
pub fn compile_native_fs(
    fs: NativeFs,
    entry: impl AsRef<Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
) -> Result<CompileResult, MdsError> {
    let mut cache = ModuleCache::compiling(Box::new(fs));
    compile_native_in(&mut cache, entry.as_ref(), runtime_vars, opts)
}

/// Record the paths of a native entry's static import graph without a compile.
///
/// The walk reads the entry, modules, imported pages and bundle indexes. It
/// lists winning page collections without reading their candidate bodies. It
/// does not evaluate the template, read data files or make network requests. Use a fresh
/// filesystem with the same entry pin that the compile will use.
///
/// An optional `overlay` maps canonical keys of existing files to held module
/// text. The walk still resolves those keys but uses the held text instead of
/// reading their bytes from disk. The text must pass the usual size and marker
/// checks for its use. Overlay text does not appear in the filesystem's read log.
///
/// The second return value reports any lookup, read, graph or limit error.
/// On error the set can be incomplete. Use only a successful walk to approve
/// later reads. On wasm32 this function returns `mds::io` and does not walk.
///
/// # Panics
/// A panic from a caller's read-log digest function propagates to the caller.
/// If the caller catches an unwind, it must treat the read set as unavailable.
#[must_use = "check the walk result before using the read set"]
pub fn page_read_set_native_fs(
    fs: NativeFs,
    path: impl AsRef<Path>,
    runtime_vars: Option<&HashMap<String, Value>>,
    overlay: Option<&HashMap<String, String>>,
) -> (PageReadSet, Result<(), MdsError>) {
    page_read_set_with_memo(fs, path.as_ref(), runtime_vars, overlay, None)
}

/// Run [`page_read_set_native_fs`] with a caller-owned memo for this run.
///
/// Use the same memo for sources in one run. Discard the memo after a refused
/// preflight and before another run. A walk with an overlay or read admission
/// does not use the memo. On wasm32 this function returns `mds::io` and does not walk.
///
/// # Panics
/// A panic from the read log's digest function propagates to the caller.
#[must_use = "check the walk result before using the read set"]
pub fn page_read_set_native_fs_with_memo(
    fs: NativeFs,
    path: impl AsRef<Path>,
    runtime_vars: Option<&HashMap<String, Value>>,
    overlay: Option<&HashMap<String, String>>,
    memo: &mut PageWalkMemo,
) -> (PageReadSet, Result<(), MdsError>) {
    let memo = (overlay.is_none() && !fs.has_read_admission()).then_some(memo);
    page_read_set_with_memo(fs, path.as_ref(), runtime_vars, overlay, memo)
}

#[cfg(target_arch = "wasm32")]
fn page_read_set_with_memo(
    _fs: NativeFs,
    _path: &Path,
    _runtime_vars: Option<&HashMap<String, Value>>,
    _overlay: Option<&HashMap<String, String>>,
    _memo: Option<&mut PageWalkMemo>,
) -> (PageReadSet, Result<(), MdsError>) {
    (
        PageReadSet::new(),
        Err(MdsError::io(
            "native read-set preflight is not supported on wasm32",
        )),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn page_read_set_with_memo(
    fs: NativeFs,
    path: &Path,
    runtime_vars: Option<&HashMap<String, Value>>,
    overlay: Option<&HashMap<String, String>>,
    memo: Option<&mut PageWalkMemo>,
) -> (PageReadSet, Result<(), MdsError>) {
    let mut set = PageReadSet::new();
    let result = path_to_str(path).and_then(|path| {
        let mut cache = ModuleCache::tooling(Box::new(fs));
        cache.walk_page_read_set(
            path,
            runtime_vars.unwrap_or(&HashMap::new()),
            overlay,
            &mut set,
            memo,
        )
    });
    let result = set.finish_walk(result);
    (set, result)
}

/// One step compile of a native entry: a fresh compile with a fresh budget that derives
/// every request of its URL entries again, runs every check again and binds the
/// responses of `state`. See [`compile_step_virtual_fs`] for the host loop.
///
/// # Errors
/// Returns the errors of [`compile_native_fs`], a refused request
/// (`mds::network_denied`), a failed or refused response (`mds::network`,
/// `mds::network_denied`, `mds::data`), and a state that holds a response that this
/// compile did not request (`mds::invalid_options`).
#[must_use = "a step either completes the compile or needs requests"]
pub fn compile_step_native_fs(
    fs: NativeFs,
    entry: impl AsRef<Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
    ctx: &FetchContext,
    state: &FetchState,
) -> Result<Step, MdsError> {
    let mut cache = ModuleCache::stepping(Box::new(fs), ctx.start(state));
    let result = compile_native_in(&mut cache, entry.as_ref(), runtime_vars, opts)?;
    finish_step(&mut cache, result)
}

/// The step result of a compile in `cache` that gave `result`.
fn finish_step(cache: &mut ModuleCache, result: CompileResult) -> Result<Step, MdsError> {
    let pending = cache.has_pending_data();
    let step = cache.take_step().ok_or_else(MdsError::internal)?;
    Ok(match step.finish(pending)? {
        data::step::Outcome::Need(requests) => Step::Need(requests),
        data::step::Outcome::Done(remote_inputs) => Step::Done(Box::new(CompileResult {
            remote_inputs,
            ..result
        })),
    })
}

fn compile_native_in(
    cache: &mut ModuleCache,
    path: &Path,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
) -> Result<CompileResult, MdsError> {
    let path_str = path_to_str(path)?;
    let vars = runtime_vars.unwrap_or_default();
    let mut warnings = vec![];
    let (output, source_map) =
        cache.resolve_path_intrinsic_opts(path_str, &vars, &opts, &mut warnings)?;
    let canonical_entry = NativeFs::check_symlink(path)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path_str.to_owned());
    Ok(CompileResult::from_cache(
        cache,
        output,
        warnings,
        source_map,
        Some(&canonical_entry),
        user_visible_key,
    ))
}

/// Compile MDS source from a string with optional source-map generation.
///
/// Like [`compile_str_with_deps`] but accepts [`CompileOptions`].
///
/// # Examples
///
/// ```rust
/// let result = mds::compile_str_with_deps_opts(
///     "Hello!\n",
///     None,
///     None,
///     mds::CompileOptions::default().with_source_map(true),
/// )?;
/// assert!(result.source_map.is_some());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output, warnings, and dependencies should be used"]
pub fn compile_str_with_deps_opts(
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
) -> Result<CompileResult, MdsError> {
    compile_str_native_fs(NativeFs::new(), source, base_dir, runtime_vars, opts)
}

/// Compile a string as in [`compile_str_with_deps_opts`], with a caller-supplied
/// filesystem for its file reads.
#[must_use = "the compiled output, warnings, and dependencies should be used"]
pub fn compile_str_native_fs(
    fs: NativeFs,
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
) -> Result<CompileResult, MdsError> {
    let dir = resolve_base_dir(base_dir)?;
    let mut cache = ModuleCache::compiling(Box::new(fs));
    compile_str_in(&mut cache, source, &dir, runtime_vars, opts)
}

/// One step compile of MDS source from a string, as [`compile_step_native_fs`] for a
/// file. `base_dir` is as for [`compile_str_with_deps_opts`].
///
/// # Errors
/// Returns the errors of [`compile_str_with_deps_opts`] and the step errors of
/// [`compile_step_native_fs`].
#[must_use = "a step either completes the compile or needs requests"]
pub fn compile_step_str(
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
    ctx: &FetchContext,
    state: &FetchState,
) -> Result<Step, MdsError> {
    compile_step_str_native_fs(
        NativeFs::new(),
        source,
        base_dir,
        runtime_vars,
        opts,
        ctx,
        state,
    )
}

/// Compile one string step as in [`compile_step_str`], with a caller-supplied
/// filesystem for its file reads.
#[must_use = "a step either completes the compile or needs requests"]
pub fn compile_step_str_native_fs(
    fs: NativeFs,
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
    ctx: &FetchContext,
    state: &FetchState,
) -> Result<Step, MdsError> {
    let dir = resolve_base_dir(base_dir)?;
    let mut cache = ModuleCache::stepping(Box::new(fs), ctx.start(state));
    let result = compile_str_in(&mut cache, source, &dir, runtime_vars, opts)?;
    finish_step(&mut cache, result)
}

fn compile_str_in(
    cache: &mut ModuleCache,
    source: &str,
    dir: &str,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
) -> Result<CompileResult, MdsError> {
    let vars = runtime_vars.unwrap_or_default();
    let mut warnings = vec![];
    let (output, source_map) =
        cache.resolve_source_intrinsic_opts(source, dir, &vars, &opts, &mut warnings)?;
    Ok(CompileResult::from_cache(
        cache,
        output,
        warnings,
        source_map,
        None,
        user_visible_key,
    ))
}

/// Compile a virtual-filesystem module with optional source-map generation.
///
/// Like [`compile_virtual_with_deps`] but accepts [`CompileOptions`].
///
/// # Examples
///
/// ```rust
/// use std::collections::HashMap;
/// let mut modules = HashMap::new();
/// modules.insert("main.mds".to_string(), "Hello!\n".to_string());
/// let result = mds::compile_virtual_with_deps_opts(
///     modules,
///     "main.mds",
///     None,
///     mds::CompileOptions::default().with_source_map(true),
/// )?;
/// assert!(result.source_map.is_some());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output, warnings, and dependencies should be used"]
pub fn compile_virtual_with_deps_opts(
    modules: HashMap<String, String>,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
) -> Result<CompileResult, MdsError> {
    compile_virtual_fs(VirtualFs::new(modules), entry, runtime_vars, opts)
}

/// Compile a module from a [`FileSystem`] with virtual keys.
///
/// Use [`VirtualFs`] for an in-memory map, with [`VirtualFs::with_aliases`]
/// when imports need aliases. `opts` controls optional source maps.
///
/// # Examples
///
/// ```rust
/// use std::collections::HashMap;
/// let modules = HashMap::from([
///     ("main.mds".to_string(), "@import \"./Hi.mds\" as h\n@include h\n".to_string()),
///     ("hi.mds".to_string(), "Hi!\n".to_string()),
/// ]);
/// let aliases = HashMap::from([("Hi.mds".to_string(), "hi.mds".to_string())]);
/// let fs = mds::VirtualFs::new(modules).with_aliases(aliases)?;
/// let result = mds::compile_virtual_fs(fs, "main.mds", None, mds::CompileOptions::default())?;
/// assert_eq!(result.dependencies, ["hi.mds"]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output, warnings, and dependencies should be used"]
pub fn compile_virtual_fs(
    fs: impl FileSystem + 'static,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
) -> Result<CompileResult, MdsError> {
    let mut cache = ModuleCache::compiling(Box::new(fs));
    compile_virtual_in(&mut cache, entry, runtime_vars, opts)
}

/// Compile one step for a [`FileSystem`] with virtual keys.
/// For a native entry, use [`compile_step_native_fs`].
///
/// Each call is a fresh compile. It derives every request of the URL entries again,
/// runs every check again, and binds the responses of `state`. A host loop sends each
/// request of [`Step::Need`], adds each response under its [`Request::id`], and calls
/// again until [`Step::Done`]. The loop needs at most one call per request and one more.
///
/// # Examples
///
/// ```rust
/// use std::collections::HashMap;
/// let modules = HashMap::from([(
///     "main.mds".to_string(),
///     "---\ndata:\n  user: https://api.example/user\n---\nHi {{user.name}}!\n".to_string(),
/// )]);
/// let policy = mds::NetworkPolicy::new(vec![mds::AllowItem::parse("api.example")?])?;
/// let ctx = mds::FetchContext::new(policy, mds::RunKey::from_bytes([7; 32]));
/// let mut state = mds::FetchState::new();
/// for _ in 0..=64 {
///     let fs = mds::VirtualFs::new(modules.clone());
///     match mds::compile_step_virtual_fs(fs, "main.mds", None, Default::default(), &ctx, &state)? {
///         mds::Step::Need(requests) => {
///             for request in requests {
///                 // A real host sends the request here.
///                 let answer = mds::Response::http(200, Vec::new(), br#"{"name": "Ada"}"#.to_vec());
///                 state = state.with_response(request.id(), answer)?;
///             }
///         }
///         mds::Step::Done(result) => {
///             assert_eq!(result.into_markdown()?, "Hi Ada!\n");
///             break;
///         }
///         _ => return Err("an unknown step".into()),
///     }
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
/// Returns the errors of [`compile_virtual_fs`] and the step errors of
/// [`compile_step_native_fs`].
#[must_use = "a step either completes the compile or needs requests"]
pub fn compile_step_virtual_fs(
    fs: impl FileSystem + 'static,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
    ctx: &FetchContext,
    state: &FetchState,
) -> Result<Step, MdsError> {
    let mut cache = ModuleCache::stepping(Box::new(fs), ctx.start(state));
    let result = compile_virtual_in(&mut cache, entry, runtime_vars, opts)?;
    finish_step(&mut cache, result)
}

fn compile_virtual_in(
    cache: &mut ModuleCache,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
) -> Result<CompileResult, MdsError> {
    let vars = runtime_vars.unwrap_or_default();
    let mut warnings = vec![];
    let (output, source_map) =
        cache.resolve_virtual_intrinsic_opts(entry, &vars, &opts, &mut warnings)?;
    Ok(CompileResult::from_cache(
        cache,
        output,
        warnings,
        source_map,
        Some(entry),
        str::to_owned,
    ))
}

/// Check (validate) a module from an in-memory virtual filesystem without rendering output.
///
/// `modules` is a map of key → source content. `entry` is the key of the
/// module to check (e.g. `"main.mds"`).
///
/// Returns `Ok(())` if the module is valid, or an error describing the problem.
/// Warnings (e.g. empty `@include`) are printed to stderr.
///
/// This is the virtual-filesystem counterpart of [`check`], suitable for
/// WASM environments and testing where OS filesystem access is unavailable.
///
/// # Examples
///
/// ```rust
/// use std::collections::HashMap;
///
/// let mut modules = HashMap::new();
/// modules.insert("main.mds".to_string(), "---\nname: World\n---\nHello {name}!\n".to_string());
///
/// mds::check_virtual(modules, "main.mds", None)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "errors should be handled"]
pub fn check_virtual(
    modules: HashMap<String, String>,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<(), MdsError> {
    let ((), warnings) = check_virtual_collecting_warnings(modules, entry, runtime_vars)?;
    emit_warnings(&warnings);
    Ok(())
}

/// Check (validate) a module from an in-memory virtual filesystem and return any
/// collected warnings without rendering output.
///
/// Unlike [`check_virtual`], this function does not print warnings to stderr.
/// The caller is responsible for deciding whether to display them (e.g. based
/// on a quiet flag).
///
/// This is the virtual-filesystem counterpart of [`check_collecting_warnings`].
///
/// # Examples
///
/// ```rust
/// use std::collections::HashMap;
///
/// let mut modules = HashMap::new();
/// modules.insert("main.mds".to_string(), "---\nname: World\n---\nHello {name}!\n".to_string());
///
/// let ((), warnings) = mds::check_virtual_collecting_warnings(modules, "main.mds", None)?;
/// assert!(warnings.is_empty());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "warnings should be used"]
pub fn check_virtual_collecting_warnings(
    modules: HashMap<String, String>,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<((), Vec<String>), MdsError> {
    check_virtual_fs(VirtualFs::new(modules), entry, runtime_vars).map(|warnings| ((), warnings))
}

/// Check (validate) a module from a [`VirtualFs`] — one built with
/// [`VirtualFs::with_aliases`], say — and return the warnings it collects, without
/// rendering output.
///
/// Like [`check_virtual_collecting_warnings`], whose module map is the filesystem.
///
/// # Examples
///
/// ```rust
/// use std::collections::HashMap;
/// let modules = HashMap::from([("main.mds".to_string(), "Hello!\n".to_string())]);
/// let warnings = mds::check_virtual_fs(mds::VirtualFs::new(modules), "main.mds", None)?;
/// assert!(warnings.is_empty());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "warnings should be used"]
pub fn check_virtual_fs(
    fs: VirtualFs,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
) -> Result<Vec<String>, MdsError> {
    let vars = runtime_vars.unwrap_or_default();
    let mut cache = ModuleCache::tooling(Box::new(fs));
    let mut warnings = vec![];
    // Dispatch on output shape so a messages template's mixed-content check runs
    // during validation; the CompiledOutput itself is discarded.
    cache.resolve_virtual_intrinsic(entry, &vars, &mut warnings)?;
    Ok(warnings)
}

// ── Lint entry points ─────────────────────────────────────────────────────────

/// Lint an MDS source string with default options.
///
/// Runs the check gate (resolve+validate) first: returns `Err(MdsError)` when the
/// template does not compile. On a clean gate, applies every registered lint rule
/// ([`KNOWN_LINT_RULES`]) and returns a `LintResult`.
///
/// # Examples
///
/// ```rust
/// let result = mds::lint_str("Hello!\n")?;
/// assert!(result.diagnostics.is_empty());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "lint findings should be used"]
pub fn lint_str(source: &str) -> Result<LintResult, MdsError> {
    lint_str_with(source, None, None, &LintConfig::default())
}

/// Lint an MDS source string with full options.
///
/// `base_dir` sets the root for resolving `@import` paths; defaults to the current
/// directory. `runtime_vars` are injected into the check gate (not into lint rules).
/// `config` carries per-rule severity overrides.
///
/// The source is linted as [`STRING_SOURCE_MAP_LABEL`] (`input.mds`), never a partial;
/// [`lint_str_named`] lints it under a file name the caller supplies.
///
/// Pipeline (AC-PERF-01): check gate ONCE → lint entry source.
///
/// # Examples
///
/// ```rust
/// let result = mds::lint_str_with(
///     "Hello!\n",
///     None,
///     None,
///     &mds::LintConfig::default(),
/// )?;
/// assert!(result.diagnostics.is_empty());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "lint findings should be used"]
pub fn lint_str_with(
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    config: &LintConfig,
) -> Result<LintResult, MdsError> {
    // Use STRING_SOURCE_MAP_LABEL ("input.mds") — the shared const that both
    // the source-map choke-point (sourcemap.rs) and the WASM DEFAULT_FILENAME
    // agree on — so lint(source) produces a byte-identical "file" key across
    // all surfaces.
    lint_str_named(
        source,
        base_dir,
        runtime_vars,
        config,
        crate::sourcemap::STRING_SOURCE_MAP_LABEL,
    )
}

/// Lint an MDS source string under a file name the caller supplies.
///
/// [`lint_str_with`] under `name`: the same `base_dir`, `runtime_vars`, `config` and
/// check gate, but the source is linted as the file `name`. Every finding's `file` is
/// `name`, and a name whose last component starts with `_` is linted as a partial,
/// exactly as [`lint()`] lints a file of that name: a partial's importers may use what
/// it defines, so `unused-variable`, `unused-import` and `unused-function` do not
/// report it, and it is not standalone ([`LintResult::is_standalone`]).
/// [`lint_str_with`] is this function under [`STRING_SOURCE_MAP_LABEL`].
///
/// `name` only labels the source: nothing is read from it, and `@import` paths
/// resolve against `base_dir` as they do for [`lint_str_with`].
///
/// # Errors
///
/// [`MdsError::Io`] when `name` carries a forbidden path character
/// ([`is_forbidden_path_char`]) — `file name contains forbidden character U+XXXX:
/// "<name>"`, the name escaped — refused before anything else is checked. Otherwise
/// every error [`lint_str_with`] returns.
///
/// # Examples
///
/// ```rust
/// let source = "---\nunused: 1\n---\nHello!\n";
/// let config = mds::LintConfig::default();
///
/// let page = mds::lint_str_named(source, None, None, &config, "page.mds")?;
/// assert_eq!(page.diagnostics[0].rule, "unused-variable");
/// assert_eq!(page.diagnostics[0].file.as_deref(), Some("page.mds"));
///
/// // A partial: its importers may use the variable.
/// let partial = mds::lint_str_named(source, None, None, &config, "_page.mds")?;
/// assert!(partial.diagnostics.is_empty());
///
/// let err = mds::lint_str_named(source, None, None, &config, "page\t.mds").unwrap_err();
/// assert!(matches!(err, mds::MdsError::Io { .. }));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "lint findings should be used"]
pub fn lint_str_named(
    source: &str,
    base_dir: Option<&Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    config: &LintConfig,
    name: &str,
) -> Result<LintResult, MdsError> {
    fs::reject_forbidden_path_chars("file name", name)?;
    let dir = resolve_base_dir(base_dir)?;
    let vars = runtime_vars.unwrap_or_default();
    // Step 1: check gate — resolve+validate ONCE (AC-PERF-01).
    let mut cache = ModuleCache::linting(Box::new(NativeFs::new()));
    let mut warnings = vec![];
    cache.resolve_source_intrinsic(source, &dir, &vars, &mut warnings)?;
    // Step 2: lint the entry source under `name`.
    lint::lint_source(
        source,
        name,
        config,
        cache.into_lint_page_aliases().as_ref(),
    )
}

/// Lint an MDS file.
///
/// Runs the check gate first (returns `Err` on compile failure), then applies lint
/// rules to the entry file source.
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
/// let result = mds::lint(Path::new("template.mds"), None, &mds::LintConfig::default())?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "lint findings should be used"]
pub fn lint(
    path: &Path,
    runtime_vars: Option<HashMap<String, Value>>,
    config: &LintConfig,
) -> Result<LintResult, MdsError> {
    lint_native_fs(NativeFs::new(), path, runtime_vars, config)
}

/// Lint a native entry with a caller-built filesystem.
/// The lint rules use the exact entry text read by the check gate.
/// Use [`NativeFs::with_entry_pin`] to require a known entry key or parent directory.
///
/// # Errors
/// Returns the same read, resolve, and template errors as [`lint`].
#[must_use = "lint findings should be used"]
pub fn lint_native_fs(
    fs: NativeFs,
    entry: impl AsRef<Path>,
    runtime_vars: Option<HashMap<String, Value>>,
    config: &LintConfig,
) -> Result<LintResult, MdsError> {
    let path = entry.as_ref();
    let path_str = path_to_str(path)?;
    let vars = runtime_vars.unwrap_or_default();
    let mut cache = ModuleCache::linting(Box::new(fs));
    let mut warnings = vec![];
    let (_, source) = cache.resolve_path_intrinsic_source(path_str, &vars, &mut warnings)?;
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path_str);
    lint::lint_source(
        &source,
        filename,
        config,
        cache.into_lint_page_aliases().as_ref(),
    )
}

/// Lint an entry module from a virtual filesystem.
///
/// Runs the check gate first (returns `Err` on compile failure), then applies lint
/// rules to the entry source.
///
/// # Examples
///
/// ```rust
/// use std::collections::HashMap;
/// let mut modules = HashMap::new();
/// modules.insert("main.mds".to_string(), "Hello!\n".to_string());
/// let result = mds::lint_virtual(modules, "main.mds", None, &mds::LintConfig::default())?;
/// assert!(result.diagnostics.is_empty());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "lint findings should be used"]
pub fn lint_virtual(
    modules: HashMap<String, String>,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
    config: &LintConfig,
) -> Result<LintResult, MdsError> {
    lint_virtual_fs(VirtualFs::new(modules), entry, runtime_vars, config)
}

/// Lint an entry module from a [`VirtualFs`] — one built with
/// [`VirtualFs::with_aliases`], say.
///
/// Like [`lint_virtual`], whose module map is the filesystem.
///
/// # Examples
///
/// ```rust
/// use std::collections::HashMap;
/// let modules = HashMap::from([("main.mds".to_string(), "Hello!\n".to_string())]);
/// let fs = mds::VirtualFs::new(modules);
/// let result = mds::lint_virtual_fs(fs, "main.mds", None, &mds::LintConfig::default())?;
/// assert!(result.diagnostics.is_empty());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "lint findings should be used"]
pub fn lint_virtual_fs(
    fs: VirtualFs,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
    config: &LintConfig,
) -> Result<LintResult, MdsError> {
    let vars = runtime_vars.unwrap_or_default();
    // Take the entry source before moving the filesystem into the check gate, but
    // report nothing about it until the gate has run: the gate validates the
    // entry key first (an empty or NUL key is `mds::io` on every virtual entry
    // API) and reports a missing key as ModuleNotFound (R6), like compile_virtual.
    let source = fs.module(entry).map(str::to_owned);
    // Step 1: check gate — resolve+validate ONCE (AC-PERF-01).
    let mut cache = ModuleCache::linting(Box::new(fs));
    let mut warnings = vec![];
    cache.resolve_virtual_intrinsic(entry, &vars, &mut warnings)?;
    let source = source.ok_or_else(|| MdsError::module_not_found(entry))?;
    // Step 2: lint the entry source.
    lint::lint_source(
        &source,
        entry,
        config,
        cache.into_lint_page_aliases().as_ref(),
    )
}

/// Convenience wrapper around [`compile`] for callers who have a path as `&str`.
///
/// Warnings (e.g. empty `@include`) are printed to stderr.
///
/// # Examples
///
/// ```rust,no_run
/// let result = mds::compile_file("template.mds")?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the compiled output should be used"]
pub fn compile_file(path: &str) -> Result<CompileResult, MdsError> {
    compile(Path::new(path), None)
}

/// Extract the `@extends`, import and re-export paths of an MDS source string.
///
/// Parses the source and walks the AST, collecting the `path` field from the
/// `@extends` directive and from every import and re-export directive:
/// - `@extends "path"` → path — returned FIRST
/// - Frontmatter `imports:` key (alias, merge, and selective forms) — then these
/// - `@import "path" as alias` → path
/// - `@import "path"` (merge) → path
/// - `@import { names } from "path"` → path
/// - `@export name from "path"` → path
/// - `@export * from "path"` → path
/// - `@export name` (named, no path) → skipped
/// - Frontmatter `data:` entries → skipped: data files and collection directories are
///   not modules ([`scan_import_records`] lists them as [`ImportKind::Data`] and
///   [`ImportKind::Pages`] records)
///
/// The `@extends` path comes first, then the frontmatter paths, then the body's: the
/// order [`scan_import_records`] gives a module [`ResolveAs::Standalone`].
/// Duplicate paths are deduplicated while preserving insertion order.
/// Returns an error if the source has a syntax error. A source whose syntax tree
/// estimate does not fit the compile memory budget (`mds::resource_limit`, as a
/// compile of it) is refused before its tree is built.
///
/// The returned paths are exactly as written in the source and are not
/// validated — including against the forbidden-path-character class (#265).
/// A caller that opens, resolves or watches one of them must validate it
/// first (e.g. with [`is_forbidden_path_char`]), the way the resolver and
/// `@mdscript/mds`'s WASM pre-scanner already do before touching the
/// filesystem.
///
/// # Examples
///
/// ```rust
/// let paths = mds::scan_imports("@import \"./foo.mds\" as foo\n@import \"./bar.mds\"\n")?;
/// assert_eq!(paths, vec!["./foo.mds".to_string(), "./bar.mds".to_string()]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the extracted import paths should be used"]
pub fn scan_imports(source: &str) -> Result<Vec<String>, MdsError> {
    let paths: indexmap::IndexSet<String> = scan_import_records(source, ResolveAs::Standalone)?
        .into_iter()
        .filter(|record| !matches!(record.kind, ImportKind::Data | ImportKind::Pages))
        .map(|record| record.path)
        .collect();
    Ok(paths.into_iter().collect())
}

/// The directive an import path is written in (see [`ImportRecord`]).
///
/// This enum is `#[non_exhaustive]`: new kinds may be added in minor releases.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportKind {
    /// `@extends "path"`: the base template of a child template.
    Extends,
    /// An entry of the frontmatter `imports:` list.
    Frontmatter,
    /// `@import "path" as alias`, `@import "path"` or `@import { names } from "path"`.
    Import,
    /// `@export name from "path"` or `@export * from "path"`.
    ExportFrom,
    /// The local file of a frontmatter `data:` entry: a data file, never a module.
    Data,
    /// The directory of a frontmatter `pages` entry: never a module.
    Pages,
}

impl ImportKind {
    /// The kind's name: `extends`, `frontmatter`, `import`, `export-from`, `data` or `pages`.
    ///
    /// # Examples
    ///
    /// ```
    /// assert_eq!(mds::ImportKind::ExportFrom.name(), "export-from");
    /// assert_eq!(mds::ImportKind::Data.name(), "data");
    /// ```
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ImportKind::Extends => "extends",
            ImportKind::Frontmatter => "frontmatter",
            ImportKind::Import => "import",
            ImportKind::ExportFrom => "export-from",
            ImportKind::Data => "data",
            ImportKind::Pages => "pages",
        }
    }
}

/// An import path of a module, with how the resolver reports a failure to resolve
/// it — the context it adds to an error that carries no source span of its own.
///
/// Obtain records from [`scan_import_records`]. This type is `#[non_exhaustive]`: new
/// fields may be added in minor releases, and it cannot be built with a struct literal.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct ImportRecord {
    /// The path exactly as written in the source.
    pub path: String,
    /// The directive the path is written in.
    pub kind: ImportKind,
    /// For a frontmatter import, its position in the `imports:` list — the `<i>` a
    /// resolution error names as `(in frontmatter imports[<i>])`. `None` otherwise.
    pub frontmatter_index: Option<usize>,
    /// For `@extends`, `@import` and `@export … from`, the span a
    /// `mds::file_not_found` or `mds::not_mds` error for the path points at:
    /// the whole directive line. A missing data file of the imported module gets
    /// this span too. `None` for a frontmatter import.
    pub span: Option<SerializedSpan>,
}

/// How the resolver reaches a module, which decides where [`scan_import_records`] lists
/// the module's own `@extends` base among its imports.
///
/// This enum is `#[non_exhaustive]`: new variants may be added in minor releases.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveAs {
    /// Compiled for itself — an entry, or a module an import names: its `@extends`
    /// base is resolved before its imports.
    Standalone,
    /// Reached as the `@extends` base of another template: its imports are resolved
    /// before its own `@extends` base, as the resolver's skeleton pass resolves a base.
    Base,
}

/// Extract the import paths of an MDS source string, in the order the resolver
/// resolves them when it reaches the module `resolve_as`, each with the directive it is
/// written in and the context the resolver adds to an error that resolving it raises —
/// [`scan_imports`], with each path's record.
///
/// The imports are the frontmatter `imports:` entries, then the body's `@import` and
/// `@export … from` directives in source order. The `@extends` base comes before them
/// for [`ResolveAs::Standalone`] — [`scan_imports`]' order — and after them for
/// [`ResolveAs::Base`]. A path the frontmatter or body writes more than once is
/// recorded where it is first written. The `@extends` base is recorded on its own,
/// even when an import names the same path: a module reached as a base meets the
/// import's record first. A record says how a failure to resolve its path is reported,
/// in the resolver's own terms:
///
/// - `@extends`, `@import` and `@export … from`: a `mds::file_not_found` or
///   `mds::not_mds` error for the path gets [`ImportRecord::span`], the directive's line,
///   and so does a missing data file of the imported module, named as that module writes it;
/// - a frontmatter import: a file, module, cycle or import error with no span becomes
///   `mds::import`, with `(in frontmatter imports[<i>])` appended
///   ([`ImportRecord::frontmatter_index`]); a `mds::not_mds` error stays spanless.
///
/// `@mdscript/mds`'s WASM backend reads the modules of a `compileFile` itself and
/// raises some of their errors before its engine runs; it reports them with this
/// context, so they match the native backend's (#414).
///
/// After the module records, the scan lists [`ImportKind::Data`] records for local
/// data files, then [`ImportKind::Pages`] records for collection directories. Each
/// kind lists the paths as written, once per path, in declaration order. Neither
/// kind has a span or frontmatter index. A module record of the same path stays
/// separate. The scan lists neither URL entries nor the contents of collections.
/// The scan does not know the file type, so it also lists declarations of a plain
/// `.md` file, which a compile keeps as variables. A declaration error, more
/// entries than one module can declare included, omits both kinds: the compile
/// reports the error before any read.
///
/// # Errors
///
/// A syntax error in the source, a frontmatter over a resource limit, or a source whose
/// syntax tree estimate does not fit the compile memory budget — as [`scan_imports`].
///
/// # Examples
///
/// ```
/// use mds::{scan_import_records, ImportKind, ResolveAs};
///
/// let records = scan_import_records("x\n@import \"./a.mds\" as a\n", ResolveAs::Standalone)?;
/// assert_eq!(records[0].path, "./a.mds");
/// assert_eq!(records[0].kind, ImportKind::Import);
/// let span = records[0].span.as_ref().expect("an @import records its span");
/// assert_eq!((span.offset, span.length, span.line, span.column), (2, 22, Some(2), Some(1)));
///
/// let template = "@extends \"./base.mds\"\n@import \"./a.mds\" as a\n";
/// let kinds = |resolve_as| -> Result<Vec<ImportKind>, mds::MdsError> {
///     Ok(scan_import_records(template, resolve_as)?.iter().map(|r| r.kind).collect())
/// };
/// assert_eq!(kinds(ResolveAs::Standalone)?, [ImportKind::Extends, ImportKind::Import]);
/// assert_eq!(kinds(ResolveAs::Base)?, [ImportKind::Import, ImportKind::Extends]);
/// # Ok::<(), mds::MdsError>(())
/// ```
#[must_use = "the extracted import records should be used"]
pub fn scan_import_records(
    source: &str,
    resolve_as: ResolveAs,
) -> Result<Vec<ImportRecord>, MdsError> {
    use indexmap::map::Entry;
    use indexmap::IndexMap;

    /// Where an import path is written, which decides the context the resolver gives
    /// an error that resolving it raises.
    enum Placement {
        /// A frontmatter `imports:` entry, at this index in the list.
        Frontmatter(usize),
        /// An `@extends`, `@import` or `@export … from` directive, at this byte offset.
        Directive(usize),
        /// A frontmatter `data:` entry. A data error carries no source span.
        Data,
    }

    let tokens = lexer::tokenize(source, "")?;
    resolver::charge_scan_tree(&tokens, source.len())?;
    let module = parser::parse_with_ctx(&tokens, "", source)?;

    // The @extends base, recorded on its own. Then path → (kind, placement) for the
    // imports: the first writing of a path is the one the resolver meets first.
    let extends = module.extends.as_ref().map(|ext| {
        (
            ext.path.clone(),
            (ImportKind::Extends, Placement::Directive(ext.offset)),
        )
    });
    let mut found: IndexMap<String, (ImportKind, Placement)> = IndexMap::new();
    let mut record = |path: &str, kind: ImportKind, placement: Placement| {
        if let Entry::Vacant(slot) = found.entry(path.to_owned()) {
            slot.insert((kind, placement));
        }
    };

    // Frontmatter imports resolve before body imports. Best-effort: a plain parse or
    // validation error is left for the compile to report, but a resource limit
    // (frontmatter size cap / node budget / too many imports) fails closed rather than
    // return only the body's imports (#162).
    let lenient = |error: MdsError| match error {
        MdsError::ResourceLimit { .. } => Err(error),
        _ => Ok(()),
    };
    let mut data = indexmap::IndexSet::new();
    let mut pages = indexmap::IndexSet::new();
    if let Some(fm) = module.frontmatter.as_ref() {
        let yaml = match resolver::parse_frontmatter_yaml(&fm.raw) {
            Ok(yaml) => Some(yaml),
            Err(e) => {
                lenient(e)?;
                None
            }
        };
        let mapping = yaml.as_ref().and_then(serde_yaml_ng::Value::as_mapping);
        match mapping
            .and_then(|map| map.get("imports"))
            .map(resolver::parse_frontmatter_imports_from_yaml)
        {
            Some(Ok(fm_imports)) => {
                for (i, imp) in fm_imports.iter().enumerate() {
                    record(
                        imp.path(),
                        ImportKind::Frontmatter,
                        Placement::Frontmatter(i),
                    );
                }
            }
            Some(Err(e)) => lenient(e)?,
            None => {}
        }
        // The declaration parser reads the bounded tree and does no I/O. Every
        // declaration error, the entry cap included, is left for the compile: it
        // refuses the module before any read, and only it knows the module name.
        let mut mem = evaluator::budget::MemBudget::default();
        if let Some(Ok(entries)) = mapping
            .and_then(|map| map.get("data"))
            .map(|field| data::decl::parse_declarations(field, "", &mut mem))
        {
            for entry in entries {
                match entry.source {
                    data::decl::Source::File(path) => {
                        data.insert(path);
                    }
                    data::decl::Source::Collection { pages: path, .. } => {
                        pages.insert(path);
                    }
                    data::decl::Source::Url(_) => {}
                }
            }
        }
    }

    for node in &module.body {
        match node {
            ast::Node::Import(
                ast::ImportDirective::Alias { path, offset, .. }
                | ast::ImportDirective::Merge { path, offset }
                | ast::ImportDirective::Selective { path, offset, .. },
            ) => record(path, ImportKind::Import, Placement::Directive(*offset)),
            ast::Node::Export(
                ast::ExportDirective::ReExport { path, offset, .. }
                | ast::ExportDirective::Wildcard { path, offset },
            ) => record(path, ImportKind::ExportFrom, Placement::Directive(*offset)),
            _ => {}
        }
    }

    // Compiled for itself, a module's base is its first dependency (spec §4.11); reached
    // as a base, its imports resolve first and its own base last (the skeleton pass).
    let (first, last) = match resolve_as {
        ResolveAs::Standalone => (extends, None),
        ResolveAs::Base => (None, extends),
    };

    // The span `attach_import_span` gives the directive: its whole line, with the line
    // and column `MdsError::serialize` reports. Directive offsets only grow along the
    // imports, so the cursor starts over at most once — around the @extends base,
    // wherever it is listed — and walks the source about twice at most.
    let mut positions = error::LineColumns::new(source);
    // Data and collection records follow all module records.
    let data = data
        .into_iter()
        .map(|path| (path, (ImportKind::Data, Placement::Data)));
    let pages = pages
        .into_iter()
        .map(|path| (path, (ImportKind::Pages, Placement::Data)));
    Ok(first
        .into_iter()
        .chain(found)
        .chain(last)
        .chain(data)
        .chain(pages)
        .map(|(path, (kind, placement))| {
            let (frontmatter_index, span) = match placement {
                Placement::Data => (None, None),
                Placement::Frontmatter(index) => (Some(index), None),
                Placement::Directive(offset) => {
                    let span = SerializedSpan::new(offset, resolver::line_len_at(source, offset));
                    let span = match positions.at(offset) {
                        Some((line, column)) => span.with_line(line).with_column(column),
                        None => span,
                    };
                    (None, Some(span))
                }
            };
            ImportRecord {
                path,
                kind,
                frontmatter_index,
                span,
            }
        })
        .collect())
}

/// The result of loading runtime variables from a JSON `--vars` source, along
/// with any duplicate object keys found in that source.
///
/// Returned by [`load_vars_file_reporting_duplicates`] and
/// [`load_vars_str_reporting_duplicates`]. `vars` holds the fully-parsed
/// variables — JSON permits a repeated object key, so when one occurs, the
/// **last** value for that key wins (the same behavior `load_vars_file` /
/// `load_vars_str` have always had; this type only adds visibility into it).
///
/// `duplicate_keys` lists the path of each key that repeated within its
/// enclosing object, at any nesting depth, in encounter order: dotted for
/// object nesting (`x.a`), 0-based bracketed for array-element nesting
/// (`x[2].a`). Both loading functions above reject a non-object top-level
/// value before the duplicate scan runs, so a caller only ever observes
/// paths that start with a key — never the array-root form (`[0].a`) the
/// internal scanner can otherwise produce. A literal key
/// containing `.`, `[`, or `]` renders ambiguously with a nesting separator,
/// and an empty-string key renders as an empty segment — a documented,
/// accepted limitation. **These paths are structured, untrusted
/// text** taken directly from the input JSON: a caller that displays one must
/// escape it first (e.g. with [`sanitize_control_chars_wire`]), exactly as for
/// any other untrusted identifier.
///
/// At most 1,000 duplicate-key paths are recorded; `duplicate_keys_omitted`
/// counts any further distinct duplicate paths beyond that cap.
///
/// This type is `#[non_exhaustive]`: new fields may be added in minor releases.
/// Obtain values from the functions named above; do not construct via struct
/// literal in external crates.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct VarsLoad {
    /// The loaded variables. When a key repeated in the source, the last value
    /// for that key wins.
    pub vars: HashMap<String, Value>,
    /// Paths of keys that repeated in the source, in encounter order, one entry
    /// per path (however many times the key repeats), capped at 1,000. See the
    /// type-level doc for the path grammar and the untrusted-text caveat.
    pub duplicate_keys: Vec<String>,
    /// Count of distinct duplicate-key paths beyond the 1,000-path cap.
    pub duplicate_keys_omitted: usize,
}

/// Load runtime variables from a JSON file.
///
/// The file must contain a JSON object; each key becomes a variable name. A
/// repeated object key is accepted silently (the last value wins) — use
/// [`load_vars_file_reporting_duplicates`] to also learn which keys repeated.
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
///
/// let vars = mds::load_vars_file(Path::new("vars.json"))?;
/// let result = mds::compile(Path::new("template.mds"), Some(vars))?;
/// let md = result.into_markdown()?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the loaded variables should be used"]
pub fn load_vars_file(path: &Path) -> Result<HashMap<String, Value>, MdsError> {
    load_vars_file_reporting_duplicates(path).map(|loaded| loaded.vars)
}

/// Load runtime variables from a JSON file, additionally reporting any
/// duplicate object keys found in it.
///
/// The file must contain a JSON object; each key becomes a variable name. When
/// a key repeats — at any nesting depth — the last value wins and every
/// repeated key's path is reported in [`VarsLoad::duplicate_keys`]; see that
/// type's doc for the path grammar and cap.
///
/// # Errors
///
/// Returns `Err(MdsError)` when: the path contains a symlink; the file cannot
/// be read; the file exceeds the maximum size; the file is not valid UTF-8; the
/// content is not valid JSON; or the top-level JSON value is not an object.
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
///
/// let loaded = mds::load_vars_file_reporting_duplicates(Path::new("vars.json"))?;
/// for key in &loaded.duplicate_keys {
///     eprintln!("warning: key '{key}' is set more than once; the last value wins");
/// }
/// let result = mds::compile(Path::new("template.mds"), Some(loaded.vars))?;
/// let md = result.into_markdown()?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the loaded variables and duplicate keys should be used"]
pub fn load_vars_file_reporting_duplicates(path: &Path) -> Result<VarsLoad, MdsError> {
    load_vars_file_into(path, None)
}

/// [`load_vars_file_reporting_duplicates`], and record the file's byte count and any
/// enabled digest in `log` ([`ReadLog`]). The log gets the bytes even if the load then
/// fails, as it does on an empty file. [`ReadLog::digests`] gives the canonical path.
/// [`ReadLog::sizes`] gives the path in its display form.
///
/// # Errors
///
/// The same as [`load_vars_file_reporting_duplicates`].
#[must_use = "the loaded variables and duplicate keys should be used"]
pub fn load_vars_file_logged(path: &Path, log: &ReadLog) -> Result<VarsLoad, MdsError> {
    load_vars_file_into(path, Some(log))
}

fn load_vars_file_into(path: &Path, log: Option<&ReadLog>) -> Result<VarsLoad, MdsError> {
    let path_str = path_to_str(path)?;
    let file = fs::VarsFile::resolve(path, path_str)?;
    let key = file.key().map(str::to_owned);
    let read = file.read(MAX_FILE_SIZE)?;
    if let (Some(log), Some(key), fs::Capped::Bytes(bytes, stamp)) = (log, &key, &read) {
        log.record(key, bytes, *stamp);
    }
    let bytes = match read {
        fs::Capped::Bytes(bytes, _) if bytes.len() as u64 <= MAX_FILE_SIZE => bytes,
        fs::Capped::Bytes(..) | fs::Capped::TooLarge(_) => {
            return Err(MdsError::resource_limit(format!(
                "vars file exceeds maximum size of {} bytes: {path_str}",
                MAX_FILE_SIZE,
            )));
        }
    };
    let content = String::from_utf8(bytes)
        .map_err(|e| MdsError::io(format!("invalid UTF-8 in vars file {path_str}: {e}")))?;
    let json = vars_json::parse_vars_json(&content)
        .map_err(|e| MdsError::invalid_vars(format!("{path_str}: {e}")))?;

    let serde_json::Value::Object(map) = json else {
        return Err(MdsError::invalid_vars(format!(
            "{path_str}: top-level value is not a JSON object"
        )));
    };

    let vars: HashMap<String, Value> = map
        .into_iter()
        .map(|(key, val)| Value::from_json(val).map(|v| (key, v)))
        .collect::<Result<_, _>>()?;

    // D1: the duplicate scan is a second, value-free pass over the same text,
    // run LAST — after every existing guard and error above has already had its
    // chance to fire, in its existing order.
    let dup = vars_json::duplicate_json_keys(&content)
        .map_err(|e| MdsError::invalid_vars(format!("{path_str}: {e}")))?;

    Ok(VarsLoad {
        vars,
        duplicate_keys: dup.paths,
        duplicate_keys_omitted: dup.omitted,
    })
}

/// Load runtime variables from a JSON string.
///
/// The string must contain a JSON object; each key becomes a variable name. A
/// repeated object key is accepted silently (the last value wins) — use
/// [`load_vars_str_reporting_duplicates`] to also learn which keys repeated.
///
/// # Examples
///
/// ```rust
/// let vars = mds::load_vars_str(r#"{"name": "World", "count": 42}"#)?;
/// let result = mds::compile_virtual(
///     std::collections::HashMap::from([
///         ("main.mds".to_string(), "Hello {{name}}!\n".to_string()),
///     ]),
///     "main.mds",
///     Some(vars),
/// )?;
/// assert_eq!(result.into_markdown()?, "Hello World!\n");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the loaded variables should be used"]
pub fn load_vars_str(json: &str) -> Result<HashMap<String, Value>, MdsError> {
    load_vars_str_reporting_duplicates(json).map(|loaded| loaded.vars)
}

/// Load runtime variables from a JSON string, additionally reporting any
/// duplicate object keys found in it.
///
/// The string must contain a JSON object; each key becomes a variable name.
/// When a key repeats — at any nesting depth — the last value wins and every
/// repeated key's path is reported in [`VarsLoad::duplicate_keys`]; see that
/// type's doc for the path grammar and cap.
///
/// # Errors
///
/// Returns `Err(MdsError)` when `json` exceeds the maximum size, is not valid
/// JSON, or its top-level value is not an object.
///
/// # Examples
///
/// ```rust
/// let loaded = mds::load_vars_str_reporting_duplicates(r#"{"x": 1, "x": 2}"#)?;
/// assert_eq!(loaded.duplicate_keys, vec!["x".to_string()]);
/// assert_eq!(loaded.vars.get("x"), Some(&mds::Value::Number(2.0)));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "the loaded variables and duplicate keys should be used"]
pub fn load_vars_str_reporting_duplicates(json: &str) -> Result<VarsLoad, MdsError> {
    if json.len() as u64 > MAX_FILE_SIZE {
        return Err(MdsError::resource_limit(format!(
            "vars string exceeds maximum size of {} bytes",
            MAX_FILE_SIZE,
        )));
    }
    let parsed =
        vars_json::parse_vars_json(json).map_err(|e| MdsError::json_error(e.to_string()))?;
    let serde_json::Value::Object(map) = parsed else {
        return Err(MdsError::json_error("vars must be a JSON object"));
    };
    let vars: HashMap<String, Value> = map
        .into_iter()
        .map(|(key, val)| Value::from_json(val).map(|v| (key, v)))
        .collect::<Result<_, _>>()?;

    // D1: the duplicate scan is a second, value-free pass over the same text,
    // run LAST — after every existing guard and error above has already had its
    // chance to fire, in its existing order.
    let dup =
        vars_json::duplicate_json_keys(json).map_err(|e| MdsError::json_error(e.to_string()))?;

    Ok(VarsLoad {
        vars,
        duplicate_keys: dup.paths,
        duplicate_keys_omitted: dup.omitted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lint_gate_returns_the_text_from_its_only_entry_read() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        struct CountReads(Arc<AtomicUsize>);
        impl FileSystem for CountReads {
            fn resolve_entry(&self, path: &str) -> Result<String, MdsError> {
                Ok(path.into())
            }
            fn normalize_in_dir(&self, _dir: &str, relative: &str) -> Result<String, MdsError> {
                Ok(relative.into())
            }
            fn parent_dir(&self, _key: &str) -> String {
                String::new()
            }
            fn is_markdown(&self, _key: &str) -> bool {
                false
            }
            fn read(&self, _key: &str) -> Result<String, MdsError> {
                Ok(if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                    "Hello\n"
                } else {
                    "different\n"
                }
                .into())
            }
        }
        let reads = Arc::new(AtomicUsize::new(0));
        let mut cache = ModuleCache::with_fs(Box::new(CountReads(Arc::clone(&reads))));
        let (output, source) = cache
            .resolve_path_intrinsic_source("main.mds", &HashMap::new(), &mut Vec::new())
            .unwrap();
        assert_eq!(source, "Hello\n");
        assert_eq!(output, CompiledOutput::Markdown(source));
        assert_eq!(reads.load(Ordering::SeqCst), 1);
    }

    fn assert_clean_output(input: &str, expected: &str) {
        assert_eq!(clean_output(input), expected);
        assert_eq!(clean_output_owned(input.to_owned(), 16), expected);
    }

    #[test]
    fn clean_output_preserves_interior_blank_runs() {
        assert_clean_output("a\n\n\n\nb", "a\n\n\n\nb\n");
    }

    #[test]
    fn clean_output_preserves_leading_newlines() {
        assert_clean_output("\n\n\nhello", "\n\n\nhello\n");
    }

    #[test]
    fn clean_output_trims_trailing_whitespace() {
        assert_clean_output("hello\n\n  \n", "hello\n");
    }

    #[test]
    fn clean_output_empty_input() {
        assert_clean_output("", "");
        assert_clean_output("\n\n\n", "");
    }

    #[test]
    fn clean_output_preserves_single_blank_line() {
        assert_clean_output("a\n\nb", "a\n\nb\n");
    }

    #[test]
    fn clean_output_strips_carriage_returns() {
        assert_clean_output("hello\r\nworld\r\n", "hello\nworld\n");
    }

    #[test]
    fn whitespace_only_body_keeps_frontmatter_without_map_points() {
        let source = "---\ntype: mds\nlabel: value\n---\n \r\n";
        let opts = CompileOptions::default().with_source_map(true);
        let result = compile_str_with_deps_opts(source, None, None, opts).unwrap();
        assert_eq!(result.source_map.as_ref().unwrap().mappings, "");
        assert_eq!(result.into_markdown().unwrap(), "---\nlabel: value\n---\n");
    }

    #[test]
    fn crlf_body_maps_after_frontmatter() {
        // The first value puts a CR in the first 64-byte block of the raw body.
        // The second interpolation starts in the next block.
        let pad = "0123456789abcdef".repeat(4);
        let source =
            format!("---\ntype: mds\nlabel: value\n---\n{{{{text}}}}{pad}{{{{text}}}}  \r\n\r\n");
        let vars = HashMap::from([("text".to_owned(), Value::String("a\r\nb".to_owned()))]);
        let opts = CompileOptions::default().with_source_map(true);
        let result = compile_str_with_deps_opts(&source, None, Some(vars), opts).unwrap();
        assert_eq!(
            result.source_map.as_ref().unwrap().mappings,
            ";;;AAIA;CAAQ,gEAAgE;CAAQ"
        );
        assert_eq!(
            result.into_markdown().unwrap(),
            concat!(
                "---\nlabel: value\n---\na\n",
                "b0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdefa\nb\n"
            )
        );
    }

    fn stripped_for_test(raw: &str) -> Option<String> {
        let stripped: String = strip_reserved_keys(raw, RESERVED_OUTPUT_KEYS).collect();
        (!stripped.trim().is_empty()).then_some(stripped)
    }

    // ── strip_reserved_keys: type: mds variants ───────────────────────────────

    #[test]
    fn strip_reserved_keys_plain_value() {
        // Baseline: unquoted `type: mds` is stripped.
        let raw = "type: mds\nname: Alice\n";
        let result = stripped_for_test(raw);
        assert_eq!(result, Some("name: Alice\n".to_string()));
    }

    #[test]
    fn strip_reserved_keys_double_quoted() {
        // `type: "mds"` — double-quoted YAML string — must also be stripped.
        let raw = "type: \"mds\"\nname: Alice\n";
        let result = stripped_for_test(raw);
        assert_eq!(
            result,
            Some("name: Alice\n".to_string()),
            "double-quoted type:mds should be stripped, got: {result:?}"
        );
    }

    #[test]
    fn strip_reserved_keys_single_quoted() {
        // `type: 'mds'` — single-quoted YAML string — must also be stripped.
        let raw = "type: 'mds'\nname: Alice\n";
        let result = stripped_for_test(raw);
        assert_eq!(
            result,
            Some("name: Alice\n".to_string()),
            "single-quoted type:mds should be stripped, got: {result:?}"
        );
    }

    #[test]
    fn strip_reserved_keys_preserves_colons_in_plain_keys() {
        let raw = "imports:label: value\ntype:mds-x: y\nimports: [a]\n";
        assert_eq!(
            stripped_for_test(raw).as_deref(),
            Some("imports:label: value\ntype:mds-x: y\n"),
        );
    }

    #[test]
    fn strip_reserved_keys_preserves_unseparated_type_scalar() {
        let raw = "type:mds\n";
        assert_eq!(stripped_for_test(raw).as_deref(), Some(raw));
    }

    #[test]
    fn strip_reserved_keys_quoted_only_returns_none() {
        // Frontmatter with only a quoted `type: "mds"` should return None (empty after strip).
        let raw = "type: \"mds\"\n";
        let result = stripped_for_test(raw);
        assert_eq!(
            result, None,
            "frontmatter with only quoted type:mds should be None, got: {result:?}"
        );
    }

    #[test]
    fn strip_reserved_keys_indented_quoted_not_stripped() {
        // Indented `  type: "mds"` inside a nested mapping must NOT be stripped.
        let raw = "type: mds\nconfig:\n  type: \"mds\"\n  theme: dark\n";
        let result = stripped_for_test(raw);
        assert_eq!(
            result,
            Some("config:\n  type: \"mds\"\n  theme: dark\n".to_string()),
            "indented quoted type:mds should be preserved, got: {result:?}"
        );
    }

    #[test]
    fn indented_directives_is_a_reserved_output_key() {
        assert!(RESERVED_OUTPUT_KEYS
            .iter()
            .any(|key| key.name == "indented-directives"));
    }

    #[test]
    fn indented_directives_is_stripped_only_at_top_level() {
        let raw = "indented-directives: false # off\nconfig:\n  indented-directives: custom\n";
        assert_eq!(
            stripped_for_test(raw).as_deref(),
            Some("config:\n  indented-directives: custom\n"),
        );
    }

    // ── strip_reserved_keys: imports block stripping ──────────────────────────

    #[test]
    fn strip_imports_block() {
        // Multi-line `imports:` block with indented entries is fully stripped.
        let raw = "name: Alice\nimports:\n  - path: ./lib.mds\n    as: lib\ngreeting: hello\n";
        let result = stripped_for_test(raw);
        assert_eq!(
            result,
            Some("name: Alice\ngreeting: hello\n".to_string()),
            "imports block should be stripped, got: {result:?}"
        );
    }

    #[test]
    fn strip_imports_and_type_returns_none_when_empty() {
        // Only `type: mds` and `imports:` — nothing left after stripping → None.
        let raw = "type: mds\nimports:\n  - path: ./lib.mds\n";
        let result = stripped_for_test(raw);
        assert_eq!(
            result, None,
            "only reserved keys, should be None, got: {result:?}"
        );
    }

    #[test]
    fn strip_imports_flow_style() {
        // Inline (flow-style) `imports:` key on a single line with no children.
        // The key line itself is dropped; the next top-level key continues normally.
        let raw = "imports: []\nname: Bob\n";
        let result = stripped_for_test(raw);
        assert_eq!(
            result,
            Some("name: Bob\n".to_string()),
            "flow-style imports should be stripped, got: {result:?}"
        );
    }

    #[test]
    fn strip_preserves_nested_imports_key() {
        // An indented `imports:` key inside a nested mapping must NOT be stripped.
        let raw = "name: Alice\nconfig:\n  imports: true\n  theme: dark\n";
        let result = stripped_for_test(raw);
        assert_eq!(
            result,
            Some("name: Alice\nconfig:\n  imports: true\n  theme: dark\n".to_string()),
            "nested imports key should be preserved, got: {result:?}"
        );
    }

    #[test]
    fn strip_imports_block_with_blank_lines() {
        // Blank lines inside an `imports:` block must not leak into the output.
        // An empty line satisfies `!starts_with(' ')` so without an explicit guard
        // it would reset `in_imports_block` and allow the trailing `greeting:` to
        // be emitted — but only after the blank-line guard was added.
        let raw = "imports:\n  - path: ./a.mds\n\n  - path: ./b.mds\ngreeting: hello\n";
        let result = stripped_for_test(raw);
        assert_eq!(
            result,
            Some("greeting: hello\n".to_string()),
            "blank lines inside imports block must not leak; got: {result:?}"
        );
    }

    #[test]
    fn reserved_strip_keeps_comment_and_drops_the_rest_of_the_block() {
        let raw = "imports:\n  - ./a.mds\n# keep this\n \t\n  - ./b.mds\nname: World\n";
        assert_eq!(
            frontmatter_prefix(MarkdownFrontmatter::Standalone(raw)).as_deref(),
            Some("---\n# keep this\nname: World\n---\n"),
        );
    }

    #[test]
    fn reserved_strip_accepts_type_with_a_trailing_comment() {
        for value in ["mds # marker", "\"mds\"\t# marker", "'mds' # marker"] {
            let raw = format!("type: {value}\nname: World\n");
            assert_eq!(
                frontmatter_prefix(MarkdownFrontmatter::Standalone(&raw)).as_deref(),
                Some("---\nname: World\n---\n"),
                "value: {value}",
            );
        }
    }

    #[test]
    fn reserved_strip_preserves_kept_line_bytes() {
        let raw = "\n# keep  \nimports: []\nname: World  \n\n";
        assert_eq!(
            frontmatter_prefix(MarkdownFrontmatter::Standalone(raw)).as_deref(),
            Some("---\n\n# keep  \nname: World  \n\n---\n"),
        );
    }

    #[test]
    fn reserved_strip_keeps_field_after_yaml_line_break() {
        for separator in [char::from(0x85), '\u{2028}', '\u{2029}'] {
            for reserved in [
                "indented-directives: false # marker",
                "imports: []",
                "type: mds",
            ] {
                let raw = format!("{reserved}{separator}name: World\n");
                assert_eq!(
                    frontmatter_prefix(MarkdownFrontmatter::Standalone(&raw)).as_deref(),
                    Some("---\nname: World\n---\n"),
                );
            }
        }
    }

    #[test]
    fn reserved_strip_accepts_a_test_only_table_entry() {
        let raw = "extra:\n  note: hidden\nname: World\n";
        let mut keys = RESERVED_OUTPUT_KEYS.to_vec();
        keys.push(ReservedOutputKey {
            name: "extra",
            only_value: None,
            form_message: "write `extra:` at the start of a line",
        });
        assert_eq!(
            strip_reserved_keys(raw, &keys).collect::<String>(),
            "name: World\n"
        );
    }

    mod reserved_strip_proof {
        use super::*;

        #[test]
        fn reserved_strip_form_predicate_matches_only_fixed_messages() {
            for message in [
                lexer::FILE_KEY_FORM,
                "write `type:` at the start of a line",
                "write `imports:` at the start of a line",
                "write `indented-directives:` at the start of a line",
                "write reserved frontmatter keys at the start of a line",
            ] {
                assert!(is_frontmatter_form_message(message), "message: {message}");
            }
            assert!(!is_frontmatter_form_message("invalid YAML"));
        }

        fn prove(raw: &str, mem: &mut MemBudget) -> Result<(), MdsError> {
            let original = resolver::parse_frontmatter_yaml(raw).expect("valid original YAML");
            prove_reserved_strip(raw, original.as_mapping(), mem)
        }

        fn assert_flow_imports_form(raw: &str) {
            let original = resolver::parse_frontmatter_yaml(raw).unwrap();
            let mut expected = original.as_mapping().unwrap().clone();
            assert!(expected.remove("imports").is_some());
            let kept: String = strip_reserved_keys(raw, RESERVED_OUTPUT_KEYS).collect();
            let kept = resolver::parse_frontmatter_yaml(&kept).unwrap();
            assert_eq!(kept.as_mapping(), Some(&expected));

            let error = prove_reserved_strip(raw, original.as_mapping(), &mut MemBudget::default())
                .expect_err("flow mapping must not pass the reserved-key proof")
                .serialize();
            assert_eq!(error.code, "mds::yaml");
            assert_eq!(
                error.message,
                "YAML parse error: write `imports:` at the start of a line",
            );
        }

        #[test]
        fn reserved_strip_proof_refuses_flow_mapping() {
            assert_flow_imports_form("{ title: x,\nimports: [a.mds],\n}\n");
        }

        #[test]
        fn flow_frontmatter_refuses_imports_even_when_the_strip_matches() {
            assert_flow_imports_form("{ title: x,\nimports: [{path: ./fixture-marker.mds}],\n}\n");
        }

        #[test]
        fn reserved_strip_proof_refuses_flow_document_with_a_flow_mapping_key() {
            assert_flow_imports_form("{{a: 1}: x,\nimports: [a.mds],\n}\n");
        }

        #[test]
        fn reserved_strip_proof_refuses_non_mapping_when_a_line_is_dropped() {
            let raw = "[a,\nimports: b,\nc]\n";
            let original = resolver::parse_frontmatter_yaml(raw).unwrap();
            assert!(original.is_sequence());
            let kept: String = strip_reserved_keys(raw, RESERVED_OUTPUT_KEYS).collect();
            assert_eq!(kept, "[a,\nc]\n");
            let error = prove_reserved_strip(raw, original.as_mapping(), &mut MemBudget::default())
                .expect_err("original YAML is not a mapping and the strip drops one line")
                .serialize();
            assert_eq!(error.code, "mds::yaml");
            assert_eq!(
                error.message,
                "YAML parse error: write reserved frontmatter keys at the start of a line",
            );
        }

        #[test]
        fn reserved_strip_proof_refuses_tagged_flow_mapping() {
            assert_flow_imports_form("\n# Comment\n!!map { title: x,\nimports: [a.mds],\n}\n");
        }

        #[test]
        fn reserved_strip_proof_refuses_anchored_flow_mapping() {
            assert_flow_imports_form("&a { title: x,\nimports: [a.mds],\n}\n");
        }

        #[test]
        fn reserved_strip_proof_refuses_flow_mapping_after_document_start() {
            assert_flow_imports_form("%YAML 1.1\n--- &a !!map { title: x,\nimports: [a.mds],\n}\n");
        }

        #[test]
        fn reserved_strip_proof_accepts_a_comment_as_the_only_kept_line() {
            let mut mem = MemBudget::default();
            mem.charge(Part::Temp, Some(1)).unwrap();
            let before = mem;
            let raw = "imports:\n# keep\n  - ./a.mds\n";
            assert!(prove(raw, &mut mem).is_ok());
            assert_eq!(mem, before);
        }

        #[test]
        fn reserved_strip_proof_skips_parse_without_reserved_keys_or_dropped_lines() {
            let mut mem = MemBudget::default();
            mem.headroom = 0;
            assert!(prove("{type: post, note: ok}\n", &mut mem).is_ok());
        }

        #[test]
        fn reserved_strip_proof_reports_first_listed_key_that_differs() {
            let raw = "'imports': [private-marker]\n\"type\": mds\n";
            let error = prove(raw, &mut MemBudget::default())
                .expect_err("reserved keys remain after the strip")
                .serialize();
            assert_eq!(error.code, "mds::yaml");
            assert_eq!(
                error.message,
                "YAML parse error: write `type:` at the start of a line",
            );
        }

        #[test]
        fn reserved_strip_proof_uses_form_message_for_a_yaml_parse_error() {
            let raw = "imports: &shared [private-marker]\nnote: *shared\n";
            let mut mem = MemBudget::default();
            mem.charge(Part::Temp, Some(1)).unwrap();
            let before = mem;
            let error = prove(raw, &mut mem)
                .expect_err("kept alias has no anchor")
                .serialize();
            assert_eq!(error.code, "mds::yaml");
            assert_eq!(
                error.message,
                "YAML parse error: write `imports:` at the start of a line",
            );
            assert_eq!(mem, before);
        }

        #[test]
        fn reserved_strip_proof_uses_generic_message_if_no_listed_key_differs() {
            let raw = "note: 'before\nimports: []\nafter'\n";
            let error = prove(raw, &mut MemBudget::default())
                .expect_err("the strip drops text that is not a reserved key")
                .serialize();
            assert_eq!(error.code, "mds::yaml");
            assert_eq!(
                error.message,
                "YAML parse error: write reserved frontmatter keys at the start of a line",
            );
        }

        #[test]
        fn reserved_strip_proof_preserves_the_resource_limit_and_temp_mark() {
            let raw = "imports: []\nnote: retained value\n";
            let mut mem = MemBudget::default();
            mem.charge(Part::Temp, Some(1)).unwrap();
            // There is room for the stripped text, but not for its parsed tree.
            mem.headroom = 1 + "note: retained value\n".len();
            let before = mem;
            let error = prove(raw, &mut mem).expect_err("proof parse exceeds available memory");
            assert_eq!(error.serialize().code, "mds::resource_limit");
            assert_eq!(mem, before);
        }
    }

    // ── scan_imports: frontmatter imports paths ───────────────────────────────

    /// #162: a frontmatter alias-fan-out bomb must make `scan_imports` fail closed with a
    /// resource limit rather than silently return only body imports.
    #[test]
    fn scan_imports_frontmatter_bomb_propagates_resource_limit() {
        let xs = vec!["x"; 1000].join(", ");
        let refs = vec!["*a"; 400].join(", ");
        let source = format!("---\na: &a [{xs}]\nb: [{refs}]\n---\nHi\n");
        let r = scan_imports(&source);
        assert!(
            matches!(r, Err(crate::MdsError::ResourceLimit { .. })),
            "frontmatter bomb must propagate a resource limit, got {r:?}"
        );
    }

    /// A plain frontmatter YAML syntax error stays best-effort: `scan_imports` swallows it
    /// and still returns the body imports.
    #[test]
    fn scan_imports_frontmatter_syntax_error_is_lenient() {
        let source = concat!(
            "---\n",
            "imports: [\n", // malformed YAML — never closes
            "---\n",
            "@import \"./x.mds\"\n",
            "Hi\n",
        );
        let paths = scan_imports(source).expect("syntax error in FM must be swallowed");
        assert_eq!(paths, vec!["./x.mds".to_string()]);
    }

    /// The data entries of one module at the cap give one record each. A declaration
    /// error, one entry past the cap included, leaves out the data records of the
    /// module and keeps its module records. The compile refuses that module before any
    /// read, with the module name, which a scan of source text does not know.
    #[test]
    fn scan_import_records_leave_data_declaration_errors_to_the_compile() {
        let source = |count: usize, extra: &str| {
            let entries: String = (0..count)
                .map(|i| format!("  e{i}: ./d{i}.json\n"))
                .collect();
            format!("---\ndata:\n{entries}{extra}---\n@import \"./m.mds\" as m\n")
        };
        let kinds = |source: &str| -> Vec<ImportKind> {
            scan_import_records(source, ResolveAs::Standalone)
                .expect("the source scans")
                .into_iter()
                .map(|record| record.kind)
                .collect()
        };
        let compile = |source: String| {
            compile_virtual_collecting_warnings(
                HashMap::from([("main.mds".into(), source), ("m.mds".into(), "M\n".into())]),
                "main.mds",
                None,
            )
            .expect_err("the compile reports the declaration error")
            .serialize()
        };
        let cap = limits::MAX_DATA_ENTRIES_PER_MODULE;
        let at_cap = kinds(&source(cap, ""));
        assert_eq!(at_cap.len(), 1 + cap);
        assert_eq!(
            at_cap.iter().filter(|&&k| k == ImportKind::Data).count(),
            cap
        );
        assert_eq!(scan_imports(&source(cap, "")).unwrap(), ["./m.mds"]);

        let over = source(cap + 1, "");
        assert_eq!(kinds(&over), [ImportKind::Import]);
        assert_eq!(scan_imports(&over).unwrap(), ["./m.mds"]);
        let error = compile(over);
        assert_eq!(error.code, "mds::resource_limit");
        assert!(
            error
                .message
                .contains("\"main.mds\": too many data entries"),
            "{error:?}"
        );
        for invalid in ["  prompt: ./p.json\n", "  bad: plain\n"] {
            let source = source(2, invalid);
            assert_eq!(kinds(&source), [ImportKind::Import], "{invalid}");
            assert_eq!(compile(source).code, "mds::data");
        }
    }

    #[test]
    fn scan_imports_fm_alias() {
        let source = concat!(
            "---\n",
            "imports:\n",
            "  - path: ./lib.mds\n",
            "    as: lib\n",
            "---\n",
            "Hello!\n",
        );
        let paths = scan_imports(source).expect("should succeed");
        assert_eq!(paths, vec!["./lib.mds".to_string()]);
    }

    #[test]
    fn scan_imports_fm_and_body() {
        // Frontmatter paths must appear BEFORE body paths.
        let source = concat!(
            "---\n",
            "imports:\n",
            "  - path: ./fm_lib.mds\n",
            "---\n",
            "@import \"./body_lib.mds\"\n",
            "Hello!\n",
        );
        let paths = scan_imports(source).expect("should succeed");
        assert_eq!(
            paths,
            vec!["./fm_lib.mds".to_string(), "./body_lib.mds".to_string()]
        );
    }

    #[test]
    fn scan_imports_extends_before_fm_and_body() {
        // A2: the @extends base path must appear FIRST — before frontmatter imports
        // AND before body imports — so a dependency scanner sees the base as the
        // leading dependency. Exercises the ordering branch with all three present.
        // scan_imports is a static parse-only scan (no child-only-blocks enforcement),
        // so a top-level @import alongside @extends exercises the ordering directly.
        let source = concat!(
            "---\n",
            "imports:\n",
            "  - path: ./fm_lib.mds\n",
            "---\n",
            "@extends \"./base.mds\"\n",
            "@import \"./body_lib.mds\"\n",
            "Hello!\n",
        );
        let paths = scan_imports(source).expect("should succeed");
        assert_eq!(
            paths,
            vec![
                "./base.mds".to_string(),
                "./fm_lib.mds".to_string(),
                "./body_lib.mds".to_string(),
            ],
            "A2: extends path must precede frontmatter and body imports"
        );
    }

    #[test]
    fn scan_imports_fm_dedup() {
        // Same path in frontmatter and body → deduplicated, fm path wins (first insertion).
        let source = concat!(
            "---\n",
            "imports:\n",
            "  - path: ./lib.mds\n",
            "---\n",
            "@import \"./lib.mds\"\n",
            "Hello!\n",
        );
        let paths = scan_imports(source).expect("should succeed");
        assert_eq!(paths, vec!["./lib.mds".to_string()]);
    }

    #[test]
    fn scan_imports_fm_all_forms() {
        // All three frontmatter import forms return their paths.
        let source = concat!(
            "---\n",
            "imports:\n",
            "  - path: ./a.mds\n",
            "    as: a\n",
            "  - path: ./b.mds\n",
            "  - path: ./c.mds\n",
            "    names: [f]\n",
            "---\n",
            "Hello!\n",
        );
        let paths = scan_imports(source).expect("should succeed");
        assert_eq!(
            paths,
            vec![
                "./a.mds".to_string(),
                "./b.mds".to_string(),
                "./c.mds".to_string(),
            ]
        );
    }

    // ── load_vars_str: size limit ─────────────────────────────────────────────

    #[test]
    fn load_vars_str_rejects_oversized_input() {
        // Construct a string that exceeds MAX_FILE_SIZE (10 MB).
        let oversized = "x".repeat((MAX_FILE_SIZE as usize) + 1);
        let err = load_vars_str(&oversized).expect_err("expected error for oversized input");
        let msg = err.to_string();
        assert!(
            msg.contains("exceeds maximum size"),
            "error message should mention size limit, got: {msg}"
        );
    }

    #[test]
    fn load_vars_str_accepts_valid_json_within_limit() {
        let json = r#"{"name": "World", "count": 42}"#;
        let vars = load_vars_str(json).expect("valid JSON within size limit should succeed");
        assert_eq!(vars.len(), 2);
    }

    // ── load_vars_str_reporting_duplicates (#326) ─────────────────────────────

    #[test]
    fn load_vars_str_reporting_duplicates_flat_duplicate() {
        let loaded = load_vars_str_reporting_duplicates(r#"{"x": 1, "x": 2}"#)
            .expect("should load duplicate-key vars");
        assert_eq!(loaded.duplicate_keys, vec!["x".to_string()]);
        assert_eq!(loaded.vars.get("x"), Some(&Value::Number(2.0)));
    }

    /// Positive control (PF-013): a clean document reports no duplicates.
    #[test]
    fn load_vars_str_reporting_duplicates_clean_input_reports_none() {
        let loaded = load_vars_str_reporting_duplicates(r#"{"name": "World", "count": 42}"#)
            .expect("should load clean vars");
        assert!(
            loaded.duplicate_keys.is_empty(),
            "expected no duplicates, got {:?}",
            loaded.duplicate_keys
        );
        assert_eq!(loaded.duplicate_keys_omitted, 0);
    }

    #[test]
    fn load_vars_str_reporting_duplicates_nested_and_array_paths() {
        let loaded =
            load_vars_str_reporting_duplicates(r#"{"x":{"a":1,"a":2},"y":[{"b":1,"b":2}]}"#)
                .expect("should load duplicate-key vars");
        assert_eq!(
            loaded.duplicate_keys,
            vec!["x.a".to_string(), "y[0].b".to_string()]
        );
    }

    /// Non-vacuity: `vars` matches `load_vars_str` on a 9-key fixture with no
    /// duplicates — the reporting variant must not silently drop or reorder keys.
    #[test]
    fn load_vars_str_reporting_duplicates_vars_matches_load_vars_str() {
        let json = r#"{"nul":null,"t":true,"f":false,"neg":-1,"big":18446744073709551615,"flt":1.5e300,"s":"a\nbA","arr":[],"obj":{}}"#;
        let loaded =
            load_vars_str_reporting_duplicates(json).expect("should load the all-types fixture");
        let plain = load_vars_str(json).expect("should load via the plain API too");
        assert_eq!(loaded.vars, plain);
        assert_eq!(loaded.vars.len(), 9, "expected 9 top-level keys");
    }

    #[test]
    fn load_vars_str_reporting_duplicates_rejects_oversized_input() {
        let oversized = "x".repeat((MAX_FILE_SIZE as usize) + 1);
        let err = load_vars_str_reporting_duplicates(&oversized)
            .expect_err("expected error for oversized input");
        assert!(
            err.to_string().contains("exceeds maximum size"),
            "error message should mention size limit, got: {err}"
        );
    }

    #[test]
    fn load_vars_str_reporting_duplicates_rejects_non_object() {
        let err = load_vars_str_reporting_duplicates("[1,2,3]")
            .expect_err("expected error for non-object JSON");
        assert!(
            err.to_string().contains("vars must be a JSON object"),
            "got: {err}"
        );
    }

    #[test]
    fn load_vars_str_reporting_duplicates_rejects_malformed_json() {
        let err = load_vars_str_reporting_duplicates("not json")
            .expect_err("expected error for malformed JSON");
        assert!(err.to_string().contains("JSON"), "got: {err}");
    }

    #[test]
    fn load_vars_str_reporting_duplicates_omitted_counter_surfaces() {
        let mut json = String::from("{");
        for i in 0..1_003usize {
            if i > 0 {
                json.push(',');
            }
            json.push_str(&format!(r#""k{i}":0,"k{i}":1"#));
        }
        json.push('}');
        let loaded = load_vars_str_reporting_duplicates(&json)
            .expect("should load the 1003-duplicate fixture");
        assert_eq!(loaded.duplicate_keys.len(), 1_000);
        assert_eq!(loaded.duplicate_keys_omitted, 3);
    }

    // ── load_vars_file_reporting_duplicates (#326) ────────────────────────────

    #[test]
    fn load_vars_file_reporting_duplicates_flat_duplicate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vars.json");
        std::fs::write(&path, r#"{"x": 1, "x": 2}"#).unwrap();
        let loaded =
            load_vars_file_reporting_duplicates(&path).expect("should load duplicate-key vars");
        assert_eq!(loaded.duplicate_keys, vec!["x".to_string()]);
        assert_eq!(loaded.vars.get("x"), Some(&Value::Number(2.0)));
    }

    /// Positive control (PF-013): a clean vars file reports no duplicates.
    #[test]
    fn load_vars_file_reporting_duplicates_clean_input_reports_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vars.json");
        std::fs::write(&path, r#"{"name": "World", "count": 42}"#).unwrap();
        let loaded = load_vars_file_reporting_duplicates(&path).expect("should load clean vars");
        assert!(
            loaded.duplicate_keys.is_empty(),
            "expected no duplicates, got {:?}",
            loaded.duplicate_keys
        );
        assert_eq!(loaded.duplicate_keys_omitted, 0);
    }

    #[test]
    fn load_vars_file_reporting_duplicates_nested_and_array_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vars.json");
        std::fs::write(&path, r#"{"x":{"a":1,"a":2},"y":[{"b":1,"b":2}]}"#).unwrap();
        let loaded =
            load_vars_file_reporting_duplicates(&path).expect("should load duplicate-key vars");
        assert_eq!(
            loaded.duplicate_keys,
            vec!["x.a".to_string(), "y[0].b".to_string()]
        );
    }

    #[test]
    fn load_vars_file_reporting_duplicates_rejects_oversized_input() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vars.json");
        let oversized = "x".repeat((MAX_FILE_SIZE as usize) + 1);
        std::fs::write(&path, oversized).unwrap();
        let err = load_vars_file_reporting_duplicates(&path)
            .expect_err("expected error for oversized input");
        let msg = err.to_string();
        assert!(msg.contains("vars file exceeds maximum size"), "got: {msg}");
    }

    #[test]
    fn load_vars_file_reporting_duplicates_rejects_non_object() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vars.json");
        std::fs::write(&path, "[1,2,3]").unwrap();
        let err = load_vars_file_reporting_duplicates(&path)
            .expect_err("expected error for non-object JSON");
        let msg = err.to_string();
        assert!(msg.contains("invalid vars file"), "got: {msg}");
        assert!(
            msg.contains("top-level value is not a JSON object"),
            "got: {msg}"
        );
    }

    #[test]
    fn load_vars_file_reporting_duplicates_rejects_malformed_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vars.json");
        std::fs::write(&path, "not json").unwrap();
        let err = load_vars_file_reporting_duplicates(&path)
            .expect_err("expected error for malformed JSON");
        let msg = err.to_string();
        assert!(msg.contains("invalid vars file"), "got: {msg}");
        assert!(
            msg.contains(&path.display().to_string()),
            "error should name the vars file path, got: {msg}"
        );
    }

    #[test]
    fn load_vars_file_reporting_duplicates_omitted_counter_surfaces() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vars.json");
        let mut json = String::from("{");
        for i in 0..1_003usize {
            if i > 0 {
                json.push(',');
            }
            json.push_str(&format!(r#""k{i}":0,"k{i}":1"#));
        }
        json.push('}');
        std::fs::write(&path, json).unwrap();
        let loaded = load_vars_file_reporting_duplicates(&path)
            .expect("should load the 1003-duplicate fixture");
        assert_eq!(loaded.duplicate_keys.len(), 1_000);
        assert_eq!(loaded.duplicate_keys_omitted, 3);
    }

    /// Mirrors `security.rs:400-422` (mds-cli): the same symlink guard applies to
    /// the reporting variant, not just the pre-existing `load_vars_file`.
    #[test]
    fn load_vars_file_reporting_duplicates_rejects_symlinked_path() {
        let dir = tempfile::tempdir().unwrap();
        let real_vars = dir.path().join("real_vars.json");
        std::fs::write(&real_vars, r#"{"name": "Alice"}"#).unwrap();
        let link_vars = dir.path().join("link_vars.json");
        if !make_symlink(&real_vars, &link_vars) {
            return;
        }

        let result = load_vars_file_reporting_duplicates(&link_vars);
        assert!(
            result.is_err(),
            "load_vars_file_reporting_duplicates must reject a symlinked vars path"
        );
        let err = format!("{}", result.unwrap_err());
        assert!(
            err.contains("symlink") || err.contains("not allowed"),
            "error must mention symlink restriction; got: {err}"
        );
    }

    /// `load_vars_file` must stay a silent, no-frills wrapper: same map as the
    /// reporting variant, and it exposes nothing else (no duplicate info).
    #[test]
    fn load_vars_file_is_a_silent_wrapper_over_the_reporting_variant() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vars.json");
        std::fs::write(&path, r#"{"x": 1, "x": 2}"#).unwrap();

        let plain = load_vars_file(&path).expect("load_vars_file should succeed");
        let loaded =
            load_vars_file_reporting_duplicates(&path).expect("reporting variant should succeed");
        assert_eq!(plain, loaded.vars);
    }

    // ── scan_imports tests ────────────────────────────────────────────────────

    #[test]
    fn scan_imports_empty_source() {
        let paths = scan_imports("").expect("empty source should succeed");
        assert!(paths.is_empty(), "expected no paths, got: {paths:?}");
    }

    #[test]
    fn scan_imports_merge_import() {
        let paths = scan_imports("@import \"./foo.mds\"\n").expect("merge import should succeed");
        assert_eq!(paths, vec!["./foo.mds".to_string()]);
    }

    #[test]
    fn scan_imports_selective_import() {
        let paths = scan_imports("@import { a, b } from \"./bar.mds\"\n")
            .expect("selective import should succeed");
        assert_eq!(paths, vec!["./bar.mds".to_string()]);
    }

    #[test]
    fn scan_imports_alias_import() {
        let paths =
            scan_imports("@import \"./baz.mds\" as utils\n").expect("alias import should succeed");
        assert_eq!(paths, vec!["./baz.mds".to_string()]);
    }

    #[test]
    fn scan_imports_reexport_directive() {
        let paths =
            scan_imports("@export greet from \"./lib.mds\"\n").expect("re-export should succeed");
        assert_eq!(paths, vec!["./lib.mds".to_string()]);
    }

    #[test]
    fn scan_imports_wildcard_export() {
        let paths =
            scan_imports("@export * from \"./lib.mds\"\n").expect("wildcard export should succeed");
        assert_eq!(paths, vec!["./lib.mds".to_string()]);
    }

    #[test]
    fn scan_imports_named_export_no_path() {
        let paths =
            scan_imports("@export greeting\n").expect("named export without path should succeed");
        assert!(
            paths.is_empty(),
            "named export has no path, expected empty, got: {paths:?}"
        );
    }

    #[test]
    fn scan_imports_deduplication() {
        let source = "@import \"./foo.mds\"\n@import \"./foo.mds\"\n";
        let paths = scan_imports(source).expect("deduplication test should succeed");
        assert_eq!(
            paths,
            vec!["./foo.mds".to_string()],
            "duplicate paths should be deduplicated"
        );
    }

    #[test]
    fn scan_imports_mixed_directives_in_order() {
        let source = concat!(
            "@import \"./a.mds\" as a\n",
            "@import { foo } from \"./b.mds\"\n",
            "@export bar from \"./c.mds\"\n",
            "@export * from \"./d.mds\"\n",
            "@export localFn\n",
        );
        let paths = scan_imports(source).expect("mixed directives should succeed");
        assert_eq!(
            paths,
            vec![
                "./a.mds".to_string(),
                "./b.mds".to_string(),
                "./c.mds".to_string(),
                "./d.mds".to_string(),
            ]
        );
    }

    #[test]
    fn scan_imports_plain_text_no_imports() {
        let paths = scan_imports("Hello World!\n").expect("plain text should succeed");
        assert!(
            paths.is_empty(),
            "plain text has no imports, got: {paths:?}"
        );
    }

    #[test]
    fn scan_imports_syntax_error() {
        // Unclosed interpolation — lexer/parser should return an error.
        let result = scan_imports("Hello {{name\n");
        assert!(result.is_err(), "expected error for malformed source");
    }

    // ── scan_import_records (#414) ────────────────────────────────────────────

    #[test]
    fn scan_import_records_classifies_each_import_form() {
        use ast::{ExportDirective, ImportDirective, Node};

        // Use no wildcard. A new variant must get a classification before tests can compile.
        fn import_kind(node: &Node) -> Option<ImportKind> {
            match node {
                Node::Import(
                    ImportDirective::Alias { .. }
                    | ImportDirective::Merge { .. }
                    | ImportDirective::Selective { .. },
                ) => Some(ImportKind::Import),
                Node::Export(
                    ExportDirective::ReExport { .. } | ExportDirective::Wildcard { .. },
                ) => Some(ImportKind::ExportFrom),
                Node::Text(_)
                | Node::Interpolation(_)
                | Node::EscapedBrace { .. }
                | Node::If(_)
                | Node::For(_)
                | Node::Define(_)
                | Node::Export(ExportDirective::Named { .. })
                | Node::Include(_)
                | Node::Message(_)
                | Node::Block(_) => None,
            }
        }

        let body = concat!(
            "@import \"./alias.mds\" as a\n",
            "@import \"./merge.mds\"\n",
            "@import { x } from \"./selective.mds\"\n",
            "@export x from \"./reexport.mds\"\n",
            "@export * from \"./wildcard.mds\"\n",
            "@export x\n",
            "@include a\n",
        );
        let tokens = lexer::tokenize(body, "").expect("the fixture tokenizes");
        let module = parser::parse_with_ctx(&tokens, "", body).expect("the fixture parses");
        let ast::Module {
            frontmatter: _,
            extends: _,
            body: nodes,
        } = module;
        let source = format!(
            "---\nimports: [{{path: ./fm.mds, as: fm}}]\n---\n@extends \"./base.mds\"\n{body}"
        );
        let kinds: Vec<_> = scan_import_records(&source, ResolveAs::Standalone)
            .expect("the fixture scans")
            .into_iter()
            .map(|record| record.kind)
            .collect();
        assert_eq!(
            kinds,
            [ImportKind::Extends, ImportKind::Frontmatter]
                .into_iter()
                .chain(nodes.iter().filter_map(import_kind))
                .collect::<Vec<_>>()
        );
    }

    /// The error the resolver reports when `main.mds`'s import of a missing module
    /// fails, `main.mds` holding `source` beside `others`.
    fn missing_import_error(source: &str, others: &[(&str, &str)]) -> SerializedError {
        let mut modules: HashMap<String, String> = others
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        modules.insert("main.mds".to_owned(), source.to_owned());
        compile_virtual_collecting_warnings(modules, "main.mds", None)
            .expect_err("the import of missing.mds must fail")
            .serialize()
    }

    /// The record of `path` among `source`'s import records.
    fn record_of(source: &str, path: &str) -> ImportRecord {
        scan_import_records(source, ResolveAs::Standalone)
            .expect("the source parses")
            .into_iter()
            .find(|r| r.path == path)
            .unwrap_or_else(|| panic!("no record of {path}"))
    }

    /// A record carries exactly the context the resolver adds to an error resolving its
    /// path: a directive its span — multi-byte text, CRLF line ends and a byte-order
    /// mark before it included — a frontmatter import its index. Each row is judged
    /// against the resolver's own error.
    #[test]
    fn scan_import_records_carry_the_context_the_resolver_adds() {
        let bom = char::from_u32(0xfeff).expect("U+FEFF is a char");
        let spanned = [
            (
                ImportKind::Import,
                "---\ntitle: \"h\u{e9}llo \u{2014} w\u{f6}rld\"\n---\r\ncaf\u{e9}\r\n@import \"./missing.mds\" as m\r\nhi\n".to_owned(),
            ),
            // A directive starts its line: a byte-order mark opens a text line.
            (ImportKind::Import, format!("{bom}hi\n@import \"./missing.mds\"\n")),
            (
                ImportKind::Import,
                "\u{fc}n\u{ef}\n@import { a } from \"./missing.mds\"\n".to_owned(),
            ),
            (
                ImportKind::Extends,
                "---\nx: \u{e9}\n---\n@extends \"./missing.mds\"\n".to_owned(),
            ),
        ];
        for (kind, source) in &spanned {
            let err = missing_import_error(source, &[]);
            let record = record_of(source, "./missing.mds");
            assert_eq!(record.kind, *kind, "{source:?}");
            assert_eq!(record.frontmatter_index, None, "{source:?}");
            let span = err
                .span
                .clone()
                .expect("the resolver gives the error a span");
            // Non-vacuity: the span is the directive's line, past the multi-byte text.
            assert!(span.offset > 0 && span.length > 0, "{err:?}");
            assert_eq!(record.span, Some(span), "{source:?}");
        }

        let frontmatter =
            "---\nimports:\n  - path: ./ok.mds\n    as: o\n  - path: ./missing.mds\n    as: m\n---\nhi\n";
        let err = missing_import_error(frontmatter, &[("ok.mds", "OK\n")]);
        assert_eq!(err.code, "mds::import");
        assert!(
            err.message.ends_with("(in frontmatter imports[1])"),
            "{err:?}"
        );
        assert_eq!(err.span, None);
        let record = record_of(frontmatter, "./missing.mds");
        assert_eq!(record.kind, ImportKind::Frontmatter);
        assert_eq!(record.frontmatter_index, Some(1));
        assert_eq!(record.span, None);

        for source in [
            "@export x from \"./missing.mds\"\n",
            "@export * from \"./missing.mds\"\n",
        ] {
            let err = missing_import_error(source, &[]);
            assert_eq!(err.code, "mds::module_not_found", "{err:?}");
            let span = err.span.expect("a re-export points at its directive");
            assert_eq!((span.offset, span.length), (0, source.trim_end().len()));
            let record = record_of(source, "./missing.mds");
            assert_eq!(record.kind, ImportKind::ExportFrom);
            assert_eq!(record.frontmatter_index, None);
            assert_eq!(record.span, Some(span), "{source:?}");
        }
    }

    /// Every directive of a module gets its own span: with each import in turn the
    /// missing one, the resolver's error points where that import's record does.
    #[test]
    fn scan_import_records_span_every_directive_of_a_module() {
        let names = ["a", "b\u{e9}", "c", "d"];
        let source: String = names
            .iter()
            .enumerate()
            .map(|(i, n)| format!("t\u{2014}{n}\n@import \"./{n}.mds\" as m{i}\n"))
            .collect::<String>()
            + "hi\n";
        let records = scan_import_records(&source, ResolveAs::Standalone).expect("parses");
        assert_eq!(records.len(), names.len());
        for (missing, record) in names.iter().zip(&records) {
            // Every module but `missing` is present.
            let mut modules: HashMap<String, String> = names
                .iter()
                .filter(|n| *n != missing)
                .map(|n| (format!("{n}.mds"), "x\n".to_owned()))
                .collect();
            modules.insert("main.mds".to_owned(), source.clone());
            let err = compile_virtual_collecting_warnings(modules, "main.mds", None)
                .expect_err("one import is missing")
                .serialize();
            assert_eq!(err.code, "mds::module_not_found", "{err:?}");
            assert_eq!(record.path, format!("./{missing}.mds"));
            assert!(err.span.is_some(), "{err:?}");
            assert_eq!(err.span, record.span, "{missing}");
        }
    }

    /// A path the imports write more than once is recorded once, where it is first
    /// written — the writing the resolver meets first. The `@extends` base is recorded
    /// on its own, even when an import names it too: before the imports for a module
    /// compiled for itself, after them for one reached as a base. `scan_imports` lists
    /// each path once, in the standalone order.
    #[test]
    fn scan_import_records_keep_a_path_where_it_is_first_written() {
        let kinds_of = |source: &str, resolve_as| -> Vec<(String, ImportKind)> {
            scan_import_records(source, resolve_as)
                .expect("parses")
                .into_iter()
                .map(|r| (r.path, r.kind))
                .collect()
        };
        let row = |path: &str, kind| (path.to_owned(), kind);

        let source =
            "---\nimports:\n  - path: ./a.mds\n  - path: ./b.mds\n---\n@extends \"./b.mds\"\n";
        assert_eq!(
            kinds_of(source, ResolveAs::Standalone),
            [
                row("./b.mds", ImportKind::Extends),
                row("./a.mds", ImportKind::Frontmatter),
                row("./b.mds", ImportKind::Frontmatter),
            ]
        );
        assert_eq!(
            kinds_of(source, ResolveAs::Base),
            [
                row("./a.mds", ImportKind::Frontmatter),
                row("./b.mds", ImportKind::Frontmatter),
                row("./b.mds", ImportKind::Extends),
            ]
        );
        assert_eq!(
            scan_imports(source).expect("parses"),
            ["./b.mds".to_owned(), "./a.mds".to_owned()]
        );

        // No `@extends`: both orders are the imports' own.
        let source = "---\nimports:\n  - path: ./a.mds\n---\n@import \"./a.mds\" as a\n@export x from \"./c.mds\"\n@import \"./c.mds\" as c\n";
        for resolve_as in [ResolveAs::Standalone, ResolveAs::Base] {
            let records = scan_import_records(source, resolve_as).expect("parses");
            let kinds: Vec<(&str, ImportKind, Option<usize>)> = records
                .iter()
                .map(|r| (r.path.as_str(), r.kind, r.frontmatter_index))
                .collect();
            assert_eq!(
                kinds,
                [
                    ("./a.mds", ImportKind::Frontmatter, Some(0)),
                    ("./c.mds", ImportKind::ExportFrom, None),
                ],
                "{resolve_as:?}"
            );
            assert_eq!(records[0].span, None, "the frontmatter import has no span");
            let span = records[1]
                .span
                .as_ref()
                .expect("the first re-export has a span");
            assert_eq!(
                (span.offset, span.length),
                (
                    source.find("@export").unwrap(),
                    "@export x from \"./c.mds\"".len()
                )
            );
        }
        assert_eq!(
            scan_imports(source).expect("parses"),
            ["./a.mds".to_owned(), "./c.mds".to_owned()]
        );
    }

    /// A template's records are in the order the resolver resolves its imports, whether
    /// it is compiled for itself or reached as the `@extends` base of another: with the
    /// modules of the records before one present and that one missing, the resolver's
    /// error names that record's path, and no later one.
    #[test]
    fn scan_import_records_list_imports_in_the_order_the_resolver_resolves_them() {
        let fm = "---\nimports:\n  - path: ./f.mds\n    as: f\n---\n";
        // Compiled for itself, an extending template holds nothing but blocks besides its
        // `@extends`: its base is resolved first, then its frontmatter imports.
        let standalone = format!("{fm}@extends \"./x.mds\"\n");
        // Reached as a base, its frontmatter and body imports are resolved before its own
        // base.
        let base = format!("{fm}@extends \"./x.mds\"\n@import \"./i.mds\" as i\n");
        let rows = [
            (ResolveAs::Standalone, standalone, None),
            (ResolveAs::Base, base, Some("@extends \"./base.mds\"\n")),
        ];
        for (resolve_as, source, child) in rows {
            let records = scan_import_records(&source, resolve_as).expect("parses");
            let paths: Vec<&str> = records.iter().map(|r| r.path.as_str()).collect();
            // The two orders differ in where the base falls; the loop below holds the
            // resolver to each.
            let expected: &[&str] = match resolve_as {
                ResolveAs::Standalone => &["./x.mds", "./f.mds"],
                ResolveAs::Base => &["./f.mds", "./i.mds", "./x.mds"],
            };
            assert_eq!(paths, expected, "{resolve_as:?}");
            // Each module's key, which the resolver's error names it by.
            let keys: Vec<&str> = paths.iter().map(|p| p.trim_start_matches("./")).collect();
            for (k, missing) in keys.iter().enumerate() {
                let mut modules: HashMap<String, String> = keys[..k]
                    .iter()
                    .map(|key| ((*key).to_owned(), "M\n".to_owned()))
                    .collect();
                modules.insert("base.mds".to_owned(), source.clone());
                let entry = match child {
                    Some(child) => {
                        modules.insert("child.mds".to_owned(), child.to_owned());
                        "child.mds"
                    }
                    None => "base.mds",
                };
                let err = compile_virtual_collecting_warnings(modules, entry, None)
                    .expect_err("a module is missing")
                    .serialize();
                assert!(
                    err.message.contains(missing),
                    "{resolve_as:?} {missing}: {err:?}"
                );
                for later in &keys[k + 1..] {
                    assert!(
                        !err.message.contains(later),
                        "{resolve_as:?} {missing}: {err:?}"
                    );
                }
            }
        }
    }

    // ── VirtualFs aliases through compile, check and lint (#414) ─────────────

    /// With aliases, a module reached under another spelling is the module its alias
    /// names: dependencies, source-map sources and a cycle's text name each module by
    /// its own key, whatever spelling an import used.
    #[test]
    fn virtual_fs_aliases_name_each_module_by_its_own_key() {
        let owned = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        };
        let modules = owned(&[
            (
                "main.mds",
                "@import \"./Header.mds\" as a\n@import \"./SUB/Footer.mds\" as f\n{{a.hi()}}{{f.bye()}}\n",
            ),
            ("header.mds", "@define hi():\nHi\n@end\n"),
            (
                "sub/footer.mds",
                "@import \"../HEADER.mds\" as h\n@define bye():\n{{h.hi()}} bye\n@end\n",
            ),
        ]);
        let aliases = owned(&[
            ("Header.mds", "header.mds"),
            ("HEADER.mds", "header.mds"),
            ("SUB/Footer.mds", "sub/footer.mds"),
        ]);
        let fs = || {
            VirtualFs::new(modules.clone())
                .with_aliases(aliases.clone())
                .expect("valid aliases")
        };
        let result = compile_virtual_fs(
            fs(),
            "main.mds",
            None,
            CompileOptions::default().with_source_map(true),
        )
        .expect("compiles");
        assert_eq!(result.dependencies, ["header.mds", "sub/footer.mds"]);
        assert_eq!(
            result.source_map.as_ref().expect("a source map").sources,
            ["main.mds", "header.mds", "sub/footer.mds"]
        );
        assert_eq!(result.into_markdown().unwrap(), "HiHi bye\n");
        check_virtual_fs(fs(), "main.mds", None).expect("checks");
        lint_virtual_fs(fs(), "main.mds", None, &LintConfig::default()).expect("lints");
        // Control: without the aliases the spellings are keys of their own, and missing.
        let err =
            compile_virtual_with_deps_opts(modules, "main.mds", None, CompileOptions::default())
                .expect_err("Header.mds is no module");
        assert!(
            matches!(err, MdsError::ModuleNotFound { ref key, .. } if key == "Header.mds"),
            "{err:?}"
        );

        // A cycle closed through an alias of the entry is named by the modules' keys.
        let cycle = owned(&[
            ("cyc.mds", "@import \"./CYC-B.mds\" as b\nhi\n"),
            ("cyc-b.mds", "@import \"./Cyc.mds\" as a\nB\n"),
        ]);
        let fs = VirtualFs::new(cycle)
            .with_aliases(owned(&[("CYC-B.mds", "cyc-b.mds"), ("Cyc.mds", "cyc.mds")]))
            .expect("valid aliases");
        let err = check_virtual_fs(fs, "cyc.mds", None).expect_err("a cycle");
        assert_eq!(
            err.to_string(),
            "circular import detected: cyc.mds \u{2192} cyc-b.mds \u{2192} cyc.mds"
        );
    }

    #[test]
    fn scan_imports_frontmatter_with_imports() {
        let source = concat!(
            "---\n",
            "name: Alice\n",
            "---\n",
            "@import \"./lib.mds\"\n",
            "Hello {{name}}!\n",
        );
        let paths = scan_imports(source).expect("frontmatter + imports should succeed");
        assert_eq!(paths, vec!["./lib.mds".to_string()]);
    }

    // ── the import scan counts the syntax tree (#488) ─────────────────────────

    const COMPILE_MEMORY_REFUSAL: &str =
        "resource limit exceeded: compile memory exceeds maximum of 209715200 bytes";

    /// The tree estimate that a compile charges for `source`.
    fn tree_of(source: &str) -> usize {
        let tokens = lexer::tokenize(source, "").expect("the source lexes");
        resolver::tree_estimate(&tokens, source.len()).expect("the counts fit")
    }

    /// `prefix`, then the most `{{a}}` that the compile memory budget takes, and the
    /// same with one more. Each `{{a}}` is one token, one expression byte and five
    /// source bytes. The estimate of the first passes the budget exactly, and the
    /// estimate of the second does not.
    fn sources_around_the_budget(prefix: &str) -> (String, String) {
        let most = (limits::MAX_COMPILE_MEMORY - tree_of(prefix)) / tree_of("{{a}}");
        let build = |repeats: usize| format!("{prefix}{}", "{{a}}".repeat(repeats));
        let (fits, over) = (build(most), build(most + 1));
        assert!(tree_of(&fits) <= limits::MAX_COMPILE_MEMORY);
        assert!(tree_of(&over) > limits::MAX_COMPILE_MEMORY);
        (fits, over)
    }

    fn assert_compile_memory_refusal<T: std::fmt::Debug>(result: Result<T, MdsError>, what: &str) {
        let error = result.expect_err(what).serialize();
        assert_eq!(
            (error.code.as_str(), error.message.as_str()),
            ("mds::resource_limit", COMPILE_MEMORY_REFUSAL),
            "{what}"
        );
    }

    #[test]
    fn an_import_scan_passes_a_source_whose_tree_estimate_fits_the_budget() {
        let (fits, _) = sources_around_the_budget("@import \"./a.mds\" as a\n");
        let records = scan_import_records(&fits, ResolveAs::Standalone).expect("the source fits");
        let paths: Vec<&str> = records.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(paths, ["./a.mds"]);
        assert_eq!(scan_imports(&fits).expect("the source fits"), ["./a.mds"]);
    }

    #[test]
    fn an_import_scan_refuses_a_source_whose_tree_estimate_passes_the_budget() {
        let (_, interpolations) = sources_around_the_budget("@import \"./a.mds\" as a\n");
        // Dense syntax: each four bytes `\{{a` are two tokens.
        let densest = "\\{{a".repeat(1 << 17);
        for (what, source) in [("interpolations", interpolations), ("densest", densest)] {
            for resolve_as in [ResolveAs::Standalone, ResolveAs::Base] {
                assert_compile_memory_refusal(
                    scan_import_records(&source, resolve_as),
                    &format!("scan_import_records, {what}, {resolve_as:?}"),
                );
            }
            assert_compile_memory_refusal(scan_imports(&source), &format!("scan_imports, {what}"));
        }
    }
}
