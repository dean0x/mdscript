//! Native Node.js bindings for the MDS compiler via napi-rs.
//!
//! Exposes [`compile`], [`compile_file`], [`check`], [`check_file`], [`lint`],
//! [`lint_file`] and [`lint_virtual`] to Node.js as native add-ons. All compilation runs
//! against the real OS filesystem — no virtual FS layer.
//!
//! The step API of URL data entries is in the `net` module: `compileStep`,
//! `compileFileStep`, the request class `NetRequest`, `checkNetwork` and `netLimits`.
//! The sync exports take no `network` option, so a URL entry fails there with
//! `mds::network_denied`.
//!
//! ## Canonical result object
//!
//! `compile` and `compileFile` return a discriminated union object:
//!
//! - Markdown: `{ kind: "markdown", output: <string>, warnings: string[], dependencies: string[] }`
//! - Messages: `{ kind: "messages", messages: [{role,content},...], warnings: string[], dependencies: string[] }`
//!
//! The **inactive payload field is ABSENT** — a markdown result has no `messages` key;
//! a messages result has no `output` key. The object is constructed field-by-field using
//! `serde_json::Value` so napi-rs's struct-derive path cannot inject an unwanted field.
//!
//! ## Error codes
//!
//! Errors thrown at the napi boundary carry a `code` property (set via
//! N-API `napi_create_error` with an explicit code string). Codes that
//! originate inside `mds-core` (e.g. `"mds::syntax"`) are defined by
//! [`mds::MdsError`]. The following codes are synthesised here. None of them is
//! binding-only: the core crate also returns `mds::internal` and
//! `mds::resource_limit`, and `mds::invalid_options` for the fetch state of a step
//! compile.
//!
//! | Code                   | Meaning                                                                        |
//! |------------------------|--------------------------------------------------------------------------------|
//! | `mds::internal`        | Unexpected panic caught at the napi boundary, or a failed memory-counter check |
//! | `mds::invalid_options` | Malformed or type-incorrect options object                                     |
//! | `mds::resource_limit`  | Input exceeds an enforced size limit                                           |
//!
//! ## Usage (JavaScript)
//!
//! ```js
//! const { compile, compileFile, check, checkFile } = require('./index');
//!
//! const result = compile('Hello {{name}}!\n', { vars: { name: 'World' } });
//! console.log(result.kind);   // "markdown"
//! console.log(result.output); // "Hello World!\n"
//!
//! const msgResult = compile('@message user:\nHi\n@end\n');
//! console.log(msgResult.kind);            // "messages"
//! console.log(msgResult.messages[0].role); // "user"
//! ```

#![allow(clippy::needless_pass_by_value)]

use std::collections::HashMap;
use std::ffi::CString;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::ptr;

use mds::{format_unknown_keys_error, parse_json_vars, Value, VarsError};
use napi::bindgen_prelude::*;
use napi::sys;
use napi::Env;
use napi_derive::napi;

pub mod net;
mod pool;

// ── Resource limits ───────────────────────────────────────────────────────────

/// Maximum source string size accepted at the napi boundary (10 MiB).
///
/// Mirrors `mds::MAX_FILE_SIZE`. The napi boundary bypasses the file layer
/// when the caller passes a string, so the limit must be re-enforced here.
const MAX_SOURCE_SIZE: usize = mds::MAX_FILE_SIZE as usize;

/// Maximum number of module entries accepted by `lintVirtual`.
///
/// Mirrors the WASM and Python bindings: the entry plus 256 other modules.
/// This input-size bound counts unused entries too. The core separately bounds
/// the resolved graph, including modules still being resolved. Data file keys
/// ([`mds::is_data_path`]) are counted apart, against [`mds::MAX_DATA_FILES`].
const MAX_MODULE_COUNT: usize = 256 + 1;

/// Maximum aggregate byte size of all `lintVirtual` module values combined
/// (same ceiling as a single source input). Data file values are counted apart,
/// against [`mds::MAX_DATA_BYTES`].
const MAX_MODULES_AGGREGATE_SIZE: usize = MAX_SOURCE_SIZE;

// ── Return types ──────────────────────────────────────────────────────────────

/// Result returned by `check` and `checkFile`.
#[napi(object)]
pub struct CheckResult {
    /// Warnings emitted during validation (e.g. empty `@include`).
    pub warnings: Vec<String>,
}

// ── Low-level error helpers ───────────────────────────────────────────────────

/// Create a JS Error with a custom code and message using raw N-API.
///
/// `napi_create_error(env, code, message, &mut err)` creates a standard JS
/// Error whose `.code` property is set to `code`. This is the canonical N-API
/// mechanism for structured errors.
///
/// Returns the raw `napi_value` of the created error object, or null on failure.
///
/// # Safety
///
/// `env` must be a valid `napi_env` obtained from an active napi callback frame.
/// The function must be called from within a valid napi callback scope.
unsafe fn raw_create_error(env: sys::napi_env, code: &str, message: &str) -> sys::napi_value {
    let mut code_val: sys::napi_value = ptr::null_mut();
    let mut msg_val: sys::napi_value = ptr::null_mut();
    let mut err_val: sys::napi_value = ptr::null_mut();

    if sys::napi_create_string_utf8(
        env,
        code.as_ptr().cast(),
        code.len() as isize,
        &mut code_val,
    ) != sys::Status::napi_ok
    {
        return ptr::null_mut();
    }

    if sys::napi_create_string_utf8(
        env,
        message.as_ptr().cast(),
        message.len() as isize,
        &mut msg_val,
    ) != sys::Status::napi_ok
    {
        return ptr::null_mut();
    }

    if sys::napi_create_error(env, code_val, msg_val, &mut err_val) != sys::Status::napi_ok {
        return ptr::null_mut();
    }

    err_val
}

/// Set a string property on a raw JS object using raw N-API.
///
/// # Safety
///
/// `env` must be a valid `napi_env` obtained from an active napi callback frame.
/// `obj` must be a valid `napi_value` representing a JS object in the current scope.
unsafe fn raw_set_string_prop(env: sys::napi_env, obj: sys::napi_value, key: &str, value: &str) {
    let Ok(ckey) = CString::new(key) else { return };
    let mut val: sys::napi_value = ptr::null_mut();
    let ok =
        sys::napi_create_string_utf8(env, value.as_ptr().cast(), value.len() as isize, &mut val);
    if ok == sys::Status::napi_ok {
        let _ = sys::napi_set_named_property(env, obj, ckey.as_ptr(), val);
    }
}

