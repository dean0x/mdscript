use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use mds::{
    check_marker_agreement, check_module_type, compile_str, compile_virtual, ModuleCache,
    ModuleRef, Value,
};

const PAGE: &str =
    "---\ntype: Rule\ntitle: Approve\n---\n@if x:\n@import \"./absent.mds\"\n{{x}}\n";
const ALIAS: &str = "@import \"./note.md\" as note\n";
const MODULE: &str = "---\ntype: mds\n---\nModule.\n";
const MODULE_FORMS: &[&str] = &[
    "@import \"./note.md\"\n",
    "@import {prompt} from \"./note.md\"\n",
    "@export get from \"./note.md\"\n",
    "@export * from \"./note.md\"\n",
    "---\nimports: [{path: ./note.md}]\n---\n",
    "---\nimports: [{path: ./note.md, as: note}]\n---\n",
    "---\nimports: [{path: ./note.md, names: [prompt]}]\n---\n",
    "@extends \"./note.md\"\n",
];

fn files<const N: usize>(items: [(&str, &str); N]) -> HashMap<String, String> {
    items
        .map(|(key, text)| (key.to_owned(), text.to_owned()))
        .into()
}

#[test]
fn page_alias_renders_literal_body_with_data_preflight() {
    let main = format!(
        "---\ndata: {{local: ./local.yaml}}\n---\n{ALIAS}{{{{local}}}} {{{{note.meta.title}}}}\n{{{{note.body}}}}"
    );
    let expected = "Local Approve\n@if x:\n@import \"./absent.mds\"\n{{x}}\n";
    let inputs = [
        ("main.mds", main.as_str()),
        ("note.md", PAGE),
        ("local.yaml", "Local"),
    ];
    let virtual_output = compile_virtual(files(inputs), "main.mds", None)
        .unwrap()
        .into_markdown()
        .unwrap();
    assert_eq!(virtual_output, expected);

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".mdsroot"), "").unwrap();
    for (key, text) in inputs {
        fs::write(dir.path().join(key), text).unwrap();
    }
    let entry = dir.path().join("main.mds");
    let native_output = mds::compile(&entry, None).unwrap().into_markdown().unwrap();
    assert_eq!(native_output, expected);

    let module = dir.path().join("note.mds");
    fs::write(&module, PAGE.split_once("title: Approve\n---\n").unwrap().1).unwrap();
    fs::write(&entry, main.replace("note.md", "note.mds")).unwrap();
    assert_eq!(
        mds::compile(&entry, None).unwrap_err().serialize().code,
        "mds::syntax"
    );
}

#[test]
fn dependencies_list_modules_then_data_then_page_reads_once() {
    let inputs = files([
        (
            "main.mds",
            "---\ndata: {item: ./item.json}\n---\n@import \"./z.mds\" as z\n@import \"./a.mds\" as a\n{{item}}",
        ),
        ("z.mds", "@import \"./k/rules/second.md\" as note\n{{note.id}}"),
        (
            "a.mds",
            "@import \"./k/rules/second.md\" as note\n@import \"./a/first.md\" as first\n{{note.id}} {{first.id}}",
        ),
        ("item.json", "7"),
        ("k/rules/second.md", PAGE),
        ("k/rules/index.md", "No bundle marker.\n"),
        ("k/index.md", "---\n"),
        ("a/first.md", "---\ntype: Guide\nstatus: review\n---\n"),
    ]);
    let result = compile_virtual(inputs, "main.mds", None).unwrap();
    assert_eq!(
        result.dependencies,
        [
            "z.mds",
            "a.mds",
            "item.json",
            "k/rules/second.md",
            "k/rules/index.md",
            "k/index.md",
            "a/first.md",
        ]
    );
    assert_eq!(
        result.to_canonical_json()["pages"],
        serde_json::json!([
            {"path": "k/rules/second.md", "id": "rules/second", "type": "Rule", "status": "stable"},
            {"path": "a/first.md", "id": "a/first", "type": "Guide", "status": "review"},
        ])
    );
}

#[test]
fn an_index_that_is_also_a_module_is_listed_only_with_modules() {
    let inputs = files([
        (
            "main.mds",
            "@import \"./index.md\" as index\n@import \"./note.md\" as note\n{{note.id}}",
        ),
        ("index.md", MODULE),
        ("note.md", PAGE),
    ]);
    let result = compile_virtual(inputs, "main.mds", None).unwrap();
    assert_eq!(result.dependencies, ["index.md", "note.md"]);
}

