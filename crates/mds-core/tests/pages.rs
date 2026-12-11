use std::collections::HashMap;
use std::fs;

use mds::{
    check_marker_agreement, check_module_type, compile_str, compile_virtual, ModuleCache,
    ModuleRef, Value,
};

const PAGE: &str =
    "---\ntype: Rule\ntitle: Approve\n---\n@if x:\n@import \"./absent.mds\"\n{{x}}\n";
const ALIAS: &str = "@import \"./note.md\" as note\n";
const MODULE: &str = "---\ntype: mds\n---\nModule.\n";
const MODULE_FORMS: &[&str] = &[
    "@import \"./note.md\"\n",
    "@import {prompt} from \"./note.md\"\n",
    "@export get from \"./note.md\"\n",
    "@export * from \"./note.md\"\n",
    "---\nimports: [{path: ./note.md}]\n---\n",
    "---\nimports: [{path: ./note.md, as: note}]\n---\n",
    "---\nimports: [{path: ./note.md, names: [prompt]}]\n---\n",
    "@extends \"./note.md\"\n",
];

fn files<const N: usize>(items: [(&str, &str); N]) -> HashMap<String, String> {
    items
        .map(|(key, text)| (key.to_owned(), text.to_owned()))
        .into()
}

#[test]
fn page_alias_renders_title_and_literal_body_on_virtual_and_native_inputs() {
    let main = format!("{ALIAS}{{{{note.meta.title}}}}\n{{{{note.body}}}}");
    let expected = "Approve\n@if x:\n@import \"./absent.mds\"\n{{x}}\n";
    let virtual_output = ModuleCache::virtual_fs(files([("note.md", PAGE)]))
        .resolve_source_intrinsic(&main, "", &HashMap::new(), &mut Vec::new())
        .unwrap();
    assert_eq!(
        virtual_output,
        mds::CompiledOutput::Markdown(expected.to_owned())
    );

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".mdsroot"), "").unwrap();
    fs::write(dir.path().join("note.md"), PAGE).unwrap();
    let entry = dir.path().join("main.mds");
    fs::write(&entry, &main).unwrap();
    let native_output = ModuleCache::native()
        .resolve_path_intrinsic(entry.to_str().unwrap(), &HashMap::new(), &mut Vec::new())
        .unwrap();
    assert_eq!(
        native_output,
        mds::CompiledOutput::Markdown(expected.to_owned())
    );

    let module = PAGE.replacen("type: Rule", "type: mds", 1);
    let err = compile_virtual(
        files([("main.mds", &main), ("note.md", &module)]),
        "main.mds",
        None,
    )
    .unwrap_err()
    .serialize();
    assert_eq!(err.code, "mds::syntax");
}

#[test]
fn module_only_edges_refuse_pages_before_parsing_the_body() {
    for main in MODULE_FORMS {
        let err = compile_virtual(
            files([("main.mds", main), ("note.md", PAGE)]),
            "main.mds",
            None,
        )
        .unwrap_err()
        .serialize();
        assert_eq!(err.code, "mds::import", "{main}: {err:?}");
        assert_eq!(
            err.help.as_deref(),
            Some("a page is data; use @import \"<path>\" as <name>")
        );
    }
}

#[test]
fn missing_alias_target_keeps_the_lookup_code_and_import_line() {
    let main = format!("# Title\n{ALIAS}");
    let err = compile_virtual(files([("main.mds", &main)]), "main.mds", None)
        .unwrap_err()
        .serialize();
    assert_eq!(err.code, "mds::module_not_found");
    assert_eq!(err.span.unwrap().line, Some(2));

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".mdsroot"), "").unwrap();
    let entry = dir.path().join("main.mds");
    fs::write(&entry, &main).unwrap();
    let err = mds::compile(&entry, None).unwrap_err().serialize();
    assert_eq!(err.code, "mds::file_not_found");
    assert_eq!(err.span.unwrap().line, Some(2));
}

#[test]
fn index_and_log_are_not_pages() {
    for name in ["index.md", "log.md"] {
        let main = format!("@import \"./{name}\" as note\n");
        let err = compile_virtual(files([("main.mds", &main), (name, PAGE)]), "main.mds", None)
            .unwrap_err()
            .serialize();
        assert_eq!(err.code, "mds::import");
        assert!(err.message.contains("index.md and log.md are not pages"));
    }
}

