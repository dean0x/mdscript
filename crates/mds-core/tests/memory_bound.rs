//! This binary has one test. The process-wide allocator counts allocations from all threads.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use mds::{CompileOptions, CompileResult, MdsError, Value};

const MIB: usize = 1024 * 1024;
const CAP_PASS: usize = MIB + 1;
const SLACK: usize = 8 * MIB;
/// Peak heap bytes per source byte on a 64-bit host while one module with dense syntax
/// resolves: its tokens, its syntax tree and the copy of a function or block body. The
/// compile memory budget counts them through the tree estimate, which it charges after
/// the lexer and before the parse.
const TREE_PEAK_PER_BYTE: usize = 432;
/// The peak while the lexer runs: its tokens and its arrays of characters and offsets.
/// This stage ends before the tree estimate is charged, so the compile memory budget
/// does not count it; spec.md and SECURITY.md give this number.
const LEXER_PEAK_PER_BYTE: usize = 56;
/// Heap bytes per source byte that a cached module with a dense function body keeps
/// until the compile returns. The module keeps its tree estimate charged for them.
const TREE_KEPT_PER_BYTE: usize = 388;

/// Live heap bytes, and the high-water mark since `peak_growth` last reset it.
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static LARGEST_REQUEST: AtomicUsize = AtomicUsize::new(0);

/// The system allocator. A `realloc` counts its net change toward the peak
/// and its full new size as a request.
struct Counting;

fn grow(bytes: usize) {
    let now = CURRENT.fetch_add(bytes, Ordering::SeqCst) + bytes;
    PEAK.fetch_max(now, Ordering::SeqCst);
}

fn shrink(bytes: usize) {
    CURRENT.fetch_sub(bytes, Ordering::SeqCst);
}

