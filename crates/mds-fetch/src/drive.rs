//! The round driver of step compiles: each round sends the requests that the compile
//! needs and runs the compile again with every response. The CLI and the native bindings
//! use this one driver, so the run cap, the compile deadline and the body share of each
//! send have one owner.
//!
//! The driver prints nothing. Each refusal of the driver is an [`MdsError`] with fixed
//! text that names a limit, never a request. The core builds every message about a
//! request.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use mds::{
    CompileResult, FetchContext, FetchState, MdsError, NetworkPolicy, Request, Response, Step,
    TransportFailure, COMPILE_DEADLINE, MAX_PARALLEL_SENDS, MAX_REQUESTS_PER_COMPILE,
    MAX_REQUESTS_PER_RUN, MAX_RESPONSE_BYTES,
};

use crate::{run_key, Fetcher, SetupError};

/// The driver of the step compiles of one run: the network grant of the run (the policy
/// and the per-run key), the sender, the count of the requests that the run sent, and
/// the time that the network work of one compile can take.
///
/// Give the sender the same policy as the context, or a narrower one: the sender refuses
/// an origin that its own policy does not allow.
///
/// This type is `#[non_exhaustive]`: obtain values from [`Driver::for_new_run`] or
/// [`Driver::new`].
#[non_exhaustive]
#[derive(Debug)]
pub struct Driver {
    ctx: FetchContext,
    fetcher: Fetcher,
    sent: AtomicUsize,
    /// The time of the network work of one compile, from its first send.
    deadline: Duration,
}

impl Driver {
    /// Start a run with `policy`, `fetcher` and a new key from the system random source.
    /// The driver keeps the same key for all steps and compiles in this run.
    ///
    /// # Errors
    ///
    /// [`SetupError::Random`] when the random source fails.
    #[must_use = "the driver is required to start a run"]
    pub fn for_new_run(policy: NetworkPolicy, fetcher: Fetcher) -> Result<Self, SetupError> {
        Ok(Self::new(FetchContext::new(policy, run_key()?), fetcher))
    }

    /// The driver of a run with the grant `ctx` and the sender `fetcher`. The compile
    /// deadline is [`COMPILE_DEADLINE`], and no request of the run is counted yet.
    #[must_use]
    pub fn new(ctx: FetchContext, fetcher: Fetcher) -> Self {
        Self {
            ctx,
            fetcher,
            sent: AtomicUsize::new(0),
            deadline: COMPILE_DEADLINE,
        }
    }

    /// The driver with a compile deadline of at most `deadline`. It can only narrow the
    /// core deadline of 30 s.
    #[must_use]
    pub fn with_deadline(self, deadline: Duration) -> Self {
        Self {
            deadline: deadline.min(COMPILE_DEADLINE),
            ..self
        }
    }

    /// Run step compiles to the end: each round sends the requests that the compile
    /// needs and runs the compile again with every response. At most one round per
    /// request of a compile and one more. One deadline binds the network work of the
    /// compile from its first send; each request is sent once, with no retry. The state
    /// counts the raw bodies of the compile against one total, and each send reads at
    /// most its share of the bytes left.
    ///
    /// # Errors
    ///
    /// The error of `step`, the run cap of [`Driver::reserve`], the refusals of
    /// [`send_round`], and `MdsError::Internal` when a round needs nothing and is not
    /// done, or when the compile needs more rounds than the core allows.
    pub fn drive(
        &self,
        mut step: impl FnMut(&FetchContext, &FetchState) -> Result<Step, MdsError>,
    ) -> Result<CompileResult, MdsError> {
        let mut deadline = None;
        let mut state = FetchState::new();
        for _ in 0..=MAX_REQUESTS_PER_COMPILE {
            let requests = match step(&self.ctx, &state)? {
                Step::Done(result) => return Ok(*result),
                Step::Need(requests) if !requests.is_empty() => requests,
                // A round that needs nothing and is not done can not end.
                _ => return Err(MdsError::Internal),
            };
            let deadline = match deadline {
                Some(deadline) => deadline,
                None => *deadline.insert(
                    Instant::now()
                        .checked_add(self.deadline)
                        .ok_or(MdsError::Internal)?,
                ),
            };
            self.reserve(requests.len())?;
            state = send_round(&self.fetcher, &requests, deadline, state)?;
        }
        // The core needs at most one round per request of a compile and one more.
        Err(MdsError::Internal)
    }

