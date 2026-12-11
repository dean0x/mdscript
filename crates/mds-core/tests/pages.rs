use mds::{check_marker_agreement, check_module_type, compile_str, ModuleRef};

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