// SAFETY: every method forwards to `System` with the caller's arguments unchanged and
// only adjusts the counters, so `System`'s guarantees hold for every returned pointer.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forwarded unchanged; the caller upholds `alloc`'s contract.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            LARGEST_REQUEST.fetch_max(layout.size(), Ordering::SeqCst);
            grow(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forwarded unchanged; the caller upholds `alloc_zeroed`'s contract.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            LARGEST_REQUEST.fetch_max(layout.size(), Ordering::SeqCst);
            grow(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded unchanged; `ptr` was allocated by `System` via this type.
        unsafe { System.dealloc(ptr, layout) };
        shrink(layout.size());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: forwarded unchanged; the caller upholds `realloc`'s contract.
        let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !new_ptr.is_null() {
            LARGEST_REQUEST.fetch_max(new_size, Ordering::SeqCst);
            if new_size >= layout.size() {
                grow(new_size - layout.size());
            } else {
                shrink(layout.size() - new_size);
            }
        }
        new_ptr
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Run `f`, returning its result and the peak heap growth above the live bytes at the
/// moment it started. Fixtures are built before the call, so they are not counted.
fn peak_growth<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let start = CURRENT.load(Ordering::SeqCst);
    PEAK.store(start, Ordering::SeqCst);
    let out = f();
    (out, PEAK.load(Ordering::SeqCst) - start)
}

fn test_count(source: &str) -> usize {
    source
        .lines()
        .filter(|line| line.trim() == "#[test]")
        .count()
}

/// The value of the `usize` constant `name` in `source`, the text of limits.rs.
fn const_value(source: &str, name: &str) -> Option<usize> {
    let prefix = format!("pub(crate) const {name}: usize = ");
    let value = source.lines().find_map(|line| line.strip_prefix(&prefix))?;
    value.strip_suffix(';')?.replace('_', "").parse().ok()
}

/// The tree estimate factors per token, per expression byte and per source byte. The
/// test reads them from the text of limits.rs, so they can not drift from the
/// constants that the compile charges.
fn tree_factors() -> (usize, usize, usize) {
    let limits = include_str!("../src/limits.rs");
    let factor = |name| const_value(limits, name).unwrap_or_else(|| panic!("{name}"));
    (
        factor("TREE_PER_TOKEN"),
        factor("TREE_PER_EXPR_BYTE"),
        factor("TREE_PER_TEXT_BYTE"),
    )
}

/// Sources with the token count and the expression bytes that the real lexer gives.
/// `tree_estimate_inputs_keep_their_measured_sizes` in `resolver_tests.rs` checks the
/// lexer against these counts; `compile_peak_heap_stays_within_each_bound` checks
/// `token_stats` against them and checks that `resolver_tests.rs` holds the same list.
const LEXER_SAMPLES: [(&str, usize, usize); 9] = [
    ("\\{{a\\{{a", 4, 0),
    ("@define f():\n\\{{a\\{{a\n@end\n", 6, 16),
    ("---\na: ''\n---\n{{a}}{{ a }}", 5, 2),
    ("x\n@if a&&a:\n@end\n", 3, 13),
    ("{{f(f(a))}}text{{a.a}}", 3, 10),
    ("a@b\n@c", 2, 2),
    ("```\n{{a}}\n```\n``` +mds\n @if a:\n@end\n```\n", 7, 11),
    ("---\nindented-directives: true\n---\n\t@if a:", 4, 7),
    ("@# @if {{a}}\n", 1, 0),
];

/// Count tokens and expression bytes for the test shapes, not arbitrary MDS.
/// Frontmatter is three tokens. Outside a fence, a line that starts with `@#`
/// is one comment token with no expression bytes. Other lines that start with
/// `@` are directives. Each `\{{` is one escape, and `{{x}}` is one interpolation.
/// The backtick fence shapes have one token per delimiter line. Their contents are
/// raw text, except for `@if` and `@end` lines in marked fences. The file key makes
/// the same indented lines directives outside fences.
/// Each text run is one token. Full directive lines and trimmed interpolation
/// contents add expression bytes. `LEXER_SAMPLES` checks these counts.
fn token_stats(source: &str) -> (usize, usize) {
    let mut rest = source;
    let mut tokens = 0;
    let mut indented = false;
    if let Some(body) = source.strip_prefix("---\n") {
        let close = body.find("\n---\n").expect("closed frontmatter") + 1;
        indented = body[..close]
            .lines()
            .any(|line| line == "indented-directives: true");
        rest = &body[close + "---\n".len()..];
        tokens = 3;
    }
    let (mut expr, mut in_text, mut i) = (0, false, 0);
    let mut fence = None;
    while i < rest.len() {
        let tail = &rest[i..];
        if i == 0 || rest.as_bytes()[i - 1] == b'\n' {
            let line = tail.split('\n').next().unwrap_or(tail);
            let next = i + line.len() + usize::from(line.len() < tail.len());
            if let Some(info) = line.strip_prefix("```") {
                fence = match fence {
                    None => Some(info.ends_with(" +mds")),
                    Some(_) => None,
                };
                (tokens, in_text, i) = (tokens + 1, false, next);
                continue;
            }
            if fence.is_none() && line.starts_with("@#") {
                (tokens, in_text, i) = (tokens + 1, false, next);
                continue;
            }
            let conditional = || {
                let trimmed = line.trim_start_matches([' ', '\t']);
                trimmed.starts_with("@if ") || trimmed == "@end"
            };
            let directive = match fence {
                None => line.starts_with('@') || indented && conditional(),
                Some(marked) => marked && conditional(),
            };
            if directive {
                (tokens, expr, in_text, i) = (tokens + 1, expr + line.len(), false, next);
                continue;
            }
            if fence.is_some() {
                tokens += usize::from(!in_text);
                (in_text, i) = (true, next);
                continue;
            }
        }
        if tail.starts_with("\\{{") {
            (tokens, in_text, i) = (tokens + 1, false, i + 3);
        } else if let Some(inner) = tail.strip_prefix("{{") {
            let close = inner.find("}}").expect("closed interpolation");
            expr += inner[..close].trim().len();
            (tokens, in_text, i) = (tokens + 1, false, i + close + 4);
        } else {
            tokens += usize::from(!in_text);
            let width = tail.chars().next().map_or(1, char::len_utf8);
            (in_text, i) = (true, i + width);
        }
    }
    (tokens, expr)
}

/// The tree estimate that a compile charges for `source`.
fn tree_estimate(source: &str) -> usize {
    let (k_tok, k_expr, k_text) = tree_factors();
    let (tokens, expr) = token_stats(source);
    k_tok * tokens + k_expr * expr + k_text * source.len()
}

fn compile_measured(source: String) -> (Result<CompileResult, MdsError>, usize) {
    let modules = HashMap::from([("main.mds".to_string(), source)]);
    peak_growth(move || mds::compile_virtual(modules, "main.mds", None))
}

fn nested_if_source(depth: usize) -> String {
    // The YAML key and newline share the 1 MiB frontmatter cap with the scalar.
    let x = "a".repeat(MIB - "x: \n".len());
    let mut source = format!("---\nx: {x}\n---\n");
    if depth == 0 {
        // Fifty lines fit because the scalar is a few bytes short of 1 MiB.
        source.push_str(&"{{x}}\n".repeat(51));
    } else {
        let body = "{{x}}\n".repeat(49);
        for _ in 0..depth {
            source.push_str("@if x:\n");
            source.push_str(&body);
        }
        source.push_str(&"@end\n".repeat(depth));
    }
    source
}

fn nested_function_source(frontmatter: &str, depth: usize) -> String {
    let mut source = frontmatter.to_owned();
    let body = "{{x}}\n".repeat(49);
    for i in 1..=depth {
        source.push_str(&format!("@define f{i}():\n"));
        source.push_str(&body);
        if i < depth {
            source.push_str(&format!("{{{{length(f{}())}}}}\n", i + 1));
        }
        source.push_str("@end\n");
    }
    if depth == 0 {
        source.push_str("{{length(x)}}\n");
    } else {
        source.push_str("{{length(f1())}}\n");
    }
    source
}

fn assert_nested_function_peak() {
    let x = "a".repeat(MIB - "x: \n".len());
    let frontmatter = format!("---\nx: {x}\n---\n");
    let (flat_result, flat) = compile_measured(nested_function_source(&frontmatter, 0));
    let cases = [2, 4, 5, 8].map(|depth| {
        let (result, peak) = compile_measured(nested_function_source(&frontmatter, depth));
        (depth, result, peak, peak.saturating_sub(flat))
    });
    let bound = 4 * 50 * MIB + CAP_PASS + SLACK;
    eprintln!("function peak heap (B): D=0={flat}; growth limit={bound}");
    for (depth, _, peak, growth) in &cases {
        eprintln!("function peak heap (B): D={depth} peak={peak} growth={growth}");
    }

    let flat_output = flat_result.unwrap().into_markdown().unwrap();
    assert!(flat_output == format!("{frontmatter}{}\n", x.len()));
    for (depth, result, _, growth) in cases {
        if depth == 2 {
            let lines_len = 49 * (x.len() + 1);
            let inner_len = lines_len - 1;
            let outer_len = lines_len + inner_len.to_string().len();
            let output = result.unwrap().into_markdown().unwrap();
            assert!(output == format!("{frontmatter}{outer_len}\n"));
            continue;
        }
        assert!(
            growth <= bound,
            "D={depth} adds {growth} B (limit: {bound} B)"
        );
        if depth > 4 {
            let error = result.expect_err("compile memory limit error").serialize();
            assert_eq!(error.code, "mds::resource_limit", "D={depth}");
            assert_eq!(
                error.message,
                "resource limit exceeded: compile memory exceeds maximum of 209715200 bytes",
                "D={depth}"
            );
            assert!(error.help.is_none(), "D={depth}");
            assert!(error.span.is_none(), "D={depth}");
        }
    }
}

fn assert_message_edge_trim_peak() {
    let payload = format!("\u{2003}{}\r\nb  ", "a".repeat(8 * MIB));
    let payload_len = payload.len();
    // Keep room for one runtime variable copy and the two passages in the output.
    // A nonempty prefix leaves room for the final newline after the buffer doubles.
    let bound = 3 * payload_len + MIB;
    let expected = format!("{payload}{payload}");
    let cases = [
        (false, "@message system:\n\u{2003}{{payload}}{{payload}}\n@end\n"),
        (true, "@define role():\n\u{2003}{{payload}}{{payload}}\n@end\n@message {{role()}}:\nok\n@end\n"),
    ];
    let peaks = cases.map(|(check_role, source)| {
        let vars = HashMap::from([("payload".to_owned(), Value::String(payload.clone()))]);
        let (result, peak) = peak_growth(|| mds::compile_str_with(source, None, Some(vars)));
        let messages = result.unwrap().into_messages().unwrap();
        assert_eq!(messages.len(), 1);
        let actual = if check_role {
            &messages[0].role
        } else {
            &messages[0].content
        };
        assert!(
            actual == expected.trim(),
            "check_role={check_role}, length {}, first bytes {:?}, last bytes {:?}",
            actual.len(),
            actual.as_bytes().get(..8),
            actual.as_bytes().get(actual.len().saturating_sub(8)..)
        );
        assert!(peak >= payload_len, "one-buffer control: {peak} B");
        peak
    });
    eprintln!("message content and function role peaks: {peaks:?} B; limit: {bound} B");
    assert!(peaks.iter().all(|&peak| peak <= bound));
}

fn assert_small_messages_do_not_keep_padding() {
    let vars = HashMap::from([("pad".to_owned(), Value::String(" ".repeat(4 * MIB)))]);
    let source = "@message system:\n{{pad}}ok\n@end\n".repeat(6);
    let (result, peak) = peak_growth(|| mds::compile_str_with(&source, None, Some(vars)));
    let messages = result.unwrap().into_messages().unwrap();
    assert_eq!(messages.len(), 6);
    assert!(messages.iter().all(|message| message.content == "ok"));
    assert!(peak <= 17 * MIB, "padded messages kept {peak} B at peak");
}

fn assert_small_markdown_does_not_keep_padding() {
    let frontmatter = "---\nlabel: value\n---\n";
    let source = format!("{frontmatter}{{{{body}}}}");
    let padded = format!("ok{}", " ".repeat(64 * 1024));
    let vars = HashMap::from([("body".to_owned(), Value::String(padded))]);
    let output = mds::compile_str_with(&source, None, Some(vars))
        .unwrap()
        .into_markdown()
        .unwrap();
    assert_eq!(output, format!("{frontmatter}ok\n"));
    assert!(
        output.capacity() <= 2 * output.len(),
        "{} B",
        output.capacity()
    );
}

fn assert_mapped_output_peak() {
    let source = "---\ntype: mds\nlabel: value\n---\n{{body}}";
    let vars = HashMap::from([(
        "body".to_owned(),
        Value::String(format!("{}\rb", "a".repeat(8 * MIB - 2))),
    )]);
    let modules = HashMap::from([("main.mds".to_owned(), source.to_owned())]);
    let opts = CompileOptions::default()
        .with_source_map(true)
        .with_include_sources_content(true);
    let (result, peak) =
        peak_growth(|| mds::compile_virtual_with_deps_opts(modules, "main.mds", Some(vars), opts));
    let result = result.unwrap();
    let map = result.source_map.as_ref().unwrap();
    assert_eq!(
        map.sources_content.as_deref(),
        Some([source.to_owned()].as_slice())
    );
    assert!(!map.mappings.is_empty());
    let output = result.into_markdown().unwrap();
    assert_eq!(output.len(), "---\nlabel: value\n---\n".len() + 8 * MIB);
    assert!(output.starts_with("---\nlabel: value\n---\na"));
    assert!(output.ends_with("ab\n"));
    assert!(!output.contains('\r'));
    assert!(peak >= 8 * MIB, "output control: {peak} B");
    // Allow the runtime value, one output buffer, and 4 MiB of other data.
    let bound = 20 * MIB;
    eprintln!("mapped output peak: {peak} B; limit: {bound} B");
    assert!(peak <= bound, "mapped output exceeds peak limit");
}

fn assert_over_cap_upper_does_not_build_its_result() {
    let cap = 50 * MIB;
    // Each U+0390 uses two bytes and uppercases to six bytes.
    let payload = "\u{0390}".repeat(cap / 6 + 1);
    let args_bytes = 2 * payload.len();
    let vars = HashMap::from([("payload".to_owned(), Value::String(payload))]);
    let (result, peak) =
        peak_growth(|| mds::compile_str_with("{{upper(payload)}}", None, Some(vars)));
    eprintln!("over-cap upper peak: {peak} B; limit: {cap} B");
    assert!(peak >= args_bytes, "argument copies: {peak} B");
    assert!(peak < cap, "over-cap upper grew peak heap by {peak} B");
    let error = result.expect_err("upper output cap error");
    assert_eq!(error.serialize().code, "mds::builtin");
    assert!(error
        .to_string()
        .ends_with("upper() output exceeds maximum size of 52428800 bytes"));
}

fn assert_over_cap_lower_with_sigma_does_not_build_its_result() {
    let cap = 50 * MIB;
    // Each İ maps to three bytes. Σa adds three more bytes for cap + 1.
    let mut payload = "İ".repeat(cap / 3);
    payload.push_str("Σa");
    LARGEST_REQUEST.store(0, Ordering::SeqCst);
    let eager = payload.to_lowercase();
    let eager_request = LARGEST_REQUEST.load(Ordering::SeqCst);
    assert_eq!(eager.len(), cap + 1);
    assert!(
        eager_request > cap,
        "eager lower control: {eager_request} B"
    );
    drop(eager);

    let vars = HashMap::from([("payload".to_owned(), Value::String(payload))]);
    LARGEST_REQUEST.store(0, Ordering::SeqCst);
    let result = mds::compile_str_with("{{lower(payload)}}", None, Some(vars));
    let request = LARGEST_REQUEST.load(Ordering::SeqCst);
    eprintln!("over-cap lower largest request: {request} B; eager control: {eager_request} B");
    assert!(request < cap, "over-cap lower requested {request} B");
    let error = result.expect_err("lower output cap error").serialize();
    assert_eq!(error.code, "mds::builtin");
    assert_eq!(
        error.message,
        "lower() output exceeds maximum size of 52428800 bytes"
    );
}

fn assert_join_refusal_precedes_result_allocation() {
    let measured = |count| {
        let vars = HashMap::from([
            (
                "parts".to_owned(),
                Value::Array(vec![Value::String(String::new()); count]),
            ),
            ("sep".to_owned(), Value::String("x".repeat(MIB))),
        ]);
        LARGEST_REQUEST.store(0, Ordering::SeqCst);
        let result = mds::compile_str_with("{{length(join(parts, sep))}}", None, Some(vars));
        (result, LARGEST_REQUEST.load(Ordering::SeqCst))
    };
    let (fits, control) = measured(5);
    assert_eq!(fits.unwrap().into_markdown().unwrap(), "4194304\n");
    assert!(control >= 4 * MIB, "join control: {control} B");

    let (refused, largest) = measured(52);
    let error = refused.expect_err("join output cap error").serialize();
    assert_eq!(error.code, "mds::builtin");
    assert_eq!(
        error.message,
        "join() output exceeds maximum size of 52428800 bytes"
    );
    assert!(largest < 4 * MIB, "refused join requested {largest} B");
}

fn argument_source(frontmatter: &str, term: &str, count: usize) -> String {
    let params = (0..count).map(|i| format!("p{i}")).collect::<Vec<_>>();
    let args = vec![term; count].join(", ");
    format!(
        "{frontmatter}@define sink({}):\nok\n@end\n{{{{sink({args})}}}}\n",
        params.join(", ")
    )
}

fn iterable_source(frontmatter: &str, iterable: &str) -> String {
    let mut source = frontmatter.to_owned();
    for i in 0..6 {
        source.push_str(&format!("@define f{i}():\n@for item in {iterable}:\n"));
        if i == 5 {
            source.push_str("ok\n");
        } else {
            source.push_str(&format!("{{{{f{}()}}}}\n", i + 1));
        }
        source.push_str("@end\n@end\n");
    }
    source.push_str("{{f0()}}\n");
    source
}

fn assert_value_peaks() {
    let text = "a".repeat(MIB - 64);
    let chunk = format!(
        "---\nsmall: [a]\nfirst_item: {text}\n---\n@define chunk():\n{}@end\n",
        "{{first_item}}\n".repeat(48)
    );
    let copying_frontmatter = format!(
        "---\nitem: &part {}\nitems: [{}]\n---\n",
        "a".repeat(MIB / 2),
        vec!["*part"; 16].join(", ")
    );
    let expanded = format!(
        "replace(first_item, '{}', '{}')",
        "a".repeat(64),
        "b".repeat(3072)
    );
    let cases = [
        (
            "computed arguments",
            argument_source(&chunk, &expanded, 6),
            argument_source(&chunk, "first_item", 6),
        ),
        (
            "computed iterables",
            iterable_source(&chunk, "split(chunk(), '|')"),
            iterable_source(&chunk, "small"),
        ),
        (
            "array copies",
            argument_source(&copying_frontmatter, "reverse(items)", 34),
            argument_source(&copying_frontmatter, "items", 34),
        ),
    ];
    let outcomes = cases.map(|(label, source, control)| {
        let (control, baseline) = compile_measured(control);
        let (result, peak) = compile_measured(source);
        let growth = peak.saturating_sub(baseline);
        eprintln!("{label} heap (B): control={baseline}, peak={peak}, growth={growth}");
        (label, control, result, growth)
    });
    for (label, control, result, growth) in outcomes {
        assert!(control
            .unwrap()
            .into_markdown()
            .unwrap()
            .ends_with("\nok\n"));
        let limit = 200 * MIB + SLACK;
        assert!(
            growth <= limit,
            "{label} adds {growth} B (limit: {limit} B)"
        );
        let error = result.expect_err(label).serialize();
        assert_eq!(error.code, "mds::resource_limit", "{label}");
        assert_eq!(
            error.message,
            "resource limit exceeded: compile memory exceeds maximum of 209715200 bytes",
            "{label}"
        );
    }
}

/// Frontmatter whose `items` holds `[a]`, `[a, a]` and so on, up to `count` copies of
/// one `len`-byte scalar, then `{{length(call)}}`. Each item displays differently, so
/// `unique()` keeps every item, and a small source expands into a large array.
fn distinct_items_source(len: usize, count: usize, call: &str) -> String {
    let items = (1..=count)
        .map(|n| format!("[{}]", vec!["*a"; n].join(", ")))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "---\na: &a {}\nitems: [{items}]\n---\n{{{{length({call})}}}}\n",
        "x".repeat(len)
    )
}

