//! Project configuration and compile input paths.

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use crate::write::Inputs;
use mds::{effective_parent, MAX_TRAVERSAL_DEPTH};
use miette::Result;
use serde::Deserialize;

// ── Project config (mds.json) ─────────────────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
pub(crate) struct MdsConfig {
    #[serde(default)]
    pub(crate) build: BuildConfig,
    /// Loaded (and validated — a malformed `fmt` section still fails config
    /// loading) for forward-compatibility, but not yet consulted by `mds fmt`
    /// — see `FmtConfig`.
    #[allow(
        dead_code,
        reason = "scaffolding for a rule not implemented until a future version"
    )]
    #[serde(default)]
    pub(crate) fmt: FmtConfig,
    /// Per-rule severity overrides for `mds lint` (AC-F-17).
    ///
    /// Unknown severity VALUES fail config loading loudly (see [`LintCliConfig`]).
    /// Unknown rule NAMES: only `mds lint` warns on stderr and continues — single-file
    /// mode via `load_lint_config`, directory mode via `LintDirCtx::config_for`.
    /// `mds build`, `check`, `fmt`, and `watch` load this field but do not emit the
    /// warning — an accepted asymmetry, not an oversight (see CHANGELOG).
    #[serde(default)]
    pub(crate) lint: LintCliConfig,
    /// The `network` section: it can only narrow the grant of `mds build --allow-net`,
    /// and with no flag it opens nothing. An unknown key and an item that is not in the
    /// allow-item grammar fail config loading, for every command that loads `mds.json`.
    #[serde(default)]
    pub(crate) network: Option<NetworkConfig>,
    #[serde(default, deserialize_with = "deserialize_variants")]
    pub(crate) variants: BTreeMap<String, VariantConfig>,
}

pub(super) const MAX_VARIANTS: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VariantConfig {
    #[serde(deserialize_with = "deserialize_variant_vars")]
    pub(crate) vars: HashMap<String, mds::Value>,
}

fn deserialize_variant_vars<'de, D>(
    deserializer: D,
) -> Result<HashMap<String, mds::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    mds::parse_json_vars(value)
        .map_err(|_| serde::de::Error::custom("variant vars must be an object of MDS values"))
}

fn deserialize_variants<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, VariantConfig>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{value::MapAccessDeserializer, DeserializeSeed, Error, MapAccess, Visitor};

    struct VariantObject;

    impl<'de> DeserializeSeed<'de> for VariantObject {
        type Value = VariantConfig;

        fn deserialize<V: serde::Deserializer<'de>>(self, d: V) -> Result<Self::Value, V::Error> {
            d.deserialize_map(self)
        }
    }

    impl<'de> Visitor<'de> for VariantObject {
        type Value = VariantConfig;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a variant object")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            VariantConfig::deserialize(MapAccessDeserializer::new(map))
        }
    }

    struct VariantsVisitor;

    impl<'de> Visitor<'de> for VariantsVisitor {
        type Value = BTreeMap<String, VariantConfig>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map of variant names to variant objects")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut variants = BTreeMap::new();
            for _ in 0..MAX_VARIANTS {
                let Some(name) = map.next_key::<String>()? else {
                    return Ok(variants);
                };
                if !valid_variant_name(&name) {
                    return Err(Error::custom(format!(
                        "invalid variant name '{}'",
                        crate::output::safe_inline(&name)
                    )));
                }
                if variants.contains_key(&name) {
                    return Err(Error::custom(format!("duplicate variant name '{name}'")));
                }
                let variant = map.next_value_seed(VariantObject).map_err(|_| {
                    Error::custom(
                        "each variant must be an object with a vars object and no other fields",
                    )
                })?;
                variants.insert(name, variant);
            }
            if map.next_key::<serde::de::IgnoredAny>()?.is_some() {
                return Err(Error::custom("mds.json supports at most 32 variants"));
            }
            Ok(variants)
        }
    }

    deserializer
        .deserialize_map(VariantsVisitor)
        .map_err(|e| Error::custom(format_args!("{VARIANTS_CONFIG_ERROR} {e}")))
}

