//! WebAssembly bindings for the MDS compiler.
//!
//! Exposes [`compile`], [`check`], and [`lint`] to JavaScript via `wasm-bindgen`.
//! All compilation runs against an in-memory virtual filesystem — no
//! OS file access occurs inside the WASM boundary.
//!
//! The step API of URL data entries is [`compile_step`] (`compileStep`), with
//! [`check_network`] (`checkNetwork`) and [`net_limits`] (`netLimits`) for a host
//! sender. No export sends a request: the host sends the requests of a step and gives
//! the responses to the next step.
//!
//! ## Error codes
//!
//! Errors thrown at the WASM boundary carry a `code` property. Codes that
//! originate inside `mds-core` (e.g. `"mds::syntax"`) are defined by
//! [`mds::MdsError`]. The following codes are synthesised here. Only
//! `mds::filename_collision` is **binding-only**: the core crate also returns
//! `mds::internal` and `mds::resource_limit`, and `mds::invalid_options` for the
//! fetch state of a step compile.
//!
//! | Code                      | Meaning                                                                        |
//! |---------------------------|--------------------------------------------------------------------------------|
//! | `mds::internal`           | Unexpected panic on a target that can unwind, or a failed memory-counter check |
//! | `mds::invalid_options`    | Malformed or type-incorrect options object                                     |
//! | `mds::resource_limit`     | Input exceeds an enforced size limit                                           |
//! | `mds::filename_collision` | `options.modules` key collides with `filename`                                 |
//!
//! On wasm32-unknown-unknown a panic is not caught: it traps, and the JS
//! caller gets a `RuntimeError` with no `code` (see `catch_panic`).
//!
//! ## Usage (JavaScript)
//!
//! ```js
//! import init, { compile, check } from 'mds-wasm';
//!
//! await init();
//!
//! const result = compile('Hello {{name}}!\n', {
//!   vars: { name: 'World' },
//!   filename: 'input.mds',
//! });
//! console.log(result.output); // "Hello World!\n"
//!
//! check('Hello {{name}}!\n', { vars: { name: 'World' } });
//! ```

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;

use js_sys::Reflect;
use mds::{format_unknown_keys_error, json_type_name, parse_json_vars, Value, VarsError};
use serde::Serialize;
use wasm_bindgen::prelude::*;

// ── Resource limits ───────────────────────────────────────────────────────────

/// Maximum source string size accepted at the WASM boundary (10 MiB).
///
/// Mirrors `mds::MAX_FILE_SIZE`. The WASM boundary bypasses the file layer,
/// so the limit must be re-enforced here to prevent memory exhaustion.
const MAX_SOURCE_SIZE: usize = mds::MAX_FILE_SIZE as usize;

/// Maximum number of module entries in `options.modules`.
///
/// Permits the entry plus 256 other modules. This input-size bound counts unused
/// entries too. The core separately bounds the resolved graph, including modules
/// still being resolved. Data file keys ([`mds::is_data_path`]) are counted apart,
/// against [`mds::MAX_DATA_FILES`].
const MAX_MODULE_COUNT: usize = 256 + 1;

/// Maximum aggregate byte size of all module values combined (same as source limit).
/// Data file values are counted apart, against [`mds::MAX_DATA_BYTES`].
const MAX_MODULES_AGGREGATE_SIZE: usize = MAX_SOURCE_SIZE;

// ── Defaults ─────────────────────────────────────────────────────────────────

/// Default filename used when the caller does not supply `options.filename`.
///
/// This is the canonical label for all string-source compilations across every
/// surface — imported from `mds_core` so cross-surface `sources[0]` parity
/// (PF-007 / AC-API-06) is enforced by the compiler rather than by comment.
const DEFAULT_FILENAME: &str = mds::STRING_SOURCE_MAP_LABEL;

// ── JS interop primitives ─────────────────────────────────────────────────────

/// Set a property on a JS object, asserting success in debug builds.
///
/// `Reflect::set` only fails on non-extensible or frozen objects; we never
/// pass those, so failure is a programming error. The debug assertion catches
/// it during development without adding overhead in release.
fn set_prop(target: &JsValue, key: &str, value: &JsValue) {
    let ok = Reflect::set(target, &JsValue::from_str(key), value).unwrap_or(false);
    debug_assert!(ok, "Reflect::set failed for key {key:?}");
}

/// Build a JS `Error` with a `code` property.
///
/// Every error thrown at the WASM boundary carries `code` so callers can
/// branch programmatically (e.g. `if (err.code === "mds::syntax") …`).
fn js_error(message: &str, code: &str) -> JsValue {
    let err = js_sys::Error::new(message);
    set_prop(&err, "code", &JsValue::from_str(code));
    err.into()
}

/// Shorthand for a `js_error` with `code = "mds::invalid_options"`.
fn options_error(message: &str) -> JsValue {
    js_error(message, "mds::invalid_options")
}

/// `invalid <field>: <error>` for a value `serde_wasm_bindgen` could not convert.
///
/// The error text names the caller's value — a Symbol's description, verbatim — so it
/// is WIRE-escaped as it enters the message (#418). Only a value that does not convert
/// is worded so: one that converts but breaks a rule of its option is named by its key,
/// `options.<field>["<key>"]: …` (#414).
fn conversion_error(field: &str, e: &serde_wasm_bindgen::Error) -> JsValue {
    options_error(&format!(
        "invalid {field}: {}",
        mds::sanitize_control_chars_wire(&e.to_string())
    ))
}

// ── Error conversion helpers ──────────────────────────────────────────────────

/// Convert an [`mds::MdsError`] into a JS `Error` with structured metadata.
///
/// The returned object is a `js_sys::Error` with additional properties:
/// - `code`: diagnostic code string (e.g. `"mds::syntax"`)
/// - `help`: optional hint string (may be undefined)
/// - `span`: optional `{ offset, length, line, column }` object (may be undefined)
fn mds_error_to_js(err: mds::MdsError) -> JsValue {
    let serialized = err.serialize();

    let js_err = js_sys::Error::new(&serialized.message);
    set_prop(&js_err, "code", &JsValue::from_str(&serialized.code));

    if let Some(help) = &serialized.help {
        set_prop(&js_err, "help", &JsValue::from_str(help));
    }

    if let Some(span) = &serialized.span {
        let span_obj = span_to_js(span);
        set_prop(&js_err, "span", &span_obj);
    }

    js_err.into()
}

/// Serialise a [`mds::SerializedSpan`] into a plain JS object.
///
/// Always sets `offset` and `length`; sets `line` and `column` only when
/// the compiler was able to resolve them from the source text.
fn span_to_js(span: &mds::SerializedSpan) -> js_sys::Object {
    let obj = js_sys::Object::new();
    set_prop(&obj, "offset", &JsValue::from_f64(span.offset as f64));
    set_prop(&obj, "length", &JsValue::from_f64(span.length as f64));
    if let Some(line) = span.line {
        set_prop(&obj, "line", &JsValue::from_f64(line as f64));
    }
    if let Some(column) = span.column {
        set_prop(&obj, "column", &JsValue::from_f64(column as f64));
    }
    obj
}

/// Wrap a fallible closure in `catch_unwind`. On a target that can unwind, a
/// panic becomes a JS `Error` value with `code = "mds::internal"`.
///
/// wasm32-unknown-unknown cannot unwind, whatever the workspace `panic`
/// setting is. There a panic traps before `catch_unwind` returns: the JS
/// caller gets a `RuntimeError` ("unreachable") that has no `code`.
///
/// `AssertUnwindSafe` is required because the closure captures data that is
/// not `UnwindSafe` by default (e.g. `String`, `HashMap`). Callers ensure
/// this is safe by cloning all captured data before calling `catch_panic`.
///
/// The public error message is deliberately generic to avoid leaking internal
/// paths or assertion details. The raw panic payload is attached as `detail`
/// for debugging purposes only — callers should not rely on its format.
fn catch_panic<F, T>(f: F) -> Result<T, JsValue>
where
    F: std::panic::UnwindSafe + FnOnce() -> Result<T, JsValue>,
{
    std::panic::catch_unwind(f).unwrap_or_else(|payload| {
        let err = js_error("internal compiler error", "mds::internal");

        // The raw panic payload may contain absolute filesystem paths from Rust
        // source locations or assertion messages. Only expose it when the
        // `debug-panics` feature is enabled so that production WASM builds
        // never leak internal paths to untrusted JS callers.
        #[cfg(feature = "debug-panics")]
        {
            let detail = if let Some(s) = payload.downcast_ref::<&str>() {
                JsValue::from_str(s)
            } else if let Some(s) = payload.downcast_ref::<String>() {
                JsValue::from_str(s)
            } else {
                JsValue::from_str("unknown panic payload")
            };
            set_prop(&err, "detail", &detail);
        }

        // Suppress unused-variable warning in non-debug builds.
        #[cfg(not(feature = "debug-panics"))]
        let _ = payload;

        Err(err)
    })
}