#[test]
fn malformed_page_shapes_report_a_fixed_reason_at_the_import() {
    let bom = char::from_u32(0xfeff).unwrap();
    let leading_bom = format!("{bom}{PAGE}");
    for (source, reason) in [
        ("Text\n", "missing opening frontmatter fence"),
        (&leading_bom, "missing opening frontmatter fence"),
        ("---\ntype: Rule\n", "unclosed frontmatter"),
        ("---\n- Rule\n---\n", "frontmatter must be a mapping"),
        ("---\nRule\n---\n", "frontmatter must be a mapping"),
        ("---\ntype: ''\n---\n", "type must be a non-empty string"),
        ("---\ntype: null\n---\n", "type must be a non-empty string"),
        ("---\ntype: 3\n---\n", "type must be a non-empty string"),
    ] {
        let err = compile_virtual(
            files([("main.mds", ALIAS), ("note.md", source)]),
            "main.mds",
            None,
        )
        .unwrap_err()
        .serialize();
        assert_eq!(err.code, "mds::import");
        assert!(err.message.contains("note.md is not an OKF page:"));
        assert!(err.message.contains(reason));
        assert_eq!(err.span.unwrap().line, Some(1));
    }
}

#[test]
fn a_marked_markdown_module_keeps_module_imports_and_runtime_variables() {
    let runtime = Some(HashMap::from([(
        "note".to_owned(),
        Value::String("Runtime.".to_owned()),
    )]));
    let main = format!("{ALIAS}{{{{note}}}}\n@include note\n");
    let output = compile_virtual(
        files([("main.mds", &main), ("note.md", MODULE)]),
        "main.mds",
        runtime.clone(),
    )
    .unwrap()
    .into_markdown()
    .unwrap();
    assert_eq!(output, "Runtime.\nModule.\n");
    let err = compile_virtual(
        files([("main.mds", ALIAS), ("note.md", PAGE)]),
        "main.mds",
        runtime,
    )
    .unwrap_err()
    .serialize();
    assert_eq!(err.code, "mds::name_collision");
    for form in &MODULE_FORMS[..2] {
        let main = format!("{form}{{{{prompt}}}}\n");
        let output = compile_virtual(
            files([("main.mds", &main), ("note.md", MODULE)]),
            "main.mds",
            None,
        )
        .unwrap()
        .into_markdown()
        .unwrap();
        assert_eq!(output, "Module.\n");
    }
}

#[test]
fn page_entry_remains_not_mds() {
    let err = compile_virtual(files([("note.md", PAGE)]), "note.md", None)
        .unwrap_err()
        .serialize();
    assert_eq!(err.code, "mds::not_mds");
}

#[test]
fn every_compile_edge_checks_marker_agreement() {
    for header in [
        "---\ntype: mds # note\n---\n",
        "---\ntitle: \"first line\ntype: mds\nlast line\"\ntype: Rule\n---\n",
    ] {
        let source = format!("{header}@if x:\n@import \"./absent.mds\"\n");
        for main in MODULE_FORMS.iter().copied().chain([ALIAS]) {
            let err = compile_virtual(
                files([("main.mds", main), ("note.md", &source)]),
                "main.mds",
                None,
            )
            .unwrap_err()
            .serialize();
            assert_eq!(err.code, "mds::import", "{main}: {err:?}");
            assert!(err.message.contains("ambiguous module marker"));
        }
        let err = compile_virtual(files([("note.md", &source)]), "note.md", None)
            .unwrap_err()
            .serialize();
        assert_eq!(err.code, "mds::import");
        assert!(err.message.contains("ambiguous module marker"));
    }
}

#[test]
fn page_alias_rejects_names_already_claimed_in_the_same_scope() {
    for main in [
        "@import \"./note.md\" as type\n".to_owned(),
        format!("---\nnote: null\n---\n{ALIAS}"),
        format!("---\ndata:\n  note: ./absent.json\n---\n{ALIAS}"),
        format!("@define note():\nText.\n@end\n{ALIAS}"),
        format!("{ALIAS}@define note():\nText.\n@end\n"),
        format!("{ALIAS}{ALIAS}"),
        format!("@import \"./part.mds\" as note\n{ALIAS}"),
        format!("{ALIAS}@import \"./part.mds\" as note\n"),
        format!("{ALIAS}@import {{note}} from \"./part.mds\"\n"),
    ] {
        let err = ModuleCache::virtual_fs(files([
            ("main.mds", &main),
            ("note.md", PAGE),
            ("part.mds", "@define note():\nText.\n@end\n"),
        ]))
        .resolve_key("main.mds", &HashMap::new(), &mut Vec::new())
        .unwrap_err()
        .serialize();
        assert_eq!(err.code, "mds::name_collision", "{main}: {err:?}");
    }
}

