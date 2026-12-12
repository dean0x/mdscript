//! Exercise OKF page inputs and outputs through the CLI.

mod common;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::{Output, Stdio};

const IMPORT: &str = "@import \"./rule.md\" as rule\n";
const PAGE: &str = "---\ntype: Rule\ntitle: Approve\n---\n";

fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".mdsroot"), "").unwrap();
    fs::write(dir.path().join("mds.json"), "{}").unwrap();
    for (name, text) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    dir
}

fn run(root: &Path, args: &[&str]) -> Output {
    common::mds_bin()
        .current_dir(root)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn expect_success(out: &Output) {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn expect_exit(out: &Output, code: i32, message: &str) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(code), "{stderr}");
    assert!(
        common::diagnostic_contains(&stderr, message),
        "expected {message:?}: {stderr}"
    );
}

const COLLECTION_HEADER: &str = "---\ndata:\n  rules: {pages: ./rules, root: ./rules}\n---\n";

#[test]
fn build_sorts_collection_ids_by_bytes() {
    let source = format!("{COLLECTION_HEADER}@for rule in rules:\n{{{{rule.id}}}}\n@end\n");
    let p = project(&[
        ("main.mds", &source),
        ("rules/a/b.md", PAGE),
        ("rules/a-b.md", PAGE),
        ("rules/a.md", PAGE),
        ("rules/B.md", PAGE),
    ]);
    let out = run(p.path(), &["build", "main.mds", "-o", "-"]);
    expect_success(&out);
    assert_eq!(out.stdout, b"B\na\na-b\na/b\n");
}

#[test]
fn build_selects_collection_by_cli_stage() {
    let source = format!("{COLLECTION_HEADER}@for rule in rules:\n@if contains(rule.tags, stage):\n{{{{rule.id}}}}\n@end\n@end\n");
    let p = project(&[
        ("main.mds", &source),
        (
            "rules/a.md",
            "---\ntype: Rule\ntags: [release, docs]\n---\n",
        ),
        ("rules/b.md", "---\ntype: Rule\ntags: draft\n---\n"),
        ("rules/c.md", "---\ntype: Rule\ntags: release\n---\n"),
    ]);
    let out = run(
        p.path(),
        &["build", "main.mds", "-o", "-", "--set", "stage=release"],
    );
    expect_success(&out);
    assert_eq!(out.stdout, b"a\nc\n");
}

#[test]
fn check_pages_exits_three_one_directory_over_the_depth_cap() {
    let p = project(&[("main.mds", COLLECTION_HEADER), ("rules/a.md", PAGE)]);
    let mut path = p.path().join("rules");
    for _ in 0..mds::MAX_PAGE_DEPTH {
        path.push("d");
    }
    fs::create_dir_all(&path).unwrap();
    expect_success(&run(p.path(), &["check", "--pages", "main.mds"]));
    fs::create_dir(path.join("d")).unwrap();
    expect_exit(
        &run(p.path(), &["check", "--pages", "main.mds"]),
        3,
        "mds::resource_limit",
    );
}