// ── Options parsing ───────────────────────────────────────────────────────────

/// Parsed options extracted from the JS options object.
struct ParsedOptions {
    filename: String,
    extra_modules: HashMap<String, String>,
    /// Other keys imports may reach a module by (`moduleAliases`).
    module_aliases: HashMap<String, String>,
    vars: Option<HashMap<String, Value>>,
    /// Whether to generate a Source Map v3 document (`sourceMap` option).
    source_map: bool,
    /// Whether to embed source file contents in the map (`sourcesContent` option).
    include_sources_content: bool,
}

impl Default for ParsedOptions {
    fn default() -> Self {
        ParsedOptions {
            filename: DEFAULT_FILENAME.to_string(),
            extra_modules: HashMap::new(),
            module_aliases: HashMap::new(),
            vars: None,
            source_map: false,
            include_sources_content: false,
        }
    }
}

/// Reject any JS object key that is not in the `known` list.
///
/// Iterates `js_sys::Object::keys(obj)` and collects all unknowns before
/// returning, so the error message names every offending key at once.
fn reject_unknown_wasm_keys(obj: &js_sys::Object, known: &[&str]) -> Result<(), JsValue> {
    let key_array = js_sys::Object::keys(obj);
    // Collect owned strings first; as_string() returns Option<String>.
    let unknown_owned: Vec<String> = (0..key_array.length())
        .filter_map(|i| key_array.get(i).as_string())
        .filter(|k| !known.contains(&k.as_str()))
        .collect();
    if unknown_owned.is_empty() {
        return Ok(());
    }
    let unknowns: Vec<&str> = unknown_owned.iter().map(String::as_str).collect();
    Err(options_error(&format_unknown_keys_error(&unknowns, known)))
}

