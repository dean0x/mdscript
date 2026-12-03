//! The round driver of step compiles: the run cap, the body share of each send, the body
//! total of a group and the one compile deadline across rounds. Every listener is a
//! thread on `127.0.0.1:0` in this process.

mod common;

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use common::{
    answer, context, effect_policy, entry, header, http, policy, read_head, read_request, reply_on,
    request, try_step, Reply, Scripted, Server,
};
use mds::{
    AllowItem, CompileOptions, CompileResult, CompiledOutput, FetchState, HeaderValue, MdsError,
    Method, NetworkPolicy, Request, Response, Secret, SecretValue, Step, TransportFailure,
    MAX_EFFECT_RECORD_BYTES, MAX_EFFECT_SENDS_PER_SESSION, MAX_PARALLEL_SENDS,
    MAX_REQUESTS_PER_RUN, MAX_RESPONSE_BYTES,
};
use mds_fetch::{add_group, body_share, Driver, Fetcher, ResponseStore};

fn code(error: &MdsError) -> String {
    error.serialize().code
}

/// The driver of the step compiles of one run under a policy that allows `items`, with
/// the same policy for the sender.
fn driver(items: &[&str]) -> Driver {
    let policy = policy(items);
    Driver::new(context(&policy), Fetcher::new(policy, &[]).unwrap())
}

/// A run sends at most 512 requests: request 513 fails with `mds::resource_limit`
/// before it is sent. Control: 512 pass.
#[test]
fn the_run_cap_refuses_request_513() {
    let run = driver(&["api.example"]);
    assert!(
        run.reserve(MAX_REQUESTS_PER_RUN).is_ok(),
        "control: 512 pass"
    );
    let error = run.reserve(1).unwrap_err();
    assert_eq!(code(&error), "mds::resource_limit");
    assert!(
        error.to_string().contains("at most 512 requests"),
        "{error}"
    );
}

#[test]
fn a_refused_reservation_leaves_capacity_for_a_smaller_round() {
    let run = driver(&["api.example"]);
    assert!(run.reserve(MAX_REQUESTS_PER_RUN - 1).is_ok());
    assert!(run.reserve(2).is_err());
    assert!(run.reserve(1).is_ok(), "the last slot must remain free");
    assert!(run.reserve(1).is_err());
}

#[test]
fn an_overflowing_reservation_does_not_wrap_the_count() {
    let run = driver(&["api.example"]);
    assert!(run.reserve(1).is_ok());
    assert!(run.reserve(usize::MAX).is_err());
    assert!(
        run.reserve(MAX_REQUESTS_PER_RUN).is_err(),
        "the first slot must stay in use"
    );
    assert!(run.reserve(MAX_REQUESTS_PER_RUN - 1).is_ok());
    assert!(run.reserve(1).is_err());
}

#[test]
fn only_one_thread_can_reserve_the_last_slot() {
    let run = driver(&["api.example"]);
    assert!(run.reserve(MAX_REQUESTS_PER_RUN - 1).is_ok());
    let start = Barrier::new(2);
    let reserve = || {
        start.wait();
        run.reserve(1).is_ok()
    };
    let (first, second) = thread::scope(|scope| {
        let first = scope.spawn(reserve);
        let second = reserve();
        (first.join().unwrap(), second)
    });
    assert!(first ^ second, "exactly one reservation must pass");
}

