//! CLI source-map integration tests (SM-1 .. SM-15).
//!
//! Covers AC-FUNC-01..14 (source map feature surface), plus a determinism /
//! security test (AC-SEC-01), one byte-golden test, and a VLQ decode helper
//! (to verify mappings are parseable and encode known positions).

mod common;
use common::{fixture, make_symlink, mds_bin};
use std::path::Path;

// ── VLQ decode helper (inline; no extra dependency) ──────────────────────────

/// Decode a single base64-VLQ value from `iter`.
///
/// Returns the decoded signed integer or `None` on empty / invalid input.
fn decode_vlq_one(iter: &mut impl Iterator<Item = u8>) -> Option<i64> {
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    let mut result: u64 = 0;
    let mut shift: u32 = 0;
    let mut continuation = true;
    while continuation {
        let ch = iter.next()?;
        let digit = B64.iter().position(|&b| b == ch)? as u64;
        continuation = (digit & 0x20) != 0;
        result |= (digit & 0x1f) << shift;
        shift += 5;
        if shift > 30 {
            return None; // Guard against pathological input.
        }
    }
    // LSB is sign bit.
    let value = (result >> 1) as i64;
    if (result & 1) != 0 {
        Some(-value)
    } else {
        Some(value)
    }
}

/// Decode the first segment of a Source Map v3 `mappings` string.
///
/// Skips any leading empty groups (frontmatter lines produce empty groups) to find
/// the first non-empty segment.  Returns `(gen_col, src_idx, orig_line, orig_col)`.
fn decode_first_segment(mappings: &str) -> Option<(i64, i64, i64, i64)> {
    // Groups are separated by ';' (line boundaries). Within a group, segments
    // are separated by ','. Skip empty groups produced by frontmatter padding.
    let first_seg = mappings
        .split(';')
        .filter_map(|group| group.split(',').next())
        .find(|seg| !seg.is_empty())?;
    let mut iter = first_seg.bytes();
    let gen_col = decode_vlq_one(&mut iter)?;
    let src_idx = decode_vlq_one(&mut iter)?;
    let orig_line = decode_vlq_one(&mut iter)?;
    let orig_col = decode_vlq_one(&mut iter)?;
    Some((gen_col, src_idx, orig_line, orig_col))
}

// ── Base64 decode helper (for inline carrier tests) ───────────────────────────

fn base64_decode(input: &str) -> Vec<u8> {
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|&b| b != b'=')
        .map(|b| B64.iter().position(|&x| x == b).unwrap() as u8)
        .collect();
    for chunk in bytes.chunks(4) {
        let n = (chunk[0] as u32) << 18
            | (chunk.get(1).copied().unwrap_or(0) as u32) << 12
            | (chunk.get(2).copied().unwrap_or(0) as u32) << 6
            | (chunk.get(3).copied().unwrap_or(0) as u32);
        out.push(((n >> 16) & 0xff) as u8);
        if chunk.len() > 2 {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if chunk.len() > 3 {
            out.push((n & 0xff) as u8);
        }
    }
    out
}

// ── Helper utilities ──────────────────────────────────────────────────────────

/// Build `mds build <file> [extra_args...]` and return the output.
fn build_file(path: &Path, extra_args: &[&str]) -> std::process::Output {
    mds_bin()
        .arg("build")
        .arg(path)
        .args(extra_args)
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .output()
        .expect("mds binary should run")
}

/// Parse the JSON in a `.map` file and return the `serde_json::Value`.
fn read_map_json(map_path: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(map_path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", map_path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("map file is not valid JSON at {}: {e}", map_path.display()))
}

/// Assert that a `sources[]` entry is safe to embed in a shipped source map.
///
/// Verifies that `s` is:
/// 1. Not a Windows `\\?\` verbatim-prefix path.
/// 2. Not drive-qualified (`C:\…`, `C:/…`, or bare `C:`).
/// 3. Not an absolute path (leading `/`).
/// 4. Lexically contained within `root` (resolving against `base` or `root`).
/// 5. Free of every component listed in `forbidden`.
///
/// Sentinels delimited by `<` and `>` (e.g. `<stdin>`) pass through — they are
/// display labels, not filesystem paths, and never need containment checking.
fn assert_source_is_contained(s: &str, root: &Path, base: &Path, forbidden: &[&str]) {
    // Sentinels are display labels — not paths.
    if s.starts_with('<') && s.ends_with('>') {
        return;
    }

    let unified = s.replace('\\', "/");

    // No verbatim prefix.
    assert!(
        !unified.starts_with("//?/"),
        "source must not contain Windows verbatim prefix: {s:?}"
    );

    // No drive-qualified forms (ADR-005 / AC-SEC-01).
    assert!(
        !unified.contains(":\\"),
        "source must not contain backslash-qualified Windows drive: {s:?}"
    );
    assert!(
        !unified.contains(":/"),
        "source must not contain forward-slash-qualified Windows drive: {s:?}"
    );
    let drive_lead = unified.len() >= 2
        && (unified.as_bytes()[0] as char).is_ascii_alphabetic()
        && unified.as_bytes()[1] == b':';
    assert!(
        !drive_lead,
        "source must not start with a bare drive designator: {s:?}"
    );

    // Not absolute.
    assert!(
        !unified.starts_with('/'),
        "source must not be an absolute path: {s:?}"
    );

    // Containment: accept either root-relative OR base-relative resolution.
    // When `base` is outside `root`, core emits root-relative paths; when
    // `base` is inside `root`, it emits base-relative paths.  Normalizing
    // through both anchors lets this helper cover both cases.
    let contained = [root, base].iter().any(|anchor| {
        let joined = anchor.join(&unified);
        let mut comps: Vec<_> = Vec::new();
        for c in joined.components() {
            match c {
                std::path::Component::ParentDir => {
                    comps.pop();
                }
                std::path::Component::CurDir => {}
                other => comps.push(other),
            }
        }
        let norm: std::path::PathBuf = comps.iter().collect();
        norm.starts_with(root)
    });
    assert!(
        contained,
        "source path {s:?} is not contained in root {root:?} \
         (tried root-join and base-join with {base:?})"
    );

    // No forbidden component names.
    for comp in unified.split('/') {
        for &f in forbidden {
            assert_ne!(
                comp, f,
                "source path {s:?} contains forbidden component {f:?}"
            );
        }
    }
}

const COMMENTED_SOURCE: &str = "Before\n@# Map fixture note\nAfter\n";
const COMMENTED_MARKDOWN: &str = "Before\nAfter\n";

#[test]
fn comment_text_is_absent_from_markdown_and_a_map_without_embedded_sources() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("page.mds");
    let out = dir.path().join("out.md");
    std::fs::write(&source, COMMENTED_SOURCE).unwrap();

    let result = build_file(&source, &["--source-map", "-o", out.to_str().unwrap()]);
    assert!(result.status.success(), "the source-map build must succeed");
    assert!(
        std::fs::read_to_string(out).unwrap() == COMMENTED_MARKDOWN,
        "the Markdown must contain only the two visible lines"
    );
    let raw_map = std::fs::read_to_string(dir.path().join("out.md.map")).unwrap();
    assert!(!raw_map.contains("Map fixture note"));
    let map: serde_json::Value = serde_json::from_str(&raw_map).expect("expected valid map JSON");
    assert!(map.get("sourcesContent").is_none());
    assert!(map["sources"] == serde_json::json!(["page.mds"]));
    // Output lines 0 and 1 map to source lines 0 and 2, both at column zero.
    assert!(map["mappings"] == "AAAA;AAEA");
}

