use super::{read_page, PageRegistry};
use crate::evaluator::budget::{MemBudget, Part};
use crate::limits::{MAX_FILE_SIZE, MAX_PAGE_BYTES_PER_COMPILE, MAX_PAGE_FILES};
use crate::{FileSystem, MdsError, ModuleRef, NativeFs, Value, VirtualFs};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const PAGE: &str = "---\ntype: Rule\n---\n";

struct ProbeFs {
    files: VirtualFs,
    root: Option<&'static str>,
    fault: bool,
    reads: Mutex<Vec<String>>,
}

impl ProbeFs {
    fn new(files: HashMap<String, String>) -> Self {
        Self {
            files: VirtualFs::new(files),
            root: None,
            fault: false,
            reads: Mutex::default(),
        }
    }
}

impl FileSystem for ProbeFs {
    fn resolve_entry(&self, path: &str) -> Result<String, MdsError> {
        self.files.resolve_entry(path)
    }
    fn normalize_in_dir(&self, dir: &str, path: &str) -> Result<String, MdsError> {
        if self.fault && path == "index.md" {
            return Err(MdsError::io("lookup failed"));
        }
        self.files.normalize_in_dir(dir, path)
    }
    fn parent_dir(&self, key: &str) -> String {
        self.files.parent_dir(key)
    }
    fn read(&self, key: &str) -> Result<String, MdsError> {
        self.reads.lock().unwrap().push(key.to_owned());
        self.files.read(key)
    }
    fn is_markdown(&self, key: &str) -> bool {
        self.files.is_markdown(key)
    }
    fn source_root(&self) -> Option<String> {
        self.root.map(str::to_owned)
    }
}

fn field<'a>(page: &'a Value, key: &str) -> &'a Value {
    let Value::Object(fields) = page else {
        panic!("expected page object")
    };
    &fields[key]
}

fn remember(
    registry: &mut PageRegistry,
    fs: &dyn FileSystem,
    key: &str,
    source: String,
    mem: &mut MemBudget,
) -> Result<(), MdsError> {
    if registry.contains_page(key) {
        return Ok(());
    }
    registry.remember_page(fs, ModuleRef::keyed(key).typed(key), source, mem)
}

#[test]
fn probe_reuses_index_reads_and_keeps_first_page_record() {
    let fs = ProbeFs::new(HashMap::from([
        (
            "knowledge/index.md".into(),
            "---\r\nnot a YAML document".into(),
        ),
        ("knowledge/rules/index.md".into(), "plain index".into()),
    ]));
    let mut registry = PageRegistry::default();
    let mut mem = MemBudget::default();
    let a = "knowledge/rules/a.md";
    let b = "knowledge/rules/b.md";
    remember(&mut registry, &fs, a, PAGE.into(), &mut mem).unwrap();
    let root = registry.bundle_root(&fs, a, &mut mem).unwrap();
    let page = registry.replay(a, &root, &mut mem).unwrap();
    assert_eq!(field(&page, "id"), &Value::from("rules/a"));
    assert!(Arc::ptr_eq(
        &page,
        &registry.replay(a, &root, &mut mem).unwrap()
    ));
    remember(&mut registry, &fs, b, PAGE.into(), &mut mem).unwrap();
    assert_eq!(registry.bundle_root(&fs, b, &mut mem).unwrap(), root);
    assert_eq!(
        *fs.reads.lock().unwrap(),
        ["knowledge/rules/index.md", "knowledge/index.md"]
    );
    assert_eq!(
        registry
            .read_inputs()
            .map(|(key, _)| key)
            .collect::<Vec<_>>(),
        [a, "knowledge/rules/index.md", "knowledge/index.md", b]
    );
    // A different root gets a different value but does not change the first record.
    let alternate = registry.replay(a, "", &mut mem).unwrap();
    assert_eq!(field(&alternate, "id"), &Value::from("knowledge/rules/a"));
    assert_eq!(
        registry.records().collect::<Vec<_>>(),
        [(a, "rules/a", "Rule", "stable")]
    );
    assert!(registry.replay("missing.md", &root, &mut mem).is_err());
}

