//! Build token reports and pre-write budgets.

mod common;

use std::fs;
use std::path::Path;
use std::process::Output;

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
