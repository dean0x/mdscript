//! Filesystem limits and identity checks for collection walks.

use mds::{
    DirEntry, DirEntryKind, FileSystem, MdsError, NativeFs, ReadLog, VirtualFs,
    MAX_PAGE_WALK_ENTRIES,
};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use tempfile::TempDir;

fn assert_code<T: std::fmt::Debug>(result: Result<T, MdsError>, code: &str) {
    let error = result.unwrap_err();
    assert_eq!(miette::Diagnostic::code(&error).unwrap().to_string(), code);
}

#[test]
fn virtual_limit_counts_assets_and_distinct_immediate_children() {
    let mut modules = (0..MAX_PAGE_WALK_ENTRIES - 1)
        .map(|i| (format!("pages/{i}.png"), String::new()))
        .collect::<std::collections::HashMap<_, _>>();
    modules.insert("pages/sub/a.md".into(), "a".into());
    modules.insert("pages/sub/b.md".into(), "b".into());
    let fs = VirtualFs::new(modules);
    assert_eq!(
        fs.list_dir("pages", MAX_PAGE_WALK_ENTRIES).unwrap().len(),
        MAX_PAGE_WALK_ENTRIES
    );
    assert_code(
        fs.list_dir("pages", MAX_PAGE_WALK_ENTRIES - 1),
        "mds::resource_limit",
    );
    assert_code(fs.list_dir("pages", 0), "mds::resource_limit");
}

#[test]
fn virtual_listing_returns_unique_children_in_byte_order() {
    let fs = VirtualFs::new(HashMap::from([
        ("pages/é.md".into(), String::new()),
        ("pages/sub/b.md".into(), String::new()),
        ("pages/readme.md".into(), String::new()),
        ("pages/.asset".into(), String::new()),
        ("pages/sub/a.md".into(), String::new()),
        ("pages/A.md".into(), String::new()),
        ("pages/0.txt".into(), String::new()),
    ]));
    let entries = fs.list_dir("pages", 6).unwrap();
    let names: Vec<_> = entries
        .iter()
        .map(|entry| entry.name.to_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [".asset", "0.txt", "A.md", "readme.md", "sub", "é.md"]
    );
}

struct Project {
    temp: TempDir,
    fs: NativeFs,
    base: String,
    log: Arc<ReadLog>,
}

impl Project {
    fn new() -> Self {
        Self::with_digest(|_| [0; 32])
    }

    fn with_digest(digest: fn(&[u8]) -> [u8; 32]) -> Self {
        let temp = TempDir::new().unwrap();
        fs::create_dir(temp.path().join("pages")).unwrap();
        let log = Arc::new(ReadLog::with_digest(digest));
        let fs = NativeFs::new().with_read_log(Arc::clone(&log));
        let base = fs.anchor_base_dir(temp.path().to_str().unwrap()).unwrap();
        Self {
            temp,
            fs,
            base,
            log,
        }
    }

    fn pages(&self) -> String {
        self.fs.normalize_list_dir(&self.base, "./pages").unwrap()
    }

    fn child(&self, relative: &str) -> std::path::PathBuf {
        self.temp.path().join("pages").join(relative)
    }
}

fn assert_dependency_order(result: &mds::CompileResult, expected: &[&str]) {
    assert_eq!(result.dependencies.len(), expected.len());
    for (key, path) in result.dependencies.iter().zip(expected) {
        assert!(
            Path::new(key).ends_with(path),
            "{key:?} does not end with {path:?}"
        );
    }
}

fn collection_source(path: &str) -> String {
    format!("---\ndata:\n  rules: {{pages: {path:?}}}\n---\nHello.\n")
}

#[test]
fn collection_compile_distinguishes_files_from_missing_directories() {
    let p = Project::new();
    fs::write(p.child("item.json"), "true").unwrap();
    assert!(p.fs.list_dir(&p.pages(), 1).is_ok());
    let main = p.temp.path().join("main.mds");
    for (path, code, reason) in [
        ("./pages/item.json", "mds::data", "not a directory"),
        ("./pages/item.json/", "mds::data", "not a directory"),
        ("./absent", "mds::file_not_found", "./absent"),
    ] {
        let source = collection_source(path);
        fs::write(&main, &source).unwrap();
        let fs = VirtualFs::new(std::collections::HashMap::from([
            ("main.mds".into(), source),
            ("pages/item.json".into(), "true".into()),
        ]));
        for result in [
            mds::compile_with_deps(&main, None),
            mds::compile_virtual_fs(fs, "main.mds", None, Default::default()),
        ] {
            let error = result.unwrap_err().serialize();
            assert_eq!(error.code, code);
            assert!(error.message.contains(reason), "{}", error.message);
        }
    }
}

