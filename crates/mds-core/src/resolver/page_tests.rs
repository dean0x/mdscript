use super::read_page;
use crate::evaluator::budget::MemBudget;
use crate::{MdsError, ModuleRef, Value, VirtualFs};
use std::collections::HashMap;

fn read(key: &str, source: &str) -> Result<HashMap<String, Value>, MdsError> {
    let fs = VirtualFs::new(HashMap::new());
    let page = read_page(
        &fs,
        ModuleRef::keyed(key).typed(key),
        source,
        &mut MemBudget::default(),
    )?;
    let Value::Object(value) = page.into_value("rules/a".to_owned()) else {
        panic!("expected a page object");
    };
    Ok(value)
}

fn page(source: &str) -> Result<HashMap<String, Value>, MdsError> {
    read("knowledge/rules/a.md", source)
}

#[test]
fn body_keeps_tabs_mixed_line_ends_and_final_line_break() {
    let body = "\tHello\r\n@if literal:\n{{literal}}\r\n";
    let value = page(&format!("---\r\ntype: Rule\r\ntitle: One\r\n---\r\n{body}")).unwrap();
    assert_eq!(value["body"], Value::from(body));
    assert_eq!(value["type"], Value::from("Rule"));
    assert_eq!(value["id"], Value::from("rules/a"));
    assert_eq!(value["path"], Value::from("knowledge/rules/a.md"));
    assert_eq!(
        value["meta"],
        Value::from(HashMap::from([
            ("type".to_owned(), Value::from("Rule")),
            ("title".to_owned(), Value::from("One")),
        ]))
    );
    assert_eq!(
        page("---\ntype: Rule\n---").unwrap()["body"],
        Value::from("")
    );
}

#[test]
fn markdown_output_normalizes_the_page_body_after_value_conversion() {
    let page = page("---\ntype: Rule\n---\nFirst\r\nSecond  \r\n\r\n").unwrap();
    let vars = HashMap::from([("a".to_owned(), Value::Object(page))]);
    let output = crate::compile_str_with("{{a.body}}\n", None, Some(vars))
        .unwrap()
        .into_markdown()
        .unwrap();
    assert_eq!(output, "First\nSecond\n");
}

#[test]
fn page_shape_refusals_name_the_reason() {
    let bom = char::from_u32(0xfeff).unwrap();
    let bom_page = format!("{bom}---\ntype: Rule\n---\n");
    for (source, reason) in [
        ("body", "missing opening frontmatter fence"),
        ("---", "missing opening frontmatter fence"),
        (&bom_page, "missing opening frontmatter fence"),
        ("---\ntype: Rule", "unclosed frontmatter"),
        ("---\ntype: Rule\n----\n", "unclosed frontmatter"),
        ("---\ntype: Rule\n---\r", "unclosed frontmatter"),
        ("---\n- type: Rule\n---\n", "frontmatter must be a mapping"),
        ("---\nRule\n---\n", "frontmatter must be a mapping"),
        ("---\ntitle: One\n---\n", "type must be a non-empty string"),
        ("---\ntype: ''\n---\n", "type must be a non-empty string"),
        ("---\ntype: null\n---\n", "type must be a non-empty string"),
        ("---\ntype: 3\n---\n", "type must be a non-empty string"),
    ] {
        let err = page(source).unwrap_err().serialize();
        assert_eq!(err.code, "mds::import");
        assert!(err
            .message
            .contains(&format!("is not an OKF page: {reason}")));
    }
}

#[test]
fn reserved_bundle_filenames_are_not_pages() {
    let source = "---\ntype: Rule\n---\n";
    for key in ["knowledge/index.md", "knowledge/log.md"] {
        let err = read(key, source).unwrap_err().serialize();
        assert_eq!(err.code, "mds::import");
        assert!(err.message.contains("index.md and log.md are not pages"));
    }
    assert!(read("knowledge/Index.md", source).is_ok());
}

#[test]
fn tags_keep_scalar_and_list_item_types() {
    for (yaml, expected) in [
        ("tags: approval\n", vec![Value::from("approval")]),
        ("tags: 'a, b'\n", vec![Value::from("a, b")]),
        (
            "tags: [3, true, done]\n",
            vec![Value::from(3), Value::from(true), Value::from("done")],
        ),
        ("tags: 3\n", vec![Value::from(3)]),
        ("", vec![]),
        ("tags: null\n", vec![]),
        ("tags: ''\n", vec![]),
        ("tags: []\n", vec![]),
    ] {
        let value = page(&format!("---\ntype: Rule\n{yaml}---\n")).unwrap();
        assert_eq!(value["tags"], Value::Array(expected));
    }
}

#[test]
fn status_is_a_string_with_a_stable_default() {
    for (yaml, expected) in [
        ("", "stable"),
        ("status: null\n", "stable"),
        ("status: ''\n", "stable"),
        ("status: draft\n", "draft"),
        ("status: review\n", "review"),
        ("status: 1\n", "1"),
        ("status: 1.50\n", "1.5"),
        ("status: true\n", "true"),
    ] {
        let value = page(&format!("---\ntype: Rule\n{yaml}---\n")).unwrap();
        assert_eq!(value["status"], Value::from(expected));
    }
}