#[test]
fn absent_and_non_fence_probes_stop_at_the_project_root() {
    let mut fs = ProbeFs::new(HashMap::from([
        ("index.md".into(), "---".into()),
        (
            "project/knowledge/index.md".into(),
            format!("{}---\n", char::from_u32(0xfeff).unwrap()),
        ),
    ]));
    fs.root = Some("project");
    let mut registry = PageRegistry::default();
    let mut mem = MemBudget::default();
    let key = "project/knowledge/rules/a.md";
    remember(&mut registry, &fs, key, PAGE.into(), &mut mem).unwrap();
    let root = registry.bundle_root(&fs, key, &mut mem).unwrap();
    let page = registry.replay(key, &root, &mut mem).unwrap();
    assert_eq!(field(&page, "id"), &Value::from("knowledge/rules/a"));
    assert_eq!(
        *fs.reads.lock().unwrap(),
        [
            "project/knowledge/rules/index.md",
            "project/knowledge/index.md",
            "project/index.md"
        ]
    );
    let mut absent: Vec<_> = registry.absent_paths().collect();
    absent.sort_unstable();
    assert_eq!(
        absent,
        ["project/index.md", "project/knowledge/rules/index.md"]
    );
}

#[test]
fn native_probe_falls_back_to_entry_directory_without_markers() {
    let tree = tempfile::tempdir().unwrap();
    let entry = tree.path().join("entry");
    std::fs::create_dir_all(entry.join("knowledge")).unwrap();
    std::fs::write(tree.path().join("index.md"), "---").unwrap();
    std::fs::write(entry.join("main.mds"), "").unwrap();
    std::fs::write(entry.join("knowledge/a.md"), PAGE).unwrap();
    let fs = NativeFs::new();
    fs.resolve_entry(entry.join("main.mds").to_str().unwrap())
        .unwrap();
    let mut registry = PageRegistry::default();
    let mut mem = MemBudget::default();
    let base = fs.source_root().unwrap();
    let key = fs.normalize_in_dir(&base, "knowledge/a.md").unwrap();
    remember(&mut registry, &fs, &key, fs.read(&key).unwrap(), &mut mem).unwrap();
    let root = registry.bundle_root(&fs, &key, &mut mem).unwrap();
    let page = registry.replay(&key, &root, &mut mem).unwrap();
    assert_eq!(field(&page, "id"), &Value::from("knowledge/a"));
    assert_eq!(root, base);
}

#[test]
fn custom_probe_lookup_fault_does_not_fall_back() {
    let mut fs = ProbeFs::new(HashMap::new());
    fs.fault = true;
    let err = PageRegistry::default()
        .bundle_root(&fs, "rules/a.md", &mut MemBudget::default())
        .unwrap_err();
    assert!(matches!(err, MdsError::Io { .. }));
    assert!(err.to_string().contains("rules/index.md"));
    assert!(err.to_string().contains("lookup failed"));
}

#[test]
fn native_index_faults_do_not_fall_back() {
    let tree = tempfile::tempdir().unwrap();
    let dir = tree.path().join("rules");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(tree.path().join(".mdsroot"), "").unwrap();
    let page = dir.join("a.md");
    std::fs::write(&page, PAGE).unwrap();
    let fs = NativeFs::new();
    let key = fs.resolve_entry(page.to_str().unwrap()).unwrap();
    let probe = || PageRegistry::default().bundle_root(&fs, &key, &mut MemBudget::default());
    assert_eq!(probe().unwrap(), fs.source_root().unwrap());
    let index = dir.join("index.md");
    let check_io = || {
        let err = probe().unwrap_err();
        assert!(matches!(err, MdsError::Io { .. }));
        assert!(err.to_string().contains("rules/index.md"));
    };
    std::fs::create_dir(&index).unwrap();
    check_io();
    std::fs::remove_dir(&index).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&page, &index).unwrap();
        let err = fs
            .normalize_in_dir(&fs.parent_dir(&key), "index.md")
            .unwrap_err();
        assert!(matches!(err, MdsError::ImportError { .. }));
        check_io();
        std::fs::remove_file(&index).unwrap();
        assert!(std::process::Command::new("mkfifo")
            .arg(&index)
            .status()
            .unwrap()
            .success());
        check_io();
        std::fs::remove_file(&index).unwrap();
    }
    std::fs::write(&index, [0xff]).unwrap();
    check_io();
    std::fs::File::create(&index)
        .unwrap()
        .set_len(MAX_FILE_SIZE + 1)
        .unwrap();
    let err = probe().unwrap_err();
    assert!(matches!(err, MdsError::ResourceLimit { .. }));
    assert!(err.to_string().contains("rules/index.md"));
}