#[test]
fn page_diagnostics_report_the_import_site_without_page_text() {
    let main = "@import \"./part.mds\" as part\n";
    let part = format!("One.\nTwo.\n{ALIAS}");
    let marker = "fixture-text-must-not-appear";
    for (page, code, detail) in [
        (
            format!("---\ntype: Rule\ntitle: [{marker}\n---\n"),
            "mds::yaml",
            "note.md",
        ),
        (
            format!("---\ntype: Rule\nnotes: [{{1: {marker}}}]\n---\n"),
            "mds::yaml",
            "mapping key",
        ),
        (
            format!("---\ntype: Rule\n---\n{marker}{}\n", char::from(27)),
            "mds::data",
            "body",
        ),
    ] {
        let err = compile_virtual(
            files([("main.mds", main), ("part.mds", &part), ("note.md", &page)]),
            "main.mds",
            None,
        )
        .unwrap_err();
        let serialized = err.serialize();
        assert!(!serialized.message.contains(marker));
        assert!(!format!("{err:?}").contains(marker));
        assert_eq!(serialized.code, code);
        assert!(serialized.message.contains("note.md"));
        assert!(serialized.message.contains(detail));
        assert_eq!(serialized.span.unwrap().line, Some(3));
    }
}

#[test]
fn page_members_cannot_supply_message_roles() {
    let page = "---\ntype: Rule\nrole: user\n---\n";
    for role in ["user", "{{note.meta.role}}"] {
        let main = format!("{ALIAS}@message {role}:\nContent.\n@end\n");
        let result = ModuleCache::virtual_fs(files([("note.md", page)])).resolve_source_intrinsic(
            &main,
            "",
            &HashMap::new(),
            &mut Vec::new(),
        );
        if role == "user" {
            assert!(result.is_ok());
        } else {
            assert_eq!(result.unwrap_err().serialize().code, "mds::data");
        }
    }
}

#[test]
fn marker_checks_disagree_in_both_directions() {
    let typed = "./note\t.md";
    let module = ModuleRef::keyed("/project/note.md").typed(typed);
    let escaped = mds::escape_path_for_message(typed);
    let hidden = "---\ntitle: \"first line\ntype: mds\nlast line\"\ntype: Rule\n---\n";
    let commented = "---\ntype: mds # note\n---\n";
    assert!(check_module_type(module, hidden).is_ok());
    assert!(check_module_type(module, commented).is_err());
    for source in [hidden, commented] {
        let err = check_marker_agreement(module, source)
            .unwrap_err()
            .serialize();
        assert_eq!(err.code, "mds::import");
        assert!(err.message.contains("ambiguous module marker"));
        assert!(err.message.contains(escaped.as_ref()));
        assert!(!err.message.contains(module.key));
    }
}

#[test]
fn matching_markers_pass_and_mds_keys_skip_the_check() {
    let module = ModuleRef::keyed("/project/note.md").typed("note.mds");
    for source in ["---\r\ntype: mds\r\n---\r\n", "---\ntype: Rule\n---\n"] {
        assert!(check_marker_agreement(module, source).is_ok());
    }
    let module = ModuleRef::keyed("/project/note.mds").typed("note.md");
    assert!(check_marker_agreement(module, "---\ntype: mds # note\n---\n").is_ok());
}

#[test]
fn broken_module_header_returns_its_yaml_error_before_any_body_scan() {
    let module = ModuleRef::keyed("/project/note.md").typed("./note.md");
    let header = "---\ntype: mds\ntitle: [unclosed\n---\n";
    let expected = compile_str(header).unwrap_err().serialize();
    assert_eq!(expected.code, "mds::yaml");
    let source = format!("{header}@import \"./absent.mds\"\n");
    let err = check_marker_agreement(module, &source)
        .unwrap_err()
        .serialize();
    assert_eq!(err.code, expected.code);
    assert_eq!(err.message, expected.message);

    // An unmarked file leaves the YAML diagnostic to the page reader.
    assert!(check_marker_agreement(module, &source.replace("type: mds", "type: Rule")).is_ok());
}

#[test]
fn a_false_closing_fence_does_not_clear_a_line_marked_header() {
    let module = ModuleRef::keyed("/project/note.md").typed("./note.md");
    let header = "---\ntype: mds\n----\n";
    let expected = compile_str(header).unwrap_err().serialize();
    assert_eq!(expected.code, "mds::syntax");
    let err = check_marker_agreement(module, header)
        .unwrap_err()
        .serialize();
    assert_eq!(err.code, expected.code);
    assert_eq!(err.message, expected.message);
}

#[test]
fn marker_agreement_propagates_resource_refusal_even_for_unmarked_files() {
    let module = ModuleRef::keyed("/project/note.md").typed("./note.md");
    for marker in ["mds", "Rule"] {
        let at_cap = format!(
            "type: {marker}\ntitle: {}\n",
            "a".repeat(1024 * 1024 - 15 - marker.len())
        );
        assert_eq!(at_cap.len(), 1024 * 1024);
        assert!(check_marker_agreement(module, &format!("---\n{at_cap}---\n")).is_ok());
        let source = format!("---\n{at_cap}\n---\n");
        let err = check_marker_agreement(module, &source).unwrap_err();
        assert_eq!(err.serialize().code, "mds::resource_limit");
    }
}