    /// Count `count` more requests of the run before they are sent. Past the run cap of
    /// [`MAX_REQUESTS_PER_RUN`], the round sends nothing and the count stays the same.
    /// A host that sends a round itself with [`send_round`] counts the round here first.
    ///
    /// # Errors
    ///
    /// `mds::resource_limit` when the run would send more than [`MAX_REQUESTS_PER_RUN`]
    /// requests.
    pub fn reserve(&self, count: usize) -> Result<(), MdsError> {
        let mut before = self.sent.load(Ordering::SeqCst);
        // A failed compare_exchange means the count rose. The run cap bounds those rises.
        for _ in 0..=MAX_REQUESTS_PER_RUN {
            let Some(total) = before
                .checked_add(count)
                .filter(|&total| total <= MAX_REQUESTS_PER_RUN)
            else {
                break;
            };
            match self
                .sent
                .compare_exchange(before, total, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return Ok(()),
                Err(current) => before = current,
            }
        }
        Err(MdsError::ResourceLimit {
            message: format!("one run sends at most {MAX_REQUESTS_PER_RUN} requests"),
        })
    }
}

/// Send the requests of one round, at most [`MAX_PARALLEL_SENDS`] at a time, and add
/// their responses to `state` in request order. Each group enters the state before the
/// next group starts, and each send of a group reads at most its share of the body bytes
/// that the state can still take ([`body_share`]), so a group in flight can not take the
/// compile past its body total. A request with no time left before `deadline` is not
/// sent.
///
/// # Errors
///
/// The refusals of [`FetchState::with_response`] and of [`add_group`], and
/// `MdsError::Internal` when a send thread panics. In `mds` the panic hook ends the
/// process with the internal code first, as on any thread that catches nothing, so the
/// error is the way out only where no hook is set.
pub fn send_round(
    fetcher: &Fetcher,
    requests: &[Request],
    deadline: Instant,
    mut state: FetchState,
) -> Result<FetchState, MdsError> {
    for group in requests.chunks(MAX_PARALLEL_SENDS) {
        let share = body_share(state.body_bytes_left(), group.len());
        let fetcher = fetcher.clone().with_body_cap(share);
        let fetcher = &fetcher;
        let mut responses = Vec::with_capacity(group.len());
        thread::scope(|scope| {
            let sends: Vec<_> = group
                .iter()
                .map(|request| {
                    thread::Builder::new()
                        .spawn_scoped(scope, move || send(fetcher, request, deadline))
                        .map_err(|_| request)
                })
                .collect();
            for send_thread in sends {
                responses.push(match send_thread {
                    // Each thread is joined, so the scope itself never panics.
                    Ok(handle) => handle.join().map_err(|_| MdsError::Internal),
                    // With no thread for it, the request is sent on this thread.
                    Err(request) => Ok(send(fetcher, request, deadline)),
                });
            }
        });
        state = add_group(state, group, responses, share)?;
    }
    Ok(state)
}

/// Send one request before `deadline`. With no time left, it is not sent.
fn send(fetcher: &Fetcher, request: &Request, deadline: Instant) -> Response {
    if Instant::now() >= deadline {
        return Response::failed(TransportFailure::Timeout);
    }
    fetcher.send(request, deadline)
}

/// The body cap of each of `sends` sends of one group: an equal share of the `left` body
/// bytes of the compile, at most the cap of one response. The shares of a group add up
/// to at most `left`. A host that sends a group on its own threads caps each send of the
/// group with this share.
#[must_use]
pub fn body_share(left: usize, sends: usize) -> u64 {
    let share = left.checked_div(sends).unwrap_or(0);
    u64::try_from(share).map_or(MAX_RESPONSE_BYTES, |share| share.min(MAX_RESPONSE_BYTES))
}

/// Add the responses of one group, sent with a body cap of `share`, to `state` in
/// request order: `responses` holds one item per request of `group`, and the error of a
/// send that gave no response. A body past a share below the cap of one response would
/// take the compile past its body total, so it fails with the error of that total.
///
/// # Errors
///
/// The first error in `responses`, the body total error, the refusals of
/// [`FetchState::with_response`], and `MdsError::Internal` when `responses` does not
/// hold one item per request.
pub fn add_group(
    mut state: FetchState,
    group: &[Request],
    responses: Vec<Result<Response, MdsError>>,
    share: u64,
) -> Result<FetchState, MdsError> {
    if responses.len() != group.len() {
        return Err(MdsError::Internal);
    }
    for (request, response) in group.iter().zip(responses) {
        let response = response?;
        // A `#[non_exhaustive]` tuple variant of another crate matches in brace form.
        if share < MAX_RESPONSE_BYTES
            && matches!(
                response,
                Response::Failed {
                    0: TransportFailure::BodyTooLarge,
                    ..
                }
            )
        {
            return Err(MdsError::response_bodies_exceeded());
        }
        state = state.with_response(request.id(), response)?;
    }
    Ok(state)
}