#[test]
fn collection_operations_share_one_compile_limit() {
    // Ten walks cost 1,000 operations each: one listing and 999 reads or verifications.
    use std::fmt::Write;

    let pages = MAX_PAGE_WALK_ENTRIES / 10 - 1;
    let mut modules = (0..pages)
        .map(|i| (format!("pages/{i}.md"), RULE.into()))
        .collect::<HashMap<_, String>>();
    let mut source = String::from("---\ndata:\n");
    for i in 0..10 {
        writeln!(source, "  rules{i}: {{pages: ./pages, root: ./pages}}").unwrap();
    }
    source.push_str("  tail: {pages: ./tail, root: ./tail}\n---\nHello.\n");
    modules.insert("main.mds".into(), source);
    modules.insert("tail/asset.txt".into(), String::new());
    let compile = |modules| {
        mds::compile_virtual_fs(
            VirtualFs::new(modules),
            "main.mds",
            None,
            Default::default(),
        )
    };

    // The final listing reaches the limit; an extra listed read exceeds it by one.
    let result = compile(modules.clone()).unwrap();
    assert_eq!(result.pages.len(), pages);
    modules.insert("tail/extra.md".into(), RULE.into());
    let Err(error) = compile(modules) else {
        panic!("one operation over the compile limit must fail");
    };
    let error = error.serialize();
    assert_eq!(error.code, "mds::resource_limit");
    let limit = MAX_PAGE_WALK_ENTRIES + 1;
    assert_eq!(
        error.message,
        format!("resource limit exceeded: page walk exceeds limit of {limit} collection operations per compile")
    );
}

#[test]
fn collection_directory_paths_keep_the_data_path_rules_without_an_extension() {
    let p = Project::new();
    assert!(p.fs.list_dir(&p.pages(), 0).unwrap().is_empty());
    let main = p.temp.path().join("main.mds");
    let forbidden = format!("./pages/bad{}name", char::from(0x1b));
    for (path, reason) in [
        ("pages", "must start with"),
        ("./{{name}}", "references are not allowed"),
        ("./.hidden", "dot-prefixed"),
        ("./NoDe_MoDuLeS", "node_modules"),
        (&forbidden, "U+001B"),
    ] {
        // YAML needs an explicit escape for the control character.
        let source = collection_source(path).replace("\\u{1b}", "\\x1b");
        fs::write(&main, source).unwrap();
        let error = mds::compile_with_deps(&main, None).unwrap_err().serialize();
        assert_eq!(error.code, "mds::import");
        assert!(error.message.contains(reason), "{}", error.message);
        assert!(!error.message.contains(char::from(0x1b)));
    }
}

#[cfg(unix)]
#[test]
fn collection_directory_checks_the_segments_of_the_resolved_key() {
    let p = Project::new();
    let hidden = p.temp.path().join(".hidden");
    fs::create_dir_all(hidden.join("rules")).unwrap();
    std::os::unix::fs::symlink(&hidden, p.temp.path().join("alias")).unwrap();
    let key = p.fs.normalize_list_dir(&p.base, "./alias/rules").unwrap();
    assert!(Path::new(&key).ends_with(".hidden/rules"));
    let main = p.temp.path().join("main.mds");
    fs::write(&main, collection_source("./alias/rules")).unwrap();
    let error = mds::compile_with_deps(&main, None).unwrap_err().serialize();
    assert_eq!(error.code, "mds::import");
    assert!(error.message.contains("dot-prefixed"));
    assert!(error.message.contains("./alias/rules"));
}

#[cfg(unix)]
#[test]
fn collection_segment_errors_do_not_show_the_canonical_parent() {
    let p = Project::new();
    let mut path = Path::new(&p.base).join("pages");
    let mut relative = String::from("./pages");
    let segments = path.components().count() - 1;
    for _ in segments..256 {
        path.push("d");
        relative.push_str("/d");
    }
    fs::create_dir_all(path.join("last")).unwrap();
    assert!(p.fs.normalize_list_dir(&p.base, &relative).is_ok());
    let typed = format!("{relative}/last");
    let deep = path.join("last");
    for error in [
        p.fs.normalize_list_dir(&p.base, &typed).unwrap_err(),
        NativeFs::observe_page_directory(&deep, 1).unwrap_err(),
    ] {
        let report = error.serialize();
        assert!(!report.message.contains(&p.base));
        assert_eq!(report.code, "mds::resource_limit");
        assert!(report.message.contains("segment count"));
        assert!(report.message.contains("last"));
    }
}

#[test]
fn collection_directory_can_name_the_project_root() {
    let p = Project::new();
    assert_eq!(p.fs.normalize_list_dir(&p.base, "./").unwrap(), p.base);
    let fs = VirtualFs::new(std::collections::HashMap::from([(
        "sub/template.mds".into(),
        "Hello.".into(),
    )]));
    assert_eq!(fs.normalize_list_dir("", "./").unwrap(), "");
    assert_eq!(fs.normalize_list_dir("sub", "../").unwrap(), "");
    assert_eq!(fs.list_dir("", 1).unwrap()[0].name, "sub");
}

#[test]
fn url_references_to_collections_fail_before_request_derivation() {
    let compile = |entry| {
        let source = format!("---\ndata:\n  rules: {entry}\n  request: 'https://example.test/{{{{rules.title}}}}'\n---\nHello.\n");
        let fs = VirtualFs::new(std::collections::HashMap::from([
            ("main.mds".into(), source),
            ("rules.json".into(), "{\"title\":\"ok\"}".into()),
        ]));
        mds::compile_virtual_fs(fs, "main.mds", None, Default::default())
            .unwrap_err()
            .serialize()
    };
    assert_eq!(compile("./rules.json").code, "mds::network_denied");
    let error = compile("{pages: ./absent}");
    assert_eq!(error.code, "mds::data");
    assert!(error.message.contains("cannot reference a collection"));
    assert!(error.message.contains("entry \"request\""));
}

