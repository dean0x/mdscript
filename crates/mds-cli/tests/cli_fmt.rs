//! Integration tests for `mds fmt` (issue #60).
//!
//! Coverage maps to AC-CF-1..8 from the execution plan:
//! - AC-CF-1: file.mds rewrites in place only when content changes, unchanged
//!   keeps mtime, prints Formatted/Unchanged to stderr
//! - AC-CF-2: `-` reads stdin -> stdout, creates no file
//! - AC-CF-3: `.` formats every .mds recursively INCLUDING _partials,
//!   continue-on-error, summary `N formatted, M unchanged, K failed`, exit 1
//!   iff any failed
//! - AC-CF-4: --check exits 0 when clean / 1 when any would change or fails,
//!   NEVER writes
//! - AC-CF-5: --diff prints unified diff to stdout (colorized only on TTY),
//!   writes nothing, exit 0 unless read/parse error -> 1
//! - AC-CF-6: --check --diff prints diffs AND exits non-zero when changes exist
//! - AC-CF-7: no-arg auto-detects single .mds in cwd, errors on zero/many
//! - AC-CF-8: -q/--quiet suppresses status but never errors

mod common;
use common::{closed_pipe, fixture, make_symlink, mds_bin};

use std::fs;
use std::path::Path;
use std::time::Duration;

fn read_fixture(name: &str) -> String {
    fs::read_to_string(fixture(name)).expect("read fixture")
}

/// Run `mds fmt <path> <extra_args>`, capturing stdout/stderr separately.
///
/// `mds fmt` dispatches on the filesystem type of `path` (file, dir, or `-`
/// for stdin — see the dedicated `fmt_stdin` helper below), so one helper
/// covers both single-file and directory-mode invocations.
fn fmt_path(path: &Path, extra_args: &[&str]) -> std::process::Output {
    mds_bin()
        .arg("fmt")
        .arg(path)
        .args(extra_args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap()
}

#[cfg(unix)]
fn fmt_refuses_replacement_after_walk(extra: &[&str]) {
    let dir = tempfile::tempdir().unwrap();
    let page = dir.path().join("page.mds");
    let replacement = "Replacement   \n";
    fs::write(&page, "Original\n").unwrap();
    fs::write(dir.path().join("good.mds"), "Good\n").unwrap();
    let out = common::run_after_walk(mds_bin().arg("fmt").arg(dir.path()).args(extra), || {
        fs::rename(&page, dir.path().join("saved.txt")).unwrap();
        fs::write(&page, replacement).unwrap();
    });
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("mds::io") && stderr.contains("file changed"),
        "{stderr}"
    );
    assert!(stderr.contains("1 unchanged, 1 failed"), "{stderr}");
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(fs::read_to_string(page).unwrap(), replacement);
}

#[test]
#[cfg(unix)]
fn dir_fmt_refuses_a_file_replaced_after_walk() {
    fmt_refuses_replacement_after_walk(&[]);
}

#[test]
#[cfg(unix)]
fn dir_fmt_diff_refuses_a_file_replaced_after_walk() {
    fmt_refuses_replacement_after_walk(&["--diff"]);
}

#[test]
fn dir_fmt_refuses_a_parent_redirected_after_walk() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("sub");
    let moved = dir.path().join("moved");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("page.mds"), "Replacement   \n").unwrap();
    if !make_symlink(&sub, &dir.path().join("probe")) {
        return;
    }
    let out = common::run_after_walk(mds_bin().arg("fmt").arg(dir.path()).arg("--diff"), || {
        fs::rename(&sub, &moved).unwrap();
        assert!(make_symlink(&moved, &sub));
    });
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("mds::io") && stderr.contains("file changed"),
        "{stderr}"
    );
    assert!(
        stderr.contains("0 would reformat, 0 unchanged, 1 failed"),
        "{stderr}"
    );
    assert!(out.stdout.is_empty());
}

#[test]
fn dir_fmt_accepts_an_unchanged_tree_after_walk() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    let page = dir.path().join("sub").join("page.mds");
    fs::write(&page, "Original   \n").unwrap();
    let out = common::run_after_walk(mds_bin().arg("fmt").arg(dir.path()).arg("--diff"), || {});
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(
        stderr.contains("1 would reformat, 0 unchanged, 0 failed"),
        "{stderr}"
    );
    assert!(
        stdout.contains(&format!("+++ {}", page.display())),
        "{stdout}"
    );
    assert_eq!(fs::read_to_string(page).unwrap(), "Original   \n");
}

// ── AC-CF-1: single-file in-place rewrite, mtime, status lines ──────────────

#[test]
fn inplace_rewrites_only_when_changed() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("unformatted.mds");
    fs::write(&target, read_fixture("fmt_unformatted.mds")).unwrap();
    let original = fs::read_to_string(&target).unwrap();

    let output = fmt_path(&target, &[]);
    assert!(
        output.status.success(),
        "fmt should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let after = fs::read_to_string(&target).unwrap();
    assert_ne!(after, original, "content should have changed");
    assert!(!after.contains('\r'), "CRLF should be gone: {after:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Formatted"),
        "expected a Formatted status line, got: {stderr}"
    );
}

#[test]
fn inplace_unchanged_file_preserves_mtime_and_reports_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("clean.mds");
    fs::write(&target, read_fixture("fmt_formatted.mds")).unwrap();

    let before_bytes = fs::read(&target).unwrap();
    let before_mtime = fs::metadata(&target).unwrap().modified().unwrap();
    // Ensure the filesystem clock would visibly move if the file were rewritten.
    std::thread::sleep(Duration::from_millis(1100));

    let output = fmt_path(&target, &[]);
    assert!(
        output.status.success(),
        "fmt should succeed on an already-clean file"
    );

    // Assert both that the mtime is unchanged AND that the bytes are identical:
    // the mtime check alone is not enough to distinguish "same content written"
    // from "write skipped", because some filesystems may round mtime.
    let after_bytes = fs::read(&target).unwrap();
    assert_eq!(
        before_bytes, after_bytes,
        "file bytes must be identical for an already-clean file (no rewrite should occur)"
    );

    let after_mtime = fs::metadata(&target).unwrap().modified().unwrap();
    assert_eq!(
        before_mtime, after_mtime,
        "mtime must not change for an unchanged file"
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Unchanged"),
        "expected an Unchanged status line, got: {stderr}"
    );
}

