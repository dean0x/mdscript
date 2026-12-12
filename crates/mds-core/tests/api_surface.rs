use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use mds::{
    CompileResult, CompiledOutput, FileSystem, FixLineSpan, LintConfig, LintDiagnostic, LintResult,
    MdsError, ModuleCache, NativeFs, ParseSeverityError, Severity, Value, VirtualFs,
    MAX_DIAGNOSTICS, MAX_FILE_SIZE, MAX_TRAVERSAL_DEPTH,
};

#[test]
fn public_functions_exist() {
    let _: fn(&str) -> Result<String, MdsError> = mds::format_str;
    let _: fn(&str, Option<&Path>) -> Result<String, MdsError> = mds::format_str_with;
    let _: fn(&str, Option<&Path>, &str) -> Result<String, MdsError> = mds::format_str_named;
    let _ = mds::format_str("Hello!\n");
    let _ = mds::format_str_with("Hello!\n", None);
    let _ = mds::format_str_named("Hello!\n", None, "<test>");
    let _ = mds::compile_str("---\nname: World\n---\nHello {{name}}!\n");
    let _ = mds::compile_str_with("Hello!\n", None, None);
    let _ = mds::compile_str_collecting_warnings("Hello!\n", None, None);
    let _ = mds::compile(Path::new("nonexistent.mds"), None);
    let _ = mds::compile_collecting_warnings(Path::new("nonexistent.mds"), None);
    let _ = mds::compile_file("nonexistent.mds");
    let _ = mds::compile_virtual(HashMap::new(), "main.mds", None);
    let _ = mds::compile_virtual_collecting_warnings(HashMap::new(), "main.mds", None);
    let _ = mds::check_str("Hello!\n");
    let _ = mds::check_str_with("Hello!\n", None, None);
    let _ = mds::check_str_collecting_warnings("Hello!\n", None, None);
    let _ = mds::check(Path::new("nonexistent.mds"), None);
    let _ = mds::check_collecting_warnings(Path::new("nonexistent.mds"), None);
    let _ = mds::check_virtual(HashMap::new(), "main.mds", None);
    let _ = mds::check_virtual_collecting_warnings(HashMap::new(), "main.mds", None);
    let _ = mds::load_vars_file(Path::new("nonexistent.json"));
    let _ = mds::load_vars_str("{}");
    let _ = mds::load_vars_file_reporting_duplicates(Path::new("nonexistent.json"));
    let _ = mds::load_vars_str_reporting_duplicates("{}");
}

#[test]
fn host_panic_helper_signatures_exist_without_an_implicit_install() {
    let _: fn() = mds::host_panic::install;
    let _: fn(fn() -> u8) -> std::thread::Result<u8> = mds::host_panic::catching;
}

/// #409: `display_native_path` is callable via the crate root with the expected
/// `Path -> Cow<Path>` signature. It is the single public entry point CLI and
/// binding display sinks use to strip a Windows verbatim prefix (`\\?\C:\…`)
/// from a path before showing it to a user; off Windows (this host) a canonical
/// path is never verbatim, so it is a documented no-op — pinned here rather than
/// under `#[cfg(windows)]`, since every host must have this function.
#[test]
fn display_native_path_function_exists() {
    let _: fn(&Path) -> Cow<'_, Path> = mds::display_native_path;
    let unchanged = Path::new("relative/path.mds");
    assert_eq!(&*mds::display_native_path(unchanged), unchanged);
}

/// #409 (Windows only): `display_native_path` actually strips a lossless
/// verbatim prefix. The pin test above only exercises the no-op case, which
/// passes trivially on every host, Windows included.
#[cfg(windows)]
#[test]
fn display_native_path_strips_verbatim_prefix_on_windows() {
    let verbatim = Path::new(r"\\?\C:\Users\example\file.mds");
    let shown = mds::display_native_path(verbatim);
    assert_eq!(shown.as_ref(), Path::new(r"C:\Users\example\file.mds"));
}

/// #265: `is_forbidden_path_char` and `escape_path_for_message` are callable via
/// the crate root with the expected signatures, the predicate classifies TAB as
/// forbidden and `a` as allowed, and the escaper renders TAB as its six-character
/// escape.
#[test]
fn forbidden_path_char_functions_exist() {
    let _: fn(char) -> bool = mds::is_forbidden_path_char;
    let _: fn(&str) -> Cow<'_, str> = mds::escape_path_for_message;
    assert!(mds::is_forbidden_path_char('\t'));
    assert!(!mds::is_forbidden_path_char('a'));
    assert_eq!(&*mds::escape_path_for_message("a\tb"), "a\\u0009b");
}

/// #413: `reject_forbidden_path` — the forbidden-character refusal the CLI words its
/// own path refusals with — is callable via the crate root: it scans one path and names
/// another, as typed.
#[test]
fn reject_forbidden_path_function_exists() {
    let _: fn(&str, &Path, &str) -> Result<(), MdsError> = mds::reject_forbidden_path;
    mds::reject_forbidden_path("path", Path::new("clean"), "clean").unwrap();
    let err = mds::reject_forbidden_path("resolved path", Path::new("a\tb"), "typed").unwrap_err();
    assert!(matches!(err, MdsError::Io { .. }), "{err:?}");
    assert_eq!(
        err.to_string(),
        "resolved path contains forbidden character U+0009: \"typed\""
    );
}

/// #428: `read_at_most` — the bounded read behind every capped read, the CLI's stdin
/// and stale-map check included — is callable via the crate root: it stops at `limit`
/// bytes and never holds more.
#[test]
fn read_at_most_function_exists() {
    let _: fn(&mut &'static [u8], u64, u64) -> std::io::Result<Vec<u8>> = mds::read_at_most;
    let bytes = mds::read_at_most(&mut &b"Hello!\n"[..], 4, 0).unwrap();
    assert_eq!(bytes, b"Hell");
    assert!(bytes.capacity() <= 4, "capacity {}", bytes.capacity());
}

/// #414: `check_module_bytes` — NativeFs's post-read checks, shared with the WASM
/// backend's `preflightModule` — is callable via the crate root with the expected
/// signature: text in, the size and UTF-8 refusals out.
#[test]
fn check_module_bytes_function_exists() {
    let _: fn(Vec<u8>, &str) -> Result<String, MdsError> = mds::check_module_bytes;
    assert_eq!(
        mds::check_module_bytes(b"hi\n".to_vec(), "a.mds").unwrap(),
        "hi\n"
    );
    let err = mds::check_module_bytes(vec![0xff], "a.mds").unwrap_err();
    assert!(matches!(err, MdsError::Io { .. }), "{err:?}");
    let err = mds::check_module_bytes(vec![b'x'; MAX_FILE_SIZE as usize + 1], "a.mds").unwrap_err();
    assert!(matches!(err, MdsError::ResourceLimit { .. }), "{err:?}");
}

/// #417: `check_module_type` — the resolver's not-an-MDS-file check, shared with the
/// WASM backend's `preflightModule` — is callable via the crate root: it judges the
/// key's extension and names the path as typed. It takes the two as one
/// `#[non_exhaustive]` `ModuleRef`, built in two named steps — `ModuleRef::keyed`,
/// then `ModuleKey::typed` — whose fields are readable.
#[test]
fn check_module_type_function_exists() {
    let _: for<'a> fn(mds::ModuleRef<'a>, &str) -> Result<(), MdsError> = mds::check_module_type;
    let _: fn(&'static str) -> mds::ModuleKey<'static> = mds::ModuleRef::keyed;
    let _: fn(mds::ModuleKey<'static>, &'static str) -> mds::ModuleRef<'static> =
        mds::ModuleKey::typed;

    let module = mds::ModuleRef::keyed("/p/doc.txt").typed("./sub/../doc.txt");
    let mds::ModuleRef { key, typed, .. } = module;
    assert_eq!((key, typed), ("/p/doc.txt", "./sub/../doc.txt"));
    let err = mds::check_module_type(module, "hi\n").unwrap_err();
    assert!(matches!(err, MdsError::NotMdsFile { .. }), "{err:?}");
    assert_eq!(err.to_string(), "not an MDS file: ./sub/../doc.txt");
    // Control: the extension judged is the key's.
    mds::check_module_type(
        mds::ModuleRef::keyed("/p/Doc.mds").typed("./doc.txt"),
        "hi\n",
    )
    .unwrap();
}

#[test]
fn marker_agreement_function_is_public() {
    let check: for<'a> fn(mds::ModuleRef<'a>, &str) -> Result<(), MdsError> =
        mds::check_marker_agreement;
    let module = mds::ModuleRef::keyed("note.md").typed("./note.md");
    let err = check(module, "---\ntype: mds # note\n---\n").unwrap_err();
    assert_eq!(err.serialize().code, "mds::import");
}

#[test]
fn module_count_exceeded_constructor_is_public() {
    let constructor: fn() -> MdsError = mds::module_count_exceeded;
    let err = constructor();
    assert!(matches!(err, MdsError::ResourceLimit { .. }));
    assert_eq!(err.serialize().code, "mds::resource_limit");
    assert_eq!(
        err.to_string(),
        "resource limit exceeded: module count exceeds maximum of 256 modules besides the entry"
    );
}

#[test]
fn not_mds_file_constructor_is_public_and_spanless() {
    let constructor: fn(String) -> MdsError = MdsError::not_mds_file;
    let err = constructor("./sub/../doc.txt".to_owned());
    match &err {
        MdsError::NotMdsFile { path, span, src } => {
            assert_eq!(path, "./sub/../doc.txt");
            assert!(span.is_none());
            assert!(src.is_none());
        }
        other => panic!("expected NotMdsFile, got {other:?}"),
    }
    assert_eq!(err.to_string(), "not an MDS file: ./sub/../doc.txt");
    assert_eq!(err.serialize().code, "mds::not_mds");
    assert!(err.serialize().span.is_none());
    assert_eq!(err.source_name(), None);
}

/// #423: a not-MDS error exposes the importing directive's span and source name.
#[test]
fn not_mds_import_span_is_public() {
    let err = mds::compile_virtual(
        HashMap::from([
            ("a.mds".to_string(), "\n@import \"./c.txt\"\n".to_string()),
            ("c.txt".to_string(), "Hi\n".to_string()),
        ]),
        "a.mds",
        None,
    )
    .unwrap_err();
    assert_eq!(err.serialize().code, "mds::not_mds");
    let span = err.serialize().span.expect("not-MDS import span is public");
    assert_eq!((span.offset, span.length), (1, 17));
    assert_eq!((span.line, span.column), (Some(2), Some(1)));
    assert_eq!(err.source_name(), Some("a.mds"));

    let _: fn(String, &str, &str, usize, usize) -> MdsError = MdsError::not_mds_file_at;
    let constructed =
        MdsError::not_mds_file_at("./c.txt", "a.mds", "\n@import \"./c.txt\"\n", 1, 17);
    match &constructed {
        MdsError::NotMdsFile { path, span, src } => {
            let _: &String = path;
            let _: &Option<miette::SourceSpan> = span;
            let _: &Option<std::sync::Arc<miette::NamedSource<String>>> = src;
            assert_eq!(path, "./c.txt");
            assert_eq!(span.as_ref().map(|s| (s.offset(), s.len())), Some((1, 17)));
            assert_eq!(src.as_ref().map(|s| s.name()), Some("a.mds"));
        }
        other => panic!("expected NotMdsFile, got {other:?}"),
    }
    assert_eq!(constructed.serialize().span, err.serialize().span);
    assert_eq!(constructed.source_name(), err.source_name());

    // A caller-supplied label uses the same escape rule as resolver-built labels.
    let label = "a\x1b\n.mds";
    assert!(label.contains(char::from(0x1b)) && label.contains('\n'));
    let escaped = MdsError::not_mds_file_at("./c.txt", label, "@import \"./c.txt\"\n", 0, 17);
    assert_eq!(escaped.source_name(), Some("a\\u001B\\u000A.mds"));
}

/// #414: `scan_import_records` and its `#[non_exhaustive]` `ImportRecord` /
/// `ImportKind` / `ResolveAs` are reachable from the crate root: the fields are
/// readable, and a match on the kind or on `ResolveAs` needs a wildcard arm, as a new
/// variant may be added.
#[test]
fn scan_import_records_function_exists() {
    let _: fn(&str, mds::ResolveAs) -> Result<Vec<mds::ImportRecord>, MdsError> =
        mds::scan_import_records;
    let name = |resolve_as| match resolve_as {
        mds::ResolveAs::Standalone => "standalone",
        mds::ResolveAs::Base => "base",
        _ => "another way",
    };
    assert_eq!(name(mds::ResolveAs::Base), "base");
    let records = mds::scan_import_records("@extends \"./base.mds\"\n", mds::ResolveAs::Standalone)
        .expect("the source parses");
    let record: &mds::ImportRecord = &records[0];
    let _: &String = &record.path;
    let _: Option<usize> = record.frontmatter_index;
    let _: &Option<mds::SerializedSpan> = &record.span;
    let kind = match record.kind {
        mds::ImportKind::Extends => "extends",
        _ => "another kind",
    };
    assert_eq!(kind, record.kind.name());
}

/// #414: `VirtualFs::with_aliases` and the compile, check and lint entry points that
/// take a `VirtualFs` are reachable from an external crate: an aliased import reaches
/// the module its alias names, and an alias that names no module is refused.
#[test]
fn virtual_fs_aliases_api_exists() {
    type Vars = Option<HashMap<String, Value>>;
    let _: fn(VirtualFs, HashMap<String, String>) -> Result<VirtualFs, mds::ModuleAliasError> =
        VirtualFs::with_aliases;
    let _: fn(VirtualFs, &str, Vars, mds::CompileOptions) -> Result<CompileResult, MdsError> =
        mds::compile_virtual_fs;
    let _: fn(VirtualFs, &str, Vars) -> Result<Vec<String>, MdsError> = mds::check_virtual_fs;
    let _: fn(VirtualFs, &str, Vars, &LintConfig) -> Result<LintResult, MdsError> =
        mds::lint_virtual_fs;

    let modules = HashMap::from([
        (
            "main.mds".to_string(),
            "@import \"./Hi.mds\" as h\n@include h\n".to_string(),
        ),
        ("hi.mds".to_string(), "Hi!\n".to_string()),
    ]);
    let alias = |target: &str| HashMap::from([("Hi.mds".to_string(), target.to_string())]);
    let fs = VirtualFs::new(modules.clone())
        .with_aliases(alias("hi.mds"))
        .unwrap();
    let result =
        mds::compile_virtual_fs(fs, "main.mds", None, mds::CompileOptions::default()).unwrap();
    assert_eq!(result.dependencies, ["hi.mds"]);
    let err = VirtualFs::new(modules.clone())
        .with_aliases(alias("gone.mds"))
        .unwrap_err();
    // #414: the refusal carries the alias and the reason apart, and converts into
    // `mds::io`; a map past a bound converts into `mds::resource_limit`.
    assert!(
        matches!(
            &err,
            mds::ModuleAliasError::Refused { alias, reason, .. }
                if alias == "Hi.mds" && reason == "its module key \"gone.mds\" names no module"
        ),
        "{err:?}"
    );
    let as_error: &dyn std::error::Error = &err;
    assert_eq!(
        as_error.to_string(),
        "module alias \"Hi.mds\": its module key \"gone.mds\" names no module"
    );
    assert!(matches!(MdsError::from(err), MdsError::Io { .. }));
    let too_many: HashMap<String, String> = (0..=mds::MAX_MODULE_ALIASES)
        .map(|i| (format!("A{i}.mds"), "hi.mds".to_string()))
        .collect();
    let err = VirtualFs::new(modules).with_aliases(too_many).unwrap_err();
    assert!(
        matches!(err, mds::ModuleAliasError::TooMany { count, .. } if count == mds::MAX_MODULE_ALIASES + 1),
        "{err:?}"
    );
    assert!(matches!(
        MdsError::from(err),
        MdsError::ResourceLimit { .. }
    ));

    // `check_virtual_fs` returns its warnings — an `@include` of a module with no body
    // text warns — and an empty list for a clean module.
    let modules = HashMap::from([
        (
            "main.mds".to_string(),
            "@import \"./fns.mds\" as fns\n@include fns\n".to_string(),
        ),
        ("fns.mds".to_string(), "@define f():\nF\n@end\n".to_string()),
    ]);
    let warnings = mds::check_virtual_fs(VirtualFs::new(modules), "main.mds", None).unwrap();
    assert!(
        warnings.iter().any(|w| w.contains("no body text")),
        "{warnings:?}"
    );
    let clean = HashMap::from([("main.mds".to_string(), "Hi!\n".to_string())]);
    assert_eq!(
        mds::check_virtual_fs(VirtualFs::new(clean), "main.mds", None).unwrap(),
        Vec::<String>::new()
    );
}

