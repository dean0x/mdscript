//! The plain HTTP sender: the address check of each lookup answer, one lookup per
//! request, no redirect, the deadline, the body and header caps and the fixed request
//! headers. Every listener is a thread on `127.0.0.1:0` in this process.

mod common;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{
    answer, effect_policy, entry, failure, header, http, policy, read_head, read_request, reply_on,
    request, soon, step, try_step, Reply, Scripted, Server,
};
use mds::{FetchState, Method, Step, TransportFailure, MAX_RESPONSE_BYTES};
use mds_fetch::{Driver, Fetcher};

const OK: &[u8] = b"{\"n\": 1}";

/// Each effect method, so a policy with this grant allows every method.
const EFFECTS: [Method; 5] = [
    Method::Post,
    Method::Put,
    Method::Patch,
    Method::Delete,
    Method::Options,
];

/// A listener that answers each request with 200 and [`OK`].
fn ok_server() -> Server {
    Server::start(Reply::bytes(answer("200 OK", "", OK)))
}

/// A request for `api.test` on the port of `server`, with the allow items of that name
/// and of `127.0.0.1` with the port, so a lookup answer of `127.0.0.1` can pass.
fn named(server: &Server) -> (std::sync::Arc<mds::NetworkPolicy>, mds::Request) {
    let port = server.port();
    let policy = policy(&[
        &format!("http://api.test:{port}"),
        &format!("127.0.0.1:{port}"),
    ]);
    let request = request(&entry(&format!("url: 'http://api.test:{port}/x'")), &policy);
    (policy, request)
}