fn assert_unique_is_charged_before_it_copies() {
    const COUNT: usize = 26;
    // The array holds the scalar 351 times.
    let copies = COUNT * (COUNT + 1) / 2;
    let measured = |len, call| compile_measured(distinct_items_source(len, COUNT, call));
    let counts_items = |result: Result<CompileResult, MdsError>| {
        result.unwrap().into_markdown().unwrap().ends_with("\n26\n")
    };

    // It fits: unique() builds its keys and its result. Its charge is the larger of
    // two sums: two array copies and 32 bytes per item, or one array copy, the key
    // bytes and the seen table. The checks below bound the heap growth of unique(),
    // not its charge.
    let len = 64 * 1024;
    let text = copies * len;
    let (control, baseline) = measured(len, "items");
    let (fits, peak) = measured(len, "unique(items)");
    let growth = peak.saturating_sub(baseline);
    eprintln!("unique heap (B): control={baseline}, peak={peak}, growth={growth}, text={text}");
    assert!(counts_items(control));
    assert!(counts_items(fits));
    assert!(growth >= text, "unique() copies: {growth} B");
    assert!(growth <= 2 * text + MIB, "unique() grows {growth} B");

    // The array copy fits, but the bound does not: unique() fails before it copies.
    let len = 128 * 1024;
    let text = copies * len;
    let (control, baseline) = measured(len, "items");
    let (refused, peak) = measured(len, "unique(items)");
    let growth = peak.saturating_sub(baseline);
    eprintln!("refused unique heap (B): control={baseline}, peak={peak}, growth={growth}");
    assert!(counts_items(control));
    // A success is not printed: its output is large.
    let Err(error) = refused else {
        panic!("unique() must fail with the compile memory error");
    };
    let error = error.serialize();
    assert_eq!(error.code, "mds::resource_limit");
    assert_eq!(
        error.message,
        "resource limit exceeded: compile memory exceeds maximum of 209715200 bytes"
    );
    assert!(growth < text / 2, "refused unique() grows {growth} B");
}