#[test]
fn page_file_cap_counts_unique_pages_and_refuses_one_more() {
    let fs = VirtualFs::new(HashMap::new());
    let mut registry = PageRegistry::default();
    let mut mem = MemBudget::default();
    for n in 0..MAX_PAGE_FILES {
        remember(
            &mut registry,
            &fs,
            &format!("{n}.md"),
            PAGE.into(),
            &mut mem,
        )
        .unwrap();
    }
    remember(&mut registry, &fs, "0.md", PAGE.into(), &mut mem).unwrap();
    let budget = mem.buffers;
    let err = remember(&mut registry, &fs, "extra.md", PAGE.into(), &mut mem).unwrap_err();
    assert!(matches!(err, MdsError::ResourceLimit { .. }));
    assert_eq!(registry.read_inputs().count(), MAX_PAGE_FILES);
    assert_eq!(mem.buffers, budget);
}

#[test]
fn index_and_page_bytes_share_the_cap() {
    for extra in [0, 1] {
        let page = format!(
            "{PAGE}{}",
            "x".repeat(
                MAX_PAGE_BYTES_PER_COMPILE - 3 * MAX_FILE_SIZE as usize - PAGE.len() + extra
            )
        );
        let fs = ProbeFs::new(
            ["a/b/c/index.md", "a/b/index.md", "a/index.md"]
                .into_iter()
                .map(|k| (k.to_owned(), "x".repeat(MAX_FILE_SIZE as usize)))
                .collect(),
        );
        let mut registry = PageRegistry::default();
        let mut mem = MemBudget::default();
        remember(&mut registry, &fs, "a/b/c/p.md", page, &mut mem).unwrap();
        let result = registry.bundle_root(&fs, "a/b/c/p.md", &mut mem);
        if extra == 0 {
            assert_eq!(result.unwrap(), "");
            assert_eq!(registry.read_inputs().count(), 4);
        } else {
            assert!(matches!(
                result.unwrap_err(),
                MdsError::ResourceLimit { .. }
            ));
            assert_eq!(registry.read_inputs().count(), 3);
        }
    }
}

#[test]
fn index_files_also_count_against_the_file_cap() {
    let fs = ProbeFs::new(HashMap::from([("index.md".into(), "---".into())]));
    let mut registry = PageRegistry::default();
    let mut mem = MemBudget::default();
    for n in 0..MAX_PAGE_FILES - 1 {
        remember(
            &mut registry,
            &fs,
            &format!("{n}.md"),
            PAGE.into(),
            &mut mem,
        )
        .unwrap();
    }
    assert_eq!(registry.bundle_root(&fs, "0.md", &mut mem).unwrap(), "");
    assert!(matches!(
        remember(&mut registry, &fs, "extra.md", PAGE.into(), &mut mem),
        Err(MdsError::ResourceLimit { .. })
    ));
    assert_eq!(registry.read_inputs().count(), MAX_PAGE_FILES);
}

