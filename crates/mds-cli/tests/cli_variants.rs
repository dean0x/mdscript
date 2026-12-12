//! Variant selection, output routes, variable layers, and repeated effect grants.

mod common;
#[allow(dead_code)] // Each integration target uses a subset of this shared harness.
mod net_listener;

use base64::{engine::general_purpose::STANDARD, Engine};
use net_listener::{
    cache_command, cached_module, command, effect_module, http_item, http_url, project, squash,
    stderr_of, Server, RENDERED,
};
use std::fs;
use std::path::Path;
use std::process::Output;

const CONFIG: &str =
    r#"{"variants":{"first":{"vars":{"name":"one"}},"second":{"vars":{"name":"two"}}}}"#;
const ONE_VARIANT: &str = r#"{"variants":{"first":{"vars":{"name":"one"}}}}"#;
const TEMPLATE: &str = "{{name}}\n";

fn run(dir: &Path, args: &[&str]) -> Output {
    command(dir, args).output().unwrap()
}

fn assert_code(out: &Output, code: i32) {
    assert_eq!(out.status.code(), Some(code), "{}", stderr_of(out));
}

fn assert_invalid_options(out: &Output, message: &str) {
    assert_code(out, 2);
    let stderr = stderr_of(out);
    assert!(stderr.contains("mds::invalid_options"), "{stderr}");
    assert!(squash(&stderr).contains(&squash(message)), "{stderr}");
}

fn assert_output(dir: &Path, name: &str, expected: &str) {
    assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), expected);
}

#[test]
fn a_later_variant_page_target_stops_every_directory_write() {
    let page = "---\ntype: Rule\n---\nKeep this page.\n";
    let dir = project(&[
        (
            "mds.json",
            r#"{"variants":{"first":{"vars":{}},"second":{"vars":{}}}}"#,
        ),
        (
            "a.mds",
            "@import \"./dist/second/a.md\" as rule\n{{rule.body}}\n",
        ),
    ]);
    fs::create_dir_all(dir.path().join("dist/second")).unwrap();
    fs::write(dir.path().join("dist/second/a.md"), page).unwrap();
    let out = run(
        dir.path(),
        &["build", ".", "--all-variants", "--out-dir", "dist"],
    );
    assert_code(&out, 2);
    assert_eq!(
        fs::read_to_string(dir.path().join("dist/second/a.md")).unwrap(),
        page
    );
    assert!(!dir.path().join("dist/first").exists());
}