const VARIANTS_CONFIG_ERROR: &str = "invalid variants config:";

pub(super) fn valid_variant_name(name: &str) -> bool {
    matches!(name.as_bytes(), [b'a'..=b'z' | b'0'..=b'9', ..])
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
        && !matches!(name, "con" | "prn" | "aux" | "nul")
        && !matches!(
            name.as_bytes(),
            [b'c', b'o', b'm', b'0'..=b'9'] | [b'l', b'p', b't', b'0'..=b'9']
        )
}

/// mds.json `network` section. Each key can only narrow the flags of `mds build`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NetworkConfig {
    /// The allow list. Each item must permit no request that the `--allow-net` list
    /// refuses.
    #[serde(default, deserialize_with = "deserialize_allow_items")]
    pub(crate) allow: Option<Vec<mds::AllowItem>>,
    /// The import opt-in. `true` needs `--allow-net-imports`.
    #[serde(default)]
    pub(crate) allow_imports: Option<bool>,
}

/// `network.allow` read by [`mds::AllowItem::parse`], the one item parser of every host
/// surface. An item that it refuses fails with its fixed reason and the item index, never
/// the item text.
fn deserialize_allow_items<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Vec<mds::AllowItem>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let texts = Vec::<String>::deserialize(deserializer)?;
    let mut items = Vec::with_capacity(texts.len());
    for (index, text) in texts.iter().enumerate() {
        match mds::AllowItem::parse(text) {
            Ok(item) => items.push(item),
            Err(refused) => {
                return Err(serde::de::Error::custom(format!(
                    "network.allow[{index}]: {refused}"
                )))
            }
        }
    }
    Ok(Some(items))
}

/// mds.json `lint` section: per-rule severity overrides.
///
/// Mirrors the core `LintConfig` shape but lives in the CLI so it can be
/// loaded alongside `BuildConfig` / `FmtConfig` as part of `MdsConfig`.
///
/// Unknown severity VALUES (e.g. `"banana"`) fail config loading (exit 1), because
/// `Severity` is a closed enum with no sensible fallback. Unknown rule NAMES: only
/// `mds lint` warns on stderr and continues — single-file mode via
/// `load_lint_config`, directory mode via `LintDirCtx::config_for`. `mds build`,
/// `check`, `fmt`, and `watch` deserialize this struct but do not emit the
/// warning — an accepted asymmetry, not an oversight (see CHANGELOG).
#[derive(Debug, Default, Deserialize)]
pub(crate) struct LintCliConfig {
    #[serde(default, deserialize_with = "deserialize_lint_rules")]
    pub(crate) rules: HashMap<String, mds::Severity>,
}

/// `lint.rules` read by [`mds::parse_rule_severities`], the reader the napi, WASM and
/// Python bindings use for their `rules` option (#175, #418): a value that is not one
/// of the four severity spellings fails with its error, which names the rule and the
/// value — `lint.rules["<name>"]: unknown severity "<value>"; …`, or `lint.rules["<name>"]
/// must be a severity string, got <type>` — each WIRE-escaped as the message is built.
/// serde_json appends the line and column it had reached once the map was read.
fn deserialize_lint_rules<'de, D>(
    deserializer: D,
) -> std::result::Result<HashMap<String, mds::Severity>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let rules = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
    mds::parse_rule_severities(rules, "lint.rules").map_err(serde::de::Error::custom)
}

