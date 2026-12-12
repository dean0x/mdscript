mod common;
use common::{
    count_occurrences, dup_vars_file_omitted, dup_vars_file_warning, fixture, make_symlink,
    mds_bin, spawn_watch_ready, ChildGuard,
};

#[test]
fn build_to_file() {
    let dir = tempfile::tempdir().unwrap();
    let output_path = dir.path().join("output.md");

    let output = mds_bin()
        .args([
            "build",
            fixture("simple.mds").to_str().unwrap(),
            "-o",
            output_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(output.status.success(), "build to file should succeed");
    let content = std::fs::read_to_string(&output_path).unwrap();
    assert!(
        content.contains("Hello Alice!"),
        "output file should contain compiled content, got: {content}"
    );
}

#[test]
fn build_refuses_a_markdown_module_with_a_comment_before_its_type_header() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let module_path = root.join("part.md");
    let module = "---\ntype: mds\n---\nModule body\n";
    std::fs::write(
        root.join("main.mds"),
        "@import \"./part.md\" as part\n@include part\n",
    )
    .unwrap();
    std::fs::write(
        root.join("merge.mds"),
        "@import \"./part.md\"\nModule body\n",
    )
    .unwrap();
    for (input, exit, diagnostic, reason) in [
        ("part.md", 2, "mds::not_mds", "not an MDS file"),
        ("main.mds", 1, "mds::import", "not an OKF page"),
        ("merge.mds", 1, "mds::import", "expected a module"),
    ] {
        let out = root.join("out.md");
        let build = || module_overwrite::build_in(root, &[input, "-o", "out.md"]);
        std::fs::write(&module_path, module).unwrap();
        assert_eq!(
            build().0,
            Some(0),
            "a header at byte zero must enable the module"
        );
        assert!(
            std::fs::read(&out).unwrap() == b"Module body\n",
            "the successful build must emit module text without its type header"
        );
        std::fs::remove_file(&out).unwrap();
        std::fs::write(&module_path, format!("@# Before the header\n{module}")).unwrap();

        let (code, stderr) = build();
        assert_eq!(code, Some(exit), "{input}: {stderr}");
        assert!(
            stderr.contains(diagnostic) && stderr.contains(reason),
            "{stderr}"
        );
        assert!(!out.exists(), "a refused module must not leave output");
    }
}

#[test]
fn build_refuses_an_invisible_prefix_before_a_comment_marker() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("page.mds");
    let out = root.join("page.md");
    let build = || module_overwrite::build_in(root, &["page.mds"]);
    let visible = "Before\n \t@# Fixture note\nAfter\n";
    std::fs::write(&path, visible).unwrap();
    assert_eq!(build().0, Some(0), "visible indentation must compile");
    assert!(std::fs::read(&out).unwrap() == visible.as_bytes());
    std::fs::remove_file(&out).unwrap();
    let hidden = char::from_u32(0x200B).unwrap();
    std::fs::write(&path, visible.replace("@#", &format!("{hidden}@#"))).unwrap();

    let (code, stderr) = build();
    assert_eq!(code, Some(1));
    assert!(stderr.contains("mds::syntax"), "expected a syntax error");
    assert!(
        stderr.contains("invalid invisible prefix before a comment marker"),
        "expected the fixed prefix error"
    );
    assert!(!out.exists(), "a refused source must not leave output");
}

#[test]
fn build_applies_the_source_size_limit_before_lexing_comments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("page.mds");
    let out = root.join("page.md");
    let build = || module_overwrite::build_in(root, &["page.mds"]);
    let hidden = char::from_u32(0x200B).unwrap();
    let padding = "x".repeat(mds::MAX_FILE_SIZE as usize);
    std::fs::write(&path, format!("{hidden}@# Invalid prefix\n@# {padding}\n")).unwrap();

    let (code, stderr) = build();
    assert_eq!(code, Some(3));
    assert!(stderr.contains("mds::resource_limit") && stderr.contains("file too large"));
    assert!(!out.exists(), "an oversized source must not leave output");

    std::fs::write(&path, "@# Short note\nBody\n").unwrap();
    assert_eq!(
        build().0,
        Some(0),
        "a small commented template must compile"
    );
    assert!(std::fs::read(&out).unwrap() == b"Body\n");
}

#[test]
fn build_from_stdin() {
    let mut child = mds_bin()
        .args(["build", "-"])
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
    assert!(output.status.success(), "build from stdin should succeed");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Hello World!"),
        "stdin build should produce 'Hello World!', got: {stdout}"
    );
}

#[test]
fn build_from_stdin_with_root_cwd_succeeds() {
    // #371: `mds build -` with no explicit base_dir resolves it from cwd. A
    // process whose cwd IS the filesystem root (e.g. `docker run` with no
    // WORKDIR set, as the Alpine load test discovered this bug) must not
    // fail to compile.
    let mut child = mds_bin()
        .args(["build", "-"])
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
        .write_all(b"Hello World!\n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(
        output.status.success(),
        "build from stdin with cwd=/ should succeed; stderr: {stderr}"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Hello World!"),
        "stdin build with cwd=/ should produce 'Hello World!', got: {stdout}"
    );
}

#[test]
fn build_with_vars_file() {
    let dir = tempfile::tempdir().unwrap();
    let vars_path = dir.path().join("vars.json");
    std::fs::write(&vars_path, r#"{"name": "Overridden"}"#).unwrap();

    let output = mds_bin()
        .args([
            "build",
            fixture("simple.mds").to_str().unwrap(),
            "-o",
            "-",
            "--vars",
            vars_path.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "build with vars file should succeed"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Hello Overridden!"),
        "vars file should override frontmatter 'name', got: {stdout}"
    );
}

#[test]
fn build_invalid_input_exits_nonzero() {
    let output = mds_bin()
        .args(["build", "nonexistent_file_that_does_not_exist.mds"])
        .output()
        .unwrap();

    assert!(
        !output.status.success(),
        "build with nonexistent file should exit non-zero"
    );
}

#[test]
fn build_quiet_flag() {
    let dir = tempfile::tempdir().unwrap();
    let output_path = dir.path().join("output.md");

    let output = mds_bin()
        .args([
            "build",
            fixture("simple.mds").to_str().unwrap(),
            "-o",
            output_path.to_str().unwrap(),
            "-q",
        ])
        .output()
        .unwrap();

    assert!(output.status.success(), "quiet build should succeed");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.is_empty(),
        "quiet flag should produce no stderr output, got: {stderr}"
    );
}

#[test]
fn build_auto_detects_single_mds_file_in_directory() {
    // Create a temp directory with exactly one .mds file.
    // The default output is <name>.md next to the source, so auto.md should be created.
    let dir = tempfile::tempdir().expect("create temp dir");
    let mds_path = dir.path().join("auto.mds");
    std::fs::write(&mds_path, "---\nname: World\n---\nHello {{name}}!\n").expect("write fixture");

    let output = mds_bin()
        .current_dir(dir.path())
        .arg("build")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("run mds build");

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.success(),
        "auto-detect should succeed with one .mds file; stderr: {stderr}"
    );
    // Default output: auto.md written next to auto.mds
    let md_path = dir.path().join("auto.md");
    assert!(
        md_path.exists(),
        "auto.md should be created next to auto.mds; stderr: {stderr}"
    );
    let content = std::fs::read_to_string(&md_path).unwrap();
    assert!(
        content.contains("Hello World!"),
        "auto-detect output file should contain 'Hello World!', got: {content}"
    );
}

#[test]
fn build_errors_when_no_mds_files_in_directory() {
    let dir = tempfile::tempdir().expect("create temp dir");

    let output = mds_bin()
        .current_dir(dir.path())
        .arg("build")
        .output()
        .expect("run mds build");

    assert!(
        !output.status.success(),
        "build with no .mds files should fail"
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("no .mds files") || stderr.contains("No .mds files"),
        "error should mention missing .mds files, got: {stderr}"
    );
}

#[test]
fn build_errors_when_multiple_mds_files_in_directory() {
    let dir = tempfile::tempdir().expect("create temp dir");
    std::fs::write(dir.path().join("a.mds"), "---\n---\nhello\n").expect("write a.mds");
    std::fs::write(dir.path().join("b.mds"), "---\n---\nworld\n").expect("write b.mds");

    let output = mds_bin()
        .current_dir(dir.path())
        .arg("build")
        .output()
        .expect("run mds build");

    assert!(
        !output.status.success(),
        "build with multiple .mds files should fail"
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("multiple") || stderr.contains("Multiple"),
        "error should mention multiple .mds files, got: {stderr}"
    );
}

#[test]
fn build_auto_detect_writes_file() {
    // Auto-detect + default file output: auto.mds → auto.md.
    let dir = tempfile::tempdir().unwrap();
    let mds_path = dir.path().join("auto.mds");
    std::fs::write(&mds_path, "---\nname: World\n---\nHello {{name}}!\n").unwrap();

    let output = mds_bin()
        .current_dir(dir.path())
        .arg("build")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.success(),
        "auto-detect build should succeed; stderr: {stderr}"
    );
    let md_path = dir.path().join("auto.md");
    assert!(
        md_path.exists(),
        "auto.md should be written next to auto.mds"
    );
    let content = std::fs::read_to_string(&md_path).unwrap();
    assert!(
        content.contains("Hello World!"),
        "auto-detect default output should contain 'Hello World!', got: {content}"
    );
}

#[test]
fn build_default_writes_file_next_to_source() {
    // With no -o or --out-dir, `mds build foo.mds` writes `foo.md` next to the source.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    std::fs::write(&src, "---\nname: World\n---\nHello {{name}}!\n").unwrap();

    let output = mds_bin()
        .arg("build")
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.success(),
        "default build should succeed; stderr: {stderr}"
    );

    let md_path = dir.path().join("hello.md");
    assert!(
        md_path.exists(),
        "hello.md should be written next to hello.mds"
    );
    let content = std::fs::read_to_string(&md_path).unwrap();
    assert!(
        content.contains("Hello World!"),
        "output file should contain compiled content, got: {content}"
    );
    // stdout should be empty (output went to file)
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.is_empty(),
        "stdout should be empty when writing to file, got: {stdout}"
    );
    // stderr should mention the output path
    assert!(
        stderr.contains("hello.md"),
        "stderr should mention the output file, got: {stderr}"
    );
}

#[test]
fn build_dash_o_dash_writes_to_stdout() {
    // `-o -` forces stdout regardless of the default file-output behavior.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    std::fs::write(&src, "---\nname: World\n---\nHello {{name}}!\n").unwrap();

    let output = mds_bin()
        .args(["build", src.to_str().unwrap(), "-o", "-"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "build -o - should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Hello World!"),
        "-o - should produce output on stdout, got: {stdout}"
    );
    // No .md file should be written
    assert!(
        !dir.path().join("hello.md").exists(),
        "no hello.md should be written when -o - is used"
    );
}

#[test]
fn build_stdin_defaults_to_stdout() {
    // `mds build -` (stdin) with no -o writes to stdout.
    let mut child = mds_bin()
        .args(["build", "-"])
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
    assert!(output.status.success(), "stdin build should succeed");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Hello World!"),
        "stdin input with no -o should default to stdout, got: {stdout}"
    );
}

#[test]
fn build_stdin_with_output_writes_file() {
    // `echo "..." | mds build - -o out.md` writes to a file.
    let dir = tempfile::tempdir().unwrap();
    let out_path = dir.path().join("out.md");

    let mut child = mds_bin()
        .args(["build", "-", "-o", out_path.to_str().unwrap()])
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
        "stdin build with -o should succeed"
    );
    assert!(out_path.exists(), "output file should be created");
    let content = std::fs::read_to_string(&out_path).unwrap();
    assert!(
        content.contains("Hello World!"),
        "output file should contain compiled content, got: {content}"
    );
    // stdout should be empty
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.is_empty(),
        "stdout should be empty when -o writes to file, got: {stdout}"
    );
}

#[test]
fn build_stdin_with_out_dir_writes_to_directory() {
    // `echo "..." | mds build - --out-dir dist` should write `dist/output.md`.
    let dir = tempfile::tempdir().unwrap();
    let dist = dir.path().join("dist");

    let mut child = mds_bin()
        .args(["build", "-", "--out-dir", dist.to_str().unwrap()])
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
        "stdin + --out-dir should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let md_path = dist.join("output.md");
    assert!(
        md_path.exists(),
        "output.md should be written inside dist/ for stdin + --out-dir"
    );
    let content = std::fs::read_to_string(&md_path).unwrap();
    assert!(
        content.contains("Hello World!"),
        "output file should contain compiled content, got: {content}"
    );
    // stdout should be empty (output went to file)
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.is_empty(),
        "stdout should be empty when --out-dir writes to file, got: {stdout}"
    );
}

#[test]
fn build_out_dir_writes_to_directory() {
    // `--out-dir dist` writes `dist/foo.md`.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("foo.mds");
    std::fs::write(&src, "---\nname: World\n---\nHello {{name}}!\n").unwrap();

    let dist = dir.path().join("dist");
    // dist does not exist yet — should be created.

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "--out-dir",
            dist.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "build --out-dir should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let md_path = dist.join("foo.md");
    assert!(md_path.exists(), "foo.md should be written inside dist/");
    let content = std::fs::read_to_string(&md_path).unwrap();
    assert!(
        content.contains("Hello World!"),
        "out-dir output should contain compiled content, got: {content}"
    );
}

#[test]
fn build_out_dir_creates_directory() {
    // `--out-dir` auto-creates the directory (including nested paths).
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("template.mds");
    std::fs::write(&src, "Hello!\n").unwrap();

    let nested = dir.path().join("a").join("b").join("c");

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "--out-dir",
            nested.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "build --out-dir with nested path should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        nested.join("template.md").exists(),
        "template.md should be written inside nested directory"
    );
}