/// #326: `VarsLoad` fields are readable from an external crate. `#[non_exhaustive]`
/// forbids a struct literal, so the type is only obtainable through the load API.
#[test]
fn vars_load_fields_are_readable() {
    let loaded = mds::load_vars_str_reporting_duplicates(r#"{"x": 1, "x": 2}"#)
        .expect("should load duplicate-key vars");
    let _: &HashMap<String, Value> = &loaded.vars;
    let _: &Vec<String> = &loaded.duplicate_keys;
    let _: usize = loaded.duplicate_keys_omitted;
    assert_eq!(loaded.duplicate_keys, vec!["x".to_string()]);
}

#[test]
fn value_variants_exist() {
    let _ = Value::String("hello".to_string());
    let _ = Value::Number(42.0);
    let _ = Value::Boolean(true);
    let _ = Value::Array(vec![]);
    let _ = Value::Object(HashMap::new());
    let _ = Value::Null;
}

#[test]
fn mds_error_variants_exist() {
    let _ = MdsError::Syntax {
        message: "test".to_string(),
        span: None,
        src: None,
    };
    let _ = MdsError::UndefinedVariable {
        name: "x".to_string(),
        span: None,
        src: None,
    };
    let _ = MdsError::UndefinedFunction {
        name: "f".to_string(),
        span: None,
        src: None,
    };
    let _ = MdsError::ArityMismatch {
        name: "f".to_string(),
        expected_min: 1,
        expected_max: 1,
        got: 2,
        signature_note: String::new(),
        span: None,
        src: None,
    };
    let _ = MdsError::BuiltinError {
        message: "type error".to_string(),
        span: None,
        src: None,
    };
    let _ = MdsError::TypeError {
        got: "string".to_string(),
        span: None,
        src: None,
    };
    let _ = MdsError::CircularImport {
        cycle: "a → b → a".to_string(),
        span: None,
        src: None,
    };
    let _ = MdsError::FileNotFound {
        path: "missing.mds".to_string(),
        span: None,
        src: None,
    };
    let _ = MdsError::ImportError {
        message: "test".to_string(),
        span: None,
        src: None,
    };
    let _ = MdsError::NameCollision {
        name: "x".to_string(),
        span: None,
        src: None,
    };
    let _ = MdsError::NotMdsFile {
        path: "test.md".to_string(),
        span: None,
        src: None,
    };
    let _ = MdsError::Io {
        message: "test".to_string(),
    };
    let _ = MdsError::ResourceLimit {
        message: "test".to_string(),
    };
    let _ = MdsError::YamlError {
        message: "test".to_string(),
    };
    let _ = MdsError::JsonError {
        message: "test".to_string(),
    };
    let _ = MdsError::Recursion {
        name: "f".to_string(),
        span: None,
        src: None,
    };
    let _ = MdsError::ExportError {
        message: "test".to_string(),
        span: None,
        src: None,
    };
    let _ = MdsError::FormatterInvariant {
        message: "test".to_string(),
    };

    #[allow(unreachable_patterns)]
    match (MdsError::Io {
        message: "x".to_string(),
    }) {
        MdsError::Syntax { .. }
        | MdsError::UndefinedVariable { .. }
        | MdsError::UndefinedFunction { .. }
        | MdsError::ArityMismatch { .. }
        | MdsError::TypeError { .. }
        | MdsError::CircularImport { .. }
        | MdsError::FileNotFound { .. }
        | MdsError::ImportError { .. }
        | MdsError::NameCollision { .. }
        | MdsError::NotMdsFile { .. }
        | MdsError::Io { .. }
        | MdsError::ResourceLimit { .. }
        | MdsError::Data { .. }
        | MdsError::NetworkDenied { .. }
        | MdsError::Network { .. }
        | MdsError::InvalidOptions { .. }
        | MdsError::DataTypeError { .. }
        | MdsError::DataFileNotFound { .. }
        | MdsError::YamlError { .. }
        | MdsError::JsonError { .. }
        | MdsError::Recursion { .. }
        | MdsError::ExportError { .. }
        | MdsError::BuiltinError { .. }
        | MdsError::FormatterInvariant { .. }
        | MdsError::Internal => {}
        _ => {}
    }
}

#[test]
fn page_error_variants_have_named_constructors() {
    let import: fn(&str) -> MdsError = MdsError::page_import_form;
    let yaml: fn(&str, &'static str) -> MdsError = MdsError::page_yaml;
    assert_eq!(import("a.md").serialize().code, "mds::import");
    assert_eq!(
        yaml("a.md", "invalid YAML frontmatter").serialize().code,
        "mds::yaml"
    );
}

/// The data error variants are `#[non_exhaustive]`, so an external crate builds each
/// one with its named constructor. A data file miss has the code of a module miss, and
/// its constructor escapes the key for the message.
#[test]
fn data_error_variants_have_named_constructors() {
    let constructor: fn(&str) -> MdsError = MdsError::data_file_not_found;
    let err = constructor("cfg.json");
    assert!(matches!(err, MdsError::DataFileNotFound { .. }), "{err:?}");
    assert_eq!(err.serialize().code, "mds::module_not_found");
    assert_eq!(
        err.to_string(),
        "data file 'cfg.json' is not in the virtual module map"
    );
    let key = "a\x1b\n.json";
    assert!(key.contains(char::from(0x1b)) && key.contains('\n'));
    assert_eq!(
        constructor(key).to_string(),
        "data file 'a\\u001B\\u000A.json' is not in the virtual module map"
    );
    type DataFn = fn(&str, Option<&str>, Option<&str>, &str, Option<String>) -> MdsError;
    let _: DataFn = MdsError::data;
    let _: fn(&[(&str, &str)]) -> MdsError = MdsError::network_denied;
    let _: fn(&str, &str, &str, &str, mds::Refusal) -> MdsError = MdsError::network_refused;
    let network: fn(&str, &str, &str, &str, &str) -> MdsError = MdsError::network;
    let err = network(
        "main.mds",
        "users",
        "https://a.example/",
        "https://a.example",
        "x",
    );
    assert!(matches!(err, MdsError::Network { .. }), "{err:?}");
    let invalid: fn(&str) -> MdsError = MdsError::invalid_options;
    assert!(matches!(invalid("x"), MdsError::InvalidOptions { .. }));
    let type_error: fn(&str, &str, &str, &str) -> MdsError = MdsError::data_type_error;
    let err = type_error("main.mds", "users", "url", "x");
    assert!(matches!(err, MdsError::DataTypeError { .. }), "{err:?}");
}

#[test]
fn internal_error_matches_the_binding_record() {
    let err = MdsError::Internal;
    assert!(matches!(err, MdsError::Internal));
    assert_eq!(
        miette::Diagnostic::code(&err).unwrap().to_string(),
        "mds::internal"
    );
    let record = serde_json::to_vec(&err.serialize()).unwrap();
    assert_eq!(
        record,
        br#"{"code":"mds::internal","message":"internal compiler error","help":null,"span":null}"#
    );
}

#[test]
fn formatter_invariant_has_diagnostic_code() {
    let err = MdsError::FormatterInvariant {
        message: "test detail".to_string(),
    };
    let code = miette::Diagnostic::code(&err)
        .map(|c| c.to_string())
        .unwrap_or_default();
    assert_eq!(code, "mds::formatter_invariant");
    assert!(format!("{err}").contains("test detail"));
}

#[test]
fn value_trait_impls() {
    let s = Value::from("hello");
    let s2 = Value::from("hello".to_string());
    let n = Value::from(2.72_f64);
    let i = Value::from(42_i64);
    let i32_val = Value::from(7_i32);
    let b = Value::from(true);
    let arr = Value::from(vec![Value::Null]);
    let map: HashMap<String, Value> = HashMap::new();
    let obj = Value::from(map);

    assert_eq!(s, s2);
    let _ = format!("{s}");
    let _ = format!("{n:?}");
    let _ = n.clone();
    let _ = i.clone();
    let _ = i32_val.clone();
    let _ = b.clone();
    let _ = arr.clone();
    let _ = obj.clone();
}

#[test]
fn mds_error_trait_impls() {
    let err = MdsError::Io {
        message: "test".to_string(),
    };

    let _ = format!("{err}");
    let _ = format!("{err:?}");
    let _ = err.clone();

    let std_err: &dyn std::error::Error = &err;
    let _ = std_err.to_string();

    let diagnostic: &dyn miette::Diagnostic = &err;
    let _ = diagnostic.code();
}

/// Pin `MdsError::source_name()` — the neutral domain accessor for the embedded
/// `NamedSource` name (ADR-010).
#[test]
fn mds_error_source_name_accessor() {
    use std::sync::Arc;

    // Errors with an embedded source carry its name.
    let with_src = MdsError::Syntax {
        message: "test".to_string(),
        span: None,
        src: Some(Arc::new(miette::NamedSource::new(
            "myfile.mds",
            "content".to_string(),
        ))),
    };
    assert_eq!(with_src.source_name(), Some("myfile.mds"));

    // Errors without an embedded source return None.
    let without_src = MdsError::Io {
        message: "test".to_string(),
    };
    assert_eq!(without_src.source_name(), None);
}

/// Pin `MdsError::is_string_source()` — the compile-time-coupled sentinel predicate
/// (ADR-010).  This predicate keeps the `pub(crate)` sentinel comparison inside
/// `mds-core`; downstream crates (e.g. `mds-cli`) use it instead of hardcoding the
/// literal `"<source>"`, which would have no compile-time link to the definition.
///
/// Positive control: an error whose embedded source name is the internal sentinel
/// `"<source>"` must return `true`.
/// Negative controls: a non-sentinel source name and a source-less error must return
/// `false`.  (PF-013: absence alone proves nothing; positive control is mandatory.)
#[test]
fn mds_error_is_string_source() {
    use std::sync::Arc;

    // Positive control: the internal sentinel value "<source>" — as set by
    // `resolve_source_intrinsic`.
    let sentinel_err = MdsError::Syntax {
        message: "test".to_string(),
        span: None,
        src: Some(Arc::new(miette::NamedSource::new(
            "<source>",
            "content".to_string(),
        ))),
    };
    assert!(
        sentinel_err.is_string_source(),
        "is_string_source() must return true for the internal sentinel"
    );

    // Negative control: a real file path must not match.
    let file_err = MdsError::Syntax {
        message: "test".to_string(),
        span: None,
        src: Some(Arc::new(miette::NamedSource::new(
            "real_file.mds",
            "content".to_string(),
        ))),
    };
    assert!(
        !file_err.is_string_source(),
        "is_string_source() must return false for a real file path"
    );

    // Negative control: an error without an embedded source.
    let no_src_err = MdsError::Io {
        message: "test".to_string(),
    };
    assert!(
        !no_src_err.is_string_source(),
        "is_string_source() must return false when there is no embedded source"
    );
}

#[test]
fn constants_have_expected_values() {
    assert_eq!(MAX_FILE_SIZE, 10 * 1024 * 1024);
    assert_eq!(mds::MAX_MODULE_ALIASES, 65_536);
    assert_eq!(mds::MAX_DATA_FILES, 256);
    assert_eq!(mds::MAX_DATA_BYTES, 32 * 1024 * 1024);
    assert_eq!(mds::MAX_PAGE_FILES, 1_024);
    assert_eq!(mds::MAX_PAGE_BYTES_PER_COMPILE, 32 * 1024 * 1024);
    assert_eq!(mds::MAX_PAGE_WALK_ENTRIES, 10_000);
    assert_eq!(mds::MAX_PAGE_DEPTH, 16);
    assert_eq!(mds::MAX_DATA_REFS_PER_ENTRY, 256);
    assert_eq!(mds::MAX_REQUESTS_PER_COMPILE, 64);
    assert_eq!(mds::MAX_REQUESTS_PER_RUN, 512);
    assert_eq!(mds::MAX_EFFECT_SENDS_PER_SESSION, 64);
    assert_eq!(mds::MAX_EFFECT_RECORD_BYTES, 10 * 1024 * 1024);
    assert_eq!(mds::MAX_RESPONSE_BYTES, MAX_FILE_SIZE);
    assert_eq!(mds::MAX_RESPONSE_HEADER_BYTES, 16 * 1024);
    assert_eq!(mds::REQUEST_TIMEOUT, std::time::Duration::from_secs(10));
    assert_eq!(mds::COMPILE_DEADLINE, std::time::Duration::from_secs(30));
    assert_eq!(mds::MAX_PARALLEL_SENDS, 8);
    assert_eq!(mds::MAX_RESOLVED_ADDRS, 64);
    assert_eq!(mds::MAX_REQUEST_BODY_BYTES, 1024 * 1024);
    const _: () = assert!(MAX_TRAVERSAL_DEPTH > 0);
    const _: () = assert!(MAX_TRAVERSAL_DEPTH <= 1000);
}

/// The bindings count the data files of a virtual map apart from its modules by the
/// exact extension of each key: the extensions a `data:` entry may name (#405).
#[test]
fn data_paths_are_named_by_their_exact_extension() {
    for path in ["a.json", "sub/a.yaml", "a.yml", "./x/a.b.json"] {
        assert!(mds::is_data_path(path), "{path}");
    }
    for path in [
        "a.mds",
        "a.md",
        "a.JSON",
        "a.Yml",
        "a.json.mds",
        "a.jsonl",
        "a.txt",
    ] {
        assert!(!mds::is_data_path(path), "{path}");
    }
    // The extension rule of the `data:` declaration is the same rule: a `.JSON` entry is
    // refused as it is declared.
    let fs = VirtualFs::new(HashMap::from([
        (
            "main.mds".to_owned(),
            "---\ndata:\n  cfg: ./cfg.JSON\n---\n{{cfg}}\n".to_owned(),
        ),
        ("cfg.JSON".to_owned(), "1".to_owned()),
    ]));
    let err =
        mds::compile_virtual_fs(fs, "main.mds", None, mds::CompileOptions::default()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "import error: data path \"./cfg.JSON\": expected the .json, .yaml or .yml extension"
    );
}

#[test]
fn value_methods() {
    let arr = Value::Array(vec![Value::Null]);
    assert!(arr.is_truthy());
    assert!(arr.as_array().is_some());
    assert_eq!(arr.type_name(), "array");

    let null = Value::Null;
    assert!(!null.is_truthy());
    assert!(null.as_array().is_none());
    assert_eq!(null.type_name(), "null");
}

#[test]
fn cli_import_pattern_works() {
    // Compile-time check that compile_str matches the fn(&str) -> Result<CompileResult, MdsError> shape.
    let _: fn(&str) -> Result<CompileResult, MdsError> = |s| mds::compile_str(s);
}

// ── New public types from Phase 2 ─────────────────────────────────────────────

#[test]
fn filesystem_trait_importable() {
    // FileSystem trait is part of the public API.
    fn _accepts_fs(_fs: &dyn FileSystem) {}
    let fs = NativeFs::new();
    _accepts_fs(&fs);
}

#[test]
fn native_entry_pin_and_entry_points_are_public() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<mds::EntryPin>();
    send_sync::<ModuleCache>();
    send_sync::<NativeFs>();
    let dir = tempfile::TempDir::new().unwrap();
    let entry = dir.path().join("main.mds");
    std::fs::write(&entry, "Hello\n").unwrap();
    let key = entry.canonicalize().unwrap();
    let walked = std::fs::symlink_metadata(&entry).unwrap();
    let pin = mds::EntryPin::key(&key).with_walked(&walked);
    let _ = format!("{pin:?}");
    let fs = NativeFs::new().with_entry_pin(pin);
    let result: Result<CompileResult, MdsError> =
        mds::compile_native_fs(fs, &entry, None, mds::CompileOptions::default());
    assert!(result.is_ok());
    let fs = NativeFs::new().with_entry_pin(mds::EntryPin::parent_dir(key.parent().unwrap()));
    let result: Result<Vec<String>, MdsError> = mds::check_native_fs(fs, &entry, None);
    assert!(result.is_ok());
    let result: Result<mds::LintResult, MdsError> =
        mds::lint_native_fs(NativeFs::new(), &entry, None, &mds::LintConfig::default());
    assert!(result.is_ok());
}

#[test]
fn check_options_support_explicit_page_inspection() {
    let opts = mds::CheckOptions::new();
    assert!(!opts.pages);
    let opts = opts.with_pages(true);
    assert!(opts.pages);
    let ((), warnings) =
        mds::check_str_collecting_warnings_opts("Hello\n", None, None, opts).unwrap();
    assert!(warnings.is_empty());
}

#[test]
fn native_fs_new_exists() {
    let _fs = NativeFs::new();
}

#[test]
fn virtual_fs_new_exists() {
    let _fs = VirtualFs::new(HashMap::new());
}

#[test]
fn module_cache_native_constructor() {
    let _cache = ModuleCache::native();
}

#[test]
fn module_cache_virtual_fs_constructor() {
    let _cache = ModuleCache::virtual_fs(HashMap::new());
}

#[test]
fn module_cache_with_fs_constructor() {
    let fs: Box<dyn FileSystem> = Box::new(NativeFs::new());
    let _cache = ModuleCache::with_fs(fs);
}

// ── FileSystem required-method set + resolver entry validation (#155) ─────────

/// A custom backend implementing EXACTLY the required `FileSystem` methods.
///
/// This impl is the pin: a new required method fails to compile here (E0046), and
/// so does removing one of these five (E0407). `resolve_entry` is an identity
/// function that performs NO validation of its own and counts its calls, so the
/// tests below can prove the resolver validates entry paths before a custom
/// backend is ever reached.
struct IdentityFs {
    inner: VirtualFs,
    resolve_entry_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl IdentityFs {
    fn new(
        modules: HashMap<String, String>,
    ) -> (Self, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fs = Self {
            inner: VirtualFs::new(modules),
            resolve_entry_calls: std::sync::Arc::clone(&calls),
        };
        (fs, calls)
    }
}

impl FileSystem for IdentityFs {
    fn resolve_entry(&self, path: &str) -> Result<String, MdsError> {
        self.resolve_entry_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(path.to_string())
    }
    fn normalize_in_dir(&self, dir: &str, relative: &str) -> Result<String, MdsError> {
        self.inner.normalize_in_dir(dir, relative)
    }
    fn parent_dir(&self, key: &str) -> String {
        self.inner.parent_dir(key)
    }
    fn read(&self, key: &str) -> Result<String, MdsError> {
        self.inner.read(key)
    }
    fn is_markdown(&self, key: &str) -> bool {
        self.inner.is_markdown(key)
    }
}

struct ListingFs;

impl FileSystem for ListingFs {
    fn resolve_entry(&self, path: &str) -> Result<String, MdsError> {
        Ok(path.into())
    }
    fn normalize_in_dir(&self, _dir: &str, relative: &str) -> Result<String, MdsError> {
        Ok(relative.into())
    }
    fn parent_dir(&self, _key: &str) -> String {
        String::new()
    }
    fn read(&self, _key: &str) -> Result<String, MdsError> {
        Ok("ordinary read succeeds".into())
    }
    fn is_markdown(&self, _key: &str) -> bool {
        true
    }
    fn list_dir(&self, _dir: &str, max_entries: usize) -> Result<Vec<mds::DirEntry>, MdsError> {
        if max_entries == 0 {
            return Err(MdsError::ResourceLimit {
                message: "no entries left".into(),
            });
        }
        Ok(vec![mds::DirEntry::new("item.md", mds::DirEntryKind::File)])
    }
}

#[test]
fn external_backend_can_list_but_cannot_read_without_a_listed_read_override() {
    let fs: &dyn FileSystem = &ListingFs;
    let entries = fs.list_dir("pages", 1).unwrap();
    assert_eq!(
        entries,
        vec![mds::DirEntry::new("item.md", mds::DirEntryKind::File)]
    );
    assert!(fs.read("pages/item.md").is_ok());
    let read = fs.read_listed("pages", "item.md").unwrap_err();
    let verify = fs.verify_listed("pages", "item.md").unwrap_err();
    let (default, _) = IdentityFs::new(HashMap::new());
    let list = default.list_dir("pages", 1).unwrap_err();
    let dir = default.normalize_list_dir("", "./pages").unwrap_err();
    let root = default.normalize_bundle_root("", "./pages").unwrap_err();
    for error in [list, read, verify, dir, root] {
        assert_eq!(diagnostic_code(&error).as_deref(), Some("mds::io"));
        assert!(error
            .to_string()
            .contains("this file system does not list directories"));
    }
}

#[test]
fn virtual_listed_lookup_uses_real_keys_and_ignores_aliases() {
    let fs = VirtualFs::new(HashMap::from([("pages/item.md".into(), "body".into())]))
        .with_aliases(HashMap::from([(
            "pages/alias.md".into(),
            "pages/item.md".into(),
        )]))
        .unwrap();
    assert_eq!(
        fs.list_dir("pages", 1).unwrap(),
        vec![mds::DirEntry::new("item.md", mds::DirEntryKind::File)]
    );
    assert_eq!(
        fs.verify_listed("pages", "item.md").unwrap(),
        "pages/item.md"
    );
    assert_eq!(
        fs.read_listed("pages", "item.md").unwrap(),
        ("pages/item.md".into(), "body".into())
    );
    let error = fs.read_listed("pages", "alias.md").unwrap_err();
    assert_eq!(diagnostic_code(&error).as_deref(), Some("mds::io"));
}

fn diagnostic_code(err: &MdsError) -> Option<String> {
    miette::Diagnostic::code(err).map(|c| c.to_string())
}

#[test]
fn filesystem_trait_required_methods_pin() {
    let modules = HashMap::from([("main.mds".to_string(), "Hello!\n".to_string())]);
    let (fs, calls) = IdentityFs::new(modules);
    let fs: Box<dyn FileSystem> = Box::new(fs);
    let mut cache = ModuleCache::with_fs(fs);
    let output = cache
        .resolve_path_intrinsic("main.mds", &HashMap::new(), &mut vec![])
        .expect("a backend with only the required methods must resolve an entry");
    assert!(
        matches!(&output, CompiledOutput::Markdown(s) if s == "Hello!\n"),
        "unexpected output: {output:?}"
    );
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the entry must be resolved through FileSystem::resolve_entry"
    );
}

/// AC-155-5: entry validation runs in the resolver, so a custom backend whose
/// `resolve_entry` validates nothing still never sees an empty or NUL entry path.
#[test]
fn custom_backend_entry_validation_runs_before_backend() {
    for bad in ["", "a\0b.mds"] {
        let (fs, calls) = IdentityFs::new(HashMap::new());
        let mut cache = ModuleCache::with_fs(Box::new(fs));
        let err = cache
            .resolve_path(bad, &HashMap::new(), &mut vec![])
            .unwrap_err();
        assert_eq!(
            diagnostic_code(&err).as_deref(),
            Some("mds::io"),
            "entry {bad:?}: expected mds::io, got {err:?}"
        );
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "entry {bad:?}: the backend must not be called"
        );
    }

    // Control: a valid entry path does reach the backend.
    let modules = HashMap::from([("main.mds".to_string(), "Hi\n".to_string())]);
    let (fs, calls) = IdentityFs::new(modules);
    let mut cache = ModuleCache::with_fs(Box::new(fs));
    cache
        .resolve_path("main.mds", &HashMap::new(), &mut vec![])
        .expect("control: a valid entry resolves");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// AC-155-1: `canonicalize`, `set_root` and `normalize` are not `FileSystem`
/// methods — not even DEFAULTED ones, which `IdentityFs` cannot pin (it only stops
/// compiling when the REQUIRED set changes).
///
/// Method lookup on a `dyn FileSystem` prefers the trait's own methods over any
/// other trait's, so each probe answers `"probe"` only while `FileSystem` has no
/// method of that name; if one came back, its call below would stop compiling or
/// stop answering `"probe"`.
trait TraitMethodProbe {
    fn canonicalize(&self, _path: &str) -> &'static str {
        "probe"
    }
    fn set_root(&self, _base: &str) -> &'static str {
        "probe"
    }
    fn normalize(&self, _base: &str, _relative: &str) -> &'static str {
        "probe"
    }
    // Never called while the trait has `anchor_base_dir` — its method shadows
    // this one. If the trait lost it, this probe would be called and the
    // `expect` would go unfulfilled: a warning, fatal under `-D warnings`.
    #[expect(
        dead_code,
        reason = "shadowed by FileSystem::anchor_base_dir (positive control)"
    )]
    fn anchor_base_dir(&self, _dir: &str) -> &'static str {
        "probe"
    }
}
impl<T: FileSystem + ?Sized> TraitMethodProbe for T {}