#[test]
fn format_then_check_is_idempotent() {
    // T2-idem: format a file, then --check it -- must report clean (exit 0).
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("idem.mds");
    fs::write(&target, read_fixture("fmt_unformatted.mds")).unwrap();

    let first = fmt_path(&target, &[]);
    assert!(first.status.success());

    let check = fmt_path(&target, &["--check"]);
    assert!(
        check.status.success(),
        "second pass under --check should report clean; stderr: {}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn fmt_preserves_a_comment_in_check_diff_and_write_modes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("page.mds");
    let source = "@if 1 == 1:\r\n@# Keep  this\r note \t\r\nBody\r\n@end\r\n";
    let formatted = "@if 1 == 1:\n@# Keep  this note\nBody\n@end\n";
    fs::write(&path, source).unwrap();

    for (flag, code) in [("--check", 1), ("--diff", 0)] {
        let result = fmt_path(&path, &[flag]);
        assert_eq!(result.status.code(), Some(code), "fmt {flag}");
        assert!(
            fs::read(&path).unwrap() == source.as_bytes(),
            "fmt {flag} wrote to the file"
        );
        if flag == "--diff" {
            assert!(
                String::from_utf8_lossy(&result.stdout)
                    .lines()
                    .any(|line| line == "+@# Keep  this note"),
                "the patch must retain the comment after whitespace changes"
            );
        }
    }

    assert!(fmt_path(&path, &[]).status.success());
    assert!(
        fs::read(&path).unwrap() == formatted.as_bytes(),
        "fmt must retain the comment"
    );
    let clean = fmt_path(&path, &["--check", "--diff"]);
    assert!(clean.status.success());
    assert!(clean.stdout.is_empty(), "a second pass must have no patch");
}

#[test]
fn fmt_and_lint_fix_refuse_a_comment_before_frontmatter() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("page.mds");
    let valid = "---\nname: World\n---\nHello {{name}}\n";
    let invalid = format!("@# Before the header\r\n{}", valid.replace('\n', "\r\n"));
    for (args, code) in [(&["fmt"][..], 1), (&["lint", "--fix"][..], 2)] {
        let run = || mds_bin().args(args).arg(&path).output().unwrap();
        fs::write(&path, valid).unwrap();
        assert!(
            run().status.success(),
            "the header at byte zero must be accepted"
        );
        fs::write(&path, &invalid).unwrap();

        let output = run();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{args:?} must refuse the file"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("mds::syntax"), "expected a syntax error");
        assert!(
            stderr.contains("comments cannot precede frontmatter"),
            "expected the fixed frontmatter error"
        );
        assert!(
            fs::read(&path).unwrap() == invalid.as_bytes(),
            "refusal must preserve the original file bytes"
        );
    }
}

// ── T1: safety-gate path coverage (Syntax propagation + structural fallback) ──
//
// FormatterInvariant end-to-end is deliberately untested here: triggering it
// requires a formatter bug (the gate fires only when the formatter itself
// diverges from the original output). That cannot be induced without a test
// hook inside formatter.rs, which falls outside the scope of test-only changes.
// The white-box unit tests for `structural_equivalent` inside formatter.rs's
// own `#[cfg(test)]` module cover both branches of that function directly.
//
// What we DO test here:
//   - Syntax propagation: `unclosed_directive_block_exits_one_with_syntax_not_formatter_invariant`
//     (already present above) proves the gate surfaces real syntax errors and
//     leaves the file untouched.
//   - structural_equivalent fallback: the test below proves that a source file
//     referencing an undefined runtime variable (which doesn't compile standalone)
//     is still formatted via the token-comparison fallback, not rejected.

#[test]
fn structural_fallback_formats_file_with_undefined_var() {
    // A source with an undefined runtime variable does not compile standalone,
    // so the safety gate cannot do a real recompile-and-diff. It must fall
    // back to the structural_equivalent token comparison and succeed, because
    // real template files are often written for runtime vars supplied at render
    // time — refusing to format them would make `mds fmt` useless on templates.
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("template.mds");
    let src = "Hello {{undefined_runtime_var}}!\n\n\n\nBye.\n";
    fs::write(&target, src).unwrap();

    let output = fmt_path(&target, &[]);
    assert!(
        output.status.success(),
        "fmt must succeed on a file with undefined runtime var (structural fallback); \
         stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let after = fs::read_to_string(&target).unwrap();
    // Interior-verbatim (#150/#151): blank-line runs pass through verbatim
    // even via the structural fallback; only trailing edge is normalised (R2).
    assert_eq!(
        after, "Hello {{undefined_runtime_var}}!\n\n\n\nBye.\n",
        "interior blank-line runs must be preserved verbatim (interior-verbatim contract)"
    );
}

// ── AC-CF-2: stdin -> stdout, no file created ────────────────────────────────

fn fmt_stdin(input: &str, extra_args: &[&str]) -> std::process::Output {
    use std::io::Write;
    let mut child = mds_bin()
        .arg("fmt")
        .arg("-")
        .args(extra_args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn stdin_reads_and_writes_stdout_creates_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let before: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
    assert!(before.is_empty());

    let input = read_fixture("fmt_unformatted.mds");
    let output = mds_bin()
        .current_dir(dir.path())
        .arg("fmt")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            child.stdin.take().unwrap().write_all(input.as_bytes())?;
            child.wait_with_output()
        })
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        !stdout.contains('\r'),
        "stdout should be reformatted: {stdout:?}"
    );

    let after: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
    assert!(after.is_empty(), "fmt - must not create any file in cwd");
}

#[test]
fn stdin_filter_mode_is_idempotent() {
    // T2-filter-idem: pipe formatted output back through `fmt -` -> identical.
    let input = read_fixture("fmt_unformatted.mds");
    let first = fmt_stdin(&input, &[]);
    assert!(first.status.success());
    let once = String::from_utf8(first.stdout).unwrap();

    let second = fmt_stdin(&once, &[]);
    assert!(second.status.success());
    let twice = String::from_utf8(second.stdout).unwrap();

    assert_eq!(once, twice, "stdin filter mode must be idempotent");
}