#[test]
fn multiple_directory_variants_keep_a_module_read_by_the_run() {
    let module = "---\ntype: mds\n---\nOld module.\n";
    let dir = project(&[
        ("mds.json", CONFIG),
        ("a.mds", "---\ntype: mds\n---\nNew module.\n"),
        ("b.mds", "@import \"./dist/second/a.md\" as a\n@include a\n"),
    ]);
    fs::create_dir_all(dir.path().join("dist/second")).unwrap();
    fs::write(dir.path().join("dist/second/a.md"), module).unwrap();
    let args = ["build", ".", "--all-variants", "--out-dir", "dist"];
    let out = run(dir.path(), &args);
    assert_code(&out, 2);
    let stderr = stderr_of(&out);
    assert!(
        squash(&stderr).contains(&squash(
            "multiple directory variants cannot replace a module read by the run"
        )),
        "{stderr}"
    );
    assert_output(dir.path(), "dist/second/a.md", module);
    assert!(!dir.path().join("dist/first").exists());
    assert!(!dir.path().join("dist/second/b.md").exists());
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
fn relative_directory_variant_build_skips_subfolders_of_its_nested_out_dir() {
    let dir = project(&[("mds.json", CONFIG)]);
    let dist = dir.path().join("src/dist");
    fs::create_dir_all(dist.join("first")).unwrap();
    fs::write(dir.path().join("src/main.mds"), TEMPLATE).unwrap();
    fs::write(dist.join("first/skip.mds"), TEMPLATE).unwrap();
    let out = run(
        dir.path(),
        &["build", "src", "--all-variants", "--out-dir", "src/dist"],
    );

    assert_code(&out, 0);
    for (variant, body) in [("first", "one\n"), ("second", "two\n")] {
        assert_output(&dist, &format!("{variant}/main.md"), body);
        assert!(!dist.join(variant).join("dist").exists());
    }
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
fn build_refuses_more_than_32_variant_flags_before_any_write() {
    let dir = project(&[("mds.json", ONE_VARIANT), ("main.mds", TEMPLATE)]);
    let mut args = vec!["build", "main.mds", "--out-dir", "dist"];
    // Each name exists. The cap counts flags before it removes duplicate names.
    args.extend((0..33).flat_map(|_| ["--variant", "first"]));

    let out = run(dir.path(), &args);
    assert_invalid_options(&out, "select at most 32 variants");
    assert!(out.stdout.is_empty());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);

    let control = run(dir.path(), &args[..args.len() - 2]);
    assert_code(&control, 0);
    assert_output(dir.path(), "dist/first/main.md", "one\n");
}

#[test]
fn duplicate_variant_flags_accept_one_explicit_output_file() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", TEMPLATE)]);
    let out = run(
        dir.path(),
        &[
            "build",
            "main.mds",
            "--variant",
            "first",
            "--variant",
            "first",
            "-o",
            "out.md",
        ],
    );
    assert_code(&out, 0);
    assert_output(dir.path(), "out.md", "one\n");
    assert_eq!(stderr_of(&out).matches("Compiled to ").count(), 1);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
}

#[test]
fn one_variant_accepts_an_explicit_output_file() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", TEMPLATE)]);
    let out = run(
        dir.path(),
        &[
            "build",
            "main.mds",
            "--variant",
            "first",
            "-o",
            "release.md",
        ],
    );
    assert_code(&out, 0);
    assert_output(dir.path(), "release.md", "one\n");
    assert!(!dir.path().join("first").exists());
}

#[test]
fn one_variant_accepts_stdout_for_a_file_input() {
    let dir = project(&[("mds.json", ONE_VARIANT), ("main.mds", TEMPLATE)]);
    let out = run(
        dir.path(),
        &["build", "main.mds", "--all-variants", "-o", "-"],
    );
    assert_code(&out, 0);
    assert_eq!(out.stdout, b"one\n");
    assert!(!dir.path().join("first").exists());
}

#[test]
fn one_variant_refuses_an_implicit_output_folder() {
    for (input, message) in [
        (
            "src/a.mds",
            "variant builds need --out-dir <folder>, -o <file>, or build.output_dir",
        ),
        (
            "src",
            "variant builds need --out-dir <folder> or build.output_dir",
        ),
    ] {
        let dir = project(&[("mds.json", ONE_VARIANT)]);
        let root = dir.path();
        fs::create_dir_all(root.join("src/first")).unwrap();
        fs::write(root.join("src/a.mds"), TEMPLATE).unwrap();
        let notes = root.join("src/first/a.md");
        fs::write(&notes, b"Handwritten notes\r\n").unwrap();

        for selection in [&["--variant", "first"][..], &["--all-variants"][..]] {
            let out = command(root, &["build", input])
                .args(selection)
                .output()
                .unwrap();
            assert_invalid_options(&out, message);
            assert!(out.stdout.is_empty());
            assert_eq!(fs::read(&notes).unwrap(), b"Handwritten notes\r\n");
            for (path, count) in [(".", 3), ("src", 2), ("src/first", 1)] {
                assert_eq!(
                    fs::read_dir(root.join(path)).unwrap().count(),
                    count,
                    "{path}"
                );
            }
        }

        let out = run(
            root,
            &["build", input, "--variant", "first", "--out-dir", "dist"],
        );
        assert_code(&out, 0);
        assert_output(root, "dist/first/a.md", "one\n");
        assert_eq!(fs::read(&notes).unwrap(), b"Handwritten notes\r\n");
    }
}