#[test]
fn fresh_runs_change_only_the_secret_request_id() {
    let item = AllowItem::parse("api.test").unwrap();
    let value = SecretValue::new("fixture-value".into()).unwrap();
    let secret = Secret::new("token", value, item.origin()).unwrap();
    let policy = NetworkPolicy::new(vec![item])
        .unwrap()
        .with_secret(secret)
        .unwrap();
    let source = "---\ndata:\n  plain: https://api.test/plain\n  secret:\n    url: https://api.test/secret\n    headers: {Authorization: {secret: token, prefix: 'Bearer '}}\n---\n{{plain}} {{secret}}\n";
    let new_run = || {
        // The first round gets no address and opens no connection.
        let (lookup, _) = Scripted::new(&[&[]]);
        let fetcher = Fetcher::new(policy.clone().into(), &[])
            .unwrap()
            .with_lookup(lookup);
        Driver::for_new_run(policy.clone(), fetcher).expect("the driver must start")
    };
    let observe = |run: Driver| {
        let mut ids = Vec::with_capacity(2);
        let result = run.drive(|ctx, state| {
            // Use the start state again so both IDs are visible on the second step.
            let Ok(Step::Need(requests)) = try_step(source, ctx, &FetchState::new()) else {
                panic!("the fixture must need both requests");
            };
            let [plain, secret] = requests.as_slice() else {
                panic!("the fixture must need exactly two requests");
            };
            assert!(
                plain.headers().is_empty(),
                "the first request must be plain"
            );
            assert!(
                secret
                    .headers()
                    .iter()
                    .any(|header| matches!(header.value(), HeaderValue::Secret { .. })),
                "the second request must have a secret header"
            );
            ids.push((plain.id(), secret.id()));
            if state.is_empty() {
                Ok(Step::Need(requests))
            } else {
                Err(MdsError::Internal)
            }
        });
        let [first, second] = ids.as_slice() else {
            panic!("the driver must call two steps");
        };
        assert!(
            matches!(result, Err(MdsError::Internal)),
            "the probe must stop the second step"
        );
        assert!(first == second, "both IDs must stay the same in one run");
        *first
    };
    let (plain_a, secret_a) = observe(new_run());
    let (plain_b, secret_b) = observe(new_run());
    assert!(
        plain_a == plain_b,
        "the plain request ID must stay the same across runs"
    );
    assert!(
        secret_a != secret_b,
        "a fresh run must change the secret request ID"
    );
}

/// Each send of a group reads at most its share of the body bytes that the compile
/// can still take, so the shares of a group add up to at most the bytes left.
/// Control: with room, each send keeps the cap of one response.
#[test]
fn each_send_reads_at_most_its_share_of_the_bytes_left() {
    let total = FetchState::new().body_bytes_left();
    assert_eq!(
        body_share(total, MAX_PARALLEL_SENDS),
        MAX_RESPONSE_BYTES,
        "control: with room, a send keeps the cap of one response"
    );
    assert_eq!(
        body_share(40 * 1024 * 1024, MAX_PARALLEL_SENDS),
        5 * 1024 * 1024
    );
    for left in [0, 7, 8 * 1024, 79 * 1024 * 1024, total] {
        for sends in 1..=MAX_PARALLEL_SENDS {
            let share = body_share(left, sends);
            assert!(share <= MAX_RESPONSE_BYTES, "{left} bytes, {sends} sends");
            let shares = share * u64::try_from(sends).unwrap();
            assert!(
                shares <= u64::try_from(left).unwrap(),
                "{left} bytes, {sends} sends"
            );
        }
    }
}

/// A body past a share below the cap of one response fails with the body total error
/// of the core, not the 10 MiB network text. Control: at the full cap the failure
/// enters the state, and the core reports it for its entry.
#[test]
fn a_body_past_its_share_fails_with_the_body_total_error() {
    let ctx = context(&policy(&["api.example"]));
    let source = "---\ndata:\n  a: https://api.example/x\n---\n{{a}}\n";
    let step = mds::compile_step_str(
        source,
        None,
        None,
        CompileOptions::default(),
        &ctx,
        &FetchState::new(),
    )
    .unwrap();
    let Step::Need(requests) = step else {
        panic!("expected the request of the entry");
    };
    assert_eq!(requests.len(), 1);
    let too_large = || vec![Ok(mds::Response::failed(TransportFailure::BodyTooLarge))];
    let error = add_group(
        FetchState::new(),
        &requests,
        too_large(),
        MAX_RESPONSE_BYTES - 1,
    )
    .unwrap_err();
    assert_eq!(code(&error), "mds::resource_limit");
    assert_eq!(
        error.to_string(),
        "resource limit exceeded: response bodies exceed 209715200 bytes per compile"
    );
    let state = add_group(
        FetchState::new(),
        &requests,
        too_large(),
        MAX_RESPONSE_BYTES,
    );
    assert_eq!(
        state.unwrap().len(),
        1,
        "control: at the full cap the failure enters the state"
    );
}

/// The wait of the slow listener before each answer.
const ANSWER_WAIT: Duration = Duration::from_millis(600);

