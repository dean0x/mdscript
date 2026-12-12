mod common;
use common::{fixture, make_symlink, mds_bin};

const CHECK_COLLECTION: &str = "  rules: {pages: ./rules, root: ./rules}\n";

fn check_pages_project(entries: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".mdsroot"), "").unwrap();
    std::fs::create_dir(dir.path().join("rules")).unwrap();
    std::fs::write(
        dir.path().join("main.mds"),
        format!("---\ndata:\n{CHECK_COLLECTION}{entries}---\nHello.\n"),
    )
    .unwrap();
    dir
}

#[test]
fn plain_check_skips_a_bad_collection_page_but_check_pages_refuses_it() {
    let dir = check_pages_project("");
    std::fs::write(dir.path().join("rules/bad.md"), "---\ntype: [bad\n---\n").unwrap();
    let check = |args: &[&str]| {
        mds_bin()
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap()
    };
    assert!(check(&["check", "main.mds"]).status.success());
    let output = check(&["check", "--pages", "main.mds"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("mds::yaml") && stderr.contains("bad.md"),
        "{stderr}"
    );
}

#[test]
fn check_pages_reports_empty_and_skipped_collections_with_reasons() {
    let dir = check_pages_project("");
    for (name, text) in [
        ("fence.md", "---\ntype: Rule\n"),
        ("list.md", "---\n- Rule\n---\n"),
        ("marker.md", "---\ntype: mds # note\n---\n"),
    ] {
        std::fs::write(dir.path().join("rules").join(name), text).unwrap();
    }
    let out = mds_bin()
        .current_dir(dir.path())
        .args(["check", "--pages", "."])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(stderr.contains("empty-collection"), "{stderr}");
    for (name, reason) in [
        ("fence.md", "unclosed"),
        ("list.md", "mapping"),
        ("marker.md", "ambiguous module marker"),
    ] {
        assert!(
            stderr.lines().any(|line| line.contains("page-skipped")
                && line.contains(name)
                && line.contains(reason)),
            "{stderr}"
        );
    }
}

#[test]
fn check_pages_reports_the_replacement_of_a_deprecated_page() {
    let dir = check_pages_project("");
    std::fs::write(
        dir.path().join("rules/old.md"),
        "---\ntype: Rule\nstatus: deprecated\nsuperseded_by: rules/new\n---\n",
    )
    .unwrap();
    let check = |args: &[&str]| {
        mds_bin()
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap()
    };
    let out = check(&["check", "--pages", "main.mds"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.lines().any(|line| line.contains("page-deprecated")
            && line.contains("old.md")
            && line.contains("rules/new")),
        "{stderr}"
    );
    let quiet = check(&["check", "--pages", "--quiet", "main.mds"]);
    assert!(quiet.status.success() && quiet.stderr.is_empty());
}

#[test]
fn check_pages_reads_neither_broken_data_nor_remote_data() {
    use std::net::{TcpListener, TcpStream};
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let _probe = TcpStream::connect(("127.0.0.1", port)).unwrap();
    listener.accept().unwrap();
    listener.set_nonblocking(true).unwrap();
    let dir = check_pages_project(&format!(
        "  broken: ./bad.json\n  web: https://127.0.0.1:{port}/web\n"
    ));
    std::fs::write(dir.path().join("bad.json"), "{").unwrap();
    let run = |args: &[&str]| {
        mds_bin()
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap()
    };
    let check = run(&["check", "--pages", "main.mds"]);
    let stderr = String::from_utf8_lossy(&check.stderr);
    assert!(
        check.status.success() && stderr.contains("empty-collection"),
        "{stderr}"
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    // Replay the URL so the build reaches the local data file.
    let build = run(&["build", "main.mds", "-o", "-", "--set", "web=replayed"]);
    let stderr = String::from_utf8_lossy(&build.stderr);
    assert!(
        !build.status.success() && stderr.contains("bad.json"),
        "{stderr}"
    );
}

#[test]
fn check_stdin_valid() {
    let mut child = mds_bin()
        .args(["check", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();

    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"---\nname: World\n---\nHello {{name}}!\n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "check stdin should succeed for valid input"
    );
}

#[test]
fn check_stdin_with_root_cwd_succeeds() {
    // #371: `mds check -` with no explicit base_dir resolves it from cwd. A
    // process whose cwd IS the filesystem root must not fail to check.
    let mut child = mds_bin()
        .args(["check", "-"])
        .current_dir("/")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();

    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"---\nname: World\n---\nHello {{name}}!\n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(
        output.status.success(),
        "check stdin with cwd=/ should succeed for valid input; stderr: {stderr}"
    );
}

#[test]
fn check_invalid_exits_nonzero() {
    let output = mds_bin()
        .args(["check", fixture("undefined_var.mds").to_str().unwrap()])
        .output()
        .unwrap();

    assert!(
        !output.status.success(),
        "check on invalid file should exit non-zero"
    );
}

#[test]
fn build_and_check_refuse_quoted_imports_in_every_module_kind() {
    common::with_imports_form_cases(|entry, rejected, case| {
        for (command, args) in [("build", ["-o", "-"].as_slice()), ("check", &[])] {
            let output = mds_bin()
                .arg(command)
                .arg(entry)
                .args(args)
                .output()
                .unwrap();
            let stderr = String::from_utf8(output.stderr).unwrap();
            assert_eq!(
                output.status.code(),
                Some(i32::from(rejected)),
                "{command}: {case}: {stderr}"
            );
            if rejected {
                assert!(stderr.contains("mds::yaml"), "{command}: {case}: {stderr}");
                assert!(
                    stderr
                        .lines()
                        .any(|line| line.ends_with(common::IMPORTS_FORM_MESSAGE)),
                    "{command}: {case}: {stderr}"
                );
                assert!(output.stdout.is_empty(), "{command}: {case}");
            }
        }
    });
}

#[test]
fn check_accepts_comments() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("page.mds"),
        "---\nname: World\n---\n@# Ignore {{missing}}\nHello {{name}}!\n",
    )
    .unwrap();

    let result = mds_bin()
        .current_dir(dir.path())
        .args(["check", "page.mds"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(0));
    assert!(result.stderr == b"OK: page.mds\n");
    assert!(result.stdout.is_empty());
    assert!(!dir.path().join("page.md").exists());
}

#[test]
fn check_refuses_invalid_comment_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("page.mds");
    let check = || {
        mds_bin()
            .current_dir(dir.path())
            .args(["check", "page.mds"])
            .output()
            .unwrap()
    };
    let hidden = char::from_u32(0x200B).unwrap();
    let visible = "Before\n \t@# Note\nAfter\n";
    let header = "---\r\nname: World\r\n---\r\nHello {{name}}!\r\n";

    for (valid, invalid, message) in [
        (
            visible,
            visible.replace("@#", &format!("{hidden}@#")),
            "invalid invisible prefix before a comment marker",
        ),
        (
            header,
            format!("@# Before the header\r\n{header}"),
            "comments cannot precede frontmatter",
        ),
    ] {
        std::fs::write(&path, valid).unwrap();
        assert!(check().status.success(), "the valid twin must pass check");
        std::fs::write(&path, invalid).unwrap();

        let result = check();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(1), "expected {message}");
        assert!(stderr.contains("mds::syntax"), "expected a syntax error");
        assert!(stderr.contains(message), "expected {message}");
        assert!(result.stdout.is_empty());
        assert!(!dir.path().join("page.md").exists());
    }
}

