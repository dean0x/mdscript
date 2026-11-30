//! The public step API: start and resume with stateless re-derive.

use std::collections::HashMap;

use serde_json::{json, Map};

use mds::{
    AllowItem, CompileOptions, CompileResult, FetchContext, FetchState, HeaderValue, MdsError,
    Method, NativeFs, NetworkPolicy, Request, RequestId, Response, RunKey, Secret, SecretValue,
    Step, TransportFailure, VirtualFs,
};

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

fn step(main: &str, ctx: &FetchContext, state: &FetchState) -> Result<Step, MdsError> {
    let fs = VirtualFs::new(HashMap::from([("main.mds".to_owned(), main.to_owned())]));
    mds::compile_step_virtual_fs(fs, "main.mds", None, CompileOptions::default(), ctx, state)
}

fn need(step: Result<Step, MdsError>) -> Vec<Request> {
    match step {
        Ok(Step::Need(requests)) => requests,
        other => panic!("expected requests, got {other:?}"),
    }
}

fn done(step: Result<Step, MdsError>) -> CompileResult {
    match step {
        Ok(Step::Done(result)) => *result,
        other => panic!("expected a finished compile, got {other:?}"),
    }
}

fn ok(body: &str) -> Response {
    Response::http(200, Vec::new(), body.as_bytes().to_vec())
}

/// The state after an answer of `body` to each request.
fn answered(requests: &[Request], body: &str) -> FetchState {
    requests.iter().fold(FetchState::new(), |state, request| {
        state.with_response(request.id(), ok(body)).unwrap()
    })
}

fn code(error: &MdsError) -> String {
    error.serialize().code
}

const TWO: &str =
    "---\ndata:\n  a: https://a.example/a\n  b: https://b.example/b\n---\n{{a.n}}{{b.n}}\n";

/// TP-78: a second response for one ID fails with fixed text, and an entry name is not a
/// request ID. Control: two IDs are accepted.
#[test]
fn a_duplicate_response_id_fails_and_an_entry_name_is_no_id() {
    let id = RequestId::parse_hex(&"ab".repeat(32)).unwrap();
    let other = RequestId::parse_hex(&"cd".repeat(32)).unwrap();
    let state = FetchState::new().with_response(id, ok("1")).unwrap();
    let err = state.clone().with_response(id, ok("2")).unwrap_err();
    assert_eq!(code(&err), "mds::invalid_options");
    assert_eq!(
        err.to_string(),
        "invalid options: the fetch state already holds a response for this request"
    );
    assert_eq!(state.with_response(other, ok("2")).unwrap().len(), 2);
    for name in ["a", "user", &"A".repeat(64)] {
        assert!(RequestId::parse_hex(name).is_err(), "{name}");
    }
}

/// The state holds at most one response per request of a compile (64). Control: 64.
#[test]
fn the_state_holds_at_most_the_request_cap() {
    let ids: Vec<RequestId> = (0..=64)
        .map(|index| RequestId::parse_hex(&format!("{index:064x}")).unwrap())
        .collect();
    let full = ids[..64].iter().fold(FetchState::new(), |state, id| {
        state.with_response(*id, ok("1")).unwrap()
    });
    assert_eq!(full.len(), 64);
    let err = full.with_response(ids[64], ok("1")).unwrap_err();
    assert_eq!(code(&err), "mds::resource_limit");
    assert_eq!(
        err.to_string(),
        "resource limit exceeded: too many responses in the fetch state (max 64)"
    );
}