#[test]
fn directory_build_refuses_an_explicit_output_file_with_the_full_message() {
    let dir = tempfile::tempdir().unwrap();
    let output = mds_bin()
        .current_dir(dir.path())
        .env("NO_GRAPHICS", "1")
        .args(["build", ".", "-o", "out.md"])
        .output()
        .unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains(
            "build directory mode does not support -o/--output; use --out-dir to specify an output directory"
        ),
        "{stderr}"
    );
}

#[test]
fn build_o_and_out_dir_mutually_exclusive() {
    // `-o` and `--out-dir` cannot be used together.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("foo.mds");
    std::fs::write(&src, "Hello!\n").unwrap();

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "-o",
            "out.md",
            "--out-dir",
            "dist",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        !output.status.success(),
        "-o and --out-dir should be mutually exclusive"
    );
}

#[test]
fn build_mds_json_output_dir() {
    // mds.json with `build.output_dir` controls where the output goes.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    std::fs::write(&src, "---\nname: World\n---\nHello {{name}}!\n").unwrap();
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"build": {"output_dir": "out"}}"#,
    )
    .unwrap();

    let output = mds_bin()
        .arg("build")
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "build with mds.json output_dir should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let md_path = dir.path().join("out").join("hello.md");
    assert_eq!(
        std::fs::read(&md_path).unwrap(),
        b"---\nname: World\n---\nHello World!\n"
    );
    // The plain build writes only the expected Markdown output.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    assert_eq!(
        std::fs::read_dir(dir.path().join("out")).unwrap().count(),
        1
    );
}

#[test]
fn build_mds_json_creates_output_dir() {
    // mds.json output_dir is auto-created when it doesn't exist.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("tpl.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"build": {"output_dir": "generated/docs"}}"#,
    )
    .unwrap();

    let output = mds_bin()
        .arg("build")
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "build with nested output_dir in mds.json should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        dir.path()
            .join("generated")
            .join("docs")
            .join("tpl.md")
            .exists(),
        "nested output_dir should be auto-created"
    );
}

#[test]
fn build_out_dir_overrides_mds_json() {
    // `--out-dir` takes precedence over mds.json output_dir.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"build": {"output_dir": "config_out"}}"#,
    )
    .unwrap();

    let cli_out = dir.path().join("cli_out");

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "--out-dir",
            cli_out.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "--out-dir should override mds.json; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // --out-dir wins: output in cli_out/, not config_out/
    assert!(
        cli_out.join("hello.md").exists(),
        "hello.md should be in cli_out/ (--out-dir wins over mds.json)"
    );
    assert!(
        !dir.path().join("config_out").join("hello.md").exists(),
        "config_out/ should not have hello.md when --out-dir overrides"
    );
}

#[test]
fn build_dash_o_overrides_mds_json() {
    // `-o <path>` takes precedence over mds.json output_dir.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"build": {"output_dir": "config_out"}}"#,
    )
    .unwrap();

    let explicit_out = dir.path().join("explicit.md");

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "-o",
            explicit_out.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "-o should override mds.json; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        explicit_out.exists(),
        "explicit.md should be created by -o flag"
    );
    assert!(
        !dir.path().join("config_out").exists(),
        "config_out/ should not be created when -o overrides"
    );
}

#[test]
fn build_invalid_mds_json_errors() {
    // Invalid JSON in mds.json should produce a hard error.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    std::fs::write(dir.path().join("mds.json"), "{ invalid json }").unwrap();

    let output = mds_bin()
        .arg("build")
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        !output.status.success(),
        "invalid mds.json should cause a build error"
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("mds.json") || stderr.contains("invalid"),
        "error should mention mds.json or 'invalid', got: {stderr}"
    );
}

/// An `mds.json` over its cap names the cap in the unit it is: 1,048,576 bytes is 1 MiB,
/// not 1 MB (#390).
///
/// The file is named by the path the input leads to it, `.` joined to `mds.json`, so the
/// expected text spells it with the platform's separator: `./mds.json`, `.\mds.json` on
/// Windows.
#[test]
fn an_oversized_mds_json_names_its_cap_in_mib() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("hello.mds"), "Hello!\n").unwrap();
    std::fs::write(dir.path().join("mds.json"), vec![b' '; 1024 * 1024 + 1]).unwrap();

    let output = mds_bin()
        .current_dir(dir.path())
        .args(["build", "hello.mds"])
        .output()
        .unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    let shown = "./mds.json".replace('/', std::path::MAIN_SEPARATOR_STR);
    let expected = format!("mds.json at {shown} is too large (1048577 bytes; maximum is 1 MiB)");
    assert!(
        stderr.contains(&expected),
        "the cap is named in MiB; expected {expected:?}; stderr: {stderr}"
    );
}

#[test]
fn build_empty_mds_json_uses_defaults() {
    // `{}` in mds.json is valid and falls back to default behavior (file next to source).
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    std::fs::write(dir.path().join("mds.json"), "{}").unwrap();

    let output = mds_bin()
        .arg("build")
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "empty mds.json should not cause errors; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // Default: hello.md next to hello.mds
    assert!(
        dir.path().join("hello.md").exists(),
        "default output should be hello.md next to source"
    );
}

#[test]
fn build_mds_json_discovery_walks_up() {
    // mds.json found in a parent directory is used.
    let dir = tempfile::tempdir().unwrap();
    let subdir = dir.path().join("sub");
    std::fs::create_dir(&subdir).unwrap();

    let src = subdir.join("hello.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    // mds.json is in the parent directory
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"build": {"output_dir": "out"}}"#,
    )
    .unwrap();

    let output = mds_bin()
        .arg("build")
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "mds.json in parent dir should be discovered; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // output_dir is resolved relative to mds.json location (parent dir)
    let md_path = dir.path().join("out").join("hello.md");
    assert!(
        md_path.exists(),
        "hello.md should be in <mds.json-dir>/out/, got path: {}",
        md_path.display()
    );
}

// ── Bare-filename regression tests (release blocker — effective_parent fix) ──

/// `mds build hello.mds` from the directory containing `hello.mds` must succeed.
/// Before the effective_parent fix, Path::parent() returned Some("") for a bare
/// filename, causing "".canonicalize() to fail with file_not_found on EVERY
/// subcommand when the user passed a bare relative filename as the argument.
#[test]
fn build_bare_filename_from_cwd_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("hello.mds"), "Hello!\n").unwrap();

    let output = mds_bin()
        .current_dir(dir.path())
        .args(["build", "hello.mds"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.success(),
        "mds build <bare-filename> from cwd should succeed; stderr: {stderr}"
    );
    assert!(
        dir.path().join("hello.md").exists(),
        "hello.md should be created next to hello.mds"
    );
}

/// `mds check hello.mds` from the directory containing it must succeed.
#[test]
fn check_bare_filename_from_cwd_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("hello.mds"), "Hello!\n").unwrap();

    let output = mds_bin()
        .current_dir(dir.path())
        .args(["check", "hello.mds"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.success(),
        "mds check <bare-filename> from cwd should succeed; stderr: {stderr}"
    );
}

/// `mds fmt hello.mds` from the directory containing it must succeed.
#[test]
fn fmt_bare_filename_from_cwd_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("hello.mds"), "Hello!\n").unwrap();

    let output = mds_bin()
        .current_dir(dir.path())
        .args(["fmt", "hello.mds"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.success(),
        "mds fmt <bare-filename> from cwd should succeed; stderr: {stderr}"
    );
}

/// `mds lint hello.mds` from the directory containing it must succeed (exit 0 for clean file).
#[test]
fn lint_bare_filename_from_cwd_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    // Clean file: no lint findings expected.
    std::fs::write(dir.path().join("hello.mds"), "Hello!\n").unwrap();

    let output = mds_bin()
        .current_dir(dir.path())
        .args(["lint", "hello.mds"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.success(),
        "mds lint <bare-filename> from cwd should succeed for a clean file; stderr: {stderr}"
    );
}

/// `mds build --vars <file>` with a malformed JSON vars file exits 1 and the
/// error message names the vars file so the user knows which file to fix.
#[test]
fn vars_file_malformed_json_error_names_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    let vars = dir.path().join("vars.json");
    std::fs::write(&src, "Hello!\n").unwrap();
    // Write intentionally invalid JSON.
    std::fs::write(&vars, "{ not valid json }").unwrap();

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "--vars",
            vars.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        !output.status.success(),
        "malformed vars JSON should cause a non-zero exit"
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "malformed vars JSON should exit 1"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("vars.json"),
        "error must name the vars file; got: {stderr}"
    );
    assert!(
        stderr.contains("mds::invalid_vars"),
        "error code must be mds::invalid_vars; got: {stderr}"
    );
}

/// `mds build --vars <file>` with a non-object JSON root (array) exits 1 and
/// the error message names the vars file.
#[test]
fn vars_file_non_object_json_error_names_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    let vars = dir.path().join("myvars.json");
    std::fs::write(&src, "Hello!\n").unwrap();
    // Write a JSON array — valid JSON but not a JSON object.
    std::fs::write(&vars, r#"["a", "b"]"#).unwrap();

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "--vars",
            vars.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        !output.status.success(),
        "non-object vars JSON should cause a non-zero exit"
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "non-object vars JSON should exit 1"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("myvars.json"),
        "error must name the vars file; got: {stderr}"
    );
    assert!(
        stderr.contains("mds::invalid_vars"),
        "error code must be mds::invalid_vars; got: {stderr}"
    );
}

// ── #326: duplicate --vars file keys warn, last value wins ───────────────────

/// A duplicated top-level key in a `--vars` JSON file warns exactly once, the
/// last value wins, and the run still exits 0.
#[test]
fn vars_file_duplicate_key_warns_and_last_value_wins() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("t.mds");
    let vars = dir.path().join("vars.json");
    std::fs::write(&src, "x={{x}}\n").unwrap();
    std::fs::write(&vars, r#"{"x": 1, "x": 2}"#).unwrap();

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "-o",
            "-",
            "--vars",
            vars.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "a duplicate vars-file key must warn, not error"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("x=2"),
        "the last value must win; got stdout: {stdout}"
    );
    assert!(
        !stdout.contains("x=1"),
        "the first value must not survive; got stdout: {stdout}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected = dup_vars_file_warning("x", &vars);
    let count = count_occurrences(&stderr, &expected);
    assert_eq!(
        count, 1,
        "expected the duplicate-key warning exactly once, found {count} times; stderr:\n{stderr}"
    );
}

/// A duplicated key nested one level deep warns with the dotted path.
#[test]
fn vars_file_nested_duplicate_key_warns_with_a_dotted_path() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("t.mds");
    let vars = dir.path().join("vars.json");
    std::fs::write(&src, "Hello!\n").unwrap();
    std::fs::write(&vars, r#"{"cfg": {"a": 1, "a": 2}}"#).unwrap();

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "-o",
            "-",
            "--vars",
            vars.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected = dup_vars_file_warning("cfg.a", &vars);
    assert_eq!(
        count_occurrences(&stderr, &expected),
        1,
        "expected the dotted-path warning exactly once; stderr:\n{stderr}"
    );
}

/// A duplicated key inside an array element warns with the bracket-index path.
#[test]
fn vars_file_array_nested_duplicate_key_warns_with_a_bracket_index() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("t.mds");
    let vars = dir.path().join("vars.json");
    std::fs::write(&src, "Hello!\n").unwrap();
    std::fs::write(&vars, r#"{"items": [{"x": 0}, {"a": 1, "a": 2}]}"#).unwrap();

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "-o",
            "-",
            "--vars",
            vars.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected = dup_vars_file_warning("items[1].a", &vars);
    assert_eq!(
        count_occurrences(&stderr, &expected),
        1,
        "expected the bracket-index warning exactly once; stderr:\n{stderr}"
    );
}

/// Positive control (PF-013) for the three tests above: a vars file with no
/// duplicates must emit no duplicate-key warning at all, and the value renders
/// first (i.e. the run really did use this vars file).
#[test]
fn vars_file_without_duplicates_emits_no_duplicate_warning() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("t.mds");
    let vars = dir.path().join("vars.json");
    std::fs::write(&src, "x={{x}}\n").unwrap();
    std::fs::write(&vars, r#"{"x": 1}"#).unwrap();

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "-o",
            "-",
            "--vars",
            vars.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("x=1"),
        "expected the single value to render first; got stdout: {stdout}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("is set more than once in vars file"),
        "a clean vars file must not warn; got stderr: {stderr}"
    );
}