/// Set a uint32 property on a raw JS object using raw N-API.
///
/// # Safety
///
/// `env` must be a valid `napi_env` obtained from an active napi callback frame.
/// `obj` must be a valid `napi_value` representing a JS object in the current scope.
unsafe fn raw_set_uint32_prop(env: sys::napi_env, obj: sys::napi_value, key: &str, value: u32) {
    let Ok(ckey) = CString::new(key) else { return };
    let mut val: sys::napi_value = ptr::null_mut();
    let ok = sys::napi_create_uint32(env, value, &mut val);
    if ok == sys::Status::napi_ok {
        let _ = sys::napi_set_named_property(env, obj, ckey.as_ptr(), val);
    }
}

// ── Error conversion helpers ──────────────────────────────────────────────────

/// Build a JS span object `{ offset, length, line?, column? }` from a serialized span.
///
/// Returns the `napi_value` for the new object, or `null` if object creation fails.
///
/// # Safety
///
/// `env` must be a valid `napi_env` obtained from an active napi callback frame.
/// The caller must be within a valid napi callback scope.
unsafe fn raw_create_span_obj(env: sys::napi_env, span: &mds::SerializedSpan) -> sys::napi_value {
    let mut span_obj: sys::napi_value = ptr::null_mut();
    if sys::napi_create_object(env, &mut span_obj) != sys::Status::napi_ok {
        return ptr::null_mut();
    }
    // Use try_from to make usize→u32 truncation explicit; saturate at u32::MAX.
    raw_set_uint32_prop(
        env,
        span_obj,
        "offset",
        u32::try_from(span.offset).unwrap_or(u32::MAX),
    );
    raw_set_uint32_prop(
        env,
        span_obj,
        "length",
        u32::try_from(span.length).unwrap_or(u32::MAX),
    );
    if let Some(line) = span.line {
        raw_set_uint32_prop(
            env,
            span_obj,
            "line",
            u32::try_from(line).unwrap_or(u32::MAX),
        );
    }
    if let Some(column) = span.column {
        raw_set_uint32_prop(
            env,
            span_obj,
            "column",
            u32::try_from(column).unwrap_or(u32::MAX),
        );
    }
    span_obj
}

/// Convert an [`mds::MdsError`] into a thrown JS exception with structured metadata.
///
/// Creates a JS Error via `napi_create_error` (which sets `.code`), then attaches
/// optional `.help` and `.span` properties. Finally calls `napi_throw` to make the
/// exception pending.
///
/// Returns `napi::Error::new(Status::PendingException, "")` to signal napi-rs
/// that a JS exception is already pending — it must not create another one.
fn throw_mds_error(env: &Env, err: mds::MdsError) -> napi::Error {
    let serialized = err.serialize();
    let raw_env = env.raw();
    let err_obj = create_mds_error(env, &serialized);

    // SAFETY: raw_env is obtained from a valid napi-rs Env that is alive for this
    // callback invocation. All napi_value handles are created and consumed within
    // the same callback scope.
    unsafe {
        if !err_obj.is_null() {
            let _ = sys::napi_throw(raw_env, err_obj);
        } else {
            // Fallback: use throw_error (no extra properties but always works).
            let _ = env.throw_error(&serialized.message, Some(&serialized.code));
        }
    }

    napi::Error::new(Status::PendingException, "")
}

/// Create the JS Error of a serialized [`mds::MdsError`]: `.code`, the message, and
/// `.help` and `.span` when the error has them. The error is not thrown.
///
/// Returns null when the object can not be created.
fn create_mds_error(env: &Env, serialized: &mds::SerializedError) -> sys::napi_value {
    let raw_env = env.raw();
    // SAFETY: raw_env is obtained from a valid napi-rs Env that is alive on this
    // thread for the current callback or deferred settle. All napi_value handles are
    // created and consumed within that scope.
    unsafe {
        let err_obj = raw_create_error(raw_env, &serialized.code, &serialized.message);
        if !err_obj.is_null() {
            if let Some(help) = &serialized.help {
                raw_set_string_prop(raw_env, err_obj, "help", help);
            }
            if let Some(span) = &serialized.span {
                let span_obj = raw_create_span_obj(raw_env, span);
                if !span_obj.is_null() {
                    if let Ok(ckey) = CString::new("span") {
                        let _ =
                            sys::napi_set_named_property(raw_env, err_obj, ckey.as_ptr(), span_obj);
                    }
                }
            }
        }
        err_obj
    }
}

/// Create a `mds::invalid_options` JS exception and return `PendingException`.
fn throw_options_error(env: &Env, msg: &str) -> napi::Error {
    throw_coded_error(env, msg, "mds::invalid_options")
}

/// Preserve a pending JS exception; code and wire-escape other conversion errors.
fn conversion_error(env: &Env, prefix: &str, error: napi::Error) -> napi::Error {
    if error.status == Status::PendingException {
        return error;
    }
    throw_options_error(env, &conversion_error_message(prefix, &error.to_string()))
}

fn conversion_error_message(prefix: &str, detail: &str) -> String {
    format!("{prefix}{}", mds::sanitize_control_chars_wire(detail))
}

/// Most nesting levels the options walk follows before it refuses a value.
const MAX_OPTION_DEPTH: usize = 1024;

/// Most values the options walk admits from one option before it refuses it.
const MAX_OPTION_VALUES: usize = 1_000_000;

/// Convert one options value to JSON, the only `from_js_value` call (#479).
///
/// Without the `napi6` feature, napi-rs reads a BigInt as `ValueType::Unknown`
/// and `from_js_value` reaches `unreachable!()`. That panic cannot leave the
/// napi callback, so the process aborts. [`reject_unreadable_values`] refuses
/// such a value first. A getter or Proxy can give a different value on the
/// second read, so the conversion also runs inside the panic boundary.
fn option_json<'v>(env: &Env, value: impl JsValue<'v> + Copy) -> napi::Result<serde_json::Value> {
    reject_unreadable_values(env, value)?;
    mds::host_panic::catching(AssertUnwindSafe(|| env.from_js_value(value))).unwrap_or_else(|_| {
        Err(napi::Error::new(
            Status::InvalidArg,
            "a value changed while it was read and could not be deserialized",
        ))
    })
}