/// Get a property from a JS object via Reflect, returning `JsValue::UNDEFINED` on failure.
fn get_prop_js(obj: &js_sys::Object, key: &str) -> JsValue {
    Reflect::get(obj, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

/// Extract and validate the `filename` field from the options object.
fn extract_filename(obj: &js_sys::Object) -> Result<String, JsValue> {
    let val = get_prop_js(obj, "filename");
    if val.is_undefined() || val.is_null() {
        return Ok(DEFAULT_FILENAME.to_string());
    }
    match val.as_string() {
        Some(s) if s.trim().is_empty() => {
            Err(options_error("options.filename must be a non-empty string"))
        }
        Some(s) => Ok(s),
        None => Err(options_error(&format!(
            "options.filename must be a string, got {}",
            js_type_name(&val)
        ))),
    }
}

/// Return a human-readable JS value type name for error diagnostics.
fn js_type_name(v: &JsValue) -> &'static str {
    if v.is_null() {
        "null"
    } else if v.is_undefined() {
        "undefined"
    } else if v.as_bool().is_some() {
        "boolean"
    } else if v.as_f64().is_some() {
        "number"
    } else if v.as_string().is_some() {
        "string"
    } else if js_sys::Array::is_array(v) {
        "array"
    } else {
        "object"
    }
}

/// Extract and validate the `modules` field from the options object.
///
/// Deserializes only the modules sub-value via serde_wasm_bindgen for
/// structured access. Enforces module count and size limits.
fn extract_modules(obj: &js_sys::Object) -> Result<HashMap<String, String>, JsValue> {
    let val = get_prop_js(obj, "modules");
    if val.is_undefined() || val.is_null() {
        return Ok(HashMap::new());
    }
    // Deserialize only the modules sub-object.
    let modules_json: serde_json::Value =
        serde_wasm_bindgen::from_value(val).map_err(|e| conversion_error("options.modules", &e))?;
    // Reuse the existing parse_modules logic on the deserialized sub-map.
    let serde_json::Value::Object(mods_map) = modules_json else {
        return Err(options_error(&format!(
            "options.modules must be a plain object, got {}",
            json_type_name(&modules_json)
        )));
    };
    parse_modules_from_map(mods_map, "options.modules")
}

/// Parse a modules map (after deserialization) into HashMap<String, String>.
///
/// `field_label` names the field in error messages (e.g. `"options.modules"` for the
/// compile/check path where modules are nested under `options`, or `"modules"` for
/// `lintVirtual` where the map is a top-level positional argument).
///
/// Extracted from the original `parse_modules` to allow reuse by `extract_modules` and
/// `lint_virtual`.
///
/// A key with a data extension ([`mds::is_data_path`]) is a data file: data files have
/// their own count and byte aggregate (#405), with the napi and Python messages.
fn parse_modules_from_map(
    mods: serde_json::Map<String, serde_json::Value>,
    field_label: &str,
) -> Result<HashMap<String, String>, JsValue> {
    let data_count = mods.keys().filter(|key| mds::is_data_path(key)).count();
    let module_count = mods.len() - data_count;
    if module_count > MAX_MODULE_COUNT {
        return Err(js_error(
            &format!(
                "{field_label} exceeds maximum module count of {MAX_MODULE_COUNT} ({module_count} provided)"
            ),
            "mds::resource_limit",
        ));
    }
    if data_count > mds::MAX_DATA_FILES {
        return Err(js_error(
            &format!(
                "{field_label} exceeds maximum data file count of {} ({data_count} provided)",
                mds::MAX_DATA_FILES
            ),
            "mds::resource_limit",
        ));
    }

    let mut result = HashMap::with_capacity(mods.len());
    let mut module_bytes: usize = 0;
    let mut data_bytes: usize = 0;

    for (key, val) in mods {
        // A key is caller input, escaped wherever a message names it (#265).
        let shown = mds::escape_path_for_message(&key);
        match val {
            serde_json::Value::String(s) => {
                if s.len() > MAX_SOURCE_SIZE {
                    return Err(js_error(
                        &format!(
                            "{field_label}[\"{shown}\"] exceeds maximum size of {} bytes ({} bytes provided)",
                            MAX_SOURCE_SIZE,
                            s.len()
                        ),
                        "mds::resource_limit",
                    ));
                }
                let (total, cap, kind) = if mds::is_data_path(&key) {
                    (&mut data_bytes, mds::MAX_DATA_BYTES, " data")
                } else {
                    (&mut module_bytes, MAX_MODULES_AGGREGATE_SIZE, "")
                };
                *total = total.saturating_add(s.len());
                if *total > cap {
                    return Err(js_error(
                        &format!(
                            "{field_label}{kind} aggregate size exceeds maximum of {cap} bytes"
                        ),
                        "mds::resource_limit",
                    ));
                }
                result.insert(key, s);
            }
            other => {
                return Err(options_error(&format!(
                    "{field_label}[\"{shown}\"] must be a string, got {}",
                    json_type_name(&other)
                )));
            }
        }
    }
    Ok(result)
}

/// Extract the `moduleAliases` field from the options object: a plain object of
/// strings, an import key → the key of the module it names.
///
/// Bounded as `modules` is, before the map is collected (#414): more than
/// [`mds::MAX_MODULE_ALIASES`] aliases, or aliases and module keys that together pass
/// [`MAX_MODULES_AGGREGATE_SIZE`] bytes, is `mds::resource_limit` — the bounds
/// [`mds::VirtualFs::with_aliases`] applies too. Otherwise only its shape is checked
/// here; [`virtual_fs`] checks every alias and module key it names against the modules.
fn extract_module_aliases(obj: &js_sys::Object) -> Result<HashMap<String, String>, JsValue> {
    let val = get_prop_js(obj, "moduleAliases");
    if val.is_undefined() || val.is_null() {
        return Ok(HashMap::new());
    }
    let aliases_json: serde_json::Value = serde_wasm_bindgen::from_value(val)
        .map_err(|e| conversion_error("options.moduleAliases", &e))?;
    let serde_json::Value::Object(aliases) = aliases_json else {
        return Err(options_error(&format!(
            "options.moduleAliases must be a plain object, got {}",
            json_type_name(&aliases_json)
        )));
    };
    if aliases.len() > mds::MAX_MODULE_ALIASES {
        return Err(js_error(
            &format!(
                "options.moduleAliases exceeds maximum alias count of {} ({} provided)",
                mds::MAX_MODULE_ALIASES,
                aliases.len()
            ),
            "mds::resource_limit",
        ));
    }
    let mut result = HashMap::with_capacity(aliases.len());
    let mut aggregate_size: usize = 0;
    for (alias, target) in aliases {
        let target = match target {
            serde_json::Value::String(target) => target,
            other => {
                return Err(options_error(&format!(
                    "options.moduleAliases[\"{}\"] must be a string, got {}",
                    mds::escape_path_for_message(&alias),
                    json_type_name(&other)
                )))
            }
        };
        aggregate_size = aggregate_size
            .saturating_add(alias.len())
            .saturating_add(target.len());
        if aggregate_size > MAX_MODULES_AGGREGATE_SIZE {
            return Err(js_error(
                &format!(
                    "options.moduleAliases aggregate size exceeds maximum of {} bytes",
                    MAX_MODULES_AGGREGATE_SIZE
                ),
                "mds::resource_limit",
            ));
        }
        result.insert(alias, target);
    }
    Ok(result)
}

/// The virtual filesystem of a compile: `modules`, with `aliases` checked against
/// them (#414). An alias that is not a module key, or names no module, is refused
/// with `mds::invalid_options`, named by its key as a value of the wrong type is:
/// `options.moduleAliases["<alias>"]: <reason>`.
fn virtual_fs(
    modules: HashMap<String, String>,
    aliases: HashMap<String, String>,
) -> Result<mds::VirtualFs, JsValue> {
    mds::VirtualFs::new(modules)
        .with_aliases(aliases)
        .map_err(|e| match e {
            // mds-core escaped the alias, and any module key the reason names.
            mds::ModuleAliasError::Refused { alias, reason, .. } => {
                options_error(&format!("options.moduleAliases[\"{alias}\"]: {reason}"))
            }
            // A map past a bound, which `extract_module_aliases` has refused already.
            other => mds_error_to_js(other.into()),
        })
}

// The one read of `vars` and `rules` (#483). serde_wasm_bindgen reads a BigInt as a
// number, and a getter or a Proxy can give a different value at each read. So the
// snippet reads each value once and builds a new copy, which is all that
// serde_wasm_bindgen then reads. It refuses what the napi walk refuses, in its
// order and words: a BigInt, nesting deeper than 1024 levels and more than
// 1,000,000 values. Any throw in the walk becomes `mds::invalid_options`.
//
// - Keys are own enumerable keys (`Object.keys`), set with `defineProperty`, so an
//   own `__proto__` key stays a key of the copy.
// - A typed array (an ArrayBuffer view that is iterable) or an ArrayBuffer goes
//   through as it is, as the napi walk skips it: serde_wasm_bindgen refuses it by
//   its type and reads no item of it. A DataView is not iterable, so
//   serde_wasm_bindgen would read its own keys: the walk copies it as an object.
// - A Map, a Set or another object is copied by its own keys only.
#[wasm_bindgen(inline_js = r#"
export function plain_copy(value, field) {
  let detail = "a value could not be read";
  const refuse = (text) => {
    detail = text;
    throw new Error(text);
  };
  const own = (target, key, item) =>
    Object.defineProperty(target, key, { value: item, enumerable: true, writable: true, configurable: true });
  try {
    const root = [value];
    const pending = [[value, 0, root, 0]];
    let admitted = 1;
    while (pending.length > 0) {
      const [item, depth, target, key] = pending.pop();
      if (typeof item === "bigint") refuse("typeof BigInt value could not be deserialized");
      if (typeof item !== "object" || item === null) continue;
      if ((ArrayBuffer.isView(item) && Symbol.iterator in item) || item instanceof ArrayBuffer) continue;
      if (depth >= 1024) refuse("value nesting exceeds maximum depth of 1024");
      const array = Array.isArray(item);
      const keys = array ? null : Object.keys(item);
      const length = array ? item.length >>> 0 : keys.length;
      admitted += length;
      if (admitted > 1000000) refuse("value has more than 1000000 entries");
      const copy = array ? [] : {};
      own(target, key, copy);
      for (let index = 0; index < length; index += 1) {
        const name = array ? index : keys[index];
        const child = item[name];
        own(copy, name, child);
        pending.push([child, depth + 1, copy, name]);
      }
    }
    return root[0];
  } catch {
    const error = new Error(`invalid ${field}: InvalidArg, ${detail}`);
    error.code = "mds::invalid_options";
    throw error;
  }
}
"#)]
extern "C" {
    #[wasm_bindgen(catch)]
    fn plain_copy(value: &JsValue, field: &str) -> Result<JsValue, JsValue>;
}

/// Extract and validate the `vars` field from the options object.
///
/// Copies only the vars sub-value once through `plain_copy`, deserializes the
/// copy via serde_wasm_bindgen, then delegates to the shared `parse_json_vars`
/// from mds-core.
fn extract_vars(obj: &js_sys::Object) -> Result<Option<HashMap<String, Value>>, JsValue> {
    let val = get_prop_js(obj, "vars");
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    let field = "options.vars";
    let val = plain_copy(&val, field)?;
    let vars_json: serde_json::Value =
        serde_wasm_bindgen::from_value(val).map_err(|e| conversion_error(field, &e))?;
    parse_json_vars(vars_json).map(Some).map_err(|e| match e {
        VarsError::InvalidType(msg) => options_error(&msg),
        VarsError::Conversion(mds_err) => mds_error_to_js(mds_err),
        // VarsError is #[non_exhaustive]; handle future variants gracefully.
        _ => options_error(&format!("vars error: {e}")),
    })
}

/// Extract and validate a boolean field from the options object.
///
/// Returns `default_val` when the key is absent, undefined, or null.
/// Errors on non-boolean types.
fn extract_bool_wasm(obj: &js_sys::Object, key: &str, default_val: bool) -> Result<bool, JsValue> {
    let val = get_prop_js(obj, key);
    if val.is_undefined() || val.is_null() {
        return Ok(default_val);
    }
    val.as_bool().ok_or_else(|| {
        options_error(&format!(
            "options.{key} must be a boolean, got {}",
            js_type_name(&val)
        ))
    })
}

/// Extract and validate the `sourceMap` and `sourcesContent` options.
///
/// Delegates the cross-field constraint check to [`mds::CompileOptions::validate`] —
/// the single enforcement point (avoids PF-004/PF-005).
fn extract_compile_options_wasm(obj: &js_sys::Object) -> Result<mds::CompileOptions, JsValue> {
    let source_map = extract_bool_wasm(obj, "sourceMap", false)?;
    let include_sources_content = extract_bool_wasm(obj, "sourcesContent", false)?;
    let opts = mds::CompileOptions::default()
        .with_source_map(source_map)
        .with_include_sources_content(include_sources_content);
    opts.validate().map_err(|_| {
        options_error("option \"sourcesContent\" requires \"sourceMap\" to be true")
    })?;
    Ok(opts)
}

/// Parse the JS options argument into structured Rust data.
///
/// - `options` may be `null` or `undefined` — all fields default.
/// - `filename`: string key for the source in the virtual FS; default `"input.mds"`.
/// - `modules`: `Record<string, string>` of additional virtual files.
/// - `moduleAliases`: `Record<string, string>` of other keys imports reach a module by.
/// - `vars`: `Record<string, any>` of runtime variable overrides.
/// - `sourceMap`: enable Source Map v3 generation (default `false`).
/// - `sourcesContent`: embed source file content in the map (requires `sourceMap`).
fn parse_options(options: JsValue) -> Result<ParsedOptions, JsValue> {
    // null / undefined → all defaults
    if options.is_null() || options.is_undefined() {
        return Ok(ParsedOptions::default());
    }

    // Reject non-objects (including arrays).
    if !options.is_object() || js_sys::Array::is_array(&options) {
        return Err(options_error("options must be a plain object"));
    }

    // SAFETY: we verified options.is_object() above.
    let obj: js_sys::Object = options.unchecked_into();

    reject_unknown_wasm_keys(&obj, &COMPILE_KEYS)?;
    read_compile_options(&obj)
}

/// The keys of the `compile` options. The `network` key is not one of them: a plain
/// compile never opens the network.
const COMPILE_KEYS: [&str; 6] = [
    "filename",
    "modules",
    "moduleAliases",
    "vars",
    "sourceMap",
    "sourcesContent",
];

/// Read the `compile` options of `obj`, whose keys the caller has checked.
fn read_compile_options(obj: &js_sys::Object) -> Result<ParsedOptions, JsValue> {
    let filename = extract_filename(obj)?;
    let extra_modules = extract_modules(obj)?;
    let module_aliases = extract_module_aliases(obj)?;
    let vars = extract_vars(obj)?;
    let compile_opts = extract_compile_options_wasm(obj)?;

    Ok(ParsedOptions {
        filename,
        extra_modules,
        module_aliases,
        vars,
        source_map: compile_opts.source_map,
        include_sources_content: compile_opts.include_sources_content,
    })
}

// ── Step options ──────────────────────────────────────────────────────────────

/// The keys of the `compileStep` options: the `compile` keys and `network`.
const COMPILE_STEP_KEYS: [&str; 7] = [
    "filename",
    "modules",
    "moduleAliases",
    "vars",
    "sourceMap",
    "sourcesContent",
    "network",
];

/// Read a step input, the network option or the fetch state, as JSON. The value is read
/// once, through `plain_copy`, as `vars` is. A value that does not convert fails with
/// fixed text: the network option holds secret values and the run key, and the text of
/// the converter can show a value.
fn step_json(value: &JsValue, field: &str) -> Result<serde_json::Value, JsValue> {
    let copy = plain_copy(value, field)?;
    serde_wasm_bindgen::from_value(copy)
        .map_err(|_| options_error(&format!("invalid {field}: a value is not a JSON value")))
}

/// Parse the JS options of `compileStep`: the `compile` options and the network option,
/// which is required. The network option is the grant, with the run key of the compile
/// ([`mds::RunKeyRule::Required`]); the core parses it, in the JS spelling.
fn parse_step_options(options: JsValue) -> Result<(ParsedOptions, mds::FetchContext), JsValue> {
    let missing = || options_error("options needs the key \"network\"");
    if options.is_null() || options.is_undefined() {
        return Err(missing());
    }
    if !options.is_object() || js_sys::Array::is_array(&options) {
        return Err(options_error("options must be a plain object"));
    }
    // SAFETY: we verified options.is_object() above.
    let obj: js_sys::Object = options.unchecked_into();
    reject_unknown_wasm_keys(&obj, &COMPILE_STEP_KEYS)?;

    let network = get_prop_js(&obj, "network");
    if network.is_null() || network.is_undefined() {
        return Err(missing());
    }
    let network = mds::NetworkOptions::from_json(
        &step_json(&network, "options.network")?,
        mds::NetworkKeys::JS,
        mds::RunKeyRule::Required,
    )
    .map_err(mds_error_to_js)?;
    let (policy, key) = network.into_parts();
    // The required rule gives a run key or an error. No run key is never a default key.
    let key = key.ok_or_else(|| options_error("options.network needs the key \"runKey\""))?;
    Ok((
        read_compile_options(&obj)?,
        mds::FetchContext::new(policy, key),
    ))
}

/// The failure kind of the state form for an origin that the allow list refuses.
const ORIGIN_REFUSED: &str = "origin-refused";

/// The failure kind of the state form for an address in a refused range.
const ADDRESS_REFUSED: &str = "address-refused";

/// The failure kind of the state form for a method that the method check refuses.
const METHOD_REFUSED: &str = "method-refused";

/// Whether `url` is URL text that the strict parser of the core accepts, with an origin
/// in the allow list of `policy`. Each other value is refused.
fn origin_allowed(policy: &mds::NetworkPolicy, url: &JsValue) -> bool {
    url.as_string()
        .and_then(|text| mds::CheckedUrl::parse(&text).ok())
        .is_some_and(|url| policy.check_allow_list(&url.origin()).is_ok())
}

/// Whether `method` is an exact upper-case method name ([`mds::Method::parse`]) that the
/// method check of `policy` passes ([`mds::NetworkPolicy::check_method`]). Each other
/// value is refused.
fn method_allowed(policy: &mds::NetworkPolicy, method: &JsValue) -> bool {
    method
        .as_string()
        .and_then(|text| mds::Method::parse(&text))
        .is_some_and(|method| policy.check_method(method).is_ok())
}

/// Whether `address` is `{ip, port}` that the address check of `policy` passes: IP
/// address text and an integer port from 0 to 65535. Each other value is refused.
fn address_allowed(policy: &mds::NetworkPolicy, address: &JsValue) -> bool {
    socket_address(address).is_some_and(|address| policy.check_address(address).is_ok())
}

/// The socket address of `{ip, port}`, or `None` for each other value.
fn socket_address(value: &JsValue) -> Option<std::net::SocketAddr> {
    if !value.is_object() {
        return None;
    }
    let obj: &js_sys::Object = value.unchecked_ref();
    let ip: std::net::IpAddr = get_prop_js(obj, "ip").as_string()?.parse().ok()?;
    let port: u16 = serde_wasm_bindgen::from_value(get_prop_js(obj, "port")).ok()?;
    Some(std::net::SocketAddr::new(ip, port))
}

// ── Lint options ──────────────────────────────────────────────────────────────

/// Parsed options for the `lint` and `lint_virtual` functions.
///
/// Extends the standard options with a `rules` field — absent in `compile`/`check`.
///
/// `lint_warnings` is populated (non-empty) when unknown rule names are found;
/// callers add it to the returned JSON as `lint_warnings: string[]` (D8 binding channel).
struct ParsedLintOptions {
    /// Standard options (filename, extra_modules, vars).
    opts: ParsedOptions,
    /// Per-rule severity overrides parsed from `options.rules`.
    lint_config: mds::LintConfig,
    /// Warning message for unknown rule names, if any (AC-224-1 D8 channel).
    lint_warnings: Option<String>,
}

/// Extract and validate the `rules` field from a lint options object.
///
/// `options.rules` is an optional `Record<string, string>` where keys are rule
/// names and values are severity strings (`"off"` | `"info"` | `"warn"` | `"error"`).
/// An absent or null/undefined `rules` key returns the default config (all rules at
/// built-in defaults). An unknown severity VALUE is a hard error (closed enum).
///
/// D8 (AC-224-1): unknown rule NAMES are detected and returned as warning strings.
/// Callers surface them via `lint_warnings` in the returned JSON object.
fn extract_rules(obj: &js_sys::Object) -> Result<(mds::LintConfig, Option<String>), JsValue> {
    let val = get_prop_js(obj, "rules");
    if val.is_undefined() || val.is_null() {
        return Ok((mds::LintConfig::default(), None));
    }
    // Copy the rules sub-value once, then deserialize the copy.
    let field = "options.rules";
    let val = plain_copy(&val, field)?;
    let rules_json: serde_json::Value =
        serde_wasm_bindgen::from_value(val).map_err(|e| conversion_error(field, &e))?;
    let serde_json::Value::Object(rules_map) = rules_json else {
        return Err(options_error(&format!(
            "options.rules must be a plain object, got {}",
            json_type_name(&rules_json)
        )));
    };

    // mds-core parses every severity and words the error, the rule name and the value
    // escaped, as it does for napi and Python (#418).
    let rules = mds::parse_rule_severities(rules_map, "options.rules")
        .map_err(|message| options_error(&message))?;
    // D8: detect unknown rule names and build config in one step via
    // from_rules_checked. The return type structurally forces the caller
    // to handle the unknowns report — a fifth caller cannot accidentally
    // omit the detection step (review finding: config.rs:104).
    let (lint_config, unknown) = mds::LintConfig::from_rules_checked(rules);
    let lint_warnings = unknown.map(|u| mds::format_unknown_rule_names_warning(&u));
    Ok((lint_config, lint_warnings))
}

/// Parse the JS options for `lint` and `lint_virtual`.
///
/// Same as `parse_options` but also accepts a `rules` key:
/// - `filename`, `modules`, `vars`: inherited from the standard options.
/// - `rules`: `Record<string, string>` of per-rule severity overrides.
fn parse_lint_options(options: JsValue) -> Result<ParsedLintOptions, JsValue> {
    // null / undefined → all defaults.
    if options.is_null() || options.is_undefined() {
        return Ok(ParsedLintOptions {
            opts: ParsedOptions::default(),
            lint_config: mds::LintConfig::default(),
            lint_warnings: None,
        });
    }

    // Reject non-objects (including arrays).
    if !options.is_object() || js_sys::Array::is_array(&options) {
        return Err(options_error("options must be a plain object"));
    }

    // SAFETY: we verified options.is_object() above.
    let obj: js_sys::Object = options.unchecked_into();

    reject_unknown_wasm_keys(
        &obj,
        &["filename", "modules", "moduleAliases", "vars", "rules"],
    )?;

    let filename = extract_filename(&obj)?;
    let extra_modules = extract_modules(&obj)?;
    let module_aliases = extract_module_aliases(&obj)?;
    let vars = extract_vars(&obj)?;
    let (lint_config, lint_warnings) = extract_rules(&obj)?;

    Ok(ParsedLintOptions {
        opts: ParsedOptions {
            filename,
            extra_modules,
            module_aliases,
            vars,
            source_map: false,
            include_sources_content: false,
        },
        lint_config,
        lint_warnings,
    })
}

/// Parse the JS options for the `check` function.
///
/// `check` performs validation only — it does not produce a Source Map.
/// Passing `sourceMap` or `sourcesContent` is therefore a caller error:
/// both keys are rejected with `mds::invalid_options`, matching the
/// `packages/mds` `CheckOptions` type split (V-11) and napi behaviour.
///
/// Valid keys: `filename`, `modules`, `moduleAliases`, `vars`.
fn parse_check_options(options: JsValue) -> Result<ParsedOptions, JsValue> {
    // null / undefined → all defaults.
    if options.is_null() || options.is_undefined() {
        return Ok(ParsedOptions::default());
    }

    // Reject non-objects (including arrays).
    if !options.is_object() || js_sys::Array::is_array(&options) {
        return Err(options_error("options must be a plain object"));
    }

    // SAFETY: we verified options.is_object() above.
    let obj: js_sys::Object = options.unchecked_into();

    reject_unknown_wasm_keys(&obj, &["filename", "modules", "moduleAliases", "vars"])?;

    let filename = extract_filename(&obj)?;
    let extra_modules = extract_modules(&obj)?;
    let module_aliases = extract_module_aliases(&obj)?;
    let vars = extract_vars(&obj)?;

    Ok(ParsedOptions {
        filename,
        extra_modules,
        module_aliases,
        vars,
        source_map: false,
        include_sources_content: false,
    })
}

/// Parse the JS options for `lint_virtual` (no `filename` or `modules` — those are
/// explicit parameters).
///
/// Valid keys: `vars`, `rules`.
fn parse_lint_virtual_options(options: JsValue) -> Result<ParsedLintOptions, JsValue> {
    if options.is_null() || options.is_undefined() {
        return Ok(ParsedLintOptions {
            opts: ParsedOptions::default(),
            lint_config: mds::LintConfig::default(),
            lint_warnings: None,
        });
    }

    if !options.is_object() || js_sys::Array::is_array(&options) {
        return Err(options_error("options must be a plain object"));
    }

    // SAFETY: we verified options.is_object() above.
    let obj: js_sys::Object = options.unchecked_into();

    reject_unknown_wasm_keys(&obj, &["vars", "rules"])?;

    let vars = extract_vars(&obj)?;
    let (lint_config, lint_warnings) = extract_rules(&obj)?;

    Ok(ParsedLintOptions {
        opts: ParsedOptions {
            filename: DEFAULT_FILENAME.to_string(),
            extra_modules: HashMap::new(),
            module_aliases: HashMap::new(),
            vars,
            source_map: false,
            include_sources_content: false,
        },
        lint_config,
        lint_warnings,
    })
}

/// Build the virtual filesystem module map.
///
/// Inserts `source` under `filename`, then merges `extra_modules`. Returns
/// an error if `extra_modules` already contains `filename` (collision).
fn build_modules(
    source: String,
    filename: &str,
    extra_modules: HashMap<String, String>,
) -> Result<HashMap<String, String>, JsValue> {
    if extra_modules.contains_key(filename) {
        return Err(js_error(
            &format!(
                "options.modules already contains key \"{}\"; this would shadow the source — use a different filename",
                mds::escape_path_for_message(filename)
            ),
            "mds::filename_collision",
        ));
    }

    let mut modules = extra_modules;
    modules.insert(filename.to_string(), source);
    Ok(modules)
}

/// Guard against oversized source inputs before entering the compilation path.
fn check_source_size(source: &str) -> Result<(), JsValue> {
    if source.len() > MAX_SOURCE_SIZE {
        return Err(js_error(
            &format!(
                "source exceeds maximum size of {} bytes ({} bytes provided)",
                MAX_SOURCE_SIZE,
                source.len()
            ),
            "mds::resource_limit",
        ));
    }
    Ok(())
}

// ── Output types ──────────────────────────────────────────────────────────────

/// Serializable output for the `check` function.
#[derive(Serialize)]
struct CheckOutput {
    warnings: Vec<String>,
}

/// Serialize a value to JS using the JSON-compatible serializer.
///
/// This ensures maps/structs become plain JS objects (not `Map` instances),
/// matching the behavior JavaScript callers expect from a JSON-like API.
fn to_js<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    value
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|e| js_error(&format!("failed to serialize result: {e}"), "mds::internal"))
}