#[test]
fn native_pages_keep_read_log_keys_and_watch_only_absent_probes() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("k/rules")).unwrap();
    let source = "@import \"./k/rules/note.md\" as note\n{{note.id}}";
    for (key, text) in [
        (".mdsroot", ""),
        ("k/index.md", "---\n"),
        ("k/rules/note.md", PAGE),
    ] {
        fs::write(dir.path().join(key), text).unwrap();
    }
    let log = std::sync::Arc::new(mds::ReadLog::with_digest(|_| [0; 32]));
    let result = mds::compile_str_native_fs(
        mds::NativeFs::new().with_read_log(log.clone()),
        source,
        Some(dir.path()),
        None,
        mds::CompileOptions::default(),
    )
    .unwrap();
    let [page] = result.pages.as_slice() else {
        panic!("expected one record for the page, not the index");
    };
    let rules = dir.path().canonicalize().unwrap().join("k").join("rules");
    let key = rules.join("note.md");
    let probe = rules.join("index.md");
    assert_eq!(page.path, result.dependencies[0]);
    assert_eq!(page.path, mds::display_native_path(&key).to_str().unwrap());
    assert_eq!(page.id, "rules/note");
    assert_eq!(page.read_key(), key.to_str().unwrap());
    assert!(log
        .digests()
        .contains(&(page.read_key().to_owned(), Some([0; 32]))));
    assert_eq!(
        result.watch_paths,
        [mds::display_native_path(&probe).to_str().unwrap()]
    );
}

fn native_project(items: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".mdsroot"), "").unwrap();
    for (key, text) in items {
        let path = dir.path().join(key);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    dir
}

fn native_key(dir: &Path, path: &str) -> String {
    dir.canonicalize()
        .unwrap()
        .join(path.replace('/', std::path::MAIN_SEPARATOR_STR))
        .into_os_string()
        .into_string()
        .unwrap()
}

#[test]
fn read_set_walks_the_graph_without_binding_data_or_evaluating() {
    let dir = native_project(&[
        (
            "main.mds",
            "---\ndata:\n  local: ./local.json\n  remote: {url: 'https://example.test/'}\n---\n@import \"./part.mds\" as part\n{{undefined}}",
        ),
        ("part.mds", "@import \"./k/sub/a.md\" as a\n"),
        ("k/sub/a.md", PAGE),
        ("k/index.md", "---\n"),
        ("local.json", "not JSON"),
    ]);
    let root = dir.path();
    let log = Arc::new(mds::ReadLog::new());
    let (set, result) = mds::page_read_set_native_fs(
        mds::NativeFs::new().with_read_log(Arc::clone(&log)),
        root.join("main.mds"),
        None,
        None,
    );
    result.unwrap();
    assert!(set
        .modules()
        .eq([native_key(root, "main.mds"), native_key(root, "part.mds")]));
    assert!(set.pages().eq([native_key(root, "k/sub/a.md")]));
    assert!(set.indexes().eq([native_key(root, "k/index.md")]));
    assert!(set.absent_probes().eq([native_key(root, "k/sub/index.md")]));
    assert!(set.failed_attempts().next().is_none());
    assert!(log.stamp(&native_key(root, "k/sub/a.md")).is_some());
    assert!(log.stamp(&native_key(root, "local.json")).is_none());
}

#[test]
fn read_set_keeps_completed_reads_and_the_last_failed_lookup() {
    let dir = native_project(&[
        (
            "main.mds",
            "@import \"./note.md\" as note\n@import \"./missing.mds\"\n",
        ),
        ("note.md", PAGE),
    ]);
    let root = dir.path();
    let (set, result) =
        mds::page_read_set_native_fs(mds::NativeFs::new(), root.join("main.mds"), None, None);
    assert_eq!(result.unwrap_err().serialize().code, "mds::file_not_found");
    assert!(set.pages().eq([native_key(root, "note.md")]));
    assert!(set.absent_probes().eq([native_key(root, "index.md")]));
    assert!(set.failed_attempts().eq([native_key(root, "missing.mds")]));
}

