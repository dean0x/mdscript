use super::*;
use crate::{NativeFs, VirtualFs};
use std::collections::HashMap;

const RULE: &str = "---\ntype: Rule\n---\nBody.\n";

fn read(
    fs: &dyn FileSystem,
    base: &str,
    root: Option<&str>,
) -> Result<(Vec<Arc<Value>>, Walk), MdsError> {
    Walk::read_collection(
        fs,
        base,
        "./pages",
        root,
        &mut PageRegistry::default(),
        &mut MemBudget::default(),
    )
}

fn ids(items: &[Arc<Value>]) -> Vec<&str> {
    items
        .iter()
        .map(|item| match item.as_ref() {
            Value::Object(members) => match &members["id"] {
                Value::String(id) => id.as_str(),
                _ => panic!("expected a page id"),
            },
            _ => panic!("expected a page value"),
        })
        .collect()
}

fn code(error: MdsError) -> String {
    error.serialize().code
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn native_and_virtual_items_use_the_same_id_order() {
    let temp = tempfile::tempdir().unwrap();
    let native = NativeFs::new();
    let base = native
        .anchor_base_dir(temp.path().to_str().unwrap())
        .unwrap();
    let mut files = HashMap::new();
    for (key, text) in [
        ("pages/B.md", RULE),
        ("pages/a.md", RULE),
        ("pages/a-b.MD", RULE),
        ("pages/a/b.md", RULE),
        ("pages/a/index.md", "---\n"),
        ("pages/Readme.md", "no header"),
        ("pages/.hidden/c.md", RULE),
        ("pages/NoDe_MoDuLeS/d.md", RULE),
        ("pages/log.md", RULE),
        ("pages/img.png", RULE),
        ("pages/mod.md", "---\ntype: mds\n---\n"),
        ("pages/ambiguous.md", "---\ntype: mds # note\n---\n"),
        ("pages/open.md", "---\ntype: Rule\n"),
        ("pages/list.md", "---\n- Rule\n---\n"),
    ] {
        let path = temp.path().join(key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        files.insert(key.to_owned(), text.to_owned());
    }
    let virtual_fs = VirtualFs::new(files);
    for (fs, base) in [
        (&native as &dyn FileSystem, base.as_str()),
        (&virtual_fs, ""),
    ] {
        let (items, walk) = read(fs, base, Some("./pages")).unwrap();
        assert_eq!(ids(&items), ["B", "a", "a-b", "a/b"]);
        assert_eq!(walk.directories.iter().count(), 2);
        let names = walk
            .directories
            .iter()
            .find(|(dir, _)| Path::new(dir).ends_with("pages"))
            .unwrap()
            .1;
        assert_eq!(
            names,
            &[
                "B.md",
                "Readme.md",
                "a",
                "a-b.MD",
                "a.md",
                "ambiguous.md",
                "list.md",
                "mod.md",
                "open.md"
            ]
        );
        let reasons: Vec<_> = walk.skipped.iter().map(|(_, reason)| *reason).collect();
        assert_eq!(
            reasons,
            [
                "missing opening frontmatter fence",
                "ambiguous module marker",
                "frontmatter must be a mapping",
                "MDS module",
                "unclosed frontmatter (missing closing ---)"
            ]
        );
    }
}

#[test]
fn each_root_gets_its_own_id_and_only_the_first_use_gets_a_record() {
    let fs = VirtualFs::new(HashMap::from([
        ("pages/sub/a.md".into(), RULE.into()),
        ("pages/sub/index.md".into(), "---\n".into()),
    ]));
    for (first, second) in [("./pages", "./"), ("./", "./pages")] {
        let mut registry = PageRegistry::default();
        let mut mem = MemBudget::default();
        for root in [first, second] {
            let (items, _) =
                Walk::read_collection(&fs, "", "./pages", Some(root), &mut registry, &mut mem)
                    .unwrap();
            assert_eq!(
                ids(&items),
                [if root == "./pages" {
                    "sub/a"
                } else {
                    "pages/sub/a"
                }]
            );
        }
        assert_eq!(registry.read_inputs().count(), 1);
        assert_eq!(
            registry.records().map(|(_, id, ..)| id).collect::<Vec<_>>(),
            [if first == "./pages" {
                "sub/a"
            } else {
                "pages/sub/a"
            }]
        );
    }
    let (items, _) = read(&fs, "", None).unwrap();
    assert_eq!(ids(&items), ["pages/sub/a"]);
    for root in ["./pages/sub", "../outside", "./missing"] {
        let err = read(&fs, "", Some(root)).err().unwrap();
        assert_eq!(code(err), "mds::data");
    }
}

#[test]
fn aggregate_entries_include_skipped_assets_and_bound_the_next_listing() {
    let mut files: HashMap<_, _> = (0..MAX_PAGE_WALK_ENTRIES - 2)
        .map(|i| (format!("pages/{i}.png"), String::new()))
        .collect();
    files.insert("pages/sub/a.md".into(), RULE.into());
    assert_eq!(
        ids(&read(&VirtualFs::new(files.clone()), "", Some("./pages"))
            .unwrap()
            .0),
        ["sub/a"]
    );
    files.insert("pages/sub/.ignored".into(), String::new());
    assert_eq!(
        code(
            read(&VirtualFs::new(files), "", Some("./pages"))
                .err()
                .unwrap()
        ),
        "mds::resource_limit"
    );
}

#[test]
fn a_depth_of_sixteen_is_allowed_and_seventeen_is_refused() {
    for depth in [MAX_PAGE_DEPTH, MAX_PAGE_DEPTH + 1] {
        let path = format!("pages/{}a.md", "d/".repeat(depth));
        let fs = VirtualFs::new(HashMap::from([(path, RULE.into())]));
        let result = read(&fs, "", Some("./pages"));
        if depth == MAX_PAGE_DEPTH {
            assert_eq!(
                ids(&result.unwrap().0),
                [format!("{}a", "d/".repeat(depth))]
            );
        } else {
            assert_eq!(code(result.err().unwrap()), "mds::resource_limit");
        }
    }
}

#[test]
fn a_collection_and_imports_share_the_registry_file_cap() {
    use crate::limits::MAX_PAGE_FILES;
    let files = (0..MAX_PAGE_FILES)
        .map(|i| (format!("pages/{i}.md"), RULE.into()))
        .collect::<HashMap<_, _>>();
    let fs = VirtualFs::new(files);
    assert_eq!(
        read(&fs, "", Some("./pages")).unwrap().0.len(),
        MAX_PAGE_FILES
    );
    let mut registry = PageRegistry::default();
    let mut mem = MemBudget::default();
    registry
        .remember_page(
            &fs,
            super::super::ModuleRef::keyed("pages/0.md").typed("pages/0.md"),
            RULE.into(),
            &mut mem,
        )
        .unwrap();
    let (items, _) =
        Walk::read_collection(&fs, "", "./pages", Some("./pages"), &mut registry, &mut mem)
            .unwrap();
    assert_eq!(items.len(), MAX_PAGE_FILES);
    assert_eq!(registry.read_inputs().count(), MAX_PAGE_FILES);
    let mut registry = PageRegistry::default();
    let mut mem = MemBudget::default();
    registry
        .remember_page(
            &fs,
            super::super::ModuleRef::keyed("other.md").typed("other.md"),
            RULE.into(),
            &mut mem,
        )
        .unwrap();
    let err = Walk::read_collection(&fs, "", "./pages", Some("./pages"), &mut registry, &mut mem)
        .err()
        .unwrap();
    assert_eq!(code(err), "mds::resource_limit");
}

#[test]
fn collection_and_import_page_bytes_share_the_cap() {
    let cap = crate::limits::MAX_PAGE_BYTES_PER_COMPILE;
    let bytes_per_page = cap / 4;
    for excess in [0, 1] {
        let files = (0..4)
            .map(|i| {
                let size = bytes_per_page + usize::from(i == 3) * excess;
                (
                    format!("pages/{i}.md"),
                    format!("{RULE}{}", "x".repeat(size - RULE.len())),
                )
            })
            .collect::<HashMap<_, _>>();
        let mut registry = PageRegistry::default();
        let mut mem = MemBudget::default();
        // The usual memory cap intentionally bounds live page values below this
        // fixture. Raise only that cap to isolate the page input byte counter.
        mem.headroom = 4 * cap;
        let source = files["pages/0.md"].clone();
        let fs = VirtualFs::new(files);
        registry
            .remember_page(
                &fs,
                super::super::ModuleRef::keyed("pages/0.md").typed("pages/0.md"),
                source,
                &mut mem,
            )
            .unwrap();
        let result =
            Walk::read_collection(&fs, "", "./pages", Some("./pages"), &mut registry, &mut mem);
        if excess == 0 {
            assert_eq!(result.unwrap().0.len(), 4);
        } else {
            let err = result.err().unwrap();
            assert!(err.to_string().contains("bytes per compile"));
        }
    }
}

#[test]
fn a_page_missing_from_preflight_is_an_internal_error_only_for_imports() {
    use crate::resolver::{runtime_layer, ModuleCache, ModuleCtx};
    use crate::CompiledOutput;

    let root = ModuleCtx {
        key: "main.mds",
        file_str: "main.mds",
        source:
            "---\ndata:\n  rules: {pages: ./pages, root: ./pages}\n---\n\
                 @import \"./imported.md\" as p\n{{p.id}}\n@for rule in rules:\n{{rule.id}}\n@end\n",
        base_dir: "",
        runtime_vars: &runtime_layer(&HashMap::new()),
        origin: std::cell::OnceCell::new(),
    };
    for drop_import in [true, false] {
        let fs = VirtualFs::new(HashMap::from([
            ("imported.md".into(), RULE.into()),
            ("pages/q.md".into(), RULE.into()),
        ]));
        let mut cache = ModuleCache::compiling(Box::new(fs));
        let (mark, ready) = cache.begin_module(root.key, root.runtime_vars, 0);
        ready.unwrap();
        let preflight = cache
            .collect_data_preflight(&root, None, None, None)
            .unwrap();
        cache.source_snapshot = Some(preflight.snapshot);
        assert_eq!(
            cache
                .pages
                .read_inputs()
                .map(|(key, _)| key)
                .collect::<Vec<_>>(),
            ["imported.md"]
        );

        if drop_import {
            // Drop the page bytes but keep the preflight import edge.
            cache.pages.clear(&mut cache.budget.mem);
        }
        let result = cache.process_module_intrinsic(&root, false, &mut Vec::new());
        if drop_import {
            assert!(matches!(result, Err(MdsError::Internal)), "{result:?}");
        } else {
            assert_eq!(
                result.unwrap(),
                CompiledOutput::Markdown("imported\nq\n".into())
            );
        }
        cache.close_module(mark);
        cache.pop_resolving(root.key).unwrap();
    }
}

#[cfg(any(unix, windows))]
#[test]
fn registry_checks_listed_identity_on_a_memo_hit_without_reading_again() {
    use std::cell::Cell;
    let temp = tempfile::tempdir().unwrap();
    let pages = temp.path().join("pages");
    let file = pages.join("a.md");
    std::fs::create_dir(&pages).unwrap();
    std::fs::write(&file, RULE).unwrap();
    thread_local! { static READS: Cell<usize> = const { Cell::new(0) }; }
    let log = Arc::new(crate::ReadLog::with_digest(|_| {
        READS.with(|n| n.set(n.get() + 1));
        [0; 32]
    }));
    let fs = NativeFs::new().with_read_log(log);
    let base = fs.anchor_base_dir(temp.path().to_str().unwrap()).unwrap();
    let dir = fs.normalize_list_dir(&base, "./pages").unwrap();
    let key = fs.normalize_in_dir(&dir, "a.md").unwrap();
    let mut registry = PageRegistry::default();
    let mut mem = MemBudget::default();
    registry
        .remember_page(
            &fs,
            super::super::ModuleRef::keyed(&key).typed(&key),
            fs.read(&key).unwrap(),
            &mut mem,
        )
        .unwrap();
    std::fs::write(pages.join("q.md"), RULE).unwrap();
    let (items, _) = Walk::read_collection(
        &fs,
        &base,
        "./pages",
        Some("./pages"),
        &mut registry,
        &mut mem,
    )
    .unwrap();
    assert_eq!(ids(&items), ["a", "q"]);
    assert_eq!(READS.with(Cell::get), 2);
    fs.list_dir(&dir, 2).unwrap();
    std::fs::rename(&file, pages.join("prior")).unwrap();
    std::fs::write(&file, RULE).unwrap();
    let result = registry.listed_page(&fs, &dir, "a.md", &key, &dir, &mut mem);
    assert_eq!(code(result.unwrap_err()), "mds::io");
    assert_eq!(READS.with(Cell::get), 2);
}

struct ListOnly<F>(F);

impl<F: Fn(&str, usize) -> Vec<DirEntry> + Send + Sync> FileSystem for ListOnly<F> {
    fn resolve_entry(&self, _: &str) -> Result<String, MdsError> {
        unreachable!()
    }
    fn normalize_in_dir(&self, _: &str, _: &str) -> Result<String, MdsError> {
        unreachable!()
    }
    fn parent_dir(&self, _: &str) -> String {
        unreachable!()
    }
    fn read(&self, _: &str) -> Result<String, MdsError> {
        unreachable!()
    }
    fn is_markdown(&self, _: &str) -> bool {
        unreachable!()
    }
    fn list_dir(&self, dir: &str, budget: usize) -> Result<Vec<DirEntry>, MdsError> {
        Ok((self.0)(dir, budget))
    }
}

#[test]
fn listing_backend_gets_the_remaining_budget_and_cannot_return_more() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = AtomicUsize::new(0);
    let fs = ListOnly(|dir: &str, budget: usize| {
        calls.fetch_add(1, Ordering::Relaxed);
        if dir == "pages" {
            assert_eq!(budget, MAX_PAGE_WALK_ENTRIES);
            return vec![
                DirEntry::new(".asset", DirEntryKind::File),
                DirEntry::new("sub", DirEntryKind::Directory),
            ];
        }
        assert_eq!(dir, "pages/sub");
        assert_eq!(budget, MAX_PAGE_WALK_ENTRIES - 2);
        (0..=budget)
            .map(|i| DirEntry::new(format!(".{i}"), DirEntryKind::File))
            .collect()
    });
    let mut mem = MemBudget::default();
    let err = Scan::new(&fs, &mut mem, None, None, None)
        .enter("pages", "pages", 0)
        .unwrap_err();
    assert_eq!(code(err), "mds::resource_limit");
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn custom_listing_order_follows_the_target_contract() {
    let list = |names: [&str; 2]| {
        let fs = ListOnly(|_: &str, _| {
            names
                .map(|name| DirEntry::new(name, DirEntryKind::File))
                .into()
        });
        Scan::new(&fs, &mut MemBudget::default(), None, None, None).list("pages")
    };
    let sorted = list(["Z.md", "é.md"]).unwrap();
    let unsorted = list(["é.md", "Z.md"]);
    #[cfg(target_arch = "wasm32")]
    {
        let err = unsorted.unwrap_err().serialize();
        assert_eq!(err.code, "mds::io");
        assert_eq!(err.message, "directory listing is not in byte order");
        assert_eq!(sorted.len(), 2);
    }
    #[cfg(not(target_arch = "wasm32"))]
    assert_eq!(unsorted.unwrap(), sorted);
}

#[test]
fn byte_order_check_accepts_sorted_names_and_refuses_an_inversion() {
    let mut entries = ["Z.md", "é.md"].map(|name| DirEntry::new(name, DirEntryKind::File));
    require_sorted_listing(&entries).unwrap();
    entries.swap(0, 1);
    let error = require_sorted_listing(&entries).unwrap_err().serialize();
    assert_eq!(error.code, "mds::io");
    assert_eq!(error.message, "directory listing is not in byte order");
}

#[cfg(unix)]
#[test]
fn link_and_special_entries_are_skipped_with_reasons() {
    let temp = tempfile::tempdir().unwrap();
    let pages = temp.path().join("pages");
    std::fs::create_dir(&pages).unwrap();
    std::fs::write(pages.join("a.md"), RULE).unwrap();
    std::os::unix::fs::symlink(pages.join("a.md"), pages.join("link.md")).unwrap();
    assert!(std::process::Command::new("mkfifo")
        .arg(pages.join("pipe.md"))
        .status()
        .unwrap()
        .success());
    let fs = NativeFs::new();
    let base = fs.anchor_base_dir(temp.path().to_str().unwrap()).unwrap();
    let (items, walk) = read(&fs, &base, Some("./pages")).unwrap();
    assert_eq!(ids(&items), ["a"]);
    let skips = walk
        .skipped
        .iter()
        .map(|(path, reason)| {
            (
                Path::new(path).file_name().unwrap().to_str().unwrap(),
                *reason,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        skips,
        [("link.md", "symbolic link"), ("pipe.md", "special file")]
    );
}

#[cfg(target_os = "linux")]
#[test]
fn native_walk_skips_raw_assets_but_refuses_a_non_utf8_page_name() {
    use std::os::unix::ffi::OsStrExt;
    let temp = tempfile::tempdir().unwrap();
    let pages = temp.path().join("pages");
    std::fs::create_dir(&pages).unwrap();
    std::fs::write(pages.join("a.md"), RULE).unwrap();
    for name in [b".\xff.md".as_slice(), b"\xff.png"] {
        std::fs::write(pages.join(std::ffi::OsStr::from_bytes(name)), RULE).unwrap();
    }
    let fs = NativeFs::new();
    let base = fs.anchor_base_dir(temp.path().to_str().unwrap()).unwrap();
    assert_eq!(ids(&read(&fs, &base, Some("./pages")).unwrap().0), ["a"]);
    std::fs::write(pages.join(std::ffi::OsStr::from_bytes(b"\xff.md")), RULE).unwrap();
    let err = read(&fs, &base, Some("./pages")).err().unwrap().serialize();
    assert_eq!(err.code, "mds::data");
    assert!(err.message.contains("\\xFF.md"));
}

#[cfg(target_os = "linux")]
#[test]
fn native_walk_refuses_case_collisions() {
    let temp = tempfile::tempdir().unwrap();
    let pages = temp.path().join("pages");
    std::fs::create_dir(&pages).unwrap();
    for name in ["A.md", "a.md"] {
        std::fs::write(pages.join(name), RULE).unwrap();
    }
    let fs = NativeFs::new();
    let base = fs.anchor_base_dir(temp.path().to_str().unwrap()).unwrap();
    assert_eq!(
        code(read(&fs, &base, Some("./pages")).err().unwrap()),
        "mds::data"
    );
}
