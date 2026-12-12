use mds::{
    compile_step_str, compile_virtual, AllowItem, FetchContext, FetchState, MdsError,
    NetworkPolicy, Response, RunKey, Step, Value,
};

const MODULE_OUTPUT: &str = "---\ntype: mds\n---\nText.\n";

const MARKER: &str = "./fixture-marker.yml";
const BODY: &str = "Body\n";

fn compile(entry: &str, source: String) -> Result<String, MdsError> {
    compile_virtual(
        [
            (entry.into(), source),
            ("fixture-marker.yml".into(), "Local".into()),
        ]
        .into(),
        entry,
        None,
    )?
    .into_markdown()
}

#[test]
fn plain_data_headers_do_not_reach_output() {
    for (header, kept) in [
        (format!("data:\n  local: {MARKER}"), ""),
        (
            format!("data:\n# Data comment\n  local: {MARKER}"),
            "# Data comment\n",
        ),
        (format!("data: {{local: {MARKER}}}"), ""),
    ] {
        let info = format!("info: {MARKER}");
        let source = format!("---\n{header}\n{info}\n---\n{{{{local}}}}\n");
        let output = compile("main.mds", source).unwrap();
        assert_eq!(
            output,
            format!("---\n{kept}{info}\n---\nLocal\n"),
            "{header}"
        );
    }
}

#[test]
fn yaml_comments_stay_in_data_output_but_mds_body_comments_do_not() {
    let source = format!(
        "---\ndata:\n# YAML comment stays\n  local: {MARKER}\ninfo: kept\n---\n@# Body comment\n{{{{local}}}}\n"
    );
    assert_eq!(
        compile("main.mds", source).unwrap(),
        "---\n# YAML comment stays\ninfo: kept\n---\nLocal\n"
    );
}

#[test]
fn a_comment_above_markdown_frontmatter_does_not_enable_imports() {
    let entry = "@import \"./part.md\" as part\n@include part\n";
    let part = "---\ntype: mds\nname: Part\n---\n{{name}} text\n";
    let compile = |prefix| {
        compile_virtual(
            [
                ("main.mds".into(), entry.into()),
                ("part.md".into(), format!("{prefix}{part}")),
            ]
            .into(),
            "main.mds",
            None,
        )
    };
    assert_eq!(compile("").unwrap().into_markdown().unwrap(), "Part text\n");
    let error = compile("@# Before the header\n").unwrap_err();
    assert_eq!(error.source_name(), Some("main.mds"));
    let diagnostic = error.serialize();
    assert_eq!(diagnostic.code, "mds::import");
    assert!(diagnostic
        .message
        .contains("missing opening frontmatter fence"));
    let span = diagnostic.span.expect("the import must have a location");
    assert_eq!(span.line, Some(1));
}

#[test]
fn a_marker_in_an_okf_page_body_is_literal_data() {
    let source = "@# MDS comment\n@import \"./part.md\" as part\n{{part.body}}\n";
    let page = "---\ntype: Rule\n---\n@# literal page text\n";
    let result = compile_virtual(
        [
            ("main.mds".into(), source.into()),
            ("part.md".into(), page.into()),
        ]
        .into(),
        "main.mds",
        None,
    )
    .unwrap();
    assert_eq!(result.into_markdown().unwrap(), "@# literal page text\n");
}

#[test]
fn markdown_with_mds_type_strips_data() {
    let info = format!("info: {MARKER}");
    let source = format!("---\ntype: mds\ndata: {{local: {MARKER}}}\n{info}\n---\n{{{{local}}}}\n");
    assert_eq!(
        compile("main.md", source).unwrap(),
        format!("---\n{info}\n---\nLocal\n")
    );
}

#[test]
fn non_plain_data_key_forms_return_the_fixed_form_error() {
    let plain = format!("data: {{local: {MARKER}}}");
    let control = format!("---\n'info': {{local: {MARKER}}}\n---\n{BODY}");
    assert_eq!(compile("main.mds", control.clone()).unwrap(), control);
    for header in [
        format!("'data': {{local: {MARKER}}}"),
        format!("{{{plain}}}"),
    ] {
        let error = compile("main.mds", format!("---\n{header}\n---\n{BODY}"))
            .expect_err("a non-plain data key must fail")
            .serialize();
        assert_eq!(error.code, "mds::yaml", "{header}");
        assert_eq!(
            error.message,
            "YAML parse error: write `data:` at the start of a line"
        );
    }
}

