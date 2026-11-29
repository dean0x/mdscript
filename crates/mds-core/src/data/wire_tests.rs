//! The JSON forms of the step API: the fetch state, the needed request list and the
//! network option.

use std::collections::HashMap;

use serde_json::{json, Map, Value as Json};

use super::policy::{AllowItem, Layer, NetworkPolicy, Secret, SecretValue};
use super::request::{Method, RequestId, RunKey};
use super::step::{FetchContext, FetchState, Response, Step, TransportFailure};
use super::wire::{decode, encode, parse_response, NetworkKeys, NetworkOptions, RunKeyRule};
use crate::limits::MAX_RESPONSE_BODY_BYTES_PER_COMPILE;
use crate::{sanitize_control_chars_wire, CompileOptions, MdsError, VirtualFs};

const PLANTED: &str = "planted-secret-value";

/// A run key in its text form, and the bytes that it names.
const KEY_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn key_bytes() -> [u8; 32] {
    let pattern = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
    std::array::from_fn(|index| pattern[index % pattern.len()])
}

/// The failure kinds and their names in the state form.
const KINDS: [(TransportFailure, &str); 9] = [
    (TransportFailure::Timeout, "timeout"),
    (TransportFailure::Connect, "connect"),
    (TransportFailure::Tls, "tls"),
    (TransportFailure::AddressRefused, "address-refused"),
    (TransportFailure::OriginRefused, "origin-refused"),
    (TransportFailure::MethodRefused, "method-refused"),
    (TransportFailure::BodyTooLarge, "body-too-large"),
    (TransportFailure::HeadersTooLarge, "headers-too-large"),
    (TransportFailure::Protocol, "protocol"),
];

fn id(index: usize) -> RequestId {
    RequestId::parse_hex(&format!("{index:064x}")).unwrap()
}

/// The state form with one response, for the request `id(0)`.
fn state_with(response: Json) -> Json {
    let mut responses = Map::new();
    responses.insert(id(0).as_hex(), response);
    json!({ "responses": responses })
}

/// The message of an `mds::invalid_options` error, with no `invalid options: ` prefix.
/// No failure message shows the value or the error text.
fn refusal<T>(result: Result<T, MdsError>) -> String {
    let Err(error) = result else {
        panic!("expected mds::invalid_options, got a value");
    };
    assert_eq!(error.serialize().code, "mds::invalid_options");
    error
        .to_string()
        .strip_prefix("invalid options: ")
        .map(str::to_owned)
        .unwrap_or_else(|| panic!("an invalid options message has its prefix"))
}

fn context(key: RunKey) -> FetchContext {
    let origin = AllowItem::parse("a.example").unwrap().origin();
    let value = SecretValue::new(PLANTED.into()).unwrap();
    let policy = NetworkPolicy::new(vec![AllowItem::parse("a.example").unwrap()])
        .unwrap()
        .with_secret(Secret::new("TOKEN", value, origin).unwrap())
        .unwrap();
    FetchContext::new(policy, key)
}

fn run(main: &str, ctx: &FetchContext, state: &FetchState) -> Step {
    let fs = VirtualFs::new(HashMap::from([("main.mds".to_owned(), main.to_owned())]));
    crate::compile_step_virtual_fs(fs, "main.mds", None, CompileOptions::default(), ctx, state)
        .unwrap_or_else(|error| panic!("the step fails: {}", error.serialize().code))
}

/// One URL entry with a text header and a secret header.
const HEADERS: &str = "---\nid: 7\ndata:\n  a:\n    url: https://a.example/items/{{id}}\n    headers:\n      Authorization: {secret: TOKEN, prefix: 'Bearer '}\n      X-Plain: kept\n---\n{{a.n}}\n";

/// TP-113: the body text is RFC 4648 base64 with padding. The vectors of section 10 and
/// the last two characters of the alphabet give their exact text. Control: the decode
/// of each encode is the input, for every byte value at each of the three offsets.
#[test]
fn base64_round_trips_the_rfc_4648_vectors_and_every_byte() {
    for (raw, text) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(encode(raw.as_bytes()), text, "{raw}");
        assert_eq!(decode(text).as_deref(), Some(raw.as_bytes()), "{text}");
    }
    assert_eq!(encode(&[0xfb, 0xff, 0xbf]), "+/+/");
    let every: Vec<u8> = (0..=255).collect();
    for start in 0..3 {
        let bytes = &every[start..];
        assert_eq!(decode(&encode(bytes)).as_deref(), Some(bytes), "{start}");
    }
}