#[test]
fn read_set_proof_uses_held_entry_import_and_index_texts() {
    let dir = native_project(&[
        ("main.md", "old root"),
        ("k/index.md", "old index without a fence"),
        ("k/sub/note.md", PAGE),
    ]);
    let root = dir.path();
    let overlay = files([
        (
            &native_key(root, "main.md"),
            "---\ntype: mds\n---\n@import \"./k/index.md\" as part\n",
        ),
        (
            &native_key(root, "k/index.md"),
            "---\ntype: mds\n---\n@import \"./sub/note.md\" as note\n",
        ),
    ]);
    let log = Arc::new(mds::ReadLog::new());
    let (set, result) = mds::page_read_set_native_fs(
        mds::NativeFs::new().with_read_log(Arc::clone(&log)),
        root.join("main.md"),
        None,
        Some(&overlay),
    );
    result.unwrap();
    assert!(set
        .modules()
        .eq([native_key(root, "main.md"), native_key(root, "k/index.md")]));
    assert!(set.pages().eq([native_key(root, "k/sub/note.md")]));
    assert!(set.indexes().eq([native_key(root, "k/index.md")]));
    assert!(set.absent_probes().eq([native_key(root, "k/sub/index.md")]));
    assert!(log.stamp(&native_key(root, "k/sub/note.md")).is_some());
    assert!(log.stamp(&native_key(root, "main.md")).is_none());
    assert!(log.stamp(&native_key(root, "k/index.md")).is_none());
}

#[test]
fn read_set_proof_rejects_a_held_entry_with_no_module_marker() {
    let dir = native_project(&[("main.md", MODULE)]);
    let root = dir.path();
    let overlay = files([(&native_key(root, "main.md"), PAGE)]);
    let (_, result) = mds::page_read_set_native_fs(
        mds::NativeFs::new(),
        root.join("main.md"),
        None,
        Some(&overlay),
    );
    assert_eq!(result.unwrap_err().serialize().code, "mds::not_mds");
}

#[test]
fn read_set_keeps_a_failed_read_separate_from_admitted_inputs() {
    let dir = native_project(&[("main.mds", ALIAS)]);
    let root = dir.path();
    fs::write(root.join("note.md"), [0xff]).unwrap();
    let (set, result) =
        mds::page_read_set_native_fs(mds::NativeFs::new(), root.join("main.mds"), None, None);
    assert_eq!(result.unwrap_err().serialize().code, "mds::io");
    assert!(set.modules().eq([native_key(root, "main.mds")]));
    assert!(set.pages().next().is_none());
    assert!(set.failed_attempts().eq([native_key(root, "note.md")]));

    fs::write(root.join("note.md"), PAGE).unwrap();
    let fs = mds::NativeFs::new().with_read_admission(Arc::new(set));
    let err = mds::compile_native_fs(fs, root.join("main.mds"), None, Default::default())
        .unwrap_err()
        .serialize();
    assert_eq!(err.code, "mds::io");
    assert!(err.message.contains("the read set changed during the run"));
}

#[test]
fn read_set_merge_checks_both_caps_and_counts_shared_paths_once() {
    let dir = native_project(&[
        ("main.mds", "@import \"./index.md\" as index\n"),
        ("index.md", MODULE),
        ("note.md", PAGE),
    ]);
    let root = dir.path();
    let entry = root.join("main.mds");
    let (modules, result) = mds::page_read_set_native_fs(mds::NativeFs::new(), &entry, None, None);
    result.unwrap();
    fs::write(&entry, ALIAS).unwrap();
    let (pages, result) = mds::page_read_set_native_fs(mds::NativeFs::new(), &entry, None, None);
    result.unwrap();
    let bytes = ["main.mds", "index.md", "note.md"]
        .map(|path| native_key(root, path).len())
        .iter()
        .sum::<usize>();
    for (paths, limit) in [(2, bytes), (3, bytes - 1), (3, bytes)] {
        let mut union = mds::PageReadSet::new();
        union.merge_capped(&modules, paths, limit).unwrap();
        let result = union.merge_capped(&pages, paths, limit);
        if paths == 3 && limit == bytes {
            result.unwrap();
            union.merge_capped(&pages, paths, limit).unwrap();
            assert!(union.pages().eq([native_key(root, "note.md")]));
            assert!(union.indexes().eq([native_key(root, "index.md")]));
        } else {
            assert_eq!(result.unwrap_err().serialize().code, "mds::resource_limit");
            assert!(union.pages().next().is_none());
            assert!(union.indexes().next().is_none());
        }
    }
}