#[test]
fn native_limit_counts_assets_and_accepts_empty_at_zero() {
    let p = Project::new();
    let pages = p.pages();
    assert!(p.fs.list_dir(&pages, 0).unwrap().is_empty());
    for i in 0..MAX_PAGE_WALK_ENTRIES {
        fs::File::create(p.child(&format!(".{i}.png"))).unwrap();
    }
    assert_eq!(
        p.fs.list_dir(&pages, MAX_PAGE_WALK_ENTRIES).unwrap().len(),
        MAX_PAGE_WALK_ENTRIES
    );
    fs::write(p.child("excess.md"), "not admitted").unwrap();
    assert_code(
        p.fs.list_dir(&pages, MAX_PAGE_WALK_ENTRIES),
        "mds::resource_limit",
    );
    assert_code(p.fs.read_listed(&pages, "excess.md"), "mds::io");
}

#[test]
fn native_ordinary_replacement_of_listed_directory_is_refused() {
    let p = Project::new();
    fs::create_dir(p.child("sub")).unwrap();
    fs::create_dir(p.child("unchanged")).unwrap();
    fs::write(p.child("unchanged/a.md"), "old").unwrap();
    let pages = p.pages();
    assert_eq!(p.fs.list_dir(&pages, 2).unwrap().len(), 2);
    let sub = Path::new(&pages).join("sub");
    let key = sub.to_str().unwrap();
    let unchanged = Path::new(&pages).join("unchanged");
    assert_eq!(
        p.fs.list_dir(unchanged.to_str().unwrap(), 1).unwrap()[0].name,
        "a.md"
    );
    fs::rename(p.child("sub"), p.temp.path().join("old")).unwrap();
    fs::create_dir(p.child("sub")).unwrap();
    assert_code(p.fs.list_dir(key, 1), "mds::io");
}

#[test]
fn native_relisting_refuses_a_changed_child() {
    let p = Project::new();
    fs::write(p.child("a.md"), RULE).unwrap();
    let pages = p.pages();
    let entries = [DirEntry::new("a.md", DirEntryKind::File)];
    assert_eq!(p.fs.list_dir(&pages, 1).unwrap(), entries);
    assert_eq!(p.fs.list_dir(&pages, 1).unwrap(), entries);

    // Keep the old file alive so the replacement cannot reuse its identity.
    fs::rename(p.child("a.md"), p.temp.path().join("old.md")).unwrap();
    fs::write(p.child("a.md"), RULE).unwrap();
    let error = p.fs.list_dir(&pages, 1).unwrap_err().serialize();
    assert_eq!(error.code, "mds::io");
    assert!(error
        .message
        .ends_with("the file changed while it was opened"));
}

#[cfg(any(unix, windows))]
fn check_native_directory_link_replacement(create_link: impl FnOnce(&Path, &Path)) {
    let p = Project::new();
    fs::create_dir(p.child("sub")).unwrap();
    fs::write(p.child("sub/a.md"), RULE).unwrap();
    let pages = p.pages();
    assert_eq!(
        p.fs.list_dir(&pages, 1).unwrap(),
        [DirEntry::new("sub", DirEntryKind::Directory)]
    );
    let sub = Path::new(&pages).join("sub");
    let key = sub.to_str().unwrap();
    assert_eq!(
        p.fs.list_dir(key, 1).unwrap(),
        [DirEntry::new("a.md", DirEntryKind::File)]
    );

    // The target keeps the pinned identity. The link itself must cause refusal.
    let old = p.temp.path().join("old");
    fs::rename(p.child("sub"), &old).unwrap();
    create_link(&old, &p.child("sub"));
    assert_eq!(sub.canonicalize().unwrap(), old.canonicalize().unwrap());
    assert_code(p.fs.list_dir(key, 1), "mds::io");
    assert!(p.log.digests().is_empty());
}

#[cfg(unix)]
#[test]
fn native_link_replacement_of_listed_directory_is_refused() {
    check_native_directory_link_replacement(|target, link| {
        std::os::unix::fs::symlink(target, link).unwrap();
    });
}

#[cfg(windows)]
fn create_junction(target: &Path, link: &Path) {
    assert!(std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .status()
        .unwrap()
        .success());
}

#[cfg(windows)]
#[test]
fn windows_junction_replacement_of_listed_directory_is_refused() {
    check_native_directory_link_replacement(create_junction);
}

#[cfg(windows)]
#[test]
fn windows_listing_classifies_junction_as_link() {
    let p = Project::new();
    fs::create_dir(p.child("sub")).unwrap();
    create_junction(&p.child("sub"), &p.child("junction"));
    let pages = p.pages();
    let entries = p.fs.list_dir(&pages, 2).unwrap();
    let junction = entries
        .iter()
        .find(|entry| entry.name == "junction")
        .unwrap();
    assert_eq!(junction.kind, DirEntryKind::Symlink);
    let sub = Path::new(&pages).join("sub");
    assert!(p.fs.list_dir(sub.to_str().unwrap(), 0).unwrap().is_empty());
}

#[test]
fn native_root_replacement_after_normalization_is_refused() {
    let p = Project::new();
    let pages = p.pages();
    fs::rename(p.child(""), p.temp.path().join("old")).unwrap();
    fs::create_dir(p.child("")).unwrap();
    assert_code(p.fs.list_dir(&pages, 1), "mds::io");
}