/// More than [`mds::VarsLoad::duplicate_keys`]'s cap (1 000) distinct
/// duplicate paths prints exactly 1 000 warning lines plus one omitted-count tail
/// line naming the remainder (D6).
#[test]
fn vars_file_more_than_1000_duplicates_prints_a_tail() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("t.mds");
    let vars = dir.path().join("vars.json");
    std::fs::write(&src, "Hello!\n").unwrap();

    let mut json = String::from("{");
    for i in 0..1_003usize {
        if i > 0 {
            json.push(',');
        }
        json.push_str(&format!(r#""k{i}":0,"k{i}":1"#));
    }
    json.push('}');
    std::fs::write(&vars, json).unwrap();

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "-o",
            "-",
            "--vars",
            vars.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let warning_count = count_occurrences(&stderr, "is set more than once in vars file");
    assert_eq!(
        warning_count, 1_000,
        "expected exactly 1000 warning lines; stderr had {warning_count}"
    );
    let tail = dup_vars_file_omitted(3, &vars);
    assert_eq!(
        count_occurrences(&stderr, &tail),
        1,
        "expected the omitted-count tail line exactly once; stderr:\n{stderr}"
    );
}

/// `mds build --vars <missing-file>` exits 2 with `mds::file_not_found` (C1/F2).
///
/// Before this fix, `load_optional_vars_file` used `miette::miette!("{e}")` which
/// wrapped the typed `MdsError::FileNotFound` in an opaque report; `exit_code`
/// couldn't downcast it and fell through to exit 1 instead of 2.
#[test]
fn vars_file_missing_exits_2_with_file_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    // Point --vars at a path that doesn't exist.
    let missing = dir.path().join("no_such_vars_file_12345.json");

    let output = mds_bin()
        .args([
            "build",
            src.to_str().unwrap(),
            "--vars",
            missing.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(2),
        "missing vars file must exit 2 (file-system error, not content error); got: {:?}",
        output.status.code()
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("mds::file_not_found") || stderr.contains("file not found"),
        "error must be file-not-found; got: {stderr}"
    );
}

// ── stdin exit-code preservation (AD-211-5 / StdinRelabeledError ladder) ─────

/// `mds build -` on a stdin source whose `@import` target does not exist must
/// exit 2 (file-system error), not 1.
///
/// Error path: the resolver returns `MdsError::FileNotFound`; `compile_to_content`
/// wraps it in `StdinRelabeledError` via `relabel_stdin_error`; `build::exit_code`
/// must unwrap the wrapper before classifying.  Without the
/// `downcast_ref::<StdinRelabeledError>().map(inner)` ladder the outer downcast
/// for `MdsError` misses and the process silently exits 1.
#[test]
fn build_stdin_missing_import_exits_2() {
    let mut child = mds_bin()
        .args(["build", "-"])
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
        .write_all(b"@import \"./nonexistent_module_xyz_12345.mds\"\nHello!\n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(2),
        "build stdin with missing @import must exit 2 (file-system error, not 1); got: {:?}",
        output.status.code()
    );
}

/// `mds check -` on a stdin source whose `@import` target does not exist must
/// exit 2 (file-system error), not 1.
///
/// Same ladder gap as `build_stdin_missing_import_exits_2`: `run_check` calls
/// `relabel_stdin_error` then propagates the wrapped `StdinRelabeledError`
/// to `build::exit_code`.
#[test]
fn check_stdin_missing_import_exits_2() {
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
        .write_all(b"@import \"./nonexistent_module_xyz_12345.mds\"\nHello!\n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(2),
        "check stdin with missing @import must exit 2 (file-system error, not 1); got: {:?}",
        output.status.code()
    );
}

/// `mds check -` on a stdin source that trips `MAX_TOTAL_ITERATIONS` must exit 3
/// (resource limit), not 1.
///
/// Error path: the evaluator returns `MdsError::ResourceLimit`; `run_check` wraps
/// it in `StdinRelabeledError`; `build::exit_code` must unwrap the wrapper to
/// reach the inner `ResourceLimit` variant and return 3.  Without the ladder the
/// process exits 1.
///
/// Source: nested `@for` loops — 1001 outer x 1000 inner = 1_001_000 total
/// iterations, which exceeds `MAX_TOTAL_ITERATIONS` (1_000_000).  Both arrays are
/// declared inline in the YAML frontmatter so no `--vars` flag is needed.
#[test]
fn check_stdin_resource_limit_exits_3() {
    let outer: Vec<String> = (0..1001usize).map(|i| format!("  - {i}")).collect();
    let inner: Vec<String> = (0..1000usize).map(|i| format!("  - {i}")).collect();
    let source = format!(
        "---\nouter:\n{}\ninner:\n{}\n---\n@for o in outer:\n@for i in inner:\n@end\n@end\n",
        outer.join("\n"),
        inner.join("\n")
    );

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
        .write_all(source.as_bytes())
        .unwrap();

    let output = child.wait_with_output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(3),
        "check stdin hitting MAX_TOTAL_ITERATIONS must exit 3 (resource limit, not 1); got: {:?}",
        output.status.code()
    );
}

// ── Bare-filename regression (PF-006 / issue #11) ────────────────────────────

/// `mds watch hello.mds` from the directory containing `hello.mds` must start up,
/// complete the initial compile, and write `hello.md` with the correct content.
///
/// PF-006 fifth sibling: bare-filename watch invocation.  The other four siblings
/// (build / check / fmt / lint) are above.  Watch is the one subcommand that
/// resolves parents through its own call sites; this test locks in that startup path.
///
/// Only asserts the INITIAL BUILD — no event-timing assertions that would be
/// timing-flaky on Linux CI.
///
/// Synchronised on the `MDS_TEST_READY` handshake (#318), not on the artifact.
/// `file_startup::startup_compile` publishes the startup output well before
/// `live::go_live` writes the marker, so once [`spawn_watch_ready`] returns, `hello.md`
/// is already on disk and is read **once**, directly. The previous shape polled the
/// output file for up to 10s, which is the defect the issue names: polling turns "the
/// startup compile wrote the file" into "something wrote the file eventually", so a
/// startup path that resolved the bare filename only on a later retry — or a rebuild —
/// still passed. A shorter poll would preserve that; only removing the loop removes it.
#[test]
fn watch_bare_filename_from_cwd_succeeds() {
    use std::process::Stdio;

    let dir = tempfile::tempdir().unwrap();
    // Use a distinguishable sentinel so "exit 0 + empty file" can't pass.
    std::fs::write(dir.path().join("hello.mds"), "Hello from watch!\n").unwrap();
    let out = dir.path().join("hello.md");

    let (child, tap, stdout_tap) = spawn_watch_ready(
        mds_bin()
            .current_dir(dir.path())
            .args(["watch", "hello.mds", "--debounce", "0", "-q"])
            .stdout(Stdio::null()),
    );
    assert!(
        stdout_tap.is_none(),
        "stdout is null here; a tap would mean the command piped it"
    );
    // RAII guard — kills + waits the child on drop so the test never leaks processes.
    let _child = ChildGuard(child);

    // stderr is drained rather than discarded: `-q` still lets a compile error
    // through, so a failure here names its own cause instead of being silent.
    let content = std::fs::read_to_string(&out).unwrap_or_else(|e| {
        panic!(
            "mds watch <bare-filename> from cwd must have written {} before signalling \
             readiness: {e}; stderr:\n{}",
            out.display(),
            tap.text()
        )
    });
    assert!(
        content.contains("Hello from watch!"),
        "mds watch <bare-filename> from cwd should complete initial compile and write hello.md \
         containing 'Hello from watch!'; got: {content:?}; stderr:\n{}",
        tap.text()
    );
}

/// `load_config` must find `mds.json` in a grandparent directory when building
/// from a bare filename in a deeply nested subdirectory.
///
/// Regression for issue #11: a relative `start_dir` (`"."`) caused
/// `current.parent()` to return `None` after just one iteration, making any
/// `mds.json` beyond the immediate parent unreachable even when
/// `MAX_TRAVERSAL_DEPTH` would allow it.
///
/// Verifier: we configure `build.output_dir = "out"` in the root `mds.json`.
/// If `load_config` finds the config, output lands in `root/out/hello.md`.
/// If it silently skips it, output falls back to the input directory
/// (`root/sub/nested/hello.md`), failing the assertion.
#[test]
fn build_load_config_finds_grandparent_mds_json() {
    let root = tempfile::tempdir().unwrap();
    // Create: root/sub/nested/hello.mds
    let nested = root.path().join("sub").join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("hello.mds"), "Hello!\n").unwrap();
    // Place mds.json at root/ with an output_dir that differs from the input dir.
    std::fs::write(
        root.path().join("mds.json"),
        r#"{"build": {"output_dir": "out"}}"#,
    )
    .unwrap();

    let output = mds_bin()
        .arg("build")
        .arg("hello.mds") // bare filename — not an absolute path
        .current_dir(&nested)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "build from bare filename in nested dir must succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // `load_config` found root/mds.json → output goes to root/out/hello.md.
    // Without the fix it would fall back to root/sub/nested/hello.md.
    let config_output = root.path().join("out").join("hello.md");
    assert!(
        config_output.exists(),
        "output must be in root/out/ (per grandparent mds.json); stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

// ── ESC injection regression (issue #176 / ESC-INJECTION) ─────────────────────

/// Regression gate: `mds build` (single-file mode) must not emit raw ESC bytes to
/// stderr when the source file embeds a raw ESC byte (U+001B) in content that reaches
/// `MdsError::Syntax`.
///
/// Single-file builds do not go through the per-file handler in `run_build_directory`;
/// the error propagates all the way to `main()`, which is the last-resort render boundary.
/// This test validates that boundary specifically.
///
/// Companion to `build_esc_byte_in_syntax_error_is_sanitized_on_stderr` which covers
/// directory mode (the first guarded path). Both paths must be sanitized to prevent
/// terminal escape injection from untrusted source files (PF-004 / ESC-INJECTION).
#[test]
fn build_single_file_esc_byte_in_syntax_error_is_sanitized_on_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("esc.mds");
    // Raw ESC byte (0x1B) in a .mds file that has a syntax error (unclosed @define).
    // The ESC is on the error line so miette renders it inside the source context frame.
    std::fs::write(&path, b"@define \x1bfoo:\nhello\n").unwrap();

    let out = mds_bin()
        .arg("build")
        .arg(&path) // single-file mode (not a directory)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    // Build must fail (syntax error in the file).
    assert_ne!(
        out.status.code(),
        Some(0),
        "build with syntax error should fail; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Raw ESC byte (0x1B) must not appear anywhere in stderr.
    assert!(
        !out.stderr.contains(&0x1Bu8),
        "raw ESC byte (0x1B) must be sanitized before writing to stderr (single-file mode); \
         got (hex): {:02x?}",
        &out.stderr[..out.stderr.len().min(512)]
    );
}

/// Regression gate: `mds build` (directory mode) must not emit raw ESC bytes to
/// stderr when a source file embeds a raw ESC byte (U+001B) in content that reaches
/// `MdsError::Syntax`.
///
/// Uses directory mode so the error is rendered by the per-file error handler in
/// `run_build_directory` (the `build.rs` render boundary that was vulnerable).
/// For single-file builds the error propagates through `main`; this test
/// validates the directory-mode path specifically.
#[test]
fn build_esc_byte_in_syntax_error_is_sanitized_on_stderr() {
    let dir = tempfile::tempdir().unwrap();
    // Raw ESC byte (0x1B) in a .mds file that has a syntax error (unclosed @define).
    // The ESC is on the error line so miette renders it inside the source context frame.
    std::fs::write(dir.path().join("esc.mds"), b"@define \x1bfoo:\nhello\n").unwrap();

    let out = mds_bin()
        .arg("build")
        .arg(dir.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    // Build must fail (syntax error in the file).
    assert_ne!(
        out.status.code(),
        Some(0),
        "build with syntax error should fail; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Raw ESC byte (0x1B) must not appear anywhere in stderr.
    assert!(
        !out.stderr.contains(&0x1Bu8),
        "raw ESC byte (0x1B) must be sanitized before writing to stderr; \
         got (hex): {:02x?}",
        &out.stderr[..out.stderr.len().min(512)]
    );
}

// ── build and fmt (dir) do not emit unknown-rule warnings ──
//
// Only `mds lint` reads `lint.rules` and emits an unknown-rule warning — single-file
// mode via `load_lint_config`, directory mode via `LintDirCtx::config_for`.
// `mds build` and `mds fmt <DIR>` read `mds.json` via `load_config` but deserialize
// the `lint` field without calling `load_lint_config`, so they never warn — an
// accepted asymmetry (see `LintCliConfig` in build.rs, and the CHANGELOG).  `mds check`
// and `mds fmt <FILE>` do not call `load_config` at all and never reach any lint-config
// path; their absence assertions are structural, not a choice of that asymmetry.
//
// The build and fmt (dir) tests mechanically hold the watch-path invariant:
// `mds watch` loads `mds.json` once, at startup, with `load_config(...)?`.  Because
// `build` and `mds fmt <DIR>` share the same `load_config` implementation, a passing
// build or dir-fmt proves `load_config` returns `Ok` for configs with unknown rule
// names — so an unknown lint rule name alone cannot stop `mds watch` from starting.
// Non-vacuity is secured by the positive-control arms in each test: a control that
// cannot fail proves nothing.

/// `mds build` must NOT emit an unknown-rule warning even
/// when `mds.json` names a lint rule that does not exist.
///
/// Non-vacuity: a paired positive-control arm runs the same
/// config with an unknown SEVERITY value — `mds build` exits non-zero on that
/// config, proving `load_config` was reached and the JSON was parsed.  The main
/// assertion (unknown rule name → exits 0, no warning) is therefore non-vacuous:
/// `load_config` was called; only the warning was declined.  The complementary
/// positive control showing the warning IS emitted lives in `cli_lint.rs`.
#[test]
fn build_unknown_lint_rule_in_mds_json_emits_no_warning() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("tpl.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"lint":{"rules":{"no-such-rule-xyzzy":"warn"}}}"#,
    )
    .unwrap();

    let out = mds_bin()
        .arg("build")
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "mds build must succeed even with an unknown lint rule in mds.json; \
         stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("unknown lint rule"),
        "mds build must NOT emit an unknown-rule warning; stderr: {stderr}"
    );
    assert!(
        !stderr.contains("no-such-rule-xyzzy"),
        "mds build must NOT name the unknown rule in stderr; stderr: {stderr}"
    );

    // Positive-control arm: an unknown SEVERITY value is a hard
    // serde parse error in load_config (Severity is a closed enum; "banana" is not a
    // recognised variant).  build must exit non-zero, proving load_config was called
    // and the JSON was actually parsed in the no-warning arm above.  If build ever
    // stops reading mds.json this arm will fail, surfacing the regression.
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"lint":{"rules":{"no-such-rule-xyzzy":"banana"}}}"#,
    )
    .unwrap();
    let out_bad = mds_bin()
        .arg("build")
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        !out_bad.status.success(),
        "positive-control: mds build must exit non-zero on an unknown severity \
         value ('banana') in mds.json — this proves load_config was reached in the \
         no-warning arm; stderr: {}",
        String::from_utf8_lossy(&out_bad.stderr)
    );
}