/// TP-113: base64 text with a character outside the alphabet, padding that is not at the
/// end, a length that is not a multiple of 4 or pad bits that are not zero is refused.
/// Control: good text of the same lengths decodes.
#[test]
fn base64_refuses_each_malformed_text() {
    for text in [
        "Zg", "Zg=", "Zm9vY", "Zg===", "Zm9v=", "Z===", "====", "Zg=a", "Zm=v", "Zg==Zm9v", "Zh==",
        "Zm9=", "Zm-v", "Zm_v", "Zm9v\n", " Zm9",
    ] {
        assert_eq!(decode(text), None, "{text:?}");
    }
    for text in ["Zg==", "Zm8=", "Zm9v", "Zm9vZg=="] {
        assert!(decode(text).is_some(), "{text:?}");
    }
}

/// TP-113: the state form round-trips each response kind: the status, the header bytes
/// (each byte value as one character from U+0000 to U+00FF), a body that is not UTF-8
/// and each failed kind with its name. Control: the JSON of the parsed state equals the
/// JSON that it was parsed from.
#[test]
fn the_state_form_round_trips_each_response_kind() {
    let header: Vec<u8> = (0..=255).collect();
    let headers = vec![
        ("X-Bytes".to_owned(), header.clone()),
        ("x-b".into(), b"v".into()),
    ];
    let mut state = FetchState::new()
        .with_response(
            id(0),
            Response::http(200, headers, vec![0xff, 0x00, 0xc3, 0x28]),
        )
        .unwrap()
        .with_response(id(1), Response::http(404, Vec::new(), Vec::new()))
        .unwrap();
    for (index, (kind, _)) in KINDS.iter().enumerate() {
        state = state
            .with_response(id(index + 2), Response::failed(*kind))
            .unwrap();
    }
    let json = state.to_json();
    let responses = &json["responses"];
    let header_text: String = header.iter().copied().map(char::from).collect();
    assert_eq!(
        responses[id(0).as_hex()],
        json!({"status": 200, "headers": [["X-Bytes", header_text], ["x-b", "v"]], "body": "/wDDKA=="})
    );
    assert_eq!(
        responses[id(1).as_hex()],
        json!({"status": 404, "headers": [], "body": ""})
    );
    for (index, (_, name)) in KINDS.iter().enumerate() {
        assert_eq!(responses[id(index + 2).as_hex()], json!({ "failed": name }));
    }

    let parsed = FetchState::from_json(&json).unwrap();
    assert_eq!(parsed.to_json(), json);
    assert_eq!(
        (parsed.len(), parsed.body_bytes_left()),
        (state.len(), state.body_bytes_left())
    );
    assert_eq!(
        FetchState::from_json(&json!({"responses": {}}))
            .unwrap()
            .len(),
        0
    );
}

/// TP-113: a status out of the range from 100 to 599, a status that is not an integer
/// and a body that is not base64 text are refused with fixed text. Control: the edges
/// 100 and 599 with a good body parse.
#[test]
fn the_state_form_refuses_a_bad_status_or_body() {
    let http = |status: Json, body: Json| {
        FetchState::from_json(&state_with(
            json!({"status": status, "headers": [], "body": body}),
        ))
    };
    for status in [
        json!(99),
        json!(600),
        json!(-1),
        json!(65736),
        json!(200.5),
        json!(200.0),
        json!("200"),
        json!(null),
    ] {
        assert_eq!(
            refusal(http(status.clone(), json!("Zg=="))),
            "a fetch state response status must be an integer from 100 to 599",
            "{status}"
        );
    }
    for body in ["Zg=", "Zh==", "Zm9v!"] {
        assert_eq!(
            refusal(http(json!(200), json!(body))),
            "a fetch state response body must be RFC 4648 base64 text with padding",
            "{body}"
        );
    }
    assert_eq!(
        refusal(http(json!(200), json!(7))),
        "a fetch state response body must be a string, got number"
    );
    for status in [100, 599] {
        assert_eq!(http(json!(status), json!("Zg==")).unwrap().len(), 1);
    }
}