/// Build the canonical `{ kind, <active-payload>, warnings, dependencies }` JS object
/// from a [`mds::CompileResult`].
///
/// Delegates to [`mds::CompileResult::to_canonical_json`], the single authoritative
/// implementation shared with the NAPI binding (AC-API-13: both bindings must produce
/// byte-identical wire output). The resulting `serde_json::Value` is then converted to
/// a `JsValue` via the JSON-compatible serializer.
fn build_canonical_js(result: mds::CompileResult) -> Result<JsValue, JsValue> {
    to_js(&result.to_canonical_json())
}

// ── Public WASM exports ───────────────────────────────────────────────────────

/// Compile an MDS template source string and return a structured result object.
///
/// ## Arguments
///
/// - `source`: MDS template source text.
/// - `options`: optional configuration object with the following optional fields:
///   - `filename` (string, default `"input.mds"`): the entry module key.
///   - `modules` (`Record<string, string>`): additional virtual modules for import
///     resolution, and the text of the local data files that `data:` entries name. At
///     most 257 modules and 10 MiB of module text, and apart from them
///     [`mds::MAX_DATA_FILES`] data files ([`mds::is_data_path`]) and
///     [`mds::MAX_DATA_BYTES`] bytes of data text; past a bound is `mds::resource_limit`.
///   - `moduleAliases` (`Record<string, string>`): other keys an import may reach a module
///     by — the key an import resolves to → the key of the module in `modules` (or
///     `filename`) it names ([`mds::VirtualFs::with_aliases`]); each is checked as a module
///     key, and a malformed or dangling alias is `mds::invalid_options`.
///   - `vars` (`Record<string, any>`): runtime variable overrides.
///
/// ## Returns
///
/// On success, a JS discriminated-union object:
/// - Markdown: `{ kind: "markdown", output: string, warnings: string[], dependencies: string[] }`
/// - Messages: `{ kind: "messages", messages: [{role,content},...], warnings: string[], dependencies: string[] }`
///
/// The inactive payload field is absent — a markdown result has no `messages` key;
/// a messages result has no `output` key. `dependencies` lists the imported modules,
/// then the data files that the compile read ([`mds::CompileResult::dependencies`]).
///
/// On failure, throws a JS `Error` with additional properties:
/// - `code`: diagnostic code (e.g. `"mds::syntax"`)
/// - `help`: optional hint (may be absent)
/// - `span`: optional `{ offset, length, line?, column? }` (may be absent)
///
/// ## Example (JavaScript)
///
/// ```js
/// const result = compile('Hello {{name}}!\n', { vars: { name: 'World' } });
/// console.log(result.kind);   // "markdown"
/// console.log(result.output); // "Hello World!\n"
/// ```
#[wasm_bindgen]
pub fn compile(source: &str, options: JsValue) -> Result<JsValue, JsValue> {
    check_source_size(source)?;

    // Owned String required so the closure satisfies UnwindSafe.
    let source = source.to_string();

    catch_panic(AssertUnwindSafe(move || {
        let opts = parse_options(options)?;
        let compile_opts = mds::CompileOptions::default()
            .with_source_map(opts.source_map)
            .with_include_sources_content(opts.include_sources_content);
        let modules = build_modules(source, &opts.filename, opts.extra_modules)?;
        let fs = virtual_fs(modules, opts.module_aliases)?;
        let result = mds::compile_virtual_fs(fs, &opts.filename, opts.vars, compile_opts)
            .map_err(mds_error_to_js)?;

        build_canonical_js(result)
    }))
}