#[test]
fn retained_charges_survive_walk_release_and_refuse_an_extra_value_copy() {
    let fs = VirtualFs::new(HashMap::new());
    let mut registry = PageRegistry::default();
    let mut mem = MemBudget::default();
    let unrelated = mem.charge(Part::Buffers, Some(91)).unwrap();
    let walk = mem.charge(Part::Buffers, Some(8192)).unwrap();
    let key = "docs/a.md";
    remember(
        &mut registry,
        &fs,
        key,
        format!("{PAGE}{}", "x".repeat(64 * 1024)),
        &mut mem,
    )
    .unwrap();
    let before = mem.buffers;
    mem.release_buffers(walk);
    assert_eq!(mem.buffers, before - walk);
    let page = registry.replay(key, "docs", &mut mem).unwrap();
    let charge = mem.buffers;
    mem.headroom = charge;
    assert!(Arc::ptr_eq(
        &page,
        &registry.replay(key, "docs", &mut mem).unwrap()
    ));
    assert!(matches!(
        registry.replay(key, "", &mut mem),
        Err(MdsError::ResourceLimit { .. })
    ));
    assert_eq!(mem.buffers, charge);
    mem.headroom += 1_000_000;
    let alternate = registry.replay(key, "", &mut mem).unwrap();
    assert_eq!(field(&alternate, "id"), &Value::from("docs/a"));
    assert!(mem.buffers >= charge + 64 * 1024);
    // Release after a late graph error, without substituting a budget error.
    let err = MdsError::file_not_found("late.mds");
    let message = err.to_string();
    drop((page, alternate));
    registry.clear(&mut mem);
    assert_eq!(err.to_string(), message);
    assert_eq!(mem.buffers, unrelated);
    assert!(registry.read_inputs().next().is_none());
    assert!(registry.replay(key, "docs", &mut mem).is_err());
}

fn read(key: &str, source: &str) -> Result<HashMap<String, Value>, MdsError> {
    let fs = VirtualFs::new(HashMap::new());
    let page = read_page(
        &fs,
        ModuleRef::keyed(key).typed(key),
        source,
        &mut MemBudget::default(),
    )?;
    let Value::Object(value) = page.into_value("rules/a".to_owned()) else {
        panic!("expected a page object");
    };
    Ok(value)
}

fn page(source: &str) -> Result<HashMap<String, Value>, MdsError> {
    read("knowledge/rules/a.md", source)
}

#[test]
fn body_keeps_tabs_mixed_line_ends_and_final_line_break() {
    let body = "\tHello\r\n@if literal:\n{{literal}}\r\n";
    let value = page(&format!("---\r\ntype: Rule\r\ntitle: One\r\n---\r\n{body}")).unwrap();
    assert_eq!(value["body"], Value::from(body));
    assert_eq!(value["type"], Value::from("Rule"));
    assert_eq!(value["id"], Value::from("rules/a"));
    assert_eq!(value["path"], Value::from("knowledge/rules/a.md"));
    assert_eq!(
        value["meta"],
        Value::from(HashMap::from([
            ("type".to_owned(), Value::from("Rule")),
            ("title".to_owned(), Value::from("One")),
        ]))
    );
    assert_eq!(
        page("---\ntype: Rule\n---").unwrap()["body"],
        Value::from("")
    );
}

#[test]
fn markdown_output_normalizes_the_page_body_after_value_conversion() {
    let page = page("---\ntype: Rule\n---\nFirst\r\nSecond  \r\n\r\n").unwrap();
    let vars = HashMap::from([("a".to_owned(), Value::Object(page))]);
    let output = crate::compile_str_with("{{a.body}}\n", None, Some(vars))
        .unwrap()
        .into_markdown()
        .unwrap();
    assert_eq!(output, "First\nSecond\n");
}