#[test]
fn native_candidate_read_refuses_replacement_and_logs_only_the_accepted_read() {
    let p = Project::new();
    fs::write(p.child("a.md"), "accepted").unwrap();
    fs::write(p.child("b.md"), "original").unwrap();
    let pages = p.pages();
    p.fs.list_dir(&pages, 2).unwrap();
    let (key, text) = p.fs.read_listed(&pages, "a.md").unwrap();
    assert_eq!(text, "accepted");
    fs::rename(p.child("b.md"), p.temp.path().join("old.md")).unwrap();
    fs::write(p.child("b.md"), "replacement").unwrap();
    assert_code(p.fs.read_listed(&pages, "b.md"), "mds::io");
    assert_eq!(p.log.digests(), vec![(key, Some([0; 32]))]);
}

#[test]
fn native_verification_checks_import_identity_without_reading_bytes() {
    let p = Project::new();
    fs::write(p.child("a.md"), "original").unwrap();
    let pages = p.pages();
    let key = p.fs.normalize_in_dir(&pages, "./a.md").unwrap();
    assert_eq!(p.fs.read(&key).unwrap(), "original");
    fs::write(p.child("a.md"), "x").unwrap();
    p.fs.list_dir(&pages, 1).unwrap();
    assert_eq!(p.fs.verify_listed(&pages, "a.md").unwrap(), key);
    assert_eq!(p.log.sizes()[0].1, 8);
    fs::rename(p.child("a.md"), p.temp.path().join("old.md")).unwrap();
    fs::write(p.child("a.md"), "replacement").unwrap();
    assert_code(p.fs.verify_listed(&pages, "a.md"), "mds::io");
    // A fresh listing of the replacement still cannot validate the old import.
    let fs = NativeFs::new();
    let base = fs.anchor_base_dir(&p.base).unwrap();
    let pages = fs.normalize_list_dir(&base, "./pages").unwrap();
    let key = fs.normalize_in_dir(&pages, "./a.md").unwrap();
    assert_eq!(fs.read(&key).unwrap(), "replacement");
    fs::rename(p.child("a.md"), p.temp.path().join("replacement.md")).unwrap();
    fs::write(p.child("a.md"), "another file").unwrap();
    fs.list_dir(&pages, 1).unwrap();
    assert_code(fs.verify_listed(&pages, "a.md"), "mds::io");
}

#[test]
fn native_listed_candidate_replaced_by_a_link_is_not_read() {
    let p = Project::new();
    let pages = p.pages();
    let candidate = p.child("a.md");
    fs::write(&candidate, "original").unwrap();
    p.fs.list_dir(&pages, 1).unwrap();
    let key = p.fs.verify_listed(&pages, "a.md").unwrap();
    let moved = p.temp.path().join("moved.md");
    fs::rename(&candidate, &moved).unwrap();
    // Even a link to the same file must not serve the read.
    #[cfg(unix)]
    std::os::unix::fs::symlink(&moved, &candidate).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&moved, &candidate).unwrap();
    assert_code(p.fs.read_listed(&pages, "a.md"), "mds::io");
    assert_code(p.fs.verify_listed(&pages, "a.md"), "mds::io");
    assert!(p.log.digests().is_empty());
    fs::remove_file(&candidate).unwrap();
    fs::rename(moved, candidate).unwrap();
    assert_eq!(
        p.fs.read_listed(&pages, "a.md").unwrap(),
        (key, "original".into())
    );
}

#[test]
fn native_candidate_names_cannot_escape_or_bypass_listing() {
    let p = Project::new();
    let pages = p.pages();
    p.fs.list_dir(&pages, 0).unwrap();
    fs::write(p.child("a.md"), "not listed").unwrap();
    for name in ["a.md", "../a.md", "./a.md", "a.md/", "a\0.md"] {
        assert_code(p.fs.read_listed(&pages, name), "mds::io");
    }
    assert!(p.log.digests().is_empty());
}

const RULE: &str = "---\ntype: Rule\n---\nBody.\n";
const COLLECTION: &str = "---\ndata:\n  rules: {pages: ./pages, root: ./pages}\n---\nHello.\n";

#[test]
fn preflight_lists_winners_without_reading_candidate_bodies() {
    let p = Project::new();
    let entry = p.temp.path().join("entry.mds");
    fs::write(&entry, collection_source("./pages")).unwrap();
    fs::create_dir(p.child("sub")).unwrap();
    fs::write(p.child("sub/a.md"), [0xff]).unwrap();
    fs::write(p.child("index.md"), "---\n").unwrap();
    let (set, result) = mds::page_read_set_native_fs(p.fs, &entry, None, None);
    result.unwrap();
    assert_eq!(set.indexes().count(), 1);
    assert_eq!(set.pages().count(), 0);
    assert_eq!(p.log.digests().len(), 2);
}

#[test]
fn collection_rejects_forbidden_page_and_directory_names_but_skips_assets() {
    let p = Project::new();
    let entry = p.temp.path().join("main.mds");
    fs::write(&entry, COLLECTION).unwrap();
    let bad = char::from_u32(0x202e).unwrap();
    fs::write(p.child(&format!("asset{bad}.png")), "").unwrap();
    fs::write(p.child("ok.md"), RULE).unwrap();
    assert_eq!(mds::compile_with_deps(&entry, None).unwrap().pages.len(), 1);
    for directory in [false, true] {
        let path = p.child(&format!("bad{bad}.md"));
        if directory {
            fs::create_dir(&path).unwrap();
        } else {
            fs::write(&path, RULE).unwrap();
        }
        let error = mds::compile_with_deps(&entry, None)
            .unwrap_err()
            .serialize();
        assert!(!error.message.contains(bad));
        assert!(!error.message.contains(&p.base));
        assert_eq!(error.code, "mds::data");
        let escaped = format!("bad{}u202E.md", char::from(0x5c));
        assert!(error.message.contains(&escaped));
        if !directory {
            fs::remove_file(path).unwrap();
        }
    }
}