#[test]
fn check_pages_reports_a_link_without_reading_its_target() {
    let bad = "---\ntype: [bad\n---\n";
    let regular = "---\ntype: Rule\nstatus: deprecated\n---\n";
    let p = project(&[
        ("main.mds", COLLECTION_HEADER),
        ("rules/regular.md", regular),
        ("bad.md", bad),
    ]);
    let link = p.path().join("rules/link.md");
    if !common::make_symlink(&p.path().join("bad.md"), &link) {
        return;
    }
    let out = run(p.path(), &["check", "--pages", "main.mds"]);
    expect_success(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.lines().any(|line| line.contains("page-skipped")
            && line.contains("link.md")
            && line.contains("symbolic link")),
        "{stderr}"
    );
    assert!(
        stderr
            .lines()
            .any(|line| line.contains("page-deprecated") && line.contains("regular.md")),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn check_pages_reports_a_fifo_instead_of_reading_it() {
    use std::os::unix::ffi::OsStrExt;
    let p = project(&[("main.mds", COLLECTION_HEADER), ("rules/regular.md", PAGE)]);
    let fifo =
        std::ffi::CString::new(p.path().join("rules/pipe.md").as_os_str().as_bytes()).unwrap();
    // SAFETY: The CString is valid for the call and names a new file in the fixture.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let out = run(p.path(), &["check", "--pages", "main.mds"]);
    expect_success(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.lines().any(|line| line.contains("page-skipped")
            && line.contains("pipe.md")
            && line.contains("special file")),
        "{stderr}"
    );
}

#[test]
fn build_renders_page_title_and_normalizes_body_for_markdown() {
    let source = format!("{IMPORT}# {{{{rule.meta.title}}}}\n{{{{rule.body}}}}\n");
    let page = "---\r\ntype: Rule\r\ntitle: Approve\r\n---\r\nOne\r\nTwo\r\n\r\n";
    let dir = project(&[("main.mds", &source), ("rule.md", page)]);
    let root = dir.path();

    expect_success(&run(root, &["build", "main.mds"]));
    assert_eq!(
        fs::read(root.join("main.md")).unwrap(),
        b"# Approve\nOne\nTwo\n"
    );
}

#[test]
fn a_case_variant_can_serve_as_a_page_and_an_index() {
    const INDEX_IMPORT: &str = "@import \"./kb/Index.md\" as index\n";
    const RULE_IMPORT: &str = "@import \"./kb/rule.md\" as rule\n";
    let dir = project(&[("kb/Index.md", PAGE), ("kb/rule.md", PAGE)]);
    let root = dir.path();
    match fs::metadata(root.join("kb/index.md")) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skip: temp directory has case-sensitive file names");
            return;
        }
        Err(err) => panic!("cannot check file name case: {err}"),
    }

    for imports in [[INDEX_IMPORT, RULE_IMPORT], [RULE_IMPORT, INDEX_IMPORT]] {
        fs::write(
            root.join("main.mds"),
            format!(
                "{}{}{{{{index.id}}}}: {{{{index.meta.title}}}}, {{{{rule.id}}}}\n",
                imports[0], imports[1]
            ),
        )
        .unwrap();
        expect_success(&run(root, &["check", "main.mds"]));
        expect_success(&run(root, &["build", "main.mds"]));
        assert_eq!(
            fs::read(root.join("main.md")).unwrap(),
            b"Index: Approve, rule\n"
        );
    }
}

#[test]
fn a_deleted_page_reports_the_import_line_on_build_and_check() {
    let source = format!("# Title\n{IMPORT}{{{{rule.meta.title}}}}\n");
    let dir = project(&[("main.mds", &source), ("rule.md", PAGE)]);
    let root = dir.path();
    expect_success(&run(root, &["check", "main.mds"]));
    expect_success(&run(root, &["build", "main.mds"]));
    fs::remove_file(root.join("rule.md")).unwrap();

    for cmd in ["build", "check"] {
        let out = run(root, &[cmd, "main.mds"]);
        expect_exit(&out, 2, "mds::file_not_found");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("main.mds:2:"), "{stderr}");
        assert!(stderr.contains(IMPORT.trim_end()), "{stderr}");
    }
    assert_eq!(
        fs::read(root.join("main.md")).unwrap(),
        b"# Title\nApprove\n"
    );
}

#[test]
fn build_refuses_a_page_as_the_entry() {
    let dir = project(&[("rule.md", PAGE)]);
    let root = dir.path();
    let out = run(root, &["build", "rule.md", "-o", "out.md"]);

    expect_exit(&out, 2, "mds::not_mds");
    assert!(!root.join("out.md").exists());
    assert_eq!(fs::read(root.join("rule.md")).unwrap(), PAGE.as_bytes());

    fs::write(root.join("rule.md"), "---\ntype: mds\n---\nModule\n").unwrap();
    expect_success(&run(root, &["build", "rule.md", "-o", "out.md"]));
    assert_eq!(fs::read(root.join("out.md")).unwrap(), b"Module\n");
}

