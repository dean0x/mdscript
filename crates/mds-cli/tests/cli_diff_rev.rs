//! Revision diffs use only the two Git snapshots as source files.

mod common;
mod git_fixture;
#[allow(dead_code)] // This target uses a subset of the shared harness.
mod net_listener;

use git_fixture::{git_stdout, Repo as Fixture};
use net_listener::{
    assert_fails, cache_command, cached_module, code_and_stdout, http_item, stderr_of, Server,
};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

impl Fixture {
    fn diff_at(&self, dir: &Path, entry: &str, revs: [&str; 2]) -> Command {
        let mut cmd = cache_command(dir, &self.home, &["diff", entry]);
        self.git_env(&mut cmd);
        for rev in revs {
            cmd.arg(format!("--rev={rev}"));
        }
        cmd
    }

    fn diff(&self, entry: &str, revs: [&str; 2]) -> Command {
        self.diff_at(&self.repo, entry, revs)
    }
}

#[test]
fn revision_diff_reads_the_page_from_each_tree() {
    let fixture = Fixture::new();
    fixture.write(
        "main.mds",
        "@import \"./rule.md\" as rule\n{{rule.meta.title}}\n",
    );
    fixture.write("rule.md", "---\ntype: Rule\ntitle: Old\n---\n");
    fixture.commit("first");
    fixture.write("rule.md", "---\ntype: Rule\ntitle: New\n---\n");
    fixture.commit("second");
    fs::remove_file(fixture.repo.join("rule.md")).unwrap();

    let out = fixture
        .diff("main.mds", ["first", "second"])
        .output()
        .unwrap();
    let (code, patch) = code_and_stdout(&out);
    assert_eq!(code, Some(4), "{}", stderr_of(&out));
    assert!(patch.contains("-Old\n+New\n"));
    assert!(!fixture.repo.join("rule.md").exists());
    assert!(!fixture.repo.join("main.md").exists());
}

fn simple_repo() -> Fixture {
    let fixture = Fixture::new();
    fixture.write("main.mds", "one\n");
    fixture.commit("first");
    fixture
}

#[test]
fn a_dash_revision_in_either_position_is_refused_before_git() {
    let fixture = simple_repo();
    let control = fixture
        .diff("main.mds", ["first", "first"])
        .output()
        .unwrap();
    assert_eq!(code_and_stdout(&control), (Some(0), String::new()));

    for revs in [
        ["--output=unexpected", "first"],
        ["first", "--output=unexpected"],
    ] {
        for equals in [true, false] {
            let mut cmd = cache_command(&fixture.repo, &fixture.home, &["diff", "main.mds"]);
            fixture.git_env(&mut cmd);
            for rev in revs {
                if equals {
                    cmd.arg(format!("--rev={rev}"));
                } else {
                    cmd.args(["--rev", rev]);
                }
            }
            // A Git spawn here would report a missing executable instead.
            let out = cmd.env("PATH", &fixture.home).output().unwrap();
            assert_fails(&out, "mds::io", "invalid git revision: --output=unexpected");
            assert!(!fixture.repo.join("unexpected").exists());
        }
    }
}

#[test]
fn index_entries_in_either_position_are_refused_before_git() {
    let fixture = simple_repo();
    for rev in [":main.mds", ":0:main.mds"] {
        for revs in [[rev, "first"], ["first", rev]] {
            let out = fixture
                .diff("main.mds", revs)
                .env("PATH", &fixture.home)
                .output()
                .unwrap();
            assert_fails(&out, "mds::io", &format!("invalid git revision: {rev}"));
        }
    }
}

#[test]
fn control_and_oversize_revisions_report_escaped_bounded_text() {
    let fixture = simple_repo();
    let esc = char::from(27);
    let control = format!("bad{esc}ref");
    let escaped = format!("bad\\u{:04X}ref", esc as u32);
    let long = format!("{}end-of-overlong-rev", "r".repeat(257));
    for (rev, visible, absent) in [
        (control.as_str(), escaped.as_str(), control.as_str()),
        (long.as_str(), "rrrrrrrr", "end-of-overlong-rev"),
    ] {
        let out = fixture
            .diff("main.mds", ["first", rev])
            .env("PATH", &fixture.home)
            .output()
            .unwrap();
        assert_fails(&out, "mds::io", "invalid git revision:");
        let stderr = stderr_of(&out);
        assert!(stderr.contains(visible), "{stderr}");
        assert!(!stderr.contains(absent), "{stderr}");
    }
}

