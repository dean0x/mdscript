//! The round driver of step compiles: the run cap, the body share of each send, the body
//! total of a group and the one compile deadline across rounds. Every listener is a
//! thread on `127.0.0.1:0` in this process.

mod common;

use std::thread;
use std::time::Duration;

use common::{answer, context, policy, read_head, reply_on, Reply, Server};
use mds::{
    CompileOptions, FetchState, MdsError, Step, TransportFailure, MAX_PARALLEL_SENDS,
    MAX_REQUESTS_PER_RUN, MAX_RESPONSE_BYTES,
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