#[test]
fn check_auto_detects_single_mds_file_in_directory() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let mds_path = dir.path().join("valid.mds");
    std::fs::write(&mds_path, "---\nname: World\n---\nHello {{name}}!\n").expect("write fixture");

    let output = mds_bin()
        .current_dir(dir.path())
        .arg("check")
        .output()
        .expect("run mds check");

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.success(),
        "check auto-detect should succeed; stderr: {stderr}"
    );
    assert!(
        stderr.contains("OK"),
        "check should print OK message, got stderr: {stderr}"
    );
}

#[test]
fn init_creates_compilable_file() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("test.mds");

    // Create the file
    let init_output = mds_bin()
        .args(["init", target.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(init_output.status.success(), "init should succeed");
    assert!(target.exists(), "init should create the file");

    // Compile the created file
    let build_output = mds_bin()
        .args(["build", target.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        build_output.status.success(),
        "init-created file should compile successfully; stderr: {}",
        String::from_utf8_lossy(&build_output.stderr)
    );
}

#[test]
fn init_force_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("test.mds");
    std::fs::write(&target, "original content").unwrap();

    let output = mds_bin()
        .args(["init", target.to_str().unwrap(), "--force"])
        .output()
        .unwrap();

    assert!(output.status.success(), "init --force should succeed");
    let content = std::fs::read_to_string(&target).unwrap();
    assert!(
        content != "original content",
        "init --force should overwrite the file"
    );
    assert!(
        content.contains("Hello"),
        "overwritten file should contain template content"
    );
}

#[test]
fn init_does_not_overwrite_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("existing.mds");
    std::fs::write(&existing, "original content").unwrap();

    // Try to init over existing file - should fail
    let output = mds_bin()
        .args(["init", existing.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "init should fail on existing file without --force"
    );

    // Verify original content preserved
    let content = std::fs::read_to_string(&existing).unwrap();
    assert_eq!(content, "original content");
}

/// T-D1-1 (#386): `mds init --force` at a live symlink is refused; the link and its
/// target survive untouched. Without `--force` the link is refused as a file already there
/// (#160). Positive control in the same test: `mds init` on a plain (non-symlink) path
/// still succeeds normally.
#[test]
fn init_force_symlink_target_refused_plain_path_created() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.txt");
    std::fs::write(&real, "REAL").unwrap();
    let link = dir.path().join("link.mds");
    if !make_symlink(&real, &link) {
        return;
    }

    let refused = mds_bin()
        .args(["init", link.to_str().unwrap(), "--force"])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(
        refused.status.code(),
        Some(2),
        "init --force onto a symlink is a refused write, exit 2 (#157); stderr: {stderr}"
    );
    assert!(
        stderr.contains("mds::io") && stderr.contains("refusing to replace a symlink"),
        "the refusal must be mds::io and say why; got: {stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(&real).unwrap(),
        "REAL",
        "the symlink target must not be written through"
    );
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink(),
        "the symlink itself must survive the refusal"
    );

    // Without `--force` the same live link is a file already there (#160): refused as
    // one, exit 1 with no error code, and nothing is written through it.
    let found = mds_bin()
        .current_dir(dir.path())
        .args(["init", "link.mds"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&found.stderr);
    assert_eq!(
        found.status.code(),
        Some(1),
        "init onto a live symlink without --force; stderr: {stderr}"
    );
    assert!(
        stderr.contains("link.mds already exists (use --force to overwrite)")
            && !stderr.contains("mds::"),
        "refused as a file already there, with no error code; got: {stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(&real).unwrap(),
        "REAL",
        "nothing is written through the link without --force"
    );

    // Positive control: init on a plain (non-symlink) path still succeeds.
    let plain = dir.path().join("plain.mds");
    let ok = mds_bin()
        .args(["init", plain.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        ok.status.code(),
        Some(0),
        "init on a plain path must still succeed; stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(
        std::fs::read_to_string(&plain)
            .unwrap()
            .contains("Hello {{name}}!"),
        "init must write the starter template"
    );
}

/// T-D1-2 (#386): `mds init` (no `--force`) at a dangling symlink is refused; the
/// target is never created and the link survives. Positive control in the same test:
/// `mds init` on a plain (non-symlink) path still succeeds normally.
#[test]
fn init_dangling_symlink_refused_without_force() {
    let dir = tempfile::tempdir().unwrap();
    let victim = dir.path().join("victim.txt");
    let link = dir.path().join("link.mds");
    if !make_symlink(&victim, &link) {
        return;
    }

    let refused = mds_bin()
        .args(["init", link.to_str().unwrap()])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(
        refused.status.code(),
        Some(2),
        "init onto a dangling symlink is a refused write, exit 2 (#157); stderr: {stderr}"
    );
    assert!(
        stderr.contains("mds::io") && stderr.contains("refusing to replace a symlink"),
        "the refusal must be mds::io and say why; got: {stderr}"
    );
    assert_eq!(
        victim.symlink_metadata().unwrap_err().kind(),
        std::io::ErrorKind::NotFound,
        "the dangling link's target must not be created"
    );
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink(),
        "the symlink itself must survive the refusal"
    );

    // Positive control: init on a plain (non-symlink) path still succeeds.
    let plain = dir.path().join("plain.mds");
    let ok = mds_bin()
        .args(["init", plain.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        ok.status.code(),
        Some(0),
        "init on a plain path must still succeed; stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(
        std::fs::read_to_string(&plain)
            .unwrap()
            .contains("Hello {{name}}!"),
        "init must write the starter template"
    );
}

/// T-D1-3 (#386, pin): `mds init --force` on a regular file replaces it atomically via
/// rename, preserving its permission bits, and leaves no `.mds-tmp-` temp file behind.
/// Already green on `main` before this PR — this test pins the contract stated in the
/// PR body so a future regression is caught.
///
/// `#[cfg(unix)]`: Unix permission mode bits have no Windows equivalent (#147).
#[cfg(unix)]
#[test]
fn init_force_regular_file_replaced_atomically_mode_preserved() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("keep.mds");
    std::fs::write(&target, "original content").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();

    let output = mds_bin()
        .args(["init", target.to_str().unwrap(), "--force"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "init --force on a regular file must succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let content = std::fs::read_to_string(&target).unwrap();
    assert!(
        content.contains("Hello {{name}}!"),
        "the overwritten file must contain the starter template; got: {content:?}"
    );
    let mode = std::fs::metadata(&target).unwrap().permissions().mode();
    assert_eq!(
        mode & 0o777,
        0o600,
        "the replaced file must preserve the original permission bits"
    );
    let leftover_tmp = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| e.file_name().to_string_lossy().starts_with(".mds-tmp-"));
    assert!(
        !leftover_tmp,
        "no .mds-tmp- temp file should remain in the directory"
    );
}

#[test]
fn set_flag_cli_overrides() {
    // --set name=Test should override the frontmatter variable 'name'
    let output = mds_bin()
        .args([
            "build",
            fixture("simple.mds").to_str().unwrap(),
            "-o",
            "-",
            "--set",
            "name=Test",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(output.status.success(), "build with --set should succeed");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Hello Test!"),
        "expected '--set name=Test' to override frontmatter, got: {stdout}"
    );
}

#[test]
fn set_flag_boolean_coercion() {
    // --set premium=false must coerce the string "false" to boolean false,
    // so @if premium: evaluates as falsy and the @else branch is rendered.
    let output = mds_bin()
        .args([
            "build",
            fixture("set_flag_false.mds").to_str().unwrap(),
            "-o",
            "-",
            "--set",
            "premium=false",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "build with --set premium=false should succeed"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Upgrade for premium features."),
        "expected falsy branch when --set premium=false, got: {stdout}"
    );
    assert!(
        !stdout.contains("Thanks for being premium!"),
        "truthy branch must not appear when --set premium=false, got: {stdout}"
    );
}

#[test]
fn set_flag_boolean_true_coercion() {
    // --set premium=true must coerce to boolean true (truthy branch rendered).
    let output = mds_bin()
        .args([
            "build",
            fixture("set_flag_false.mds").to_str().unwrap(),
            "-o",
            "-",
            "--set",
            "premium=true",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "build with --set premium=true should succeed"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Thanks for being premium!"),
        "expected truthy branch when --set premium=true, got: {stdout}"
    );
}

#[test]
fn set_flag_numeric_coercion() {
    // --set count=3 must coerce the string "3" to a number so {count} renders as "3".
    let output = mds_bin()
        .args([
            "build",
            fixture("set_count.mds").to_str().unwrap(),
            "-o",
            "-",
            "--set",
            "count=3",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "build with --set count=3 should succeed"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Count is 3."),
        "expected numeric value from --set count=3, got: {stdout}"
    );
}

#[test]
fn set_flag_null_coercion() {
    // --set premium=null must coerce to Value::Null (falsy), so @else branch renders.
    let output = mds_bin()
        .args([
            "build",
            fixture("set_flag_false.mds").to_str().unwrap(),
            "-o",
            "-",
            "--set",
            "premium=null",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "build with --set premium=null should succeed"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Upgrade for premium features."),
        "expected falsy branch when --set premium=null, got: {stdout}"
    );
}

#[test]
fn set_flag_empty_array() {
    // --set items=[] must produce Value::Array(vec![]) — not [String("")].
    // The empty array is falsy, so the @else branch should render.
    let output = mds_bin()
        .args([
            "build",
            fixture("set_items_empty.mds").to_str().unwrap(),
            "-o",
            "-",
            "--set",
            "items=[]",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "build with --set items=[] should succeed"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("empty"),
        "expected falsy branch when --set items=[], got: {stdout}"
    );
}

#[test]
fn set_flag_duplicate_key_last_wins() {
    // Passing --set name=First --set name=Second should use "Second" (last wins).
    let output = mds_bin()
        .args([
            "build",
            fixture("simple.mds").to_str().unwrap(),
            "-o",
            "-",
            "--set",
            "name=First",
            "--set",
            "name=Second",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "build with duplicate --set should succeed"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Hello Second!"),
        "last --set value should win when key repeated, got: {stdout}"
    );
    assert!(
        !stdout.contains("Hello First!"),
        "first --set value should be overridden by second, got: {stdout}"
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains(
            "warning: variable 'name' is set more than once by --set; the last value wins"
        ),
        "duplicate --set key should produce a warning on stderr, got: {stderr}"
    );
}

// ── --set-string e2e tests (#152) ─────────────────────────────────────────────

#[test]
fn set_string_forces_string_type() {
    // --set-string count=3 must keep "3" as a String, not coerce to a Number.
    // The template compares count == "3" (a string literal); this only succeeds
    // when count is a String — a Number would raise mds::type_mismatch.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("set_string.mds");
    std::fs::write(&src, "@if count == \"3\":\nstring\n@end\n").unwrap();
    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "-o",
            "-",
            "--set-string",
            "count=3",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "build with --set-string should succeed; stderr: {}",
        String::from_utf8(output.stderr).unwrap()
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("string"),
        "expected string branch when --set-string count=3, got: {stdout}"
    );
}

#[test]
fn set_string_cross_flag_duplicate_key_is_error() {
    // --set x=1 --set-string x=2 must exit non-zero — supplying the same key
    // through both flags is a hard error (#152).
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("conflict.mds");
    std::fs::write(&src, "{{x}}\n").unwrap();
    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "-o",
            "-",
            "--set",
            "x=1",
            "--set-string",
            "x=2",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "build with --set and --set-string for the same key must exit non-zero"
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains('x'),
        "error must name the duplicate key; got: {stderr}"
    );
}

#[test]
fn exit_code_success() {
    // Use a temp directory to avoid writing simple.md into tests/fixtures/.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("simple.mds");
    std::fs::write(&src, "---\nname: Alice\n---\nHello {{name}}!\n").unwrap();
    let status = mds_bin()
        .arg("build")
        .arg(&src)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("failed to run mds");
    assert!(
        status.success(),
        "expected exit code 0 for successful build"
    );
}

#[test]
fn exit_code_file_not_found() {
    let status = mds_bin()
        .args(["build", "/tmp/no_such_file_12345.mds"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("failed to run mds");
    assert_eq!(
        status.code(),
        Some(2),
        "expected exit code 2 for file-not-found"
    );
}

#[test]
fn exit_code_syntax_error() {
    // A file with an undefined variable produces a logical/syntax error → exit code 1.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.mds");
    std::fs::write(&path, "{{undefined_var}}").unwrap();
    let status = mds_bin()
        .args(["build"])
        .arg(&path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("failed to run mds");
    assert_eq!(
        status.code(),
        Some(1),
        "expected exit code 1 for undefined-variable error"
    );
}

// ── mds fmt exit codes (issue #60) ────────────────────────────────────────────

#[test]
fn exit_code_fmt_success() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("clean.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    let status = mds_bin()
        .arg("fmt")
        .arg(&src)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("failed to run mds");
    assert!(
        status.success(),
        "expected exit code 0 for an already-clean file"
    );
}

#[test]
fn exit_code_fmt_check_dirty() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("dirty.mds");
    std::fs::write(&src, "Hello!\r\n\r\n\r\n\r\nBye.\r\n").unwrap();
    let status = mds_bin()
        .args(["fmt", "--check"])
        .arg(&src)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("failed to run mds");
    assert_eq!(
        status.code(),
        Some(1),
        "expected exit code 1 when --check finds a file that would change"
    );
}

#[test]
fn exit_code_fmt_syntax_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.mds");
    std::fs::write(&path, "```\nunclosed fence\n").unwrap();
    let status = mds_bin()
        .arg("fmt")
        .arg(&path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("failed to run mds");
    assert_eq!(
        status.code(),
        Some(1),
        "expected exit code 1 for a syntax error"
    );
}

#[test]
fn exit_code_fmt_file_not_found() {
    let status = mds_bin()
        .args(["fmt", "/tmp/no_such_fmt_file_98765.mds"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("failed to run mds");
    assert_eq!(
        status.code(),
        Some(2),
        "expected exit code 2 for file-not-found"
    );
}

#[test]
fn exit_code_fmt_not_mds_extension() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, "plain text\n").unwrap();
    let status = mds_bin()
        .arg("fmt")
        .arg(&path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("failed to run mds");
    assert_eq!(
        status.code(),
        Some(2),
        "expected exit code 2 for a non-.mds explicit file"
    );
}

#[test]
fn exit_code_fmt_oversized() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("huge.mds");
    std::fs::write(&path, "x".repeat(10 * 1024 * 1024 + 1)).unwrap();
    let status = mds_bin()
        .arg("fmt")
        .arg(&path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("failed to run mds");
    assert_eq!(
        status.code(),
        Some(3),
        "expected exit code 3 for oversized source"
    );
}

// #204 reversal: until v0.4.3 this test was `cli_build_directory_empty_exits_zero`
// and pinned exit 0 for an empty directory.
// Directory input: an empty directory exits 1 (#204) — "nothing to build" is an
// error, as it already was for bare auto-detect
// (cli_build.rs::build_errors_when_no_mds_files_in_directory). A missing path is NOT
// a directory and takes the single-file path → exit 2.
#[test]
fn cli_build_directory_empty_exits_one_missing_root_exits_two() {
    let dir = tempfile::tempdir().unwrap();

    let output = mds_bin()
        .arg("build")
        .arg(dir.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "build on an empty directory must exit 1; stderr: {stderr}"
    );
    assert!(
        stderr.contains("no .mds files found in"),
        "stderr must carry the empty-tree diagnostic; got: {stderr:?}"
    );

    // A path that does not exist is not a directory: it takes the single-file path
    // and reports mds::file_not_found (exit 2), never the empty-tree diagnostic.
    let missing = dir.path().join("does-not-exist");
    let output_missing = mds_bin()
        .arg("build")
        .arg(&missing)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    let stderr_missing = String::from_utf8_lossy(&output_missing.stderr);
    assert_eq!(
        output_missing.status.code(),
        Some(2),
        "build on a missing path must exit 2; stderr: {stderr_missing}"
    );
    assert!(
        !stderr_missing.contains("no .mds files found in"),
        "a missing path must NOT produce the empty-tree diagnostic; got: {stderr_missing:?}"
    );
}

#[test]
fn cli_init_rejects_path_traversal() {
    let output = mds_bin()
        .arg("init")
        .arg("../escaped.mds")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        !output.status.success(),
        "init with path traversal must fail"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("..") || stderr.contains("traversal") || stderr.contains("components"),
        "error should mention path traversal, got: {stderr}"
    );
}

// ── ESC injection regression — mds check (issue #176 / ESC-INJECTION) ────────

/// Regression gate: `mds check <file>` (single-file mode) must not emit raw
/// ESC bytes to stderr when the source file contains a raw ESC byte that reaches
/// `MdsError::Syntax`.
///
/// Single-file check errors propagate to `main()` via `?`, which is the
/// last-resort sanitizer boundary at `main.rs`.  This test validates that
/// boundary for the check subcommand specifically.
#[test]
fn check_single_file_esc_byte_in_syntax_error_is_sanitized_on_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("esc_check.mds");
    std::fs::write(&path, b"@define \x1bfoo:\nhello\n").unwrap();

    let out = mds_bin()
        .args(["check"])
        .arg(&path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert_ne!(
        out.status.code(),
        Some(0),
        "check with syntax error should fail; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !out.stderr.contains(&0x1Bu8),
        "raw ESC byte (0x1B) must be sanitized before writing to stderr (check single-file); \
         got (hex): {:02x?}",
        &out.stderr[..out.stderr.len().min(512)]
    );
    assert!(
        !out.stdout.contains(&0x1Bu8),
        "raw ESC byte (0x1B) must not appear in stdout (check single-file); \
         got (hex): {:02x?}",
        &out.stdout[..out.stdout.len().min(512)]
    );
}

/// Regression gate: `mds check <dir>` (directory mode) must not emit raw ESC bytes
/// to stderr when a source file contains a raw ESC byte that reaches `MdsError::Syntax`.
///
/// Directory check errors are handled in `run_check_directory` (main.rs) which
/// explicitly calls `mds::sanitize_control_chars` at the per-file render site.
/// This test validates that boundary for the check directory path.
#[test]
fn check_directory_esc_byte_in_syntax_error_is_sanitized_on_stderr() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("esc_check.mds"),
        b"@define \x1bfoo:\nhello\n",
    )
    .unwrap();

    let out = mds_bin()
        .args(["check"])
        .arg(dir.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert_ne!(
        out.status.code(),
        Some(0),
        "check dir with syntax error should fail; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !out.stderr.contains(&0x1Bu8),
        "raw ESC byte (0x1B) must be sanitized before writing to stderr (check directory); \
         got (hex): {:02x?}",
        &out.stderr[..out.stderr.len().min(512)]
    );
    assert!(
        !out.stdout.contains(&0x1Bu8),
        "raw ESC byte (0x1B) must not appear in stdout (check directory); \
         got (hex): {:02x?}",
        &out.stdout[..out.stdout.len().min(512)]
    );
}

// ── R4 (v0.4.0 dogfood): --set/--set-string collision → mds::var_conflict, exit 1 ──
//
// The cross-flag collision was a bare `miette::miette!()` string: no diagnostic
// code anywhere, and `mds lint` blanket-exited 2 (analysis-failure code) for what
// is a runtime-variable usage error — while build/check/watch exited 1 via the
// untyped-error fall-through.  R4 types it as `MdsError::VarConflict` (code
// `mds::var_conflict`) and pins exit 1 on every subcommand; the message text is
// byte-identical to the old one so message-substring pins stay green.

/// Write a minimal template that uses {{x}} and return (tempdir, path-string).
fn var_conflict_fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("conflict.mds");
    std::fs::write(&src, "{{x}}\n").unwrap();
    (dir, src)
}

const VAR_CONFLICT_ARGS: [&str; 4] = ["--set", "x=1", "--set-string", "x=2"];
const VAR_CONFLICT_MSG: &str = "variable 'x' is set by both --set and --set-string; use only one";

#[test]
fn d4_build_var_conflict_exits_1_with_code() {
    let (_dir, src) = var_conflict_fixture();
    let output = mds_bin()
        .arg("build")
        .arg(&src)
        .args(["-o", "-"])
        .args(VAR_CONFLICT_ARGS)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "R4: build var conflict must exit 1; stderr: {stderr}"
    );
    assert!(
        stderr.contains("mds::var_conflict"),
        "R4: stderr must carry the diagnostic code; got: {stderr}"
    );
    assert!(
        stderr.contains(VAR_CONFLICT_MSG),
        "message must stay byte-identical; got: {stderr}"
    );
}

#[test]
fn d4_check_var_conflict_exits_1_with_code() {
    let (_dir, src) = var_conflict_fixture();
    let output = mds_bin()
        .arg("check")
        .arg(&src)
        .args(VAR_CONFLICT_ARGS)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "R4: check var conflict must exit 1; stderr: {stderr}"
    );
    assert!(
        stderr.contains("mds::var_conflict"),
        "R4: stderr must carry the diagnostic code; got: {stderr}"
    );
}

#[test]
fn d4_lint_var_conflict_exits_1_with_code() {
    // THE regression: lint blanket-exited 2 for the same usage error that
    // build/check/watch report as exit 1.
    let (_dir, src) = var_conflict_fixture();
    let output = mds_bin()
        .arg("lint")
        .arg(&src)
        .args(VAR_CONFLICT_ARGS)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "R4: lint var conflict must exit 1 (was 2); stderr: {stderr}"
    );
    assert!(
        stderr.contains("mds::var_conflict"),
        "R4: stderr must carry the diagnostic code; got: {stderr}"
    );
    assert!(
        stderr.contains(VAR_CONFLICT_MSG),
        "message must stay byte-identical; got: {stderr}"
    );
}

#[test]
fn d4_lint_json_var_conflict_emits_error_envelope() {
    // JSON consumers must see the structured code, not an empty stdout with a
    // stderr-only report: the collision routes through the analysis-failure
    // envelope ({"version":1,"error":{...}}) like every other lint-level failure.
    let (_dir, src) = var_conflict_fixture();
    let output = mds_bin()
        .arg("lint")
        .arg(&src)
        .args(["--format", "json"])
        .args(VAR_CONFLICT_ARGS)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let json: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "R4: lint --format json must emit the error envelope on stdout ({e}); \
             stdout: {stdout:?}; stderr: {stderr}"
        )
    });
    assert_eq!(
        json["error"]["code"].as_str(),
        Some("mds::var_conflict"),
        "R4: envelope must carry the typed code; got: {json}"
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "R4: lint --format json var conflict must exit 1; stderr: {stderr}"
    );
}

#[test]
fn d4_watch_var_conflict_exits_1_with_code() {
    // The conflict is detected at watch startup, before any watcher is armed —
    // the process exits on its own (no readiness handshake needed).
    let (_dir, src) = var_conflict_fixture();
    let output = mds_bin()
        .arg("watch")
        .arg(&src)
        .args(VAR_CONFLICT_ARGS)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "R4: watch var conflict must exit 1 at startup; stderr: {stderr}"
    );
    assert!(
        stderr.contains("mds::var_conflict"),
        "R4: stderr must carry the diagnostic code; got: {stderr}"
    );
}
