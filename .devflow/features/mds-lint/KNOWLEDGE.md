---
feature: mds-lint
name: mds lint — Static Analysis Engine and Tiered --fix
description: "Use when adding or modifying lint rules, extending the --fix pipeline, changing the JSON wire format, wiring lint into a binding layer, debugging unexpected exit codes and reverify gate refusals, or working on the ESC/bidi/newline injection defences. Keywords: mds lint, LintDiagnostic, fix_removals, fix_edits, TextEdit, FixLineSpan, diag_to_edits, LintResult, LintConfig, to_canonical_json, fix tier, reverify gate, FixOutcome, PartiallyFixed, apply_fixes_incremental, preview_fixes, PreviewOutcome, set_diag_display_path, AnalysisContext, ElseifBranch, end_offset, DefineFact, assertKnownKeys, CheckOptions, unreachable-branch, unused-variable, duplicate-import, empty-block, legacy-interpolation, literal-directive, is_output_neutral, all_output_neutral, Tier A Tier B Tier C, structural-standalone, compile-clean, is_standalone, sanitize_control_chars, sanitize_control_chars_wire, named_source_for_render, neutralize_source_for_render, SanitizedReport, SanitizedNode, MAX_AUX_DEPTH, EscapeMode, HUMAN WIRE, eprint_warning, safe_path, safe_inline, safe_file_display, escape_path_for_message, preview_text_for, print_discipline, reverify_failure_reason, precheck, RegressionGate, Verdict, splice_edit, apply_per_edit, summarize_rejections, fallback_cap_rejected, FALLBACK_MAX_EDITS, check_if_block, check_primary, check_elseifs, LintDirCtx, config_cache, dedup_contained_or_identical, EXIT 0 1 2 3, render_error_sanitized, eprint_error, display_sanitized, MdsError::display_sanitized, ESC-injection, CWE-150, CWE-117, bidi, Trojan-Source, CVE-2021-42574, U+061C, U+202E, U+FEFF, U+2028, U+2029, PF-014, PF-005, construction-time sanitization, per-field rule, Cow, #176, ADR-008, ResultSink, from_rules_checked, relative_display, write_bytes, PF-020, #309, emit-ordering, Severity FromStr, ParseSeverityError, SeveritySpellings, parse_rule_severities, deserialize_lint_rules, sanitizeControlCharsWire, assertKnownKeys, format_unknown_keys_error, read_verified_capped, resolve_path_intrinsic_source, lint_native_fs, EntryPin, VarsFile, #175, #418, #428, #414, #417, #413, cross-origin-reference, DataRequestFact, literal_origin, sends_secret."
category: domain-knowledge
directories:
  - crates/mds-core/src/lint
  - crates/mds-cli/src
  - crates/mds-wasm/src
  - crates/mds-napi/src
  - crates/mds-python/src
  - packages/mds/src
created: 2026-07-11
updated: 2026-12-12
---

# mds lint — Static Analysis Engine and Tiered --fix

## Rules

- **KB-INV-1** `literal-directive` is Tier C and has no fix: it sets neither `fix_removals` nor `fix_edits`. It is registered after `legacy-interpolation` in `ALL_RULE_NAMES` and in `run_rules`. The tier table test pins the rule count (`registry_and_tier_table_are_bidirectionally_consistent`). Details: Rule Semantics.
- **KB-INV-2** The JSON lint output carries no source excerpt: a diagnostic holds the rule, severity, `message`, `help`, `fixable`, a byte `span` (offset and length) and `fix_edits`. A consumer reads the flagged text by slicing the source with the span. Details: Canonical JSON Wire Format.
- **KB-AP-1** Do not scan real directives, comments, or interpolation bodies for `literal-directive`. Scan only the applicable literal text and fence content. Details: Rule Semantics.
- **KB-INV-3** `cross-origin-reference` is Tier C with no fix. Its facts take the origin from `data::step::literal_origin` and the secret-header fact from `RequestTemplate::sends_secret`, the same functions the strict origin check of a step compile calls. Do not add a second origin parser or header test to lint. Details: Rule Semantics.
- **KB-AP-2** Do not expect `cross-origin-reference` to see `@extends` base entries: it reads only the module's own `data:` entries and frontmatter keys. It reports a reference to a base entry as "a runtime value", also when `--set` gives the name. Details: Gotchas.
- **KB-INV-4** Withhold all edits from a finding if one touches a comment or the source cannot be checked. Recheck ordered comment bytes before each candidate reaches reverify. Details: The `--fix` Pipeline.

## Overview

`mds lint` is a phase-3.5 static analysis pass: it runs AFTER `mds check` (resolve+validate) confirms the template compiles, then applies the rules of `rules::ALL_RULE_NAMES` (the tier table test pins the count) over the raw AST, the token stream and the frontmatter facts. The engine lives entirely in `crates/mds-core/src/lint/` and is exposed unchanged via all five surfaces: CLI, WASM, napi, Python, and the `packages/mds` universal wrapper.

The feature has two key design invariants that touch every layer: (1) `LintResult::to_canonical_json()` is the ONE serializer for all surfaces — byte-parity across surfaces is enforced by goldens; (2) `tier.rs` is the single source of truth for which rules are auto-fixable — both `diagnostic.rs` and `fix.rs` import from it to break what would otherwise be a circular dependency.

Fix edits take two forms: **line-removal** (`fix_removals: Option<Vec<FixLineSpan>>`) for rules that delete whole lines (e.g. `duplicate-import`), and **in-place replacement** (`fix_edits: Option<Vec<TextEdit>>`) for rules that need to replace text without changing line structure (e.g. `legacy-interpolation` rewrites `{x}` → `{{x}}`). Both paths converge in `diag_to_edits` and produce `ByteEdit`s, which `apply_plan_unchecked` (the batch) and `apply_per_edit` (the per-edit fallback) apply right-to-left through one shared `splice_edit` (`replace_range`; an out-of-bounds edit is skipped in a RELEASE build but PANICS in a debug build — corrected 24f0d28, see Gotchas).

## Business Context

Issue #61 closes the v0.4.0 gate. Users are prompt-library authors (dead `@define` functions accumulate silently), CI gatekeepers (PR template already mandates "no new linter warnings"), and future LSP integrations (stable JSON schema). `mds check` answers "will it compile?"; `mds lint` answers "should it compile this way?".

## Core Business Rules

### Rule Catalog

The rules of `rules::ALL_RULE_NAMES` (alphabetical; `registry_and_tier_table_are_bidirectionally_consistent` in `tier.rs` pins the count) use three severities: Error, Warn, and Info, which is default-off. Defaults are built-in and overridable per-rule in `mds.json`.

| Rule | Default Severity | Fix Tier | Notes |
|------|-----------------|----------|-------|
| `duplicate-import` | Error | A | Lexical path normalization via `normalize_import_path` (interior segment-collapse) |
| `duplicate-export` | Error | A | Spans from D2 `offset` on `ExportDirective` variants |
| `unreachable-branch` | Error | A | Literal↔literal Eq/NotEq + duplicate structural @elseif only; variable compares never flagged |
| `empty-block` | Warn | A | Empty OR whitespace-only-Text bodies; NEVER @block (intentional placeholder); fires on @if/@elseif/@else/@for/@define/@message |
| `legacy-interpolation` | Warn | A | TOKEN-based (Token::Text + @message directives, structurally skips fences); detects old `{x}` single-brace syntax + `\{`/`\}` remnants + `@message {expr}:`; `${...}` skipped; fix via `fix_edits` (atomic TextEdit replacement, not FixLineSpan) |
| `literal-directive` | Warn | C | TOKEN-based, registered after `legacy-interpolation`; report-only (no `fix_removals`, no `fix_edits`); flags conditional and comment look-alikes that stay literal (see Rule Semantics) |
| `unused-import` | Warn | B | Merge imports always "used"; selective flagged per-name; re-export (Named/ReExport) exempts; `fix_removals: None` (report-only in practice) |
| `unused-function` | Warn | B | Only fires when `has_explicit_exports`; self-recursion treated as used; `fix_removals = Some([whole-@define block])` |
| `unused-variable` | Warn | C | Frontmatter keys with no body reference; Tier C = report-only |
| `redundant-else` | Warn | C | @else body structurally identical to @if then-body via structural_eq |
| `shadow-variable` | Info | C | Default OFF — must be enabled in mds.json; never affects exit code |
| `insecure-data-origin` | Warn | C | A URL data entry requests an `http://` URL (`DataRequestFact.plain_http`); also in partials and `@extends` templates |
| `literal-credential-header` | Warn | C | A URL data entry sets a credential-named header to literal text; the message names the entry and header, never the value |
| `cross-origin-reference` | Warn | C | A URL data entry with a secret header or an effect method uses a URL entry of another literal origin or a runtime value (see Rule Semantics) |

### The Tier Model

Tier classification is the central safety contract for `--fix`. `tier.rs` is a dedicated leaf module that both `fix.rs` and `diagnostic.rs` import — it was extracted to break a potential circular dependency. It also hosts the `first_occurrence` helper (shared by `duplicate_import.rs` and `duplicate_export.rs`) as it is the one lint leaf module with no rule-specific imports.

- **Tier A**: Auto-fixable via `fix_removals` (line-removal) or `fix_edits` (text-replacement) + gated by the reverify pipeline. Currently: duplicate-import, duplicate-export, unreachable-branch, empty-block, legacy-interpolation.
- **Tier B**: Fixable only when the file is "structural-standalone" (no `@import` or `@extends`). Currently: `unused-function` (has `fix_removals = Some([whole-@define block])`, applied when standalone); `unused-import` has `fix_removals: None` — partial-name removal from an import list is structurally ambiguous and unsafe, so the rule is Tier B but never emits an edit (report-only in practice). A file that triggers `unused-import` is, by definition, not structural-standalone.
- **Tier C**: Never fixed — report-only. Currently: literal-directive, unused-variable, redundant-else, shadow-variable, insecure-data-origin, literal-credential-header, cross-origin-reference. `rule_tier` has no Tier C arm: these rules fall to the `_` arm. The `EXPECTED` table of the tier table test names each rule with its tier, and the tier tables in the module docs of `tier.rs` and `fix.rs` restate it, so a new rule changes all three and the test's three length pins (`EXPECTED`, `ALL_RULE_NAMES`, `KNOWN_LINT_RULES`).

**Terminology (spec §7.5)**:
- **Structural-standalone**: a file with no `@import`, `@extends`, or use as a partial target. Gates Tier B `--fix`.
- **Compile-clean**: a file that compiles without any runtime `--vars`. Gates the output-equality reverify for Tier B fixes: removing an unused import or function must produce byte-identical compiled output.

```rust
// tier.rs — the single source of truth. DO NOT re-inline this table in fix.rs or diagnostic.rs.
pub fn rule_tier(rule: &str) -> FixTier {
    match rule {
        "duplicate-import" | "duplicate-export" | "unreachable-branch"
        | "empty-block" | "legacy-interpolation" => FixTier::A,
        "unused-import" | "unused-function" => FixTier::B,
        _ => FixTier::C, // the report-only rules and unknown names
    }
}

// is_output_neutral: true for all rules EXCEPT legacy-interpolation.
// All Tier A/B rules are output-neutral (fix preserves compiled output) except
// legacy-interpolation, which migrates {x} (plain text) to {{x}} (interpolation),
// intentionally changing the compiled output. The CLI uses this to skip the
// output byte-equality reverify sub-check when the plan contains that rule.
pub fn is_output_neutral(rule: &str) -> bool {
    rule != "legacy-interpolation"
}
```

The `fixable` flag in the canonical JSON output is computed as `(fix_removals.is_some() || fix_edits.is_some()) && tier::is_fixable(rule, is_standalone)` inside `to_canonical_json()` — it is NOT stored on `LintDiagnostic` directly.

### Rule Semantics — Key Edge Cases

**legacy-interpolation**: Token-based scan over `Token::Text` (skips fences/frontmatter/directives automatically) and `Token::Directive` (for `@message {expr}:` patterns). Detects: `\{`/`\}` remnants (fix = delete backslash), `${...}` (skip, never flagged), `{expr}` (fix = atomic TextEdit replacing entire `{expr}` with `{{expr}}`), `@message {expr}:` dynamic role (same fix). Edits are always single atomic TextEdits — never split open/close. Suppressible via `mds.json`.