/// TP-86: a lookup answer in a refused range fails with the address failure and opens no
/// connection: a mapped IPv6 loopback, the IPv6 loopback, an IPv6 link-local and a
/// private IPv4 address. One refused address in an answer refuses the request. Control:
/// the answer `127.0.0.1`, with that exact address and port listed, connects once.
#[test]
fn a_refused_lookup_answer_fails_and_opens_no_connection() {
    for answer in [
        &["::ffff:127.0.0.1"][..],
        &["::1"],
        &["fe80::1"],
        &["10.0.0.1"],
        &["127.0.0.1", "10.0.0.1"],
    ] {
        let server = ok_server();
        let (policy, request) = named(&server);
        let (lookup, calls) = Scripted::new(&[answer]);
        let fetcher = Fetcher::new(policy, &[]).unwrap().with_lookup(lookup);
        let response = fetcher.send(&request, soon());
        assert_eq!(
            failure(&response),
            Some(TransportFailure::AddressRefused),
            "{answer:?}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1, "{answer:?}");
        assert_eq!(server.stop().connections, 0, "{answer:?}");
    }

    let server = ok_server();
    let (policy, request) = named(&server);
    let (lookup, calls) = Scripted::new(&[&["127.0.0.1"]]);
    let fetcher = Fetcher::new(policy, &[]).unwrap().with_lookup(lookup);
    let response = fetcher.send(&request, soon());
    assert_eq!(http(&response), Some((200, OK)));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(server.stop().connections, 1);
}

/// An IP address host needs no lookup: the lookup is not called, and the request
/// connects once to that address.
#[test]
fn an_ip_address_host_needs_no_lookup() {
    let server = ok_server();
    let port = server.port();
    let policy = policy(&[&format!("http://127.0.0.1:{port}")]);
    let request = request(
        &entry(&format!("url: 'http://127.0.0.1:{port}/x'")),
        &policy,
    );
    let (lookup, calls) = Scripted::new(&[&["10.0.0.1"]]);
    let fetcher = Fetcher::new(policy, &[]).unwrap().with_lookup(lookup);
    assert_eq!(http(&fetcher.send(&request, soon())), Some((200, OK)));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(server.stop().connections, 1);
}

/// TP-87: a lookup that changes its answer is called once per request, and the
/// connection goes to the address that passed the check. The next request looks up
/// again, so the new answer is checked and refused.
#[test]
fn a_changing_lookup_is_called_once_and_the_checked_address_connects() {
    let server = ok_server();
    let (policy, request) = named(&server);
    let (lookup, calls) = Scripted::new(&[&["127.0.0.1"], &["10.0.0.1"]]);
    let fetcher = Fetcher::new(policy, &[]).unwrap().with_lookup(lookup);
    assert_eq!(http(&fetcher.send(&request, soon())), Some((200, OK)));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let again = fetcher.send(&request, soon());
    assert_eq!(failure(&again), Some(TransportFailure::AddressRefused));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(server.stop().connections, 1);
}

/// TP-87: a 302 comes back as it is, with its `Location`. The sender sends one request
/// and follows nothing: the core checks each hop.
#[test]
fn a_redirect_comes_back_unfollowed() {
    let location = "Location: http://169.254.169.254/latest\r\n";
    let server = Server::start(Reply::bytes(answer("302 Found", location, b"")));
    let port = server.port();
    let policy = policy(&[&format!("http://127.0.0.1:{port}")]);
    let request = request(
        &entry(&format!("url: 'http://127.0.0.1:{port}/x'")),
        &policy,
    );
    let response = Fetcher::new(policy, &[]).unwrap().send(&request, soon());
    assert_eq!(http(&response), Some((302, &b""[..])));
    assert_eq!(
        header(&response, "location"),
        Some(&b"http://169.254.169.254/latest"[..])
    );
    let seen = server.stop();
    assert_eq!(seen.connections, 1);
    assert!(
        seen.heads[0].starts_with("GET /x HTTP/1.1\r\n"),
        "{:?}",
        seen.heads
    );
}

/// A lookup answer with more addresses than the cap fails the request and opens no
/// connection. Control: an answer at the cap connects.
#[test]
fn a_lookup_answer_past_the_cap_fails() {
    for (count, connections) in [
        (mds::MAX_RESOLVED_ADDRS + 1, 0),
        (mds::MAX_RESOLVED_ADDRS, 1),
    ] {
        let server = ok_server();
        let (policy, request) = named(&server);
        let answer = vec!["127.0.0.1"; count];
        let (lookup, _) = Scripted::new(&[&answer]);
        let fetcher = Fetcher::new(policy, &[]).unwrap().with_lookup(lookup);
        let response = fetcher.send(&request, soon());
        if connections == 0 {
            assert_eq!(
                failure(&response),
                Some(TransportFailure::Connect),
                "{count}"
            );
        } else {
            assert_eq!(http(&response), Some((200, OK)), "{count}");
        }
        assert_eq!(server.stop().connections, connections, "{count}");
    }
}

/// TP-95: a listener that never answers gives the timeout at the narrowed deadline, and
/// a deadline that passed sends nothing. Control: the same request with time left
/// connects.
#[test]
fn a_silent_server_times_out_at_the_narrowed_deadline() {
    let server = Server::start(Reply::Silent);
    let port = server.port();
    let policy = policy(&[&format!("http://127.0.0.1:{port}")]);
    let request = request(
        &entry(&format!("url: 'http://127.0.0.1:{port}/x'")),
        &policy,
    );
    let fetcher = Fetcher::new(policy, &[])
        .unwrap()
        .with_deadline(Duration::from_millis(300));
    let start = Instant::now();
    let response = fetcher.send(&request, soon());
    let took = start.elapsed();
    assert_eq!(failure(&response), Some(TransportFailure::Timeout));
    assert!(took >= Duration::from_millis(250), "{took:?}");
    assert!(took < Duration::from_secs(5), "{took:?}");
    let past = fetcher.send(&request, Instant::now());
    assert_eq!(failure(&past), Some(TransportFailure::Timeout));
    assert_eq!(server.stop().connections, 1);
}

/// TP-95: a listener that waits inside the narrowed deadline and then answers gives its
/// 200 and body. The wait is 100 ms of a 1 s deadline, so a loaded runner keeps a wide
/// margin. The silent listener above is the case past the deadline.
#[test]
fn a_late_answer_inside_the_narrowed_deadline_passes() {
    const WAIT: Duration = Duration::from_millis(100);
    let reply = Reply::bytes(answer("200 OK", "", OK));
    let server = Server::start_with(move |mut stream, stop| {
        let head = read_head(&mut stream).ok()?;
        std::thread::sleep(WAIT);
        reply_on(&mut stream, &reply, stop);
        Some(head)
    });
    let port = server.port();
    let policy = policy(&[&format!("http://127.0.0.1:{port}")]);
    let request = request(
        &entry(&format!("url: 'http://127.0.0.1:{port}/x'")),
        &policy,
    );
    let fetcher = Fetcher::new(policy, &[])
        .unwrap()
        .with_deadline(Duration::from_secs(1));
    let start = Instant::now();
    let response = fetcher.send(&request, soon());
    let took = start.elapsed();
    assert_eq!(http(&response), Some((200, OK)));
    assert!(took >= WAIT, "{took:?}");
    assert_eq!(server.stop().connections, 1);
}

/// TP-95: a body of exactly the cap passes and a body one byte over fails.
#[test]
fn the_body_cap_passes_at_the_cap_and_fails_one_byte_over() {
    for (size, passes) in [(16, true), (17, false)] {
        let body = vec![b'a'; size];
        let server = Server::start(Reply::bytes(answer("200 OK", "", &body)));
        let port = server.port();
        let policy = policy(&[&format!("http://127.0.0.1:{port}")]);
        let request = request(
            &entry(&format!("url: 'http://127.0.0.1:{port}/x'")),
            &policy,
        );
        let response = Fetcher::new(policy, &[])
            .unwrap()
            .with_body_cap(16)
            .send(&request, soon());
        if passes {
            assert_eq!(http(&response), Some((200, body.as_slice())));
        } else {
            assert_eq!(failure(&response), Some(TransportFailure::BodyTooLarge));
        }
        server.stop();
    }
}

/// The sender stops its body read one byte past the cap: a server that sends the cap
/// plus one byte of a longer body and then stalls gives the body failure at once, not
/// the timeout. Control: the same stall at the cap gives the timeout.
#[test]
fn the_body_read_stops_one_byte_past_the_cap() {
    let head = "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n";
    for (size, expected) in [
        (17, TransportFailure::BodyTooLarge),
        (16, TransportFailure::Timeout),
    ] {
        let mut bytes = head.as_bytes().to_vec();
        bytes.extend(vec![b'a'; size]);
        let server = Server::start(Reply::Stall(std::sync::Arc::new(bytes)));
        let port = server.port();
        let policy = policy(&[&format!("http://127.0.0.1:{port}")]);
        let request = request(
            &entry(&format!("url: 'http://127.0.0.1:{port}/x'")),
            &policy,
        );
        let response = Fetcher::new(policy, &[])
            .unwrap()
            .with_body_cap(16)
            .with_deadline(Duration::from_secs(2))
            .send(&request, soon());
        assert_eq!(failure(&response), Some(expected), "{size}");
        server.stop();
    }
}

/// TP-95: the core body cap binds by default, and a wider cap can not open it: a body
/// of exactly 10 MiB passes, and one byte more fails.
#[test]
fn the_core_body_cap_binds_and_can_not_widen() {
    let cap = usize::try_from(MAX_RESPONSE_BYTES).unwrap();
    for (size, passes) in [(cap, true), (cap + 1, false)] {
        let server = Server::start(Reply::bytes(answer("200 OK", "", &vec![b'a'; size])));
        let port = server.port();
        let policy = policy(&[&format!("http://127.0.0.1:{port}")]);
        let request = request(
            &entry(&format!("url: 'http://127.0.0.1:{port}/x'")),
            &policy,
        );
        let response = Fetcher::new(policy, &[])
            .unwrap()
            .with_body_cap(u64::MAX)
            .send(&request, soon());
        if passes {
            assert_eq!(http(&response).map(|(_, body)| body.len()), Some(size));
        } else {
            assert_eq!(failure(&response), Some(TransportFailure::BodyTooLarge));
        }
        server.stop();
    }
}

/// Response headers past the header cap fail the request. Control: short headers pass.
#[test]
fn response_headers_past_the_cap_fail() {
    let long = format!("X-Pad: {}\r\n", "a".repeat(mds::MAX_RESPONSE_HEADER_BYTES));
    for (headers, passes) in [(long.as_str(), false), ("X-Pad: a\r\n", true)] {
        let server = Server::start(Reply::bytes(answer("200 OK", headers, OK)));
        let port = server.port();
        let policy = policy(&[&format!("http://127.0.0.1:{port}")]);
        let request = request(
            &entry(&format!("url: 'http://127.0.0.1:{port}/x'")),
            &policy,
        );
        let response = Fetcher::new(policy, &[]).unwrap().send(&request, soon());
        if passes {
            assert_eq!(http(&response), Some((200, OK)));
        } else {
            assert_eq!(failure(&response), Some(TransportFailure::HeadersTooLarge));
        }
        server.stop();
    }
}

/// Each request sends the fixed `User-Agent`, `Accept` and `Accept-Encoding` and the
/// declared headers, and no proxy header.
#[test]
fn a_request_sends_the_fixed_and_the_declared_headers() {
    let server = ok_server();
    let port = server.port();
    let policy = policy(&[&format!("http://127.0.0.1:{port}")]);
    let fields = format!("url: 'http://127.0.0.1:{port}/x?q=1', headers: {{X-Trace: abc}}");
    let request = request(&entry(&fields), &policy);
    assert_eq!(
        http(&Fetcher::new(policy, &[]).unwrap().send(&request, soon())),
        Some((200, OK))
    );
    let head = server.stop().heads.remove(0).to_ascii_lowercase();
    assert!(head.starts_with("get /x?q=1 http/1.1\r\n"), "{head}");
    for line in [
        concat!("user-agent: mds-fetch/", env!("CARGO_PKG_VERSION")),
        "accept: application/json, application/yaml, text/plain",
        "accept-encoding: identity",
        "x-trace: abc",
    ] {
        assert!(head.contains(&format!("\r\n{line}\r\n")), "{line}: {head}");
    }
    assert!(!head.contains("proxy"), "{head}");
}

/// A HEAD request sends HEAD and gives an empty body.
#[test]
fn a_head_request_gives_an_empty_body() {
    let server = Server::start(Reply::bytes(
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\n".to_vec(),
    ));
    let port = server.port();
    let policy = policy(&[&format!("http://127.0.0.1:{port}")]);
    let fields = format!("url: 'http://127.0.0.1:{port}/x', method: HEAD, envelope: true");
    let request = request(&entry(&fields), &policy);
    let response = Fetcher::new(policy, &[]).unwrap().send(&request, soon());
    assert_eq!(http(&response), Some((200, &b""[..])));
    assert!(server.stop().heads[0].starts_with("HEAD /x HTTP/1.1\r\n"));
}

/// The response of the sender completes the step compile that asked for it.
#[test]
fn a_sent_response_completes_the_step_compile() {
    let server = ok_server();
    let port = server.port();
    let policy = policy(&[&format!("http://127.0.0.1:{port}")]);
    let main = entry(&format!("url: 'http://127.0.0.1:{port}/x'"));
    let ctx = common::context(&policy);
    let Step::Need(requests) = step(&main, &ctx, &FetchState::new()) else {
        panic!("expected requests");
    };
    let fetcher = Fetcher::new(policy, &[]).unwrap();
    let state = requests.iter().fold(FetchState::new(), |state, request| {
        state
            .with_response(request.id(), fetcher.send(request, soon()))
            .unwrap()
    });
    let Step::Done(result) = step(&main, &ctx, &state) else {
        panic!("expected a finished compile");
    };
    assert!(result.into_markdown().unwrap().ends_with("1\n"));
    assert_eq!(server.stop().connections, 1);
}

/// TP-110: a sender whose allow list is narrower than the policy of the step compile
/// refuses an origin that its own list does not hold, before the name lookup and the
/// connection. The response is the origin refusal, the listener and the lookup see
/// nothing, and the next step fails with `mds::network_denied` at the `allow-list` layer.
/// Each host form is checked: an IP address, and a name that needs a lookup. Control: a
/// sender with the policy of the step compile sends the same request once.
#[test]
fn a_narrower_sender_refuses_the_origin_before_any_lookup_or_connection() {
    for (host, control_lookups) in [("127.0.0.1", 0), ("api.test", 1)] {
        let allowed = ok_server();
        let refused = ok_server();
        let items = |server: &Server| {
            let port = server.port();
            [format!("http://{host}:{port}"), format!("127.0.0.1:{port}")]
        };
        let [allowed_origin, allowed_address] = items(&allowed);
        let [refused_origin, refused_address] = items(&refused);
        let step_policy = policy(&[
            &allowed_origin,
            &allowed_address,
            &refused_origin,
            &refused_address,
        ]);
        let sender_policy = policy(&[&allowed_origin, &allowed_address, &refused_address]);
        let main = entry(&format!("url: '{refused_origin}/x'"));
        let ctx = common::context(&step_policy);
        let Step::Need(requests) = step(&main, &ctx, &FetchState::new()) else {
            panic!("expected the request of the entry");
        };
        assert_eq!(requests.len(), 1, "{host}");

        let (lookup, calls) = Scripted::new(&[&["127.0.0.1"]]);
        let control = Fetcher::new(Arc::clone(&step_policy), &[])
            .unwrap()
            .with_lookup(lookup)
            .send(&requests[0], soon());
        assert_eq!(http(&control), Some((200, OK)), "control: {host}");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            control_lookups,
            "control: {host}"
        );

        let (lookup, calls) = Scripted::new(&[&["127.0.0.1"]]);
        let response = Fetcher::new(sender_policy, &[])
            .unwrap()
            .with_lookup(lookup)
            .send(&requests[0], soon());
        assert_eq!(
            failure(&response),
            Some(TransportFailure::OriginRefused),
            "{host}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0, "{host}: no lookup");
        assert_eq!(
            refused.stop().connections,
            1,
            "{host}: only the control connects"
        );
        assert_eq!(allowed.stop().connections, 0, "{host}");

        let state = FetchState::new()
            .with_response(requests[0].id(), response)
            .unwrap();
        let error = try_step(&main, &ctx, &state).unwrap_err();
        assert_eq!(error.serialize().code, "mds::network_denied", "{host}");
        assert!(
            error.to_string().ends_with(
                "allow-list: the sender refuses an origin that is not in its allow list"
            ),
            "{host}: {error}"
        );
    }
}

/// Each run key is new: the identity of a request with a secret header differs between
/// two keys. Control: the same key bytes give the same identity.
#[test]
fn each_run_key_is_new() {
    let origin = mds::AllowItem::parse("api.test").unwrap().origin();
    let value = mds::SecretValue::new("planted-value".into()).unwrap();
    let policy = mds::NetworkPolicy::new(vec![mds::AllowItem::parse("api.test").unwrap()])
        .unwrap()
        .with_secret(mds::Secret::new("token", value, origin).unwrap())
        .unwrap();
    let main = entry(
        "url: 'https://api.test/x', headers: {Authorization: {secret: token, prefix: 'Bearer '}}",
    );
    let id = |key: mds::RunKey| match step(
        &main,
        &mds::FetchContext::new(policy.clone(), key),
        &FetchState::new(),
    ) {
        Step::Need(requests) => requests[0].id(),
        other => panic!("expected requests, got {other:?}"),
    };
    let first = id(mds_fetch::run_key().unwrap());
    let second = id(mds_fetch::run_key().unwrap());
    assert_ne!(first, second);
    assert_eq!(
        id(mds::RunKey::from_bytes([3; 32])),
        id(mds::RunKey::from_bytes([3; 32]))
    );
}

/// TP-134: each effect method reaches the listener in one request, with its method, the
/// `content-type` that the core adds and the body bytes. The sender adds no
/// `content-type` of its own. Control: POST.
#[test]
fn each_effect_method_sends_its_method_and_its_body_once() {
    for method in EFFECTS {
        let name = method.as_str();
        let server = Server::start_with_bodies(Reply::bytes(answer("200 OK", "", OK)));
        let item = format!("http://127.0.0.1:{}", server.port());
        let policy = effect_policy(&[&item], &EFFECTS);
        let main = entry(&format!(
            "url: '{item}/x', method: {name}, body: {{v: abc}}"
        ));
        let request = request(&main, &policy);
        let response = Fetcher::new(policy, &[]).unwrap().send(&request, soon());
        assert_eq!(http(&response), Some((200, OK)), "{name}");
        let seen = server.stop();
        assert_eq!(seen.connections, 1, "{name}: one request");
        let head = seen.heads[0].to_ascii_lowercase();
        let start = format!("{} /x http/1.1\r\n", name.to_ascii_lowercase());
        assert!(head.starts_with(&start), "{name}: {head}");
        assert_eq!(
            head.matches("\r\ncontent-type: ").count(),
            1,
            "{name}: {head}"
        );
        for line in [
            "\r\ncontent-type: application/json\r\n",
            "\r\ncontent-length: 11\r\n",
        ] {
            assert!(head.contains(line), "{name}: {line}: {head}");
        }
        assert!(head.ends_with("\r\n\r\n{\"v\":\"abc\"}"), "{name}: {head}");
    }
}

/// An effect request with no body sends no `content-type`. POST, PUT and PATCH send an
/// empty body with a length of zero; DELETE and OPTIONS send no body and no length.
#[test]
fn an_effect_request_with_no_body_sends_no_content_type() {
    for (method, length) in [
        (Method::Post, true),
        (Method::Put, true),
        (Method::Patch, true),
        (Method::Delete, false),
        (Method::Options, false),
    ] {
        let name = method.as_str();
        let server = Server::start_with_bodies(Reply::bytes(answer("200 OK", "", OK)));
        let item = format!("http://127.0.0.1:{}", server.port());
        let policy = effect_policy(&[&item], &EFFECTS);
        let request = request(&entry(&format!("url: '{item}/x', method: {name}")), &policy);
        let response = Fetcher::new(policy, &[]).unwrap().send(&request, soon());
        assert_eq!(http(&response), Some((200, OK)), "{name}");
        let seen = server.stop();
        assert_eq!(seen.connections, 1, "{name}: one request");
        let head = seen.heads[0].to_ascii_lowercase();
        assert!(
            head.starts_with(&name.to_ascii_lowercase()),
            "{name}: {head}"
        );
        assert!(!head.contains("content-type"), "{name}: {head}");
        assert_eq!(
            head.contains("\r\ncontent-length: 0\r\n"),
            length,
            "{name}: {head}"
        );
        assert!(head.ends_with("\r\n\r\n"), "{name}: {head}");
    }
}

/// TP-133: a sender whose method grant does not allow a method refuses it before the
/// name lookup and the connection: a sender with no POST in its grant, and a sender of a
/// repeated build without the separate grant. The response is the method refusal, and
/// the next step fails with `mds::network_denied` at the `method` check. Control: a
/// sender with the policy of the step compile sends the same request once.
#[test]
fn a_sender_without_the_method_grant_refuses_before_any_lookup_or_connection() {
    let server = Server::start_with_bodies(Reply::bytes(answer("200 OK", "", OK)));
    let port = server.port();
    let origin = format!("http://api.test:{port}");
    let address = format!("127.0.0.1:{port}");
    let step_policy = effect_policy(&[&origin, &address], &[Method::Post]);
    let main = entry(&format!(
        "url: '{origin}/x', method: POST, body: {{v: abc}}"
    ));
    let ctx = common::context(&step_policy);
    let post = request(&main, &step_policy);

    let (lookup, calls) = Scripted::new(&[&["127.0.0.1"]]);
    let control = Fetcher::new(Arc::clone(&step_policy), &[])
        .unwrap()
        .with_lookup(lookup)
        .send(&post, soon());
    assert_eq!(http(&control), Some((200, OK)), "control: the sender sends");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "control: one lookup");

    let no_grant = policy(&[&origin, &address]);
    let repeated =
        Arc::new(Arc::unwrap_or_clone(Arc::clone(&step_policy)).for_repeated_build(false));
    for (case, sender_policy) in [("no grant", no_grant), ("repeated build", repeated)] {
        let (lookup, calls) = Scripted::new(&[&["127.0.0.1"]]);
        let response = Fetcher::new(sender_policy, &[])
            .unwrap()
            .with_lookup(lookup)
            .send(&post, soon());
        assert_eq!(
            failure(&response),
            Some(TransportFailure::MethodRefused),
            "{case}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0, "{case}: no lookup");
        let state = FetchState::new()
            .with_response(post.id(), response)
            .unwrap();
        let error = try_step(&main, &ctx, &state).unwrap_err();
        assert_eq!(error.serialize().code, "mds::network_denied", "{case}");
        assert!(
            error
                .to_string()
                .ends_with("method: the sender refuses a method that its own grant does not allow"),
            "{case}: {error}"
        );
    }
    assert_eq!(server.stop().connections, 1, "only the control connects");
}

/// TP-132: an effect request follows no redirect. A POST answered with a 302 gets one
/// request, nothing goes to the location, and the compile fails with the status.
/// Control: a GET answered with the same 302 follows it once.
#[test]
fn an_effect_request_follows_no_redirect() {
    for (fields, connections) in [("", 2), (", method: POST, body: {v: abc}", 1)] {
        let server = Server::start_with(|mut stream, stop| {
            let (head, _) = read_request(&mut stream).ok()?;
            let port = stream.local_addr().ok()?.port();
            let reply = if head.contains(" /x ") {
                let location = format!("Location: http://127.0.0.1:{port}/next\r\n");
                answer("302 Found", &location, b"")
            } else {
                answer("200 OK", "", OK)
            };
            reply_on(&mut stream, &Reply::bytes(reply), stop);
            Some(head)
        });
        let item = format!("http://127.0.0.1:{}", server.port());
        let policy = effect_policy(&[&item], &[Method::Post]);
        let main = entry(&format!("url: '{item}/x'{fields}"));
        let run = Driver::new(common::context(&policy), Fetcher::new(policy, &[]).unwrap());
        let result = run.drive(|ctx, state| try_step(&main, ctx, state));
        let seen = server.stop();
        assert_eq!(seen.connections, connections, "{fields}: {:?}", seen.heads);
        if connections == 2 {
            assert!(
                result.unwrap().into_markdown().unwrap().ends_with("1\n"),
                "control: the GET follows the redirect"
            );
            assert!(seen.heads[1].starts_with("GET /next "), "{:?}", seen.heads);
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.serialize().code, "mds::network");
            assert!(
                error
                    .to_string()
                    .ends_with("the server answered with HTTP status 302"),
                "{error}"
            );
            assert!(seen.heads[0].starts_with("POST /x "), "{:?}", seen.heads);
        }
    }
}