/// `mds fmt -` into a pipe nobody reads keeps its verdict: exit 0, and nothing on stderr
/// that the same run into an open pipe does not print (#157).
///
/// #157 proposed `mds fmt --check . | head -n 1` as the check for this. That pipeline
/// cannot fail: `--check` reports on stderr and writes nothing to stdout. The filter
/// mode below does write stdout, and `tests/broken_pipe.rs` closes stdout or stderr
/// under every other `fmt` mode.
#[test]
fn stdin_into_a_closed_pipe_exits_0_and_an_open_pipe_gets_the_formatted_text() {
    use std::io::Write;
    let input = read_fixture("fmt_unformatted.mds");

    // Control: into an open pipe the reformatted text arrives on stdout, so the closed
    // run below really loses a write.
    let open = fmt_stdin(&input, &[]);
    let open_stderr = String::from_utf8_lossy(&open.stderr).into_owned();
    assert_eq!(
        open.status.code(),
        Some(0),
        "control: `mds fmt -` into an open pipe must exit 0; stderr: {open_stderr}"
    );
    let formatted = String::from_utf8(open.stdout).unwrap();
    assert!(
        !formatted.is_empty() && formatted != input && !formatted.contains('\r'),
        "control: `mds fmt -` must write the reformatted text to stdout; got {formatted:?}"
    );

    let mut child = mds_bin()
        .arg("fmt")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::from(closed_pipe()))
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // A child that exits before reading all of stdin closes it; that write error says
    // nothing about the child.
    let mut child_stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(input.as_bytes());
    });
    let closed = child.wait_with_output().unwrap();
    writer.join().unwrap();
    let closed_stderr = String::from_utf8_lossy(&closed.stderr);
    assert_eq!(
        closed.status.code(),
        Some(0),
        "`mds fmt -` into a closed pipe must exit 0, not a panic (101) or a signal (None); \
         stderr: {closed_stderr}"
    );
    assert_eq!(
        closed_stderr, open_stderr,
        "`mds fmt -` into a closed pipe must print nothing the open run does not"
    );
}

// ── AC-CF-3: directory mode, partials included, continue-on-error, summary ──

#[test]
fn dir_recurse_formats_every_mds_including_partials() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("main.mds"),
        read_fixture("fmt_unformatted.mds"),
    )
    .unwrap();
    fs::write(
        dir.path().join("_partial.mds"),
        read_fixture("_fmt_partial.mds"),
    )
    .unwrap();

    let output = fmt_path(dir.path(), &[]);
    assert!(
        output.status.success(),
        "dir fmt should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let main_after = fs::read_to_string(dir.path().join("main.mds")).unwrap();
    assert!(!main_after.contains('\r'), "main.mds should be reformatted");

    // Partials ARE formatted (deliberate divergence from build/check). The
    // partial's directive lines (@define/@end/@export) and the blank-line run
    // between @end and @export are OUTSIDE the @define body and must be
    // reformatted; the "Hello {x}!\r\n" line INSIDE the @define body
    // deliberately keeps its \r (raw-content exemption -- see formatter.rs's
    // module docs and the `message_body_carriage_return_is_preserved`-style
    // tests in mds-core/tests/fmt.rs), so this asserts the directive-level
    // change rather than a blanket "no \\r anywhere".
    let partial_after = fs::read_to_string(dir.path().join("_partial.mds")).unwrap();
    assert_ne!(
        partial_after,
        read_fixture("_fmt_partial.mds"),
        "_partial.mds should ALSO be reformatted"
    );
    assert!(
        partial_after.contains("@define greet(x):\n"),
        "directive trailing ws/\\r should be stripped even in a partial, got: {partial_after:?}"
    );
    assert!(
        partial_after.contains("@end\n\n\n\n@export"),
        "blank-line run between @end and @export must be preserved verbatim (interior-verbatim), got: {partial_after:?}"
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("formatted") && stderr.contains("unchanged") && stderr.contains("failed"),
        "expected a summary with formatted/unchanged/failed counts, got: {stderr}"
    );
}

#[test]
fn dir_continue_on_error_summary_nonzero_exit() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("good.mds"), "Hello, world!\n").unwrap();
    fs::write(dir.path().join("bad.mds"), "```\nunclosed fence\n").unwrap();

    let output = fmt_path(dir.path(), &[]);
    assert!(
        !output.status.success(),
        "dir fmt with a failing file must exit non-zero"
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("1 failed") || stderr.contains("failed"),
        "summary must mention the failure, got: {stderr}"
    );
}

#[test]
fn dir_already_formatted_tree_reports_all_unchanged_exit_zero() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("clean.mds"),
        read_fixture("fmt_formatted.mds"),
    )
    .unwrap();

    let output = fmt_path(dir.path(), &[]);
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("1 unchanged"),
        "expected '1 unchanged' in summary, got: {stderr}"
    );
}

// ── AC-CF-9 (EC-9): partial + parent that @includes it stay compile-equivalent ─

#[test]
fn parent_that_includes_partial_compiles_unchanged_after_formatting_both() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("_fmt_partial.mds"),
        read_fixture("_fmt_partial.mds"),
    )
    .unwrap();
    let parent = dir.path().join("parent.mds");
    fs::write(&parent, read_fixture("fmt_parent_includes_partial.mds")).unwrap();

    let before = mds_bin()
        .arg("build")
        .arg(&parent)
        .arg("-o")
        .arg("-")
        .output()
        .unwrap();
    assert!(before.status.success(), "pre-format build should succeed");

    let output = fmt_path(dir.path(), &[]);
    assert!(
        output.status.success(),
        "formatting the dir should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let after = mds_bin()
        .arg("build")
        .arg(&parent)
        .arg("-o")
        .arg("-")
        .output()
        .unwrap();
    assert!(after.status.success(), "post-format build should succeed");
    assert_eq!(
        before.stdout, after.stdout,
        "compiled output must be unchanged after formatting the partial + parent"
    );
}

// ── AC-CF-4: --check exits 0 clean / 1 dirty, never writes ──────────────────

#[test]
fn check_clean_file_exits_zero_no_write() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("clean.mds");
    fs::write(&target, read_fixture("fmt_formatted.mds")).unwrap();
    let before = fs::read_to_string(&target).unwrap();
    let before_mtime = fs::metadata(&target).unwrap().modified().unwrap();

    let output = fmt_path(&target, &["--check"]);
    assert!(output.status.success(), "check on clean file should exit 0");

    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        before,
        "must not write"
    );
    assert_eq!(
        fs::metadata(&target).unwrap().modified().unwrap(),
        before_mtime
    );
}

#[test]
fn check_dirty_file_exits_nonzero_no_write() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("dirty.mds");
    fs::write(&target, read_fixture("fmt_unformatted.mds")).unwrap();
    let before = fs::read_to_string(&target).unwrap();

    let output = fmt_path(&target, &["--check"]);
    assert!(
        !output.status.success(),
        "check on a file that would change must exit non-zero"
    );
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        before,
        "--check must never write"
    );
}

#[test]
fn dir_check_reports_would_reformat_and_exits_nonzero() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("dirty.mds"),
        read_fixture("fmt_unformatted.mds"),
    )
    .unwrap();

    let output = fmt_path(dir.path(), &["--check"]);
    assert!(
        !output.status.success(),
        "dir --check with dirty files must exit non-zero"
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("would reformat"),
        "expected 'would reformat' summary wording under --check, got: {stderr}"
    );

    // No file should have been touched.
    let content = fs::read_to_string(dir.path().join("dirty.mds")).unwrap();
    assert!(
        content.contains('\r'),
        "--check must never write, CRLF should survive"
    );
}