**literal-directive** (`rules/literal_directive.rs`): a token rule with default severity Warn. It returns at once when the severity is `off`. For conditionals, it checks the line shape, not the expression: after it trims leading space/tab and trailing space/tab/CR, the line is `@else:`, `@end`, `@if <non-empty>:` or `@elseif <non-empty>:`. Two sources:
- `Token::Text`: only whole source lines (`complete_lines` drops a token's partial first or last line), and only a line that starts with a space or tab. An unindented line is a real directive and never reaches the rule. `Token::Directive` is never inspected.
- Unmarked fences: a `CodeFence` token followed by exactly one `CodeContent` and the closing `CodeFence` (a fence with content). The opener must end at a CR or LF in the source (a `+mds` opener is cut before its marker, so it is excluded), and its first info word must not be `mds` (exact, lowercase). `check_fence` reports every conditional-shaped line of the fence, but only if the fence has an `@if` line and a later `@end` line; otherwise it reports none.
- Each finding has a fixed message and fixed help text (the help names the `indented-directives: true` key, the `+mds` marker and the `mds` label) and a `span` of the line without its CR/LF, with `line` and `column` as `None`. The rule stops when the diagnostic cap refuses a push (`findings_stop_at_the_diagnostic_cap`). The file key does not silence warnings in unmarked fences; it only removes the indented-text warnings by making those lines directives. Pinned by tests in `literal_directive.rs` (`message_and_help_do_not_use_source_text`, `off_suppresses_the_rule_and_findings_have_no_fix`).

**Comment look-alikes** use a separate `CommentCursor`. It scans `Token::Text` and fence `Token::CodeContent` unless the fence has the `mds` label. It also scans literal content in `+mds` fences and does not require a conditional pair. It skips real comments, directives, and interpolation contents. One cursor moves forward through the literal ranges. It finds physical line bounds only for new reports and remembers the last line end to avoid duplicate reports. This keeps the scan linear. See `visits_each_character_once_in_a_long_comment_prefix` in `literal_directive.rs`.

**cross-origin-reference** (`rules/cross_origin_reference.rs`, KB-INV-3): a semantic rule, default Warn, registered last of the semantic rules in `run_rules` (after `literal-credential-header`, `lint/mod.rs:135`). It reads only `ctx.data_requests`, one `DataRequestFact` for each URL data entry (`facts.rs:115`). `collect_data_entries` (`facts.rs:376`) fills four fields for it:
- `origin`: the text (`Origin` `Display`) of `data::step::literal_origin(&template.url, &mut mem)` (`facts.rs:410`, `data/step.rs:1176`), or `None` when it fails. The facts use their own `MemBudget`. Because the text comes from `Display`, a default port and no port give the same text.
- `sends_secret`: `RequestTemplate::sends_secret()` (`data/decl.rs:64`), true when a header has the `{secret: …}` form.
- `effect_method`: `Method::is_effect()` (`data/request.rs:110`), true for every method but GET and HEAD, OPTIONS included.
- `ref_roots`: the root name of each `{{…}}` reference (the text before the first `.`), each once, in first-use order.

Only a request with `sends_secret` or `effect_method` is checked. For each root, `foreign_source` (`cross_origin_reference.rs:77`) gives the finding. When the root names a URL entry of the module, the rule reports "a value from another origin" unless both origins are `Some` and equal, so an origin that does not parse is always reported. When the root is a frontmatter key or a data entry of another kind (a local file), it gives no finding. When the root is any other name, it reports "a runtime value". One diagnostic per root, with fixed help text and a span on the entry name (`approx_offset`, `length` = name length). The message names the entry and the root, never a value or a URL (`each_cross_origin_edge_warns` checks first that a planted value is absent). No fix. The rule stops when the diagnostic cap refuses a push. It reads direct references only: a value that goes through a same-origin entry is not followed. A step compile with the strict origin option refuses the same references (layer `reference-origin`, `data/step.rs:627` `check_reference_origins`); lint only warns. Pinned by the three unit tests in the rule file and `the_cross_origin_reference_rule_names_no_value_in_the_json_output` in `crates/mds-cli/tests/cli_lint.rs`.

**Suppression configs**: `examples/edge-cases/mds.json`, `examples/stress-test/edge/mds.json`, and `crates/mds-cli/tests/fixtures/mds.json` all set `"legacy-interpolation": "off"` — these directories intentionally contain literal-brace teaching content.

**unreachable-branch**: The rule only fires on literal↔literal comparisons (`@if "x" == "x":`). Always-true conditions only flag IF there are LATER branches to be unreachable. Each duplicate `@elseif` gets at most one finding — "duplicate" OR "always-true/false", never both. Diagnostic spans use `branch.offset`. All messages end with trailing periods. Per-case `fix_removals`: A/B/C/E/G have `Some(spans)`, D/F have `None` (when @elseif branches make safe removal ambiguous). Structure (#235): `check_if_block` is `check_primary` (Pattern 1, the `@if` condition; cases A in `primary_true_fix`, B–D in `primary_false_fix`) then `check_elseifs` (Pattern 2; G in `elseif_diag`, E/F in `constant_elseif_finding`, boundaries from `next_boundary`, E/G spans from `exclusive_removal` — a struct literal, because `FixLineSpan::range_exclusive` asserts `from <= to` in every profile). Every branch condition joins `seen_conditions` after it is checked, duplicates included, so three identical conditions give two duplicate findings. Every push goes through `push_or_break`: a finding the diagnostic cap refuses stops the block, and a refused primary finding skips Pattern 2. Pinned by `ub_golden_exact_fields` (every message/help/offset/length/fix span for A–G), `ub_seen_conditions_*`, `ub_triple_identical_yields_two_duplicates` and `ub_respects_diagnostic_cap`; every function in the file is ≤40 lines.

**empty-block**: "Empty" = `body.is_empty()` OR all nodes are whitespace-only `Text`. The `@block` directive is deliberately excluded (intentional "inherit parent default" pattern). All messages end with trailing periods. Per-case `fix_removals`: whole-block removal (`to_inclusive=true`) for ①@for ②@define ③bare-@if; `None` for ④@if-with-branches (unsafe partial removal); exclusive removal (`to_inclusive=false`) for ⑤@else ⑥terminal-@elseif; `None` for ⑦/⑧ non-terminal-@elseif or @else-follows; `@message` always `None`.

**unused-import (merge)**: Merge imports (`@import "path"`) are always treated as used — they inject all exports plus `prompt` into scope. Conservative; false negatives are acceptable here.

**unused-variable**: Uses are tracked across all recursive bodies: `Expr::Var`, `Arg::Var`, `Arg::MemberAccess`, condition operands, `@for` iterables, call arguments. Code-fence content is `Text` (interpolation suppressed) — correct by construction. Reserved skip-set (`RESERVED` in `lint/facts.rs`): `{imports, type, extends, prompt, data, indented-directives}`. The entries of a `data:` mapping are facts of their own (`FmVarKind::DataEntry`), reported with "data entry" text, and a `{{…}}` reference in a data declaration counts as a use.

**unused-* suppression**: When `ctx.is_partial_or_extends == true` (file starts with `_` OR has `@extends`), the unused-variable, unused-import, and unused-function rules are entirely suppressed. shadow-variable is NOT suppressed — it is already default-off.

**wildcard re-export exemption**: The `@export * from "path"` directive does NOT exempt an `@import` from being flagged as unused. Only `Named`/`ReExport` exports suppress their corresponding import.

### Configuration

`mds.json` `lint.rules` section:
```json
{ "lint": { "rules": { "unused-variable": "off", "shadow-variable": "warn" } } }
```

**Unknown rule NAMEs** → warned about on every surface, then ignored; the config still
loads and lint continues, and the exit code does not move (forward compat: a config naming
a rule from a newer release must not break an older binary). The CLI writes the warning to
stderr (suppressed by `--quiet`); napi/WASM/Python return it in `lint_warnings`.
The registry is `mds::KNOWN_LINT_RULES`, derived from each rule module's own `RULE` const;
detection is `mds::find_unknown_rule_names`. (#224)  
**Unknown severity VALUES** → refused by the one severity parser, `Severity`'s `FromStr` (see below); the config load fails loudly (closed enum, no sensible fallback).

`LintConfig` lives in `mds-core` (not mds-cli). The CLI `LintCliConfig` from `build/config.rs` converts to it via `into_core_config()`.

`LintConfig::from_rules` was **deleted** in PR #308 — it shipped deprecated-since-birth and was never published. All callers use `from_rules_checked`. This also removed the `#[expect(deprecated)]` scaffolding from `crates/mds-core/tests/api_surface.rs`.

### Severity Parsing — One Parser for Every Surface (#175, #418, Wave 1.5)

Before this wave, napi and WASM validated a `rules` severity by wrapping the caller's
value in quotes and running it through `serde_json::from_str::<Severity>()`, which
decodes JSON escape sequences first — so a value spelled with an escape (e.g. one
letter written as backslash-u-0077) configured the rule as though it were the plain
spelling. Python already rejected it. There is now exactly one parser, used
everywhere:

```rust
// lint/diagnostic.rs — the one severity parser. No case folding, no trimming, no
// escape decoding: match the string as given against the four spellings, or fail.
impl std::str::FromStr for Severity {
    type Err = ParseSeverityError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Severity::ALL
            .into_iter()
            .find(|severity| severity.as_str() == s)
            .ok_or(ParseSeverityError)
    }
}
```

- `Severity::ALL` (`pub(crate)`, the four variants in message order) and
  `SeveritySpellings` (a zero-sized `Display` helper, `pub(crate)`) are the one place
  that spells the list `"off", "info", "warn", or "error"` — both `ParseSeverityError`
  and `parse_rule_severities` (below) build their message from `SeveritySpellings`.
- `Severity`'s `serde::Deserialize` is now hand-written — deserialize a JSON string,
  then `.parse()` — instead of derived. This closes a serde quirk: a fieldless enum's
  default externally-tagged derive ALSO accepts the variant-as-key map form
  (`{"warn": null}`), which `mds.json` used to read as `warn` silently. That form is
  now refused (`invalid type: map, expected a string`) — **BREAKING** for `mds.json`.
- `mds::parse_rule_severities(rules: serde_json::Map<String, Value>, field: &str) ->
  Result<HashMap<String, Severity>, String>` (in `options.rs`; `#[inline]` so each
  binding compiles it at its own optimization level — inlined into mds-wasm's size-
  optimized build, it measured ~3.2 KB smaller there than a non-inlined call into
  mds-core built at opt-level 3) is the ONE reader for a whole `rules` map. napi's
  `extract_rules_direct`, WASM's `extract_rules` and Python's `extract_rules` all call
  it, and so does the CLI's `deserialize_lint_rules` for `mds.json`'s `lint.rules`
  (`crates/mds-cli/src/build/config.rs`) — a `rules` value is read, and its error worded,
  exactly once, not four times. `field` is the caller's own label, shown as given:
  `"options.rules"` (napi, WASM), `"rules"` (Python's keyword argument), `"lint.rules"`
  (CLI). Both its error messages WIRE-escape the rule name AND the value as the
  message is built (`sanitize_control_chars_wire`, TAB left raw):
  - `<field>["<name>"] must be a severity string, got <type>`
  - `<field>["<name>"]: unknown severity "<value>"; expected "off", "info", "warn", or "error"`
- **USER DECISION (2026-09-28): this wording is now IDENTICAL on napi, WASM and
  Python**, superseding an earlier plan to keep each binding's own pre-existing
  wording (napi/WASM used to end with `valid values are "off", "info", "warn",
  "error"`; Python used to say `must be a string`). Only `<field>` still differs per
  binding — each binding's own name for the option.
- `mds.json`'s `lint.rules` reads through `deserialize_lint_rules`, which builds a
  `serde_json::Map` and calls `parse_rule_severities(rules, "lint.rules")`, wrapped by
  serde: `invalid mds.json at <path>: lint.rules["<name>"]: unknown severity "<value>";
  expected "off", "info", "warn", or "error" at line <l> column <c>` — naming BOTH the
  rule and the value, where serde's old `unknown variant` message named only the
  value — or `lint.rules["<name>"] must be a severity string, got <type>`.
- `ParseSeverityError` itself (what a bare `"x".parse::<Severity>()` returns, not what
  `parse_rule_severities` returns) carries no copy of the rejected input: its message
  is always `unknown severity; expected "off", "info", "warn", or "error"`, no value
  shown. Only `parse_rule_severities`'s message names the value — it builds its own
  string rather than delegating to `ParseSeverityError`'s `Display`.

## Technical Implementation Patterns

### Engine Pipeline (per-file)

```rust
// lint_source() in crates/mds-core/src/lint/mod.rs — the engine entry point.
// Called by the public mds::lint(), mds::lint_str_with(), mds::lint_virtual() API.
pub(crate) fn lint_source(source, filename, config) -> Result<LintResult, MdsError> {
    // Step 1: re-parse entry independently (mirrors scan_imports pattern)
    let tokens = lexer::tokenize(source, filename)?;
    let module = parser::parse_with_ctx(&tokens, filename, source)?;

    // Step 2: facts walk — one traversal building AnalysisContext.
    let ctx = collect_facts(&module, is_partial || is_extends, source)?;

    // Step 3: standalone detection for Tier B eligibility
    let is_standalone = !ctx.is_partial_or_extends && ctx.imports.is_empty();

    // Step 4: non-generic rule dispatch (11 plain fn calls).
    // Token-based rules (Step 6) receive &tokens + source; AST rules receive &module + &ctx.
    run_rules(&module, &ctx, &tokens, source, filename, config, &mut builder);

    Ok(builder.build(is_standalone))
}
```

Key invariants:
- The check gate (resolve+validate) runs ONCE in the public `mds::lint()` wrapper before calling `lint_source`. The engine never calls the resolver again.
- Per-file fresh resolve is intentional (v1). There is NO cross-file `ModuleCache` — it would be unsafe under per-file runtime vars.
- `run_rules` threads both `&[Token]` (the raw token stream) and `source: &str` through so token-based rules (`legacy-interpolation`, `literal-directive`) can operate without re-tokenizing.

### AST: ElseifBranch, IfBlock, ForBlock, DefineBlock

`ElseifBranch` carries a per-branch offset. `IfBlock`, `ForBlock`, and `DefineBlock` carry `end_offset` for fix span computation:

```rust
pub struct ElseifBranch {
    pub condition: Condition,
    pub body: Vec<Node>,
    pub offset: usize,  // byte offset of @elseif token — used for diagnostic spans
}

pub struct IfBlock {
    pub condition: Condition,
    pub then_body: Vec<Node>,
    pub elseif_branches: Vec<ElseifBranch>,
    pub else_body: Option<Vec<Node>>,
    pub offset: usize,
    pub else_offset: Option<usize>,  // byte offset of @else token, when present
    pub end_offset: usize,           // byte offset of @end token (for fix span computation)
}
```

`structural_eq.rs` compares `ElseifBranch` by `condition` and `body` only — `offset` is excluded. `end_offset` on all block types is excluded from structural equality. `DefineFact` in `facts.rs` mirrors this: `DefineFact { name, offset, end_offset }` — the facts walker copies `b.end_offset` from the AST so fix rules have it without re-walking.

### The `--fix` Pipeline

The fix pipeline is split into a pure core (`fix.rs`) and an I/O layer (`lint.rs`).

**fix.rs** (pure, no I/O):

Fix edits are driven by two complementary fields on `LintDiagnostic`:
- `fix_removals: Option<Vec<FixLineSpan>>` — line-range removals. `FixLineSpan` encodes `from`/`to`/`to_inclusive`. Used by all Tier A/B rules except `legacy-interpolation`.
- `fix_edits: Option<Vec<TextEdit>>` — in-place replacements. `TextEdit { start: usize, end: usize, new_text: String }` where `start` is inclusive, `end` is exclusive, and empty `new_text` is a pure deletion. Used by `legacy-interpolation`.

Both paths go through `diag_to_edits(diag, source) -> Vec<ByteEdit>`. The `fix_removals` path produces `ByteEdit { replacement: String::new() }` (pure deletion); the `fix_edits` path produces `ByteEdit { replacement: edit.new_text.clone() }` with a char-boundary guard (fail-closed, ADR-001). `apply_plan_unchecked` applies edits right-to-left through `splice_edit` (`replace_range`), handling both deletions and replacements uniformly; the per-edit fallback uses the same `splice_edit`, so both treat an out-of-bounds edit IDENTICALLY — but not, as an earlier doc claimed, uniformly "skipped": `splice_edit` calls `debug_assert!(false, …)` before returning, so a debug build PANICS (naming the offsets) rather than skipping, and only a release build (where `debug_assert!` compiles out) actually skips the edit and leaves the source unchanged there (24f0d28). A non-char-boundary `start`/`end` WITHIN bounds panics in every build regardless — `debug_assert!` catches it first in debug (naming the offset), but `String::replace_range` itself panics in release too.

Planning steps in `plan_fixes_with_options`:
1. Collect `ByteEdit`s from each eligible diagnostic via `diag_to_edits`. Keep its edits together until the comment check passes.
2. Scan the source once on the first eligible group. A range overlap includes the comment's line ending. An insertion at the start, inside the comment, or at its EOF without LF also counts. Withhold the group if any edit touches a comment, the source is too large, or it does not tokenize. `FixPlan::withheld` counts findings, not edits. It does not change the diagnostic's JSON `fixable` flag.
3. Sort edits by `(start ASC, end DESC)` — widest edit first among same-start edits.
4. **Containment coalescing** (`dedup_contained_or_identical`): drop any edit whose byte range is fully contained within (or identical to) an earlier retained edit.
5. **Overlap detection**: after containment deduplication, any remaining partial overlap causes the whole batch to be cleared (`overlap_rejected = true`). Fail-closed.

`FixOutcome` (returned by `apply_fixes_incremental`, the only fix-application entry point since `apply_fixes` was removed in v0.5.0, #304) has four variants: `Fixed { source, residual }`, `PartiallyFixed { source, residual, rejected }`, `Rejected { source, reason }`, `NothingToFix`.

**Comment gate:** `RegressionGate` compares ordered comment slices against the original source before it calls reverify. Both the batch and each fallback candidate must tokenize within the source size limit. Their comment bytes must match, with line endings intact. This catches new comments or changes in token class that a byte-range overlap check can miss.

**Reverify gate (AC-F-20, corrected a64dba0)**: After the comment check, two independent checks can refuse a candidate. (1) The CLI-supplied reverify CALLBACK returns `Err` — it does so when the candidate no longer compiles, and, when every edit in the plan is output-neutral (`is_output_neutral` — every fixable rule except `legacy-interpolation`) AND the original compiled, on any compiled-output delta too; a reverify `Err` becomes `Verdict::Reverify(err)`. (2) `RegressionGate::verify`, when the callback instead returns `Ok(residual)`, compares the residual `LintResult`'s untargeted findings against the pre-fix baseline it built in `RegressionGate::new` (per-rule counts of findings NOT targeted by any edit in the plan) and refuses — `Verdict::Regressed(rules)` — when a rule the plan does not target now has MORE findings than it did before any edit was applied. The baseline is symmetric with the retry loop on purpose: while one edit of a multi-rule plan is retried, the OTHER targeted rules' still-unfixed diagnostics must not themselves look like new findings (see `RegressionGate`'s own rustdoc for the worked example).

The output-equality sub-check (part of path (1) above, inside the reverify callback) is **skipped** when the plan contains any edit from `legacy-interpolation` (the only non-output-neutral rule). `ReverifyGate::new` in `lint.rs` computes `all_output_neutral` from the plan's edits for write and preview. This bypass applies to the whole batch — a mixed plan containing `legacy-interpolation` alongside output-neutral rules skips the equality check for co-batched neutral edits too (assessed P2 risk).

**`reverify_failure_reason(err)` in `fix.rs`** — the only place a rejection reason embeds an `MdsError`, and its only call site is `Verdict::into_edit_result`. It WIRE-escapes `err.to_string()` via `sanitize_control_chars_wire` so the CLI can print `fix rejected: {reason}` as a bare status line without further escaping. Construction-time sanitization, not print-time. The other reasons carry no untrusted text: the fixed overlap and sortedness messages (`precheck`), the fallback-cap message with its edit count (`fallback_cap_rejected`), the regressed rule names (`Verdict::into_edit_result`), and `summarize_rejections`' `All {n} fix edits rejected: …` join of already-built per-edit reasons.

**Withheld-only plans:** the shared `precheck` in `fix.rs` owns this rule. With no remaining edits and no overlap rejection, a nonzero `FixPlan::withheld` gives `FixOutcome::Rejected` with the unchanged source and the fixed reason `No eligible fix can be verified to preserve comments.`, not `NothingToFix`. No `reverify` call runs. Every caller of `apply_fixes_incremental` gets the same outcome.

**CLI's `run_fix_pipeline`** in `lint.rs` serves both write and preview. It reports the core outcome and reason for a withheld-only plan and does not compile or reverify the empty plan. The CLI reports the original findings and does not mark the plan as pending. `--quiet` hides the reason. If some edits remain, the CLI tries them without a separate withheld notice. Findings for withheld edits can remain in the residual report. Overlap rejection still goes through `apply_fixes_incremental`.

**Emit-before-exit ordering rule** (`lint.rs` output-contract, PF-004 recurring defect class — 7 realized defects across ~33 emitter sites): The invariant is **emit the envelope before any early exit; write first, then print/accumulate**. Two defects fixed in PR #308: (1) `lint <file> --fix --check --format json` called `process::exit(1)` before `emit_result`, emitting zero stdout bytes (AC-F-14 held for `<dir>` but not `<file>`); (2) JSON write-failure arms pushed the post-fix result before the write, so a failed write emitted `{"files":[],…}` (reads as a clean tree) with exit 2. The `Fixed:` arms were already correct; `PartiallyFixed` arms were not. The `ResultSink` redesign that makes `--quiet` structurally unbypassable is deferred to issue **#309**.

**Atomic write** (`atomic_write_file` in `output.rs`, imported by both `lint.rs` and `fmt.rs`): TOCTOU guard + permissions restore + `sync_all()` + `persist()` (intra-filesystem rename). Temp prefix `.mds-tmp-`. `Fixed:` is printed only AFTER a successful write. Shared with `build`/`watch` since #227; third parameter `Durability` (`Fsync` for lint/fmt, `RenameOnly` for build/watch).

### CLI Preview Pipeline (`preview_fixes`)

`preview_fixes` in lint.rs routes through the same gated pipeline as the write path — it calls `apply_fixes_incremental` with the full reverify closure and does NOT write to disk.

`PreviewOutcome` has three variants:
- `WouldFix { fixed: String, residual: mds::LintResult }` — at least one edit would apply; `fixed` is the would-be source text (used for `--diff` rendering); `residual` is the post-fix lint result (used for the R1 preview exit code)
- `Rejected(String)` — every edit refused by the reverify gate
- `NothingToFix` — no edits to apply

The `WouldFix` variant carries a named `residual` because the preview exit code is derived from it, not from a simple "any file would change" boolean:

```
preview_exit_code(residual) = result_exit_code(residual).max(1)
```

The `.max(1)` floors the exit at 1 (signaling "fixes are pending" for the `--fix --check` CI contract). Residual Error-severity findings push the exit above 1: a tree where `--fix` would leave Error findings behind exits 2 even though every file "would fix". This formula governs both `--fix --check` and `--fix --diff`.

`display_label` (the caller-supplied relative, forward-slash-normalised path) is passed to both `plan_and_apply_fixes` and `preview_fixes` and applied to every residual diagnostic's `file` field via `set_diag_display_path`. Without it the residual would leak the basename or `STRING_SOURCE_MAP_LABEL` instead of the navigable relative path.

**Directory mode**: In the `WouldFix` arm, the per-file tally comes from the RESIDUAL (`tally_from_result(residual)`), not the pre-fix result. Summary-bucket counters (`warn_file_count`, `error_file_count`, etc.) are residual-based under preview. `any_would_fix = true` then floors the aggregate at 1 via `exit = max_tally.exit_code().max(if any_would_fix { 1 } else { 0 })`. A former early-exit `if flags.check && any_would_fix { exit(1) }` shadowed `max_tally` — residual errors would have exited 1 instead of 2. That early-exit is removed.

The three-way gate in both single-file and directory modes: `fix && !check && !diff` → write path; `fix && (check || diff)` → preview path; report-only (no `fix`) → `mds::lint` + render.

### Directory Mode: Per-File Config Discovery

In directory mode, `mds lint` no longer loads a single root `mds.json` — each file independently walks up to its nearest `mds.json`. This is managed by `LintDirCtx`:

```rust
struct LintDirCtx<'a> {
    flags: LintFlags,
    runtime_vars: &'a Option<HashMap<String, mds::Value>>,
    config_cache: RefCell<HashMap<PathBuf, Rc<mds::LintConfig>>>,
}
```

A config-load failure for a nested `mds.json` is a per-file error: it emits the error and continues linting other files, but the overall exit code reflects the failure (exit 2).

### Display Path Remapping (`set_diag_display_path`)

`mds::lint(path, …)` sets each diagnostic's `file` field to the file's **basename**. In directory mode, `set_diag_display_path` replaces this with the relative path (relative to the lint root) immediately after every `mds::lint` call.

### Cross-Surface Options Validation (`packages/mds`)

`packages/mds/src/util/options.ts` exports `assertKnownKeys(options, method)`, which enforces strict unknown-option rejection at the wrapper layer before dispatching to any backend.

- Error code: `'mds::invalid_options'` (satisfies `isMdsError`).
- Message format is byte-matched to the backend's `format_unknown_keys_error`.
- `CheckOptions { vars? }` is a separate interface from `CompileOptions` (which also carries `sourceMap`, `sourcesContent`).
- `assertKnownKeys` builds its quoted key text via `sanitizeControlCharsWire` (`packages/mds/src/util/path-chars.ts`) — the TS mirror of Rust's WIRE escaper (the forbidden-path class minus TAB, since a key is not a path): `unknown option key "<key>"` / `unknown option keys: "<key>", …`.
- The two messages (`assertKnownKeys` and `mds::format_unknown_keys_error`) stay byte-identical for any key that is **valid Unicode**. The one documented exception: a lone UTF-16 surrogate. The TS side shows it as written; napi (`env.from_js_value`) receives it already replaced with U+FFFD before any Rust code runs, so the two sides diverge on that one input class (#418; confirmed by a 2,048-value differential probe over every scalar codepoint value).

### Python Surface

`crates/mds-python/src/lib.rs` exposes fully typed frozen result classes:

- `LintDiagnostic`: `#[pyclass(frozen)]` with `.rule`, `.severity`, `.message`, `.help`, `.fixable`, `.span`, `.fix_edits` attributes. Supports pickling via `__reduce__`.
- `fix_edits` is a custom `#[getter]` (not `#[pyo3(get)]`) because `Vec<serde_json::Value>` does not implement `IntoPy`. Returns `list[dict] | None`. Pickle round-trips `fix_edits` as a JSON string (`fix_edits_json: Option<String>`) via `__reduce__`/`__new__`.
- `LintDiagnostic.as_json()` inserts keys in alphabetical order explicitly (serde_json::Map with insertion order): `fix_edits`, `fixable`, `help`, `message`, `rule`, `severity`, `span` — emitting `fix_edits`, `help`, and `span` unconditionally as `null` when `None` (PF-007 parity).
- `LintFileReport`: `#[pyclass(frozen)]` per-file findings group with `.file` and `.diagnostics`.
- **`serde_json::Map` is `BTreeMap`** when `preserve_order` is not enabled (it is not enabled in this codebase). Keys serialize alphabetically by construction regardless of insertion order.
- **Parity fixtures must use `write_bytes`, not `write_text`** (PF-020): `write_text` applies newline translation on Windows, breaking byte-equality comparisons with the canonical JSON emitted by `to_canonical_json()`.
- `extract_rules` (the `rules` keyword-argument reader) calls `mds::parse_rule_severities(map, "rules")` — the same reader napi and WASM use (#418); it only wraps the resulting message via `options_error`.
- The typed `LintDiagnostic(rule, severity, …)` constructor and the `LintResult(canonical)` reconstructor do **not** validate `severity` through `Severity::from_str` — it is stored as whatever string the caller (or an unpickle) supplies, including `"off"`, which no diagnostic ever legitimately carries. Deliberate for now (Phase 4 scrutinize judgment call): `severity` here is a stored result label, not a second parser converging on one behavior, and an untrusted pickle is already code execution. #430 tracks the broader question — state validation and `sanitize_lint_value` parity — across all Python result-class constructors (`LintDiagnostic`, `LintFileReport`, `LintResult`, `CompileResult`).

### WASM Surface

`parse_check_options` in `crates/mds-wasm/src/lib.rs` uses a strict allow-list: `reject_unknown_wasm_keys(&obj, &["filename", "modules", "moduleAliases", "vars"])?;` — the `check()` export rejects any option key not in `[filename, modules, moduleAliases, vars]` (`moduleAliases` added by #414's virtual-filesystem aliasing; see `.devflow/features/source-map-security/KNOWLEDGE.md` for that feature). `extract_rules` (the `rules` option reader) calls `mds::parse_rule_severities(rules_map, "options.rules")` — the same reader napi and Python use (#418).

### Canonical JSON Wire Format

`LintResult::to_canonical_json()` is THE single serializer. All five surfaces call it:

```json
{
  "version": 1,
  "files": [
    {
      "file": "path/to/file.mds",
      "diagnostics": [
        {
          "rule": "legacy-interpolation",
          "severity": "warn",
          "message": "...",
          "help": "...",
          "fixable": true,
          "span": { "offset": 6, "length": 6 },
          "fix_edits": [{ "start": 6, "end": 12, "new_text": "{{name}}" }]
        }
      ]
    }
  ],
  "truncated": false
}
```

**No source excerpt in the JSON**: `to_canonical_json()` builds each diagnostic from `rule`, `severity`, `message`, `help`, `fixable`, `span` and `fix_edits` only. No field holds the text of the flagged source. For `literal-directive` the message and help are fixed text (`message_and_help_do_not_use_source_text`), so the line itself appears nowhere in the JSON; the span gives its offset and length. Only the human renderer (`render_diag_human`) shows a source frame.

**SPAN-1**: `span.line` and `span.column` are NOT part of the stable wire format. All 11 lint rules pass `None` for `line`/`column`.

**`fix_edits` field**: emitted unconditionally on every diagnostic — `null` when the rule uses `fix_removals` or has no fix, `[{start,end,new_text}]` when populated. Because `to_canonical_json()` builds its map via `serde_json::json!` and serde_json's `Map` defaults to `BTreeMap`, keys are sorted alphabetically: `fix_edits` appears before `fixable`. File ordering in `files` is deterministic (BTreeMap sorted by filename). `fixable` is NOT stored on the diagnostic struct.

**Error-only entries and `fix_edits[].new_text` sanitization (ADR-008 resolved — Option B)**: Analysis-failure entries (no diagnostics, only an `"error"` key) bypass `to_canonical_json` entirely; their `file` key is sanitized at the push site via `file_key = sanitize_control_chars_wire(&display_path)`. Both normal and error-only entries therefore carry identically-sanitized `file` values. **`fix_edits[].new_text` IS NOW WIRE-sanitized** in `to_canonical_json` (`sanitize_control_chars_wire(&e.new_text)`) — ADR-008 closed as Option B: sanitize the display wire, leave the functional `--fix` path raw. The stored `LintDiagnostic.fix_edits` field is NOT sanitized so the `--fix` path (`diag_to_edits` → `ByteEdit.replacement`) reads original bytes unchanged; `to_canonical_json` applies the WIRE sanitizer before building the `serde_json::json!` value, which is upstream of all four surfaces (CLI, napi, WASM, Python).

**Per-file cap**: `MAX_DIAGNOSTICS = 1000` (`crates/mds-core/src/limits.rs`). **File-less key**: `"<unknown>"`. **Analysis failure envelope** (JSON mode only): `{ "version": 1, "error": { "code": "...", "message": "...", "help": "...", "span": {...} } }`. **`--fix --format json --stdin` is a usage error** — exits 2 with a plain stderr message (AC-F-22b).

## Sanitization Discipline

This is the most important section for any agent working on security or error-output paths. Read it before touching anything in `output.rs`, `diagnostic.rs`, `error.rs`, or any file that calls `eprintln!`.

### The Governing Principle: Per-Field, Not Per-Surface

The design is **input-sanitizing, not output-sanitizing** (avoids PF-014). The single governing rule, normative in spec §7.5:

> **On the diagnostic surfaces — the `"version": 1` JSON wire, CLI status and warning lines, `[file:line:col]` frame headers — untrusted identifiers, filenames, and error causes are WIRE-escaped, human terminal output included. Prose — a diagnostic message body or help body — stays HUMAN on terminal surfaces so multi-line frames keep rendering.**

**The rule governs diagnostic output only.** Two categories are named carve-outs and are not escaped at all:

1. **The command's product** — compiled template output (`mds build -o -`, `mds lint --fix -`). Escaping it would corrupt every redirect.
2. **Functional path references** — source-map `file` / `sources` / `sourcesContent` (both the `mds build --source-map` sidecar and the `sourceMap` embedded in `CompileResult::to_canonical_json()`), and `CompileResult.dependencies`. These paths are emitted **verbatim**, control bytes and all: devtools, bundlers and IDEs resolve them against the filesystem, so an escaped path would not exist. Consumers MUST treat them as untrusted and escape them for their own destination — JSON string encoding is not escaping, since a decoded `"\n"` is a real newline again. The CLI does not depend on this: `Compiled to …` / `Source map written to …` print through `safe_path`. See spec §7.5 "Carve-out: functional path references".

A reviewer reproduced (2026-07-26) that a file named with a real `\n` and ESC yields a sidecar whose decoded `file` / `sources` carry those bytes while the CLI status line for the same run is escaped. That is the carve-out working as designed, not a gap — but the per-field sentence used to claim otherwise, which is why it is now scoped to diagnostic surfaces.

The discriminator is whether the value is ever legitimately multi-line. A filename, an `mds.json` rule name, a `--format` argument, and an `io::Error` cause are each rendered on exactly one line (a status line or a `[file:line:col]` frame header) — a raw `\n` in one forges a standalone line byte-identical to genuine output (CWE-117). A diagnostic body genuinely is multi-line, so escaping its newlines breaks the frame.

This rule supersedes the old "wire mode at exactly these four boundaries" enumeration. Enumerating boundaries went stale twice under review; the per-field rule makes each new site decidable without re-deriving the list.

### The Escape Class and the Two Modes

**The escape class** — identical for both modes: C0 (U+0000–U+001F), DEL (U+007F), C1 (U+0080–U+009F), all 12 Unicode `Bidi_Control=Yes` members (U+061C, U+200E/U+200F, U+202A–U+202E, U+2066–U+2069 — Trojan Source / CVE-2021-42574), the JS line/paragraph separators U+2028/U+2029, and U+FEFF (BOM). Each hostile character is replaced by an uppercase `\uXXXX` 6-char literal. `\t` (U+0009) is exempted from both modes. `\n` (U+000A) is IN the class — but whether it is escaped depends on mode, not on the class definition.

Two modes, one shared implementation via `sanitize_with(s, EscapeMode)`:

- **HUMAN** (`sanitize_control_chars(s)`) — preserves `\n`. For terminal/miette render output where multi-line frames must stay readable.
- **WIRE** (`sanitize_control_chars_wire(s)`) — also escapes `\n` → `
`. For JSON wire, binding error objects, status lines, any line-oriented consumer of the string value.

Both return `Cow<'_, str>`: borrowed on clean input (zero allocation), owned only when a hostile character is actually present. Both are idempotent.

**Key byte-level detail**: The fast-path scan checks for bytes `< 0x20`, `0x7F`, `0xC2` (C1 prefix), **`0xD8`** (U+061C prefix), `0xE2` (U+200E/U+202E/U+2028 etc. prefix), `0xEF` (U+FEFF prefix). The `0xD8` byte must be in the fast-path scan or U+061C short-circuits to `Cow::Borrowed` without being inspected.

### The `neutralize_source_for_render` Byte-Width Branches

Source text passed to `NamedSource` uses a different function: `neutralize_source_for_render(s)` — byte-length-preserving substitution so span offsets and caret alignment stay exact:

- **C0/DEL (1-byte)** → `?` (1 byte)
- **C1 (U+0080–U+009F) AND U+061C** (both 2-byte UTF-8) → U+00A0 NBSP (2 bytes). U+061C is in the 2-byte branch.
- **The other 14 format hazards** (U+200E/U+200F, U+2028/U+2029, U+202A–U+202E, U+2066–U+2069, U+FEFF — all 3-byte) → U+FFFD REPLACEMENT CHARACTER (3 bytes).

The split is implemented via two private predicates: `is_two_byte_format_hazard(ch)` (only U+061C) and `is_three_byte_format_hazard(ch)` (the remaining 14). An unconditional `assert_eq!` (promoted from `debug_assert_eq!`, #220) in `neutralize_source_for_render` catches byte-length violations immediately, in release builds too.

### `named_source_for_render` — The Single NamedSource Builder

`named_source_for_render(file: &str, source: &str) -> miette::NamedSource<String>` is now the ONLY `NamedSource` builder in the codebase. Three callers: `MdsError::at()` (error.rs), `check_equivalence` (formatter.rs), `render_diag_human` (mds-cli/src/lint.rs). Contract:

- **filename** → `sanitize_control_chars_wire` (WIRE — a filename is never legitimately multi-line).
- **source** → `neutralize_source_for_render` (byte-length-preserving — keeps every span offset and caret column exact).

### `SanitizedReport` — The CLI stderr Choke-Point

`eprint_error` wraps every `miette::Report` in a `SanitizedReport` before miette renders it. This covers **both** CLI error families: `MdsError` (compiler diagnostics) and CLI-authored `miette::miette!()` reports — wrapping at the `Report` level means any error type added later inherits the guarantee without touching a downcast ladder (avoids PF-004).

`SanitizedReport` overrides every prose surface — the `Display` message, the `help` text, each `LabeledSpan`'s label text — with HUMAN-mode sanitized copies, while delegating `code`, `severity`, `url`, `source_code`, and each label's **byte span** to the inner report untouched (so `named_source_for_render`'s byte-length neutralization keeps every span exact).

The auxiliary diagnostic graph (`source` cause chain, `related`, `diagnostic_source`) cannot be forwarded by reference; the wrapper materialises the whole graph into owned `SanitizedNode`s at construction, bounded by `MAX_AUX_DEPTH = 16` to prevent infinite loops from a cyclic `source()` (avoids PF-005). An earlier revision returned `None` for `source()`/`related()` behind a `debug_assert!` — the guarantee was real in tests and absent in the shipped binary. Now enforced by data transformation.

### The Complete Boundary Table

| Boundary | Mode | Fields |
|----------|------|--------|
| `eprint_error` (output.rs) via `SanitizedReport` | HUMAN for prose | message, help, label text, entire auxiliary graph — every report rendered to CLI stderr |
| `eprint_warning` (output.rs) | prose HUMAN; interpolated identifiers/paths WIRE | HUMAN for the warning body prose; `safe_path` / `safe_inline` for any untrusted value the caller interpolates into it |
| `emit_duplicate_vars_file_warnings` (`build/vars.rs`) | prose HUMAN via `eprint_warning`; interpolated key/path/count WIRE | warns on `--vars`-file duplicate keys (#326) and on the count omitted past `mds::VarsLoad`'s cap; per AD-224-3 every interpolated value is wrapped in `safe_inline`/`safe_path` at the interpolation site, never hoisted into a `let` first; no-op when `quiet` (AD-224-5) |
| `safe_inline(value)` (output.rs) | WIRE | any single-line untrusted value interpolated into a status, warning, or error line: rule names, config paths, `--format` args, `io::Error` causes |
| `safe_path(p)` / `safe_file_display(name)` (output.rs) | WIRE + `\t` (`escape_path_for_message`) | CLI status-line path display (`Clean:`, `Fixed:`, `Would fix:`, `Compiled to`, …) — every forbidden path character escaped, since a path may carry none (#265) |
| `named_source_for_render(file, source)` (diagnostic.rs) | WIRE for filename; neutralize for source | the single `NamedSource` builder used by `MdsError::at()`, `check_equivalence`, `render_diag_human` |
| `render_diag_human` (lint.rs) | HUMAN | message/help (filename and source go through `named_source_for_render`) |
| `fix::FixOutcome::Rejected.reason` (fix.rs) | WIRE | construction-time: an embedded `MdsError` goes through `reverify_failure_reason(err)` (called only from `Verdict::into_edit_result`); every other reason is fixed text, a count or rule names — the CLI prints `fix rejected: {reason}` as a bare status line |
| `MdsError::serialize()` (error.rs) | WIRE | message, help — covers all three bindings' error path |
| `LintResult::to_canonical_json()` (diagnostic.rs) | WIRE | message, help, `files[].file` key; error-only entries bypass this — their `file` key is sanitized at the push site via `sanitize_control_chars_wire` |
| `CompileResult::to_canonical_json()` (lib.rs) | WIRE | warning strings (distinct method, not a duplicate) |
| `emit_warnings()` (lib.rs) | HUMAN for prose; WIRE at construction for identifiers interpolated in `resolver/context.rs` and `evaluator.rs` | warnings printed to stderr |
| Python `LintResult::new()` via `sanitize_lint_value()` | WIRE | message, help, file — construction-time, so typed getters read pre-sanitized data (closes PF-004 parallel-path) |
| `--diff` preview output (output.rs) | neutralized on TTY, byte-faithful when piped | `preview_text_for(writer_is_tty, text)` — redirected diffs stay `patch`-applicable |

**`--check` is NOT TTY-gated** — it emits only status lines, which are unconditionally sanitized via `safe_path`. Only `--diff` calls `preview_text_for`. This distinction matters.

**Deliberate residual (not closed):** `MdsError` message bodies and CLI `miette!()` message construction interpolate untrusted text as prose (paths, `io::Error` causes, identifiers). `eprint_error` applies HUMAN mode before miette renders them, so no raw control byte reaches stderr — but a `\n` in an interpolated path or identifier survives *inside the rendered frame*. Frame content is `│`-prefixed and indented, so it cannot masquerade as a bare status line. Not closed because there are 110+ `MdsError::*(format!(…))` construction sites; fixing a few would leave the claim false at ~100 others. Named in spec §7.5.

**Escaping is one-way** — the transformation is lossy and non-injective: a template literally containing `\u001B` and one containing an actual ESC byte produce identical output. Consumers MUST NOT un-escape `\uXXXX` sequences back into bytes. Round-tripping is an explicit non-goal.

### The Print-Discipline Guard

`crates/mds-cli/tests/print_discipline.rs` is a CI-enforced test that **lexes** `crates/mds-cli/src/**` and FAILS if any print macro interpolates a value that is not a call to one of the accepted sanitizing helpers.

Accepted helpers (SANITIZERS): `safe_path`, `safe_file_display`, `safe_inline`, `sanitize_control_chars_wire`, `render_error_sanitized`. **HUMAN `sanitize_control_chars` is deliberately NOT in SANITIZERS** — it preserves `\n`, so it cannot make an identifier safe. That is the M2 finding: routing an `mds.json` rule name through `eprint_warning` (HUMAN) still forged three standalone status lines.

The guard:
- Traces `let` bindings **one hop** in the same file — hoisting a `format!` out of the call is checked exactly as if written inline.
- **Fails closed on untraceable arguments** (function parameters, loop variables, unrecognised expression shapes) — false positives cost one allowlist entry with written justification; false negatives cost another review round.
- **Poisons non-`let` binder names** (`collect_non_let_binders`). `let`s are matched file-wide, so before this a `for` variable / parameter / closure param was resolved against unrelated `let`s of the same name and accepted if all of them were safe. Proven live: `for label in rules { eprint_warning(label) }` injected into the real `lint.rs` (which has three `let label = safe_path(…)`) passed the guard; it now fails with `lint.rs:1547: eprint_warning(untraced) interpolates unsanitized \`label\``.
- Covers `eprint_warning` arguments too — the whole `format!` nested inside must have every interpolation pass through an accepted helper.
- Allowlists are keyed by `(file, expression)` — an `every_allowlist_entry_is_live` test fails if an entry stops matching, preventing silent staleness.

**Documented limits** (five, in the file's own rustdoc): sanitizers are matched by the last path segment of the callee (an alias or a local function named `safe_path` would pass); binding traces are one hop within one file; allowlist exemptions are anti-rot but not anti-reuse (a new variable reusing an exempted name in the same file inherits the exemption silently); `write!` stream detection is by name; and the poison set models only `for` / parameter / closure binders, not `if let` / `while let` / `match`-arm ones. These limits close *accidental* reintroduction (which is what all four review rounds of #176 involved) — not intentional defeat.

**The one cross-crate precondition** — that `mds-core` WIRE-escapes the identifiers its warning producers interpolate, since `mds-cli` prints whole warning strings through HUMAN-mode `eprint_warning` — is pinned by `crates/mds-cli/tests/producer_discipline.rs`. `mds-core` has exactly three such producers: the imported-module filename in `resolver/context.rs` (testable, and tested — a module key is a filesystem path) and `evaluator.rs`'s two `@include` alias warnings (**not** testable: the parser restricts an alias to `[A-Za-z_][A-Za-z0-9_]*`, so a test cannot reach that case).

This guard exists because three consecutive review rounds of #176 each found a NEW bare `eprintln!` after the previous one was fixed. It converts an unbounded reviewer search into a bounded enforced invariant.

### Cross-Surface ESC-Injection Test Anchors

The test anchor inventory covers five surfaces across both error and lint paths.

**T-1..T-3** `error_tests.rs` — serialize path: ESC/DEL/C1  
**T-4** `diagnostic.rs` — `to_canonical_json`: bidi override (U+202E) in message/help/file key; span offsets byte-accurate  
**T-5..T-9** `cli_lint.rs` — single-file, dir, stdin, DEL/C1, JSON (T-9 rewritten non-vacuous: duplicate-import + U+0085 NEL vector)  
**T-10a/b/c** `output.rs` — `neutralize_source_for_render` byte-length invariant, caret alignment, miette SGR survives hostile OSC  
**T-11** `error.spec.mjs` universal JS — differential  
**T-11a/b** `output.rs` — `safe_path` (ESC → escaped literal, clean passthrough)  
**T-12/T-13** `index.spec.mjs` napi  
**T-14** `test_errors.py` Python (DEL/NEL params)  
**T-15** `web.rs` WASM (F5/F5-DEL/F6/F6-C1)  
**T-16f** `diagnostic.rs` — U+2028 in wire message  
**T-16g** `diagnostic.rs` — wire-mode newline escaping / HUMAN mode preserves `\n`  
**T-16h** `diagnostic.rs` — WIRE and HUMAN modes differ only on `\n`; use a newline-bearing key to catch a dropped sanitizer at runtime  
**T-16i** `diagnostic.rs` — WIRE mode: borrowed-on-clean, idempotent  
**T-NS-1/2/3** `diagnostic.rs` — `named_source_for_render`: hostile filename WIRE, hostile filename bidi class, source neutralized without changing byte length  
**T-AUX-1/2/3** `output.rs` — `SanitizedReport`: cause chain escaped+preserved, related diagnostics escaped+preserved, cyclic cause chain bounded at `MAX_AUX_DEPTH`  
**T-ESC-5/6/7** `output.rs` — label text escaped/span preserved, PF-014 colour path, inert on clean input  
**T-WARN-1/2/3** `output.rs` — `eprint_warning`: C0, clean passthrough, bidi  
**T-REASON-2/3** `fix.rs` — `incremental_rejection_reason_escapes_embedded_error_display` (one rejected edit) and `incremental_multi_rejection_reason_escapes_each_error` (the joined reason escapes every embedded error); T-REASON-1 retired with `apply_fixes` (#304)  
**T-ESC-MSG-1/2** `security.rs` — `MdsError` and CLI-authored message escaping  
**T-ESC-RULE-1** `security.rs` — unknown `mds.json` rule name with embedded control bytes  
**T-ESC-FNAME-1/2** `security.rs` — `\n` in filename cannot forge standalone status line (build and lint)  
**T-ESC-WALK-1** `security.rs` — walker depth-limit warning hostile directory name  
**Print-discipline self-tests** `print_discipline.rs` — `the_guard_flags_a_bare_interpolating_print`, `the_guard_follows_a_hoisted_format_binding`, `the_guard_reports_an_untraceable_helper_argument`, `cli_print_sites_sanitize_every_interpolated_value`, `every_allowlist_entry_is_live`

### CLI Exit Codes

Lint uses **direct `std::process::exit`**, never the shared `exit_code()` function.

| Code | Condition |
|------|-----------|
| 0 | Clean — no Warn or Error findings |
| 1 | Warn-severity findings only, no errors; preview mode (`--fix --check` / `--fix --diff`) when any file would change and residual has no Error findings |
| 2 | Any Error-severity finding OR analysis failure (parse, syntax, nesting-overflow) OR usage error; preview mode: residual has Error findings |
| 3 | ResourceLimit — `MAX_BLOCKS_PER_MODULE=256` exceeded in the resolver's `collect_block()` |

`Info` severity never contributes to exit code. With `--fix`, residual post-fix findings determine the code (see `preview_exit_code` above).

**R4 carve-out — `mds::var_conflict`**: A `--set`/`--set-string` key collision exits **1** on ALL subcommands including lint, not 2. This is consistent with how `build`/`check`/`watch` handle it via `exit_code()`. Implementation: a one-variant-wide downcast in `do_lint` matches `MdsError::VarConflict { .. }`, routes through `emit_analysis_failure_json_or_stderr` (so `--format json` consumers get the structured envelope), then calls `process::exit(1)`. Every other setup error keeps the blanket exit 2 in `run_lint`'s catch.

**R6 — `mds::module_not_found`**: When `lint_virtual` (or the public `mds::lint_virtual` in mds-core) is called with an `entry` key absent from the `modules` map, the resolver returns `MdsError::module_not_found(entry)` rather than the file-surface `FileNotFound`. This preserves error-code accuracy on virtual surfaces — `VirtualFs` has no filesystem, so `FileNotFound` would be misleading.

**WARN-A / WARN-B — `@include` empty-output warnings (R2)**: Two variants of the empty-`@include` warning exist in the resolver. WARN-A fires when the included module has no prompt body at all. WARN-B fires when the module has prompt body text but its `@export` list explicitly excludes `"prompt"` — the `@include` caller still sees empty output because the body is suppressed by export gating (`prompt_suppressed_by_exports = true` in `NamespaceScope::to_namespace_scope`). Both warnings surface in the `warnings` field of compile/lint results.

## State Transitions

### How a finding becomes a fix (apply_fixes_incremental path)

```
LintDiagnostic.fix_removals (FixLineSpan)  OR  .fix_edits (TextEdit)
  → diag_to_edits() → Vec<ByteEdit { start, end, rule, replacement }>
  → plan_fixes_with_options():
      withhold groups that fail the comment range check
      → sort (start ASC, end DESC)
      → dedup_contained_or_identical() — drop edits contained in wider edits
      → overlap detection — any partial overlap: FixPlan { overlap_rejected: true, edits: [] }
  → apply_fixes_incremental():
      precheck(): overlap_rejected → Rejected (checked BEFORE emptiness — plan_fixes
                  clears the edits of an overlapping plan) | empty → NothingToFix
                  | unsorted → Rejected
      RegressionGate::new(edits, original) — targeted rule set + untargeted baseline
      batch: apply_plan_unchecked + gate.verify (1 reverify call)
        (the CLI's reverify skips the output-equality check when any edit is
         legacy-interpolation — all_output_neutral)
        Verdict::Accepted → FixOutcome::Fixed
      refused (verdict dropped unrendered) and edits > FALLBACK_MAX_EDITS (50)
        → fallback_cap_rejected → Rejected
      apply_per_edit(): right-to-left (.rev()), each edit via apply_one on the running
        source, judged by the SAME gate; Verdict::into_edit_result renders a refusal
        (reverify_failure_reason for an MdsError) → RejectedEdit
        none accepted → Rejected { reason: summarize_rejections(..) }
        all accepted → Fixed | some accepted → PartiallyFixed (residual from the LAST
        accepted edit)
  → CLI: Fixed/PartiallyFixed → atomic_write_file()
       | Rejected → "fix rejected: ..." + original diagnostics
       | NothingToFix → pass through
```

## Anti-Patterns

- **Re-inlining the tier table**: Adding tier logic to `fix.rs` or `diagnostic.rs` instead of importing from `tier.rs` recreates the circular dependency the leaf module was designed to prevent.

- **Splitting a TextEdit into separate open/close edits**: `legacy-interpolation` must emit one atomic `TextEdit` replacing the entire `{expr}` span. Split edits allow per-edit fallback to accept only the close half, producing `{expr}}` garbage that compounds on repeated `--fix` runs.

- **Forking a second escape map** (the anti-pattern `sanitize_control_chars_wire` was created to prevent): WIRE and HUMAN share one implementation via `sanitize_with(s, EscapeMode)`. A second table that duplicates the character class but changes one entry will diverge silently when the class is extended.

- **Using HUMAN mode for an identifier or filename**: `sanitize_control_chars` (HUMAN) preserves `\n`, so a hostile filename routed through it can still forge a standalone status line. Use `safe_path`, `safe_file_display`, or `safe_inline` (all WIRE) for identifiers and filenames.

- **Adding a bare interpolating `eprintln!`**: `crates/mds-cli/tests/print_discipline.rs` will fail CI immediately. The guard checks `crates/mds-cli/src/**` and fails on any interpolation not routed through a WIRE helper.

- **Post-processing a rendered miette frame with any sanitizer** (PF-014): Sanitizing the rendered output escapes miette's own ANSI SGR colour codes into `\u001B[33m` noise on TTYs. CI uses `NO_COLOR=1` and piped stderr so this regression would stay green indefinitely. Pre-sanitize inputs before constructing the `Report`.

- **Putting U+061C in the 3-byte neutralization branch**: U+061C is 2 bytes in UTF-8. Routing it through the 3-byte branch (`U+FFFD`) fires the byte-length `assert_eq!` (13 vs 12 bytes). This was proven, not theorized, during the #176 development. U+061C belongs in `is_two_byte_format_hazard`.

- **Omitting `0xD8` from the fast-path byte scan in `sanitize_with`**: U+061C is encoded as `0xD8 0x9C`. Without `0xD8` in the fast-path, `sanitize_control_chars("a\u{061C}b")` returns `Borrowed` and skips the character entirely.

- **Resting a security invariant on `debug_assert!`** (PF-005): `debug_assert!` is compiled out of release. The old `SanitizedReport` returned `None` for `source()`/`related()` behind a `debug_assert!` that no CLI error populates the aux graph — real in tests, absent in the shipped binary. Enforce invariants with data transformation, not assertions.

- **Calling `apply_plan_unchecked()` on a production write path**: Production code that writes back to disk MUST use `apply_fixes_incremental()`. The `_unchecked` suffix makes the bypass explicit at every call site.

- **Adding a ModuleCache "optimization"**: Per-file fresh resolve is intentional. A shared cache would be unsafe because runtime vars are per-call.

- **Calling `sanitize_control_chars` in a `LintDiagnostic` constructor, or on source text passed to `NamedSource`**: Constructors must keep raw bytes so span offsets and fix-edits remain accurate. Source text for miette must use `neutralize_source_for_render` (byte-length-preserving) — `sanitize_control_chars` expands 1–2-byte control chars to 6 bytes, desynchronising every span offset that follows.

- **Using `format!()` to build the canonical JSON**: Always use `serde_json::json!()`.

- **Sorting the file list after processing** in directory mode: `collect_mds_files()` does NOT return a sorted list. Sort with `files.sort()` before the loop (F1 invariant).

- **Indexing source with `source[..offset]` in fix logic**: Panics on non-char-boundary offsets. Use `source.get(..offset)?` (fail-closed → None) as required by ADR-001 (REL-1).

- **Omitting `set_diag_display_path` in directory mode**: Without it, every file in a directory lint run maps its diagnostics under the same basename key in JSON.

- **Setting `fix_removals` on `unused-import`**: Partial-name removal from an import list is structurally ambiguous and unsafe. `unused-import` always leaves `fix_removals: None`.

- **Emitting the result envelope after an early exit** (`lint.rs` output-contract): In the CLI `--fix` path, any early `process::exit` or error return must come AFTER `emit_result` has written the JSON envelope. `PartiallyFixed` arms must write first, then accumulate status lines. Violating this emits zero stdout bytes on `--format json` or emits a stale clean envelope on write failure (both realized in PR #308). `ResultSink` redesign deferred to #309.

## Gotchas

**`apply_plan_unchecked`'s Panics section was wrong until 24f0d28**: an earlier rustdoc claimed it "does not panic — invalid spans produce no change (the edit is skipped with a `debug_assert` violation in debug builds)". That is backwards for the out-of-bounds case: `splice_edit`'s `debug_assert!(false, …)` PANICS in a debug build (naming `start`/`end`/`len`) and only a RELEASE build (where the assert compiles out) reaches the `return;` that skips the edit. A non-char-boundary `start`/`end` within bounds panics in every build regardless — `debug_assert!` fires first in debug, but `String::replace_range` itself panics in release too. `plan_fixes`/`plan_fixes_with_options` never hand back a plan that trips either case (edits are sorted, and an overlap-rejected plan has its edits cleared, though it still trips the debug-build `overlap_rejected` check) — only a direct external caller of `apply_plan_unchecked` with a hand-built `FixPlan` can hit this.

**WASM size limit history**: raised 700K→750K (S2 lint rules), 750K→800K (S4 full surface), 800K→850K (v0.4.0 dogfood remediation). Lowered to **821,000 bytes** in PR #492 (#491): one codegen unit for every crate cut the CI binary to 790,820 B, and the limit was that size plus a 30,000 B margin. Raised to **854,000 bytes** for PR #527 (#405): its CI size of 823,539 B plus the same 30,000 B margin. Raised to **975,000 bytes** for PR #529 (#405, local data sources): its CI size of 944,833 B plus the same margin; opt-level "z" for mds-core was rejected (51.4% slower compiles). Raised to **1,104,000 bytes** for PR #542 (#405, the WASM step API): its CI size of 1,073,251 B plus the same margin. Raised to **1,121,000 bytes** in PR #582 (#567, OKF knowledge pages), by founder decision: its CI size of 1,110,909 B plus 10,000 B; the same PR compiles mds-core with opt-level 2 in WASM release builds. The limit is a tripwire for growth no change asked for, not a feature budget; the reason is in `ci.yml` ("WHY THIS LIMIT EXISTS"), and `release.yml` must use the same `WASM_SIZE_LIMIT`.

**Two-pass artifact for `\{x\}` remnants**: Fixing a `\{x\}` remnant removes the backslash, leaving bare `{x}`. On the NEXT lint pass, that `{x}` is flagged as a `legacy-interpolation` single-brace expression. Two `--fix` runs are needed to fully migrate.

**Mixed batch and output-equality bypass**: When a fix plan contains any `legacy-interpolation` edit, `all_output_neutral = false` and the output byte-equality sub-check is skipped for the **entire batch**. Assessed P2 risk.

**is_standalone requires BOTH conditions**: A file is standalone only when `!is_partial_or_extends && ctx.imports.is_empty()`. A file with `@extends` but no `@import` is NOT standalone.

**Tier B unused-import cannot fire on standalone files**: A standalone file has `imports.is_empty()` by definition — the rule never fires in the only context where Tier B fixes would be attempted.

**Containment coalescing resolves same-block multi-rule conflicts**: When two rules fire on the same block (e.g. `unreachable-branch` spans the full dead `@if`/`@end`, `empty-block` spans only the inner `@else` body), the containment step keeps only the wider edit.

**Partial-overlap from the registered rules is structurally impossible via CLI**: All current rules emit spans that are disjoint or containment-related. The `overlap_rejected` path is only reachable with synthetic diagnostics. Regression anchors: `fix.rs::a4_partial_overlap_still_rejected_after_dedup` and `lint.rs::preview_fixes_surfaces_rejected_on_overlap`.

**span.line / span.column are never in lint diagnostic JSON**: Every rule passes `None` for `line`/`column`.

**KB-AP-2 — `cross-origin-reference` sees only the module's own names**: `foreign_source` (`cross_origin_reference.rs:82-87`) looks up a root in `ctx.data_requests` and `ctx.frontmatter_vars`, and `collect_facts` fills both from the linted module only (`facts.rs:401`, `facts.rs:419`). The compile merges `data:` entries by name along the `@extends` chain, and references use the merged scope (`spec.md`, the `@extends` merge rules; `crates/mds-core/tests/data_extends.rs`). Thus in a child, a reference to a base entry or to a base frontmatter key gets "a runtime value", and a URL entry of the base is never compared by origin. The rule does not check `is_partial_or_extends`, so it is not suppressed in an `@extends` child as the unused-* rules are. Values from `--set` or `--vars` do not change the facts: the CLI test passes `--set x=…` and still expects the runtime-value finding for `x`. A user silences a known case with `"cross-origin-reference": "off"` in `mds.json`.

**examples/stress-test/errors/ fixtures contain intentional errors**: Running `mds lint examples/` will exit 2 by design.

**shadow-variable is info AND default-off**: Only fires when explicitly configured. `Info` findings never contribute to the exit code.

**Unknown rule NAMES vs unknown severity VALUES behave differently**: An unknown rule name is warned about and then ignored — on every surface, not just the CLI — and the run continues with an unchanged exit code and an unchanged JSON envelope. An unknown severity value fails loudly with a serde deserialization error (exits 2). The asymmetry is deliberate: severities are a closed set, rule names grow every release.

**`.devflow/features/*/KNOWLEDGE.md` is TRACKED, not gitignored**: `.gitignore` ignores `.devflow/*` but re-includes `!.devflow/features/*/KNOWLEDGE.md` (lines 64-70). A doc sweep that excludes `.devflow` wholesale will miss this file, and the source-hygiene gate does scan it.

**Re-export error locations**: The resolver uses each re-export directive's `offset` to attach its importer span. An error that already has a span keeps its original source.

**Frontmatter key span is approximate**: `FmVarFact.approx_offset` is `Option<usize>` — it can be `None` when substring search fails.

**`assertKnownKeys` must be called before backend dispatch**: The validation runs synchronously in the wrapper, before `init()` is awaited or any backend is invoked.

**atomic_write_file temp prefix**: The temp file prefix is `.mds-tmp-`. Both lint and fmt share the same `atomic_write_file` from `output.rs`. Shared with `build`/`watch` since #227; third parameter `Durability` (`Fsync` for lint/fmt, `RenameOnly` for build/watch).

**`crates/mds-cli/tests/write_funnel.rs` fails CI on any raw `fs::write(` / `File::create(` in `crates/mds-cli/src`** outside the one allow-listed site (the test-only readiness marker in watch.rs; `mds init` joined the funnel in #386).

**Python `LintDiagnostic.fix_edits` getter vs `#[pyo3(get)]`**: `Vec<serde_json::Value>` does not implement `IntoPy`. Use the custom `#[getter]` which calls `value_to_py`. Stored internally as `Option<Vec<serde_json::Value>>`.

**Python `LintDiagnostic.to_dict()` always includes `fix_edits`, `help`, and `span` keys**: All three are emitted as Python `None` (JSON `null`) when not set — never absent. This matches `to_canonical_json()` exactly (PF-007 guard). `to_dict()` now conditionally emits `span.line` and `span.column` when present; `LintResult.files[]` parses them from canonical JSON. No built-in rule currently populates them — the only prior test was a negative one that passed identically under the old code. Verify with a positive control (PF-018).

**Reverify rejection message**: Exact stable text: `"could not verify fix — the edited source did not re-parse cleanly ({err}); leaving the file unchanged"`. Pinned only in `fix.rs`, by `l_fix_rev1_a5_rejection_message_pins_stable_prefix_and_suffix` and `l_fix_rev1_a5_two_edit_rejection_joins_with_count_prefix` (test-module consts `A5_PREFIX`/`A5_SUFFIX`); no CLI test contains it.

**B1 attribution test pattern — use `MdsError::TypeMismatch { src, .. }`, not offsets**: `SerializedError` has no `file` field (PF-012). See `crates/mds-core/tests/virtual_fs.rs` B1 tests.

**serde_yaml_ng rejects raw ESC/DEL in YAML double-quoted keys, but U+0085 NEL passes**: ESC (U+001B) and DEL (U+007F) in YAML double-quoted string keys raise a parser error. U+0085 NEL (`0xC2 0x85`) IS valid YAML `c-printable` and passes through — a reachable ESC-injection vector for `unused-variable` and rules that embed import paths.

**`render_error_sanitized` is private and does no post-processing**: It is just `format!("{report:?}")` on the `SanitizedReport`. Do NOT expect it to sanitize content — sanitize inputs before constructing the `Report`. Use `eprint_error` for CLI output (which wraps in `SanitizedReport` before calling it).

**`MdsError::Display` is explicitly unsanitized**: `e.to_string()` / `eprintln!("{e}")` may emit raw C0/DEL/C1 bytes. Use `e.display_sanitized()` for terminal output or `e.serialize().message` for JSON/binding output. In the CLI, `eprint_error` handles this; downstreams of the published crate should use `display_sanitized()`.

**Core lint uses the check gate's entry text**: `mds::lint()` delegates to `lint_native_fs`. Its `ModuleCache::resolve_path_intrinsic_source` call returns the entry text that the gate read. Rules use that same text; there is no entry re-read. Directory reports pass a walked `EntryPin` through `NativeFs::with_entry_pin`.

**CLI source reads resolve before the verified read**: lint fix/preview and fmt pass an optional walked pin through `read_source_file` to `read_canonical_source`. That helper anchors the display root, resolves the entry, then reads its key through the same `NativeFs`. Unix compares device and inode with the no-follow lookup; Windows compares the opened handle's final path. An absent record or a different result returns a fixed `mds::io` message with the escaped root-relative display. Its I/O errors name the file by its base name only, because the display root is the file's parent; in directory mode two files of the same name in different folders give the same label (the lint golden files pin this text).

**Vars reads share the verified capped reader**: `load_vars_file_reporting_duplicates` uses `VarsFile::resolve` and `VarsFile::read`. Regular files receive the opened-file comparison. A FIFO at lookup and open skips its identity comparison but keeps the 10 MiB cap. Other types and type mismatches are refused. Process substitution remains valid on macOS.

**Read limits remain scoped**: imported-module reads and the watch vars path can still select a same-named file from another directory. Windows accepts a replacement regular file at the same path. Some overlay or network filesystems refuse reads because lookup and handle identities differ. A source open can still wait indefinitely for a FIFO.

**The ~30 KB WASM drop at #175's `FromStr` commit is a real removal, not codegen noise**: before, a binding validated a `rules` severity by quoting the value and running `serde_json::from_str::<Severity>()` — the ONLY use of serde_json's JSON-TEXT parser anywhere in the WASM binary (every other JSON value arrives through `serde-wasm-bindgen`). Routing through `FromStr` removed that parser entirely: `wasm-opt --metrics` on the before/after builds showed function count 917 → 881 and IR node count 335,046 → 327,526, confirming the ~30 KB delta rather than treating a single-commit local measurement as noise (PF-021).

**napi build script is `build:native`, NOT `build`**: Running `npm run build -w @mdscript/mds-napi` silently does nothing useful. Use `npm run build:native -w @mdscript/mds-napi`.

**`packages/mds` prefers the dev WASM artifact**: `packages/mds/src/backend/wasm.ts` resolves to `crates/mds-wasm/pkg/` (the `wasm-pack` dev output) rather than `packages/mds-wasm/dist/node/`. Rebuilding only the `packages/mds-wasm` npm package leaves a STALE backend active, and the cross-surface differential test fails with convincing-looking divergence that isn't a real bug. Always rebuild via `wasm-pack build crates/mds-wasm` when working on WASM output.

**Directory ordering is byte-wise over `/`-normalized paths**: `relative_display` normalizes path separators to `/` via `components().join("/")` before sorting. The fix was declared BREAKING with zero Windows CI executions; it is now covered by a platform-independent ordering test on Ubuntu and a directory case in `packages/mds/__test__/lint.spec.mjs` (runs on windows-latest). The ordering fixture is separator-sensitive by construction (`/` = 0x2F < `[` = 0x5B < `\` = 0x5C) — any separator regression breaks the fixture on Windows. Since #217 `relative_display` returns `Result<String, MdsError>` (Io on strip_prefix failure or a non-UTF-8 component); `run_lint_directory` computes all display paths into `Vec<(PathBuf, String)>` before sorting and fails the run (envelope + exit 2) on the first `Err`; the per-file helpers receive the precomputed `&str` and `LintDirCtx` no longer carries `lint_root`.

**`FixOutcome::PartiallyFixed` is silently discarded by `_ => {}`**: `PartiallyFixed` is returned only by `apply_fixes_incremental`. A `_ => {}` wildcard arm compiles clean and discards it without warning. `#[must_use]` does NOT catch this — it fires on a dropped value, not a wildcard arm. Always match `PartiallyFixed` explicitly.

**Clippy stale cache can report a pass on dirty code**: Deleting `LintConfig::from_rules` (PR #308) surfaced an unused `use super::helpers::*;` in `crates/mds-core/src/parser_tests.rs`. A `cargo clippy --workspace --all-targets` run immediately after reported a stale cached pass. Touch the file to force a real re-check before trusting a `clippy` clean result after a deletion.

**`safe_inline` is generic over `Display`, including `usize`**: `emit_duplicate_vars_file_warnings` calls `safe_inline(resolved.duplicate_vars_file_keys_omitted)` (`build/vars.rs`) on a plain count, not just on untrusted strings. A `usize` can never carry a control byte, but `print_discipline.rs`'s guard is purely lexical — it matches on the callee name at the interpolation site, not on the argument's type — so skipping the wrapper because "it's just a number" fails the guard exactly like an unwrapped string would. Wrap every interpolated value, even a provably-safe one, or the print-discipline test fails closed.

## Related Follow-ups / Known Limitations

- **#173**: `run_lint_file` FixFileOutcome 3rd-copy duplication and dir-mode JSON per-file wrapper churn.
- **#179**: Entry file read 2–3× — a raw `std::fs::read` call in lint.rs bypasses `NativeFs`.
- **#180**: `LintOptions.basePath` vs `CompileOptions` asymmetry.
- **#202**: Diagnostic ordering — within a file, the order of diagnostics across rules is currently arbitrary.
- **#203**: `unused-import` span anchor — points to the full `@import` directive, not the specific unused name.
- **#430**: Python result-class constructors (`LintDiagnostic`, `LintFileReport`, `LintResult`, `CompileResult`) don't validate or sanitize the state a caller (or an untrusted unpickle) hands them — `severity` is stored as any string, never parsed through `Severity::FromStr`. Deferred to v0.6.0.

## Key Files

- `crates/mds-core/src/lint/mod.rs` — engine entry point; `lint_source()`, `run_rules()`, partial detection
- `crates/mds-core/src/lint/tier.rs` — fix tier table (leaf module); `is_output_neutral(rule)`; `first_occurrence` helper
- `crates/mds-core/src/lint/diagnostic.rs` — `LintDiagnostic`, `LintResult`, `to_canonical_json()` (WIRE: message/help/file key); `sanitize_control_chars` (HUMAN, `Cow`, `#[must_use]`, idempotent); `sanitize_control_chars_wire` (WIRE, new public API, shares one impl via `EscapeMode`); `neutralize_source_for_render` (byte-length-preserving: C0/DEL → `?`, C1+U+061C → NBSP, other 14 hazards → U+FFFD); `named_source_for_render` (new public API, the single `NamedSource` builder); `is_two_byte_format_hazard` / `is_three_byte_format_hazard`; `Severity` (`FromStr` — the one severity parser, hand-written `Deserialize` routed through it, `ALL`, `as_str`), `ParseSeverityError`, `SeveritySpellings` (#175)
- `crates/mds-core/src/error.rs` — `MdsError`: `serialize()` (WIRE message/help); `display_sanitized()` (HUMAN Display for TTY); raw `Display` documented as unsanitized; `at()` (uses `named_source_for_render` — inherited by all `*_at` constructors)
- `crates/mds-core/src/lib.rs` — `CompileResult::to_canonical_json()` (WIRE warnings, distinct from `LintResult::to_canonical_json`); `emit_warnings()` (HUMAN for prose; identifiers WIRE at construction)
- `crates/mds-core/src/lint/fix.rs` — `plan_fixes_with_options`, `diag_to_edits`, `ByteEdit`, `apply_plan_unchecked`, `splice_edit`, `dedup_contained_or_identical`, `apply_fixes_incremental` and its private helpers (`precheck`, `RegressionGate`, `Verdict`, `apply_one`, `apply_per_edit`, `summarize_rejections`, `fallback_cap_rejected`), `FALLBACK_MAX_EDITS`, `FixOutcome`; `reverify_failure_reason()` (WIRE; the only reason that embeds an `MdsError`)
- `crates/mds-core/src/lint/rules/literal_directive.rs` — Tier C token-based rule: conditional lines that stay literal (indented text without the file key, unmarked fences); no fix
- `crates/mds-core/src/lint/rules/legacy_interpolation.rs` — Tier A token-based rule; atomic single TextEdit per finding; two-pass artifact for backslash-escape fixing
- `crates/mds-core/src/lint/rules/cross_origin_reference.rs` — Tier C semantic rule over `DataRequestFact`; `foreign_source`; no fix
- `crates/mds-core/src/lint/facts.rs` — `collect_facts()`, `AnalysisContext`, `DefineFact { name, offset, end_offset }`; `DataRequestFact` and `collect_data_entries` (the facts of the data rules)
- `crates/mds-core/src/data/step.rs` — `literal_origin` (the one origin rule, shared by lint facts and the step checks); `check_reference_origins` (the strict compile check that matches `cross-origin-reference`)
- `crates/mds-core/src/data/decl.rs` — `RequestTemplate::sends_secret` (the one secret-header fact)
- `crates/mds-core/src/lint/config.rs` — `LintConfig` (lives in mds-core; CLI converts to it)
- `crates/mds-core/src/options.rs` — `parse_rule_severities` (the one `rules`-map reader shared by napi, WASM, Python and the CLI's `mds.json` `lint.rules`), `format_unknown_keys_error`, `reject_unknown_json_keys` (#418)
- `crates/mds-core/src/ast.rs` — `ElseifBranch { offset }`, `IfBlock { else_offset, end_offset }`, `ForBlock/DefineBlock { end_offset }`
- `crates/mds-core/src/lint/rules/` — one module per rule + `structural_eq.rs`; `mod.rs` holds `ALL_RULE_NAMES`
- `crates/mds-cli/src/lint.rs` — CLI subcommand; `render_diag_human` (HUMAN for message/help; filename+source via `named_source_for_render`; all status lines via `safe_path`); `set_diag_display_path`, `LintDirCtx`; the rule-name list lives in `mds::KNOWN_LINT_RULES`, not in this crate (#224)
- `crates/mds-cli/src/output.rs` — `atomic_write_file`; `eprint_error` (single CLI stderr choke-point, wraps in `SanitizedReport`); `SanitizedReport` / `SanitizedNode` / `MAX_AUX_DEPTH`; `render_error_sanitized` (private, plain `format!("{report:?}")` on sanitized wrapper); `eprint_warning` (HUMAN, new); `safe_path` / `safe_file_display` (WIRE + `\t`, via `mds::escape_path_for_message`) / `safe_inline` (WIRE only); `preview_text_for` (TTY-gated source neutralization for `--diff`); `render_unified_diff` / `colorize_unified_diff`
- `crates/mds-cli/src/build/config.rs` — `LintCliConfig` struct, `into_core_config()`, `MdsConfig.lint` field; `deserialize_lint_rules` (`mds.json` `lint.rules` via `mds::parse_rule_severities`, #175)
- `crates/mds-cli/src/watch.rs` — all 11 error prints route through `eprint_error`; lifecycle status lines route through `safe_path` / `safe_inline` / `eprint_warning`
- `crates/mds-cli/tests/print_discipline.rs` — CI-enforced lexical guard; SANITIZERS allowlist; `ALLOWED_UNSANITIZED` allowlist; `every_allowlist_entry_is_live` rot check
- `crates/mds-cli/tests/security.rs` — T-ESC-MSG-1/2, T-ESC-RULE-1, T-ESC-FNAME-1/2, T-ESC-WALK-1
- `crates/mds-wasm/src/lib.rs` — `lint()` and `lintVirtual()` exports; `parse_check_options` strict allow-list
- `crates/mds-napi/src/lib.rs` — `lint`, `lintFile`, `lintVirtual`; `extract_rules_direct`; `parse_lint_file_opts`
- `crates/mds-python/src/lib.rs` — `LintDiagnostic` frozen pyclass; `LintResult::new()` calls `sanitize_lint_value()` (WIRE, construction-time — closes PF-004 parallel-path gap)
- `packages/mds/src/types.ts` — `LintDiagnostic.fix_edits`; `CheckOptions { vars? }`; the `LintRuleName` union and the `LINT_RULE_NAMES` array (a new rule goes in both; `packages/mds/__test__/lint.spec.mjs` pins the array)
- `packages/mds/src/util/options.ts` — `assertKnownKeys` (strict unknown-option rejection, keys WIRE-escaped via `sanitizeControlCharsWire`)
- `packages/mds/src/util/path-chars.ts` — `sanitizeControlCharsWire`, `escapePathForMessage`, `isForbiddenPathChar` (the TS mirror of Rust's WIRE escape class, minus TAB)
- `crates/mds-cli/tests/cli_lint.rs` — L-CLI-RESOURCE (exit-3), L-CLI-DIR2 (file-order determinism); T-5..T-9 ESC-injection anchors; `unknown_rule_cli_exact_golden` and `unknown_rule_cli_exact_golden_single_file` (the alphabetical list of recognised rule names: a new rule changes both)

## Related

- **ADR-007** (sanitizer escape-map contract): `sanitize_control_chars` / `sanitize_control_chars_wire` share one implementation via `EscapeMode`; forking a second escape table is the explicit anti-pattern this prevents.
- **PF-004** (parallel-path enforcement gaps): `SanitizedReport` wraps at the `Report` level to cover both `MdsError` and CLI `miette!()` error families unconditionally. Python `LintResult::new()` calls `sanitize_lint_value()` construction-time. `print_discipline.rs` enforces the per-field rule mechanically.
- **PF-005** (debug_assert-only invariants absent in release): `SanitizedReport` materialises the auxiliary graph at construction instead of returning `None` behind a `debug_assert!` — the earlier revision's guarantee held in tests and was absent in the shipped binary.
- **PF-007** (cross-surface goldens can't catch divergence): `fix_edits` is emitted unconditionally (null when None) across all surfaces; differential tests cover cross-surface parity.
- **PF-013** (vacuous negative security tests): Every ESC-injection test now pairs a NEGATIVE assertion (raw byte absent) with a POSITIVE one (escaped form present) and a non-vacuity guard (diagnostics non-empty, expected rule matched). T-9 was rewritten from a vacuous YAML-rejection vector to a reachable duplicate-import + U+0085 NEL vector.
- **PF-014** (sanitize inputs, not rendered artifacts): The `SanitizedReport` design — pre-sanitize message/help/labels before miette renders — is the PF-014-correct boundary. Post-processing the rendered frame corrupts miette's own ANSI SGR codes; CI uses `NO_COLOR=1` and pipes stderr so the failure would stay green. T-ESC-6 pins this on the colour path.
- **ADR-001** (span-guided rewrite + compile-equivalence gate): All `--fix` edits are span-guided byte rewrites. `TextEdit` ranges are validated fail-closed. `apply_plan_unchecked` is explicitly named to make ADR-004 reverify-gate bypass visible.
- **ADR-004** (three-tier --fix safety model, reverify gate): `apply_fixes_incremental`'s batch-first strategy with bounded per-edit fallback is the AC-F-20 implementation.
- **ADR-002** (v0.4.0 whitespace contract, interior-verbatim): The `empty-block` rule's "whitespace-only-Text body" definition is directly downstream of this contract.
- **ADR-003** (@extends FM emission): The `unused-variable` rule is suppressed on `@extends` children.
- **PF-012** (span source-identity): For test attribution (B1 tests), `SerializedError` has no `file` field — use `MdsError::TypeMismatch { src, .. }` pattern-match.
- **PF-021** (WASM size guard is toolchain-dependent): applied when attributing the ~30 KB drop at the `Severity::FromStr` commit to a real removal (function- and IR-node-count deltas measured on both sides) rather than treating a single local measurement as noise.
- **PF-033** (a fix scoped to the one reported surface stays live on every sibling that serializes the same datum): this feature's own #417/#418 work is the pitfall's own third cited instance — `parse_rule_severities`, `check_module_type`/`ModuleRef`, and the WASM/Python conversion-error wrappers were each sink-censused across every binding, not fixed on the one surface that was reported first.
- **PF-055** (the representation you validate must be byte-identical to the representation you open): `mds::lint()`'s #428 fix — reading the check gate's resolved key instead of re-opening the caller's typed path — applies this pitfall's general lesson to the lint re-parse.
- `crates/mds-core/tests/api_surface.rs` — pins the public lint API signatures.
- `.devflow/features/mds-fmt/KNOWLEDGE.md` — `mds fmt` knowledge base; `atomic_write_file` is shared between both subcommands via `output.rs`.
- `.devflow/features/source-map-security/KNOWLEDGE.md` — source map path-containment choke-point; also covers `moduleAliases`/`VirtualFs::with_aliases` (#414).

## `apply_fixes` removal (v0.5.0, #304)

`mds::fix::apply_fixes` (deprecated in v0.4.0, shipped v0.4.0–v0.4.4) is removed; `apply_fixes_incremental` is the only fix-application entry point (BREAKING, Rust API). Its six ADR-004 reverify-gate tests were ported to the incremental API by name, with their reverify call counts pinned: `a4_partial_overlap_still_rejected_after_dedup` (0), `l_fix_rev1_a5_rejection_message_pins_stable_prefix_and_suffix` (2), `reverify_preexisting_untargeted_survives_and_fix_applies` (1), `reverify_new_untargeted_diagnostic_is_rejected` (2), `tier_b_unused_function_standalone_apply_succeeds` (1), `l_fix_rev1_output_delta_causes_rejection` (2). Four deprecated-only tests were retired because an incremental counterpart already existed: `l_fix_rev1_reverify_failure_rejects_fix`, `apply_fixes_rejection_reason_escapes_embedded_error_display` (T-REASON-1), `reverify_success_returns_fixed`, `pf005_unsorted_edits_rejected_in_apply_fixes`. `api_surface.rs` keeps a one-line retirement note where the F-API-3 pin was.

**Grepping for residue**: `git grep -nP '\bapply_fixes\b' -- crates` (the trailing `\b` already excludes `apply_fixes_incremental`); a lookahead form such as `apply_fixes\b(?!_incremental)` also matches `plan_and_apply_fixes` and can never come back empty. A single-line `#[(deprecated|expect(deprecated|…` regex cannot see rustfmt's multi-line `#[expect(` / `deprecated,` attribute — every historical site used that form — so scan attributes with a multi-line regex, and plant a positive control first.
