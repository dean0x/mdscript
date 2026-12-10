//! Read-only build lock checks.

mod common;
#[allow(dead_code)] // Each integration target uses a subset of this shared harness.
mod net_listener;

use std::fs::{self, File, FileTimes};
use std::path::Path;
use std::process::Output;
use std::time::{Duration, SystemTime};

use base64::{engine::general_purpose::STANDARD, Engine};
use net_listener::{answer, cache_command, cached_module, command, http_item, project, Server};
use serde_json::{json, Value};

const REPORT: &str = "lock.json";

fn run(dir: &Path, input: &str, flags: &[&str]) -> Output {
    command(dir, &["build", input, "--manifest", REPORT])
        .args(flags)
        .output()
        .unwrap()
}

fn build(dir: &Path, input: &str, flags: &[&str]) {
    let out = run(dir, input, flags);
    assert_eq!(out.status.code(), Some(0), "build fixture must succeed");
}

fn assert_code(out: &Output, code: i32) {
    assert_eq!(
        out.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stdout.is_empty(), "lock check must not write stdout");
}

fn read_manifest(dir: &Path) -> Value {
    serde_json::from_slice(&fs::read(dir.join(REPORT)).unwrap()).unwrap()
}

fn save_manifest(dir: &Path, doc: &Value) {
    fs::write(dir.join(REPORT), serde_json::to_vec(doc).unwrap()).unwrap();
}

fn set_old_time(path: &Path) {
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(time))
        .unwrap();
}

fn snapshot(path: &Path) -> (Vec<u8>, SystemTime) {
    (
        fs::read(path).unwrap(),
        fs::metadata(path).unwrap().modified().unwrap(),
    )
}

fn user_cache(home: &Path) -> std::path::PathBuf {
    #[cfg(target_os = "macos")]
    let home = home.join("Library/Caches");
    home.join("mds")
}