#[test]
fn admission_refuses_new_modules_pages_and_indexes_before_their_read() {
    for (key, replacement, contents) in [
        (
            "extra.mds",
            "@import \"./extra.mds\" as extra\n",
            "Ordinary module.",
        ),
        ("extra.md", "@import \"./extra.md\" as extra\n", PAGE),
        ("index.md", ALIAS, "---\n"),
    ] {
        let dir = native_project(&[("main.mds", ALIAS), ("note.md", PAGE)]);
        let root = dir.path();
        let entry = root.join("main.mds");
        let (set, result) = mds::page_read_set_native_fs(mds::NativeFs::new(), &entry, None, None);
        result.unwrap();
        fs::write(root.join(key), contents).unwrap();
        fs::write(&entry, replacement).unwrap();
        let log = Arc::new(mds::ReadLog::new());
        let fs = mds::NativeFs::new().with_read_log(Arc::clone(&log));
        let err = mds::compile_native_fs(
            fs.with_read_admission(Arc::new(set)),
            &entry,
            None,
            Default::default(),
        )
        .unwrap_err()
        .serialize();
        assert_eq!(err.code, "mds::io");
        assert!(err.message.contains("the read set changed during the run"));
        assert!(err.message.contains(key));
        assert!(
            log.stamp(&native_key(root, key)).is_none(),
            "read {key} before refusal"
        );
        mds::compile_native_fs(
            mds::NativeFs::new().with_read_log(Arc::clone(&log)),
            &entry,
            None,
            Default::default(),
        )
        .unwrap();
        assert!(
            log.stamp(&native_key(root, key)).is_some(),
            "control must read {key}"
        );
    }
}

#[test]
fn admission_allows_proved_reads_and_leaves_data_reads_unchanged() {
    let dir = native_project(&[
        ("main.mds", "---\ndata: {local: ./local.json}\n---\n@import \"./note.md\" as note\n{{local}} {{note.type}}"),
        ("local.json", "true"),
        ("index.md", "---\n"),
        ("note.md", PAGE),
    ]);
    let entry = dir.path().join("main.mds");
    let (set, result) = mds::page_read_set_native_fs(mds::NativeFs::new(), &entry, None, None);
    result.unwrap();
    let fs = mds::NativeFs::new().with_read_admission(Arc::new(set));
    let result = mds::compile_native_fs(fs, &entry, None, Default::default()).unwrap();
    assert_eq!(result.into_markdown().unwrap(), "true Rule\n");
}

#[test]
fn page_alias_keeps_the_okf_appendix_body_with_data_preflight() {
    // Body from Appendix A of OKF v0.2 by Google, Apache-2.0.
    // https://github.com/GoogleCloudPlatform/open-knowledge-format/blob/8a8ff87bfd3847c34c9ddd4fbfd9296be2aee4a3/SPEC.md#appendix-a-worked-example-an-income-statement
    let page = include_str!("fixtures/okf/appendix-a-revenue.md");
    let expected_body = page.split_once("\n---\n").unwrap().1;
    let main =
        format!("---\ndata: {{local: ./local.json}}\n---\n{ALIAS}{{{{local}}}}{{{{note.body}}}}");
    let inputs = files([
        ("main.mds", &main),
        ("note.md", page),
        ("local.json", "true"),
    ]);
    let output = compile_virtual(inputs, "main.mds", None)
        .unwrap()
        .into_markdown()
        .unwrap();
    assert_eq!(output, format!("true{expected_body}"));
}

#[test]
fn native_walk_follows_import_text_only_in_modules() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.mds");
    let note = dir.path().join("note.md");
    fs::write(dir.path().join(".mdsroot"), "").unwrap();
    fs::write(&entry, format!("{ALIAS}{{{{note.body}}}}")).unwrap();
    let body = "@import \"./absent.mds\"\n";
    fs::write(&note, format!("---\ntype: Rule\n---\n{body}")).unwrap();
    assert_eq!(
        mds::compile(&entry, None).unwrap().into_markdown().unwrap(),
        body
    );
    fs::write(&note, format!("---\ntype: mds\n---\n{body}")).unwrap();
    assert_eq!(
        mds::compile(&entry, None).unwrap_err().serialize().code,
        "mds::file_not_found"
    );
}

#[test]
fn page_inputs_do_not_count_as_modules_and_stop_at_the_page_file_cap() {
    for count in [1_024, 1_025] {
        let mut main = String::new();
        let mut inputs = HashMap::new();
        for i in 0..count {
            use std::fmt::Write;
            writeln!(main, "@import \"./note{i}.md\" as note{i}").unwrap();
            inputs.insert(format!("note{i}.md"), PAGE.to_owned());
        }
        main.push_str("{{note1023.meta.title}}\n");
        inputs.insert("main.mds".to_owned(), main);
        let result = compile_virtual(inputs, "main.mds", None);
        if count == 1_024 {
            assert_eq!(result.unwrap().into_markdown().unwrap(), "Approve\n");
        } else {
            let err = result.unwrap_err().serialize();
            assert_eq!(err.code, "mds::resource_limit");
            assert!(err.message.contains("too many OKF page inputs"));
        }
    }
}