#[test]
fn missing_variant_output_folder_is_refused_before_compile() {
    let dir = project(&[("mds.json", ONE_VARIANT), ("main.mds", "{{undefined}}")]);
    for (input, message) in [
        (
            "main.mds",
            "variant builds need --out-dir <folder>, -o <file>, or build.output_dir",
        ),
        (
            ".",
            "variant builds need --out-dir <folder> or build.output_dir",
        ),
    ] {
        let out = run(dir.path(), &["build", input, "--all-variants"]);
        assert_invalid_options(&out, message);
        assert!(!stderr_of(&out).contains("mds::undefined_var"));
        assert!(!dir.path().join("first").exists());
    }
}

#[test]
fn variant_directory_build_refuses_an_explicit_output_file() {
    let dir = project(&[("mds.json", ONE_VARIANT), ("main.mds", "{{undefined}}")]);
    for selection in [&["--variant", "first"][..], &["--all-variants"][..]] {
        let out = command(dir.path(), &["build", ".", "-o", "out.md"])
            .args(selection)
            .output()
            .unwrap();
        assert_invalid_options(
            &out,
            "build directory mode does not support -o/--output; use --out-dir to specify an output directory",
        );
        for path in ["out.md", "first", "dist"] {
            assert!(!dir.path().join(path).exists());
        }
    }
}

#[test]
fn multiple_variants_require_a_directory_and_refuse_an_explicit_file() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", "{{undefined}}")]);
    for (flags, message) in [
        (
            &[][..],
            "variant builds need --out-dir <folder> or build.output_dir",
        ),
        (
            &["-o", "output.md"][..],
            "multiple variants do not support -o/--output",
        ),
    ] {
        let mut args = vec!["build", "main.mds", "--all-variants"];
        args.extend_from_slice(flags);
        let out = run(dir.path(), &args);
        assert_invalid_options(&out, message);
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
            "--set-string",
            "text=[bad json]",
            "--out-dir",
            "dist",
        ],
    );
    assert_code(&out, 0);
    assert_output(dir.path(), "dist/first/main.md", "variant 20 [bad json]\n");
}

#[test]
fn variant_build_rejects_a_key_in_both_flags_before_compile_or_write() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", "{{undefined}}")]);
    for variant_flags in [
        &["--variant", "first"][..],
        &["--all-variants", "--manifest", "manifest.json"][..],
    ] {
        let out = command(
            dir.path(),
            &[
                "build",
                "main.mds",
                "--out-dir",
                "dist",
                "--set",
                "name=20",
                "--set-string",
                "name=text",
            ],
        )
        .args(variant_flags)
        .output()
        .unwrap();

        assert_code(&out, 1);
        let stderr = stderr_of(&out);
        assert!(stderr.contains("mds::var_conflict"), "{stderr}");
        assert!(squash(&stderr).contains(&squash(
            "variable 'name' is set by both --set and --set-string; use only one"
        )));
        assert!(!stderr.contains("mds::undefined_var"), "{stderr}");
        assert!(!dir.path().join("dist").exists());
        assert!(!dir.path().join("manifest.json").exists());
    }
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
fn named_variants_refuse_manifest_and_lock_modes_before_any_compile() {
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
        (&["--variant", "first", "--locked"][..], config.as_str()),
        (&["--variant", "first"][..], config.as_str()),
    ] {
        fs::write(dir.path().join("mds.json"), raw_config).unwrap();
        let mut args = vec!["build", "main.mds", "--out-dir", "dist"];
        args.extend_from_slice(flags);
        let out = run(dir.path(), &args);
        assert_code(&out, 2);
        assert!(squash(&stderr_of(&out)).contains(&squash(
            "variant builds require --all-variants with a manifest or --locked"
        )));
        assert_output(dir.path(), "lock.json", "old");
        assert!(!dir.path().join("dist").exists());
    }
}

