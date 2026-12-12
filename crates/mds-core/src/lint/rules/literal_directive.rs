//! Report conditional and comment-like lines that stay literal.

use crate::error::SerializedSpan;
use crate::lexer::{is_invisible_comment_prefix_char, Token};
use crate::lint::config::LintConfig;
use crate::lint::diagnostic::{LintDiagnostic, LintResultBuilder, Severity};

pub(crate) const RULE: &str = "literal-directive";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Conditional {
    If,
    Branch,
    End,
}

/// Match the directive shape, not the condition expression.
fn conditional(line: &str) -> Option<Conditional> {
    let line = line
        .trim_start_matches([' ', '\t'])
        .trim_end_matches([' ', '\t', '\r']);
    match line {
        "@else:" => Some(Conditional::Branch),
        "@end" => Some(Conditional::End),
        _ => {
            let head = line.strip_suffix(':')?;
            for (prefix, kind) in [("@if ", Conditional::If), ("@elseif ", Conditional::Branch)] {
                if head
                    .strip_prefix(prefix)
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    return Some(kind);
                }
            }
            None
        }
    }
}

/// Text tokens can start or end within a line. Only use whole source lines.
fn complete_lines<'a>(
    text: &'a str,
    base: usize,
    source: &str,
) -> impl Iterator<Item = (usize, &'a str)> {
    let first_at_start = base == 0 || source.get(base - 1..base) == Some("\n");
    let source_len = source.len();
    let mut offset = base;
    text.split_inclusive('\n').filter_map(move |line| {
        let start = offset;
        offset += line.len();
        if (first_at_start || start != base) && (line.ends_with('\n') || offset == source_len) {
            Some((start, line.trim_end_matches(['\r', '\n'])))
        } else {
            None
        }
    })
}

fn is_marked_opener(opener: &str, offset: usize, source: &str) -> bool {
    // A marked opener stops before its marker or the blanks before it.
    // An unmarked opener stops at a line break, since it has a closer.
    !matches!(
        source.as_bytes().get(offset + opener.len()),
        Some(b'\r' | b'\n')
    )
}

fn is_mds_labelled(opener: &str) -> bool {
    let fence = opener.trim_start_matches([' ', '\t', '>']);
    let Some(delimiter) = fence.chars().next() else {
        return false;
    };
    let info = fence.trim_start_matches(delimiter);
    info.split([' ', '\t']).find(|word| !word.is_empty()) == Some("mds")
}

/// Emit all conditional lines only if the same fence has an `@if` before an `@end`.
fn check_fence(
    text: &str,
    base: usize,
    source: &str,
    report: &mut impl FnMut(usize, &str) -> bool,
) -> bool {
    let candidates = || {
        complete_lines(text, base, source)
            .filter_map(|(offset, line)| conditional(line).map(|kind| (offset, line, kind)))
    };
    let has_pair = candidates()
        .skip_while(|(_, _, kind)| *kind != Conditional::If)
        .any(|(_, _, kind)| kind == Conditional::End);
    !has_pair || candidates().all(|(offset, line, _)| report(offset, line))
}

const COMMENT_MESSAGE: &str = "This comment-like line is literal text.";
const COMMENT_HELP: &str = "Start `@#` at column 0 outside code fences to write a comment.";

#[derive(Clone, Copy)]
enum Finding {
    Conditional,
    Comment,
}

#[derive(Default)]
struct CommentCursor {
    last_line_end: usize,
    #[cfg(test)]
    steps: usize,
    #[cfg(test)]
    line_bound_bytes: usize,
}

