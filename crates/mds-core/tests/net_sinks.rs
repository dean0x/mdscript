//! The sinks of request text: a message, a warning, `Debug` and a result field show the
//! URL as declared and the origin, never the expanded URL or response text.

use std::collections::HashMap;

use mds::{
    AllowItem, CompileOptions, CompileResult, FetchContext, FetchState, MdsError, Method,
    NetworkKeys, NetworkOptions, NetworkPolicy, Request, Response, RunKey, RunKeyRule, Step,
    VirtualFs,
};

const MARKER: &str = "marker-from-response";

/// `b` reads a value of the response of `a` into its URL.
const CHAIN: &str =
    "---\ndata:\n  a: https://a.example/a\n  b: https://a.example/b/{{a.x}}\n---\n{{b.n}}\n";
const TEMPLATE: &str = "https://a.example/b/{{a.x}}";

fn context(items: &[&str]) -> FetchContext {
    let items = items
        .iter()
        .map(|item| AllowItem::parse(item).unwrap())
        .collect();
    FetchContext::new(
        NetworkPolicy::new(items).unwrap(),
        RunKey::from_bytes([7; 32]),
    )
}

fn step(files: &[(&str, &str)], ctx: &FetchContext, state: &FetchState) -> Result<Step, MdsError> {
    let files = files
        .iter()
        .map(|&(key, text)| (key.to_owned(), text.to_owned()))
        .collect::<HashMap<_, _>>();
    let fs = VirtualFs::new(files);
    mds::compile_step_virtual_fs(fs, "main.mds", None, CompileOptions::default(), ctx, state)
}

/// Run `main` to its end. `serve` answers each request by its URL path.
fn drive(
    main: &str,
    ctx: &FetchContext,
    serve: impl Fn(&Request) -> Response,
) -> (Result<CompileResult, MdsError>, Vec<Request>) {
    let mut state = FetchState::new();
    let mut sent = Vec::new();
    for _ in 0..=64 {
        match step(&[("main.mds", main)], ctx, &state) {
            Ok(Step::Need(requests)) => {
                for request in requests {
                    state = state.with_response(request.id(), serve(&request)).unwrap();
                    sent.push(request);
                }
            }
            Ok(Step::Done(result)) => return (Ok(*result), sent),
            Ok(other) => panic!("unexpected step {other:?}"),
            Err(error) => return (Err(error), sent),
        }
    }
    panic!("the compile did not end within the round bound");
}