#[test]
fn page_input_bytes_stop_at_the_compile_cap() {
    let header = "---\ntype: Rule\n---\n";
    let chunk = 8 * 1024 * 1024;
    let full = format!("{header}{}", "a".repeat(chunk - header.len()));
    let main = "@import \"./a.md\" as a\n@import \"./b.md\" as b\n@import \"./c.md\" as c\n@import \"./d.md\" as d\n{{d.type}}\n";
    for last in [&full, &format!("{full}b")] {
        let result = compile_virtual(
            files([
                ("main.mds", main),
                ("a.md", &full),
                ("b.md", &full),
                ("c.md", &full),
                ("d.md", last),
            ]),
            "main.mds",
            None,
        );
        if last.len() == chunk {
            assert_eq!(result.unwrap().into_markdown().unwrap(), "Rule\n");
        } else {
            let err = result.unwrap_err().serialize();
            assert_eq!(err.code, "mds::resource_limit");
            assert!(err.message.contains("OKF page inputs exceed"));
        }
    }
}

fn compile_page_markdown(main: &str, page: &str) -> Result<String, mds::MdsError> {
    compile_virtual(
        files([("main.md", main), ("note.md", page)]),
        "main.md",
        None,
    )?
    .into_markdown()
}

#[test]
fn final_markdown_refuses_a_module_header_from_a_page_body() {
    let main = format!("{ALIAS}{{{{note.body}}}}\n");
    let page_header = "---\ntype: Rule\n---\n";
    for (body, is_module) in [
        ("Plain text.\n", false),
        ("---\r\ntype: mds\r\n---\r\nText.\r\n", true),
    ] {
        let page = format!("{page_header}{body}");
        let result = compile_virtual(
            files([("main.mds", &main), ("note.md", &page)]),
            "main.mds",
            None,
        );
        if is_module {
            assert_eq!(result.unwrap_err().serialize().code, "mds::data");
        } else {
            assert_eq!(result.unwrap().into_markdown().unwrap(), body);
        }
    }
}

#[test]
fn final_markdown_checks_the_result_after_stripping_the_template_marker() {
    let main = format!("---\ntype: mds\n---\n{ALIAS}");
    let control = format!("{main}Plain text.\n");
    assert_eq!(
        compile_page_markdown(&control, PAGE).unwrap(),
        "Plain text.\n"
    );
    let marked = format!("{main}{MODULE}");
    assert_eq!(
        compile_page_markdown(&marked, PAGE)
            .unwrap_err()
            .serialize()
            .code,
        "mds::data"
    );
}

#[test]
fn final_markdown_checks_a_rendered_header_after_the_import_line() {
    let main = format!("{ALIAS}---\ntype: Rule\ntitle: {{{{note.meta.title}}}}\n---\n");
    for (title, is_module) in [("x", false), (r"x\ntype: mds", true)] {
        let page = format!("---\ntype: Rule\ntitle: \"{title}\"\n---\n");
        let result = compile_virtual(
            files([("main.mds", &main), ("note.md", &page)]),
            "main.mds",
            None,
        );
        if is_module {
            assert_eq!(result.unwrap_err().serialize().code, "mds::data");
        } else {
            assert_eq!(
                result.unwrap().into_markdown().unwrap(),
                "---\ntype: Rule\ntitle: x\n---\n"
            );
        }
    }
}

#[test]
fn module_only_edges_refuse_pages_before_parsing_the_body() {
    for main in MODULE_FORMS {
        let inputs = || files([("main.mds", main), ("note.md", PAGE)]);
        let with_walk = compile_virtual(inputs(), "main.mds", None).unwrap_err();
        let without_walk = ModuleCache::virtual_fs(inputs())
            .resolve_virtual_intrinsic("main.mds", &HashMap::new(), &mut Vec::new())
            .unwrap_err();
        for err in [with_walk, without_walk] {
            let err = err.serialize();
            assert_eq!(err.code, "mds::import", "{main}: {err:?}");
            assert_eq!(
                err.help.as_deref(),
                Some("a page is data; use @import \"<path>\" as <name>")
            );
        }
    }
}