// ── AC-CF-5: --diff prints unified diff, writes nothing ─────────────────────

#[test]
fn diff_prints_unified_diff_to_stdout_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("dirty.mds");
    fs::write(&target, read_fixture("fmt_unformatted.mds")).unwrap();
    let before = fs::read_to_string(&target).unwrap();

    let output = fmt_path(&target, &["--diff"]);
    assert!(
        output.status.success(),
        "--diff alone should exit 0 even when changes exist"
    );

    let stdout = String::from_utf8(output.stdout).unwrap();
    // `---`/`+++` are the unified diff file headers; `@@` is the hunk header.
    // Checking `@@` is more discriminating than `---` alone, which could be
    // satisfied by frontmatter content that starts with `---`.
    assert!(
        stdout.contains("---"),
        "expected unified diff --- header, got: {stdout:?}"
    );
    assert!(
        stdout.contains("+++"),
        "expected unified diff +++ header, got: {stdout:?}"
    );
    assert!(
        stdout.contains("@@"),
        "expected unified diff @@ hunk header, got: {stdout:?}"
    );
    assert!(stdout.lines().any(|line| line == "-@if name:   "));
    assert!(stdout.lines().any(|line| line == "+@if name:"));

    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        before,
        "--diff must never write"
    );
}

#[test]
fn diff_on_clean_file_prints_nothing_and_exits_zero() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("clean.mds");
    fs::write(&target, read_fixture("fmt_formatted.mds")).unwrap();

    let output = fmt_path(&target, &["--diff"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.trim().is_empty(),
        "no diff expected for a clean file, got: {stdout:?}"
    );
}

#[test]
fn diff_on_malformed_file_exits_nonzero() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("bad.mds");
    fs::write(&target, read_fixture("fmt_malformed.mds")).unwrap();

    let output = fmt_path(&target, &["--diff"]);
    assert!(
        !output.status.success(),
        "--diff on unparseable input must exit non-zero"
    );
}

// ── AC-CF-6: --check --diff combined ─────────────────────────────────────────

#[test]
fn check_and_diff_combined_prints_diff_and_exits_nonzero() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("dirty.mds");
    fs::write(&target, read_fixture("fmt_unformatted.mds")).unwrap();

    let output = fmt_path(&target, &["--check", "--diff"]);
    assert!(
        !output.status.success(),
        "--check --diff must exit non-zero when changes exist"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("---") && stdout.contains("+++"),
        "expected a diff, got: {stdout:?}"
    );
}

// ── AC-CF-7: no-arg auto-detect ──────────────────────────────────────────────

#[test]
fn autodetect_single_mds_file_in_cwd() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("only.mds"),
        read_fixture("fmt_unformatted.mds"),
    )
    .unwrap();

    let output = mds_bin()
        .current_dir(dir.path())
        .arg("fmt")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "auto-detect should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let content = fs::read_to_string(dir.path().join("only.mds")).unwrap();
    assert!(
        !content.contains('\r'),
        "auto-detected file should be formatted"
    );
}

#[test]
fn autodetect_errors_on_zero_files() {
    let dir = tempfile::tempdir().unwrap();
    let output = mds_bin()
        .current_dir(dir.path())
        .arg("fmt")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "auto-detect with zero .mds files must fail"
    );
}

#[test]
fn autodetect_errors_on_multiple_files() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.mds"), "Hello!\n").unwrap();
    fs::write(dir.path().join("b.mds"), "Hello!\n").unwrap();
    let output = mds_bin()
        .current_dir(dir.path())
        .arg("fmt")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "auto-detect with multiple .mds files must fail"
    );
}

// ── AC-CF-8: --quiet suppresses status but never errors ─────────────────────

#[test]
fn quiet_suppresses_status_line() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("dirty.mds");
    fs::write(&target, read_fixture("fmt_unformatted.mds")).unwrap();

    let output = mds_bin()
        .arg("--quiet")
        .arg("fmt")
        .arg(&target)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.trim().is_empty(),
        "quiet should suppress status, got: {stderr}"
    );
}

#[test]
fn quiet_does_not_suppress_errors() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("bad.mds");
    fs::write(&target, read_fixture("fmt_malformed.mds")).unwrap();

    let output = mds_bin()
        .arg("--quiet")
        .arg("fmt")
        .arg(&target)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "malformed input must still fail under --quiet"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.trim().is_empty(),
        "errors must still be printed under --quiet"
    );
}

// ── Malformed input / missing / not-.mds / symlink / oversized / bad-utf8 ───

#[test]
fn malformed_single_file_exits_one_with_diagnostic() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("bad.mds");
    fs::write(&target, read_fixture("fmt_malformed.mds")).unwrap();

    let output = fmt_path(&target, &[]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "syntax error should map to exit 1"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("syntax") || stderr.contains("fence"),
        "expected a diagnostic mentioning the syntax problem, got: {stderr}"
    );
    // Must not have written a garbled file.
    let content = fs::read_to_string(&target).unwrap();
    assert_eq!(
        content,
        read_fixture("fmt_malformed.mds"),
        "malformed file must be untouched"
    );
}

#[test]
fn fmt_refuses_quoted_imports_in_every_module_kind() {
    common::with_imports_form_cases(|entry, rejected, case| {
        let output = fmt_path(entry, &[]);
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            output.status.code(),
            Some(i32::from(rejected)),
            "{case}: {stderr}"
        );
        if rejected {
            assert!(stderr.contains("mds::yaml"), "{case}: {stderr}");
            assert!(
                stderr
                    .lines()
                    .any(|line| line.ends_with(common::IMPORTS_FORM_MESSAGE)),
                "{case}: {stderr}"
            );
            assert!(output.stdout.is_empty(), "{case}");
        }
    });
}

#[test]
fn unclosed_directive_block_exits_one_with_syntax_not_formatter_invariant() {
    // An unclosed `@message` (parse-level malformation, unlike the unclosed
    // code fence in fmt_malformed.mds which fails in the lexer) must be
    // rejected with the real syntax error and leave the file untouched —
    // not silently "formatted" nor reported as a formatter bug.
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("unclosed.mds");
    let src = "@message user:\nHi there\n";
    fs::write(&target, src).unwrap();

    let output = fmt_path(&target, &[]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "unclosed block should map to exit 1"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("syntax") && stderr.contains("@end"),
        "expected a syntax diagnostic about the missing @end, got: {stderr}"
    );
    assert!(
        !stderr.contains("formatter_invariant") && !stderr.contains("file an issue"),
        "author error must not be reported as a formatter bug, got: {stderr}"
    );
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        src,
        "malformed file must be left untouched"
    );
}