/// Refuse a value that `from_js_value` cannot read under `napi3` (#479).
///
/// The walk reads the same array elements, property names and properties as
/// the napi-rs deserializer, in a bounded loop. It refuses a BigInt, a nesting
/// deeper than [`MAX_OPTION_DEPTH`] and more than [`MAX_OPTION_VALUES`] values.
/// The deserializer returns its own error for every other value it cannot read.
fn reject_unreadable_values<'v>(env: &Env, value: impl JsValue<'v>) -> napi::Result<()> {
    let refuse = |detail: String| Err(napi::Error::new(Status::InvalidArg, detail));
    // SAFETY: the value handle comes from this napi callback and stays alive in
    // its handle scope for the whole walk.
    let root: Unknown<'v> = unsafe { Unknown::from_napi_value(env.raw(), value.raw())? };
    let mut pending: Vec<(Unknown<'v>, usize)> = vec![(root, 0)];
    let mut admitted = 1_usize;
    while let Some((item, depth)) = pending.pop() {
        match item.get_type()? {
            ValueType::Unknown => {
                return refuse("typeof BigInt value could not be deserialized".to_owned())
            }
            ValueType::Object => {}
            _ => continue,
        }
        let object = Object::from_raw(env.raw(), item.raw());
        if object.is_typedarray()? || object.is_buffer()? || object.is_arraybuffer()? {
            continue;
        }
        if depth >= MAX_OPTION_DEPTH {
            return refuse(format!(
                "value nesting exceeds maximum depth of {MAX_OPTION_DEPTH}"
            ));
        }
        let (names, len) = if object.is_array()? {
            (None, object.get_array_length_unchecked()?)
        } else {
            let names: Object = object.get_property_names()?;
            let len = names.get_array_length_unchecked()?;
            (Some(names), len)
        };
        admitted = admitted.saturating_add(len as usize);
        if admitted > MAX_OPTION_VALUES {
            return refuse(format!("value has more than {MAX_OPTION_VALUES} entries"));
        }
        for index in 0..len {
            let child: Unknown<'v> = match &names {
                None => object.get_element(index)?,
                Some(names) => {
                    let name: String = names.get_element(index)?;
                    object.get_named_property_unchecked(&name)?
                }
            };
            pending.push((child, depth + 1));
        }
    }
    Ok(())
}

#[cfg(test)]
mod conversion_error_tests {
    use super::conversion_error_message;

    fn assert_escaped_message(format_message: fn(&str, &str) -> String) {
        let detail = format!(
            "InvalidArg, value{}[31m{}",
            char::from(0x1b),
            char::from_u32(0x202e).unwrap()
        );
        for prefix in [
            "invalid options: ",
            "invalid options.vars: ",
            "invalid options.rules: ",
        ] {
            let expected = format!("{prefix}InvalidArg, value{}u001B[31m{}u202E", '\\', '\\');
            assert_eq!(format_message(prefix, &detail), expected);
            assert_eq!(
                format_message(prefix, "InvalidArg, plain detail"),
                format!("{prefix}InvalidArg, plain detail")
            );
        }
    }

    #[test]
    fn conversion_messages_escape_caller_text_and_keep_the_prefix() {
        assert_escaped_message(conversion_error_message);
        assert!(std::panic::catch_unwind(|| {
            assert_escaped_message(|prefix, detail| format!("{prefix}{detail}"));
        })
        .is_err());
    }
}

/// Create a `mds::resource_limit` JS exception and return `PendingException`.
fn throw_resource_limit(env: &Env, msg: &str) -> napi::Error {
    throw_coded_error(env, msg, "mds::resource_limit")
}

/// Create a coded JS Error, throw it, and return `PendingException`.
fn throw_coded_error(env: &Env, msg: &str, code: &str) -> napi::Error {
    let raw_env = env.raw();
    // SAFETY: raw_env is obtained from a valid napi-rs Env that is alive for this
    // callback invocation. All napi_value handles are created and consumed within
    // the same callback scope.
    unsafe {
        let err_obj = raw_create_error(raw_env, code, msg);
        if !err_obj.is_null() {
            let _ = sys::napi_throw(raw_env, err_obj);
        } else {
            let _ = env.throw_error(msg, Some(code));
        }
    }
    napi::Error::new(Status::PendingException, "")
}

// ── Panic guard ───────────────────────────────────────────────────────────────

/// Run a closure, catching both MDS errors and panics.
fn run_catching<F, T>(env: &Env, f: F) -> napi::Result<T>
where
    F: FnOnce() -> std::result::Result<T, mds::MdsError> + std::panic::UnwindSafe,
{
    match mds::host_panic::catching(f) {
        Ok(Ok(val)) => Ok(val),
        Ok(Err(mds_err)) => Err(throw_mds_error(env, mds_err)),
        Err(payload) => {
            #[cfg(feature = "debug-panics")]
            {
                let detail = if let Some(s) = payload.downcast_ref::<&str>() {
                    (*s).to_owned()
                } else if let Some(s) = payload.downcast_ref::<String>() {
                    s.clone()
                } else {
                    "unknown panic payload".to_owned()
                };
                // Match mds-wasm: message is the generic string; detail is a
                // separate property on the error object so consumers can use
                // a consistent `err.detail` pattern across both binding layers.
                let raw_env = env.raw();
                // SAFETY: raw_env is obtained from a valid napi-rs Env that is alive for
                // this callback invocation. All napi_value handles are created and consumed
                // within the same callback scope.
                unsafe {
                    let err_obj =
                        raw_create_error(raw_env, "mds::internal", "internal compiler error");
                    if !err_obj.is_null() {
                        // NOTE: `err.detail` carries the raw panic payload and is
                        // intentionally NOT passed through `MdsError::serialize()` or
                        // `sanitize_control_chars`.  This is a deliberate exclusion from
                        // the sanitization boundary enumeration (see diagnostic.rs module
                        // doc).  The path exists only when the `debug-panics` Cargo
                        // feature is enabled, which must never ship in a production build
                        // — see CLAUDE.md: "`debug-panics` Cargo feature must never ship
                        // enabled (all three binding crates)".
                        raw_set_string_prop(raw_env, err_obj, "detail", &detail);
                        let _ = sys::napi_throw(raw_env, err_obj);
                        return Err(napi::Error::new(Status::PendingException, ""));
                    }
                }
                // Fallback if object creation failed.
                Err(throw_coded_error(
                    env,
                    "internal compiler error",
                    "mds::internal",
                ))
            }
            #[cfg(not(feature = "debug-panics"))]
            {
                let _ = payload;
                Err(throw_coded_error(
                    env,
                    "internal compiler error",
                    "mds::internal",
                ))
            }
        }
    }
}