impl LintCliConfig {
    /// Convert to the core `LintConfig` consumed by `mds::lint_*` functions,
    /// returning any unknown rule names alongside it.
    ///
    /// Uses [`mds::LintConfig::from_rules_checked`] so the caller receives both
    /// the config and the unknowns report in one step, rather than building the
    /// config and optionally invoking a separate check. This closes a gap: a
    /// consumer could previously skip detection silently by not invoking the
    /// separate check.
    /// Note: `#[must_use]` on `from_rules_checked` fires only when the entire
    /// return value is dropped; `let (config, _) = …` silently discards the
    /// `Option<mds::UnknownRuleNames>` and is the caller's own choice (as the
    /// doc of `from_rules_checked` states: the `#[must_use]` only warns "if the
    /// return value is discarded entirely").
    pub(crate) fn into_core_config(self) -> (mds::LintConfig, Option<mds::UnknownRuleNames>) {
        mds::LintConfig::from_rules_checked(self.rules)
    }
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct BuildConfig {
    pub(crate) output_dir: Option<String>,
    /// Enable source-map generation for all builds (equivalent to `--source-map`).
    #[serde(default)]
    pub(crate) source_map: bool,
    /// Embed source text in the source map (equivalent to `--embed-sources`).
    #[serde(default)]
    pub(crate) embed_sources: bool,
    #[serde(default)]
    pub(crate) manifest: Option<ManifestConfig>,
    /// Maximum token estimate for each output, if set.
    #[serde(default, deserialize_with = "deserialize_token_budget")]
    pub(crate) token_budget: Option<NonZeroU64>,
}

const TOKEN_BUDGET_ERROR: &str =
    "build.token_budget must be an integer from 1 to 18446744073709551615";

fn deserialize_token_budget<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<NonZeroU64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    NonZeroU64::deserialize(deserializer)
        .map(Some)
        .map_err(|_| serde::de::Error::custom(TOKEN_BUDGET_ERROR))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ManifestConfig {
    pub(crate) path: String,
    #[serde(default, deserialize_with = "deserialize_record_values")]
    pub(crate) record_values: Vec<String>,
}

fn deserialize_record_values<'de, D>(deserializer: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let names = Vec::<String>::deserialize(deserializer)?;
    if names.len() > 256 || names.iter().any(|name| name.len() > 128) {
        return Err(serde::de::Error::custom(
            "build.manifest.record_values allows at most 256 names of at most 128 bytes each",
        ));
    }
    Ok(names)
}

/// Forward-compatibility scaffolding for `mds fmt` configuration.
///
/// `sort_frontmatter_keys` is not wired into any formatting behavior yet — the
/// v1 ruleset (R1-R4, see `mds-core`'s `formatter` module) deliberately defers
/// frontmatter key sorting to a future version, and there is intentionally no
/// matching CLI flag (a no-op flag would be a clippy/UX liability). The field
/// exists now purely so `{"fmt": {"sort_frontmatter_keys": false}}` parses
/// cleanly today and this won't need a breaking `mds.json` schema change once
/// the rule ships.
#[derive(Debug, Deserialize)]
pub(crate) struct FmtConfig {
    #[allow(
        dead_code,
        reason = "scaffolding for a rule not implemented until a future version"
    )]
    #[serde(default = "default_sort_frontmatter_keys")]
    pub(crate) sort_frontmatter_keys: bool,
}

impl Default for FmtConfig {
    fn default() -> Self {
        Self {
            sort_frontmatter_keys: default_sort_frontmatter_keys(),
        }
    }
}

fn default_sort_frontmatter_keys() -> bool {
    true
}

/// Maximum allowed size for `mds.json` (1 MiB) to prevent runaway memory use.
const MAX_CONFIG_SIZE: u64 = 1024 * 1024;

/// A loaded `mds.json` and the directory that contains it, in two forms.
pub(crate) struct ProjectConfig {
    pub(crate) config: MdsConfig,
    /// The directory, canonical: relative `output_dir` values are resolved against it.
    pub(crate) dir: PathBuf,
    /// The same directory as the start path leads to it — `.`, `sub/..`, one `..` per
    /// step up: the only form a message names it, or a path below it, by (#265, #390).
    pub(crate) shown_dir: PathBuf,
    /// Exact bytes from the bounded read of `mds.json`.
    pub(crate) bytes: Vec<u8>,
}

impl ProjectConfig {
    /// Hash the exact config bytes once per manifest run.
    #[must_use]
    pub(super) fn manifest_digest(&self) -> super::manifest::Sha256 {
        super::manifest::Sha256(super::manifest::hash_bytes(&self.bytes))
    }

    /// `mds.json` itself, as a message names it: `./mds.json`, `sub/../mds.json`.
    pub(crate) fn shown_file(&self) -> PathBuf {
        self.shown_dir.join("mds.json")
    }