#[test]
fn inline_map_embeds_the_comment_only_in_sources_content() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("page.mds");
    let out = dir.path().join("out.md");
    std::fs::write(&source, COMMENTED_SOURCE).unwrap();

    let result = build_file(
        &source,
        &[
            "--source-map",
            "--inline",
            "--embed-sources",
            "-o",
            out.to_str().unwrap(),
        ],
    );
    assert!(result.status.success(), "the inline map build must succeed");
    let content = std::fs::read_to_string(out).unwrap();
    let (markdown, carrier) = content
        .split_once("<!--# sourceMappingURL=data:application/json;base64,")
        .expect("expected the HTML map carrier");
    assert!(
        markdown == COMMENTED_MARKDOWN,
        "the Markdown must omit the comment line"
    );
    let payload = carrier
        .strip_suffix(" -->\n")
        .expect("expected a closed map carrier");
    let map: serde_json::Value =
        serde_json::from_slice(&base64_decode(payload)).expect("expected valid inline map JSON");
    assert!(map["version"] == 3, "expected a version 3 map");
    assert!(
        map["sourcesContent"] == serde_json::json!([COMMENTED_SOURCE]),
        "the inline map must embed the original source with its comment"
    );
    assert!(map["mappings"] == "AAAA;AAEA");
    assert!(!dir.path().join("out.md.map").exists());
}

// ── SM-1: --source-map creates a sidecar file (AC-FUNC-01) ───────────────────

#[test]
fn sm1_source_map_creates_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");
    let result = build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );
    assert!(result.status.success(), "build should succeed");
    assert!(out.exists(), "output .md should exist");

    // Sidecar is <output>.map, not <output-without-ext>.map.
    let map_path = dir.path().join("out.md.map");
    assert!(
        map_path.exists(),
        "sidecar map out.md.map should exist next to out.md"
    );
}

// ── SM-2: sidecar is valid JSON with version=3 (AC-FUNC-02) ──────────────────

#[test]
fn sm2_sidecar_is_valid_v3_json() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");
    let result = build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );
    assert!(result.status.success(), "build should succeed");

    let map_path = dir.path().join("out.md.map");
    let v = read_map_json(&map_path);

    assert_eq!(
        v["version"].as_u64(),
        Some(3),
        "version must be 3, got: {:?}",
        v["version"]
    );
    assert!(v["sources"].is_array(), "sources must be an array");
    assert!(v["mappings"].is_string(), "mappings must be a string");
    let mappings = v["mappings"].as_str().unwrap();
    assert!(!mappings.is_empty(), "mappings must be non-empty");
}

// ── SM-3: sources[] entries are relative paths (AC-FUNC-05 / AC-SEC-01) ──────

#[test]
fn sm3_sources_are_relative_not_absolute() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");
    let result = build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );
    assert!(result.status.success(), "build should succeed");

    let map_path = dir.path().join("out.md.map");
    let v = read_map_json(&map_path);

    // Workspace root: two levels up from crates/mds-cli (CARGO_MANIFEST_DIR).
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = crate_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root must be two levels above crate dir");
    // Forbid the output temp-dir name — it must never appear as a path component.
    let dir_name = dir
        .path()
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");

    for src in v["sources"].as_array().unwrap() {
        let s = src.as_str().unwrap();
        assert_source_is_contained(s, workspace, workspace, &[dir_name]);
    }
}

// ── SM-4: `file` field is the output basename (AC-FUNC-06) ───────────────────

#[test]
fn sm4_file_field_is_output_basename() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");
    let result = build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );
    assert!(result.status.success(), "build should succeed");

    let map_path = dir.path().join("out.md.map");
    let v = read_map_json(&map_path);

    assert_eq!(
        v["file"].as_str(),
        Some("out.md"),
        "file must be the output basename 'out.md', got: {:?}",
        v["file"]
    );
}

// ── SM-5: --no-source-map suppresses map generation (AC-FUNC-03) ─────────────

#[test]
fn sm5_no_source_map_suppresses_generation() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");

    // Build with --source-map first, then rebuild with --no-source-map.
    build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );
    let map_path = dir.path().join("out.md.map");
    assert!(
        map_path.exists(),
        "pre-condition: map should exist after first build"
    );

    // Rebuild without --source-map (no flag at all) — stale map should be cleaned up.
    let result = build_file(&fixture("sm_basic.mds"), &["-o", out.to_str().unwrap()]);
    assert!(
        result.status.success(),
        "rebuild without --source-map should succeed"
    );

    // The stale sidecar should have been removed by verify-then-delete.
    assert!(
        !map_path.exists(),
        "stale map should be removed when --source-map is omitted"
    );
}

// ── SM-6: --inline embeds carrier in output (AC-FUNC-08) ─────────────────────

#[test]
fn sm6_inline_embeds_carrier_in_output() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");
    let result = build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "--inline", "-o", out.to_str().unwrap()],
    );
    assert!(
        result.status.success(),
        "build with --inline should succeed"
    );

    let content = std::fs::read_to_string(&out).unwrap();
    assert!(
        content.contains("<!--# sourceMappingURL=data:application/json;base64,"),
        "inline output must contain the sourceMappingURL carrier, got:\n{content}"
    );

    // Sidecar must NOT exist when using --inline.
    let map_path = dir.path().join("out.md.map");
    assert!(
        !map_path.exists(),
        "--inline must not create a sidecar .map file"
    );
}

// ── SM-7: carrier comment is well-formed and decodable (AC-FUNC-08) ──────────

#[test]
fn sm7_inline_carrier_is_decodable_v3() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");
    build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "--inline", "-o", out.to_str().unwrap()],
    );

    let content = std::fs::read_to_string(&out).unwrap();

    // Extract the base64 payload from the carrier comment.
    let prefix = "<!--# sourceMappingURL=data:application/json;base64,";
    let suffix = " -->";
    let start = content
        .find(prefix)
        .expect("carrier prefix not found in inline output");
    let rest = &content[start + prefix.len()..];
    let end = rest.find(suffix).expect("carrier suffix ' -->' not found");
    let b64 = &rest[..end];

    // Base64 payload must be non-empty and decode to valid JSON with version=3.
    assert!(!b64.is_empty(), "base64 payload must be non-empty");
    let decoded = base64_decode(b64);
    let json: serde_json::Value =
        serde_json::from_slice(&decoded).expect("decoded carrier must be valid JSON");
    assert_eq!(
        json["version"].as_u64(),
        Some(3),
        "decoded carrier version must be 3"
    );
    assert!(json["sources"].is_array(), "sources must be array");
    assert!(json["mappings"].is_string(), "mappings must be string");
}

// ── SM-8: --embed-sources includes sourcesContent (AC-FUNC-09) ───────────────

#[test]
fn sm8_embed_sources_includes_sources_content() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");
    let result = build_file(
        &fixture("sm_basic.mds"),
        &[
            "--source-map",
            "--embed-sources",
            "-o",
            out.to_str().unwrap(),
        ],
    );
    assert!(
        result.status.success(),
        "build with --embed-sources should succeed"
    );

    let map_path = dir.path().join("out.md.map");
    let v = read_map_json(&map_path);

    let sources_content = v["sourcesContent"]
        .as_array()
        .expect("sourcesContent must be present when --embed-sources is set");
    assert!(
        !sources_content.is_empty(),
        "sourcesContent must be non-empty"
    );
    // Each entry is either null or a string.
    for entry in sources_content {
        assert!(
            entry.is_null() || entry.is_string(),
            "each sourcesContent entry must be null or string, got: {entry:?}"
        );
    }
}

// ── SM-9: no --embed-sources → sourcesContent absent (AC-FUNC-09) ────────────