impl CommentCursor {
    /// Visit each character once. Search for line bounds only for a new finding.
    fn scan(
        &mut self,
        text: &str,
        base: usize,
        source: &str,
        report: &mut impl FnMut(usize, usize) -> bool,
    ) -> bool {
        let mut prefix =
            base == 0 || matches!(source.as_bytes().get(base - 1), Some(b'\r' | b'\n'));
        for (local, ch) in text.char_indices() {
            #[cfg(test)]
            {
                self.steps += 1;
            }
            match ch {
                '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}' => prefix = true,
                ' ' | '\t' | '>' => (),
                '@' if prefix && text.as_bytes().get(local + 1) == Some(&b'#') => {
                    prefix = false;
                    let offset = base + local;
                    if offset < self.last_line_end {
                        continue;
                    }
                    let previous_lf = source[..offset].rfind('\n');
                    let next_lf = source[offset..].find('\n');
                    #[cfg(test)]
                    {
                        // Count each search through its match or the end of its slice.
                        self.line_bound_bytes += previous_lf.map_or(offset, |i| offset - i)
                            + next_lf.map_or(source.len() - offset, |i| i + 1);
                    }
                    let start = previous_lf.map_or(0, |i| i + 1);
                    let end = if let Some(lf) = next_lf {
                        let lf = offset + lf;
                        self.last_line_end = lf + 1;
                        lf - usize::from(source.as_bytes()[lf - 1] == b'\r')
                    } else {
                        self.last_line_end = source.len();
                        source.len()
                    };
                    if !report(start, end - start) {
                        return false;
                    }
                }
                ch if prefix && is_invisible_comment_prefix_char(ch) => (),
                _ => prefix = false,
            }
        }
        true
    }
}

/// Check text and code content tokens. Never inspect directive tokens.
pub(crate) fn check(
    tokens: &[Token],
    source: &str,
    filename: &str,
    config: &LintConfig,
    builder: &mut LintResultBuilder,
) {
    let severity = config.severity_for(RULE).copied().unwrap_or(Severity::Warn);
    if severity == Severity::Off {
        return;
    }

    check_literals(tokens, source, |kind, offset, length| {
        let (message, help) = match kind {
            Finding::Conditional => (
                "This conditional line is literal text.",
                "Set `indented-directives: true` in frontmatter to evaluate indented conditionals. \
                 Use `+mds` to evaluate fence conditionals. Use the `mds` label for literal fence examples.",
            ),
            Finding::Comment => (COMMENT_MESSAGE, COMMENT_HELP),
        };
        builder.push(
            LintDiagnostic::new(RULE, severity, message)
                .with_help(help)
                .with_span(SerializedSpan {
                    offset,
                    length,
                    line: None,
                    column: None,
                })
                .with_file(filename),
        )
    });
}