#[test]
fn dir_malformed_file_continues_and_reports_one_failed() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("bad.mds"),
        read_fixture("fmt_malformed.mds"),
    )
    .unwrap();
    fs::write(
        dir.path().join("good.mds"),
        read_fixture("fmt_unformatted.mds"),
    )
    .unwrap();

    let output = fmt_path(dir.path(), &[]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("1 failed"),
        "expected '1 failed' in summary, got: {stderr}"
    );

    // good.mds must still have been formatted (continue-on-error).
    let good_after = fs::read_to_string(dir.path().join("good.mds")).unwrap();
    assert!(
        !good_after.contains('\r'),
        "good.mds should still be formatted"
    );
}

#[test]
fn missing_file_exits_two() {
    let output = fmt_path(Path::new("/tmp/no_such_fmt_target_xyz.mds"), &[]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn non_mds_extension_rejected_exits_two() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("notes.txt");
    fs::write(&target, "just some text\n").unwrap();

    let output = fmt_path(&target, &[]);
    assert_eq!(
        output.status.code(),
        Some(2),
        "non-.mds explicit file must be rejected"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("mds") || stderr.contains("extension"),
        "expected a not-an-mds-file diagnostic, got: {stderr}"
    );
}

#[test]
fn symlinked_file_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.mds");
    fs::write(&real, "Hello!\n").unwrap();
    let link = dir.path().join("link.mds");
    if !make_symlink(&real, &link) {
        return;
    }

    let output = fmt_path(&link, &[]);
    assert!(!output.status.success(), "symlinked file must be rejected");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("symlink"),
        "expected symlink diagnostic, got: {stderr}"
    );
}

#[test]
fn symlinked_directory_root_rejected() {
    let real_dir = tempfile::tempdir().unwrap();
    fs::write(real_dir.path().join("page.mds"), "Hello!\n").unwrap();
    let link_parent = tempfile::tempdir().unwrap();
    let link_path = link_parent.path().join("linked");
    if !make_symlink(real_dir.path(), &link_path) {
        return;
    }

    let output = fmt_path(&link_path, &[]);
    assert!(
        !output.status.success(),
        "symlinked directory root must be rejected"
    );
}

#[test]
fn oversized_file_exits_three() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("huge.mds");
    let content = "x".repeat(10 * 1024 * 1024 + 1);
    fs::write(&target, &content).unwrap();

    let output = fmt_path(&target, &[]);
    assert_eq!(
        output.status.code(),
        Some(3),
        "oversized source should map to exit 3"
    );
}

/// #147: this file's name is plain ASCII — only its CONTENT is invalid UTF-8 —
/// so there is nothing Unix-specific here (unlike `fmt_non_utf8_path_exits_two`
/// below, which constructs a hostile FILENAME via a Unix-only API). Runs on
/// every host; was gated `#[cfg(unix)]` for no discoverable reason.
#[test]
fn bad_utf8_exits_two() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("bad_utf8.mds");
    std::fs::write(&target, [0xFF, 0xFE, b'\n']).unwrap();

    let output = fmt_path(&target, &[]);
    assert_eq!(
        output.status.code(),
        Some(2),
        "invalid UTF-8 should map to exit 2"
    );
}

// ── Channel discipline: capture stdout/stderr separately ────────────────────

#[test]
fn channels_stdout_only_content_stderr_only_status() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("dirty.mds");
    fs::write(&target, read_fixture("fmt_unformatted.mds")).unwrap();

    // Write mode: nothing on stdout, status on stderr.
    let output = fmt_path(&target, &[]);
    assert!(
        output.stdout.is_empty(),
        "write mode must not print to stdout"
    );
    assert!(
        !output.stderr.is_empty(),
        "write mode should print status to stderr"
    );
}

#[test]
fn channels_diff_goes_to_stdout_summary_to_stderr_in_dir_mode() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("dirty.mds"),
        read_fixture("fmt_unformatted.mds"),
    )
    .unwrap();

    let output = fmt_path(dir.path(), &["--diff"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stdout.contains("---") || stdout.contains("+++"),
        "diff should be on stdout: {stdout}"
    );
    assert!(
        !stderr.contains("---") && !stderr.contains("+++"),
        "diff must not leak to stderr: {stderr}"
    );
}

// ── Config: mds.json `fmt` section ───────────────────────────────────────────

