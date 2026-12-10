//! Variant selection, output routes, variable layers, and repeated effect grants.

mod common;
#[allow(dead_code)] // Each integration target uses a subset of this shared harness.
mod net_listener;

use net_listener::{
    cache_command, cached_module, command, effect_module, http_item, http_url, project, squash,
    stderr_of, Server, RENDERED,
};
use std::fs;
use std::path::Path;
use std::process::Output;

const CONFIG: &str =
    r#"{"variants":{"first":{"vars":{"name":"one"}},"second":{"vars":{"name":"two"}}}}"#;
const TEMPLATE: &str = "{{name}}\n";

fn run(dir: &Path, args: &[&str]) -> Output {
    command(dir, args).output().unwrap()
}

fn assert_code(out: &Output, code: i32) {
    assert_eq!(out.status.code(), Some(code), "{}", stderr_of(out));
}

fn assert_output(dir: &Path, name: &str, expected: &str) {
    assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), expected);
}

#[test]
fn all_variants_build_below_the_configured_output_dir() {
    let config = CONFIG.replacen('{', r#"{"build":{"output_dir":"dist"},"#, 1);
    let dir = project(&[("mds.json", &config), ("main.mds", TEMPLATE)]);
    fs::create_dir_all(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("dist/skip.mds"), "{{undefined}}").unwrap();
    let out = run(dir.path(), &["build", ".", "--all-variants"]);
    assert_code(&out, 0);
    assert_output(dir.path(), "dist/first/main.md", "one\n");
    assert_output(dir.path(), "dist/second/main.md", "two\n");
    assert!(!dir.path().join("dist/main.md").exists());
}

#[test]
fn repeatable_flags_build_each_selected_variant_below_the_cli_output_dir() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", TEMPLATE)]);
    let out = run(
        dir.path(),
        &[
            "build",
            "main.mds",
            "--variant",
            "second",
            "--variant",
            "first",
            "--out-dir",
            "dist",
        ],
    );
    assert_code(&out, 0);
    assert_output(dir.path(), "dist/first/main.md", "one\n");
    assert_output(dir.path(), "dist/second/main.md", "two\n");
}

#[test]
fn multiple_variants_require_a_directory_and_refuse_an_explicit_file() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", "{{undefined}}")]);
    for (flags, message) in [
        (
            &[][..],
            "multiple variants require --out-dir or build.output_dir",
        ),
        (
            &["-o", "output.md"][..],
            "multiple variants do not support -o/--output",
        ),
    ] {
        let mut args = vec!["build", "main.mds", "--all-variants"];
        args.extend_from_slice(flags);
        let out = run(dir.path(), &args);
        assert_code(&out, 2);
        assert!(squash(&stderr_of(&out)).contains(&squash(message)));
    }
    for path in ["dist", "output.md", "main.md", "first", "second"] {
        assert!(!dir.path().join(path).exists());
    }
}

#[test]
fn variant_values_override_the_file_and_each_flag_overrides_the_variant() {
    let config =
        r#"{"variants":{"first":{"vars":{"name":"variant","set":"variant","text":["variant"]}}}}"#;
    let dir = project(&[
        ("mds.json", config),
        ("vars.json", r#"{"name":"file","set":"file","text":"file"}"#),
        ("main.mds", "{{name}} {{set}} {{text}}\n"),
    ]);
    let out = run(
        dir.path(),
        &[
            "build",
            "main.mds",
            "--variant",
            "first",
            "--vars",
            "vars.json",
            "--set",
            "set=20",
            "--set",
            "text=30",
            "--set-string",
            "text=[bad json]",
        ],
    );
    assert_code(&out, 0);
    assert_output(dir.path(), "first/main.md", "variant 20 [bad json]\n");
}

#[test]
fn plain_build_uses_the_base_output_and_ignores_variant_values() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", TEMPLATE)]);
    let out = run(dir.path(), &["build", "main.mds", "--set", "name=plain"]);
    assert_code(&out, 0);
    assert_output(dir.path(), "main.md", "plain\n");
    assert!(!dir.path().join("first").exists());
    assert!(!dir.path().join("second").exists());
}

#[test]
fn stdin_and_unknown_variant_names_fail_before_any_compile() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", "{{undefined}}")]);
    let hostile = format!("missing{}name", char::from(0x1b));
    for (input, name, message) in [
        ("-", "first", "variant builds do not support stdin"),
        ("main.mds", hostile.as_str(), "unknown variant"),
    ] {
        let out = command(dir.path(), &["build", input, "--variant", name])
            .output()
            .unwrap();
        assert_code(&out, 2);
        let stderr = stderr_of(&out);
        assert!(squash(&stderr).contains(&squash(message)));
        assert!(!stderr.contains(&hostile));
        if input != "-" {
            assert!(stderr.contains("missing"));
        }
    }
}