/// A listener that answers each request [`ANSWER_WAIT`] after its head: `{"x": "next"}`
/// for `/a` and `{"n": 1}` for another path.
fn slow_server() -> Server {
    Server::start_with(|mut stream, stop| {
        let head = read_head(&mut stream).ok()?;
        let body = if head.starts_with("GET /a ") {
            r#"{"x": "next"}"#
        } else {
            r#"{"n": 1}"#
        };
        thread::sleep(ANSWER_WAIT);
        // The client can have stopped its wait, and then the answer is lost.
        reply_on(
            &mut stream,
            &Reply::bytes(answer("200 OK", "", body.as_bytes())),
            stop,
        );
        Some(head)
    })
}

/// One deadline binds the network work of a compile from its first send, so round 2
/// gets only the time that is left. `b` reads `a`, so it is sent in round 2, and the
/// listener answers each request 600 ms after it. With a 900 ms deadline, `a` passes
/// (300 ms of slack for a slow runner) and `b` fails with the timeout, because at most
/// 300 ms are left for it. Control: with a 5 s deadline the chain renders.
#[test]
fn round_two_gets_only_the_time_left_of_the_compile_deadline() {
    let chain = |deadline: Duration| {
        let server = slow_server();
        let item = format!("http://127.0.0.1:{}", server.port());
        let run = driver(&[&item]).with_deadline(deadline);
        let source = format!(
            "---\ndata:\n  a:\n    url: \"{item}/a\"\n  b:\n    url: \"{item}/{{{{a.x}}}}\"\n---\n{{{{b.n}}}}\n"
        );
        let result = run.drive(|ctx, state| {
            mds::compile_step_str(&source, None, None, CompileOptions::default(), ctx, state)
        });
        (item, result, server.stop().heads)
    };

    let (_, result, lines) = chain(Duration::from_secs(5));
    assert_eq!(
        result.unwrap().output,
        mds::CompiledOutput::Markdown("1\n".into()),
        "control: with time left the chain renders"
    );
    assert_eq!(lines.len(), 2, "control: the listener gets a and b");

    let (item, result, lines) = chain(Duration::from_millis(900));
    let error = result.unwrap_err();
    assert_eq!(code(&error), "mds::network");
    let text = error.to_string();
    assert!(
        text.contains(&format!("URL \"{item}/{{{{a.x}}}}\"")),
        "round 2, the entry b, must fail: {text}"
    );
    assert!(text.ends_with("the request timed out"), "{text}");
    assert!(
        lines.len() == 2 && lines[1].starts_with("GET /next "),
        "round 2 must be sent with the time that is left: {lines:?}"
    );
}

/// The answer body of [`ok_server`]: 8 bytes.
const OK: &[u8] = b"{\"n\": 1}";

/// A listener that reads each request body and answers 200 with [`OK`].
fn ok_server() -> Server {
    Server::start_with_bodies(Reply::bytes(answer("200 OK", "", OK)))
}

/// A listener that reads the head of each request and then closes the connection with
/// the body unread, so the client gets a reset and no answer.
fn reset_server() -> Server {
    Server::start_with(|mut stream, _| {
        let head = read_head(&mut stream).ok()?;
        drop(stream);
        Some(head)
    })
}

/// A policy that allows `items` and POST. When `repeated`, it is the policy of a
/// repeated build with the separate grant.
fn post_policy(items: &[&str], repeated: bool) -> NetworkPolicy {
    let policy = Arc::unwrap_or_clone(effect_policy(items, &[Method::Post]));
    if repeated {
        policy.for_repeated_build(true)
    } else {
        policy
    }
}

/// The driver of a run under [`post_policy`] for `item`, with the same policy for the
/// sender.
fn post_driver(item: &str, repeated: bool) -> Driver {
    let policy = post_policy(&[item], repeated);
    Driver::new(
        context(&policy),
        Fetcher::new(Arc::new(policy), &[]).unwrap(),
    )
}

/// The source of one POST entry to `{item}/{path}` with the body `{"v": value}`.
fn post(item: &str, path: &str, value: &str) -> String {
    format!(
        "---\ndata:\n  item: {{url: '{item}/{path}', method: POST, body: {{v: '{value}'}}}}\n---\n{{{{item.n}}}}\n"
    )
}

