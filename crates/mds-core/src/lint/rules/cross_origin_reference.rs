//! Rule: `cross-origin-reference`
//!
//! **Severity**: Warn (default) | **Tier**: C (never auto-fixed)
//!
//! A URL data entry (spec §4.12) with a secret header or an effect method (any method
//! but GET and HEAD) uses a value that does not come from its own origin: a reference
//! root names a URL entry of the module with another literal origin, or a name that is
//! not a frontmatter key or an entry of the module (a runtime value). The strict origin
//! option of a host refuses the same references in a step compile.
//!
//! The rule reads the declarations only and never sends a request. It reads direct
//! references only: a value that passes through an entry of the same origin is not
//! traced. It can not tell a runtime variable from a name that the host never sets, so
//! it reports both as a runtime value. Its message names the entries and the variables,
//! never a value.

use crate::ast::Module;
use crate::error::SerializedSpan;
use crate::lint::config::LintConfig;
use crate::lint::diagnostic::{LintDiagnostic, LintResultBuilder, Severity};
use crate::lint::facts::{AnalysisContext, DataRequestFact};

pub(crate) const RULE: &str = "cross-origin-reference";

/// Check the URL data entries with a secret header or an effect method for a value of
/// another origin or a runtime value.
pub(crate) fn check(
    _module: &Module,
    ctx: &AnalysisContext,
    filename: &str,
    config: &LintConfig,
    builder: &mut LintResultBuilder,
) {
    let severity = config.severity_for(RULE).copied().unwrap_or(Severity::Warn);
    if severity == Severity::Off {
        return;
    }
    for request in ctx
        .data_requests
        .iter()
        .filter(|request| request.sends_secret || request.effect_method)
    {
        for root in &request.ref_roots {
            let Some(source) = foreign_source(ctx, request, root) else {
                continue;
            };
            let pushed = builder.push(LintDiagnostic {
                rule: RULE.to_string(),
                severity,
                message: format!(
                    "Data entry '{}' sends a secret or an effect method and uses '{root}', {source}.",
                    request.name
                ),
                help: Some(
                    "Take the value from the same origin, or check it in the host.".to_string(),
                ),
                span: request.approx_offset.map(|offset| SerializedSpan {
                    offset,
                    length: request.name.len(),
                    line: None,
                    column: None,
                }),
                file: Some(filename.to_string()),
                fix_removals: None,
                fix_edits: None,
            });
            if !pushed {
                return;
            }
        }
    }
}