fn manifest_bytes(dir: &Path) -> Vec<u8> {
    fs::read(dir.join("lock.json")).unwrap()
}

#[test]
fn variant_manifests_record_pages_and_the_lock_compares_them() {
    for input in [".", "main.mds"] {
        let dir = project(&[
            ("mds.json", CONFIG),
            (
                "main.mds",
                "@import \"./rule.md\" as rule\n{{rule.id}} {{name}}\n",
            ),
            ("rule.md", "---\ntype: Rule\nstatus: stable\n---\n"),
        ]);
        let path = dir.path();
        let args = [
            "build",
            input,
            "--all-variants",
            "--out-dir",
            "dist",
            "--manifest",
            "lock.json",
        ];
        assert_code(&run(path, &args), 0);
        let mut doc: serde_json::Value = serde_json::from_slice(&manifest_bytes(path)).unwrap();
        for name in ["first", "second"] {
            let output = &doc["variants"][name]["outputs"][format!("dist/{name}/main.md")];
            assert_eq!(
                output["pages"]["rule.md"],
                serde_json::json!({"id":"rule", "type":"Rule", "status":"stable"})
            );
        }
        let locked = [&args[..], &["--locked"]].concat();
        assert_code(&run(path, &locked), 0);
        doc["variants"]["second"]["outputs"]["dist/second/main.md"]["pages"]["rule.md"]["status"] =
            serde_json::json!("draft");
        let recorded = serde_json::to_vec(&doc).unwrap();
        fs::write(path.join("lock.json"), &recorded).unwrap();
        let out = run(path, &locked);
        assert_code(&out, 4);
        let stderr = stderr_of(&out);
        assert!(
            stderr.contains("pages") && stderr.contains("rule.md") && stderr.contains("status"),
            "{stderr}"
        );
        assert_eq!(manifest_bytes(path), recorded);
    }
}

#[test]
fn all_variants_record_each_output_and_refresh_the_configured_manifest() {
    let config = CONFIG.replacen('{', r#"{"build":{"manifest":{"path":"lock.json"}},"#, 1);
    for (input, manifest_flags) in [
        ("main.mds", &["--manifest", "lock.json"][..]),
        (".", &[][..]),
    ] {
        let dir = project(&[("mds.json", &config), ("main.mds", TEMPLATE)]);
        let mut args = vec!["build", input, "--all-variants", "--out-dir", "dist"];
        args.extend_from_slice(manifest_flags);
        assert_code(&run(dir.path(), &args), 0);
        let bytes = manifest_bytes(dir.path());
        let doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(doc["manifest_version"], 1);
        assert_eq!(doc["run"]["variants"], true);
        assert_eq!(doc["variants"].as_object().unwrap().len(), 2);
        for (name, content) in [("first", "one\n"), ("second", "two\n")] {
            let key = format!("dist/{name}/main.md");
            assert_output(dir.path(), &key, content);
            assert_eq!(doc["variants"][name]["outputs"][&key]["entry"], "main.mds");
        }
        assert_code(&run(dir.path(), &args), 0);
        assert_eq!(manifest_bytes(dir.path()), bytes);
        args.push("--locked");
        assert_code(&run(dir.path(), &args), 0);
    }
}

#[test]
fn a_flag_override_is_hidden_but_an_unoverridden_variant_value_is_clear() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", TEMPLATE)]);
    let args = [
        "build",
        "main.mds",
        "--all-variants",
        "--out-dir",
        "dist",
        "--manifest",
        "lock.json",
    ];
    let marker = "variant-flag-privacy-control";
    let out = command(dir.path(), &args)
        .args(["--set", &format!("name={marker}")])
        .output()
        .unwrap();
    assert!(
        !stderr_of(&out).contains(marker),
        "stderr must omit the flag value"
    );
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains(marker),
        "stdout must omit the flag value"
    );
    assert_eq!(out.status.code(), Some(0));
    let bytes = manifest_bytes(dir.path());
    assert!(
        !String::from_utf8_lossy(&bytes).contains(marker),
        "the manifest must omit the flag value"
    );
    let doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(
        doc["variants"]["first"]["variables"]["name"] == "unrecorded",
        "the overridden value must have the unrecorded marker"
    );
    let rendered = fs::read_to_string(dir.path().join("dist/first/main.md")).unwrap();
    assert!(
        rendered == format!("{marker}\n"),
        "the flag value must reach the artifact"
    );

    assert_code(&run(dir.path(), &args), 0);
    let doc: serde_json::Value = serde_json::from_slice(&manifest_bytes(dir.path())).unwrap();
    assert_eq!(
        doc["variants"]["first"]["variables"]["name"]["value"],
        "one"
    );
}