/// `mds check` must NOT emit an unknown-rule warning even
/// when `mds.json` names a lint rule that does not exist.
///
/// `mds check <FILE>` does not call `load_config` at all (see `run_check`);
/// it never reads `mds.json`.  The absence is structural, not a choice of the
/// asymmetry described above.
/// Non-vacuity: a positive-control arm confirms that even an
/// unknown SEVERITY value in `mds.json` leaves `mds check`'s exit code unchanged,
/// proving the file is not read rather than merely that a warning was declined.
#[test]
fn check_unknown_lint_rule_in_mds_json_emits_no_warning() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("tpl.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"lint":{"rules":{"no-such-rule-xyzzy":"warn"}}}"#,
    )
    .unwrap();

    let out = mds_bin()
        .arg("check")
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "mds check must succeed even with an unknown lint rule in mds.json; \
         stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("unknown lint rule"),
        "mds check must NOT emit an unknown-rule warning; stderr: {stderr}"
    );
    assert!(
        !stderr.contains("no-such-rule-xyzzy"),
        "mds check must NOT name the unknown rule in stderr; stderr: {stderr}"
    );

    // Positive-control arm: write mds.json with an unknown
    // SEVERITY value ("banana" is not a recognised Severity variant) — a config
    // that would cause `mds build` to exit non-zero (hard serde parse error).
    // `mds check <FILE>` must still exit 0, proving that check never reads
    // mds.json at all.  If check ever starts reading the config, this arm will
    // fail, surfacing the regression.
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"lint":{"rules":{"no-such-rule-xyzzy":"banana"}}}"#,
    )
    .unwrap();
    let out_bad = mds_bin()
        .arg("check")
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        out_bad.status.success(),
        "positive-control: mds check must still exit 0 with an unknown \
         severity in mds.json — check does not read the config; \
         stderr: {}",
        String::from_utf8_lossy(&out_bad.stderr)
    );
}

/// `mds fmt <DIR>` must NOT emit an unknown-rule warning even
/// when `mds.json` names a lint rule that does not exist.
///
/// `mds fmt <DIR>` calls `load_config` (in `run_fmt_directory`) and thus follows the same
/// code path as `mds build` and the startup of `mds watch` (watch.rs
/// `file_startup::startup_compile` and `dir_startup::arm_pre_read`).  A passing test
/// proves `load_config` returns `Ok` for configs with unknown rule names.
/// Note: `mds fmt <FILE>` does NOT call `load_config`; only the directory target
/// exercises this code path.
/// Non-vacuity: a positive-control arm confirms that an
/// unknown SEVERITY value causes `mds fmt <DIR>` to exit non-zero, proving
/// `load_config` was reached and the JSON was parsed in the no-warning arm.
#[test]
fn fmt_unknown_lint_rule_in_mds_json_emits_no_warning() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("tpl.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"lint":{"rules":{"no-such-rule-xyzzy":"warn"}}}"#,
    )
    .unwrap();

    // Target the DIRECTORY so load_config (called by `run_fmt_directory`) is reached.
    // Targeting a single file bypasses load_config entirely.
    let out = mds_bin()
        .arg("fmt")
        .arg(dir.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "mds fmt must succeed even with an unknown lint rule in mds.json; \
         stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("unknown lint rule"),
        "mds fmt must NOT emit an unknown-rule warning; stderr: {stderr}"
    );
    assert!(
        !stderr.contains("no-such-rule-xyzzy"),
        "mds fmt must NOT name the unknown rule in stderr; stderr: {stderr}"
    );

    // Positive-control arm: an unknown SEVERITY value is a hard
    // serde parse error in load_config (Severity is a closed enum).  mds fmt <DIR>
    // must exit non-zero, proving load_config was called in the no-warning arm above.
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"lint":{"rules":{"no-such-rule-xyzzy":"banana"}}}"#,
    )
    .unwrap();
    let out_bad = mds_bin()
        .arg("fmt")
        .arg(dir.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        !out_bad.status.success(),
        "positive-control: mds fmt <DIR> must exit non-zero on an unknown \
         severity value ('banana') in mds.json — this proves load_config was reached \
         in the no-warning arm; stderr: {}",
        String::from_utf8_lossy(&out_bad.stderr)
    );
}

/// #175: `mds.json`'s `lint.rules` map is read by the reader the bindings use for their
/// `rules` option, `mds::parse_rule_severities`, so an unknown spelling fails with its
/// error, which names the rule and the value as `lint.rules["<name>"]`, each escaped
/// with the WIRE escaper as the message is built — a hostile one shows as escape text,
/// never raw — and a value that is not a string is refused by its type. serde's derive
/// named the value but not the rule (`unknown variant ...`) and took `{"warn": null}`
/// as `warn`.
#[test]
fn mds_json_severity_goes_through_the_one_severity_parser() {
    let squash = |s: &str| {
        s.chars()
            .filter(|c| !c.is_whitespace() && *c != '\u{2502}')
            .collect::<String>()
    };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.mds"), "Hello!\n").unwrap();
    // The escaped spelling — backslash, `u`, `0077`, `arn` — an ESC-carrying value and
    // rule name, and ESC as the WIRE escaper shows it, all built at runtime (PF-018).
    let escaped_warn = format!("{}u0077arn", '\\');
    let hostile = format!("{}[31mBAD", '\x1b');
    let hostile_rule = format!("r{}x", '\x1b');
    let esc = format!("{}u001B", '\\');
    // The config as the CLI names it: `./mds.json`, `.\mds.json` on Windows.
    let config = std::path::Path::new(".").join("mds.json");
    let config = config.display();
    let rule = "unused-variable";
    let unknown = |name: &str, value: &str| {
        format!(
            "invalid mds.json at {config}: lint.rules[\"{name}\"]: unknown severity \
             \"{value}\"; expected \"off\", \"info\", \"warn\", or \"error\" at line 1 column"
        )
    };
    let not_a_string = |kind: &str| {
        format!(
            "invalid mds.json at {config}: lint.rules[\"{rule}\"] must be a severity \
             string, got {kind} at line 1 column"
        )
    };
    let rows = [
        // Control: a known spelling loads, and the build writes its output.
        (rule.to_string(), serde_json::json!("warn"), None),
        (
            rule.to_string(),
            serde_json::json!("Warn"),
            Some(unknown(rule, "Warn")),
        ),
        (
            rule.to_string(),
            serde_json::json!(escaped_warn),
            Some(unknown(rule, &escaped_warn)),
        ),
        (
            rule.to_string(),
            serde_json::json!(hostile),
            Some(unknown(rule, &format!("{esc}[31mBAD"))),
        ),
        (
            hostile_rule,
            serde_json::json!("bogus"),
            Some(unknown(&format!("r{esc}x"), "bogus")),
        ),
        (
            rule.to_string(),
            serde_json::json!({ "warn": null }),
            Some(not_a_string("object")),
        ),
        (
            rule.to_string(),
            serde_json::Value::Null,
            Some(not_a_string("null")),
        ),
    ];
    // Every row runs; the mismatches are reported together.
    let mut mismatches = Vec::new();
    for (name, value, expected) in rows {
        let rules = serde_json::Map::from_iter([(name.clone(), value.clone())]);
        let config = serde_json::json!({ "lint": { "rules": rules } });
        std::fs::write(dir.path().join("mds.json"), config.to_string()).unwrap();
        let _ = std::fs::remove_file(dir.path().join("out.md"));
        let out = mds_bin()
            .args(["build", "a.mds", "-o", "out.md"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        let row = format!("{name:?}: {value}");
        let Some(expected) = expected else {
            if !out.status.success() || !dir.path().join("out.md").is_file() {
                mismatches.push(format!("{row}: must build out.md; got: {stderr}"));
            }
            continue;
        };
        if out.status.code() != Some(1) || !squash(&stderr).contains(&squash(&expected)) {
            mismatches.push(format!(
                "{row}: expected exit 1 and {expected:?}; got {:?}: {stderr}",
                out.status.code()
            ));
        }
        if out.stderr.contains(&0x1Bu8) {
            mismatches.push(format!("{row}: raw ESC: {stderr}"));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

// ── Atomic build outputs (#227) ──────────────────────────────────────────────
//
// `mds build -o <file>` routes its write through `crate::output::atomic_write_file`
// (temp file in the target directory → fsync → rename). These tests pin the four
// user-visible consequences: a first build stays silent apart from `Compiled to`, the
// created file keeps the mode `std::fs::write` produced, an existing file keeps its own
// mode, a symlinked target is refused, and no failure path leaves a temp file behind.

/// Any `.mds-tmp-` prefixed entry directly inside `dir` (the temp-file prefix used by
/// `atomic_write_file`). Empty means the write left no residue.
fn temp_residue(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .expect("directory must be readable")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".mds-tmp-"))
        .collect()
}

/// T-B1: the first build into a nonexistent nested directory announces exactly one line.
///
/// Sentinel against a naive reroute: before #227 the primitive stat'd the target and
/// warned when it was absent, so a reroute that kept that warning would add a second
/// stderr line on every first build (#225). This test is GREEN on the pre-reroute tree
/// and must stay green.
#[test]
fn build_o_first_build_emits_only_compiled_to() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("in.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    let out = dir.path().join("new").join("dir").join("out.md");

    let output = mds_bin()
        .arg("build")
        .arg(&src)
        .arg("-o")
        .arg(&out)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "first build into a nested new directory must succeed; stderr: {stderr}"
    );
    let written = std::fs::read_to_string(&out).unwrap();
    assert!(
        written.contains("Hello!"),
        "the compiled artifact must be written; got: {written:?}"
    );

    let lines: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        lines.len(),
        1,
        "a first build must emit exactly one stderr line; got: {lines:?}"
    );
    assert!(
        lines[0].starts_with("Compiled to"),
        "the one line must be the `Compiled to` announce; got: {:?}",
        lines[0]
    );
    for forbidden in ["cannot get metadata", "cannot stat", "warning"] {
        assert!(
            !stderr.contains(forbidden),
            "a first build must not emit {forbidden:?}; got: {stderr:?}"
        );
    }
}

/// T-B2: a newly created output has the same mode `std::fs::write` would have produced
/// (umask-dependent, so it is compared against a live control in the same directory).
///
/// `#[cfg(unix)]`: Unix permission mode bits have no Windows equivalent (#147).
#[cfg(unix)]
#[test]
fn build_o_new_output_mode_matches_std_fs_write() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("in.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    let out = dir.path().join("out.md");
    let ctl = dir.path().join("ctl.md");
    std::fs::write(&ctl, "Hello!\n").unwrap();

    let output = mds_bin()
        .arg("build")
        .arg(&src)
        .arg("-o")
        .arg(&out)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "build must succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let got = std::fs::metadata(&out).unwrap().permissions().mode() & 0o777;
    let want = std::fs::metadata(&ctl).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        got, want,
        "a fresh build artifact must have the same mode std::fs::write produces \
         (got {got:o}, control {want:o})"
    );
}

/// T-B3: building over an existing output preserves that file's mode.
///
/// This is a pin: `std::fs::write` over an existing file also preserves the mode, so it
/// was already true before the reroute. It exists so a future change to the primitive
/// cannot quietly widen or narrow permissions on rebuild.
///
/// `#[cfg(unix)]`: Unix permission mode bits have no Windows equivalent (#147).
#[cfg(unix)]
#[test]
fn build_o_existing_output_mode_0640_preserved() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("in.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    let out = dir.path().join("out.md");
    std::fs::write(&out, "STALE").unwrap();
    std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o640)).unwrap();

    let output = mds_bin()
        .arg("build")
        .arg(&src)
        .arg("-o")
        .arg(&out)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "rebuild must succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mode = std::fs::metadata(&out).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o640, "rebuild must preserve mode 0640, got {mode:o}");
    let written = std::fs::read_to_string(&out).unwrap();
    assert!(
        written.contains("Hello!") && !written.contains("STALE"),
        "rebuild must replace the stale content; got: {written:?}"
    );
}