/// The source of the reference root `root` of `request` when the rule reports it: a URL
/// entry of the module whose literal origin is another origin (or does not parse), or a
/// name that is not a frontmatter key or an entry of the module.
fn foreign_source(
    ctx: &AnalysisContext,
    request: &DataRequestFact,
    root: &str,
) -> Option<&'static str> {
    if let Some(entry) = ctx.data_requests.iter().find(|entry| entry.name == root) {
        let same = entry.origin.is_some() && entry.origin == request.origin;
        return (!same).then_some("a value from another origin");
    }
    let declared = ctx.frontmatter_vars.iter().any(|name| name.name == root);
    (!declared).then_some("a runtime value")
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::tokenize;
    use crate::lint::facts::collect_facts;
    use crate::parser::parse_with_ctx;

    /// The facts and the diagnostics of `src` with `config`.
    fn lint_with(src: &str, config: &LintConfig) -> (AnalysisContext, Vec<LintDiagnostic>) {
        let tokens = tokenize(src, "test.mds").unwrap();
        let module = parse_with_ctx(&tokens, "test.mds", src).unwrap();
        let ctx = collect_facts(&module, false, src).unwrap();
        let mut builder = LintResultBuilder::new();
        check(&module, &ctx, "test.mds", config, &mut builder);
        (ctx, builder.build(false).diagnostics)
    }

    /// A module with the frontmatter lines `extra` and the data entries `entries`.
    fn module(extra: &str, entries: &str) -> String {
        format!("---\n{extra}data:\n{entries}---\n{{{{b}}}}\n")
    }

    /// The URL entry `a` on `https://a.example`.
    const A: &str = "  a: https://a.example/a\n";

    /// TP-140 (lint part): each edge of a secret or effect request gives a warning that
    /// names the entry and the reference root, on the entry name: a URL entry of another
    /// origin and a runtime value, for a secret header and for each effect method. A
    /// literal value in the request shows in no diagnostic, checked first.
    #[test]
    fn each_cross_origin_edge_warns() {
        let other = "Data entry 'b' sends a secret or an effect method and uses 'a', a value from another origin.";
        let runtime =
            "Data entry 'b' sends a secret or an effect method and uses 'x', a runtime value.";
        let rows = [
            ("DELETE", "{url: 'https://b.example/{{a.id}}', method: DELETE}", vec![other]),
            ("POST", "{url: 'https://b.example/{{x}}', method: POST}", vec![runtime]),
            ("PUT", "{url: 'https://b.example/{{a.id}}/{{x}}/{{a.n}}', method: PUT}", vec![other, runtime]),
            ("PATCH", "{url: 'https://b.example/{{x}}', method: PATCH}", vec![runtime]),
            ("OPTIONS", "{url: 'https://b.example/{{a.id}}', method: OPTIONS}", vec![other]),
            (
                "secret",
                "{url: 'https://b.example/{{a.id}}', headers: {X-Api-Key: {secret: KEY, prefix: ''}, X-Trace: planted-value}}",
                vec![other],
            ),
            (
                "body",
                "{url: 'https://b.example/w', method: POST, body: {note: planted-value, n: '{{x}}'}}",
                vec![runtime],
            ),
        ];
        for (label, b, expected) in rows {
            let src = module("", &format!("{A}  b: {b}\n"));
            let (ctx, diagnostics) = lint_with(&src, &LintConfig::default());
            assert!(
                !format!("{diagnostics:?}").contains("planted-value"),
                "{label}: no diagnostic may show a value"
            );
            assert_eq!(ctx.data_requests.len(), 2, "{label}: both entries parse");
            let messages: Vec<&str> = diagnostics.iter().map(|d| d.message.as_str()).collect();
            assert_eq!(messages, expected, "{label}: the messages");
            for diagnostic in &diagnostics {
                assert_eq!(diagnostic.rule, RULE, "{label}: the rule");
                assert_eq!(diagnostic.severity, Severity::Warn, "{label}: the severity");
                assert_eq!(
                    diagnostic.help.as_deref(),
                    Some("Take the value from the same origin, or check it in the host."),
                    "{label}: the help"
                );
                assert!(diagnostic.fix_edits.is_none() && diagnostic.fix_removals.is_none());
                let span = diagnostic.span.as_ref().expect("a span on the entry");
                assert!(
                    src.get(span.offset..span.offset + span.length) == Some("b"),
                    "{label}: the span must cover the entry name"
                );
            }
        }
    }

    /// Controls: the same edges in the same-origin form, from a frontmatter key, from a
    /// local data entry, and in a GET entry with no secret header give no diagnostic. A
    /// port that is the default port of the scheme is the same origin.
    #[test]
    fn the_same_origin_form_and_a_plain_request_give_no_diagnostic() {
        let rows = [
            ("same origin", "", "  a: https://b.example/a\n  b: {url: 'https://b.example/{{a.id}}', method: DELETE}\n"),
            ("default port", "", "  a: https://b.example:443/a\n  b: {url: 'https://b.example/{{a.id}}', method: DELETE}\n"),
            ("frontmatter", "x: v1\n", "  a: https://a.example/a\n  b: {url: 'https://b.example/{{x}}', method: POST}\n"),
            ("local data", "", "  a: ./a.json\n  b: {url: 'https://b.example/{{a.id}}', method: POST}\n"),
            ("plain GET", "", "  a: https://a.example/a\n  b: 'https://b.example/{{a.id}}/{{x}}'\n"),
        ];
        for (label, extra, entries) in rows {
            let src = module(extra, entries);
            let (ctx, diagnostics) = lint_with(&src, &LintConfig::default());
            assert!(
                ctx.data_requests.iter().any(|request| request.name == "b"),
                "{label}: the entry b must parse"
            );
            assert!(diagnostics.is_empty(), "{label}: {diagnostics:?}");
        }
    }

    /// The severity can be raised or turned off.
    #[test]
    fn the_severity_follows_the_config() {
        let src = module(
            "",
            &format!("{A}  b: {{url: 'https://b.example/{{{{a.id}}}}', method: DELETE}}\n"),
        );
        for (severity, count) in [(Severity::Error, 1), (Severity::Off, 0)] {
            let config = LintConfig::from_rules_checked([(RULE.to_string(), severity)].into()).0;
            let (_, diagnostics) = lint_with(&src, &config);
            assert_eq!(diagnostics.len(), count, "{severity:?}");
            assert!(diagnostics.iter().all(|d| d.severity == severity));
        }
    }
}