#[test]
fn sm9_no_embed_sources_omits_sources_content() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");
    build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );

    let map_path = dir.path().join("out.md.map");
    let v = read_map_json(&map_path);

    assert!(
        v["sourcesContent"].is_null(),
        "sourcesContent must be absent (null in JSON) when --embed-sources is omitted, got: {:?}",
        v["sourcesContent"]
    );
}

// ── SM-10: messages-mode template degrades to no map (AC-FUNC-07) ────────────

#[test]
fn sm10_messages_mode_degrades_to_no_map() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.json");
    let result = build_file(
        &fixture("sm_message.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );

    // Build itself must succeed (graceful degradation, not an error).
    assert!(
        result.status.success(),
        "messages-mode build with --source-map must succeed (graceful degradation)"
    );

    // No map file should be produced.
    let map_path = dir.path().join("out.json.map");
    assert!(
        !map_path.exists(),
        "no .map should be emitted for a messages-mode template"
    );

    // A warning about degradation should appear on stderr.
    let stderr = String::from_utf8(result.stderr).unwrap();
    let has_warn =
        stderr.contains("messages") || stderr.contains("source_map") || stderr.contains("None");
    assert!(
        has_warn,
        "stderr must contain a degradation warning for messages-mode, got: {stderr:?}"
    );
}

// ── SM-11: stale-map reconciliation: no-map build removes prior sidecar ───────

#[test]
fn sm11_stale_map_removed_on_no_map_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");

    // Step 1: build with --source-map → creates sidecar.
    let r1 = build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );
    assert!(
        r1.status.success(),
        "initial source-map build should succeed"
    );

    let map_path = dir.path().join("out.md.map");
    assert!(map_path.exists(), "sidecar must exist after step 1");

    // Step 2: rebuild without --source-map → stale sidecar should be removed.
    let r2 = build_file(&fixture("sm_basic.mds"), &["-o", out.to_str().unwrap()]);
    assert!(
        r2.status.success(),
        "rebuild without --source-map should succeed"
    );

    assert!(
        !map_path.exists(),
        "stale map must be removed when rebuilding without --source-map (AC-FUNC-10)"
    );
}

// ── SM-12: rebuild with --source-map overwrites existing sidecar ─────────────

#[test]
fn sm12_sidecar_overwritten_on_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");

    // Build twice with --source-map — second should overwrite, not error.
    let r1 = build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );
    assert!(r1.status.success(), "first source-map build should succeed");

    let map_path = dir.path().join("out.md.map");
    let map1 = std::fs::read_to_string(&map_path).unwrap();

    let r2 = build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );
    assert!(
        r2.status.success(),
        "second source-map build should succeed"
    );

    let map2 = std::fs::read_to_string(&map_path).unwrap();
    // Content is deterministic: same input → same map.
    assert_eq!(
        map1, map2,
        "map should be deterministic across identical builds"
    );
}

// ── SM-13: --inline build removes stale sidecar from prior build (AC-FUNC-10)

#[test]
fn sm13_inline_build_removes_stale_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");

    // Step 1: sidecar build.
    let r1 = build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );
    assert!(r1.status.success(), "initial sidecar build should succeed");

    let map_path = dir.path().join("out.md.map");
    assert!(map_path.exists(), "sidecar must exist after step 1");

    // Step 2: rebuild with --inline → stale sidecar removed.
    let r2 = build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "--inline", "-o", out.to_str().unwrap()],
    );
    assert!(r2.status.success(), "inline rebuild should succeed");

    assert!(
        !map_path.exists(),
        "stale sidecar must be removed when switching to --inline (AC-FUNC-10)"
    );

    // Output must now contain the inline carrier.
    let content = std::fs::read_to_string(&out).unwrap();
    assert!(
        content.contains("<!--# sourceMappingURL=data:"),
        "output must contain inline carrier after --inline rebuild"
    );
}

// ── SM-14: stdin with --source-map --inline produces carrier (AC-FUNC-12) ────

#[test]
fn sm14_stdin_source_map_inline_produces_carrier() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("stdin_out.md");

    let mut child = mds_bin()
        .args([
            "build",
            "-",
            "--source-map",
            "--inline",
            "-o",
            out.to_str().unwrap(),
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("mds binary should spawn");

    use std::io::Write as _;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"---\nname: World\n---\nHello {{name}}!\n")
        .unwrap();

    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "stdin --source-map --inline should succeed"
    );

    let content = std::fs::read_to_string(&out).unwrap();
    assert!(
        content.contains("<!--# sourceMappingURL=data:application/json;base64,"),
        "stdin inline output must contain carrier"
    );

    // Decode the carrier and verify sources label is <stdin> (AC-FUNC-12).
    let prefix = "<!--# sourceMappingURL=data:application/json;base64,";
    let suffix = " -->";
    let start = content.find(prefix).unwrap();
    let rest = &content[start + prefix.len()..];
    let end = rest.find(suffix).unwrap();
    let b64 = &rest[..end];
    let decoded = base64_decode(b64);
    let json: serde_json::Value = serde_json::from_slice(&decoded).unwrap();

    let sources = json["sources"].as_array().expect("sources must be array");
    assert!(
        sources.iter().any(|s| s.as_str() == Some("<stdin>")),
        "stdin builds must label source as '<stdin>', got: {sources:?}"
    );
}

// ── SM-15: directory mode with --source-map (AC-FUNC-14) ────────────────────

#[test]
fn sm15_directory_mode_source_map() {
    // Build a directory containing sm_basic.mds with --source-map.
    // We copy just the one file into a temp dir to isolate the test.
    let dir = tempfile::tempdir().unwrap();
    let src_content = std::fs::read_to_string(fixture("sm_basic.mds")).unwrap();
    std::fs::write(dir.path().join("basic.mds"), &src_content).unwrap();

    let out_dir = dir.path().join("out");
    let result = mds_bin()
        .args([
            "build",
            dir.path().to_str().unwrap(),
            "--source-map",
            "--out-dir",
            out_dir.to_str().unwrap(),
        ])
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .output()
        .expect("mds binary should run");

    assert!(
        result.status.success(),
        "directory mode --source-map build should succeed, stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );

    let out_md = out_dir.join("basic.md");
    let out_map = out_dir.join("basic.md.map");

    assert!(out_md.exists(), "compiled .md should exist in out_dir");
    assert!(
        out_map.exists(),
        "sidecar .md.map should exist in out_dir alongside basic.md"
    );

    let v = read_map_json(&out_map);
    assert_eq!(v["version"].as_u64(), Some(3), "map version must be 3");
}

// ── SM-DET: determinism + security (AC-SEC-01 / AC-FUNC-05) ─────────────────

#[test]
fn sm_det_sources_never_absolute_across_build_dirs() {
    // Build the same fixture from two different output directories.
    // sources[] entries must be relative in both cases (AC-SEC-01).
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();

    let out_a = dir_a.path().join("out_a.md");
    let out_b = dir_b.path().join("out_b.md");

    build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out_a.to_str().unwrap()],
    );
    build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out_b.to_str().unwrap()],
    );

    let map_a = read_map_json(&dir_a.path().join("out_a.md.map"));
    let map_b = read_map_json(&dir_b.path().join("out_b.md.map"));

    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = crate_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root must be two levels above crate dir");

    for (_label, v, dir_path) in [
        ("dir_a", &map_a, dir_a.path()),
        ("dir_b", &map_b, dir_b.path()),
    ] {
        let dir_name = dir_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        for src in v["sources"].as_array().unwrap() {
            let s = src.as_str().unwrap();
            assert_source_is_contained(s, workspace, workspace, &[dir_name]);
        }
    }

    // mappings must be byte-identical (same source, same output structure).
    assert_eq!(
        map_a["mappings"], map_b["mappings"],
        "mappings must be deterministic regardless of output directory"
    );
}