    /// `mds.json` itself, below its canonical directory: the file the run read, which no
    /// output is written over (#425).
    pub(crate) fn file(&self) -> PathBuf {
        self.dir.join("mds.json")
    }
}

/// The files the compile of `entry` read, which its output is never written over (#425):
/// the entry — none for stdin — the modules it imported, as the compiler reports them
/// (`dependencies`), and `reads`, the files the whole run reads: the `--vars` file and the
/// `mds.json` in force.
pub(crate) fn compile_inputs(
    entry: Option<&Path>,
    dependencies: &[String],
    reads: &[PathBuf],
) -> Inputs {
    Inputs::new(
        entry
            .map(Path::to_path_buf)
            .into_iter()
            .chain(dependencies.iter().map(PathBuf::from))
            .chain(reads.iter().cloned()),
    )
}

/// The files a whole run reads besides each compile's own, for [`compile_inputs`]: the
/// `--vars` file and the `mds.json` in force (#425).
pub(crate) fn run_reads(vars: Option<&Path>, config: Option<&ProjectConfig>) -> Vec<PathBuf> {
    vars.map(Path::to_path_buf)
        .into_iter()
        .chain(config.map(ProjectConfig::file))
        .collect()
}

/// Walk up from `start` looking for `mds.json`.
///
/// Returns `Ok(Some(config))` when found, `Ok(None)` when no `mds.json` exists in the
/// hierarchy, or `Err(...)` when a file is found but contains invalid JSON.
///
/// Every error names the file by the path `start` leads to it — `./mds.json`,
/// `sub/../mds.json` — escaped by [`crate::output::safe_path`], never by the
/// canonical path the walk uses: that one is absolute, which the caller did not
/// type, and it can carry a forbidden character from a hostile-named directory above
/// the project, since the config loads before the input is validated (#265). The
/// returned [`ProjectConfig`] carries that directory as well, so a later message names
/// an output below it the same way (#390).
pub(crate) fn load_config(start: &Path) -> Result<Option<ProjectConfig>> {
    // Walk upward from `start` (which may be a file; begin at its parent).
    // avoids PF-006: a relative start_dir (e.g. "" or ".") causes current.parent()
    // to return None after just 1–2 iterations, making grandparent mds.json
    // unreachable even when MAX_TRAVERSAL_DEPTH would allow it.  Canonicalize
    // to an absolute path first so every parent() step advances one real directory.
    let Some((current, shown_dir)) = config_dir(start) else {
        return Ok(None);
    };
    let candidate = current.join("mds.json");
    let shown = crate::output::safe_path(&shown_dir.join("mds.json"));
    // The size is taken from the opened file, and the read stops one byte past
    // the cap into a buffer that never grows past it, so an oversized mds.json
    // — or one that grows while it is read — is never held in memory whole
    // (#428).
    let cannot_read = |e: std::io::Error| {
        miette::miette!(
            "cannot read {shown}: {}",
            crate::output::safe_inline(crate::output::io_cause(&e))
        )
    };
    let too_large = |size: u64| {
        miette::miette!("mds.json at {shown} is too large ({size} bytes; maximum is 1 MiB)")
    };
    let mut file = std::fs::File::open(&candidate).map_err(cannot_read)?;
    let size = file.metadata().map_err(cannot_read)?.len();
    if size > MAX_CONFIG_SIZE {
        return Err(too_large(size));
    }
    let bytes = mds::read_at_most(&mut file, MAX_CONFIG_SIZE + 1, size).map_err(cannot_read)?;
    if bytes.len() as u64 > MAX_CONFIG_SIZE {
        return Err(too_large(bytes.len() as u64));
    }
    let raw = std::str::from_utf8(&bytes).map_err(|e| {
        miette::miette!(
            "invalid UTF-8 in {shown}: {}",
            crate::output::safe_inline(e)
        )
    })?;
    let config: MdsConfig = serde_json::from_str(raw).map_err(|e| {
        // Serde adds a position to the fixed field error. Keep other config errors unchanged.
        if e.is_data() && e.to_string().starts_with(TOKEN_BUDGET_ERROR) {
            return mds::MdsError::invalid_options(TOKEN_BUDGET_ERROR).into();
        }
        let invalid_variants = e.is_data() && e.to_string().starts_with(VARIANTS_CONFIG_ERROR);
        let message = format!(
            "invalid mds.json at {shown}: {}",
            crate::output::safe_inline(&e)
        );
        if invalid_variants {
            return mds::MdsError::invalid_options(&message).into();
        }
        miette::miette!(message)
    })?;
    // #265: a `build.output_dir` carrying a forbidden path character — as
    // written, or in the form it resolves to under the config directory (a
    // symlink into a hostile-named directory) — is refused
    // here, at load — `mds::io`, exit 2 — so it never reaches output-path
    // derivation. `load_config` is shared, so this fails every run that loads
    // mds.json, not only the ones that write output: `build`, `watch`, `lint`
    // (every input mode) and `fmt` directory mode. `check` does not load
    // mds.json.
    if let Some(output_dir) = &config.build.output_dir {
        reject_forbidden_config_path("mds.json build.output_dir", output_dir, &current)?;
    }
    if let Some(manifest) = &config.build.manifest {
        const LABEL: &str = "mds.json build.manifest.path";
        reject_forbidden_config_path(LABEL, &manifest.path, &current)?;
        crate::output::reject_config_path_escape(LABEL, &manifest.path)?;
    }
    Ok(Some(ProjectConfig {
        config,
        dir: current,
        shown_dir,
        bytes,
    }))
}