#[test]
fn filesystem_trait_removed_methods_pin() {
    let fs: &dyn FileSystem = &VirtualFs::new(HashMap::new());
    assert_eq!(fs.canonicalize("x"), "probe");
    assert_eq!(fs.set_root("x"), "probe");
    assert_eq!(fs.normalize("", "x"), "probe");
    // Positive control: a method the trait DOES have shadows its probe — this
    // binding only compiles because the trait's `anchor_base_dir` was chosen.
    let anchored: Result<String, MdsError> = fs.anchor_base_dir("x");
    assert_eq!(anchored.unwrap(), "x");
}

/// A custom backend that does not override `anchor_base_dir` gets the identity:
/// the base directory of a string compile is used unchanged as a key-space
/// directory, and imports resolve from it.
#[test]
fn anchor_base_dir_default_is_identity_for_custom_backends() {
    let modules = HashMap::from([(
        "virtual/dir/lib.mds".to_string(),
        "@define hi():\nHi from lib\n@end\n".to_string(),
    )]);
    let (fs, _calls) = IdentityFs::new(modules);
    // Fully qualified: `TraitMethodProbe` above also names `anchor_base_dir`.
    assert_eq!(
        FileSystem::anchor_base_dir(&fs, "virtual/dir").unwrap(),
        "virtual/dir"
    );

    let mut cache = ModuleCache::with_fs(Box::new(fs));
    let output = cache
        .resolve_source_intrinsic(
            "@import \"./lib.mds\" as lib\n{{lib.hi()}}\n",
            "virtual/dir",
            &HashMap::new(),
            &mut vec![],
        )
        .expect("imports resolve from the unchanged base directory");
    assert!(
        matches!(&output, CompiledOutput::Markdown(s) if s.contains("Hi from lib")),
        "unexpected output: {output:?}"
    );
}

/// A NUL byte in an entry path is caller input, not an `@import` string: it
/// reports `mds::io` through the public compile API and on the virtual backend.
#[test]
fn nul_in_entry_path_is_io_error() {
    let err = mds::compile("./\0evil.mds", None).unwrap_err();
    assert_eq!(
        diagnostic_code(&err).as_deref(),
        Some("mds::io"),
        "compile: got {err:?}"
    );

    let mut cache = ModuleCache::virtual_fs(HashMap::new());
    let err = cache
        .resolve_path("a\0b.mds", &HashMap::new(), &mut vec![])
        .unwrap_err();
    assert_eq!(
        diagnostic_code(&err).as_deref(),
        Some("mds::io"),
        "virtual: got {err:?}"
    );

    // Control: a NUL byte in an @import string stays mds::import.
    let modules = HashMap::from([(
        "main.mds".to_string(),
        "@import \"./a\0b.mds\"\n".to_string(),
    )]);
    let err = mds::compile_virtual(modules, "main.mds", None).unwrap_err();
    assert_eq!(
        diagnostic_code(&err).as_deref(),
        Some("mds::import"),
        "import control: got {err:?}"
    );
}

/// AC-155-3: every virtual entry API validates the entry key before resolving it.
/// The module map DOES contain the bad key, so an unvalidated path would read and
/// compile it; the refusal can only come from entry validation.
#[test]
fn virtual_entry_apis_validate_the_entry_key() {
    type EntryApi = fn(HashMap<String, String>, &str) -> Result<(), MdsError>;
    let apis: [(&str, EntryApi); 6] = [
        ("ModuleCache::resolve_virtual_intrinsic", |m, e| {
            ModuleCache::virtual_fs(m)
                .resolve_virtual_intrinsic(e, &HashMap::new(), &mut vec![])
                .map(drop)
        }),
        ("ModuleCache::resolve_virtual_intrinsic_opts", |m, e| {
            ModuleCache::virtual_fs(m)
                .resolve_virtual_intrinsic_opts(
                    e,
                    &HashMap::new(),
                    &mds::CompileOptions::default(),
                    &mut vec![],
                )
                .map(drop)
        }),
        ("ModuleCache::resolve_key", |m, e| {
            ModuleCache::virtual_fs(m)
                .resolve_key(e, &HashMap::new(), &mut vec![])
                .map(drop)
        }),
        ("compile_virtual", |m, e| {
            mds::compile_virtual(m, e, None).map(drop)
        }),
        ("check_virtual", |m, e| mds::check_virtual(m, e, None)),
        ("lint_virtual", |m, e| {
            mds::lint_virtual(m, e, None, &LintConfig::default()).map(drop)
        }),
    ];
    for (name, api) in apis {
        for bad in ["", "a\0b.mds"] {
            let modules = HashMap::from([(bad.to_string(), "Hello!\n".to_string())]);
            let err = api(modules, bad).unwrap_err();
            assert_eq!(
                diagnostic_code(&err).as_deref(),
                Some("mds::io"),
                "{name} with entry {bad:?}: expected mds::io, got {err:?}"
            );
        }
        // Control: a valid key in the same position resolves.
        let modules = HashMap::from([("main.mds".to_string(), "Hello!\n".to_string())]);
        api(modules, "main.mds").unwrap_or_else(|e| panic!("{name} control: {e:?}"));
    }
}

#[test]
fn module_cache_new_still_works() {
    let _cache = ModuleCache::new();
}

// ── CompileResult / CompiledOutput / dependency graph API ─────────────────────

/// A project whose `main.mds` imports `lib.mds`; returns the guard, the entry
/// path and the canonical path of `lib.mds`.
fn project_with_one_import() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join(".mdsroot"), "").unwrap();
    std::fs::write(
        dir.path().join("main.mds"),
        "@import \"./lib.mds\" as lib\n{{lib.hi()}}\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("lib.mds"), "@define hi():\nHi\n@end\n").unwrap();
    let lib = std::fs::canonicalize(dir.path().join("lib.mds")).unwrap();
    let main = dir.path().join("main.mds");
    (dir, main, lib)
}

/// The `dependencies` of every native compile entry point that reports them.
fn native_dependency_lists(main: &Path) -> Vec<(&'static str, Vec<String>)> {
    let source = std::fs::read_to_string(main).unwrap();
    let base = main.parent();
    vec![
        (
            "compile_with_deps",
            mds::compile_with_deps(main, None).unwrap().dependencies,
        ),
        (
            "compile_with_deps_opts",
            mds::compile_with_deps_opts(main, None, mds::CompileOptions::default())
                .unwrap()
                .dependencies,
        ),
        (
            "compile_str_with_deps",
            mds::compile_str_with_deps(&source, base, None)
                .unwrap()
                .dependencies,
        ),
        (
            "compile_str_with_deps_opts",
            mds::compile_str_with_deps_opts(&source, base, None, mds::CompileOptions::default())
                .unwrap()
                .dependencies,
        ),
    ]
}