/// TP-90: a state with an options field, an unknown response field, a failed response
/// with an HTTP field or an unknown failed kind is refused. The message names a key that
/// the host wrote, wire-escaped, and never shows a value. Control: the same state with no
/// extra key parses.
#[test]
fn the_state_form_refuses_an_unknown_key_or_kind() {
    let good = state_with(json!({"status": 200, "headers": [], "body": ""}));
    assert_eq!(FetchState::from_json(&good).unwrap().len(), 1);

    let mut options = good.clone();
    options["options"] = json!({"allow": ["a.example"]});
    assert_eq!(
        refusal(FetchState::from_json(&options)),
        r#"the fetch state: unknown option key "options"; recognised keys are: responses"#
    );
    let escaped = format!("op{}tions", char::from(0x1b));
    let mut planted = good.clone();
    planted[escaped.as_str()] = json!(1);
    let message = refusal(FetchState::from_json(&planted));
    assert!(!message.contains(char::from(0x1b)), "a key is wire-escaped");
    assert!(message.contains(&*sanitize_control_chars_wire(&escaped)));

    let cases = [
        (
            json!({"status": 200, "headers": [], "body": "", "extra": 1}),
            r#"a fetch state response: unknown option key "extra"; recognised keys are: status, headers, body"#,
        ),
        (
            json!({"failed": "timeout", "status": 200}),
            r#"a fetch state response: unknown option key "status"; recognised keys are: failed"#,
        ),
        (
            json!({"failed": "marker-kind"}),
            "a fetch state response failure must be one of: timeout, connect, tls, address-refused, origin-refused, method-refused, body-too-large, headers-too-large, protocol",
        ),
        (
            json!({"failed": 3}),
            "a fetch state response failure must be one of: timeout, connect, tls, address-refused, origin-refused, method-refused, body-too-large, headers-too-large, protocol",
        ),
    ];
    for (response, expected) in cases {
        assert_eq!(
            refusal(FetchState::from_json(&state_with(response))),
            expected
        );
    }
}