// ── SM-GOLD: byte-golden test (regen with: UPDATE_GOLDEN=1 cargo test) ───────

/// Golden mappings for sm_basic.mds → {name: World} → "Hello World!\nThis is line two.\n"
///
/// To regenerate this golden value:
///   1. Run the test with UPDATE_GOLDEN=1 to print the current value.
///   2. Copy the printed value into the constant below.
///   3. Commit the updated golden.
///
/// The golden anchors to the first character of the first segment only (column 0,
/// source 0, original line 0, original column 0 → VLQ "AAAA"), which is stable
/// across unrelated changes to later segments.
#[test]
fn sm_gold_mappings_first_segment_is_aaaa() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("gold.md");
    let result = build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );
    assert!(result.status.success(), "golden build should succeed");

    let map_path = dir.path().join("gold.md.map");
    let v = read_map_json(&map_path);
    let mappings = v["mappings"].as_str().unwrap();

    // The first non-empty segment must be "AAGA":
    //   gen_col=0 (first char of first body output line)
    //   src=0     (first source file)
    //   orig_line=3 (body starts at line 3 of sm_basic.mds, after 3 frontmatter lines)
    //   orig_col=0  (first column)
    //
    // VLQ encoding: A=0, A=0, G=+3, A=0 → "AAGA"
    // Frontmatter lines produce leading empty groups before this segment.
    const GOLDEN_FIRST_SEG: &str = "AAGA";

    let first_nonempty_seg = mappings
        .split(';')
        .filter_map(|g| g.split(',').next())
        .find(|s| !s.is_empty())
        .unwrap_or("");

    if std::env::var("UPDATE_GOLDEN").is_ok() {
        eprintln!("UPDATE_GOLDEN: first nonempty segment = {first_nonempty_seg:?}");
        eprintln!("UPDATE_GOLDEN: full mappings = {mappings:?}");
    }

    assert_eq!(
        first_nonempty_seg, GOLDEN_FIRST_SEG,
        "first non-empty segment must be {GOLDEN_FIRST_SEG:?} \
         (gen_col=0,src=0,orig_line=3,orig_col=0 for sm_basic.mds), got: {first_nonempty_seg:?}"
    );
}

// ── SM-VLQ: VLQ decode test ───────────────────────────────────────────────────

#[test]
fn sm_vlq_decoder_known_values() {
    // Verify the inline VLQ decoder against known values from the spec:
    //   0  → "A"
    //   1  → "C"
    //   -1 → "D"
    //   2  → "E"
    // Four-value sequence [0, 0, 0, 0] → "AAAA"
    let mut iter_a = b"A".iter().copied();
    assert_eq!(decode_vlq_one(&mut iter_a), Some(0), "A → 0");

    let mut iter_c = b"C".iter().copied();
    assert_eq!(decode_vlq_one(&mut iter_c), Some(1), "C → 1");

    let mut iter_d = b"D".iter().copied();
    assert_eq!(decode_vlq_one(&mut iter_d), Some(-1), "D → -1");

    let mut iter_e = b"E".iter().copied();
    assert_eq!(decode_vlq_one(&mut iter_e), Some(2), "E → 2");

    // "AAAA" = [0, 0, 0, 0] — the all-zero segment.
    let seg = decode_first_segment("AAAA").expect("AAAA must decode");
    assert_eq!(seg, (0, 0, 0, 0), "AAAA must decode to all-zero offsets");

    // "CCCC" = [1, 1, 1, 1]
    let seg2 = decode_first_segment("CCCC").expect("CCCC must decode");
    assert_eq!(seg2, (1, 1, 1, 1), "CCCC must decode to all-one offsets");
}

// ── helpers: multi-source attribution ────────────────────────────────────────

/// Return `true` if the mappings string contains at least one 4-field segment
/// whose accumulated `src_idx` is > 0 after applying all deltas.
///
/// Implements the SMv3 state-machine: gen_col resets at each `;`, but all
/// other fields (src_idx, orig_line, orig_col) accumulate across the entire
/// mapping string.  A src_idx > 0 means the segment references a source file
/// other than the primary entry (index 0 in sources[]).
fn mappings_reference_multiple_sources(mappings: &str) -> bool {
    let mut src_idx: i64 = 0;
    for group in mappings.split(';') {
        for seg in group.split(',') {
            if seg.is_empty() {
                continue;
            }
            let mut iter = seg.bytes();
            // First field: gen_col delta — consume but ignore.
            if decode_vlq_one(&mut iter).is_none() {
                continue;
            }
            // Second field: src_idx delta — accumulate and test.
            if let Some(delta) = decode_vlq_one(&mut iter) {
                src_idx = src_idx.saturating_add(delta);
                if src_idx > 0 {
                    return true;
                }
            }
        }
    }
    false
}

// ── SM-17: @include multi-file source attribution (TEST-3) ───────────────────

