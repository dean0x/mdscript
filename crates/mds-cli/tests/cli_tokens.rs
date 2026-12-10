//! Build token reports and pre-write budgets.

mod common;
#[allow(dead_code)] // Each integration target uses a subset of this shared harness.
mod net_listener;

use std::fs;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::Value;
use tempfile::{tempdir, TempDir};

const SMALL: &str = "Hi\n";
const LARGE: &str = "Hello world\n";
const BUDGET: &str = r#"{"build":{"token_budget":2}}"#;
const BREACH: &str = "mds::token_budget";

fn project(files: &[(&str, &str)]) -> TempDir {
    let dir = tempdir().unwrap();
    for (name, content) in files {
        fs::write(dir.path().join(name), content).unwrap();
    }
    dir
}

fn run(dir: &Path, args: &[&str]) -> Output {
    common::mds_bin()
        .current_dir(dir)
        .arg("build")
        .args(args)
        .output()
        .unwrap()
}

fn assert_code(out: &Output, code: i32) {
    assert_eq!(
        out.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn assert_invalid_budget_rejected(args: [&str; 2]) {
    const TIMEOUT: Duration = Duration::from_secs(10);
    const POLL: Duration = Duration::from_millis(20);

    let dir = project(&[
        ("a.mds", SMALL),
        ("mds.json", r#"{"build":{"token_budget":0}}"#),
    ]);
    let mut child = common::ChildGuard(
        common::mds_bin()
            .current_dir(dir.path())
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stderr = common::tap_reader(child.0.stderr.take().unwrap());
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break Some(status);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break None;
        }
        std::thread::sleep(POLL.min(remaining));
    };
    let stderr = stderr.finish_text(&mut child);
    let status = status.unwrap_or_else(|| panic!("{args:?} did not exit in {TIMEOUT:?}: {stderr}"));
    assert_eq!(status.code(), Some(2), "{args:?}: {stderr}");
    assert!(
        stderr.contains("build.token_budget must be an integer"),
        "{args:?}: {stderr}"
    );
}

#[test]
fn build_rejects_an_invalid_token_budget() {
    assert_invalid_budget_rejected(["build", "a.mds"]);
}

#[test]
fn watch_rejects_an_invalid_token_budget() {
    assert_invalid_budget_rejected(["watch", "a.mds"]);
}

#[test]
fn lint_rejects_an_invalid_token_budget() {
    assert_invalid_budget_rejected(["lint", "a.mds"]);
}

#[test]
fn directory_fmt_rejects_an_invalid_token_budget() {
    assert_invalid_budget_rejected(["fmt", "."]);
}

fn report_line(label: &str, bytes: &[u8]) -> String {
    format!(
        "Tokens: {label} ~{} (approximate: UTF-8 bytes / 4)",
        bytes.len().div_ceil(4)
    )
}

#[test]
fn quiet_stdout_prints_only_the_output_and_reports_utf8_bytes_on_stderr() {
    let text = "ééé\n";
    let dir = project(&[("a.mds", text)]);
    let out = run(dir.path(), &["a.mds", "-o", "-", "--quiet", "--tokens"]);
    assert_code(&out, 0);
    assert_eq!(out.stdout, text.as_bytes());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!("{}\n", report_line("stdout", &out.stdout))
    );
}

#[test]
fn directory_reports_once_per_main_output_and_counts_serialized_messages() {
    let dir = project(&[("a.mds", SMALL), ("chat.mds", "@message user:\nHi\n@end\n")]);
    let out = run(
        dir.path(),
        &[".", "--out-dir", "dist", "--tokens", "--quiet"],
    );
    assert_code(&out, 0);
    assert!(out.stdout.is_empty());
    let markdown = Path::new("dist").join("a.md");
    let messages = Path::new("dist").join("chat.json");
    let json = fs::read(dir.path().join(&messages)).unwrap();
    let parsed: Value = serde_json::from_slice(&json).unwrap();
    assert_eq!(parsed[0]["role"], "user");
    assert!(json.len().div_ceil(4) > 2);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let mut lines: Vec<_> = stderr.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            report_line(&markdown.to_string_lossy(), SMALL.as_bytes()),
            report_line(&messages.to_string_lossy(), &json),
        ]
    );
}