/// T-B4: `-o` at a symlink is refused; the link and its target are left untouched.
/// Positive control in the same test: the same build against the real file succeeds.
#[test]
fn build_o_symlinked_output_target_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("in.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    let real = dir.path().join("real.md");
    std::fs::write(&real, "REAL").unwrap();
    let link = dir.path().join("link.md");
    if !make_symlink(&real, &link) {
        return;
    }

    let refused = mds_bin()
        .arg("build")
        .arg(&src)
        .arg("-o")
        .arg(&link)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    let stderr = String::from_utf8(refused.stderr).unwrap();
    assert_ne!(
        refused.status.code(),
        Some(0),
        "building onto a symlink must fail; stderr: {stderr}"
    );
    assert!(
        stderr.contains("symlink"),
        "the refusal must say why; got: {stderr:?}"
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

    // Positive control: the same build against the real path is accepted.
    let ok = mds_bin()
        .arg("build")
        .arg(&src)
        .arg("-o")
        .arg(&real)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(
        ok.status.code(),
        Some(0),
        "control: building onto the real file must succeed; stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let updated = std::fs::read_to_string(&real).unwrap();
    assert!(
        updated.contains("Hello!") && !updated.contains("REAL"),
        "control: the real file must be updated; got: {updated:?}"
    );
}

/// T-B5: a failed write leaves the previous artifact intact and no temp file behind.
///
/// `#[cfg(unix)]`: provokes the write failure with a `0o555`-mode parent
/// directory; Windows' read-only attribute does not block creating files in a
/// directory, so this setup would not provoke the failure there (#147).
#[cfg(unix)]
#[test]
fn build_o_write_failure_preserves_existing_output_no_temp_residue() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("in.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    let out_dir = dir.path().join("d");
    std::fs::create_dir(&out_dir).unwrap();
    let out = out_dir.join("out.md");
    std::fs::write(&out, "OLD").unwrap();

    // Read-only parent: the temp file cannot be created, so the write fails before the
    // rename — exactly the crash window `atomic_write_file` exists to close.
    std::fs::set_permissions(&out_dir, std::fs::Permissions::from_mode(0o555)).unwrap();

    let output = mds_bin()
        .arg("build")
        .arg(&src)
        .arg("-o")
        .arg(&out)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    // Restore writability BEFORE asserting so a failing assertion cannot leave an
    // undeletable tempdir behind.
    let _ = std::fs::set_permissions(&out_dir, std::fs::Permissions::from_mode(0o755));

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        output.status.code(),
        Some(2),
        "a build into a read-only directory is an I/O failure, exit 2 (#157); \
         stderr: {stderr}"
    );
    assert!(
        stderr.contains("mds::io") && stderr.contains("out.md"),
        "the error must be mds::io and name the target file; got: {stderr:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        "OLD",
        "the previous artifact must survive a failed write"
    );
    assert!(
        temp_residue(&out_dir).is_empty(),
        "a failed write must leave no temp file; found: {:?}",
        temp_residue(&out_dir)
    );
}

/// T-B6: a successful build leaves no temp file behind either.
#[test]
fn build_o_success_leaves_no_temp_residue() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("in.mds");
    std::fs::write(&src, "Hello!\n").unwrap();
    let out = dir.path().join("out.md");

    let output = mds_bin()
        .arg("build")
        .arg(&src)
        .arg("-o")
        .arg(&out)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "build must succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        std::fs::read_to_string(&out).unwrap().contains("Hello!"),
        "non-vacuity: the artifact must actually have been written"
    );
    assert!(
        temp_residue(dir.path()).is_empty(),
        "a successful write must leave no temp file; found: {:?}",
        temp_residue(dir.path())
    );
}

/// T-B7: a bare `-o out.md` resolves against the process cwd (the temp-file directory is
/// `effective_parent`, which maps "" to ".").
#[test]
fn build_o_bare_filename_writes_in_cwd() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("in.mds"), "Hello!\n").unwrap();

    let output = mds_bin()
        .current_dir(dir.path())
        .args(["build", "in.mds", "-o", "out.md"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "bare-filename -o must succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        std::fs::read_to_string(dir.path().join("out.md"))
            .unwrap()
            .contains("Hello!"),
        "out.md must be written in the process cwd"
    );
    assert!(
        temp_residue(dir.path()).is_empty(),
        "no temp residue; found: {:?}",
        temp_residue(dir.path())
    );
}

// ── #425: output over the entry file is refused ──────────────────────────────

mod entry_overwrite {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn source_map_routes_refuse_the_entry_and_protect_the_vars_file() {
        for (flags, config, inline) in [
            (&["--source-map"][..], "{}", false),
            (&["--source-map", "--inline"][..], "{}", true),
            (&[][..], r#"{"build":{"source_map":true}}"#, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            std::fs::write(root.join("page.md"), PAGE).unwrap();
            std::fs::write(root.join("mds.json"), config).unwrap();
            let before = snapshot(root);

            let mut args = vec!["build", "page.md", "-o", "page.md"];
            args.extend_from_slice(flags);
            let (code, stdout, stderr) = run_in(root, &args);
            assert_eq!(code, Some(2), "{args:?}: {stderr}");
            assert_refused(&stderr, "page.md", &args.join(" "));
            assert!(stdout.is_empty(), "{args:?}: {stdout}");
            assert_eq!(snapshot(root), before, "{args:?}: {stderr}");
            assert!(!root.join("page.md.map").exists(), "{args:?}");

            args[3] = "other.md";
            let (code, stdout, stderr) = run_in(root, &args);
            assert_eq!(code, Some(0), "{args:?}: {stderr}");
            assert!(stdout.is_empty(), "{args:?}: {stdout}");
            let content = std::fs::read_to_string(root.join("other.md")).unwrap();
            if inline {
                assert!(content.starts_with(COMPILED), "{content}");
                assert!(content.contains("<!--# sourceMappingURL=data:application/json;base64,"));
                assert!(!root.join("other.md.map").exists());
            } else {
                assert_eq!(content, COMPILED);
                let map = std::fs::read(root.join("other.md.map")).unwrap();
                let map: serde_json::Value = serde_json::from_slice(&map).unwrap();
                assert_eq!(map["file"], "other.md");
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("page.md"), PAGE).unwrap();
        std::fs::write(root.join("mds.json"), "{}").unwrap();
        let vars = r#"{"name":"Vars"}"#;
        std::fs::write(root.join("out.md.map"), vars).unwrap();
        let mut args = [
            "build",
            "page.md",
            "--vars",
            "out.md.map",
            "-o",
            "out.md",
            "--source-map",
        ];
        let (code, stdout, stderr) = run_in(root, &args);
        assert_eq!(code, Some(2), "{stderr}");
        assert!(stdout.is_empty(), "{stdout}");
        assert!(stderr.contains("mds::io"), "{stderr}");
        assert!(
            stderr.contains("cannot write out.md.map: refusing to replace a file this run reads"),
            "{stderr}"
        );
        let output = "---\nname: X\n---\nHello Vars!\n";
        assert_eq!(
            std::fs::read_to_string(root.join("out.md")).unwrap(),
            output
        );
        assert_eq!(
            std::fs::read_to_string(root.join("out.md.map")).unwrap(),
            vars
        );

        args[5] = "other.md";
        let (code, stdout, stderr) = run_in(root, &args);
        assert_eq!(code, Some(0), "{stderr}");
        assert!(stdout.is_empty(), "{stdout}");
        assert_eq!(
            std::fs::read_to_string(root.join("other.md")).unwrap(),
            output
        );
        let map = std::fs::read(root.join("other.md.map")).unwrap();
        let map: serde_json::Value = serde_json::from_slice(&map).unwrap();
        assert_eq!(map["file"], "other.md");
        assert_eq!(
            std::fs::read_to_string(root.join("out.md.map")).unwrap(),
            vars
        );
    }

    /// A `.md` entry that declares `type: mds`: it compiles to Markdown, so its default
    /// output name is its own name.
    pub(super) const PAGE: &str = "---\ntype: mds\nname: X\n---\nHello {{name}}!\n";
    /// What `PAGE` compiles to.
    pub(super) const COMPILED: &str = "---\nname: X\n---\nHello X!\n";

    /// Run `mds` in `dir`: `(exit code, stdout, stderr)`.
    fn run_in(dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
        let output = mds_bin()
            .current_dir(dir)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    /// Every entry under `dir` — path, and its bytes (a symlink or directory by kind) —
    /// sorted: equal snapshots mean a run created, removed and rewrote nothing.
    pub(super) fn snapshot(dir: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
            assert!(depth < 8, "fixture trees are shallow");
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let rel = path.strip_prefix(root).unwrap().to_path_buf();
                let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
                if kind.is_file() {
                    out.push((rel, Some(std::fs::read(&path).unwrap())));
                } else {
                    out.push((rel, None));
                    if kind.is_dir() {
                        walk(root, &path, depth + 1, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, dir, 0, &mut out);
        out.sort();
        out
    }

    /// `stderr` is the #425 refusal naming the entry exactly as `typed`.
    pub(super) fn assert_refused(stderr: &str, typed: &str, label: &str) {
        let squash = |s: &str| {
            s.chars()
                .filter(|c| !c.is_whitespace() && *c != '\u{2502}')
                .collect::<String>()
        };
        assert!(
            stderr.contains("mds::io"),
            "{label}: mds::io; got: {stderr}"
        );
        let expected = format!(
            "output would overwrite the entry file: \"{typed}\"; \
             write it elsewhere with -o <file> or --out-dir <dir>"
        );
        assert!(
            squash(stderr).contains(&squash(&expected)),
            "{label}: expected {expected:?}; got: {stderr}"
        );
    }

    /// `mds build page.md` for a `.md` entry that declares `type: mds`, with no output
    /// flag, resolves its output to `page.md` — the entry itself. It is refused
    /// (`mds::io`, exit 2) before anything is written: the source stays byte-identical,
    /// where it used to be replaced by its compiled form (exit 0), which no longer
    /// declares `type: mds`, so the next build failed. Control: `-o out.md` builds.
    #[test]
    fn build_refuses_to_write_over_a_markdown_entry() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("page.md"), PAGE).unwrap();
        let before = snapshot(dir.path());

        let (code, stdout, stderr) = run_in(dir.path(), &["build", "page.md"]);
        assert_eq!(code, Some(2), "stderr: {stderr}");
        assert_refused(&stderr, "page.md", "build page.md");
        assert!(stdout.is_empty(), "nothing on stdout; got: {stdout}");
        assert_eq!(snapshot(dir.path()), before, "nothing is written");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("page.md")).unwrap(),
            PAGE
        );

        let (code, _, stderr) = run_in(dir.path(), &["build", "page.md", "-o", "out.md"]);
        assert_eq!(code, Some(0), "control: stderr: {stderr}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("out.md")).unwrap(),
            COMPILED
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("page.md")).unwrap(),
            PAGE
        );
    }

