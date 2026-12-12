//! Facts walk: single-pass AST traversal building `AnalysisContext`.
//!
//! The facts walk visits the entry module's AST exactly ONCE, collecting all
//! information that rule functions will need (symbol tables, import maps, export
//! sets, etc.). Rules are then applied as plain functions over the completed
//! `AnalysisContext` — no second traversal required (AC-PERF-02).
//!
//! **Recursion bound**: the walk tracks nesting depth and returns a
//! `MdsError::ResourceLimit` when depth exceeds `MAX_NESTING_DEPTH` (AC-PERF-04).
//! This mirrors the parser's own depth limit to prevent stack overflow on
//! adversarially-crafted inputs.

use std::collections::HashSet;

use crate::ast::{
    Arg, Condition, DefineBlock, Expr, ForBlock, IfBlock, ImportDirective, IncludeDirective,
    Module, Node,
};
use crate::error::MdsError;
use crate::limits::MAX_NESTING_DEPTH;

// ── Fact types ─────────────────────────────────────────────────────────────────

/// Collected information about an import directive.
#[derive(Debug, Clone)]
pub struct ImportFact {
    /// Raw path string as written in source (not normalized).
    pub path: String,
    /// Import kind (module alias, page alias, merge or selective).
    pub kind: ImportKind,
    /// Alias name for `@import "path" as alias` forms.
    pub alias: Option<String>,
    /// Names for `@import { name1, name2 } from "path"` forms.
    pub names: Vec<String>,
    /// Byte offset of each name in `names` within the source file (Selective only).
    ///
    /// **AD-203-1 / PF-012:** parallel to `names`; always `Vec::new()` for Alias
    /// and Merge forms.  Used by the `unused-import` rule to anchor the diagnostic
    /// span at the unused name rather than at the `@import` keyword.
    pub name_offsets: Vec<usize>,
    /// Byte offset of the `@import` token in the source.
    pub offset: usize,
}

/// Import kind discriminant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportKind {
    /// `@import "path" as alias` of an MDS module.
    Alias,
    /// `@import "path" as alias` of an OKF page.
    PageAlias,
    /// `@import "path"` (merge — injects all exports + `prompt` into scope)
    Merge,
    /// `@import { name1, name2 } from "path"`
    Selective,
}

/// Collected information about an export directive.
#[derive(Debug, Clone)]
pub struct ExportFact {
    /// Export kind (Named / ReExport / Wildcard).
    pub kind: ExportKind,
    /// Exported name for Named/ReExport variants.
    pub name: Option<String>,
    /// Path for ReExport/Wildcard variants.
    pub path: Option<String>,
    /// Byte offset of the `@export` token in the source (D2 offsets).
    pub offset: usize,
}

/// Export kind discriminant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportKind {
    /// `@export name`
    Named,
    /// `@export name from "path"`
    ReExport,
    /// `@export * from "path"`
    Wildcard,
}

/// Collected information about a `@define` block.
#[derive(Debug, Clone)]
pub struct DefineFact {
    /// Function name.
    pub name: String,
    /// Byte offset of the `@define` token in the source.
    pub offset: usize,
    /// Byte offset of the `@end` token in the source (for fix span computation).
    pub end_offset: usize,
}

/// A frontmatter variable key fact with approximate source span.
#[derive(Debug, Clone)]
pub struct FmVarFact {
    /// The YAML key name.
    pub name: String,
    /// The kind of frontmatter name.
    pub kind: FmVarKind,
    /// Approximate byte offset in the source (from FM content + substring search).
    /// `None` when the key cannot be located via substring search.
    pub approx_offset: Option<usize>,
}

/// Discriminant for a frontmatter name fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FmVarKind {
    /// A top-level frontmatter key.
    Key,
    /// An entry name in the `data` mapping.
    DataEntry,
}

/// A URL data entry, as declared: the facts of the data rules. It holds no header
/// value.
#[derive(Debug, Clone)]
pub struct DataRequestFact {
    /// The entry name.
    pub name: String,
    /// The URL as declared starts with `http://`.
    pub plain_http: bool,
    /// The names of the headers whose value is literal text, in declaration order.
    pub literal_headers: Vec<String>,
    /// The origin of the literal URL, as text. `None` when the literal URL does not parse.
    pub origin: Option<String>,
    /// A header takes its value from a host secret.
    pub sends_secret: bool,
    /// The method is an effect method (any method but GET and HEAD).
    pub effect_method: bool,
    /// The root names of the references of the declaration, each once, in the order of
    /// their first use.
    pub ref_roots: Vec<String>,
    /// Approximate byte offset of the entry name in the source, as for [`FmVarFact`].
    pub approx_offset: Option<usize>,
}

/// A shadow variable pair: a name in an inner scope that shadows an outer-scope binding.
#[derive(Debug, Clone)]
pub struct ShadowPair {
    /// The shadowed variable name (same for inner and outer).
    pub name: String,
    /// Kind of the inner (shadowing) binding.
    pub inner_kind: ShadowKind,
    /// Kind of the outer (shadowed) binding.
    pub outer_kind: ShadowKind,
    /// Byte offset of the inner (shadowing) binding site.
    pub offset: usize,
}