#[test]
fn compile_walk_propagates_page_yaml_and_character_errors() {
    let p = Project::new();
    let entry = p.temp.path().join("entry.mds");
    fs::write(
        &entry,
        COLLECTION.replace("Hello.", "@for rule in rules:\n{{rule.body}}\n@end"),
    )
    .unwrap();
    let page = p.child("a.md");
    for (text, code) in [
        (
            "---\ntype: Rule\nbad: [\n---\nfixture text\n".to_owned(),
            "mds::yaml",
        ),
        (format!("{RULE}{}", char::from(0x1b)), "mds::data"),
    ] {
        fs::write(&page, text).unwrap();
        let err = mds::compile_with_deps(&entry, None)
            .unwrap_err()
            .serialize();
        assert!(!err.message.contains("fixture text"));
        assert!(!err.message.contains(char::from(0x1b)));
        assert_eq!(err.code, code);
        assert!(err.message.contains("a.md"));
    }
    fs::write(&page, RULE).unwrap();
    let result = mds::compile_with_deps(&entry, None).unwrap();
    assert_eq!(result.pages[0].id, "a");
    assert_eq!(result.into_markdown().unwrap(), "Body.\n");
}

#[test]
fn compile_walk_reads_pages_in_id_order_and_checks_the_explicit_root() {
    let p = Project::new();
    let entry = p.temp.path().join("entry.mds");
    let source = COLLECTION.replace("Hello.", "@for rule in rules:\n{{rule.id}}\n@end");
    fs::write(&entry, &source).unwrap();
    fs::create_dir(p.child("a")).unwrap();
    fs::create_dir(p.child(".hidden")).unwrap();
    fs::create_dir(p.child("node_modules")).unwrap();
    let mut files = HashMap::from([("entry.mds".into(), source)]);
    for (name, text) in [
        ("a/b.md", RULE),
        ("a-b.md", RULE),
        ("a.md", RULE),
        ("B.md", RULE),
        ("a/index.md", "---\n"),
        ("README.md", "Not a page."),
        ("log.md", RULE),
        (".hidden/c.md", RULE),
        ("node_modules/d.md", RULE),
        ("img.png", RULE),
        ("mod.md", "---\ntype: mds\n---\n"),
    ] {
        fs::write(p.child(name), text).unwrap();
        files.insert(format!("pages/{name}"), text.into());
    }
    let native = mds::compile_with_deps(&entry, None).unwrap();
    let virtual_result = mds::compile_virtual(files.clone(), "entry.mds", None).unwrap();
    let expected = ["B", "a", "a-b", "a/b"];
    for result in [native, virtual_result] {
        assert!(result
            .pages
            .iter()
            .map(|page| page.id.as_str())
            .eq(expected));
        assert_dependency_order(
            &result,
            &[
                "pages/B.md",
                "pages/README.md",
                "pages/a.md",
                "pages/a-b.md",
                "pages/a/b.md",
                "pages/mod.md",
            ],
        );
        assert_eq!(result.into_markdown().unwrap(), "B\na\na-b\na/b\n");
    }

    for name in ["B.md", "a-b.md"] {
        fs::remove_file(p.child(name)).unwrap();
        files.remove(&format!("pages/{name}"));
    }
    for result in [
        mds::compile_with_deps(&entry, None).unwrap(),
        mds::compile_virtual(files, "entry.mds", None).unwrap(),
    ] {
        assert!(result
            .pages
            .iter()
            .map(|page| page.id.as_str())
            .eq(["a", "a/b"]));
        assert_eq!(result.into_markdown().unwrap(), "a\na/b\n");
    }
}

#[test]
fn collection_loop_selects_pages_by_runtime_stage() {
    let source = COLLECTION.replace(
        "Hello.",
        "@for rule in rules:\n@if contains(rule.tags, stage):\n{{rule.id}}\n@end\n@end",
    );
    let files = HashMap::from([
        ("entry.mds".into(), source),
        (
            "pages/a.md".into(),
            "---\ntype: Rule\ntags: [release, docs]\n---\n".into(),
        ),
        (
            "pages/b.md".into(),
            "---\ntype: Rule\ntags: draft\n---\n".into(),
        ),
        (
            "pages/c.md".into(),
            "---\ntype: Rule\ntags: release\n---\n".into(),
        ),
    ]);
    let vars = HashMap::from([("stage".into(), mds::Value::from("release"))]);
    let result = mds::compile_virtual(files, "entry.mds", Some(vars)).unwrap();
    assert_eq!(result.into_markdown().unwrap(), "a\nc\n");
}

#[test]
fn plain_check_keeps_a_collection_pending_without_a_read() {
    let p = Project::new();
    let entry = p.temp.path().join("entry.mds");
    fs::write(&entry, COLLECTION.replace("Hello.", "{{rules}}")).unwrap();
    fs::write(p.child("a.md"), "---\ntype: [bad\n---\n").unwrap();
    let warnings = mds::check_native_fs(p.fs, &entry, None).unwrap();
    assert!(warnings
        .iter()
        .any(|w| w.starts_with("data pending;") && w.contains("rules")));
    assert_eq!(p.log.digests().len(), 1);
    let options = mds::CheckOptions::new();
    assert!(!options.pages);
    let options = options.with_pages(true);
    assert!(options.pages);
    assert_code(
        mds::check_collecting_warnings_opts(&entry, None, options),
        "mds::yaml",
    );
    let runtime = HashMap::from([("rules".into(), mds::Value::from("replayed"))]);
    let ((), warnings) =
        mds::check_collecting_warnings_opts(&entry, Some(runtime), options).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_code(mds::compile_with_deps(&entry, None), "mds::yaml");
}