/// One compile of `source` to the end on `run`.
fn compile(run: &Driver, source: &str) -> Result<CompileResult, MdsError> {
    run.drive(|ctx, state| try_step(source, ctx, state))
}

/// The compile rendered `1`, the value of [`OK`].
fn renders_one(result: Result<CompileResult, MdsError>) -> bool {
    result.is_ok_and(|result| result.output == CompiledOutput::Markdown("1\n".into()))
}

/// A store with a fixed read result and counts of its calls.
#[derive(Debug, Default)]
struct TestStore {
    hit: Option<Response>,
    reads: AtomicUsize,
    writes: AtomicUsize,
}

impl ResponseStore for TestStore {
    fn lookup(&self, _: &Request) -> Result<Option<Response>, MdsError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.hit.clone())
    }

    fn store(&self, _: &Request, _: &Response) {
        self.writes.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn the_observer_sees_each_redirect_answer_and_the_shared_final_answer_once() {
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
    let origin = format!("http://127.0.0.1:{}", server.port());
    let source = format!(
        "---\ndata:\n  a: {{url: '{origin}/start'}}\n  b: {{url: '{origin}/start'}}\n---\n{{{{a.n}}}} {{{{b.n}}}}\n"
    );
    let mut paths = Vec::new();
    let result = driver(&[&origin])
        .drive_observed(
            |ctx, state| try_step(&source, ctx, state),
            &mut |request, response, holds_secret| {
                paths.push(request.url().path().to_owned());
                assert!(request.template() == format!("{origin}/start"));
                assert_eq!(request.method(), Method::Get);
                assert!(!holds_secret);
                match request.url().path() {
                    "/start" => assert!(http(response) == Some((302, b"".as_slice()))),
                    "/next" => assert!(http(response) == Some((200, OK))),
                    _ => panic!("unexpected request path"),
                }
            },
        )
        .unwrap();

    assert_eq!(result.output, CompiledOutput::Markdown("1 1\n".into()));
    assert_eq!(result.remote_inputs.len(), 2);
    assert_eq!(paths, ["/start", "/next"]);
    assert_eq!(server.stop().connections, 2);
}

#[test]
fn the_observer_sees_a_store_hit_without_another_store_write() {
    let server = ok_server();
    let origin = format!("http://127.0.0.1:{}", server.port());
    let source = entry(&format!("url: '{origin}/x', cache: 1h"));
    let store = Arc::new(TestStore {
        hit: Some(Response::http(201, vec![], OK.to_vec())),
        ..TestStore::default()
    });
    let run = driver(&[&origin]).with_store(store.clone());
    run.reserve(MAX_REQUESTS_PER_RUN).unwrap();
    let mut calls = 0;

    assert!(renders_one(run.drive_observed(
        |ctx, state| try_step(&source, ctx, state),
        &mut |request, response, holds_secret| {
            calls += 1;
            assert_eq!(request.method(), Method::Get);
            assert!(http(response) == Some((201, OK)));
            assert!(!holds_secret);
        },
    )));
    assert_eq!(calls, 1);
    assert_eq!(store.reads.load(Ordering::SeqCst), 1);
    assert_eq!(store.writes.load(Ordering::SeqCst), 0);
    assert_eq!(server.stop().connections, 0);
}

#[test]
fn the_observer_sees_a_recorded_effect_answer_without_a_send_or_store_call() {
    let server = ok_server();
    let origin = format!("http://127.0.0.1:{}", server.port());
    let source = post(&origin, "x", "a");
    let store = Arc::new(TestStore::default());
    let run = post_driver(&origin, true).with_store(store.clone());
    assert!(renders_one(compile(&run, &source)));
    run.reserve(MAX_REQUESTS_PER_RUN - 1).unwrap();
    let mut calls = 0;

    assert!(renders_one(run.drive_observed(
        |ctx, state| try_step(&source, ctx, state),
        &mut |request, response, holds_secret| {
            calls += 1;
            assert_eq!(request.method(), Method::Post);
            assert!(http(response) == Some((200, OK)));
            assert!(!holds_secret);
        },
    )));
    assert_eq!(calls, 1);
    assert_eq!(store.reads.load(Ordering::SeqCst), 0);
    assert_eq!(store.writes.load(Ordering::SeqCst), 0);
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn the_observer_gets_no_answer_until_done_and_none_from_a_failed_compile() {
    let server = ok_server();
    let origin = format!("http://127.0.0.1:{}", server.port());
    let source = entry(&format!("url: '{origin}/x'"));
    let run = driver(&[&origin]);
    let calls = Cell::new(0);
    let mut observe = |_: &Request, _: &Response, _| calls.set(calls.get() + 1);

    let failed = run.drive_observed(
        |ctx, state| {
            assert_eq!(calls.get(), 0, "no callback before Done");
            if !state.is_empty() {
                return Err(MdsError::Internal);
            }
            try_step(&source, ctx, state)
        },
        &mut observe,
    );
    assert!(matches!(failed, Err(MdsError::Internal)));
    assert_eq!(calls.get(), 0);
    assert!(renders_one(run.drive_observed(
        |ctx, state| {
            assert_eq!(calls.get(), 0, "no callback before Done");
            try_step(&source, ctx, state)
        },
        &mut observe,
    )));
    assert_eq!(calls.get(), 1);
    assert_eq!(server.stop().connections, 2);
}

#[test]
fn the_observer_and_the_store_check_the_body_and_only_kept_headers() {
    for (value, holds_secret) in [
        ("fixture-note", true),
        ("x-note", true),
        ("\"n\":", true),
        ("fixture-cookie", false),
        ("absent-fixture", false),
    ] {
        let server = Server::start(Reply::bytes(answer(
            "200 OK",
            "X-Note: fixture-note\r\nSet-Cookie: fixture-cookie\r\n",
            OK,
        )));
        let origin = format!("http://127.0.0.1:{}", server.port());
        let binding = AllowItem::parse("api.test").unwrap();
        let value = SecretValue::new(value.into()).unwrap();
        let secret = Secret::new("token", value, binding.origin()).unwrap();
        let policy = Arc::unwrap_or_clone(policy(&[&origin, "api.test"]))
            .with_secret(secret)
            .unwrap();
        let store = Arc::new(TestStore::default());
        let run = Driver::new(
            context(&policy),
            Fetcher::new(Arc::new(policy), &[]).unwrap(),
        )
        .with_store(store.clone());
        let source = entry(&format!("url: '{origin}/x', cache: 1h"));
        let mut seen = Vec::new();

        assert!(renders_one(run.drive_observed(
            |ctx, state| try_step(&source, ctx, state),
            &mut |_, response, secret| {
                assert!(http(response) == Some((200, OK)), "expected the live body");
                assert!(
                    header(response, "set-cookie").is_some(),
                    "expected the dropped header on the raw response"
                );
                seen.push(secret);
            },
        )));
        assert_eq!(seen, [holds_secret]);
        assert_eq!(store.reads.load(Ordering::SeqCst), 1);
        assert_eq!(
            store.writes.load(Ordering::SeqCst),
            usize::from(!holds_secret)
        );
        assert_eq!(server.stop().connections, 1);
    }
}

/// An effect request is sent once, with no retry: a listener that resets the first POST
/// gets one connection, and the compile fails with `mds::network`.
#[test]
fn an_effect_request_is_sent_once_with_no_retry() {
    let server = reset_server();
    let item = format!("http://127.0.0.1:{}", server.port());
    let result = compile(&post_driver(&item, false), &post(&item, "x", "a"));
    assert_eq!(code(&result.unwrap_err()), "mds::network");
    assert_eq!(server.stop().connections, 1, "one send and no retry");
}

/// A failed effect send is recorded too: in a repeated build the second compile gets the
/// recorded failure and sends nothing, because the server can have acted on the first
/// send. Control: a run that is not a repeated build sends on each compile.
#[test]
fn a_failed_effect_send_is_recorded_and_not_sent_again() {
    for (repeated, connections) in [(false, 2), (true, 1)] {
        let server = reset_server();
        let item = format!("http://127.0.0.1:{}", server.port());
        let run = post_driver(&item, repeated);
        for _ in 0..2 {
            let result = compile(&run, &post(&item, "x", "a"));
            assert_eq!(code(&result.unwrap_err()), "mds::network", "{repeated}");
        }
        assert_eq!(server.stop().connections, connections, "{repeated}");
    }
}

fn assert_timeout(result: Result<CompileResult, MdsError>) {
    let error = result.unwrap_err();
    assert_eq!(code(&error), "mds::network");
    assert!(error.to_string().ends_with("the request timed out"));
}

#[test]
fn a_post_that_expires_at_the_record_can_send_in_the_next_compile() {
    const DEADLINE: Duration = Duration::from_secs(2);
    const WAIT: Duration = Duration::from_secs(5);
    let (a_received, a_arrived) = mpsc::channel();
    let (release_a, a_held) = mpsc::channel();
    let (b_received, b_arrived) = mpsc::channel();
    let server = Server::start_with(move |mut stream, stop| {
        let (head, _) = read_request(&mut stream).ok()?;
        let body = match head.split(' ').nth(1)? {
            "/a" => {
                a_received.send(()).unwrap();
                a_held.recv_timeout(WAIT).unwrap();
                OK
            }
            "/b" => {
                b_received.send(()).unwrap();
                OK
            }
            _ => br#"{"path":"b"}"#,
        };
        reply_on(&mut stream, &Reply::bytes(answer("200 OK", "", body)), stop);
        Some(head)
    });
    let item = format!("http://127.0.0.1:{}", server.port());
    let run = post_driver(&item, true).with_deadline(DEADLINE);
    let a = post(&item, "a", "a");
    let b = post(&item, "b", "b");
    let chain = b
        .replace(
            "data:\n",
            &format!("data:\n  seed: {{url: '{item}/seed'}}\n"),
        )
        .replace("/b'", "/{{seed.path}}'");
    let (seed_done, seed) = mpsc::channel();
    let (release_b, b_held) = mpsc::channel();
    let (b_ready, ready) = mpsc::channel();
    let run = &run;
    thread::scope(|scope| {
        let first_b = scope.spawn(move || {
            run.drive(|ctx, state| {
                if state.len() == 1 {
                    seed_done.send(Instant::now()).unwrap();
                    b_held.recv_timeout(WAIT).unwrap();
                    b_ready.send(()).unwrap();
                }
                try_step(&chain, ctx, state)
            })
        });
        let release_at = seed.recv_timeout(WAIT).unwrap() + DEADLINE;
        // Give A a later deadline than B before A takes the record.
        thread::sleep(Duration::from_millis(500));
        let first_a = scope.spawn(|| compile(run, &a));
        a_arrived.recv_timeout(WAIT).unwrap();
        release_b.send(()).unwrap();
        ready.recv_timeout(WAIT).unwrap();
        thread::sleep(release_at.saturating_duration_since(Instant::now()));
        release_a.send(()).unwrap();
        assert!(renders_one(first_a.join().unwrap()));
        assert_timeout(first_b.join().unwrap());
    });
    assert!(matches!(
        b_arrived.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    let retried = compile(run, &b);
    let seen = server.stop();
    assert!(renders_one(retried), "the next compile can send B");
    assert_eq!(b_arrived.try_recv(), Ok(()));
    assert_eq!(seen.connections, 3, "the seed, A and one B");
    assert_eq!(seen.heads.last().unwrap().split(' ').nth(1), Some("/b"));
}

#[test]
fn a_post_that_reaches_the_listener_before_timeout_is_not_sent_again() {
    let (received, arrived) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let server = Server::start_with(move |mut stream, _| {
        let (head, _) = read_request(&mut stream).ok()?;
        received.send(()).unwrap();
        held.recv_timeout(Duration::from_secs(5)).ok();
        Some(head)
    });
    let item = format!("http://127.0.0.1:{}", server.port());
    let run = post_driver(&item, true).with_deadline(Duration::from_secs(1));
    let b = post(&item, "b", "b");
    thread::scope(|scope| {
        let first_b = scope.spawn(|| compile(&run, &b));
        arrived.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_timeout(first_b.join().unwrap());
        release.send(()).unwrap();
    });
    assert_timeout(compile(&run, &b));
    assert_eq!(server.stop().connections, 1, "the listener gets B once");
}

#[test]
fn a_post_refused_by_the_resolver_can_send_in_the_next_compile() {
    let server = ok_server();
    let port = server.port();
    let origin = format!("http://api.test:{port}");
    let policy = post_policy(&[&origin, &format!("127.0.0.1:{port}")], true);
    let (lookup, calls) = Scripted::new(&[&["10.0.0.1"], &["127.0.0.1"]]);
    let fetcher = Fetcher::new(Arc::new(policy.clone()), &[])
        .unwrap()
        .with_lookup(lookup);
    let run = Driver::new(context(&policy), fetcher);
    let source = post(&origin, "a", "a");
    let error = compile(&run, &source).unwrap_err();
    assert_eq!(code(&error), "mds::network_denied");
    let retried = compile(&run, &source);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(server.stop().connections, 1);
    assert!(renders_one(retried));
}

#[test]
fn a_post_refused_by_the_listener_is_not_sent_again() {
    let server = Server::start_with_bodies(Reply::bytes(answer("403 Forbidden", "", b"")));
    let item = format!("http://127.0.0.1:{}", server.port());
    let run = post_driver(&item, true);
    let source = post(&item, "a", "a");
    for _ in 0..2 {
        let error = compile(&run, &source).unwrap_err();
        assert_eq!(code(&error), "mds::network");
        assert!(error.to_string().contains("403"));
    }
    assert_eq!(server.stop().connections, 1);
}

/// TP-136: in a repeated build with the separate grant, two compiles of one POST send it
/// once, and the second compile gets the recorded answer. Control: a run that is not a
/// repeated build sends on each compile.
#[test]
fn a_repeated_build_gets_the_recorded_answer_of_an_unchanged_effect_request() {
    for (repeated, connections) in [(false, 2), (true, 1)] {
        let server = ok_server();
        let item = format!("http://127.0.0.1:{}", server.port());
        let run = post_driver(&item, repeated);
        for round in 0..2 {
            let result = compile(&run, &post(&item, "x", "a"));
            assert!(renders_one(result), "{repeated}: compile {round}");
        }
        assert_eq!(server.stop().connections, connections, "{repeated}");
    }
}

/// TP-136: a changed body gives a new request identity, so the record sends it once more.
/// Each identity is sent once in the session.
#[test]
fn a_changed_body_sends_the_effect_request_once_more() {
    let server = ok_server();
    let item = format!("http://127.0.0.1:{}", server.port());
    let run = post_driver(&item, true);
    for value in ["a", "b", "a", "b"] {
        assert!(
            renders_one(compile(&run, &post(&item, "x", value))),
            "{value}"
        );
    }
    let seen = server.stop();
    assert_eq!(seen.connections, 2, "{:?}", seen.heads);
    assert!(
        seen.heads[0].ends_with("\r\n\r\n{\"v\":\"a\"}"),
        "{:?}",
        seen.heads
    );
    assert!(
        seen.heads[1].ends_with("\r\n\r\n{\"v\":\"b\"}"),
        "{:?}",
        seen.heads
    );
}

/// A recorded answer is not a send, so it takes no slot of the run cap: with one slot
/// left, the first compile sends and the second gets the recorded answer. Control: the
/// run is at its cap after the send.
#[test]
fn a_recorded_answer_takes_no_slot_of_the_run_cap() {
    let server = ok_server();
    let item = format!("http://127.0.0.1:{}", server.port());
    let run = post_driver(&item, true);
    assert!(run.reserve(MAX_REQUESTS_PER_RUN - 1).is_ok());
    for round in 0..2 {
        assert!(
            renders_one(compile(&run, &post(&item, "x", "a"))),
            "{round}"
        );
    }
    assert!(
        run.reserve(1).is_err(),
        "control: the send took the last slot"
    );
    assert_eq!(server.stop().connections, 1);
}

/// The first 64 effect requests reach the listener. The 65th hits the session cap
/// before the run cap, lookup or connection. A recorded answer still binds at the cap.
#[test]
fn the_session_record_refuses_effect_request_65_before_any_send() {
    let server = ok_server();
    let port = server.port();
    let origin = format!("http://api.test:{port}");
    let policy = post_policy(&[&origin, &format!("127.0.0.1:{port}")], true);
    let allowed: &[&str] = &["127.0.0.1"];
    let (lookup, calls) = Scripted::new(&vec![allowed; MAX_EFFECT_SENDS_PER_SESSION]);
    let fetcher = Fetcher::new(Arc::new(policy.clone()), &[])
        .unwrap()
        .with_lookup(lookup);
    let run = Driver::new(context(&policy), fetcher);
    for value in 1..MAX_EFFECT_SENDS_PER_SESSION {
        let result = compile(&run, &post(&origin, "x", &value.to_string()));
        assert!(renders_one(result), "request {value} is sent");
    }
    let last = post(&origin, "x", &MAX_EFFECT_SENDS_PER_SESSION.to_string());
    assert!(
        renders_one(compile(&run, &last)),
        "at the cap: request 64 is sent"
    );

    assert!(run
        .reserve(MAX_REQUESTS_PER_RUN - MAX_EFFECT_SENDS_PER_SESSION)
        .is_ok());
    let error = compile(&run, &post(&origin, "x", "65")).unwrap_err();
    assert_eq!(code(&error), "mds::resource_limit");
    assert_eq!(
        error.to_string(),
        "resource limit exceeded: a session sends at most 64 effect requests"
    );
    assert!(
        renders_one(compile(&run, &last)),
        "a recorded answer binds at the cap"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        MAX_EFFECT_SENDS_PER_SESSION,
        "request 65 gets no lookup"
    );
    assert_eq!(server.stop().connections, MAX_EFFECT_SENDS_PER_SESSION);
}

/// A session records at most 10 MiB of answer bodies: each new effect send reads at most
/// the record bytes left. A first answer leaves 8 bytes. At the cap, an answer of exactly
/// 8 bytes passes. Past the cap, the next new request fails with `mds::resource_limit`;
/// the failure is recorded, so an unchanged compile gets the same error with no send.
#[test]
fn the_session_record_holds_at_most_10_mib_of_answer_bodies() {
    let record = usize::try_from(MAX_EFFECT_RECORD_BYTES).unwrap();
    let pad = "a".repeat(record - OK.len() - br#"{"n": 1, "p": ""}"#.len());
    let big = Reply::bytes(answer(
        "200 OK",
        "",
        format!(r#"{{"n": 1, "p": "{pad}"}}"#).as_bytes(),
    ));
    let small = Reply::bytes(answer("200 OK", "", OK));
    let server = Server::start_with(move |mut stream, stop| {
        let (head, _) = read_request(&mut stream).ok()?;
        let reply = if head.contains(" /big ") {
            &big
        } else {
            &small
        };
        reply_on(&mut stream, reply, stop);
        Some(head)
    });
    let item = format!("http://127.0.0.1:{}", server.port());
    let run = post_driver(&item, true);
    assert!(
        renders_one(compile(&run, &post(&item, "big", "a"))),
        "the first answer"
    );
    let at_cap = post(&item, "small", "a");
    assert!(
        renders_one(compile(&run, &at_cap)),
        "at the cap: 8 bytes pass"
    );

    let past_cap = post(&item, "small", "b");
    for round in 0..2 {
        let error = compile(&run, &past_cap).unwrap_err();
        assert_eq!(code(&error), "mds::resource_limit", "{round}");
        assert_eq!(
            error.to_string(),
            "resource limit exceeded: a session records at most 10485760 bytes of effect answers",
            "{round}"
        );
    }
    assert!(
        renders_one(compile(&run, &at_cap)),
        "a recorded answer binds at the cap"
    );
    assert_eq!(
        server.stop().connections,
        3,
        "the failed request is sent once"
    );
}

/// The core gives effect requests in a round of their own. In a repeated build, a round
/// that holds an effect request and another request is an internal error, and nothing is
/// sent. Control: the same two requests in a run that is not a repeated build are sent.
#[test]
fn a_mixed_round_of_a_repeated_build_sends_nothing() {
    for (repeated, connections) in [(false, 2), (true, 0)] {
        let server = ok_server();
        let item = format!("http://127.0.0.1:{}", server.port());
        let policy = Arc::new(post_policy(&[&item], repeated));
        let get = request(&common::entry(&format!("url: '{item}/get'")), &policy);
        let effect = request(&post(&item, "post", "a"), &policy);
        let run = Driver::new(context(&policy), Fetcher::new(policy, &[]).unwrap());
        let result = run.drive(|_, state| {
            if state.is_empty() {
                Ok(Step::Need(vec![get.clone(), effect.clone()]))
            } else {
                Err(MdsError::Internal)
            }
        });
        assert!(matches!(result, Err(MdsError::Internal)), "{repeated}");
        assert_eq!(server.stop().connections, connections, "{repeated}");
    }
}