#[test]
fn a_bidi_tree_name_is_refused_with_escaped_text() {
    let fixture = simple_repo();
    let bidi = char::from_u32(0x202e).unwrap();
    let key = format!("bad{bidi}name.mds");
    fixture.write(&key, "unused\n");
    fixture.commit("second");
    // Confirm Git recorded the exact name and did not rewrite it.
    let names = fixture.git(&["ls-tree", "-r", "-z", "--name-only", "second"]);
    assert!(names.split('\0').any(|name| name == key));

    let out = fixture
        .diff("main.mds", ["first", "second"])
        .output()
        .unwrap();
    let escaped = format!("invalid git tree name: bad\\u{:04X}name.mds", bidi as u32);
    assert_fails(&out, "mds::io", &escaped);
    assert!(!stderr_of(&out).contains(bidi));
}

#[test]
fn git_not_on_path_has_a_fixed_error() {
    let fixture = simple_repo();
    let out = fixture
        .diff("main.mds", ["first", "first"])
        .env("PATH", &fixture.home)
        .output()
        .unwrap();
    assert_fails(&out, "mds::io", "git executable not found");
}

#[test]
fn a_misspelled_revision_cannot_resolve() {
    let fixture = simple_repo();
    let out = fixture
        .diff("main.mds", ["first", "nope"])
        .output()
        .unwrap();
    assert_fails(&out, "mds::io", "cannot resolve git revision");
}

#[test]
fn a_tree_revision_cannot_resolve_as_a_commit() {
    let fixture = simple_repo();
    let out = fixture
        .diff("main.mds", ["first", "first^{tree}"])
        .output()
        .unwrap();
    assert_fails(&out, "mds::io", "cannot resolve git revision");
}

#[test]
fn an_entry_outside_a_repository_cannot_resolve_a_revision() {
    let fixture = simple_repo();
    let outside = tempfile::tempdir().unwrap();
    let dir = outside.path().canonicalize().unwrap();
    fs::write(dir.join("main.mds"), "one\n").unwrap();
    let out = fixture
        .diff_at(&dir, "main.mds", ["first", "first"])
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap())
        .output()
        .unwrap();
    assert_fails(&out, "mds::io", "cannot resolve git revision");
}

#[test]
fn revision_diff_refuses_a_work_tree_below_a_bidi_folder() {
    let fixture = simple_repo();
    let bidi = char::from_u32(0x202e).unwrap();
    let parent = fixture.home.join(format!("parent-{bidi}"));
    fs::create_dir(&parent).unwrap();
    let repo = parent.join("repo");
    fs::rename(&fixture.repo, &repo).unwrap();

    let out = fixture
        .diff_at(&repo, "main.mds", ["first", "first"])
        .output()
        .unwrap();
    assert!(
        !stderr_of(&out).contains(bidi),
        "stderr shows the raw folder character"
    );
    assert_fails(&out, "mds::io", "cannot determine git work tree root");
}

#[test]
fn revision_diff_keeps_its_standard_streams() {
    let fixture = Fixture::two_commits("main.mds");
    let stderr = fixture.home.join("git-stderr");
    let trace = fixture.home.join("git-trace");
    let mut git = Command::new("git");
    fixture.git_env(&mut git);
    git.current_dir(&fixture.repo)
        .arg("version")
        .env("GIT_TRACE_PERFORMANCE", &trace);
    #[cfg(windows)]
    git.env("GIT_REDIRECT_STDERR", &stderr);
    git_stdout(git.output().unwrap());
    assert!(trace.is_file(), "plain Git must create the trace");
    fs::remove_file(&trace).unwrap();
    #[cfg(windows)]
    {
        assert!(stderr.is_file(), "plain Git must create the stderr file");
        fs::remove_file(&stderr).unwrap();
    }

    let out = fixture
        .diff("main.mds", ["first", "second"])
        .env("GIT_REDIRECT_STDIN", "off")
        .env("GIT_REDIRECT_STDOUT", "off")
        .env("GIT_REDIRECT_STDERR", &stderr)
        .env("GIT_TRACE_PERFORMANCE", &trace)
        .output()
        .unwrap();
    let (code, patch) = code_and_stdout(&out);
    assert_eq!(code, Some(4), "{}", stderr_of(&out));
    assert!(patch.contains("-one\n+two\n"));
    assert!(!stderr.exists());
    assert!(!trace.exists());
}