/// One step compile of an MDS template with URL data entries: the start and the resume
/// of the step API ([`mds::compile_step_virtual_fs`]).
///
/// Each call is a fresh compile. It derives every request again, runs every check
/// again and binds the responses of `state`. A host sends each request of a `need`
/// step, adds each response under its request ID, and calls again with the same
/// options until the step is `done`.
///
/// ## Arguments
///
/// - `source`: MDS template source text.
/// - `options`: the [`compile`] options and `network`, which is required:
///   `{ allow, allowImports?, secrets?, runKey, allowMethods?, repeatedBuild?,
///   allowRepeatedMethods?, strictOrigins? }` ([`mds::NetworkOptions::from_json`], JS
///   spelling). `runKey` is 64 lower-case hex digits: the caller makes one random key
///   for each compile and keeps it for every step of that compile. Never log it. A host
///   that compiles again on a change (a watch or a dev server) sets `repeatedBuild`.
/// - `state`: the fetch state, `{ responses: {} }` at the start
///   ([`mds::FetchState::from_json`]).
///
/// ## Returns
///
/// The step form ([`mds::Step::to_canonical_json`]):
/// `{ kind: "need", requests: [...], bodyBytesLeft }` or `{ kind: "done", result }`,
/// where `result` has the shape of a [`compile`] result.
///
/// The raw `compileStep` export returns the plain need form when a compile needs a request.
/// Each request has enumerable fields for the expanded URL and the headers, and a request
/// with a body has the body bytes as base64 text.
/// A text header can contain a runtime value.
/// A secret header has only a descriptor with its secret name and prefix, not the secret value.
/// Give the need form to the sender only. Do not log or stringify it.
///
/// On failure, throws a JS `Error` with the same structure as [`compile`]. A bad
/// network option or state is `mds::invalid_options`, and its message shows no value.
///
/// ## Example (JavaScript)
///
/// ```js
/// const source = '---\ndata:\n  user: https://api.example/user\n---\nHi {{user.name}}!\n';
/// // runKey: 64 lower-case hex digits from a random source, one for each compile.
/// const options = { network: { allow: ['api.example'], runKey } };
/// const step = compileStep(source, options, { responses: {} });
/// console.log(step.kind); // "need"
/// ```
#[wasm_bindgen(js_name = "compileStep")]
pub fn compile_step(source: &str, options: JsValue, state: JsValue) -> Result<JsValue, JsValue> {
    check_source_size(source)?;

    // Owned String required so the closure satisfies UnwindSafe.
    let source = source.to_string();

    catch_panic(AssertUnwindSafe(move || {
        let (opts, ctx) = parse_step_options(options)?;
        let state =
            mds::FetchState::from_json(&step_json(&state, "state")?).map_err(mds_error_to_js)?;
        let compile_opts = mds::CompileOptions::default()
            .with_source_map(opts.source_map)
            .with_include_sources_content(opts.include_sources_content);
        let modules = build_modules(source, &opts.filename, opts.extra_modules)?;
        let fs = virtual_fs(modules, opts.module_aliases)?;
        let step =
            mds::compile_step_virtual_fs(fs, &opts.filename, opts.vars, compile_opts, &ctx, &state)
                .map_err(mds_error_to_js)?;

        to_js(&step.to_canonical_json(&state))
    }))
}