// ── Source size guard ─────────────────────────────────────────────────────────

/// Reject oversized source strings before compilation.
fn check_source_size(env: &Env, source: &str) -> napi::Result<()> {
    if source.len() > MAX_SOURCE_SIZE {
        return Err(throw_resource_limit(
            env,
            &format!(
                "source exceeds maximum size of {} bytes ({} bytes provided)",
                MAX_SOURCE_SIZE,
                source.len()
            ),
        ));
    }
    Ok(())
}

// ── Options parsing ───────────────────────────────────────────────────────────

/// Map a napi `ValueType` to a human-readable name for error messages.
fn napi_type_name(vt: ValueType) -> &'static str {
    match vt {
        ValueType::Undefined => "undefined",
        ValueType::Null => "null",
        ValueType::Boolean => "boolean",
        ValueType::Number => "number",
        ValueType::String => "string",
        ValueType::Symbol => "symbol",
        ValueType::Object => "object",
        ValueType::Function => "function",
        ValueType::External => "external",
        ValueType::Unknown => "unknown",
    }
}

/// Collect all unknown option keys from an Object and return an error if any exist.
///
/// Uses `get_property_names` to enumerate all keys, deserializes the resulting
/// Array as a `serde_json` array of strings, then filters out recognised keys.
/// Reports ALL unknown keys at once so users can fix multiple typos in one go.
fn reject_unknown_napi_keys(env: &Env, obj: &Object, known: &[&str]) -> napi::Result<()> {
    let names_obj: Object = obj.get_property_names()?;
    // Deserialize the property-names Array into a JSON array of strings.
    let names_json =
        option_json(env, names_obj).map_err(|e| conversion_error(env, "invalid options: ", e))?;
    let keys: Vec<String> = match names_json {
        serde_json::Value::Array(arr) => arr
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        _ => return Ok(()),
    };

    let unknowns: Vec<&str> = keys
        .iter()
        .filter(|k| !known.contains(&k.as_str()))
        .map(String::as_str)
        .collect();

    if unknowns.is_empty() {
        return Ok(());
    }

    Err(throw_options_error(
        env,
        &format_unknown_keys_error(&unknowns, known),
    ))
}

/// Extract and validate the `basePath` option using direct property access.
///
/// Returns `None` for absent, `undefined`, or `null`; errors on empty strings
/// or non-string types; returns `Some(PathBuf)` for valid non-empty strings.
fn extract_base_path_direct(env: &Env, obj: &Object) -> napi::Result<Option<PathBuf>> {
    if !obj.has_named_property("basePath")? {
        return Ok(None);
    }
    let val: Unknown = obj.get_named_property_unchecked("basePath")?;
    let vt = val.get_type()?;
    match vt {
        ValueType::Undefined | ValueType::Null => Ok(None),
        ValueType::String => {
            // SAFETY: we checked get_type() == String above before casting.
            let s: String = unsafe { val.cast()? };
            if s.is_empty() {
                Err(throw_options_error(
                    env,
                    "options.basePath must be a non-empty string",
                ))
            } else {
                Ok(Some(PathBuf::from(s)))
            }
        }
        other => Err(throw_options_error(
            env,
            &format!(
                "options.basePath must be a string, got {}",
                napi_type_name(other)
            ),
        )),
    }
}

/// Extract and validate the `vars` option using direct property access.
///
/// Returns `None` for absent, `undefined`, or `null`; delegates to the shared
/// `parse_json_vars` for object validation and conversion; errors on non-object
/// types (including arrays).
fn extract_vars_direct(env: &Env, obj: &Object) -> napi::Result<Option<HashMap<String, Value>>> {
    if !obj.has_named_property("vars")? {
        return Ok(None);
    }
    let val: Unknown = obj.get_named_property_unchecked("vars")?;
    let vt = val.get_type()?;
    match vt {
        ValueType::Undefined | ValueType::Null => Ok(None),
        ValueType::Object => {
            // Deserialize only the vars sub-value.
            let vars_json = option_json(env, val)
                .map_err(|e| conversion_error(env, "invalid options.vars: ", e))?;
            // Note: ValueType::Object includes JS arrays, which serde deserializes
            // as Value::Array. The `let Value::Object(map) else` guard inside
            // parse_json_vars rejects arrays and non-objects.
            parse_json_vars(vars_json).map(Some).map_err(|e| match e {
                VarsError::InvalidType(msg) => throw_options_error(env, &msg),
                VarsError::Conversion(mds_err) => throw_mds_error(env, mds_err),
                // VarsError is #[non_exhaustive]; handle future variants gracefully.
                _ => throw_options_error(env, &format!("vars error: {e}")),
            })
        }
        other => Err(throw_options_error(
            env,
            &format!(
                "options.vars must be a plain object, got {}",
                napi_type_name(other)
            ),
        )),
    }
}

/// Extract and validate a boolean option from an options object.
///
/// Returns `default_val` when the key is absent, undefined, or null.
/// Errors on non-boolean types with a descriptive message.
fn extract_bool_direct(
    env: &Env,
    obj: &Object,
    key: &str,
    default_val: bool,
) -> napi::Result<bool> {
    if !obj.has_named_property(key)? {
        return Ok(default_val);
    }
    let val: Unknown = obj.get_named_property_unchecked(key)?;
    let vt = val.get_type()?;
    match vt {
        ValueType::Undefined | ValueType::Null => Ok(default_val),
        ValueType::Boolean => {
            // SAFETY: we checked get_type() == Boolean above before casting.
            let b: bool = unsafe { val.cast()? };
            Ok(b)
        }
        other => Err(throw_options_error(
            env,
            &format!(
                "options.{key} must be a boolean, got {}",
                napi_type_name(other)
            ),
        )),
    }
}

