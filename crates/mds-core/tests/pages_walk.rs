//! Filesystem limits and identity checks for collection walks.

use mds::{
    DirEntryKind, FileSystem, MdsError, NativeFs, ReadLog, VirtualFs, MAX_PAGE_WALK_ENTRIES,
};
use std::{fs, path::Path, sync::Arc};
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

struct Project {
    temp: TempDir,
    fs: NativeFs,
    base: String,
    log: Arc<ReadLog>,
}

impl Project {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        fs::create_dir(temp.path().join("pages")).unwrap();
        let log = Arc::new(ReadLog::with_digest(|_| [0; 32]));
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

#[cfg(unix)]
#[test]
fn native_link_replacement_of_listed_directory_is_refused() {
    let p = Project::new();
    fs::create_dir(p.child("sub")).unwrap();
    fs::create_dir(p.temp.path().join("outside")).unwrap();
    fs::write(p.temp.path().join("outside/a.md"), "outside").unwrap();
    let pages = p.pages();
    assert_eq!(
        p.fs.list_dir(&pages, 1).unwrap()[0].kind,
        DirEntryKind::Directory
    );
    fs::rename(p.child("sub"), p.temp.path().join("old")).unwrap();
    std::os::unix::fs::symlink(p.temp.path().join("outside"), p.child("sub")).unwrap();
    let sub = Path::new(&pages).join("sub");
    assert_code(p.fs.list_dir(sub.to_str().unwrap(), 1), "mds::io");
    assert!(p.log.digests().is_empty());
}

#[cfg(windows)]
#[test]
fn windows_listing_classifies_junction_as_link() {
    let p = Project::new();
    fs::create_dir(p.child("sub")).unwrap();
    assert!(std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(p.child("junction"))
        .arg(p.child("sub"))
        .status()
        .unwrap()
        .success());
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