#[test]
fn a_variant_override_does_not_allow_a_vars_file_hash() {
    let vars = r#"{"name":"variant-file-privacy-control"}"#;
    let dir = project(&[
        ("mds.json", CONFIG),
        ("main.mds", TEMPLATE),
        ("vars.json", vars),
    ]);
    let args = [
        "build",
        ".",
        "--all-variants",
        "--out-dir",
        "dist",
        "--manifest",
        "lock.json",
        "--vars",
        "vars.json",
    ];
    let hash = format!(
        "sha256-{}",
        STANDARD.encode(ring::digest::digest(&ring::digest::SHA256, vars.as_bytes()))
    );
    for (config, expected) in [
        (CONFIG.to_owned(), "unrecorded"),
        (
            CONFIG.replacen(
                '{',
                r#"{"build":{"manifest":{"path":"lock.json","record_values":["name"]}},"#,
                1,
            ),
            hash.as_str(),
        ),
    ] {
        fs::write(dir.path().join("mds.json"), config).unwrap();
        let out = run(dir.path(), &args);
        for text in [&out.stderr, &out.stdout] {
            assert!(
                !String::from_utf8_lossy(text).contains("variant-file-privacy-control"),
                "diagnostics must omit the file value"
            );
        }
        assert_eq!(out.status.code(), Some(0));
        let bytes = manifest_bytes(dir.path());
        assert!(
            !String::from_utf8_lossy(&bytes).contains("variant-file-privacy-control"),
            "the manifest must omit the file value"
        );
        if expected == "unrecorded" {
            assert!(
                !String::from_utf8_lossy(&bytes).contains(&hash),
                "the manifest must omit the vars file hash"
            );
        }
        let doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for name in ["first", "second"] {
            let variant = &doc["variants"][name];
            assert!(
                variant["vars_file"] == expected,
                "the vars file record must follow the allow list"
            );
            let output = &variant["outputs"][format!("dist/{name}/main.md")];
            let inputs = output["inputs"].as_object().unwrap();
            assert!(inputs.contains_key("main.mds"));
            assert!(!inputs.contains_key("vars.json"));
        }
    }
}

#[test]
fn a_variant_named_default_does_not_match_a_plain_lock_in_either_direction() {
    let config = r#"{"variants":{"default":{"vars":{"name":"variant"}}}}"#;
    let dir = project(&[("mds.json", config), ("main.mds", TEMPLATE)]);
    let args = [
        "build",
        "main.mds",
        "--out-dir",
        "dist",
        "--manifest",
        "lock.json",
        "--set",
        "name=plain",
    ];
    for (write_flags, lock_flags) in [
        (&[][..], &["--all-variants"][..]),
        (&["--all-variants"][..], &[][..]),
    ] {
        assert_code(
            &command(dir.path(), &args)
                .args(write_flags)
                .output()
                .unwrap(),
            0,
        );
        let before = manifest_bytes(dir.path());
        let doc: serde_json::Value = serde_json::from_slice(&before).unwrap();
        let variants = doc["variants"].as_object().unwrap();
        assert_eq!(variants.len(), 1);
        assert!(variants.contains_key("default"));
        assert_eq!(doc["run"]["variants"], !write_flags.is_empty());
        let out = command(dir.path(), &args)
            .arg("--locked")
            .args(lock_flags)
            .output()
            .unwrap();
        assert_code(&out, 2);
        assert!(squash(&stderr_of(&out)).contains(&squash(
            "run.variants: run shape does not match the current build"
        )));
        assert_eq!(manifest_bytes(dir.path()), before);
    }
}