#[test]
fn fmt_config_section_parses_and_pre_existing_configs_still_load() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("dirty.mds");
    fs::write(&target, read_fixture("fmt_unformatted.mds")).unwrap();
    fs::write(
        dir.path().join("mds.json"),
        r#"{"build": {"output_dir": "dist"}, "fmt": {"sort_frontmatter_keys": false}}"#,
    )
    .unwrap();

    let output = fmt_path(&target, &[]);
    assert!(
        output.status.success(),
        "fmt should succeed with a fmt-section config present; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn pre_existing_config_without_fmt_section_still_loads() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("dirty.mds");
    fs::write(&target, read_fixture("fmt_unformatted.mds")).unwrap();
    fs::write(
        dir.path().join("mds.json"),
        r#"{"build": {"output_dir": "dist"}}"#,
    )
    .unwrap();

    let output = fmt_path(&target, &[]);
    assert!(
        output.status.success(),
        "fmt should succeed with a pre-existing (no fmt section) config; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

// ── Walker default exclusion: node_modules ────────────────────────────────────

/// `mds fmt <dir>` must leave files inside `node_modules/` untouched.
/// The summary must not count the `node_modules` file in the formatted/unchanged
/// total — the directory is simply not traversed.
#[test]
fn dir_fmt_skips_node_modules() {
    let dir = tempfile::tempdir().unwrap();
    // One normal file that needs formatting (has \r so it changes).
    fs::write(dir.path().join("main.mds"), "Hello \r\nworld\r\n").unwrap();
    // File inside node_modules — must not be touched.
    let nm = dir.path().join("node_modules");
    std::fs::create_dir(&nm).unwrap();
    fs::write(nm.join("lib.mds"), "lib content\r\n").unwrap();

    let output = fmt_path(dir.path(), &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);

    // The node_modules file must not have been modified.
    let nm_content = fs::read_to_string(nm.join("lib.mds")).unwrap();
    assert_eq!(
        nm_content, "lib content\r\n",
        "node_modules/lib.mds must not be reformatted"
    );

    // Summary must say "1 formatted" (only the root-level main.mds), not "2".
    assert!(
        stderr.contains("1 formatted"),
        "summary must show exactly 1 formatted file (node_modules excluded); got: {stderr}"
    );
    assert!(
        output.status.success(),
        "fmt should succeed; stderr: {stderr}"
    );
}

// ── RELEASE BLOCKER 3: formatter gate must not false-positive on trailing blank ──

/// `mds fmt` on a non-compiling source (undefined variable → structural_equivalent
/// fallback) with a trailing blank line after the final directive must exit 0 and
/// write the formatted file — NOT exit 1 with "formatter_invariant".
///
/// Before the fix, R2's `trim_end()` deleted the trailing Text("\n") token from the
/// formatted output while the source still had it, triggering a spurious
/// FormatterInvariant error in structural_equivalent's token-count guard.
#[test]
fn gate_fallback_no_false_positive_on_trailing_blank_line_exits_zero() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("trailing_blank.mds");
    // Non-compiling source (undefined_var): takes structural_equivalent path.
    // Trailing blank line after @end: was the trigger for the false positive.
    fs::write(&target, "@if undefined_var:\nx\n@end\n\n").unwrap();

    let output = fmt_path(&target, &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("formatter_invariant") && !stderr.contains("file an issue"),
        "trailing blank line must NOT produce a FormatterInvariant, got: {stderr}"
    );
    assert!(
        output.status.success(),
        "fmt must succeed (exit 0) for a non-compiling source with trailing blank; stderr: {stderr}"
    );

    // The file must have been formatted (trailing blank trimmed).
    let after = fs::read_to_string(&target).unwrap();
    assert_eq!(
        after, "@if undefined_var:\nx\n@end\n",
        "formatted file must have trailing blank removed"
    );
}

// ── format_str_named: file path appears in error output ───────────────────────

/// Single-file mode: when the source has a genuine syntax error (unclosed @if),
/// `mds fmt` must show the file path in stderr so the user can locate the problem.
/// The file name must appear regardless of whether it is a lex- or parse-level error.
#[test]
fn single_file_syntax_error_includes_path_in_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("broken.mds");
    fs::write(&target, "@if cond:\nHello\n").unwrap(); // unclosed @if -> parse-level Syntax

    let output = fmt_path(&target, &[]);

    assert!(
        !output.status.success(),
        "fmt must fail (exit non-zero) on syntax error"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("broken.mds"),
        "stderr must contain the file name so the user can locate the problem; got: {stderr}"
    );
}

/// Directory mode: each failing file should be identified in stderr.
/// The file path prefix (`{file}: `) must appear before the error so large
/// directory runs show which file triggered each failure.
#[test]
fn dir_mode_format_error_includes_file_prefix_in_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.mds");
    let good = dir.path().join("good.mds");
    fs::write(&bad, "@if cond:\nHello\n").unwrap(); // unclosed @if -> format error
    fs::write(&good, "Hello!\n").unwrap();

    let output = fmt_path(dir.path(), &[]);

    // Exit non-zero because bad.mds failed.
    assert!(
        !output.status.success(),
        "fmt should exit non-zero when a file in the directory fails"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    // The bad file's name must appear in stderr (either as a {file}: prefix or in the error).
    assert!(
        stderr.contains("bad.mds"),
        "dir-mode stderr must identify the failing file; got: {stderr}"
    );
}

/// `mds fmt --check` summary includes the unchanged count alongside the would-reformat count.
/// New format: `{changed} would reformat, {unchanged} unchanged, {fail} failed`
#[test]
fn dir_check_summary_includes_unchanged_count() {
    let dir = tempfile::tempdir().unwrap();
    // One dirty file (would reformat) + one already-clean file (unchanged).
    fs::write(
        dir.path().join("dirty.mds"),
        read_fixture("fmt_unformatted.mds"),
    )
    .unwrap();
    fs::write(
        dir.path().join("clean.mds"),
        read_fixture("fmt_formatted.mds"),
    )
    .unwrap();

    let output = fmt_path(dir.path(), &["--check"]);
    assert!(
        !output.status.success(),
        "dir --check with a dirty file must exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("would reformat") && stderr.contains("unchanged"),
        "check summary must include both 'would reformat' and 'unchanged'; got: {stderr}"
    );
    // Verify the exact format: "N would reformat, M unchanged, K failed"
    assert!(
        stderr.contains("1 would reformat") && stderr.contains("1 unchanged"),
        "expected '1 would reformat' and '1 unchanged' in summary; got: {stderr}"
    );
}

// ── Bare-filename regression (PF-006) ────────────────────────────────────────

/// A syntax error in a bare-filename source must exit non-zero and propagate
/// the syntax diagnostic.
///
/// Regression for PF-006: `path.parent()` on a bare filename returns `Some("")`.
/// Resolving the empty base directory `""` failed with `MdsError::Io`, which the
/// `assert_equivalent` fallback path silently swallowed (fell through to
/// `structural_equivalent`) instead of propagating the `MdsError::Syntax` error.
/// After the `resolve_base_dir` + `effective_parent` fix the syntax error must
/// surface as a non-zero exit.
///
/// Uses `.current_dir(tempdir)` with a bare argument — absolute paths go through
/// a different code path and never triggered the bug.
#[test]
fn fmt_bare_filename_propagates_syntax_error() {
    let dir = tempfile::tempdir().unwrap();
    // An unclosed @message block is a parse-level syntax error (missing @end).
    // This same source is used by unclosed_directive_block_exits_one_with_syntax_not_formatter_invariant
    // (which passes an absolute path); our test exercises the bare-filename path.
    let src = "@message user:\nHi there\n";
    fs::write(dir.path().join("broken.mds"), src).unwrap();

    let output = mds_bin()
        .arg("fmt")
        .arg("broken.mds") // bare filename — the only form that triggered the bug
        .current_dir(dir.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        !output.status.success(),
        "fmt of a bare broken filename must exit non-zero; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("syntax") || stderr.contains("@end"),
        "stderr must name the syntax problem; got: {stderr}"
    );
    // File must be untouched — the formatter must never write garbled output.
    let after = fs::read_to_string(dir.path().join("broken.mds")).unwrap();
    assert_eq!(after, src, "broken file must be left untouched");
}

// ── ESC injection regression — mds fmt (issue #176 / ESC-INJECTION) ──────────

