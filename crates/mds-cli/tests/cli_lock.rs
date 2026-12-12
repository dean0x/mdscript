//! Read-only build lock checks.

mod common;
#[allow(dead_code)] // Each integration target uses a subset of this shared harness.
mod net_listener;

use std::fs::{self, File, FileTimes};
use std::path::Path;
use std::process::Output;
use std::time::{Duration, SystemTime};

use base64::{engine::general_purpose::STANDARD, Engine};
use net_listener::{
    answer, cache_command, cached_module, command, http_item, http_url, project, Server,
};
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

fn assert_not_echoed(out: &Output, recorded: &str) {
    for captured in [&out.stdout, &out.stderr] {
        assert!(
            !String::from_utf8_lossy(captured).contains(recorded),
            "recorded text must stay hidden"
        );
    }
}

fn assert_one_difference(out: &Output, expected: &str) {
    assert_code(out, 4);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr.lines().collect::<Vec<_>>(),
        [
            expected,
            "help: run the build without --locked to refresh the outputs and manifest"
        ],
        "expected only the {expected} difference and help"
    );
}

fn sri(bytes: &[u8]) -> String {
    format!(
        "sha256-{}",
        STANDARD.encode(ring::digest::digest(&ring::digest::SHA256, bytes))
    )
}

fn read_manifest(dir: &Path) -> Value {
    serde_json::from_slice(&fs::read(dir.join(REPORT)).unwrap()).unwrap()
}

fn save_manifest(dir: &Path, doc: &Value) {
    fs::write(dir.join(REPORT), serde_json::to_vec(doc).unwrap()).unwrap();
}

#[test]
fn lock_accepts_page_records_and_reports_page_field_drift_without_values() {
    let old = "status-before-edit";
    let new = "status-after-edit";
    let dir = project(&[
        ("main.mds", "@import \"./rule.md\" as rule\n{{rule.id}}\n"),
        ("rule.md", &format!("---\ntype: Rule\nstatus: {old}\n---\n")),
    ]);
    build(dir.path(), "main.mds", &[]);
    assert_code(&run(dir.path(), "main.mds", &["--locked"]), 0);
    fs::write(
        dir.path().join("rule.md"),
        format!("---\ntype: Rule\nstatus: {new}\n---\n"),
    )
    .unwrap();

    let out = run(dir.path(), "main.mds", &["--locked"]);
    assert_not_echoed(&out, old);
    assert_not_echoed(&out, new);
    assert_code(&out, 4);
    assert!(String::from_utf8_lossy(&out.stderr)
        .lines()
        .any(|line| line == "pages main.md / rule.md / status: recorded and current differ"));
}

