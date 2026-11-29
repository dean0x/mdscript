//! The round driver of step compiles: the run cap, the body share of each send, the body
//! total of a group and the one compile deadline across rounds. Every listener is a
//! thread on `127.0.0.1:0` in this process.

mod common;

use std::sync::Barrier;
use std::thread;
use std::time::Duration;

use common::{answer, context, policy, read_head, reply_on, try_step, Reply, Scripted, Server};
use mds::{
    AllowItem, CompileOptions, FetchState, HeaderValue, MdsError, NetworkPolicy, Secret,
    SecretValue, Step, TransportFailure, MAX_PARALLEL_SENDS, MAX_REQUESTS_PER_RUN,
    MAX_RESPONSE_BYTES,
};
use mds_fetch::{add_group, body_share, Driver, Fetcher};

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