/// Check a request of a step against a network option, as a host sender does before it
/// sends: the second check of the sender.
///
/// `network` is a network option with no `runKey` ([`mds::RunKeyRule::Refused`]). With
/// `url`, the check runs the strict URL parser of the core and the allow-list check
/// ([`mds::NetworkPolicy::check_allow_list`]). With `method` (a method name), it runs
/// the method check ([`mds::NetworkPolicy::check_method`]): GET and HEAD need no grant,
/// and each other method needs the method grant (`allowMethods`), and in a repeated
/// build (`repeatedBuild`) its separate grant (`allowRepeatedMethods`) too. With
/// `address` (`{ ip, port }`, an address of a name lookup), it runs the address check
/// ([`mds::NetworkPolicy::check_address`]). The checks run in the order of a sender:
/// the URL, then the method, then the address.
///
/// ## Returns
///
/// `null` when each given check passes. Otherwise the failure kind of the state form:
/// `"origin-refused"` for the URL, `"method-refused"` for the method, or
/// `"address-refused"` for the address. A `url` that is not URL text that the parser
/// accepts, a `method` that is not an exact upper-case method name, and an `address`
/// that is not `{ ip, port }` with IP address text and an integer port, are refused.
/// The host answers the request with `{ failed: <kind> }` and opens no connection. With
/// no `url`, no `method` and no `address`, the call checks the option only.
///
/// On a bad option, throws `mds::invalid_options`, as [`compile_step`] does.
///
/// ## Example (JavaScript)
///
/// ```js
/// const network = { allow: ['api.example'], allowMethods: ['POST'] };
/// checkNetwork(network, 'https://api.example/user'); // null
/// checkNetwork(network, 'https://other.example/'); // "origin-refused"
/// checkNetwork(network, undefined, undefined, 'POST'); // null
/// checkNetwork(network, undefined, undefined, 'DELETE'); // "method-refused"
/// checkNetwork(network, undefined, { ip: '10.0.0.1', port: 443 }); // "address-refused"
/// ```
#[wasm_bindgen(js_name = "checkNetwork")]
pub fn check_network(
    network: JsValue,
    url: JsValue,
    address: JsValue,
    method: JsValue,
) -> Result<JsValue, JsValue> {
    catch_panic(AssertUnwindSafe(move || {
        let network = mds::NetworkOptions::from_json(
            &step_json(&network, "network")?,
            mds::NetworkKeys::JS,
            mds::RunKeyRule::Refused,
        )
        .map_err(mds_error_to_js)?;
        let given = |value: &JsValue| !value.is_null() && !value.is_undefined();
        if given(&url) && !origin_allowed(network.policy(), &url) {
            return Ok(JsValue::from_str(ORIGIN_REFUSED));
        }
        if given(&method) && !method_allowed(network.policy(), &method) {
            return Ok(JsValue::from_str(METHOD_REFUSED));
        }
        if given(&address) && !address_allowed(network.policy(), &address) {
            return Ok(JsValue::from_str(ADDRESS_REFUSED));
        }
        Ok(JsValue::NULL)
    }))
}

/// The network limits of the core and the user agent of every sender, for a host driver
/// of [`compile_step`] and its sender, so that the host keeps no copy of them:
/// `{ requestTimeoutMs, compileDeadlineMs, maxParallelSends, maxRequestsPerCompile,
/// maxResponseBytes, maxResponseHeaderBytes, maxResolvedAddrs,
/// maxResponseBodyBytesPerCompile, maxRequestBodyBytes, maxEffectSendsPerSession,
/// maxEffectRecordBytes, userAgent }` ([`mds::REQUEST_TIMEOUT`],
/// [`mds::COMPILE_DEADLINE`], [`mds::MAX_PARALLEL_SENDS`],
/// [`mds::MAX_REQUESTS_PER_COMPILE`], [`mds::MAX_RESPONSE_BYTES`],
/// [`mds::MAX_RESPONSE_HEADER_BYTES`], [`mds::MAX_RESOLVED_ADDRS`], the body total of an
/// empty state, [`mds::FetchState::body_bytes_left`], [`mds::MAX_REQUEST_BODY_BYTES`],
/// [`mds::MAX_EFFECT_SENDS_PER_SESSION`], [`mds::MAX_EFFECT_RECORD_BYTES`], and the text
/// [`mds::USER_AGENT`]).
#[wasm_bindgen(js_name = "netLimits")]
pub fn net_limits() -> JsValue {
    let limits = js_sys::Object::new();
    let number = |key: &str, value: f64| set_prop(&limits, key, &JsValue::from_f64(value));
    number("requestTimeoutMs", mds::REQUEST_TIMEOUT.as_millis() as f64);
    number(
        "compileDeadlineMs",
        mds::COMPILE_DEADLINE.as_millis() as f64,
    );
    number("maxParallelSends", mds::MAX_PARALLEL_SENDS as f64);
    number(
        "maxRequestsPerCompile",
        mds::MAX_REQUESTS_PER_COMPILE as f64,
    );
    number("maxResponseBytes", mds::MAX_RESPONSE_BYTES as f64);
    number(
        "maxResponseHeaderBytes",
        mds::MAX_RESPONSE_HEADER_BYTES as f64,
    );
    number("maxResolvedAddrs", mds::MAX_RESOLVED_ADDRS as f64);
    number(
        "maxResponseBodyBytesPerCompile",
        mds::FetchState::new().body_bytes_left() as f64,
    );
    number("maxRequestBodyBytes", mds::MAX_REQUEST_BODY_BYTES as f64);
    number(
        "maxEffectSendsPerSession",
        mds::MAX_EFFECT_SENDS_PER_SESSION as f64,
    );
    number("maxEffectRecordBytes", mds::MAX_EFFECT_RECORD_BYTES as f64);
    set_prop(&limits, "userAgent", &JsValue::from_str(mds::USER_AGENT));
    limits.into()
}