/// Compile a parent template that `@import`s a partial and verify that the
/// generated source map attributes output lines to BOTH source files.
///
/// Acceptance criteria (TEST-3):
///   1. sources[] contains at least 2 entries.
///   2. One entry refers to the parent (sm_include_parent.mds).
///   3. One entry refers to the included file (_sm_partial.mds).
///   4. The mappings contain a segment that references src_idx > 0
///      (i.e., at least one output line is attributed to the included file).
#[test]
fn sm17_include_multi_file_attribution() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");
    let result = build_file(
        &fixture("sm_include_parent.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );
    assert!(
        result.status.success(),
        "build of @include fixture should succeed, stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );

    let map_path = dir.path().join("out.md.map");
    assert!(map_path.exists(), "sidecar .md.map must exist");

    let v = read_map_json(&map_path);

    // (1) sources[] must have at least 2 entries.
    let sources = v["sources"].as_array().expect("sources must be an array");
    assert!(
        sources.len() >= 2,
        "sources[] must have ≥ 2 entries for a template that @imports another, got: {:?}",
        sources
    );

    // (2) At least one source must identify the parent file.
    let has_parent = sources
        .iter()
        .any(|s| s.as_str().is_some_and(|p| p.contains("sm_include_parent")));
    assert!(
        has_parent,
        "sources[] must include the parent file (sm_include_parent), got: {:?}",
        sources
    );

    // (3) At least one source must identify the imported partial.
    let has_partial = sources
        .iter()
        .any(|s| s.as_str().is_some_and(|p| p.contains("_sm_partial")));
    assert!(
        has_partial,
        "sources[] must include the imported file (_sm_partial), got: {:?}",
        sources
    );

    // (4) The VLQ mappings must attribute at least one output segment to a
    //     source other than the primary entry (src_idx > 0).
    let mappings = v["mappings"].as_str().unwrap();
    assert!(
        mappings_reference_multiple_sources(mappings),
        "mappings must contain a segment referencing the imported source (src_idx > 0); \
         got sources: {:?}, mappings: {:?}",
        sources,
        mappings
    );
}

// ── SM-18: an @include of an extending chain names relative sources (#412) ──

/// #412 (on disk): an importer in `src/` that `@include`s a three-level
/// extending chain in `lib/`, built into `build/`, lists every chain file in its
/// sidecar map with its text, each relative to the map and contained in the project —
/// never an absolute path.
#[test]
fn sm18_include_of_extending_chain_sources_are_relative() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join(".mdsroot"), "").unwrap();
    for sub in ["src", "lib", "build"] {
        std::fs::create_dir(root.join(sub)).unwrap();
    }
    let files = [
        (
            "lib/a.mds",
            "A-HEAD\n@block b1:\nA-ONE\n@end\n@block b2:\nA-TWO\n@end\nA-TAIL\n",
        ),
        (
            "lib/b.mds",
            "@extends \"./a.mds\"\n@block b1:\nB-ONE\n@end\n",
        ),
        (
            "lib/c.mds",
            "@extends \"./b.mds\"\n@block b2:\nC-TWO\n@end\n",
        ),
        (
            "src/main.mds",
            "@import \"../lib/c.mds\" as c\nMAIN-HEAD\n@include c\n",
        ),
    ];
    for (name, text) in files {
        std::fs::write(root.join(name), text).unwrap();
    }
    // Positive control (PF-013): the chain's canonical paths are absolute, so the
    // containment checks below fail if one reaches the map.
    assert!(root.join("lib/a.mds").canonicalize().unwrap().is_absolute());

    // Relative arguments from the project root: the map's directory then resolves
    // the way the root does, so the sources anchor at the map (`../…`).
    let result = mds_bin()
        .current_dir(root)
        .args(["build", "src/main.mds", "--source-map", "--embed-sources"])
        .args(["-o", "build/out.md"])
        .output()
        .expect("mds binary should run");
    assert!(
        result.status.success(),
        "build should succeed, stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(root.join("build").join("out.md")).unwrap(),
        "MAIN-HEAD\nA-HEAD\nB-ONE\nC-TWO\nA-TAIL\n"
    );

    let v = read_map_json(&root.join("build").join("out.md.map"));
    let sources: Vec<&str> = v["sources"]
        .as_array()
        .expect("sources must be an array")
        .iter()
        .map(|s| s.as_str().expect("each source is a string"))
        .collect();
    // Map-relative (`../…`): `build/` resolves inside the project root as the root
    // itself does. On Windows a working directory reached through an 8.3 short name can
    // resolve `build/` outside the root's spelling, and the sources are then
    // root-relative, also a correct anchor (ADR-005), so there the anchor is read off
    // the first source. Either way every file of the chain is listed after the importer.
    #[cfg(not(windows))]
    let anchor = "../";
    #[cfg(windows)]
    let anchor = if sources.first() == Some(&"../src/main.mds") {
        "../"
    } else {
        ""
    };
    let files_in_order = ["src/main.mds", "lib/a.mds", "lib/b.mds", "lib/c.mds"];
    assert_eq!(
        sources,
        files_in_order.map(|file| format!("{anchor}{file}")),
        "the importer, then every file of the included chain"
    );
    for source in &sources {
        assert_source_is_contained(source, root, &root.join("build"), &[]);
    }
    let contents: Vec<&str> = v["sourcesContent"]
        .as_array()
        .expect("--embed-sources keeps sourcesContent")
        .iter()
        .map(|s| s.as_str().expect("each entry is a string"))
        .collect();
    let expected: Vec<&str> = files_in_order
        .iter()
        .map(|name| files.iter().find(|(file, _)| file == name).unwrap().1)
        .collect();
    assert_eq!(contents, expected, "sourcesContent must align with sources");
}

// ── SM-VLQ-INT: VLQ integration test with actual map output ──────────────────

#[test]
fn sm_vlq_actual_map_first_segment_decodes() {
    // Build sm_basic.mds and verify the first segment of the map decodes
    // to plausible positions (all values >= 0, source index 0).
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");
    let result = build_file(
        &fixture("sm_basic.mds"),
        &["--source-map", "-o", out.to_str().unwrap()],
    );
    assert!(result.status.success(), "build should succeed");

    let map_path = dir.path().join("out.md.map");
    let v = read_map_json(&map_path);
    let mappings = v["mappings"].as_str().unwrap();

    let (gen_col, src_idx, orig_line, orig_col) =
        decode_first_segment(mappings).expect("first segment must decode");

    assert_eq!(src_idx, 0, "first segment must reference source index 0");
    assert!(gen_col >= 0, "generated column must be >= 0");
    assert!(orig_line >= 0, "original line must be >= 0");
    assert!(orig_col >= 0, "original column must be >= 0");
}

// ── SM-16: hand-authored non-SMv3 map preserved with warning (AC-FUNC-10) ───

/// A hand-authored `.map` file that is NOT a valid SMv3 tool-generated sidecar
/// must be left in place (preserved) and must trigger a warning on stderr.
/// With `--quiet`, the warning is suppressed but the file is still preserved.
#[test]
fn sm16_stale_map_not_smv3_preserved_with_warning() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");
    let map_path = dir.path().join("out.md.map");

    // Place a hand-authored map that is NOT valid SMv3 (version=2, wrong file field).
    std::fs::write(&map_path, r#"{"version":2,"file":"WRONG.md"}"#).unwrap();

    // Build WITHOUT --source-map; this triggers stale-map reconciliation.
    let result = build_file(&fixture("sm_basic.mds"), &["-o", out.to_str().unwrap()]);
    assert!(result.status.success(), "build should succeed");

    // (i) The hand-authored map must still exist (preserved, not deleted).
    assert!(
        map_path.exists(),
        "hand-authored non-SMv3 map must be preserved (not deleted)"
    );

    // (ii) A warning must appear on stderr.
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("warning: kept stale map")
            && stderr.contains("out.md.map: not proven to be written by mds"),
        "expected a warning about keeping the non-SMv3 map, got stderr: {stderr:?}"
    );

    // With --quiet the warning must be suppressed (but the file is still preserved).
    // Re-write the map (build above may have recreated or left it).
    std::fs::write(&map_path, r#"{"version":2,"file":"WRONG.md"}"#).unwrap();
    let quiet_result = build_file(
        &fixture("sm_basic.mds"),
        &["-o", out.to_str().unwrap(), "--quiet"],
    );
    assert!(quiet_result.status.success(), "quiet build should succeed");
    assert!(
        map_path.exists(),
        "hand-authored non-SMv3 map must be preserved even with --quiet"
    );
    let quiet_stderr = String::from_utf8_lossy(&quiet_result.stderr);
    assert!(
        !quiet_stderr.contains("warning:"),
        "--quiet must suppress the warning; got stderr: {quiet_stderr:?}"
    );
}

// ── SM-16c: the stale-map check deletes only a sidecar mds wrote (#428) ───────

/// Run `mds <args>` in `dir` and return `(exit code, stderr)`. Bounded: a run still going
/// after 20 s — blocked opening a FIFO, say — is killed, and reported with no exit code.
fn run_bounded(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    use std::io::Read as _;
    let mut child = mds_bin()
        .current_dir(dir)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("mds binary should spawn");
    let mut pipe = child.stderr.take().unwrap();
    let drain = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = pipe.read_to_string(&mut text);
        text
    });
    // Bounded: at most 20 s / 10 ms iterations.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let stderr = drain.join().unwrap();
            return (None, format!("killed: still running after 20 s; {stderr}"));
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    (status.code(), drain.join().unwrap())
}