#[test]
fn an_output_cannot_replace_a_page_or_its_bundle_index() {
    const INDEX: &str = "---\ntitle: Bundle\n---\n";
    let dir = project(&[
        (
            "main.mds",
            "@import \"./kb/rule.md\" as rule\n{{rule.id}}\n",
        ),
        ("kb/rule.md", PAGE),
        ("kb/index.md", INDEX),
    ]);
    let root = dir.path();

    expect_exit(
        &run(root, &["build", "main.mds", "-o", "out.md"]),
        0,
        "Compiled to",
    );
    assert_eq!(fs::read(root.join("out.md")).unwrap(), b"rule\n");
    for (target, before) in [("kb/rule.md", PAGE), ("kb/index.md", INDEX)] {
        let out = run(root, &["build", "main.mds", "-o", target]);
        expect_exit(&out, 2, "mds::io");
        assert!(String::from_utf8_lossy(&out.stderr)
            .contains("refusing to replace a file this run reads"));
        assert_eq!(fs::read(root.join(target)).unwrap(), before.as_bytes());
    }
}

#[test]
fn build_refuses_a_module_header_from_a_page_body() {
    let source = format!("{IMPORT}{{{{rule.body}}}}\n");
    let dir = project(&[
        ("main.mds", &source),
        ("rule.md", &format!("{PAGE}Plain text.\n")),
    ]);
    let root = dir.path();
    expect_success(&run(root, &["build", "main.mds"]));
    let output = root.join("main.md");
    assert_eq!(fs::read(&output).unwrap(), b"Plain text.\n");
    fs::remove_file(&output).unwrap();
    fs::write(
        root.join("rule.md"),
        format!("{PAGE}---\r\ntype: mds\r\n---\r\nText.\r\n"),
    )
    .unwrap();

    let out = run(root, &["build", "main.mds"]);
    expect_exit(&out, 1, "mds::data");
    assert!(String::from_utf8_lossy(&out.stderr).contains("a compile that binds a page, data file"));
    assert!(!output.exists());
}

#[test]
fn build_refuses_a_module_header_from_a_rendered_page_title() {
    let source = format!("{IMPORT}---\ntype: Rule\ntitle: {{{{rule.meta.title}}}}\n---\n");
    let dir = project(&[
        ("main.mds", &source),
        ("rule.md", "---\ntype: Rule\ntitle: x\n---\n"),
    ]);
    let root = dir.path();
    expect_success(&run(root, &["build", "main.mds"]));
    let output = root.join("main.md");
    assert_eq!(
        fs::read(&output).unwrap(),
        b"---\ntype: Rule\ntitle: x\n---\n"
    );
    fs::remove_file(&output).unwrap();
    fs::write(
        root.join("rule.md"),
        "---\ntype: Rule\ntitle: \"x\\ntype: mds\"\n---\n",
    )
    .unwrap();

    let out = run(root, &["build", "main.mds"]);
    expect_exit(&out, 1, "mds::data");
    assert!(String::from_utf8_lossy(&out.stderr).contains("a compile that binds a page, data file"));
    assert!(!output.exists());
}