#[test]
fn only_collections_with_pages_set_the_final_markdown_guard() {
    let header = "---\ntype: mds\n---\nPlain text.\n";
    let source = COLLECTION.replace("Hello.\n", header);
    let files = |key: &str| {
        HashMap::from([
            ("entry.mds".into(), source.clone()),
            (key.into(), RULE.into()),
        ])
    };
    let empty = mds::compile_virtual(files("pages/asset.png"), "entry.mds", None).unwrap();
    assert!(empty.pages.is_empty());
    assert_eq!(empty.into_markdown().unwrap(), header);
    let nonempty = mds::compile_virtual(files("pages/a.md"), "entry.mds", None)
        .unwrap_err()
        .serialize();
    assert_eq!(nonempty.code, "mds::data");
    assert!(nonempty.message.contains("MDS module"));
}

#[test]
fn collections_and_imports_share_the_page_file_cap() {
    let cap = mds::MAX_PAGE_FILES;
    for (count, import, outside) in [
        (cap, "", false),
        (cap + 1, "", false),
        (cap - 1, "@import \"./outside.md\" as outside\n", true),
        (cap, "@import \"./outside.md\" as outside\n", true),
        (cap, "@import \"./pages/p0000.md\" as first\n", false),
    ] {
        let mut files: HashMap<_, _> = (0..count)
            .map(|i| (format!("pages/p{i:04}.md"), RULE.into()))
            .collect();
        files.insert(
            "entry.mds".into(),
            COLLECTION.replace("Hello.\n", &format!("{import}{{{{length(rules)}}}}\n")),
        );
        if outside {
            files.insert("outside.md".into(), RULE.into());
        }
        let result = mds::compile_virtual(files, "entry.mds", None);
        if count + usize::from(outside) == cap {
            let result = result.unwrap();
            assert_eq!(result.pages.len(), cap);
            assert_eq!(result.dependencies.len(), cap);
            assert_eq!(result.into_markdown().unwrap(), format!("{count}\n"));
        } else {
            let error = result.unwrap_err().serialize();
            assert_eq!(error.code, "mds::resource_limit");
            assert!(error.message.contains("too many OKF page inputs"));
        }
    }
}

#[test]
fn collection_page_bytes_pass_at_the_unique_input_cap() {
    let chunk = mds::MAX_PAGE_BYTES_PER_COMPILE / 4;
    let page = format!("{RULE}{}", "x".repeat(chunk - RULE.len()));
    let source = COLLECTION.replace("Hello.", "@for rule in rules:\n{{rule.type}}\n@end");
    for excess in [0, 1] {
        let mut files = HashMap::from([("entry.mds".into(), source.clone())]);
        for i in 0..4 {
            files.insert(
                format!("pages/{i}.md"),
                if i == 3 && excess == 1 {
                    format!("{page}x")
                } else {
                    page.clone()
                },
            );
        }
        let result = mds::compile_virtual(files, "entry.mds", None);
        if excess == 0 {
            let result = result.unwrap();
            assert_eq!(result.pages.len(), 4);
            assert_eq!(result.into_markdown().unwrap(), "Rule\n".repeat(4));
        } else {
            let error = result.unwrap_err().serialize();
            assert_eq!(error.code, "mds::resource_limit");
            assert!(error.message.contains("OKF page inputs exceed"));
        }
    }
}

#[test]
fn overlapping_collections_pay_for_each_copy_on_a_valid_graph() {
    let page = format!("{RULE}{}", "x".repeat(5 * 1024 * 1024 + 256 * 1024));
    assert!(4 * page.len() < mds::MAX_PAGE_BYTES_PER_COMPILE);
    for (entries, import) in [(1, false), (8, false), (1, true), (8, true)] {
        let mut source = String::from("---\ndata:\n");
        for i in 0..entries {
            use std::fmt::Write;
            writeln!(source, "  rules{i}: {{pages: ./pages, root: ./}}").unwrap();
        }
        source.push_str("---\n");
        let expected = if import {
            source.push_str(
                "@import \"./pages/0.md\" as imported\n{{length(rules0)}} {{imported.id}}\n",
            );
            "4 pages/0\n"
        } else {
            source.push_str("{{length(rules0)}}\n");
            "4\n"
        };
        let mut files = HashMap::from([("entry.mds".into(), source)]);
        for i in 0..4 {
            files.insert(format!("pages/{i}.md"), page.clone());
        }
        let result = mds::compile_virtual(files, "entry.mds", None);
        if entries == 1 {
            let result = result.unwrap();
            assert_eq!(result.pages.len(), 4);
            assert_eq!(result.into_markdown().unwrap(), expected);
        } else {
            let error = result.unwrap_err().serialize();
            assert_eq!(error.code, "mds::resource_limit");
            assert!(error.message.contains("compile memory exceeds"));
        }
    }
}

struct CandidateReadFs {
    fs: VirtualFs,
    reads: Arc<AtomicUsize>,
}

