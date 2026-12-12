//! Variant diffs use build inputs without writes or network sends.

mod common;
#[allow(dead_code)] // Each integration target uses a subset of this shared harness.
mod net_listener;

use net_listener::{
    assert_fails, cache_command, cached_module, code_and_stdout, command, http_item, project,
    squash, stderr_of, Server,
};
use std::fs;
use std::path::Path;
use std::process::Output;

const VARIANTS: &[&str] = &["--variant", "first", "--variant", "second"];
const CONFIG: &str = r#"{
    "variants": {
        "first": {"vars": {"name": "one", "count": 1, "text": false}},
        "second": {"vars": {"name": "two", "count": 2, "text": true}}
    }
}"#;

fn diff(dir: &Path, entry: &str, flags: &[&str]) -> Output {
    cache_command(dir, dir, &["diff", entry])
        .args(VARIANTS)
        .args(flags)
        .output()
        .unwrap()
}

#[test]
fn variant_diff_reads_a_page_without_writing_outputs() {
    let page = "---\ntype: Rule\ntitle: Page title\n---\n";
    let dir = project(&[
        ("mds.json", CONFIG),
        (
            "main.mds",
            "@import \"./rule.md\" as rule\n{{rule.meta.title}} {{name}}\n",
        ),
        ("rule.md", page),
    ]);
    let out = diff(dir.path(), "main.mds", &[]);
    let (code, patch) = code_and_stdout(&out);
    assert_eq!(code, Some(4), "{}", stderr_of(&out));
    assert!(patch.contains("-Page title one\n+Page title two\n"));
    assert_eq!(
        fs::read_to_string(dir.path().join("rule.md")).unwrap(),
        page
    );
    assert!(!dir.path().join("main.md").exists());
}

#[cfg(debug_assertions)]
#[test]
fn variant_diff_refuses_a_page_first_named_after_admission() {
    let dir = project(&[
        ("mds.json", CONFIG),
        ("main.mds", "{{name}}\n"),
        ("rule.md", "---\ntype: Rule\n---\n"),
    ]);
    let root = dir.path();
    let source = "@import \"./rule.md\" as rule\n{{rule.id}} {{name}}\n";
    let out =
        common::run_after_admission(command(root, &["diff", "main.mds"]).args(VARIANTS), || {
            fs::write(root.join("main.mds"), source).unwrap();
        });
    assert_eq!(code_and_stdout(&out), (Some(2), String::new()));
    let stderr = stderr_of(&out);
    assert!(
        stderr.contains("mds::io") && stderr.contains("rule.md"),
        "{stderr}"
    );
    assert_eq!(diff(root, "main.mds", &[]).status.code(), Some(4));
}

#[test]
fn changed_outputs_print_a_labeled_diff_in_flag_order_without_writes() {
    let source = "{{name}} {{count}} {{text}}\n";
    let config = CONFIG.replacen(
        '{',
        r#"{"build":{"output_dir":"dist","manifest":{"path":"manifest.json"}},"#,
        1,
    );
    let dir = project(&[
        ("main.mds", source),
        ("mds.json", &config),
        ("vars.json", r#"{"name":"file","count":0,"text":"file"}"#),
    ]);
    let args = [
        "diff",
        "main.mds",
        "--variant",
        "second",
        "--variant",
        "first",
        "--vars",
        "vars.json",
        "--set",
        "count=20",
        "--set-string",
        "text=[literal]",
    ];
    let out = command(dir.path(), &args).output().unwrap();
    let patch = "--- main.mds (second)\n+++ main.mds (first)\n@@ -1 +1 @@\n-two 20 [literal]\n+one 20 [literal]\n";
    assert_eq!(code_and_stdout(&out), (Some(4), patch.into()));
    assert!(stderr_of(&out).contains("Differences: main.mds"));
    assert_eq!(
        fs::read_to_string(dir.path().join("main.mds")).unwrap(),
        source
    );
    for path in ["dist", "manifest.json", "main.md", "first", "second"] {
        assert!(!dir.path().join(path).exists(), "unexpected write: {path}");
    }

    let out = command(dir.path(), &args).arg("-q").output().unwrap();
    assert_eq!(code_and_stdout(&out), (Some(4), patch.into()));
    assert!(out.stderr.is_empty(), "quiet mode must suppress status");
}

#[test]
fn diff_rejects_a_key_in_both_flags_before_compile_or_write() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", "{{undefined}}")]);
    let out = diff(
        dir.path(),
        "main.mds",
        &["--set", "name=20", "--set-string", "name=text"],
    );

    assert_eq!(code_and_stdout(&out), (Some(1), String::new()));
    let stderr = stderr_of(&out);
    assert!(stderr.contains("mds::var_conflict"), "{stderr}");
    assert!(squash(&stderr).contains(&squash(
        "variable 'name' is set by both --set and --set-string; use only one"
    )));
    assert!(!stderr.contains("mds::undefined_var"), "{stderr}");
    assert!(!dir.path().join("main.md").exists());
}

#[test]
fn equal_outputs_exit_zero_without_a_patch() {
    let source = "@if count == 1:\n@# Variant note {{missing}}\n{{name}}\n@else:\n{{name}}\n@end\n";
    let dir = project(&[("mds.json", CONFIG), ("main.mds", source)]);

    let equal = diff(dir.path(), "main.mds", &["--set", "name=same"]);
    assert_eq!(equal.status.code(), Some(0));
    assert!(
        equal.stdout.is_empty(),
        "equal outputs must not print a patch"
    );
    assert!(stderr_of(&equal).contains("No differences: main.mds"));

    let different = diff(dir.path(), "main.mds", &[]);
    assert_eq!(different.status.code(), Some(4));
    assert!(
        different.stdout
            == b"--- main.mds (first)\n+++ main.mds (second)\n@@ -1 +1 @@\n-one\n+two\n",
        "only the rendered name must differ without the override"
    );
}