#[test]
fn revision_diff_ignores_comment_only_changes() {
    let fixture = simple_repo();
    fixture.write("main.mds", "@# Revision note\none\n");
    fixture.commit("commented");
    fixture.write("main.mds", "@# Revision note\ntwo\n");
    fixture.commit("edited");

    let equal = fixture
        .diff("main.mds", ["first", "commented"])
        .output()
        .unwrap();
    assert_eq!(equal.status.code(), Some(0));
    assert!(
        equal.stdout.is_empty(),
        "a comment must not produce a patch"
    );
    assert!(stderr_of(&equal).contains("No differences: main.mds"));

    let different = fixture
        .diff("main.mds", ["commented", "edited"])
        .output()
        .unwrap();
    assert_eq!(different.status.code(), Some(4));
    assert!(
        different.stdout
            == b"--- main.mds (commented)\n+++ main.mds (edited)\n@@ -1 +1 @@\n-one\n+two\n",
        "only the rendered text edit must appear in the patch"
    );
    assert!(!fixture.repo.join("main.md").exists());
}

#[test]
fn revision_diff_accepts_a_relative_entry_after_its_directory_became_a_file() {
    let fixture = Fixture::two_commits("docs/deeper/main.mds");
    fs::remove_dir_all(fixture.repo.join("docs")).unwrap();
    fixture.write("docs", "current file\n");
    let work = fixture.repo.join("work");
    fs::create_dir(&work).unwrap();
    let out = fixture
        .diff_at(&work, "../docs/deeper/main.mds", ["first", "second"])
        .output()
        .unwrap();
    let (code, patch) = code_and_stdout(&out);
    assert_eq!(code, Some(4), "{}", stderr_of(&out));
    assert!(patch.contains("-one\n+two\n"));
}

#[test]
fn revision_diff_refuses_directory_syntax_at_the_entry() {
    let fixture = simple_repo();
    for entry in ["main.mds/", "main.mds/."] {
        let out = fixture.diff(entry, ["first", "first"]).output().unwrap();
        assert_fails(&out, "mds::invalid_options", "diff requires a file entry");
    }
}

fn modified(path: &Path) -> std::time::SystemTime {
    fs::symlink_metadata(path).unwrap().modified().unwrap()
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, (std::time::SystemTime, Option<Vec<u8>>)> {
    let mut files = BTreeMap::from([(PathBuf::new(), (modified(root), None))]);
    let mut dirs = vec![root.to_path_buf()];
    for _ in 0..1000 {
        let Some(dir) = dirs.pop() else { return files };
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                dirs.push(path.clone());
            }
            let data = kind.is_file().then(|| fs::read(&path).unwrap());
            files.insert(
                path.strip_prefix(root).unwrap().to_path_buf(),
                (modified(&path), data),
            );
        }
    }
    panic!("fixture exceeded the directory limit");
}