impl FileSystem for CandidateReadFs {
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
        if key.starts_with("pages/") {
            self.reads.fetch_add(1, Ordering::Relaxed);
        }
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
        self.fs.list_dir(dir, max_entries)
    }

    fn read_listed(&self, dir: &str, name: &str) -> Result<(String, String), MdsError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.fs.read_listed(dir, name)
    }

    fn verify_listed(&self, dir: &str, name: &str) -> Result<String, MdsError> {
        self.fs.verify_listed(dir, name)
    }
}

#[test]
fn compile_walk_refuses_case_collisions_before_candidate_reads() {
    let compile = |a, b| {
        let reads = Arc::new(AtomicUsize::new(0));
        let fs = CandidateReadFs {
            fs: VirtualFs::new(HashMap::from([
                ("entry.mds".into(), COLLECTION.into()),
                (format!("pages/{a}"), RULE.into()),
                (format!("pages/{b}"), RULE.into()),
            ])),
            reads: Arc::clone(&reads),
        };
        let result = mds::compile_virtual_fs(fs, "entry.mds", None, Default::default());
        (result, reads.load(Ordering::Relaxed))
    };
    let (result, reads) = compile("A.md", "b.md");
    assert_eq!(result.unwrap().dependencies, ["pages/A.md", "pages/b.md"]);
    assert_eq!(reads, 2);

    for (a, b) in [("A.md", "a.md"), ("Rules/a.md", "rules/a.md")] {
        let (result, reads) = compile(a, b);
        assert_code(result, "mds::data");
        assert_eq!(reads, 0, "candidate reads for {a} and {b}");
    }
}

#[test]
fn native_admission_keeps_listings_and_candidate_reads_separate() {
    let p = Project::new();
    let entry = p.temp.path().join("entry.mds");
    fs::write(&entry, COLLECTION).unwrap();
    fs::write(p.child("a.md"), RULE).unwrap();
    let (set, result) = mds::page_read_set_native_fs(p.fs, &entry, None, None);
    result.unwrap();
    let set = Arc::new(set);
    let fs = NativeFs::new().with_read_admission(Arc::clone(&set));
    fs.resolve_entry(entry.to_str().unwrap()).unwrap();
    let root = set.project_root().unwrap();
    let dir = fs.normalize_list_dir(root, "./pages").unwrap();
    assert_eq!(set.walked_directories().collect::<Vec<_>>(), [(&*dir, 1)]);
    assert_code(fs.list_dir(root, 10), "mds::io");
    fs::write(p.temp.path().join("pages/new.md"), RULE).unwrap();
    fs.list_dir(&dir, 10).unwrap();
    let (key, text) = fs.read_listed(&dir, "a.md").unwrap();
    assert_eq!(set.listed_candidates().collect::<Vec<_>>(), [&*key]);
    assert_eq!(text, RULE);
    assert_eq!(fs.verify_listed(&dir, "a.md").unwrap(), key);
    assert_code(fs.read_listed(&dir, "new.md"), "mds::io");
    assert_code(fs.verify_listed(&dir, "new.md"), "mds::io");
    assert_code(fs.read(&key), "mds::io");
}

#[test]
fn run_memo_reuses_a_listing_across_sources_with_different_roots() {
    let p = Project::new();
    let first = p.temp.path().join("first.mds");
    let second = p.temp.path().join("second.mds");
    fs::write(&first, COLLECTION).unwrap();
    fs::write(&second, COLLECTION.replace("root: ./pages", "root: ./")).unwrap();
    fs::write(p.child("a.md"), RULE).unwrap();
    let mut memo = mds::PageWalkMemo::new(2, 1024);
    let run = |path: &Path, memo: &mut _| {
        mds::page_read_set_native_fs_with_memo(NativeFs::new(), path, None, None, memo)
    };
    let (a, result) = run(&first, &mut memo);
    result.unwrap();
    fs::write(p.temp.path().join("pages/new.md"), RULE).unwrap();
    let (b, result) = run(&second, &mut memo);
    result.unwrap();
    assert_eq!(
        a.listed_candidates().collect::<Vec<_>>(),
        b.listed_candidates().collect::<Vec<_>>()
    );
    let (_, result) = run(&second, &mut mds::PageWalkMemo::new(2, 1024));
    assert_code(result, "mds::resource_limit");
}

#[test]
fn a_collection_and_an_import_read_each_page_once_and_keep_distinct_ids() {
    use std::cell::Cell;
    thread_local! {
        static READS: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    }
    let p = Project::with_digest(|bytes| {
        READS.with(|reads| {
            let (a, q) = reads.get();
            reads.set((
                a + usize::from(bytes == RULE.as_bytes()),
                q + usize::from(bytes == b"---\ntype: Fact\n---\n"),
            ));
        });
        [0; 32]
    });
    let entry = p.temp.path().join("entry.mds");
    let source = "---\ndata: {rules: {pages: ./pages}}\n---\n@import \"./pages/sub/a.md\" as a\n{{a.id}}\n@for rule in rules:\n{{rule.id}}\n@end\n";
    fs::write(&entry, source).unwrap();
    fs::create_dir(p.child("sub")).unwrap();
    fs::write(p.child("sub/index.md"), "---\n").unwrap();
    fs::write(p.child("sub/a.md"), RULE).unwrap();
    fs::write(p.child("q.md"), "---\ntype: Fact\n---\n").unwrap();
    let result = mds::compile_native_fs(p.fs, &entry, None, Default::default()).unwrap();
    READS.with(|reads| assert_eq!(reads.get(), (1, 1)));
    assert!(result
        .pages
        .iter()
        .map(|page| page.id.as_str())
        .eq(["a", "pages/q"]));
    assert_dependency_order(
        &result,
        &["pages/sub/a.md", "pages/sub/index.md", "pages/q.md"],
    );
    assert_eq!(result.into_markdown().unwrap(), "a\npages/q\npages/sub/a\n");
}