fn reject_forbidden_config_path(label: &str, typed: &str, config_dir: &Path) -> Result<()> {
    let path = Path::new(typed);
    crate::output::reject_forbidden_output_path(label, path.as_os_str())?;
    crate::output::reject_forbidden_resolved_output_path(
        label,
        &config_dir.join(path),
        path.as_os_str(),
    )?;
    Ok(())
}

/// The directory [`load_config`] finds `mds.json` in for `start`, without reading it:
/// walking up from `start` — its parent when it is no directory — made canonical first, at
/// most [`MAX_TRAVERSAL_DEPTH`] directories, the first that holds a file named `mds.json`.
/// Returned canonical, and as `start` leads to it (`.`, one `..` per step up); `None` when
/// no directory on the way holds one.
fn config_dir(start: &Path) -> Option<(PathBuf, PathBuf)> {
    let raw_start_dir = if start.is_dir() {
        start.to_path_buf()
    } else {
        effective_parent(start).to_path_buf()
    };

    // The directory as `start` names it, one `..` per step up: what an error shows.
    let mut shown_dir = raw_start_dir.clone();
    let mut current = match raw_start_dir.canonicalize() {
        Ok(p) => p,
        Err(_) => raw_start_dir,
    };
    // Cap prevents unbounded traversal on unusual filesystems.
    for _ in 0..MAX_TRAVERSAL_DEPTH {
        if current.join("mds.json").is_file() {
            return Some((current, shown_dir));
        }
        match current.parent() {
            Some(parent) => current = parent.to_path_buf(),
            None => break,
        }
        shown_dir.push("..");
    }
    None
}

/// The inputs of `source`, a directory run's, which its output is never written over
/// (#425): [`compile_inputs`]'s — `source`, the modules its compile imported
/// (`dependencies`) and `reads`, the files the whole run reads — and the `mds.json` nearest
/// `source`, the one `mds build <source>` or `mds watch <source>` would hold in force,
/// found as [`load_config`] finds it. A directory run reads one `mds.json`, from its
/// directory argument upward, and never reads one nearer a source; but an output never
/// replaces it either, as it would not in file mode. That one is searched for only by a
/// write that meets a file at its output, and then at that moment
/// ([`Inputs::and_found_from`]): where nothing is, nothing is replaced.
pub(crate) fn source_inputs(source: &Path, dependencies: &[String], reads: &[PathBuf]) -> Inputs {
    compile_inputs(Some(source), dependencies, reads).and_found_from(source, nearest_config)
}