fn assert_message_role_peak() {
    const COUNT: usize = 300;
    let text = "A".repeat(MIB - 64);
    let frontmatter = format!("---\nx: {text}\nsmall: A\n---\n");
    let source = |name| {
        let body = format!("@message {{{{lower({name})}}}}:\nb\n@end\n");
        format!("{frontmatter}{}", body.repeat(COUNT))
    };
    let (control, baseline) = compile_measured(source("small"));
    let messages = control.unwrap().into_messages().unwrap();
    assert_eq!(messages.len(), COUNT);
    assert!(messages.iter().all(|m| m.role == "a" && m.content == "b"));

    let (result, peak) = compile_measured(source("x"));
    let growth = peak.saturating_sub(baseline);
    eprintln!("message role heap (B): control={baseline}, peak={peak}, growth={growth}");
    let limit = 200 * MIB + SLACK;
    assert!(
        growth <= limit,
        "message roles add {growth} B (limit: {limit} B)"
    );
    let error = result.expect_err("message role budget").serialize();
    assert_eq!(error.code, "mds::resource_limit");
    assert_eq!(
        error.message,
        "resource limit exceeded: compile memory exceeds maximum of 209715200 bytes"
    );
}

fn import_peak(count: usize) -> (Result<CompileResult, MdsError>, usize) {
    let mut root = String::new();
    let mut modules = HashMap::new();
    for i in 0..count {
        root.push_str(&format!("@import \"./part{i}.mds\" as part{i}\n"));
        let unused = "p".repeat(MIB / 16);
        modules.insert(
            format!("part{i}.mds"),
            format!("@define unused():\n{unused}\n@end\n{{{{chunk}}}}"),
        );
    }
    modules.insert("main.mds".to_owned(), root + "root");
    // Five prompts and the compiler's copy of `chunk` take 198 MiB. The origins and
    // tree estimates of five imports take more than 5 MiB.
    let vars = HashMap::from([("chunk".to_owned(), Value::String("x".repeat(33 * MIB)))]);
    peak_growth(|| mds::compile_virtual(modules, "main.mds", Some(vars)))
}

fn assert_imported_prompts_share_one_limit() {
    let (control, baseline) = import_peak(4);
    assert_eq!(control.unwrap().into_markdown().unwrap(), "root\n");

    let (result, peak) = import_peak(5);
    eprintln!("retained prompt heap (B): control={baseline}, peak={peak}");
    let error = result.expect_err("retained prompt budget").serialize();
    assert_eq!(error.code, "mds::resource_limit");
    assert_eq!(
        error.message,
        "resource limit exceeded: compile memory exceeds maximum of 209715200 bytes"
    );
}

/// Four imported modules whose frontmatter repeats one scalar of `len` bytes through
/// 63 aliases, so a small source parses into a large tree. Each module defines a
/// function, which can capture the scope, so the module keeps its parsed tree and
/// its converted scope layer.
fn alias_frontmatter_peak(len: usize) -> (Result<CompileResult, MdsError>, usize) {
    let refs = vec!["*a"; 63].join(", ");
    let frontmatter = format!("---\na: &a {}\nb: [{refs}]\n---\n", "x".repeat(len));
    let mut root = String::new();
    let mut modules = HashMap::new();
    for i in 0..4 {
        root.push_str(&format!("@import \"./part{i}.mds\" as part{i}\n"));
        modules.insert(
            format!("part{i}.mds"),
            format!("{frontmatter}@define f():\nok\n@end\n"),
        );
    }
    modules.insert("main.mds".to_owned(), root + "root");
    peak_growth(|| mds::compile_virtual(modules, "main.mds", None))
}