#[test]
fn lock_reports_added_and_removed_variants_without_writes() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", TEMPLATE)]);
    let args = [
        "build",
        ".",
        "--all-variants",
        "--out-dir",
        "dist",
        "--manifest",
        "lock.json",
        "--source-map",
    ];
    assert_code(&run(dir.path(), &args), 0);
    let before = manifest_bytes(dir.path());
    let map = fs::read(dir.path().join("dist/second/main.md.map")).unwrap();
    fs::write(dir.path().join("dist/first/main.md"), "changed\n").unwrap();
    let config = CONFIG.replace("second", "third");
    for (config, names) in [
        (
            &*config,
            &[
                "removed variant second",
                "added variant third",
                "dist/first/main.md",
            ][..],
        ),
        (
            "{}",
            &["removed variant first", "removed variant second"][..],
        ),
    ] {
        fs::write(dir.path().join("mds.json"), config).unwrap();
        let out = command(dir.path(), &args).arg("--locked").output().unwrap();
        assert_code(&out, 4);
        let stderr = squash(&stderr_of(&out));
        for name in names {
            assert!(
                stderr.contains(&squash(name)),
                "expected lock difference: {name}"
            );
        }
        assert_eq!(manifest_bytes(dir.path()), before);
        assert_output(dir.path(), "dist/first/main.md", "changed\n");
        assert_eq!(
            fs::read(dir.path().join("dist/second/main.md.map")).unwrap(),
            map
        );
        assert!(!dir.path().join("dist/third").exists());
    }
}

#[test]
fn a_failed_variant_cannot_replace_the_manifest_of_a_successful_run() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", TEMPLATE)]);
    let args = [
        "build",
        "main.mds",
        "--all-variants",
        "--out-dir",
        "dist",
        "--manifest",
        "lock.json",
    ];
    assert_code(&run(dir.path(), &args), 0);
    let before = manifest_bytes(dir.path());
    fs::write(
        dir.path().join("mds.json"),
        CONFIG.replace(r#""name":"two""#, r#""other":"two""#),
    )
    .unwrap();
    assert_code(&run(dir.path(), &args), 1);
    assert_eq!(manifest_bytes(dir.path()), before);
    assert_output(dir.path(), "dist/second/main.md", "two\n");
}

#[test]
fn lock_refuses_a_recorded_variant_map_with_invalid_names_or_count() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", TEMPLATE)]);
    let args = [
        "build",
        "main.mds",
        "--all-variants",
        "--out-dir",
        "dist",
        "--manifest",
        "lock.json",
    ];
    assert_code(&run(dir.path(), &args), 0);
    let doc: serde_json::Value = serde_json::from_slice(&manifest_bytes(dir.path())).unwrap();
    let variant = &doc["variants"]["first"];
    let too_many: serde_json::Map<_, _> = (0..33)
        .map(|n| (format!("variant-{n}"), variant.clone()))
        .collect();
    for (variants, message) in [
        (serde_json::json!({}), "expected at least one variant"),
        (
            serde_json::json!({"invalid.name": variant}),
            "invalid variant name",
        ),
        (
            serde_json::Value::Object(too_many),
            "exceeds the entry count limit",
        ),
    ] {
        let mut changed = doc.clone();
        changed["variants"] = variants;
        fs::write(
            dir.path().join("lock.json"),
            serde_json::to_vec(&changed).unwrap(),
        )
        .unwrap();
        let out = command(dir.path(), &args).arg("--locked").output().unwrap();
        assert_code(&out, 2);
        assert!(squash(&stderr_of(&out)).contains(&squash(message)));
    }
}