/// Discriminant for what kind of binding is involved in a shadow relationship.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShadowKind {
    /// A frontmatter variable key.
    FmVar,
    /// An import alias (`@import "path" as alias`).
    ImportAlias,
    /// A `@for` loop variable.
    ForVar,
    /// A `@define` parameter.
    DefineParam,
    /// An entry name in the frontmatter `data` mapping.
    DataEntry,
}

// ── AnalysisContext ────────────────────────────────────────────────────────────

/// Pre-sized fact set built from a single AST traversal.
///
/// All fields are populated by `collect_facts`; rule functions read them
/// but never mutate them.
#[derive(Debug, Default)]
pub struct AnalysisContext {
    /// Whether the module has any explicit `@export` directives (affecting
    /// unused-function semantics — default-public modules export everything).
    pub has_explicit_exports: bool,

    /// Whether the module is a partial or @extends child (suppresses unused-* rules).
    pub is_partial_or_extends: bool,

    // ── Import/Export facts ───────────────────────────────────────────────────
    /// All import directives found in module body (top-level order).
    pub imports: Vec<ImportFact>,

    /// All export directives found in module body.
    pub exports: Vec<ExportFact>,

    // ── Define facts ─────────────────────────────────────────────────────────
    /// All `@define` blocks found in module body.
    pub defines: Vec<DefineFact>,

    // ── Frontmatter variable facts ────────────────────────────────────────────
    /// Frontmatter variable keys (excludes reserved keys: imports, type, extends,
    /// prompt, data), then the entry names of the `data` mapping.
    pub frontmatter_vars: Vec<FmVarFact>,

    /// The URL entries of the `data` mapping, in declaration order.
    pub data_requests: Vec<DataRequestFact>,

    // ── Usage tracking ────────────────────────────────────────────────────────
    /// Variable names referenced in body expressions
    /// (`Expr::Var`, `Expr::MemberAccess::object`, `Arg::Var`, `Arg::MemberAccess::object`).
    pub used_vars: HashSet<String>,

    /// Function names directly called
    /// (`Expr::Call::name`, `Arg::Call::name`).
    pub used_calls: HashSet<String>,

    /// Qualified call namespaces (`Expr::QualifiedCall::namespace`) — for alias usage.
    pub used_namespaces: HashSet<String>,

    /// @include alias names (`IncludeDirective::alias`) — for alias usage.
    pub used_include_aliases: HashSet<String>,

    // ── Shadow pairs ─────────────────────────────────────────────────────────
    /// Enumerated shadow variable pairs (for `shadow-variable` rule).
    pub shadow_pairs: Vec<ShadowPair>,
}

impl AnalysisContext {
    /// Use the check gate's resolved aliases, not the import path extension.
    pub(super) fn classify_page_aliases(&mut self, page_aliases: &HashSet<String>) {
        for import in &mut self.imports {
            if import
                .alias
                .as_deref()
                .is_some_and(|alias| page_aliases.contains(alias))
            {
                import.kind = ImportKind::PageAlias;
            }
        }
    }
}

// ── Walk scope (private) ───────────────────────────────────────────────────────

/// Threading state for shadow-variable pair detection during the facts walk.
struct WalkScope {
    /// Frontmatter variable names (available at all times).
    fm_keys: HashSet<String>,
    /// Data entry names (available at all times).
    data_entries: HashSet<String>,
    /// Import alias names (available at module level).
    import_aliases: HashSet<String>,
    /// Stack of active @for loop variable names (innermost last).
    for_var_stack: Vec<String>,
    /// Stack of key variables (key, _) in @for loops.
    for_key_stack: Vec<String>,
    /// Active @define parameter names (only while inside a @define body).
    define_params: HashSet<String>,
}

impl WalkScope {
    fn new() -> Self {
        WalkScope {
            fm_keys: HashSet::new(),
            data_entries: HashSet::new(),
            import_aliases: HashSet::new(),
            for_var_stack: Vec::new(),
            for_key_stack: Vec::new(),
            define_params: HashSet::new(),
        }
    }
}

// ── Facts walk ────────────────────────────────────────────────────────────────

/// Perform a single pre-sized traversal of `module.body`, collecting all facts
/// into an `AnalysisContext`.
///
/// `source` is the raw source string, used for frontmatter key span approximation.
///
/// Returns `Err(MdsError::ResourceLimit)` when the AST nesting exceeds
/// `MAX_NESTING_DEPTH` (defense against adversarially crafted inputs that would
/// exhaust the call stack in recursive rule implementations).
pub(super) fn collect_facts(
    module: &Module,
    is_partial_or_extends: bool,
    source: &str,
) -> Result<AnalysisContext, MdsError> {
    let mut ctx = AnalysisContext {
        is_partial_or_extends,
        ..Default::default()
    };

    // ── 1. Pre-collect frontmatter vars ─────────────────────────────────────
    if let Some(fm) = &module.frontmatter {
        collect_frontmatter_vars(fm, source, &mut ctx)?;
    }

    // ── 2. Build walk scope for shadow detection ─────────────────────────────
    let mut scope = WalkScope::new();
    for fv in &ctx.frontmatter_vars {
        let names = match fv.kind {
            FmVarKind::Key => &mut scope.fm_keys,
            FmVarKind::DataEntry => &mut scope.data_entries,
        };
        names.insert(fv.name.clone());
    }

    // ── 3. Pre-scan top-level imports into scope (for shadow detection of ForVar over ImportAlias)
    for node in &module.body {
        if let Node::Import(imp) = node {
            match imp {
                ImportDirective::Alias { alias, .. } => {
                    scope.import_aliases.insert(alias.clone());
                }
                ImportDirective::Merge { .. } | ImportDirective::Selective { .. } => {}
            }
        }
    }

    // ── 4. Main walk ─────────────────────────────────────────────────────────
    walk_nodes(&module.body, &mut ctx, &mut scope, 0)?;

    Ok(ctx)
}