fn assert_alias_frontmatter_shares_one_limit() {
    let (control, baseline) = alias_frontmatter_peak(1);
    assert_eq!(control.unwrap().into_markdown().unwrap(), "root\n");

    // Each module parses 64 copies of the scalar: 40 MiB from a 640 KiB source.
    let (result, peak) = alias_frontmatter_peak(5 * MIB / 8);
    let growth = peak.saturating_sub(baseline);
    eprintln!("alias frontmatter heap (B): control={baseline}, peak={peak}, growth={growth}");
    let limit = 200 * MIB + SLACK;
    assert!(
        growth <= limit,
        "alias frontmatter adds {growth} B (limit: {limit} B)"
    );
    let error = result.expect_err("alias frontmatter budget").serialize();
    assert_eq!(error.code, "mds::resource_limit");
    assert_eq!(
        error.message,
        "resource limit exceeded: compile memory exceeds maximum of 209715200 bytes"
    );
}

/// An `@extends` chain of 24 files. Each file adds a distinct key with a scalar of
/// `len` bytes, so each base keeps the merged tree of itself and every file above it.
fn extends_chain(len: usize) -> HashMap<String, String> {
    let value = "a".repeat(len);
    let mut modules = HashMap::from([(
        "f0.mds".to_owned(),
        format!("---\nk0: {value}\n---\n@block main:\nok\n@end\n"),
    )]);
    for i in 1..24 {
        modules.insert(
            format!("f{i}.mds"),
            format!("---\nk{i}: {value}\n---\n@extends \"./f{}.mds\"\n", i - 1),
        );
    }
    modules
}

fn extends_chain_peak(len: usize) -> (Result<CompileResult, MdsError>, usize) {
    let modules = extends_chain(len);
    peak_growth(|| mds::compile_virtual(modules, "f23.mds", None))
}

fn assert_extends_chain_trees_share_one_limit() {
    let (control, baseline) = extends_chain_peak(1);
    let output = control.unwrap().into_markdown().unwrap();
    assert!(output.starts_with("---\nk0: a\nk1: a\n"), "{output}");
    assert!(output.ends_with("k23: a\n---\nok\n"), "{output}");

    // The merged trees of the bases take about 69 MiB. The tree estimates of the 24
    // files take less than half the budget, so the merged trees pass the budget.
    let len = MIB / 4;
    let trees: usize = extends_chain(len).values().map(|s| tree_estimate(s)).sum();
    assert!(trees < 100 * MIB, "tree estimates: {trees} B");
    let (result, peak) = extends_chain_peak(len);
    let growth = peak.saturating_sub(baseline);
    eprintln!(
        "extends chain heap (B): control={baseline}, peak={peak}, growth={growth}, \
         tree estimates={trees}"
    );
    // The tokens of each file drop after its parse, and the tree estimate counts its
    // syntax tree, so only the lexer of one file is outside the budget.
    let limit = 200 * MIB + SLACK;
    assert!(
        growth <= limit,
        "extends chain adds {growth} B (limit: {limit} B)"
    );
    let error = result.expect_err("extends chain budget").serialize();
    assert_eq!(error.code, "mds::resource_limit");
    assert_eq!(
        error.message,
        "resource limit exceeded: compile memory exceeds maximum of 209715200 bytes"
    );
}

/// `files` JSON data files of `items` small objects each. The entry declares them
/// and renders none, so the compile reads, parses and keeps each file.
fn data_items_peak(files: usize, items: usize) -> (Result<CompileResult, MdsError>, usize) {
    let item = r#"{"a":0}"#;
    let text = format!("[{}{item}]", format!("{item},").repeat(items - 1));
    let mut main = String::from("---\ndata:\n");
    let mut modules = HashMap::new();
    for i in 0..files {
        main.push_str(&format!("  d{i}: ./d{i}.json\n"));
        modules.insert(format!("d{i}.json"), text.clone());
    }
    modules.insert("main.mds".to_owned(), main + "---\nok\n");
    peak_growth(|| mds::compile_virtual(modules, "main.mds", None))
}

/// Many small data items reach the compile memory budget before any data cap: each
/// file is below the node cap and the file byte cap, and all files are far below the
/// 32 MiB aggregate. The budget is charged before each allocation, so the refused
/// compile stays within the budget plus the slack.
fn assert_data_items_share_one_limit() {
    const FILES: usize = 8;
    const ITEMS: usize = 66_000;
    // The root array, and an object, a key and a value for each item, fit the
    // 200,000-node cap. All files fit the 32 MiB aggregate.
    const { assert!(3 * ITEMS < 200_000) };
    const { assert!(FILES * (8 * ITEMS + 1) < 32 * MIB) };
    let (control, control_peak) = data_items_peak(FILES, ITEMS / 2);
    assert!(control.unwrap().into_markdown().unwrap().ends_with("ok\n"));

    let (result, peak) = data_items_peak(FILES, ITEMS);
    eprintln!("data items heap (B): half items={control_peak}, all items={peak}");
    assert_compile_memory_error(result, "data items");
    let limit = 200 * MIB + SLACK;
    assert!(peak <= limit, "data items grow {peak} B (limit: {limit} B)");
    // Non-vacuity: the refused compile holds more than the control.
    assert!(peak > control_peak, "{peak} B, control {control_peak} B");
}

const MAPPED_CORNER_TYPE: &str = "type: mds\n";

fn mapped_corner(extra: usize) -> (Result<CompileResult, MdsError>, usize) {
    // Fill the frontmatter cap with a reserved key and metadata that the proof must parse.
    let label = "a".repeat(MIB - MAPPED_CORNER_TYPE.len() - "label: \n".len());
    let raw = format!("{MAPPED_CORNER_TYPE}label: {label}\n");
    let mut root = format!("---\n{raw}---\n");
    let mut modules = HashMap::new();
    for i in 0..5 {
        root.push_str(&format!(
            "@import \"./part{i}.mds\" as part{i}\n@include part{i}\n"
        ));
        let unused = "p".repeat(5 * MIB / 8);
        modules.insert(
            format!("part{i}.mds"),
            format!("@define unused():\n{unused}\n@end\nx\n"),
        );
    }
    modules.insert("main.mds".to_owned(), root + "{{body}}");
    // About 3.1 MiB retained sources and 50 MiB of their tree estimates, the 50 MiB
    // compiler copy of `body`, 50 MiB output, 4.1 MiB sourcesContent, 3.125 MiB CR
    // table, and about 22 MiB of root source, root tree estimate, frontmatter, prefix
    // and growth charges.
    let body = "b".repeat(50 * MIB - 5 * "x\n".len() - 2 + extra) + "\rc";
    let vars = HashMap::from([("body".to_owned(), Value::String(body))]);
    let opts = CompileOptions::default()
        .with_source_map(true)
        .with_include_sources_content(true);
    peak_growth(|| mds::compile_virtual_with_deps_opts(modules, "main.mds", Some(vars), opts))
}

