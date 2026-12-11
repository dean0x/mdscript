//! OKF page syntax and the `.md` module marker check.

use std::collections::HashMap;

use serde_yaml_ng::Value as Yaml;

use super::frontmatter::{parse_frontmatter_yaml, parse_frontmatter_yaml_with, Allowance};
use super::module::{has_type_mds_frontmatter, key_extension, key_filename, ModuleRef};
use crate::data::DataLabel;
use crate::error::MdsError;
use crate::evaluator::budget::{MemBudget, Part};
use crate::fs::FileSystem;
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

/// Borrow the YAML and body from the original text. Neither slice needs a copy.
fn split_frontmatter(source: &str) -> Result<(&str, &str), FenceError> {
    let rest = source
        .strip_prefix("---\n")
        .or_else(|| source.strip_prefix("---\r\n"))
        .ok_or(FenceError::NoOpener)?;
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

/// The parts of a page that do not depend on its bundle root.
pub(super) struct PageContent {
    path: String,
    kind: String,
    status: String,
    tags: Vec<Value>,
    meta: HashMap<String, Value>,
    body: String,
}

impl PageContent {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "The page registry assembles the value")
    )]
    pub(super) fn into_value(self, id: String) -> Value {
        Value::Object(HashMap::from([
            ("id".to_owned(), Value::String(id)),
            ("path".to_owned(), Value::String(self.path)),
            ("type".to_owned(), Value::String(self.kind)),
            ("status".to_owned(), Value::String(self.status)),
            ("tags".to_owned(), Value::Array(self.tags)),
            ("meta".to_owned(), Value::Object(self.meta)),
            ("body".to_owned(), Value::String(self.body)),
        ]))
    }
}

/// Decode a page from an open input's text. The caller owns the retained bytes.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "The page registry calls this reader")
)]
pub(super) fn read_page(
    fs: &dyn FileSystem,
    module: ModuleRef<'_>,
    source: &str,
    mem: &mut MemBudget,
) -> Result<PageContent, MdsError> {
    let path = display_path_for(fs, module.key);
    let label = DataLabel::page(&path);
    let not_page = |reason| {
        MdsError::import_error(format!(
            "{} is not an OKF page: {reason}",
            crate::escape_path_for_message(&path),
        ))
    };
    if matches!(key_filename(module.key), "index.md" | "log.md") {
        return Err(not_page("index.md and log.md are not pages"));
    }
    let (raw, body) = split_frontmatter(source).map_err(|err| not_page(err.reason()))?;
    let (yaml, spent) =
        parse_frontmatter_yaml_with(raw, Allowance::in_compile(mem)).map_err(|err| match err {
            MdsError::YamlError { .. } => label.syntax("YAML"),
            other => other,
        })?;
    let map = yaml
        .as_mapping()
        .ok_or_else(|| not_page("frontmatter must be a mapping"))?;
    if !matches!(map.get("type"), Some(Yaml::String(s)) if !s.is_empty()) {
        return Err(not_page("type must be a non-empty string"));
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
    page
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
        tags,
        meta,
        body: body.to_owned(),
    })
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