#[test]
fn including_a_page_alias_reports_the_include_site() {
    let main = format!("{ALIAS}@include note\n");
    let inputs = || files([("main.mds", main.as_str()), ("note.md", PAGE)]);
    let err = compile_virtual(inputs(), "main.mds", None).unwrap_err();
    let without_walk = ModuleCache::virtual_fs(inputs())
        .resolve_virtual_intrinsic("main.mds", &HashMap::new(), &mut Vec::new())
        .unwrap_err();
    let check = mds::check_virtual(inputs(), "main.mds", None).unwrap_err();
    let lint =
        mds::lint_virtual(inputs(), "main.mds", None, &mds::LintConfig::default()).unwrap_err();
    for err in [err, without_walk, check, lint] {
        let err = err.serialize();
        assert_eq!(err.code, "mds::import");
        assert_eq!(
            err.help.as_deref(),
            Some("a page is data; use @import \"<path>\" as <name>")
        );
        assert_eq!(err.span.unwrap().line, Some(2));
    }
    let module = compile_virtual(
        files([("main.mds", &main), ("note.md", MODULE)]),
        "main.mds",
        None,
    )
    .unwrap()
    .into_markdown()
    .unwrap();
    assert_eq!(module, "Module.\n");
}

#[test]
fn lint_counts_page_member_access_without_reading_data_files() {
    let head = format!("---\ndata: {{local: ./absent.json}}\n---\n{ALIAS}");
    let config = mds::LintConfig::default();
    for (body, expected) in [("{{note.meta.title}}\n", 0), ("Plain text.\n", 1)] {
        let main = format!("{head}{body}");
        let result = mds::lint_virtual(
            files([("main.mds", &main), ("note.md", PAGE)]),
            "main.mds",
            None,
            &config,
        )
        .unwrap();
        let unused: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|diag| diag.rule == "unused-import")
            .collect();
        assert_eq!(unused.len(), expected, "{main}: {unused:?}");
        if let Some(diag) = unused.first() {
            assert!(diag.message.contains("'note'"));
            assert!(diag.help.as_deref().unwrap().contains("alias.body"));
        }
        assert!(result
            .diagnostics
            .iter()
            .any(|diag| diag.rule == "unused-variable"));
    }
}

#[test]
fn native_and_string_lint_use_the_resolved_alias_kind() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.mds");
    let main = format!("{ALIAS}{{{{note.body}}}}\n");
    fs::write(dir.path().join(".mdsroot"), "").unwrap();
    fs::write(dir.path().join("note.md"), PAGE).unwrap();
    fs::write(&entry, &main).unwrap();
    let config = mds::LintConfig::default();
    let native = mds::lint(&entry, None, &config).unwrap();
    let named = mds::lint_str_named(&main, Some(dir.path()), None, &config, "main.mds").unwrap();
    assert!(native.diagnostics.is_empty(), "{:?}", native.diagnostics);
    assert_eq!(native.to_canonical_json(), named.to_canonical_json());
}

#[test]
fn missing_alias_target_keeps_the_lookup_code_and_import_line() {
    let main = format!("# Title\n{ALIAS}");
    let err = compile_virtual(files([("main.mds", &main)]), "main.mds", None)
        .unwrap_err()
        .serialize();
    assert_eq!(err.code, "mds::module_not_found");
    assert_eq!(err.span.unwrap().line, Some(2));

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".mdsroot"), "").unwrap();
    let entry = dir.path().join("main.mds");
    fs::write(&entry, &main).unwrap();
    let err = mds::compile(&entry, None).unwrap_err().serialize();
    assert_eq!(err.code, "mds::file_not_found");
    assert_eq!(err.span.unwrap().line, Some(2));
}

#[test]
fn index_and_log_are_not_pages() {
    for name in ["index.md", "log.md"] {
        for prefix in ["", ALIAS] {
            let main = format!("{prefix}@import \"./{name}\" as other\n");
            let err = compile_virtual(
                files([("main.mds", &main), ("note.md", PAGE), (name, PAGE)]),
                "main.mds",
                None,
            )
            .unwrap_err()
            .serialize();
            assert_eq!(err.code, "mds::import");
            assert!(err.message.contains("index.md and log.md are not pages"));
        }
    }
}

#[test]
fn malformed_page_shapes_report_a_fixed_reason_at_the_import() {
    let bom = char::from_u32(0xfeff).unwrap();
    let leading_bom = format!("{bom}{PAGE}");
    for (source, reason) in [
        ("Text\n", "missing opening frontmatter fence"),
        (&leading_bom, "missing opening frontmatter fence"),
        ("---\ntype: Rule\n", "unclosed frontmatter"),
        ("---\n- Rule\n---\n", "frontmatter must be a mapping"),
        ("---\nRule\n---\n", "frontmatter must be a mapping"),
        ("---\ntype: ''\n---\n", "type must be a non-empty string"),
        ("---\ntype: null\n---\n", "type must be a non-empty string"),
        ("---\ntype: 3\n---\n", "type must be a non-empty string"),
    ] {
        let err = compile_virtual(
            files([("main.mds", ALIAS), ("note.md", source)]),
            "main.mds",
            None,
        )
        .unwrap_err()
        .serialize();
        assert_eq!(err.code, "mds::import");
        assert!(err.message.contains("note.md is not an OKF page:"));
        assert!(err.message.contains(reason));
        assert_eq!(err.span.unwrap().line, Some(1));
    }
}

