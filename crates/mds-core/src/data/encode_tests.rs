use std::cell::Cell;
use std::collections::HashMap;

use super::decl::{BodyNode, BodyTemplate};
use super::encode::{
    check_header_value, encode_path_segment, encode_query, expand, request_body, scalar_text,
    EncodeRefusal, FieldLabel, Placement, Target,
};
use crate::error::MdsError;
use crate::evaluator::budget::MemBudget;
use crate::limits::{MAX_HEADER_VALUE_BYTES, MAX_REQUEST_BODY_BYTES, MAX_URL_BYTES};
use crate::value::Value;

const LABEL: FieldLabel<'static> = FieldLabel {
    module: "entry.mds",
    entry: "users",
    field: "url",
};

const EXACT: f64 = 9_007_199_254_740_992.0;

/// A value, then the exact bytes it gives in a path segment, a query part and a header
/// value, or the refusal. `None` for a header means the header refusal.
pub(super) type Vector = (
    String,
    Result<&'static str, EncodeRefusal>,
    &'static str,
    Option<&'static str>,
);

/// One value from each row of the shared vector table. `abc` is the control.
pub(super) fn vectors() -> Vec<Vector> {
    let refuse_header = None;
    vec![
        ("abc".into(), Ok("abc"), "abc", Some("abc")),
        ("a/b".into(), Ok("a%2Fb"), "a%2Fb", Some("a/b")),
        (
            "..".into(),
            Err(EncodeRefusal::DotSegment),
            "..",
            Some(".."),
        ),
        (".".into(), Err(EncodeRefusal::DotSegment), ".", Some(".")),
        (
            String::new(),
            Err(EncodeRefusal::EmptySegment),
            "",
            Some(""),
        ),
        ("x?y".into(), Ok("x%3Fy"), "x%3Fy", Some("x?y")),
        ("x#y".into(), Ok("x%23y"), "x%23y", Some("x#y")),
        ("a&b=c".into(), Ok("a%26b%3Dc"), "a%26b%3Dc", Some("a&b=c")),
        ("%2F".into(), Ok("%252F"), "%252F", Some("%2F")),
        (char::from(92).to_string(), Ok("%5C"), "%5C", Some("\\")),
        ("\r\n".into(), Ok("%0D%0A"), "%0D%0A", refuse_header),
        (
            ['\u{10d}', '\u{10a}'].iter().collect(),
            Ok("%C4%8D%C4%8A"),
            "%C4%8D%C4%8A",
            refuse_header,
        ),
    ]
}

fn one(name: &str, value: &str) -> HashMap<String, Value> {
    HashMap::from([(name.to_owned(), Value::String(value.to_owned()))])
}

fn expand_with(
    template: &str,
    target: Target,
    values: &HashMap<String, Value>,
) -> Result<String, MdsError> {
    expand(template, target, LABEL, &mut |path| {
        values
            .get(path)
            .ok_or_else(|| MdsError::undefined_var(path))
    })
}

fn data_reason(result: Result<String, MdsError>) -> String {
    match result {
        Err(err @ MdsError::Data { .. }) => err.to_string(),
        other => panic!("expected mds::data, got {other:?}"),
    }
}

#[test]
fn each_placement_encoder_gives_the_exact_bytes_or_its_refusal() {
    for (value, path, query, header) in vectors() {
        assert_eq!(
            encode_path_segment(&value).as_deref(),
            path.as_deref(),
            "{value:?}"
        );
        assert_eq!(encode_query(&value), query, "{value:?}");
        match header {
            Some(_) => assert_eq!(check_header_value(&value), Ok(()), "{value:?}"),
            None => assert_eq!(
                check_header_value(&value),
                Err(EncodeRefusal::HeaderByte),
                "{value:?}"
            ),
        }
    }
}

#[test]
fn every_vector_goes_through_expansion_into_path_query_and_header() {
    for (value, path, query, header) in vectors() {
        let values = one("v", &value);
        let url = expand_with("https://a.example/items/{{v}}", Target::Url, &values);
        match path {
            Ok(bytes) => assert_eq!(url.unwrap(), format!("https://a.example/items/{bytes}")),
            Err(refusal) => assert!(data_reason(url).ends_with(refusal.reason()), "{value:?}"),
        }
        let url = expand_with("https://a.example/items?q={{v}}&n=1", Target::Url, &values);
        assert_eq!(
            url.unwrap(),
            format!("https://a.example/items?q={query}&n=1"),
            "{value:?}"
        );
        let header_text = expand_with("Bearer {{v}}", Target::Header, &values);
        match header {
            Some(bytes) => assert_eq!(header_text.unwrap(), format!("Bearer {bytes}")),
            None => assert!(
                data_reason(header_text).ends_with(EncodeRefusal::HeaderByte.reason()),
                "{value:?}"
            ),
        }
    }
}