#[test]
fn numeric_page_status_compares_as_text() {
    let page = page("---\ntype: Rule\nstatus: 1\n---\n").unwrap();
    let vars = HashMap::from([("a".to_owned(), Value::Object(page))]);
    let output = crate::compile_str_with("@if a.status == \"1\":\nMatch\n@end\n", None, Some(vars))
        .unwrap()
        .into_markdown()
        .unwrap();
    assert_eq!(output, "Match\n");
}

#[test]
fn list_and_mapping_status_are_refused() {
    for status in ["[draft]", "{state: draft}"] {
        let err = page(&format!("---\ntype: Rule\nstatus: {status}\n---\n"))
            .unwrap_err()
            .serialize();
        assert_eq!(err.code, "mds::data");
        assert!(err.message.contains("knowledge/rules/a.md"));
        assert!(err.message.contains("field \"status\""));
    }
}

fn assert_data_error(key: &str, source: &str, field: &str, omitted: &str) {
    let Err(err) = read(key, source) else {
        panic!("expected a page data refusal");
    };
    let err = err.serialize();
    assert!(
        !err.message.contains(omitted),
        "the diagnostic must not show the value"
    );
    assert_eq!(err.code, "mds::data");
    assert!(err
        .message
        .contains(crate::escape_path_for_message(key).as_ref()));
    assert!(err.message.contains(&format!("field \"{field}\"")));
    assert!(err.span.is_none());
}

#[test]
fn forbidden_characters_in_body_and_metadata_are_refused_without_values() {
    let key = "rules/a\t.md";
    let omitted = "VALUE_SENTINEL";
    for point in [0x001b, 0x202e, 0x2028] {
        let ch = char::from_u32(point).unwrap();
        let yaml_char = format!("\\U{point:08X}");
        let text = format!("\"{omitted}{yaml_char}\"");
        for (source, field) in [
            (
                format!("---\ntype: Rule\n---\n{omitted}{ch}"),
                "body".to_owned(),
            ),
            (
                format!("---\ntype: Rule\nnotes: [{{text: {text}}}]\n---\n"),
                "notes[0].text".to_owned(),
            ),
            (
                format!("---\ntype: Rule\nnotes: [{{\"key{yaml_char}\": {omitted}}}]\n---\n"),
                format!(
                    "notes[0].key{}",
                    crate::sanitize_control_chars_wire(&ch.to_string())
                ),
            ),
            (format!("---\ntype: {text}\n---\n"), "type".to_owned()),
            (
                format!("---\ntype: Rule\nstatus: {text}\n---\n"),
                "status".to_owned(),
            ),
            (
                format!("---\ntype: Rule\ntags: [{text}]\n---\n"),
                "tags[0]".to_owned(),
            ),
        ] {
            assert_data_error(key, &source, &field, omitted);
        }
    }
}

#[test]
fn a_lone_cr_is_not_a_page_line_ending() {
    assert_data_error(
        "a.md",
        "---\ntype: Rule\n---\nfirst\rsecond",
        "body",
        "first",
    );
}

#[test]
fn page_yaml_errors_name_the_page_but_omit_yaml_text() {
    let key = "rules/a\t.md";
    let omitted = "VALUE_SENTINEL";
    for raw in [
        format!("{omitted}: one\n{omitted}: two\n"),
        format!("{omitted}: [unclosed\n"),
        format!("notes: [{{1: {omitted}}}]\n"),
    ] {
        let Err(err) = read(key, &format!("---\ntype: Rule\n{raw}---\n")) else {
            panic!("expected a page YAML refusal");
        };
        let err = err.serialize();
        assert!(
            !err.message.contains(omitted),
            "the diagnostic must not show YAML text"
        );
        assert_eq!(err.code, "mds::yaml");
        assert!(err
            .message
            .contains(crate::escape_path_for_message(key).as_ref()));
        assert!(err.span.is_none());
    }
}

#[test]
fn page_metadata_applies_data_number_and_value_depth_limits() {
    let metadata = "---\ntype: Rule\nnumber: 4\n---\n";
    assert_eq!(
        page(metadata).unwrap()["meta"],
        Value::from(HashMap::from([
            ("type".to_owned(), Value::from("Rule")),
            ("number".to_owned(), Value::from(4)),
        ]))
    );
    for number in [".inf", "9007199254740993"] {
        let source = metadata.replace("number: 4", &format!("number: {number}"));
        assert_data_error("a.md", &source, "number", number);
    }
    let lists = "[".repeat(crate::value::MAX_VALUE_DEPTH);
    let closes = "]".repeat(crate::value::MAX_VALUE_DEPTH);
    let source = format!("---\ntype: Rule\nnested: {lists}0{closes}\n---\n");
    let err = page(&source).unwrap_err().serialize();
    assert_eq!(err.code, "mds::data");
    assert!(err
        .message
        .contains("value nesting exceeds maximum depth of 64"));
}

#[test]
fn page_parser_respects_the_remaining_compile_budget() {
    let fs = VirtualFs::new(HashMap::new());
    let module = ModuleRef::keyed("a.md").typed("a.md");
    let source = "---\ntype: Rule\n---\n";
    let mut mem = MemBudget::default();
    assert!(read_page(&fs, module, source, &mut mem).is_ok());
    mem.headroom = 1;
    let Err(err) = read_page(&fs, module, source, &mut mem) else {
        panic!("expected a compile memory refusal");
    };
    assert_eq!(err.serialize().code, "mds::resource_limit");
    assert_eq!(mem.mark(), 0);
}