fn assert_mapped_max_output_with_frontmatter() {
    let (control, peak) = mapped_corner(0);
    let control = control.unwrap();
    let sources = control
        .source_map
        .as_ref()
        .unwrap()
        .sources_content
        .as_ref()
        .unwrap();
    assert_eq!(sources.len(), 6);
    let source_bytes: usize = sources.iter().map(String::len).sum();
    assert!(
        (4 * MIB..=5 * MIB).contains(&source_bytes),
        "{source_bytes} B"
    );
    let output = control.into_markdown().unwrap();
    assert_eq!(output.len(), 51 * MIB + 8 - MAPPED_CORNER_TYPE.len());
    assert!(output.starts_with("---\nlabel: a"));
    assert!(output.ends_with("bc\n"));
    assert!(!output.contains('\r'));
    drop(output);

    let (over, over_peak) = mapped_corner(1);
    eprintln!("mapped corner heap (B): MAX={peak}, MAX+1={over_peak}");
    assert_eq!(
        over.expect_err("output cap error").to_string(),
        "resource limit exceeded: output exceeds maximum size of 52428800 bytes"
    );
    // The control holds the 50 MiB output and stays within the compile budget plus slack.
    assert!(
        (50 * MIB..=200 * MIB + SLACK).contains(&peak),
        "mapped corner control: {peak} B"
    );
    // One more output byte is refused, so its peak is at most 1 MiB above the control.
    assert!(
        over_peak <= peak + MIB,
        "the refused corner grows {over_peak} B (control: {peak} B)"
    );
}

fn assert_compile_memory_error(result: Result<CompileResult, MdsError>, what: &str) {
    let error = result.expect_err(what).serialize();
    assert_eq!(error.code, "mds::resource_limit", "{what}");
    assert_eq!(
        error.message, "resource limit exceeded: compile memory exceeds maximum of 209715200 bytes",
        "{what}"
    );
}

/// A module whose tree estimate passes the budget is refused after the lexer and
/// before the parse, so its tree is never built.
fn assert_refused_tree_is_never_built() {
    // `\{{a` is two tokens per four bytes.
    let past = "\\{{a".repeat(1 << 17);
    let estimate = tree_estimate(&past);
    assert!(estimate > 200 * MIB, "estimate: {estimate} B");
    let (result, peak) = compile_measured(past.clone());
    let bound = LEXER_PEAK_PER_BYTE * past.len();
    eprintln!(
        "refused tree heap (B): source={}, estimate={estimate}, peak={peak}, bound={bound}",
        past.len()
    );
    assert_compile_memory_error(result, "tree estimate past the budget");
    assert!(peak <= bound, "the refused module grows {peak} B");

    // Control: about half the source fits the budget, so its tree is built.
    let (result, control) = compile_measured("\\{{a".repeat((1 << 16) + 1));
    eprintln!("admitted tree heap (B): peak={control}");
    assert!(result.is_ok());
    assert!(control > bound, "the admitted module grows {control} B");
}

/// Cached imports that keep their trees reach the budget, and the import that passes
/// it is refused before its tree is built. The estimate of each cached module is at
/// least the bytes that the module keeps, so the peak stays within the budget plus
/// the slack.
fn assert_cached_trees_share_one_limit() {
    let budget = 200 * MIB;
    let line = format!("{}\n", "a".repeat(79));
    let dense = format!("@define f():\n{}\n@end\n", "\\{{a".repeat((1 << 14) + 1));
    let prose = line.repeat((1 << 20) / line.len());
    for (label, part) in [("dense", dense), ("prose", prose)] {
        let estimate = tree_estimate(&part);
        // Each import also keeps its source text in its origin, and its prompt text.
        let fits = budget / (estimate + 2 * part.len()) - 1;
        let past = budget / estimate + 1;
        let (control, control_peak) = imports_measured(&part, fits);
        assert!(control.is_ok(), "{label}: {fits} imports");
        let (result, peak) = imports_measured(&part, past);
        eprintln!(
            "cached tree heap (B): {label}: estimate={estimate}, {fits} imports \
             peak={control_peak}, {past} imports peak={peak}"
        );
        assert_compile_memory_error(result, label);
        // The allocator counts each cached module: each keeps a copy of its source.
        assert!(
            control_peak >= fits * part.len(),
            "{label}: {control_peak} B"
        );
        assert!(peak >= control_peak, "{label}: {peak} B");
        assert!(
            peak <= budget + SLACK,
            "{label}: {past} imports grow {peak} B (limit: {} B)",
            budget + SLACK
        );
    }
}

fn imports_measured(part: &str, count: usize) -> (Result<CompileResult, MdsError>, usize) {
    let mut root = String::new();
    let mut modules = HashMap::new();
    for i in 0..count {
        root.push_str(&format!("@import \"./part{i}.mds\" as part{i}\n"));
        modules.insert(format!("part{i}.mds"), part.to_owned());
    }
    modules.insert("main.mds".to_owned(), root + "root");
    peak_growth(|| mds::compile_virtual(modules, "main.mds", None))
}

/// The lexer finishes before the parser rejects the first directive.
fn assert_lexer_peak(label: &str, source: &str) {
    let (result, peak) = peak_growth(|| mds::scan_imports(source));
    let error = result.expect_err("unknown directive").serialize();
    assert_eq!(error.code, "mds::syntax");
    assert!(error.message.contains("unknown directive: @x"), "{error:?}");
    eprintln!(
        "lexer heap (B): {label}: source={}, peak={peak}",
        source.len()
    );
    assert!(
        peak <= LEXER_PEAK_PER_BYTE * source.len(),
        "{label}: lexer peak {peak} B for {} B of source",
        source.len()
    );
}