#[test]
fn page_shape_refusals_name_the_reason() {
    let bom = char::from_u32(0xfeff).unwrap();
    let bom_page = format!("{bom}---\ntype: Rule\n---\n");
    for (source, reason) in [
        ("body", "missing opening frontmatter fence"),
        ("---", "missing opening frontmatter fence"),
        (&bom_page, "missing opening frontmatter fence"),
        ("---\ntype: Rule", "unclosed frontmatter"),
        ("---\ntype: Rule\n----\n", "unclosed frontmatter"),
        ("---\ntype: Rule\n---\r", "unclosed frontmatter"),
        ("---\n- type: Rule\n---\n", "frontmatter must be a mapping"),
        ("---\nRule\n---\n", "frontmatter must be a mapping"),
        ("---\ntitle: One\n---\n", "type must be a non-empty string"),
        ("---\ntype: ''\n---\n", "type must be a non-empty string"),
        ("---\ntype: null\n---\n", "type must be a non-empty string"),
        ("---\ntype: 3\n---\n", "type must be a non-empty string"),
    ] {
        let err = page(source).unwrap_err().serialize();
        assert_eq!(err.code, "mds::import");
        assert!(err
            .message
            .contains(&format!("is not an OKF page: {reason}")));
    }
}

#[test]
fn reserved_bundle_filenames_are_not_pages() {
    let source = "---\ntype: Rule\n---\n";
    for key in ["knowledge/index.md", "knowledge/log.md"] {
        let err = read(key, source).unwrap_err().serialize();
        assert_eq!(err.code, "mds::import");
        assert!(err.message.contains("index.md and log.md are not pages"));
    }
    assert!(read("knowledge/Index.md", source).is_ok());
}

#[test]
fn tags_keep_scalar_and_list_item_types() {
    for (yaml, expected) in [
        ("tags: approval\n", vec![Value::from("approval")]),
        ("tags: 'a, b'\n", vec![Value::from("a, b")]),
        (
            "tags: [3, true, done]\n",
            vec![Value::from(3), Value::from(true), Value::from("done")],
        ),
        ("tags: 3\n", vec![Value::from(3)]),
        ("", vec![]),
        ("tags: null\n", vec![]),
        ("tags: ''\n", vec![]),
        ("tags: []\n", vec![]),
    ] {
        let value = page(&format!("---\ntype: Rule\n{yaml}---\n")).unwrap();
        assert_eq!(value["tags"], Value::Array(expected));
    }
}

#[test]
fn status_is_a_string_with_a_stable_default() {
    for (yaml, expected) in [
        ("", "stable"),
        ("status: null\n", "stable"),
        ("status: ''\n", "stable"),
        ("status: draft\n", "draft"),
        ("status: review\n", "review"),
        ("status: 1\n", "1"),
        ("status: 1.50\n", "1.5"),
        ("status: true\n", "true"),
    ] {
        let value = page(&format!("---\ntype: Rule\n{yaml}---\n")).unwrap();
        assert_eq!(value["status"], Value::from(expected));
    }
}

#[test]
fn numeric_page_status_compares_as_text() {
    let page = page("---\ntype: Rule\nstatus: 1\n---\n").unwrap();
    let vars = HashMap::from([("a".to_owned(), Value::Object(page))]);
    let output = crate::compile_str_with("@if a.status == \"1\":\nMatch\n@end\n", None, Some(vars))
        .unwrap()
        .into_markdown()
        .unwrap();
    assert_eq!(output, "Match\n");
}

#[test]
fn list_and_mapping_status_are_refused() {
    for status in ["[draft]", "{state: draft}"] {
        let err = page(&format!("---\ntype: Rule\nstatus: {status}\n---\n"))
            .unwrap_err()
            .serialize();
        assert_eq!(err.code, "mds::data");
        assert!(err.message.contains("knowledge/rules/a.md"));
        assert!(err.message.contains("field \"status\""));
    }
}

fn assert_data_error(key: &str, source: &str, field: &str, omitted: &str) {
    let Err(err) = read(key, source) else {
        panic!("expected a page data refusal");
    };
    let err = err.serialize();
    assert!(
        !err.message.contains(omitted),
        "the diagnostic must not show the value"
    );
    assert_eq!(err.code, "mds::data");
    assert!(err
        .message
        .contains(crate::escape_path_for_message(key).as_ref()));
    assert!(err.message.contains(&format!("field \"{field}\"")));
    assert!(err.span.is_none());
}