/// Check (validate) an MDS template source string without rendering output.
///
/// ## Arguments
///
/// - `source`: MDS template source text.
/// - `options`: optional configuration object with the following optional fields:
///   - `filename` (string, default `"input.mds"`): the entry module key.
///   - `modules` (`Record<string, string>`): additional virtual modules for import resolution.
///   - `moduleAliases` (`Record<string, string>`): other keys an import may reach a module
///     by — the key an import resolves to → the key of the module in `modules` (or
///     `filename`) it names ([`mds::VirtualFs::with_aliases`]); each is checked as a module
///     key, and a malformed or dangling alias is `mds::invalid_options`.
///   - `vars` (`Record<string, any>`): runtime variable overrides.
///
/// ## Returns
///
/// On success, a JS object `{ warnings: string[] }`.
///
/// On failure, throws a JS `Error` with the same structure as [`compile`].
///
/// ## Notes
///
/// `check` does **not** accept `sourceMap` or `sourcesContent` — source maps
/// are a compile-only concept. Passing either key is rejected with
/// `code = "mds::invalid_options"`.
///
/// ## Example (JavaScript)
///
/// ```js
/// const result = check('---\nname: World\n---\nHello {{name}}!\n');
/// console.log(result.warnings); // []
/// ```
#[wasm_bindgen]
pub fn check(source: &str, options: JsValue) -> Result<JsValue, JsValue> {
    check_source_size(source)?;

    // Owned String required so the closure satisfies UnwindSafe.
    let source = source.to_string();

    catch_panic(AssertUnwindSafe(move || {
        let opts = parse_check_options(options)?;
        let modules = build_modules(source, &opts.filename, opts.extra_modules)?;
        let fs = virtual_fs(modules, opts.module_aliases)?;
        let warnings =
            mds::check_virtual_fs(fs, &opts.filename, opts.vars).map_err(mds_error_to_js)?;

        to_js(&CheckOutput { warnings })
    }))
}

/// Lint an MDS template source string for static analysis findings.
///
/// Runs the check gate (resolve+validate) first — on a compile error, throws a
/// JS `Error` with the same structure as [`check`]. On a clean gate, applies
/// the lint rules and returns the canonical lint result object.
///
/// ## Arguments
///
/// - `source`: MDS template source text.
/// - `options`: optional configuration object:
///   - `filename` (string, default `"input.mds"`): the entry module key.
///   - `modules` (`Record<string, string>`): additional virtual modules for import resolution.
///   - `moduleAliases` (`Record<string, string>`): other keys an import may reach a module
///     by — the key an import resolves to → the key of the module in `modules` (or
///     `filename`) it names ([`mds::VirtualFs::with_aliases`]); each is checked as a module
///     key, and a malformed or dangling alias is `mds::invalid_options`.
///   - `vars` (`Record<string, any>`): runtime variable overrides.
///   - `rules` (`Record<string, string>`): per-rule severity overrides (e.g.
///     `{ "shadow-variable": "warn", "unused-variable": "off" }`).
///
/// ## Returns
///
/// On success, the canonical lint JSON object:
/// `{ version: 1, files: [{file, diagnostics: [{rule, severity, message, help, fixable, span, fix_edits},...]},...], truncated: bool }`
///
/// `help`, `span`, and `fix_edits` are always present JSON keys; their value
/// is JSON `null` when the rule emits no hint, produces no source span, or
/// carries no fix edits respectively.  (`span` is `null`, not an absent key.)
///
/// On failure (parse or validation error), throws a JS `Error` with the same
/// structure as [`compile`].
///
/// ## Example (JavaScript)
///
/// ```js
/// const result = lint('Hello!\n');
/// console.log(result.version);   // 1
/// console.log(result.files);     // []
/// console.log(result.truncated); // false
///
/// // With rules overrides:
/// const result2 = lint(source, { rules: { 'shadow-variable': 'warn' } });
/// ```
#[wasm_bindgen]
pub fn lint(source: &str, options: JsValue) -> Result<JsValue, JsValue> {
    check_source_size(source)?;

    // Owned String required so the closure satisfies UnwindSafe.
    let source = source.to_string();

    catch_panic(AssertUnwindSafe(move || {
        let lint_opts = parse_lint_options(options)?;
        let modules = build_modules(
            source,
            &lint_opts.opts.filename,
            lint_opts.opts.extra_modules,
        )?;
        let fs = virtual_fs(modules, lint_opts.opts.module_aliases)?;
        let result = mds::lint_virtual_fs(
            fs,
            &lint_opts.opts.filename,
            lint_opts.opts.vars,
            &lint_opts.lint_config,
        )
        .map_err(mds_error_to_js)?;

        let mut json = result.to_canonical_json();
        // LintResult::to_canonical_json is contractually guaranteed to return a JSON object.
        mds::attach_lint_warnings(
            json.as_object_mut()
                .expect("LintResult::to_canonical_json always returns a JSON object"),
            lint_opts.lint_warnings,
        );
        to_js(&json)
    }))
}

/// Lint a multi-module virtual filesystem for static analysis findings.
///
/// Unlike [`lint`], the caller provides the full module map and entry key
/// explicitly — no source injection and no `filename`/`modules` option keys.
/// This mirrors the `compile_virtual` pattern in other binding layers.
///
/// ## Arguments
///
/// - `modules`: JS object mapping module key → source string (e.g.
///   `{ "main.mds": "...", "_partial.mds": "..." }`).
/// - `entry`: the key within `modules` to use as the lint entry point.
/// - `options`: optional configuration object:
///   - `vars` (`Record<string, any>`): runtime variable overrides.
///   - `rules` (`Record<string, string>`): per-rule severity overrides.
///
/// ## Returns
///
/// Same shape as [`lint`].
///
/// ## Example (JavaScript)
///
/// ```js
/// const result = lintVirtual(
///   { 'main.mds': '@import { greet } from "./helper.mds"\n{{greet("World")}}\n',
///     'helper.mds': '@define greet(name): Hello {{name}}!\n@end\n' },
///   'main.mds',
/// );
/// console.log(result.files.length); // number of files with findings
/// ```
#[wasm_bindgen(js_name = "lintVirtual")]
pub fn lint_virtual(modules: JsValue, entry: &str, options: JsValue) -> Result<JsValue, JsValue> {
    // Deserialize the modules map.
    let modules_json: serde_json::Value =
        serde_wasm_bindgen::from_value(modules).map_err(|e| conversion_error("modules", &e))?;
    let serde_json::Value::Object(mods_map) = modules_json else {
        return Err(options_error(&format!(
            "modules must be a plain object, got {}",
            json_type_name(&modules_json)
        )));
    };

    let entry_owned = entry.to_string();

    catch_panic(AssertUnwindSafe(move || {
        let mods = parse_modules_from_map(mods_map, "modules")?;
        let lint_opts = parse_lint_virtual_options(options)?;

        let result = mds::lint_virtual(
            mods,
            &entry_owned,
            lint_opts.opts.vars,
            &lint_opts.lint_config,
        )
        .map_err(mds_error_to_js)?;

        let mut json = result.to_canonical_json();
        // LintResult::to_canonical_json is contractually guaranteed to return a JSON object.
        mds::attach_lint_warnings(
            json.as_object_mut()
                .expect("LintResult::to_canonical_json always returns a JSON object"),
            lint_opts.lint_warnings,
        );
        to_js(&json)
    }))
}