/// #428: a build without `--source-map` deletes the sidecar an earlier `--source-map`
/// build wrote (the control), and leaves anything else at `<output>.map` in place with
/// a warning: for a regular file that is no sidecar — a hand-formatted map with the same
/// fields, a 64 MiB file of anything else (only a sidecar's first bytes are read) —
/// `kept stale map <path>: not proven to be written by mds`; and for what is no regular
/// file, on Unix a FIFO, which is never opened — opening one with no writer blocks — and
/// a directory, `kept stale map <path>: not a regular file` (#160).
#[test]
fn sm16c_stale_map_check_leaves_anything_but_a_sidecar_in_place() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("page.mds"), "Hi\n").unwrap();
    let map = dir.path().join("out.md.map");
    let rebuild = ["build", "page.mds", "-o", "out.md"];
    let warning = "warning: kept stale map out.md.map: not proven to be written by mds";
    #[cfg(unix)]
    let not_a_file = "warning: kept stale map out.md.map: not a regular file";

    let (code, stderr) = run_bounded(
        dir.path(),
        &["build", "page.mds", "--source-map", "-o", "out.md"],
    );
    assert_eq!(code, Some(0), "source-map build: {stderr}");
    assert!(map.is_file(), "the sidecar is written");
    let (code, stderr) = run_bounded(dir.path(), &rebuild);
    assert_eq!(code, Some(0), "control rebuild: {stderr}");
    assert!(
        !map.exists(),
        "control: the sidecar is deleted; stderr: {stderr}"
    );
    assert!(
        stderr.contains("Removed stale map out.md.map"),
        "control: {stderr}"
    );

    let mut mismatches = Vec::new();
    let hand_formatted =
        b"{ \"version\": 3, \"file\": \"out.md\", \"sources\": [], \"names\": [], \"mappings\": \"\" }"
            .to_vec();
    for (label, bytes) in [
        ("hand-formatted, same fields", hand_formatted),
        ("64 MiB of x", vec![b'x'; 64 * 1024 * 1024]),
    ] {
        std::fs::write(&map, &bytes).unwrap();
        let (code, stderr) = run_bounded(dir.path(), &rebuild);
        let kept = std::fs::read(&map).is_ok_and(|now| now == bytes);
        if code != Some(0) || !kept || !stderr.lines().any(|l| l == warning) {
            mismatches.push(format!(
                "{label}: exit {code:?}, left in place: {kept}; stderr: {stderr}"
            ));
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;
        std::fs::remove_file(&map).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(&map)
            .status()
            .expect("mkfifo runs");
        assert!(made.success(), "mkfifo out.md.map");
        let (code, stderr) = run_bounded(dir.path(), &rebuild);
        let fifo = std::fs::symlink_metadata(&map).is_ok_and(|m| m.file_type().is_fifo());
        if code != Some(0) || !fifo || !stderr.lines().any(|l| l == not_a_file) {
            mismatches.push(format!(
                "FIFO: exit {code:?}, left in place: {fifo}; stderr: {stderr}"
            ));
        }

        // A directory is no regular file either; it is not opened, and says so. Unix-only
        // with the FIFO: what opening a directory by path does is not the same on Windows.
        std::fs::remove_file(&map).unwrap();
        std::fs::create_dir(&map).unwrap();
        let (code, stderr) = run_bounded(dir.path(), &rebuild);
        if code != Some(0) || !map.is_dir() || !stderr.lines().any(|l| l == not_a_file) {
            mismatches.push(format!(
                "directory: exit {code:?}, left in place: {}; stderr: {stderr}",
                map.is_dir()
            ));
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:#?}");
}

// ── SM-14b: stdin --source-map sidecar relabels source to <stdin> ────────────
//
// After the STRING_SOURCE_MAP_LABEL fix, stdin builds emit "input.mds" in
// sources[0].  relativize_source_path Rule 1 must relabel it to "<stdin>"
// (AC-FUNC-12).  Verifies both the relabeling AND that "input.mds" / "<source>"
// never leak into the sidecar map.

#[test]
fn sm14b_stdin_source_map_sidecar_relabels_source_to_stdin() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("stdin_out.md");
    let map_path = dir.path().join("stdin_out.md.map");

    let mut child = mds_bin()
        .args(["build", "-", "--source-map", "-o", out.to_str().unwrap()])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("mds binary should spawn");

    use std::io::Write as _;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"---\nname: World\n---\nHello {{name}}!\n")
        .unwrap();

    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "stdin --source-map sidecar should succeed"
    );

    let map_json = read_map_json(&map_path);
    let sources = map_json["sources"]
        .as_array()
        .expect("sources must be array");

    // Must use "<stdin>" — never "input.mds" or "<source>".
    assert!(
        sources.iter().any(|s| s.as_str() == Some("<stdin>")),
        "stdin sidecar must label source as \"<stdin>\"; got: {sources:?}"
    );
    assert!(
        !sources.iter().any(|s| s.as_str() == Some("input.mds")),
        "\"input.mds\" must not leak into stdin sidecar sources[]; got: {sources:?}"
    );
    assert!(
        !sources.iter().any(|s| s.as_str() == Some("<source>")),
        "\"<source>\" must not appear in stdin sidecar sources[]; got: {sources:?}"
    );
}

// ── SM-16: --inline -o - (stdout) produces relativized map, no absolute paths─
//
// Before the relativize_source_map_fields fix, the early return on None
// output bypassed relativization entirely, leaking absolute filesystem paths
// into inline data-URI source maps.  After the fix, map_dir = PathBuf::new()
// so paths are relativized against CWD unconditionally.