#[test]
fn all_variants_needs_at_least_one_variant() {
    let dir = project(&[("mds.json", "{}"), ("main.mds", "{{undefined}}")]);
    let out = run(dir.path(), &["build", "main.mds", "--all-variants"]);
    assert_code(&out, 2);
    assert!(squash(&stderr_of(&out)).contains(&squash("no variants are defined in mds.json")));
}

#[test]
fn variant_flags_refuse_manifest_and_lock_modes_before_any_compile() {
    let config = CONFIG.replacen('{', r#"{"build":{"manifest":{"path":"lock.json"}},"#, 1);
    let dir = project(&[
        ("mds.json", CONFIG),
        ("main.mds", "{{undefined}}"),
        ("lock.json", "old"),
    ]);
    for (flags, raw_config) in [
        (
            &["--variant", "first", "--manifest", "lock.json"][..],
            CONFIG,
        ),
        (&["--all-variants", "--locked"][..], CONFIG),
        (&["--all-variants"][..], config.as_str()),
    ] {
        fs::write(dir.path().join("mds.json"), raw_config).unwrap();
        let mut args = vec!["build", "main.mds", "--out-dir", "dist"];
        args.extend_from_slice(flags);
        let out = run(dir.path(), &args);
        assert_code(&out, 2);
        assert!(squash(&stderr_of(&out)).contains(&squash(
            "variant builds do not support manifests or --locked"
        )));
        assert_output(dir.path(), "lock.json", "old");
        assert!(!dir.path().join("dist").exists());
    }
}

#[test]
fn all_variants_share_one_effect_send_and_need_the_separate_grant() {
    let server = Server::ok();
    let module = effect_module(&http_url(&server, "/u"), "POST", "{note: fixed}");
    let dir = project(&[("mds.json", CONFIG), ("main.mds", &module)]);
    let item = http_item(&server);
    let args = [
        "build",
        "main.mds",
        "--out-dir",
        "dist",
        "--all-variants",
        "--allow-net",
        &item,
        "--allow-methods=POST",
    ];
    let out = run(dir.path(), &args);
    assert_code(&out, 2);
    assert!(squash(&stderr_of(&out)).contains(&squash(
        "an effect method in a repeated build needs its separate grant"
    )));
    assert_eq!(server.connections(), 0);
    let out = command(dir.path(), &args)
        .arg("--allow-repeated-methods")
        .output()
        .unwrap();
    assert_code(&out, 0);
    assert_output(dir.path(), "dist/first/main.md", RENDERED);
    assert_output(dir.path(), "dist/second/main.md", RENDERED);
    assert_eq!(server.connections(), 1);
}

#[test]
fn a_budget_breach_discards_its_cache_response_and_the_next_variant_can_store_it() {
    let server = Server::ok();
    let source = format!("{}{{{{name}}}}\n", cached_module(&server));
    let config = r#"{"build":{"token_budget":2},"variants":{
        "large":{"vars":{"name":"more than eight bytes"}},"small":{"vars":{"name":"ok"}}}}"#;
    let dir = project(&[("mds.json", config), ("main.mds", &source)]);
    let home = tempfile::tempdir().unwrap();
    let item = http_item(&server);
    let args = [
        "build",
        "main.mds",
        "--cache",
        "--allow-net",
        &item,
        "--out-dir",
        "dist",
    ];
    let cached = |flags: &[&str]| {
        cache_command(dir.path(), home.path(), &args)
            .args(flags)
            .output()
            .unwrap()
    };

    let out = cached(&["--variant", "large", "--variant", "small"]);
    assert_code(&out, 5);
    assert!(!dir.path().join("dist/large/main.md").exists());
    assert_output(dir.path(), "dist/small/main.md", "1\nok\n");
    assert_eq!(
        server.connections(),
        2,
        "the breach must discard its response"
    );
    assert_code(&cached(&["--variant", "small", "--offline"]), 0);
}

#[cfg(unix)]
#[test]
fn a_variant_folder_cannot_redirect_a_write_outside_the_output_base() {
    let dir = project(&[
        ("mds.json", CONFIG),
        ("main.mds", TEMPLATE),
        ("main.md", "old"),
    ]);
    let dist = dir.path().join("dist");
    fs::create_dir(&dist).unwrap();
    std::os::unix::fs::symlink(dir.path(), dist.join("first")).unwrap();
    for input in ["main.mds", "."] {
        let out = run(
            dir.path(),
            &["build", input, "--variant", "first", "--out-dir", "dist"],
        );
        assert_code(&out, 2);
        assert_output(dir.path(), "main.md", "old");
    }
}
