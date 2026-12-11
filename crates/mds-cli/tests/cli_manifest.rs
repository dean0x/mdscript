//! Test the manifest of a build.

mod common;
#[allow(dead_code)] // Each integration target uses a subset of this shared harness.
mod net_listener;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Output;

use base64::{engine::general_purpose::STANDARD, Engine};
use net_listener::{
    answer, cache_command, command, http_item, http_url, project, run_with_stdin, Server,
};
use serde_json::Value;

const SOURCE: &str = "Hello\n";
const REPORT: &str = "ship.json";
const TWO_VARIANTS: &str = r#"{"variants":{"first":{"vars":{}},"second":{"vars":{}}}}"#;

fn build(dir: &Path, args: &[&str]) -> Output {
    command(dir, &["build"]).args(args).output().unwrap()
}

fn success(out: &Output) {
    assert!(out.status.success(), "build must succeed");
}

fn refused(out: &Output, message: &str) {
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(message),
        "expected refusal"
    );
    assert!(out.stdout.is_empty());
}

fn manifest(dir: &Path) -> Value {
    serde_json::from_slice(&fs::read(dir.join(REPORT)).unwrap()).unwrap()
}

fn sri(bytes: &[u8]) -> String {
    format!(
        "sha256-{}",
        STANDARD.encode(ring::digest::digest(&ring::digest::SHA256, bytes))
    )
}

fn assert_artifact(record: &Value, bytes: &[u8]) {
    assert_eq!(record["sha256"], sri(bytes));
    assert_eq!(record["bytes"], bytes.len());
}