#[test]
fn lock_keeps_checks_for_a_successful_variant_if_another_fails() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", TEMPLATE)]);
    let args = [
        "build",
        "main.mds",
        "--all-variants",
        "--out-dir",
        "dist",
        "--manifest",
        "lock.json",
    ];
    assert_code(&run(dir.path(), &args), 0);
    let before = manifest_bytes(dir.path());
    fs::write(
        dir.path().join("mds.json"),
        CONFIG.replace(r#""name":"two""#, r#""other":"two""#),
    )
    .unwrap();
    fs::write(dir.path().join("dist/first/main.md"), "different\n").unwrap();
    let out = command(dir.path(), &args).arg("--locked").output().unwrap();
    assert_code(&out, 1);
    let stderr = squash(&stderr_of(&out));
    assert!(stderr.contains(&squash("output dist/first/main.md:")));
    assert!(!stderr.contains(&squash("removed variant second")));
    assert_eq!(manifest_bytes(dir.path()), before);
    assert_output(dir.path(), "dist/first/main.md", "different\n");
}

#[test]
fn manifest_cannot_replace_the_second_variants_output() {
    let dir = project(&[("mds.json", CONFIG), ("main.mds", TEMPLATE)]);
    let args = ["build", ".", "--all-variants", "--out-dir", "dist"];
    assert_code(&run(dir.path(), &args), 0);
    let target = "dist/second/main.md";
    let out = command(dir.path(), &args)
        .args(["--manifest", target])
        .output()
        .unwrap();
    assert_code(&out, 2);
    assert!(
        squash(&stderr_of(&out)).contains(&squash("manifest path conflicts with an output file"))
    );
    assert_output(dir.path(), target, "two\n");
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
        "--allow-net",
        &item,
        "--allow-methods=POST",
    ];
    for selection in [&["--variant", "first"][..], &["--all-variants"][..]] {
        let out = command(dir.path(), &args).args(selection).output().unwrap();
        assert_code(&out, 2);
        assert!(squash(&stderr_of(&out)).contains(&squash(
            "an effect method in a repeated build needs its separate grant"
        )));
        assert_eq!(server.connections(), 0);
    }
    let out = command(dir.path(), &args)
        .args(["--all-variants", "--allow-repeated-methods"])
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

#[test]
fn a_variant_folder_cannot_redirect_a_write_outside_the_output_base() {
    let folder = Path::new("dist").join("first");
    let message = format!(
        "cannot write {}: refusing to follow a symlink at {}",
        folder.join("main.md").display(),
        folder.display()
    );
    for input in ["main.mds", "."] {
        let dir = project(&[
            ("mds.json", ONE_VARIANT),
            ("main.mds", TEMPLATE),
            ("main.md", "old"),
        ]);
        let link = dir.path().join(&folder);
        fs::create_dir(dir.path().join("dist")).unwrap();
        if !common::make_symlink(Path::new(".."), &link) {
            return;
        }
        let args = ["build", input, "--variant", "first", "--out-dir", "dist"];
        let out = run(dir.path(), &args);
        assert_code(&out, 2);
        let stderr = stderr_of(&out);
        assert!(stderr.contains("mds::io"), "{stderr}");
        assert!(squash(&stderr).contains(&squash(&message)), "{stderr}");
        assert_output(dir.path(), "main.md", "old");

        common::remove_symlink(&link);
        fs::create_dir(link).unwrap();
        assert_code(&run(dir.path(), &args), 0);
        assert_output(dir.path(), "dist/first/main.md", "one\n");
    }
}