#[test]
fn a_generated_page_has_a_fence_and_a_valid_page_header() {
    let dir = project(&[
        (
            "rule.mds",
            "---\ntype: Rule\ntitle: X\ndata:\n  cfg: ./cfg.json\n---\n{{cfg.text}}\n",
        ),
        ("cfg.json", r#"{"text":"Page text"}"#),
        (
            "reader.mds",
            &format!("{IMPORT}{{{{rule.type}}}} {{{{rule.meta.title}}}}\n{{{{rule.body}}}}\n"),
        ),
    ]);
    let root = dir.path();
    expect_exit(&run(root, &["build", "rule.mds"]), 0, "Compiled to");
    let text = fs::read_to_string(root.join("rule.md")).unwrap();
    assert_eq!(text.split('\n').next(), Some("---"));
    assert!(!text.contains("data:"));

    // Import the emitted header as an OKF page, not as an MDS module.
    expect_exit(&run(root, &["build", "reader.mds"]), 0, "Compiled to");
    assert_eq!(
        fs::read(root.join("reader.md")).unwrap(),
        b"Rule X\nPage text\n"
    );
}

#[test]
fn a_generated_subdirectory_index_has_no_frontmatter() {
    let dir = project(&[
        (
            "kb/index.mds",
            "---\ndata:\n  cfg: ./cfg.json\n---\n{{cfg.text}}\n",
        ),
        ("kb/cfg.json", r##"{"text":"# Bundle"}"##),
    ]);
    let root = dir.path();

    expect_exit(&run(root, &["build", "."]), 0, "1 built");
    assert_eq!(fs::read(root.join("kb/index.md")).unwrap(), b"# Bundle\n");
}

#[test]
fn build_exits_three_at_one_page_over_the_file_cap() {
    let dir = project(&[]);
    let root = dir.path();
    let mut source = String::new();
    for n in 0..mds::MAX_PAGE_FILES {
        fs::write(root.join(format!("rule{n}.md")), PAGE).unwrap();
        writeln!(source, "@import \"./rule{n}.md\" as rule{n}").unwrap();
    }
    let entry = root.join("main.mds");
    source.push_str("{{rule0.meta.title}}\n");
    fs::write(&entry, &source).unwrap();
    expect_success(&run(root, &["build", "main.mds"]));
    let output = root.join("main.md");
    assert_eq!(fs::read(&output).unwrap(), b"Approve\n");
    fs::remove_file(&output).unwrap();
    fs::write(root.join("extra.md"), PAGE).unwrap();
    fs::write(entry, format!("@import \"./extra.md\" as extra\n{source}")).unwrap();

    let out = run(root, &["build", "main.mds"]);
    expect_exit(&out, 3, "mds::resource_limit");
    assert!(String::from_utf8_lossy(&out.stderr).contains("too many OKF page inputs"));
    assert!(!output.exists());
}

const PAGE_CANDIDATE: &str = "would write a page candidate inside a walked collection";
const CREATE_DIRECTORY: &str = "would create a directory inside a walked collection";

#[test]
fn build_refuses_collection_candidate_outputs() {
    let p = project(&[
        ("main.mds", &format!("{COLLECTION_HEADER}Outside\n")),
        ("rules/deep/rule.md", PAGE),
    ]);
    let root = p.path();
    for (target, reason) in [
        ("rules/new.md", PAGE_CANDIDATE),
        ("rules/deep/new.MD", PAGE_CANDIDATE),
        ("rules/deep/../new.md", PAGE_CANDIDATE),
        ("rules/missing/new.md", CREATE_DIRECTORY),
        ("rules/missing/out.json", CREATE_DIRECTORY),
        (
            "rules/deep/rule.md/new.md",
            "cannot resolve a write against a walked collection",
        ),
    ] {
        let out = run(root, &["build", "main.mds", "-o", target]);
        expect_exit(&out, 2, "mds::io");
        expect_exit(&out, 2, reason);
        assert!(!root.join("rules/new.md").exists());
        assert!(!root.join("rules/deep/new.MD").exists());
        assert!(!root.join("rules/missing").exists());
    }
    expect_success(&run(root, &["build", "main.mds", "-o", "out/result.md"]));
    assert_eq!(fs::read(root.join("out/result.md")).unwrap(), b"Outside\n");
}

#[cfg(windows)]
#[test]
fn collection_guard_checks_the_name_windows_opens() {
    let p = project(&[("main.mds", COLLECTION_HEADER), ("rules/rule.md", PAGE)]);
    for target in ["rules/new.md.", "rules/new.MD "] {
        let out = run(p.path(), &["build", "main.mds", "-o", target]);
        expect_exit(
            &out,
            2,
            "would write a page candidate inside a walked collection",
        );
        assert!(!p.path().join("rules/new.md").exists());
    }
    expect_success(&run(p.path(), &["build", "main.mds", "-o", "rules/log.md"]));
    assert!(p.path().join("rules/log.md").is_file());
}

#[cfg(unix)]
#[test]
fn build_checks_the_collection_at_the_resolved_output_parent() {
    let p = project(&[
        ("main.mds", &format!("{COLLECTION_HEADER}Outside\n")),
        ("rules/deep/rule.md", PAGE),
    ]);
    let root = p.path();
    std::os::unix::fs::symlink("rules/deep", root.join("alias")).unwrap();
    for (target, reason) in [
        ("alias/new.md", PAGE_CANDIDATE),
        ("rules/missing/../../outside.json", CREATE_DIRECTORY),
    ] {
        let out = run(root, &["build", "main.mds", "-o", target]);
        expect_exit(&out, 2, reason);
    }
    assert!(!root.join("rules/deep/new.md").exists());
    assert!(!root.join("rules/missing").exists());
    assert!(!root.join("outside.json").exists());
}

#[test]
fn single_build_counts_sidecar_and_manifest_before_any_write() {
    let source = format!("{COLLECTION_HEADER}Built\n");
    let p = project(&[("main.mds", &source), ("rules/sub/log.md", "Old\n")]);
    let root = p.path();
    for i in 2..mds::MAX_PAGE_WALK_ENTRIES {
        fs::write(root.join(format!("rules/sub/{i}.txt")), "").unwrap();
    }
    let args = ["build", "main.mds", "-o", "rules/sub/log.md"];
    let run_with = |extra: &[&str]| run(root, &[args.as_slice(), extra].concat());
    let main = root.join("rules/sub/log.md");
    let map = root.join("rules/sub/log.md.map");
    let manifest = root.join("rules/sub/run.json");
    for extra in [
        &["--source-map"][..],
        &["--manifest", "rules/sub/run.json"][..],
    ] {
        let out = run_with(extra);
        expect_exit(
            &out,
            3,
            "exceeds its entry limit when outputs of the run count",
        );
        assert_eq!(fs::read(&main).unwrap(), b"Old\n");
        assert!(!map.exists());
        assert!(!manifest.exists());
    }
    expect_success(&run_with(&[]));
    assert_eq!(fs::read(&main).unwrap(), b"Built\n");
}

#[test]
fn build_refuses_an_index_this_compile_probes() {
    let implicit = "---\ndata:\n  rules: {pages: ./kb/rules}\n---\n# Index\n";
    let p = project(&[("main.mds", implicit), ("kb/rules/a.md", PAGE)]);
    let root = p.path();
    let index = root.join("kb/index.md");
    let args = ["build", "main.mds", "-o", "kb/index.md"];

    let out = run(root, &args);
    expect_exit(&out, 2, "refusing to replace an index this compile probes");
    assert!(!index.exists());

    let explicit = implicit.replace("./kb/rules}", "./kb/rules, root: ./kb/rules}");
    fs::write(root.join("main.mds"), explicit).unwrap();
    expect_success(&run(root, &args));
    assert_eq!(fs::read(index).unwrap(), b"# Index\n");
}

#[test]
fn collection_index_output_requires_an_explicit_root() {
    const INDEX: &str = "---\ntitle: Prior index\n---\n";
    for mode in ["kb/index.mds", "kb"] {
        let p = project(&[("kb/index.md", INDEX), ("kb/rule.md", PAGE)]);
        let root = p.path();
        let entry = root.join("kb/index.mds");
        if mode == "kb" {
            fs::write(root.join("kb/log.mds"), "Other\n").unwrap();
        }
        for (declaration, allowed) in [("{pages: ./}", false), ("{pages: ./, root: ./}", true)] {
            fs::write(
                &entry,
                format!("---\ndata:\n  rules: {declaration}\n---\n# Index\n"),
            )
            .unwrap();
            let out = run(root, &["build", mode]);
            if allowed {
                expect_success(&out);
                assert_eq!(fs::read(root.join("kb/index.md")).unwrap(), b"# Index\n");
            } else {
                expect_exit(&out, 2, "mds::io");
                assert!(!root.join("kb/log.md").exists());
                assert_eq!(
                    fs::read(root.join("kb/index.md")).unwrap(),
                    INDEX.as_bytes()
                );
            }
        }
    }
}