#[test]
fn exactly_two_variant_flags_are_required() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", "{{name}}\n")]);
    let no_flags = command(dir.path(), &["diff", "main.mds"]).output().unwrap();
    assert_eq!(code_and_stdout(&no_flags), (Some(2), String::new()));
    assert!(stderr_of(&no_flags).contains("--variant"));

    for flags in [
        &["--variant", "first"][..],
        &[
            "--variant",
            "first",
            "--variant",
            "second",
            "--variant",
            "first",
        ][..],
    ] {
        let out = command(dir.path(), &["diff", "main.mds"])
            .args(flags)
            .output()
            .unwrap();
        assert_fails(
            &out,
            "mds::invalid_options",
            "diff requires exactly two --variant flags",
        );
    }
}

#[test]
fn diff_rejects_stdin_and_directories() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", "{{name}}\n")]);
    fs::create_dir(dir.path().join("dir.mds")).unwrap();
    for entry in ["-", "dir.mds"] {
        let out = diff(dir.path(), entry, &[]);
        assert_fails(&out, "mds::invalid_options", "diff requires a file entry");
    }
}

#[test]
fn a_compile_error_does_not_print_a_patch() {
    let dir = project(&[
        ("mds.json", CONFIG),
        (
            "main.mds",
            "@if count == 2:\n{{undefined}}\n@end\n{{name}}\n",
        ),
    ]);
    let out = diff(dir.path(), "main.mds", &["-q"]);
    assert_eq!(code_and_stdout(&out), (Some(1), String::new()));
    assert!(stderr_of(&out).contains("undefined"));
}

#[test]
fn two_failed_compiles_return_the_higher_exit_code_in_either_order() {
    let config = r#"{"variants":{"file":{"vars":{"u":{"n":1}}},"url":{"vars":{}}}}"#;
    let source = "---\ndata:\n  u: 'https://example.invalid/data'\n---\n{{u.n}} {{missing}}\n";
    let dir = project(&[("mds.json", config), ("main.mds", source)]);
    for (first, second) in [("url", "file"), ("file", "url")] {
        let out = command(
            dir.path(),
            &["diff", "main.mds", "--variant", first, "--variant", second],
        )
        .output()
        .unwrap();
        assert_eq!(code_and_stdout(&out), (Some(2), String::new()));
        let stderr = stderr_of(&out);
        assert!(stderr.contains("mds::network_denied"));
        assert!(stderr.contains("mds::undefined_var"));
    }
}

#[test]
fn clap_refuses_flags_that_grant_network_sends() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", "{{name}}\n")]);
    for (flag, value) in [("--allow-net", "example.test"), ("--allow-methods", "POST")] {
        let out = diff(dir.path(), "main.mds", &[flag, value]);
        assert_eq!(code_and_stdout(&out), (Some(2), String::new()));
        assert!(stderr_of(&out).contains(&format!("unexpected argument '{flag}'")));
    }
}

#[test]
fn a_cache_miss_refuses_the_url_without_a_connection() {
    let server = Server::ok();
    let dir = project(&[("mds.json", CONFIG), ("main.mds", &cached_module(&server))]);
    let out = diff(
        dir.path(),
        "main.mds",
        &["--from-cache", &http_item(&server), "--cache-dir", "cache"],
    );
    assert_eq!(server.stop().connections, 0);
    assert_fails(&out, "mds::io", "a request has no fresh cache entry");
    assert!(!dir.path().join("cache").exists());
}

#[test]
fn offline_diff_refuses_a_secret_header_without_a_connection() {
    let server = Server::ok();
    let origin = format!("https://127.0.0.1:{}", server.port);
    let source = format!("---\ndata:\n  u:\n    url: '{origin}/u'\n    cache: forever\n    headers:\n      Authorization: {{secret: TOKEN, prefix: 'Bearer '}}\n---\n{{{{u.n}}}}\n");
    let dir = project(&[("mds.json", CONFIG), ("main.mds", &source)]);
    let out = diff(dir.path(), "main.mds", &["--from-cache", &origin]);
    assert_eq!(server.stop().connections, 0);
    assert_fails(
        &out,
        "mds::network_denied",
        "the host gives no secret of this name",
    );
}

#[test]
fn a_cache_hit_supplies_both_variants_without_a_new_connection() {
    let server = Server::ok();
    let source = cached_module(&server) + "{{name}}\n";
    let dir = project(&[("mds.json", CONFIG), ("main.mds", &source)]);
    let origin = http_item(&server);
    // Seed a real response and prove that the listener sees a request.
    let seed = cache_command(
        dir.path(),
        dir.path(),
        &[
            "build",
            "main.mds",
            "-o",
            "-",
            "--set",
            "name=seed",
            "--allow-net",
            &origin,
            "--cache",
            "--cache-dir",
            "cache",
        ],
    )
    .output()
    .unwrap();
    assert_eq!(code_and_stdout(&seed), (Some(0), "1\nseed\n".into()));
    assert_eq!(server.connections(), 1);

    let out = diff(
        dir.path(),
        "main.mds",
        &["--from-cache", &origin, "--cache-dir", "cache"],
    );
    assert_eq!(server.stop().connections, 1);
    assert_eq!(
        code_and_stdout(&out),
        (
            Some(4),
            "--- main.mds (first)\n+++ main.mds (second)\n@@ -1,2 +1,2 @@\n 1\n-one\n+two\n".into()
        )
    );
}