// Reserved keys per Appendix A (unused-variable skip-set).
// SYNC POINT: audit `RESERVED_OUTPUT_KEYS` in lib.rs (stripper and proof),
// `RESERVED_MERGE_KEYS` in resolver/frontmatter.rs, `build_scope_from_frontmatter` in
// resolver/module_scope.rs, `is_scope_key` in data/resolve.rs and `RESERVED_NAMES` in data/decl.rs.
const RESERVED: &[&str] = &[
    "imports",
    "type",
    "extends",
    "prompt",
    "data",
    crate::lexer::INDENTED_DIRECTIVES,
];

/// Collect frontmatter variable keys from the raw YAML string.
///
/// Reserved keys are excluded.
/// Approximate source offsets are computed via substring search in `source`.
fn collect_frontmatter_vars(
    fm: &crate::ast::Frontmatter,
    source: &str,
    ctx: &mut AnalysisContext,
) -> Result<(), MdsError> {
    // Route through the bounded choke point (#162). A resource limit (size cap / node
    // budget) propagates so the lint pass fails closed on an amplification attack; a plain
    // YAML syntax error stays swallowed (lenient) — the resolver surfaces the diagnostic.
    let yaml = match crate::resolver::parse_frontmatter_yaml(&fm.raw) {
        Ok(v) => v,
        Err(e @ MdsError::ResourceLimit { .. }) => return Err(e),
        Err(_) => return Ok(()),
    };

    let mapping = match &yaml {
        serde_yaml_ng::Value::Mapping(m) => m,
        _ => return Ok(()),
    };

    // Find the byte offset of the frontmatter content in the source.
    // Frontmatter starts after the first `---\n` line.
    let fm_content_start = find_frontmatter_content_start(source);

    for (key, _) in mapping {
        let serde_yaml_ng::Value::String(key_str) = key else {
            continue;
        };
        if RESERVED.contains(&key_str.as_str()) {
            continue;
        }

        // Approximate offset: search for `key_str:` at start of a line in fm content.
        let approx_offset =
            fm_content_start.and_then(|start| find_yaml_key_in_source(source, start, key_str));

        ctx.frontmatter_vars.push(FmVarFact {
            name: key_str.clone(),
            kind: FmVarKind::Key,
            approx_offset,
        });
    }

    if let Some(data) = mapping.get("data") {
        // The `data:` key starts the search region, and the raw frontmatter ends it.
        let region = fm_content_start.and_then(|start| {
            let key = find_yaml_key_in_source(source, start, "data")?;
            Some((key, source.get(key..start.checked_add(fm.raw.len())?)?))
        });
        collect_data_entries(data, region, ctx);
    }

    Ok(())
}

/// Collect the entry names of the `data` mapping, and count each name that a
/// declaration references as a use. Read source only.
///
/// `region` is the frontmatter text from the `data:` key, with its source offset.
fn collect_data_entries(
    data: &serde_yaml_ng::Value,
    region: Option<(usize, &str)>,
    ctx: &mut AnalysisContext,
) {
    // The check gate reports declaration errors. The parse reads the bounded
    // frontmatter tree and does no I/O.
    let mut mem = crate::evaluator::budget::MemBudget::default();
    let Ok(entries) = crate::data::decl::parse_declarations(data, "", &mut mem) else {
        return;
    };
    for entry in entries {
        let approx_offset = region.and_then(|(start, text)| {
            find_data_entry_in_source(text, &entry.name).map(|offset| start + offset)
        });
        if let crate::data::decl::Source::Url(template) = &entry.source {
            // The declaration parser keeps at most `MAX_DATA_REFS_PER_ENTRY` references.
            let mut ref_roots: Vec<String> = Vec::new();
            for path in &template.refs {
                let root = path.split_once('.').map_or(path.as_str(), |(root, _)| root);
                if !ref_roots.iter().any(|known| known == root) {
                    ref_roots.push(root.to_owned());
                }
            }
            ctx.used_vars.extend(ref_roots.iter().cloned());
            ctx.data_requests.push(DataRequestFact {
                name: entry.name.clone(),
                plain_http: template.url.starts_with("http://"),
                literal_headers: template
                    .headers
                    .iter()
                    .filter(|header| header.value.is_literal_text())
                    .map(|header| header.name.clone())
                    .collect(),
                origin: crate::data::step::literal_origin(&template.url, &mut mem)
                    .ok()
                    .map(|origin| origin.to_string()),
                sends_secret: template.sends_secret(),
                effect_method: template.method.is_effect(),
                ref_roots,
                approx_offset,
            });
        }
        ctx.frontmatter_vars.push(FmVarFact {
            name: entry.name,
            kind: FmVarKind::DataEntry,
            approx_offset,
        });
    }
}