#[test]
fn budget_breach_keeps_old_output_and_does_not_write_a_sidecar_or_manifest() {
    let dir = project(&[("a.mds", LARGE), ("a.md", "old\n"), ("mds.json", BUDGET)]);
    let path = dir.path();
    let args = ["a.mds", "--source-map", "--manifest", "lock.json"];
    let out = run(path, &args);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains(LARGE.trim_end()));
    assert!(out.stdout.is_empty());
    assert_code(&out, 5);
    assert!(stderr.contains(BREACH));
    let shown = Path::new(".").join("a.md");
    assert!(stderr.contains(&format!(
        "{}: token estimate of 3 exceeds the budget of 2",
        shown.display()
    )));
    assert_eq!(fs::read(path.join("a.md")).unwrap(), b"old\n");
    assert!(!path.join("a.md.map").exists());
    assert!(!path.join("lock.json").exists());

    fs::write(path.join("a.mds"), SMALL).unwrap();
    let out = run(path, &args);
    assert_code(&out, 0);
    assert_eq!(fs::read(path.join("a.md")).unwrap(), SMALL.as_bytes());
    assert!(fs::metadata(path.join("a.md.map")).unwrap().len() > 8);
    assert!(path.join("lock.json").is_file());
}

#[test]
fn a_breach_preserves_the_configured_manifest_and_recorded_files() {
    let dir = project(&[
        ("a.mds", SMALL),
        (
            "mds.json",
            r#"{"build":{"token_budget":2,"output_dir":"dist","manifest":{"path":"lock.json"}}}"#,
        ),
    ]);
    let path = dir.path();
    let args = ["a.mds", "--source-map"];
    assert_code(&run(path, &args), 0);
    let artifacts = ["lock.json", "dist/a.md", "dist/a.md.map"];
    let before = artifacts.map(|name| fs::read(path.join(name)).unwrap());
    fs::write(path.join("a.mds"), LARGE).unwrap();
    assert_code(&run(path, &args), 5);
    assert_eq!(
        artifacts.map(|name| fs::read(path.join(name)).unwrap()),
        before
    );
}

#[test]
fn a_messages_budget_applies_to_explicit_file_directory_and_stdout_targets() {
    let dir = project(&[
        ("a.mds", "@message user:\nHi\n@end\n"),
        ("mds.json", BUDGET),
    ]);
    for flags in [["-o", "custom.json"], ["--out-dir", "dist"], ["-o", "-"]] {
        let out = run(dir.path(), &["a.mds", flags[0], flags[1]]);
        assert_code(&out, 5);
        assert!(String::from_utf8_lossy(&out.stderr).contains(BREACH));
        assert!(out.stdout.is_empty());
    }
    assert!(!dir.path().join("custom.json").try_exists().unwrap());
    assert!(!dir.path().join("dist").try_exists().unwrap());
}

#[test]
fn stdin_reports_tokens_without_a_project_budget() {
    let dir = project(&[("mds.json", BUDGET)]);
    let out = net_listener::run_with_stdin(
        common::mds_bin()
            .current_dir(dir.path())
            .args(["build", "-", "--tokens", "--quiet"]),
        LARGE,
    );
    assert_code(&out, 0);
    assert_eq!(out.stdout, LARGE.as_bytes());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!("{}\n", report_line("stdout", &out.stdout))
    );
}

#[test]
fn a_budget_breach_discards_only_the_failed_outputs_cache_entries() {
    use net_listener::{cache_command, cached_module, http_item, Server};

    for input in ["a.mds", "."] {
        let server = Server::ok();
        let source = cached_module(&server);
        let other = source.replace("/u'", "/other'");
        let dir = project(&[
            ("a.mds", &format!("{source}{LARGE}")),
            ("b.mds", &other),
            ("mds.json", BUDGET),
        ]);
        let home = tempdir().unwrap();
        let origin = http_item(&server);
        let cached = |entry, offline| {
            let mut command = cache_command(
                dir.path(),
                home.path(),
                &["build", entry, "--cache", "--allow-net", &origin],
            );
            if offline {
                command.arg("--offline");
            }
            command.output().unwrap()
        };
        let breach = cached(input, false);
        assert_code(&breach, 5);
        assert!(String::from_utf8_lossy(&breach.stderr).contains(BREACH));
        fs::write(dir.path().join("a.mds"), &source).unwrap();
        let miss = cached("a.mds", true);
        assert_code(&miss, 2);
        assert!(String::from_utf8_lossy(&miss.stderr).contains("no fresh cache entry"));
        if input == "." {
            assert_code(&cached("b.mds", true), 0);
        }
        assert_code(&cached("a.mds", false), 0);
        assert_code(&cached("a.mds", true), 0);
    }
}