#[test]
fn extends_merges_info_but_omits_both_data_headers() {
    let child = format!(
        "---\ndata: {{local: {MARKER}}}\ninfo: {{child: kept}}\n---\n@extends \"./base.mds\"\n"
    );
    let base = format!("---\ndata: {{base: {MARKER}}}\ninfo: {{base: kept}}\n---\n@block body:\n{{{{base}}}} {{{{local}}}}\n@end\n");
    let output = compile_virtual(
        [
            ("main.mds".into(), child),
            ("base.mds".into(), base),
            ("fixture-marker.yml".into(), "Local".into()),
        ]
        .into(),
        "main.mds",
        None,
    )
    .unwrap()
    .into_markdown()
    .unwrap();
    assert!(
        output.contains("info:\n  base: kept\n  child: kept\n"),
        "{output}"
    );
    assert!(output.ends_with("Local Local\n"), "{output}");
    assert!(!output.contains("data:"), "{output}");
    assert!(!output.contains(MARKER), "{output}");
}

#[test]
fn file_data_cannot_make_the_final_markdown_a_module() {
    let main = "---\ndata: {local: ./value.json}\n---\n{{local}}";
    let files = || {
        [
            ("main.mds".into(), main.into()),
            (
                "value.json".into(),
                serde_json::to_string(MODULE_OUTPUT).unwrap(),
            ),
        ]
        .into()
    };
    let control = [("local".into(), Value::String(MODULE_OUTPUT.into()))].into();
    let output = compile_virtual(
        [("main.mds".into(), main.into())].into(),
        "main.mds",
        Some(control),
    )
    .unwrap()
    .into_markdown()
    .unwrap();
    assert_eq!(output, MODULE_OUTPUT);
    let err = compile_virtual(files(), "main.mds", None)
        .unwrap_err()
        .serialize();
    assert_eq!(err.code, "mds::data");
    assert!(err.span.is_none());
}

#[test]
fn a_data_file_binding_refuses_a_literal_module_header() {
    let body = "---\ntype: mds\n---\n{{local}}\n";
    let vars = [("local".into(), Value::String("Local".into()))].into();
    let output = compile_virtual(
        [("main.mds".into(), format!("---\ntype: mds\n---\n{body}"))].into(),
        "main.mds",
        Some(vars),
    )
    .unwrap()
    .into_markdown()
    .unwrap();
    assert_eq!(output, "---\ntype: mds\n---\nLocal\n");

    let source = format!("---\ntype: mds\ndata: {{local: {MARKER}}}\n---\n{body}");
    let err = compile("main.mds", source).unwrap_err().serialize();
    assert_eq!(err.code, "mds::data");
    assert!(
        err.message.ends_with(
            "a compile that binds a page, data file or URL value cannot produce an MDS module; pass values as runtime variables"
        ),
        "{}",
        err.message
    );
}

#[test]
fn a_resumed_url_value_cannot_make_the_final_markdown_a_module() {
    let main = "---\ndata: {remote: 'https://fixture.example/value'}\n---\n{{remote}}";
    let policy = NetworkPolicy::new(vec![AllowItem::parse("fixture.example").unwrap()]).unwrap();
    let ctx = FetchContext::new(policy, RunKey::from_bytes([7; 32]));
    let run =
        |state: &FetchState| compile_step_str(main, None, None, Default::default(), &ctx, state);
    let Step::Need(requests) = run(&FetchState::new()).unwrap() else {
        panic!("expected the URL request");
    };
    let answer = |value| {
        FetchState::new()
            .with_response(
                requests[0].id(),
                Response::http(200, Vec::new(), serde_json::to_vec(value).unwrap()),
            )
            .unwrap()
    };
    let Step::Done(result) = run(&answer("Plain text.")).unwrap() else {
        panic!("expected a finished compile");
    };
    assert_eq!(result.into_markdown().unwrap(), "Plain text.\n");
    let err = run(&answer(MODULE_OUTPUT)).unwrap_err().serialize();
    assert_eq!(err.code, "mds::data");
}

#[test]
fn module_text_in_a_message_or_an_import_is_not_a_root_markdown_output() {
    let main = "@import \"./part.mds\" as part\n@message user:\n@include part\n@end\n";
    let part = format!("---\ndata: {{local: {MARKER}}}\n---\n{MODULE_OUTPUT}");
    let result = compile_virtual(
        [
            ("main.mds".into(), main.into()),
            ("part.mds".into(), part),
            ("fixture-marker.yml".into(), "Local".into()),
        ]
        .into(),
        "main.mds",
        None,
    )
    .unwrap();
    let mds::CompiledOutput::Messages(messages) = result.output else {
        panic!("expected messages output");
    };
    assert_eq!(messages[0].content, MODULE_OUTPUT.trim_end());
}