#[test]
fn an_encoder_refusal_names_the_module_entry_and_field() {
    let message = data_reason(expand_with(
        "https://a.example/{{v}}",
        Target::Url,
        &one("v", ".."),
    ));
    assert!(
        message.starts_with(r#"data error in "entry.mds", entry "users", field "url": "#),
        "{message}"
    );
}

/// The placement comes from the template text: a `?` in a value does not move the next
/// reference into the query.
#[test]
fn placement_comes_from_the_literal_template_never_from_a_value() {
    let mut values = one("a", "x?y");
    values.insert("b".into(), Value::String("..".into()));
    let refused = data_reason(expand_with(
        "https://a.example/{{a}}/{{b}}",
        Target::Url,
        &values,
    ));
    assert!(
        refused.ends_with(EncodeRefusal::DotSegment.reason()),
        "{refused}"
    );

    values.insert("b".into(), Value::String("abc".into()));
    assert_eq!(
        expand_with("https://a.example/{{a}}/{{b}}", Target::Url, &values).unwrap(),
        "https://a.example/x%3Fy/abc"
    );
    // After the first literal `?`, a dot value is query text.
    values.insert("b".into(), Value::String("..".into()));
    assert_eq!(
        expand_with("https://a.example/{{a}}?k={{b}}", Target::Url, &values).unwrap(),
        "https://a.example/x%3Fy?k=.."
    );
}

/// Inserted text is never scanned for references: one lookup per reference in the template.
#[test]
fn each_value_is_inserted_once_and_never_scanned_again() {
    let values = HashMap::from([
        ("a".to_owned(), Value::String("{{b}}".into())),
        ("b".to_owned(), Value::String("other".into())),
    ]);
    for (template, target, expected) in [
        (
            "https://a.example/{{a}}",
            Target::Url,
            "https://a.example/%7B%7Bb%7D%7D",
        ),
        ("x {{a}}", Target::Header, "x {{b}}"),
    ] {
        let lookups = Cell::new(0);
        let result = expand(template, target, LABEL, &mut |path| {
            lookups.set(lookups.get() + 1);
            Ok(&values[path])
        });
        assert_eq!(result.unwrap(), expected);
        assert_eq!(lookups.get(), 1, "{template}");
    }
}

#[test]
fn an_escaped_reference_writes_literal_braces_and_needs_no_lookup() {
    let lookups = Cell::new(0);
    let result = expand("x \\{{a}} y", Target::Header, LABEL, &mut |_| {
        lookups.set(lookups.get() + 1);
        Err(MdsError::internal())
    });
    assert_eq!(result.unwrap(), "x {{a}} y");
    assert_eq!(lookups.get(), 0);
}

#[test]
fn literal_header_text_follows_the_header_byte_rule() {
    let refused = data_reason(expand_with("a\r\n{{v}}", Target::Header, &one("v", "b")));
    assert!(
        refused.ends_with(EncodeRefusal::HeaderByte.reason()),
        "{refused}"
    );
    assert_eq!(
        expand_with("a {{v}}", Target::Header, &one("v", "b")).unwrap(),
        "a b"
    );
}

#[test]
fn the_url_cap_counts_encoded_bytes_and_admits_exactly_the_cap() {
    let prefix = "https://a.example/";
    let fits = "a".repeat(MAX_URL_BYTES - prefix.len());
    let template = format!("{prefix}{{{{v}}}}");
    let url = expand_with(&template, Target::Url, &one("v", &fits)).unwrap();
    assert_eq!(url.len(), MAX_URL_BYTES);

    let over = format!("{fits}a");
    for value in [over, "/".repeat((MAX_URL_BYTES - prefix.len()) / 3 + 1)] {
        match expand_with(&template, Target::Url, &one("v", &value)) {
            Err(err @ MdsError::ResourceLimit { .. }) => {
                let message = err.to_string();
                assert!(message.contains(r#""entry.mds", entry "users", field "url""#));
                assert!(message.contains(&MAX_URL_BYTES.to_string()), "{message}");
            }
            other => panic!("expected mds::resource_limit, got {other:?}"),
        }
    }
    let slashes = "/".repeat((MAX_URL_BYTES - prefix.len()) / 3);
    assert!(expand_with(&template, Target::Url, &one("v", &slashes)).is_ok());
}

#[test]
fn reference_and_lookup_errors_stop_expansion() {
    let unclosed = data_reason(expand_with(
        "https://a.example/{{v",
        Target::Url,
        &one("v", "a"),
    ));
    assert!(unclosed.ends_with("unclosed `{{` reference"), "{unclosed}");
    let missing = expand_with("https://a.example/{{w}}", Target::Url, &one("v", "a"));
    assert!(
        matches!(missing, Err(MdsError::UndefinedVariable { .. })),
        "{missing:?}"
    );
}

#[test]
fn scalars_become_text_only_as_strings_booleans_and_exact_integers() {
    for (value, text) in [
        (Value::String("a b".into()), "a b"),
        (Value::Boolean(true), "true"),
        (Value::Boolean(false), "false"),
        (Value::Number(EXACT), "9007199254740992"),
        (Value::Number(-EXACT), "-9007199254740992"),
        (Value::Number(3.0), "3"),
        (Value::Number(0.0), "0"),
    ] {
        for placement in [
            Placement::PathSegment,
            Placement::Query,
            Placement::HeaderValue,
        ] {
            assert_eq!(scalar_text(&value, placement, LABEL).unwrap(), text);
        }
    }
}

#[test]
fn other_numbers_null_arrays_and_objects_fail_with_the_type_error_code() {
    for value in [
        Value::Number(EXACT + 2.0),
        Value::Number(-(EXACT + 2.0)),
        Value::Number(1.5),
        Value::Number(f64::INFINITY),
        Value::Number(f64::NAN),
        Value::Null,
        Value::Array(vec![Value::String("a".into())]),
        Value::Object(HashMap::new()),
    ] {
        for placement in [
            Placement::PathSegment,
            Placement::Query,
            Placement::HeaderValue,
        ] {
            let err = scalar_text(&value, placement, LABEL).unwrap_err();
            assert_eq!(err.serialize().code, "mds::type_error", "{value:?}");
            let message = err.to_string();
            assert!(
                message.starts_with(r#"type error in "entry.mds", entry "users", field "url": "#),
                "{message}"
            );
        }
    }
    let through_expand = expand("https://a.example/{{v}}", Target::Url, LABEL, &mut |_| {
        Ok(&Value::Null)
    });
    assert_eq!(
        through_expand.unwrap_err().serialize().code,
        "mds::type_error"
    );
}

/// A header value holds at most 8 KiB: the cap counts literal and inserted text, admits
/// exactly the cap and refuses one more byte before the append.
#[test]
fn the_header_value_cap_admits_exactly_the_cap() {
    let label = FieldLabel {
        field: "x-trace",
        ..LABEL
    };
    let header = |value: &str| {
        let values = one("v", value);
        expand("Bearer {{v}}", Target::Header, label, &mut |path| {
            Ok(&values[path])
        })
    };
    let fits = "a".repeat(MAX_HEADER_VALUE_BYTES - "Bearer ".len());
    assert_eq!(header(&fits).unwrap().len(), MAX_HEADER_VALUE_BYTES);
    match header(&format!("{fits}a")) {
        Err(err @ MdsError::ResourceLimit { .. }) => assert_eq!(
            err.to_string(),
            format!(
                "resource limit exceeded: \"entry.mds\", entry \"users\", field \"x-trace\": \
                 header value exceeds the maximum length of {MAX_HEADER_VALUE_BYTES} bytes"
            )
        ),
        other => panic!("expected mds::resource_limit, got {other:?}"),
    }
    let literal = format!("{}{{{{v}}}}", "a".repeat(MAX_HEADER_VALUE_BYTES + 1));
    let values = one("v", "");
    let refused = expand(&literal, Target::Header, label, &mut |path| {
        Ok(&values[path])
    });
    assert!(
        matches!(refused, Err(MdsError::ResourceLimit { .. })),
        "{refused:?}"
    );
}

const BODY: FieldLabel<'static> = FieldLabel {
    field: "body",
    ..LABEL
};

/// The length of the JSON text `{"v":""}` around one string value.
const FRAME: usize = 8;

fn leaf(text: &str) -> BodyNode {
    BodyNode::Text(text.into())
}

fn map(entries: Vec<(&str, BodyNode)>) -> BodyTemplate {
    BodyTemplate::Json(BodyNode::Map(
        entries
            .into_iter()
            .map(|(key, node)| (key.to_owned(), node))
            .collect(),
    ))
}

fn body_bytes(body: &BodyTemplate, values: &HashMap<String, Value>) -> Result<Vec<u8>, MdsError> {
    request_body(body, BODY, &mut MemBudget::default(), &mut |path| {
        values
            .get(path)
            .ok_or_else(|| MdsError::undefined_var(path))
    })
}

fn body_text(body: &BodyTemplate, values: &HashMap<String, Value>) -> String {
    String::from_utf8(body_bytes(body, values).unwrap()).unwrap()
}

fn one_value(name: &str, value: Value) -> HashMap<String, Value> {
    HashMap::from([(name.to_owned(), value)])
}

/// TP-139: a body leaf that is exactly one reference takes the value with its type. An
/// exact integer is a JSON integer, another finite number a JSON number in decimal
/// notation, and a boolean and null keep their type. The map keeps its declaration
/// order. Control: a string value stays one JSON string.
#[test]
fn a_whole_leaf_reference_keeps_the_type_of_its_value() {
    let values = HashMap::from([
        ("s".to_owned(), Value::String("a b".into())),
        ("i".to_owned(), Value::Number(-EXACT)),
        ("f".to_owned(), Value::Number(1.5)),
        ("g".to_owned(), Value::Number(1e21)),
        ("t".to_owned(), Value::Boolean(true)),
        ("n".to_owned(), Value::Null),
    ]);
    let body = map(vec![
        ("s", leaf("{{s}}")),
        ("i", leaf("{{ i }}")),
        ("f", leaf("{{f}}")),
        ("g", leaf("{{g}}")),
        ("t", leaf("{{t}}")),
        ("n", leaf("{{n}}")),
    ]);
    assert_eq!(
        body_text(&body, &values),
        r#"{"s":"a b","i":-9007199254740992,"f":1.5,"g":1000000000000000000000,"t":true,"n":null}"#
    );
}

/// TP-139 and TP-104: a leaf with other text becomes one JSON string through the scalar
/// text rule, with no percent-encoding. The serializer escapes each character, so a
/// value with a double quote and a brace stays inside its string. `\{{` writes `{{`.
#[test]
fn a_leaf_with_other_text_becomes_one_json_string() {
    let values = HashMap::from([
        ("v".to_owned(), Value::String(r#"a"}{"b"#.into())),
        ("i".to_owned(), Value::Number(3.0)),
        ("t".to_owned(), Value::Boolean(false)),
        ("p".to_owned(), Value::String("a/b?c\r\n".into())),
    ]);
    let body = map(vec![
        ("k", leaf("id: {{v}}")),
        ("m", leaf("{{i}}/{{t}}")),
        ("e", leaf(r"\{{v}} {{i}}")),
        ("p", leaf("{{p}}!")),
        ("l", leaf("plain")),
    ]);
    assert_eq!(
        body_text(&body, &values),
        r#"{"k":"id: a\"}{\"b","m":"3/false","e":"{{v}} 3","p":"a/b?c\r\n!","l":"plain"}"#
    );
}

/// TP-104: an array or an object at a body leaf fails with the type error code and names
/// the module, the entry and the field `body`. So does a number that is not finite, and
/// a value that the text rule refuses in a leaf with other text. Control: a string
/// passes in both leaf forms.
#[test]
fn an_array_or_object_at_a_body_leaf_fails_with_the_type_error() {
    for (template, value) in [
        ("{{v}}", Value::Array(vec![Value::Null])),
        ("{{v}}", Value::Object(HashMap::new())),
        ("{{v}}", Value::Number(f64::INFINITY)),
        ("{{v}}", Value::Number(f64::NAN)),
        ("x {{v}}", Value::Null),
        ("x {{v}}", Value::Number(1.5)),
        ("x {{v}}", Value::Array(Vec::new())),
    ] {
        let body = map(vec![("k", BodyNode::List(vec![leaf(template)]))]);
        let err = body_bytes(&body, &one_value("v", value)).unwrap_err();
        assert_eq!(err.serialize().code, "mds::type_error", "{template}");
        let message = err.to_string();
        assert!(
            message.starts_with(r#"type error in "entry.mds", entry "users", field "body": "#),
            "{message}"
        );
    }
    for template in ["{{v}}", "x {{v}}"] {
        let body = map(vec![("k", leaf(template))]);
        assert!(body_bytes(&body, &one("v", "s")).is_ok(), "{template}");
    }
}

/// Literal nodes serialize as written and need no lookup. A literal string body gives
/// its text, with `\{{` as `{{`.
#[test]
fn literal_body_nodes_serialize_as_written() {
    let body = map(vec![
        (
            "l",
            BodyNode::List(vec![
                BodyNode::Number(1.0),
                BodyNode::Number(-2.5),
                BodyNode::Bool(false),
                BodyNode::Null,
                leaf("t"),
                BodyNode::Map(Vec::new()),
                BodyNode::List(Vec::new()),
            ]),
        ),
        ("z", BodyNode::Number(0.0)),
    ]);
    // With no values, a lookup fails the encode.
    let none = HashMap::new();
    assert_eq!(
        body_text(&body, &none),
        r#"{"l":[1,-2.5,false,null,"t",{},[]],"z":0}"#
    );
    let text = BodyTemplate::Text(r"a \{{b}} c".into());
    assert_eq!(body_text(&text, &none), "a {{b}} c");
}

/// TP-138: a request body holds at most 1 MiB. The cap counts the bytes that the
/// serializer writes, escapes too, admits exactly the cap and refuses one more byte. A
/// leaf with other text and a literal string body have the same cap.
#[test]
fn the_body_cap_admits_exactly_the_cap_and_refuses_one_more_byte() {
    let whole = map(vec![("v", leaf("{{v}}"))]);
    let mixed = map(vec![("v", leaf("x{{v}}"))]);
    let room = MAX_REQUEST_BODY_BYTES - FRAME;
    for (body, value, fits) in [
        (&whole, "a".repeat(room), true),
        (&whole, "a".repeat(room + 1), false),
        (&whole, "\"".repeat(room / 2), true),
        (&whole, "\"".repeat(room / 2 + 1), false),
        (&mixed, "a".repeat(room - 1), true),
        (&mixed, "a".repeat(room), false),
    ] {
        let result = body_bytes(body, &one("v", &value));
        assert_body_cap(result, fits);
    }
    for (bytes, fits) in [
        (MAX_REQUEST_BODY_BYTES, true),
        (MAX_REQUEST_BODY_BYTES + 1, false),
    ] {
        let text = BodyTemplate::Text("a".repeat(bytes));
        assert_body_cap(body_bytes(&text, &HashMap::new()), fits);
    }
}

fn assert_body_cap(result: Result<Vec<u8>, MdsError>, fits: bool) {
    match (result, fits) {
        (Ok(bytes), true) => assert_eq!(bytes.len(), MAX_REQUEST_BODY_BYTES),
        (Ok(_), false) => panic!("a body past the cap must fail"),
        (Err(err), true) => panic!("a body at the cap must pass: {}", err.serialize().code),
        (Err(err), false) => {
            assert_eq!(err.serialize().code, "mds::resource_limit");
            assert_eq!(
                err.to_string(),
                "resource limit exceeded: \"entry.mds\", entry \"users\", field \"body\": \
                 request body exceeds the maximum length of 1048576 bytes"
            );
        }
    }
}

/// The encoder charges the cap of its output before the write, so a compile with less
/// memory left fails with the compile memory limit before a byte is written. Control:
/// the same body passes with the default budget.
#[test]
fn the_body_charges_its_cap_before_the_write() {
    let body = map(vec![("v", leaf("{{v}}"))]);
    let values = one("v", "s");
    let mut short = MemBudget::default();
    short.headroom = MAX_REQUEST_BODY_BYTES;
    let refused = request_body(&body, BODY, &mut short, &mut |path| Ok(&values[path]));
    assert_eq!(refused.unwrap_err().serialize().code, "mds::resource_limit");
    assert_eq!(body_text(&body, &values), r#"{"v":"s"}"#);
}
