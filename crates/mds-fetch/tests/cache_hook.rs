//! The driver cache hook with a memory store and a loopback listener.

mod common;

use std::sync::{Arc, Mutex};

use common::{
    answer, context, effect_policy, entry, header, policy, read_head, reply_on, try_step,
};
use common::{Reply, Server};
use mds::{
    AllowItem, CompileResult, CompiledOutput, FetchState, MdsError, Method, NetworkPolicy, Request,
    RequestId, Response, Secret, SecretValue, Step, MAX_REQUESTS_PER_RUN, MAX_RESPONSE_BYTES,
};
use mds_fetch::{CertificateDer, Driver, Fetcher, ResponseStore};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::{ServerConfig, ServerConnection, StreamOwned};

const OK: &[u8] = b"{\"n\": 1}";
const NO_SEND: &str = "offline fixture refusal";
const READ_ERROR: &str = "cache read fixture refusal";

#[derive(Debug, Default)]
struct Seen {
    lookups: Vec<RequestId>,
    writes: Vec<(RequestId, Response)>,
}

#[derive(Debug)]
struct Memory {
    initial: Result<Option<Response>, MdsError>,
    seen: Mutex<Seen>,
}

impl Memory {
    fn new(initial: Result<Option<Response>, MdsError>) -> Arc<Self> {
        Arc::new(Self {
            initial,
            seen: Mutex::default(),
        })
    }

    fn counts(&self) -> (usize, usize) {
        let seen = self.seen.lock().unwrap();
        (seen.lookups.len(), seen.writes.len())
    }
}

impl ResponseStore for Memory {
    fn lookup(&self, request: &Request) -> Result<Option<Response>, MdsError> {
        let mut seen = self.seen.lock().unwrap();
        seen.lookups.push(request.id());
        match seen.writes.iter().rev().find(|(id, _)| *id == request.id()) {
            Some((_, response)) => Ok(Some(response.clone())),
            None => self.initial.clone(),
        }
    }

    fn store(&self, request: &Request, response: &Response) {
        self.seen
            .lock()
            .unwrap()
            .writes
            .push((request.id(), response.clone()));
    }
}

fn io(message: &str) -> MdsError {
    MdsError::Io {
        message: message.into(),
    }
}

fn assert_io(result: Result<CompileResult, MdsError>, expected: &str) {
    assert!(
        matches!(result, Err(MdsError::Io { message }) if message == expected),
        "the driver must return the exact host error"
    );
}

fn renders(result: Result<CompileResult, MdsError>, value: &str) -> bool {
    result.is_ok_and(|result| result.output == CompiledOutput::Markdown(format!("{value}\n")))
}

fn server(status: &str, headers: &str) -> Server {
    Server::start_with_bodies(Reply::bytes(answer(status, headers, OK)))
}

fn origin(server: &Server) -> String {
    format!("http://127.0.0.1:{}", server.port())
}

fn source(origin: &str, extra: &str) -> String {
    entry(&format!("url: '{origin}/x'{extra}"))
}

fn driver(ctx: &NetworkPolicy, sender: Arc<NetworkPolicy>, store: &Arc<Memory>) -> Driver {
    Driver::new(context(ctx), Fetcher::new(sender, &[]).unwrap()).with_store(store.clone())
}

fn same_policy(policy: &Arc<NetworkPolicy>, store: &Arc<Memory>) -> Driver {
    driver(policy, policy.clone(), store)
}

fn compile(driver: &Driver, source: &str) -> Result<CompileResult, MdsError> {
    driver.drive(|ctx, state| try_step(source, ctx, state))
}

fn hit() -> Arc<Memory> {
    Memory::new(Ok(Some(Response::http(200, vec![], b"{\"n\":2}".to_vec()))))
}