    /// Every output-path route that lands on the entry file is refused, whichever way
    /// either side is spelled — the two are compared as the files they name, canonical
    /// with canonical: the default route, `--out-dir` naming the entry's directory,
    /// `mds.json` `build.output_dir`, `-o` naming the entry (a `.mds` entry too, and a
    /// case variant on a case-insensitive volume), a symlinked directory leading back
    /// to it, and a `..` after a directory that does not exist yet — the write would
    /// create it, and come back out of it onto the entry. The message names the entry
    /// as typed. Every other output writes, through a directory it creates too.
    #[test]
    fn build_refuses_every_output_route_that_lands_on_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join("cfg")).unwrap();
        std::fs::write(root.join("page.md"), PAGE).unwrap();
        std::fs::write(root.join("e.mds"), "E\n").unwrap();
        std::fs::write(root.join("cfg").join("page.md"), PAGE).unwrap();
        std::fs::write(
            root.join("cfg").join("mds.json"),
            r#"{"build":{"output_dir":"."}}"#,
        )
        .unwrap();
        let linked = make_symlink(root, &root.join("lnk"));
        let abs_dir = root.display().to_string();
        let abs_page = root.join("page.md").display().to_string();
        let case_insensitive = root.join("PAGE.md").exists();

        let mut rows: Vec<(Vec<&str>, &str)> = vec![
            (vec!["build", "page.md"], "page.md"),
            (vec!["build", "./page.md"], "./page.md"),
            (vec!["build", "sub/../page.md"], "sub/../page.md"),
            (vec!["build", abs_page.as_str()], abs_page.as_str()),
            (vec!["build", "page.md", "--out-dir", "."], "page.md"),
            (
                vec!["build", "page.md", "--out-dir", abs_dir.as_str()],
                "page.md",
            ),
            (vec!["build", "page.md", "--out-dir", "sub/.."], "page.md"),
            (vec!["build", "cfg/page.md"], "cfg/page.md"),
            (vec!["build", "page.md", "-o", "page.md"], "page.md"),
            (
                vec!["build", "page.md", "-o", "./sub/../page.md"],
                "page.md",
            ),
            (vec!["build", "page.md", "-o", abs_page.as_str()], "page.md"),
            (vec!["build", "e.mds", "-o", "e.mds"], "e.mds"),
            (vec!["build", "e.mds", "-o", "sub/../e.mds"], "e.mds"),
            // A directory that does not exist yet: nothing is created either.
            (
                vec!["build", "page.md", "-o", "newdir/../page.md"],
                "page.md",
            ),
            (
                vec!["build", "page.md", "-o", "a/b/../../page.md"],
                "page.md",
            ),
            (vec!["build", "e.mds", "-o", "new/../e.mds"], "e.mds"),
            (
                vec!["build", "page.md", "--out-dir", "newdir/.."],
                "page.md",
            ),
        ];
        if case_insensitive {
            rows.push((vec!["build", "page.md", "-o", "PAGE.md"], "page.md"));
            // A case variant, reached back out of a directory the write would create.
            rows.push((
                vec!["build", "page.md", "-o", "newdir/../PAGE.md"],
                "page.md",
            ));
            rows.push((
                vec!["build", "PAGE.md", "--out-dir", "newdir/.."],
                "PAGE.md",
            ));
        }
        if linked {
            rows.push((vec!["build", "page.md", "-o", "lnk/page.md"], "page.md"));
            rows.push((
                vec!["build", "lnk/page.md", "--out-dir", "."],
                "lnk/page.md",
            ));
            // Out of a directory the write would create, then through an existing link.
            rows.push((
                vec!["build", "page.md", "-o", "newdir/../lnk/page.md"],
                "page.md",
            ));
        }

        let before = snapshot(root);
        for (args, typed) in &rows {
            let label = args.join(" ");
            let (code, stdout, stderr) = run_in(root, args);
            assert_eq!(code, Some(2), "{label}: stderr: {stderr}");
            assert_refused(&stderr, typed, &label);
            assert!(stdout.is_empty(), "{label}: stdout: {stdout}");
            assert_eq!(snapshot(root), before, "{label}: nothing is written");
        }

        // A symlink AT the output path is the directory entry a write would replace, not
        // the entry it points to: the write's own symlink refusal answers it (`mds::io`,
        // exit 2), and the entry is untouched either way.
        if make_symlink(&root.join("page.md"), &root.join("page_link.md")) {
            let before = snapshot(root);
            let (code, _, stderr) = run_in(root, &["build", "page.md", "-o", "page_link.md"]);
            assert_eq!(code, Some(2), "-o page_link.md: stderr: {stderr}");
            assert!(
                stderr.contains("refusing to replace a symlink")
                    && !stderr.contains("overwrite the entry"),
                "-o page_link.md: stderr: {stderr}"
            );
            assert_eq!(
                snapshot(root),
                before,
                "-o page_link.md: nothing is written"
            );
            std::fs::remove_file(root.join("page_link.md")).unwrap();
        }

        // A hard link to the entry is another name for the same file, not the entry's
        // path, so the entry refusal does not answer it; but the file it names declares
        // `type: mds`, so the write refuses it as an MDS module (#425), and both names
        // keep their content.
        if std::fs::hard_link(root.join("page.md"), root.join("page_hl.md")).is_ok() {
            let (code, _, stderr) = run_in(root, &["build", "page.md", "-o", "page_hl.md"]);
            assert_eq!(code, Some(2), "-o page_hl.md: stderr: {stderr}");
            assert!(
                stderr.contains("cannot write page_hl.md: refusing to replace an MDS module")
                    && !stderr.contains("overwrite the entry"),
                "-o page_hl.md: stderr: {stderr}"
            );
            assert_eq!(
                std::fs::read_to_string(root.join("page_hl.md")).unwrap(),
                PAGE
            );
            assert_eq!(
                std::fs::read_to_string(root.join("page.md")).unwrap(),
                PAGE,
                "-o page_hl.md: the entry keeps its content"
            );
            std::fs::remove_file(root.join("page_hl.md")).unwrap();
        }

        // Controls: every other output writes, and so does `-o -`.
        let (code, stdout, stderr) = run_in(root, &["build", "page.md", "-o", "-"]);
        assert_eq!(code, Some(0), "-o -: stderr: {stderr}");
        assert_eq!(stdout, COMPILED);
        assert_eq!(snapshot(root), before, "-o - writes no file");
        for (args, written, content) in [
            (
                &["build", "page.md", "-o", "out.md"][..],
                "out.md",
                COMPILED,
            ),
            (
                &["build", "page.md", "--out-dir", "out"],
                "out/page.md",
                COMPILED,
            ),
            (&["build", "e.mds"], "e.md", "E\n"),
            (
                &["build", "cfg/page.md", "-o", "cfg/out.md"],
                "cfg/out.md",
                COMPILED,
            ),
            // The entry's own name inside a directory the write creates is another file.
            (
                &["build", "page.md", "-o", "fresh/page.md"],
                "fresh/page.md",
                COMPILED,
            ),
        ] {
            let (code, _, stderr) = run_in(root, args);
            assert_eq!(code, Some(0), "{args:?}: stderr: {stderr}");
            assert_eq!(
                std::fs::read_to_string(root.join(written)).unwrap(),
                content,
                "{args:?}"
            );
        }
        if !case_insensitive {
            // A case-sensitive volume: `PAGE.md` is another file, and it is written.
            let (code, _, stderr) = run_in(root, &["build", "page.md", "-o", "PAGE.md"]);
            assert_eq!(code, Some(0), "-o PAGE.md: stderr: {stderr}");
            assert_eq!(
                std::fs::read_to_string(root.join("PAGE.md")).unwrap(),
                COMPILED
            );
        }
        assert_eq!(std::fs::read_to_string(root.join("page.md")).unwrap(), PAGE);
        assert_eq!(std::fs::read_to_string(root.join("e.mds")).unwrap(), "E\n");
        assert_eq!(
            std::fs::read_to_string(root.join("cfg").join("page.md")).unwrap(),
            PAGE
        );
    }

    /// The `-o` extension-mismatch warning for `path` — it announces the write.
    pub(super) fn extension_warning(path: &str) -> String {
        format!(
            "warning: output path '{path}' has extension '.mds' but compiled output is \
             markdown (.md); writing to '{path}' anyway"
        )
    }

    /// The #425 refusal is all `mds build` says about an output that is the entry: the
    /// `-o` extension-mismatch warning, which announces the write (`… writing to
    /// '<path>' anyway`), is not printed for a write that is refused. Control: an `-o`
    /// with the same mismatched extension that is not the entry still gets the warning,
    /// and is written.
    #[test]
    fn build_refusal_is_not_preceded_by_the_extension_warning() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("e.mds"), "E\n").unwrap();
        let before = snapshot(root);

        for target in ["e.mds", "sub/../e.mds"] {
            let label = format!("build e.mds -o {target}");
            let (code, _, stderr) = run_in(root, &["build", "e.mds", "-o", target]);
            assert_eq!(code, Some(2), "{label}: stderr: {stderr}");
            assert_refused(&stderr, "e.mds", &label);
            assert!(
                !stderr.contains("warning:"),
                "{label}: no warning announces a write that is refused; stderr: {stderr}"
            );
        }
        assert_eq!(snapshot(root), before, "nothing is written");

        let (code, _, stderr) = run_in(root, &["build", "e.mds", "-o", "other.mds"]);
        assert_eq!(code, Some(0), "control: stderr: {stderr}");
        assert!(
            stderr.contains(&extension_warning("other.mds")),
            "control: the warning still announces a write that happens; stderr: {stderr}"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("other.mds")).unwrap(),
            "E\n"
        );
        assert_eq!(std::fs::read_to_string(root.join("e.mds")).unwrap(), "E\n");
    }
}

// ── #390: what a run resolves against the working directory ─────────────────

mod working_directory {
    #[cfg(unix)]
    use super::entry_overwrite::snapshot;
    use super::*;
    use std::io::{Read, Write};
    #[cfg(unix)]
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// The words mds-core refuses a string compile with when it needs the working
    /// directory and cannot determine it; the CLI refuses a relative output location in
    /// the same words.
    #[cfg(unix)]
    const CANNOT_DETERMINE: &str = "cannot determine current directory: ";

    /// One finished run of `mds`.
    struct Run {
        code: Option<i32>,
        stdout: String,
        stderr: String,
    }

    /// `s` without whitespace or miette's `│` frame marker, so a message miette wrapped
    /// compares equal to the unwrapped one.
    #[cfg(unix)]
    fn squash(s: &str) -> String {
        s.chars()
            .filter(|c| !c.is_whitespace() && *c != '\u{2502}')
            .collect()
    }