/// Extract and validate the `sourceMap` and `sourcesContent` options.
///
/// Delegates the cross-field constraint check to [`mds::CompileOptions::validate`] —
/// the single enforcement point (avoids PF-004/PF-005).
/// Returns a [`mds::CompileOptions`] with both fields populated.
fn extract_compile_options_direct(env: &Env, obj: &Object) -> napi::Result<mds::CompileOptions> {
    let source_map = extract_bool_direct(env, obj, "sourceMap", false)?;
    let include_sources_content = extract_bool_direct(env, obj, "sourcesContent", false)?;
    let opts = mds::CompileOptions::default()
        .with_source_map(source_map)
        .with_include_sources_content(include_sources_content);
    opts.validate().map_err(|_| {
        throw_options_error(
            env,
            "option \"sourcesContent\" requires \"sourceMap\" to be true",
        )
    })?;
    Ok(opts)
}

/// Parse options for `compile` and `check` (source-string variants).
///
/// Valid keys: `basePath`, `vars`, `sourceMap`, `sourcesContent`.
/// Returns `(base_path, vars, compile_opts)`.
type CompileOpts = (
    Option<PathBuf>,
    Option<HashMap<String, Value>>,
    mds::CompileOptions,
);

/// The option keys of `compile`. `compileStep` takes these keys and `network`.
const COMPILE_KEYS: [&str; 4] = ["basePath", "vars", "sourceMap", "sourcesContent"];

/// The option keys of `compileFile`. `compileFileStep` takes these keys and `network`.
const COMPILE_FILE_KEYS: [&str; 3] = ["vars", "sourceMap", "sourcesContent"];

fn parse_compile_opts(env: &Env, opts: Option<Object>) -> napi::Result<CompileOpts> {
    let Some(opts_obj) = opts else {
        return Ok((None, None, mds::CompileOptions::default()));
    };

    reject_unknown_napi_keys(env, &opts_obj, &COMPILE_KEYS)?;
    let base_path = extract_base_path_direct(env, &opts_obj)?;
    let vars = extract_vars_direct(env, &opts_obj)?;
    let compile_opts = extract_compile_options_direct(env, &opts_obj)?;

    Ok((base_path, vars, compile_opts))
}

/// Parse options for `compileFile` and `checkFile` (file-path variants).
///
/// Valid keys: `vars`, `sourceMap`, `sourcesContent`. `basePath` is not accepted.
/// Returns `(vars, compile_opts)`.
type FileOpts = (Option<HashMap<String, Value>>, mds::CompileOptions);

fn parse_file_opts(env: &Env, opts: Option<Object>) -> napi::Result<FileOpts> {
    let Some(opts_obj) = opts else {
        return Ok((None, mds::CompileOptions::default()));
    };

    // basePath is not valid for file operations.
    if opts_obj.has_named_property("basePath")? {
        return Err(throw_options_error(
            env,
            "option \"basePath\" is not valid for compileFile/checkFile; \
             the base directory is derived from the file path",
        ));
    }

    reject_unknown_napi_keys(env, &opts_obj, &COMPILE_FILE_KEYS)?;
    let vars = extract_vars_direct(env, &opts_obj)?;
    let compile_opts = extract_compile_options_direct(env, &opts_obj)?;

    Ok((vars, compile_opts))
}

/// Parse options for `check` (source-string check-only path) — no source-map keys.
///
/// Valid keys: `basePath`, `vars`.  Source-map options (`sourceMap`, `sourcesContent`)
/// are NOT accepted here — `check` does not generate maps, so they are irrelevant and
/// would silently mislead callers.  Aligns with Python's `check()` which accepts only
/// `base_path`/`vars` (ARCH-5).
type CheckOpts = (Option<PathBuf>, Option<HashMap<String, Value>>);

fn parse_check_opts(env: &Env, opts: Option<Object>) -> napi::Result<CheckOpts> {
    let Some(opts_obj) = opts else {
        return Ok((None, None));
    };
    reject_unknown_napi_keys(env, &opts_obj, &["basePath", "vars"])?;
    let base_path = extract_base_path_direct(env, &opts_obj)?;
    let vars = extract_vars_direct(env, &opts_obj)?;
    Ok((base_path, vars))
}

/// Parse options for `checkFile` (file-path check-only path) — no source-map keys.
///
/// Valid keys: `vars` only.  Source-map options and `basePath` are not accepted (ARCH-5).
type CheckFileOpts = Option<HashMap<String, Value>>;

fn parse_check_file_opts(env: &Env, opts: Option<Object>) -> napi::Result<CheckFileOpts> {
    let Some(opts_obj) = opts else {
        return Ok(None);
    };
    // basePath is not valid for file operations.
    if opts_obj.has_named_property("basePath")? {
        return Err(throw_options_error(
            env,
            "option \"basePath\" is not valid for compileFile/checkFile; \
             the base directory is derived from the file path",
        ));
    }
    reject_unknown_napi_keys(env, &opts_obj, &["vars"])?;
    let vars = extract_vars_direct(env, &opts_obj)?;
    Ok(vars)
}

// ── Canonical result object builder ──────────────────────────────────────────

/// Build the canonical `{ kind, <active-payload>, warnings, dependencies }` JS object
/// from a [`mds::CompileResult`], as a `serde_json::Value`.
///
/// Delegates to [`mds::CompileResult::to_canonical_json`], which is the single
/// authoritative implementation shared with the WASM binding (AC-API-13: both
/// bindings must produce byte-identical wire output).
fn build_canonical_result(result: mds::CompileResult) -> serde_json::Value {
    result.to_canonical_json()
}

// ── Public napi exports ───────────────────────────────────────────────────────

