use serde::Serialize;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::*;

// Tests run in Node.js via `wasm-pack test --node crates/mds-wasm`
wasm_bindgen_test_configure!(run_in_node_experimental);

// ── Helpers ──────────────────────────────────────────────────────────────────

/// Get a named property from a JS object, returning JsValue::UNDEFINED if not found.
fn get_prop(obj: &JsValue, key: &str) -> JsValue {
    js_sys::Reflect::get(obj, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

/// Get a string property from a JS object.
fn get_str(obj: &JsValue, key: &str) -> String {
    get_prop(obj, key)
        .as_string()
        .unwrap_or_else(|| format!("<not a string: {key}>"))
}

/// Serialize to a plain JS object (not a `Map`).
///
/// `serde_wasm_bindgen::to_value` defaults to `Map` for JSON objects.
/// Real JS callers pass plain object literals, so tests must match that.
fn to_js_object(v: &impl Serialize) -> JsValue {
    v.serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .unwrap()
}

/// Build a simple JS options object from a vars record.
fn vars_opts(vars: &serde_json::Value) -> JsValue {
    to_js_object(&serde_json::json!({ "vars": vars }))
}

/// Build an options object with extra modules.
fn modules_opts(modules: &serde_json::Value) -> JsValue {
    to_js_object(&serde_json::json!({ "modules": modules }))
}

/// Build an options object with filename.
fn filename_opts(filename: &str) -> JsValue {
    to_js_object(&serde_json::json!({ "filename": filename }))
}

// ── Virtual map and resolved graph limits ─────────────────────────────────────

#[wasm_bindgen_test]
fn virtual_map_accepts_257_entries_and_refuses_258() {
    for imported in [false, true] {
        let mut modules: serde_json::Map<String, serde_json::Value> = (0..257)
            .map(|i| (format!("m{i}.mds"), "Body\n".into()))
            .collect();
        let imports: String = (1..257)
            .map(|i| format!("@import \"./m{i}.mds\" as m{i}\n"))
            .collect();
        let source = if imported {
            imports + "OK\n"
        } else {
            "OK\n".into()
        };
        modules.insert("m0.mds".into(), source.into());
        let result = mds_wasm::lint_virtual(to_js_object(&modules), "m0.mds", JsValue::NULL)
            .expect("the entry plus 256 modules must pass");
        assert!(js_sys::Array::is_array(&get_prop(&result, "files")));
        modules.insert("unused.mds".into(), "Body\n".into());
        let err =
            mds_wasm::lint_virtual(to_js_object(&modules), "m0.mds", JsValue::NULL).unwrap_err();
        assert_eq!(get_str(&err, "code"), "mds::resource_limit");
        assert_eq!(
            get_str(&err, "message"),
            "modules exceeds maximum module count of 257 (258 provided)"
        );
    }
}

#[wasm_bindgen_test]
fn options_modules_map_accepts_257_entries_and_refuses_258() {
    let mut modules: serde_json::Map<String, serde_json::Value> = (0..257)
        .map(|i| (format!("m{i}.mds"), "Body\n".into()))
        .collect();
    for call in [mds_wasm::compile, mds_wasm::check, mds_wasm::lint] {
        call("OK\n", modules_opts(&modules.clone().into()))
            .expect("unused entries must not consume resolved graph slots");
    }
    modules.insert("unused.mds".into(), "Body\n".into());
    for call in [mds_wasm::compile, mds_wasm::check, mds_wasm::lint] {
        let err = call("OK\n", modules_opts(&modules.clone().into())).unwrap_err();
        assert_eq!(get_str(&err, "code"), "mds::resource_limit");
        assert_eq!(
            get_str(&err, "message"),
            "options.modules exceeds maximum module count of 257 (258 provided)"
        );
    }
}

#[wasm_bindgen_test]
fn options_modules_graph_uses_the_shared_module_count_refusal() {
    let mut modules: serde_json::Map<String, serde_json::Value> = (0..256)
        .map(|i| (format!("m{i}.mds"), "Body\n".into()))
        .collect();
    let mut source: String = (0..256)
        .map(|i| format!("@import \"./m{i}.mds\" as m{i}\n"))
        .collect();
    for call in [mds_wasm::compile, mds_wasm::check, mds_wasm::lint] {
        call(&source, modules_opts(&modules.clone().into()))
            .expect("the source entry plus 256 modules must pass");
    }
    modules.insert("m256.mds".into(), "Body\n".into());
    source.push_str("@import \"./m256.mds\" as m256\n");
    for call in [mds_wasm::compile, mds_wasm::check, mds_wasm::lint] {
        let err = call(&source, modules_opts(&modules.clone().into())).unwrap_err();
        assert_eq!(get_str(&err, "code"), "mds::resource_limit");
        assert_eq!(
            get_str(&err, "message"),
            mds::module_count_exceeded().to_string()
        );
    }
}

type JsonMap = serde_json::Map<String, serde_json::Value>;

/// The error that `lintVirtual` (`modules`) and then `compile`, `check` and `lint`
/// (`options.modules`) give for `modules`: each `(code, message)`, the message with
/// `<label>` for the field the call names.
fn map_refusals(modules: &JsonMap) -> Vec<(String, String)> {
    let mut errors = vec![(
        "modules",
        mds_wasm::lint_virtual(to_js_object(modules), "m0.mds", JsValue::NULL),
    )];
    for call in [mds_wasm::compile, mds_wasm::check, mds_wasm::lint] {
        errors.push((
            "options.modules",
            call("OK\n", modules_opts(&modules.clone().into())),
        ));
    }
    errors
        .into_iter()
        .map(|(label, result)| {
            let err = result.expect_err("the map must be refused");
            let message = get_str(&err, "message").replacen(label, "<label>", 1);
            (get_str(&err, "code"), message)
        })
        .collect()
}

/// A virtual map holds the entry and 256 modules, and apart from them 256 data files:
/// keys with the exact extension `.json`, `.yaml` or `.yml` (#405). One more of either
/// kind is refused with the message that the napi and Python bindings give.
#[wasm_bindgen_test]
fn virtual_map_counts_modules_and_data_files_apart() {
    let mut modules: JsonMap = (0..257)
        .map(|i| (format!("m{i}.mds"), "Body\n".into()))
        .collect();
    for i in 0..256 {
        let ext = ["json", "yaml", "yml"][i % 3];
        modules.insert(format!("d{i}.{ext}"), "1".into());
    }
    mds_wasm::lint_virtual(to_js_object(&modules), "m0.mds", JsValue::NULL)
        .expect("the entry, 256 modules and 256 data files must pass");
    for call in [mds_wasm::compile, mds_wasm::check, mds_wasm::lint] {
        call("OK\n", modules_opts(&modules.clone().into()))
            .expect("256 modules and 256 data files must pass");
    }

    let refused = |code: &str, message: &str| vec![(code.to_owned(), message.to_owned()); 4];
    let mut more_data = modules.clone();
    more_data.insert("d256.json".into(), "1".into());
    assert_eq!(
        map_refusals(&more_data),
        refused(
            "mds::resource_limit",
            "<label> exceeds maximum data file count of 256 (257 provided)"
        )
    );
    let module_count = "<label> exceeds maximum module count of 257 (258 provided)";
    let mut more_modules = modules.clone();
    more_modules.insert("unused.mds".into(), "Body\n".into());
    assert_eq!(
        map_refusals(&more_modules),
        refused("mds::resource_limit", module_count)
    );
    // The extension is compared exactly: a `.JSON` key is a module key.
    let mut upper = modules;
    upper.insert("D.JSON".into(), "1".into());
    assert_eq!(
        map_refusals(&upper),
        refused("mds::resource_limit", module_count)
    );
}

/// Modules and data files have separate byte aggregates (#405): 10 MiB of module text
/// and 32 MiB of data pass together, and one byte more of either kind is refused.
#[wasm_bindgen_test]
fn virtual_map_bounds_module_and_data_bytes_apart() {
    const MIB: usize = 1 << 20;
    let mut modules: JsonMap = JsonMap::new();
    modules.insert("m0.mds".into(), "OK\n".into());
    modules.insert("big.mds".into(), "x".repeat(10 * MIB - 3).into());
    for i in 0..4 {
        modules.insert(format!("d{i}.json"), "x".repeat(8 * MIB).into());
    }
    mds_wasm::lint_virtual(to_js_object(&modules), "m0.mds", JsValue::NULL)
        .expect("10 MiB of modules and 32 MiB of data must pass");
    mds_wasm::compile("OK\n", modules_opts(&modules.clone().into()))
        .expect("10 MiB of modules and 32 MiB of data must pass");

    let mut more_data = modules.clone();
    more_data.insert("d0.json".into(), "x".repeat(8 * MIB + 1).into());
    let mut more_text = modules;
    more_text.insert("big.mds".into(), "x".repeat(10 * MIB - 2).into());
    for (map, message) in [
        (
            more_data,
            "<label> data aggregate size exceeds maximum of 33554432 bytes",
        ),
        (
            more_text,
            "<label> aggregate size exceeds maximum of 10485760 bytes",
        ),
    ] {
        let lint = mds_wasm::lint_virtual(to_js_object(&map), "m0.mds", JsValue::NULL);
        let compile = mds_wasm::compile("OK\n", modules_opts(&map.into()));
        for (label, result) in [("modules", lint), ("options.modules", compile)] {
            let err = result.expect_err(message);
            assert_eq!(get_str(&err, "code"), "mds::resource_limit");
            assert_eq!(
                get_str(&err, "message"),
                message.replacen("<label>", label, 1)
            );
        }
    }
}

#[wasm_bindgen_test]
fn virtual_page_count_is_separate_from_module_and_data_counts() {
    let mut modules: JsonMap = (1..257)
        .map(|i| (format!("m{i}.md"), "---\ntype: mds\n---\nOK\n".into()))
        .collect();
    modules.insert("m0.mds".into(), "OK\n".into());
    for i in 0..256 {
        modules.insert(format!("d{i}.json"), "1".into());
    }
    for i in 0..1_024 {
        modules.insert(format!("p{i}.md"), "---\ntype: Rule\n---\n".into());
    }
    mds_wasm::lint_virtual(to_js_object(&modules), "m0.mds", JsValue::NULL)
        .expect("1,024 page keys must pass apart from module and data keys");
    for call in [mds_wasm::compile, mds_wasm::check, mds_wasm::lint] {
        call("OK\n", modules_opts(&modules.clone().into())).expect("page count at the cap");
    }

    let refused = |message: &str| vec![("mds::resource_limit".into(), message.into()); 4];
    modules.insert("index.md".into(), "# Index\n".into());
    assert_eq!(
        map_refusals(&modules),
        refused("<label> exceeds maximum entry count of 1537 (1538 provided)")
    );
    // Leave one data slot free so the next refusal reaches the per-kind cap.
    modules.remove("d255.json");
    assert_eq!(
        map_refusals(&modules),
        refused("<label> exceeds maximum page file count of 1024 (1025 provided)")
    );
    modules.remove("index.md");
    modules.insert("m-extra.md".into(), "---\ntype: mds\n---\n".into());
    assert_eq!(
        map_refusals(&modules),
        refused("<label> exceeds maximum module count of 257 (258 provided)")
    );
}

#[wasm_bindgen_test]
fn virtual_page_byte_cap_counts_utf8_bytes_apart_from_modules() {
    const MIB: usize = 1 << 20;
    let mut modules = JsonMap::new();
    modules.insert("m0.mds".into(), "OK\n".into());
    for i in 0..4 {
        modules.insert(format!("p{i}.md"), "é".repeat(4 * MIB).into());
    }
    mds_wasm::lint_virtual(to_js_object(&modules), "m0.mds", JsValue::NULL)
        .expect("32 MiB of pages must pass with separate module bytes");
    mds_wasm::compile("OK\n", modules_opts(&modules.clone().into()))
        .expect("32 MiB of pages must pass in options.modules");

    modules.insert("p4.md".into(), "x".into());
    assert_eq!(
        map_refusals(&modules),
        vec![
            (
                "mds::resource_limit".into(),
                "<label> page aggregate size exceeds maximum of 33554432 bytes".into(),
            );
            4
        ]
    );
}

// ── compile tests ─────────────────────────────────────────────────────────────

#[wasm_bindgen_test]
fn compile_simple_no_options() {
    let result = mds_wasm::compile("Hello World!\n", JsValue::NULL).unwrap();
    let output = get_str(&result, "output");
    assert_eq!(output, "Hello World!\n", "unexpected output: {output}");
}

#[wasm_bindgen_test]
fn compile_undefined_options() {
    let result = mds_wasm::compile("Hello!\n", JsValue::UNDEFINED).unwrap();
    let output = get_str(&result, "output");
    assert_eq!(output, "Hello!\n");
}

#[wasm_bindgen_test]
fn compile_with_frontmatter_vars() {
    let source = "---\nname: World\n---\nHello {{name}}!\n";
    let result = mds_wasm::compile(source, JsValue::NULL).unwrap();
    let output = get_str(&result, "output");
    assert!(output.contains("Hello World!"), "got: {output}");
}

#[wasm_bindgen_test]
fn compile_with_runtime_vars() {
    let source = "Hello {{name}}!\n";
    let opts = vars_opts(&serde_json::json!({ "name": "Rust" }));
    let result = mds_wasm::compile(source, opts).unwrap();
    let output = get_str(&result, "output");
    assert_eq!(output, "Hello Rust!\n", "got: {output}");
}

#[wasm_bindgen_test]
fn compile_with_modules_import() {
    // VirtualFs normalizes "./lib.mds" from "input.mds" to "lib.mds",
    // so the module key must be "lib.mds".
    let source = "@import \"./lib.mds\"\n{{greet(\"World\")}}\n";
    let opts = modules_opts(&serde_json::json!({
        "lib.mds": "@define greet(x):\nHello {{x}}!\n@end\n"
    }));
    let result = mds_wasm::compile(source, opts).unwrap();
    let output = get_str(&result, "output");
    assert!(output.contains("Hello World!"), "got: {output}");
}

#[wasm_bindgen_test]
fn compile_has_warnings_field() {
    let result = mds_wasm::compile("Hello!\n", JsValue::NULL).unwrap();
    let warnings = get_prop(&result, "warnings");
    assert!(
        js_sys::Array::is_array(&warnings),
        "warnings must be an array"
    );
}

#[wasm_bindgen_test]
fn compile_has_dependencies_field() {
    let result = mds_wasm::compile("Hello!\n", JsValue::NULL).unwrap();
    let deps = get_prop(&result, "dependencies");
    assert!(
        js_sys::Array::is_array(&deps),
        "dependencies must be an array"
    );
}

#[wasm_bindgen_test]
fn compile_dependencies_contains_imported_module() {
    let source = "@import \"./lib.mds\"\n{{greet(\"World\")}}\n";
    let opts = modules_opts(&serde_json::json!({
        "lib.mds": "@define greet(x):\nHello {{x}}!\n@end\n"
    }));
    let result = mds_wasm::compile(source, opts).unwrap();
    let deps_val = get_prop(&result, "dependencies");
    let deps = js_sys::Array::from(&deps_val);
    let dep_strings: Vec<String> = (0..deps.length())
        .map(|i| deps.get(i).as_string().unwrap_or_default())
        .collect();
    assert!(
        dep_strings.iter().any(|s| s.contains("lib.mds")),
        "dependencies must contain 'lib.mds'; got: {dep_strings:?}"
    );
}

#[wasm_bindgen_test]
fn compile_custom_filename() {
    let source = "Hello!\n";
    let opts = filename_opts("my-template.mds");
    let result = mds_wasm::compile(source, opts).unwrap();
    let output = get_str(&result, "output");
    assert_eq!(output, "Hello!\n");
}

#[wasm_bindgen_test]
fn compile_runtime_vars_override_frontmatter() {
    let source = "---\nname: Old\n---\nHello {{name}}!\n";
    let opts = vars_opts(&serde_json::json!({ "name": "New" }));
    let result = mds_wasm::compile(source, opts).unwrap();
    let output = get_str(&result, "output");
    assert!(output.contains("Hello New!"), "got: {output}");
}

// ── compile error tests ───────────────────────────────────────────────────────

/// Source string shared by all error-path tests.
///
/// The interpolation `{{undefined_var}}` starts at byte offset 6 (after
/// `"Hello "`). The compiler reports a span with offset=6 (first `{`) and
/// length=13 (the trimmed inner identifier `undefined_var`).
/// Tests that assert exact span values rely on these positions.
const UNDEFINED_VAR_SOURCE: &str = "Hello {{undefined_var}}!\n";

/// Compile `UNDEFINED_VAR_SOURCE` and return the resulting JS error.
fn compile_undefined_var_err() -> JsValue {
    mds_wasm::compile(UNDEFINED_VAR_SOURCE, JsValue::NULL).unwrap_err()
}

#[wasm_bindgen_test]
fn compile_undefined_variable_returns_error() {
    let err = compile_undefined_var_err();
    let msg = get_str(&err, "message");
    assert!(!msg.is_empty(), "error message should not be empty");
}

#[wasm_bindgen_test]
fn compile_error_has_code_property() {
    let err = compile_undefined_var_err();
    let code = get_str(&err, "code");
    assert!(!code.is_empty(), "error.code must be set");
    assert!(
        code.starts_with("mds::"),
        "code must start with 'mds::': {code}"
    );
}

#[wasm_bindgen_test]
fn compile_error_is_js_error() {
    // Verify the thrown value is an instanceof Error by checking it has a message property.
    let err = compile_undefined_var_err();
    let msg = get_prop(&err, "message");
    assert!(
        msg.as_string().is_some(),
        "error.message must be a string, got: {msg:?}"
    );
}

#[wasm_bindgen_test]
fn compile_error_has_span_with_offset_and_length() {
    // UndefinedVariable is emitted with a source span pointing at the variable reference.
    // In UNDEFINED_VAR_SOURCE ("Hello {undefined_var}!\n"):
    //   - The interpolation "{undefined_var}" starts at byte offset 6 (after "Hello ").
    //   - The compiler emits a span with offset=6 and length=13, covering the
    //     opening brace plus the identifier name ("undefined_var" is 13 bytes).
    //     The closing "}" is not included in the span length.
    let err = compile_undefined_var_err();
    let span = get_prop(&err, "span");
    assert!(
        !span.is_undefined() && !span.is_null(),
        "error.span must be present for an UndefinedVariable error"
    );
    let offset = get_prop(&span, "offset")
        .as_f64()
        .expect("span.offset must be a number") as usize;
    let length = get_prop(&span, "length")
        .as_f64()
        .expect("span.length must be a number") as usize;
    // Assert exact byte positions so regressions in span calculation are caught.
    assert_eq!(
        offset, 6,
        "span.offset must be 6 (start of '{{{{undefined_var}}}}' in source)"
    );
    assert_eq!(
        length, 13,
        "span.length must be 13 (byte length of 'undefined_var' identifier)"
    );
}

#[wasm_bindgen_test]
fn compile_error_span_has_line_and_column() {
    // When a source span is present and src is available, line and column are resolved.
    let err = compile_undefined_var_err();
    let span = get_prop(&err, "span");
    assert!(!span.is_undefined(), "span must be present");
    let line = get_prop(&span, "line")
        .as_f64()
        .expect("span.line must be a number when source is available") as usize;
    let column = get_prop(&span, "column")
        .as_f64()
        .expect("span.column must be a number when source is available");
    // Line and column are 1-indexed.
    assert_eq!(line, 1, "span.line should be 1 for single-line source");
    assert!(column >= 1.0, "span.column must be >= 1");
}

#[wasm_bindgen_test]
fn compile_error_has_help_for_undefined_variable() {
    // UndefinedVariable carries a static help hint from the diagnostic attribute.
    let err = compile_undefined_var_err();
    let code = get_str(&err, "code");
    assert_eq!(
        code, "mds::undefined_var",
        "expected undefined_var error: {code}"
    );
    let help = get_prop(&err, "help")
        .as_string()
        .expect("error.help must be a string for UndefinedVariable");
    assert!(!help.is_empty(), "error.help must not be empty");
}

#[wasm_bindgen_test]
fn compile_source_too_large_returns_resource_limit() {
    // MAX_SOURCE_SIZE mirrors mds::MAX_FILE_SIZE (10 MiB). A source one byte
    // over the limit must be rejected before compilation begins.
    let big = "x".repeat(mds::MAX_FILE_SIZE as usize + 1);
    let err = mds_wasm::compile(&big, JsValue::NULL).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(code, "mds::resource_limit", "got: {code}");
}

#[wasm_bindgen_test]
fn compile_comment_lines_over_the_file_cap_refuses_the_source() {
    let small = mds_wasm::compile("@# Note\n", JsValue::NULL).unwrap();
    let empty = mds_wasm::compile("", JsValue::NULL).unwrap();
    assert_eq!(get_str(&empty, "output"), "");
    assert_eq!(get_str(&small, "output"), get_str(&empty, "output"));

    let limit = mds::MAX_FILE_SIZE as usize;
    let line = format!("@# {}\n", "x".repeat(1020));
    let mut source = line.repeat(limit / line.len());
    source.insert(source.len() - 1, 'x');
    assert_eq!(source.len(), limit + 1);
    let err = mds_wasm::compile(&source, JsValue::NULL)
        .expect_err("WASM must refuse source above the file size limit");
    assert_eq!(get_str(&err, "code"), "mds::resource_limit");
    let message = get_str(&err, "message");
    assert!(
        message.starts_with("source exceeds maximum size"),
        "{message}"
    );
}

#[wasm_bindgen_test]
fn check_source_too_large_returns_resource_limit() {
    // Same guard is enforced on the check() path.
    let big = "x".repeat(mds::MAX_FILE_SIZE as usize + 1);
    let err = mds_wasm::check(&big, JsValue::NULL).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(code, "mds::resource_limit", "got: {code}");
}

/// #415 (a guard — no RED claim): a `@for` whose output crosses the 50 MiB output
/// cap is a coded `mds::resource_limit` error with native's exact message. Its 100
/// passes of 1 MiB fit in linear memory whether the cap is checked before each append
/// or after the loop, so this pins the error's shape, not where the loop stopped.
#[wasm_bindgen_test]
fn for_loop_output_cap_is_resource_limit() {
    let source = "@for i in items:\n{{x}}\n@end\n";
    let items: Vec<u32> = (0..100).collect();
    let opts = vars_opts(&serde_json::json!({ "x": "a".repeat(1024 * 1024), "items": items }));
    let err = mds_wasm::compile(source, opts).unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::resource_limit");
    assert_eq!(
        get_str(&err, "message"),
        "resource limit exceeded: output exceeds maximum size of 52428800 bytes"
    );
}

/// #415: `replace()` sizes its result in checked arithmetic before allocating it. On
/// wasm32 `usize` is 32 bits, and 4096 matches of a 1 MiB replacement ask for exactly
/// 2^32 bytes, which wraps to 0: an unchecked count would admit the call and then try
/// to build 4 GiB. It must be refused like any other over-cap result.
#[wasm_bindgen_test]
fn replace_whose_length_wraps_usize_is_refused() {
    assert_eq!(usize::BITS, 32, "the wrap needs wasm32's 32-bit usize");
    let opts = vars_opts(&serde_json::json!({
        "s": "x".repeat(4096),
        "to": "a".repeat(1024 * 1024),
    }));
    let err = mds_wasm::compile("{{replace(s, \"x\", to)}}\n", opts).unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::builtin");
    assert_eq!(
        get_str(&err, "message"),
        "replace() output exceeds maximum size of 52428800 bytes"
    );
}

// ── check tests ───────────────────────────────────────────────────────────────

#[wasm_bindgen_test]
fn check_valid_template() {
    let result = mds_wasm::check("Hello!\n", JsValue::NULL).unwrap();
    let warnings = get_prop(&result, "warnings");
    assert!(
        js_sys::Array::is_array(&warnings),
        "warnings must be an array"
    );
}

#[wasm_bindgen_test]
fn check_with_frontmatter_vars() {
    let source = "---\nname: World\n---\nHello {{name}}!\n";
    let result = mds_wasm::check(source, JsValue::NULL).unwrap();
    let warnings_arr = js_sys::Array::from(&get_prop(&result, "warnings"));
    assert_eq!(warnings_arr.length(), 0, "should have no warnings");
}

#[wasm_bindgen_test]
fn check_invalid_template_returns_error() {
    let err = mds_wasm::check(UNDEFINED_VAR_SOURCE, JsValue::NULL).unwrap_err();
    let code = get_str(&err, "code");
    assert!(!code.is_empty(), "error.code must be set");
}

#[wasm_bindgen_test]
fn check_error_has_code_property() {
    let err = mds_wasm::check(UNDEFINED_VAR_SOURCE, JsValue::NULL).unwrap_err();
    let code = get_str(&err, "code");
    assert!(
        code.starts_with("mds::"),
        "code must start with 'mds::': {code}"
    );
}

#[wasm_bindgen_test]
fn check_with_modules_import() {
    // check() exercises check_virtual_collecting_warnings, a different code path
    // from compile_virtual_with_deps; module resolution must work through it too.
    let source = "@import \"./lib.mds\"\n{{greet(\"World\")}}\n";
    let opts = modules_opts(&serde_json::json!({
        "lib.mds": "@define greet(x):\nHello {{x}}!\n@end\n"
    }));
    let result = mds_wasm::check(source, opts).unwrap();
    let warnings = get_prop(&result, "warnings");
    assert!(
        js_sys::Array::is_array(&warnings),
        "check() with modules must return a warnings array"
    );
}

#[wasm_bindgen_test]
fn check_with_runtime_vars() {
    // Verify the vars option flows through the check() path correctly.
    let source = "Hello {{name}}!\n";
    let opts = vars_opts(&serde_json::json!({ "name": "Rust" }));
    let result = mds_wasm::check(source, opts).unwrap();
    let warnings_arr = js_sys::Array::from(&get_prop(&result, "warnings"));
    assert_eq!(
        warnings_arr.length(),
        0,
        "check() with valid vars should produce no warnings"
    );
}

// ── options validation tests ──────────────────────────────────────────────────

#[wasm_bindgen_test]
fn compile_empty_filename_returns_error() {
    let opts = filename_opts("");
    let err = mds_wasm::compile("Hello!\n", opts).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(code, "mds::invalid_options", "got: {code}");
}

#[wasm_bindgen_test]
fn compile_filename_collision_returns_error() {
    // modules already contains "input.mds" — same as default filename
    let opts_val = serde_json::json!({
        "modules": {
            "input.mds": "Some other module\n"
        }
    });
    let opts = to_js_object(&opts_val);
    let err = mds_wasm::compile("Hello!\n", opts).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(code, "mds::filename_collision", "got: {code}");
}

/// #265: a module key or filename an options error names is escaped — every
/// forbidden path character, TAB included — never shown raw. Covers the
/// `filename_collision` message and the per-key `modules` messages (compile's
/// `options.modules` and `lintVirtual`'s `modules`, one parser).
#[wasm_bindgen_test]
fn module_key_messages_escape_hostile_keys() {
    for ch in ['\t', '\x1b', '\n', '\u{202E}'] {
        let key = format!("x{ch}.mds");
        let shown = format!("x\\u{:04X}.mds", u32::from(ch));

        let opts = to_js_object(&serde_json::json!({
            "filename": key,
            "modules": { key.as_str(): "Other\n" }
        }));
        let err = mds_wasm::compile("Hello!\n", opts).unwrap_err();
        assert_eq!(get_str(&err, "code"), "mds::filename_collision");
        let message = get_str(&err, "message");
        assert!(
            message.starts_with(&format!(
                "options.modules already contains key \"{shown}\";"
            )),
            "got: {message:?}"
        );
        assert!(!message.contains(ch), "raw char: {message:?}");

        let err = mds_wasm::compile(
            "Hello!\n",
            modules_opts(&serde_json::json!({ key.as_str(): 5 })),
        )
        .unwrap_err();
        assert_eq!(get_str(&err, "code"), "mds::invalid_options");
        assert_eq!(
            get_str(&err, "message"),
            format!("options.modules[\"{shown}\"] must be a string, got number")
        );

        let modules = to_js_object(&serde_json::json!({ key.as_str(): 5 }));
        let err = mds_wasm::lint_virtual(modules, "main.mds", JsValue::UNDEFINED).unwrap_err();
        assert_eq!(
            get_str(&err, "message"),
            format!("modules[\"{shown}\"] must be a string, got number")
        );
    }

    // Control: a clean key is shown as written.
    let err = mds_wasm::compile(
        "Hello!\n",
        modules_opts(&serde_json::json!({ "ok.mds": 5 })),
    )
    .unwrap_err();
    assert_eq!(
        get_str(&err, "message"),
        "options.modules[\"ok.mds\"] must be a string, got number"
    );
}

#[wasm_bindgen_test]
fn compile_invalid_vars_type_returns_error() {
    // vars must be an object, not a string
    let opts_val = serde_json::json!({ "vars": "not an object" });
    let opts = to_js_object(&opts_val);
    let err = mds_wasm::compile("Hello!\n", opts).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(code, "mds::invalid_options", "got: {code}");
}

#[wasm_bindgen_test]
fn check_null_options() {
    let result = mds_wasm::check("Hello!\n", JsValue::NULL).unwrap();
    let warnings = get_prop(&result, "warnings");
    assert!(
        js_sys::Array::is_array(&warnings),
        "warnings must be an array"
    );
}

#[wasm_bindgen_test]
fn check_undefined_options() {
    let result = mds_wasm::check("Hello!\n", JsValue::UNDEFINED).unwrap();
    let warnings = get_prop(&result, "warnings");
    assert!(
        js_sys::Array::is_array(&warnings),
        "warnings must be an array"
    );
}

#[wasm_bindgen_test]
fn check_empty_filename_returns_error() {
    // Verifies that the shared options-validation path is exercised via check().
    let opts = filename_opts("");
    let err = mds_wasm::check("Hello!\n", opts).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(code, "mds::invalid_options");
}

#[wasm_bindgen_test]
fn compile_unknown_option_key_returns_error() {
    // A typo like `varss` must be caught rather than silently ignored.
    let opts_val = serde_json::json!({ "varss": { "name": "World" } });
    let opts = to_js_object(&opts_val);
    let err = mds_wasm::compile("Hello {{name}}!\n", opts).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(code, "mds::invalid_options", "got: {code}");
    let message = get_str(&err, "message");
    assert!(
        message.contains("varss"),
        "error message should name the unknown key, got: {message}"
    );
}

#[wasm_bindgen_test]
fn check_unknown_option_key_returns_error() {
    // Verifies the same unknown-key guard is exercised via check().
    let opts_val = serde_json::json!({ "moduless": {} });
    let opts = to_js_object(&opts_val);
    let err = mds_wasm::check("Hello!\n", opts).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(code, "mds::invalid_options", "got: {code}");
}

// ── check() options-key strictness (B5/F9) ───────────────────────────────────
//
// check() only accepts filename/modules/vars. sourceMap and sourcesContent are
// compile-only options; passing them must be rejected with mds::invalid_options.

#[wasm_bindgen_test]
fn check_rejects_source_map_option() {
    // B5: check() must reject sourceMap — it is not a valid check() option.
    let opts = to_js_object(&serde_json::json!({ "sourceMap": true }));
    let err = mds_wasm::check("Hello!\n", opts).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(code, "mds::invalid_options", "got: {code}");
    let msg = get_str(&err, "message");
    assert!(
        msg.contains("sourceMap"),
        "error message must name the unknown key, got: {msg}"
    );
}

#[wasm_bindgen_test]
fn check_rejects_sources_content_option() {
    // B5: check() must reject sourcesContent — it is not a valid check() option.
    let opts = to_js_object(&serde_json::json!({ "sourcesContent": true }));
    let err = mds_wasm::check("Hello!\n", opts).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(code, "mds::invalid_options", "got: {code}");
    let msg = get_str(&err, "message");
    assert!(
        msg.contains("sourcesContent"),
        "error message must name the unknown key, got: {msg}"
    );
}

#[wasm_bindgen_test]
fn check_still_accepts_filename_option() {
    // check() must continue to accept the standard filename option.
    let opts = filename_opts("my-check.mds");
    let result = mds_wasm::check("Hello!\n", opts).unwrap();
    let warnings = get_prop(&result, "warnings");
    assert!(
        js_sys::Array::is_array(&warnings),
        "check() with filename must still succeed"
    );
}

#[wasm_bindgen_test]
fn check_still_accepts_vars_option() {
    // check() must continue to accept the vars option.
    let opts = vars_opts(&serde_json::json!({ "name": "World" }));
    let result = mds_wasm::check("Hello {{name}}!\n", opts).unwrap();
    let warnings = get_prop(&result, "warnings");
    assert!(
        js_sys::Array::is_array(&warnings),
        "check() with vars must still succeed"
    );
}

#[wasm_bindgen_test]
fn check_still_accepts_modules_option() {
    // check() must continue to accept the modules option.
    let source = "@import \"./lib.mds\"\n{{greet(\"World\")}}\n";
    let opts = modules_opts(&serde_json::json!({
        "lib.mds": "@define greet(x):\nHello {{x}}!\n@end\n"
    }));
    let result = mds_wasm::check(source, opts).unwrap();
    let warnings = get_prop(&result, "warnings");
    assert!(
        js_sys::Array::is_array(&warnings),
        "check() with modules must still succeed"
    );
}

// ── scan_imports tests ────────────────────────────────────────────────────────

/// Helper: get the JS array length.
fn js_array_len(val: &JsValue) -> u32 {
    js_sys::Array::from(val).length()
}

/// Helper: get string element at index from a JS array.
fn js_array_str(val: &JsValue, idx: u32) -> String {
    js_sys::Array::from(val)
        .get(idx)
        .as_string()
        .unwrap_or_default()
}

#[wasm_bindgen_test]
fn scan_imports_returns_array_for_source_with_imports() {
    let source = "@import \"./foo.mds\"\n@import \"./bar.mds\"\n";
    let result = mds_wasm::scan_imports(source).unwrap();
    assert_eq!(js_array_len(&result), 2);
    assert_eq!(js_array_str(&result, 0), "./foo.mds");
    assert_eq!(js_array_str(&result, 1), "./bar.mds");
}

#[wasm_bindgen_test]
fn scan_imports_returns_empty_array_for_importless_source() {
    let result = mds_wasm::scan_imports("Hello World!\n").unwrap();
    assert_eq!(js_array_len(&result), 0);
}

// ── scanImportRecords (#414) ─────────────────────────────────────────────────

/// The `{ offset, length, line, column }` of a JS span object, `None` for `null`.
fn span_fields(span: &JsValue) -> Option<[JsValue; 4]> {
    (!span.is_null()).then(|| ["offset", "length", "line", "column"].map(|key| get_prop(span, key)))
}

/// `scanImportRecords` lists `scanImports`' paths with their records, every key
/// present; an `@import`'s span is the object the engine's own error for a missing
/// module carries, a frontmatter import's index the one its error names (#414).
#[wasm_bindgen_test]
fn scan_import_records_carry_the_errors_context() {
    let source = concat!(
        "---\nimports:\n  - path: ./fm.mds\n---\n",
        "caf\u{e9}\n@import \"./missing.mds\" as m\n",
        "@export x from \"./exp.mds\"\n",
    );
    let records = mds_wasm::scan_import_records(source, false).unwrap();
    assert_eq!(js_array_len(&records), 3);
    let record = |i: u32| js_sys::Array::from(&records).get(i);
    let fields = |i: u32| {
        let r = record(i);
        (
            get_str(&r, "path"),
            get_str(&r, "kind"),
            get_prop(&r, "frontmatterIndex").as_f64(),
            get_prop(&r, "span").is_null(),
        )
    };
    assert_eq!(
        fields(0),
        ("./fm.mds".into(), "frontmatter".into(), Some(0.0), true)
    );
    assert_eq!(
        fields(1),
        ("./missing.mds".into(), "import".into(), None, false)
    );
    assert!(get_prop(&record(1), "frontmatterIndex").is_null());
    assert_eq!(
        fields(2),
        ("./exp.mds".into(), "export-from".into(), None, false)
    );

    // The engine's own error for the missing module: the same span object.
    let err = mds_wasm::compile(
        source,
        modules_opts(&serde_json::json!({ "fm.mds": "F\n", "exp.mds": "@define x():\nX\n@end\n@export x\n" })),
    )
    .unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::module_not_found");
    let span = span_fields(&get_prop(&record(1), "span")).expect("an @import has a span");
    assert_eq!(
        span_fields(&get_prop(&err, "span")).expect("the error has a span"),
        span
    );
    // Non-vacuity: the directive is past the frontmatter and a multi-byte line.
    assert_eq!(span[2].as_f64(), Some(6.0));
    assert_eq!(span[1].as_f64(), Some(28.0));

    let err = mds_wasm::compile(
        source,
        modules_opts(&serde_json::json!({ "fm.mds": "F\n", "missing.mds": "M\n" })),
    )
    .unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::module_not_found");
    let span = span_fields(&get_prop(&record(2), "span")).expect("a re-export has a span");
    assert_eq!(span_fields(&get_prop(&err, "span")), Some(span.clone()));
    assert_eq!(span[2].as_f64(), Some(7.0));
    assert_eq!(span[1].as_f64(), Some(26.0));
}

/// `asBase` places a template's `@extends` base where the resolver resolves it: before
/// its imports for a template compiled for itself, after them for one reached as the
/// base of another (#414).
#[wasm_bindgen_test]
fn scan_import_records_place_the_extends_base_as_the_resolver_resolves_it() {
    let source = "---\nimports:\n  - path: ./fm.mds\n---\n@extends \"./base.mds\"\n";
    let kinds = |as_base: bool| -> Vec<(String, String)> {
        let records = js_sys::Array::from(&mds_wasm::scan_import_records(source, as_base).unwrap());
        records
            .iter()
            .map(|r| (get_str(&r, "path"), get_str(&r, "kind")))
            .collect()
    };
    let row = |path: &str, kind: &str| (path.to_owned(), kind.to_owned());
    assert_eq!(
        kinds(false),
        [row("./base.mds", "extends"), row("./fm.mds", "frontmatter")]
    );
    assert_eq!(
        kinds(true),
        [row("./fm.mds", "frontmatter"), row("./base.mds", "extends")]
    );
}

#[wasm_bindgen_test]
fn scan_import_records_returns_error_for_malformed_source() {
    for as_base in [false, true] {
        let err = mds_wasm::scan_import_records("Hello {{name\n", as_base).unwrap_err();
        assert_eq!(get_str(&err, "code"), "mds::syntax");
    }
}

/// `scanImportRecords` lists the record of each local `data:` entry with the kind
/// `data`, after every module record, with no frontmatter index and no span, as the
/// engine's own scan does (#405). `scanImports` stays modules-only. Control: the compile
/// reads the file that the data record names.
#[wasm_bindgen_test]
fn scan_import_records_list_data_records() {
    let source = concat!(
        "---\ndata:\n  cfg: ./cfg.json\n  site: https://example.com/a.json\n",
        "imports:\n  - path: ./fm.mds\n---\n",
        "@import \"./a.mds\" as a\n{{cfg.name}}\n",
    );
    let null = || "null".to_owned();
    for (as_base, resolve_as) in [
        (false, mds::ResolveAs::Standalone),
        (true, mds::ResolveAs::Base),
    ] {
        let records = js_sys::Array::from(&mds_wasm::scan_import_records(source, as_base).unwrap());
        let rows: Vec<(String, String, String, bool)> = records
            .iter()
            .map(|r| {
                let index = get_prop(&r, "frontmatterIndex");
                let index = index.as_f64().map_or_else(null, |i| i.to_string());
                (
                    get_str(&r, "path"),
                    get_str(&r, "kind"),
                    index,
                    get_prop(&r, "span").is_null(),
                )
            })
            .collect();
        let row = |path: &str, kind: &str, index: &str, spanless: bool| {
            (path.to_owned(), kind.to_owned(), index.to_owned(), spanless)
        };
        // The URL entry is not a local file, so it has no record.
        assert_eq!(
            rows,
            [
                row("./fm.mds", "frontmatter", "0", true),
                row("./a.mds", "import", "null", false),
                row("./cfg.json", "data", "null", true),
            ],
            "as_base {as_base}"
        );
        let engine: Vec<(String, String)> = mds::scan_import_records(source, resolve_as)
            .unwrap()
            .into_iter()
            .map(|r| (r.path, r.kind.name().to_owned()))
            .collect();
        let paths: Vec<(String, String)> = rows.into_iter().map(|r| (r.0, r.1)).collect();
        assert_eq!(paths, engine, "as_base {as_base}");
    }
    let scanned: Vec<String> = js_sys::Array::from(&mds_wasm::scan_imports(source).unwrap())
        .iter()
        .map(|p| p.as_string().unwrap())
        .collect();
    assert_eq!(scanned, ["./fm.mds", "./a.mds"]);
    let modules =
        serde_json::json!({ "fm.mds": "F\n", "a.mds": "A\n", "cfg.json": "{\"name\": \"Ada\"}" });
    let replayed = to_js_object(&serde_json::json!({
        "modules": modules,
        "vars": { "site": "s" },
    }));
    let result = mds_wasm::compile(source, replayed).unwrap();
    assert_eq!(get_str(&result, "output"), "Ada\n");
}

/// #488: an import scan counts the syntax tree against the compile memory budget
/// before it builds the tree, as a compile does. 2^17 repeats of `\{{a` (512 KiB, under
/// the 10 MiB size cap) are two tokens each, and their estimate is past the budget. The
/// scan refuses them with native's coded error, not an uncoded trap. Half as many repeats
/// pass.
#[wasm_bindgen_test]
fn import_scans_refuse_a_dense_source_with_a_coded_resource_limit() {
    let refusal = "resource limit exceeded: compile memory exceeds maximum of 209715200 bytes";
    let dense = "\\{{a".repeat(1 << 17);
    let mut errors = vec![mds_wasm::scan_imports(&dense).unwrap_err()];
    for as_base in [false, true] {
        errors.push(mds_wasm::scan_import_records(&dense, as_base).unwrap_err());
    }
    for err in &errors {
        assert_eq!(get_str(err, "code"), "mds::resource_limit");
        assert_eq!(get_str(err, "message"), refusal);
    }

    let half = "\\{{a".repeat(1 << 16);
    assert_eq!(
        js_sys::Array::from(&mds_wasm::scan_imports(&half).unwrap()).length(),
        0
    );
    for as_base in [false, true] {
        let records = mds_wasm::scan_import_records(&half, as_base).unwrap();
        assert_eq!(js_sys::Array::from(&records).length(), 0);
    }
}

// ── moduleAliases (#414) ─────────────────────────────────────────────────────

/// Options with `modules` and `moduleAliases` built from `(key, value)` pairs, so a
/// key can be built at runtime.
fn aliased_opts(modules: &[(&str, &str)], aliases: serde_json::Value) -> JsValue {
    let modules: serde_json::Map<String, serde_json::Value> = modules
        .iter()
        .map(|(k, v)| ((*k).to_owned(), serde_json::Value::from(*v)))
        .collect();
    to_js_object(&serde_json::json!({ "modules": modules, "moduleAliases": aliases }))
}

/// An alias map of `(alias, value)` pairs.
fn alias_map(pairs: &[(&str, serde_json::Value)]) -> serde_json::Value {
    serde_json::Value::Object(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect(),
    )
}

/// `moduleAliases` lets an import reach a module by another key: compile, check and
/// lint resolve it to the module it names, which the result names by its own key.
#[wasm_bindgen_test]
fn module_aliases_resolve_an_import_to_the_module_they_name() {
    let source = "@import \"./Hi.mds\" as h\n@include h\n";
    let opts = || {
        aliased_opts(
            &[("hi.mds", "Hi!\n")],
            alias_map(&[("Hi.mds", "hi.mds".into())]),
        )
    };
    let result = mds_wasm::compile(source, opts()).unwrap();
    assert_eq!(get_str(&result, "output"), "Hi!\n");
    let deps = js_sys::Array::from(&get_prop(&result, "dependencies"));
    assert_eq!(deps.length(), 1);
    assert_eq!(deps.get(0).as_string().as_deref(), Some("hi.mds"));
    mds_wasm::check(source, opts()).unwrap();
    mds_wasm::lint(source, opts()).unwrap();
    // Control: without the alias the spelling is a key of its own, and names no module.
    let err = mds_wasm::compile(
        source,
        modules_opts(&serde_json::json!({ "hi.mds": "Hi!\n" })),
    )
    .unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::module_not_found");
}

/// A malformed alias map — or an alias or the module key it names that is not a
/// module key, hostile ones included — is refused by compile, check and lint with
/// `mds::invalid_options`, the key escaped: its escape text is shown and the raw
/// character never is (PF-013). An alias that breaks a rule is named per key, as a
/// value of the wrong type is (#414).
#[wasm_bindgen_test]
fn module_aliases_refuse_a_malformed_or_hostile_alias() {
    let esc = char::from_u32(0x1b).expect("U+001B is a char");
    let hostile = format!("a{esc}b.mds");
    let shown = format!("a{}u001Bb.mds", '\\');
    let invalid =
        |alias: &str, reason: &str| format!("options.moduleAliases[\"{alias}\"]: {reason}");
    let cases = [
        (
            serde_json::json!([]),
            "options.moduleAliases must be a plain object, got array".to_owned(),
        ),
        (
            alias_map(&[("A.mds", 1.into())]),
            "options.moduleAliases[\"A.mds\"] must be a string, got number".to_owned(),
        ),
        (
            alias_map(&[(&hostile, 1.into())]),
            format!("options.moduleAliases[\"{shown}\"] must be a string, got number"),
        ),
        (
            alias_map(&[(&hostile, "hi.mds".into())]),
            invalid(&shown, "the alias contains forbidden character U+001B"),
        ),
        (
            alias_map(&[("A.mds", hostile.clone().into())]),
            invalid(
                "A.mds",
                &format!("its module key \"{shown}\" contains forbidden character U+001B"),
            ),
        ),
        (
            alias_map(&[("../hi.mds", "hi.mds".into())]),
            invalid("../hi.mds", "the alias has a '..' segment"),
        ),
        (
            alias_map(&[("A.mds", "gone.mds".into())]),
            invalid("A.mds", "its module key \"gone.mds\" names no module"),
        ),
        (
            alias_map(&[("hi.mds", "input.mds".into())]),
            invalid("hi.mds", "the alias is a module key itself"),
        ),
    ];
    let source = "@import \"./A.mds\" as a\n";
    for (aliases, message) in cases {
        let opts = || aliased_opts(&[("hi.mds", "Hi!\n")], aliases.clone());
        for err in [
            mds_wasm::compile(source, opts()).unwrap_err(),
            mds_wasm::check(source, opts()).unwrap_err(),
            mds_wasm::lint(source, opts()).unwrap_err(),
        ] {
            assert_eq!(get_str(&err, "code"), "mds::invalid_options", "{message}");
            assert_eq!(get_str(&err, "message"), message);
            assert!(!get_str(&err, "message").contains(esc), "{message}");
        }
    }
    // Control: an alias of the entry itself is a module key, and accepted.
    let opts = aliased_opts(
        &[("hi.mds", "Hi!\n")],
        alias_map(&[("A.mds", "input.mds".into())]),
    );
    let err = mds_wasm::compile(source, opts).unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::circular_import");
}

/// `moduleAliases` is bounded as `modules` is, as the option is read and before any
/// alias is checked (#414): more than 65,536 aliases, or aliases and the module keys
/// they name that together pass 10 MiB, is `mds::resource_limit`, worded like the
/// `modules` refusals. A map at either bound compiles (the controls), and one past a
/// bound is refused so even when every alias in it would be refused too.
#[wasm_bindgen_test]
fn module_aliases_are_bounded_like_modules() {
    const COUNT: usize = 65_536;
    const SIZE: usize = 10 * 1024 * 1024;
    let source = "@import \"./Hi.mds\" as h\n@include h\n";
    let opts = |aliases: &serde_json::Value| aliased_opts(&[("hi.mds", "Hi!\n")], aliases.clone());
    // `Hi.mds` → `hi.mds`, which the source imports, and `n - 1` more aliases.
    let many = |n: usize, target: &str| {
        let mut aliases: serde_json::Map<String, serde_json::Value> = (1..n)
            .map(|i| (format!("A{i}.mds"), target.into()))
            .collect();
        aliases.insert("Hi.mds".to_owned(), "hi.mds".into());
        serde_json::Value::Object(aliases)
    };
    // `Hi.mds` → `hi.mds` (12 bytes), and one alias taking the rest of `total` bytes.
    let sized = |total: usize, target: &str| {
        let long = format!(
            "{}.mds",
            "x".repeat(total - 12 - target.len() - ".mds".len())
        );
        alias_map(&[("Hi.mds", "hi.mds".into()), (&long, target.into())])
    };

    for aliases in [many(COUNT, "hi.mds"), sized(SIZE, "hi.mds")] {
        let result = mds_wasm::compile(source, opts(&aliases)).expect("at a bound");
        assert_eq!(get_str(&result, "output"), "Hi!\n");
    }
    let too_many = format!(
        "options.moduleAliases exceeds maximum alias count of {COUNT} ({} provided)",
        COUNT + 1
    );
    let too_large = format!("options.moduleAliases aggregate size exceeds maximum of {SIZE} bytes");
    for (aliases, message) in [
        (many(COUNT + 1, "hi.mds"), &too_many),
        (many(COUNT + 1, "gone.mds"), &too_many),
        (sized(SIZE + 1, "hi.mds"), &too_large),
        (sized(SIZE + 1, "gone.mds"), &too_large),
    ] {
        for err in [
            mds_wasm::compile(source, opts(&aliases)).unwrap_err(),
            mds_wasm::check(source, opts(&aliases)).unwrap_err(),
            mds_wasm::lint(source, opts(&aliases)).unwrap_err(),
        ] {
            assert_eq!(get_str(&err, "code"), "mds::resource_limit", "{message}");
            assert_eq!(get_str(&err, "message"), *message);
        }
    }
}

// ── preflightModule (#414) ───────────────────────────────────────────────────

/// `preflightModule` returns a module's text, a leading byte-order mark kept, and
/// throws the native backend's error — `mds::check_module_bytes`'s — for bytes it
/// refuses (#414).
#[wasm_bindgen_test]
fn preflight_module_returns_the_text_or_the_native_error() {
    assert_eq!(
        mds_wasm::preflight_module(b"Hello!\n".to_vec(), "a.mds", "./a.mds").unwrap(),
        "Hello!\n"
    );
    let bom = [&[0xef, 0xbb, 0xbf][..], b"Hi\n"].concat();
    let expected_bom = format!("{}Hi\n", char::from_u32(0xfeff).unwrap());
    assert_eq!(
        mds_wasm::preflight_module(bom, "a.mds", "./a.mds").unwrap(),
        expected_bom
    );

    let cases = [
        (
            vec![b'h', b'i', 0xff, b'\n'],
            "mds::io",
            "invalid UTF-8 in sub/bad.mds: invalid utf-8 sequence of 1 bytes from index 2",
        ),
        (
            vec![b'h', b'i', b'\n', 0xe2, 0x82],
            "mds::io",
            "invalid UTF-8 in sub/bad.mds: incomplete utf-8 byte sequence from index 3",
        ),
    ];
    for (bytes, code, message) in cases {
        let err = mds_wasm::preflight_module(bytes, "sub/bad.mds", "./sub/bad.mds").unwrap_err();
        assert_eq!(get_str(&err, "code"), code);
        assert_eq!(get_str(&err, "message"), message);
        assert!(
            get_prop(&err, "help").is_undefined(),
            "no help on {message}"
        );
    }

    // The per-file cap: exactly 10 MiB passes, one byte more is refused.
    let cap = 10 * 1024 * 1024;
    assert_eq!(
        mds_wasm::preflight_module(vec![b'x'; cap], "big.mds", "./big.mds")
            .unwrap()
            .len(),
        cap
    );
    let err = mds_wasm::preflight_module(vec![b'x'; cap + 1], "big.mds", "./big.mds").unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::resource_limit");
    assert_eq!(
        get_str(&err, "message"),
        format!(
            "resource limit exceeded: file too large ({} bytes, max {cap} bytes): big.mds",
            cap + 1
        )
    );
}

/// `preflightModule` refuses a file that is not an MDS file after its bytes pass, as the
/// resolver does before it parses a module (#417): the extension of `display` (the
/// on-disk spelling) is judged, and the error names `typed`, the path as typed.
#[wasm_bindgen_test]
fn preflight_module_refuses_a_non_mds_file_naming_it_as_typed() {
    let help = "use .mds extension or add 'type: mds' to frontmatter";
    for (display, typed, source) in [
        ("doc.txt", "./sub/../doc.txt", "Hello!\n"),
        ("plain.md", "/abs/plain.md", "Hello!\n"),
        // Its import-like line is never the pre-scanner's to follow.
        ("lure.txt", "lure.txt", "@import \"./missing.mds\" as m\n"),
        // The path as typed only names the file: a `.mds` spelling of it admits nothing.
        ("doc.txt", "./doc.mds", "Hello!\n"),
    ] {
        let err =
            mds_wasm::preflight_module(source.as_bytes().to_vec(), display, typed).unwrap_err();
        assert_eq!(get_str(&err, "code"), "mds::not_mds", "{typed}");
        assert_eq!(
            get_str(&err, "message"),
            format!("not an MDS file: {typed}")
        );
        assert_eq!(get_str(&err, "help"), help);
    }
    // The typed path is escaped as it enters the message.
    let hostile = format!("./a{}b.txt", char::from_u32(0x1b).unwrap());
    let err = mds_wasm::preflight_module(b"hi\n".to_vec(), "ab.txt", &hostile).unwrap_err();
    assert_eq!(
        get_str(&err, "message"),
        format!("not an MDS file: ./a{}u001Bb.txt", '\\')
    );
    // Bytes are checked first: invalid UTF-8 in a .txt file is the bytes error.
    let err = mds_wasm::preflight_module(vec![0xff], "doc.txt", "doc.txt").unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::io");
    // Controls: .mds, and .md declaring type: mds, pass — the extension judged on
    // display, never on typed.
    mds_wasm::preflight_module(b"hi\n".to_vec(), "Doc.mds", "./doc.txt").unwrap();
    mds_wasm::preflight_module(b"---\ntype: mds\n---\nhi\n".to_vec(), "page.md", "page.md")
        .unwrap();
}

#[wasm_bindgen_test]
fn preflight_module_checks_md_marker_and_header_before_body_scan() {
    for (header, code) in [
        ("title: \"A\ntype: mds\nB\"\ntype: Rule", "mds::import"),
        ("type: mds # note", "mds::import"),
        ("type: mds\ntitle: [", "mds::yaml"),
    ] {
        let source = format!("---\n{header}\n---\n@import \"./absent.mds\" as child\n");
        let native = mds::compile_virtual(
            [("note.md".to_owned(), source.clone())].into(),
            "note.md",
            None,
        )
        .unwrap_err()
        .serialize();
        assert_eq!(native.code, code);
        let err =
            mds_wasm::preflight_module(source.into_bytes(), "note.md", "note.md").unwrap_err();
        assert_eq!(get_str(&err, "code"), native.code);
        assert_eq!(get_str(&err, "message"), native.message);
    }
}

#[wasm_bindgen_test]
fn preflight_module_preserves_the_yaml_budget_refusal() {
    let source = format!("---\ntype: mds\n# {}\n---\n", "x".repeat(1024 * 1024));
    let err = mds_wasm::preflight_module(source.into_bytes(), "note.md", "note.md").unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::resource_limit");
    assert!(get_str(&err, "message").contains("frontmatter"));
}

#[wasm_bindgen_test]
fn page_results_match_rust_canonical_json() {
    for source in [
        "No page\n",
        "@import \"./note.md\" as note\n{{note.type}}\n",
        "@import \"./note.md\" as note\n@message user:\n{{note.type}}\n@end\n",
    ] {
        let inputs = [
            ("main.mds", source),
            ("note.md", "---\ntype: Rule\nstatus: review\n---\nBody\n"),
        ];
        let native = mds::compile_virtual(
            inputs.map(|(k, v)| (k.to_owned(), v.to_owned())).into(),
            "main.mds",
            None,
        )
        .unwrap()
        .to_canonical_json();
        let wasm = mds_wasm::compile(
            source,
            modules_opts(&serde_json::json!({ "note.md": inputs[1].1 })),
        )
        .unwrap();
        let actual: serde_json::Value = serde_wasm_bindgen::from_value(wasm).unwrap();
        assert_eq!(native.get("pages").is_some(), source.contains("@import"));
        assert_eq!(actual.get("pages"), native.get("pages"));
        assert_eq!(actual["dependencies"], native["dependencies"]);
    }
}

#[wasm_bindgen_test]
fn collection_modules_match_the_core_result() {
    let source = concat!(
        "---\ndata: {rules: {pages: ./rules, root: ./rules}}\n---\n",
        "@for rule in rules:\n{{rule.id}}: {{rule.meta.title}}\n@end\n",
    );
    let pages = [
        ("rules/z.md", "---\ntype: Rule\ntitle: Last\n---\n"),
        (
            "rules/sub/a.md",
            "---\ntype: Rule\ntitle: First\nstatus: review\n---\n",
        ),
    ];
    let modules = serde_json::Value::Object(
        pages
            .into_iter()
            .map(|(key, text)| (key.into(), text.into()))
            .collect(),
    );
    let core = mds::compile_virtual(
        pages
            .into_iter()
            .chain([("input.mds", source)])
            .map(|(key, text)| (key.to_owned(), text.to_owned()))
            .collect(),
        "input.mds",
        None,
    )
    .unwrap();
    assert!(core.dependency_dirs.is_empty());
    let core = core.to_canonical_json();
    let result = mds_wasm::compile(source, modules_opts(&modules)).unwrap();
    let actual: serde_json::Value = serde_wasm_bindgen::from_value(result).unwrap();
    assert_eq!(core["output"], "sub/a: First\nz: Last\n");
    for key in ["output", "pages", "dependencies"] {
        assert_eq!(actual[key], core[key], "{key}");
    }
}

#[wasm_bindgen_test]
fn collection_refuses_a_listing_out_of_byte_order() {
    use mds::{DirEntry, FileSystem, MdsError, VirtualFs};

    struct ListingFs {
        fs: VirtualFs,
        reverse: bool,
    }

    impl FileSystem for ListingFs {
        fn resolve_entry(&self, path: &str) -> Result<String, MdsError> {
            self.fs.resolve_entry(path)
        }

        fn normalize_in_dir(&self, dir: &str, relative: &str) -> Result<String, MdsError> {
            self.fs.normalize_in_dir(dir, relative)
        }

        fn parent_dir(&self, key: &str) -> String {
            self.fs.parent_dir(key)
        }

        fn read(&self, key: &str) -> Result<String, MdsError> {
            self.fs.read(key)
        }

        fn is_markdown(&self, key: &str) -> bool {
            self.fs.is_markdown(key)
        }

        fn normalize_list_dir(&self, dir: &str, relative: &str) -> Result<String, MdsError> {
            self.fs.normalize_list_dir(dir, relative)
        }

        fn normalize_bundle_root(&self, dir: &str, relative: &str) -> Result<String, MdsError> {
            self.fs.normalize_bundle_root(dir, relative)
        }

        fn list_dir(&self, dir: &str, max_entries: usize) -> Result<Vec<DirEntry>, MdsError> {
            let mut entries = self.fs.list_dir(dir, max_entries)?;
            if self.reverse {
                entries.reverse();
            }
            Ok(entries)
        }

        fn read_listed(&self, dir: &str, name: &str) -> Result<(String, String), MdsError> {
            self.fs.read_listed(dir, name)
        }

        fn verify_listed(&self, dir: &str, name: &str) -> Result<String, MdsError> {
            self.fs.verify_listed(dir, name)
        }
    }

    let compile = |reverse| {
        let modules = [
            (
                "input.mds",
                "---\ndata: {rules: {pages: ./rules, root: ./rules}}\n---\n",
            ),
            ("rules/Z.md", "---\ntype: Rule\n---\n"),
            ("rules/é.md", "---\ntype: Rule\n---\n"),
        ];
        let fs = ListingFs {
            fs: VirtualFs::new(modules.map(|(key, text)| (key.into(), text.into())).into()),
            reverse,
        };
        mds::compile_virtual_fs(fs, "input.mds", None, Default::default())
    };
    let sorted = compile(false).unwrap();
    assert_eq!(sorted.dependencies, ["rules/Z.md", "rules/é.md"]);
    let error = compile(true).unwrap_err().serialize();
    assert_eq!(error.code, "mds::io");
    assert_eq!(error.message, "directory listing is not in byte order");
}

#[wasm_bindgen_test]
fn native_read_set_preflight_is_unsupported_on_wasm() {
    let path = "main.mds";
    let (_, result) = mds::page_read_set_native_fs(mds::NativeFs::new(), path, None, None);
    assert_unsupported_read_set(result);

    let (_, result) = mds::page_read_set_native_fs_with_memo(
        mds::NativeFs::new(),
        path,
        None,
        None,
        &mut mds::PageWalkMemo::new(10, 100),
    );
    assert_unsupported_read_set(result);
}

fn assert_unsupported_read_set(result: Result<(), mds::MdsError>) {
    let error = result.unwrap_err().serialize();
    assert_eq!(error.code, "mds::io");
    assert_eq!(
        error.message,
        "native read-set preflight is not supported on wasm32"
    );
}

// ── Local data (#405) ────────────────────────────────────────────────────────

/// `preflightData` returns a data file's text and throws the native backend's error for
/// bytes it refuses, with no file type check (#405).
#[wasm_bindgen_test]
fn preflight_data_returns_the_text_or_the_native_error() {
    let json = b"{\"name\": \"Ada\"}\n".to_vec();
    // Control: the module check refuses the same file as not an MDS file.
    let err = mds_wasm::preflight_module(json.clone(), "cfg.json", "./cfg.json").unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::not_mds");
    assert_eq!(
        mds_wasm::preflight_data(json, "cfg.json").unwrap(),
        "{\"name\": \"Ada\"}\n"
    );
    for display in ["list.yaml", "notes.txt"] {
        assert_eq!(
            mds_wasm::preflight_data(b"a: 1\n".to_vec(), display).unwrap(),
            "a: 1\n"
        );
    }

    let hostile = format!("sub/a{}b.json", char::from_u32(0x1b).unwrap());
    let err = mds_wasm::preflight_data(vec![b'{', 0xff, b'}'], &hostile).unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::io");
    assert_eq!(
        get_str(&err, "message"),
        format!(
            "invalid UTF-8 in sub/a{}u001Bb.json: invalid utf-8 sequence of 1 bytes from index 1",
            '\\'
        )
    );

    // The per-file cap of a data file: exactly 10 MiB passes, one byte more is refused.
    let cap = 10 * 1024 * 1024;
    assert_eq!(
        mds_wasm::preflight_data(vec![b'x'; cap], "big.json")
            .unwrap()
            .len(),
        cap
    );
    let err = mds_wasm::preflight_data(vec![b'x'; cap + 1], "big.json").unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::resource_limit");
    assert_eq!(
        get_str(&err, "message"),
        format!(
            "resource limit exceeded: file too large ({} bytes, max {cap} bytes): big.json",
            cap + 1
        )
    );
}

/// The data fixture that the napi tests compile from disk: a `.json`, a `.yaml` and a
/// `.yml` entry, each bound under its name.
const DATA_FIXTURE: &str = concat!(
    "---\ndata:\n  cfg: ./cfg.json\n  list: ./list.yaml\n  more: ./more.yml\n---\n",
    "{{cfg.name}}: {{list.count}} {{more.unit}}\n",
);

#[wasm_bindgen_test]
fn compile_binds_json_and_yaml_data_from_the_modules_map() {
    let opts = modules_opts(&serde_json::json!({
        "cfg.json": "{\"name\": \"Ada\"}\n",
        "list.yaml": "count: 3\n",
        "more.yml": "unit: items\n",
    }));
    let result = mds_wasm::compile(DATA_FIXTURE, opts).unwrap();
    assert_eq!(get_str(&result, "output"), "Ada: 3 items\n");
    let deps = js_sys::Array::from(&get_prop(&result, "dependencies"));
    let deps: Vec<String> = deps.iter().filter_map(|d| d.as_string()).collect();
    assert_eq!(deps, ["cfg.json", "list.yaml", "more.yml"]);
}

/// A `data` header never reaches the output: a marker in its value is absent in the
/// plain block form, the block form with a column-0 comment, and the one-line flow form
/// (#405). Control: the same marker under the key `info` stays.
#[wasm_bindgen_test]
fn data_headers_do_not_reach_output() {
    let marker = "./fixture-marker.yml";
    let info = format!("info: {marker}");
    for (header, kept) in [
        (format!("data:\n  local: {marker}"), ""),
        (
            format!("data:\n# Data comment\n  local: {marker}"),
            "# Data comment\n",
        ),
        (format!("data: {{local: {marker}}}"), ""),
    ] {
        let source = format!("---\n{header}\n{info}\n---\n{{{{local}}}}\n");
        let opts = modules_opts(&serde_json::json!({ "fixture-marker.yml": "Local" }));
        let result = mds_wasm::compile(&source, opts).unwrap();
        assert_eq!(
            get_str(&result, "output"),
            format!("---\n{kept}{info}\n---\nLocal\n"),
            "{header}"
        );
    }
}

/// A quoted or flow `data` key fails with the fixed form message (#405). Control: a
/// quoted `info` key compiles and stays in the output.
#[wasm_bindgen_test]
fn non_plain_data_key_forms_return_the_fixed_form_error() {
    let marker = "./fixture-marker.yml";
    let opts = || modules_opts(&serde_json::json!({ "fixture-marker.yml": "Local" }));
    let control = format!("---\n'info': {{local: {marker}}}\n---\nBody\n");
    let result = mds_wasm::compile(&control, opts()).unwrap();
    assert_eq!(get_str(&result, "output"), control);
    for header in [
        format!("'data': {{local: {marker}}}"),
        format!("{{data: {{local: {marker}}}}}"),
    ] {
        let source = format!("---\n{header}\n---\nBody\n");
        let err = mds_wasm::compile(&source, opts()).unwrap_err();
        assert_eq!(get_str(&err, "code"), "mds::yaml", "{header}");
        assert_eq!(
            get_str(&err, "message"),
            "YAML parse error: write `data:` at the start of a line"
        );
    }
}

/// Text that no data parser accepts: a read of it fails with `mds::yaml`.
const BAD_DATA: &str = "[";

/// Assert that `result` is an `mds::yaml` error whose message holds `needle`.
fn assert_data_read_fails(result: Result<JsValue, JsValue>, needle: &str) {
    let err = result.expect_err("the data read must fail");
    let message = get_str(&err, "message");
    assert_eq!(get_str(&err, "code"), "mds::yaml", "{message}");
    assert!(message.contains(needle), "{message}");
}

/// A runtime var with an entry's name replays the entry, and its data file is not read
/// (#405). Control: with no replay, the compile reads the file and fails with `mds::yaml`.
#[wasm_bindgen_test]
fn runtime_vars_replay_an_entry_and_read_no_file() {
    let source = "---\ndata:\n  title: ./title.json\n---\nTitle: {{title}}\n";
    let modules = serde_json::json!({ "title.json": BAD_DATA });
    let replay = to_js_object(&serde_json::json!({
        "modules": modules,
        "vars": { "title": "Replayed" },
    }));
    let result = mds_wasm::compile(source, replay).unwrap();
    assert_eq!(get_str(&result, "output"), "Title: Replayed\n");
    assert_eq!(
        js_sys::Array::from(&get_prop(&result, "dependencies")).length(),
        0
    );
    assert_data_read_fails(
        mds_wasm::compile(source, modules_opts(&modules)),
        "data file \"title.json\", entry \"title\"",
    );
}

/// A runtime var named `data` is an ordinary variable: it defines no entry and reads no
/// file (#405). Control: the same entry in frontmatter reads the file and fails.
#[wasm_bindgen_test]
fn a_runtime_data_variable_defines_no_entry() {
    let modules = serde_json::json!({ "bad.json": BAD_DATA });
    let runtime = to_js_object(&serde_json::json!({
        "modules": modules,
        "vars": { "data": { "cfg": "./bad.json" } },
    }));
    let result = mds_wasm::compile("{{data.cfg}}\n", runtime).unwrap();
    assert_eq!(get_str(&result, "output"), "./bad.json\n");
    assert_eq!(
        js_sys::Array::from(&get_prop(&result, "dependencies")).length(),
        0
    );
    assert_data_read_fails(
        mds_wasm::compile(
            "---\ndata:\n  cfg: ./bad.json\n---\n{{cfg}}\n",
            modules_opts(&modules),
        ),
        "data file \"bad.json\"",
    );
}

/// `check`, `lint` and `lintVirtual` read no data file (#405): a data file that does not
/// parse and one that does not exist fail none of them. `check` returns one warning that
/// names the pending entries. Controls: `compile` reads the files and fails with
/// `mds::yaml`, and a misspelled name that is not an entry still fails `check`.
#[wasm_bindgen_test]
fn check_and_lint_read_no_data_file() {
    let source = concat!(
        "---\ndata:\n  rows: ./bad.yml\n  other: ./absent.json\n---\n",
        "@for row in rows:\n{{row.name}}\n@end\n{{other}}\n",
    );
    let opts = || {
        to_js_object(&serde_json::json!({
            "filename": "main.mds",
            "modules": { "bad.yml": BAD_DATA },
        }))
    };

    let result = mds_wasm::check(source, opts()).unwrap();
    let warnings: Vec<String> = js_sys::Array::from(&get_prop(&result, "warnings"))
        .iter()
        .filter_map(|w| w.as_string())
        .collect();
    assert_eq!(
        warnings,
        ["data pending; output was not evaluated: \"main.mds\", entry \"rows\"; \"main.mds\", entry \"other\""]
    );

    let map = to_js_object(&serde_json::json!({ "main.mds": source, "bad.yml": BAD_DATA }));
    for result in [
        mds_wasm::lint(source, opts()),
        mds_wasm::lint_virtual(map, "main.mds", JsValue::NULL),
    ] {
        let result = result.unwrap();
        let files = js_sys::Array::from(&get_prop(&result, "files"));
        let diagnostics: u32 = files
            .iter()
            .map(|f| js_sys::Array::from(&get_prop(&f, "diagnostics")).length())
            .sum();
        assert_eq!(diagnostics, 0);
    }

    assert_data_read_fails(
        mds_wasm::compile(source, opts()),
        "data file \"bad.yml\", entry \"rows\"",
    );
    let typo = source.replace("{{other}}", "{{typo}}");
    let err = mds_wasm::check(&typo, opts()).unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::undefined_var");
}

#[wasm_bindgen_test]
fn scan_imports_returns_error_for_malformed_source() {
    // Unclosed double-brace interpolation — should produce a syntax error.
    let err = mds_wasm::scan_imports("Hello {{name\n").unwrap_err();
    let code = get_str(&err, "code");
    assert!(
        !code.is_empty(),
        "error should have a code, got empty string"
    );
}

#[wasm_bindgen_test]
fn scan_imports_returns_error_for_oversized_source() {
    // Build a source that exceeds MAX_SOURCE_SIZE (10 MiB).
    let oversized = "x".repeat(10 * 1024 * 1024 + 1);
    let err = mds_wasm::scan_imports(&oversized).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(code, "mds::resource_limit");
}

#[wasm_bindgen_test]
fn scan_imports_handles_all_directive_forms() {
    let source = concat!(
        "@import \"./a.mds\" as a\n",
        "@import { foo } from \"./b.mds\"\n",
        "@import \"./c.mds\"\n",
        "@export bar from \"./d.mds\"\n",
        "@export * from \"./e.mds\"\n",
        "@export localFn\n",
    );
    let result = mds_wasm::scan_imports(source).unwrap();
    assert_eq!(js_array_len(&result), 5);
    assert_eq!(js_array_str(&result, 0), "./a.mds");
    assert_eq!(js_array_str(&result, 1), "./b.mds");
    assert_eq!(js_array_str(&result, 2), "./c.mds");
    assert_eq!(js_array_str(&result, 3), "./d.mds");
    assert_eq!(js_array_str(&result, 4), "./e.mds");
}

// ── Frontmatter YAML DoS bounds (#162) ─────────────────────────────────────────
//
// The alias bomb is the sub-1 MiB memory-amplification repro (n = m = 100 000,
// ~700 KB source): under the 1 MiB size cap, so the node budget is what rejects it —
// fast, without materialising the tree. Deep flow-nesting is the second axis, rejected
// by the pre-parse flow-depth guard. Every rejection surfaces `code ==
// "mds::resource_limit"` and never echoes the raw hostile bytes (`*a`, the sentinel).

const MAX_FRONTMATTER_SIZE: usize = 1 << 20; // 1 MiB

fn wrap_fm(y: &str) -> String {
    format!("---\n{y}---\nHi\n")
}

/// An alias-fan-out bomb: `a: &a [x, ...(n)]`, `b: [*a, ...(m)]`. Built by repetition so
/// there is no MiB-scale literal in the test source.
fn alias_bomb(n: usize, m: usize) -> String {
    let xs = vec!["x"; n].join(", ");
    let refs = vec!["*a"; m].join(", ");
    format!("a: &a [{xs}]\nb: [{refs}]\n")
}

fn fm_of_size(bytes: usize) -> String {
    const PREFIX: &str = "k: ZZSENTINELZZ";
    format!("{PREFIX}{}\n", "x".repeat(bytes - PREFIX.len() - 1))
}

fn nested_flow_seq(d: usize) -> String {
    format!("k: {}x{}\n", "[".repeat(d), "]".repeat(d))
}

/// The rejection message must never echo the adversarial content.
fn assert_no_echo(err: &JsValue, label: &str) {
    let m = get_str(err, "message");
    assert!(!m.contains("*a"), "{label}: message echoes bomb: {m}");
    assert!(
        !m.contains("ZZSENTINELZZ"),
        "{label}: message echoes sentinel: {m}"
    );
}

fn bomb_doc() -> String {
    wrap_fm(&alias_bomb(100_000, 100_000))
}

#[wasm_bindgen_test]
fn compile_and_check_report_the_same_quoted_imports_error() {
    let plain = wrap_fm("imports: []\n");
    let quoted = wrap_fm("'imports': []\n");
    let result = mds_wasm::compile(&plain, JsValue::NULL).unwrap();
    assert_eq!(get_str(&result, "output"), "Hi\n");

    for (api, result) in [
        ("compile", mds_wasm::compile(&quoted, JsValue::NULL)),
        ("check", mds_wasm::check(&quoted, JsValue::NULL)),
    ] {
        let error = result.expect_err(api);
        assert_eq!(get_str(&error, "code"), "mds::yaml", "{api}");
        assert_eq!(
            get_str(&error, "message"),
            "YAML parse error: write `imports:` at the start of a line",
            "{api}"
        );
    }
}

#[wasm_bindgen_test]
fn w1_compile_alias_bomb_is_resource_limit() {
    let err = mds_wasm::compile(&bomb_doc(), JsValue::NULL).unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::resource_limit");
    assert_no_echo(&err, "W-1 compile bomb");
}

#[wasm_bindgen_test]
fn w2_check_alias_bomb_is_resource_limit() {
    let err = mds_wasm::check(&bomb_doc(), JsValue::NULL).unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::resource_limit");
    assert_no_echo(&err, "W-2 check bomb");
}

#[wasm_bindgen_test]
fn w3_lint_alias_bomb_is_resource_limit() {
    let err = mds_wasm::lint(&bomb_doc(), JsValue::NULL).unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::resource_limit");
    assert_no_echo(&err, "W-3 lint bomb");
}

#[wasm_bindgen_test]
fn w4_scan_imports_alias_bomb_propagates_resource_limit() {
    let err = mds_wasm::scan_imports(&bomb_doc()).unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::resource_limit");
    assert_no_echo(&err, "W-4 scan_imports bomb");
}

#[wasm_bindgen_test]
fn w5_frontmatter_over_cap_rejected_at_cap_accepted() {
    // Over the 1 MiB cap → resource limit, message never echoes the frontmatter content.
    let over = mds_wasm::compile(
        &wrap_fm(&fm_of_size(MAX_FRONTMATTER_SIZE + 1)),
        JsValue::NULL,
    )
    .unwrap_err();
    assert_eq!(get_str(&over, "code"), "mds::resource_limit");
    assert_no_echo(&over, "W-5 over-cap");

    // At-cap control (PF-013): exactly 1 MiB of frontmatter compiles.
    let at = mds_wasm::compile(&wrap_fm(&fm_of_size(MAX_FRONTMATTER_SIZE)), JsValue::NULL);
    assert!(at.is_ok(), "at-cap frontmatter must compile: {at:?}");
}

#[wasm_bindgen_test]
fn w6_scan_imports_stays_lenient_for_frontmatter_syntax_errors() {
    // Positive control: a plain frontmatter YAML SYNTAX error (never-closed flow) is
    // swallowed by scan_imports, which still returns the body imports — proving the
    // resource-limit propagation in W-4 is specific to the bound, not blanket strictness.
    let source = "---\nimports: [\n---\n@import \"./x.mds\"\nHi\n";
    let result = mds_wasm::scan_imports(source).expect("syntax error in FM must be lenient");
    assert_eq!(js_array_len(&result), 1);
    assert_eq!(js_array_str(&result, 0), "./x.mds");
}

#[wasm_bindgen_test]
fn w_legit_anchor_alias_still_compiles() {
    // Positive control (PF-013): valid YAML aliasing must not be over-rejected.
    let result =
        mds_wasm::compile("---\na: &a [1, 2]\nb: *a\n---\n{{b}}\n", JsValue::NULL).unwrap();
    let output = get_str(&result, "output");
    assert!(
        output.ends_with("1, 2\n"),
        "legit alias must render the anchored sequence; got: {output}"
    );
}

#[wasm_bindgen_test]
fn w_deep_flow_nest_is_resource_limit() {
    // The second DoS axis: a deep flow nest (depth 2000 > 1024) trips the pre-parse
    // flow-depth guard.
    let err = mds_wasm::compile(&wrap_fm(&nested_flow_seq(2000)), JsValue::NULL).unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::resource_limit");
}

// ── Template inheritance tests (@extends / @block) ───────────────────────────

/// Build a modules option for inheritance tests.
///
/// `source` (child_src) is passed as the first argument to `compile` and is
/// registered under `"filename"` by the binding. `modules` must therefore
/// contain ONLY the *other* files (the base template), not the entry file —
/// otherwise the binding rejects it with `mds::filename_collision`.
fn inheritance_modules_opts(child_src: &str, base_src: &str) -> JsValue {
    let _ = child_src; // entry content is passed as `source`, not in modules
    to_js_object(&serde_json::json!({
        "modules": {
            "base.mds": base_src,
        },
        "filename": "child.mds"
    }))
}

#[wasm_bindgen_test]
fn compile_extends_text_mode_skeleton_and_override() {
    // F1 (WASM): child overrides instructions + tools, inherits output_format default.
    // Output must contain the overridden blocks and the base skeleton text.
    let base_src = concat!(
        "---\nrole: general\n---\n",
        "You are a {{role}} assistant.\n",
        "@block instructions:\nAnalyze data carefully.\n@end\n",
        "@block tools:\n@end\n",
        "@block output_format:\nRespond in plain text.\n@end\n",
    );
    let child_src = concat!(
        "---\nrole: data analysis\n---\n",
        "@extends \"./base.mds\"\n",
        "@block instructions:\nPerform statistical analysis.\n@end\n",
        "@block tools:\nYou have access to: Python, R\n@end\n",
    );
    let opts = inheritance_modules_opts(child_src, base_src);
    let result = mds_wasm::compile(child_src, opts).unwrap();

    let output = get_str(&result, "output");
    assert!(
        output.contains("You are a data analysis assistant."),
        "WASM F1: base skeleton with child role should render; got: {output}"
    );
    assert!(
        output.contains("Perform statistical analysis."),
        "WASM F1: overridden instructions block should render; got: {output}"
    );
    assert!(
        output.contains("You have access to: Python, R"),
        "WASM F1: overridden tools block should render; got: {output}"
    );
    assert!(
        output.contains("Respond in plain text."),
        "WASM F1: base default output_format block should render; got: {output}"
    );
}

#[wasm_bindgen_test]
fn compile_extends_dependencies_contains_base() {
    // A4 (WASM): compile() returns the canonical { kind, output|messages, warnings, dependencies }.
    // Markdown results must have { kind:"markdown", output, warnings, dependencies }.
    // The base must appear in the dependencies list.
    let base_src = "@block body:\nBase default.\n@end\n";
    let child_src = "@extends \"./base.mds\"\n";
    let opts = inheritance_modules_opts(child_src, base_src);
    let result = mds_wasm::compile(child_src, opts).unwrap();

    // A4: shape check — kind is "markdown", output is a string.
    let kind = get_str(&result, "kind");
    assert_eq!(
        kind, "markdown",
        "WASM A4: kind must be 'markdown' for text output"
    );
    let output = get_prop(&result, "output");
    assert!(
        output.as_string().is_some(),
        "WASM A4: output must be a string"
    );
    // messages field must be absent for markdown results.
    let messages_field = get_prop(&result, "messages");
    assert!(
        messages_field.is_undefined(),
        "WASM A4: messages field must be absent for markdown result"
    );
    let warnings = get_prop(&result, "warnings");
    assert!(
        js_sys::Array::is_array(&warnings),
        "WASM A4: warnings must be an array"
    );
    let deps_val = get_prop(&result, "dependencies");
    assert!(
        js_sys::Array::is_array(&deps_val),
        "WASM A4: dependencies must be an array"
    );

    // Base must be in dependencies.
    let deps = js_sys::Array::from(&deps_val);
    let dep_strings: Vec<String> = (0..deps.length())
        .map(|i| deps.get(i).as_string().unwrap_or_default())
        .collect();
    assert!(
        dep_strings.iter().any(|s| s.contains("base.mds")),
        "WASM A4: dependencies must contain base.mds; got: {dep_strings:?}"
    );
}

#[wasm_bindgen_test]
fn compile_extends_messages_mode() {
    // F9 (WASM): child overrides a block containing a @message; compile() returns
    // the canonical { kind: "messages", messages, warnings, dependencies } shape.
    let base_src = concat!(
        "---\nrole: assistant\n---\n",
        "@block system_msg:\n@message system:\nYou are a {{role}}.\n@end\n@end\n",
        "@block user_msg:\n@message user:\nHello!\n@end\n@end\n",
    );
    let child_src = concat!(
        "---\nrole: researcher\n---\n",
        "@extends \"./base.mds\"\n",
        "@block user_msg:\n@message user:\nSummarize findings.\n@end\n@end\n",
    );
    let opts = inheritance_modules_opts(child_src, base_src);

    // compile() dispatches intrinsically: @message content → kind:"messages".
    let result = mds_wasm::compile(child_src, opts).unwrap();

    let kind = get_str(&result, "kind");
    assert_eq!(kind, "messages", "WASM F9: kind must be 'messages'");

    // output field must be absent for messages results.
    let output_field = get_prop(&result, "output");
    assert!(
        output_field.is_undefined(),
        "WASM F9: output field must be absent for messages result"
    );

    let messages_val = get_prop(&result, "messages");
    assert!(
        js_sys::Array::is_array(&messages_val),
        "WASM F9: messages must be an array"
    );
    let messages = js_sys::Array::from(&messages_val);
    assert_eq!(
        messages.length(),
        2,
        "WASM F9: expected 2 messages (system + user); got: {}",
        messages.length()
    );
    let system_msg = messages.get(0);
    let role = get_str(&system_msg, "role");
    assert_eq!(
        role, "system",
        "WASM F9: first message role should be system"
    );
    let content = get_str(&system_msg, "content");
    assert!(
        content.contains("researcher"),
        "WASM F9: system message should use child's role; got: {content}"
    );
    let user_msg = messages.get(1);
    let user_content = get_str(&user_msg, "content");
    assert!(
        user_content.contains("Summarize findings."),
        "WASM F9: user message should use overridden block; got: {user_content}"
    );
}

#[wasm_bindgen_test]
fn compile_extends_error_code_is_mds_extends() {
    // E1 (WASM): stray @extends (not first directive) → error.code must be mds::extends.
    let source = "Some text.\n@extends \"./base.mds\"\n";
    let err = mds_wasm::compile(source, JsValue::NULL).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(
        code, "mds::extends",
        "WASM E1: stray @extends must have code mds::extends; got: {code}"
    );
}

#[wasm_bindgen_test]
fn compile_extends_undefined_var_in_base_default_carries_real_span() {
    // C4 (WASM): an undefined variable referenced in a base template's default
    // block must produce code=mds::undefined_var with a real span (line/column
    // are numbers, not undefined) when the child does not override that block.
    // Regression: before the source-attribution fix (7d4310f), line/column were
    // absent (miette reported OutOfBounds for the cross-source offset).
    let base_src = "@block greeting:\nHello {{customer_name}}, welcome.\n@end\n";
    let child_src = "@extends \"./base.mds\"\n";
    let opts = inheritance_modules_opts(child_src, base_src);

    let err = mds_wasm::compile(child_src, opts).unwrap_err();

    let code = get_str(&err, "code");
    assert_eq!(
        code, "mds::undefined_var",
        "WASM C4: expected mds::undefined_var for undefined var in base default block; got: {code}"
    );

    let span = get_prop(&err, "span");
    assert!(
        !span.is_undefined() && !span.is_null(),
        "WASM C4: err.span must be present for inherited undefined_var"
    );
    let _line = get_prop(&span, "line")
        .as_f64()
        .expect("WASM C4: span.line must be a number, not undefined");
    let _column = get_prop(&span, "column")
        .as_f64()
        .expect("WASM C4: span.column must be a number, not undefined");
}

#[wasm_bindgen_test]
fn compile_extends_type_mismatch_spans_the_file_it_is_written_in() {
    // #114 (WASM): a cross-type comparison fails at evaluation time. In the base
    // skeleton it is spanned on the base's `@if` line (offset 14, line 4); in a child
    // override, on the child's (offset 35, line 3). `@if n == 5:` is 11 bytes.
    let base_with_if = "---\nn: hi\n---\n@if n == 5:\nx\n@end\n@block body:\ndefault\n@end\n";
    let base_plain = "---\nn: hi\n---\n@block body:\ndefault\n@end\n";
    let cases = [
        (
            "base skeleton",
            base_with_if,
            "@extends \"./base.mds\"\n@block body:\noverride\n@end\n",
            14.0,
            4.0,
        ),
        (
            "child override",
            base_plain,
            "@extends \"./base.mds\"\n@block body:\n@if n == 5:\nx\n@end\n@end\n",
            35.0,
            3.0,
        ),
    ];
    for (region, base_src, child_src, offset, line) in cases {
        let opts = inheritance_modules_opts(child_src, base_src);
        let err = mds_wasm::compile(child_src, opts).unwrap_err();
        assert_eq!(
            get_str(&err, "code"),
            "mds::type_mismatch",
            "WASM #114 {region}: code"
        );
        let span = get_prop(&err, "span");
        let field = |key: &str| get_prop(&span, key).as_f64();
        assert_eq!(
            [
                field("offset"),
                field("length"),
                field("line"),
                field("column")
            ],
            [Some(offset), Some(11.0), Some(line), Some(1.0)],
            "WASM #114 {region}: span must underline the @if line in its own file"
        );
    }
}

// ── T-15: ESC-injection hardening — WASM surface (issue #176 / CWE-150) ──────
//
// Two sub-tests:
//  F5: error path — @include alias with U+001B mid-token; err.message must
//      carry the sanitized \uXXXX literal and contain no raw control bytes.
//  F6: import path — a lintVirtual import naming a module whose name carries
//      U+001B is refused at the input boundary (#265) with an mds::import error
//      that names the codepoint and shows it escaped.

/// Assert that a string contains no raw C0 (excl. \t \n), DEL, C1, bidi control,
/// line/paragraph separator, or BOM codepoint.
fn assert_no_control_chars(s: &str, label: &str) {
    for (i, ch) in s.char_indices() {
        let code = ch as u32;
        let is_c0 = code < 0x20 && code != 0x09 && code != 0x0A;
        let is_del = code == 0x7F;
        let is_c1 = (0x80..=0x9F).contains(&code);
        // Bidi controls (Trojan Source, CVE-2021-42574), JS line/paragraph
        // separators, and the invisible BOM.
        let is_format_hazard = matches!(ch,
            '\u{200E}' | '\u{200F}'
            | '\u{2028}' | '\u{2029}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
        );
        assert!(
            !is_c0 && !is_del && !is_c1 && !is_format_hazard,
            "raw hostile char U+{code:04X} at byte {i} must not appear in {label}; got: {s:?}"
        );
    }
}

/// The six-character escape text (backslash, `u`, four uppercase hex digits) a
/// message shows for a hostile codepoint. Built, never written literally (PF-018).
fn escape_text(ch: char) -> String {
    format!("\\u{:04X}", u32::from(ch))
}

/// #265 route A: a lintVirtual import naming a module whose name carries `ch` is
/// refused at the input boundary with an `mds::import` error that names the
/// codepoint and shows it escaped. Before #265 the name reached duplicate-import's
/// diagnostic instead; the route-B siblings (frontmatter keys) keep that
/// lint-message coverage. The `let … else` fails the test when nothing is thrown,
/// so the exact-message assertion is always reached (PF-013).
fn assert_import_refused(ch: char, label: &str) {
    let module_name = format!("fo{ch}o.mds");
    let main_src = format!("@import \"./{module_name}\"\n@import \"./{module_name}\"\n");

    // js_sys::Reflect keeps the raw codepoint in the JS key (a UTF-16 character).
    let modules_obj = js_sys::Object::new();
    js_sys::Reflect::set(
        &modules_obj,
        &JsValue::from_str(&module_name),
        &JsValue::from_str("hi\n"),
    )
    .unwrap();
    js_sys::Reflect::set(
        &modules_obj,
        &JsValue::from_str("main.mds"),
        &JsValue::from_str(&main_src),
    )
    .unwrap();

    let Err(err) = mds_wasm::lint_virtual(modules_obj.into(), "main.mds", JsValue::NULL) else {
        panic!("{label}: a forbidden character in an import path must be refused");
    };
    assert_eq!(get_str(&err, "code"), "mds::import", "{label}");
    let msg = get_str(&err, "message");
    let expected = format!(
        "import error: import path contains forbidden character U+{:04X}: \"./fo{}o.mds\"",
        u32::from(ch),
        escape_text(ch)
    );
    assert_eq!(msg, expected, "{label}");
    assert_no_control_chars(&msg, &format!("{label}: err.message"));
}

#[wasm_bindgen_test]
fn wasm_control_chars_in_error_message_are_escaped() {
    // T-15 / F5 [AC-F3]: error-path sanitization for WASM surface.
    // @include with a raw ESC byte (U+001B) mid-alias is rejected by the parser.
    // After Change #1, serialize() sanitizes so err.message contains no raw
    // control bytes and the sanitized \u001B literal is visible.
    let esc = '\u{001B}';
    let source = format!("@include fo{esc}o\n");
    let err = mds_wasm::compile(&source, JsValue::NULL).unwrap_err();
    let msg = get_str(&err, "message");
    assert!(
        !msg.is_empty(),
        "T-15/F5: err.message must not be empty for an ESC-in-alias error"
    );
    assert_no_control_chars(&msg, "err.message (T-15/F5)");
    assert!(
        msg.contains("\\u001B"),
        "T-15/F5: sanitized \\u001B literal must appear in err.message; got: {msg:?}"
    );
}

#[wasm_bindgen_test]
fn wasm_lint_virtual_esc_in_import_path_is_refused() {
    // T-15 / F6 [AC-F4]: ESC (U+001B) in an imported module name. Mirrors Python E12
    // (test_e12_lint_virtual_ctrl_in_import_path_is_refused).
    assert_import_refused('\u{001B}', "T-15/F6");
}

#[wasm_bindgen_test]
fn wasm_del_in_error_message_is_escaped() {
    // T-15/F5-DEL: DEL (U+007F) in @include alias — same error-path pattern as F5
    // with a different control character. serde_json does not escape DEL by default,
    // making this a load-bearing second vector. Verifies DEL is sanitized to \u007F.
    let del = '\u{007F}';
    let source = format!("@include fo{del}o\n");
    let err = mds_wasm::compile(&source, JsValue::NULL).unwrap_err();
    let msg = get_str(&err, "message");
    assert!(
        !msg.is_empty(),
        "T-15/F5-DEL: err.message must not be empty for a DEL-in-alias error"
    );
    assert_no_control_chars(&msg, "err.message (T-15/F5-DEL)");
    assert!(
        msg.contains("\\u007F"),
        "T-15/F5-DEL: sanitized \\u007F literal must appear in err.message; got: {msg:?}"
    );
}

#[wasm_bindgen_test]
fn wasm_lint_virtual_nel_in_import_path_is_refused() {
    // T-15/F6-C1: U+0085 (NEL/C1) in an imported module name — same as F6 with a C1
    // control character.
    assert_import_refused('\u{0085}', "T-15/F6-C1");
}

#[wasm_bindgen_test]
fn wasm_lint_virtual_nel_in_frontmatter_key_route_b_sanitizes_message() {
    // Route B sibling of T-15/F6-C1: same NEL (U+0085) control character, but
    // carried by an UNUSED FRONTMATTER KEY (unused-variable) rather than an import
    // path / module name (duplicate-import). #265 rejects hostile paths/module
    // names at the input boundary, which retired route-A coverage for NEL — a
    // frontmatter key is not a path, so this route stays reachable and keeps
    // message-escaping coverage alive.
    //
    // Written as a YAML double-quoted key with a YAML `\x85` escape so the .mds
    // source text itself carries no raw control byte (PF-018); serde_yaml_ng
    // decodes the escape into a real NEL codepoint, which unused-variable embeds
    // verbatim in its message before WIRE-sanitization escapes it back out.
    let source = "---\n\"a\\x85payload\\x85b\": 1\n---\nHello\n";
    assert!(
        !source.contains('\u{0085}'),
        "T-15/F6-C1 (route B): source must carry no raw NEL byte, only the YAML escape"
    );

    let modules_obj = js_sys::Object::new();
    js_sys::Reflect::set(
        &modules_obj,
        &JsValue::from_str("main.mds"),
        &JsValue::from_str(source),
    )
    .unwrap();

    let result = mds_wasm::lint_virtual(modules_obj.into(), "main.mds", JsValue::NULL)
        .expect("T-15/F6-C1 (route B): lintVirtual must succeed with NEL in a frontmatter key");

    let version = get_prop(&result, "version")
        .as_f64()
        .expect("T-15/F6-C1 (route B): result.version must be a number") as u32;
    assert_eq!(version, 1, "T-15/F6-C1 (route B): result.version must be 1");

    let files_arr = js_sys::Array::from(&get_prop(&result, "files"));
    let mut all_messages: Vec<String> = Vec::new();
    let mut all_rules: Vec<String> = Vec::new();
    for i in 0..files_arr.length() {
        let file_entry = files_arr.get(i);
        let diags_arr = js_sys::Array::from(&get_prop(&file_entry, "diagnostics"));
        for j in 0..diags_arr.length() {
            let diag = diags_arr.get(j);
            let msg = get_str(&diag, "message");
            assert_no_control_chars(
                &msg,
                &format!("T-15/F6-C1 (route B): files[{i}].diagnostics[{j}].message"),
            );
            all_messages.push(msg);
            all_rules.push(get_str(&diag, "rule"));
        }
    }

    assert!(
        all_rules.iter().any(|r| r == "unused-variable"),
        "T-15/F6-C1 (route B): expected unused-variable; got rules: {all_rules:?}"
    );

    // Positive control (PF-013): the escaped form must be present.
    assert!(
        all_messages.iter().any(|m| m.contains("\\u0085")),
        "T-15/F6-C1 (route B): expected escaped \\u0085 in at least one message; got: {all_messages:?}"
    );

    // Escaped, not stripped — the payload text around it survives verbatim.
    assert!(
        all_messages.iter().any(|m| m.contains("payload")),
        "T-15/F6-C1 (route B): message body must be preserved verbatim; got: {all_messages:?}"
    );
}

#[wasm_bindgen_test]
fn wasm_lint_virtual_bidi_override_in_import_path_is_refused() {
    // T-15/F6-BIDI: U+202E RIGHT-TO-LEFT OVERRIDE in an imported module name
    // (Trojan Source, CVE-2021-42574) — a raw RLO in the message would reverse how
    // the rest of it displays.
    assert_import_refused('\u{202E}', "T-15/F6-BIDI");
}

#[wasm_bindgen_test]
fn wasm_entry_key_with_forbidden_char_is_refused_as_io() {
    // #265: the WASM `filename` (the virtual entry key) and a lintVirtual entry key
    // are caller input, not import strings, so a forbidden codepoint in either is
    // `mds::io` — refused before the module map is consulted. TAB and LF are the two
    // members outside the display-escape class; the rest cover C0, DEL, C1, a bidi
    // override and the BOM.
    for ch in [
        '\t', '\n', '\u{001B}', '\u{007F}', '\u{0085}', '\u{202E}', '\u{FEFF}',
    ] {
        let label = format!("U+{:04X}", u32::from(ch));
        let key = format!("fo{ch}o.mds");
        let expected = format!(
            "entry path contains forbidden character {label}: \"fo{}o.mds\"",
            escape_text(ch)
        );

        let modules_obj = js_sys::Object::new();
        js_sys::Reflect::set(
            &modules_obj,
            &JsValue::from_str(&key),
            &JsValue::from_str("hi\n"),
        )
        .unwrap();

        let outcomes = [
            (
                "compile",
                mds_wasm::compile("Hello!\n", filename_opts(&key)),
            ),
            ("check", mds_wasm::check("Hello!\n", filename_opts(&key))),
            ("lint", mds_wasm::lint("Hello!\n", filename_opts(&key))),
            (
                "lintVirtual",
                mds_wasm::lint_virtual(modules_obj.into(), &key, JsValue::NULL),
            ),
        ];
        for (surface, outcome) in outcomes {
            let Err(err) = outcome else {
                panic!("{label} {surface}: a forbidden character in the entry key must be refused");
            };
            assert_eq!(get_str(&err, "code"), "mds::io", "{label} {surface}");
            assert_eq!(get_str(&err, "message"), expected, "{label} {surface}");
        }
    }

    // Control: a key with a space and non-ASCII letters compiles.
    let ok = mds_wasm::compile("Hello!\n", filename_opts("a b-ünï.mds"))
        .expect("a clean entry key must compile");
    assert_eq!(get_str(&ok, "output"), "Hello!\n");
}

#[wasm_bindgen_test]
fn wasm_lint_virtual_bidi_override_in_frontmatter_key_route_b_is_escaped() {
    // Route B sibling of T-15/F6-BIDI: same U+202E RIGHT-TO-LEFT OVERRIDE, but
    // carried by an UNUSED FRONTMATTER KEY (unused-variable) rather than an import
    // path / module name (duplicate-import). See the NEL route-B sibling above for
    // the full rationale (#265 retires route-A coverage; a frontmatter key is not a
    // path, so this route survives enforcement).
    //
    // Written as a YAML double-quoted key with a YAML U+202E escape sequence so
    // the .mds source text itself carries no raw control byte (PF-018).
    let source = "---\n\"a\\u202Epayload\\u202Eb\": 1\n---\nHello\n";
    assert!(
        !source.contains('\u{202E}'),
        "T-15/F6-BIDI (route B): source must carry no raw RLO byte, only the YAML escape"
    );

    let modules_obj = js_sys::Object::new();
    js_sys::Reflect::set(
        &modules_obj,
        &JsValue::from_str("main.mds"),
        &JsValue::from_str(source),
    )
    .unwrap();

    let result = mds_wasm::lint_virtual(modules_obj.into(), "main.mds", JsValue::NULL)
        .expect("T-15/F6-BIDI (route B): lintVirtual must succeed with RLO in a frontmatter key");

    let version = get_prop(&result, "version")
        .as_f64()
        .expect("T-15/F6-BIDI (route B): result.version must be a number") as u32;
    assert_eq!(
        version, 1,
        "T-15/F6-BIDI (route B): result.version must be 1"
    );

    let files_arr = js_sys::Array::from(&get_prop(&result, "files"));
    let mut all_messages: Vec<String> = Vec::new();
    let mut all_rules: Vec<String> = Vec::new();
    for i in 0..files_arr.length() {
        let file_entry = files_arr.get(i);
        let diags_arr = js_sys::Array::from(&get_prop(&file_entry, "diagnostics"));
        for j in 0..diags_arr.length() {
            let diag = diags_arr.get(j);
            let msg = get_str(&diag, "message");
            assert_no_control_chars(
                &msg,
                &format!("T-15/F6-BIDI (route B): files[{i}].diagnostics[{j}].message"),
            );
            all_messages.push(msg);
            all_rules.push(get_str(&diag, "rule"));
        }
    }

    assert!(
        all_rules.iter().any(|r| r == "unused-variable"),
        "T-15/F6-BIDI (route B): expected unused-variable; got rules: {all_rules:?}"
    );

    let has_escaped_rlo = all_messages.iter().any(|m| m.contains("\\u202E"));
    assert!(
        has_escaped_rlo,
        "T-15/F6-BIDI (route B): expected escaped \\u202E in at least one message; got: {all_messages:?}"
    );

    assert!(
        all_messages.iter().any(|m| m.contains("payload")),
        "T-15/F6-BIDI (route B): message body must be preserved verbatim; got: {all_messages:?}"
    );
}

#[wasm_bindgen_test]
fn wasm_lint_virtual_newline_in_frontmatter_key_is_escaped_on_the_wire() {
    // T-15/F6-NL [PF-007]: cross-surface parity for the WIRE-mode `\n` escape.
    //
    // `lint_virtual` returns `LintResult::to_canonical_json()`, which sanitizes in
    // WIRE mode — so a raw newline inside a diagnostic message becomes the literal
    // six-character escape (backslash-u-0-0-0-A). Without this test the WASM surface
    // is the only one of the five with no assertion pinning that behaviour, which is
    // exactly the per-surface blind spot PF-007 describes: each surface's own golden
    // passes while the surfaces silently diverge from one another.
    //
    // Log/YAML-key forging: a raw newline in a message lets an attacker forge what
    // reads as a second, independent finding in any line-oriented consumer.
    //
    // Reachability: a newline inside an `@import "..."` path is rejected by the
    // lexer, so that route is vacuous. A YAML *double-quoted* frontmatter key is
    // not — serde_yaml_ng decodes the `\n` escape into a real newline, and
    // unused-variable embeds the decoded key verbatim in its message.
    //
    // Mirrors napi E-15 and universal-JS U-E14 exactly (same vector, same
    // assertions) so the three surfaces are differentially comparable.
    let source = "---\n\"a\\nerror[mds::forged]: FAKE\\nb\": 1\n---\nHello\n";

    let modules_obj = js_sys::Object::new();
    js_sys::Reflect::set(
        &modules_obj,
        &JsValue::from_str("main.mds"),
        &JsValue::from_str(source),
    )
    .unwrap();

    let result = mds_wasm::lint_virtual(modules_obj.into(), "main.mds", JsValue::NULL)
        .expect("T-15/F6-NL: lintVirtual must succeed with a newline in a frontmatter key");

    let version = get_prop(&result, "version")
        .as_f64()
        .expect("T-15/F6-NL: result.version must be a number") as u32;
    assert_eq!(version, 1, "T-15/F6-NL: result.version must be 1");

    let files_arr = js_sys::Array::from(&get_prop(&result, "files"));
    let mut all_messages: Vec<String> = Vec::new();
    let mut all_rules: Vec<String> = Vec::new();
    for i in 0..files_arr.length() {
        let file_entry = files_arr.get(i);
        let diags_arr = js_sys::Array::from(&get_prop(&file_entry, "diagnostics"));
        for j in 0..diags_arr.length() {
            let diag = diags_arr.get(j);
            all_messages.push(get_str(&diag, "message"));
            all_rules.push(get_str(&diag, "rule"));
        }
    }

    // Non-vacuity guard: the vector must actually have reached the guarded path.
    assert!(
        all_rules.iter().any(|r| r == "unused-variable"),
        "T-15/F6-NL: expected unused-variable; got rules: {all_rules:?}"
    );

    // Negative: no raw newline may survive into a wire message.
    for msg in &all_messages {
        assert!(
            !msg.contains('\n'),
            "T-15/F6-NL: raw newline must not survive into the wire message; got: {msg:?}"
        );
    }

    // Positive (PF-013): the escaped form must be present.
    assert!(
        all_messages.iter().any(|m| m.contains("\\u000A")),
        "T-15/F6-NL: expected escaped \\u000A in at least one message; got: {all_messages:?}"
    );

    // Escaped, not stripped — the payload text itself is preserved verbatim.
    assert!(
        all_messages
            .iter()
            .any(|m| m.contains("error[mds::forged]")),
        "T-15/F6-NL: message body must be preserved verbatim; got: {all_messages:?}"
    );
}

// ── AC-224 D8: unknown rule name warning channel on WASM ─────────────────────
//
// An unknown rule name in the `rules` option produces a `lint_warnings` array
// in the result rather than hard-failing (D8 / AC-224-1). Known rule names
// produce no `lint_warnings` field (common-case cleanliness).
//
// The deliberate asymmetry: unknown severity VALUES remain a hard error
// (`mds::invalid_options`). Severities are a closed enum; rule names grow every
// release. Both arms are pinned here so the asymmetry is asserted on the surface
// this PR touches (PF-007 — per-surface goldens prove nothing cross-surface).

#[wasm_bindgen_test]
fn wasm_lint_unknown_rule_name_returns_lint_warnings() {
    // W-WARN-1 (AC-224-1/D8): lint() with an unknown rule name returns lint_warnings.
    let opts = to_js_object(&serde_json::json!({
        "rules": { "no-such-rule-xyzzy": "warn" }
    }));
    let result = mds_wasm::lint("Hello!\n", opts).expect("W-WARN-1: lint must succeed");

    let version = get_prop(&result, "version")
        .as_f64()
        .expect("W-WARN-1: version must be a number") as u32;
    assert_eq!(version, 1, "W-WARN-1: version must be 1");

    let lint_warnings = get_prop(&result, "lint_warnings");
    assert!(
        !lint_warnings.is_undefined() && !lint_warnings.is_null(),
        "W-WARN-1: lint_warnings must be present for an unknown rule name"
    );
    let warnings_arr = js_sys::Array::from(&lint_warnings);
    assert!(
        warnings_arr.length() > 0,
        "W-WARN-1: lint_warnings must be non-empty for an unknown rule name"
    );
    let w0 = warnings_arr
        .get(0)
        .as_string()
        .expect("W-WARN-1: lint_warnings[0] must be a string");
    assert!(
        w0.contains("no-such-rule-xyzzy"),
        "W-WARN-1: lint_warnings[0] must name the unknown rule; got: {w0}"
    );
    assert!(
        w0.contains("recognised rules are") || w0.contains("recognized rules are"),
        "W-WARN-1: lint_warnings[0] must list recognised rules; got: {w0}"
    );
}

#[wasm_bindgen_test]
fn wasm_lint_known_rule_names_no_lint_warnings() {
    // W-WARN-2 (AC-224-1/D8): lint() with only known rule names has no lint_warnings.
    let opts = to_js_object(&serde_json::json!({
        "rules": { "unused-variable": "off" }
    }));
    let result = mds_wasm::lint("Hello!\n", opts).expect("W-WARN-2: lint must succeed");
    let lint_warnings = get_prop(&result, "lint_warnings");
    assert!(
        lint_warnings.is_undefined(),
        "W-WARN-2: lint_warnings must be absent for known rule names; got: {lint_warnings:?}"
    );
}

#[wasm_bindgen_test]
fn wasm_lint_virtual_unknown_rule_name_returns_lint_warnings() {
    // W-WARN-3 (AC-224-1/D8): lintVirtual() with an unknown rule name returns lint_warnings.
    let modules_val = to_js_object(&serde_json::json!({ "main.mds": "Hello!\n" }));
    let opts = to_js_object(&serde_json::json!({
        "rules": { "no-such-rule-xyzzy": "error" }
    }));
    let result = mds_wasm::lint_virtual(modules_val, "main.mds", opts)
        .expect("W-WARN-3: lintVirtual must succeed");

    let lint_warnings = get_prop(&result, "lint_warnings");
    assert!(
        !lint_warnings.is_undefined() && !lint_warnings.is_null(),
        "W-WARN-3: lint_warnings must be present for an unknown rule name"
    );
    let warnings_arr = js_sys::Array::from(&lint_warnings);
    assert!(
        warnings_arr.length() > 0,
        "W-WARN-3: lint_warnings must be non-empty for an unknown rule name"
    );
    let w0 = warnings_arr
        .get(0)
        .as_string()
        .expect("W-WARN-3: lint_warnings[0] must be a string");
    assert!(
        w0.contains("no-such-rule-xyzzy"),
        "W-WARN-3: lint_warnings[0] must name the unknown rule; got: {w0}"
    );
}

#[wasm_bindgen_test]
fn wasm_lint_continues_with_unknown_rule_name() {
    // W-WARN-4 (AC-224-1/D8): lint continues — files[] and truncated are present.
    let opts = to_js_object(&serde_json::json!({
        "rules": { "no-such-rule-xyzzy": "warn" }
    }));
    let result = mds_wasm::lint("Hello!\n", opts).expect("W-WARN-4: lint must succeed");

    // files[] must be present and be a genuine JS array. `js_sys::Array::from` coerces
    // almost anything, so asserting on its length would pass vacuously — check
    // `Array::is_array` on the raw value instead.
    let files = get_prop(&result, "files");
    assert!(
        js_sys::Array::is_array(&files),
        "W-WARN-4: files must be a JS array even when the rule name is unknown"
    );
    assert_eq!(
        js_sys::Array::from(&files).length(),
        0,
        "W-WARN-4: a clean source yields no file entries; the unknown rule name must not \
         add one"
    );

    // truncated must be present and false.
    let truncated = get_prop(&result, "truncated").as_bool().unwrap_or(true);
    assert!(
        !truncated,
        "W-WARN-4: truncated must be false for a clean source"
    );
}

#[wasm_bindgen_test]
fn wasm_lint_unknown_rule_no_lint_warnings_absent_on_clean() {
    // W-WARN-2b (AC-224-1/D8): no options → no lint_warnings field at all.
    let result =
        mds_wasm::lint("Hello!\n", JsValue::NULL).expect("W-WARN-2b: lint(NULL) must succeed");
    let lint_warnings = get_prop(&result, "lint_warnings");
    assert!(
        lint_warnings.is_undefined(),
        "W-WARN-2b: lint_warnings must be absent when no rules are passed; got: {lint_warnings:?}"
    );
}

/// W-WARN-ESC (ADR-008 per-surface): a hostile rule name containing U+001B must not
/// deliver a raw control byte through `lint_warnings` to the JS consumer.
///
/// The mds-core unit test `warning_wire_escapes_hostile_rule_name` proves the
/// formatter escapes before building the string. This test proves the string that
/// actually crosses the WASM FFI boundary carries no raw control byte (negative) and
/// DOES carry the six-character ASCII sequence backslash-u-0-0-1-B (positive control,
/// PF-013/ADR-009).
///
/// PF-018: hostile bytes are built from Rust `\u{..}` escapes — never authored as
/// literal bytes in this source file.
#[wasm_bindgen_test]
fn wasm_lint_hostile_rule_name_escapes_control_bytes_in_lint_warnings() {
    // Construct the hostile rule name at runtime using Rust char escapes (PF-018).
    let hostile_rule = "\u{1b}[31mhostile-rule\u{1b}[0m".to_string();
    let opts = to_js_object(&serde_json::json!({
        "rules": { hostile_rule: "warn" }
    }));
    let result = mds_wasm::lint("Hello!\n", opts)
        .expect("W-WARN-ESC: lint must succeed with hostile rule name");

    // The warning must be present (D8 / AC-224-1) — call succeeds, lint_warnings is non-empty.
    let lint_warnings = get_prop(&result, "lint_warnings");
    assert!(
        !lint_warnings.is_undefined() && !lint_warnings.is_null(),
        "W-WARN-ESC: lint_warnings must be present for a hostile unknown rule name"
    );
    let warnings_arr = js_sys::Array::from(&lint_warnings);
    assert!(
        warnings_arr.length() > 0,
        "W-WARN-ESC: lint_warnings must be non-empty"
    );
    let w0 = warnings_arr
        .get(0)
        .as_string()
        .expect("W-WARN-ESC: lint_warnings[0] must be a string");

    // Negative: no raw control byte (C0 excl. \t \n, DEL, C1) may survive (ADR-008).
    for (i, ch) in w0.char_indices() {
        let code = ch as u32;
        let is_c0 = code < 0x20 && code != 0x09 && code != 0x0a;
        let is_del = code == 0x7f;
        let is_c1 = (0x80..=0x9f).contains(&code);
        assert!(
            !is_c0 && !is_del && !is_c1,
            "W-WARN-ESC: raw hostile char U+{code:04X} at byte {i} must not appear \
             in lint_warnings[0]; got: {w0:?}"
        );
    }

    // Positive control (PF-013/ADR-009): the sanitized literal must be present so
    // the negative above cannot pass merely because the name never reached the message.
    assert!(
        w0.contains("\\u001B"),
        "W-WARN-ESC: sanitized \\u001B literal must appear in lint_warnings[0]; got: {w0:?}"
    );
}

#[wasm_bindgen_test]
fn wasm_lint_unknown_severity_value_throws_invalid_options() {
    // W-SEVER-1 (AC-224-1 — paired throw arm, lint path): unknown severity
    // VALUES remain a hard error on the WASM surface. napi pins this in L-N-6;
    // Python in test_l5_lint_rules_unknown_severity_raises. Per PF-007 those
    // prove nothing about WASM — this test pins the throw arm here.
    //
    // Severities are a closed enum; "verbose" is not a valid severity string.
    let opts = to_js_object(&serde_json::json!({
        "rules": { "unused-variable": "verbose" }
    }));
    let err = mds_wasm::lint("Hello!\n", opts).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(
        code, "mds::invalid_options",
        "W-SEVER-1: unknown severity value must throw mds::invalid_options; got: {code}"
    );
}

#[wasm_bindgen_test]
fn wasm_lint_virtual_unknown_severity_value_throws_invalid_options() {
    // W-SEVER-2 (AC-224-1 — paired throw arm, lint_virtual path): mirrors
    // W-SEVER-1 for lintVirtual(). Both entry points route through
    // extract_rules(), so both paths are pinned (PF-007).
    let modules_val = to_js_object(&serde_json::json!({ "main.mds": "Hello!\n" }));
    let opts = to_js_object(&serde_json::json!({
        "rules": { "unused-variable": "verbose" }
    }));
    let err = mds_wasm::lint_virtual(modules_val, "main.mds", opts).unwrap_err();
    let code = get_str(&err, "code");
    assert_eq!(
        code, "mds::invalid_options",
        "W-SEVER-2: lint_virtual unknown severity value must throw mds::invalid_options; got: {code}"
    );
}

/// `a`, ESC, `b`, LF, `c`, TAB, `d` — built with `char::from_u32` at runtime, never
/// typed as live bytes (PF-018) — and how the WIRE escaper shows it: ESC and LF as
/// the six-character escape text, TAB raw (#418).
fn hostile_and_shown() -> (String, String) {
    let ch = |cp: u32| char::from_u32(cp).expect("a valid scalar value");
    let esc = |cp: u32| format!("\\u{cp:04X}");
    let hostile: String = ['a', ch(0x1b), 'b', ch(0x0a), 'c', ch(0x09), 'd']
        .iter()
        .collect();
    let shown = format!("a{}b{}c{}d", esc(0x1b), esc(0x0a), ch(0x09));
    (hostile, shown)
}

#[wasm_bindgen_test]
fn wasm_lint_rules_error_wire_escapes_rule_name_and_severity() {
    // W-RULES-ESC (#418): a rule name or severity the `rules` error names is
    // WIRE-escaped, in the wording mds-core gives every binding; a clean name's message
    // is the control.
    let (hostile, shown) = hostile_and_shown();
    let valid = "expected \"off\", \"info\", \"warn\", or \"error\"";
    let cases = [
        (
            serde_json::json!({ hostile.clone(): 1 }),
            format!("options.rules[\"{shown}\"] must be a severity string, got number"),
        ),
        (
            serde_json::json!({ "unused-variable": hostile.clone() }),
            format!("options.rules[\"unused-variable\"]: unknown severity \"{shown}\"; {valid}"),
        ),
        (
            serde_json::json!({ "unused-variable": 1 }),
            "options.rules[\"unused-variable\"] must be a severity string, got number".to_string(),
        ),
    ];
    for (rules, expected) in cases {
        let opts = to_js_object(&serde_json::json!({ "rules": rules }));
        let err = mds_wasm::lint("Hello!\n", opts).unwrap_err();
        assert_eq!(get_str(&err, "code"), "mds::invalid_options", "{expected}");
        assert_eq!(get_str(&err, "message"), expected);
    }
}

#[wasm_bindgen_test]
fn wasm_options_conversion_error_text_is_wire_escaped() {
    // W-SERDE-ESC (#418): a value serde-wasm-bindgen cannot convert — a Symbol —
    // is named in the conversion error it returns, description included, and each
    // options field WASM converts that way wraps that text in its own message. The
    // description must reach the message escaped: present in its shown form (the
    // positive control, PF-013), and no raw ESC or LF anywhere in it.
    let (hostile, shown) = hostile_and_shown();
    let symbol = JsValue::symbol(Some(&hostile));
    let object_with = |key: &str, value: &JsValue| {
        let obj = js_sys::Object::new();
        js_sys::Reflect::set(&obj, &JsValue::from_str(key), value).expect("set a property");
        JsValue::from(obj)
    };
    let cases = [
        (
            "invalid options.rules: ",
            mds_wasm::lint("Hello!\n", object_with("rules", &object_with("a", &symbol))),
        ),
        (
            "invalid options.vars: ",
            mds_wasm::compile("Hello!\n", object_with("vars", &object_with("a", &symbol))),
        ),
        (
            "invalid options.modules: ",
            mds_wasm::compile(
                "Hello!\n",
                object_with("modules", &object_with("a.mds", &symbol)),
            ),
        ),
        (
            "invalid options.moduleAliases: ",
            mds_wasm::compile(
                "Hello!\n",
                object_with("moduleAliases", &object_with("A.mds", &symbol)),
            ),
        ),
        (
            "invalid modules: ",
            mds_wasm::lint_virtual(
                object_with("main.mds", &symbol),
                "main.mds",
                JsValue::UNDEFINED,
            ),
        ),
    ];
    for (prefix, result) in cases {
        let err = result.expect_err(prefix);
        let message = get_str(&err, "message");
        assert_eq!(get_str(&err, "code"), "mds::invalid_options", "{message:?}");
        assert!(message.starts_with(prefix), "{prefix}: {message:?}");
        assert!(
            message.contains(&shown),
            "{prefix}: shown form missing: {message:?}"
        );
        assert!(
            !message.chars().any(|c| c == '\u{1b}' || c == '\n'),
            "{prefix}: raw ESC or LF in {message:?}"
        );
    }
}

// ── vars and rules: one read, BigInt refused (#483) ───────────────────────────

/// A plain JS object with these own properties.
fn js_object(entries: &[(&str, &JsValue)]) -> JsValue {
    let obj = js_sys::Object::new();
    for (key, value) in entries {
        js_sys::Reflect::set(&obj, &JsValue::from_str(key), value).expect("set a property");
    }
    obj.into()
}

/// A JS object whose enumerable property `key` is read through `get`.
fn object_with_getter(key: &str, get: &js_sys::Function) -> JsValue {
    let obj = js_sys::Object::new();
    let descriptor = js_object(&[("get", get), ("enumerable", &JsValue::TRUE)]);
    js_sys::Object::define_property(&obj, &JsValue::from_str(key), descriptor.unchecked_ref());
    obj.into()
}

/// `compile` with `{ vars: value }`, or `lint` with `{ rules: value }`.
fn convert_option(field: &str, value: &JsValue) -> Result<JsValue, JsValue> {
    let opts = js_object(&[(field, value)]);
    if field == "vars" {
        mds_wasm::compile("Hello {{name}}!\n", opts)
    } else {
        mds_wasm::lint("Hello!\n", opts)
    }
}

/// Assert an `mds::invalid_options` error with exactly this message.
fn assert_options_error(result: Result<JsValue, JsValue>, expected: &str) {
    let err = result.expect_err(expected);
    assert_eq!(get_str(&err, "code"), "mds::invalid_options", "{expected}");
    assert_eq!(get_str(&err, "message"), expected);
}

#[wasm_bindgen_test]
fn wasm_vars_and_rules_refuse_a_bigint_with_the_native_message() {
    // The direct exports, not the facade: a BigInt is refused in the words of the
    // native binding, and a clean value of each option still converts.
    let bigint = JsValue::from(js_sys::BigInt::from(1_u32));
    for field in ["vars", "rules"] {
        assert_options_error(
            convert_option(field, &js_object(&[("bad", &bigint)])),
            &format!("invalid options.{field}: InvalidArg, typeof BigInt value could not be deserialized"),
        );
    }
    let out = convert_option("vars", &js_object(&[("name", &JsValue::from_str("World"))]))
        .expect("clean vars compile");
    assert_eq!(get_str(&out, "output"), "Hello World!\n");
    convert_option(
        "rules",
        &js_object(&[("unused-variable", &JsValue::from_str("off"))]),
    )
    .expect("clean rules lint");
}

#[wasm_bindgen_test]
fn wasm_vars_and_rules_give_a_coded_error_for_a_read_that_throws() {
    // A getter or a Proxy trap that throws is refused with mds::invalid_options:
    // never `undefined`, and never the caller's own uncoded exception.
    let throws = js_sys::Function::new_no_args("throw new Error('boom')");
    let proxy = js_sys::Proxy::new(
        &js_sys::Object::new(),
        js_object(&[("ownKeys", &throws)]).unchecked_ref(),
    );
    for field in ["vars", "rules"] {
        for (label, value) in [
            ("getter", object_with_getter("bad", &throws)),
            ("proxy", proxy.clone().into()),
        ] {
            let result = convert_option(field, &value);
            assert!(
                result.is_err(),
                "{field} {label}: a read that throws must fail"
            );
            assert_options_error(
                result,
                &format!("invalid options.{field}: InvalidArg, a value could not be read"),
            );
        }
    }
    // Control: a getter that returns a string is read as that string.
    let world = js_sys::Function::new_no_args("return 'World'");
    let out = convert_option("vars", &object_with_getter("name", &world))
        .expect("a getter that returns a string");
    assert_eq!(get_str(&out, "output"), "Hello World!\n");
}

/// `levels` nested objects, each holding the next one under the key `value`.
fn nested_objects(levels: usize) -> JsValue {
    let mut value = JsValue::from(0);
    for _ in 0..levels {
        value = js_object(&[("value", &value)]);
    }
    value
}

/// The depth refusal of the native binding, for `field`.
fn depth_refusal(field: &str) -> String {
    format!("invalid options.{field}: InvalidArg, value nesting exceeds maximum depth of 1024")
}

/// A value nested `levels` deep must give a result or a coded error on wasm32,
/// never a runtime trap, and the depth check must not refuse it.
fn assert_nested_value_converts(levels: usize) {
    let value = nested_objects(levels);
    for field in ["vars", "rules"] {
        if let Err(err) = convert_option(field, &value) {
            assert!(
                get_prop(&err, "code").as_string().is_some(),
                "{field}: uncoded error {err:?}"
            );
            assert_ne!(get_str(&err, "message"), depth_refusal(field));
        }
    }
}

#[wasm_bindgen_test]
fn wasm_vars_and_rules_nested_256_levels_convert_without_a_trap() {
    assert_nested_value_converts(256);
}

// The debug build overflows the stack at 1024 levels, in the serde-wasm-bindgen
// recursion that reads the value. It does so without the copy as well. The
// release build is the one that ships, and it passes: only it runs this case.
// The 256-level case above keeps the debug job on the same path.
#[cfg(not(debug_assertions))]
#[wasm_bindgen_test]
fn wasm_vars_and_rules_at_the_depth_limit_convert_without_a_trap() {
    // 1024 nested objects is the deepest value the walk admits.
    assert_nested_value_converts(1024);
}

#[wasm_bindgen_test]
fn wasm_vars_and_rules_one_level_past_the_depth_limit_are_refused() {
    for field in ["vars", "rules"] {
        assert_options_error(
            convert_option(field, &nested_objects(1025)),
            &depth_refusal(field),
        );
    }
}

#[wasm_bindgen_test]
fn wasm_vars_keep_an_own_proto_key() {
    // JSON.parse makes `__proto__` an own key. The copy must keep it as a key, and
    // not set the prototype of the copy with it.
    let opts = js_sys::JSON::parse(r#"{"vars":{"__proto__":"own"}}"#).expect("parse the options");
    let out =
        mds_wasm::compile("{{__proto__}}\n", opts).expect("an own __proto__ key is a variable");
    assert_eq!(get_str(&out, "output"), "own\n");
}

// ── Step API: compileStep, checkNetwork, netLimits (#405) ─────────────────────

/// The run key of the step tests: 64 lower-case hex digits.
const RUN_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A secret value that a step test plants.
const PLANTED: &str = "planted-secret-value";

/// The base64 text of the body `{"n": 1}`.
const N_ONE: &str = "eyJuIjogMX0=";

/// The base64 text of the body `{"name": "Ada"}`.
const ADA: &str = "eyJuYW1lIjogIkFkYSJ9";

/// One URL entry.
const ONE: &str = "---\ndata:\n  a: https://a.example/a\n---\n{{a.n}}\n";

/// Two URL entries of one level.
const TWO: &str =
    "---\ndata:\n  a: https://a.example/a\n  b: https://b.example/b\n---\n{{a.n}}{{b.n}}\n";

/// A GET entry and a HEAD entry with an envelope, of one level.
const GET_AND_HEAD: &str = concat!(
    "---\ndata:\n  user: https://api.example/user\n",
    "  ping: {url: 'https://api.example/ping', method: HEAD, envelope: true}\n---\n",
    "{{user.name}} {{ping.status}} {{ping.headers.content_length}}\n",
    "@if ping.body:\nbody\n@else:\nno body\n@end\n",
);

/// One URL entry with a secret header and a text header.
const HEADERS: &str = concat!(
    "---\nid: 7\ndata:\n  a:\n    url: https://a.example/items/{{id}}\n    headers:\n",
    "      Authorization: {secret: TOKEN, prefix: 'Bearer '}\n      X-Plain: kept\n---\n",
    "{{a.n}}\n",
);

/// The failure kinds of the state form, in the order of a message of the core.
const FAILURE_KINDS: &str =
    "timeout, connect, tls, address-refused, origin-refused, method-refused, body-too-large, headers-too-large, protocol";

/// The `network` option of a step function: the allow list and the run key.
fn step_network(allow: &[&str]) -> serde_json::Value {
    serde_json::json!({ "allow": allow, "runKey": RUN_KEY })
}

/// The `network` option of `HEADERS`: the allow list, the secret `TOKEN` for
/// `a.example` and the run key.
fn secret_network(allow: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "allow": allow,
        "secrets": { "TOKEN": { "value": PLANTED, "origin": "a.example" } },
        "runKey": RUN_KEY,
    })
}

/// The start state.
fn start_state() -> serde_json::Value {
    serde_json::json!({ "responses": {} })
}

/// An HTTP 200 answer of the state form with the base64 body `body`.
fn ok_answer(body: &str) -> serde_json::Value {
    serde_json::json!({ "status": 200, "headers": [], "body": body })
}

/// `compileStep` of `source` with the JSON `options` and `state`. The step is given as
/// JSON.
fn compile_step(
    source: &str,
    options: &serde_json::Value,
    state: &serde_json::Value,
) -> Result<serde_json::Value, JsValue> {
    mds_wasm::compile_step(source, to_js_object(options), to_js_object(state))
        .map(|step| serde_wasm_bindgen::from_value(step).expect("a step is JSON"))
}

/// The state that answers each request of the need form `need` with `answer`.
fn answer_each(need: &serde_json::Value, answer: &serde_json::Value) -> serde_json::Value {
    let responses: serde_json::Map<String, serde_json::Value> = need["requests"]
        .as_array()
        .expect("a need form")
        .iter()
        .map(|request| {
            let id = request["id"].as_str().expect("a request ID");
            (id.to_owned(), answer.clone())
        })
        .collect();
    serde_json::json!({ "responses": responses })
}

/// `checkNetwork` of `network` with a URL and an address, each `undefined` when absent,
/// and no method.
fn check_network(
    network: &serde_json::Value,
    url: Option<&str>,
    address: Option<&serde_json::Value>,
) -> Result<JsValue, JsValue> {
    let url = url.map_or(JsValue::UNDEFINED, JsValue::from_str);
    let address = address.map_or(JsValue::UNDEFINED, to_js_object);
    mds_wasm::check_network(to_js_object(network), url, address, JsValue::UNDEFINED)
}

/// `checkNetwork` of `network` with the method `method` only. The result is the failure
/// kind, or `None` for `null`.
fn check_method(network: &serde_json::Value, method: &JsValue) -> Option<String> {
    let kind = mds_wasm::check_network(
        to_js_object(network),
        JsValue::UNDEFINED,
        JsValue::UNDEFINED,
        method.clone(),
    )
    .unwrap();
    assert!(kind.is_null() || kind.is_string(), "null or a failure kind");
    kind.as_string()
}

/// The JSON text of a JS value, as a JS caller logs it.
fn json_text(value: &JsValue) -> String {
    js_sys::JSON::stringify(value).expect("a JSON value").into()
}

/// The message and the help of an error.
fn error_text(err: &JsValue) -> String {
    let help = get_prop(err, "help").as_string().unwrap_or_default();
    format!("{} {help}", get_str(err, "message"))
}

/// TP-115: `compileStep` compiles a GET entry and a HEAD entry with an envelope, with
/// planted responses, to the expected output. Control: a plain `compile` of the same
/// source fails with `mds::network_denied`.
#[wasm_bindgen_test]
fn compile_step_binds_a_get_entry_and_a_head_envelope_entry() {
    let err = mds_wasm::compile(GET_AND_HEAD, JsValue::NULL).unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::network_denied");

    let options = serde_json::json!({ "network": step_network(&["api.example"]) });
    let need = compile_step(GET_AND_HEAD, &options, &start_state()).unwrap();
    assert_eq!(need["kind"], "need");
    let requests = need["requests"].as_array().unwrap();
    let methods: Vec<&str> = requests
        .iter()
        .map(|request| request["method"].as_str().unwrap())
        .collect();
    assert_eq!(methods, ["GET", "HEAD"]);
    let id = |index: usize| requests[index]["id"].as_str().unwrap().to_owned();
    let mut responses = serde_json::Map::new();
    responses.insert(id(0), ok_answer(ADA));
    responses.insert(
        id(1),
        serde_json::json!({ "status": 200, "headers": [["Content-Length", "12"]], "body": "" }),
    );
    let state = serde_json::json!({ "responses": responses });

    let done = compile_step(GET_AND_HEAD, &options, &state).unwrap();
    assert_eq!(done["kind"], "done");
    assert_eq!(done["result"]["kind"], "markdown");
    assert_eq!(done["result"]["output"], "Ada 200 12\nno body\n");
    let templates: Vec<&str> = done["result"]["remoteInputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|input| input["template"].as_str().unwrap())
        .collect();
    assert_eq!(
        templates,
        ["https://api.example/user", "https://api.example/ping"]
    );
}

#[wasm_bindgen_test]
fn compile_step_refuses_module_output_from_a_url_entry() {
    let source = "---\ndata: {remote: 'https://a.example/value'}\n---\n{{remote}}";
    let options = serde_json::json!({ "network": step_network(&["a.example"]) });
    let need = compile_step(source, &options, &start_state()).unwrap();
    assert_eq!(need["kind"], "need");
    let resume = |body| compile_step(source, &options, &answer_each(&need, &ok_answer(body)));
    // JSON string responses: "ok" and a Markdown module with body "Body".
    let done = resume("Im9rIg==").unwrap();
    assert_eq!(done["result"]["output"], "ok\n");
    let err = resume("Ii0tLVxudHlwZTogbWRzXG4tLS1cbkJvZHlcbiI=").unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::data");
}

/// The shared encoder vector file of the Rust, napi, Python and WASM step tests.
const VECTORS: &str = include_str!("../../mds-core/tests/fixtures/encode-vectors.json");

/// A vector value from its code points, each written as `U+` and hex digits.
fn from_code_points(points: &serde_json::Value) -> String {
    points
        .as_array()
        .unwrap()
        .iter()
        .map(|point| {
            let hex = point.as_str().unwrap().strip_prefix("U+").unwrap();
            char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap()
        })
        .collect()
}

/// TP-75 (WASM row): each vector of the shared file, given as a runtime variable,
/// gives through `compileStep` the request bytes of the file in the path, the query and
/// a header of the need form, or the error code of the file, as the Rust row does.
/// Control: the first vector, `abc`, gives its bytes in each placement.
#[wasm_bindgen_test]
fn compile_step_gives_each_shared_vector_its_request_bytes_or_its_code() {
    let file: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
    let variable = file["variable"].as_str().unwrap();
    let vectors = file["vectors"].as_array().unwrap();
    assert_eq!(vectors.len(), 12);
    assert_eq!(vectors[0]["name"], "abc");
    assert!(["path", "query", "header"]
        .iter()
        .all(|placement| vectors[0][placement].get("code").is_none()));
    let network = serde_json::json!({ "allow": file["allow"], "runKey": RUN_KEY });
    for vector in vectors {
        let name = vector["name"].as_str().unwrap();
        let mut vars = serde_json::Map::new();
        vars.insert(
            variable.to_owned(),
            from_code_points(&vector["codepoints"]).into(),
        );
        let options = serde_json::json!({ "vars": vars, "network": network });
        for placement in ["path", "query", "header"] {
            let source = file["sources"][placement].as_str().unwrap();
            let expected = &vector[placement];
            match compile_step(source, &options, &start_state()) {
                Ok(need) => {
                    assert_eq!(need["kind"], "need", "{name} {placement}");
                    let [request] = need["requests"].as_array().unwrap().as_slice() else {
                        panic!("{name} {placement}: expected one request");
                    };
                    let (got, key) = if placement == "header" {
                        assert_eq!(request["headers"][0]["name"], "X-V");
                        (&request["headers"][0]["value"], "value")
                    } else {
                        (&request["url"], "url")
                    };
                    assert_eq!(got, &expected[key], "{name} {placement}");
                }
                Err(err) => assert_eq!(
                    serde_json::Value::from(get_str(&err, "code")),
                    expected["code"],
                    "{name} {placement}"
                ),
            }
        }
    }
}

/// TP-78 (WASM part): a state whose response key is an entry name fails with
/// `mds::invalid_options` and the message of every surface, which does not show the key.
/// Control: the exact hex keys of the need form complete with the expected output.
#[wasm_bindgen_test]
fn compile_step_refuses_a_state_key_that_is_not_a_request_id() {
    let options = serde_json::json!({ "network": step_network(&["a.example", "b.example"]) });
    let need = compile_step(TWO, &options, &start_state()).unwrap();
    assert_eq!(need["requests"].as_array().unwrap().len(), 2);
    let done = compile_step(TWO, &options, &answer_each(&need, &ok_answer(N_ONE))).unwrap();
    assert_eq!(done["result"]["output"], "11\n");

    let named = serde_json::json!({ "responses": { "a": ok_answer(N_ONE) } });
    assert_options_error(
        mds_wasm::compile_step(TWO, to_js_object(&options), to_js_object(&named)),
        "invalid options: the fetch state holds a key that is not a request ID",
    );
}

/// TP-90 (WASM part): a state with an options field, an unknown response field or an
/// unknown failure kind fails with `mds::invalid_options`. Control: an identical resume
/// completes with the same result, as each resume runs every check again.
#[wasm_bindgen_test]
fn compile_step_refuses_an_unknown_state_field_or_failure_kind() {
    let options = serde_json::json!({ "network": step_network(&["a.example", "b.example"]) });
    let need = compile_step(TWO, &options, &start_state()).unwrap();
    let state = answer_each(&need, &ok_answer(N_ONE));
    let first = compile_step(TWO, &options, &state).unwrap();
    let again = compile_step(TWO, &options, &state).unwrap();
    assert_eq!(first, again);
    assert_eq!(first["result"]["output"], "11\n");

    let id = need["requests"][0]["id"].as_str().unwrap();
    let with_response = |response: serde_json::Value| {
        let mut changed = state.clone();
        changed["responses"][id] = response;
        changed
    };
    let mut with_options = state.clone();
    with_options["options"] = serde_json::json!({ "allow": ["c.example"] });
    let cases = [
        (
            with_options,
            r#"invalid options: the fetch state: unknown option key "options"; recognised keys are: responses"#.to_owned(),
        ),
        (
            with_response(serde_json::json!({ "status": 200, "headers": [], "body": N_ONE, "cookies": [] })),
            r#"invalid options: a fetch state response: unknown option key "cookies"; recognised keys are: status, headers, body"#.to_owned(),
        ),
        (
            with_response(serde_json::json!({ "failed": "refused" })),
            format!("invalid options: a fetch state response failure must be one of: {FAILURE_KINDS}"),
        ),
    ];
    for (state, expected) in cases {
        assert_options_error(
            mds_wasm::compile_step(TWO, to_js_object(&options), to_js_object(&state)),
            &expected,
        );
    }
}

#[wasm_bindgen_test]
fn compile_step_lists_all_recognised_keys_in_order() {
    let options = serde_json::json!({ "network": step_network(&["a.example"]), "extra": true });
    assert_options_error(
        mds_wasm::compile_step(ONE, to_js_object(&options), to_js_object(&start_state())),
        concat!(
            r#"unknown option key "extra"; recognised keys are: "#,
            "filename, modules, moduleAliases, vars, sourceMap, sourcesContent, network",
        ),
    );
}

/// TP-84 (WASM part): with no network option, no export asks for a request. A plain
/// `compile` of a URL entry fails with `mds::network_denied`; `compile`, `check` and
/// `lint` refuse the `network` key as an unknown key; and `compileStep` with no
/// `network` option fails with `mds::invalid_options`. Control: `compileStep` with the
/// option needs the one request.
#[wasm_bindgen_test]
fn without_a_network_option_no_export_asks_for_a_request() {
    let err = mds_wasm::compile(ONE, JsValue::NULL).unwrap_err();
    assert_eq!(get_str(&err, "code"), "mds::network_denied");

    let granted = serde_json::json!({ "network": step_network(&["a.example"]) });
    assert_options_error(
        mds_wasm::compile(ONE, to_js_object(&granted)),
        r#"unknown option key "network"; recognised keys are: filename, modules, moduleAliases, vars, sourceMap, sourcesContent"#,
    );
    for result in [
        mds_wasm::check(ONE, to_js_object(&granted)),
        mds_wasm::lint(ONE, to_js_object(&granted)),
    ] {
        let err = result.unwrap_err();
        assert_eq!(get_str(&err, "code"), "mds::invalid_options");
        assert!(get_str(&err, "message").starts_with(r#"unknown option key "network""#));
    }
    for options in [
        JsValue::NULL,
        JsValue::UNDEFINED,
        to_js_object(&serde_json::json!({})),
        to_js_object(&serde_json::json!({ "network": null })),
    ] {
        assert_options_error(
            mds_wasm::compile_step(ONE, options, to_js_object(&start_state())),
            r#"options needs the key "network""#,
        );
    }
    assert_options_error(
        mds_wasm::compile_step(
            ONE,
            to_js_object(&serde_json::json!({ "network": { "allow": ["a.example"] } })),
            to_js_object(&start_state()),
        ),
        r#"invalid options: network needs the key "runKey""#,
    );

    let need = compile_step(ONE, &granted, &start_state()).unwrap();
    assert_eq!(need["requests"].as_array().unwrap().len(), 1);
}

/// The need form of the core for `source` (the module `main.mds`), with the grant of
/// `secret_network(&["a.example"])` built from the core types.
fn core_need(source: &str) -> serde_json::Value {
    let item = mds::AllowItem::parse("a.example").unwrap();
    let value = mds::SecretValue::new(PLANTED.to_owned()).unwrap();
    let secret = mds::Secret::new("TOKEN", value, item.origin()).unwrap();
    let policy = mds::NetworkPolicy::new(vec![item])
        .unwrap()
        .with_secret(secret)
        .unwrap();
    let ctx = mds::FetchContext::new(policy, mds::RunKey::parse_hex(RUN_KEY).unwrap());
    let modules = std::collections::HashMap::from([("main.mds".to_owned(), source.to_owned())]);
    let state = mds::FetchState::new();
    let options = mds::CompileOptions::default();
    mds::compile_step_virtual_fs(
        mds::VirtualFs::new(modules),
        "main.mds",
        None,
        options,
        &ctx,
        &state,
    )
    .unwrap()
    .to_canonical_json(&state)
}

/// The run key and a secret value reach no output of `compileStep`, each checked first:
/// the need form holds the secret descriptor only, and the done form and each error hold
/// neither. Controls: the need form equals the need form of the core and names the
/// secret, and the done form has the output.
#[wasm_bindgen_test]
fn compile_step_shows_no_run_key_and_no_secret_value() {
    let options =
        serde_json::json!({ "filename": "main.mds", "network": secret_network(&["a.example"]) });
    let start = to_js_object(&start_state());
    let need = mds_wasm::compile_step(HEADERS, to_js_object(&options), start.clone()).unwrap();
    let text = json_text(&need);
    assert!(
        !text.contains(PLANTED),
        "the need form holds no secret value"
    );
    assert!(!text.contains(RUN_KEY), "the need form holds no run key");
    let need: serde_json::Value = serde_wasm_bindgen::from_value(need).unwrap();
    assert_eq!(need, core_need(HEADERS));
    assert_eq!(
        need["requests"][0]["headers"][0],
        serde_json::json!({ "name": "Authorization", "secret": "TOKEN", "prefix": "Bearer " })
    );

    let state = to_js_object(&answer_each(&need, &ok_answer(N_ONE)));
    let done = mds_wasm::compile_step(HEADERS, to_js_object(&options), state).unwrap();
    let text = json_text(&done);
    assert!(
        !text.contains(PLANTED),
        "the done form holds no secret value"
    );
    assert!(!text.contains(RUN_KEY), "the done form holds no run key");
    assert_eq!(
        get_str(&get_prop(&done, "result"), "output"),
        "---\nid: 7\n---\n1\n"
    );

    let upper = RUN_KEY.to_uppercase();
    let mut bad_key = options.clone();
    bad_key["network"]["runKey"] = upper.clone().into();
    let unlisted = "---\ndata:\n  b: https://b.example/b\n---\n{{b.n}}\n";
    let timeout = answer_each(&need, &serde_json::json!({ "failed": "timeout" }));
    let named = serde_json::json!({ "responses": { "a": ok_answer(N_ONE) } });
    let errors = [
        mds_wasm::compile_step(HEADERS, to_js_object(&bad_key), start.clone()),
        mds_wasm::compile_step(unlisted, to_js_object(&options), start.clone()),
        mds_wasm::compile_step(HEADERS, to_js_object(&options), to_js_object(&timeout)),
        mds_wasm::compile_step(HEADERS, to_js_object(&options), to_js_object(&named)),
    ]
    .map(|result| result.expect_err("the step fails"));
    for err in &errors {
        let text = error_text(err);
        assert!(!text.contains(PLANTED), "an error shows no secret value");
        assert!(!text.contains(RUN_KEY), "an error shows no run key");
        assert!(!text.contains(&upper), "an error shows no run key text");
    }
    let codes = errors.each_ref().map(|err| get_str(err, "code"));
    assert_eq!(
        codes,
        [
            "mds::invalid_options",
            "mds::network_denied",
            "mds::network",
            "mds::invalid_options",
        ]
    );
    assert_eq!(
        get_str(&errors[0], "message"),
        "invalid options: network.runKey must be 64 lower-case hex digits"
    );
}

/// A network option or a state that does not convert to JSON fails with fixed text: a
/// symbol whose description is a planted secret value is not in the message, checked
/// first. Control: the same option with the text value needs its request.
#[wasm_bindgen_test]
fn a_step_input_that_does_not_convert_shows_no_text_of_it() {
    let network = |value: &JsValue, run_key: bool| {
        let secret = js_object(&[
            ("value", value),
            ("origin", &JsValue::from_str("a.example")),
        ]);
        let allow = to_js_object(&serde_json::json!(["a.example"]));
        let secrets = js_object(&[("TOKEN", &secret)]);
        let key = JsValue::from_str(RUN_KEY);
        let mut entries = vec![("allow", &allow), ("secrets", &secrets)];
        if run_key {
            entries.push(("runKey", &key));
        }
        js_object(&entries)
    };
    let symbol = JsValue::symbol(Some(PLANTED));
    let start = to_js_object(&start_state());
    let options = js_object(&[("network", &network(&JsValue::from_str(PLANTED), true))]);
    let need = mds_wasm::compile_step(HEADERS, options, start.clone()).unwrap();
    assert_eq!(get_str(&need, "kind"), "need");

    let granted = js_object(&[("network", &network(&symbol, true))]);
    let symbol_state = js_object(&[("responses", &js_object(&[("a", &symbol)]))]);
    let simple = to_js_object(&serde_json::json!({ "network": step_network(&["a.example"]) }));
    let cases = [
        (
            mds_wasm::compile_step(HEADERS, granted, start),
            "invalid options.network: a value is not a JSON value",
        ),
        (
            mds_wasm::compile_step(ONE, simple, symbol_state),
            "invalid state: a value is not a JSON value",
        ),
        (
            mds_wasm::check_network(
                network(&symbol, false),
                JsValue::UNDEFINED,
                JsValue::UNDEFINED,
                JsValue::UNDEFINED,
            ),
            "invalid network: a value is not a JSON value",
        ),
    ];
    for (result, expected) in cases {
        let err = result.expect_err(expected);
        let message = get_str(&err, "message");
        assert!(!message.contains(PLANTED), "the message shows no value");
        assert_eq!(get_str(&err, "code"), "mds::invalid_options", "{expected}");
        assert_eq!(message, expected);
    }
}

/// `checkNetwork` runs the allow-list check of the core on a URL and the address check
/// on an address. It gives `null` or the failure kind of the state form, and no text. A
/// URL is checked first, and a value that is not a URL text or an address `{ip, port}`
/// is refused. Controls: a listed origin and an address that the list opens give `null`.
#[wasm_bindgen_test]
fn check_network_gives_null_or_a_failure_kind() {
    let network = serde_json::json!({ "allow": ["a.example", "http://127.0.0.1:8080"] });
    let check = |url: Option<&str>, address: Option<&serde_json::Value>| {
        check_network(&network, url, address).unwrap()
    };
    let at = |ip: &str, port: u16| serde_json::json!({ "ip": ip, "port": port });
    assert!(check(None, None).is_null());
    assert!(check(Some("https://a.example/x?q=1"), None).is_null());
    assert!(check(Some("http://127.0.0.1:8080/x"), None).is_null());
    assert!(check(None, Some(&at("127.0.0.1", 8080))).is_null());
    assert!(check(None, Some(&at("8.8.8.8", 443))).is_null());
    assert!(check(Some("https://a.example/"), Some(&at("8.8.8.8", 443))).is_null());

    for url in [
        "https://b.example/x",
        "https://a.example:8443/x",
        "http://a.example/x",
        "a.example/x",
    ] {
        assert_eq!(
            check(Some(url), None).as_string().as_deref(),
            Some("origin-refused"),
            "{url}"
        );
    }
    let not_text = mds_wasm::check_network(
        to_js_object(&network),
        JsValue::from_f64(1.0),
        JsValue::UNDEFINED,
        JsValue::UNDEFINED,
    )
    .unwrap();
    assert_eq!(not_text.as_string().as_deref(), Some("origin-refused"));
    assert_eq!(
        check(Some("https://b.example/"), Some(&at("10.0.0.1", 443)))
            .as_string()
            .as_deref(),
        Some("origin-refused")
    );

    for address in [
        at("127.0.0.1", 8081),
        at("10.0.0.1", 443),
        at("::1", 8080),
        serde_json::json!({ "ip": "8.8.8.8", "port": 1.5 }),
        serde_json::json!({ "ip": "8.8.8.8", "port": 70000 }),
        serde_json::json!({ "ip": "8.8.8.8" }),
        serde_json::json!({ "ip": "not an address", "port": 443 }),
        serde_json::json!("8.8.8.8:443"),
    ] {
        assert_eq!(
            check(None, Some(&address)).as_string().as_deref(),
            Some("address-refused"),
            "{address}"
        );
    }
}

/// `checkNetwork` parses its option as a loop driver does: a bad option fails with
/// `mds::invalid_options`, and `runKey` is an unknown key, named without its value,
/// checked first. Control: the same option with no run key passes.
#[wasm_bindgen_test]
fn check_network_refuses_a_bad_option() {
    let mut network = step_network(&["a.example"]);
    let err = check_network(&network, None, None).unwrap_err();
    let message = get_str(&err, "message");
    assert!(!message.contains(RUN_KEY), "the message shows no run key");
    assert_eq!(get_str(&err, "code"), "mds::invalid_options");
    assert_eq!(
        message,
        r#"invalid options: network: unknown option key "runKey"; recognised keys are: allow, allowImports, secrets, allowMethods, repeatedBuild, allowRepeatedMethods, strictOrigins"#
    );
    assert_options_error(
        mds_wasm::check_network(
            JsValue::UNDEFINED,
            JsValue::UNDEFINED,
            JsValue::UNDEFINED,
            JsValue::UNDEFINED,
        ),
        "invalid options: network must be an object, got null",
    );
    network.as_object_mut().unwrap().remove("runKey");
    assert!(check_network(&network, None, None).unwrap().is_null());
}

/// Each failure kind that `checkNetwork` gives is a failure kind of the state form: as
/// the answer to a request, it fails the step with `mds::network_denied` and the fixed
/// reason of its check. Control: a 200 answer completes.
#[wasm_bindgen_test]
fn a_check_network_failure_kind_answers_a_request_as_denied() {
    let options = serde_json::json!({ "network": step_network(&["a.example"]) });
    let need = compile_step(ONE, &options, &start_state()).unwrap();
    let done = compile_step(ONE, &options, &answer_each(&need, &ok_answer(N_ONE))).unwrap();
    assert_eq!(done["result"]["output"], "1\n");

    let network = serde_json::json!({ "allow": ["a.example"] });
    let refused = [
        (
            check_network(&network, Some("https://b.example/"), None),
            "the sender refuses an origin that is not in its allow list",
        ),
        (
            check_network(
                &network,
                None,
                Some(&serde_json::json!({ "ip": "10.0.0.1", "port": 443 })),
            ),
            "the address is in a refused range",
        ),
    ];
    for (kind, reason) in refused {
        let kind = kind.unwrap().as_string().expect("a failure kind");
        let state = answer_each(&need, &serde_json::json!({ "failed": kind }));
        let err = compile_step(ONE, &options, &state).unwrap_err();
        let message = get_str(&err, "message");
        assert_eq!(get_str(&err, "code"), "mds::network_denied", "{message}");
        assert!(message.contains(reason), "{message}");
    }
}

/// A POST entry with a JSON body. A leaf that is one whole reference keeps the number
/// type of `id`, and a leaf with other text is one string.
const POST_BODY: &str = concat!(
    "---\nid: 7\ndata:\n",
    "  w: {url: 'https://a.example/w', method: POST, body: {id: '{{id}}', s: 'n{{id}}'}}\n",
    "---\n{{w.n}}\n",
);

/// The base64 text of the body `{"id":7,"s":"n7"}`.
const POST_BODY_BYTES: &str = "eyJpZCI6NywicyI6Im43In0=";

/// The output of `POST_BODY` for the answer `{"n": 1}`.
const POST_BODY_OUTPUT: &str = "---\nid: 7\n---\n1\n";

/// A POST entry and a GET entry of one level. The POST comes first in derive order.
const POST_AND_GET: &str = concat!(
    "---\ndata:\n  write: {url: 'https://a.example/write', method: POST}\n",
    "  read: https://a.example/read\n---\n{{read.n}} {{write.n}}\n",
);

/// A network option for `a.example` with the method grant `methods`. When `repeated` is
/// given, the option also has the repeated-build mark and that value for its separate
/// grant. The option has no run key, as `checkNetwork` takes it.
fn method_grant(methods: &[&str], repeated: Option<bool>) -> serde_json::Value {
    let mut network = serde_json::json!({ "allow": ["a.example"], "allowMethods": methods });
    if let Some(separate) = repeated {
        network["repeatedBuild"] = true.into();
        network["allowRepeatedMethods"] = separate.into();
    }
    network
}

/// The `compileStep` options of the network option `network` with the run key.
fn step_options(network: &serde_json::Value) -> serde_json::Value {
    let mut network = network.clone();
    network["runKey"] = RUN_KEY.into();
    serde_json::json!({ "network": network })
}

/// The method and the URL of each request of the need form `need`.
fn sends(need: &serde_json::Value) -> Vec<(&str, &str)> {
    need["requests"]
        .as_array()
        .expect("a need form")
        .iter()
        .map(|request| {
            let method = request["method"].as_str().expect("a method");
            (method, request["url"].as_str().expect("a URL"))
        })
        .collect()
}

/// TP-101 and AC-45 (WASM parts): with the method grant of POST, a POST entry gives a
/// need form with the method `POST`, the JSON content type that the core adds and the
/// serialized body as base64 text, and the answer completes the compile. Without the
/// method in the grant, and in a repeated build without the separate grant, the same
/// compile fails with `mds::network_denied` at the method check. Control: with the
/// separate grant, the repeated build needs the same request.
#[wasm_bindgen_test]
fn compile_step_sends_a_post_body_only_with_the_method_grant() {
    let options = step_options(&method_grant(&["POST"], None));
    let need = compile_step(POST_BODY, &options, &start_state()).unwrap();
    assert_eq!(need["kind"], "need");
    assert_eq!(sends(&need), [("POST", "https://a.example/w")]);
    let request = &need["requests"][0];
    assert_eq!(
        request["headers"],
        serde_json::json!([{ "name": "content-type", "value": "application/json" }])
    );
    assert_eq!(request["body"], POST_BODY_BYTES);
    let done = compile_step(POST_BODY, &options, &answer_each(&need, &ok_answer(N_ONE))).unwrap();
    assert_eq!(done["result"]["output"], POST_BODY_OUTPUT);

    let repeated = step_options(&method_grant(&["POST"], Some(true)));
    assert_eq!(
        compile_step(POST_BODY, &repeated, &start_state()).unwrap(),
        need
    );

    let prefix = concat!(
        r#"network access denied for data entries: "input.mds", entry "w", "#,
        r#"URL "https://a.example/w", origin "https://a.example": "#,
    );
    let not_granted = "method: the method is not in the method grant of the host";
    let refused = [
        (
            serde_json::json!({ "network": step_network(&["a.example"]) }),
            not_granted,
        ),
        (step_options(&method_grant(&["DELETE"], None)), not_granted),
        (
            step_options(&method_grant(&["POST"], Some(false))),
            "repeated-build: an effect method in a repeated build needs its separate grant",
        ),
    ];
    for (options, tail) in refused {
        let err = compile_step(POST_BODY, &options, &start_state()).unwrap_err();
        assert_eq!(get_str(&err, "code"), "mds::network_denied", "{tail}");
        assert_eq!(get_str(&err, "message"), format!("{prefix}{tail}"));
    }
}

/// TP-102 (WASM part): a level with a GET and a POST gives a need with the GET only,
/// though the POST comes first in derive order. Control: the answer to the GET gives a
/// need with the POST only, and the answer to the POST completes the compile.
#[wasm_bindgen_test]
fn compile_step_gives_the_post_of_a_level_after_its_get() {
    let options = step_options(&method_grant(&["POST"], None));
    let first = compile_step(POST_AND_GET, &options, &start_state()).unwrap();
    assert_eq!(sends(&first), [("GET", "https://a.example/read")]);

    let mut state = answer_each(&first, &ok_answer(N_ONE));
    let second = compile_step(POST_AND_GET, &options, &state).unwrap();
    assert_eq!(sends(&second), [("POST", "https://a.example/write")]);
    let id = second["requests"][0]["id"].as_str().unwrap();
    state["responses"][id] = ok_answer(N_ONE);
    let done = compile_step(POST_AND_GET, &options, &state).unwrap();
    assert_eq!(done["result"]["output"], "1 1\n");
}

/// TP-133 (WASM part): with a method, `checkNetwork` runs the method check of the core,
/// after the URL check and before the address check. GET and HEAD need no grant. A
/// method that is not in the grant, a name that is not an exact upper-case method name,
/// a value that is not text, and an effect method of a repeated build without the
/// separate grant each give `method-refused`. As the answer to a request, that kind
/// fails the step with `mds::network_denied` and the fixed reason of the sender method
/// check. Controls: a granted method gives `null`, also in a repeated build with the
/// separate grant, and a 200 answer completes.
#[wasm_bindgen_test]
fn check_network_refuses_a_method_that_the_grant_does_not_allow() {
    let post = method_grant(&["POST"], None);
    let text = |name: &str| JsValue::from_str(name);
    for name in ["POST", "GET", "HEAD"] {
        assert_eq!(check_method(&post, &text(name)), None, "{name}");
    }
    let separate = method_grant(&["POST"], Some(true));
    assert_eq!(check_method(&separate, &text("POST")), None);

    let refused = [
        (&post, text("DELETE")),
        (&post, text("OPTIONS")),
        (&post, text("post")),
        (&post, text("TRACE")),
        (&post, text("")),
        (&post, JsValue::from_f64(1.0)),
        (&method_grant(&[], None), text("POST")),
        (&method_grant(&["POST"], Some(false)), text("POST")),
    ];
    for (network, method) in refused {
        assert_eq!(
            check_method(network, &method).as_deref(),
            Some("method-refused"),
            "{method:?}"
        );
    }

    let ordered = |url: &str, method: &str| {
        let address = to_js_object(&serde_json::json!({ "ip": "10.0.0.1", "port": 443 }));
        mds_wasm::check_network(to_js_object(&post), text(url), address, text(method))
            .unwrap()
            .as_string()
    };
    let refused_by = |kind: &str| Some(kind.to_owned());
    assert_eq!(
        ordered("https://b.example/", "DELETE"),
        refused_by("origin-refused")
    );
    assert_eq!(
        ordered("https://a.example/", "DELETE"),
        refused_by("method-refused")
    );
    assert_eq!(
        ordered("https://a.example/", "POST"),
        refused_by("address-refused")
    );

    let options = step_options(&post);
    let need = compile_step(POST_BODY, &options, &start_state()).unwrap();
    let done = compile_step(POST_BODY, &options, &answer_each(&need, &ok_answer(N_ONE))).unwrap();
    assert_eq!(done["result"]["output"], POST_BODY_OUTPUT);
    let kind = check_method(&post, &text("DELETE")).expect("a failure kind");
    let state = answer_each(&need, &serde_json::json!({ "failed": kind }));
    let err = compile_step(POST_BODY, &options, &state).unwrap_err();
    let message = get_str(&err, "message");
    assert_eq!(get_str(&err, "code"), "mds::network_denied", "{message}");
    assert!(
        message.ends_with("method: the sender refuses a method that its own grant does not allow"),
        "{message}"
    );
}

/// `netLimits` gives the network limits of the core and the user agent of every sender,
/// so the JS driver and the JS transport keep no copy of them.
#[wasm_bindgen_test]
fn net_limits_are_the_core_constants() {
    let limits: serde_json::Value = serde_wasm_bindgen::from_value(mds_wasm::net_limits()).unwrap();
    assert_eq!(
        limits,
        serde_json::json!({
            "requestTimeoutMs": mds::REQUEST_TIMEOUT.as_millis() as u64,
            "compileDeadlineMs": mds::COMPILE_DEADLINE.as_millis() as u64,
            "maxParallelSends": mds::MAX_PARALLEL_SENDS,
            "maxRequestsPerCompile": mds::MAX_REQUESTS_PER_COMPILE,
            "maxResponseBytes": mds::MAX_RESPONSE_BYTES,
            "maxResponseHeaderBytes": mds::MAX_RESPONSE_HEADER_BYTES,
            "maxResolvedAddrs": mds::MAX_RESOLVED_ADDRS,
            "maxResponseBodyBytesPerCompile": mds::FetchState::new().body_bytes_left(),
            "maxRequestBodyBytes": mds::MAX_REQUEST_BODY_BYTES,
            "maxEffectSendsPerSession": mds::MAX_EFFECT_SENDS_PER_SESSION,
            "maxEffectRecordBytes": mds::MAX_EFFECT_RECORD_BYTES,
            "userAgent": mds::USER_AGENT,
        })
    );
    assert_eq!(
        limits["userAgent"],
        concat!("mds-fetch/", env!("CARGO_PKG_VERSION"))
    );
}