    /// Run `cmd` to its end with `stdin` as its input.
    ///
    /// Bounded: a run still going after 20 s — a `watch` expected to stop at startup that
    /// started watching instead — is killed and fails the test rather than hanging the
    /// suite.
    fn run_bounded(cmd: &mut Command, stdin: &[u8]) -> Run {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn mds");
        let mut input = child.stdin.take().expect("stdin is piped");
        // A run that stops before it reads stdin closes it; that write failing is not
        // what a test here is about.
        let _ = input.write_all(stdin);
        drop(input);
        let drain = |mut pipe: Box<dyn Read + Send>| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                String::from_utf8_lossy(&buf).into_owned()
            })
        };
        let stdout = drain(Box::new(child.stdout.take().expect("stdout is piped")));
        let stderr = drain(Box::new(child.stderr.take().expect("stderr is piped")));
        // Bounded: at most 20 s of 10 ms polls.
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = child.try_wait().expect("poll mds") {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "mds was still running after 20 s; stderr:\n{}",
                    stderr.join().unwrap()
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        Run {
            code: status.code(),
            stdout: stdout.join().unwrap(),
            stderr: stderr.join().unwrap(),
        }
    }

    /// Run `mds` with `args` in `gone`, a directory the child removes right before `mds`
    /// starts: the run's working directory no longer exists.
    ///
    /// std changes into `gone` before it runs the closure below. Were that order ever
    /// reversed, the change would fail once the directory is gone, and the spawn with it,
    /// so the test would fail rather than run somewhere else.
    #[cfg(unix)]
    fn run_where_the_working_directory_is_gone(gone: &Path, args: &[&str], stdin: &[u8]) -> Run {
        use std::os::unix::ffi::OsStrExt as _;
        use std::os::unix::process::CommandExt as _;

        std::fs::create_dir(gone).expect("create the working directory the child removes");
        let target = std::ffi::CString::new(gone.as_os_str().as_bytes())
            .expect("a temporary path holds no NUL");
        let mut cmd = mds_bin();
        cmd.current_dir(gone).args(args);
        // SAFETY: the closure runs in the forked child just before `exec`, where only
        // async-signal-safe work is sound: `rmdir` is a thin wrapper around its system call
        // that takes no lock and allocates nothing, and the path it reads was allocated
        // before the fork. The closure touches none of the parent's state.
        unsafe {
            cmd.pre_exec(move || {
                if libc::rmdir(target.as_ptr()) == 0 {
                    Ok(())
                } else {
                    Err(std::io::Error::last_os_error())
                }
            });
        }
        let run = run_bounded(&mut cmd, stdin);
        assert!(
            !gone.exists(),
            "control: the run's working directory was gone; stderr: {}",
            run.stderr
        );
        run
    }

    /// A run refused because the working directory it resolves a relative output
    /// location against is gone: `mds::io`, exit 2, in mds-core's words, nothing on
    /// stdout.
    #[cfg(unix)]
    fn assert_refused_for_the_working_directory(run: &Run, label: &str) {
        assert_eq!(run.code, Some(2), "{label}: stderr: {}", run.stderr);
        assert!(
            run.stderr.contains("mds::io"),
            "{label}: mds::io; stderr: {}",
            run.stderr
        );
        assert!(
            squash(&run.stderr).contains(&squash(CANNOT_DETERMINE)),
            "{label}: refused in mds-core's words {CANNOT_DETERMINE:?}; stderr: {}",
            run.stderr
        );
        assert!(
            run.stdout.is_empty(),
            "{label}: nothing on stdout; got: {}",
            run.stdout
        );
    }

    /// A tree to build from, by absolute paths, so that no argument but the output
    /// location depends on the working directory: `page.mds` and `src/a.mds`.
    #[cfg(unix)]
    fn tree(root: &Path) -> (String, String) {
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("page.mds"), "Hello!\n").unwrap();
        std::fs::write(root.join("src").join("a.mds"), "A\n").unwrap();
        (
            root.join("page.mds").to_str().unwrap().to_owned(),
            root.join("src").to_str().unwrap().to_owned(),
        )
    }

    /// Where the working directory is gone, `mds build` cannot resolve a relative output
    /// location, and refuses it before anything is written — `mds::io`, exit 2, in the
    /// words mds-core uses for the same failure — instead of resolving it against `.`,
    /// whatever directory that turns out to be (#390): a relative `--out-dir` in file and
    /// directory mode, a relative `-o`, and `-o -` with an inline source map, whose
    /// `sources` are relative to the working directory.
    ///
    /// Control: each run writes its output from a working directory that exists.
    ///
    /// Unix-only: Windows cannot remove a directory that is a process's working directory.
    #[cfg(unix)]
    #[test]
    fn a_relative_output_location_is_refused_where_the_working_directory_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("tree");
        let (page, src) = tree(&root);
        let before = snapshot(&root);
        let runs: [&[&str]; 4] = [
            &["build", page.as_str(), "--out-dir", "out"],
            &["build", page.as_str(), "-o", "out.md"],
            &["build", src.as_str(), "--out-dir", "out"],
            &[
                "build",
                page.as_str(),
                "-o",
                "-",
                "--source-map",
                "--inline",
            ],
        ];
        for (i, args) in runs.iter().enumerate() {
            let gone = dir.path().join(format!("gone{i}"));
            let run = run_where_the_working_directory_is_gone(&gone, args, b"");
            let label = format!("{args:?}");
            assert_refused_for_the_working_directory(&run, &label);
            assert_eq!(snapshot(&root), before, "{label}: nothing is written");
        }

        let live = dir.path().join("live");
        std::fs::create_dir(&live).unwrap();
        for (args, written) in [
            (runs[0], "out/page.md"),
            (runs[1], "out.md"),
            (runs[2], "out/a.md"),
        ] {
            let run = run_bounded(mds_bin().current_dir(&live).args(args), b"");
            assert_eq!(
                run.code,
                Some(0),
                "control {args:?}: stderr: {}",
                run.stderr
            );
            assert!(live.join(written).is_file(), "control {args:?}: {written}");
        }
        let run = run_bounded(mds_bin().current_dir(&live).args(runs[3]), b"");
        assert_eq!(run.code, Some(0), "control: stderr: {}", run.stderr);
        assert!(
            run.stdout.contains("Hello!") && run.stdout.contains("sourceMappingURL"),
            "control: the output and its map on stdout; got: {}",
            run.stdout
        );
    }

    /// Where the working directory is gone, `mds watch` with a relative `--out-dir` stops
    /// at startup — `mds::io`, exit 2, in mds-core's words, nothing written — in file and
    /// directory mode, where it used to report the failed write and keep watching,
    /// failing again on every rebuild (#390).
    ///
    /// Control: from a working directory that exists, the same session writes its output
    /// before it reports readiness.
    ///
    /// Unix-only: Windows cannot remove a directory that is a process's working directory.
    #[cfg(unix)]
    #[test]
    fn watch_with_a_relative_out_dir_stops_at_startup_where_the_working_directory_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("tree");
        let (page, src) = tree(&root);
        let before = snapshot(&root);
        let sessions: [&[&str]; 2] = [
            &[
                "watch",
                page.as_str(),
                "--out-dir",
                "out",
                "--debounce",
                "0",
            ],
            &["watch", src.as_str(), "--out-dir", "out", "--debounce", "0"],
        ];
        for (i, args) in sessions.iter().enumerate() {
            let gone = dir.path().join(format!("gone{i}"));
            let run = run_where_the_working_directory_is_gone(&gone, args, b"");
            let label = format!("{args:?}");
            assert_refused_for_the_working_directory(&run, &label);
            assert_eq!(snapshot(&root), before, "{label}: nothing is written");
        }

        for (i, (args, written)) in [(sessions[0], "out/page.md"), (sessions[1], "out/a.md")]
            .into_iter()
            .enumerate()
        {
            let live = dir.path().join(format!("live{i}"));
            std::fs::create_dir(&live).unwrap();
            let (child, tap, _) = spawn_watch_ready(
                mds_bin()
                    .current_dir(&live)
                    .args(args)
                    .arg("-q")
                    .stdout(Stdio::null()),
            );
            let _child = ChildGuard(child);
            assert!(
                live.join(written).is_file(),
                "control {args:?}: {written} before readiness; stderr:\n{}",
                tap.text()
            );
        }
    }

    /// With the working directory gone, a relative output location and a stdin source —
    /// resolved by the CLI and by mds-core — fail in the same words, code and exit, so
    /// one failure reads the same whichever of them meets it (#390).
    ///
    /// Unix-only: Windows cannot remove a directory that is a process's working directory.
    #[cfg(unix)]
    #[test]
    fn a_working_directory_that_is_gone_reads_the_same_through_the_cli_and_mds_core() {
        let dir = tempfile::tempdir().unwrap();
        let (page, _) = tree(&dir.path().join("tree"));
        let core = run_where_the_working_directory_is_gone(
            &dir.path().join("gone-stdin"),
            &["build", "-"],
            b"Hello!\n",
        );
        let cli = run_where_the_working_directory_is_gone(
            &dir.path().join("gone-out-dir"),
            &["build", page.as_str(), "--out-dir", "out"],
            b"",
        );
        assert_refused_for_the_working_directory(&core, "control: mds-core, stdin");
        assert_eq!(cli.code, core.code, "cli: stderr: {}", cli.stderr);
        assert_eq!(
            cli.stderr, core.stderr,
            "the CLI's refusal reads exactly as mds-core's"
        );
    }

    /// A run that resolves nothing against the working directory still works where it is
    /// gone: an output beside an absolute source, and stdout without a source map. Only
    /// a relative location is refused (#390).
    ///
    /// Unix-only: Windows cannot remove a directory that is a process's working directory.
    #[cfg(unix)]
    #[test]
    fn a_run_with_no_relative_location_works_where_the_working_directory_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("tree");
        let (page, _) = tree(&root);
        let run = run_where_the_working_directory_is_gone(
            &dir.path().join("gone-stdout"),
            &["build", page.as_str(), "-o", "-"],
            b"",
        );
        assert_eq!(run.code, Some(0), "-o -: stderr: {}", run.stderr);
        assert!(run.stdout.contains("Hello!"), "-o -: got: {}", run.stdout);
        let run = run_where_the_working_directory_is_gone(
            &dir.path().join("gone-beside"),
            &["build", page.as_str()],
            b"",
        );
        assert_eq!(run.code, Some(0), "beside: stderr: {}", run.stderr);
        assert_eq!(
            std::fs::read_to_string(root.join("page.md")).unwrap(),
            "Hello!\n"
        );
    }

    /// With no file argument, every subcommand looks for the one `.mds` file in the
    /// working directory and names it as found there — `solo.mds`, exactly as the run
    /// typed `solo.mds` would, not by the absolute path of the directory the run happens
    /// to be in, which the user never typed (#390).
    ///
    /// Control: typed as an absolute path, the file is named by it.
    #[test]
    fn auto_detection_names_the_file_as_found_in_the_working_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("solo.mds"), "Solo\n").unwrap();
        let tmp_name = dir.path().file_name().unwrap().to_str().unwrap();

        for (args, banner) in [
            (&["build"][..], "Building solo.mds\n"),
            (&["fmt", "--check"][..], "Formatting solo.mds\n"),
        ] {
            let found = run_bounded(mds_bin().current_dir(dir.path()).args(args), b"");
            let typed = run_bounded(
                mds_bin().current_dir(dir.path()).args(args).arg("solo.mds"),
                b"",
            );
            assert_eq!(found.code, Some(0), "{args:?}: stderr: {}", found.stderr);
            assert_eq!(
                typed.code,
                Some(0),
                "{args:?} solo.mds: stderr: {}",
                typed.stderr
            );
            assert_eq!(
                found.stderr,
                format!("{banner}{}", typed.stderr),
                "{args:?}: the file is named as typing `solo.mds` names it"
            );
            assert!(
                !found.stderr.contains(tmp_name),
                "{args:?}: no absolute path; stderr: {}",
                found.stderr
            );
            assert!(
                found.stdout.is_empty(),
                "{args:?}: stdout: {}",
                found.stdout
            );
        }
        assert!(dir.path().join("solo.md").is_file());

        let typed = dir.path().join("solo.mds");
        let run = run_bounded(mds_bin().arg("build").arg(&typed), b"");
        assert_eq!(run.code, Some(0), "control: stderr: {}", run.stderr);
        assert!(
            run.stderr.contains(&format!(
                "Compiled to {}",
                dir.path().join("solo.md").display()
            )),
            "control: a path typed absolute is named by it; stderr: {}",
            run.stderr
        );
    }

    /// Auto-detection in a working directory it cannot list names that directory as `.`
    /// and is an I/O failure — `mds::io`, exit 2 — under every subcommand that auto-
    /// detects, where it was an uncoded error, exit 1 (`lint`: 2) that showed the
    /// directory's absolute path (#390).
    ///
    /// Control: once the directory can be listed again, the same run finds the file.
    ///
    /// Unix-only: it takes the directory's read permission away with a mode.
    #[cfg(unix)]
    #[test]
    fn auto_detection_in_a_working_directory_it_cannot_list_names_it_as_a_dot() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("cwd");
        std::fs::create_dir(&cwd).unwrap();
        std::fs::write(cwd.join("solo.mds"), "Solo\n").unwrap();
        // Search without read: a process can work in the directory but not list it.
        std::fs::set_permissions(&cwd, std::fs::Permissions::from_mode(0o100)).unwrap();
        if std::fs::read_dir(&cwd).is_ok() {
            let _ = std::fs::set_permissions(&cwd, std::fs::Permissions::from_mode(0o755));
            eprintln!(
                "skipped: {} can be listed at mode 0o100 (running as root?)",
                cwd.display()
            );
            return;
        }
        let runs: Vec<(&str, Run)> = ["build", "check", "fmt", "lint", "watch"]
            .into_iter()
            .map(|sub| (sub, run_bounded(mds_bin().current_dir(&cwd).arg(sub), b"")))
            .collect();
        // Restore the mode BEFORE asserting, so a failing assertion cannot leave a
        // directory the temp-dir cleanup cannot list.
        std::fs::set_permissions(&cwd, std::fs::Permissions::from_mode(0o755)).unwrap();

        let tmp_name = dir.path().file_name().unwrap().to_str().unwrap();
        for (sub, run) in &runs {
            assert_eq!(run.code, Some(2), "{sub}: stderr: {}", run.stderr);
            assert!(
                run.stderr.contains("mds::io"),
                "{sub}: mds::io; stderr: {}",
                run.stderr
            );
            assert!(
                squash(&run.stderr).contains(&squash("cannot read directory .: ")),
                "{sub}: the directory is named `.`; stderr: {}",
                run.stderr
            );
            assert!(
                !run.stderr.contains(tmp_name),
                "{sub}: no absolute path; stderr: {}",
                run.stderr
            );
        }

        let run = run_bounded(mds_bin().current_dir(&cwd).arg("build"), b"");
        assert_eq!(run.code, Some(0), "control: stderr: {}", run.stderr);
        assert!(cwd.join("solo.md").is_file(), "control: solo.md is built");
    }
}

/// A stale sidecar whose name is too long for the file system is no file (#160): `mds
/// build <stem>.mds` with a 250-byte stem writes `<stem>.md` (253 bytes), and its sidecar
/// `<stem>.md.map` (257 bytes) cannot exist, so there is no stale map to look at and the
/// build exits 0. Control: with a 248-byte stem the sidecar's name fits (255 bytes), and
/// the map a `--source-map` build wrote is removed by the next build without it.
///
/// Unix-only: it is sized to the 255-byte name limit of unix file systems; on Windows a
/// name too long is pinned by the `write.rs` unit test
/// `a_name_too_long_for_the_file_system_is_nothing_to_remove`.
#[cfg(unix)]
#[test]
fn a_stale_map_name_too_long_for_the_file_system_is_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let build = |args: &[&str]| {
        let out = mds_bin()
            .current_dir(dir.path())
            .arg("build")
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let long = "x".repeat(250);
    std::fs::write(dir.path().join(format!("{long}.mds")), "Hello\n").unwrap();
    let (code, stderr) = build(&[&format!("{long}.mds")]);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join(format!("{long}.md"))).unwrap(),
        "Hello\n"
    );

    let fits = "w".repeat(248);
    let (src, map) = (
        format!("{fits}.mds"),
        dir.path().join(format!("{fits}.md.map")),
    );
    std::fs::write(dir.path().join(&src), "Hello\n").unwrap();
    let (code, stderr) = build(&[&src, "--source-map"]);
    assert_eq!(code, Some(0), "control: stderr: {stderr}");
    assert!(
        map.is_file(),
        "control: the sidecar is written; stderr: {stderr}"
    );
    let (code, stderr) = build(&[&src]);
    assert_eq!(code, Some(0), "control: stderr: {stderr}");
    assert!(
        !map.exists(),
        "control: the stale sidecar is removed; stderr: {stderr}"
    );
}

// ── #425: an output never replaces an MDS module ─────────────────────────────

mod module_overwrite {
    use super::*;
    use std::path::Path;

    /// An MDS module: a `.md` file whose frontmatter declares `type: mds`, as a template
    /// imports one.
    pub(super) const MODULE: &str = "---\ntype: mds\nname: X\n---\nHi {{name}}\n";

    /// Run `mds build` in `dir` with `args`: `(exit code, stderr)`.
    pub(super) fn build_in(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
        let out = mds_bin()
            .current_dir(dir)
            .arg("build")
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// `text` without whitespace or miette's frame, which wraps a long message.
    pub(super) fn squash(text: &str) -> String {
        text.chars()
            .filter(|c| !c.is_whitespace() && *c != '\u{2502}')
            .collect()
    }

    /// Whether `stderr` refuses, as `mds::io`, a write of `shown` with `cause`.
    pub(super) fn refuses(stderr: &str, shown: &Path, cause: &str) -> bool {
        stderr.contains("mds::io")
            && squash(stderr).contains(&squash(&format!(
                "cannot write {}: {cause}",
                shown.display()
            )))
    }

    /// Why an output is not written over an MDS module, and the way out: an output that
    /// declares `type: mds` is a module itself and replaces one.
    pub(super) const MODULE_CAUSE: &str = "refusing to replace an MDS module (an output that \
         declares type: mds is a generated module, and is rebuilt from its source)";

    /// `mds build` never writes its output over an MDS module (#425): `a.md`, which
    /// declares `type: mds`, at the default output of `a.mds`, and `lib.md` named by
    /// `-o` — and a module whose `type` is quoted, or whose lines end in CRLF — is
    /// refused, `mds::io`, exit 2, naming the output as its `Compiled to` line would;
    /// nothing is written and no temporary file is left. It used to replace the module
    /// with the compiled output, exit 0.
    #[test]
    fn build_never_writes_over_an_mds_module() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.mds"), "Hello A\n").unwrap();
        std::fs::write(root.join("a.md"), MODULE).unwrap();
        std::fs::write(root.join("lib.md"), MODULE).unwrap();
        std::fs::write(root.join("single.md"), "---\ntype: 'mds'\n---\nS\n").unwrap();
        std::fs::write(root.join("crlf.md"), "---\r\ntype: \"mds\"\r\n---\r\nC\r\n").unwrap();
        let before = entry_overwrite::snapshot(root);

        let rows: [(&[&str], std::path::PathBuf); 4] = [
            (&["a.mds"], Path::new(".").join("a.md")),
            (
                &["a.mds", "-o", "lib.md"],
                Path::new("lib.md").to_path_buf(),
            ),
            (
                &["a.mds", "-o", "single.md"],
                Path::new("single.md").to_path_buf(),
            ),
            (
                &["a.mds", "-o", "crlf.md"],
                Path::new("crlf.md").to_path_buf(),
            ),
        ];
        for (args, shown) in rows {
            let (code, stderr) = build_in(root, args);
            assert_eq!(code, Some(2), "build {args:?}: stderr: {stderr}");
            assert!(
                refuses(&stderr, &shown, MODULE_CAUSE),
                "build {args:?}: the module is refused by name; stderr: {stderr}"
            );
            assert!(
                !stderr.contains("Compiled to"),
                "build {args:?}: nothing is announced; stderr: {stderr}"
            );
        }
        assert_eq!(
            entry_overwrite::snapshot(root),
            before,
            "nothing is written, and no temporary file is left"
        );
    }