/// Regression gate: `mds fmt <file>` (single-file mode) must not emit raw ESC
/// bytes to stderr when the source file contains a raw ESC byte that reaches
/// `MdsError::Syntax`.
///
/// Single-file fmt errors propagate to `main()` via `?`, which is the
/// last-resort sanitizer boundary at `main.rs`.  This test validates that
/// boundary for the fmt subcommand specifically.
#[test]
fn fmt_single_file_esc_byte_in_syntax_error_is_sanitized_on_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("esc_fmt.mds");
    fs::write(&path, b"@define \x1bfoo:\nhello\n").unwrap();

    let out = fmt_path(&path, &[]);

    assert_ne!(
        out.status.code(),
        Some(0),
        "fmt with syntax error should fail; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !out.stderr.contains(&0x1Bu8),
        "raw ESC byte (0x1B) must be sanitized before writing to stderr (fmt single-file); \
         got (hex): {:02x?}",
        &out.stderr[..out.stderr.len().min(512)]
    );
    assert!(
        !out.stdout.contains(&0x1Bu8),
        "raw ESC byte (0x1B) must not appear in stdout (fmt single-file); \
         got (hex): {:02x?}",
        &out.stdout[..out.stdout.len().min(512)]
    );
}

// ── Permission preservation (issue #25 — atomic write regression gate) ──────

/// Regression gate: `mds fmt <file>` (single-file mode) must preserve the
/// original Unix file mode after formatting.
///
/// The write path was changed from bare `std::fs::write` (which truncates the
/// existing file in place, keeping its permissions) to `atomic_write_file` (temp
/// file + rename).  `tempfile::Builder` defaults to mode 0600; without permission
/// preservation the rename would silently turn a 0644 source file into owner-only.
///
/// `atomic_write_file` already handles this (commit c5aa086 hardened the lint
/// path) — this test locks in the same guarantee for the fmt path.
///
/// `#[cfg(unix)]`: Unix permission mode bits have no Windows equivalent (#147).
#[cfg(unix)]
#[test]
fn fmt_single_file_preserves_mode_0644() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("perm_test.mds");
    // Write unformatted content that fmt will actually rewrite.
    fs::write(&target, read_fixture("fmt_unformatted.mds")).unwrap();
    // Set 0644 explicitly (some systems may default differently).
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();

    let output = fmt_path(&target, &[]);
    assert!(
        output.status.success(),
        "fmt should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        mode, 0o644,
        "fmt single-file must preserve file mode 0644 after atomic write; got 0{mode:o}"
    );
}

/// Regression gate: `mds fmt <dir>` (directory mode) must preserve the original
/// Unix file mode after formatting.
///
/// Directory mode routes through `format_one_file` → `atomic_write_file`.
/// Same tempfile-0600 hazard as the single-file path above.
///
/// `#[cfg(unix)]`: Unix permission mode bits have no Windows equivalent (#147).
#[cfg(unix)]
#[test]
fn fmt_directory_mode_preserves_mode_0644() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("perm_dir_test.mds");
    fs::write(&target, read_fixture("fmt_unformatted.mds")).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();

    // Run fmt on the DIRECTORY — exercises format_one_file, not run_fmt_file.
    let output = fmt_path(dir.path(), &[]);
    assert!(
        output.status.success(),
        "fmt dir should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        mode, 0o644,
        "fmt directory mode must preserve file mode 0644 after atomic write; got 0{mode:o}"
    );
}

/// Regression gate: `mds fmt <dir>` (directory mode) must not emit raw ESC bytes
/// to stderr when a source file contains a raw ESC byte that reaches `MdsError::Syntax`.
///
/// Directory mode routes through `format_one_file`, which previously called
/// `eprintln!("{file_name}: {e:?}")` without sanitization.  That path is now
/// guarded by `crate::output::eprint_error` (avoids PF-004 parallel-path gap).
#[test]
fn fmt_directory_esc_byte_in_syntax_error_is_sanitized_on_stderr() {
    let dir = tempfile::tempdir().unwrap();
    // Raw ESC byte (0x1B) on the error line so miette renders it in the source context frame.
    fs::write(
        dir.path().join("esc_fmt_dir.mds"),
        b"@define \x1bfoo:\nhello\n",
    )
    .unwrap();

    let out = fmt_path(dir.path(), &[]);

    assert_ne!(
        out.status.code(),
        Some(0),
        "fmt dir with syntax error should fail; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !out.stderr.contains(&0x1Bu8),
        "raw ESC byte (0x1B) must be sanitized before writing to stderr (fmt directory); \
         got (hex): {:02x?}",
        &out.stderr[..out.stderr.len().min(512)]
    );
    assert!(
        !out.stdout.contains(&0x1Bu8),
        "raw ESC byte (0x1B) must not appear in stdout (fmt directory); \
         got (hex): {:02x?}",
        &out.stdout[..out.stdout.len().min(512)]
    );
}

// ── C4/F6: existence-before-extension ordering for fmt ───────────────────────

/// A non-existent path that also lacks the `.mds` extension must report
/// `mds::file_not_found` (exit 2), NOT `mds::not_mds` (exit 2): `ensure_existing_mds_file`
/// checks existence before the extension.
///
/// Positive control (PF-013): once the same path exists it IS refused as
/// `mds::not_mds`, `not an MDS file`, so the absence check looks for the code and text
/// that error really carries.
#[test]
fn fmt_nonexistent_non_mds_reports_file_not_found_not_extension_error() {
    let dir = tempfile::tempdir().unwrap();
    // Path that does not exist AND has a non-.mds extension.
    let missing = dir.path().join("missing_file_12345.txt");

    let output = fmt_path(&missing, &[]);

    assert_eq!(
        output.status.code(),
        Some(2),
        "non-existent file must exit 2; got: {:?}",
        output.status.code()
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("mds::file_not_found") && stderr.contains("file not found"),
        "error must be file-not-found (not extension error); got: {stderr:?}"
    );
    assert!(
        !stderr.contains("mds::not_mds") && !stderr.contains("not an MDS file"),
        "must NOT report 'not an MDS file' for a non-existent path; got: {stderr:?}"
    );

    std::fs::write(&missing, "Hello!\n").unwrap();
    let output = fmt_path(&missing, &[]);
    assert_eq!(
        output.status.code(),
        Some(2),
        "control: an existing .txt exits 2"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("mds::not_mds") && stderr.contains("not an MDS file"),
        "control: an existing .txt is mds::not_mds; got: {stderr:?}"
    );
}

// ── R3 / CWE-209: fmt raw-read errors name the project-root-relative path ────