/// The state form has one shape: each other shape is refused with a message that names
/// the field. Control: the good state parses (above).
#[test]
fn the_state_form_refuses_each_other_shape() {
    let wide = char::from_u32(0x100).unwrap().to_string();
    let cases = [
        (json!([]), "the fetch state must be an object, got array"),
        (json!({}), r#"the fetch state needs the key "responses""#),
        (
            json!({"responses": []}),
            "the fetch state responses must be an object, got array",
        ),
        (
            state_with(json!("x")),
            "a fetch state response must be an object, got string",
        ),
        (
            state_with(json!({"status": 200, "headers": []})),
            r#"a fetch state response needs the key "body""#,
        ),
        (
            state_with(json!({"status": 200, "headers": {}, "body": ""})),
            "a fetch state response headers must be an array, got object",
        ),
        (
            state_with(json!({"status": 200, "headers": [["a"]], "body": ""})),
            "a fetch state response header must be an array of two strings",
        ),
        (
            state_with(json!({"status": 200, "headers": [["a", 1]], "body": ""})),
            "a fetch state response header must be an array of two strings",
        ),
        (
            state_with(json!({"status": 200, "headers": ["a"], "body": ""})),
            "a fetch state response header must be an array of two strings",
        ),
        (
            state_with(json!({"status": 200, "headers": [["a", wide]], "body": ""})),
            "a fetch state response header value must have characters from U+0000 to U+00FF only",
        ),
    ];
    for (state, expected) in cases {
        assert_eq!(refusal(FetchState::from_json(&state)), expected);
    }
}

/// TP-78: a state key that is not 64 lower-case hex digits, such as an entry name, is
/// refused with one fixed message that does not show the key. Control: the hex key
/// parses.
#[test]
fn a_state_key_that_is_not_a_request_id_is_refused() {
    let response = json!({"status": 200, "headers": [], "body": ""});
    let hex = KEY_HEX.to_owned();
    for key in [
        "users".to_owned(),
        hex.to_uppercase(),
        hex[1..].to_owned(),
        format!("{hex}0"),
        String::new(),
    ] {
        let mut responses = Map::new();
        responses.insert(key, response.clone());
        assert_eq!(
            refusal(FetchState::from_json(&json!({ "responses": responses }))),
            "the fetch state holds a key that is not a request ID"
        );
    }
    let mut responses = Map::new();
    responses.insert(hex, response);
    assert_eq!(
        FetchState::from_json(&json!({ "responses": responses }))
            .unwrap()
            .len(),
        1
    );
}

/// The parse applies the rules of `with_response`: at most 64 responses. A body past the
/// bytes left fails before it is decoded, with the error of the body total. Control: a
/// body of exactly the bytes left parses.
#[test]
fn the_state_parse_applies_the_state_caps() {
    let mut responses = Map::new();
    for index in 0..=64 {
        responses.insert(id(index).as_hex(), json!({"failed": "timeout"}));
    }
    let err = FetchState::from_json(&json!({ "responses": responses })).unwrap_err();
    assert_eq!(
        err.to_string(),
        "resource limit exceeded: too many responses in the fetch state (max 64)"
    );

    let body = json!({"status": 200, "headers": [], "body": "Zm8="});
    assert!(parse_response(&body, 2).is_ok());
    let err = parse_response(&body, 1).unwrap_err();
    assert_eq!(
        err.to_string(),
        MdsError::response_bodies_exceeded().to_string()
    );
}

/// TP-114: the need form of a request with a secret header and a text header holds the
/// ID, the method, the URL to send, the URL as declared, the origin, the secret
/// descriptor and the text header only, and the bytes left of the state. The secret
/// value is not in it, checked first. Control: the done form holds the canonical result.
#[test]
fn the_need_form_holds_the_request_fields_and_the_secret_descriptor_only() {
    let ctx = context(RunKey::from_bytes(key_bytes()));
    let state = FetchState::new();
    let step = run(HEADERS, &ctx, &state);
    let Step::Need(requests) = &step else {
        panic!("expected requests");
    };
    let first = requests[0].id();
    let json = step.to_canonical_json(&state);
    let text = json.to_string();
    assert!(
        !text.contains(PLANTED),
        "the need form holds no secret value"
    );
    assert!(!text.contains(KEY_HEX), "the need form holds no run key");
    assert_eq!(
        json,
        json!({
            "kind": "need",
            "requests": [{
                "id": first.as_hex(),
                "method": "GET",
                "url": "https://a.example/items/7",
                "template": "https://a.example/items/{{id}}",
                "origin": "https://a.example",
                "headers": [
                    {"name": "Authorization", "secret": "TOKEN", "prefix": "Bearer "},
                    {"name": "X-Plain", "value": "kept"},
                ],
            }],
            "bodyBytesLeft": MAX_RESPONSE_BODY_BYTES_PER_COMPILE,
        })
    );

    let answer = Response::http(200, Vec::new(), br#"{"n": 1}"#.to_vec());
    let answered = FetchState::new().with_response(first, answer).unwrap();
    let Step::Done(result) = run(HEADERS, &ctx, &answered) else {
        panic!("expected a finished compile");
    };
    let expected = json!({"kind": "done", "result": result.clone().to_canonical_json()});
    let done = run(HEADERS, &ctx, &answered).to_canonical_json(&answered);
    assert!(
        !done.to_string().contains(PLANTED),
        "the done form holds no secret value"
    );
    assert_eq!(done, expected);
    assert_eq!(done["result"]["output"], "---\nid: 7\n---\n1\n");
}

/// TP-143: a request with a body gives its bytes as base64 in the `body` key of the need
/// form, and the core adds the content type of the body when the declaration names none.
/// A request with no body has no `body` key and gets no content type. Control: the
/// decoded body equals the body bytes of the request, and a declared content type stays
/// the only one.
#[test]
fn the_need_form_holds_the_body_of_a_request_with_a_body() {
    let policy = NetworkPolicy::new(vec![AllowItem::parse("a.example").unwrap()])
        .unwrap()
        .with_methods(vec![Method::Post, Method::Delete])
        .unwrap();
    let ctx = FetchContext::new(policy, RunKey::from_bytes(key_bytes()));
    let main = "---\ndata:\n  j: {url: 'https://a.example/j', method: POST, body: {n: 1, s: x}}\n  t: {url: 'https://a.example/t', method: POST, body: plain}\n  c: {url: 'https://a.example/c', method: POST, headers: {Content-Type: application/x}, body: {n: 2}}\n  d: {url: 'https://a.example/d', method: DELETE}\n---\n{{j}}{{t}}{{c}}{{d}}\n";
    let state = FetchState::new();
    let step = run(main, &ctx, &state);
    let Step::Need(requests) = &step else {
        panic!("expected requests");
    };
    let bodies: Vec<Option<Vec<u8>>> = requests
        .iter()
        .map(|request| request.body().map(<[u8]>::to_vec))
        .collect();
    let paths: Vec<String> = requests
        .iter()
        .map(|request| request.url().path().to_owned())
        .collect();
    assert_eq!(paths, ["/j", "/t", "/c", "/d"]);
    let json = step.to_canonical_json(&state);
    let forms = json["requests"].as_array().unwrap();
    let expected: [(Option<&[u8]>, Json); 4] = [
        (
            Some(br#"{"n":1,"s":"x"}"#),
            json!([{"name": "content-type", "value": "application/json"}]),
        ),
        (
            Some(b"plain"),
            json!([{"name": "content-type", "value": "text/plain; charset=utf-8"}]),
        ),
        (
            Some(br#"{"n":2}"#),
            json!([{"name": "Content-Type", "value": "application/x"}]),
        ),
        (None, json!([])),
    ];
    for ((form, body), (want_body, want_headers)) in forms.iter().zip(&bodies).zip(expected) {
        assert_eq!(body.as_deref(), want_body);
        assert_eq!(form["headers"], want_headers);
        match want_body {
            Some(bytes) => {
                let text = form["body"].as_str().unwrap();
                assert_eq!(decode(text).as_deref(), Some(bytes));
            }
            None => assert!(form.get("body").is_none(), "no body key without a body"),
        }
    }
}

/// The need form gives the bytes left of the state that the step ran with, so a host
/// caps each send at its share. Control: the start state leaves the whole total.
#[test]
fn the_need_form_gives_the_body_bytes_left_of_its_state() {
    let chain =
        "---\ndata:\n  a: https://a.example/a\n  b: https://a.example/b/{{a.x}}\n---\n{{b.n}}\n";
    let ctx = context(RunKey::from_bytes(key_bytes()));
    let start = FetchState::new();
    let step = run(chain, &ctx, &start);
    let Step::Need(requests) = &step else {
        panic!("expected requests");
    };
    let body = br#"{"x": "y"}"#;
    let state = FetchState::new()
        .with_response(
            requests[0].id(),
            Response::http(200, Vec::new(), body.to_vec()),
        )
        .unwrap();
    assert_eq!(
        step.to_canonical_json(&start)["bodyBytesLeft"],
        MAX_RESPONSE_BODY_BYTES_PER_COMPILE
    );
    let next = run(chain, &ctx, &state).to_canonical_json(&state);
    assert_eq!(next["requests"][0]["url"], "https://a.example/b/y");
    assert_eq!(
        next["bodyBytesLeft"],
        MAX_RESPONSE_BODY_BYTES_PER_COMPILE - body.len()
    );
}

/// The network option builds the grant that it states: the allow list, the import
/// opt-in and the secrets, in the spelling of each surface. A step function option
/// holds the run key of its text: the request IDs equal those of the same key bytes.
/// Control: with no import key the opt-in is off, and another key gives other IDs.
#[test]
fn the_network_option_builds_the_grant_that_it_states() {
    let a = AllowItem::parse("a.example").unwrap().origin();
    for (keys, imports, run_key) in [
        (NetworkKeys::JS, "allowImports", "runKey"),
        (NetworkKeys::PYTHON, "allow_imports", "run_key"),
    ] {
        let mut option = json!({
            "allow": ["a.example", "http://127.0.0.1:8080"],
            "secrets": {"TOKEN": {"value": PLANTED, "origin": "a.example"}},
        });
        option[imports] = json!(true);
        option[run_key] = json!(KEY_HEX);
        let options = NetworkOptions::from_json(&option, keys, RunKeyRule::Required)
            .unwrap_or_else(|error| panic!("the option fails: {}", error.serialize().code));
        assert!(
            !format!("{options:?}").contains(PLANTED),
            "the option shows no secret value"
        );
        let policy = options.policy();
        let local = AllowItem::parse("http://127.0.0.1:8080").unwrap().origin();
        let other = AllowItem::parse("b.example").unwrap().origin();
        assert!(policy.check_allow_list(&a).is_ok());
        assert!(policy.check_allow_list(&local).is_ok());
        assert!(policy.check_allow_list(&other).is_err());
        assert!(policy.check_origin(&a, false).is_ok());
        assert!(
            policy
                .bind_secret("TOKEN", &a)
                .is_ok_and(|value| value.expose_for_send() == PLANTED),
            "the secret binds to its origin"
        );
        assert!(options.run_key().is_some());
        let (policy, key) = options.into_parts();
        let parsed = FetchContext::new(policy, key.unwrap());
        let ids = |ctx: &FetchContext| match run(HEADERS, ctx, &FetchState::new()) {
            Step::Need(requests) => requests[0].id(),
            _ => panic!("expected requests"),
        };
        assert_eq!(ids(&parsed), ids(&context(RunKey::from_bytes(key_bytes()))));
        assert_ne!(ids(&parsed), ids(&context(RunKey::from_bytes([7; 32]))));
    }

    let driver = NetworkOptions::from_json(
        &json!({"allow": ["a.example"]}),
        NetworkKeys::JS,
        RunKeyRule::Refused,
    )
    .unwrap();
    assert!(driver.run_key().is_none());
    assert_eq!(
        driver
            .policy()
            .check_origin(&a, false)
            .map_err(|refusal| refusal.layer()),
        Err(Layer::ImportOptIn)
    );
    assert!(driver.into_policy().check_origin(&a, true).is_ok());
}

/// Each surface names an unknown key in its own spelling, and a loop driver refuses the
/// run key as an unknown key. Control: the known keys of each surface parse (above).
#[test]
fn the_network_option_names_an_unknown_key_in_the_spelling_of_its_surface() {
    let cases = [
        (
            json!({"allow": ["a.example"], "allow_imports": true, "runKey": KEY_HEX}),
            NetworkKeys::JS,
            RunKeyRule::Required,
            r#"network: unknown option key "allow_imports"; recognised keys are: allow, allowImports, secrets, runKey, allowMethods, repeatedBuild, allowRepeatedMethods, strictOrigins"#,
        ),
        (
            json!({"allow": ["a.example"], "allowImports": true, "run_key": KEY_HEX}),
            NetworkKeys::PYTHON,
            RunKeyRule::Required,
            r#"network: unknown option key "allowImports"; recognised keys are: allow, allow_imports, secrets, run_key, allow_methods, strict_origins"#,
        ),
        (
            json!({"allow": ["a.example"], "runKey": KEY_HEX}),
            NetworkKeys::JS,
            RunKeyRule::Refused,
            r#"network: unknown option key "runKey"; recognised keys are: allow, allowImports, secrets, allowMethods, repeatedBuild, allowRepeatedMethods, strictOrigins"#,
        ),
        (
            json!({"allow": ["a.example"], "secrets": {"TOKEN": {"value": PLANTED, "origin": "a.example", "prefix": "x"}}}),
            NetworkKeys::JS,
            RunKeyRule::Refused,
            r#"network.secrets.TOKEN: unknown option key "prefix"; recognised keys are: value, origin"#,
        ),
    ];
    for (option, keys, rule, expected) in cases {
        let message = refusal(NetworkOptions::from_json(&option, keys, rule));
        assert!(
            !message.contains(PLANTED),
            "a message shows no secret value"
        );
        assert!(!message.contains(KEY_HEX), "a message shows no run key");
        assert_eq!(message, expected);
    }
}

/// Each error of the network option names its field path and never a value: no secret
/// value and no run key, checked first. A secret name is wire-escaped in the path.
/// Control: the good option of each field parses (above).
#[test]
fn each_network_option_error_names_its_field_path_and_no_value() {
    let bad_key = format!("{}A", &KEY_HEX[..63]);
    let spaced = format!("{PLANTED} x");
    let many: Vec<String> = (0..65).map(|index| format!("h{index}.example")).collect();
    let secrets: Map<String, Json> = (0..17)
        .map(|index| {
            (
                format!("S{index}"),
                json!({"value": PLANTED, "origin": "a.example"}),
            )
        })
        .collect();
    let secret = |entry: Json| json!({"allow": ["a.example"], "secrets": {"TOKEN": entry}});
    let required = [
        (json!([]), "network must be an object, got array"),
        (json!({}), r#"network needs the key "allow""#),
        (
            json!({"allow": "a.example"}),
            "network.allow must be an array, got string",
        ),
        (
            json!({"allow": []}),
            "network.allow: an allow list needs at least one item",
        ),
        (
            json!({ "allow": many }),
            "network.allow: an allow list has at most 64 items",
        ),
        (
            json!({"allow": ["a.example", 1]}),
            "network.allow[1] must be a string, got number",
        ),
        (
            json!({"allow": ["a.example", "https://a.example/x"]}),
            "network.allow[1]: an allow item cannot have a path, a query or a fragment",
        ),
        (
            json!({"allow": ["a.example"], "allowImports": "yes"}),
            "network.allowImports must be a boolean, got string",
        ),
        (
            json!({"allow": ["a.example"], "secrets": []}),
            "network.secrets must be an object, got array",
        ),
        (
            json!({"allow": ["a.example"], "secrets": secrets}),
            "network.secrets: a policy has at most 16 secrets",
        ),
        (
            secret(json!(PLANTED)),
            "network.secrets.TOKEN must be an object, got string",
        ),
        (
            secret(json!({"origin": "a.example"})),
            r#"network.secrets.TOKEN needs the key "value""#,
        ),
        (
            secret(json!({ "value": spaced, "origin": "a.example" })),
            "network.secrets.TOKEN.value: a secret value must be one or more visible ASCII characters",
        ),
        (
            secret(json!({"value": 1, "origin": "a.example"})),
            "network.secrets.TOKEN.value must be a string, got number",
        ),
        (
            secret(json!({"value": PLANTED, "origin": "http://a.example:80"})),
            "network.secrets.TOKEN.origin: a secret origin must use https",
        ),
        (
            secret(json!({"value": PLANTED, "origin": "ftp://a.example"})),
            "network.secrets.TOKEN.origin: expected the scheme https:// or http://, or no scheme",
        ),
        (
            json!({"allow": ["a.example"], "secrets": {"1x": {"value": PLANTED, "origin": "a.example"}}}),
            "network.secrets.1x: a secret name must be an identifier",
        ),
    ];
    for (option, expected) in required {
        let mut option = option;
        if let Some(fields) = option.as_object_mut() {
            if fields.contains_key("allow") {
                fields.insert("runKey".into(), json!(KEY_HEX));
            }
        }
        let message = refusal(NetworkOptions::from_json(
            &option,
            NetworkKeys::JS,
            RunKeyRule::Required,
        ));
        assert!(
            !message.contains(PLANTED),
            "a message shows no secret value"
        );
        assert!(!message.contains(KEY_HEX), "a message shows no run key");
        assert_eq!(message, expected);
    }

    let run_key = |value: Json| {
        let mut option = json!({"allow": ["a.example"]});
        option["runKey"] = value;
        refusal(NetworkOptions::from_json(
            &option,
            NetworkKeys::JS,
            RunKeyRule::Required,
        ))
    };
    let message = run_key(json!(bad_key));
    assert!(
        !message.contains(&bad_key[..16]),
        "a message shows no run key"
    );
    assert_eq!(message, "network.runKey must be 64 lower-case hex digits");
    assert_eq!(
        run_key(json!(7)),
        "network.runKey must be a string, got number"
    );
    assert_eq!(
        refusal(NetworkOptions::from_json(
            &json!({"allow": ["a.example"]}),
            NetworkKeys::JS,
            RunKeyRule::Required,
        )),
        r#"network needs the key "runKey""#
    );
    assert_eq!(
        refusal(NetworkOptions::from_json(
            &json!({"allow": ["a.example"], "allow_imports": 1, "run_key": KEY_HEX}),
            NetworkKeys::PYTHON,
            RunKeyRule::Required,
        )),
        "network.allow_imports must be a boolean, got number"
    );

    let name = format!("T{}K", char::from(0x1b));
    let mut option = json!({"allow": ["a.example"], "secrets": {}});
    option["secrets"][name.as_str()] = json!({"value": PLANTED, "origin": "a.example"});
    let message = refusal(NetworkOptions::from_json(
        &option,
        NetworkKeys::JS,
        RunKeyRule::Refused,
    ));
    assert!(
        !message.contains(PLANTED),
        "a message shows no secret value"
    );
    assert!(
        !message.contains(char::from(0x1b)),
        "a secret name is wire-escaped"
    );
    assert_eq!(
        message,
        format!(
            "network.secrets.{}: a secret name must be an identifier",
            sanitize_control_chars_wire(&name)
        )
    );
}

/// The layer of the refusal of `method`, or `None` when the method passes.
fn method_layer(policy: &NetworkPolicy, method: Method) -> Option<Layer> {
    policy
        .check_method(method)
        .err()
        .map(|refusal| refusal.layer())
}

/// The policy of a good loop driver option.
fn driver_policy(option: &Json, keys: NetworkKeys) -> NetworkPolicy {
    NetworkOptions::from_json(option, keys, RunKeyRule::Refused)
        .unwrap_or_else(|error| panic!("the option fails: {}", error.serialize().code))
        .into_policy()
}

/// TP-131 (wire part): the method keys build the grant that they state, in the spelling
/// of each surface, and the strict origin key parses. With the repeated-build mark, an
/// effect method needs the separate grant; the separate grant alone has no effect, and it
/// opens no method that the method grant does not hold. Control: with no method key,
/// each effect method is refused at the method check, and GET passes.
#[test]
fn the_network_option_builds_the_method_grant_and_the_repeated_build_mark() {
    for (keys, methods, strict) in [
        (NetworkKeys::JS, "allowMethods", "strictOrigins"),
        (NetworkKeys::PYTHON, "allow_methods", "strict_origins"),
    ] {
        let mut option = json!({"allow": ["a.example"]});
        option[methods] = json!(["POST", "DELETE"]);
        option[strict] = json!(true);
        let policy = driver_policy(&option, keys);
        assert_eq!(method_layer(&policy, Method::Post), None);
        assert_eq!(method_layer(&policy, Method::Delete), None);
        assert_eq!(method_layer(&policy, Method::Put), Some(Layer::Method));
        let mut empty = json!({"allow": ["a.example"]});
        empty[methods] = json!([]);
        empty[strict] = json!(false);
        let empty = driver_policy(&empty, keys);
        assert_eq!(method_layer(&empty, Method::Post), Some(Layer::Method));
        let plain = driver_policy(&json!({"allow": ["a.example"]}), keys);
        assert_eq!(method_layer(&plain, Method::Post), Some(Layer::Method));
        assert_eq!(method_layer(&plain, Method::Get), None);
    }
    let post = |extra: Json| {
        let mut option = json!({"allow": ["a.example"], "allowMethods": ["POST"]});
        for (key, value) in extra.as_object().into_iter().flatten() {
            option[key] = value.clone();
        }
        method_layer(&driver_policy(&option, NetworkKeys::JS), Method::Post)
    };
    assert_eq!(
        post(json!({"repeatedBuild": true})),
        Some(Layer::RepeatedBuild)
    );
    assert_eq!(
        post(json!({"repeatedBuild": true, "allowRepeatedMethods": false})),
        Some(Layer::RepeatedBuild)
    );
    assert_eq!(
        post(json!({"repeatedBuild": true, "allowRepeatedMethods": true})),
        None
    );
    assert_eq!(post(json!({"allowRepeatedMethods": true})), None);
    assert_eq!(post(json!({"repeatedBuild": false})), None);
    let open = driver_policy(
        &json!({"allow": ["a.example"], "repeatedBuild": true, "allowRepeatedMethods": true}),
        NetworkKeys::JS,
    );
    assert_eq!(method_layer(&open, Method::Post), Some(Layer::Method));
}

/// TP-131 (wire part): each method key error names its field path and never a value: a
/// planted method name is checked absent first. The list length binds before a name.
/// Python has no repeated build, so it refuses the two repeated-build keys as unknown
/// keys. Control: the good keys of each surface parse (above).
#[test]
fn each_method_option_error_names_its_field_path_and_no_value() {
    let six = json!(["POST", "PUT", "PATCH", "DELETE", "OPTIONS", PLANTED]);
    let js = [
        (
            json!({"allowMethods": "POST"}),
            "network.allowMethods must be an array, got string",
        ),
        (
            json!({ "allowMethods": six }),
            "network.allowMethods: a method grant has at most 5 methods",
        ),
        (
            json!({"allowMethods": ["POST", 1]}),
            "network.allowMethods[1] must be a string, got number",
        ),
        (
            json!({"allowMethods": ["POST", PLANTED]}),
            "network.allowMethods[1]: expected POST, PUT, PATCH, DELETE or OPTIONS",
        ),
        (
            json!({"allowMethods": ["post"]}),
            "network.allowMethods[0]: expected POST, PUT, PATCH, DELETE or OPTIONS",
        ),
        (
            json!({"allowMethods": ["POST", "GET"]}),
            "network.allowMethods: GET and HEAD need no method grant",
        ),
        (
            json!({"allowMethods": ["PUT", "PUT"]}),
            "network.allowMethods: a method grant names a method twice",
        ),
        (
            json!({"repeatedBuild": "yes"}),
            "network.repeatedBuild must be a boolean, got string",
        ),
        (
            json!({"allowRepeatedMethods": 1}),
            "network.allowRepeatedMethods must be a boolean, got number",
        ),
        (
            json!({"strictOrigins": null}),
            "network.strictOrigins must be a boolean, got null",
        ),
    ];
    let python = [
        (
            json!({"repeated_build": true}),
            r#"network: unknown option key "repeated_build"; recognised keys are: allow, allow_imports, secrets, allow_methods, strict_origins"#,
        ),
        (
            json!({"allow_repeated_methods": true}),
            r#"network: unknown option key "allow_repeated_methods"; recognised keys are: allow, allow_imports, secrets, allow_methods, strict_origins"#,
        ),
        (
            json!({"allow_methods": ["DELETE", PLANTED]}),
            "network.allow_methods[1]: expected POST, PUT, PATCH, DELETE or OPTIONS",
        ),
        (
            json!({"strict_origins": 1}),
            "network.strict_origins must be a boolean, got number",
        ),
    ];
    let cases = js
        .into_iter()
        .map(|case| (case, NetworkKeys::JS))
        .chain(python.into_iter().map(|case| (case, NetworkKeys::PYTHON)));
    for ((extra, expected), keys) in cases {
        let mut option = json!({"allow": ["a.example"]});
        for (key, value) in extra.as_object().into_iter().flatten() {
            option[key] = value.clone();
        }
        let message = refusal(NetworkOptions::from_json(
            &option,
            keys,
            RunKeyRule::Refused,
        ));
        assert!(!message.contains(PLANTED), "a message shows no method name");
        assert_eq!(message, expected);
    }
}