/// Find a data entry key in `region`, the frontmatter text from the `data:` key.
/// The key can be indented (block form) or follow `{` or `,` (flow form).
fn find_data_entry_in_source(region: &str, name: &str) -> Option<usize> {
    let search = format!("{name}:");
    region
        .match_indices(search.as_str())
        .find(|(at, _)| region[..*at].ends_with([' ', '\t', '{', ',']))
        .map(|(at, _)| at)
}

/// Find the byte offset where frontmatter YAML content starts in `source`.
///
/// Returns `Some(offset)` pointing to the first byte after the opening `---\n`,
/// or `None` if no frontmatter fence is found.
fn find_frontmatter_content_start(source: &str) -> Option<usize> {
    // The frontmatter opens with `---\n` (or `---\r\n`; handle both).
    let fence_end = source
        .find("---\n")
        .map(|p| p + 4)
        .or_else(|| source.find("---\r\n").map(|p| p + 5))?;
    Some(fence_end)
}

/// Search for a YAML key name at the start of a line in the frontmatter region.
///
/// Returns the byte offset in `source` of the key's first character, or `None`
/// if not found.
fn find_yaml_key_in_source(source: &str, fm_start: usize, key: &str) -> Option<usize> {
    if fm_start >= source.len() {
        return None;
    }
    let fm_region = &source[fm_start..];
    let search = format!("{key}:");
    // Look for `key:` at start of a line (either at the very start or after `\n`).
    let mut search_from = 0;
    loop {
        let rel = fm_region[search_from..].find(search.as_str())?;
        let abs_rel = search_from + rel;
        // Check it's at a line boundary.
        let at_line_start = abs_rel == 0 || fm_region.as_bytes().get(abs_rel - 1) == Some(&b'\n');
        if at_line_start {
            return Some(fm_start + abs_rel);
        }
        // Advance past the whole matched substring. `search` ends with an ASCII `:`,
        // so `abs_rel + search.len()` always lands on a UTF-8 char boundary — advancing
        // by a single byte would slice mid-character and panic when `key` (or the byte
        // before the next match) is multi-byte (e.g. a non-ASCII frontmatter key that
        // also appears inside an earlier quoted value).
        search_from = abs_rel + search.len();
        if search_from >= fm_region.len() {
            return None;
        }
    }
}

/// Recursive body walker — bounded by `MAX_NESTING_DEPTH`.
///
/// Populates `ctx` with import/export/define/usage facts and shadow pairs.
fn walk_nodes(
    nodes: &[Node],
    ctx: &mut AnalysisContext,
    scope: &mut WalkScope,
    depth: usize,
) -> Result<(), MdsError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(MdsError::resource_limit(format!(
            "template nesting exceeds maximum depth of {MAX_NESTING_DEPTH}"
        )));
    }

    for node in nodes {
        match node {
            // ── Import directive ─────────────────────────────────────────────
            Node::Import(imp) => {
                collect_import_fact(imp, ctx);
            }

            // ── Export directive ─────────────────────────────────────────────
            Node::Export(exp) => {
                ctx.has_explicit_exports = true;
                collect_export_fact(exp, ctx);
            }

            // ── Define block ─────────────────────────────────────────────────
            Node::Define(b) => {
                collect_define_fact(b, ctx, scope, depth)?;
            }

            // ── If block (recurse into all branches) ─────────────────────────
            Node::If(b) => {
                walk_if_block(b, ctx, scope, depth)?;
            }

            // ── For block ────────────────────────────────────────────────────
            Node::For(b) => {
                walk_for_block(b, ctx, scope, depth)?;
            }

            // ── Message block ─────────────────────────────────────────────────
            Node::Message(b) => {
                walk_nodes(&b.body, ctx, scope, depth + 1)?;
            }

            // ── Block (template inheritance placeholder) ──────────────────────
            Node::Block(b) => {
                walk_nodes(&b.body, ctx, scope, depth + 1)?;
            }

            // ── Interpolation ─────────────────────────────────────────────────
            Node::Interpolation(i) => {
                extract_expr_refs(&i.expr, ctx);
            }

            // ── Include directive ─────────────────────────────────────────────
            Node::Include(i) => {
                collect_include_ref(i, ctx);
            }

            // ── Leaf nodes (no children, no refs to collect here) ─────────────
            Node::Text(_) | Node::EscapedBrace { .. } => {}
        }
    }

    Ok(())
}

fn collect_import_fact(imp: &ImportDirective, ctx: &mut AnalysisContext) {
    match imp {
        ImportDirective::Alias {
            path,
            alias,
            offset,
        } => {
            ctx.imports.push(ImportFact {
                path: path.clone(),
                kind: ImportKind::Alias,
                alias: Some(alias.clone()),
                names: vec![],
                name_offsets: vec![],
                offset: *offset,
            });
        }
        ImportDirective::Merge { path, offset } => {
            ctx.imports.push(ImportFact {
                path: path.clone(),
                kind: ImportKind::Merge,
                alias: None,
                names: vec![],
                name_offsets: vec![],
                offset: *offset,
            });
        }
        ImportDirective::Selective {
            names,
            path,
            offset,
            name_offsets,
        } => {
            ctx.imports.push(ImportFact {
                path: path.clone(),
                kind: ImportKind::Selective,
                alias: None,
                names: names.clone(),
                // AD-203-1: thread per-name offsets through to the rule so the
                // unused-import diagnostic can anchor at the name, not @import.
                name_offsets: name_offsets.clone(),
                offset: *offset,
            });
        }
    }
}

