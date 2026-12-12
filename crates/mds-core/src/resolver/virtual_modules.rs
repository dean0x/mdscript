//! Input limits shared by the WASM, napi and Python virtual map boundaries.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::{check_module_type, escape_path_for_message, is_data_path, json_type_name, ModuleRef};

use super::module::key_extension;

const MAX_SOURCE_SIZE: usize = crate::MAX_FILE_SIZE as usize;
const MAX_MODULE_COUNT: usize = crate::limits::MAX_MODULE_COUNT + 1; // Includes the entry.
const COUNT_CAPS: [usize; 3] = [
    MAX_MODULE_COUNT,
    crate::MAX_DATA_FILES,
    crate::MAX_PAGE_FILES,
];
const BYTE_CAPS: [usize; 3] = [
    MAX_SOURCE_SIZE,
    crate::MAX_DATA_BYTES,
    crate::MAX_PAGE_BYTES_PER_COMPILE,
];
const COUNT_NAMES: [&str; 3] = ["module", "data file", "page file"];
const BYTE_LABELS: [&str; 3] = ["", " data", " page"];

/// Above this size Python checks a dict before it converts any values.
pub const MODULE_AND_DATA_COUNT: usize = MAX_MODULE_COUNT + crate::MAX_DATA_FILES;
const MAX_ENTRIES: usize = MODULE_AND_DATA_COUNT + crate::MAX_PAGE_FILES;

#[derive(Clone, Copy)]
#[non_exhaustive]
pub enum FileKind {
    Module,
    Data,
    Page,
}

impl FileKind {
    /// Request the source only for Markdown keys. Do not scan a source over the file cap.
    #[must_use]
    pub fn classify<'a>(key: &str, source: impl FnOnce() -> Option<&'a str>) -> Self {
        if is_data_path(key) {
            return Self::Data;
        }
        if key_extension(key) == Some("md") {
            const MARKDOWN_KEY: &str = "module.md";
            let probe = ModuleRef::keyed(MARKDOWN_KEY).typed(MARKDOWN_KEY);
            if source().is_some_and(|text| {
                text.len() <= MAX_SOURCE_SIZE && check_module_type(probe, text).is_err()
            }) {
                return Self::Page;
            }
        }
        Self::Module
    }
}

/// Check counts before the binding converts or inserts any entries.
///
/// # Errors
/// Return the limit message if the total count or a per-kind count exceeds its cap.
pub fn checked_kinds(
    field: &str,
    kinds: impl ExactSizeIterator<Item = FileKind>,
) -> Result<Vec<FileKind>, String> {
    if kinds.len() > MAX_ENTRIES {
        return Err(format!(
            "{field} exceeds maximum entry count of {MAX_ENTRIES} ({} provided)",
            kinds.len()
        ));
    }
    let mut counts = [0; 3];
    let mut result = Vec::with_capacity(kinds.len());
    for kind in kinds.take(MAX_ENTRIES) {
        counts[kind as usize] += 1;
        result.push(kind);
    }
    for ((count, cap), name) in counts.into_iter().zip(COUNT_CAPS).zip(COUNT_NAMES) {
        if count > cap {
            return Err(format!(
                "{field} exceeds maximum {name} count of {cap} ({count} provided)"
            ));
        }
    }
    Ok(result)
}

/// Validate a converted binding map before it enters the virtual file system.
///
/// # Errors
/// Return the binding's error for a limit refusal or for a non-string value.
pub fn parse<E>(
    map: Map<String, Value>,
    field: &str,
    limit_error: impl Fn(&str) -> E,
    value_error: impl FnOnce(&str, &str) -> E,
) -> Result<HashMap<String, String>, E> {
    let kinds = checked_kinds(
        field,
        map.iter()
            .map(|(key, val)| FileKind::classify(key, || val.as_str())),
    )
    .map_err(|msg| limit_error(&msg))?;
    let mut result = HashMap::with_capacity(kinds.len());
    let mut bytes = [0usize; 3];
    for ((key, val), kind) in map.into_iter().zip(kinds) {
        let Value::String(text) = val else {
            return Err(value_error(
                &escape_path_for_message(&key),
                json_type_name(&val),
            ));
        };
        if text.len() > MAX_SOURCE_SIZE {
            let shown = escape_path_for_message(&key);
            return Err(limit_error(&format!(
                "{field}[\"{shown}\"] exceeds maximum size of {MAX_SOURCE_SIZE} bytes ({} bytes provided)",
                text.len()
            )));
        }
        let slot = kind as usize;
        let cap = BYTE_CAPS[slot];
        bytes[slot] += text.len();
        if bytes[slot] > cap {
            let label = BYTE_LABELS[slot];
            return Err(limit_error(&format!(
                "{field}{label} aggregate size exceeds maximum of {cap} bytes"
            )));
        }
        result.insert(key, text);
    }
    Ok(result)
}