#[test]
fn both_collection_roots_bind_their_ids_and_the_first_supplies_provenance() {
    for (first, second) in [("./pages", "./"), ("./", "./pages")] {
        let source = format!("---\ndata:\n  first: {{pages: ./pages, root: {first}}}\n  second: {{pages: ./pages, root: {second}}}\n---\n@for rule in first:\n{{{{rule.id}}}}\n@end\n@for rule in second:\n{{{{rule.id}}}}\n@end\n");
        let files = HashMap::from([
            ("entry.mds".into(), source),
            ("pages/a.md".into(), RULE.into()),
        ]);
        let result = mds::compile_virtual(files, "entry.mds", None).unwrap();
        let ids = if first == "./pages" {
            ["a", "pages/a"]
        } else {
            ["pages/a", "a"]
        };
        assert!(result
            .pages
            .iter()
            .map(|page| page.id.as_str())
            .eq([ids[0]]));
        assert_eq!(result.dependencies, ["pages/a.md"]);
        assert_eq!(
            result.into_markdown().unwrap(),
            format!("{}\n{}\n", ids[0], ids[1])
        );
    }
}

#[test]
fn runtime_replacement_does_not_list_or_read_an_existing_collection() {
    let p = Project::new();
    let entry = p.temp.path().join("entry.mds");
    fs::write(&entry, COLLECTION.replace("Hello.", "{{rules}}")).unwrap();
    fs::write(p.child("a.md"), RULE).unwrap();
    let vars = HashMap::from([("rules".into(), mds::Value::from("runtime"))]);
    let (set, result) = mds::page_read_set_native_fs(NativeFs::new(), &entry, Some(&vars), None);
    result.unwrap();
    assert_eq!(set.walked_directories().count(), 0);
    let admitted = p.fs.with_read_admission(Arc::new(set));
    // A list call on the replay path would fail admission.
    let result = mds::compile_native_fs(admitted, &entry, Some(vars), Default::default()).unwrap();
    assert!(result.dependencies.is_empty());
    assert!(result.pages.is_empty());
    assert_eq!(p.log.digests().len(), 1);
    assert_eq!(result.into_markdown().unwrap(), "runtime\n");
}

#[test]
fn failed_collection_lookups_track_the_declaring_directory() {
    let p = Project::new();
    let entry = p.temp.path().join("entry.mds");
    fs::write(&entry, "@import \"./pages/part.mds\" as part\n{{part}}\n").unwrap();
    fs::write(p.child("part.mds"), collection_source("./missing")).unwrap();
    let walk = || mds::page_read_set_native_fs(NativeFs::new(), &entry, None, None);
    let (set, result) = walk();
    assert_code(result, "mds::file_not_found");
    let attempted = Path::new(&p.base).join("pages/missing");
    assert!(set
        .failed_attempts()
        .map(Path::new)
        .eq([attempted.as_path()]));
    fs::create_dir(&attempted).unwrap();
    let (set, result) = walk();
    result.unwrap();
    assert!(set.failed_attempts().next().is_none());
    assert!(set
        .walked_directories()
        .any(|(key, _)| Path::new(key) == attempted));
}

#[test]
fn runtime_replacement_lists_nothing_in_preflight() {
    let p = Project::new();
    let entry = p.temp.path().join("entry.mds");
    fs::write(&entry, collection_source("./missing")).unwrap();
    let vars = std::collections::HashMap::from([("rules".into(), mds::Value::Null)]);
    let (set, result) = mds::page_read_set_native_fs(NativeFs::new(), &entry, Some(&vars), None);
    result.unwrap();
    assert_eq!(set.walked_directories().count(), 0);
    assert_eq!(set.listed_candidates().count(), 0);
    assert_code(
        mds::page_read_set_native_fs(p.fs, &entry, None, None).1,
        "mds::file_not_found",
    );
}

#[test]
fn compile_reports_each_walked_directory_and_its_sorted_names() {
    let modules = std::collections::HashMap::from([
        ("main.mds".to_owned(), "---\ndata:\n  first: {pages: ./rules, root: ./rules}\n  second: {pages: ./rules, root: ./rules}\n---\nOutput\n".to_owned()),
        ("rules/a.md".to_owned(), RULE.to_owned()),
        ("rules/sub/b.md".to_owned(), RULE.to_owned()),
        ("rules/log.md".to_owned(), "log".to_owned()),
        ("rules/asset".to_owned(), "asset".to_owned()),
    ]);
    let result = mds::compile_virtual(modules, "main.mds", None).unwrap();
    let dirs: std::collections::BTreeMap<_, _> = result
        .dependency_dirs
        .iter()
        .map(|dir| (dir.path(), dir.names()))
        .collect();
    assert_eq!(result.dependency_dirs.len(), 2);
    assert_eq!(dirs["rules"], ["a.md", "sub"]);
    assert_eq!(dirs["rules/sub"], ["b.md"]);
    assert!(serde_json::to_value(&result)
        .unwrap()
        .get("dependency_dirs")
        .is_none());
    assert!(result.to_canonical_json().get("dependencyDirs").is_none());
}