#[test]
fn a_hit_needs_no_send_slot_and_is_not_stored_again() {
    let server = server("200 OK", "");
    let origin = origin(&server);
    let policy = policy(&[&origin]);
    let source = source(&origin, ", cache: 1h");
    let cache = hit();
    let cached = same_policy(&policy, &cache);
    let online = Driver::new(context(&policy), Fetcher::new(policy.clone(), &[]).unwrap());
    cached.reserve(MAX_REQUESTS_PER_RUN).unwrap();
    online.reserve(MAX_REQUESTS_PER_RUN - 1).unwrap();

    let result = compile(&cached, &source);
    let control = compile(&online, &source);

    assert!(
        renders(result, "2"),
        "a hit uses the cached answer at the run cap"
    );
    assert_eq!(cache.counts(), (1, 0));
    assert!(
        renders(control, "1"),
        "without the store, the server answers"
    );
    assert!(
        online.reserve(1).is_err(),
        "the control send uses the last slot"
    );
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn the_sender_refuses_a_cached_origin_before_lookup() {
    let server = server("200 OK", "");
    let origin = origin(&server);
    let full = policy(&[&origin]);
    let cache = hit();
    let source = source(&origin, ", cache: forever");
    let narrow = driver(&full, policy(&["api.test"]), &cache).with_offline(io(NO_SEND));

    let error = compile(&narrow, &source).unwrap_err();
    assert_eq!(error.serialize().code, "mds::network_denied");
    assert_eq!(cache.counts(), (0, 0));

    let allowed = same_policy(&full, &cache).with_offline(io(NO_SEND));
    assert!(renders(compile(&allowed, &source), "2"));
    assert_eq!(cache.counts(), (1, 0));
    assert_eq!(server.stop().connections, 0);
}

#[test]
fn a_lookup_error_stops_the_round_before_any_send() {
    let server = server("200 OK", "");
    let origin = origin(&server);
    let policy = policy(&[&origin]);
    let source = source(&origin, ", cache: 1h");
    let failed = Memory::new(Err(io(READ_ERROR)));
    let empty = Memory::new(Ok(None));

    assert_io(compile(&same_policy(&policy, &failed), &source), READ_ERROR);
    assert_eq!(failed.counts(), (1, 0));
    assert!(renders(
        compile(&same_policy(&policy, &empty), &source),
        "1"
    ));
    assert_eq!(empty.counts(), (1, 1));
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn offline_misses_bind_before_both_send_paths_and_the_run_cap() {
    for (extra, repeated, lookups) in [
        (", cache: 1h", false, 1),
        ("", false, 0),
        (", method: POST", false, 0),
        (", method: POST", true, 0),
    ] {
        let server = server("200 OK", "");
        let origin = origin(&server);
        let policy = effect_policy(&[&origin], &[Method::Post]);
        let policy = if repeated {
            Arc::new(Arc::unwrap_or_clone(policy).for_repeated_build(true))
        } else {
            policy
        };
        let source = source(&origin, extra);
        let cache = Memory::new(Ok(None));
        let offline = same_policy(&policy, &cache).with_offline(io(NO_SEND));
        if lookups > 0 {
            offline.reserve(MAX_REQUESTS_PER_RUN).unwrap();
        }

        assert_io(compile(&offline, &source), NO_SEND);
        assert_eq!(cache.counts(), (lookups, 0));
        assert!(renders(
            compile(&same_policy(&policy, &cache), &source),
            "1"
        ));
        assert_eq!(cache.counts(), (2 * lookups, lookups));
        assert_eq!(server.stop().connections, 1);
    }
}

#[test]
fn offline_keeps_the_sender_method_refusal() {
    let server = server("200 OK", "");
    let origin = origin(&server);
    let full = effect_policy(&[&origin], &[Method::Post]);
    let cache = hit();
    let source = source(&origin, ", method: POST");
    let narrow = driver(&full, policy(&[&origin]), &cache).with_offline(io(NO_SEND));

    assert_eq!(
        compile(&narrow, &source).unwrap_err().serialize().code,
        "mds::network_denied"
    );
    assert_eq!(cache.counts(), (0, 0));
    assert_io(
        compile(
            &same_policy(&full, &cache).with_offline(io(NO_SEND)),
            &source,
        ),
        NO_SEND,
    );
    assert_eq!(server.stop().connections, 0);
}

#[test]
fn an_offline_miss_stops_a_round_that_also_has_a_hit() {
    let server = server("200 OK", "");
    let origin = origin(&server);
    let policy = policy(&[&origin]);
    let source = format!(
        "---\ndata:\n  a: {{url: '{origin}/a', cache: 1h}}\n  b: {{url: '{origin}/b'}}\n---\n{{{{a.n}}}} {{{{b.n}}}}\n"
    );
    let cache = hit();
    let offline = same_policy(&policy, &cache).with_offline(io(NO_SEND));

    assert_io(compile(&offline, &source), NO_SEND);
    assert_eq!(cache.counts(), (1, 0));
    let online = same_policy(&policy, &cache);
    assert!(renders(compile(&online, &source), "2 1"));
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn a_hit_does_not_make_a_mixed_repeated_round_valid() {
    let server = server("200 OK", "");
    let origin = origin(&server);
    let grant = effect_policy(&[&origin], &[Method::Post]);
    let repeated = Arc::new(Arc::unwrap_or_clone(grant.clone()).for_repeated_build(true));
    let read = common::request(&source(&origin, ", cache: 1h"), &grant);
    let effect = common::request(&source(&origin, ", method: POST"), &grant);
    let cache = hit();
    let mixed = |driver: &Driver| {
        driver.drive(|_, state| {
            if state.is_empty() {
                Ok(Step::Need(vec![read.clone(), effect.clone()]))
            } else {
                Err(io("round finished"))
            }
        })
    };

    assert!(matches!(
        mixed(&same_policy(&repeated, &cache)),
        Err(MdsError::Internal)
    ));
    assert_eq!(cache.counts(), (0, 0));
    assert_io(mixed(&same_policy(&grant, &cache)), "round finished");
    assert_eq!(cache.counts(), (1, 0));
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn a_redirect_hop_neither_looks_up_nor_stores() {
    let redirect = Reply::bytes(answer("302 Found", "Location: /next\r\n", b""));
    let ok = Reply::bytes(answer("200 OK", "", OK));
    let server = Server::start_with(move |mut stream, stop| {
        let head = read_head(&mut stream).ok()?;
        let reply = if head.starts_with("GET /next ") {
            &ok
        } else {
            &redirect
        };
        reply_on(&mut stream, reply, stop);
        Some(head)
    });
    let origin = origin(&server);
    let policy = policy(&[&origin]);
    let cache = Memory::new(Ok(None));
    let source = source(&origin, ", cache: 1h");

    assert!(renders(
        compile(&same_policy(&policy, &cache), &source),
        "1"
    ));
    assert_eq!(cache.counts(), (1, 0));
    let cached_redirect = Memory::new(Ok(Some(Response::http(
        302,
        vec![("location".into(), b"/next".to_vec())],
        vec![],
    ))));
    let offline = same_policy(&policy, &cached_redirect).with_offline(io(NO_SEND));
    assert_io(compile(&offline, &source), NO_SEND);
    assert_eq!(cached_redirect.counts(), (1, 0));
    assert_eq!(server.stop().connections, 2);
}

fn with_token(allowed: &[&str], bound: &str, value: &str) -> Arc<NetworkPolicy> {
    let origin = AllowItem::parse(bound).unwrap().origin();
    let value = SecretValue::new(value.into()).unwrap();
    let token = Secret::new("token", value, origin).unwrap();
    Arc::new(
        Arc::unwrap_or_clone(policy(allowed))
            .with_secret(token)
            .unwrap(),
    )
}

fn tls_server() -> (Server, CertificateDer<'static>) {
    let mut params = CertificateParams::new(vec![]).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap();
    let key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec!["127.0.0.1".into()])
        .unwrap()
        .signed_by(&key, &ca)
        .unwrap();
    let config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf.der().clone()],
                PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )
            .unwrap();
    let config = Arc::new(config);
    let reply = Reply::bytes(answer("200 OK", "", OK));
    let server = Server::start_with(move |stream, stop| {
        let mut tls = StreamOwned::new(ServerConnection::new(config.clone()).ok()?, stream);
        read_head(&mut tls)
            .ok()
            .filter(|head| head.starts_with("GET /x "))?;
        reply_on(&mut tls, &reply, stop);
        // The test needs a request count, not the request head.
        Some(String::new())
    });
    (server, ca.der().clone())
}

#[test]
fn a_request_with_a_secret_header_neither_looks_up_nor_stores() {
    let (server, ca) = tls_server();
    let origin = format!("https://127.0.0.1:{}", server.port());
    let policy = with_token(&[&origin], &origin, "fixture-token-value");
    let cache = hit();
    let offline = same_policy(&policy, &cache).with_offline(io(NO_SEND));
    let secret = source(
        &origin,
        ", cache: 1h, headers: {Authorization: {secret: token, prefix: ''}}",
    );

    assert_io(compile(&offline, &secret), NO_SEND);
    assert_eq!(cache.counts(), (0, 0));
    assert!(renders(
        compile(&offline, &source(&origin, ", cache: 1h")),
        "2"
    ));
    assert_eq!(cache.counts(), (1, 0));

    let cache = Memory::new(Ok(None));
    let fetcher = Fetcher::new(policy.clone(), &[ca]).unwrap();
    let online = Driver::new(context(&policy), fetcher).with_store(cache.clone());
    assert!(renders(compile(&online, &secret), "1"));
    assert_eq!(cache.counts(), (0, 0));
    assert!(renders(
        compile(&online, &source(&origin, ", cache: 1h")),
        "1"
    ));
    assert_eq!(cache.counts(), (1, 1));
    let seen = server.stop();
    assert_eq!((seen.connections, seen.heads.len()), (2, 2));
}

#[test]
fn a_successful_compile_stores_only_kept_headers() {
    let server = server(
        "200 OK",
        "Set-Cookie: crumb=x\r\nSet-Cookie2: crumb=y\r\nX-Note: yes\r\n",
    );
    let origin = origin(&server);
    let cache = Memory::new(Ok(None));
    let driver = same_policy(&policy(&[&origin]), &cache);
    let source = source(&origin, ", cache: 1h");

    assert!(renders(compile(&driver, &source), "1"));
    assert_eq!(cache.counts(), (1, 1));
    {
        let seen = cache.seen.lock().unwrap();
        let (_, response) = seen.writes.first().unwrap();
        assert!(header(response, "set-cookie").is_none());
        assert!(header(response, "set-cookie2").is_none());
        assert_eq!(header(response, "x-note"), Some(b"yes".as_slice()));
    }
    assert!(renders(compile(&driver, &source), "1"));
    assert_eq!(cache.counts(), (2, 1));
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn no_store_as_one_directive_in_any_case_prevents_a_store() {
    for (directive, writes) in [("max-age=60,  No-StOrE ,private", 0), ("max-age=60", 1)] {
        let server = server(
            "200 OK",
            &format!("Cache-Control: public\r\nCache-Control: {directive}\r\n"),
        );
        let origin = origin(&server);
        let cache = Memory::new(Ok(None));
        let driver = same_policy(&policy(&[&origin]), &cache);

        for _ in 0..2 {
            assert!(renders(
                compile(&driver, &source(&origin, ", cache: 1h")),
                "1"
            ));
        }
        assert_eq!(cache.counts(), (2, writes));
        assert_eq!(server.stop().connections, 2 - writes);
    }
}

#[test]
fn an_enveloped_non_2xx_response_renders_but_does_not_store() {
    for (status, code, writes) in [("404 Not Found", "404", 0), ("200 OK", "200", 1)] {
        let server = server(status, "");
        let origin = origin(&server);
        let cache = Memory::new(Ok(None));
        let driver = same_policy(&policy(&[&origin]), &cache);
        let source =
            source(&origin, ", cache: 1h, envelope: true").replace("item.n", "item.status");

        assert!(renders(compile(&driver, &source), code));
        assert_eq!(cache.counts(), (1, writes));
        assert_eq!(server.stop().connections, 1);
    }
}

#[test]
fn raw_secret_bytes_in_a_kept_header_or_body_prevent_a_store() {
    for (value, writes) in [
        ("fixture-body-token", 0),
        ("x-note", 0),
        ("\"n\":", 0),
        ("absent-token", 1),
    ] {
        let server = server("200 OK", "X-Note: fixture-body-token\r\n");
        let origin = origin(&server);
        let cache = Memory::new(Ok(None));
        let driver = same_policy(
            &with_token(&[&origin, "api.test"], "api.test", value),
            &cache,
        );

        let result = compile(&driver, &source(&origin, ", cache: 1h"));
        assert!(renders(result, "1"), "the plain compile must render");
        assert_eq!(cache.counts(), (1, writes));
        assert_eq!(server.stop().connections, 1);
    }
}

#[test]
fn a_failed_compile_cannot_store_its_answers_at_a_later_done() {
    let server = server("200 OK", "");
    let origin = origin(&server);
    let cache = Memory::new(Ok(None));
    let driver = same_policy(&policy(&[&origin]), &cache);
    let source = source(&origin, ", cache: 1h");
    let id = common::request(&source, &policy(&[&origin])).id();

    let failed = driver.drive(|ctx, state| {
        if state.response(id).is_some() {
            assert_eq!(cache.counts(), (1, 0), "no store before Done");
            return Err(io("compile fixture refusal"));
        }
        try_step(&source, ctx, state)
    });
    assert_io(failed, "compile fixture refusal");
    assert!(renders(compile(&driver, "1\n"), "1"));
    assert_eq!(cache.counts(), (1, 0));
    assert!(renders(compile(&driver, &source), "1"));
    assert_eq!(cache.counts(), (2, 1));
    assert_eq!(server.stop().connections, 2);
}

#[test]
fn hits_consume_the_compile_body_total() {
    let policy = policy(&["api.test"]);
    let cap = MAX_RESPONSE_BYTES as usize;
    let full = FetchState::new().body_bytes_left() / cap;
    let cache = Memory::new(Ok(Some(Response::http(200, vec![], vec![b'x'; cap]))));
    let driver = same_policy(&policy, &cache).with_offline(io(NO_SEND));
    driver.reserve(MAX_REQUESTS_PER_RUN).unwrap();
    let mut round = 0;

    let result = driver.drive(|ctx, state| {
        assert_eq!(state.body_bytes_left(), (full - round) * cap);
        let main = source(&format!("https://api.test/{round}"), ", cache: 1h");
        round += 1;
        // Each source is independent. Use only its derived request in the driver round.
        match try_step(&main, ctx, &FetchState::new())? {
            need @ Step::Need(_) => Ok(need),
            _ => panic!("each round needs one new request"),
        }
    });
    assert_eq!(cache.counts(), (full + 1, 0));
    assert_eq!(
        result.unwrap_err().to_string(),
        MdsError::response_bodies_exceeded().to_string()
    );
}

#[test]
fn driver_debug_hides_host_refusal_and_store_debug() {
    let cache = Memory::new(Err(io(READ_ERROR)));
    let policy = policy(&["api.test"]);
    let driver = same_policy(&policy, &cache).with_offline(io(NO_SEND));
    let debug = format!("{driver:?}");

    assert!(!debug.contains(NO_SEND));
    assert!(!debug.contains(READ_ERROR));
    assert!(format!("{cache:?}").contains(READ_ERROR));
    assert!(debug.contains("Driver"));
    assert!(!debug.contains("Memory"));
}