fn collect_export_fact(exp: &crate::ast::ExportDirective, ctx: &mut AnalysisContext) {
    use crate::ast::ExportDirective;
    match exp {
        ExportDirective::Named { name, offset } => {
            ctx.exports.push(ExportFact {
                kind: ExportKind::Named,
                name: Some(name.clone()),
                path: None,
                offset: *offset,
            });
        }
        ExportDirective::ReExport { name, path, offset } => {
            ctx.exports.push(ExportFact {
                kind: ExportKind::ReExport,
                name: Some(name.clone()),
                path: Some(path.clone()),
                offset: *offset,
            });
        }
        ExportDirective::Wildcard { path, offset } => {
            ctx.exports.push(ExportFact {
                kind: ExportKind::Wildcard,
                name: None,
                path: Some(path.clone()),
                offset: *offset,
            });
        }
    }
}

fn collect_define_fact(
    b: &DefineBlock,
    ctx: &mut AnalysisContext,
    scope: &mut WalkScope,
    depth: usize,
) -> Result<(), MdsError> {
    let param_names: Vec<String> = b.params.iter().map(|p| p.name.clone()).collect();

    ctx.defines.push(DefineFact {
        name: b.name.clone(),
        offset: b.offset,
        end_offset: b.end_offset,
    });

    // Shadow detection: @define params over FM keys, data entries or @for vars.
    for pname in &param_names {
        if scope.fm_keys.contains(pname) {
            ctx.shadow_pairs.push(ShadowPair {
                name: pname.clone(),
                inner_kind: ShadowKind::DefineParam,
                outer_kind: ShadowKind::FmVar,
                offset: b.offset,
            });
        }
        if scope.data_entries.contains(pname) {
            ctx.shadow_pairs.push(ShadowPair {
                name: pname.clone(),
                inner_kind: ShadowKind::DefineParam,
                outer_kind: ShadowKind::DataEntry,
                offset: b.offset,
            });
        }
        if scope.for_var_stack.contains(pname) || scope.for_key_stack.contains(pname) {
            ctx.shadow_pairs.push(ShadowPair {
                name: pname.clone(),
                inner_kind: ShadowKind::DefineParam,
                outer_kind: ShadowKind::ForVar,
                offset: b.offset,
            });
        }
    }

    // Recurse into @define body with params in scope.
    let old_params = std::mem::replace(&mut scope.define_params, param_names.into_iter().collect());
    walk_nodes(&b.body, ctx, scope, depth + 1)?;
    scope.define_params = old_params;

    Ok(())
}

fn walk_if_block(
    b: &IfBlock,
    ctx: &mut AnalysisContext,
    scope: &mut WalkScope,
    depth: usize,
) -> Result<(), MdsError> {
    extract_condition_refs(&b.condition, ctx);
    walk_nodes(&b.then_body, ctx, scope, depth + 1)?;
    for branch in &b.elseif_branches {
        extract_condition_refs(&branch.condition, ctx);
        walk_nodes(&branch.body, ctx, scope, depth + 1)?;
    }
    if let Some(else_body) = &b.else_body {
        walk_nodes(else_body, ctx, scope, depth + 1)?;
    }
    Ok(())
}

fn walk_for_block(
    b: &ForBlock,
    ctx: &mut AnalysisContext,
    scope: &mut WalkScope,
    depth: usize,
) -> Result<(), MdsError> {
    // Extract iterable expression refs.
    extract_expr_refs(&b.iterable, ctx);

    // Shadow detection: @for var over FM key, import alias, or outer @for var.
    check_for_var_shadow(&b.var, b.offset, scope, ctx);
    if let Some(kv) = &b.key_var {
        check_for_var_shadow(kv, b.offset, scope, ctx);
    }

    // Push @for vars onto scope stack for nested shadow detection.
    scope.for_var_stack.push(b.var.clone());
    if let Some(kv) = &b.key_var {
        scope.for_key_stack.push(kv.clone());
    }

    walk_nodes(&b.body, ctx, scope, depth + 1)?;

    scope.for_var_stack.pop();
    if b.key_var.is_some() {
        scope.for_key_stack.pop();
    }

    Ok(())
}

/// Check whether a @for loop variable shadows something in scope, and record the pair.
fn check_for_var_shadow(var: &str, offset: usize, scope: &WalkScope, ctx: &mut AnalysisContext) {
    if scope.fm_keys.contains(var) {
        ctx.shadow_pairs.push(ShadowPair {
            name: var.to_string(),
            inner_kind: ShadowKind::ForVar,
            outer_kind: ShadowKind::FmVar,
            offset,
        });
    } else if scope.data_entries.contains(var) {
        ctx.shadow_pairs.push(ShadowPair {
            name: var.to_string(),
            inner_kind: ShadowKind::ForVar,
            outer_kind: ShadowKind::DataEntry,
            offset,
        });
    } else if scope.import_aliases.contains(var) {
        ctx.shadow_pairs.push(ShadowPair {
            name: var.to_string(),
            inner_kind: ShadowKind::ForVar,
            outer_kind: ShadowKind::ImportAlias,
            offset,
        });
    } else if scope.for_var_stack.iter().any(|v| v == var)
        || scope.for_key_stack.iter().any(|v| v == var)
    {
        ctx.shadow_pairs.push(ShadowPair {
            name: var.to_string(),
            inner_kind: ShadowKind::ForVar,
            outer_kind: ShadowKind::ForVar,
            offset,
        });
    }
}