fn assert_syntax_tree_peaks() {
    // Each four bytes in the densest text shape make two nodes. The token and node
    // counts are just above a power of two, so a vector can hold almost twice its length.
    let dense = "\\{{a".repeat((1 << 14) + 1);
    let function = format!("@define f():\n{dense}\n@end\n");
    let block = format!("@block b:\n{dense}\n@end\n");
    let levels = format!("{}{}", "@if a:\n".repeat(63), "@end\n".repeat(63));
    let nested = format!("---\na: ''\n---\n{}", levels.repeat(87));

    let (root_result, root_peak) = compile_measured(dense.clone());
    assert!(root_result
        .unwrap()
        .into_markdown()
        .unwrap()
        .starts_with("{{a{{a"));
    let (function_result, function_peak) = compile_measured(function.clone());
    // The copy of the function body is part of the measure.
    assert!(
        function_peak > root_peak,
        "function body {function_peak} B, root text {root_peak} B"
    );
    let cases = [
        (
            "uncalled function body",
            (function_result, function_peak),
            function.len(),
        ),
        ("imported text", imports_measured(&dense, 1), dense.len()),
        (
            "imported block default",
            imports_measured(&block, 1),
            block.len(),
        ),
        (
            "nested @if blocks",
            compile_measured(nested.clone()),
            nested.len(),
        ),
    ];
    for (label, (result, peak), len) in cases {
        let per_byte = peak.div_ceil(len);
        eprintln!("syntax tree heap (B): {label}: source={len}, peak={peak}, per byte={per_byte}");
        assert!(result.is_ok(), "{label}");
        assert!(
            peak <= TREE_PEAK_PER_BYTE * len,
            "{label}: {peak} B for {len} B of source"
        );
    }

    assert_lexer_peak("dense text", &format!("@x\n{dense}"));

    // Each further import adds one cached module, which keeps its tree.
    let peaks = [1, 2, 3].map(|count| {
        let (result, peak) = imports_measured(&function, count);
        assert!(result.is_ok(), "{count} imports");
        peak
    });
    let kept = peaks[2] - peaks[1];
    eprintln!(
        "cached module heap (B): source={}, peaks={peaks:?}, kept={kept}",
        function.len()
    );
    assert!(
        kept <= TREE_KEPT_PER_BYTE * function.len(),
        "a cached module keeps {kept} B"
    );

    // The tree estimate (`tree_estimate`) is at least the peak and the kept bytes of
    // each shape. The prose shapes set the text factor, the `\{{a` shapes the token
    // factor and the expression shapes the expression factor. Shapes whose estimate
    // would take more than a third of the budget repeat fewer times, so that three
    // cached imports of each still fit. Each count stays just past a power of two.
    let falsy = "---\na: ''\n---\n";
    let n = (1 << 14) + 1;
    let quarter = (1 << 12) + 1;
    let line = format!("{}\n", "a".repeat(79));
    let mut text = line.repeat((1 << 20) / line.len() + 1);
    text.truncate((1 << 20) + 1);
    // 2^18 + 1 characters of four bytes each: the lexer holds one character per four bytes.
    let wide = char::from_u32(0x1F600)
        .unwrap()
        .to_string()
        .repeat((1 << 18) + 1);
    let params = |count: usize| {
        (0..count)
            .map(|i| format!("p{i}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let callee = |count: usize| format!("{falsy}@define f({}):\n@end\n", params(count));
    let call = |count: usize| format!("{{{{f({})}}}}", vec!["a"; count].join(","));
    let path = |segments: usize, count: usize| {
        let levels = segments - 1;
        let interpolation = format!("{{{{{}}}}}", vec!["a"; segments].join("."));
        let (open, close) = ("{a: ".repeat(levels), "}".repeat(levels));
        (
            format!("---\na: {open}x{close}\n---\n"),
            interpolation.repeat(count),
        )
    };
    let mixed = ["a&&a"; 8].join("||");
    // Nine `||` operands fill 9 of 16 slots, and each `&&` pair fills 2 of 4 slots.
    let mixed9 = format!("{}||a||a", ["a&&a"; 7].join("||"));
    let condition = |test: &str| format!("@if {test}:\n@end\n").repeat(quarter);
    let nesting = |test: &str, count: usize| {
        let open = format!("@if {test}:\n").repeat(63);
        format!("{open}{}", "@end\n".repeat(63)).repeat(count)
    };
    let elseifs = |test: &str| {
        let branches = format!("@elseif {test}:\n").repeat(256);
        format!("@if a:\n{branches}@end\n").repeat(17)
    };
    let nested_call = format!("{{{{{}a{}}}}}", "f(".repeat(64), ")".repeat(64));
    let prose_unit = format!("{}{{{{a}}}}", "a".repeat(75));
    let identity = format!("{falsy}@define f(p):\n{{{{p}}}}\n@end\n");
    let (path2_frontmatter, path2) = path(2, n);
    let (path32_frontmatter, path32) = path(32, quarter);
    // (label, prefix, body): each expression body is measured at the top level, in an
    // uncalled `@define` and in a `@block`. A module keeps a second copy of those bodies.
    let expressions = [
        ("nested @if blocks", falsy.to_owned(), nesting("a", 87)),
        (
            "nested @if, && and ||",
            falsy.to_owned(),
            nesting(&mixed, 65),
        ),
        (
            "nested @if, 9 || operands",
            falsy.to_owned(),
            nesting(&mixed9, 65),
        ),
        ("{{a}}", falsy.to_owned(), "{{a}}".repeat(n)),
        ("call, 1 argument", callee(1), call(1).repeat(n)),
        ("call, 5 arguments", callee(5), call(5).repeat(n)),
        ("call, 513 arguments", callee(513), call(513).repeat(65)),
        ("dotted path, 2 segments", path2_frontmatter, path2),
        ("dotted path, 32 segments", path32_frontmatter, path32),
        (
            "16 operands, &&",
            falsy.to_owned(),
            condition(&["a"; 16].join("&&")),
        ),
        (
            "16 operands, ||",
            falsy.to_owned(),
            condition(&["a"; 16].join("||")),
        ),
        (
            "16 operands, && and ||",
            falsy.to_owned(),
            condition(&mixed),
        ),
        (
            "16 operands, 9 || operands",
            falsy.to_owned(),
            condition(&mixed9),
        ),
        ("256 @elseif branches", falsy.to_owned(), elseifs("a")),
        (
            "256 @elseif branches, && and ||",
            falsy.to_owned(),
            elseifs(&mixed),
        ),
        (
            "256 @elseif branches, 9 || operands",
            falsy.to_owned(),
            elseifs(&mixed9),
        ),
        (
            "nested calls, 64 levels",
            identity,
            nested_call.repeat((1 << 10) + 1),
        ),
        (
            "prose, one {{a}} per 80 bytes",
            falsy.to_owned(),
            prose_unit.repeat((1 << 13) + 1),
        ),
    ];
    let fence_shapes = [
        ("dense fence conditionals", "@if a:\n@end\n"),
        (
            "alternating fence content and directives",
            "@if a:\nx\n@end\nx\n",
        ),
    ];
    // (label, expression shape, source)
    let mut shapes = vec![
        ("prose text".to_owned(), false, text.clone()),
        (
            "prose in @define".to_owned(),
            false,
            format!("@define f():\n{text}\n@end\n"),
        ),
        (
            "prose in @block".to_owned(),
            false,
            format!("@block b:\n{text}\n@end\n"),
        ),
        ("prose, 4-byte characters".to_owned(), false, wide),
        ("dense text".to_owned(), false, dense.clone()),
        ("dense in @define".to_owned(), false, function.clone()),
        ("dense in @block".to_owned(), false, block.clone()),
        (
            "@define in @block".to_owned(),
            false,
            format!("@block b:\n{function}@end\n"),
        ),
    ];
    for (label, prefix, body) in expressions {
        let in_define = format!("{prefix}@define g():\n{body}\n@end\n");
        let in_block = format!("{prefix}@block g:\n{body}\n@end\n");
        shapes.push((label.to_owned(), true, format!("{prefix}{body}")));
        shapes.push((format!("{label}, in @define"), true, in_define));
        shapes.push((format!("{label}, in @block"), true, in_block));
    }

    for (label, unit) in fence_shapes {
        let fence = format!("``` +mds\n{}```\n", unit.repeat(quarter));
        assert_lexer_peak(label, &format!("@x\n{fence}"));
        shapes.push((label.to_owned(), true, format!("{falsy}{fence}")));
    }

    let indented_prefix = "---\na: ''\nindented-directives: true\n---\n";
    let indent = " ".repeat(64);
    let pairs = format!("{indent}@if a:\n{indent}@end\n").repeat((1 << 11) + 1);
    let label = "dense indented conditionals";
    assert_lexer_peak(label, &format!("{indented_prefix}@x\n{pairs}"));
    shapes.push((label.to_owned(), true, format!("{indented_prefix}{pairs}")));

    let long_line = format!("@#{}\n", " @if {{a}}".repeat((1 << 13) + 1));
    let grouped_shapes = [[
        ("dense comment lines".to_owned(), false, "@#\n".repeat(n)),
        ("long comment lines".to_owned(), false, long_line.repeat(9)),
    ]];
    for (label, _, source) in grouped_shapes.iter().flatten() {
        assert_lexer_peak(label, &format!("@x\n{source}"));
    }
    assert_eq!(shapes.len() + grouped_shapes.len(), 66);

    // One compile charges the estimate and the read text (one byte per source byte)
    // together before the parse; the source file cap also applies. A reused cache keeps
    // the estimate and the prompt text of each cached module for its whole life. The
    // largest source in bytes is floor(budget * len / (estimate + charge per unit)).
    let budget = 200 * MIB;
    let ceilings = |est: usize, len: usize, output: usize| {
        let scaled = |per_unit: usize| (budget as u128 * len as u128 / per_unit as u128) as usize;
        (scaled(est + len).min(10 * MIB), scaled(est + output))
    };
    let mut lowest = (usize::MAX, String::new(), usize::MAX);
    let mut least_margin = (usize::MAX, String::new());
    let inputs = shapes
        .into_iter()
        .chain(grouped_shapes.into_iter().flatten());
    for (label, expression, source) in inputs {
        let (tokens, expr) = token_stats(&source);
        let est = tree_estimate(&source);
        let (result, entry) = compile_measured(source.clone());
        let output = match result {
            Ok(result) => result.into_markdown().unwrap().len(),
            Err(error) => panic!("{label}: {error}"),
        };
        let peaks = [1, 2, 3].map(|count| {
            let (result, peak) = imports_measured(&source, count);
            assert!(result.is_ok(), "{label}: {count} imports");
            peak
        });
        let kept = peaks[2].saturating_sub(peaks[1]);
        let need = entry.max(peaks[0]).max(kept);
        eprintln!(
            "tree estimate: {label}: source={}, tokens={tokens}, expression={expr}, \
             output={output}, entry peak={entry}, import peak={}, kept={kept}, \
             estimate={est}, margin={}",
            source.len(),
            peaks[0],
            est as i64 - need as i64
        );
        assert!(est >= need, "{label}: estimate {est} B, measure {need} B");
        least_margin = least_margin.min((est - need, label.clone()));
        if expression {
            let (one, life) = ceilings(est, source.len(), output);
            lowest = lowest.min((one, label, life));
        }
    }
    eprintln!(
        "tree estimate: least margin {} B ({})",
        least_margin.0, least_margin.1
    );
    let (k_tok, k_expr, k_text) = tree_factors();
    let units = [
        ("dense \\{{a", 2, 0, 4, 3),
        ("shortest comment lines", 1, 0, 3, 0),
        ("{{a}} with a = ''", 1, 1, 5, 0),
        ("prose", 0, 0, 1, 1),
        ("prose, one {{a}} per 80 bytes", 2, 1, 80, 75),
    ];
    for (label, tokens, expr, len, output) in units {
        let est = k_tok * tokens + k_expr * expr + k_text * len;
        let (one, life) = ceilings(est, len, output);
        eprintln!("ceiling: {label}: one compile={one}, reused cache life={life}");
    }
    eprintln!(
        "ceiling: lowest expression shape: {}: one compile={}, reused cache life={}",
        lowest.1, lowest.0, lowest.2
    );
}

#[test]
fn compile_peak_heap_stays_within_each_bound() {
    let source = include_str!("memory_bound.rs");
    assert_eq!(test_count(source), 1);
    assert_eq!(
        test_count(&format!("{source}\n#[test]\nfn extra() {{}}\n")),
        2
    );
    // The factor reader finds a planted constant, and only that name.
    let planted = "pub(crate) const PLANTED: usize = 1_024;\n";
    assert_eq!(const_value(planted, "PLANTED"), Some(1024));
    assert_eq!(const_value(planted, "OTHER"), None);
    let (k_tok, k_expr, k_text) = tree_factors();
    assert!(k_tok > 0 && k_expr > 0 && k_text > 0);

    // The tree estimate proof counts tokens with `token_stats`, so it must agree with
    // the lexer. `resolver_tests.rs` checks the lexer against these samples; its text
    // must hold each sample with the same counts.
    let resolver_tests = include_str!("../src/resolver_tests.rs");
    for (sample, tokens, expr) in LEXER_SAMPLES {
        assert_eq!(token_stats(sample), (tokens, expr), "{sample:?}");
        let entry = format!("({sample:?}, {tokens}, {expr}),");
        assert!(
            resolver_tests.contains(&entry),
            "resolver_tests.rs must hold the sample {entry}"
        );
    }

    // Supply the text through a variable to stay below the source file cap.
    let modules = HashMap::from([("main.mds".to_string(), "{{body}}".to_string())]);
    let vars = HashMap::from([("body".to_string(), Value::String("a".repeat(40 * MIB)))]);
    let (control, control_peak) =
        peak_growth(move || mds::compile_virtual(modules, "main.mds", Some(vars)));
    assert_eq!(
        control.unwrap().into_markdown().unwrap().len(),
        40 * MIB + 1
    );
    assert!(control_peak >= 40 * MIB, "control peak: {control_peak} B");

    let (flat_result, flat) = compile_measured(nested_if_source(0));
    let (nested_result, nested) = compile_measured(nested_if_source(4));
    let growth = nested.saturating_sub(flat);
    eprintln!("peak heap (B): control={control_peak}, D=0={flat}, D=4={nested}, growth={growth}");
    let message = "resource limit exceeded: output exceeds maximum size of 52428800 bytes";
    for (depth, result) in [(0, flat_result), (4, nested_result)] {
        assert_eq!(
            result.expect_err("output cap error").to_string(),
            message,
            "D={depth}"
        );
    }
    assert!(
        growth <= CAP_PASS + SLACK,
        "D=4 adds {growth} B to the peak (limit: {} B)",
        CAP_PASS + SLACK
    );

    assert_nested_function_peak();
    assert_message_edge_trim_peak();
    assert_small_messages_do_not_keep_padding();
    assert_small_markdown_does_not_keep_padding();
    assert_mapped_output_peak();
    assert_join_refusal_precedes_result_allocation();
    assert_over_cap_upper_does_not_build_its_result();
    assert_over_cap_lower_with_sigma_does_not_build_its_result();
    assert_value_peaks();
    assert_unique_is_charged_before_it_copies();
    assert_message_role_peak();
    assert_mapped_max_output_with_frontmatter();
    assert_imported_prompts_share_one_limit();
    assert_alias_frontmatter_shares_one_limit();
    assert_extends_chain_trees_share_one_limit();
    assert_data_items_share_one_limit();
    assert_refused_tree_is_never_built();
    assert_cached_trees_share_one_limit();
    assert_syntax_tree_peaks();
}