/// SM-16a: file input + --inline + -o - → stdout carrier has no absolute paths.
#[test]
fn sm16a_file_inline_stdout_no_absolute_paths() {
    // Run the binary against a real fixture with --inline -o -
    let result = mds_bin()
        .args([
            "build",
            fixture("sm_basic.mds").to_str().unwrap(),
            "--source-map",
            "--inline",
            "-o",
            "-",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("mds binary should run");

    assert!(
        result.status.success(),
        "file --inline -o - must succeed; stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );

    let stdout = String::from_utf8_lossy(&result.stdout);
    // Extract and decode the inline data-URI carrier.
    let prefix = "<!--# sourceMappingURL=data:application/json;base64,";
    let suffix = " -->";
    let start = stdout
        .find(prefix)
        .expect("stdout must contain inline source-map carrier");
    let rest = &stdout[start + prefix.len()..];
    let end = rest
        .find(suffix)
        .expect("carrier must be closed with \" -->\"");
    let b64 = &rest[..end];
    let decoded = base64_decode(b64);
    let json: serde_json::Value = serde_json::from_slice(&decoded).unwrap();

    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = crate_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root must be two levels above crate dir");
    let cwd = std::env::current_dir().unwrap_or_else(|_| workspace.to_path_buf());
    let home = std::env::var("HOME").unwrap_or_default();
    let home_name = std::path::Path::new(&home)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");

    let sources = json["sources"].as_array().expect("sources must be array");
    for src in sources {
        let s = src.as_str().expect("source must be string");
        assert_source_is_contained(s, workspace, &cwd, &[home_name]);
    }

    // `file` field must be absent for stdout output (no output filename).
    assert!(
        json.get("file").map(|v| v.is_null()).unwrap_or(true),
        "`file` field must be absent or null for stdout inline map; got: {:?}",
        json.get("file")
    );
}

/// SM-16b: stdin + --inline + -o - → previously rejected, now allowed.
///
/// The false rejection "--inline cannot be used with -o -" was deleted.
/// The inline carrier embeds in the output stream identically to file input.
#[test]
fn sm16b_stdin_inline_stdout_now_allowed() {
    let mut child = mds_bin()
        .args(["build", "-", "--source-map", "--inline", "-o", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("mds binary should spawn");

    use std::io::Write as _;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"Hello World!\n")
        .unwrap();

    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "stdin --inline -o - must succeed after removing the false rejection; \
         stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );

    let stdout = String::from_utf8_lossy(&result.stdout);
    // Must contain an inline carrier.
    assert!(
        stdout.contains("<!--# sourceMappingURL=data:application/json;base64,"),
        "stdin --inline -o - must embed a source-map carrier in stdout; stdout: {stdout:?}"
    );

    // Decode and verify no absolute paths in sources.
    let prefix = "<!--# sourceMappingURL=data:application/json;base64,";
    let suffix = " -->";
    let start = stdout.find(prefix).unwrap();
    let rest = &stdout[start + prefix.len()..];
    let end = rest.find(suffix).unwrap();
    let decoded = base64_decode(&rest[..end]);
    let json: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = crate_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root must be two levels above crate dir");
    let cwd = std::env::current_dir().unwrap_or_else(|_| workspace.to_path_buf());
    let home = std::env::var("HOME").unwrap_or_default();
    let home_name = std::path::Path::new(&home)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");

    let sources = json["sources"].as_array().expect("sources must be array");
    // Stdin source must be relabeled to "<stdin>" by apply_source_map_file_label.
    assert!(
        sources.iter().any(|s| s.as_str() == Some("<stdin>")),
        "stdin --inline stdout must label source as \"<stdin>\"; got: {sources:?}"
    );
    for src in sources {
        let s = src.as_str().expect("source must be string");
        // "<stdin>" is a sentinel — assert_source_is_contained returns early for it.
        assert_source_is_contained(s, workspace, &cwd, &[home_name]);
    }
}

// ── SM-SEC3: `..`-escape guard — deepCWD/output dir must not leak path layout ──

/// Regression gate for the SEC-3 fix (ADR-005 / AC-SEC-01 / avoids PF-004).
///
/// Before the fix, `relativize_source_path` only guarded against paths that were
/// still ABSOLUTE after relativization (starts with `/` or Windows drive form).
/// A source file that lives OUTSIDE the map directory produces a `../`-escaping
/// relative path whose `..` chain grows with the nesting depth — reconstructing
/// the full absolute path and leaking USERNAME + directory layout.
///
/// Covers BOTH output modes to prevent the per-mode divergence PF-004 describes:
/// - sidecar map: `map_dir = effective_parent(out_path)` (absolute, deep)
/// - inline stdout: `map_dir = CWD` (process runs from a deep directory)
///
/// Assertion: no source entry contains `../` components, and no entry contains
/// the random source-tempdir name that would confirm path reconstruction.
#[test]
fn sm_sec3_dotdot_escape_falls_back_to_basename() {
    let src_dir = tempfile::tempdir().unwrap();
    let out_dir = tempfile::tempdir().unwrap();

    // Record the random dir-name; if it appears in sources[] the path escaped.
    let src_dir_name = src_dir
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();

    // Source file is in src_dir — completely separate from the output tree.
    let src_path = src_dir.path().join("input.mds");
    std::fs::write(&src_path, "Hello SEC-3!\n").unwrap();

    // Deep output directory — enough levels that the old relative_path() call
    // produces a long `../../../...` chain back to src_dir under the old code.
    let deep_out_dir = out_dir.path().join("a/b/c/d/e/f/g/h/i/j");
    std::fs::create_dir_all(&deep_out_dir).unwrap();
    let out_path = deep_out_dir.join("out.md");

    // ── sidecar case ─────────────────────────────────────────────────────────
    // map_dir = effective_parent(out_path) = deep_out_dir (absolute).
    // relative_path(deep_out_dir, src_path) escapes via `../` under the old code.
    let result = mds_bin()
        .arg("build")
        .arg(&src_path)
        .arg("--source-map")
        .arg("-o")
        .arg(&out_path)
        .output()
        .expect("mds build (sidecar) should run");
    assert!(
        result.status.success(),
        "sidecar build should succeed; stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );

    let map_path = deep_out_dir.join("out.md.map");
    let v = read_map_json(&map_path);
    let sidecar_sources = v["sources"].as_array().expect("sources must be array");

    for src in sidecar_sources {
        let s = src.as_str().expect("source must be string");
        // SEC-3: must NOT start with `../` — the `..`-escape guard must have fired.
        assert!(
            !s.starts_with("../"),
            "sidecar sources[] must not contain a `..`-escaping path \
             (SEC-3 guard must fire); got: {s:?}"
        );
        assert_ne!(s, "..", "sidecar sources[] must not be bare `..`");
        // Pre-existing guard: must NOT be an absolute path.
        assert!(
            !s.starts_with('/'),
            "sidecar sources[] must not be absolute; got: {s:?}"
        );
        // Key assertion: the random src-tempdir name must NOT appear.  If it does,
        // the `..` chain reconstructed the filesystem path — the exact leak the
        // PR description claimed was fixed but was not.
        assert!(
            !s.contains(src_dir_name.as_str()),
            "sidecar sources[] must not contain the source tempdir name \
             (path reconstruction leak); dir={src_dir_name:?} entry={s:?}"
        );
    }

    // ── inline stdout case ────────────────────────────────────────────────────
    // map_dir = CWD when -o - is used (PathBuf::new() → abs_map_dir = current_dir).
    // Running from deep_out_dir makes CWD == deep_out_dir, so the relative path
    // from CWD to src_path escapes via `../` under the old code.
    let inline_result = mds_bin()
        .current_dir(&deep_out_dir)
        .arg("build")
        .arg(&src_path)
        .args(["--source-map", "--inline", "-o", "-"])
        .output()
        .expect("mds build --inline should run");
    assert!(
        inline_result.status.success(),
        "inline build should succeed; stderr: {}",
        String::from_utf8_lossy(&inline_result.stderr)
    );

    let stdout = String::from_utf8_lossy(&inline_result.stdout);
    let prefix = "<!--# sourceMappingURL=data:application/json;base64,";
    let suffix = " -->";
    let start = stdout
        .find(prefix)
        .expect("stdout must contain inline source-map carrier");
    let rest = &stdout[start + prefix.len()..];
    let end = rest
        .find(suffix)
        .expect("carrier must be closed with \" -->\"");
    let decoded = base64_decode(&rest[..end]);
    let inline_json: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
    let inline_sources = inline_json["sources"]
        .as_array()
        .expect("inline sources must be array");

    for src in inline_sources {
        let s = src.as_str().expect("source must be string");
        assert!(
            !s.starts_with("../"),
            "inline sources[] must not contain a `..`-escaping path \
             (SEC-3 guard must fire); got: {s:?}"
        );
        assert_ne!(s, "..", "inline sources[] must not be bare `..`");
        assert!(
            !s.starts_with('/'),
            "inline sources[] must not be absolute; got: {s:?}"
        );
        assert!(
            !s.contains(src_dir_name.as_str()),
            "inline sources[] must not contain the source tempdir name \
             (path reconstruction leak); dir={src_dir_name:?} entry={s:?}"
        );
    }
}

// ── SM-18: explicit --source-map without -o → hard error (C2/F3) ─────────────

/// `mds build <file> --source-map -o -` (sidecar + stdout) must fail with a clear
/// message explaining that sidecar mode requires an output file path (C2/F3 explicit-flag case).
///
/// `-o -` routes output to stdout so `output_path` is `None`; without it, builds
/// write next to the source file and no error fires.
#[test]
fn sm18_explicit_sidecar_flag_without_output_hard_errors() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    std::fs::write(&src, "# Hello\n").unwrap();

    // -o - routes output to stdout, making output_path=None and triggering the hard error.
    let result = mds_bin()
        .args(["build", "--source-map", "-o", "-"])
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("mds binary should run");

    assert!(
        !result.status.success(),
        "explicit --source-map -o - must fail (sidecar cannot write to stdout); stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("sidecar") || stderr.contains("output file") || stderr.contains("-o"),
        "error must mention sidecar / output-file / -o; got: {stderr:?}"
    );
    // Must also mention alternatives so the user knows what to do.
    assert!(
        stderr.contains("--inline") || stderr.contains("--no-source-map"),
        "error must mention --inline or --no-source-map as alternatives; got: {stderr:?}"
    );
}

// ── SM-19: config source_map without -o → warning + stdout (C2/F3) ───────────

/// `mds build <file> -o -` with `mds.json` setting `source_map=true` must degrade
/// gracefully: write compiled content to stdout, emit a warning on stderr naming the
/// config file, and exit 0 (C2/F3 config-sourced case).
///
/// `-o -` routes output to stdout, making `output_path=None` and triggering the
/// config-degrade path. Without `-o -`, a file build writes next to the source.
#[test]
fn sm19_config_source_map_sidecar_without_output_degrades_with_warning() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    std::fs::write(&src, "# Hello\n").unwrap();
    // Place an mds.json that sets source_map=true in the same directory.
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"build": {"source_map": true}}"#,
    )
    .unwrap();

    let result = mds_bin()
        .args(["build", "-o", "-"]) // -o - routes to stdout (output_path=None)
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("mds binary should run");

    assert!(
        result.status.success(),
        "config-sourced source_map with -o - must exit 0 (degrade gracefully); \
         stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Compiled content should appear on stdout.
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(
        !stdout.is_empty(),
        "compiled content must be written to stdout; stdout was empty"
    );
    // A degradation warning must appear on stderr.
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("source_map") || stderr.contains("mds.json"),
        "warning must mention source_map or mds.json; got: {stderr:?}"
    );
    assert!(
        stderr.contains("warning") || stderr.contains("no effect"),
        "output must look like a warning, not an error; got: {stderr:?}"
    );
}

// ── SM-19q: same but --quiet suppresses the warning ──────────────────────────

/// Same as SM-19 but with `--quiet`: content goes to stdout, no warning emitted.
#[test]
fn sm19q_config_source_map_without_output_quiet_no_warning() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    std::fs::write(&src, "# Hello\n").unwrap();
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"build": {"source_map": true}}"#,
    )
    .unwrap();

    let result = mds_bin()
        .args(["build", "--quiet", "-o", "-"]) // -o - routes to stdout
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("mds binary should run");

    assert!(
        result.status.success(),
        "--quiet config-sourced source_map with -o - must exit 0; stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.is_empty(),
        "--quiet must suppress the degradation warning; got: {stderr:?}"
    );
}