#[test]
fn lock_compares_absent_page_records_in_both_directions() {
    let dir = project(&[
        ("main.mds", "@import \"./rule.md\" as rule\n{{rule.id}}\n"),
        ("rule.md", "---\ntype: Rule\n---\n"),
    ]);
    build(dir.path(), "main.mds", &[]);
    let mut doc = read_manifest(dir.path());
    let output = &mut doc["variants"]["default"]["outputs"]["main.md"];
    output.as_object_mut().unwrap().remove("pages");
    save_manifest(dir.path(), &doc);
    assert_one_difference(
        &run(dir.path(), "main.mds", &["--locked"]),
        "pages main.md / rule.md / presence: recorded and current differ",
    );

    fs::write(dir.path().join("main.mds"), "Rule\n").unwrap();
    build(dir.path(), "main.mds", &[]);
    let mut doc = read_manifest(dir.path());
    let output = &mut doc["variants"]["default"]["outputs"]["main.md"];
    output["pages"] = json!({"main.mds": {"id": "entry", "status": "stable", "type": "Rule"}});
    save_manifest(dir.path(), &doc);
    assert_one_difference(
        &run(dir.path(), "main.mds", &["--locked"]),
        "pages main.md / main.mds / presence: recorded and current differ",
    );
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
    let report = path.join(REPORT);
    set_old_time(&report);
    let before = snapshot(&report);
    let out = run(path, ".", &["--out-dir", "out", "--locked"]);
    assert_code(&out, 4);
    assert!(
        snapshot(&report) == before,
        "lock check changed the manifest"
    );
    let stderr = String::from_utf8(out.stderr).unwrap();
    let original = sri(b"Original\n");
    let changed = sri(b"Changed\n");
    for expected in [
        &format!("input out/changed.md / changed.mds: recorded {original}, current {changed}"),
        &format!("output out/changed.md: recorded {original} (9 bytes), rebuilt {changed} (8 bytes), on disk {original}"),
        &format!("output out/disk.md: recorded {original} (9 bytes), rebuilt {original} (9 bytes), on disk {changed}"),
        &format!("output missing out/missing.md: recorded {original}, on disk absent"),
        "removed output out/removed.md: recorded present, current absent",
        "added output out/new.md: recorded absent, current present",
    ] {
        assert_eq!(
            stderr.lines().filter(|line| *line == expected).count(),
            1,
            "expected {expected}: {stderr}"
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

const PAGE_SOURCE: &str = "@import \"./rule.md\" as p\n{{p.type}}\n";
const PAGE_TEXT: &str = "---\ntype: Rule\n---\nRule text\n";
const DIRECTORY_OUTPUT: &[&str] = &["--out-dir", "out"];
const LOCKED_DIRECTORY: &[&str] = &["--out-dir", "out", "--locked"];

#[test]
fn locked_directory_with_pages_does_not_recreate_a_missing_output_or_directory() {
    for remove_directory in [false, true] {
        let dir = project(&[("main.mds", PAGE_SOURCE), ("rule.md", PAGE_TEXT)]);
        let root = dir.path();
        build(root, ".", DIRECTORY_OUTPUT);
        assert_code(&run(root, ".", LOCKED_DIRECTORY), 0);
        let output_dir = root.join("out");
        let output = output_dir.join("main.md");
        let expected = format!(
            "output missing out/main.md: recorded {}, on disk absent",
            sri(b"Rule\n")
        );
        let report = root.join(REPORT);
        set_old_time(&report);
        let previous = snapshot(&report);

        fs::remove_file(&output).unwrap();
        if remove_directory {
            fs::remove_dir(&output_dir).unwrap();
        }
        assert_one_difference(&run(root, ".", LOCKED_DIRECTORY), &expected);
        assert_eq!(snapshot(&report), previous);
        assert!(!output.exists());
        if remove_directory {
            assert!(!output_dir.exists());
        } else {
            assert_eq!(fs::read_dir(output_dir).unwrap().count(), 0);
        }
    }
}

#[cfg(unix)]
#[test]
fn locked_directory_with_pages_leaves_read_only_outputs_and_stale_files_unchanged() {
    use std::os::unix::fs::PermissionsExt;

    let dir = project(&[("main.mds", PAGE_SOURCE), ("rule.md", PAGE_TEXT)]);
    let root = dir.path();
    build(root, ".", &["--out-dir", "out", "--source-map"]);
    let out_dir = root.join("out");
    let stale = out_dir.join("main.json");
    let paths = [
        out_dir.join("main.md"),
        out_dir.join("main.md.map"),
        stale.clone(),
        root.join(REPORT),
    ];
    fs::write(
        stale,
        "[\n  {\n    \"role\": \"user\",\n    \"content\": \"Old\"\n  }\n]\n",
    )
    .unwrap();
    let previous = paths.each_ref().map(|path| {
        set_old_time(path);
        snapshot(path)
    });
    let writable = fs::metadata(&out_dir).unwrap().permissions();
    fs::set_permissions(&out_dir, fs::Permissions::from_mode(0o555)).unwrap();
    let before = fs::metadata(&out_dir).unwrap().modified().unwrap();
    let out = run(root, ".", &["--out-dir", "out", "--source-map", "--locked"]);
    let after = fs::metadata(&out_dir).unwrap().modified().unwrap();
    fs::set_permissions(&out_dir, writable).unwrap();

    assert_code(&out, 0);
    assert_eq!(before, after);
    assert_eq!(paths.each_ref().map(|path| snapshot(path)), previous);
    assert_eq!(fs::read_dir(out_dir).unwrap().count(), 3);
}

#[cfg(unix)]
#[test]
fn locked_directory_with_pages_bypasses_checks_for_an_unused_write_target() {
    let dir = project(&[("main.mds", PAGE_SOURCE), ("rule.md", PAGE_TEXT)]);
    let root = dir.path();
    build(root, ".", DIRECTORY_OUTPUT);
    // A normal Markdown publish considers this sibling for stale removal.
    let stale = root.join("out/main.json");
    fs::hard_link(root.join("rule.md"), &stale).unwrap();
    let report = root.join(REPORT);
    set_old_time(&report);
    let previous = snapshot(&report);

    assert_code(&run(root, ".", LOCKED_DIRECTORY), 0);
    let out = run(root, ".", DIRECTORY_OUTPUT);
    assert_code(&out, 2);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("refusing to replace a file this run reads"),
        "{stderr}"
    );
    assert_eq!(snapshot(&report), previous);
    assert_eq!(fs::read(stale).unwrap(), PAGE_TEXT.as_bytes());
}

#[test]
fn lock_lists_one_difference_for_each_local_record_change() {
    const CONFIG: &str = r#"{"build":{"manifest":{"path":"lock.json","record_values":["x"]}}}"#;
    const VARS: &str = r#"{"x":1}"#;
    const SOURCE: &str = "Hello\n";
    const VARIANT: &str = "/variants/default";
    const OUTPUT: &str = "/variants/default/outputs/main.md";
    let dir = project(&[
        ("main.mds", SOURCE),
        ("vars.json", VARS),
        ("mds.json", CONFIG),
    ]);
    let no_config = project(&[("main.mds", SOURCE), ("vars.json", VARS)]);
    let flags = ["--vars", "vars.json"];
    build(dir.path(), "main.mds", &flags);
    build(no_config.path(), "main.mds", &flags);
    let configured = (dir.path(), read_manifest(dir.path()));
    let plain = (no_config.path(), read_manifest(no_config.path()));
    let source_hash = sri(SOURCE.as_bytes());
    let old_config_hash = sri(format!("{CONFIG}\n").as_bytes());
    let config_hash = sri(CONFIG.as_bytes());
    let locked = ["--vars", "vars.json", "--locked"];

    // Edit one field at a time. Keep the current inputs and output bytes fixed.
    for ((path, baseline), parent, key, recorded, expected) in [
        (
            &configured,
            "/variants/default/variables",
            "x",
            None,
            "variable added x: recorded absent, current present".into(),
        ),
        (
            &configured,
            "/variants/default/variables",
            "extra",
            Some(json!("unrecorded")),
            "variable removed extra: recorded present, current absent".into(),
        ),
        (
            &configured,
            VARIANT,
            "vars_file",
            Some(json!(sri(br#"{"x": 1}"#))),
            "variable vars_file: recorded and current differ".into(),
        ),
        (
            &configured,
            "/config",
            "sha256",
            Some(json!(old_config_hash)),
            format!("input mds.json: recorded mds.json ({old_config_hash}), current mds.json ({config_hash})"),
        ),
        (
            &configured,
            "",
            "config",
            None,
            "added input mds.json: recorded absent, current present".into(),
        ),
        // Config discovery also selects run.base. Keep each fixture's base fixed.
        (
            &plain,
            "",
            "config",
            Some(configured.1["config"].clone()),
            "removed input mds.json: recorded present, current absent".into(),
        ),
        (
            &configured,
            "/variants/default/outputs/main.md/inputs",
            "main.mds",
            None,
            format!("added input main.md / main.mds: recorded absent, current {source_hash}"),
        ),
        (
            &configured,
            "/variants/default/outputs/main.md/inputs",
            "other.mds",
            Some(json!(source_hash)),
            format!("removed input main.md / other.mds: recorded {source_hash}, current absent"),
        ),
        (
            &configured,
            OUTPUT,
            "entry",
            Some(json!("other.mds")),
            "input entry main.md: recorded other.mds, current main.mds".into(),
        ),
        (
            &configured,
            OUTPUT,
            "inputs_outside_base",
            Some(json!(1)),
            "input count outside base main.md: recorded 1, current 0".into(),
        ),
    ] {
        let mut doc = baseline.clone();
        let fields = doc.pointer_mut(parent).unwrap().as_object_mut().unwrap();
        assert_ne!(fields.get(key), recorded.as_ref(), "fixture must change");
        if let Some(record) = recorded {
            fields.insert(key.into(), record);
        } else {
            fields.remove(key);
        }
        save_manifest(path, &doc);
        assert_one_difference(&run(path, "main.mds", &locked), &expected);
    }
}

#[test]
fn a_comment_only_edit_causes_input_drift_but_keeps_the_output_hash() {
    const SOURCE: &str = "Hello\n";
    const NOTE: &str = "Lock fixture note";
    let dir = project(&[("main.mds", SOURCE)]);
    let path = dir.path();
    build(path, "main.mds", &[]);
    assert_code(&run(path, "main.mds", &["--locked"]), 0);
    let output_hash = sri(SOURCE.as_bytes());
    let hash_field = "/variants/default/outputs/main.md/sha256";
    assert!(
        read_manifest(path)
            .pointer(hash_field)
            .and_then(Value::as_str)
            == Some(&output_hash)
    );
    let output = path.join("main.md");
    let manifest = path.join(REPORT);
    set_old_time(&output);
    set_old_time(&manifest);
    let before_output = snapshot(&output);
    let before_manifest = snapshot(&manifest);
    let edited = format!("@# {NOTE}\n{SOURCE}");
    fs::write(path.join("main.mds"), &edited).unwrap();

    let locked = run(path, "main.mds", &["--locked"]);
    assert_not_echoed(&locked, NOTE);
    assert_one_difference(
        &locked,
        &format!(
            "input main.md / main.mds: recorded {output_hash}, current {}",
            sri(edited.as_bytes())
        ),
    );
    assert!(snapshot(&output) == before_output);
    assert!(snapshot(&manifest) == before_manifest);

    build(path, "main.mds", &[]);
    assert!(
        read_manifest(path)
            .pointer(hash_field)
            .and_then(Value::as_str)
            == Some(&output_hash)
    );
    assert!(fs::read(output).unwrap() == SOURCE.as_bytes());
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
    let mut values = [
        "--set",
        "x=9.999999999999999e30",
        "--set",
        "y=7.347346746324325e-22",
        "--set",
        "max=1.7976931348623157e308",
        "--set",
        "min=5e-324",
        "--locked",
    ];
    build(dir.path(), "main.mds", &values[..8]);
    let doc = read_manifest(dir.path());
    for name in ["x", "y", "max", "min"] {
        assert!(
            doc["variants"]["default"]["variables"][name]["value"].is_number(),
            "{name} must be recorded as a JSON number"
        );
    }
    assert_code(&run(dir.path(), "main.mds", &values), 0);
    values[1] = "x=1.25";
    assert_one_difference(
        &run(dir.path(), "main.mds", &values),
        "variable x: recorded and current differ",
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
    const RECORDED_VERSION: &str = "0.0.0-recorded-lock-fixture";
    let dir = project(&[("main.mds", "Hello\n")]);
    let path = dir.path();
    build(path, "main.mds", &[]);
    let unchanged = run(path, "main.mds", &["--locked"]);
    assert_not_echoed(&unchanged, RECORDED_VERSION);
    assert_code(&unchanged, 0);
    assert!(unchanged.stderr.is_empty(), "a match must not warn");

    let mut doc = read_manifest(path);
    assert!(
        doc["mds_version"] != RECORDED_VERSION,
        "fixture must differ"
    );
    doc["mds_version"] = json!(RECORDED_VERSION);
    save_manifest(path, &doc);
    let out = run(path, "main.mds", &["--locked"]);
    assert_not_echoed(&out, RECORDED_VERSION);
    assert_code(&out, 0);
    assert!(
        String::from_utf8_lossy(&out.stderr).trim_end()
            == "warning: recorded mds version differs from the current version",
        "expected only the version warning"
    );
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

    const BODY: &str = r#"{"n":7,"unused":0}"#;
    const RECORDED_TEMPLATE: &str = "https://example.invalid/recorded-lock-template";
    let header_hash = |label: &str| {
        let length = BODY.len().to_string();
        let bytes: Vec<u8> = [
            "connection",
            "close",
            "content-length",
            &length,
            "x-label",
            label,
        ]
        .into_iter()
        .flat_map(|text| {
            (text.len() as u64)
                .to_be_bytes()
                .into_iter()
                .chain(text.bytes())
        })
        .collect();
        sri(&bytes)
    };
    for (current_body, current_label, template_differs) in [
        (r#"{"n":7,"unused":1}"#, "first", false),
        (BODY, "other", false),
        (BODY, "first", true),
    ] {
        // Equal body lengths keep Content-Length fixed in the body-only case.
        assert_eq!(BODY.len(), current_body.len());
        let calls = AtomicUsize::new(0);
        let server = Server::plain(move |_| {
            let (body, label) = if calls.fetch_add(1, Ordering::Relaxed) == 0 {
                (BODY, "first")
            } else {
                (current_body, current_label)
            };
            Some(answer("200 OK", &format!("X-Label: {label}\r\n"), body))
        });
        let url = http_url(&server, "/u");
        let source =
            format!("---\ndata:\n  u: {{url: '{url}', envelope: true}}\n---\n{{{{u.status}}}}\n");
        let dir = project(&[("main.mds", &source)]);
        let path = dir.path();
        let origin = http_item(&server);
        build(path, "main.mds", &["--allow-net", &origin]);
        if template_differs {
            let mut doc = read_manifest(path);
            let template =
                &mut doc["variants"]["default"]["outputs"]["main.md"]["remote"][0]["template"];
            assert!(
                *template == url,
                "fixture must record the original template"
            );
            *template = json!(RECORDED_TEMPLATE);
            save_manifest(path, &doc);
        }
        let out = run(path, "main.mds", &["--allow-net", &origin, "--locked"]);
        assert_not_echoed(&out, RECORDED_TEMPLATE);
        let suffix = if template_differs {
            "; template differs"
        } else {
            ""
        };
        assert_one_difference(
            &out,
            &format!(
                "remote main.md #1: recorded GET 200 body {} headers {}, current GET 200 body {} headers {}{suffix}",
                sri(BODY.as_bytes()),
                header_hash("first"),
                sri(current_body.as_bytes()),
                header_hash(current_label),
            ),
        );
        assert_eq!(server.stop().connections, 2);
    }
}