#[test]
fn locked_cache_miss_does_not_create_cache_folders() {
    let server = Server::plain(|_| Some(answer("200 OK", "", r#"{"n":7}"#)));
    let dir = project(&[("main.mds", &cached_module(&server))]);
    let home = tempfile::tempdir().unwrap();
    let run = |flags: &[&str]| {
        cache_command(
            dir.path(),
            home.path(),
            &["build", "main.mds", "--manifest", REPORT],
        )
        .args(["--allow-net", &http_item(&server)])
        .args(flags)
        .output()
        .unwrap()
    };
    let user = user_cache(home.path());
    let project_cache = dir.path().join("cache");
    assert_code(&run(&[]), 0);
    for cache_dir in [&[][..], &["--cache-dir", "cache"][..]] {
        let out = run(&[&["--locked", "--cache", "--offline"][..], cache_dir].concat());
        assert_code(&out, 2);
        assert!(String::from_utf8_lossy(&out.stderr)
            .contains("--offline: a request has no fresh cache entry"));
        assert!(!user.exists(), "lock check created a per-user cache folder");
        assert!(
            !project_cache.exists(),
            "lock check created a project cache folder"
        );
    }

    assert_code(&run(&["--cache"]), 0);
    assert!(user.join("key").is_file());
    assert_code(&run(&["--locked", "--cache", "--offline"]), 0);
    let out = run(&["--locked", "--cache", "--offline", "--cache-dir", "cache"]);
    assert_code(&out, 2);
    assert!(String::from_utf8_lossy(&out.stderr)
        .contains("--offline: a request has no fresh cache entry"));
    assert!(
        !project_cache.exists(),
        "a per-user key must not cause a project cache write"
    );
    assert_eq!(server.stop().connections, 2);
}

#[test]
fn locked_cache_miss_does_not_replace_a_missing_or_invalid_key() {
    let server = Server::plain(|_| Some(answer("200 OK", "", r#"{"n":7}"#)));
    let dir = project(&[("main.mds", &cached_module(&server))]);
    let home = tempfile::tempdir().unwrap();
    let run = |flags: &[&str]| {
        cache_command(
            dir.path(),
            home.path(),
            &["build", ".", "--manifest", REPORT],
        )
        .args(["--allow-net", &http_item(&server), "--cache"])
        .args(flags)
        .output()
        .unwrap()
    };
    assert_code(&run(&[]), 0);
    let flags = ["--locked", "--offline"];
    assert_code(&run(&flags), 0);

    let key = user_cache(home.path()).join("key");
    fs::write(&key, b"not a key").unwrap();
    let out = run(&flags);
    assert_code(&out, 2);
    assert!(String::from_utf8_lossy(&out.stderr).contains("the cache key must be a 32-byte file"));
    assert_eq!(fs::read(&key).unwrap(), b"not a key");
    fs::remove_file(&key).unwrap();
    let out = run(&flags);
    assert_code(&out, 2);
    assert!(String::from_utf8_lossy(&out.stderr)
        .contains("--offline: a request has no fresh cache entry"));
    assert!(!key.exists(), "lock check created a cache key");
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn cached_lock_keeps_all_bytes_and_times() {
    let server = Server::plain(|_| Some(answer("200 OK", "", r#"{"n":7}"#)));
    let dir = project(&[("main.mds", &cached_module(&server))]);
    let home = tempfile::tempdir().unwrap();
    let run = |flags: &[&str]| {
        cache_command(
            dir.path(),
            home.path(),
            &["build", "main.mds", "--manifest", REPORT],
        )
        .args([
            "--allow-net",
            &http_item(&server),
            "--cache",
            "--cache-dir",
            "cache",
            "--source-map",
        ])
        .args(flags)
        .output()
        .unwrap()
    };
    assert_code(&run(&[]), 0);
    let mut paths = ["main.md", "main.md.map", REPORT]
        .map(|p| dir.path().join(p))
        .to_vec();
    paths.push(user_cache(home.path()).join("key"));
    let cache_files: Vec<_> = fs::read_dir(dir.path().join("cache"))
        .unwrap()
        .take(16)
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(cache_files
        .iter()
        .any(|path| path.file_name().unwrap().len() == 64));
    paths.extend(cache_files);
    for path in &paths {
        set_old_time(path);
    }
    let before: Vec<_> = paths.iter().map(|path| snapshot(path)).collect();
    assert_code(&run(&["--locked", "--offline"]), 0);
    assert_eq!(server.stop().connections, 1);
    assert_eq!(
        fs::read_dir(dir.path().join("cache")).unwrap().count(),
        paths.len() - 4
    );
    for (path, expected) in paths.iter().zip(before) {
        assert!(snapshot(path) == expected, "lock check changed a file");
    }
}

#[test]
fn directory_lock_lists_each_kind_of_drift_and_keeps_stale_files() {
    let dir = project(&[
        ("changed.mds", "Original\n"),
        ("disk.mds", "Original\n"),
        ("missing.mds", "Original\n"),
        ("removed.mds", "Original\n"),
    ]);
    let path = dir.path();
    build(path, ".", &["--out-dir", "out"]);
    fs::write(path.join("changed.mds"), "Changed\n").unwrap();
    fs::write(path.join("out/disk.md"), "Changed\n").unwrap();
    fs::remove_file(path.join("out/missing.md")).unwrap();
    fs::remove_file(path.join("removed.mds")).unwrap();
    fs::write(path.join("new.mds"), "Added\n").unwrap();
    let out = run(path, ".", &["--out-dir", "out", "--locked"]);
    assert_code(&out, 4);
    let stderr = String::from_utf8(out.stderr).unwrap();
    for (kind, key) in [
        ("input", "changed.mds"),
        ("output", "changed.md"),
        ("output out/disk.md:", "on disk sha256-"),
        ("output missing out/missing.md:", "on disk absent"),
        ("removed output out/removed.md:", "current absent"),
        ("added output out/new.md:", "current present"),
    ] {
        assert_eq!(
            stderr
                .lines()
                .filter(|line| line.starts_with(kind) && line.contains(key))
                .count(),
            1,
            "{kind} {key}: {stderr}"
        );
    }
    let help: Vec<_> = stderr
        .lines()
        .filter(|line| line.starts_with("help:"))
        .collect();
    assert_eq!(
        help,
        ["help: run the build without --locked to refresh the outputs and manifest"]
    );
    assert_eq!(fs::read(path.join("out/disk.md")).unwrap(), b"Changed\n");
    assert!(path.join("out/removed.md").is_file());
    assert!(!path.join("out/missing.md").exists());
    assert!(!path.join("out/new.md").exists());
}

#[test]
fn variable_drift_names_the_variable_without_either_value() {
    const RECORDED: &str = "recorded-fixture-value";
    const CURRENT: &str = "current-fixture-value";
    let dir = project(&[
        ("main.mds", "Hello\n"),
        (
            "mds.json",
            r#"{"build":{"manifest":{"path":"lock.json","record_values":["choice"]}}}"#,
        ),
    ]);
    let path = dir.path();
    build(
        path,
        "main.mds",
        &["--set-string", &format!("choice={RECORDED}")],
    );
    let out = command(
        path,
        &[
            "build",
            "main.mds",
            "--locked",
            "--set-string",
            &format!("choice={CURRENT}"),
        ],
    )
    .output()
    .unwrap();
    for captured in [&out.stdout, &out.stderr] {
        let text = String::from_utf8_lossy(captured);
        assert!(!text.contains(RECORDED), "recorded value must stay hidden");
        assert!(!text.contains(CURRENT), "current value must stay hidden");
    }
    assert_code(&out, 4);
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        text.lines()
            .any(|line| line.starts_with("variable") && line.contains("choice")),
        "expected a variable mismatch with its name"
    );
}

#[test]
fn recorded_decimal_values_round_trip_without_drift() {
    let dir = project(&[
        ("main.mds", "Hello\n"),
        (
            "mds.json",
            r#"{"build":{"manifest":{"path":"lock.json","record_values":["x","y","max","min"]}}}"#,
        ),
    ]);
    let values = [
        "--set",
        "x=9.999999999999999e30",
        "--set",
        "y=7.347346746324325e-22",
        "--set",
        "max=1.7976931348623157e308",
        "--set",
        "min=5e-324",
    ];
    build(dir.path(), "main.mds", &values);
    assert_code(
        &run(
            dir.path(),
            "main.mds",
            &[values.as_slice(), &["--locked"]].concat(),
        ),
        0,
    );
}

#[test]
fn recorded_decimal_parse_uses_shared_defaults() {
    // The default parser rounds 90071992547409930 before it divides by ten.
    // A single rounding of the exact midpoint gives 9007199254740992 instead.
    let decoded: Value = serde_json::from_str("9007199254740993.0").unwrap();
    assert_eq!(
        decoded.as_f64().unwrap().to_bits(),
        9_007_199_254_740_994.0_f64.to_bits()
    );
}

#[test]
fn version_only_drift_warns_and_succeeds() {
    let dir = project(&[("main.mds", "Hello\n")]);
    let path = dir.path();
    build(path, "main.mds", &[]);
    let mut doc = read_manifest(path);
    doc["mds_version"] = json!("0.0.0-test");
    save_manifest(path, &doc);
    let out = run(path, "main.mds", &["--locked"]);
    assert_code(&out, 0);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr
            .lines()
            .any(|line| line == "warning: recorded mds version differs from the current version"),
        "{stderr}"
    );
    assert!(!stderr.contains("help:"), "{stderr}");
}

#[test]
fn matching_disk_and_manifest_edits_do_not_match_the_rebuild() {
    let dir = project(&[("main.mds", "Hello\n")]);
    let path = dir.path();
    build(path, "main.mds", &[]);
    let bytes = b"Edited\n";
    fs::write(path.join("main.md"), bytes).unwrap();
    let mut doc = read_manifest(path);
    let record = &mut doc["variants"]["default"]["outputs"]["main.md"];
    record["bytes"] = json!(bytes.len());
    record["sha256"] = json!(format!(
        "sha256-{}",
        STANDARD.encode(ring::digest::digest(&ring::digest::SHA256, bytes))
    ));
    save_manifest(path, &doc);
    let out = run(path, "main.mds", &["--locked"]);
    assert_code(&out, 4);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr
            .lines()
            .any(|line| line.starts_with("output") && line.contains("rebuilt")),
        "{stderr}"
    );
}

#[test]
fn reads_the_exact_output_cap_but_refuses_one_extra_byte() {
    const CAP: u64 = 52_428_800;
    let dir = project(&[("main.mds", "Hello\n")]);
    let path = dir.path();
    build(path, "main.mds", &[]);
    let file = File::options()
        .write(true)
        .open(path.join("main.md"))
        .unwrap();
    file.set_len(CAP).unwrap();
    assert_code(&run(path, "main.mds", &["--locked"]), 4);
    file.set_len(CAP + 1).unwrap();
    drop(file);
    let out = run(path, "main.mds", &["--locked"]);
    assert_code(&out, 2);
    assert!(String::from_utf8_lossy(&out.stderr).contains("exceeds the output byte limit"));
}

#[test]
fn missing_manifest_is_refused_before_compile_in_both_routes() {
    let dir = project(&[("main.mds", "{{undefined_fixture}}\n")]);
    let path = dir.path();
    for input in ["main.mds", "."] {
        for (flags, message) in [
            (&["--manifest", REPORT][..], "manifest not found: lock.json"),
            (&[][..], "--locked requires a manifest path"),
        ] {
            let out = command(path, &["build", input, "--locked"])
                .args(flags)
                .output()
                .unwrap();
            assert_code(&out, 2);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(stderr.contains(message), "{stderr}");
            assert!(!stderr.contains("undefined_fixture"), "{stderr}");
        }
    }
    assert!(!path.join("main.md").exists());
}

#[test]
fn locked_reads_the_configured_manifest_unless_the_flag_sets_the_path() {
    let dir = project(&[
        ("main.mds", "Hello\n"),
        (
            "mds.json",
            r#"{"build":{"manifest":{"path":"configured.json"}}}"#,
        ),
    ]);
    let path = dir.path();
    let configured = |flags: &[&str]| {
        command(path, &["build", "main.mds"])
            .args(flags)
            .output()
            .unwrap()
    };
    assert_code(&configured(&[]), 0);
    assert_code(&configured(&["--locked"]), 0);
    let out = run(path, "main.mds", &["--locked"]);
    assert_code(&out, 2);
    assert!(String::from_utf8_lossy(&out.stderr).contains("manifest not found: lock.json"));
    build(path, "main.mds", &[]);
    assert_code(&run(path, "main.mds", &["--locked"]), 0);
}

#[test]
fn lock_refuses_effect_methods_and_cache_without_offline() {
    let dir = project(&[("main.mds", "Hello\n")]);
    for (flags, text) in [
        (&["--allow-methods", "POST"][..], "--allow-methods"),
        (&["--cache"][..], "--offline"),
    ] {
        let out = run(
            dir.path(),
            "main.mds",
            &[
                ["--locked", "--allow-net", "example.test"].as_slice(),
                flags,
            ]
            .concat(),
        );
        assert_code(&out, 2);
        assert!(String::from_utf8_lossy(&out.stderr).contains(text));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("manifest not found"));
    }
}

#[test]
fn a_directory_output_read_failure_outranks_a_lock_difference() {
    let dir = project(&[("bad.mds", "Hello\n"), ("changed.mds", "Hello\n")]);
    let path = dir.path();
    build(path, ".", &[]);
    fs::remove_file(path.join("bad.md")).unwrap();
    fs::create_dir(path.join("bad.md")).unwrap();
    fs::write(path.join("changed.md"), "Changed\n").unwrap();
    let out = run(path, ".", &["--locked"]);
    assert_code(&out, 2);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("cannot read output"), "{stderr}");
    assert!(
        stderr
            .lines()
            .any(|line| line.starts_with("output") && line.contains("changed.md")),
        "{stderr}"
    );
}

#[test]
fn a_compile_failure_does_not_hide_an_unrelated_removed_output() {
    let dir = project(&[("bad.mds", "Hello\n"), ("removed.mds", "Hello\n")]);
    let path = dir.path();
    build(path, ".", &[]);
    fs::write(path.join("bad.mds"), "{{undefined_fixture}}\n").unwrap();
    fs::remove_file(path.join("removed.mds")).unwrap();
    let out = run(path, ".", &["--locked"]);
    assert_code(&out, 1);
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text
        .lines()
        .any(|s| s.starts_with("removed output removed.md:")));
    assert!(!text
        .lines()
        .any(|s| s.starts_with("removed output bad.md:")));
}

#[test]
fn added_output_is_checked_against_its_rebuilt_bytes() {
    let dir = project(&[("main.mds", "Hello\n")]);
    let path = dir.path();
    build(path, ".", &[]);
    fs::write(path.join("added.mds"), "New\n").unwrap();
    fs::write(path.join("added.md"), "Different\n").unwrap();
    let out = run(path, ".", &["--locked"]);
    assert_code(&out, 4);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr
        .lines()
        .any(|line| line.starts_with("added output") && line.contains("added.md")));
    assert!(
        stderr.lines().any(|line| line.starts_with("output")
            && line.contains("added.md")
            && line.contains("on disk")),
        "{stderr}"
    );
}

#[test]
fn a_removed_output_key_is_not_opened() {
    let dir = project(&[("main.mds", "Hello\n")]);
    let path = dir.path();
    build(path, ".", &[]);
    fs::remove_file(path.join("main.mds")).unwrap();
    fs::remove_file(path.join("main.md")).unwrap();
    fs::create_dir(path.join("main.md")).unwrap();
    let out = run(path, ".", &["--locked"]);
    assert_code(&out, 4);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr
            .lines()
            .any(|line| line.starts_with("removed output") && line.contains("main.md")),
        "{stderr}"
    );
}

#[test]
fn locked_directory_does_not_remove_a_stale_output() {
    let dir = project(&[("main.mds", "Hello\n")]);
    let path = dir.path();
    build(path, ".", &["--out-dir", "out"]);
    let stale = path.join("out/main.json");
    fs::write(
        &stale,
        "[\n  {\n    \"role\": \"user\",\n    \"content\": \"Hi\"\n  }\n]\n",
    )
    .unwrap();
    set_old_time(&stale);
    let before = snapshot(&stale);
    let out = run(path, ".", &["--out-dir", "out", "--locked"]);
    assert_code(&out, 0);
    assert_eq!(snapshot(&stale), before);
    build(path, ".", &["--out-dir", "out"]);
    assert!(!stale.exists(), "an ordinary build must remove the fixture");
}

#[test]
fn locked_stdout_compares_the_rebuild_without_writing_stdout() {
    let dir = project(&[("main.mds", "Hello\n")]);
    let path = dir.path();
    build(path, "main.mds", &["-o", "-"]);
    assert_code(&run(path, "main.mds", &["-o", "-", "--locked"]), 0);
    fs::write(path.join("main.mds"), "Changed\n").unwrap();
    assert_code(&run(path, "main.mds", &["-o", "-", "--locked"]), 4);
}

#[test]
fn live_remote_drift_is_reported_even_when_rendered_text_does_not_change() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let calls = AtomicUsize::new(0);
    let server = Server::plain(move |_| {
        let body = if calls.fetch_add(1, Ordering::Relaxed) == 0 {
            r#"{"n":7}"#
        } else {
            r#"{"n":7,"unused":1}"#
        };
        Some(answer("200 OK", "", body))
    });
    let dir = project(&[("main.mds", &cached_module(&server))]);
    let origin = http_item(&server);
    build(dir.path(), "main.mds", &["--allow-net", &origin]);
    let out = run(
        dir.path(),
        "main.mds",
        &["--allow-net", &origin, "--locked"],
    );
    assert_code(&out, 4);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr
            .lines()
            .filter(|line| line.starts_with("remote"))
            .count(),
        1,
        "{stderr}"
    );
    assert!(
        !stderr.lines().any(|line| line.starts_with("output")),
        "{stderr}"
    );
}