/// Compile an MDS template source string and return a structured result.
///
/// For string-source compiles the source string is named `"input.mds"` in a generated
/// source map's `sources` — `sources[0]`, unless the string `@extends` a base: then the
/// chain's root base comes first.
///
/// ## Arguments
///
/// - `source`: MDS template source text.
/// - `opts`: optional configuration object:
///   - `basePath` (string): base directory for resolving `@import` paths.
///     Defaults to the current working directory.
///   - `vars` (`Record<string, any>`): runtime variable overrides.
///   - `sourceMap` (boolean, default `false`): generate a Source Map v3 document.
///     The result gains a `sourceMap` key when this is `true`. Silently ignored for
///     messages-mode templates (source maps are not supported for them).
///   - `sourcesContent` (boolean, default `false`): embed the original source text
///     in `sourcesContent[]`. Requires `sourceMap: true`; raises `mds::invalid_options`
///     otherwise. ⚠ Privacy: embeds the full template source in the map.
///
/// ## Returns
///
/// On success:
/// - Markdown: `{ kind: "markdown", output: string, warnings: string[], dependencies: string[], sourceMap?: object }`
/// - Messages: `{ kind: "messages", messages: [{role:string,content:string},...], warnings: string[], dependencies: string[] }`
///
/// The inactive payload field is absent from the returned object. `dependencies` lists
/// the absolute paths of the imported modules, then of the local data files that the
/// compile read.
///
/// On failure, throws a JS `Error` with additional properties:
/// - `code`: diagnostic code (e.g. `"mds::syntax"`)
/// - `help`: optional hint string
/// - `span`: optional `{ offset, length, line?, column? }`
#[napi]
pub fn compile(env: Env, source: String, opts: Option<Object>) -> napi::Result<serde_json::Value> {
    check_source_size(&env, &source)?;

    let (base_path, vars, compile_opts) = parse_compile_opts(&env, opts)?;

    let result = run_catching(
        &env,
        AssertUnwindSafe(move || {
            mds::compile_str_with_deps_opts(&source, base_path.as_deref(), vars, compile_opts)
        }),
    )?;

    Ok(build_canonical_result(result))
}

/// Compile an MDS template file and return a structured result.
///
/// ## Arguments
///
/// - `path`: path to the `.mds` file to compile.
/// - `opts`: optional configuration object:
///   - `vars` (`Record<string, any>`): runtime variable overrides.
///   - `sourceMap` (boolean, default `false`): generate a Source Map v3 document.
///   - `sourcesContent` (boolean, default `false`): embed original source text in the
///     map (requires `sourceMap: true`).
///
/// `basePath` is not accepted — the base directory is derived from the file's
/// own directory.
///
/// ## Returns
///
/// Same shape as `compile`. Dependencies are absolute filesystem paths.
#[napi(js_name = "compileFile")]
pub fn compile_file(
    env: Env,
    path: String,
    opts: Option<Object>,
) -> napi::Result<serde_json::Value> {
    let (vars, compile_opts) = parse_file_opts(&env, opts)?;

    let path_buf = PathBuf::from(path);
    let result = run_catching(
        &env,
        AssertUnwindSafe(move || mds::compile_with_deps_opts(&path_buf, vars, compile_opts)),
    )?;

    Ok(build_canonical_result(result))
}

/// Check (validate) an MDS template source string without rendering output.
///
/// ## Arguments
///
/// - `source`: MDS template source text.
/// - `opts`: optional configuration object:
///   - `basePath` (string): base directory for resolving `@import` paths.
///   - `vars` (`Record<string, any>`): runtime variable overrides.
///
/// Source-map options (`sourceMap`, `sourcesContent`) are **not** accepted — `check`
/// does not generate output so maps are irrelevant and passing them is a hard error
/// (`mds::invalid_options`).
///
/// ## Returns
///
/// On success, `{ warnings: string[] }`.
/// On failure, throws a JS `Error` with the same structure as `compile`.
#[napi]
pub fn check(env: Env, source: String, opts: Option<Object>) -> napi::Result<CheckResult> {
    check_source_size(&env, &source)?;

    // Use the check-only parser: source-map options are not valid here (ARCH-5).
    let (base_path, vars) = parse_check_opts(&env, opts)?;

    let ((), warnings) = run_catching(
        &env,
        AssertUnwindSafe(move || {
            mds::check_str_collecting_warnings(&source, base_path.as_deref(), vars)
        }),
    )?;

    Ok(CheckResult { warnings })
}

/// Check (validate) an MDS template file without rendering output.
///
/// ## Arguments
///
/// - `path`: path to the `.mds` file to validate.
/// - `opts`: optional configuration object:
///   - `vars` (`Record<string, any>`): runtime variable overrides.
///
/// `basePath` is not accepted (base directory is derived from the file path).
/// Source-map options are not accepted — see `check`.
///
/// ## Returns
///
/// Same shape as `check`.
#[napi(js_name = "checkFile")]
pub fn check_file(env: Env, path: String, opts: Option<Object>) -> napi::Result<CheckResult> {
    // Use the check-only parser: source-map options are not valid here (ARCH-5).
    let vars = parse_check_file_opts(&env, opts)?;

    let path_buf = PathBuf::from(path);
    let ((), warnings) = run_catching(
        &env,
        AssertUnwindSafe(move || mds::check_collecting_warnings(&path_buf, vars)),
    )?;

    Ok(CheckResult { warnings })
}

// ── Lint options parsing ──────────────────────────────────────────────────────