/// Extract all import and re-export paths from an MDS source string.
///
/// Returns an array of path strings (`string[]`) in insertion order, deduplicated.
/// Does not resolve paths to the filesystem — returns them as-is from the source.
///
/// ## Arguments
///
/// - `source`: MDS template source text.
///
/// ## Returns
///
/// On success, a JS array of strings (e.g. `["./foo.mds", "./bar.mds"]`).
///
/// On failure, throws a JS `Error` with the same structure as [`compile`].
///
/// ## Example (JavaScript)
///
/// ```js
/// const paths = scanImports('@import "./foo.mds"\n@import { bar } from "./bar.mds"\n');
/// console.log(paths); // ["./foo.mds", "./bar.mds"]
/// ```
#[wasm_bindgen(js_name = "scanImports")]
pub fn scan_imports(source: &str) -> Result<JsValue, JsValue> {
    check_source_size(source)?;

    // Owned String required so the closure satisfies UnwindSafe.
    let source = source.to_string();

    catch_panic(AssertUnwindSafe(move || {
        let paths = mds::scan_imports(&source).map_err(mds_error_to_js)?;
        serde_wasm_bindgen::to_value(&paths)
            .map_err(|e| js_error(&format!("failed to serialize result: {e}"), "mds::internal"))
    }))
}

/// Extract the import paths of an MDS source string with their records: in the order
/// the resolver resolves them, each with the directive it is written in and the context
/// the resolver adds to an error that resolving it raises ([`mds::scan_import_records`],
/// #414). With `as_base` false — a module compiled for itself — that is
/// [`scan_imports`]' order, the `@extends` base first; with `as_base` true — a module
/// reached as the `@extends` base of another — the base comes after the imports. The
/// `@extends` base is recorded on its own, even when an import names the same path.
///
/// The records of frontmatter `data:` entries come last, with the kind `"data"`, as
/// [`mds::scan_import_records`] lists them (#405): the local file path of each entry, as
/// written, once per path. `@mdscript/mds`'s WASM backend reads these files as data,
/// never as modules.
///
/// ## Returns
///
/// An array of `{ path, kind, frontmatterIndex, span }` objects, every key present:
/// - `path`: the path as written;
/// - `kind`: `"extends"`, `"frontmatter"`, `"import"`, `"export-from"` or `"data"`;
/// - `frontmatterIndex`: a frontmatter import's position in the `imports:` list, else
///   `null`;
/// - `span`: for `@extends` and `@import`, the span a `mds::file_not_found` error for
///   the path carries — `{ offset, length, line?, column? }`, the shape of an error's
///   `span` — else `null`.
///
/// On failure, throws a JS `Error` with the same structure as [`compile`].
///
/// ## Example (JavaScript)
///
/// ```js
/// const [record] = scanImportRecords('@import "./a.mds" as a\n', false);
/// console.log(record.kind); // "import"
/// console.log(record.span); // { offset: 0, length: 22, line: 1, column: 1 }
/// ```
#[wasm_bindgen(js_name = "scanImportRecords")]
pub fn scan_import_records(source: &str, as_base: bool) -> Result<JsValue, JsValue> {
    check_source_size(source)?;

    // Owned String required so the closure satisfies UnwindSafe.
    let source = source.to_string();

    catch_panic(AssertUnwindSafe(move || {
        let resolve_as = if as_base {
            mds::ResolveAs::Base
        } else {
            mds::ResolveAs::Standalone
        };
        let records = mds::scan_import_records(&source, resolve_as).map_err(mds_error_to_js)?;
        let array = js_sys::Array::new();
        for record in &records {
            let obj = js_sys::Object::new();
            set_prop(&obj, "path", &JsValue::from_str(&record.path));
            set_prop(&obj, "kind", &JsValue::from_str(record.kind.name()));
            let index = record
                .frontmatter_index
                .map_or(JsValue::NULL, |i| JsValue::from_f64(i as f64));
            set_prop(&obj, "frontmatterIndex", &index);
            let span = record
                .span
                .as_ref()
                .map_or(JsValue::NULL, |span| span_to_js(span).into());
            set_prop(&obj, "span", &span);
            array.push(&obj);
        }
        Ok(array.into())
    }))
}

/// Check a module file as the native backend checks every file it reads, and return
/// its text.
///
/// `@mdscript/mds`'s WASM backend reads the modules of a `compileFile` itself, in
/// JS, and hands each file here, so it refuses exactly what the native backend
/// refuses, with the same error, in the same order:
///
/// 1. the bytes, as the native filesystem backend checks them
///    ([`mds::check_module_bytes`], #414): more than 10 MiB is `mds::resource_limit`
///    (`file too large (<n> bytes, max 10485760 bytes): <display>`), bytes that are
///    not valid UTF-8 are `mds::io` (`invalid UTF-8 in <display>: <reason>`);
/// 2. the file type, as the resolver checks it before it parses a module
///    ([`mds::check_module_type`], #417): neither a `.mds` file nor a `.md` file whose
///    frontmatter declares `type: mds` is `mds::not_mds` (`not an MDS file: <typed>`).
///
/// A leading byte-order mark is kept.
///
/// `bytes` is copied into this module's memory before any check runs, as wasm-bindgen
/// copies every argument, so the 10 MiB check bounds what is accepted, not what a call
/// costs: a caller bounds the bytes it passes. `@mdscript/mds` reads at most 10 MiB and
/// one byte of a file — the one byte past the cap tells a file of exactly the cap from a
/// larger one (#428).
///
/// ## Arguments
///
/// - `bytes`: the file's content.
/// - `display`: the file's path below the project root, in its on-disk spelling. It
///    names the file in a bytes error, and its extension is the one judged.
/// - `typed`: the path the caller typed to reach the file — the entry path as passed,
///   or the import string as written — which a `not_mds` error names.
///
/// Both names are escaped as they enter a message.
///
/// ## Returns
///
/// The file's text. On failure, throws a JS `Error` with the same structure as
/// [`compile`].
///
/// ## Example (JavaScript)
///
/// ```js
/// const bytes = new TextEncoder().encode('Hello!\n');
/// const text = preflightModule(bytes, 'hello.mds', './hello.mds');
/// console.log(text); // "Hello!\n"
/// ```
#[wasm_bindgen(js_name = "preflightModule")]
pub fn preflight_module(bytes: Vec<u8>, display: &str, typed: &str) -> Result<String, JsValue> {
    // Owned Strings required so the closure satisfies UnwindSafe.
    let display = display.to_string();
    let typed = typed.to_string();

    catch_panic(AssertUnwindSafe(move || {
        let source = mds::check_module_bytes(bytes, &display).map_err(mds_error_to_js)?;
        let module = mds::ModuleRef::keyed(&display).typed(&typed);
        mds::check_module_type(module, &source).map_err(mds_error_to_js)?;
        Ok(source)
    }))
}

/// Check the bytes of a local data file as the native backend checks the data files it
/// reads, and return its text (#405).
///
/// The bytes check of [`preflight_module`] ([`mds::check_module_bytes`]): more than
/// 10 MiB is `mds::resource_limit`
/// (`file too large (<n> bytes, max 10485760 bytes): <display>`), and bytes that are not
/// valid UTF-8 are `mds::io` (`invalid UTF-8 in <display>: <reason>`). No file type check
/// runs: a data file is not an MDS file. The compile parses the text.
///
/// ## Arguments
///
/// - `bytes`: the file's content; a caller bounds what it passes, as for
///   [`preflight_module`].
/// - `display`: the file's path below the project root, in its on-disk spelling. It
///   names the file in an error, escaped.
///
/// ## Returns
///
/// The file's text. On failure, throws a JS `Error` with the same structure as
/// [`compile`].
///
/// ## Example (JavaScript)
///
/// ```js
/// const bytes = new TextEncoder().encode('{"name": "Ada"}\n');
/// const text = preflightData(bytes, 'cfg.json');
/// console.log(text); // '{"name": "Ada"}\n'
/// ```
#[wasm_bindgen(js_name = "preflightData")]
pub fn preflight_data(bytes: Vec<u8>, display: &str) -> Result<String, JsValue> {
    // Owned String required so the closure satisfies UnwindSafe.
    let display = display.to_string();

    catch_panic(AssertUnwindSafe(move || {
        mds::check_module_bytes(bytes, &display).map_err(mds_error_to_js)
    }))
}

#[cfg(test)]
mod tests {
    use super::{COMPILE_KEYS, COMPILE_STEP_KEYS};

    #[test]
    fn the_step_keys_are_the_compile_keys_then_network() {
        let compile_key_count = COMPILE_KEYS.len();
        assert_eq!(COMPILE_STEP_KEYS[..compile_key_count], COMPILE_KEYS);
        assert_eq!(COMPILE_STEP_KEYS[compile_key_count..], ["network"]);
    }
}