#[test]
fn forbidden_characters_in_body_and_metadata_are_refused_without_values() {
    let key = "rules/a\t.md";
    let omitted = "VALUE_SENTINEL";
    for point in [0x001b, 0x202e, 0x2028] {
        let ch = char::from_u32(point).unwrap();
        let yaml_char = format!("\\U{point:08X}");
        let text = format!("\"{omitted}{yaml_char}\"");
        for (source, field) in [
            (
                format!("---\ntype: Rule\n---\n{omitted}{ch}"),
                "body".to_owned(),
            ),
            (
                format!("---\ntype: Rule\nnotes: [{{text: {text}}}]\n---\n"),
                "notes[0].text".to_owned(),
            ),
            (
                format!("---\ntype: Rule\nnotes: [{{\"key{yaml_char}\": {omitted}}}]\n---\n"),
                format!(
                    "notes[0].key{}",
                    crate::sanitize_control_chars_wire(&ch.to_string())
                ),
            ),
            (format!("---\ntype: {text}\n---\n"), "type".to_owned()),
            (
                format!("---\ntype: Rule\nstatus: {text}\n---\n"),
                "status".to_owned(),
            ),
            (
                format!("---\ntype: Rule\ntags: [{text}]\n---\n"),
                "tags[0]".to_owned(),
            ),
        ] {
            assert_data_error(key, &source, &field, omitted);
        }
    }
}

#[test]
fn a_lone_cr_is_not_a_page_line_ending() {
    assert_data_error(
        "a.md",
        "---\ntype: Rule\n---\nfirst\rsecond",
        "body",
        "first",
    );
}

#[test]
fn page_yaml_errors_name_the_page_but_omit_yaml_text() {
    let key = "rules/a\t.md";
    let omitted = "VALUE_SENTINEL";
    for raw in [
        format!("{omitted}: one\n{omitted}: two\n"),
        format!("{omitted}: [unclosed\n"),
        format!("notes: [{{1: {omitted}}}]\n"),
    ] {
        let Err(err) = read(key, &format!("---\ntype: Rule\n{raw}---\n")) else {
            panic!("expected a page YAML refusal");
        };
        let err = err.serialize();
        assert!(
            !err.message.contains(omitted),
            "the diagnostic must not show YAML text"
        );
        assert_eq!(err.code, "mds::yaml");
        assert!(err
            .message
            .contains(crate::escape_path_for_message(key).as_ref()));
        assert!(err.span.is_none());
    }
}

#[test]
fn page_metadata_applies_data_number_and_value_depth_limits() {
    let metadata = "---\ntype: Rule\nnumber: 4\n---\n";
    assert_eq!(
        page(metadata).unwrap()["meta"],
        Value::from(HashMap::from([
            ("type".to_owned(), Value::from("Rule")),
            ("number".to_owned(), Value::from(4)),
        ]))
    );
    for number in [".inf", "9007199254740993"] {
        let source = metadata.replace("number: 4", &format!("number: {number}"));
        assert_data_error("a.md", &source, "number", number);
    }
    let lists = "[".repeat(crate::value::MAX_VALUE_DEPTH);
    let closes = "]".repeat(crate::value::MAX_VALUE_DEPTH);
    let source = format!("---\ntype: Rule\nnested: {lists}0{closes}\n---\n");
    let err = page(&source).unwrap_err().serialize();
    assert_eq!(err.code, "mds::data");
    assert!(err
        .message
        .contains("value nesting exceeds maximum depth of 64"));
}

#[test]
fn page_parser_respects_the_remaining_compile_budget() {
    let fs = VirtualFs::new(HashMap::new());
    let module = ModuleRef::keyed("a.md").typed("a.md");
    let source = "---\ntype: Rule\n---\n";
    let mut mem = MemBudget::default();
    assert!(read_page(&fs, module, source, &mut mem).is_ok());
    mem.headroom = 1;
    let Err(err) = read_page(&fs, module, source, &mut mem) else {
        panic!("expected a compile memory refusal");
    };
    assert_eq!(err.serialize().code, "mds::resource_limit");
    assert_eq!(mem.mark(), 0);
}