/// Extract and validate the `rules` option: `Record<string, string>` → `(mds::LintConfig, Vec<String>)`.
///
/// Returns the default config (all rules at built-in defaults) when `rules` is absent,
/// `null`, or `undefined`. Validates each severity value against the closed enum.
///
/// D8 (AC-224-1): also detects unknown rule names and returns them as warning strings
/// so callers can surface them in the `lint_warnings` field of the returned JSON object.
/// This is the binding warning channel: napi `lint`/`lintFile`/`lintVirtual` add
/// `lint_warnings: string[]` to their return value when unknown rule names are present.
fn extract_rules_direct(
    env: &Env,
    obj: &Object,
) -> napi::Result<(mds::LintConfig, Option<String>)> {
    if !obj.has_named_property("rules")? {
        return Ok((mds::LintConfig::default(), None));
    }
    let val: Unknown = obj.get_named_property_unchecked("rules")?;
    let vt = val.get_type()?;
    match vt {
        ValueType::Undefined | ValueType::Null => Ok((mds::LintConfig::default(), None)),
        ValueType::Object => {
            // Deserialize the rules sub-object; js arrays also satisfy Object so
            // we guard against that in the JSON shape check below.
            let rules_json = option_json(env, val)
                .map_err(|e| conversion_error(env, "invalid options.rules: ", e))?;
            let serde_json::Value::Object(rules_map) = rules_json else {
                return Err(throw_options_error(
                    env,
                    &format!(
                        "options.rules must be a plain object, got {}",
                        mds::json_type_name(&rules_json)
                    ),
                ));
            };
            // mds-core parses every severity and words the error, the rule name and
            // the value escaped, as it does for WASM and Python (#418).
            let rules = mds::parse_rule_severities(rules_map, "options.rules")
                .map_err(|message| throw_options_error(env, &message))?;
            // D8: detect unknown rule names and build config in one step via
            // from_rules_checked. The return type structurally forces the caller
            // to handle the unknowns report — a fifth caller cannot accidentally
            // omit the detection step (review finding: config.rs:104).
            let (lint_config, unknown) = mds::LintConfig::from_rules_checked(rules);
            let lint_warnings = unknown.map(|u| mds::format_unknown_rule_names_warning(&u));
            Ok((lint_config, lint_warnings))
        }
        other => Err(throw_options_error(
            env,
            &format!(
                "options.rules must be a plain object, got {}",
                napi_type_name(other)
            ),
        )),
    }
}

/// Parse options for `lint` and `lintVirtual` (source-string / virtual variants).
///
/// Valid keys: `basePath`, `vars`, `rules`.
/// Returns `(base_path, vars, lint_config, lint_warnings)`.
///
/// `lint_warnings` is non-empty when unknown rule names are present; callers add
/// them to the returned JSON as `lint_warnings: string[]` (D8 binding channel).
type LintOpts = (
    Option<PathBuf>,
    Option<HashMap<String, Value>>,
    mds::LintConfig,
    Option<String>,
);

fn parse_lint_opts(env: &Env, opts: Option<Object>) -> napi::Result<LintOpts> {
    let Some(opts_obj) = opts else {
        return Ok((None, None, mds::LintConfig::default(), None));
    };

    reject_unknown_napi_keys(env, &opts_obj, &["basePath", "vars", "rules"])?;
    let base_path = extract_base_path_direct(env, &opts_obj)?;
    let vars = extract_vars_direct(env, &opts_obj)?;
    let (lint_config, lint_warnings) = extract_rules_direct(env, &opts_obj)?;

    Ok((base_path, vars, lint_config, lint_warnings))
}

/// Parse options for `lintFile` (file-path variant).
///
/// Valid keys: `vars`, `rules`. `basePath` is not accepted (derived from file path).
/// Returns `(vars, lint_config, lint_warnings)`.
type LintFileOpts = (
    Option<HashMap<String, Value>>,
    mds::LintConfig,
    Option<String>,
);

fn parse_lint_file_opts(env: &Env, opts: Option<Object>) -> napi::Result<LintFileOpts> {
    let Some(opts_obj) = opts else {
        return Ok((None, mds::LintConfig::default(), None));
    };

    if opts_obj.has_named_property("basePath")? {
        return Err(throw_options_error(
            env,
            "option \"basePath\" is not valid for lintFile; \
             the base directory is derived from the file path",
        ));
    }

    reject_unknown_napi_keys(env, &opts_obj, &["vars", "rules"])?;
    let vars = extract_vars_direct(env, &opts_obj)?;
    let (lint_config, lint_warnings) = extract_rules_direct(env, &opts_obj)?;

    Ok((vars, lint_config, lint_warnings))
}

/// Parse options for `lintVirtual` (virtual-module variant).
///
/// Valid keys: `vars`, `rules`. `basePath` is not accepted — virtual modules
/// have no file path; `@import` paths in a virtual module are resolved
/// against the module map, not the filesystem.
fn parse_lint_virtual_opts(env: &Env, opts: Option<Object>) -> napi::Result<LintFileOpts> {
    let Some(opts_obj) = opts else {
        return Ok((None, mds::LintConfig::default(), None));
    };

    if opts_obj.has_named_property("basePath")? {
        return Err(throw_options_error(
            env,
            "option \"basePath\" is not valid for lintVirtual; \
             virtual modules have no file path",
        ));
    }

    reject_unknown_napi_keys(env, &opts_obj, &["vars", "rules"])?;
    let vars = extract_vars_direct(env, &opts_obj)?;
    let (lint_config, lint_warnings) = extract_rules_direct(env, &opts_obj)?;

    Ok((vars, lint_config, lint_warnings))
}

// ── Public lint exports ───────────────────────────────────────────────────────

/// Lint an MDS template source string for static analysis findings.
///
/// Runs the check gate (resolve+validate) first — on a compile error, throws a
/// JS `Error` with the same structure as `compile`. On a clean gate, applies
/// the lint rules and returns the canonical lint result object.
///
/// ## Arguments
///
/// - `source`: MDS template source text.
/// - `opts`: optional configuration object:
///   - `basePath` (string): base directory for resolving `@import` paths.
///   - `vars` (`Record<string, any>`): runtime variable overrides.
///   - `rules` (`Record<string, string>`): per-rule severity overrides
///     (e.g. `{ "shadow-variable": "warn", "unused-variable": "off" }`).
///
/// ## Returns
///
/// On success, the canonical lint JSON object:
/// `{ version: 1, files: [{file, diagnostics: [{rule, severity, message, help, fixable, span, fix_edits},...]},...], truncated: bool, lint_warnings?: string[] }`
///
/// `help`, `span`, and `fix_edits` are always present JSON keys; their value
/// is JSON `null` when the rule emits no hint, produces no source span, or
/// carries no fix edits respectively.  (`span` is `null`, not an absent key.)
///
/// `lint_warnings` is present (non-empty `string[]`) only when unknown rule
/// names were passed in `opts.rules`. On the CLI surface this warning goes to
/// stderr instead; see `--quiet` to suppress it. Unknown severity values still
/// throw `mds::invalid_options`.
///
/// On failure, throws a JS `Error` with the same structure as `compile`.
#[napi]
pub fn lint(env: Env, source: String, opts: Option<Object>) -> napi::Result<serde_json::Value> {
    check_source_size(&env, &source)?;

    let (base_path, vars, lint_config, lint_warnings) = parse_lint_opts(&env, opts)?;

    let result = run_catching(
        &env,
        AssertUnwindSafe(move || {
            mds::lint_str_with(&source, base_path.as_deref(), vars, &lint_config)
        }),
    )?;

    let mut json = result.to_canonical_json();
    // LintResult::to_canonical_json is contractually guaranteed to return a JSON object.
    mds::attach_lint_warnings(
        json.as_object_mut()
            .expect("LintResult::to_canonical_json always returns a JSON object"),
        lint_warnings,
    );
    Ok(json)
}