#[test]
fn r3_fmt_read_error_names_root_relative_path() {
    // Invalid UTF-8 fails on the raw-read path (fmt.rs read_source_file),
    // which must anchor its display root at the project root so the error
    // message shows "sub/bad.mds" — never a bare basename and never the
    // canonical absolute path (R3 / CWE-209; mirrors lint.rs).
    let dir = tempfile::tempdir().unwrap();
    // Canonical form (macOS: /var → /private/var) — what a leaked key carries.
    let root = dir.path().canonicalize().unwrap();
    // Deterministic project-root walk-up anchor.
    std::fs::write(root.join(".mdsroot"), "").unwrap();
    let sub = root.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let input = sub.join("bad.mds");
    fs::write(&input, b"Hello \xFF\xFE world\n").unwrap();

    let output = fmt_path(&input, &[]);

    assert_eq!(
        output.status.code(),
        Some(2),
        "invalid UTF-8 must exit 2 (I/O class); stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    let root_str = root.to_str().unwrap();
    // Positive control (PF-013): a message carrying the absolute path WOULD be
    // caught by the absence assertion below.
    let planted = format!("invalid UTF-8 in {}: …", input.display());
    assert!(
        planted.contains(root_str),
        "positive control: planted absolute form must match the absence predicate"
    );
    assert!(
        stderr.contains("sub/bad.mds"),
        "fmt read error must show the project-root-relative path; got: {stderr}"
    );
    assert!(
        !stderr.contains(root_str),
        "fmt read error must not leak the absolute path prefix; got: {stderr}"
    );
}

/// #217: `mds fmt <path that is not valid UTF-8>` exits 2, like `lint` and `build`.
///
/// The module doc has promised "2: file not found / not `.mds` / I/O / bad UTF-8" since
/// the subcommand shipped, and `check_symlink` — two statements earlier in the very same
/// function — already exits 2 (`symlinked_input_rejected_exits_two`). The undecodable-path
/// arm raised a bare `miette::miette!`, which does not downcast to `MdsError` and so fell
/// through `exit_code` to 1: one input class produced two different exit codes depending
/// on which of two adjacent checks caught it first.
///
/// Positive control: the same content under a normally named path exits 0, so the exit-2
/// assertion cannot be satisfied by a `fmt` that is simply broken.
///
/// The invalid bytes are built at RUNTIME from numeric values; no escape sequence or raw
/// byte appears in this source file (source hygiene gate).
///
/// `#[cfg(unix)]`: constructs the hostile filename via `OsStringExt::from_vec`
/// (arbitrary bytes), a Unix-only API; Windows paths are UTF-16 and have no
/// equivalent construction from arbitrary bytes (#147).
#[cfg(unix)]
#[test]
fn fmt_non_utf8_path_exits_two() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    // CONTROL ARM — a normally named, already-formatted source.
    let control_dir = tempfile::tempdir().unwrap();
    fs::write(control_dir.path().join("ok.mds"), "Hello\n").unwrap();
    let control = fmt_path(&control_dir.path().join("ok.mds"), &[]);
    assert_eq!(
        control.status.code(),
        Some(0),
        "control: a source named in UTF-8 must format cleanly; stderr: {}",
        String::from_utf8_lossy(&control.stderr)
    );

    // HOSTILE ARM — the same content under a name that is not valid UTF-8.
    let dir = tempfile::tempdir().unwrap();
    let raw: Vec<u8> = vec![0xff, 0xfe, b'.', b'm', b'd', b's'];
    let hostile = dir.path().join(OsString::from_vec(raw));

    if fs::write(&hostile, "Hello\n").is_err() {
        // macOS (APFS / HFS+) enforces valid UTF-8 in filenames and rejects this create
        // with EILSEQ, so the ON-DISK half is a Linux-CI gate. The control arm above has
        // already run here. Any OTHER unix filesystem must accept the name and reach the
        // assertions below — panic rather than skip silently, so a genuine regression
        // can never masquerade as a skip.
        #[cfg(not(target_os = "macos"))]
        panic!(
            "fmt_non_utf8_path_exits_two: a non-UTF-8 filename was rejected by the \
             filesystem — unexpected on this platform"
        );
        #[cfg(target_os = "macos")]
        return;
    }

    let output = fmt_path(&hostile, &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(2),
        "#217: an undecodable path is an I/O failure, not a format failure; \
         stderr: {stderr}"
    );
    assert!(
        stderr.contains("not valid UTF-8"),
        "the diagnostic must say why; got: {stderr}"
    );
}

// ── #390: a directory entry's `--diff` header ───────────────────────────────

/// The first two lines `mds fmt <args> --diff` prints, run in `cwd`.
fn diff_header(cwd: &Path, args: &[&str]) -> Vec<String> {
    let out = mds_bin()
        .current_dir(cwd)
        .arg("fmt")
        .args(args)
        .arg("--diff")
        .output()
        .expect("run mds fmt");
    String::from_utf8(out.stdout)
        .expect("a diff is UTF-8")
        .lines()
        .take(2)
        .map(str::to_owned)
        .collect()
}

/// The `--diff` header of a directory's entry names it below the directory argument as
/// typed, so it equals the header the same file gets as a file argument typed that way
/// (#390). Control: the file argument's run prints that header.
#[test]
fn a_directory_entry_s_diff_header_equals_its_file_mode_header() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("src").join("inner");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("b.mds"), read_fixture("fmt_unformatted.mds")).unwrap();
    let typed = ["src", "inner", "b.mds"].join(std::path::MAIN_SEPARATOR_STR);

    let file_mode = diff_header(dir.path(), &[&typed]);
    assert_eq!(
        file_mode,
        [format!("--- {typed}"), format!("+++ {typed}")],
        "control: the file argument's diff header"
    );
    assert_eq!(
        diff_header(dir.path(), &["src"]),
        file_mode,
        "the directory's entry is named as the file argument is"
    );
}

/// A directory's entry whose name holds U+001B is refused before its diff, and the
/// refusal names it escaped; nothing either stream carries holds the raw byte (#390).
/// Control: the run still prints its other entry's diff header.
///
/// Unix-only: Windows file systems refuse a control character in a file name.
#[cfg(unix)]
#[test]
fn a_directory_entry_named_with_a_control_character_is_named_escaped() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("b.mds"), read_fixture("fmt_unformatted.mds")).unwrap();
    let hostile = format!("a{}b.mds", '\x1b');
    fs::write(src.join(&hostile), read_fixture("fmt_unformatted.mds")).unwrap();

    let out = mds_bin()
        .current_dir(dir.path())
        .args(["fmt", "src", "--diff"])
        .output()
        .expect("run mds fmt");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stdout.starts_with("--- src/b.mds\n+++ src/b.mds\n"),
        "control: the other entry's diff; stdout: {stdout}"
    );
    assert!(
        !out.stdout.contains(&0x1B) && !out.stderr.contains(&0x1B),
        "no raw ESC on either stream; stdout: {stdout:?}; stderr: {stderr:?}"
    );
    let escaped = format!("src/a{}u001Bb.mds", '\\');
    assert!(
        stderr.contains(&escaped),
        "the refusal names the entry escaped, {escaped:?}; stderr: {stderr}"
    );
}