#[test]
fn revision_diff_reads_tree_sources_without_writes() {
    let fixture = Fixture::new();
    fixture.write("mds.json", "{}");
    fixture.write(
        "sub/deeper/main.mds",
        "@import \"./part.mds\" as p\n@include p\n",
    );
    fixture.write(
        "sub/deeper/part.mds",
        "---\ndata:\n  name: ./name.json\n---\n{{name}}\n",
    );
    fixture.write("sub/deeper/name.json", r#""one""#);
    fixture.commit("first");
    fixture.write(
        "sub/mds.json",
        r#"{"build":{"output_dir":"dist","manifest":{"path":"manifest.json"}}}"#,
    );
    fixture.write("mds.json", "invalid outer config");
    fixture.write("sub/deeper/name.json", r#""two""#);
    fixture.commit("second");
    fixture.write("sub/mds.json", "invalid working config");
    fs::remove_dir_all(fixture.repo.join("sub/deeper")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let temp_before = snapshot(temp.path());
    let before = snapshot(&fixture.repo);
    let index = fs::read(fixture.repo.join(".git/index")).unwrap();

    let out = fixture
        .diff_at(
            &fixture.repo.join("sub"),
            "deeper/main.mds",
            ["first", "second"],
        )
        .env("TMPDIR", temp.path())
        .env("TMP", temp.path())
        .env("TEMP", temp.path())
        .output()
        .unwrap();

    let (code, patch) = code_and_stdout(&out);
    assert_eq!(code, Some(4), "{}", stderr_of(&out));
    assert_eq!(
        patch,
        "--- deeper/main.mds (first)\n+++ deeper/main.mds (second)\n@@ -1 +1 @@\n-one\n+two\n"
    );
    assert!(stderr_of(&out)
        .lines()
        .any(|line| line == "Differences: deeper/main.mds"));
    assert_eq!(fs::read(fixture.repo.join(".git/index")).unwrap(), index);
    assert!(
        snapshot(&fixture.repo) == before,
        "diff changed the fixture tree"
    );
    assert!(
        snapshot(temp.path()) == temp_before,
        "diff changed the temporary folder"
    );
}

// Windows symlink creation needs a host privilege that CI does not guarantee.
#[cfg(unix)]
#[test]
fn a_working_tree_directory_link_does_not_redirect_the_revision_entry() {
    let fixture = Fixture::new();
    fixture.write("docs/main.mds", "one\n");
    fixture.write("other/main.mds", "unrelated\n");
    fixture.commit("first");
    fixture.write("docs/main.mds", "two\n");
    fixture.commit("second");
    fs::remove_dir_all(fixture.repo.join("docs")).unwrap();
    std::os::unix::fs::symlink("other", fixture.repo.join("docs")).unwrap();

    let out = fixture
        .diff("docs/main.mds", ["first", "second"])
        .output()
        .unwrap();
    assert_eq!(
        code_and_stdout(&out),
        (
            Some(4),
            "--- docs/main.mds (first)\n+++ docs/main.mds (second)\n@@ -1 +1 @@\n-one\n+two\n"
                .into()
        ),
        "{}",
        stderr_of(&out)
    );
}

#[test]
fn revision_diff_uses_raw_blobs_with_different_eol_attributes() {
    let fixture = Fixture::new();
    fixture.write("main.mds", "$Id$\n");
    fixture.commit("first");
    fixture.write(".gitattributes", "main.mds text eol=crlf ident\n");
    fixture.commit("second");
    assert_eq!(
        fixture.git(&["cat-file", "blob", "second:main.mds"]),
        "$Id$\n"
    );
    let oid = fixture.git(&["rev-parse", "second:main.mds"]);
    // The compiler can normalize CRLF. The built-in ident filter also changes the text.
    assert_eq!(
        fixture.git(&["cat-file", "--filters", "second:main.mds"]),
        format!("$Id: {} $\r\n", oid.trim())
    );

    let out = fixture
        .diff("main.mds", ["first", "second"])
        .output()
        .unwrap();
    assert_eq!(
        code_and_stdout(&out),
        (Some(0), String::new()),
        "{}",
        stderr_of(&out)
    );
    assert!(stderr_of(&out)
        .lines()
        .any(|line| line == "No differences: main.mds"));
}

fn write_oversize_blob(fixture: &Fixture, key: &str) {
    fixture.write(key, vec![b'x'; mds::MAX_FILE_SIZE as usize + 1]);
}

#[test]
fn revision_diff_skips_an_unused_oversize_blob() {
    let fixture = simple_repo();
    write_oversize_blob(&fixture, "pnpm-lock.yaml");
    fixture.write("main.mds", "two\n");
    fixture.commit("second");

    let out = fixture
        .diff("main.mds", ["first", "second"])
        .output()
        .unwrap();
    assert_eq!(
        code_and_stdout(&out),
        (
            Some(4),
            "--- main.mds (first)\n+++ main.mds (second)\n@@ -1 +1 @@\n-one\n+two\n".into()
        ),
        "{}",
        stderr_of(&out)
    );
}

#[test]
fn an_entry_over_the_limit_fails() {
    let fixture = simple_repo();
    write_oversize_blob(&fixture, "main.mds");
    fixture.commit("second");
    let out = fixture
        .diff("main.mds", ["first", "second"])
        .output()
        .unwrap();
    assert_fails(&out, "mds::io", "git blob exceeds its byte limit: main.mds");
}

#[test]
fn revision_diff_names_an_oversize_import() {
    let fixture = simple_repo();
    let key = "sub/large file.mds";
    fixture.write(
        "main.mds",
        "@import \"./sub/large file.mds\" as large\n@include large\n",
    );
    write_oversize_blob(&fixture, key);
    fixture.commit("second");

    let out = fixture
        .diff("main.mds", ["first", "second"])
        .output()
        .unwrap();
    assert_fails(
        &out,
        "mds::io",
        &format!("git blob exceeds its byte limit: {key}"),
    );
}

#[test]
fn revision_diff_names_an_oversize_data_file() {
    let fixture = simple_repo();
    fixture.write(
        "main.mds",
        "---\ndata:\n  value: ./large.yaml\n---\n{{value}}\n",
    );
    write_oversize_blob(&fixture, "large.yaml");
    fixture.commit("second");

    let out = fixture
        .diff("main.mds", ["first", "second"])
        .output()
        .unwrap();
    assert_fails(
        &out,
        "mds::io",
        "git blob exceeds its byte limit: large.yaml",
    );
}

#[test]
fn revision_diff_refuses_an_oversize_nearest_config() {
    let fixture = Fixture::two_commits("sub/deeper/main.mds");
    fixture.write("mds.json", "{}");
    write_oversize_blob(&fixture, "sub/mds.json");
    fixture.commit("third");

    let out = fixture
        .diff("sub/deeper/main.mds", ["first", "third"])
        .output()
        .unwrap();
    assert_fails(
        &out,
        "mds::io",
        "git blob exceeds its byte limit: sub/mds.json",
    );
}

fn make_tree(fixture: &Fixture, rows: impl IntoIterator<Item = String>) -> String {
    let mut input = tempfile::tempfile().unwrap();
    for row in rows {
        writeln!(input, "{row}").unwrap();
    }
    input.rewind().unwrap();
    let mut cmd = Command::new("git");
    fixture.git_env(&mut cmd);
    let out = cmd
        .current_dir(&fixture.repo)
        .arg("mktree")
        .stdin(input)
        .output()
        .unwrap();
    git_stdout(out).trim().to_owned()
}

#[test]
fn revision_diff_refuses_a_tree_over_its_file_or_listing_limit() {
    let fixture = Fixture::two_commits("main.mds");
    let blob = fixture.git(&["rev-parse", "first:main.mds"]);
    let blob = blob.trim();
    let check = |tree: &str, message: &str| {
        let rev = fixture.git(&["commit-tree", tree, "-m", "tree fixture"]);
        let out = fixture
            .diff("main.mds", ["first", rev.trim()])
            .output()
            .unwrap();
        assert_fails(&out, "mds::io", message);
    };
    let entry = format!("100644 blob {blob}\tmain.mds");
    let many_files = make_tree(
        &fixture,
        std::iter::once(entry.clone())
            .chain((0..10_000).map(|i| format!("100644 blob {blob}\tfile-{i}.mds"))),
    );
    check(&many_files, "git revision tree exceeds its file limit");

    // Reuse one subtree to produce a listing above 16 MiB from small Git objects.
    let name = "a".repeat(200);
    let subtree = make_tree(
        &fixture,
        (0..10).map(|i| format!("100644 blob {blob}\t{name}-{i}.txt")),
    );
    let long_listing = make_tree(
        &fixture,
        std::iter::once(entry).chain((0..7_000).map(|i| format!("040000 tree {subtree}\tdir-{i}"))),
    );
    check(&long_listing, "git output exceeds its byte limit");
}

#[test]
fn revision_diff_refuses_retained_text_over_64_mib_per_revision() {
    let fixture = simple_repo();
    let entry = fixture.git(&["rev-parse", "first:main.mds"]);
    fixture.write("large.mds", vec![b'x'; mds::MAX_FILE_SIZE as usize]);
    let large = fixture.git(&["hash-object", "-w", "large.mds"]);
    let compare = |count| {
        let tree = make_tree(
            &fixture,
            std::iter::once(format!("100644 blob {}\tmain.mds", entry.trim()))
                .chain((0..count).map(|i| format!("100644 blob {}\tfile-{i}.mds", large.trim()))),
        );
        let rev = fixture.git(&["commit-tree", &tree, "-m", "text budget fixture"]);
        fixture
            .diff("main.mds", ["first", rev.trim()])
            .output()
            .unwrap()
    };

    // Each key counts toward the total, even when the keys share one Git blob.
    assert_eq!(code_and_stdout(&compare(6)), (Some(0), String::new()));
    assert_fails(
        &compare(7),
        "mds::io",
        "git revision blobs exceed their total byte limit",
    );
}

#[test]
fn revision_diff_does_not_fetch_a_missing_partial_clone_blob() {
    let fixture = simple_repo();
    fixture.git(&["config", "uploadpack.allowFilter", "true"]);
    fixture.git(&["config", "uploadpack.allowAnySHA1InWant", "true"]);
    let oid = fixture.git(&["rev-parse", "first:main.mds"]);
    let oid = oid.trim();
    for clone in ["control", "offline"] {
        git_stdout(fixture.git_at(
            fixture.repo.parent().unwrap(),
            &[
                "clone",
                "--quiet",
                "--no-local",
                "--no-checkout",
                "--filter=blob:none",
                "repo",
                clone,
            ],
        ));
    }
    let control = fixture.repo.with_file_name("control");
    let offline = fixture.repo.with_file_name("offline");
    let exists = |dir: &Path| {
        fixture
            .git_at(dir, &["--no-lazy-fetch", "cat-file", "-e", oid])
            .status
            .success()
    };
    assert!(!exists(&control), "control clone already has the blob");
    assert!(!exists(&offline), "offline clone already has the blob");
    assert_eq!(
        git_stdout(fixture.git_at(&control, &["cat-file", "blob", oid])),
        "one\n"
    );
    assert!(exists(&control), "plain Git did not fetch the blob");

    let out = fixture
        .diff_at(&offline, "main.mds", ["first", "first"])
        .output()
        .unwrap();
    assert_fails(&out, "mds::io", "git object is missing");
    assert!(!exists(&offline), "revision diff fetched the blob");
}

#[test]
fn exactly_two_revision_flags_are_required_and_conflict_with_variants() {
    let fixture = simple_repo();
    for flags in [
        &["--rev", "first"][..],
        &["--rev", "first", "--rev", "first", "--rev", "first"],
    ] {
        let out = cache_command(&fixture.repo, &fixture.home, &["diff", "main.mds"])
            .args(flags)
            .output()
            .unwrap();
        assert_fails(
            &out,
            "mds::invalid_options",
            "diff requires exactly two --rev flags",
        );
    }
    let out = fixture
        .diff("main.mds", ["first", "first"])
        .args(["--variant", "one", "--variant", "two"])
        .output()
        .unwrap();
    assert_eq!(code_and_stdout(&out), (Some(2), String::new()));
    assert!(stderr_of(&out).contains("cannot be used with"));
}

#[test]
fn cache_replay_uses_each_tree_config_without_a_new_request() {
    let fixture = Fixture::new();
    let server = Server::ok();
    let origin = http_item(&server);
    fixture.write("main.mds", cached_module(&server));
    fixture.commit("first");
    let seed = cache_command(
        &fixture.repo,
        &fixture.home,
        &[
            "build",
            "main.mds",
            "-o",
            "-",
            "--allow-net",
            &origin,
            "--cache",
            "--cache-dir",
            "cache",
        ],
    )
    .output()
    .unwrap();
    assert_eq!(code_and_stdout(&seed), (Some(0), "1\n".into()));
    assert_eq!(server.connections(), 1);
    fixture.write("mds.json", r#"{"network":{"allow":[]}}"#);
    fixture.git(&["add", "mds.json"]);
    fixture.git(&["commit", "--quiet", "-m", "second"]);
    fixture.git(&["tag", "second"]);
    let replay = |revs| {
        fixture
            .diff("main.mds", revs)
            .args(["--from-cache", &origin, "--cache-dir", "cache"])
            .output()
            .unwrap()
    };

    let hit = replay(["first", "first"]);
    assert_eq!(
        code_and_stdout(&hit),
        (Some(0), String::new()),
        "{}",
        stderr_of(&hit)
    );
    let refused = replay(["first", "second"]);
    assert_fails(
        &refused,
        "mds::invalid_options",
        "mds.json (second) network.allow: an allow list needs at least one item",
    );
    assert_eq!(server.stop().connections, 1);
}