#[test]
fn a_marked_markdown_module_keeps_module_imports_and_runtime_variables() {
    let runtime = Some(HashMap::from([(
        "note".to_owned(),
        Value::String("Runtime.".to_owned()),
    )]));
    let main = format!("{ALIAS}{{{{note}}}}\n@include note\n");
    let output = compile_virtual(
        files([("main.mds", &main), ("note.md", MODULE)]),
        "main.mds",
        runtime.clone(),
    )
    .unwrap()
    .into_markdown()
    .unwrap();
    assert_eq!(output, "Runtime.\nModule.\n");
    let err = compile_virtual(
        files([("main.mds", ALIAS), ("note.md", PAGE)]),
        "main.mds",
        runtime,
    )
    .unwrap_err()
    .serialize();
    assert_eq!(err.code, "mds::name_collision");
    for form in &MODULE_FORMS[..2] {
        let main = format!("{form}{{{{prompt}}}}\n");
        let output = compile_virtual(
            files([("main.mds", &main), ("note.md", MODULE)]),
            "main.mds",
            None,
        )
        .unwrap()
        .into_markdown()
        .unwrap();
        assert_eq!(output, "Module.\n");
    }
}

#[test]
fn page_entry_remains_not_mds() {
    let err = compile_virtual(files([("note.md", PAGE)]), "note.md", None)
        .unwrap_err()
        .serialize();
    assert_eq!(err.code, "mds::not_mds");
}

#[test]
fn every_compile_edge_checks_marker_agreement() {
    for header in [
        "---\ntype: mds # note\n---\n",
        "---\ntitle: \"first line\ntype: mds\nlast line\"\ntype: Rule\n---\n",
    ] {
        let source = format!("{header}@if x:\n@import \"./absent.mds\"\n");
        for main in MODULE_FORMS.iter().copied().chain([ALIAS]) {
            let err = compile_virtual(
                files([("main.mds", main), ("note.md", &source)]),
                "main.mds",
                None,
            )
            .unwrap_err()
            .serialize();
            assert_eq!(err.code, "mds::import", "{main}: {err:?}");
            assert!(err.message.contains("ambiguous module marker"));
        }
        let err = compile_virtual(files([("note.md", &source)]), "note.md", None)
            .unwrap_err()
            .serialize();
        assert_eq!(err.code, "mds::import");
        assert!(err.message.contains("ambiguous module marker"));
    }
}

#[test]
fn page_alias_rejects_names_already_claimed_in_the_same_scope() {
    for main in [
        "@import \"./note.md\" as type\n".to_owned(),
        format!("---\nnote: null\n---\n{ALIAS}"),
        format!("---\ndata:\n  note: ./absent.json\n---\n{ALIAS}"),
        format!("@define note():\nText.\n@end\n{ALIAS}"),
        format!("{ALIAS}@define note():\nText.\n@end\n"),
        format!("{ALIAS}{ALIAS}"),
        format!("@import \"./part.mds\" as note\n{ALIAS}"),
        format!("{ALIAS}@import \"./part.mds\" as note\n"),
        format!("{ALIAS}@import {{note}} from \"./part.mds\"\n"),
    ] {
        let err = ModuleCache::virtual_fs(files([
            ("main.mds", &main),
            ("note.md", PAGE),
            ("part.mds", "@define note():\nText.\n@end\n"),
        ]))
        .resolve_key("main.mds", &HashMap::new(), &mut Vec::new())
        .unwrap_err()
        .serialize();
        assert_eq!(err.code, "mds::name_collision", "{main}: {err:?}");
    }
}

#[test]
fn page_diagnostics_report_the_import_site_without_page_text() {
    let main = "@import \"./part.mds\" as part\n";
    let part = format!("One.\nTwo.\n{ALIAS}");
    let marker = "fixture-text-must-not-appear";
    for (page, code, detail) in [
        (
            format!("---\ntype: Rule\ntitle: [{marker}\n---\n"),
            "mds::yaml",
            "note.md",
        ),
        (
            format!("---\ntype: Rule\nnotes: [{{1: {marker}}}]\n---\n"),
            "mds::yaml",
            "mapping key",
        ),
        (
            format!("---\ntype: Rule\n---\n{marker}{}\n", char::from(27)),
            "mds::data",
            "body",
        ),
    ] {
        let err = compile_virtual(
            files([("main.mds", main), ("part.mds", &part), ("note.md", &page)]),
            "main.mds",
            None,
        )
        .unwrap_err();
        let serialized = err.serialize();
        assert!(!serialized.message.contains(marker));
        assert!(!format!("{err:?}").contains(marker));
        assert_eq!(serialized.code, code);
        assert!(serialized.message.contains("note.md"));
        assert!(serialized.message.contains(detail));
        assert_eq!(serialized.span.unwrap().line, Some(3));
    }
}