#[test]
fn plain_build_keeps_its_output_and_writes_no_manifest() {
    let dir = project(&[("main.mds", SOURCE)]);
    success(&build(dir.path(), &["main.mds"]));
    assert_eq!(
        fs::read(dir.path().join("main.md")).unwrap(),
        SOURCE.as_bytes()
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn file_routes_record_exact_output_and_raw_entry_bytes() {
    let dir = project(&[("main.mds", "Hello\r\n")]);
    for (flags, key) in [
        (&[][..], "main.md"),
        (&["-o", "other.md"][..], "other.md"),
        (&["--out-dir", "dist"][..], "dist/main.md"),
    ] {
        let out = build(
            dir.path(),
            &[&["main.mds", "--manifest", REPORT][..], flags].concat(),
        );
        success(&out);
        assert!(String::from_utf8_lossy(&out.stderr).contains("Manifest written to ship.json"));
        let report = manifest(dir.path());
        assert_eq!(report["run"]["base"], "entry");
        let artifact = &report["variants"]["default"]["outputs"][key];
        assert_artifact(artifact, &fs::read(dir.path().join(key)).unwrap());
        assert_eq!(artifact["entry"], "main.mds");
        assert_eq!(artifact["inputs"]["main.mds"], sri(b"Hello\r\n"));
        assert_ne!(artifact["inputs"]["main.mds"], sri(SOURCE.as_bytes()));
        assert!(artifact.get("pages").is_none());
    }
}

#[test]
fn manifest_pages_use_input_keys_and_keep_only_page_labels() {
    let dir = project(&[(
        "main.mds",
        "@import \"./kb/rule.md\" as rule\n{{rule.id}}\n",
    )]);
    let index = b"---\r\ntitle: Bundle\r\n---\r\n";
    let page = b"---\r\ntype: Rule\r\nstatus: 2\r\n---\r\nPage body\r\n";
    fs::create_dir(dir.path().join("kb")).unwrap();
    fs::write(dir.path().join("kb/index.md"), index).unwrap();
    fs::write(dir.path().join("kb/rule.md"), page).unwrap();

    let output = dir.path().join("main.md");
    for input in ["main.mds", "."] {
        success(&build(dir.path(), &[input]));
        let plain = fs::read(&output).unwrap();
        assert_eq!(plain, b"rule\n");
        fs::remove_file(&output).unwrap();

        success(&build(dir.path(), &[input, "--manifest", REPORT]));
        let report = manifest(dir.path());
        let artifact = &report["variants"]["default"]["outputs"]["main.md"];
        assert_eq!(report["manifest_version"], 1);
        assert_eq!(artifact["inputs"]["kb/rule.md"], sri(page));
        assert_eq!(artifact["inputs"]["kb/index.md"], sri(index));
        assert_eq!(
            artifact["pages"],
            serde_json::json!({"kb/rule.md": {"id": "rule", "status": "2", "type": "Rule"}})
        );
        assert_eq!(fs::read(&output).unwrap(), plain);
        assert_artifact(artifact, &plain);
        fs::remove_file(&output).unwrap();
        fs::remove_file(dir.path().join(REPORT)).unwrap();
    }
}

#[test]
fn manifest_page_labels_apply_the_byte_limit_per_field() {
    let exact = "é".repeat(512);
    let long = format!("{exact}x");
    let page_a = format!("---\ntype: {long}\nstatus: {exact}\n---\n");
    let page_b = format!("---\ntype: {exact}\nstatus: {long}\n---\n");
    let dir = project(&[
        (
            "main.mds",
            "@import \"./a.md\" as a\n@import \"./b.md\" as b\n{{a.id}} {{b.id}}\n",
        ),
        ("a.md", &page_a),
        ("b.md", &page_b),
    ]);

    success(&build(dir.path(), &["main.mds", "--manifest", REPORT]));
    let report = manifest(dir.path());
    assert_eq!(
        report["variants"]["default"]["outputs"]["main.md"]["pages"],
        serde_json::json!({
            "a.md": {"id": "a", "status": exact, "type": "unrecorded"},
            "b.md": {"id": "b", "status": "unrecorded", "type": exact},
        })
    );
}

#[test]
fn config_route_records_each_file_read_and_the_config() {
    let files = [
        ("mds.json", r#"{"build":{"output_dir":"dist","manifest":{"path":"ship.json"}}}"#),
        ("main.mds", "@extends \"./base.mds\"\n"),
        ("base.mds", "---\ndata:\n  cfg: ./data.json\nimports: [{path: ./lib.mds, as: l}, {path: ./_part.mds, as: p}]\n---\n@block body:\n{{cfg.name}} {{l.word()}}\n@include p\n@end\n"),
        ("lib.mds", "@define word():\nLibrary\n@end\n"),
        ("_part.mds", "Partial\n"),
        ("data.json", r#"{"name":"Example"}"#),
    ];
    let dir = project(&files);
    let out = build(dir.path(), &["main.mds", "--quiet"]);
    success(&out);
    assert!(out.stderr.is_empty());
    let report = manifest(dir.path());
    assert_eq!(report["run"]["base"], "config");
    assert_eq!(report["config"]["path"], "mds.json");
    assert_eq!(report["config"]["sha256"], sri(files[0].1.as_bytes()));
    let artifact = &report["variants"]["default"]["outputs"]["dist/main.md"];
    assert_artifact(
        artifact,
        &fs::read(dir.path().join("dist/main.md")).unwrap(),
    );
    for (key, text) in &files[1..] {
        assert_eq!(artifact["inputs"][key], sri(text.as_bytes()), "{key}");
    }
}

#[test]
fn an_input_outside_the_manifest_base_is_counted_only() {
    let dir = project(&[(".mdsroot", ""), ("data.json", r#"{"name":"reader"}"#)]);
    let source = "---\ndata:\n  cfg: ../data.json\n---\nHello {{cfg.name}}\n";
    let sub = dir.path().join("src");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("main.mds"), source).unwrap();

    success(&build(dir.path(), &["src/main.mds", "--manifest", REPORT]));
    assert_eq!(fs::read(sub.join("main.md")).unwrap(), b"Hello reader\n");
    let report = manifest(dir.path());
    let artifact = &report["variants"]["default"]["outputs"]["main.md"];
    assert_eq!(
        artifact["inputs"],
        serde_json::json!({"main.mds": sri(source.as_bytes())})
    );
    assert_eq!(artifact["inputs_outside_base"], 1);
}

#[test]
fn a_page_outside_the_manifest_base_is_counted_only() {
    let source = "@import \"../rule.md\" as rule\n{{rule.id}}\n";
    let dir = project(&[("rule.md", "---\ntype: Rule\n---\n")]);
    let sub = dir.path().join("src");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("main.mds"), source).unwrap();

    success(&build(dir.path(), &["src/main.mds", "--manifest", REPORT]));
    assert_eq!(fs::read(sub.join("main.md")).unwrap(), b"rule\n");
    let report = manifest(dir.path());
    let artifact = &report["variants"]["default"]["outputs"]["main.md"];
    assert_eq!(
        artifact["inputs"],
        serde_json::json!({"main.mds": sri(source.as_bytes())})
    );
    assert_eq!(artifact["inputs_outside_base"], 1);
    assert!(artifact.get("pages").is_none());
}

#[test]
fn stdout_and_stdin_record_exact_bytes_and_stdin_data_reads() {
    let source = "---\ndata:\n  cfg: ./data.json\n---\nHello {{cfg.name}}\n";
    let dir = project(&[("main.mds", source), ("data.json", r#"{"name":"reader"}"#)]);
    let out = build(dir.path(), &["main.mds", "-o", "-", "--manifest", REPORT]);
    success(&out);
    assert_artifact(
        &manifest(dir.path())["variants"]["default"]["outputs"]["stdout"],
        &out.stdout,
    );
    let out = run_with_stdin(
        &mut command(dir.path(), &["build", "-", "--manifest", REPORT]),
        source,
    );
    success(&out);
    let report = manifest(dir.path());
    let artifact = &report["variants"]["default"]["outputs"]["stdout"];
    assert_eq!(report["run"]["base"], "cwd");
    assert_eq!(report["run"]["mode"], "stdin");
    assert_artifact(artifact, &out.stdout);
    assert_eq!(artifact["inputs"]["stdin"], sri(source.as_bytes()));
    assert_eq!(
        artifact["inputs"]["data.json"],
        sri(&fs::read(dir.path().join("data.json")).unwrap())
    );
}

#[test]
fn maps_and_messages_are_hashed_as_written() {
    let dir = project(&[
        ("main.mds", SOURCE),
        ("chat.mds", "@message user:\nHello\n@end\n"),
    ]);
    for (args, keys) in [
        (
            &["main.mds", "--source-map"][..],
            &["main.md", "main.md.map"][..],
        ),
        (
            &["main.mds", "--source-map", "--inline"][..],
            &["main.md"][..],
        ),
        (&["chat.mds"][..], &["chat.json"][..]),
    ] {
        success(&build(
            dir.path(),
            &[args, &["--manifest", REPORT]].concat(),
        ));
        let report = manifest(dir.path());
        let records = &report["variants"]["default"]["outputs"];
        assert_eq!(records.as_object().unwrap().len(), keys.len());
        for key in keys {
            assert_artifact(&records[key], &fs::read(dir.path().join(key)).unwrap());
        }
    }
}

#[test]
fn directory_records_exact_artifacts_and_each_sources_inputs() {
    let entry = "---\nimports: [{path: ./_part.mds, as: p}]\n---\n@include p\n";
    let dir = project(&[("main.mds", entry), ("_part.mds", SOURCE)]);
    let chat = "@message user:\nHello\n@end\n";
    fs::create_dir(dir.path().join("sub")).unwrap();
    fs::write(dir.path().join("sub/chat.mds"), chat).unwrap();
    for (flags, sidecars) in [(&[][..], true), (&["--inline"][..], false)] {
        let args = [
            ".",
            "--manifest",
            REPORT,
            "--out-dir",
            "dist",
            "--source-map",
        ];
        success(&build(dir.path(), &[&args[..], flags].concat()));
        let report = manifest(dir.path());
        assert_eq!(report["run"]["base"], "directory");
        assert_eq!(report["run"]["mode"], "directory");
        let outputs = &report["variants"]["default"]["outputs"];
        assert_eq!(
            outputs.as_object().unwrap().len(),
            if sidecars { 3 } else { 2 }
        );
        for (key, path, text) in [
            ("dist/main.md", "main.mds", entry),
            ("dist/sub/chat.json", "sub/chat.mds", chat),
        ] {
            let record = &outputs[key];
            let bytes = fs::read_to_string(dir.path().join(key)).unwrap();
            assert_artifact(record, bytes.as_bytes());
            assert_eq!(record["entry"], path);
            assert_eq!(record["inputs"][path], sri(text.as_bytes()));
            assert_eq!(
                bytes.contains("sourceMappingURL=data:"),
                !sidecars && key.ends_with(".md")
            );
        }
        if sidecars {
            let key = "dist/main.md.map";
            assert_artifact(&outputs[key], &fs::read(dir.path().join(key)).unwrap());
            assert_eq!(outputs[key]["inputs"], outputs["dist/main.md"]["inputs"]);
        }
        assert_eq!(
            outputs["dist/main.md"]["inputs"]["_part.mds"],
            sri(SOURCE.as_bytes())
        );
        assert_eq!(
            outputs["dist/sub/chat.json"]["inputs"]
                .as_object()
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn directory_config_records_vars_once_and_omits_the_vars_file_from_inputs() {
    let config = r#"{"build":{"manifest":{"path":"ship.json"}}}"#;
    let vars = r#"{"name":"directory-unrecorded-control"}"#;
    let dir = project(&[
        ("mds.json", config),
        ("main.mds", "Hello {{name}}\n"),
        ("vars.json", vars),
    ]);
    let out = build(dir.path(), &[".", "--vars", "vars.json", "--quiet"]);
    let report_bytes = fs::read(dir.path().join(REPORT)).unwrap_or_default();
    for bytes in [&out.stdout, &out.stderr, &report_bytes] {
        assert!(
            !String::from_utf8_lossy(bytes).contains("directory-unrecorded-control"),
            "unrecorded value must stay private"
        );
    }
    success(&out);
    let report = manifest(dir.path());
    assert_eq!(report["run"]["base"], "config");
    assert_eq!(report["config"]["sha256"], sri(config.as_bytes()));
    let variant = &report["variants"]["default"];
    assert_eq!(variant["vars_file"], "unrecorded");
    assert_eq!(variant["variables"]["name"], "unrecorded");
    let bytes = fs::read(dir.path().join("main.md")).unwrap();
    assert!(
        bytes == b"Hello directory-unrecorded-control\n",
        "expected rendered value"
    );
    let record = &variant["outputs"]["main.md"];
    assert_artifact(record, &bytes);
    assert_eq!(record["inputs"].as_object().unwrap().len(), 1);
    assert!(record["inputs"]["main.mds"].is_string());
}

#[test]
fn directory_config_records_a_named_variable_in_clear() {
    const VALUE: &str = "directory-recorded-control";
    let config = r#"{"build":{"manifest":{"path":"ship.json","record_values":["name"]}}}"#;
    let vars = format!(r#"{{"name":"{VALUE}"}}"#);
    let dir = project(&[
        ("mds.json", config),
        ("main.mds", "Hello {{name}}\n"),
        ("vars.json", &vars),
    ]);
    success(&build(dir.path(), &[".", "--vars", "vars.json", "--quiet"]));
    assert!(
        manifest(dir.path())["variants"]["default"]["variables"]["name"]["value"] == VALUE,
        "the directory manifest must record the named value"
    );
}

#[test]
fn single_recorded_value_depth_limit_preserves_artifacts() {
    assert_recorded_value_depth_limit("main.mds", false);
}

#[test]
fn directory_recorded_value_depth_limit_preserves_artifacts() {
    assert_recorded_value_depth_limit(".", true);
}

fn assert_recorded_value_depth_limit(input: &str, directory: bool) {
    let config = r#"{"build":{"manifest":{"path":"ship.json","record_values":["nested"]}}}"#;
    let dir = project(&[
        ("mds.json", config),
        ("main.mds", SOURCE),
        ("vars.json", "{}"),
    ]);
    let path = dir.path();
    let args = [input, "--out-dir", "out", "--vars", "vars.json", "--quiet"];
    success(&build(path, &args));
    let output = path.join("out/main.md");
    let report = path.join(REPORT);
    let stale = path.join("out/main.json");
    let messages = b"[\n  {\n    \"role\": \"user\",\n    \"content\": \"Hi\"\n  }\n]\n";
    if directory {
        fs::write(&stale, messages).unwrap();
    }
    let before_output = fs::read(&output).unwrap();
    let before_report = fs::read(&report).unwrap();
    fs::write(path.join("main.mds"), "Changed\n").unwrap();
    let set_depth = |depth: usize| {
        let json = format!(
            r#"{{"nested":{}0{}}}"#,
            "[".repeat(depth),
            "]".repeat(depth)
        );
        fs::write(path.join("vars.json"), json).unwrap();
    };

    set_depth(61);
    let out = build(path, &args);
    assert_eq!(out.status.code(), Some(3));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("mds::resource_limit"));
    assert!(stderr.contains("manifest value depth"));
    assert_eq!(
        (
            fs::read(&output).unwrap() == before_output,
            fs::read(&report).unwrap() == before_report,
            stale.exists(),
        ),
        (true, true, directory),
        "expected the prior output, manifest, and stale file state to stay the same"
    );
    if directory {
        assert_eq!(fs::read(&stale).unwrap(), messages);
    }

    set_depth(60);
    success(&build(path, &args));
    assert_eq!(fs::read(&output).unwrap(), b"Changed\n");
    assert_ne!(fs::read(report).unwrap(), before_report);
    assert!(!stale.exists());
}

#[test]
fn directory_manifest_refuses_duplicate_output_keys() {
    let dir = project(&[("a.b.mds", "First\n"), ("a.mds", "Second\n")]);
    success(&build(dir.path(), &["."]));
    let output = dir.path().join("a.md");
    assert_eq!(fs::read(&output).unwrap(), b"Second\n");

    let out = build(dir.path(), &[".", "--manifest", REPORT]);
    refused(&out, "directory manifest has a duplicate output key");
    assert!(String::from_utf8_lossy(&out.stderr).contains("mds::io"));
    assert!(!dir.path().join(REPORT).exists());
    assert_eq!(fs::read(output).unwrap(), b"First\n");
}

#[test]
fn directory_writes_other_outputs_and_keeps_the_previous_manifest_on_failure() {
    let dir = project(&[("b.mds", "{{missing}}\n"), ("c.mds", SOURCE)]);
    let path = dir.path().join(REPORT);
    for previous in [None, Some("previous manifest")] {
        if let Some(previous) = previous {
            fs::write(&path, previous).unwrap();
        }
        let out = build(dir.path(), &[".", "--manifest", REPORT]);
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stderr).contains("1 built, 1 failed"));
        assert_eq!(
            fs::read(dir.path().join("c.md")).unwrap(),
            SOURCE.as_bytes()
        );
        assert_eq!(fs::read(&path).ok().as_deref(), previous.map(str::as_bytes));
        fs::remove_file(dir.path().join("c.md")).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn directory_keeps_the_previous_manifest_when_it_cannot_read_a_stale_output() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = project(&[("x.mds", "First\n")]);
    let args = [".", "--out-dir", "out", "--manifest", REPORT];
    success(&build(dir.path(), &args));
    let report = dir.path().join(REPORT);
    let previous = fs::read(&report).unwrap();
    let stale = dir.path().join("out/x.json");
    fs::write(
        &stale,
        "[\n  {\n    \"role\": \"user\",\n    \"content\": \"Hi\"\n  }\n]\n",
    )
    .unwrap();
    fs::write(dir.path().join("x.mds"), SOURCE).unwrap();

    fs::set_permissions(&stale, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&stale).is_ok() {
        fs::set_permissions(&stale, fs::Permissions::from_mode(0o644)).unwrap();
        eprintln!("skipped: out/x.json is readable at mode 0o000 (running as root?)");
        return;
    }
    refused(&build(dir.path(), &args), "cannot read stale output");
    assert_eq!(
        fs::read(dir.path().join("out/x.md")).unwrap(),
        SOURCE.as_bytes()
    );
    assert_eq!(fs::read(&report).unwrap(), previous);

    fs::set_permissions(&stale, fs::Permissions::from_mode(0o644)).unwrap();
    success(&build(dir.path(), &args));
    assert!(!stale.exists());
    assert_ne!(fs::read(&report).unwrap(), previous);
}

#[test]
fn directory_manifest_records_long_in_base_paths() {
    let dir = project(&[]);
    let prefix = format!("{}/{}", "a".repeat(140), "b".repeat(140));
    let key = format!("{prefix}/data.json");
    let data = r#"{"name":"Long"}"#;
    let source = format!("---\ndata:\n  cfg: ./{key}\n---\n{{{{cfg.name}}}}\n");
    fs::create_dir_all(dir.path().join(prefix)).unwrap();
    fs::write(dir.path().join(&key), data).unwrap();
    fs::write(dir.path().join("main.mds"), &source).unwrap();

    success(&build(dir.path(), &[".", "--manifest", REPORT]));
    let report = manifest(dir.path());
    let output = &report["variants"]["default"]["outputs"]["main.md"];
    assert_eq!(output["inputs"][&key], sri(data.as_bytes()));
    assert_eq!(output["inputs_outside_base"], 0);
}

#[test]
fn directory_manifest_size_limit_stops_the_run_and_keeps_the_report() {
    let dir = project(&[("first.mds", SOURCE)]);
    let args = [".", "--manifest", REPORT, "--source-map", "--quiet"];
    success(&build(dir.path(), &args));
    let report = dir.path().join(REPORT);
    let previous = fs::read(&report).unwrap();
    add_large_manifest_inputs(dir.path());
    fs::write(dir.path().join("last.mds"), SOURCE).unwrap();

    let out = build(dir.path(), &args);
    assert_eq!(out.status.code(), Some(3));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("mds::resource_limit"));
    assert!(stderr.contains("manifest exceeds maximum size"));
    assert!(dir.path().join("input00.md.map").is_file());
    assert!(
        !dir.path().join("last.md").exists(),
        "the run must stop at the limit"
    );
    assert_eq!(fs::read(report).unwrap(), previous);
}

#[test]
fn directory_manifest_page_records_stop_the_run_and_keep_the_report() {
    const PAGE_COUNT: usize = 128;
    const ENTRY_COUNT: usize = 22;
    let dir = project(&[("zz-last.mds", SOURCE)]);
    let root = dir.path();
    let mut source = String::new();
    for n in 0..PAGE_COUNT {
        fs::write(root.join(format!("rule{n}.md")), "---\ntype: Rule\n---\n").unwrap();
        writeln!(source, "@import \"./rule{n}.md\" as rule{n}").unwrap();
    }
    source.push_str("{{rule0.id}}\n");
    for n in 0..ENTRY_COUNT {
        fs::write(root.join(format!("entry{n:02}.mds")), &source).unwrap();
    }
    let args = [
        ".",
        "--source-map",
        "--manifest",
        REPORT,
        "--quiet",
        "--out-dir",
    ];

    // Keep the same key lengths, digest lengths and record counts in both runs.
    success(&build(root, &[&args[..], &["control"]].concat()));
    assert_eq!(
        fs::read(root.join("control/zz-last.md")).unwrap(),
        b"Hello\n"
    );
    let report = root.join(REPORT);
    let previous = fs::read(&report).unwrap();
    assert_eq!(
        manifest(root)["variants"]["default"]["outputs"]["control/entry00.md"]["pages"]
            .as_object()
            .unwrap()
            .len(),
        PAGE_COUNT
    );

    // Two 1,024-byte labels per page make the records cross 10 MiB with the sidecars.
    let label = "x".repeat(1_024);
    let page = format!("---\ntype: {label}\nstatus: {label}\n---\n");
    for n in 0..PAGE_COUNT {
        fs::write(root.join(format!("rule{n}.md")), &page).unwrap();
    }
    let out = build(root, &[&args[..], &["refusal"]].concat());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{stderr}");
    assert!(stderr.contains("mds::resource_limit"), "{stderr}");
    assert!(stderr.contains("manifest exceeds maximum size"), "{stderr}");
    assert!(root.join("refusal/entry00.md.map").is_file());
    assert!(!root.join("refusal/zz-last.md").exists());
    assert_eq!(fs::read(report).unwrap(), previous);
}

#[test]
fn directory_manifest_size_limit_skips_later_variants() {
    let dir = project(&[("mds.json", TWO_VARIANTS), ("first.mds", SOURCE)]);
    let path = dir.path();
    let args = [
        ".",
        "--all-variants",
        "--out-dir",
        "dist",
        "--manifest",
        REPORT,
        "--source-map",
        "--quiet",
    ];
    success(&build(path, &args));
    for name in ["first", "second"] {
        assert_eq!(
            fs::read(path.join(format!("dist/{name}/first.md"))).unwrap(),
            SOURCE.as_bytes()
        );
    }
    let report = path.join(REPORT);
    let previous = fs::read(&report).unwrap();
    fs::remove_dir_all(path.join("dist")).unwrap();
    add_large_manifest_inputs(path);

    let out = build(path, &args);
    assert_eq!(out.status.code(), Some(3));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("mds::resource_limit"));
    assert!(path.join("dist/first/input00.md.map").is_file());
    assert_eq!(fs::read(report).unwrap(), previous);
    assert_eq!(
        (
            stderr.matches("manifest exceeds maximum size").count(),
            path.join("dist/second").exists()
        ),
        (1, false),
        "the size error must occur once and the second variant must not write any outputs"
    );
}

fn add_large_manifest_inputs(dir: &Path) {
    let prefix = [
        "a".repeat(220),
        "b".repeat(220),
        "c".repeat(220),
        "d".repeat(220),
    ]
    .join("/");
    fs::create_dir_all(dir.join(&prefix)).unwrap();
    let mut source = String::from("---\ndata:\n");
    for n in 0..64 {
        let path = format!("{prefix}/input{n}.json");
        fs::write(dir.join(&path), "{}").unwrap();
        source.push_str(&format!("  data{n}: ./{path}\n"));
    }
    source.push_str("---\nHello\n");
    for n in 0..96 {
        fs::write(dir.join(format!("input{n:02}.mds")), &source).unwrap();
    }
}

#[test]
fn directory_refuses_different_source_digests_for_one_input() {
    let entry = "---\ndata:\n  cfg: ./data.json\n---\n{{cfg.n}}\n";
    let dir = project(&[
        ("a.mds", entry),
        ("c.mds", entry),
        ("data.json", r#"{"n":1}"#),
    ]);
    let data = dir.path().join("data.json");
    let server = Server::plain(move |_| {
        fs::write(&data, r#"{"n":2}"#).unwrap();
        Some(answer("200 OK", "", r#"{"n":7}"#))
    });
    let remote = net_listener::entry_module(&http_url(&server, "/answer"));
    fs::write(dir.path().join("b.mds"), remote).unwrap();
    let args = [
        ".",
        "--manifest",
        REPORT,
        "--allow-net",
        &http_item(&server),
    ];
    refused(
        &build(dir.path(), &args),
        "a file changed between directory compiles",
    );
    assert_eq!(server.connections(), 1);
    assert!(!dir.path().join(REPORT).exists());
    success(&build(dir.path(), &args));
    assert_eq!(server.stop().connections, 2);
    let report = manifest(dir.path());
    let outputs = &report["variants"]["default"]["outputs"];
    for key in ["a.md", "c.md"] {
        assert_eq!(outputs[key]["inputs"]["data.json"], sri(br#"{"n":2}"#));
    }
    assert_eq!(outputs["b.md"]["remote"][0]["body"], sri(br#"{"n":7}"#));
}

#[test]
fn directory_refuses_a_page_edit_between_compiles_and_keeps_the_report() {
    const ENTRY: &str = "@import \"./rule.md\" as rule\n{{rule.meta.title}}\n";
    const BEFORE: &str = "---\ntype: Rule\ntitle: Before\n---\n";
    const AFTER: &str = "---\ntype: Rule\ntitle: After\n---\n";
    let dir = project(&[("a.mds", ENTRY), ("c.mds", ENTRY), ("rule.md", BEFORE)]);
    let root = dir.path();
    let args = [".", "--manifest", REPORT];
    success(&build(root, &args));
    let report = root.join(REPORT);
    let previous = fs::read(&report).unwrap();
    fs::remove_file(root.join("a.md")).unwrap();

    // The request from b.mds changes the page after a.mds but before c.mds.
    let page = root.join("rule.md");
    let server = Server::plain(move |_| {
        fs::write(&page, AFTER).unwrap();
        Some(answer("200 OK", "", r#"{"n":7}"#))
    });
    let remote = net_listener::entry_module(&http_url(&server, "/answer"));
    fs::write(root.join("b.mds"), remote).unwrap();
    let allow = http_item(&server);
    let args = [&args[..], &["--allow-net", &allow]].concat();
    let out = build(root, &args);

    refused(&out, "a file changed between directory compiles");
    assert!(String::from_utf8_lossy(&out.stderr).contains("mds::io"));
    assert_eq!(server.connections(), 1);
    assert_eq!(fs::read(root.join("rule.md")).unwrap(), AFTER.as_bytes());
    for key in ["a.md", "c.md"] {
        assert_eq!(fs::read(root.join(key)).unwrap(), b"Before\n");
    }
    assert_eq!(fs::read(&report).unwrap(), previous);

    // With both compiles on the new bytes, the same run succeeds.
    success(&build(root, &args));
    assert_eq!(server.stop().connections, 2);
    let current = manifest(root);
    for key in ["a.md", "c.md"] {
        assert_eq!(fs::read(root.join(key)).unwrap(), b"After\n");
        assert_eq!(
            current["variants"]["default"]["outputs"][key]["inputs"]["rule.md"],
            sri(AFTER.as_bytes())
        );
    }
    assert_ne!(fs::read(report).unwrap(), previous);
}

#[test]
fn directory_manifest_refuses_a_changed_input_between_variants() {
    let dir = project(&[
        ("mds.json", TWO_VARIANTS),
        ("a.mds", "---\ndata:\n  cfg: ./data.json\n---\n{{cfg.n}}\n"),
        ("data.json", r#"{"n":1}"#),
    ]);
    let path = dir.path();
    let data = path.join("data.json");
    let server = Server::plain(move |_| {
        fs::write(&data, r#"{"n":2}"#).unwrap();
        Some(answer("200 OK", "", r#"{"n":7}"#))
    });
    let remote = net_listener::entry_module(&http_url(&server, "/answer"));
    fs::write(path.join("b.mds"), remote).unwrap();
    let item = http_item(&server);
    let args = variant_manifest_args(".", &item);

    refused(
        &build(path, &args),
        "a file changed between variant compiles",
    );
    assert_eq!(fs::read(path.join("dist/first/a.md")).unwrap(), b"1\n");
    assert!(!path.join("dist/second/a.md").exists());
    assert!(!path.join("lock.json").exists());

    assert_stable_variant_manifest(path, &args, b"2\n");
    server.stop();
}

#[cfg(unix)]
#[test]
fn single_manifest_refuses_a_changed_input_between_variants() {
    use std::io::{Read as _, Write as _};
    use std::net::{Ipv4Addr, SocketAddr, TcpStream};
    use std::process::Stdio;
    use std::time::Duration;

    let dir = project(&[("mds.json", TWO_VARIANTS), ("data.json", r#"{"n":1}"#)]);
    let path = dir.path();
    let data = path.join("data.json");
    let server = Server::plain(move |request| {
        if request.starts_with("GET /change ") {
            fs::write(&data, r#"{"n":2}"#).unwrap();
        }
        Some(answer("200 OK", "", r#"{"n":7}"#))
    });
    let url = http_url(&server, "/answer");
    let entry = format!("---\ndata:\n  cfg: ./data.json\n  remote:\n    url: \"{url}\"\n---\n{{{{cfg.n}}}} {{{{remote.n}}}}\n");
    fs::write(path.join("a.mds"), entry).unwrap();
    let item = http_item(&server);
    let args = variant_manifest_args("a.mds", &item);

    // A URL response triggers another read in the same compile. Hold the child
    // on its first output status line so the change occurs between variants.
    let (reader, writer) = common::a_full_pipe();
    let mut child = common::ChildGuard(
        command(path, &["build"])
            .args(args)
            .stdout(Stdio::null())
            .stderr(writer)
            .spawn()
            .unwrap(),
    );
    let first = path.join("dist/first/a.md");
    for _ in 0..1_000 {
        if first.is_file() {
            break;
        }
        assert!(child.0.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fs::read(first).unwrap(), b"1 7\n");
    assert!(!path.join("dist/second").exists());

    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, server.port));
    let timeout = Duration::from_secs(5);
    let mut stream = TcpStream::connect_timeout(&address, timeout).unwrap();
    stream.set_read_timeout(Some(timeout)).unwrap();
    stream.set_write_timeout(Some(timeout)).unwrap();
    stream
        .write_all(b"GET /change HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
        .unwrap();
    let mut response = String::new();
    stream.take(256).read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(fs::read(path.join("data.json")).unwrap(), br#"{"n":2}"#);

    let tap = common::tap_reader(reader);
    assert_eq!(child.0.wait().unwrap().code(), Some(2));
    let stderr = tap.finish_text(&mut child);
    assert!(stderr.contains("a file changed between variant compiles"));
    assert!(!path.join("dist/second/a.md").exists());
    assert!(!path.join("lock.json").exists());

    assert_stable_variant_manifest(path, &args, b"2 7\n");
    server.stop();
}

fn variant_manifest_args<'a>(input: &'a str, item: &'a str) -> [&'a str; 8] {
    [
        input,
        "--all-variants",
        "--out-dir",
        "dist",
        "--manifest",
        "lock.json",
        "--allow-net",
        item,
    ]
}

fn assert_stable_variant_manifest(path: &Path, args: &[&str], expected: &[u8]) {
    success(&build(path, args));
    for name in ["first", "second"] {
        assert_eq!(
            fs::read(path.join(format!("dist/{name}/a.md"))).unwrap(),
            expected
        );
    }
    assert!(path.join("lock.json").is_file());
}

#[test]
fn directory_variants_continue_after_a_per_variant_limit() {
    let config = format!(
        r#"{{"variants":{{"first":{{"vars":{{"nested":{}0{}}}}},"second":{{"vars":{{}}}}}}}}"#,
        "[".repeat(61),
        "]".repeat(61)
    );
    let dir = project(&[("mds.json", &config), ("main.mds", SOURCE)]);
    let args = [
        ".",
        "--all-variants",
        "--out-dir",
        "dist",
        "--manifest",
        REPORT,
    ];
    let out = build(dir.path(), &args);
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("manifest value depth"));
    assert_eq!(
        fs::read(dir.path().join("dist/second/main.md")).unwrap(),
        SOURCE.as_bytes()
    );
    assert!(!dir.path().join(REPORT).exists());
}

#[test]
fn directory_refuses_output_outside_the_manifest_base() {
    let dir = project(&[("main.mds", SOURCE)]);
    let outside = tempfile::tempdir().unwrap();
    let dest = outside.path().join("dist");
    refused(
        &build(
            dir.path(),
            &[
                ".",
                "--out-dir",
                dest.to_str().unwrap(),
                "--manifest",
                REPORT,
            ],
        ),
        "output is outside the manifest base",
    );
    assert!(!dest.exists());
    assert!(!dir.path().join(REPORT).exists());
}

#[test]
fn directory_refuses_a_manifest_at_a_markdown_outputs_json_sibling() {
    let dir = project(&[("a.mds", SOURCE), ("main.mds", SOURCE)]);
    let dist = dir.path().join("dist");
    fs::create_dir(&dist).unwrap();
    let previous = dist.join("main.json");
    fs::write(&previous, "previous manifest").unwrap();
    refused(
        &build(
            dir.path(),
            &[".", "--out-dir", "dist", "--manifest", "dist/main.json"],
        ),
        "manifest path conflicts with an output file",
    );
    assert!(!dist.join("a.md").exists());
    assert!(!dist.join("main.md").exists());
    assert_eq!(fs::read(previous).unwrap(), b"previous manifest");
}

#[test]
fn directory_refuses_a_manifest_at_an_output_path() {
    let dir = project(&[
        ("a.mds", SOURCE),
        ("b.mds", SOURCE),
        ("b.md.map", "previous manifest"),
    ]);
    refused(
        &build(dir.path(), &[".", "--source-map", "--manifest", "b.md.map"]),
        "manifest path conflicts with an output file",
    );
    assert!(!dir.path().join("a.md").exists());
    assert_eq!(
        fs::read(dir.path().join("b.md.map")).unwrap(),
        b"previous manifest"
    );
    success(&build(
        dir.path(),
        &[".", "--source-map", "--manifest", REPORT],
    ));
    assert_artifact(
        &manifest(dir.path())["variants"]["default"]["outputs"]["b.md.map"],
        &fs::read(dir.path().join("b.md.map")).unwrap(),
    );
}

#[test]
fn directory_refuses_a_manifest_that_a_source_reads() {
    let dir = project(&[
        (
            "main.mds",
            "---\ndata:\n  report: ./ship.json\n---\n{{report.name}}\n",
        ),
        (REPORT, r#"{"name":"previous manifest"}"#),
        ("main.md", "previous output"),
    ]);
    refused(
        &build(dir.path(), &[".", "--manifest", REPORT]),
        "manifest path conflicts with a file this compile reads",
    );
    assert_eq!(
        fs::read(dir.path().join(REPORT)).unwrap(),
        br#"{"name":"previous manifest"}"#
    );
    assert_eq!(
        fs::read(dir.path().join("main.md")).unwrap(),
        b"previous output"
    );
    success(&build(dir.path(), &[".", "--manifest", "other.json"]));
    assert_eq!(
        fs::read(dir.path().join("main.md")).unwrap(),
        b"previous manifest\n"
    );
}

#[test]
fn manifest_refuses_the_config_as_a_vars_file() {
    let dir = project(&[("main.mds", SOURCE), ("mds.json", "{\"build\":{}}")]);
    for route in ["main.mds", "."] {
        let args = [route, "--vars", "./mds.json", "--quiet"];
        let output = dir.path().join("main.md");
        success(&build(dir.path(), &args));
        assert_eq!(fs::read(&output).unwrap(), SOURCE.as_bytes());
        fs::remove_file(&output).unwrap();

        let out = build(dir.path(), &[&args[..], &["--manifest", REPORT]].concat());
        refused(
            &out,
            "the vars file cannot also be mds.json in a manifest build",
        );
        assert!(!output.exists());
        assert!(!dir.path().join(REPORT).exists());
    }
}

#[test]
fn manifest_refuses_the_vars_file_as_a_compile_input() {
    let dir = project(&[
        (
            "main.mds",
            "---\ndata:\n  cfg: ./vars.json\n---\n{{cfg.n}}\n",
        ),
        ("vars.json", r#"{"n":17}"#),
        (
            "mds.json",
            r#"{"build":{"manifest":{"path":"ship.json","record_values":["n"]}}}"#,
        ),
    ]);
    let output = dir.path().join("main.md");
    for route in ["main.mds", "."] {
        fs::write(&output, "previous output").unwrap();
        let out = build(dir.path(), &[route, "--vars", "./vars.json", "--quiet"]);
        refused(
            &out,
            "the vars file cannot also be a compile input in a manifest build",
        );
        assert_eq!(fs::read(&output).unwrap(), b"previous output");
        assert!(!dir.path().join(REPORT).exists());
    }

    fs::remove_file(dir.path().join("mds.json")).unwrap();
    success(&build(dir.path(), &["main.mds", "--vars", "vars.json"]));
    assert_eq!(fs::read(output).unwrap(), b"17\n");
}

#[test]
fn hidden_vars_have_no_value_or_hash_unless_named_in_config() {
    const SET: &str = "manifest-var-plant-a";
    const FILE: &str = "manifest-var-plant-b";
    let vars = format!(r#"{{"from_file":"{FILE}"}}"#);
    let dir = project(&[("main.mds", SOURCE), ("vars.json", &vars)]);
    let build_with = |value: &str| {
        build(
            dir.path(),
            &[
                "main.mds",
                "--manifest",
                REPORT,
                "--vars",
                "vars.json",
                "--set",
                &format!("from_set={value}"),
                "--set-string",
                &format!("from_string={value}"),
            ],
        )
    };
    let out = build_with(SET);
    let raw = fs::read_to_string(dir.path().join(REPORT)).expect("manifest must exist");
    for bytes in [raw.as_bytes(), &out.stdout, &out.stderr] {
        for marker in [SET, FILE] {
            assert!(
                !String::from_utf8_lossy(bytes).contains(marker),
                "a hidden value appeared"
            );
        }
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, vars.as_bytes());
    let hex: String = digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert!(!raw.contains(&hex), "a hidden file digest appeared");
    assert!(
        !raw.contains(&STANDARD.encode(digest)),
        "a hidden file digest appeared"
    );
    success(&out);
    let report = manifest(dir.path());
    let variant = &report["variants"]["default"];
    assert_eq!(variant["variables"]["from_set"], "unrecorded");
    assert_eq!(variant["variables"]["from_string"], "unrecorded");
    assert_eq!(variant["variables"]["from_file"], "unrecorded");
    assert_eq!(variant["vars_file"], "unrecorded");
    success(&build_with("changed"));
    assert!(
        raw.as_bytes() == fs::read(dir.path().join(REPORT)).unwrap(),
        "a hidden var changed the manifest"
    );

    fs::write(
        dir.path().join("mds.json"),
        r#"{"build":{"manifest":{"path":"unused.json","record_values":["from_set","from_string","from_file"]}}}"#,
    )
    .unwrap();
    success(&build_with(SET));
    let report = manifest(dir.path());
    let variant = &report["variants"]["default"];
    assert!(
        variant["variables"]["from_set"]["value"] == SET,
        "allow list must record the flag value"
    );
    assert!(
        variant["variables"]["from_string"]["value"] == SET,
        "allow list must record the string flag value"
    );
    assert!(
        variant["variables"]["from_file"]["value"] == FILE,
        "allow list must record the file value"
    );
    let hash = sri(vars.as_bytes());
    assert!(
        variant["vars_file"] == hash,
        "allow list must record the vars-file hash"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join(REPORT))
            .unwrap()
            .matches(&hash)
            .count(),
        1
    );
    assert!(variant["outputs"]["main.md"]["inputs"]["vars.json"].is_null());
}

#[test]
fn a_partial_record_values_list_hides_the_vars_file_hash() {
    const HIDDEN: &str = "manifest-var-plant-c";
    let config = r#"{"build":{"manifest":{"path":"ship.json","record_values":["shown"]}}}"#;
    let vars = format!(r#"{{"shown":"v1","hidden":"{HIDDEN}"}}"#);
    let dir = project(&[
        ("main.mds", SOURCE),
        ("mds.json", config),
        ("vars.json", &vars),
    ]);
    let out = build(dir.path(), &["main.mds", "--vars", "vars.json"]);
    let text = fs::read_to_string(dir.path().join(REPORT)).expect("manifest must exist");
    for bytes in [text.as_bytes(), &out.stdout, &out.stderr] {
        assert!(
            !String::from_utf8_lossy(bytes).contains(HIDDEN),
            "the unnamed file value must stay hidden"
        );
    }
    success(&out);
    let report: Value = serde_json::from_str(&text).expect("manifest must be JSON");
    let variant = &report["variants"]["default"];
    assert!(
        variant["vars_file"] == "unrecorded",
        "a partial list must hide the vars-file hash"
    );
    assert!(
        variant["variables"]["shown"]["value"] == "v1",
        "the named file value must appear"
    );
    assert!(
        variant["variables"]["hidden"] == "unrecorded",
        "the unnamed file variable must be unrecorded"
    );
}

#[test]
fn an_unnamed_set_variable_does_not_hide_the_vars_file_hash() {
    const HIDDEN: &str = "manifest-var-plant-d";
    let config =
        r#"{"build":{"manifest":{"path":"ship.json","record_values":["first","second"]}}}"#;
    let vars = r#"{"first":"v1","second":"v2"}"#;
    let dir = project(&[
        ("main.mds", SOURCE),
        ("mds.json", config),
        ("vars.json", vars),
    ]);
    let out = build(
        dir.path(),
        &[
            "main.mds",
            "--vars",
            "vars.json",
            "--set",
            &format!("extra={HIDDEN}"),
        ],
    );
    let text = fs::read_to_string(dir.path().join(REPORT)).expect("manifest must exist");
    for bytes in [text.as_bytes(), &out.stdout, &out.stderr] {
        assert!(
            !String::from_utf8_lossy(bytes).contains(HIDDEN),
            "the unnamed flag value must stay hidden"
        );
    }
    success(&out);
    let report: Value = serde_json::from_str(&text).expect("manifest must be JSON");
    let variant = &report["variants"]["default"];
    assert!(
        variant["vars_file"] == sri(vars.as_bytes()),
        "only vars-file keys control the file hash"
    );
    assert!(
        variant["variables"]["extra"] == "unrecorded",
        "the flag variable must be unrecorded"
    );
}

#[test]
fn remote_records_keep_templates_and_match_cache_replay() {
    let server = Server::plain(|_| {
        Some(answer(
            "200 OK",
            "X-Label: first\r\nSet-Cookie: dropped\r\n",
            r#"{"n":7}"#,
        ))
    });
    let url = http_url(&server, "/u?q={{query}}");
    let plain = http_url(&server, "/plain");
    let source = format!("---\ndata:\n  a: {{url: '{url}', envelope: true, cache: forever}}\n  b: {{url: '{url}', cache: forever}}\n  c: {{url: '{plain}', cache: forever}}\n---\n{{{{a.status}}}} {{{{b.n}}}} {{{{c.n}}}}\n");
    let dir = project(&[("main.mds", &source)]);
    let run = |flags: &[&str]| {
        cache_command(
            dir.path(),
            dir.path(),
            &[
                "build",
                "main.mds",
                "--manifest",
                REPORT,
                "--allow-net",
                &http_item(&server),
                "--cache",
                "--set-string",
                "query=expanded-query-plant",
            ],
        )
        .args(flags)
        .output()
        .unwrap()
    };
    let first = run(&[]);
    let bytes = fs::read(dir.path().join(REPORT)).expect("manifest must exist");
    for captured in [&bytes, &first.stdout, &first.stderr] {
        assert!(
            !String::from_utf8_lossy(captured).contains("expanded-query-plant"),
            "the expanded query must stay hidden"
        );
    }
    success(&first);
    let text = std::str::from_utf8(&bytes).expect("manifest must be UTF-8");
    let encoded_path = serde_json::to_string(dir.path()).expect("path must serialize as JSON");
    for omitted in [
        "request_id",
        "cache_entry",
        "timestamp",
        dir.path().to_str().expect("project path must be UTF-8"),
        &encoded_path[1..encoded_path.len() - 1],
    ] {
        assert!(
            !text.contains(omitted),
            "manifest holds private or unstable text"
        );
    }
    let cache_home = dir.path();
    #[cfg(target_os = "macos")]
    let cache_home = cache_home.join("Library/Caches");
    let cache_dir = cache_home.join("mds");
    let mut cache_entries = 0;
    for (index, entry) in fs::read_dir(cache_dir)
        .expect("cache folder must exist")
        .take(17)
        .enumerate()
    {
        assert!(index < 16, "unexpected cache fixture size");
        let entry = entry.expect("cache entry must be readable");
        let name = entry.file_name();
        let name = name.to_str().expect("cache name must be UTF-8");
        if entry
            .file_type()
            .expect("cache file type must be readable")
            .is_file()
            && name.len() == 64
            && name.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            cache_entries += 1;
            assert!(!text.contains(name), "manifest must omit cache entry names");
        }
    }
    assert!(cache_entries > 0, "cache fixture must contain an entry");
    let report = manifest(dir.path());
    let artifact = &report["variants"]["default"]["outputs"]["main.md"];
    assert_eq!(artifact["entry"], "main.mds");
    let remote = artifact["remote"].as_array().unwrap();
    assert_eq!(remote.len(), 2);
    let envelope = remote.iter().find(|r| r["template"] == url).unwrap();
    assert_eq!(envelope["status"], 200);
    assert_eq!(envelope["body"], sri(br#"{"n":7}"#));
    let headers: Vec<u8> = [
        "connection",
        "close",
        "content-length",
        "7",
        "x-label",
        "first",
    ]
    .into_iter()
    .flat_map(|text| {
        (text.len() as u64)
            .to_be_bytes()
            .into_iter()
            .chain(text.bytes())
    })
    .collect();
    assert_eq!(envelope["headers"], sri(&headers));
    let body = remote.iter().find(|r| r["template"] == plain).unwrap();
    assert!(body["headers"].is_null());
    assert_eq!(body["body"], sri(br#"{"n":7}"#));
    success(&run(&["--offline"]));
    assert!(
        bytes == fs::read(dir.path().join(REPORT)).unwrap(),
        "cache replay must keep the exact manifest bytes"
    );
    assert_eq!(server.stop().connections, 2);
}

#[test]
fn only_the_envelope_method_records_headers_for_one_url() {
    let server = Server::plain(|request| {
        let body = if request.starts_with("HEAD ") {
            ""
        } else {
            r#"{"n":7}"#
        };
        Some(answer("200 OK", "X-Label: sample\r\n", body))
    });
    let url = http_url(&server, "/same");
    let source = format!("---\ndata:\n  a: {{url: '{url}'}}\n  b: {{url: '{url}', method: HEAD, envelope: true}}\n---\n{{{{a.n}}}} {{{{b.status}}}}\n");
    let dir = project(&[("main.mds", &source)]);
    let out = build(
        dir.path(),
        &[
            "main.mds",
            "--manifest",
            REPORT,
            "--allow-net",
            &http_item(&server),
        ],
    );
    success(&out);
    assert_eq!(server.stop().connections, 2);
    let report = manifest(dir.path());
    let remote = report["variants"]["default"]["outputs"]["main.md"]["remote"]
        .as_array()
        .unwrap();
    assert_eq!(remote.len(), 2);
    assert!(remote.iter().all(|record| record["template"] == url));
    let get = remote
        .iter()
        .find(|record| record["method"] == "GET")
        .unwrap();
    let head = remote
        .iter()
        .find(|record| record["method"] == "HEAD")
        .unwrap();
    assert!(get.get("headers").is_none(), "GET must have no header hash");
    assert!(head["headers"].as_str().unwrap().starts_with("sha256-"));
}

#[test]
fn only_the_final_answer_records_headers_after_a_cross_origin_redirect() {
    let target = Server::plain(|_| Some(answer("200 OK", "X-Label: target\r\n", r#"{"n":7}"#)));
    let location = http_url(&target, "/to");
    let start = Server::plain(move |_| {
        Some(answer(
            "302 Found",
            &format!("Location: {location}\r\n"),
            "",
        ))
    });
    let url = http_url(&start, "/from");
    let source =
        format!("---\ndata:\n  a: {{url: '{url}', envelope: true}}\n---\n{{{{a.status}}}}\n");
    let dir = project(&[("main.mds", &source)]);
    let allow = format!("{},{}", http_item(&start), http_item(&target));
    let out = build(
        dir.path(),
        &["main.mds", "--manifest", REPORT, "--allow-net", &allow],
    );
    success(&out);
    assert_eq!(start.stop().connections, 1);
    assert_eq!(target.stop().connections, 1);
    let report = manifest(dir.path());
    let remote = report["variants"]["default"]["outputs"]["main.md"]["remote"]
        .as_array()
        .unwrap();
    assert_eq!(remote.len(), 2);
    assert!(remote.iter().all(|record| record["template"] == url));
    let hop = remote
        .iter()
        .find(|record| record["status"] == 302)
        .unwrap();
    let final_answer = remote
        .iter()
        .find(|record| record["status"] == 200)
        .unwrap();
    assert!(
        final_answer["headers"]
            .as_str()
            .is_some_and(|hash| hash.starts_with("sha256-")),
        "the final answer must have a header hash"
    );
    assert!(
        hop.get("headers").is_none(),
        "redirect must have no header hash"
    );
}

#[test]
fn remote_digests_stay_unrecorded_after_a_cross_origin_redirect() {
    assert_redirect_records_unrecorded(false);
}

#[test]
fn shared_remote_answer_stays_unrecorded_after_a_cross_origin_redirect() {
    assert_redirect_records_unrecorded(true);
}

fn assert_redirect_records_unrecorded(shared: bool) {
    use net_listener::{assert_no_secret, pki, SECRET, SECRET_VAR};

    let pki = pki();
    let target = Server::tls(&pki, |_| {
        Some(answer("200 OK", "X-Label: target\r\n", r#"{"n":7}"#))
    });
    let target_origin = format!("https://127.0.0.1:{}", target.port);
    let location = format!("{target_origin}/to");
    let start = Server::tls(&pki, move |_| {
        Some(answer(
            "302 Found",
            &format!("Location: {location}\r\n"),
            "",
        ))
    });
    let origin = format!("https://127.0.0.1:{}", start.port);
    let url = format!("{origin}/from");
    let direct = if shared {
        format!("  direct: {{url: '{target_origin}/to', envelope: true}}\n")
    } else {
        String::new()
    };
    let source = format!("---\ndata:\n{direct}  redirected:\n    url: '{url}'\n    envelope: true\n    headers:\n      Authorization: {{secret: TOKEN, prefix: 'Bearer '}}\n---\n{{{{redirected.status}}}}\n");
    let dir = project(&[("main.mds", &source), ("ca.pem", &pki.ca_pem)]);
    let out = command(
        dir.path(),
        &[
            "build",
            "main.mds",
            "--manifest",
            REPORT,
            "--allow-net",
            &format!("{origin},{target_origin}"),
            "--tls-root",
            "ca.pem",
            "--secret",
            &format!("TOKEN=env:{SECRET_VAR}@{origin}"),
        ],
    )
    .env(SECRET_VAR, SECRET)
    .output()
    .unwrap();
    assert_no_secret(&out);
    success(&out);
    let raw = fs::read_to_string(dir.path().join(REPORT)).expect("manifest must exist");
    assert!(!raw.contains(SECRET), "manifest must omit the bound value");
    let start = start.stop();
    let target = target.stop();
    assert_eq!(start.requests.len(), 1);
    assert_eq!(target.requests.len(), 1);
    assert!(
        start.requests[0].contains(SECRET),
        "the first request must carry the bound value"
    );
    assert!(
        !target.requests[0].contains(SECRET),
        "the next origin must not receive the bound value"
    );

    let report = manifest(dir.path());
    let remote = report["variants"]["default"]["outputs"]["main.md"]["remote"]
        .as_array()
        .unwrap();
    assert_eq!(remote.len(), 2);
    assert!(remote.iter().all(|record| record["method"] == "GET"));
    let hop = remote
        .iter()
        .find(|record| record["status"] == 302)
        .unwrap();
    assert!(hop["template"] == url, "unexpected redirect template");
    assert!(
        hop["body"] == "unrecorded",
        "unexpected redirect body record"
    );
    assert!(
        hop.get("headers").is_none(),
        "unexpected redirect header record"
    );
    let answer = remote
        .iter()
        .find(|record| record["status"] == 200)
        .unwrap();
    let expected = if shared {
        format!("{target_origin}/to")
    } else {
        url
    };
    assert!(answer["template"] == expected, "unexpected final template");
    assert!(
        answer["body"] == "unrecorded",
        "unexpected final body record"
    );
    assert!(
        answer["headers"] == "unrecorded",
        "unexpected final header record"
    );
}

#[test]
fn refuses_dash_and_a_config_only_path_for_stdout() {
    let dir = project(&[
        ("main.mds", SOURCE),
        ("mds.json", r#"{"build":{"manifest":{"path":"ship.json"}}}"#),
    ]);
    refused(
        &build(dir.path(), &["main.mds", "--manifest", "-"]),
        "--manifest requires a file path",
    );
    refused(
        &build(dir.path(), &["main.mds", "-o", "-"]),
        "use --manifest",
    );
    assert!(!dir.path().join(REPORT).exists());
    assert!(!dir.path().join("main.md").exists());
}

#[test]
fn refuses_known_collisions_before_compile_and_preserves_files() {
    let dir = project(&[
        ("main.mds", "@invalid\n"),
        ("main.md", "old output"),
        (REPORT, "old manifest"),
        ("vars.json", "{}"),
        ("mds.json", "{}"),
    ]);
    for args in [
        &["--manifest", "main.md"][..],
        &["--manifest", "main.md.map", "--source-map"][..],
        &["--manifest", REPORT, "-o", REPORT][..],
        &["--manifest", "main.mds"][..],
        &["--manifest", "vars.json", "--vars", "vars.json"][..],
        &["--manifest", "mds.json"][..],
    ] {
        refused(
            &build(dir.path(), &[&["main.mds"][..], args].concat()),
            "manifest path conflicts",
        );
    }
    assert_eq!(fs::read(dir.path().join("main.md")).unwrap(), b"old output");
    assert_eq!(fs::read(dir.path().join(REPORT)).unwrap(), b"old manifest");
}

#[test]
fn refuses_a_manifest_at_a_tls_root_path() {
    use net_listener::{assert_no_secret, pki, SECRET};

    let root = format!("# {SECRET}\n{}", pki().ca_pem);
    for (input, conflict) in [
        ("main.mds", "manifest path conflicts with a trust root file"),
        (".", "manifest path conflicts with an input file"),
    ] {
        let dir = project(&[("main.mds", SOURCE), ("ca.pem", &root)]);
        let run = |path| {
            build(
                dir.path(),
                &[
                    input,
                    "--allow-net",
                    "https://example.invalid",
                    "--tls-root",
                    "ca.pem",
                    "--manifest",
                    path,
                ],
            )
        };

        let result = run("ca.pem");
        assert_no_secret(&result);
        refused(&result, conflict);
        assert!(
            fs::read(dir.path().join("ca.pem")).unwrap() == root.as_bytes(),
            "TLS root bytes must not change"
        );
        assert!(!dir.path().join(REPORT).exists());
        assert!(!dir.path().join("main.md").exists());

        let control = run(REPORT);
        assert_no_secret(&control);
        success(&control);
        assert!(dir.path().join(REPORT).is_file());
    }
}

#[test]
fn refuses_forbidden_and_non_relative_config_paths_before_write() {
    let dir = project(&[("main.mds", SOURCE)]);
    let bad_name = format!("ship{}report.json", char::from_u32(0x202e).unwrap());
    refused(
        &build(dir.path(), &["main.mds", "--manifest", &bad_name]),
        "forbidden",
    );
    let absolute = dir.path().join(REPORT);
    for name in ["../ship.json", absolute.to_str().unwrap()] {
        let config = serde_json::json!({"build":{"manifest":{"path":name}}});
        fs::write(dir.path().join("mds.json"), config.to_string()).unwrap();
        refused(&build(dir.path(), &["main.mds"]), "build.manifest.path");
    }
    assert!(!dir.path().join("main.md").exists());
}

#[test]
fn config_manifest_keeps_unrelated_json() {
    let json = r#"{"name":"example","manifest_version":1}"#;
    let dir = project(&[
        ("main.mds", SOURCE),
        (
            "mds.json",
            r#"{"build":{"manifest":{"path":"package.json"}}}"#,
        ),
        ("package.json", json),
    ]);
    let out = build(dir.path(), &["main.mds"]);
    refused(
        &out,
        "the configured manifest target is not a prior MDS manifest",
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("mds::io"));
    assert_eq!(
        fs::read(dir.path().join("package.json")).unwrap(),
        json.as_bytes()
    );
}

#[test]
fn config_manifest_keeps_reports_with_invalid_variant_maps() {
    let config = TWO_VARIANTS.replacen('{', r#"{"build":{"manifest":{"path":"ship.json"}},"#, 1);
    let dir = project(&[("main.mds", SOURCE), ("mds.json", &config)]);
    let args = ["main.mds", "--all-variants", "--out-dir", "dist"];
    success(&build(dir.path(), &args));
    let prior = manifest(dir.path());
    let first = &prior["variants"]["first"];
    let path = dir.path().join(REPORT);

    let mut singleton = prior.clone();
    singleton["variants"] = serde_json::json!({"first": first});
    let mut plain_with_named_variant = singleton.clone();
    plain_with_named_variant["run"]["variants"] = Value::Bool(false);
    let mut invalid_name = singleton.clone();
    invalid_name["variants"] = serde_json::json!({"invalid.name": first});
    let prior_with_count = |count| {
        let mut report = prior.clone();
        report["variants"] = Value::Object(
            (0..count)
                .map(|n| (format!("variant-{n}"), first.clone()))
                .collect(),
        );
        report
    };

    for (invalid, valid) in [
        (plain_with_named_variant, singleton.clone()),
        (invalid_name, singleton),
        (prior_with_count(33), prior_with_count(32)),
    ] {
        let bytes = serde_json::to_vec(&invalid).unwrap();
        fs::write(&path, &bytes).unwrap();
        let out = build(dir.path(), &args);
        refused(
            &out,
            "the configured manifest target is not a prior MDS manifest",
        );
        assert!(String::from_utf8_lossy(&out.stderr).contains("mds::io"));
        assert_eq!(fs::read(&path).unwrap(), bytes);

        fs::write(&path, serde_json::to_vec(&valid).unwrap()).unwrap();
        success(&build(dir.path(), &args));
        assert_ne!(
            valid, prior,
            "the control must start with a different report"
        );
        assert_eq!(manifest(dir.path()), prior);
    }
}

#[test]
fn config_manifest_accepts_only_json_names() {
    let dir = project(&[
        ("main.mds", SOURCE),
        ("mds.json", r#"{"build":{"manifest":{"path":"ship.txt"}}}"#),
    ]);
    let out = build(dir.path(), &["main.mds"]);
    refused(&out, "build.manifest.path must end in .json");
    assert!(String::from_utf8_lossy(&out.stderr).contains("mds::io"));
    assert!(!dir.path().join("ship.txt").exists());
}

#[test]
fn config_manifest_refuses_git_components() {
    let dir = project(&[
        ("main.mds", SOURCE),
        (
            "mds.json",
            r#"{"build":{"manifest":{"path":"sub/.GiT/ship.JSON"}}}"#,
        ),
    ]);
    let out = build(dir.path(), &["."]);
    refused(
        &out,
        "build.manifest.path must not contain a .git component",
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("mds::io"));
    assert!(!dir.path().join("sub").exists());
}

#[cfg(unix)]
#[test]
fn config_manifest_preserves_the_bytes_and_mode_of_an_excluded_file() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = project(&[
        ("main.mds", SOURCE),
        (
            "mds.json",
            r#"{"build":{"manifest":{"path":".git/hooks/pre-push"}}}"#,
        ),
    ]);
    let file = dir.path().join(".git/hooks/pre-push");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, b"fixture\n").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
    let mode = fs::metadata(&file).unwrap().permissions().mode();

    let out = build(dir.path(), &["main.mds"]);
    refused(
        &out,
        "build.manifest.path must not contain a .git component",
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("mds::io"));
    assert_eq!(fs::read(&file).unwrap(), b"fixture\n");
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode(), mode);
}

#[test]
fn config_manifest_keeps_an_oversized_report() {
    use std::io::{self, Read as _};

    let dir = project(&[
        ("main.mds", SOURCE),
        ("mds.json", r#"{"build":{"manifest":{"path":"ship.json"}}}"#),
    ]);
    success(&build(dir.path(), &["main.mds"]));
    let path = dir.path().join(REPORT);
    let mut report = fs::OpenOptions::new().append(true).open(&path).unwrap();
    io::copy(&mut io::repeat(b' ').take(mds::MAX_FILE_SIZE), &mut report).unwrap();
    let size = report.metadata().unwrap().len();
    drop(report);

    refused(
        &build(dir.path(), &["."]),
        "the configured manifest target is not a prior MDS manifest",
    );
    assert_eq!(fs::metadata(path).unwrap().len(), size);
}

#[cfg(unix)]
#[test]
fn manifest_build_keeps_the_file_a_config_link_names() {
    let config = "{}";
    let dir = project(&[("main.mds", SOURCE), ("settings.json", config)]);
    std::os::unix::fs::symlink("settings.json", dir.path().join("mds.json")).unwrap();
    for input in ["main.mds", "."] {
        refused(
            &build(dir.path(), &[input, "--manifest", "settings.json"]),
            "manifest path conflicts with an input file",
        );
        assert_eq!(fs::read(dir.path().join("settings.json")).unwrap(), b"{}");
        assert!(!dir.path().join("main.md").exists());
    }
}

#[test]
fn config_manifest_creates_and_replaces_a_report() {
    let dir = project(&[
        ("main.mds", SOURCE),
        ("mds.json", r#"{"build":{"manifest":{"path":"ship.json"}}}"#),
    ]);
    success(&build(dir.path(), &["main.mds"]));
    let output = |report: Value| report["variants"]["default"]["outputs"]["main.md"].clone();
    let old = output(manifest(dir.path()));
    assert_artifact(&old, SOURCE.as_bytes());

    fs::write(dir.path().join("main.mds"), "Changed\n").unwrap();
    success(&build(dir.path(), &["."]));
    let new = output(manifest(dir.path()));
    assert_artifact(&new, b"Changed\n");
}

#[test]
fn config_manifest_accepts_uppercase_json_in_a_new_folder() {
    let dir = project(&[
        ("main.mds", SOURCE),
        (
            "mds.json",
            r#"{"build":{"manifest":{"path":"reports/ship.JSON"}}}"#,
        ),
    ]);
    success(&build(dir.path(), &["main.mds"]));
    let bytes = fs::read(dir.path().join("reports/ship.JSON")).unwrap();
    let report: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(report["manifest_version"], 1);
}

#[test]
fn typed_manifest_accepts_a_non_json_name_and_replaces_a_file() {
    let dir = project(&[
        ("main.mds", SOURCE),
        ("mds.json", r#"{"build":{"manifest":{"path":"ship.txt"}}}"#),
        ("ship.txt", "old text"),
    ]);
    success(&build(dir.path(), &["main.mds", "--manifest", "ship.txt"]));
    let report: Value =
        serde_json::from_slice(&fs::read(dir.path().join("ship.txt")).unwrap()).unwrap();
    assert_artifact(
        &report["variants"]["default"]["outputs"]["main.md"],
        SOURCE.as_bytes(),
    );
}

#[test]
fn refuses_output_outside_the_base() {
    let dir = project(&[("main.mds", SOURCE)]);
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("out.md");
    refused(
        &build(
            dir.path(),
            &[
                "main.mds",
                "--manifest",
                REPORT,
                "-o",
                file.to_str().unwrap(),
            ],
        ),
        "output is outside the manifest base",
    );
    assert!(!dir.path().join(REPORT).exists());
    assert!(!file.exists());
}

#[test]
fn refuses_a_manifest_read_as_data_before_an_output_write() {
    let dir = project(&[
        (
            "main.mds",
            "---\ndata:\n  report: ./ship.json\n---\n{{report.name}}\n",
        ),
        (REPORT, r#"{"name":"old manifest"}"#),
        ("main.md", "old output"),
    ]);
    refused(
        &build(dir.path(), &["main.mds", "--manifest", REPORT]),
        "manifest path conflicts with a file this compile reads",
    );
    assert_eq!(fs::read(dir.path().join("main.md")).unwrap(), b"old output");
    assert_eq!(
        fs::read(dir.path().join(REPORT)).unwrap(),
        br#"{"name":"old manifest"}"#
    );
    success(&build(
        dir.path(),
        &["main.mds", "--manifest", "other.json"],
    ));
}

#[test]
fn the_next_manifest_replaces_the_previous_output_records() {
    let dir = project(&[("first.mds", SOURCE), ("second.mds", SOURCE)]);
    success(&build(dir.path(), &["first.mds", "--manifest", REPORT]));
    fs::remove_file(dir.path().join("first.mds")).unwrap();
    success(&build(dir.path(), &["second.mds", "--manifest", REPORT]));
    let report = manifest(dir.path());
    let records = &report["variants"]["default"]["outputs"];
    assert_eq!(records.as_object().unwrap().len(), 1);
    assert_eq!(records["second.md"]["entry"], "second.mds");
}

#[test]
fn a_file_change_between_compile_rounds_refuses_the_manifest() {
    let dir = project(&[]);
    let entry = dir.path().join("main.mds");
    let changed = entry.clone();
    let server = Server::plain(move |_| {
        let mut source = fs::read_to_string(&changed).unwrap();
        source.push_str("Changed\n");
        fs::write(&changed, source).unwrap();
        Some(answer("200 OK", "", r#"{"n":7}"#))
    });
    let source = net_listener::entry_module(&http_url(&server, "/answer"));
    let args = ["main.mds", "--allow-net", &http_item(&server)];
    fs::write(&entry, &source).unwrap();
    let result = build(dir.path(), &[&args[..], &["--manifest", REPORT]].concat());
    refused(&result, "a file changed between reads");
    assert!(!dir.path().join(REPORT).exists());
    assert!(!dir.path().join("main.md").exists());
    assert_eq!(server.connections(), 1);
    fs::write(&entry, source).unwrap();
    success(&build(dir.path(), &args));
    assert_eq!(server.stop().connections, 2);
}

#[test]
fn remote_digests_hide_secret_requests_and_answers() {
    use net_listener::{assert_no_secret, pki, SECRET, SECRET_VAR};

    let pki = pki();
    let server = Server::tls(&pki, |request| {
        let headers = if request.starts_with("GET /echo ") {
            format!("X-Label: {SECRET}\r\n")
        } else {
            String::new()
        };
        Some(answer("200 OK", &headers, r#"{"n":7}"#))
    });
    let origin = format!("https://127.0.0.1:{}", server.port);
    let source = format!("---\ndata:\n  a:\n    url: '{origin}/secret'\n    envelope: true\n    headers:\n      Authorization: {{secret: TOKEN, prefix: 'Bearer '}}\n  b: {{url: '{origin}/echo'}}\n  c: {{url: '{origin}/plain'}}\n---\n{{{{a.status}}}} {{{{b.n}}}} {{{{c.n}}}}\n");
    let dir = project(&[("main.mds", &source), ("ca.pem", &pki.ca_pem)]);
    let result = command(
        dir.path(),
        &[
            "build",
            "main.mds",
            "--manifest",
            REPORT,
            "--allow-net",
            &origin,
            "--tls-root",
            "ca.pem",
            "--secret",
            &format!("TOKEN=env:{SECRET_VAR}@{origin}"),
        ],
    )
    .env(SECRET_VAR, SECRET)
    .output()
    .unwrap();
    assert_no_secret(&result);
    success(&result);
    let raw = fs::read_to_string(dir.path().join(REPORT)).expect("manifest must exist");
    assert!(
        !raw.contains(SECRET),
        "manifest must not show the secret value"
    );
    let report = manifest(dir.path());
    let remote = report["variants"]["default"]["outputs"]["main.md"]["remote"]
        .as_array()
        .unwrap();
    for (suffix, expected) in [
        ("/secret", "unrecorded".to_owned()),
        ("/echo", "unrecorded".into()),
        ("/plain", sri(br#"{"n":7}"#)),
    ] {
        let key = format!("{origin}{suffix}");
        let entry = remote
            .iter()
            .find(|entry| entry["template"] == key)
            .expect("record must exist");
        assert!(entry["body"] == expected, "unexpected body record");
        if suffix == "/secret" {
            assert!(entry["headers"] == "unrecorded", "unexpected header record");
        }
    }
    assert_eq!(server.stop().connections, 3);
}

#[test]
fn a_resolved_forbidden_manifest_path_refuses_the_build() {
    let dir = project(&[("main.mds", SOURCE)]);
    let hostile = format!("folder{}name", char::from_u32(0x202e).unwrap());
    fs::create_dir(dir.path().join(&hostile)).unwrap();
    if !common::make_symlink(Path::new(&hostile), &dir.path().join("alias")) {
        return;
    }
    let shown = format!("alias{}ship.json", std::path::MAIN_SEPARATOR);
    let result = command(dir.path(), &["build", "main.mds", "--manifest", &shown])
        .output()
        .unwrap();
    refused(&result, "forbidden");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(net_listener::squash(&stderr).contains(&format!("\"{shown}\"")));
    assert!(!stderr.contains(&hostile));
    assert!(!dir.path().join("main.md").exists());
}

#[test]
fn a_closed_stdout_keeps_the_previous_manifest() {
    let dir = project(&[("main.mds", SOURCE), (REPORT, "previous manifest")]);
    let result = command(
        dir.path(),
        &["build", "main.mds", "-o", "-", "--manifest", REPORT],
    )
    .stdout(common::closed_pipe())
    .output()
    .unwrap();
    success(&result);
    assert_eq!(
        fs::read(dir.path().join(REPORT)).unwrap(),
        b"previous manifest"
    );
}

#[test]
fn final_messages_bytes_over_the_cap_are_not_written() {
    assert_final_messages_bytes_over_the_cap_are_not_written("chat.mds");
}

#[test]
fn directory_final_messages_bytes_over_the_cap_are_not_written() {
    assert_final_messages_bytes_over_the_cap_are_not_written(".");
}

fn assert_final_messages_bytes_over_the_cap_are_not_written(input: &str) {
    let source = format!("@message user:\n{}\n@end\n", "{{chunk}}".repeat(26));
    let vars = serde_json::json!({"chunk": "\"".repeat(1024 * 1024)}).to_string();
    let dir = project(&[
        ("chat.mds", &source),
        ("vars.json", &vars),
        (REPORT, "previous manifest"),
    ]);
    success(&build(dir.path(), &[input, "--vars", "vars.json"]));
    let output = dir.path().join("chat.json");
    assert!(
        fs::metadata(&output).unwrap().len() > 52_428_800,
        "the control must write JSON over the cap"
    );
    fs::remove_file(&output).unwrap();
    let result = build(
        dir.path(),
        &[input, "--vars", "vars.json", "--manifest", REPORT],
    );
    assert_eq!(result.status.code(), Some(3));
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("manifest output exceeds maximum size")
    );
    assert!(!output.exists());
    assert_eq!(
        fs::read(dir.path().join(REPORT)).unwrap(),
        b"previous manifest"
    );
}

#[test]
fn stdin_without_a_manifest_flag_stays_plain() {
    let dir = project(&[
        ("mds.json", r#"{"build":{"manifest":{"path":"m.json"}}}"#),
        ("main.mds", SOURCE),
    ]);
    let manifest_path = dir.path().join("m.json");
    let out = run_with_stdin(&mut command(dir.path(), &["build", "-"]), SOURCE);
    success(&out);
    assert_eq!(out.stdout, SOURCE.as_bytes());
    assert!(!manifest_path.exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    let out = build(dir.path(), &["-", "--manifest"]);
    refused(&out, "a value is required");

    success(&build(dir.path(), &["main.mds"]));
    assert!(manifest_path.is_file());
}