/// Lint an MDS template file for static analysis findings.
///
/// ## Arguments
///
/// - `path`: path to the `.mds` file to lint.
/// - `opts`: optional configuration object:
///   - `vars` (`Record<string, any>`): runtime variable overrides.
///   - `rules` (`Record<string, string>`): per-rule severity overrides.
///
/// `basePath` is not accepted — the base directory is derived from the file's
/// own directory.
///
/// ## Returns
///
/// Same shape as `lint`. Dependencies in the returned JSON are absolute filesystem paths.
#[napi(js_name = "lintFile")]
pub fn lint_file(env: Env, path: String, opts: Option<Object>) -> napi::Result<serde_json::Value> {
    let (vars, lint_config, lint_warnings) = parse_lint_file_opts(&env, opts)?;

    let path_buf = PathBuf::from(path);
    let result = run_catching(
        &env,
        AssertUnwindSafe(move || mds::lint(&path_buf, vars, &lint_config)),
    )?;

    let mut json = result.to_canonical_json();
    // LintResult::to_canonical_json is contractually guaranteed to return a JSON object.
    mds::attach_lint_warnings(
        json.as_object_mut()
            .expect("LintResult::to_canonical_json always returns a JSON object"),
        lint_warnings,
    );
    Ok(json)
}

/// Lint a multi-module virtual filesystem for static analysis findings.
///
/// Provides an explicit virtual module map and entry point for lint, enabling
/// callers to lint templates without touching the filesystem — useful for
/// editor integrations, LSP servers, and bundler plugins.
///
/// ## Arguments
///
/// - `modules`: `Record<string, string>` mapping module key → source string. At most
///   257 modules and 10 MiB of module text, and apart from them 256 data files (keys
///   ending in `.json`, `.yaml` or `.yml`) and 32 MiB of data text; past a bound is
///   `mds::resource_limit`.
/// - `entry`: the key within `modules` to use as the lint entry point.
/// - `opts`: optional configuration object:
///   - `vars` (`Record<string, any>`): runtime variable overrides.
///   - `rules` (`Record<string, string>`): per-rule severity overrides.
///
/// ## Returns
///
/// Same shape as `lint`.
#[napi(js_name = "lintVirtual")]
pub fn lint_virtual(
    env: Env,
    modules: serde_json::Value,
    entry: String,
    opts: Option<Object>,
) -> napi::Result<serde_json::Value> {
    // Parse the modules map.
    let serde_json::Value::Object(mods_map) = modules else {
        return Err(throw_options_error(
            &env,
            &format!(
                "modules must be a plain object, got {}",
                mds::json_type_name(&modules)
            ),
        ));
    };

    // Convert and validate, enforcing the same count and size caps the WASM and
    // Python bindings apply — the virtual-FS path bypasses the file layer's own
    // size guard, so it must be re-enforced here (defense-in-depth, cross-binding parity).
    // Data file keys have their own count and byte aggregate (#405).
    let data_count = mods_map.keys().filter(|key| mds::is_data_path(key)).count();
    let module_count = mods_map.len() - data_count;
    if module_count > MAX_MODULE_COUNT {
        return Err(throw_resource_limit(
            &env,
            &format!(
                "modules exceeds maximum module count of {MAX_MODULE_COUNT} ({module_count} provided)"
            ),
        ));
    }
    if data_count > mds::MAX_DATA_FILES {
        return Err(throw_resource_limit(
            &env,
            &format!(
                "modules exceeds maximum data file count of {} ({data_count} provided)",
                mds::MAX_DATA_FILES
            ),
        ));
    }
    let mut mods: HashMap<String, String> = HashMap::with_capacity(mods_map.len());
    let mut module_bytes: usize = 0;
    let mut data_bytes: usize = 0;
    for (key, val) in mods_map {
        // A key is caller input, escaped wherever a message names it (#265).
        let shown = mds::escape_path_for_message(&key);
        let serde_json::Value::String(s) = val else {
            return Err(throw_options_error(
                &env,
                &format!("modules[\"{shown}\"] must be a string source"),
            ));
        };
        if s.len() > MAX_SOURCE_SIZE {
            return Err(throw_resource_limit(
                &env,
                &format!(
                    "modules[\"{shown}\"] exceeds maximum size of {MAX_SOURCE_SIZE} bytes ({} bytes provided)",
                    s.len()
                ),
            ));
        }
        let (total, cap, kind) = if mds::is_data_path(&key) {
            (&mut data_bytes, mds::MAX_DATA_BYTES, " data")
        } else {
            (&mut module_bytes, MAX_MODULES_AGGREGATE_SIZE, "")
        };
        *total = total.saturating_add(s.len());
        if *total > cap {
            return Err(throw_resource_limit(
                &env,
                &format!("modules{kind} aggregate size exceeds maximum of {cap} bytes"),
            ));
        }
        mods.insert(key, s);
    }

    let (vars, lint_config, lint_warnings) = parse_lint_virtual_opts(&env, opts)?;

    let result = run_catching(
        &env,
        AssertUnwindSafe(move || mds::lint_virtual(mods, &entry, vars, &lint_config)),
    )?;

    let mut json = result.to_canonical_json();
    // LintResult::to_canonical_json is contractually guaranteed to return a JSON object.
    mds::attach_lint_warnings(
        json.as_object_mut()
            .expect("LintResult::to_canonical_json always returns a JSON object"),
        lint_warnings,
    );
    Ok(json)
}