/// TP-90: each resume is a fresh compile that runs every check again. A response with
/// an extra ID fails, and so does a narrower allow list. Control: an identical resume
/// completes.
#[test]
fn every_resume_runs_every_check_again() {
    let wide = context(&["a.example", "b.example"]);
    let requests = need(step(TWO, &wide, &FetchState::new()));
    assert_eq!(requests.len(), 2);
    let state = answered(&requests, r#"{"n": 1}"#);

    let extra = RequestId::parse_hex(&"ef".repeat(32)).unwrap();
    let err = step(
        TWO,
        &wide,
        &state.clone().with_response(extra, ok("1")).unwrap(),
    )
    .unwrap_err();
    assert_eq!(code(&err), "mds::invalid_options");
    assert_eq!(
        err.to_string(),
        "invalid options: the fetch state holds a response that this compile did not request"
    );

    let err = step(TWO, &context(&["a.example"]), &state).unwrap_err();
    assert_eq!(code(&err), "mds::network_denied");
    assert!(err.to_string().contains(": allow-list: "), "{err}");

    let first = done(step(TWO, &wide, &state));
    let second = done(step(TWO, &wide, &state));
    assert_eq!(first, second);
    assert_eq!(first.into_markdown().unwrap(), "11\n");
}

/// The result lists each bound URL entry in template form, and `dependencies` holds no
/// URL. Canonical JSON writes `remoteInputs` only when the list is not empty. Control: a
/// compile with no URL entry has no `remoteInputs` key.
#[test]
fn remote_inputs_are_in_template_form_and_dependencies_hold_no_url() {
    let main = "---\nid: 7\ndata:\n  a: https://a.example/items/{{id}}\n---\n{{a.n}}\n";
    let ctx = context(&["a.example"]);
    let requests = need(step(main, &ctx, &FetchState::new()));
    assert_eq!(requests[0].url().path(), "/items/7");
    let result = done(step(main, &ctx, &answered(&requests, r#"{"n": 1}"#)));
    assert!(result.dependencies.is_empty(), "{:?}", result.dependencies);
    let [input] = result.remote_inputs.as_slice() else {
        panic!("expected one remote input, got {:?}", result.remote_inputs);
    };
    assert_eq!(
        (
            input.module.as_str(),
            input.entry.as_str(),
            input.template.as_str(),
            input.origin.as_str()
        ),
        (
            "main.mds",
            "a",
            "https://a.example/items/{{id}}",
            "https://a.example"
        )
    );
    let json = result.to_canonical_json();
    assert_eq!(
        json["remoteInputs"],
        serde_json::json!([{
            "module": "main.mds",
            "entry": "a",
            "template": "https://a.example/items/{{id}}",
            "origin": "https://a.example",
        }])
    );
    assert!(!json.to_string().contains("/items/7"), "{json}");

    let plain = done(step("Hello!\n", &ctx, &FetchState::new()));
    assert!(plain.remote_inputs.is_empty());
    assert!(plain.to_canonical_json().get("remoteInputs").is_none());
}

/// A transport failure enters as a fixed kind: a refused address gives the policy code
/// and a failure that is not a refusal gives `mds::network`.
#[test]
fn a_transport_failure_enters_as_a_fixed_kind() {
    let main = "---\ndata:\n  a: https://a.example/a\n---\n{{a.n}}\n";
    let ctx = context(&["a.example"]);
    let requests = need(step(main, &ctx, &FetchState::new()));
    for (failure, expected, tail) in [
        (
            TransportFailure::AddressRefused,
            "mds::network_denied",
            "transport-address: the address is in a refused range",
        ),
        (
            TransportFailure::Timeout,
            "mds::network",
            "the request timed out",
        ),
    ] {
        let state = FetchState::new()
            .with_response(requests[0].id(), Response::failed(failure))
            .unwrap();
        let err = step(main, &ctx, &state).unwrap_err();
        assert_eq!(code(&err), expected, "{err}");
        assert!(err.to_string().ends_with(tail), "{err}");
    }
}

/// TP-111: an answer that the sender refused for its own allow list gives the policy
/// code at the allow-list layer, with the help of that check. Control: a 200 answer to
/// the same request completes.
#[test]
fn an_origin_refused_answer_is_denied_at_the_allow_list_layer() {
    let main = "---\ndata:\n  a: https://a.example/a\n---\n{{a.n}}\n";
    let ctx = context(&["a.example"]);
    let requests = need(step(main, &ctx, &FetchState::new()));
    let refused = FetchState::new()
        .with_response(
            requests[0].id(),
            Response::failed(TransportFailure::OriginRefused),
        )
        .unwrap();
    let err = step(main, &ctx, &refused).unwrap_err();
    assert_eq!(code(&err), "mds::network_denied", "{err}");
    assert_eq!(
        err.to_string(),
        r#"network access denied for data entries: "main.mds", entry "a", URL "https://a.example/a", origin "https://a.example": allow-list: the sender refuses an origin that is not in its allow list"#
    );
    assert_eq!(
        err.serialize().help.as_deref(),
        Some("add the origin to the network allow list of the host")
    );

    let result = done(step(main, &ctx, &answered(&requests, r#"{"n": 1}"#)));
    assert_eq!(result.into_markdown().unwrap(), "1\n");
}

/// The shared encoder vector file, which the napi, Python and WASM step tests read too.
const VECTORS: &str = include_str!("fixtures/encode-vectors.json");

/// A vector value from its code points, each written as `U+` and hex digits.
fn from_code_points(points: &serde_json::Value) -> String {
    points
        .as_array()
        .unwrap()
        .iter()
        .map(|point| {
            let hex = point.as_str().unwrap().strip_prefix("U+").unwrap();
            char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap()
        })
        .collect()
}

/// TP-75 (Rust row): each vector of the shared file, given as a runtime variable, gives
/// the expected request bytes in the path, the query and a header of the need form, or
/// the expected error code. Control: the first vector, `abc`, gives its bytes in each
/// placement.
#[test]
fn each_shared_vector_gives_its_request_bytes_or_its_code() {
    let file: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
    let allow: Vec<&str> = file["allow"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect();
    let ctx = context(&allow);
    let variable = file["variable"].as_str().unwrap();
    let vectors = file["vectors"].as_array().unwrap();
    assert_eq!(vectors.len(), 12);
    assert_eq!(vectors[0]["name"], "abc");
    assert!(["path", "query", "header"]
        .iter()
        .all(|placement| vectors[0][placement].get("code").is_none()));
    for vector in vectors {
        let name = vector["name"].as_str().unwrap();
        let value = from_code_points(&vector["codepoints"]);
        for placement in ["path", "query", "header"] {
            let source = file["sources"][placement].as_str().unwrap();
            let fs = VirtualFs::new(HashMap::from([("main.mds".to_owned(), source.to_owned())]));
            let runtime = HashMap::from([(variable.to_owned(), mds::Value::String(value.clone()))]);
            let start = FetchState::new();
            let options = CompileOptions::default();
            let result =
                mds::compile_step_virtual_fs(fs, "main.mds", Some(runtime), options, &ctx, &start);
            let expected = &vector[placement];
            match result {
                Ok(step) => {
                    let need = step.to_canonical_json(&start);
                    assert_eq!(need["kind"], "need", "{name} {placement}");
                    let [request] = need["requests"].as_array().unwrap().as_slice() else {
                        panic!("{name} {placement}: expected one request");
                    };
                    let (got, key) = if placement == "header" {
                        assert_eq!(request["headers"][0]["name"], "X-V");
                        (&request["headers"][0]["value"], "value")
                    } else {
                        (&request["url"], "url")
                    };
                    assert_eq!(got, &expected[key], "{name} {placement}");
                }
                Err(error) => assert_eq!(
                    error.serialize().code,
                    expected["code"],
                    "{name} {placement}"
                ),
            }
        }
    }
}

/// TP-75 (Rust body row): each vector of the shared file with a body row, given as a
/// runtime variable, gives a request whose body bytes are the UTF-8 bytes of the row
/// text: a whole-leaf reference and a leaf with other text, each one JSON string with no
/// percent-encoding. The need form holds a body for it. Control: the `abc` row has a
/// body row, and a vector with no body row is not compiled.
#[test]
fn each_shared_body_vector_gives_its_body_bytes() {
    let file: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
    let items = file["allow"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| AllowItem::parse(item.as_str().unwrap()).unwrap())
        .collect();
    let methods = file["methods"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| Method::parse(name.as_str().unwrap()).unwrap())
        .collect();
    let policy = NetworkPolicy::new(items)
        .unwrap()
        .with_methods(methods)
        .unwrap();
    let ctx = FetchContext::new(policy, RunKey::from_bytes([7; 32]));
    let variable = file["variable"].as_str().unwrap();
    let source = file["sources"]["body"].as_str().unwrap();
    let rows: Vec<&serde_json::Value> = file["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|vector| vector.get("body").is_some())
        .collect();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0]["name"], "abc");
    for vector in rows {
        let name = vector["name"].as_str().unwrap();
        let value = from_code_points(&vector["codepoints"]);
        let fs = VirtualFs::new(HashMap::from([("main.mds".to_owned(), source.to_owned())]));
        let runtime = HashMap::from([(variable.to_owned(), mds::Value::String(value))]);
        let start = FetchState::new();
        let step = mds::compile_step_virtual_fs(
            fs,
            "main.mds",
            Some(runtime),
            CompileOptions::default(),
            &ctx,
            &start,
        );
        let requests = need(step);
        let [request] = requests.as_slice() else {
            panic!("{name}: expected one request");
        };
        let text = vector["body"]["text"].as_str().unwrap();
        assert_eq!(request.body(), Some(text.as_bytes()), "{name}");
        let form = Step::Need(requests.clone()).to_canonical_json(&start);
        assert!(form["requests"][0]["body"].is_string(), "{name}");
    }
}

/// The base64 text of the body `{"n": 1}`.
const N_ONE: &str = "eyJuIjogMX0=";

/// TP-78 and TP-90: a host runs the compile through the JSON forms only. A state whose
/// response key is an entry name fails with one message that does not show the key, and
/// so does a state with an options field. Control: the exact hex keys of the need form
/// complete with the expected output, and an identical resume gives the same result.
#[test]
fn a_host_runs_the_compile_through_the_json_forms() {
    let ctx = context(&["a.example", "b.example"]);
    let start = FetchState::from_json(&json!({"responses": {}})).unwrap();
    let need = step(TWO, &ctx, &start).unwrap().to_canonical_json(&start);
    assert_eq!(need["kind"], "need");
    let answer = json!({"status": 200, "headers": [], "body": N_ONE});
    let mut responses = Map::new();
    for request in need["requests"].as_array().unwrap() {
        let id = request["id"].as_str().unwrap();
        responses.insert(id.to_owned(), answer.clone());
    }
    assert_eq!(responses.len(), 2);
    let state = json!({ "responses": responses });

    let mut named = Map::new();
    named.insert("a".to_owned(), answer.clone());
    let err = FetchState::from_json(&json!({ "responses": named })).unwrap_err();
    assert_eq!(code(&err), "mds::invalid_options");
    assert_eq!(
        err.to_string(),
        "invalid options: the fetch state holds a key that is not a request ID"
    );
    let mut options = state.clone();
    options["options"] = json!({"allow": ["c.example"]});
    let err = FetchState::from_json(&options).unwrap_err();
    assert_eq!(code(&err), "mds::invalid_options");
    assert_eq!(
        err.to_string(),
        r#"invalid options: the fetch state: unknown option key "options"; recognised keys are: responses"#
    );

    let parsed = FetchState::from_json(&state).unwrap();
    let first = step(TWO, &ctx, &parsed).unwrap().to_canonical_json(&parsed);
    let again = FetchState::from_json(&parsed.to_json()).unwrap();
    let second = step(TWO, &ctx, &again).unwrap().to_canonical_json(&again);
    assert_eq!(first, second);
    assert_eq!(first["kind"], "done");
    assert_eq!(first["result"]["output"], "11\n");
}

/// Two URL entries of two levels: the URL of `repos` holds a value of `user`.
const LEVELS: &str = "---\ndata:\n  user:\n    url: \"https://a.example/user\"\n  repos:\n    url: \"https://a.example/users/{{user.id}}/repos\"\n---\n{{repos.count}}\n";

/// The base64 texts of the bodies `{"id": "u1"}`, `{"id": "u2"}` and `{"count": 3}`.
const USER_U1: &str = "eyJpZCI6ICJ1MSJ9";
const USER_U2: &str = "eyJpZCI6ICJ1MiJ9";
const COUNT_3: &str = "eyJjb3VudCI6IDN9";

/// One step through the JSON forms: the state from its JSON form, the step in its JSON form.
fn json_step(main: &str, ctx: &FetchContext, state: &serde_json::Value) -> serde_json::Value {
    let state = FetchState::from_json(state).unwrap();
    step(main, ctx, &state).unwrap().to_canonical_json(&state)
}

/// The JSON state `state` with an HTTP 200 answer of `body` to each request of `need`.
fn answer_each(
    need: &serde_json::Value,
    body: &str,
    state: &serde_json::Value,
) -> serde_json::Value {
    let mut responses = state["responses"].as_object().unwrap().clone();
    for request in need["requests"].as_array().unwrap() {
        let id = request["id"].as_str().unwrap().to_owned();
        responses.insert(id, json!({"status": 200, "headers": [], "body": body}));
    }
    json!({ "responses": responses })
}

/// The values of one field of each request of a need form.
fn fields(need: &serde_json::Value, field: &str) -> Vec<serde_json::Value> {
    need["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|request| request[field].clone())
        .collect()
}

/// TP-116 (Rust part): the two-level template of the napi and JS parts gives equal
/// request IDs and request lists through start and resume, and the output `3`. Control:
/// another first response gives another second request ID.
#[test]
fn a_two_level_template_gives_equal_requests_and_output_through_start_and_resume() {
    let ctx = context(&["a.example"]);
    let start = json!({"responses": {}});
    let first = json_step(LEVELS, &ctx, &start);
    assert_eq!(first["kind"], "need");
    assert_eq!(
        first["requests"],
        json_step(LEVELS, &ctx, &start)["requests"]
    );
    assert_eq!(fields(&first, "url"), [json!("https://a.example/user")]);

    let after_user = answer_each(&first, USER_U1, &start);
    let second = json_step(LEVELS, &ctx, &after_user);
    assert_eq!(second["kind"], "need");
    assert_eq!(
        second["requests"],
        json_step(LEVELS, &ctx, &after_user)["requests"]
    );
    assert_eq!(
        fields(&second, "url"),
        [json!("https://a.example/users/u1/repos")]
    );

    let done = json_step(LEVELS, &ctx, &answer_each(&second, COUNT_3, &after_user));
    assert_eq!(done["kind"], "done");
    assert_eq!(done["result"]["output"], "3\n");

    let other = json_step(LEVELS, &ctx, &answer_each(&first, USER_U2, &start));
    assert_eq!(
        fields(&other, "url"),
        [json!("https://a.example/users/u2/repos")]
    );
    assert_ne!(fields(&other, "id"), fields(&second, "id"));
}

/// The value depth cap of the data values.
const DEPTH_CAP: usize = 64;

/// An envelope puts the body one level deeper. Thus a body with a value at the depth cap
/// fails with a data error, not with an internal error. Control: the same body with no
/// envelope binds.
#[test]
fn an_envelope_over_a_body_at_the_depth_cap_fails_with_a_data_error() {
    let ctx = context(&["a.example"]);
    let body = format!("{}1{}", r#"{"n":"#.repeat(DEPTH_CAP), "}".repeat(DEPTH_CAP));
    let wrapped =
        "---\ndata:\n  a: {url: 'https://a.example/a', envelope: true}\n---\n{{a.status}}\n";
    let requests = need(step(wrapped, &ctx, &FetchState::new()));
    let err = step(wrapped, &ctx, &answered(&requests, &body)).unwrap_err();
    assert!(!matches!(err, MdsError::Internal), "{err}");
    assert_eq!(code(&err), "mds::data", "{err}");
    assert_eq!(
        err.to_string(),
        r#"data error in "main.mds", entry "a", field "body": value nesting exceeds maximum depth of 64"#
    );

    let plain = "---\ndata:\n  a: https://a.example/a\n---\n@if a.n:\nbound\n@end\n";
    let requests = need(step(plain, &ctx, &FetchState::new()));
    let result = done(step(plain, &ctx, &answered(&requests, &body)));
    assert_eq!(result.into_markdown().unwrap(), "bound\n");
}

/// A data file that changes between two steps is read again: each step is a fresh
/// compile that keeps no value of the step before it.
#[test]
fn a_data_file_changed_between_two_steps_is_read_again() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(root.join(".mdsroot"), "").unwrap();
    std::fs::write(root.join("cfg.json"), r#"{"name": "old"}"#).unwrap();
    let main = root.join("main.mds");
    std::fs::write(
        &main,
        "---\ndata:\n  cfg: ./cfg.json\n  remote: https://a.example/x\n---\n{{cfg.name}} {{remote.n}}\n",
    )
    .unwrap();
    let ctx = context(&["a.example"]);
    let run = |state: &FetchState| {
        mds::compile_step_native_fs(
            NativeFs::new(),
            &main,
            None,
            CompileOptions::default(),
            &ctx,
            state,
        )
    };
    let requests = need(run(&FetchState::new()));
    std::fs::write(root.join("cfg.json"), r#"{"name": "new"}"#).unwrap();
    let result = done(run(&answered(&requests, r#"{"n": 1}"#)));
    assert!(
        result
            .dependencies
            .iter()
            .all(|path| path.ends_with("cfg.json")),
        "{:?}",
        result.dependencies
    );
    assert_eq!(result.into_markdown().unwrap(), "new 1\n");
}

/// A string source steps as a module does.
#[test]
fn a_string_source_steps_as_a_module_does() {
    let ctx = context(&["a.example"]);
    let source = "---\ndata:\n  a: https://a.example/a\n---\n{{a.n}}\n";
    let run = |state: &FetchState| {
        mds::compile_step_str(source, None, None, CompileOptions::default(), &ctx, state)
    };
    let requests = need(run(&FetchState::new()));
    let result = done(run(&answered(&requests, r#"{"n": 4}"#)));
    assert_eq!(result.into_markdown().unwrap(), "4\n");
}

/// A context for `a.example` with the import opt-in and a grant for `method`.
fn effect_context(method: Method) -> FetchContext {
    let policy = NetworkPolicy::new(vec![AllowItem::parse("a.example").unwrap()])
        .unwrap()
        .with_imports(true)
        .with_methods(vec![method])
        .unwrap();
    FetchContext::new(policy, RunKey::from_bytes([7; 32]))
}

/// One step of `main.mds` with the modules of `files` and the runtime values of `vars`.
fn step_files(
    files: &[(&str, &str)],
    vars: Option<HashMap<String, mds::Value>>,
    ctx: &FetchContext,
) -> Result<Step, MdsError> {
    let files = files
        .iter()
        .map(|&(key, text)| (key.to_owned(), text.to_owned()))
        .collect();
    mds::compile_step_virtual_fs(
        VirtualFs::new(files),
        "main.mds",
        vars,
        CompileOptions::default(),
        ctx,
        &FetchState::new(),
    )
}

/// A module with one POST entry `a`.
const EFFECT_MODULE: &str =
    "---\ndata:\n  a: {url: 'https://a.example/write', method: POST}\n---\n{{a}}\n";

/// TP-105 (core part): an effect method in an imported module and in an
/// `@extends` base fails with the policy code at the method check, with the import
/// opt-in and the method grant, replayed or not, and no request exists. Control: the
/// same entry in the entry module gives one need, and replayed there it renders the
/// runtime value.
#[test]
fn an_effect_method_in_an_imported_module_is_refused() {
    let ctx = effect_context(Method::Post);
    let replay = || {
        Some(HashMap::from([(
            "a".to_owned(),
            mds::Value::from("replayed"),
        )]))
    };
    for main in [
        "@import \"./lib.mds\" as lib\n@include lib\n",
        "@extends \"./lib.mds\"\n",
    ] {
        let files = [("main.mds", main), ("lib.mds", EFFECT_MODULE)];
        for vars in [None, replay()] {
            let replayed = vars.is_some();
            let err = step_files(&files, vars, &ctx).unwrap_err();
            assert_eq!(code(&err), "mds::network_denied", "{main} {replayed}");
            assert_eq!(
                err.to_string(),
                r#"network access denied for data entries: "lib.mds", entry "a", URL "https://a.example/write", origin "https://a.example": method: an effect method is allowed in the entry module only"#,
                "{main} {replayed}"
            );
            assert_eq!(
                err.serialize().help.as_deref(),
                Some("allow the method with the method grant of the host, in a request of the entry module"),
                "{main} {replayed}"
            );
        }
    }

    let requests = need(step_files(&[("main.mds", EFFECT_MODULE)], None, &ctx));
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method(), Method::Post);
    let result = done(step_files(&[("main.mds", EFFECT_MODULE)], replay(), &ctx));
    assert_eq!(result.into_markdown().unwrap(), "replayed\n");
}

/// TP-141: a replayed DELETE in an imported module gives the policy code.
/// The same entry in the entry module completes with no request.
#[test]
fn a_replayed_delete_in_an_imported_module_is_refused() {
    let ctx = effect_context(Method::Delete);
    let source = "---\ndata:\n  a: {url: 'https://a.example/item', method: DELETE}\n---\n{{a}}\n";
    let replay = || {
        Some(HashMap::from([(
            "a".to_owned(),
            mds::Value::from("replayed"),
        )]))
    };
    let files = [
        ("main.mds", "@import \"./lib.mds\" as lib\n@include lib\n"),
        ("lib.mds", source),
    ];
    let err = step_files(&files, replay(), &ctx).expect_err("an imported DELETE must be refused");
    assert_eq!(code(&err), "mds::network_denied");

    let result = done(step_files(&[("main.mds", source)], replay(), &ctx));
    assert_eq!(result.into_markdown().unwrap(), "replayed\n");
}

/// An answer that the sender refused for its own method grant gives the policy code at
/// the method check, with the help of that check. Control: a 200 answer to the same
/// request completes.
#[test]
fn a_method_refused_answer_is_denied_at_the_method_layer() {
    let ctx = effect_context(Method::Post);
    let requests = need(step(EFFECT_MODULE, &ctx, &FetchState::new()));
    let refused = FetchState::new()
        .with_response(
            requests[0].id(),
            Response::failed(TransportFailure::MethodRefused),
        )
        .unwrap();
    let err = step(EFFECT_MODULE, &ctx, &refused).unwrap_err();
    assert_eq!(code(&err), "mds::network_denied", "{err}");
    assert_eq!(
        err.to_string(),
        r#"network access denied for data entries: "main.mds", entry "a", URL "https://a.example/write", origin "https://a.example": method: the sender refuses a method that its own grant does not allow"#
    );
    assert_eq!(
        err.serialize().help.as_deref(),
        Some(
            "allow the method with the method grant of the host, in a request of the entry module"
        )
    );

    let result = done(step(EFFECT_MODULE, &ctx, &answered(&requests, r#""sent""#)));
    assert_eq!(result.into_markdown().unwrap(), "sent\n");
}

/// A context for `a.example` and `b.example` with the method grant of POST and DELETE and
/// the host secret `KEY` for `https://a.example`, with the strict origin option when
/// `strict` is true.
fn strict_context(strict: bool) -> FetchContext {
    let item = AllowItem::parse("a.example").unwrap();
    let value = SecretValue::new("k1".to_owned()).unwrap();
    let secret = Secret::new("KEY", value, item.origin()).unwrap();
    let policy = NetworkPolicy::new(vec![item, AllowItem::parse("b.example").unwrap()])
        .unwrap()
        .with_methods(vec![Method::Post, Method::Delete])
        .unwrap()
        .with_secret(secret)
        .unwrap()
        .with_strict_origins(strict);
    FetchContext::new(policy, RunKey::from_bytes([7; 32]))
}

/// The check and the reason of a refusal of the strict origin option.
const STRICT_REFUSAL: &str = "reference-origin: a secret or effect request references a value of another origin or a runtime value";

/// The help of a refusal of the strict origin option.
const STRICT_HELP: &str = "move the value into the request from its own origin, or turn off the strict origin option of the host";

/// A DELETE entry `b` on `https://b.example` that puts the `id` of the entry `a` of
/// `https://a.example` in its path.
const CROSS_ORIGIN: &str = "---\ndata:\n  a: https://a.example/a\n  b: {url: 'https://b.example/items/{{a.id}}', method: DELETE}\n---\n{{b}}\n";

/// TP-104 (strict part): with the strict origin option, an effect request that uses a
/// value of a URL entry of another origin fails at the reference origin check, before any
/// request exists and also when the answer of that entry is in the state. A replayed
/// entry of the same origin is a runtime value and fails too. The message shows no value.
/// Controls: without the strict option the effect request gets the value; with the entry
/// on the origin of the effect request, the strict option gives one need for each level.
#[test]
fn a_strict_effect_request_refuses_a_value_of_another_origin() {
    const VALUE: &str = r#"{"id": "victim"}"#;
    let open = strict_context(false);
    let first = need(step(CROSS_ORIGIN, &open, &FetchState::new()));
    assert_eq!(
        first.len(),
        1,
        "control: the entry a needs its request first"
    );
    let answered_a = answered(&first, VALUE);
    let second = need(step(CROSS_ORIGIN, &open, &answered_a));
    assert_eq!(second.len(), 1, "control: the entry b needs its request");
    assert_eq!(second[0].method(), Method::Delete);
    assert_eq!(
        second[0].url().path(),
        "/items/victim",
        "control: b holds the value"
    );

    let strict = strict_context(true);
    let same_origin = CROSS_ORIGIN.replace("https://a.example/a", "https://b.example/a");
    let replay = HashMap::from([(
        "a".to_owned(),
        mds::Value::Object(HashMap::from([(
            "id".to_owned(),
            mds::Value::from("victim"),
        )])),
    )]);
    let rows = [
        (
            "first round",
            step(CROSS_ORIGIN, &strict, &FetchState::new()),
        ),
        ("answer of a", step(CROSS_ORIGIN, &strict, &answered_a)),
        (
            "replayed",
            step_files(&[("main.mds", &same_origin)], Some(replay), &strict),
        ),
    ];
    for (label, result) in rows {
        let err = result.unwrap_err();
        let sinks = [err.to_string(), format!("{err:?}")];
        for sink in &sinks {
            assert!(
                !sink.contains("victim"),
                "{label}: the refusal shows no value"
            );
        }
        assert_eq!(code(&err), "mds::network_denied", "{label}");
        assert_eq!(
            err.to_string(),
            format!(
                r#"network access denied for data entries: "main.mds", entry "b", URL "https://b.example/items/{{{{a.id}}}}", origin "https://b.example": {STRICT_REFUSAL}"#
            ),
            "{label}"
        );
        assert_eq!(
            err.serialize().help.as_deref(),
            Some(STRICT_HELP),
            "{label}"
        );
    }

    let first = need(step(&same_origin, &strict, &FetchState::new()));
    assert_eq!(first.len(), 1, "control: same origin, the entry a first");
    let second = need(step(&same_origin, &strict, &answered(&first, VALUE)));
    assert_eq!(second.len(), 1, "control: same origin, then the entry b");
    assert_eq!(second[0].method(), Method::Delete);
    assert_eq!(second[0].url().path(), "/items/victim");
}

/// TP-140 (core part): with the strict origin option, a request with a secret header, an
/// effect request and an effect request with a secret header each refuse a runtime
/// value. Controls: without the strict option each row gives one need; with the strict
/// option, a GET with no secret header can use the runtime value, and an effect request
/// can use a frontmatter value.
#[test]
fn a_strict_secret_or_effect_request_refuses_a_runtime_value() {
    const SECRET: &str = "headers: {X-Api-Key: {secret: KEY, prefix: ''}}";
    let runtime = || Some(HashMap::from([("id".to_owned(), mds::Value::from("v1"))]));
    let rows = [
        ("secret", format!(", {SECRET}"), "", true),
        ("effect", ", method: POST".to_owned(), "", true),
        (
            "secret effect",
            format!(", method: POST, {SECRET}"),
            "",
            true,
        ),
        ("plain", String::new(), "", false),
        (
            "frontmatter",
            ", method: POST".to_owned(),
            "id: v1\n",
            false,
        ),
    ];
    for (label, tail, frontmatter, refused) in rows {
        let main = format!(
            "---\n{frontmatter}data:\n  a: {{url: 'https://a.example/x/{{{{id}}}}'{tail}}}\n---\n{{{{a}}}}\n"
        );
        let files = [("main.mds", main.as_str())];
        let vars = || frontmatter.is_empty().then(runtime).flatten();
        let open = need(step_files(&files, vars(), &strict_context(false)));
        assert_eq!(open.len(), 1, "{label}: control without the strict option");
        let result = step_files(&files, vars(), &strict_context(true));
        if refused {
            let err = result.unwrap_err();
            assert_eq!(code(&err), "mds::network_denied", "{label}");
            assert_eq!(
                err.to_string(),
                format!(
                    r#"network access denied for data entries: "main.mds", entry "a", URL "https://a.example/x/{{{{id}}}}", origin "https://a.example": {STRICT_REFUSAL}"#
                ),
                "{label}"
            );
        } else {
            let requests = need(result);
            assert_eq!(requests.len(), 1, "{label}: control with the strict option");
            assert_eq!(requests[0].url().path(), "/x/v1", "{label}");
        }
    }
}

const POST_URL: &str = "https://b.example/write";

fn assert_post_reference_refused(result: Result<Step, MdsError>) {
    let Err(err) = result else {
        panic!("expected a reference origin refusal before any need");
    };
    assert_eq!(code(&err), "mds::network_denied");
    assert_eq!(
        err.to_string(),
        format!(
            r#"network access denied for data entries: "main.mds", entry "post", URL "{POST_URL}", origin "https://b.example": {STRICT_REFUSAL}"#
        )
    );
}

fn runtime_post(field: &str) -> Request {
    let main = format!(
        "---\ndata:\n  post: {{url: '{POST_URL}', method: POST, {field}}}\n---\n{{{{post}}}}\n"
    );
    let files = [("main.mds", main.as_str())];
    let vars = || Some(HashMap::from([("id".to_owned(), mds::Value::from("v1"))]));
    assert_post_reference_refused(step_files(&files, vars(), &strict_context(true)));

    let mut requests = need(step_files(&files, vars(), &strict_context(false)));
    assert_eq!(requests.len(), 1);
    let request = requests.pop().unwrap();
    assert_eq!(request.method(), Method::Post);
    assert_eq!(request.url().to_text(), POST_URL);
    request
}

#[test]
fn a_strict_post_refuses_a_runtime_value_in_the_body() {
    let request = runtime_post("body: {id: '{{id}}'}");
    assert_eq!(request.body(), Some(r#"{"id":"v1"}"#.as_bytes()));
}

#[test]
fn a_strict_post_refuses_a_runtime_value_in_a_text_header() {
    let request = runtime_post("headers: {X-Item: '{{id}}'}");
    let header = request
        .headers()
        .iter()
        .find(|header| header.name().eq_ignore_ascii_case("X-Item"))
        .expect("expected an X-Item header");
    assert_eq!(header.value(), &HeaderValue::Text("v1".to_owned()));
}

#[test]
fn a_strict_post_refuses_a_body_value_of_another_origin() {
    let source = |host| {
        format!(
            "---\ndata:\n  input: https://{host}/input\n  post: {{url: '{POST_URL}', method: POST, body: {{id: '{{{{input.id}}}}'}}}}\n---\n{{{{post}}}}\n"
        )
    };
    let strict = strict_context(true);
    let start = FetchState::new();
    assert_post_reference_refused(step(&source("a.example"), &strict, &start));

    let same_origin = source("b.example");
    let first = need(step(&same_origin, &strict, &start));
    let [get] = first.as_slice() else {
        panic!("expected one request for the input");
    };
    assert_eq!(get.method(), Method::Get);
    assert_eq!(get.url().to_text(), "https://b.example/input");

    let second = need(step(
        &same_origin,
        &strict,
        &answered(&first, r#"{"id":"v1"}"#),
    ));
    let [post] = second.as_slice() else {
        panic!("expected one POST request");
    };
    assert_eq!(post.method(), Method::Post);
    assert_eq!(post.url().to_text(), POST_URL);
    assert_eq!(post.body(), Some(r#"{"id":"v1"}"#.as_bytes()));
}