#[test]
fn inline_map_counts_as_part_of_the_main_output() {
    let dir = project(&[("a.mds", SMALL), ("mds.json", BUDGET)]);
    let out = run(
        dir.path(),
        &["a.mds", "--source-map", "--inline", "--tokens"],
    );
    assert_code(&out, 5);
    assert!(String::from_utf8_lossy(&out.stderr).contains(BREACH));
    assert!(!dir.path().join("a.md").exists());

    fs::write(dir.path().join("mds.json"), "{}").unwrap();
    let out = run(
        dir.path(),
        &["a.mds", "--source-map", "--inline", "--tokens", "--quiet"],
    );
    assert_code(&out, 0);
    let markdown = fs::read(dir.path().join("a.md")).unwrap();
    assert!(markdown.len().div_ceil(4) > 2);
    let shown = Path::new(".").join("a.md");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!("{}\n", report_line(&shown.to_string_lossy(), &markdown))
    );
}

#[test]
fn directory_budget_breach_leaves_other_outputs_but_no_manifest() {
    let dir = project(&[
        ("a.mds", LARGE),
        // Eight bytes give an estimate of 2. An estimate equal to the budget passes.
        ("b.mds", "1234567\n"),
        ("mds.json", BUDGET),
    ]);
    let out = run(dir.path(), &[".", "--manifest", "lock.json"]);
    assert_code(&out, 5);
    assert!(String::from_utf8_lossy(&out.stderr).contains(BREACH));
    assert!(!dir.path().join("a.md").exists());
    assert_eq!(fs::read(dir.path().join("b.md")).unwrap(), b"1234567\n");
    assert!(!dir.path().join("lock.json").exists());
}

#[test]
fn directory_template_error_outranks_a_budget_breach() {
    let dir = project(&[
        ("a.mds", LARGE),
        ("b.mds", "{{undefined_fixture}}\n"),
        ("mds.json", BUDGET),
    ]);
    let out = run(dir.path(), &["."]);
    assert_code(&out, 1);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("undefined_fixture"));
    assert!(stderr.contains(BREACH));
}

#[test]
fn locked_budget_breach_exits_five_unless_the_lock_differs() {
    for input in ["a.mds", "."] {
        let dir = project(&[("a.mds", LARGE), ("mds.json", "{}")]);
        let path = dir.path();
        assert_code(&run(path, &[input, "--manifest", "lock.json"]), 0);

        // Change the budget but match its config hash in the fixture. Do not change
        // the compiled bytes, the on-disk output, or their recorded hashes.
        fs::write(path.join("mds.json"), BUDGET).unwrap();
        let report_path = path.join("lock.json");
        let mut report: Value = serde_json::from_slice(&fs::read(&report_path).unwrap()).unwrap();
        let hash = ring::digest::digest(&ring::digest::SHA256, BUDGET.as_bytes());
        report["config"]["sha256"] = format!("sha256-{}", STANDARD.encode(hash)).into();
        let lock_bytes = serde_json::to_vec(&report).unwrap();
        fs::write(&report_path, &lock_bytes).unwrap();

        let args = [input, "--manifest", "lock.json", "--locked"];
        for (disk, code) in [(LARGE, 5), ("edited\n", 4)] {
            fs::write(path.join("a.md"), disk).unwrap();
            let out = run(path, &args);
            assert_code(&out, code);
            assert!(out.stdout.is_empty());
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(stderr.contains(BREACH));
            assert_eq!(stderr.contains("run the build without --locked"), code == 4);
            assert_eq!(fs::read(path.join("a.md")).unwrap(), disk.as_bytes());
            assert_eq!(fs::read(&report_path).unwrap(), lock_bytes);
        }
    }
}