/// The `mds.json` nearest `source`, found as [`load_config`] finds it, if any.
fn nearest_config(source: &Path) -> Option<PathBuf> {
    config_dir(source).map(|(dir, _)| dir.join("mds.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_budget_config(raw: &str) -> Result<Option<ProjectConfig>> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mds.json"), raw).unwrap();
        load_config(dir.path())
    }

    #[test]
    fn variants_config_refuses_invalid_names_and_caps_the_count() {
        for name in [
            "UPPER",
            "a.b",
            "a/b",
            "a\\b",
            "..",
            "-dash",
            "_first",
            "con",
            "prn",
            "com1",
            "lpt9",
            "",
            &"a".repeat(65),
        ] {
            let raw = serde_json::json!({"variants": {name: {"vars": {}}}});
            let error = load_budget_config(&raw.to_string())
                .err()
                .expect("invalid variants config must fail");
            assert_eq!(super::super::exit_code(&error), 2, "{name:?}");
            assert!(error.to_string().contains("invalid variant name"));
        }
        let variants = |count| {
            let mut variants = serde_json::Map::new();
            for index in 0..count {
                variants.insert(
                    format!("a-{}_{}", "b".repeat(58), index),
                    serde_json::json!({"vars": {}}),
                );
            }
            serde_json::json!({"variants": variants}).to_string()
        };
        assert!(load_budget_config(&variants(32)).is_ok());
        let error = load_budget_config(&variants(33))
            .err()
            .expect("invalid variants config must fail");
        assert_eq!(super::super::exit_code(&error), 2);
        assert!(error.to_string().contains("at most 32 variants"));
    }

    #[test]
    fn variants_config_requires_strict_variant_objects_and_object_vars() {
        for raw in [
            r#"{"variants":{"a":{"vars":{},"varz":{}}}}"#,
            r#"{"variants":{"a":{"vars":null}}}"#,
            r#"{"variants":{"a":{"vars":[]}}}"#,
            r#"{"variants":{"a":[{}]}}"#,
            r#"{"variants":{"a":{"vars":{},"vars":{}}}}"#,
            r#"{"variants":{"a":{"vars":{}},"a":{"vars":{}}}}"#,
            r#"{"variants":{"a":{}}}"#,
        ] {
            assert_eq!(
                super::super::exit_code(
                    &load_budget_config(raw)
                        .err()
                        .expect("invalid variants config must fail")
                ),
                2
            );
        }
        assert!(
            load_budget_config(r#"{"build":{"source_map":true}}"#)
                .unwrap()
                .unwrap()
                .config
                .build
                .source_map
        );
    }

    #[test]
    fn token_budget_config_refuses_invalid_values_with_exit_2() {
        for value in [
            "0",
            "-1",
            "1.0",
            r#""not-a-budget""#,
            "18446744073709551616",
            "null",
            &"9".repeat(310),
        ] {
            let raw = format!(r#"{{"build":{{"token_budget":{value}}}}}"#);
            let err = load_budget_config(&raw)
                .err()
                .unwrap_or_else(|| panic!("invalid token budget {value} must fail"));
            assert_eq!(super::super::exit_code(&err), 2, "{value}");
            assert_eq!(
                err.to_string(),
                "invalid options: build.token_budget must be an integer from 1 to 18446744073709551615",
                "{value}"
            );
        }
    }

    #[test]
    fn token_budget_config_accepts_positive_integers_and_old_configs() {
        for (raw, expected) in [
            (r#"{}"#, None),
            (r#"{"build":{"source_map":true,"unknown":true}}"#, None),
            (r#"{"build":{"token_budget":1}}"#, Some(1)),
            (
                r#"{"build":{"token_budget":18446744073709551615}}"#,
                Some(u64::MAX),
            ),
        ] {
            let config = load_budget_config(raw).unwrap().unwrap();
            assert_eq!(
                config.config.build.token_budget.map(NonZeroU64::get),
                expected,
                "{raw}"
            );
        }
    }

    fn load_manifest_config(value: serde_json::Value) -> Result<Option<ProjectConfig>> {
        let dir = tempfile::tempdir().unwrap();
        let config = serde_json::json!({"build": {"manifest": value}});
        std::fs::write(dir.path().join("mds.json"), config.to_string()).unwrap();
        load_config(dir.path())
    }

    #[test]
    fn manifest_digest_uses_the_bytes_that_the_loader_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mds.json");
        let raw = b"{\r\n  \"build\": {}\r\n}\r\n";
        std::fs::write(&path, raw).unwrap();
        let config = load_config(dir.path()).unwrap().unwrap();
        std::fs::write(&path, b"{}\n").unwrap();
        assert_eq!(config.bytes, raw);
        assert_eq!(
            config.manifest_digest().0,
            super::super::manifest::hash_bytes(raw)
        );
    }

    #[test]
    fn manifest_config_rejects_unknown_fields_and_invalid_types() {
        for value in [
            serde_json::json!({"path": "lock.json", "unexpected": true}),
            serde_json::json!({"record_values": []}),
            serde_json::json!({"path": 0}),
            serde_json::json!({"path": "lock.json", "record_values": [0]}),
        ] {
            assert!(
                load_manifest_config(value).is_err(),
                "invalid manifest config must fail"
            );
        }
        assert!(load_manifest_config(serde_json::json!({"path": "lock.json"})).is_ok());
    }

    #[test]
    fn manifest_config_caps_the_count_and_byte_length_of_names() {
        let name = "é".repeat(64);
        let value = |names| serde_json::json!({"path": "lock.json", "record_values": names});
        assert!(load_manifest_config(value(vec![name.clone(); 256])).is_ok());
        assert!(load_manifest_config(value(vec![name; 257])).is_err());
        assert!(load_manifest_config(value(vec!["é".repeat(65)])).is_err());
    }

    #[test]
    fn manifest_config_rejects_forbidden_or_outside_typed_paths() {
        let root = tempfile::tempdir().unwrap();
        let absolute = root.path().join("lock.json");
        let forbidden = format!("lock{}.json", char::from(0x1b));
        for path in [
            absolute.to_str().unwrap(),
            "nested/../lock.json",
            &forbidden,
        ] {
            let value = serde_json::json!({"path": path});
            let err = load_manifest_config(value)
                .err()
                .expect("manifest path must fail");
            assert!(matches!(
                err.downcast_ref::<mds::MdsError>(),
                Some(mds::MdsError::Io { .. })
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn manifest_config_rejects_a_forbidden_resolved_path() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(format!("target{}", char::from(0x1b)));
        std::fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("linked")).unwrap();
        std::fs::write(
            dir.path().join("mds.json"),
            r#"{"build":{"manifest":{"path":"linked/lock.json"}}}"#,
        )
        .unwrap();
        let err = load_config(dir.path())
            .err()
            .expect("resolved manifest path must fail");
        assert!(err.to_string().contains(
            "mds.json build.manifest.path resolved path contains forbidden character U+001B"
        ));
    }

    // ── T5: malformed fmt config fails config loading ─────────────────────────

    #[test]
    fn fmt_config_malformed_bool_field_fails_loading() {
        // `FmtConfig.sort_frontmatter_keys` is a `bool`. Supplying a string
        // value must cause `serde_json` to reject the config, so `load_config`
        // returns `Err` rather than silently using the default. This ensures a
        // bad `mds.json` is reported loudly rather than quietly ignored.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("mds.json"),
            r#"{"fmt": {"sort_frontmatter_keys": "not-a-bool"}}"#,
        )
        .unwrap();

        let result = load_config(dir.path());
        assert!(
            result.is_err(),
            "a malformed fmt config (wrong type for sort_frontmatter_keys) must fail config loading"
        );
    }

    #[test]
    fn fmt_config_valid_section_loads_cleanly() {
        // Complement to the malformed test: a well-typed fmt section must parse
        // without error and produce the expected field value.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("mds.json"),
            r#"{"fmt": {"sort_frontmatter_keys": false}}"#,
        )
        .unwrap();

        let result = load_config(dir.path()).expect("valid fmt config must load");
        let config = result.expect("mds.json must be found").config;
        assert!(
            !config.fmt.sort_frontmatter_keys,
            "sort_frontmatter_keys: false must deserialize correctly"
        );
    }
}