fn collect_include_ref(i: &IncludeDirective, ctx: &mut AnalysisContext) {
    ctx.used_include_aliases.insert(i.alias.clone());
}

// ── Expression reference extraction ──────────────────────────────────────────

/// Extract variable and function call references from an expression.
fn extract_expr_refs(expr: &Expr, ctx: &mut AnalysisContext) {
    match expr {
        Expr::Var(name) => {
            ctx.used_vars.insert(name.clone());
        }
        Expr::MemberAccess { object, .. } => {
            ctx.used_vars.insert(object.clone());
        }
        Expr::Call { name, args } => {
            ctx.used_calls.insert(name.clone());
            for arg in args {
                extract_arg_refs(arg, ctx);
            }
        }
        Expr::QualifiedCall {
            namespace, args, ..
        } => {
            ctx.used_namespaces.insert(namespace.clone());
            for arg in args {
                extract_arg_refs(arg, ctx);
            }
        }
        Expr::StringLiteral(_)
        | Expr::NumberLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NullLiteral => {}
    }
}

/// Extract variable and function call references from a function argument.
fn extract_arg_refs(arg: &Arg, ctx: &mut AnalysisContext) {
    match arg {
        Arg::Var(name) => {
            ctx.used_vars.insert(name.clone());
        }
        Arg::MemberAccess { object, .. } => {
            ctx.used_vars.insert(object.clone());
        }
        Arg::Call { name, args } => {
            ctx.used_calls.insert(name.clone());
            for a in args {
                extract_arg_refs(a, ctx);
            }
        }
        Arg::StringLiteral(_)
        | Arg::NumberLiteral(_)
        | Arg::BooleanLiteral(_)
        | Arg::NullLiteral => {}
    }
}