fn serve_chain(status: u16) -> impl Fn(&Request) -> Response {
    move |request| {
        if request.url().path() == "/a" {
            let body = format!(r#"{{"x": "{MARKER}"}}"#);
            Response::http(200, Vec::new(), body.into_bytes())
        } else {
            Response::http(status, Vec::new(), br#"{"n": 1}"#.to_vec())
        }
    }
}

fn record(error: &MdsError) -> String {
    serde_json::to_string(&error.serialize()).unwrap()
}

/// TP-96: a response value in the next URL, which gets 404, is absent from `Display`,
/// `Debug` and the serialized error. Control: the URL template and the origin are in
/// the message, and the marker is in the URL that the sender got.
#[test]
fn a_response_value_in_a_failed_next_url_is_in_no_message() {
    let (result, sent) = drive(CHAIN, &context(&["a.example"]), serve_chain(404));
    let err = result.unwrap_err();
    assert_eq!(err.serialize().code, "mds::network");
    assert_eq!(sent[1].url().path(), format!("/b/{MARKER}"));
    let sinks = [err.to_string(), format!("{err:?}"), record(&err)];
    for sink in &sinks {
        assert!(!sink.contains(MARKER), "{sink}");
    }
    assert!(
        sinks[0].contains(&format!(
            r#"entry "b", URL "{TEMPLATE}", origin "https://a.example": "#
        )),
        "{}",
        sinks[0]
    );
}

/// The `Debug` of a needed request shows the template and the origin, never the
/// expanded URL. Control: the template is there.
#[test]
fn a_needed_request_shows_the_template_in_debug() {
    let ctx = context(&["a.example"]);
    let (_, sent) = drive(CHAIN, &ctx, serve_chain(404));
    let debug = format!("{:?}", sent[1]);
    assert!(!debug.contains(MARKER), "{debug}");
    assert!(debug.contains(TEMPLATE), "{debug}");
    assert_eq!(sent[1].template(), TEMPLATE);
}

/// A finished compile shows the marker in no warning, no remote input and no dependency,
/// in Rust and in canonical JSON. Control: the remote input holds the template.
#[test]
fn a_finished_compile_shows_no_response_value_in_its_metadata() {
    let main = "---\ndata:\n  a: https://a.example/a\n  b: {url: 'https://a.example/b/{{a.x}}', envelope: true}\n---\n{{b.status}}\n";
    let (result, _) = drive(main, &context(&["a.example"]), serve_chain(404));
    let result = result.unwrap();
    let inputs = format!("{:?}", result.remote_inputs);
    for sink in [
        format!("{:?}", result.warnings),
        inputs.clone(),
        format!("{:?}", result.dependencies),
    ] {
        assert!(!sink.contains(MARKER), "{sink}");
    }
    assert!(inputs.contains(TEMPLATE), "{inputs}");
    let mut json = result.to_canonical_json();
    json["output"] = serde_json::Value::Null;
    assert!(!json.to_string().contains(MARKER), "{json}");
    assert!(json.to_string().contains(TEMPLATE), "{json}");
}

/// A policy refusal has the fixed help of its check, in the message record too.
/// Control: the replay help of entries with no replay value stays the same.
#[test]
fn a_refusal_has_the_fixed_help_of_its_check() {
    let main = "---\ndata:\n  a: https://b.example/x\n---\n{{a.n}}\n";
    let err = step(
        &[("main.mds", main)],
        &context(&["a.example"]),
        &FetchState::new(),
    )
    .unwrap_err();
    let serialized = err.serialize();
    assert_eq!(serialized.code, "mds::network_denied");
    assert_eq!(
        serialized.help.as_deref(),
        Some("add the origin to the network allow list of the host")
    );
    let built = MdsError::network_refused(
        "main.mds",
        "a",
        "https://b.example/x",
        "https://b.example",
        context(&["a.example"])
            .policy()
            .check_address("10.0.0.2:443".parse().unwrap())
            .unwrap_err(),
    );
    assert_eq!(
        built.to_string(),
        r#"network access denied for data entries: "main.mds", entry "a", URL "https://b.example/x", origin "https://b.example": transport-address: the address is in a refused range"#
    );
    assert_eq!(
        built.serialize().help.as_deref(),
        Some("to reach an address in a refused range, add its exact IP address and port to the allow list")
    );
    let frontier = MdsError::network_denied(&[("main.mds", "a")]);
    assert_eq!(
        frontier.serialize().help.as_deref(),
        Some("provide a runtime value for each entry to replay it without network access")
    );
}

/// The need form is the one sink of the expanded URL: the need form of the next request
/// holds the response value in its `url` field only, and its `template` holds the URL
/// as declared. Control: the `url` field holds the value.
#[test]
fn the_need_form_holds_the_expanded_url_in_its_url_field_only() {
    let ctx = context(&["a.example"]);
    let start = FetchState::new();
    let Ok(Step::Need(first)) = step(&[("main.mds", CHAIN)], &ctx, &start) else {
        panic!("expected the request of the first entry");
    };
    let state = start
        .with_response(first[0].id(), serve_chain(200)(&first[0]))
        .unwrap();
    let mut need = step(&[("main.mds", CHAIN)], &ctx, &state)
        .unwrap()
        .to_canonical_json(&state);
    let request = &mut need["requests"][0];
    assert_eq!(request["url"], format!("https://a.example/b/{MARKER}"));
    assert_eq!(request["template"], TEMPLATE);
    request["url"] = serde_json::Value::Null;
    assert!(
        !need.to_string().contains(MARKER),
        "only the url field holds the expanded URL"
    );
}

/// The run key reaches no sink. A host gives it in the network option, and it is absent
/// from the `Debug` of the option and of the context, from the need, done and state
/// forms, and from the message of a malformed key, each checked before any other
/// assertion. Control: the need form holds the request of the compile.
#[test]
fn the_run_key_reaches_no_sink() {
    let key = "0f1e2d3c4b5a6978".repeat(4);
    let option = serde_json::json!({
        "allow": ["a.example"],
        "secrets": {"TOKEN": {"value": "planted-value", "origin": "a.example"}},
        "runKey": key,
    });
    let options = NetworkOptions::from_json(&option, NetworkKeys::JS, RunKeyRule::Required)
        .unwrap_or_else(|error| panic!("the option fails: {}", error.serialize().code));
    let debug = format!("{options:?}");
    let (policy, run_key) = options.into_parts();
    let ctx = FetchContext::new(policy, run_key.unwrap());
    let main = "---\ndata:\n  a:\n    url: https://a.example/x\n    headers:\n      Authorization: {secret: TOKEN, prefix: 'Bearer '}\n---\n{{a.n}}\n";
    let start = FetchState::new();
    let need = step(&[("main.mds", main)], &ctx, &start).unwrap();
    let Step::Need(requests) = &need else {
        panic!("expected the request of the entry");
    };
    let id = requests[0].id();
    let need = need.to_canonical_json(&start).to_string();
    let answer = Response::http(200, Vec::new(), br#"{"n": 1}"#.to_vec());
    let state = FetchState::new().with_response(id, answer).unwrap();
    let done = step(&[("main.mds", main)], &ctx, &state)
        .unwrap()
        .to_canonical_json(&state)
        .to_string();
    let mut bad = option.clone();
    bad["runKey"] = serde_json::json!(format!("{}A", &key[..63]));
    let error = NetworkOptions::from_json(&bad, NetworkKeys::JS, RunKeyRule::Required)
        .err()
        .unwrap_or_else(|| panic!("a malformed run key is refused"));
    let sinks = [
        debug,
        format!("{ctx:?}"),
        need.clone(),
        done,
        state.to_json().to_string(),
        error.to_string(),
        record(&error),
    ];
    for sink in &sinks {
        assert!(!sink.contains(&key[..16]), "a sink shows no run key");
        assert!(
            !sink.contains("planted-value"),
            "a sink shows no secret value"
        );
    }
    assert!(
        need.contains(&id.as_hex()),
        "the need form holds the request"
    );
    assert_eq!(
        error.to_string(),
        "invalid options: network.runKey must be 64 lower-case hex digits"
    );
}

/// A value error of a response names the entry, never a key path, because the key is
/// response text. Control: the same value in a data file names its key path.
#[test]
fn a_value_error_of_a_response_names_no_key_path() {
    let body = format!(r#"{{"{MARKER}\u001b": 1}}"#);
    let ctx = context(&["a.example"]);
    let main = "---\ndata:\n  a: https://a.example/a\n---\n{{a}}\n";
    let (result, _) = drive(main, &ctx, |_| {
        Response::http(200, Vec::new(), body.clone().into_bytes())
    });
    let err = result.unwrap_err();
    assert_eq!(err.serialize().code, "mds::data");
    assert_eq!(
        err.to_string(),
        r#"data error in "main.mds", entry "a": forbidden character in a data string or key"#
    );
    let file = "---\ndata:\n  a: ./a.json\n---\n{{a}}\n";
    let err = step(
        &[("main.mds", file), ("a.json", body.as_str())],
        &ctx,
        &FetchState::new(),
    )
    .unwrap_err();
    assert_eq!(err.serialize().code, "mds::data");
    assert!(err.to_string().contains(MARKER), "{err}");
}

/// An effect method refusal has the fixed help of its check, and its message, `Debug`
/// and record show the URL as declared, never a runtime value of the URL, checked first.
/// The method grant check and the repeated-build check each have their own help.
/// Control: with both grants, the needed request holds the value in its URL.
#[test]
fn an_effect_method_refusal_has_the_fixed_help_of_its_check() {
    let main = "---\ndata:\n  a: {url: 'https://a.example/x/{{id}}', method: POST}\n---\n{{a.n}}\n";
    let run = |policy: NetworkPolicy| {
        let fs = VirtualFs::new(HashMap::from([("main.mds".to_owned(), main.to_owned())]));
        let vars = HashMap::from([("id".to_owned(), mds::Value::from(MARKER))]);
        let ctx = FetchContext::new(policy, RunKey::from_bytes([7; 32]));
        mds::compile_step_virtual_fs(
            fs,
            "main.mds",
            Some(vars),
            CompileOptions::default(),
            &ctx,
            &FetchState::new(),
        )
    };
    let base = || NetworkPolicy::new(vec![AllowItem::parse("a.example").unwrap()]).unwrap();
    let post = || base().with_methods(vec![Method::Post]).unwrap();
    for (policy, tail, help) in [
        (
            base(),
            "method: the method is not in the method grant of the host",
            "allow the method with the method grant of the host, in a request of the entry module",
        ),
        (
            post().for_repeated_build(false),
            "repeated-build: an effect method in a repeated build needs its separate grant",
            "a build that compiles again sends an effect method only with the separate grant of the host for repeated builds",
        ),
    ] {
        let err = run(policy).unwrap_err();
        let sinks = [err.to_string(), format!("{err:?}"), record(&err)];
        for sink in &sinks {
            assert!(!sink.contains(MARKER), "an effect refusal shows no URL value");
        }
        let serialized = err.serialize();
        assert_eq!(serialized.code, "mds::network_denied");
        assert_eq!(
            serialized.message,
            format!(
                r#"network access denied for data entries: "main.mds", entry "a", URL "https://a.example/x/{{{{id}}}}", origin "https://a.example": {tail}"#
            )
        );
        assert_eq!(serialized.help.as_deref(), Some(help));
    }
    let Ok(Step::Need(requests)) = run(post().for_repeated_build(true)) else {
        panic!("expected one needed request");
    };
    assert_eq!(requests[0].url().path(), format!("/x/{MARKER}"));
}

/// A runtime value that a request body holds.
const BODY_MARKER: &str = "marker-from-body";

/// TP-142 (core part): a request body reaches the needed request list only. The body
/// value is absent from the `Debug` of the needed request, from the message, `Debug`
/// and record of a failed answer, and from the warnings, remote inputs, dependencies and
/// canonical JSON of a finished compile, each checked before any other assertion.
/// Control: the body of the needed request holds the value, and the need form holds its
/// base64 text.
#[test]
fn a_request_body_reaches_the_needed_request_list_only() {
    let main = "---\ndata:\n  a: {url: 'https://a.example/w', method: POST, body: {v: '{{id}}'}}\n---\n{{a.n}}\n";
    let policy = NetworkPolicy::new(vec![AllowItem::parse("a.example").unwrap()])
        .unwrap()
        .with_methods(vec![Method::Post])
        .unwrap();
    let ctx = FetchContext::new(policy, RunKey::from_bytes([7; 32]));
    let run = |state: &FetchState| {
        let fs = VirtualFs::new(HashMap::from([("main.mds".to_owned(), main.to_owned())]));
        let vars = HashMap::from([("id".to_owned(), mds::Value::from(BODY_MARKER))]);
        mds::compile_step_virtual_fs(
            fs,
            "main.mds",
            Some(vars),
            CompileOptions::default(),
            &ctx,
            state,
        )
    };
    let start = FetchState::new();
    let Ok(Step::Need(requests)) = run(&start) else {
        panic!("expected the request of the entry");
    };
    let id = requests[0].id();
    let debug = format!("{:?}", requests[0]);
    let need = Step::Need(requests.clone()).to_canonical_json(&start);

    let failed = FetchState::new()
        .with_response(id, Response::http(404, Vec::new(), b"{}".to_vec()))
        .unwrap();
    let Err(err) = run(&failed) else {
        panic!("a 404 answer fails the compile");
    };
    let answered = FetchState::new()
        .with_response(id, Response::http(200, Vec::new(), br#"{"n": 1}"#.to_vec()))
        .unwrap();
    let Ok(Step::Done(result)) = run(&answered) else {
        panic!("a 200 answer finishes the compile");
    };
    let sinks = [
        debug,
        err.to_string(),
        format!("{err:?}"),
        record(&err),
        format!("{:?}", result.warnings),
        format!("{:?}", result.remote_inputs),
        format!("{:?}", result.dependencies),
        result.to_canonical_json().to_string(),
    ];
    for sink in &sinks {
        assert!(!sink.contains(BODY_MARKER), "a sink shows no body value");
    }
    assert_eq!(
        requests[0].body(),
        Some(format!(r#"{{"v":"{BODY_MARKER}"}}"#).as_bytes())
    );
    assert_eq!(
        need["requests"][0]["body"],
        "eyJ2IjoibWFya2VyLWZyb20tYm9keSJ9"
    );
}