fn check_literals(
    tokens: &[Token],
    source: &str,
    mut report: impl FnMut(Finding, usize, usize) -> bool,
) {
    let mut cursor = CommentCursor::default();
    let mut fence = None;
    for (index, token) in tokens.iter().enumerate() {
        let (text, base) = match token {
            Token::Text(text, base) => {
                for (offset, line) in complete_lines(text, *base, source) {
                    if line.starts_with([' ', '\t'])
                        && conditional(line).is_some()
                        && !report(Finding::Conditional, offset, line.len())
                    {
                        return;
                    }
                }
                (text, base)
            }
            Token::CodeFence(opener, offset) => {
                if fence.take().is_some() {
                    continue;
                }
                let eligible = !is_mds_labelled(opener);
                fence = Some(eligible);
                if !eligible || is_marked_opener(opener, *offset, source) {
                    continue;
                }
                // An unmarked fence with content has one CodeContent token.
                let Some([Token::CodeContent(text, base), Token::CodeFence(..)]) =
                    tokens.get(index + 1..index + 3)
                else {
                    continue;
                };
                if !check_fence(text, *base, source, &mut |offset, line| {
                    report(Finding::Conditional, offset, line.len())
                }) {
                    return;
                }
                continue;
            }
            Token::CodeContent(text, base) if fence == Some(true) => (text, base),
            _ => continue,
        };
        if !cursor.scan(text, *base, source, &mut |offset, length| {
            report(Finding::Comment, offset, length)
        }) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::lint::{lint_source, LintConfig, LintResult, Severity};

    const RULE_NAME: &str = "literal-directive";

    fn lint(source: &str) -> LintResult {
        lint_source(source, "test.mds", &LintConfig::default(), None).unwrap()
    }

    fn flagged_lines<'a>(source: &'a str, result: &LintResult) -> Vec<&'a str> {
        result
            .diagnostics
            .iter()
            .filter(|diag| diag.rule == RULE_NAME)
            .map(|diag| {
                let span = diag.span.as_ref().unwrap();
                source.get(span.offset..span.offset + span.length).unwrap()
            })
            .collect()
    }

    #[test]
    fn warns_on_exact_indented_lines_with_byte_spans() {
        let source = " \t@if x: \r\né\r\n\t@elseif y:\r\n  @else:\r\n \t@end";
        let result = lint(source);
        assert_eq!(
            flagged_lines(source, &result),
            [" \t@if x: ", "\t@elseif y:", "  @else:", " \t@end"]
        );
        assert!(result
            .diagnostics
            .iter()
            .all(|d| d.severity == Severity::Warn));
    }

    #[test]
    fn file_key_silences_warnings_on_indented_conditionals() {
        let body = " \t@if 1 == 1:\nkeep\n    @end\n";
        let literal = lint(body);
        assert_eq!(
            flagged_lines(body, &literal),
            [" \t@if 1 == 1:", "    @end"]
        );
        let opted_in = format!("---\nindented-directives: true\n---\n{body}");
        assert!(flagged_lines(&opted_in, &lint(&opted_in)).is_empty());
        assert!(literal.diagnostics[0]
            .help
            .as_deref()
            .unwrap()
            .contains("`indented-directives: true`"));
    }

    #[test]
    fn warns_on_each_exact_line_in_an_unmarked_fence() {
        let source =
            "é\r\n > ~~~~text\r\n\t@if x:\r\n    @elseif y:\r\n@else:\r\n@end\r\n > ~~~~\r\n";
        assert_eq!(
            flagged_lines(source, &lint(source)),
            ["\t@if x:", "    @elseif y:", "@else:", "@end"]
        );
    }

    #[test]
    fn skips_marked_and_mds_labelled_fences() {
        let source = concat!(
            "```text\n@if flag:\nfirst\n@end\n```\n",
            "```\tmds title=example\n@if literal:\nsecond\n@end\n```\n",
            "```text +mds \t\n@if flag:\nthird\n@end\n```\n",
            "```text mds\n@if last:\nfourth\n@end\n```\n",
        );
        assert_eq!(
            flagged_lines(source, &lint(source)),
            ["@if flag:", "@end", "@if last:", "@end"]
        );
    }

    #[test]
    fn requires_an_if_before_an_end_in_the_same_fence() {
        let source = concat!(
            "```\n@if orphan:\n```\n",
            "```\n@end\n```\n",
            "```\n@end\n@if reverse:\n```\n",
            "```\n@if paired:\n@end\n```\n",
        );
        assert_eq!(
            flagged_lines(source, &lint(source)),
            ["@if paired:", "@end"]
        );
    }

    #[test]
    fn skips_near_misses() {
        let source = concat!(
            "```scss\n@if $width {\n@else {\n@end\n```\n",
            "```razor\n@if (loggedIn) {\n@else {\n@end\n```\n",
            "  @if :\n  @elseif:\n  @else\n  @end extra\n  @endnote\n  @END\n",
            "  @if\tx:\n  @if(x):\n  @if x: extra\n  @end\n",
        );
        assert_eq!(flagged_lines(source, &lint(source)), ["  @end"]);
    }

    #[test]
    fn skips_directive_tokens_and_partial_text_lines() {
        let source = concat!(
            "@if flag:\n",
            "{{x}}  @if inline:\n",
            "\\{{  @else:\n",
            "  @else: {{x}}\n",
            "  @end {{x}}\n",
            "  @if literal:\n",
            "@end\n",
        );
        assert_eq!(flagged_lines(source, &lint(source)), ["  @if literal:"]);
    }

    #[test]
    fn warns_on_the_two_literal_example_lines() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/edge-cases/04_escaped_and_code.mds");
        let source = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
        assert_eq!(
            flagged_lines(&source, &lint(&source)),
            ["@if condition:", "@end"]
        );
        let labelled = source.replacen("```\n@if condition:", "```mds\n@if condition:", 1);
        assert!(flagged_lines(&labelled, &lint(&labelled)).is_empty());
    }

    #[test]
    fn off_suppresses_the_rule_and_findings_have_no_fix() {
        let source = "  @end\n";
        let (config, unknown) =
            LintConfig::from_rules_checked([(RULE_NAME.to_owned(), Severity::Off)].into());
        let default = lint(source).to_canonical_json();
        assert_eq!(default["files"][0]["diagnostics"][0]["fixable"], false);
        assert!(unknown.is_none());
        assert!(lint_source(source, "test.mds", &config, None)
            .unwrap()
            .diagnostics
            .is_empty());
    }

    #[test]
    fn message_and_help_do_not_use_source_text() {
        let source = format!(
            "```unique-label\n@if value == \"{}{}\":\n@end\n```\n",
            char::from(27),
            char::from_u32(0x202e).unwrap()
        );
        let result = lint(&source);
        assert_eq!(flagged_lines(&source, &result).len(), 2);
        let plain = lint("```\n@if x:\n@end\n```\n");
        assert_eq!(result.diagnostics[0].message, plain.diagnostics[0].message);
        assert_eq!(result.diagnostics[0].help, plain.diagnostics[0].help);
    }

    #[test]
    fn findings_stop_at_the_diagnostic_cap() {
        let cap = crate::limits::MAX_DIAGNOSTICS;
        let result = lint(&"  @end\n".repeat(cap + 1));
        assert_eq!(result.diagnostics.len(), cap);
        assert!(result.truncated);
    }

    #[test]
    fn warns_on_visible_comment_look_alikes_with_physical_line_spans() {
        let [nel, ls, ps, zwsp] =
            [0x85, 0x2028, 0x2029, 0x200b].map(|n| char::from_u32(n).unwrap());
        let separated = format!("é\r@# bare CR\né{nel}@# NEL\né{ls} {zwsp}@# LS\né{ps}@# PS");
        let indent = " \t@# indented";
        let quote = "> > @# quoted";
        for frontmatter in ["", "---\nindented-directives: true\n---\n"] {
            let source = format!("{frontmatter}@# actual\n{indent}\r\n{quote}\r\n{separated}\ntext @# inline\n{{\"@\"}}# escaped\n- @# list item\n");
            let mut expected = vec![indent, quote];
            expected.extend(separated.split('\n'));
            assert_eq!(flagged_lines(&source, &lint(&source)), expected);
        }
    }

    #[test]
    fn warns_on_a_default_ignorable_prefix_after_a_literal_separator() {
        let [ls, zwsp, filler] = [0x2028, 0x200b, 0x3164].map(|n| char::from_u32(n).unwrap());
        let control = format!("é{ls} {zwsp}@# zero-width space");
        let line = format!("é{ls} {filler}@# Hangul filler");
        let source = format!("{control}\n{line}\n");
        assert_eq!(flagged_lines(&source, &lint(&source)), [control, line]);
    }

    #[test]
    fn reports_one_comment_look_alike_per_line_across_literal_ranges() {
        let source = concat!(
            "  @# before {{x}}\r@# same line\r\n",
            "{{x}}\r> @# after interpolation\n",
            "{{echo(\"value\n@# inside expression\")}}\n",
            "  {{x}} @# no prefix\n",
            "  @{{x}}# split marker\n",
        );
        assert_eq!(
            flagged_lines(source, &lint(source)),
            [
                "  @# before {{x}}\r@# same line",
                "{{x}}\r> @# after interpolation"
            ]
        );
    }

    #[test]
    fn warns_in_each_eligible_fence_fragment_but_not_in_mds_examples() {
        let source = concat!(
            "```text +mds\n@# first\n@if 1 == 1:\n@# second\n@end\n@# third\n```\n",
            "```mds\n@# labelled\n```\n",
            "```mds +mds\n@# labelled with marker\n```\n",
            "```text\n@# unmarked\n@if x:\n@end\n```\n",
            "    @end\n",
        );
        assert_eq!(
            flagged_lines(source, &lint(source)),
            [
                "@# first",
                "@# second",
                "@# third",
                "@# unmarked",
                "@if x:",
                "@end",
                "    @end"
            ]
        );
    }

    #[test]
    fn finds_markers_after_a_bare_cr_that_the_fence_token_consumed() {
        let source = "```text\r@# after opener\n```\r@# after closer\n```mds\r@# exempt\n```\n";
        assert_eq!(
            flagged_lines(source, &lint(source)),
            ["```text\r@# after opener", "```\r@# after closer"]
        );
        let output = crate::compile_str(source).unwrap().into_markdown().unwrap();
        for marker in ["@# after opener", "@# after closer", "@# exempt"] {
            assert!(output.contains(marker));
        }
    }

    #[test]
    fn comment_look_alike_diagnostics_use_fixed_text_and_have_no_fix() {
        let source = format!(
            "  @# first{}\n  @# second{}\n",
            char::from(27),
            char::from_u32(0x202e).unwrap()
        );
        let result = lint(&source);
        assert_eq!(flagged_lines(&source, &result).len(), 2);
        for diag in &result.diagnostics {
            assert_eq!(diag.severity, Severity::Warn);
            assert_eq!(diag.message, "This comment-like line is literal text.");
            assert_eq!(
                diag.help.as_deref(),
                Some("Start `@#` at column 0 outside code fences to write a comment.")
            );
            assert!(diag.fix_edits.is_none());
            assert!(diag.fix_removals.is_none());
        }
        let (off, _) =
            LintConfig::from_rules_checked([(RULE_NAME.to_owned(), Severity::Off)].into());
        assert!(lint_source(&source, "test.mds", &off, None)
            .unwrap()
            .diagnostics
            .is_empty());
    }

    #[test]
    fn visits_each_character_once_in_a_long_comment_prefix() {
        let ls = char::from_u32(0x2028).unwrap();
        let prefix = format!("prose{}", format!(" \r{ls}").repeat(1024 * 1024 / 5));
        for suffix in ["", "@# note"] {
            let source = format!("{prefix}{suffix}");
            let mut cursor = super::CommentCursor::default();
            let mut spans = Vec::new();
            assert!(cursor.scan(&source, 0, &source, &mut |offset, length| {
                spans.push((offset, length));
                true
            }));
            assert_eq!(cursor.steps, source.chars().count());
            if suffix.is_empty() {
                assert!(spans.is_empty());
                assert_eq!(cursor.line_bound_bytes, 0);
            } else {
                assert_eq!(spans, [(0, source.len())]);
                assert_eq!(cursor.line_bound_bytes, source.len());
            }
        }
    }

    #[test]
    fn line_bound_searches_stay_linear_with_repeated_comment_markers() {
        let line = format!("  @# first{}", "\r@# next".repeat(255));
        let source = format!("{line}\n{line}\n");
        let mut cursor = super::CommentCursor::default();
        let mut spans = Vec::new();
        assert!(cursor.scan(&source, 0, &source, &mut |offset, length| {
            spans.push((offset, length));
            true
        }));
        assert_eq!(spans, [(0, line.len()), (line.len() + 1, line.len())]);
        assert!(
            (source.len()..=2 * source.len()).contains(&cursor.line_bound_bytes),
            "searched {} bytes for {} source bytes",
            cursor.line_bound_bytes,
            source.len(),
        );
    }

    #[test]
    fn comment_look_alike_findings_stop_at_the_diagnostic_cap() {
        let cap = crate::limits::MAX_DIAGNOSTICS;
        let source = "  @# literal\n".repeat(cap + 1);
        let result = lint(&source);
        assert_eq!(flagged_lines(&source, &result).len(), cap);
        assert!(result.truncated);
    }

    #[test]
    fn compile_preserves_literal_fence_content_without_a_warning() {
        let source = "```\n@if x:\nkeep\n@end\n```\n";
        let findings = crate::lint_str(source).unwrap();
        assert_eq!(flagged_lines(source, &findings), ["@if x:", "@end"]);
        let compiled = crate::compile_str(source).unwrap();
        assert!(compiled.warnings.is_empty());
        assert_eq!(compiled.into_markdown().unwrap(), source);
    }
}