// ── SM-20: --embed-sources without --source-map → warning (C3/D6) ────────────

/// When `mds.json` sets `embed_sources=true` but `source_map` is not enabled
/// (neither in config nor via `--source-map`), the build must warn that embed_sources
/// has no effect and still succeed (C3/D6).
///
/// Note: the CLI `--embed-sources` flag requires `--source-map` (Clap enforces this),
/// so the only way embed_sources can be active without source_map is via the config file.
#[test]
fn sm20_embed_sources_without_source_map_warns() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    let out = dir.path().join("out.md");
    std::fs::write(&src, "# Hello\n").unwrap();
    // Config has embed_sources=true but no source_map=true.
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"build": {"embed_sources": true}}"#,
    )
    .unwrap();

    let result = mds_bin()
        .args(["build", "-o"])
        .arg(&out)
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("mds binary should run");

    assert!(
        result.status.success(),
        "config embed_sources without source_map must still succeed (warning only); \
         stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("embed_sources") && stderr.contains("no effect"),
        "stderr must warn that embed_sources has no effect without source maps; got: {stderr:?}"
    );
    assert!(
        stderr.contains("warning: embed_sources has no effect without source maps;"),
        "the quiet run below must suppress this exact warning; got: {stderr:?}"
    );

    let quiet_out = dir.path().join("quiet.md");
    let result = mds_bin()
        .args(["build", "--quiet", "-o"])
        .arg(&quiet_out)
        .arg(&src)
        .output()
        .expect("mds binary should run");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{stderr}");
    assert_eq!(std::fs::read_to_string(quiet_out).unwrap(), "# Hello\n");
    assert_eq!(stderr, "", "quiet file build must not warn");
}

/// Config `embed_sources=true` WITH `source_map=true` must NOT emit the embed_sources
/// warning (the combination is valid and should produce sourcesContent in the map).
#[test]
fn sm20b_embed_sources_with_source_map_no_warning() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("hello.mds");
    let out = dir.path().join("out.md");
    std::fs::write(&src, "# Hello\n").unwrap();
    // Both embed_sources and source_map are true — no warning expected.
    std::fs::write(
        dir.path().join("mds.json"),
        r#"{"build": {"embed_sources": true, "source_map": true}}"#,
    )
    .unwrap();

    let result = mds_bin()
        .args(["build", "-o"])
        .arg(&out)
        .arg(&src)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("mds binary should run");

    assert!(
        result.status.success(),
        "config embed_sources+source_map must succeed; stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        !stderr.contains("no effect"),
        "embed_sources+source_map must NOT warn about no effect; got: {stderr:?}"
    );
}

// ── Atomic `.map` sidecars (#227) ────────────────────────────────────────────
//
// Both sidecar writers — the single-file `-o` path and the stdin `-o` path — go through
// `crate::output::atomic_write_file`, so a symlink at `<out>.map` is refused instead of
// being written through. These two tests are the only way to tell the sites apart from
// the CLI: they differ only in how the source reaches the compiler.

/// T-S1: single-file `--source-map` refuses a symlinked sidecar path.
#[test]
fn build_source_map_sidecar_symlink_target_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("in.mds");
    std::fs::write(&src, "Hello sidecar!\n").unwrap();
    let out = dir.path().join("out.md");
    let real = dir.path().join("real.map");
    std::fs::write(&real, "OLD").unwrap();
    if !make_symlink(&real, &dir.path().join("out.md.map")) {
        return;
    }

    let result = mds_bin()
        .arg("build")
        .arg(&src)
        .arg("--source-map")
        .arg("-o")
        .arg(&out)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
    assert_ne!(
        result.status.code(),
        Some(0),
        "a symlinked sidecar path must fail the build; stderr: {stderr}"
    );
    assert!(
        stderr.contains("symlink"),
        "the refusal must say why; got: {stderr:?}"
    );
    assert!(
        out.exists(),
        "the compiled artifact itself is written before the sidecar and must survive"
    );
    assert_eq!(
        std::fs::read_to_string(&real).unwrap(),
        "OLD",
        "the symlink target must not be written through"
    );
}

/// T-S2: the stdin `--source-map` sidecar writer is a second, distinct site — it must
/// refuse a symlinked sidecar path too.
#[test]
fn build_stdin_source_map_sidecar_symlink_target_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.md");
    let real = dir.path().join("real.map");
    std::fs::write(&real, "OLD").unwrap();
    if !make_symlink(&real, &dir.path().join("out.md.map")) {
        return;
    }

    let mut child = mds_bin()
        .args(["build", "-", "--source-map", "-o", out.to_str().unwrap()])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("mds binary should spawn");

    use std::io::Write as _;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"---\nname: World\n---\nHello {{name}}!\n")
        .unwrap();

    let result = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
    assert_ne!(
        result.status.code(),
        Some(0),
        "a symlinked sidecar path must fail the stdin build; stderr: {stderr}"
    );
    assert!(
        stderr.contains("symlink"),
        "the refusal must say why; got: {stderr:?}"
    );
    assert!(
        out.exists(),
        "the compiled artifact itself is written before the sidecar and must survive"
    );
    assert_eq!(
        std::fs::read_to_string(&real).unwrap(),
        "OLD",
        "the symlink target must not be written through"
    );
}