    /// `-o` naming an MDS module in another case is refused too (#425): on a
    /// case-insensitive volume `LIB.MD`, `Lib.Md` and `lib.MD` are the module `lib.md`,
    /// which mds-core imports as one by its name on disk — refused, `mds::io`, exit 2,
    /// naming the output as typed, the module left as it is. It used to be replaced, exit
    /// 0. Control: `NOTES.MD` names `notes.md`, which is no module, and writes it.
    /// Skipped, with a reason, on a case-sensitive volume, where those names are other
    /// files.
    #[test]
    fn build_never_writes_over_an_mds_module_named_in_another_case() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.mds"), "Hello A\n").unwrap();
        std::fs::write(root.join("lib.md"), MODULE).unwrap();
        std::fs::write(root.join("notes.md"), "notes\n").unwrap();
        if !root.join("LIB.MD").exists() {
            eprintln!("skipped: {} is case-sensitive", root.display());
            return;
        }

        for name in ["LIB.MD", "Lib.Md", "lib.MD"] {
            let (code, stderr) = build_in(root, &["a.mds", "-o", name]);
            assert_eq!(code, Some(2), "build a.mds -o {name}: stderr: {stderr}");
            assert!(
                refuses(&stderr, Path::new(name), MODULE_CAUSE),
                "build a.mds -o {name}: the module is refused by name; stderr: {stderr}"
            );
            assert_eq!(
                std::fs::read_to_string(root.join("lib.md")).unwrap(),
                MODULE,
                "build a.mds -o {name}: the module is left as it is"
            );
        }

        let (code, stderr) = build_in(root, &["a.mds", "-o", "NOTES.MD"]);
        assert_eq!(code, Some(0), "control: stderr: {stderr}");
        assert_eq!(
            std::fs::read_to_string(root.join("notes.md")).unwrap(),
            "Hello A\n",
            "control: NOTES.MD writes notes.md; stderr: {stderr}"
        );
    }

    /// A `.md` file that is no MDS module is written over as before (#425): one without
    /// frontmatter, one whose frontmatter declares another `type`, one that declares
    /// `type: mds` only below another key, and one with `type: mds` in its body alone.
    /// Control for the refusal above: the same build writes each, exit 0.
    #[test]
    fn build_writes_over_a_markdown_file_that_is_no_mds_module() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.mds"), "Hello A\n").unwrap();
        let others = [
            ("plain.md", "notes\n"),
            ("other.md", "---\ntype: other\n---\nO\n"),
            ("nested.md", "---\nconfig:\n  type: mds\n---\nN\n"),
            ("body.md", "type: mds\n"),
        ];
        for (name, text) in others {
            std::fs::write(root.join(name), text).unwrap();
            let (code, stderr) = build_in(root, &["a.mds", "-o", name]);
            assert_eq!(code, Some(0), "build a.mds -o {name}: stderr: {stderr}");
            assert_eq!(
                std::fs::read_to_string(root.join(name)).unwrap(),
                "Hello A\n",
                "{name} is written over; stderr: {stderr}"
            );
        }
        std::fs::write(root.join("a.md"), "notes\n").unwrap();
        let (code, stderr) = build_in(root, &["a.mds"]);
        assert_eq!(code, Some(0), "build a.mds: stderr: {stderr}");
        assert_eq!(
            std::fs::read_to_string(root.join("a.md")).unwrap(),
            "Hello A\n"
        );
    }

    /// `mds build` never writes its output over a `.mds` file (#425): mds-core takes every
    /// `.mds` file for an MDS module, so `-o b.mds` naming a source this run does not
    /// import — for a template read from a file and from stdin — and `-o lib.mds` naming
    /// the one it imports are refused, `mds::io`, exit 2, after the extension-mismatch
    /// warning, and each is left as it is, with no temporary file. `b.mds` used to be
    /// replaced, exit 0. Controls: `-o new.mds`, where nothing is, is written, with the
    /// warning, and `-o notes.txt` writes over the file there.
    #[test]
    fn build_never_writes_over_an_mds_source() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let text = |name: &str| std::fs::read_to_string(root.join(name)).unwrap();
        std::fs::write(root.join("a.mds"), "Hello A\n").unwrap();
        std::fs::write(root.join("b.mds"), "Hello B\n").unwrap();
        std::fs::write(root.join("lib.mds"), "Shared\n").unwrap();
        std::fs::write(
            root.join("page.mds"),
            "@import \"./lib.mds\" as l\n@include l\nPage\n",
        )
        .unwrap();
        let before = entry_overwrite::snapshot(root);

        for (args, name) in [
            (["a.mds", "-o", "b.mds"], "b.mds"),
            (["page.mds", "-o", "lib.mds"], "lib.mds"),
        ] {
            let (code, stderr) = build_in(root, &args);
            assert_eq!(code, Some(2), "build {args:?}: stderr: {stderr}");
            assert!(
                refuses(&stderr, Path::new(name), MODULE_CAUSE),
                "build {args:?}: the .mds file is refused by name; stderr: {stderr}"
            );
        }
        let mut child = mds_bin()
            .current_dir(root)
            .args(["build", "-", "-o", "b.mds"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"Y\n").unwrap();
        let out = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "build -: stderr: {stderr}");
        assert!(
            refuses(&stderr, Path::new("b.mds"), MODULE_CAUSE),
            "build -: the .mds file is refused by name; stderr: {stderr}"
        );
        assert_eq!(
            entry_overwrite::snapshot(root),
            before,
            "nothing is written, and no temporary file is left"
        );

        let (code, stderr) = build_in(root, &["a.mds", "-o", "new.mds"]);
        assert_eq!(code, Some(0), "control: stderr: {stderr}");
        assert!(
            stderr.contains(&entry_overwrite::extension_warning("new.mds")),
            "control: the warning announces the write; stderr: {stderr}"
        );
        assert_eq!(text("new.mds"), "Hello A\n", "control: new.mds is written");
        std::fs::write(root.join("notes.txt"), "notes\n").unwrap();
        let (code, stderr) = build_in(root, &["a.mds", "-o", "notes.txt"]);
        assert_eq!(code, Some(0), "control: stderr: {stderr}");
        assert_eq!(
            text("notes.txt"),
            "Hello A\n",
            "control: notes.txt is written"
        );
    }

    /// The `--vars` file that makes `gen.mds`'s output an MDS module: `{{fm}}` becomes
    /// frontmatter declaring `type: mds`.
    const GEN_VARS: &str = r#"{"fm":"---\ntype: mds\n---"}"#;

    /// A template whose output is itself an MDS module rewrites it (#425): `gen.mds`,
    /// whose `{{fm}}` the `--vars` file fills with frontmatter declaring `type: mds`,
    /// writes the module `gen.md`, and the build after an edit writes it again, exit 0 —
    /// an output that is a module may replace one. It used to be refused, exit 2. A module
    /// written by hand at `gen.md` is replaced the same way. Controls: `plain.mds`, whose
    /// output is no module, is still refused over it; and `app.mds`, whose output is a
    /// module too, is refused over `lib.md`, the module it imports — a file the run reads —
    /// and writes `other.md`, beginning with that frontmatter.
    #[test]
    fn build_rewrites_its_own_output_that_declares_type_mds() {
        const INPUT_CAUSE: &str = "refusing to replace a file this run reads";
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let text = |name: &str| std::fs::read_to_string(root.join(name)).unwrap();
        std::fs::write(root.join("v.json"), GEN_VARS).unwrap();
        std::fs::write(root.join("gen.mds"), "{{fm}}\nBody one\n").unwrap();
        let gen = ["gen.mds", "--vars", "v.json"];

        let (code, stderr) = build_in(root, &gen);
        assert_eq!(code, Some(0), "first build: stderr: {stderr}");
        assert_eq!(text("gen.md"), "---\ntype: mds\n---\nBody one\n");

        std::fs::write(root.join("gen.mds"), "{{fm}}\nBody two\n").unwrap();
        let (code, stderr) = build_in(root, &gen);
        assert_eq!(code, Some(0), "the build after an edit: stderr: {stderr}");
        assert_eq!(text("gen.md"), "---\ntype: mds\n---\nBody two\n");

        std::fs::write(root.join("gen.md"), MODULE).unwrap();
        let (code, stderr) = build_in(root, &gen);
        assert_eq!(
            code,
            Some(0),
            "over a module written by hand: stderr: {stderr}"
        );
        assert_eq!(text("gen.md"), "---\ntype: mds\n---\nBody two\n");

        // Control: an output that is no module is refused over the same module.
        std::fs::write(root.join("plain.mds"), "Plain\n").unwrap();
        let (code, stderr) = build_in(root, &["plain.mds", "-o", "gen.md"]);
        assert_eq!(code, Some(2), "control: stderr: {stderr}");
        assert!(
            refuses(&stderr, Path::new("gen.md"), MODULE_CAUSE),
            "control: the module is refused by name; stderr: {stderr}"
        );
        assert_eq!(text("gen.md"), "---\ntype: mds\n---\nBody two\n");

        // Control: a module output is never written over a module the run imports.
        std::fs::write(root.join("lib.md"), "---\ntype: mds\n---\nShared\n").unwrap();
        std::fs::write(
            root.join("app.mds"),
            "@import \"./lib.md\" as l\n{{fm}}\nApp\n",
        )
        .unwrap();
        let (code, stderr) = build_in(root, &["app.mds", "--vars", "v.json", "-o", "lib.md"]);
        assert_eq!(code, Some(2), "control: stderr: {stderr}");
        assert!(
            refuses(&stderr, Path::new("lib.md"), INPUT_CAUSE),
            "control: the imported module is refused as a file the run reads; stderr: {stderr}"
        );
        assert_eq!(text("lib.md"), "---\ntype: mds\n---\nShared\n");
        let (code, stderr) = build_in(root, &["app.mds", "--vars", "v.json", "-o", "other.md"]);
        assert_eq!(code, Some(0), "control: stderr: {stderr}");
        assert!(
            text("other.md").starts_with("---\ntype: mds\n---\n"),
            "control: app.mds's output is a module; stderr: {stderr}"
        );
    }
}

// ── #425: an output never replaces a file the run reads ──────────────────────

mod input_overwrite {
    use super::module_overwrite::{build_in, refuses};
    use super::*;
    use std::io::Write as _;
    use std::path::Path;

    /// Why an output is not written over a file the run reads.
    const INPUT_CAUSE: &str = "refusing to replace a file this run reads";
    /// A `--vars` file.
    const VARS: &str = "{\"name\": \"Dean\"}\n";
    /// A messages template, whose output is `<stem>.json`.
    const CHAT: &str = "@message user:\nHi {{name}}\n@end\n";
    /// An `mds.json`.
    const CONFIG: &str = "{\"build\":{\"source_map\":false}}\n";

    /// `mds build` never writes its output over a file the run reads (#425): the `--vars`
    /// file `chat.json` at the default output of the messages template `chat.mds`, the
    /// `mds.json` in force at the default output of `mds.mds`, and the `--vars` file named
    /// by `-o` for a template read from stdin — each refused, `mds::io`, exit 2, naming the
    /// output as its `Compiled to` line would, the file left as it was. They used to be
    /// replaced, exit 0. (A module the template imports, named by `-o`, is refused as an MDS
    /// module — `build_never_writes_over_an_mds_source` — or, for an output that is a
    /// module itself, as a file the run reads — `build_rewrites_its_own_output_that_declares_type_mds`.)
    /// Control: with another `--vars` file, `chat.json` is written.
    #[test]
    fn build_never_writes_over_a_file_it_reads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cfg = root.join("cfg");
        std::fs::create_dir(&cfg).unwrap();
        std::fs::write(root.join("chat.json"), VARS).unwrap();
        std::fs::write(root.join("chat.mds"), CHAT).unwrap();
        std::fs::write(cfg.join("mds.json"), CONFIG).unwrap();
        std::fs::write(cfg.join("mds.mds"), "@message user:\nHello\n@end\n").unwrap();
        let text = |path: &Path| std::fs::read_to_string(path).unwrap();

        let rows: [(&[&str], std::path::PathBuf, std::path::PathBuf, &str); 2] = [
            (
                &["chat.mds", "--vars", "chat.json"],
                Path::new(".").join("chat.json"),
                root.join("chat.json"),
                VARS,
            ),
            (
                &["cfg/mds.mds"],
                Path::new("cfg").join("mds.json"),
                cfg.join("mds.json"),
                CONFIG,
            ),
        ];
        for (args, shown, file, was) in rows {
            let (code, stderr) = build_in(root, args);
            assert_eq!(code, Some(2), "build {args:?}: stderr: {stderr}");
            assert!(
                refuses(&stderr, &shown, INPUT_CAUSE),
                "build {args:?}: the file is refused by name; stderr: {stderr}"
            );
            assert_eq!(
                text(&file),
                was,
                "build {args:?}: the file is left as it was"
            );
        }

        let mut child = mds_bin()
            .current_dir(root)
            .args(["build", "-", "-o", "chat.json", "--vars", "chat.json"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(CHAT.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "build -: stderr: {stderr}");
        assert!(
            refuses(&stderr, Path::new("chat.json"), INPUT_CAUSE),
            "build -: the --vars file is refused by name; stderr: {stderr}"
        );
        assert_eq!(text(&root.join("chat.json")), VARS);

        // Control: another `--vars` file, and `chat.json` is the output it always was.
        std::fs::write(root.join("data.json"), VARS).unwrap();
        let (code, stderr) = build_in(root, &["chat.mds", "--vars", "data.json"]);
        assert_eq!(code, Some(0), "control: stderr: {stderr}");
        assert!(
            text(&root.join("chat.json")).contains("Hi Dean"),
            "control: chat.json is written; stderr: {stderr}"
        );
        assert_eq!(text(&root.join("data.json")), VARS);
    }
}