/// Extract variable and function call references from a condition.
fn extract_condition_refs(cond: &Condition, ctx: &mut AnalysisContext) {
    match cond {
        Condition::Truthy(expr) | Condition::Not(expr) => extract_expr_refs(expr, ctx),
        Condition::Eq(l, r) | Condition::NotEq(l, r) => {
            extract_expr_refs(l, ctx);
            extract_expr_refs(r, ctx);
        }
        Condition::And(conds) | Condition::Or(conds) => {
            for c in conds {
                extract_condition_refs(c, ctx);
            }
        }
    }
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::tokenize;
    use crate::parser::parse_with_ctx;

    fn parse(src: &str) -> Module {
        let tokens = tokenize(src, "test.mds").unwrap();
        parse_with_ctx(&tokens, "", src).unwrap()
    }

    fn facts(src: &str) -> AnalysisContext {
        let module = parse(src);
        let is_partial = crate::lint::is_partial_by_name("test.mds");
        let is_extends = module.extends.is_some();
        collect_facts(&module, is_partial || is_extends, src).unwrap()
    }

    #[test]
    fn collect_facts_empty_module() {
        let module = parse("Hello!\n");
        let ctx = collect_facts(&module, false, "Hello!\n").unwrap();
        assert!(!ctx.has_explicit_exports);
        assert!(!ctx.is_partial_or_extends);
        assert!(ctx.imports.is_empty());
        assert!(ctx.exports.is_empty());
    }

    #[test]
    fn collect_facts_detects_explicit_exports() {
        let src = "@define greet():\nhello\n@end\n@export greet\n";
        let module = parse(src);
        let ctx = collect_facts(&module, false, src).unwrap();
        assert!(ctx.has_explicit_exports, "should detect @export directive");
        assert_eq!(ctx.exports.len(), 1);
        assert_eq!(ctx.exports[0].name.as_deref(), Some("greet"));
    }

    #[test]
    fn collect_facts_partial_flag_propagated() {
        let module = parse("Hello!\n");
        let ctx = collect_facts(&module, true, "Hello!\n").unwrap();
        assert!(ctx.is_partial_or_extends);
    }

    // ── Frontmatter YAML bounds propagation (#162) ──────────────────────────

    fn fm_doc(body: &str) -> String {
        format!("---\n{body}---\nHi\n")
    }

    /// An alias-fan-out bomb whose materialised tree (400 * 1001 nodes) far exceeds the
    /// frontmatter node budget.
    fn alias_bomb_fm() -> String {
        let xs = vec!["x"; 1000].join(", ");
        let refs = vec!["*a"; 400].join(", ");
        format!("a: &a [{xs}]\nb: [{refs}]\n")
    }

    /// Non-vacuity (checked FIRST): the collector really extracts frontmatter var names,
    /// so the swallow tests below are not passing on an empty scan.
    #[test]
    fn collect_facts_frontmatter_vars_non_vacuous() {
        let src = fm_doc("name: x\n");
        let module = parse(&src);
        let ctx = collect_facts(&module, false, &src).unwrap();
        assert!(
            ctx.frontmatter_vars.iter().any(|f| f.name == "name"),
            "expected `name` frontmatter var, got {:?}",
            ctx.frontmatter_vars
        );
    }

    /// A plain YAML syntax error stays swallowed (lenient): no vars, no error — the
    /// resolver surfaces the real diagnostic.
    #[test]
    fn collect_facts_swallows_syntax_error() {
        let src = fm_doc("a: [\n");
        let module = parse(&src);
        let ctx = collect_facts(&module, false, &src).unwrap();
        assert!(
            ctx.frontmatter_vars.is_empty(),
            "malformed frontmatter must yield no vars and no error"
        );
    }

    /// A resource-limit error (node budget) is NOT swallowed — it propagates so the lint
    /// pass fails closed on an amplification attack.
    #[test]
    fn collect_facts_propagates_resource_limit() {
        let src = fm_doc(&alias_bomb_fm());
        let module = parse(&src);
        let r = collect_facts(&module, false, &src);
        assert!(
            matches!(r, Err(MdsError::ResourceLimit { .. })),
            "alias bomb must propagate a resource limit, got {r:?}"
        );
    }

    /// AC-PERF-04: Nesting deeper than MAX_NESTING_DEPTH (64) returns ResourceLimit.
    #[test]
    fn collect_facts_depth_limit_enforced() {
        use crate::ast::{Condition, Expr, IfBlock, Module, Node, TextNode};

        let depth = MAX_NESTING_DEPTH + 1;
        let mut inner: Vec<Node> = vec![Node::Text(TextNode {
            text: "deep\n".to_string(),
            offset: 0,
        })];
        for _ in 0..depth {
            inner = vec![Node::If(IfBlock {
                condition: Condition::Truthy(Expr::Var("x".to_string())),
                then_body: inner,
                elseif_branches: vec![],
                else_body: None,
                offset: 0,
                else_offset: None,
                end_offset: 0,
            })];
        }
        let module = Module {
            frontmatter: None,
            extends: None,
            body: inner,
        };

        let result = collect_facts(&module, false, "");
        assert!(
            result.is_err(),
            "nesting depth {depth} should exceed MAX_NESTING_DEPTH={MAX_NESTING_DEPTH}"
        );
        let err = result.unwrap_err();
        assert!(
            err.to_string().contains("nesting"),
            "error should mention nesting, got: {err}"
        );
    }

    // ── Import/export collection ──────────────────────────────────────────────

    #[test]
    fn collects_alias_import() {
        let src = "@import \"./utils.mds\" as utils\n";
        let ctx = facts(src);
        assert_eq!(ctx.imports.len(), 1);
        assert_eq!(ctx.imports[0].kind, ImportKind::Alias);
        assert_eq!(ctx.imports[0].alias.as_deref(), Some("utils"));
        assert_eq!(ctx.imports[0].path, "./utils.mds");
    }

    #[test]
    fn collects_merge_import() {
        let src = "@import \"./utils.mds\"\n";
        let ctx = facts(src);
        assert_eq!(ctx.imports.len(), 1);
        assert_eq!(ctx.imports[0].kind, ImportKind::Merge);
        assert!(ctx.imports[0].alias.is_none());
    }

    #[test]
    fn collects_selective_import() {
        let src = "@import { greet, farewell } from \"./utils.mds\"\n";
        let ctx = facts(src);
        assert_eq!(ctx.imports.len(), 1);
        assert_eq!(ctx.imports[0].kind, ImportKind::Selective);
        assert_eq!(ctx.imports[0].names, vec!["greet", "farewell"]);
    }

    #[test]
    fn collects_define_facts() {
        let src = "@define greet(name, suffix):\nhello {name}{suffix}\n@end\n";
        let ctx = facts(src);
        assert_eq!(ctx.defines.len(), 1);
        assert_eq!(ctx.defines[0].name, "greet");
    }

    #[test]
    fn collects_var_uses_from_interpolation() {
        let src = "{{name}}\n";
        let ctx = facts(src);
        assert!(
            ctx.used_vars.contains("name"),
            "should collect Expr::Var ref"
        );
    }

    #[test]
    fn collects_call_from_interpolation() {
        let src = "{{greet(\"world\")}}\n";
        let ctx = facts(src);
        assert!(ctx.used_calls.contains("greet"), "should collect Call ref");
    }

    #[test]
    fn collects_namespace_from_qualified_call() {
        let src = "@import \"./lib.mds\" as lib\n{{lib.greet(\"world\")}}\n";
        let ctx = facts(src);
        assert!(
            ctx.used_namespaces.contains("lib"),
            "should collect QualifiedCall namespace"
        );
    }

    #[test]
    fn collects_var_uses_from_condition() {
        let src = "@if role == \"admin\":\nhello\n@end\n";
        let ctx = facts(src);
        assert!(
            ctx.used_vars.contains("role"),
            "should collect var ref from condition"
        );
    }

    #[test]
    fn collects_var_uses_from_for_iterable() {
        let src = "@define greet(items):\n@for item in items:\n{{item}}\n@end\n@end\n";
        let ctx = facts(src);
        // `items` is referenced as @for iterable
        assert!(
            ctx.used_vars.contains("items"),
            "should collect @for iterable as var use"
        );
    }

    #[test]
    fn collects_include_aliases() {
        let src = "@import \"./lib.mds\" as lib\n@include lib\n";
        let ctx = facts(src);
        assert!(
            ctx.used_include_aliases.contains("lib"),
            "should collect @include alias"
        );
    }

    // ── Shadow pair detection ─────────────────────────────────────────────────

    #[test]
    fn detects_for_var_shadowing_fm_key() {
        let src = "---\nname: World\n---\n@for name in items:\n{{name}}\n@end\n";
        let ctx = facts(src);
        let shadow = ctx.shadow_pairs.iter().find(|p| {
            p.name == "name"
                && p.inner_kind == ShadowKind::ForVar
                && p.outer_kind == ShadowKind::FmVar
        });
        assert!(shadow.is_some(), "should detect @for var shadowing FM key");
    }

    #[test]
    fn detects_define_param_shadowing_fm_key() {
        let src = "---\nuser: Alice\n---\n@define greet(user):\nhello {{user}}\n@end\n";
        let ctx = facts(src);
        let shadow = ctx.shadow_pairs.iter().find(|p| {
            p.name == "user"
                && p.inner_kind == ShadowKind::DefineParam
                && p.outer_kind == ShadowKind::FmVar
        });
        assert!(
            shadow.is_some(),
            "should detect @define param shadowing FM key"
        );
    }

    // ── Frontmatter var collection ────────────────────────────────────────────

    #[test]
    fn collects_frontmatter_vars_excludes_reserved() {
        let src = "---\nname: World\ntype: mds\nimports: []\nextends: base\nprompt: hi\ndata: {}\n---\nHello!\n";
        let ctx = facts(src);
        assert!(
            ctx.frontmatter_vars.iter().any(|v| v.name == "name"),
            "should collect 'name' var"
        );
        for reserved in &["type", "imports", "extends", "prompt", "data"] {
            assert!(
                !ctx.frontmatter_vars.iter().any(|v| &v.name == reserved),
                "should exclude reserved key '{reserved}'"
            );
        }
    }

    /// A reserved output key is never an unused-variable fact, so a new reserved
    /// key cannot become a lint finding.
    #[test]
    fn lint_reserves_every_reserved_output_key() {
        for key in crate::RESERVED_OUTPUT_KEYS {
            assert!(
                RESERVED.contains(&key.name),
                "`{}` must be reserved in the lint",
                key.name,
            );
        }
    }

    #[test]
    fn indented_directives_is_not_a_frontmatter_variable_fact() {
        let ctx = facts("---\nindented-directives: true\nname: World\n---\nHello!\n");
        let names: Vec<_> = ctx
            .frontmatter_vars
            .iter()
            .map(|var| var.name.as_str())
            .collect();
        assert_eq!(names, ["name"]);
    }

    #[test]
    fn data_entries_are_facts_of_their_own_kind_with_key_offsets() {
        for src in [
            "---\nname: World\ndata:\n  first: ./a.yml\n  settings: ./b.yml\n---\nHello!\n",
            "---\nname: World\ndata: {first: ./a.yml, settings: ./b.yml}\n---\nHello!\n",
        ] {
            let ctx = facts(src);
            let names: Vec<_> = ctx
                .frontmatter_vars
                .iter()
                .map(|var| (var.name.as_str(), var.kind))
                .collect();
            assert_eq!(
                names,
                [
                    ("name", FmVarKind::Key),
                    ("first", FmVarKind::DataEntry),
                    ("settings", FmVarKind::DataEntry),
                ],
                "{src}"
            );
            let offset = ctx.frontmatter_vars[2].approx_offset.expect("key offset");
            assert_eq!(
                &src[offset..offset + "settings:".len()],
                "settings:",
                "{src}"
            );
        }
    }

    #[test]
    fn a_collection_is_a_data_entry_fact_but_not_a_request_fact() {
        let src = "---\ndata:\n  rules:\n    pages: ./knowledge/rules\n    root: ./knowledge\n---\nHello!\n";
        let ctx = facts(src);
        assert_eq!(ctx.frontmatter_vars.len(), 1);
        let entry = &ctx.frontmatter_vars[0];
        assert_eq!(entry.name, "rules");
        assert_eq!(entry.kind, FmVarKind::DataEntry);
        assert_eq!(entry.approx_offset, src.find("rules:"));
        assert!(ctx.data_requests.is_empty());
    }

    #[test]
    fn a_define_param_named_like_a_data_entry_is_a_shadow_pair() {
        let pair = |param: &str| {
            let src = format!("---\ndata: {{user: ./a.yml}}\n---\n@define greet({param}):\n{{{{{param}}}}}\n@end\n");
            facts(&src).shadow_pairs.into_iter().any(|p| {
                p.name == param
                    && p.inner_kind == ShadowKind::DefineParam
                    && p.outer_kind == ShadowKind::DataEntry
            })
        };
        assert!(!pair("other"));
        assert!(pair("user"));
    }

    /// Regression: a non-ASCII frontmatter key that ALSO appears inside an earlier
    /// quoted value must not panic the key-offset search. The old `abs_rel + 1`
    /// advance sliced mid-character (`byte index N is not a char boundary`).
    #[test]
    fn non_ascii_frontmatter_key_does_not_panic() {
        let src = "---\nintro: \"say évar: now\"\névar: 1\n---\nHello\n";
        // Must not panic during the facts walk.
        let ctx = facts(src);
        assert!(
            ctx.frontmatter_vars.iter().any(|v| v.name == "évar"),
            "should collect the non-ASCII frontmatter key without panicking"
        );
    }
}