#[test]
fn page_members_cannot_supply_message_roles() {
    let page = "---\ntype: Rule\nrole: user\n---\n";
    for role in ["user", "{{note.meta.role}}"] {
        let main = format!("{ALIAS}@message {role}:\nContent.\n@end\n");
        let result = ModuleCache::virtual_fs(files([("note.md", page)])).resolve_source_intrinsic(
            &main,
            "",
            &HashMap::new(),
            &mut Vec::new(),
        );
        if role == "user" {
            assert!(result.is_ok());
        } else {
            assert_eq!(result.unwrap_err().serialize().code, "mds::data");
        }
    }
}

#[test]
fn marker_checks_disagree_in_both_directions() {
    let typed = "./note\t.md";
    let module = ModuleRef::keyed("/project/note.md").typed(typed);
    let escaped = mds::escape_path_for_message(typed);
    let hidden = "---\ntitle: \"first line\ntype: mds\nlast line\"\ntype: Rule\n---\n";
    let commented = "---\ntype: mds # note\n---\n";
    assert!(check_module_type(module, hidden).is_ok());
    assert!(check_module_type(module, commented).is_err());
    for source in [hidden, commented] {
        let err = check_marker_agreement(module, source)
            .unwrap_err()
            .serialize();
        assert_eq!(err.code, "mds::import");
        assert!(err.message.contains("ambiguous module marker"));
        assert!(err.message.contains(escaped.as_ref()));
        assert!(!err.message.contains(module.key));
    }
}

#[test]
fn matching_markers_pass_and_mds_keys_skip_the_check() {
    let module = ModuleRef::keyed("/project/note.md").typed("note.mds");
    for source in ["---\r\ntype: mds\r\n---\r\n", "---\ntype: Rule\n---\n"] {
        assert!(check_marker_agreement(module, source).is_ok());
    }
    let module = ModuleRef::keyed("/project/note.mds").typed("note.md");
    assert!(check_marker_agreement(module, "---\ntype: mds # note\n---\n").is_ok());
}

#[test]
fn broken_module_header_returns_its_yaml_error_before_any_body_scan() {
    let module = ModuleRef::keyed("/project/note.md").typed("./note.md");
    let header = "---\ntype: mds\ntitle: [unclosed\n---\n";
    let expected = compile_str(header).unwrap_err().serialize();
    assert_eq!(expected.code, "mds::yaml");
    let source = format!("{header}@import \"./absent.mds\"\n");
    let err = check_marker_agreement(module, &source)
        .unwrap_err()
        .serialize();
    assert_eq!(err.code, expected.code);
    assert_eq!(err.message, expected.message);

    // An unmarked file leaves the YAML diagnostic to the page reader.
    assert!(check_marker_agreement(module, &source.replace("type: mds", "type: Rule")).is_ok());
}

#[test]
fn a_false_closing_fence_does_not_clear_a_line_marked_header() {
    let module = ModuleRef::keyed("/project/note.md").typed("./note.md");
    let header = "---\ntype: mds\n----\n";
    let expected = compile_str(header).unwrap_err().serialize();
    assert_eq!(expected.code, "mds::syntax");
    let err = check_marker_agreement(module, header)
        .unwrap_err()
        .serialize();
    assert_eq!(err.code, expected.code);
    assert_eq!(err.message, expected.message);
}

#[test]
fn marker_agreement_propagates_resource_refusal_even_for_unmarked_files() {
    let module = ModuleRef::keyed("/project/note.md").typed("./note.md");
    for marker in ["mds", "Rule"] {
        let at_cap = format!(
            "type: {marker}\ntitle: {}\n",
            "a".repeat(1024 * 1024 - 15 - marker.len())
        );
        assert_eq!(at_cap.len(), 1024 * 1024);
        assert!(check_marker_agreement(module, &format!("---\n{at_cap}---\n")).is_ok());
        let source = format!("---\n{at_cap}\n---\n");
        let err = check_marker_agreement(module, &source).unwrap_err();
        assert_eq!(err.serialize().code, "mds::resource_limit");
    }
}