/// #409: on Windows, canonicalization yields verbatim `\\?\C:\…` module keys;
/// a native compile reports each dependency in its conventional form instead,
/// still naming the same file.
#[cfg(windows)]
#[test]
fn windows_dependencies_carry_no_verbatim_prefix() {
    let (_guard, main, lib) = project_with_one_import();
    // Positive control (PF-013): the canonical key IS verbatim here, so the
    // absence assertion below can fail.
    assert!(lib.to_str().unwrap().starts_with(r"\\?\"), "{lib:?}");
    for (api, deps) in native_dependency_lists(&main) {
        let [dep] = deps.as_slice() else {
            panic!("{api}: expected one dependency, got {deps:?}");
        };
        assert!(
            !dep.starts_with(r"\\?\"),
            "{api}: a dependency must not carry the verbatim prefix: {dep}"
        );
        assert!(Path::new(dep).is_absolute(), "{api}: {dep}");
        assert_eq!(
            std::fs::canonicalize(dep).unwrap(),
            lib,
            "{api}: the dependency must name the imported file"
        );
    }
}

/// #409 control: off Windows a canonical path has no verbatim form, and each
/// dependency is exactly the canonical path of the imported file.
#[cfg(not(windows))]
#[test]
fn dependencies_are_the_canonical_paths_off_windows() {
    let (_guard, main, lib) = project_with_one_import();
    for (api, deps) in native_dependency_lists(&main) {
        assert_eq!(deps, [lib.to_str().unwrap()], "{api}");
    }
}

/// A native compile lists its data files after its modules, as absolute paths of the
/// files that it read, on every native entry point.
#[test]
fn native_dependencies_list_data_files_after_modules() {
    let (guard, main, lib) = project_with_one_import();
    std::fs::write(
        &main,
        "---\ndata:\n  item: ./data/item.json\n---\n@import \"./lib.mds\" as lib\n{{lib.hi()}} {{item}}\n",
    )
    .unwrap();
    std::fs::create_dir(guard.path().join("data")).unwrap();
    std::fs::write(guard.path().join("data/item.json"), "7").unwrap();
    let item = std::fs::canonicalize(guard.path().join("data/item.json")).unwrap();
    for (api, deps) in native_dependency_lists(&main) {
        for dep in &deps {
            assert!(Path::new(dep).is_absolute(), "{api}: {dep}");
            assert!(!dep.starts_with(r"\\?\"), "{api}: {dep}");
        }
        let named: Vec<_> = deps
            .iter()
            .map(|dep| std::fs::canonicalize(dep).unwrap())
            .collect();
        assert_eq!(named, [lib.clone(), item.clone()], "{api}");
    }
}

/// `scan_imports` lists modules only. `scan_import_records` lists each local data
/// file of the frontmatter `data:` mapping as a separate `data` record after the
/// module records, with no span and no frontmatter index. A data path that an
/// import also names keeps both records.
#[test]
fn scan_import_records_list_local_data_files_as_a_separate_kind() {
    let source = concat!(
        "---\n",
        "imports:\n  - path: ./lib.mds\n    as: lib\n",
        "data:\n",
        "  item: ./item.json\n",
        "  again: ./item.json\n",
        "  remote: https://example.com/data.json\n",
        "  other: ../shared/other.yml\n",
        "  odd: ./lib.mds\n",
        "  pages: {pages: ../kb/./rules, root: ../kb}\n",
        "  again_pages: {pages: ../kb/./rules}\n",
        "---\n",
        "@extends \"./base.mds\"\n",
        "@import \"./part.mds\" as part\n",
    );
    let rows = |resolve_as| -> Vec<(String, &'static str)> {
        mds::scan_import_records(source, resolve_as)
            .expect("the source scans")
            .into_iter()
            .map(|record| {
                if matches!(record.kind.name(), "data" | "pages") {
                    assert_eq!(record.frontmatter_index, None, "{record:?}");
                    assert_eq!(record.span, None, "{record:?}");
                }
                (record.path, record.kind.name())
            })
            .collect()
    };
    let data = [
        ("./item.json".to_owned(), "data"),
        ("../shared/other.yml".to_owned(), "data"),
        ("./lib.mds".to_owned(), "data"),
        ("../kb/./rules".to_owned(), "pages"),
    ];
    let modules = [
        ("./lib.mds".to_owned(), "frontmatter"),
        ("./part.mds".to_owned(), "import"),
    ];
    let base = ("./base.mds".to_owned(), "extends");
    let standalone: Vec<_> = [base.clone()]
        .into_iter()
        .chain(modules.clone())
        .chain(data.clone())
        .collect();
    assert_eq!(rows(mds::ResolveAs::Standalone), standalone);
    let as_base: Vec<_> = modules.into_iter().chain([base]).chain(data).collect();
    assert_eq!(rows(mds::ResolveAs::Base), as_base);
    assert_eq!(
        mds::scan_imports(source).expect("the source scans"),
        ["./base.mds", "./lib.mds", "./part.mds"]
    );
}

#[test]
fn compile_result_type_importable() {
    // CompileResult is produced by the compile API (it is #[non_exhaustive] — not externally
    // constructible). Its public fields are readable and it implements Debug + Clone + PartialEq.
    let co = mds::compile_str("Hello!\n").expect("should compile");
    let _ = &co.output;
    let _ = &co.warnings;
    let _ = &co.dependencies;
    let _ = &co.source_map;
    let cloned = co.clone();
    assert_eq!(co, cloned);
    let _ = format!("{co:?}");
}

#[test]
fn compiled_output_type_importable() {
    // CompiledOutput is produced by the compile API.  Both CompiledOutput and Message are
    // #[non_exhaustive]; callers obtain them from compile results, not from struct/enum literals.
    // The type implements Debug + Clone + PartialEq and Message fields are publicly readable.
    let md = mds::compile_str("hi\n").expect("compile").output;
    let msgs = mds::compile_str("@message user:\nhi\n@end\n")
        .expect("compile")
        .output;
    assert_eq!(md.clone(), md);
    assert_ne!(md, msgs);
    let _ = format!("{md:?} {msgs:?}");
    // Message fields are readable via if-let (match on #[non_exhaustive] enum needs `_` arm).
    if let CompiledOutput::Messages(v) = &msgs {
        let _ = &v[0].role;
        let _ = &v[0].content;
    }
}

#[test]
fn compile_result_to_json() {
    // CompileResult must serialize to JSON with "output", "warnings", "dependencies" keys,
    // and the output is the adjacently-tagged CompiledOutput shape.
    // Obtain a real CompileResult with a dependency via the compile API.
    let modules = HashMap::from([
        (
            "dep.mds".to_string(),
            "@define greet(x):\nHello {{x}}!\n@end\n".to_string(),
        ),
        (
            "main.mds".to_string(),
            "@import \"./dep.mds\"\n{{greet(\"World\")}}\n".to_string(),
        ),
    ]);
    let co = mds::compile_virtual_with_deps(modules, "main.mds", None).expect("should compile");
    let json = serde_json::to_string(&co).expect("should serialize");
    assert!(json.contains("\"output\""), "missing output key: {json}");
    assert!(
        json.contains("\"warnings\""),
        "missing warnings key: {json}"
    );
    assert!(
        json.contains("\"dependencies\""),
        "missing dependencies key: {json}"
    );
    assert!(json.contains("\"dep.mds\""), "missing dep value: {json}");
    assert!(
        json.contains("\"kind\""),
        "missing CompiledOutput kind: {json}"
    );
    assert!(
        json.contains("\"markdown\""),
        "missing markdown kind: {json}"
    );
}

#[test]
fn canonical_json_includes_pages_only_when_read() {
    let no_page = mds::compile_str("@message user:\nHello!\n@end\n")
        .unwrap()
        .to_canonical_json();
    assert!(no_page.get("pages").is_none());

    let modules = HashMap::from([
        (
            "main.mds".into(),
            "@import \"./note.md\" as note\n@message user:\n{{note.body}}\n@end\n".into(),
        ),
        (
            "note.md".into(),
            "---\ntype: \"Rule\\nname\"\nstatus: \"draft\\nname\"\n---\nHello!\n".into(),
        ),
    ]);
    let with_page = mds::compile_virtual(modules, "main.mds", None)
        .unwrap()
        .to_canonical_json();
    assert_eq!(with_page["kind"], "messages");
    assert_eq!(
        with_page["pages"],
        serde_json::json!([
            {"path": "note.md", "id": "note", "type": r"Rule\u000Aname", "status": r"draft\u000Aname"},
        ])
    );
}

#[test]
fn canonical_page_paths_stay_verbatim_but_labels_are_wire_escaped() {
    // Construct the wire fixture directly: built-in backends refuse this path at input.
    let mut result = mds::compile_str("Hello!").unwrap();
    let path = "a\nb.md";
    let read_key = "internal/a\nb.md";
    let record = mds::PageRecord::new(
        path.into(),
        "a\nb".into(),
        "Ru\nle".into(),
        "re\nview".into(),
        read_key.into(),
    );
    assert_eq!(record.read_key(), read_key);
    result.dependencies.push(path.into());
    result.pages.push(record);
    result.watch_paths.push("index.md".into());
    let serialized = serde_json::to_value(&result).unwrap();
    assert!(serialized.get("watch_paths").is_none());
    assert_eq!(
        serialized["pages"],
        serde_json::json!([{"path": path, "id": "a\nb", "type": "Ru\nle", "status": "re\nview"}])
    );
    let wire = result.to_canonical_json();
    assert_eq!(wire["pages"][0]["path"], wire["dependencies"][0]);
    assert_eq!(
        wire["pages"],
        serde_json::json!([
            {"path": path, "id": r"a\u000Ab", "type": r"Ru\u000Ale", "status": r"re\u000Aview"},
        ])
    );
    assert!(wire.get("watch_paths").is_none());
    assert!(wire.get("watchPaths").is_none());
}

#[test]
fn compile_with_deps_exists() {
    // compile_with_deps is callable (will error on nonexistent file, which is fine).
    let _ = mds::compile_with_deps(Path::new("nonexistent.mds"), None);
}

#[test]
fn compile_str_with_deps_exists() {
    // compile_str_with_deps compiles successfully.
    let result = mds::compile_str_with_deps("---\nname: World\n---\nHello {{name}}!\n", None, None)
        .expect("should compile");
    assert_eq!(result.dependencies, Vec::<String>::new());
    assert_eq!(
        result.into_markdown().unwrap(),
        "---\nname: World\n---\nHello World!\n"
    );
}

#[test]
fn compile_virtual_with_deps_exists() {
    // compile_virtual_with_deps compiles successfully.
    let mut modules = HashMap::new();
    modules.insert(
        "main.mds".to_string(),
        "---\nname: World\n---\nHello {{name}}!\n".to_string(),
    );
    let result = mds::compile_virtual_with_deps(modules, "main.mds", None).expect("should compile");
    assert_eq!(result.dependencies, Vec::<String>::new());
    assert_eq!(
        result.into_markdown().unwrap(),
        "---\nname: World\n---\nHello World!\n"
    );
}

#[test]
fn module_cache_dependencies_exists() {
    // ModuleCache::dependencies() is callable.
    let mut modules = HashMap::new();
    modules.insert("main.mds".to_string(), "Hello!\n".to_string());
    let mut cache = ModuleCache::virtual_fs(modules);
    let mut warnings = vec![];
    let _ = cache
        .resolve_key("main.mds", &HashMap::new(), &mut warnings)
        .expect("should resolve");
    let deps = cache.dependencies();
    assert!(deps.contains(&"main.mds".to_string()));
}

#[test]
fn compile_with_deps_output_matches_compile() {
    // Same input → same Markdown output as compile_virtual.
    let modules = HashMap::from([(
        "main.mds".to_string(),
        "---\nname: World\n---\nHello {{name}}!\n".to_string(),
    )]);
    let baseline = mds::compile_virtual(modules.clone(), "main.mds", None)
        .expect("baseline")
        .into_markdown()
        .unwrap();
    let result = mds::compile_virtual_with_deps(modules, "main.mds", None)
        .expect("with deps")
        .into_markdown()
        .unwrap();
    assert_eq!(result, baseline);
}

// ── Public entry points return CompileResult ──────────────────────────────────

#[test]
fn compile_virtual_returns_compile_result() {
    // compile_virtual returns Result<CompileResult, MdsError>.
    let mut modules = HashMap::new();
    modules.insert("main.mds".to_string(), "Hello!\n".to_string());
    let result: Result<CompileResult, MdsError> = mds::compile_virtual(modules, "main.mds", None);
    assert!(result.is_ok());
}

#[test]
fn compile_str_returns_compile_result() {
    // compile_str returns Result<CompileResult, MdsError>.
    let result: Result<CompileResult, MdsError> = mds::compile_str("Hello!\n");
    assert!(result.is_ok());
}

#[test]
fn compile_virtual_exists() {
    // compile_virtual is callable with a trivial module.
    let mut modules = HashMap::new();
    modules.insert("main.mds".to_string(), "Hello!\n".to_string());
    let result = mds::compile_virtual(modules, "main.mds", None);
    assert!(result.is_ok(), "compile_virtual should succeed: {result:?}");
    assert_eq!(result.unwrap().into_markdown().unwrap(), "Hello!\n");
}

#[test]
fn compile_virtual_collecting_warnings_direct() {
    // Direct call to compile_virtual_collecting_warnings: assert on both the
    // output and the warnings vector.
    let mut modules = HashMap::new();
    modules.insert(
        "main.mds".to_string(),
        "---\nname: World\n---\nHello {{name}}!\n".to_string(),
    );
    let result = mds::compile_virtual_collecting_warnings(modules, "main.mds", None);
    assert!(
        result.is_ok(),
        "compile_virtual_collecting_warnings should succeed: {result:?}"
    );
    let result = result.unwrap();
    assert!(
        result.warnings.is_empty(),
        "expected no warnings, got: {:?}",
        result.warnings
    );
    assert!(
        result.into_markdown().unwrap().contains("Hello World!"),
        "expected rendered output"
    );
}

#[test]
fn check_virtual_exists() {
    // check_virtual is callable with a trivial module.
    let mut modules = HashMap::new();
    modules.insert("main.mds".to_string(), "Hello!\n".to_string());
    let result = mds::check_virtual(modules, "main.mds", None);
    assert!(result.is_ok(), "check_virtual should succeed: {result:?}");
}

#[test]
fn check_virtual_collecting_warnings_direct() {
    // Direct call to check_virtual_collecting_warnings: assert on both the
    // unit result and the warnings vector.
    let mut modules = HashMap::new();
    modules.insert(
        "main.mds".to_string(),
        "---\nname: World\n---\nHello {{name}}!\n".to_string(),
    );
    let result = mds::check_virtual_collecting_warnings(modules, "main.mds", None);
    assert!(
        result.is_ok(),
        "check_virtual_collecting_warnings should succeed: {result:?}"
    );
    let ((), warnings) = result.unwrap();
    assert!(
        warnings.is_empty(),
        "expected no warnings, got: {warnings:?}"
    );
}

#[test]
fn check_virtual_rejects_invalid_module() {
    // check_virtual returns an error for an invalid template.
    let mut modules = HashMap::new();
    modules.insert(
        "main.mds".to_string(),
        "Hello {{undefined_var}}!\n".to_string(),
    );
    let result = mds::check_virtual(modules, "main.mds", None);
    assert!(
        result.is_err(),
        "check_virtual should fail for undefined variable"
    );
}

/// Integration test for `compile_with_deps` using NativeFs with real on-disk files.
///
/// Creates two .mds files in a tempdir: an entry that imports a library.
/// Verifies that:
/// - Compilation succeeds and output is correct
/// - The imported library appears in dependencies
/// - The entry file itself is excluded from dependencies
#[test]
fn compile_with_deps_native_fs_integration() {
    use std::io::Write;

    let dir = tempfile::TempDir::new().unwrap();

    let lib_path = dir.path().join("lib.mds");
    let mut f = std::fs::File::create(&lib_path).unwrap();
    f.write_all(b"@define greet(x):\nHello {{x}}!\n@end\n")
        .unwrap();

    let entry_path = dir.path().join("main.mds");
    let mut f = std::fs::File::create(&entry_path).unwrap();
    f.write_all(b"@import \"./lib.mds\"\n{{greet(\"World\")}}\n")
        .unwrap();

    let result = mds::compile_with_deps(&entry_path, None)
        .expect("compile_with_deps should succeed with real files");

    // The imported lib must appear in deps.
    assert_eq!(
        result.dependencies.len(),
        1,
        "expected 1 dep, got: {:?}",
        result.dependencies
    );
    let dep = result.dependencies[0].clone();
    assert!(
        dep.ends_with("lib.mds"),
        "expected dep ending in lib.mds, got: {dep}"
    );
    // The entry file must NOT appear in deps (entry-key exclusion by value filter).
    assert!(
        !result.dependencies.iter().any(|d| d.ends_with("main.mds")),
        "entry file must be excluded from deps, got: {:?}",
        result.dependencies
    );
    let md = result.into_markdown().unwrap();
    assert!(
        md.contains("Hello World!"),
        "expected rendered output, got: {md}"
    );
}

/// Test that compiler-emitted warnings surface in `CompileResult::warnings`.
///
/// The evaluator emits a warning when `@include` is used against a module that
/// has no body text (only macro definitions). This test verifies that the warning
/// makes it into `result.warnings` rather than being silently dropped or sent to
/// stderr.
#[test]
fn compile_result_warnings_emitted_for_empty_include() {
    // A definition-only module: has @define but no top-level body text.
    // @include of this module will produce no output, triggering the warning.
    let mut modules = std::collections::HashMap::new();
    modules.insert(
        "defs.mds".to_string(),
        "@define greet(x):\nHello {{x}}!\n@end\n".to_string(),
    );
    modules.insert(
        "main.mds".to_string(),
        "@import \"./defs.mds\" as defs\n@include defs\n{{defs.greet(\"World\")}}\n".to_string(),
    );
    let result = mds::compile_virtual_with_deps(modules, "main.mds", None).expect("should compile");

    assert!(
        !result.warnings.is_empty(),
        "expected at least one warning for @include of empty module, got none"
    );
    let has_include_warning = result
        .warnings
        .iter()
        .any(|w| w.contains("@include") && w.contains("empty output"));
    assert!(
        has_include_warning,
        "expected warning about empty @include, got: {:?}",
        result.warnings
    );
    assert!(
        result.into_markdown().unwrap().contains("Hello World!"),
        "expected rendered output"
    );
}

// ── R2: @include warning precision ───────────────────────────────────────────

/// R2-A: @include of a module with no body text produces WARN-A ("no body text").
#[test]
fn r2_a_include_no_body_text_warns_no_body() {
    let mut modules = std::collections::HashMap::new();
    // Module has a @define but NO top-level body text → prompt_body = None.
    modules.insert(
        "fns.mds".to_string(),
        "@define greet(x):\nHello {{x}}!\n@end\n".to_string(),
    );
    modules.insert(
        "main.mds".to_string(),
        "@import \"./fns.mds\" as fns\n@include fns\n".to_string(),
    );
    let result = mds::compile_virtual_collecting_warnings(modules, "main.mds", None)
        .expect("should compile");
    let warn = result.warnings.iter().find(|w| w.contains("empty output"));
    assert!(
        warn.is_some(),
        "R2-A: expected 'empty output' warning; got: {:?}",
        result.warnings
    );
    let w = warn.unwrap();
    assert!(
        w.contains("no body text"),
        "R2-A: WARN-A must say 'no body text'; got: {w}"
    );
    // Must NOT say "does not export" — that is WARN-B.
    assert!(
        !w.contains("does not export"),
        "R2-A: WARN-A must NOT mention 'does not export'; got: {w}"
    );
}

/// R2-B: @include of a module that HAS body text but whose @export list excludes
/// "prompt" produces WARN-B mentioning the exports list.  The "no body text"
/// message must be absent.
#[test]
fn r2_b_include_body_hidden_by_export_warns_export_list() {
    let mut modules = std::collections::HashMap::new();
    // Module has body text AND an explicit @export that does NOT include "prompt".
    modules.insert(
        "lib.mds".to_string(),
        "This is body text.\n@define greet(x):\nHi {{x}}!\n@end\n@export greet\n".to_string(),
    );
    modules.insert(
        "main.mds".to_string(),
        "@import \"./lib.mds\" as lib\n@include lib\n".to_string(),
    );
    let result = mds::compile_virtual_collecting_warnings(modules, "main.mds", None)
        .expect("should compile");
    let warn = result.warnings.iter().find(|w| w.contains("empty output"));
    assert!(
        warn.is_some(),
        "R2-B: expected 'empty output' warning; got: {:?}",
        result.warnings
    );
    let w = warn.unwrap();
    // WARN-B must mention the exports list / prompt export.
    assert!(
        w.contains("does not export") || w.contains("@export list"),
        "R2-B: WARN-B must mention exports; got: {w}"
    );
    // WARN-B must NOT say "no body text" — the module has body text.
    assert!(
        !w.contains("no body text"),
        "R2-B: WARN-B must NOT say 'no body text'; got: {w}"
    );
}

/// R2-C: @include of a module that renders normally (exports prompt) produces no warning.
#[test]
fn r2_c_include_exports_prompt_no_warning() {
    let mut modules = std::collections::HashMap::new();
    // Module has body text and does NOT have an explicit @export list → prompt is exported.
    modules.insert("lib.mds".to_string(), "Prompt body here.\n".to_string());
    modules.insert(
        "main.mds".to_string(),
        "@import \"./lib.mds\" as lib\n@include lib\n".to_string(),
    );
    let result = mds::compile_virtual_collecting_warnings(modules, "main.mds", None)
        .expect("should compile");
    let include_warns: Vec<_> = result
        .warnings
        .iter()
        .filter(|w| w.contains("empty output"))
        .collect();
    assert!(
        include_warns.is_empty(),
        "R2-C: @include of a module with exported prompt must not warn; got: {include_warns:?}"
    );
}

/// Verify that `compile_str_with` resolves `@import` paths relative to the
/// supplied `base_dir`. The reported `dependencies` must list the real imported
/// path (ending with "lib.mds") with no spurious entries. Regression test for
/// directory-anchored import resolution (PF-003 / #133, #146).
#[test]
fn compile_str_with_import_resolves_relative_to_base_dir() {
    use std::io::Write;

    let dir = tempfile::TempDir::new().unwrap();
    let lib_path = dir.path().join("lib.mds");
    let mut f = std::fs::File::create(&lib_path).unwrap();
    f.write_all(b"@define greet(x):\nHello {{x}}!\n@end\n")
        .unwrap();

    let source = "@import \"./lib.mds\"\n{{greet(\"World\")}}\n";
    let result = mds::compile_str_with(source, Some(dir.path()), None);
    assert!(
        result.is_ok(),
        "compile_str_with should succeed: {result:?}"
    );
    let compiled = result.unwrap();

    // dependencies() must list exactly one entry: the real imported lib.mds path.
    assert_eq!(
        compiled.dependencies.len(),
        1,
        "expected exactly one dependency, got: {:?}",
        compiled.dependencies
    );
    assert!(
        compiled.dependencies[0].ends_with("lib.mds"),
        "expected dependency to resolve to the real lib.mds path, got: {:?}",
        compiled.dependencies
    );
    // Self-documenting: the '<source>' sentinel must never leak into the dependency list
    // now that directory-anchored resolution (#146) replaced the synthetic key entirely.
    assert!(
        !compiled.dependencies.iter().any(|d| d.contains("<source>")),
        "dependency list must not contain the '<source>' sentinel, got: {:?}",
        compiled.dependencies
    );

    let output = compiled.into_markdown().unwrap();
    assert!(
        output.contains("Hello World!"),
        "expected 'Hello World!' in output, got: {output}"
    );
}

// ── WASM support: Value::from_json + load_vars_str ──────────────────────────

#[test]
fn value_from_json_null() {
    let result = Value::from_json(serde_json::Value::Null).unwrap();
    assert_eq!(result, Value::Null);
}

#[test]
fn value_from_json_string() {
    let result = Value::from_json(serde_json::json!("hello")).unwrap();
    assert_eq!(result, Value::String("hello".to_string()));
}

#[test]
fn value_from_json_number() {
    let result = Value::from_json(serde_json::json!(42)).unwrap();
    assert_eq!(result, Value::Number(42.0));
}

#[test]
fn value_from_json_boolean() {
    let result = Value::from_json(serde_json::json!(true)).unwrap();
    assert_eq!(result, Value::Boolean(true));
}

#[test]
fn value_from_json_array() {
    let result = Value::from_json(serde_json::json!([1, "two", null])).unwrap();
    assert_eq!(
        result,
        Value::Array(vec![
            Value::Number(1.0),
            Value::String("two".to_string()),
            Value::Null,
        ])
    );
}

#[test]
fn value_from_json_object() {
    let result = Value::from_json(serde_json::json!({"a": 1, "b": "c"})).unwrap();
    match result {
        Value::Object(map) => {
            assert_eq!(map.get("a"), Some(&Value::Number(1.0)));
            assert_eq!(map.get("b"), Some(&Value::String("c".to_string())));
        }
        other => panic!("expected Object, got {other:?}"),
    }
}

#[test]
fn value_from_json_depth_limit() {
    // Build 65-level nested array: [[[...[null]...]]]
    let mut val = serde_json::Value::Null;
    for _ in 0..65 {
        val = serde_json::Value::Array(vec![val]);
    }
    let err = Value::from_json(val).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("nesting exceeds maximum depth"), "got: {msg}");
}

/// `levels` objects, each with the one key `a`, around `inner`.
fn nest_under_a(levels: usize, inner: Value) -> Value {
    (0..levels).fold(inner, |value, _| {
        Value::Object(HashMap::from([("a".to_string(), value)]))
    })
}

/// Compile `tail` inside two loops over a runtime `Value` built in Rust. A dot path
/// has at most 31 fields, so the loops carry a longer path: `x` is 31 fields and one
/// index into the value, and `y` is `fields` more fields and one more index, at
/// `inner`. `y` is thus `33 + fields` steps deep.
fn compile_in_loops_over_runtime_value(
    fields: usize,
    inner: Value,
    tail: &str,
) -> Result<String, MdsError> {
    let value = nest_under_a(
        31,
        Value::Array(vec![nest_under_a(fields, Value::Array(vec![inner]))]),
    );
    let source = format!(
        "@for x in v{}:\n@for y in x{}:\n{tail}\n@end\n@end\n",
        ".a".repeat(31),
        ".a".repeat(fields)
    );
    mds::compile_str_with(
        &source,
        None,
        Some(HashMap::from([("v".to_string(), value)])),
    )
    .and_then(CompileResult::into_markdown)
}

fn error_code(error: &MdsError) -> Option<String> {
    miette::Diagnostic::code(error).map(|code| code.to_string())
}

#[test]
fn runtime_value_path_of_64_steps_reaches_its_leaf() {
    // `y` is 64 steps deep.
    let leaf = Value::String("leaf".into());
    assert_eq!(
        compile_in_loops_over_runtime_value(31, leaf, "{{y}}").unwrap(),
        "leaf\n"
    );
}

/// A runtime value more than 64 levels deep fails the charge of the compiler's copy
/// of the variables: the byte count stops at 64 levels, so no path into it runs.
fn assert_deep_value_refused(error: &MdsError) {
    assert_eq!(
        error_code(error).as_deref(),
        Some("mds::resource_limit"),
        "{error}"
    );
    assert_eq!(
        error.to_string(),
        "resource limit exceeded: compile memory exceeds maximum of 209715200 bytes"
    );
}

#[test]
fn runtime_value_dot_path_past_64_steps_fails_the_variable_charge() {
    // `y` is 64 steps deep, so `y.a` is 65 steps deep.
    let leaf = Value::String("leaf".into());
    let error =
        compile_in_loops_over_runtime_value(31, nest_under_a(1, leaf), "{{y.a}}").unwrap_err();
    assert_deep_value_refused(&error);
}

#[test]
fn runtime_value_loop_variable_past_64_steps_fails_the_variable_charge() {
    // `y` is 63 steps deep and `y.a` is 64, so the loop variable `z` is 65 steps deep.
    let leaf = Value::String("leaf".into());
    let inner = nest_under_a(1, Value::Array(vec![leaf]));
    let error =
        compile_in_loops_over_runtime_value(30, inner, "@for z in y.a:\n{{z}}\n@end").unwrap_err();
    assert_deep_value_refused(&error);
}

#[test]
fn load_vars_str_valid_object() {
    let vars = mds::load_vars_str(r#"{"name": "World", "count": 42}"#).unwrap();
    assert_eq!(vars.get("name"), Some(&Value::String("World".to_string())));
    assert_eq!(vars.get("count"), Some(&Value::Number(42.0)));
}

#[test]
fn load_vars_str_nested_values() {
    let vars = mds::load_vars_str(r#"{"items": [1,2], "config": {"debug": true}}"#).unwrap();
    assert!(matches!(vars.get("items"), Some(Value::Array(_))));
    assert!(matches!(vars.get("config"), Some(Value::Object(_))));
}

#[test]
fn load_vars_str_non_object_json() {
    let err = mds::load_vars_str("[1,2,3]").unwrap_err();
    assert!(err.to_string().contains("vars must be a JSON object"));
}

#[test]
fn load_vars_str_malformed_json() {
    let err = mds::load_vars_str("not json").unwrap_err();
    assert!(err.to_string().contains("JSON"));
}

#[test]
fn load_vars_str_empty_object() {
    let vars = mds::load_vars_str("{}").unwrap();
    assert!(vars.is_empty());
}

#[test]
fn load_vars_str_feeds_compile_virtual() {
    let vars = mds::load_vars_str(r#"{"name": "Test"}"#).unwrap();
    let mut modules = HashMap::new();
    modules.insert("main.mds".to_string(), "Hello {{name}}!\n".to_string());
    let output = mds::compile_virtual(modules, "main.mds", Some(vars))
        .unwrap()
        .into_markdown()
        .unwrap();
    assert_eq!(output, "Hello Test!\n");
}

// ── Non-UTF-8 path rejection ──────────────────────────────────────────────────
//
// `#[cfg(unix)]` on all three: each constructs the hostile path via
// `OsStrExt::from_bytes` (arbitrary bytes), a Unix-only API; Windows paths are
// UTF-16 and have no equivalent construction from arbitrary bytes (#147).

#[cfg(unix)]
#[test]
fn check_rejects_non_utf8_path() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    // Construct a path whose bytes are not valid UTF-8.
    let invalid_utf8: &OsStr = OsStrExt::from_bytes(b"/tmp/\xFF\xFE.mds");
    let path = Path::new(invalid_utf8);

    let err = mds::check(path, None).expect_err("expected error for non-UTF-8 path");
    let msg = err.to_string();
    assert!(
        msg.contains("not valid UTF-8"),
        "error message should mention 'not valid UTF-8', got: {msg}"
    );
}

#[cfg(unix)]
#[test]
fn compile_rejects_non_utf8_path() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let invalid_utf8: &OsStr = OsStrExt::from_bytes(b"/tmp/\xFF\xFE.mds");
    let path = Path::new(invalid_utf8);

    let err = mds::compile(path, None).expect_err("expected error for non-UTF-8 path");
    let msg = err.to_string();
    assert!(
        msg.contains("not valid UTF-8"),
        "error message should mention 'not valid UTF-8', got: {msg}"
    );
}

#[cfg(unix)]
#[test]
fn compile_str_with_rejects_non_utf8_base_dir() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    // Construct a base_dir path whose bytes are not valid UTF-8.
    let invalid_utf8: &OsStr = OsStrExt::from_bytes(b"/tmp/\xFF\xFE");
    let path = Path::new(invalid_utf8);

    let err = mds::compile_str_with("Hello!\n", Some(path), None)
        .expect_err("expected error for non-UTF-8 base_dir");
    let msg = err.to_string();
    assert!(
        msg.contains("not valid UTF-8"),
        "error message should mention 'not valid UTF-8', got: {msg}"
    );
}

// ── Issue #23: resolve_path and resolve_source accept &str, not &Path ─────────

#[test]
fn module_cache_resolve_path_accepts_str() {
    // Validates #23: resolve_path now takes &str, not &Path.
    // The test verifies the signature compiles — a file-not-found error is expected
    // since "/nonexistent.mds" does not exist on disk.
    let mut cache = ModuleCache::new();
    let mut warnings = vec![];
    let result = cache.resolve_path("/nonexistent.mds", &HashMap::new(), &mut warnings);
    assert!(result.is_err(), "expected error for nonexistent file");
}

#[test]
fn module_cache_resolve_source_accepts_str() {
    // Validates #23: resolve_source now takes &str for base_dir, not &Path.
    // A simple valid source with no imports should succeed with the current directory.
    let mut cache = ModuleCache::new();
    let mut warnings = vec![];
    let base_dir = std::env::current_dir()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let result = cache.resolve_source("Hello!\n", &base_dir, &HashMap::new(), &mut warnings);
    assert!(result.is_ok(), "expected ok for valid source: {result:?}");
}

// ── Intrinsic output API surface (pin public symbols) ─────────────────────────

#[test]
fn message_type_exists() {
    // Message is produced by the compile API (it is #[non_exhaustive] — not externally
    // constructible). Its public fields are readable and it implements Debug + Clone + PartialEq.
    let msgs = mds::compile_str("@message user:\nHello.\n@end\n")
        .expect("should compile")
        .into_messages()
        .expect("messages result");
    let msg = msgs.into_iter().next().expect("one message");
    assert_eq!(msg.role, "user");
    assert_eq!(msg.content, "Hello.");
    let cloned = msg.clone();
    assert_eq!(msg, cloned);
    let _ = format!("{msg:?}");
}

#[test]
fn message_serde_field_names_pinned() {
    // CRITICAL: pin the serde field names "role" and "content" so a future Rust
    // rename cannot silently break the WASM/JS contract that depends on the JSON
    // shape `[{"role":"...", "content":"..."}]`.
    // Obtain the Message from the compile API (Message is #[non_exhaustive]).
    let msgs = mds::compile_str("@message system:\nYou are helpful.\n@end\n")
        .expect("should compile")
        .into_messages()
        .expect("messages result");
    let msg = msgs.into_iter().next().expect("one message");
    let json = serde_json::to_string(&msg).expect("Message must serialize to JSON");
    let parsed: serde_json::Value =
        serde_json::from_str(&json).expect("Message JSON must be valid");
    assert_eq!(parsed["role"].as_str(), Some("system"));
    assert_eq!(parsed["content"].as_str(), Some("You are helpful."));
}

#[test]
fn into_markdown_and_into_messages_shapes() {
    // Pin the extraction method signatures on CompileResult.
    let _: fn(CompileResult) -> Result<String, MdsError> = CompileResult::into_markdown;
    let _: fn(CompileResult) -> Result<Vec<mds::Message>, MdsError> = CompileResult::into_messages;
}

#[test]
fn compile_file_messages_round_trip() {
    // A file containing @message blocks compiles (intrinsically) to Messages.
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("chat.mds");
    std::fs::write(
        &entry,
        "@message system:\nYou are a helpful assistant.\n@end\n\
         @message user:\nHello!\n@end\n",
    )
    .unwrap();

    let messages = mds::compile(&entry, None)
        .expect("compile should succeed for a valid file")
        .into_messages()
        .expect("messages result");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].role, "system");
    assert_eq!(messages[0].content, "You are a helpful assistant.");
    assert_eq!(messages[1].role, "user");
    assert_eq!(messages[1].content, "Hello!");
}

#[test]
fn compile_with_deps_messages_excludes_entry_from_dependencies() {
    // compile_with_deps on a messages template excludes the entry key from deps.
    let dir = tempfile::tempdir().unwrap();
    let helper = dir.path().join("helper.mds");
    std::fs::write(&helper, "@define greet(name):\nHello {{name}}!\n@end\n").unwrap();

    let entry = dir.path().join("chat.mds");
    std::fs::write(
        &entry,
        "@import { greet } from \"./helper.mds\"\n\
         @message user:\n{{greet(\"World\")}}\n@end\n",
    )
    .unwrap();

    let result = mds::compile_with_deps(&entry, None).expect("compile should succeed");
    let entry_key = entry.display().to_string();
    let entry_canonical = std::fs::canonicalize(&entry).unwrap().display().to_string();
    assert!(
        !result
            .dependencies
            .iter()
            .any(|d| d == &entry_key || d == &entry_canonical),
        "entry key must be excluded from dependencies; got: {:?}",
        result.dependencies
    );
    assert!(
        result.dependencies.iter().any(|d| d.contains("helper.mds")),
        "helper.mds must be in dependencies; got: {:?}",
        result.dependencies
    );
}

/// Creates a symlink for a test, tolerating Windows' unprivileged restriction.
///
/// Mirrors `crates/mds-core/src/lib.rs`'s crate-internal helper of the same
/// name and contract (#147); duplicated rather than shared because that
/// helper is `pub(crate)` and this file is a separate integration-test
/// binary that links against the non-test build.
fn make_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let result = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let result = if target.is_dir() {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    };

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

#[test]
fn compile_rejects_symlinked_entry_for_messages_template() {
    // Symlinked entry rejection applies regardless of output shape.
    let dir = tempfile::tempdir().unwrap();
    let real_file = dir.path().join("real.mds");
    std::fs::write(&real_file, "@message system:\nYou are helpful.\n@end\n").unwrap();
    let link_file = dir.path().join("linked.mds");
    if !make_symlink(&real_file, &link_file) {
        return;
    }

    let result = mds::compile(&link_file, None);
    assert!(result.is_err(), "symlinked entry must be rejected");
    let err = format!("{}", result.unwrap_err());
    assert!(
        err.contains("symlink") || err.contains("not allowed"),
        "error should mention symlink restriction, got: {err}"
    );
}

#[test]
fn compile_max_file_size_still_enforced() {
    // MAX_FILE_SIZE enforcement applies on the entry file regardless of output shape.
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("big.mds");
    let content = "x".repeat((MAX_FILE_SIZE + 1) as usize);
    std::fs::write(&big, &content).unwrap();

    let result = mds::compile(&big, None);
    assert!(result.is_err(), "oversized entry must be rejected");
    let err = format!("{}", result.unwrap_err());
    assert!(
        err.contains("too large") || err.contains("maximum size") || err.contains("resource"),
        "error should mention size limit, got: {err}"
    );
}

// ── #162: MAX_FILE_SIZE backstop at the string funnels ────────────────────────

fn cwd_str() -> String {
    std::env::current_dir()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned()
}

/// Every string-source funnel that runs a resolve pass rejects a source over
/// MAX_FILE_SIZE with a resource limit — the binding-layer size guards are bypassed by
/// these core entry points (PF-004), so the check must live in core.
#[track_caller]
fn assert_oversize_rejected(name: &str, r: Result<(), MdsError>) {
    assert!(
        matches!(r, Err(MdsError::ResourceLimit { .. })),
        "{name} must reject an oversize source with a resource limit, got {r:?}"
    );
    let msg = r.unwrap_err().to_string();
    assert!(
        msg.contains("too large"),
        "{name} rejection must mention the size limit, got: {msg}"
    );
}

#[test]
fn string_funnels_reject_oversize_source() {
    let over = " ".repeat((MAX_FILE_SIZE + 1) as usize);

    assert_oversize_rejected("compile_str", mds::compile_str(&over).map(|_| ()));
    assert_oversize_rejected("check_str", mds::check_str(&over));
    assert_oversize_rejected(
        "lint_str_with",
        mds::lint_str_with(&over, None, None, &LintConfig::default()).map(|_| ()),
    );
    assert_oversize_rejected(
        "lint_str_named",
        mds::lint_str_named(&over, None, None, &LintConfig::default(), "x.mds").map(|_| ()),
    );
    assert_oversize_rejected(
        "compile_str_with_deps_opts",
        mds::compile_str_with_deps_opts(&over, None, None, mds::CompileOptions::default())
            .map(|_| ()),
    );

    let mut cache = ModuleCache::new();
    let mut warnings = vec![];
    assert_oversize_rejected(
        "ModuleCache::resolve_source",
        cache
            .resolve_source(&over, &cwd_str(), &HashMap::new(), &mut warnings)
            .map(|_| ()),
    );
}

/// PF-013 at-cap Ok twin: a source of EXACTLY MAX_FILE_SIZE bytes is accepted.
#[test]
fn string_funnel_accepts_source_at_cap() {
    let at = " ".repeat(MAX_FILE_SIZE as usize);
    let r = mds::check_str(&at);
    assert!(
        r.is_ok(),
        "a source at exactly MAX_FILE_SIZE must be accepted: {r:?}"
    );
}

// ── Lint API surface pins (L-API-1/2/3/4/5) ──────────────────────────────────

/// L-API-1: lint_* function signatures mirror check_* conventions.
#[test]
#[allow(clippy::type_complexity)]
fn lint_api_signatures_exist() {
    // lint_str: simplest form, no options.
    let _: fn(&str) -> Result<LintResult, MdsError> = mds::lint_str;

    // lint_str_with: full options — base_dir, runtime_vars, config.
    let _: fn(
        &str,
        Option<&Path>,
        Option<HashMap<String, Value>>,
        &LintConfig,
    ) -> Result<LintResult, MdsError> = mds::lint_str_with;

    // lint_str_named (#179): lint_str_with's options plus the file name to lint under.
    let _: fn(
        &str,
        Option<&Path>,
        Option<HashMap<String, Value>>,
        &LintConfig,
        &str,
    ) -> Result<LintResult, MdsError> = mds::lint_str_named;

    // lint: file-based entry point.
    let _: fn(&Path, Option<HashMap<String, Value>>, &LintConfig) -> Result<LintResult, MdsError> =
        mds::lint;

    // lint_virtual: virtual-FS entry point.
    let _: fn(
        HashMap<String, String>,
        &str,
        Option<HashMap<String, Value>>,
        &LintConfig,
    ) -> Result<LintResult, MdsError> = mds::lint_virtual;
}

/// L-API-2: pub types LintDiagnostic, Severity, LintConfig, LintResult are accessible
/// and have the expected fields/variants.
#[test]
fn lint_types_exist() {
    // Severity has four variants with lowercase serde names.
    let _off = Severity::Off;
    let _info = Severity::Info;
    let _warn = Severity::Warn;
    let _err = Severity::Error;

    // #175: Severity parses its four exact spellings through FromStr; anything else is
    // a ParseSeverityError, which is Display + Error and not constructible outside
    // mds-core (#[non_exhaustive]) — an external crate obtains one only from parse().
    assert_eq!("info".parse::<Severity>(), Ok(Severity::Info));
    let err: ParseSeverityError = "Info".parse::<Severity>().unwrap_err();
    let as_error: &dyn std::error::Error = &err;
    assert_eq!(
        as_error.to_string(),
        "unknown severity; expected \"off\", \"info\", \"warn\", or \"error\""
    );
    assert_eq!(err, " info".parse::<Severity>().unwrap_err());
    // Its serde form is the same parser: the same spellings, the same message.
    let from_json = |value| serde_json::from_value::<Severity>(value).map_err(|e| e.to_string());
    assert_eq!(from_json(serde_json::json!("info")), Ok(Severity::Info));
    assert_eq!(from_json(serde_json::json!("Info")), Err(err.to_string()));

    // #418: a binding's `rules` map goes through one parser, which words both errors —
    // the rule name and the value escaped, the field named as the binding passes it.
    type Rules = serde_json::Map<String, serde_json::Value>;
    type Severities = HashMap<String, Severity>;
    let _: fn(Rules, &str) -> Result<Severities, String> = mds::parse_rule_severities;
    let rules = |value| -> Rules {
        serde_json::from_value(serde_json::json!({ "unused-variable": value })).unwrap()
    };
    assert_eq!(
        mds::parse_rule_severities(rules(serde_json::json!("warn")), "options.rules"),
        Ok(HashMap::from([(
            "unused-variable".to_string(),
            Severity::Warn
        )]))
    );
    assert_eq!(
        mds::parse_rule_severities(rules(serde_json::json!("Warn")), "rules"),
        Err(format!(
            "rules[\"unused-variable\"]: unknown severity \"Warn\"; {}",
            &err.to_string()["unknown severity; ".len()..]
        ))
    );
    assert_eq!(
        mds::parse_rule_severities(rules(serde_json::json!(1)), "options.rules"),
        Err("options.rules[\"unused-variable\"] must be a severity string, got number".to_string())
    );

    // LintConfig has a `rules` field (HashMap<String, Severity>).
    let (config, _) = LintConfig::from_rules_checked(HashMap::from([(
        "unused-variable".to_string(),
        Severity::Off,
    )]));
    assert_eq!(config.rules.get("unused-variable"), Some(&Severity::Off));

    // LintDiagnostic has the expected fields.
    let diag = LintDiagnostic::new(
        "unused-variable",
        Severity::Warn,
        "Variable 'name' is never used",
    )
    .with_help("Remove the frontmatter key or reference it in the body")
    .with_file("test.mds")
    .with_span(mds::SerializedSpan::new(0, 4));
    assert_eq!(diag.rule, "unused-variable");
    assert_eq!(diag.severity, Severity::Warn);
    // Verify that the builder methods actually set their fields.
    assert_eq!(
        diag.help.as_deref(),
        Some("Remove the frontmatter key or reference it in the body"),
        "with_help must set the help field"
    );
    assert_eq!(
        diag.file.as_deref(),
        Some("test.mds"),
        "with_file must set the file field"
    );
    assert!(diag.span.is_some(), "with_span must set the span field");

    // LintResult has diagnostics, truncated, and is_standalone fields.
    let result = LintResult::new(vec![diag]);
    assert_eq!(result.diagnostics.len(), 1);
    assert!(!result.truncated);
}

/// AC-224-7 / AC-224-8: KNOWN_LINT_RULES and UnknownRuleNames honour ADR-010.
///
/// - `KNOWN_LINT_RULES` is publicly reachable from an external crate.
/// - It contains exactly the fourteen registered rule names.
/// - Every entry in the registry is accepted by `LintConfig::from_rules_checked` without
///   unknowns.
/// - `find_unknown_rule_names` returns `None` for all-known maps and `Some` for
///   maps containing unknown names.
/// - `UnknownRuleNames` exposes names via accessor, not a public field, and is
///   only constructible through the library.
#[test]
fn known_lint_rules_and_unknown_detection() {
    use mds::{find_unknown_rule_names, KNOWN_LINT_RULES};

    // AC-224-7: exactly 14 rules.
    assert_eq!(
        KNOWN_LINT_RULES.len(),
        14,
        "KNOWN_LINT_RULES must have exactly 14 entries"
    );

    // AC-224-7: exact sorted contents.
    let expected = [
        "cross-origin-reference",
        "duplicate-export",
        "duplicate-import",
        "empty-block",
        "insecure-data-origin",
        "legacy-interpolation",
        "literal-credential-header",
        "literal-directive",
        "redundant-else",
        "shadow-variable",
        "unreachable-branch",
        "unused-function",
        "unused-import",
        "unused-variable",
    ];
    assert_eq!(
        KNOWN_LINT_RULES, &expected,
        "KNOWN_LINT_RULES must match the expected sorted list"
    );

    // AC-224-8: every known rule is accepted by from_rules_checked without unknowns.
    let all_known: HashMap<String, Severity> = KNOWN_LINT_RULES
        .iter()
        .map(|&n| (n.to_string(), Severity::Warn))
        .collect();
    let (_config, _u) = LintConfig::from_rules_checked(all_known.clone());
    assert!(
        find_unknown_rule_names(&all_known).is_none(),
        "all-known rules map must produce no unknowns"
    );

    // AC-224-8: empty rules map produces no unknowns.
    let empty: HashMap<String, Severity> = HashMap::new();
    assert!(
        find_unknown_rule_names(&empty).is_none(),
        "empty rules map must produce no unknowns"
    );

    // AC-224-7: UnknownRuleNames is only obtainable via the library API.
    let mixed: HashMap<String, Severity> = HashMap::from([
        ("unused-variable".to_string(), Severity::Off),
        ("no-such-rule".to_string(), Severity::Warn),
        ("another-bad".to_string(), Severity::Error),
    ]);
    let unknown = find_unknown_rule_names(&mixed).expect("should detect two unknown rules");
    // Accessor returns names; struct literal construction is impossible (#[non_exhaustive]).
    let names = unknown.names();
    assert_eq!(
        names,
        &["another-bad".to_string(), "no-such-rule".to_string()],
        "names must be sorted lexicographically"
    );
    assert_eq!(names.len(), 2);

    // Positive control (PF-013 / ADR-009): find_unknown_rule_names does NOT return None
    // for a single-unknown map.
    let one_bad: HashMap<String, Severity> =
        HashMap::from([("no-such-rule".to_string(), Severity::Warn)]);
    assert!(
        find_unknown_rule_names(&one_bad).is_some(),
        "single-unknown map must produce Some"
    );
}

/// Review finding (config.rs:104) — `from_rules_checked` is the structurally-safe
/// construction path.
///
/// - An all-known map returns `(config, None)`.
/// - A map with unknowns returns `(config, Some(UnknownRuleNames))`.
/// - Both arms return a usable `LintConfig` (lint always continues).
/// - `from_rules_checked` is `#[must_use]`: the compiler warns if the caller
///   discards the return value entirely, making it structurally harder to miss
///   the detection step.
#[test]
fn from_rules_checked_structurally_returns_unknowns() {
    use mds::{LintConfig, KNOWN_LINT_RULES};

    // All-known map: config is usable, unknowns is None.
    let all_known: HashMap<String, Severity> = KNOWN_LINT_RULES
        .iter()
        .map(|&n| (n.to_string(), Severity::Warn))
        .collect();
    let (config, unknown) = LintConfig::from_rules_checked(all_known);
    assert!(
        unknown.is_none(),
        "all-known map must return None for unknowns"
    );
    assert_eq!(
        config.severity_for("unused-variable"),
        Some(&Severity::Warn),
        "config must still be usable after from_rules_checked"
    );

    // Empty map: config is usable, unknowns is None.
    let (empty_config, empty_unknown) = LintConfig::from_rules_checked(HashMap::new());
    assert!(
        empty_unknown.is_none(),
        "empty map must return None for unknowns"
    );
    assert!(
        empty_config.severity_for("unused-variable").is_none(),
        "empty config must have no overrides"
    );

    // Map with unknown names: config still loads, unknowns is Some.
    let mixed: HashMap<String, Severity> = HashMap::from([
        ("unused-variable".to_string(), Severity::Off),
        ("no-such-rule".to_string(), Severity::Warn),
        ("another-bad".to_string(), Severity::Error),
    ]);
    let (config2, unknown2) = LintConfig::from_rules_checked(mixed);
    let u = unknown2.expect("from_rules_checked must detect two unknown rules");
    // Accessor returns sorted names.
    assert_eq!(
        u.names(),
        &["another-bad".to_string(), "no-such-rule".to_string()],
        "names must be sorted lexicographically"
    );
    // The config still loads — the unknown rules have no effect but the valid one does.
    assert_eq!(
        config2.severity_for("unused-variable"),
        Some(&Severity::Off),
        "valid rule must still be present in config after detection"
    );

    // Positive control (PF-013): a single-unknown map produces Some, not None.
    let (_, one_bad_unknown) =
        LintConfig::from_rules_checked(HashMap::from([("bad-rule".to_string(), Severity::Warn)]));
    assert!(
        one_bad_unknown.is_some(),
        "single-unknown map must produce Some from from_rules_checked"
    );
}

/// L-API-4: MdsError enum is unchanged — lint findings are LintDiagnostic, not MdsError variants.
#[test]
fn mds_error_variants_unchanged_by_lint() {
    // All pre-existing MdsError variants still exist and are exhaustively matched.
    // This is a compile-time check — if new variants were accidentally added, this match
    // would not produce an "unreachable pattern" warning (since we allow it via `_ => {}`).
    #[allow(unreachable_patterns)]
    match (MdsError::Io {
        message: "x".to_string(),
    }) {
        MdsError::Syntax { .. }
        | MdsError::UndefinedVariable { .. }
        | MdsError::UndefinedFunction { .. }
        | MdsError::ArityMismatch { .. }
        | MdsError::TypeError { .. }
        | MdsError::CircularImport { .. }
        | MdsError::FileNotFound { .. }
        | MdsError::ImportError { .. }
        | MdsError::NameCollision { .. }
        | MdsError::NotMdsFile { .. }
        | MdsError::Io { .. }
        | MdsError::ResourceLimit { .. }
        | MdsError::YamlError { .. }
        | MdsError::JsonError { .. }
        | MdsError::Recursion { .. }
        | MdsError::ExportError { .. }
        | MdsError::BuiltinError { .. }
        | MdsError::FormatterInvariant { .. }
        | MdsError::Internal => {}
        _ => {}
    }
}

/// L-API-5: MAX_DIAGNOSTICS is 1_000, a publicly re-exported constant from limits.rs.
#[test]
fn max_diagnostics_pinned() {
    assert_eq!(MAX_DIAGNOSTICS, 1_000);
}

/// L-U-JSON1: LintResult::to_canonical_json produces the expected schema shape.
#[test]
fn lint_canonical_json_schema() {
    use mds::SerializedSpan;

    let result = LintResult::new(vec![LintDiagnostic::new(
        "unused-variable",
        Severity::Warn,
        "Variable 'name' is never used",
    )
    .with_help("Remove the frontmatter key or reference it in the body")
    .with_span(SerializedSpan::new(4, 4).with_line(2).with_column(1))
    .with_file("test.mds")]);

    let json = result.to_canonical_json();

    // Top-level shape.
    assert_eq!(json["version"], 1, "version must be 1");
    assert!(json["files"].is_array(), "files must be an array");
    assert!(
        !json["truncated"].as_bool().unwrap_or(true),
        "truncated must be false"
    );

    // Per-file grouping.
    let files = json["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "one file entry for test.mds");
    let file_entry = &files[0];
    assert_eq!(file_entry["file"], "test.mds");
    assert!(file_entry["diagnostics"].is_array());

    // Per-diagnostic shape.
    let diags = file_entry["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1);
    let d = &diags[0];
    assert_eq!(d["rule"], "unused-variable");
    assert_eq!(d["severity"], "warn");
    assert!(d["message"].is_string());
    assert!(d["help"].is_string());
    assert_eq!(d["fixable"], false);

    // SerializedError-compatible span shape.
    let span = &d["span"];
    assert_eq!(span["offset"], 4);
    assert_eq!(span["length"], 4);
    assert_eq!(span["line"], 2);
    assert_eq!(span["column"], 1);
}

/// L-U-JSON1b: to_canonical_json fixable field reflects tier semantics and is_standalone flag.
#[test]
fn lint_canonical_json_fixable_semantics() {
    use mds::LintDiagnostic;

    // Tier A rule (duplicate-import) with fix_removals → fixable regardless of is_standalone.
    let tier_a = LintResult::new(vec![LintDiagnostic::new(
        "duplicate-import",
        Severity::Error,
        "Duplicate import",
    )
    .with_file("a.mds")
    .with_fix_removals(vec![FixLineSpan::single(0)])]); // even non-standalone Tier A is fixable
    let json = tier_a.to_canonical_json();
    assert_eq!(json["files"][0]["diagnostics"][0]["fixable"], true);

    // Tier B rule (unused-function) — fixable only for standalone files.
    // fix_removals: Some(...) + non-standalone → fixable: false
    let tier_b_non_standalone = LintResult::new(vec![LintDiagnostic::new(
        "unused-function",
        Severity::Warn,
        "Unused function",
    )
    .with_file("b.mds")
    .with_fix_removals(vec![FixLineSpan::single(0)])]);
    let json = tier_b_non_standalone.to_canonical_json();
    assert_eq!(json["files"][0]["diagnostics"][0]["fixable"], false);

    // fix_removals: Some(...) + standalone → fixable: true
    let tier_b_standalone = LintResult::new(vec![LintDiagnostic::new(
        "unused-function",
        Severity::Warn,
        "Unused function",
    )
    .with_file("c.mds")
    .with_fix_removals(vec![FixLineSpan::single(0)])])
    .standalone();
    let json = tier_b_standalone.to_canonical_json();
    assert_eq!(json["files"][0]["diagnostics"][0]["fixable"], true);

    // Tier C rule (unused-variable) → never fixable (fix_removals: None also → false).
    let tier_c = LintResult::new(vec![LintDiagnostic::new(
        "unused-variable",
        Severity::Warn,
        "Unused variable",
    )
    .with_file("d.mds")])
    .standalone(); // even standalone Tier C is not fixable
    let json = tier_c.to_canonical_json();
    assert_eq!(json["files"][0]["diagnostics"][0]["fixable"], false);
}

/// lint_str on a trivially valid template returns an empty LintResult (no diagnostics).
#[test]
fn lint_str_trivial_source_returns_empty() {
    let result = mds::lint_str("Hello!\n").expect("lint_str should succeed for valid source");
    assert!(
        result.diagnostics.is_empty(),
        "trivial source should produce no diagnostics: {result:?}"
    );
    assert!(!result.truncated);
    // A file with no imports or @extends is standalone.
    assert!(
        result.is_standalone,
        "plain source with no imports should be standalone"
    );
}

/// lint_str_with on a source that has an @import is not standalone.
#[test]
fn lint_str_with_imports_is_not_standalone() {
    // Source with an import that doesn't exist → check gate fails, MdsError.
    // Use a virtual-fs approach via lint_virtual to test is_standalone=false.
    let mut modules = std::collections::HashMap::new();
    modules.insert("lib.mds".to_string(), "Hello!\n".to_string());
    modules.insert(
        "consumer.mds".to_string(),
        "@import \"./lib.mds\" as lib\nHi!\n".to_string(),
    );
    let config = LintConfig::default();
    let result = mds::lint_virtual(modules, "consumer.mds", None, &config).expect("should lint OK");
    // consumer.mds has @import — it is NOT standalone.
    assert!(
        !result.is_standalone,
        "file with @import should not be standalone"
    );
}

/// lint_virtual on a valid virtual FS returns an empty LintResult.
#[test]
fn lint_virtual_trivial_returns_empty() {
    let mut modules = HashMap::new();
    modules.insert("main.mds".to_string(), "Hello!\n".to_string());
    let config = LintConfig::default();
    let result =
        mds::lint_virtual(modules, "main.mds", None, &config).expect("lint_virtual should succeed");
    assert!(result.diagnostics.is_empty());
}

/// lint_str on an invalid template (syntax error) returns Err(MdsError).
#[test]
fn lint_str_invalid_source_returns_err() {
    // Unclosed @if block is a syntax error — should fail the check gate.
    let result = mds::lint_str("@if x:\nhello\n");
    assert!(
        result.is_err(),
        "lint_str should return Err for invalid source"
    );
}

// ── D2: ExportDirective offset regression (L-API-3) ─────────────────────────
//
// ExportDirective is pub(crate), so we cannot name it directly in an integration
// test.  Instead we verify that parsing and resolution of all three export forms
// still succeed after the D2 offset field addition — a regression in any variant
// would surface here as a compile or runtime failure.

#[test]
fn export_directive_forms_still_resolve_after_d2() {
    // Named export: @export greet
    // ReExport: @export greet from "..."
    // Wildcard: @export * from "..."
    // All three forms must still parse and resolve without error.
    let named_src = "@define greet():\nhello\n@end\n@export greet\n";
    let reexport_src = "@export greet from \"./lib.mds\"\n";
    let wildcard_src = "@export * from \"./lib.mds\"\n";
    let lib_src = "@define greet():\nhello\n@end\n@export greet\n";

    // Named: check that a module with @export named resolves.
    let result = mds::check_str(named_src);
    assert!(
        result.is_ok(),
        "Named export form should resolve: {result:?}"
    );

    // ReExport and Wildcard require an importable lib module — use virtual FS.
    let mut modules = std::collections::HashMap::new();
    modules.insert("lib.mds".to_string(), lib_src.to_string());
    modules.insert("main_reexport.mds".to_string(), reexport_src.to_string());
    let result = mds::check_virtual(modules.clone(), "main_reexport.mds", None);
    assert!(result.is_ok(), "ReExport form should resolve: {result:?}");

    let mut modules2 = std::collections::HashMap::new();
    modules2.insert("lib.mds".to_string(), lib_src.to_string());
    modules2.insert("main_wildcard.mds".to_string(), wildcard_src.to_string());
    let result = mds::check_virtual(modules2, "main_wildcard.mds", None);
    assert!(result.is_ok(), "Wildcard form should resolve: {result:?}");
}

// ── NativeFs::check_symlink public API pin ────────────────────────────────────

#[test]
fn native_fs_check_symlink_is_public() {
    // Pin that NativeFs::check_symlink is part of the public API surface.
    // This will fail to compile if the visibility is ever narrowed back to pub(crate).
    use std::path::PathBuf;
    type CheckSymlinkFn = fn(&Path) -> Result<PathBuf, MdsError>;
    let _: CheckSymlinkFn = mds::NativeFs::check_symlink;
}

/// #413: `NativeFs::check_directory` — the check every CLI directory argument goes
/// through — is callable from an external crate: a path with no final name resolves to
/// the canonical directory, and a file is refused as not a directory.
#[test]
fn native_fs_check_directory_function_exists() {
    let _: fn(&Path) -> Result<std::path::PathBuf, MdsError> = NativeFs::check_directory;
    let here = std::env::current_dir().unwrap().canonicalize().unwrap();
    assert_eq!(NativeFs::check_directory(Path::new(".")).unwrap(), here);
    let err = NativeFs::check_directory(Path::new("Cargo.toml")).unwrap_err();
    assert!(matches!(err, MdsError::Io { .. }), "{err:?}");
}

// ── CompileOptions shape (T1 wire-format parity gate) ────────────────────────

#[test]
fn compile_options_has_source_map_and_include_sources_content() {
    // T1: both fields must exist and be independently settable.
    let off = mds::CompileOptions::default();
    assert!(!off.source_map);
    assert!(!off.include_sources_content);

    let on = mds::CompileOptions::default()
        .with_source_map(true)
        .with_include_sources_content(true);
    assert!(on.source_map);
    assert!(on.include_sources_content);

    // Default: both false (opts-in semantics — zero cost unless requested).
    let d = mds::CompileOptions::default();
    assert!(!d.source_map, "source_map default must be false");
    assert!(
        !d.include_sources_content,
        "include_sources_content default must be false"
    );
}

#[test]
fn include_sources_content_false_omits_sources_content() {
    // source_map: true, include_sources_content: false → map present, sourcesContent absent.
    let mut modules = HashMap::new();
    modules.insert("main.mds".to_string(), "Hello!\n".to_string());
    let result = mds::compile_virtual_with_deps_opts(
        modules,
        "main.mds",
        None,
        mds::CompileOptions::default().with_source_map(true),
    )
    .expect("should compile");

    let sm = result.source_map.expect("source_map must be present");
    // sourcesContent must be absent when include_sources_content=false.
    assert!(
        sm.sources_content.is_none(),
        "sourcesContent must be None when include_sources_content=false; got: {:?}",
        sm.sources_content
    );
}

#[test]
fn include_sources_content_true_includes_sources_content() {
    // source_map: true, include_sources_content: true → sourcesContent present.
    let mut modules = HashMap::new();
    modules.insert("main.mds".to_string(), "Hello!\n".to_string());
    let result = mds::compile_virtual_with_deps_opts(
        modules,
        "main.mds",
        None,
        mds::CompileOptions::default()
            .with_source_map(true)
            .with_include_sources_content(true),
    )
    .expect("should compile");

    let sm = result.source_map.expect("source_map must be present");
    assert!(
        sm.sources_content.is_some(),
        "sourcesContent must be Some when include_sources_content=true"
    );
}

// ── Fix API surface pin (F-API-1) ─────────────────────────────────────────────

/// F-API-1: apply_fixes_incremental and associated types exist on the public API surface.
///
/// Pins:
/// - `mds::fix::apply_fixes_incremental` is callable with `F: Fn(&str) -> Result<LintResult, MdsError>`
/// - `mds::fix::FixOutcome::PartiallyFixed` variant is exhaustively matchable
/// - `mds::fix::RejectedEdit` struct has the expected `edit: ByteEdit` and `reason: String` fields
#[test]
fn fix_api_incremental_exists() {
    use mds::fix::{apply_fixes_incremental, plan_fixes, ByteEdit, FixOutcome, RejectedEdit};

    // FixOutcome is #[non_exhaustive]: external matches need a wildcard arm.
    // We still enumerate all known variants to pin their shapes at compile time.
    let outcome: FixOutcome = FixOutcome::NothingToFix;
    #[allow(clippy::match_single_binding)]
    #[allow(unreachable_patterns)]
    match outcome {
        FixOutcome::Fixed { .. }
        | FixOutcome::PartiallyFixed { .. }
        | FixOutcome::Rejected { .. }
        | FixOutcome::NothingToFix => {}
        _ => {} // required: FixOutcome is #[non_exhaustive]
    }

    // RejectedEdit struct has `edit` and `reason` fields.
    let edit = ByteEdit::deletion(0, 5, "duplicate-import");
    let rejected = RejectedEdit::new(edit, "simulated reverify failure");
    assert_eq!(rejected.reason, "simulated reverify failure");
    assert_eq!(rejected.edit.rule, "duplicate-import");

    // apply_fixes_incremental is callable with F: Fn — compile-time and runtime check.
    let source = "Hello!\n";
    let original = LintResult::new(vec![]);
    let plan = plan_fixes(&original, source);
    assert_eq!(plan.withheld, 0);
    let outcome = apply_fixes_incremental(
        source,
        plan,
        &original,
        |_s| -> Result<LintResult, MdsError> { Ok(LintResult::new(vec![])) },
    );
    // Empty source with no diagnostics → NothingToFix (no reverify called).
    assert!(
        matches!(outcome, FixOutcome::NothingToFix),
        "trivial source with no diagnostics must return NothingToFix; got: {outcome:?}"
    );
}

// F-API-3 (surface pin of the deprecated all-or-nothing fix entry point) retired in v0.5.0 (#304).

/// Regression gate (issue #9): `STRING_SOURCE_MAP_LABEL` must be reachable from
/// the public `mds` API so every surface can import it rather than redeclaring
/// the literal (avoids PF-007 per-surface re-declaration defeating cross-surface
/// byte-parity; applies ADR-005).
///
/// This test fails to COMPILE if the constant reverts to `pub(crate)`.
#[test]
fn string_source_map_label_is_in_public_api() {
    let label: &str = mds::STRING_SOURCE_MAP_LABEL;
    assert_eq!(
        label, "input.mds",
        "STRING_SOURCE_MAP_LABEL must equal \"input.mds\"; changing it requires \
         updating every surface that uses it"
    );
}

/// AC-P1-27 positive control (PF-013 / ADR-009): the core library still uses
/// `STRING_SOURCE_MAP_LABEL` ("input.mds") as the `file` key for string-source
/// lint results.
///
/// This test confirms that the CLI's output-boundary relabel (`set_diag_display_path`
/// in `mds-cli/src/lint.rs`) is doing real work and is not dead code — without the
/// relabel, `"input.mds"` would appear in the `files[].file` key of the CLI JSON
/// output.  The 113f472 baseline would fail AC-P1-01 on this exact property: the
/// core has always used `STRING_SOURCE_MAP_LABEL` and the PR's relabel is the only
/// thing that makes the CLI emit `"<stdin>"` instead.
#[test]
fn lint_str_uses_string_source_map_label_as_file_key() {
    // Source that triggers `duplicate-export` — no imports needed, so lint_str
    // succeeds without a filesystem base directory.
    let source = "@define greet(name):\n  Hello {{name}}!\n@end\n\n@export greet\n@export greet\n";
    let result = mds::lint_str(source).expect("lint_str must succeed for this source");
    // AC-P1-27: every diagnostic must carry STRING_SOURCE_MAP_LABEL as the file key.
    // The CLI relabels this at the output boundary; the core must not.
    let all_files: Vec<_> = result
        .diagnostics
        .iter()
        .filter_map(|d| d.file.as_deref())
        .collect();
    assert!(
        !all_files.is_empty(),
        "AC-P1-27: duplicate-export must fire and produce at least one diagnostic"
    );
    for file_key in &all_files {
        assert_eq!(
            *file_key,
            mds::STRING_SOURCE_MAP_LABEL,
            "AC-P1-27: core must use STRING_SOURCE_MAP_LABEL ('input.mds') as the \
             file key for string-source lint — got '{file_key}' instead; \
             the CLI relabel happens at the output boundary, not in core"
        );
    }
}

/// F-API-2: TextEdit is publicly nameable and LintDiagnostic::with_fix_edits wires through.
///
/// Pins:
/// - `mds::TextEdit` is a public type (was previously unnameable: pub inside pub(crate) mod).
/// - `LintDiagnostic::with_fix_edits` stores and exposes the edits.
/// - `LintResult::to_canonical_json()` emits the `fix_edits` array for a diagnostic that has them.
#[test]
fn text_edit_and_fix_edits_public_api() {
    use mds::TextEdit;

    // TextEdit is publicly constructable.
    let edit = TextEdit::new(6, 12, "{{name}}");
    assert_eq!(edit.start, 6);
    assert_eq!(edit.end, 12);
    assert_eq!(edit.new_text, "{{name}}");

    // with_fix_edits stores the edits on LintDiagnostic.
    let diag = LintDiagnostic::new(
        "legacy-interpolation",
        Severity::Warn,
        "legacy brace syntax",
    )
    .with_file("t.mds")
    .with_fix_edits(vec![edit]);
    assert!(
        diag.fix_edits.is_some(),
        "with_fix_edits must populate fix_edits"
    );
    let edits = diag.fix_edits.as_ref().unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].start, 6);
    assert_eq!(edits[0].new_text, "{{name}}");

    // to_canonical_json emits fix_edits as an array (not null) for this diagnostic.
    let result = LintResult::new(vec![diag]);
    let json = result.to_canonical_json();
    let diags = &json["files"][0]["diagnostics"];
    let fix_edits = &diags[0]["fix_edits"];
    assert!(
        fix_edits.is_array(),
        "fix_edits must be a JSON array when present; got: {fix_edits:?}"
    );
    let arr = fix_edits.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["start"], 6);
    assert_eq!(arr[0]["end"], 12);
    assert_eq!(arr[0]["new_text"], "{{name}}");
}

/// #405: the network policy is reachable from the crate root and built through its
/// named constructors. A secret value is absent from `Debug`, the refusals are fixed
/// text, and a match on `Layer` or `Scheme` needs a wildcard arm, as a new kind may be
/// added.
#[test]
fn network_policy_api_exists() {
    let local = mds::AllowItem::parse("http://127.0.0.1:8080").unwrap();
    let origin: mds::Origin = mds::AllowItem::parse("api.example").unwrap().origin();
    assert_eq!(
        (origin.scheme().as_str(), origin.port(), origin.to_string()),
        ("https", 443, "https://api.example".to_owned())
    );
    assert!(matches!(origin.host(), mds::Host::Name(name) if name == "api.example"));
    let value = mds::SecretValue::new("planted-value".into()).unwrap();
    assert_eq!(value.expose_for_send(), "planted-value");
    let secret = mds::Secret::new("token", value, origin).unwrap();
    let policy = mds::NetworkPolicy::new(vec![local.clone()])
        .unwrap()
        .with_imports(true)
        .with_secret(secret)
        .unwrap();
    assert!(!format!("{policy:?}").contains("planted-value"));
    let holds_secret: fn(&mds::NetworkPolicy, &[u8]) -> bool =
        mds::NetworkPolicy::holds_secret_value;
    assert!(holds_secret(&policy, b"[planted-value]"));
    assert!(!holds_secret(&policy, b"token"));

    let narrowed = policy.narrow(vec![local.clone()], false).unwrap();
    assert!(narrowed
        .check_address("127.0.0.1:8080".parse().unwrap())
        .is_ok());
    let refusal: mds::Refusal = narrowed
        .check_address("10.0.0.1:443".parse().unwrap())
        .unwrap_err();
    assert_eq!(refusal.reason(), "the address is in a refused range");
    match refusal.layer() {
        mds::Layer::TransportAddress => {}
        other => panic!("unexpected layer {}", other.name()),
    }
    let error: mds::NarrowError = narrowed.narrow(vec![local], true).unwrap_err();
    assert_eq!(error, mds::NarrowError::ImportsNotAllowed);
    let error: mds::PolicyError = mds::NetworkPolicy::new(Vec::new()).unwrap_err();
    let error: &dyn std::error::Error = &error;
    assert_eq!(error.to_string(), "an allow list needs at least one item");
}

#[test]
fn envelope_header_rule_api_exists() {
    let keeps_header: fn(&str) -> bool = mds::envelope_keeps_header;
    assert!(keeps_header("Content-Type"));
    assert!(!keeps_header("Set-Cookie"));
}

/// #405: the request types are reachable from the crate root. The core builds each
/// `Request`, so its accessors are pinned by type here; `RequestId` has a strict hex
/// form, and `RunKey` hides its bytes from `Debug`.
#[test]
fn request_identity_api_exists() {
    fn accessors(request: &mds::Request) -> (mds::RequestId, mds::Method, String) {
        let url: &mds::CheckedUrl = request.url();
        let _: &str = request.template();
        let _: Option<&[u8]> = request.body();
        let _: (mds::Origin, &str, Option<&str>) = (url.origin(), url.path(), url.query());
        for header in request.headers() {
            let _: &str = header.name();
            match header.value() {
                mds::HeaderValue::Text(_) | mds::HeaderValue::Secret { .. } => {}
                _ => {}
            }
        }
        (request.id(), request.method(), url.to_text())
    }
    let _ = accessors;
    let _: fn(&mds::Request) -> mds::CacheRule = mds::Request::cache;
    let ttl = std::time::Duration::from_secs(60);
    match mds::CacheRule::Ttl(ttl) {
        mds::CacheRule::Ttl(value) => assert_eq!(value, ttl),
        mds::CacheRule::Off | mds::CacheRule::Forever => panic!("expected a cache TTL"),
        _ => panic!("unexpected cache rule"),
    }

    assert!(!format!("{:?}", mds::RunKey::from_bytes([7; 32])).contains('7'));
    match mds::Method::Head {
        mds::Method::Get => panic!("unexpected method"),
        other => assert_eq!(other.as_str(), "HEAD"),
    }
    let text = "0123456789abcdef".repeat(4);
    let id = mds::RequestId::parse_hex(&text).unwrap();
    assert_eq!(id.as_hex(), text);
    let error: mds::RequestIdError = mds::RequestId::parse_hex("remote").unwrap_err();
    let error: &dyn std::error::Error = &error;
    assert_eq!(
        error.to_string(),
        "a request ID is 64 lower-case hex digits"
    );
}

/// #405: a host gives the run key as 64 lower-case hex digits, the rule of a request ID.
/// The key has no text accessor and its `Debug` shows no digit. Control: the same digits
/// give the request ID of the same bytes.
#[test]
fn run_key_text_form_api_exists() {
    let parse: fn(&str) -> Result<mds::RunKey, mds::RequestIdError> = mds::RunKey::parse_hex;
    let text = "0123456789abcdef".repeat(4);
    let key = parse(&text).unwrap();
    assert!(
        !format!("{key:?}").contains("0123"),
        "a run key shows no digit"
    );
    assert_eq!(format!("{key:?}"), "RunKey(..)");
    assert!(mds::RequestId::parse_hex(&text).is_ok());
    let upper = text.to_uppercase();
    let short = text[..63].to_owned();
    let long = format!("{text}0");
    let spaced = format!(" {}", &text[1..]);
    for bad in [upper, short, long, spaced, String::new()] {
        assert_eq!(
            parse(&bad).map(|_| ()),
            Err(mds::RequestId::parse_hex("remote").unwrap_err()),
            "a run key is 64 lower-case hex digits"
        );
    }
}

/// #405: the step API is reachable from the crate root. Each step function takes the
/// options of its compile function plus the context and the state; a match on `Step`,
/// `Response` or `TransportFailure` needs a wildcard arm, as a new kind may be added.
#[test]
fn step_api_exists() {
    type Vars = Option<HashMap<String, mds::Value>>;
    type Ctx<'a> = &'a mds::FetchContext;
    type State<'a> = &'a mds::FetchState;
    type Stepped = Result<mds::Step, MdsError>;
    type VirtualStep = fn(mds::VirtualFs, &str, Vars, mds::CompileOptions, Ctx, State) -> Stepped;
    type StrStep =
        fn(&str, Option<&std::path::Path>, Vars, mds::CompileOptions, Ctx, State) -> Stepped;
    type NativeStrStep =
        fn(mds::NativeFs, &str, Option<&Path>, Vars, mds::CompileOptions, Ctx, State) -> Stepped;
    let _: NativeStrStep = mds::compile_step_str_native_fs;
    let native = |fs: mds::NativeFs,
                  entry: &std::path::Path,
                  vars: Vars,
                  opts,
                  ctx: Ctx,
                  state: State|
     -> Stepped { mds::compile_step_native_fs(fs, entry, vars, opts, ctx, state) };
    let _ = native;
    let _: VirtualStep = mds::compile_step_virtual_fs;
    let _: StrStep = mds::compile_step_str;

    let policy =
        mds::NetworkPolicy::new(vec![mds::AllowItem::parse("a.example").unwrap()]).unwrap();
    let ctx = mds::FetchContext::new(policy, mds::RunKey::from_bytes([7; 32]));
    let _: &mds::NetworkPolicy = ctx.policy();
    let state = mds::FetchState::new();
    assert!(state.is_empty());
    let id = mds::RequestId::parse_hex(&"ab".repeat(32)).unwrap();
    let response: fn(&mds::FetchState, mds::RequestId) -> Option<&mds::Response> =
        mds::FetchState::response;
    assert!(response(&state, id).is_none());
    let answer = mds::Response::http(
        200,
        vec![("x-a".into(), b"marker".to_vec())],
        b"marker".to_vec(),
    );
    let state = state.with_response(id, answer).unwrap();
    assert!(matches!(
        response(&state, id),
        Some(mds::Response::Http { status: 200, .. })
    ));
    assert_eq!(state.len(), 1);
    assert!(!format!("{state:?}").contains("marker"));
    // The raw bodies of one compile share one 200 MiB total; a host caps its reads with
    // the bytes left, and a read past its share gives the error of the total.
    let left: fn(&mds::FetchState) -> usize = mds::FetchState::body_bytes_left;
    assert_eq!(left(&state), 200 * 1024 * 1024 - "marker".len());
    let over: fn() -> MdsError = MdsError::response_bodies_exceeded;
    let err = over();
    assert!(matches!(err, MdsError::ResourceLimit { .. }), "{err:?}");
    assert_eq!(
        err.to_string(),
        "resource limit exceeded: response bodies exceed 209715200 bytes per compile"
    );
    assert_eq!(
        format!(
            "{:?}",
            mds::Response::failed(mds::TransportFailure::Timeout)
        ),
        "Failed(Timeout)"
    );
    assert_ne!(
        mds::TransportFailure::AddressRefused,
        mds::TransportFailure::Timeout
    );

    let fs = mds::VirtualFs::new(HashMap::from([(
        "main.mds".to_string(),
        "Hi!\n".to_string(),
    )]));
    let step = mds::compile_step_virtual_fs(
        fs,
        "main.mds",
        None,
        mds::CompileOptions::default(),
        &ctx,
        &mds::FetchState::new(),
    )
    .unwrap();
    let result: mds::CompileResult = match step {
        mds::Step::Done(result) => *result,
        mds::Step::Need(_) => panic!("expected a finished compile"),
        _ => panic!("unexpected step"),
    };
    let _: &[mds::RemoteInput] = &result.remote_inputs;
    for input in &result.remote_inputs {
        let _: (&str, &str, &str, &str, Option<mds::RequestId>) = (
            &input.module,
            &input.entry,
            &input.template,
            &input.origin,
            input.envelope_request_id,
        );
    }
}

#[test]
fn native_string_compile_and_read_log_apis_exist() {
    type Hash = fn(&[u8]) -> [u8; 32];
    type Digests = Vec<(String, Option<[u8; 32]>)>;
    type Stamp = Option<(Option<std::time::SystemTime>, u64)>;
    type Compile = fn(
        mds::NativeFs,
        &str,
        Option<&Path>,
        Option<HashMap<String, mds::Value>>,
        mds::CompileOptions,
    ) -> Result<mds::CompileResult, MdsError>;

    let _: Compile = mds::compile_str_native_fs;
    let _: fn(Hash) -> mds::ReadLog = mds::ReadLog::with_digest;
    let _: fn(&mds::ReadLog) -> Digests = mds::ReadLog::digests;
    let _: fn(&mds::ReadLog, &str) -> Stamp = mds::ReadLog::stamp;
}

#[test]
fn native_page_read_set_api_exists() {
    type Vars<'a> = Option<&'a HashMap<String, mds::Value>>;
    type Overlay<'a> = Option<&'a HashMap<String, String>>;
    type Preflight = (mds::PageReadSet, Result<(), MdsError>);
    type ReadSetFn = fn(mds::NativeFs, &Path, Vars<'_>, Overlay<'_>) -> Preflight;

    let _: ReadSetFn =
        |fs, path, vars, overlay| mds::page_read_set_native_fs(fs, path, vars, overlay);
    let _: fn() -> mds::PageReadSet = mds::PageReadSet::new;
    let _: fn(&mut mds::PageReadSet, &mds::PageReadSet, usize, usize) -> Result<(), MdsError> =
        mds::PageReadSet::merge_capped;
    let _: fn(mds::NativeFs, std::sync::Arc<mds::PageReadSet>) -> mds::NativeFs =
        mds::NativeFs::with_read_admission;

    let set = mds::PageReadSet::new();
    for keys in [
        set.modules().collect::<Vec<&str>>(),
        set.pages().collect(),
        set.indexes().collect(),
        set.absent_probes().collect(),
        set.failed_attempts().collect(),
    ] {
        assert!(keys.is_empty());
    }
}

/// #405: a host sender binds a secret header through the policy again before it writes
/// the header. A secret binds only for its own name and the one origin of the secret.
#[test]
fn secret_binding_api_exists() {
    let item = mds::AllowItem::parse("api.example").unwrap();
    let origin = item.origin();
    let other = mds::AllowItem::parse("other.example").unwrap().origin();
    let value = mds::SecretValue::new("planted-value".into()).unwrap();
    let policy = mds::NetworkPolicy::new(vec![item])
        .unwrap()
        .with_secret(mds::Secret::new("token", value, origin.clone()).unwrap())
        .unwrap();
    let bound: &mds::SecretValue = policy.bind_secret("token", &origin).unwrap();
    assert_eq!(bound.expose_for_send(), "planted-value");
    for (name, at) in [("token", &other), ("missing", &origin)] {
        let refusal: mds::Refusal = policy.bind_secret(name, at).unwrap_err();
        assert_eq!(refusal.layer(), mds::Layer::SecretBinding, "{name}");
    }
}

/// #405: a host sender checks the allow list and parses a URL through the core. The
/// allow-list check gives the fixed refusal of the core origin check, and a URL error is
/// fixed text that does not hold the input. A match on `UrlError` needs a wildcard arm,
/// as a new error may be added.
#[test]
fn sender_check_api_exists() {
    let policy =
        mds::NetworkPolicy::new(vec![mds::AllowItem::parse("a.example").unwrap()]).unwrap();
    let check: fn(&mds::NetworkPolicy, &mds::Origin) -> Result<(), mds::Refusal> =
        mds::NetworkPolicy::check_allow_list;
    let url: mds::CheckedUrl = mds::CheckedUrl::parse("https://a.example/x?y=1").unwrap();
    assert_eq!(url.to_text(), "https://a.example/x?y=1");
    assert!(check(&policy, &url.origin()).is_ok());
    let other = mds::CheckedUrl::parse("https://b.example/").unwrap();
    let refusal = check(&policy, &other.origin()).unwrap_err();
    assert_eq!(
        (refusal.layer(), refusal.reason()),
        (mds::Layer::AllowList, "the origin is not in the allow list")
    );

    let error: mds::UrlError = mds::CheckedUrl::parse("https://user@a.example/").unwrap_err();
    assert_eq!(error.reason(), "URL cannot contain `@`, a backslash or `#`");
    match error {
        mds::UrlError::ForbiddenChar => {}
        other => panic!("unexpected URL error: {}", other.reason()),
    }
    assert!(!format!("{error:?}").contains("user"));
    let error: &dyn std::error::Error = &error;
    assert_eq!(
        error.to_string(),
        "URL cannot contain `@`, a backslash or `#`"
    );

    match mds::TransportFailure::OriginRefused {
        mds::TransportFailure::OriginRefused => {}
        _ => panic!("unexpected failure kind"),
    }
}

/// #405: the JSON forms of the step API are reachable from the crate root: the state
/// form, the need form and the network option with the key spelling of each surface. A
/// match on `RunKeyRule` needs a wildcard arm, as a new rule may be added.
#[test]
fn wire_form_api_exists() {
    type Json = serde_json::Value;
    let from: fn(&Json) -> Result<mds::FetchState, MdsError> = mds::FetchState::from_json;
    let to: fn(&mds::FetchState) -> Json = mds::FetchState::to_json;
    let need: fn(mds::Step, &mds::FetchState) -> Json = mds::Step::to_canonical_json;
    let parse: fn(
        &Json,
        mds::NetworkKeys,
        mds::RunKeyRule,
    ) -> Result<mds::NetworkOptions, MdsError> = mds::NetworkOptions::from_json;
    let state = from(&serde_json::json!({"responses": {}})).unwrap();
    assert_eq!(to(&state), serde_json::json!({"responses": {}}));

    let hex = "0123456789abcdef".repeat(4);
    for (keys, option) in [
        (
            mds::NetworkKeys::JS,
            serde_json::json!({"allow": ["a.example"], "runKey": hex}),
        ),
        (
            mds::NetworkKeys::PYTHON,
            serde_json::json!({"allow": ["a.example"], "run_key": hex}),
        ),
    ] {
        let options = parse(&option, keys, mds::RunKeyRule::Required).unwrap();
        let _: &mds::NetworkPolicy = options.policy();
        assert!(options.run_key().is_some());
        let (policy, key): (mds::NetworkPolicy, Option<mds::RunKey>) = options.into_parts();
        let ctx = mds::FetchContext::new(policy, key.unwrap());
        let fs = mds::VirtualFs::new(HashMap::from([(
            "main.mds".to_string(),
            "Hi!\n".to_string(),
        )]));
        let step = mds::compile_step_virtual_fs(
            fs,
            "main.mds",
            None,
            mds::CompileOptions::default(),
            &ctx,
            &state,
        )
        .unwrap();
        assert_eq!(need(step, &state)["kind"], "done");
    }
    let driver = parse(
        &serde_json::json!({"allow": ["a.example"]}),
        mds::NetworkKeys::JS,
        mds::RunKeyRule::Refused,
    )
    .unwrap();
    assert!(driver.run_key().is_none());
    let _: mds::NetworkPolicy = driver.into_policy();
    match mds::RunKeyRule::Refused {
        mds::RunKeyRule::Required => panic!("unexpected rule"),
        other => assert_eq!(other, mds::RunKeyRule::Refused),
    }
}

/// #405: the effect method API is reachable from the crate root: the seven methods and
/// their names, the method grant and its errors, the repeated-build mark with its
/// separate grant, the narrower method grant, the strict origin option and the name of
/// its check, the method check
/// of a sender and its failure kind, and the method keys of the network option on each
/// surface. A match on `Method` needs a wildcard arm, as a new method may be added.
#[test]
fn effect_method_api_exists() {
    for name in ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"] {
        let method: mds::Method = mds::Method::parse(name).unwrap();
        assert_eq!(method.as_str(), name);
        assert_eq!(method.is_effect(), !matches!(name, "GET" | "HEAD"));
    }
    assert_eq!(mds::Method::parse("post"), None);
    // The method grant text names each effect method once, in the order of the method
    // grammar, and one grant takes all of them.
    let named = mds::METHOD_GRANT_GRAMMAR
        .strip_prefix("expected ")
        .unwrap()
        .split([',', ' '])
        .filter(|word| !word.is_empty() && *word != "or")
        .map(|name| mds::Method::parse(name).unwrap())
        .collect::<Vec<_>>();
    let effects =
        ["POST", "PUT", "PATCH", "DELETE", "OPTIONS"].map(|name| mds::Method::parse(name).unwrap());
    assert_eq!(named, effects);
    assert!(
        mds::NetworkPolicy::new(vec![mds::AllowItem::parse("a.example").unwrap()])
            .unwrap()
            .with_methods(named)
            .is_ok()
    );
    match mds::Method::Options {
        mds::Method::Get | mds::Method::Head => panic!("unexpected method"),
        mds::Method::Post | mds::Method::Put | mds::Method::Patch | mds::Method::Delete => {
            panic!("unexpected method")
        }
        other => assert_eq!(other.as_str(), "OPTIONS"),
    }

    type Policy = mds::NetworkPolicy;
    let grant: fn(Policy, Vec<mds::Method>) -> Result<Policy, mds::PolicyError> =
        Policy::with_methods;
    let mark: fn(Policy, bool) -> Policy = Policy::for_repeated_build;
    let strict: fn(Policy, bool) -> Policy = Policy::with_strict_origins;
    let narrow: fn(&Policy, Vec<mds::Method>) -> Result<Policy, mds::NarrowError> =
        Policy::narrow_methods;
    let check: fn(&Policy, mds::Method) -> Result<(), mds::Refusal> = Policy::check_method;
    let repeated: fn(&Policy) -> bool = Policy::is_repeated_build;

    let base = || Policy::new(vec![mds::AllowItem::parse("a.example").unwrap()]).unwrap();
    let six = vec![
        mds::Method::Post,
        mds::Method::Put,
        mds::Method::Patch,
        mds::Method::Delete,
        mds::Method::Options,
        mds::Method::Get,
    ];
    for (methods, error) in [
        (six, mds::PolicyError::TooManyMethods),
        (
            vec![mds::Method::Head],
            mds::PolicyError::MethodNeedsNoGrant,
        ),
        (
            vec![mds::Method::Post, mds::Method::Post],
            mds::PolicyError::DuplicateMethod,
        ),
    ] {
        assert_eq!(grant(base(), methods).unwrap_err(), error);
    }
    let policy = strict(grant(base(), vec![mds::Method::Post]).unwrap(), true);
    assert!(check(&policy, mds::Method::Post).is_ok());
    assert!(check(&policy, mds::Method::Get).is_ok());
    let refusal = check(&policy, mds::Method::Put).unwrap_err();
    assert_eq!(refusal.layer(), mds::Layer::Method);
    let refusal = check(&mark(policy.clone(), false), mds::Method::Post).unwrap_err();
    assert_eq!(refusal.layer(), mds::Layer::RepeatedBuild);
    assert_eq!(refusal.layer().name(), "repeated-build");
    assert!(check(&mark(policy.clone(), true), mds::Method::Post).is_ok());
    assert!(!repeated(&policy));
    for allow_methods in [false, true] {
        assert!(repeated(&mark(policy.clone(), allow_methods)));
    }
    assert_eq!(mds::Layer::ReferenceOrigin.name(), "reference-origin");
    assert_eq!(
        narrow(&policy, vec![mds::Method::Put]).unwrap_err(),
        mds::NarrowError::MethodNotAllowed { index: 0 }
    );
    assert!(narrow(&policy, Vec::new()).is_ok());

    match mds::TransportFailure::MethodRefused {
        mds::TransportFailure::MethodRefused => {}
        _ => panic!("unexpected failure kind"),
    }

    let parse = |option: serde_json::Value, keys| {
        mds::NetworkOptions::from_json(&option, keys, mds::RunKeyRule::Refused)
    };
    let js = parse(
        serde_json::json!({"allow": ["a.example"], "allowMethods": ["POST"], "repeatedBuild": true, "allowRepeatedMethods": true, "strictOrigins": true}),
        mds::NetworkKeys::JS,
    )
    .unwrap();
    assert!(js.policy().check_method(mds::Method::Post).is_ok());
    let python = parse(
        serde_json::json!({"allow": ["a.example"], "allow_methods": ["POST"], "strict_origins": true}),
        mds::NetworkKeys::PYTHON,
    )
    .unwrap();
    assert!(python.policy().check_method(mds::Method::Post).is_ok());
    let err = parse(
        serde_json::json!({"allow": ["a.example"], "repeated_build": true}),
        mds::NetworkKeys::PYTHON,
    )
    .unwrap_err();
    assert_eq!(err.serialize().code, "mds::invalid_options");
}
