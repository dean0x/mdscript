//! The round driver of step compiles: each round sends the requests that the compile
//! needs and runs the compile again with every response. The CLI and the native bindings
//! use this one driver, so the run cap, the compile deadline and the body share of each
//! send have one owner.
//!
//! The driver prints nothing. A driver error names a limit or gives a fixed host refusal,
//! never a request. The core builds every message about a request.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use mds::{
    CompileResult, FetchContext, FetchState, MdsError, NetworkPolicy, Request, RequestId, Response,
    Step, TransportFailure, COMPILE_DEADLINE, MAX_EFFECT_RECORD_BYTES,
    MAX_EFFECT_SENDS_PER_SESSION, MAX_PARALLEL_SENDS, MAX_REQUESTS_PER_COMPILE,
    MAX_REQUESTS_PER_RUN, MAX_RESPONSE_BYTES,
};

use crate::store::{answer_holds_secret, cacheable, store_answer};
use crate::{run_key, Delivery, Fetcher, ResponseStore, SetupError};

type AnswerObserver<'a> = dyn FnMut(&Request, &Response, bool) + 'a;

/// The driver of the step compiles of one run: the network grant of the run (the policy
/// and the per-run key), the sender, the count of the requests that the run sent, the
/// time that the network work of one compile can take, and the session record.
///
/// Give the sender the same policy as the context, or a narrower one: the sender refuses
/// an origin or a method that its own policy does not allow.
///
/// The run is one session. When the policy of the context is the policy of a repeated
/// build ([`NetworkPolicy::is_repeated_build`]), the driver records the outcome of each
/// effect request that may have reached the server, even if it got no answer. An
/// unchanged request gets its recorded outcome with no send. A request that did not
/// start its send can send in a later compile. A session records at most
/// [`MAX_EFFECT_SENDS_PER_SESSION`] effect requests and [`MAX_EFFECT_RECORD_BYTES`] of
/// their answer bodies. The record lives in memory: a new driver sends again.
///
/// The driver starts online with no response store. The host can set a store, an
/// offline refusal, or both.
///
/// This type is `#[non_exhaustive]`: obtain values from [`Driver::for_new_run`] or
/// [`Driver::new`].
#[non_exhaustive]
pub struct Driver {
    ctx: FetchContext,
    fetcher: Fetcher,
    sent: AtomicUsize,
    /// The time of the network work of one compile, from its first send.
    deadline: Duration,
    /// The effect requests that the session sent in a repeated build.
    record: Mutex<Record>,
    store: Option<Arc<dyn ResponseStore>>,
    offline: Option<MdsError>,
}

impl fmt::Debug for Driver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Driver")
            .field("ctx", &self.ctx)
            .field("fetcher", &self.fetcher)
            .field("sent", &self.sent)
            .field("deadline", &self.deadline)
            .field("record", &self.record)
            .finish_non_exhaustive()
    }
}

/// The effect requests that one session sent: the outcome of each send by request ID, a
/// failure too, and the raw body bytes of the recorded answers, of every status. At most
/// [`MAX_EFFECT_SENDS_PER_SESSION`] items and [`MAX_EFFECT_RECORD_BYTES`] body bytes.
/// Its `Debug` shows the counts only.
#[derive(Default)]
struct Record {
    outcomes: HashMap<RequestId, Result<Response, MdsError>>,
    bytes: u64,
}

impl fmt::Debug for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Record")
            .field("requests", &self.outcomes.len())
            .field("body_bytes", &self.bytes)
            .finish()
    }
}

impl Record {
    /// The body bytes that the record can still take.
    fn bytes_left(&self) -> usize {
        // The bound is 10 MiB, so the count fits each `usize`; zero is the closed side.
        usize::try_from(MAX_EFFECT_RECORD_BYTES.saturating_sub(self.bytes)).unwrap_or(0)
    }

    /// Record `outcome` as the outcome of the send of `id`.
    fn add(&mut self, id: RequestId, outcome: Result<Response, MdsError>) {
        if let Ok(Response::Http { body, .. }) = &outcome {
            let bytes = u64::try_from(body.len()).unwrap_or(u64::MAX);
            self.bytes = self.bytes.saturating_add(bytes);
        }
        self.outcomes.insert(id, outcome);
    }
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
            record: Mutex::new(Record::default()),
            store: None,
            offline: None,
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

    /// Read from `store` for requests with a cache rule. Store eligible answers only
    /// after the compile succeeds.
    #[must_use]
    pub fn with_store(self, store: Arc<dyn ResponseStore>) -> Self {
        Self {
            store: Some(store),
            ..self
        }
    }

    /// Send no requests. If an admitted request has no hit, return the host's fixed
    /// `refusal`. This does not change the sender's policy refusals.
    #[must_use]
    pub fn with_offline(self, refusal: MdsError) -> Self {
        Self {
            offline: Some(refusal),
            ..self
        }
    }

    /// Run step compiles to the end: each round sends the requests that the compile
    /// needs and runs the compile again with every response. At most one round per
    /// request of a compile and one more. One deadline binds the network work of the
    /// compile from its first send; each request is sent once, with no retry. The state
    /// counts the raw bodies of the compile against one total, and each send reads at
    /// most its share of the bytes left. Cache hits count against the body total, not
    /// the run cap. In a repeated build, the effect requests go through the session
    /// record of the run (see [`Driver`]).
    ///
    /// # Errors
    ///
    /// The error of `step`, the run cap of [`Driver::reserve`], a store read error,
    /// the host's offline refusal, the refusals of [`FetchState::with_response`] and
    /// [`send_round`], and the refusals of the session record (`mds::resource_limit` past
    /// [`MAX_EFFECT_SENDS_PER_SESSION`] requests or [`MAX_EFFECT_RECORD_BYTES`] answer
    /// bytes, and the recorded error of an unchanged effect request).
    /// Also `MdsError::Internal` when a round needs nothing and is not done, when the
    /// compile needs more requests or rounds than the core allows, when a round of a
    /// repeated build mixes effects with other requests, or when the record lock is poisoned.
    pub fn drive(
        &self,
        step: impl FnMut(&FetchContext, &FetchState) -> Result<Step, MdsError>,
    ) -> Result<CompileResult, MdsError> {
        self.drive_inner(step, None)
    }

    /// Run a compile as in [`Self::drive`]. On success, call `observe` once for each
    /// request ID, in round order. This includes store hits, redirect hops and answers
    /// from the effect record. A failed compile calls no observer.
    ///
    /// The bool reports whether the raw body or a kept header name or value contains
    /// a host secret value. This check does not cover request fields. The request and
    /// response are raw values. Do not log them or their request ID.
    ///
    /// # Errors
    ///
    /// The same as [`Self::drive`].
    #[must_use = "the result of the compile must be checked"]
    pub fn drive_observed(
        &self,
        step: impl FnMut(&FetchContext, &FetchState) -> Result<Step, MdsError>,
        observe: &mut dyn FnMut(&Request, &Response, bool),
    ) -> Result<CompileResult, MdsError> {
        self.drive_inner(step, Some(observe))
    }

    fn drive_inner(
        &self,
        mut step: impl FnMut(&FetchContext, &FetchState) -> Result<Step, MdsError>,
        observe: Option<&mut AnswerObserver<'_>>,
    ) -> Result<CompileResult, MdsError> {
        let mut deadline = None;
        let mut state = FetchState::new();
        let mut sent: Vec<Request> = Vec::new();
        let mut observation = observe.map(|observe| (observe, Vec::<Request>::new()));
        for _ in 0..=MAX_REQUESTS_PER_COMPILE {
            let requests = match step(&self.ctx, &state)? {
                Step::Done(result) => {
                    if let Some(store) = self.store.as_deref() {
                        for request in sent {
                            if let Some(response) = state.response(request.id()) {
                                store_answer(store, self.ctx.policy(), &request, response);
                            }
                        }
                    }
                    if let Some((observe, requests)) = observation {
                        for request in requests {
                            if let Some(response) = state.response(request.id()) {
                                let holds_secret = answer_holds_secret(self.ctx.policy(), response);
                                observe(&request, response, holds_secret);
                            }
                        }
                    }
                    return Ok(*result);
                }
                Step::Need(requests)
                    if (1..=MAX_REQUESTS_PER_COMPILE).contains(&requests.len()) =>
                {
                    requests
                }
                _ => return Err(MdsError::Internal),
            };
            if let Some((_, observed)) = &mut observation {
                // Capture the whole round before cache lookup or effect replay. A
                // successful round adds one response per ID within the state cap.
                observed.extend_from_slice(&requests);
            }
            state = self.round(requests, &mut deadline, state, &mut sent)?;
        }
        // The core needs at most one round per request of a compile and one more.
        Err(MdsError::Internal)
    }

    /// Resolve hits and refusals before either send path. Count and send only the
    /// pending requests, or use the session record for a repeated effect round.
    fn round(
        &self,
        requests: Vec<Request>,
        deadline: &mut Option<Instant>,
        state: FetchState,
        sent: &mut Vec<Request>,
    ) -> Result<FetchState, MdsError> {
        // Check the full round. A hit must not make a mixed effect round valid.
        let effects = if self.ctx.policy().is_repeated_build() {
            requests
                .iter()
                .filter(|request| request.method().is_effect())
                .count()
        } else {
            0
        };
        if effects != 0 && effects != requests.len() {
            return Err(MdsError::Internal);
        }
        let (requests, state) = self.pending(requests, state)?;
        if requests.is_empty() {
            return Ok(state);
        }
        let deadline = match *deadline {
            Some(deadline) => deadline,
            None => *deadline.insert(
                Instant::now()
                    .checked_add(self.deadline)
                    .ok_or(MdsError::Internal)?,
            ),
        };
        if effects != 0 {
            return self.effect_round(&requests, deadline, state);
        }
        self.reserve(requests.len())?;
        let state = send_round(&self.fetcher, &requests, deadline, state)?;
        if self.store.is_some() {
            sent.extend(requests.into_iter().filter(cacheable));
        }
        Ok(state)
    }

    /// Add hits and admission refusals to the state. A pending request is a miss
    /// offline, even when its rule is off. Do not send any part of that round.
    fn pending(
        &self,
        requests: Vec<Request>,
        mut state: FetchState,
    ) -> Result<(Vec<Request>, FetchState), MdsError> {
        if self.store.is_none() && self.offline.is_none() {
            return Ok((requests, state));
        }
        let mut pending = Vec::with_capacity(requests.len());
        for request in requests {
            let store = self.store.as_deref().filter(|_| cacheable(&request));
            if store.is_some() || self.offline.is_some() {
                if let Err(failure) = self.fetcher.admit(&request) {
                    state = state.with_response(request.id(), Response::failed(failure))?;
                    continue;
                }
            }
            if let Some(response) = store
                .map(|store| store.lookup(&request))
                .transpose()?
                .flatten()
            {
                state = state.with_response(request.id(), response)?;
            } else {
                pending.push(request);
            }
        }
        if let Some(refusal) = self.offline.as_ref().filter(|_| !pending.is_empty()) {
            return Err(refusal.clone());
        }
        Ok((pending, state))
    }

    /// Send a round of effect requests of a repeated build through the session record.
    /// A request that the record holds gets its recorded outcome, with no send and no
    /// slot of the run cap. The record keeps the outcome of each started send before an
    /// error ends the round. It does not keep an outcome when no send started. Each
    /// send reads at most its share of the record bytes left and of the body
    /// bytes that the compile can still take. The lock stays held over the sends, so two
    /// compiles of one session can not send one request twice.
    fn effect_round(
        &self,
        requests: &[Request],
        deadline: Instant,
        mut state: FetchState,
    ) -> Result<FetchState, MdsError> {
        let mut record = self.record.lock().map_err(|_| MdsError::Internal)?;
        let mut new = Vec::with_capacity(requests.len());
        for request in requests {
            match record.outcomes.get(&request.id()) {
                Some(outcome) => state = state.with_response(request.id(), outcome.clone()?)?,
                None => new.push(request),
            }
        }
        if new.is_empty() {
            return Ok(state);
        }
        // The record wait can take the time left for this compile. Keep the replay
        // above, but do not reserve slots for requests that cannot start.
        if Instant::now() >= deadline {
            for request in new {
                state = state.with_response(request.id(), timeout_response())?;
            }
            return Ok(state);
        }
        // The count binds before any send and before the run cap.
        let count = record.outcomes.len().checked_add(new.len());
        if count.is_none_or(|count| count > MAX_EFFECT_SENDS_PER_SESSION) {
            return Err(MdsError::ResourceLimit {
                message: format!(
                    "a session sends at most {MAX_EFFECT_SENDS_PER_SESSION} effect requests"
                ),
            });
        }
        self.reserve(new.len())?;
        for group in new.chunks(MAX_PARALLEL_SENDS) {
            let compile_share = body_share(state.body_bytes_left(), group.len());
            let record_share = body_share(record.bytes_left(), group.len());
            let share = compile_share.min(record_share);
            let delivery: Vec<_> = (0..group.len()).map(|_| Delivery::default()).collect();
            let responses = send_group(
                &self.fetcher,
                group.iter().copied(),
                deadline,
                share,
                &delivery,
            );
            let mut outcomes = Vec::with_capacity(group.len());
            for ((request, response), delivery) in group.iter().zip(responses).zip(delivery) {
                let outcome = response.and_then(|response| {
                    effect_outcome(response, share, record_share <= compile_share)
                });
                if delivery.may_have_sent() {
                    record.add(request.id(), outcome.clone());
                }
                outcomes.push(outcome);
            }
            for (request, outcome) in group.iter().zip(outcomes) {
                state = state.with_response(request.id(), outcome?)?;
            }
        }
        Ok(state)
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
    state: FetchState,
) -> Result<FetchState, MdsError> {
    send_round_inner(fetcher, requests, deadline, state, &[])
}

/// Like [`send_round`], with one fresh [`Delivery`] per request in request order.
/// The delivery states remain available even when the round returns an error.
///
/// # Errors
///
/// The errors of [`send_round`], or `MdsError::Internal` if the counts differ.
pub fn send_round_tracked(
    fetcher: &Fetcher,
    requests: &[Request],
    deadline: Instant,
    state: FetchState,
    delivery: &[Delivery],
) -> Result<FetchState, MdsError> {
    if delivery.len() != requests.len() {
        return Err(MdsError::Internal);
    }
    send_round_inner(fetcher, requests, deadline, state, delivery)
}

fn send_round_inner(
    fetcher: &Fetcher,
    requests: &[Request],
    deadline: Instant,
    mut state: FetchState,
    delivery: &[Delivery],
) -> Result<FetchState, MdsError> {
    let mut delivery_groups = delivery.chunks(MAX_PARALLEL_SENDS);
    for group in requests.chunks(MAX_PARALLEL_SENDS) {
        let share = body_share(state.body_bytes_left(), group.len());
        let delivery = delivery_groups.next().unwrap_or_default();
        let responses = send_group(fetcher, group.iter(), deadline, share, delivery);
        state = add_group(state, group, responses, share)?;
    }
    Ok(state)
}

/// Send the requests of one group in parallel, each with a body cap of `share`. The
/// result holds one item per request, in request order: its response, or
/// `MdsError::Internal` when its send thread panics.
fn send_group<'a>(
    fetcher: &Fetcher,
    group: impl ExactSizeIterator<Item = &'a Request>,
    deadline: Instant,
    share: u64,
    delivery: &[Delivery],
) -> Vec<Result<Response, MdsError>> {
    if Instant::now() >= deadline {
        return group.map(|_| Ok(timeout_response())).collect();
    }
    let fetcher = fetcher.clone().with_body_cap(share);
    let fetcher = &fetcher;
    let mut responses = Vec::with_capacity(group.len());
    thread::scope(|scope| {
        let sends: Vec<_> = group
            .enumerate()
            .map(|(index, request)| {
                let send = move || fetcher.send_tracked(request, deadline, delivery.get(index));
                thread::Builder::new()
                    .spawn_scoped(scope, send)
                    .map_err(|_| send)
            })
            .collect();
        for send_thread in sends {
            responses.push(match send_thread {
                Ok(handle) => handle.join().map_err(|_| MdsError::Internal),
                // If no thread starts, try on this thread and settle all siblings.
                Err(send) => mds::host_panic::catching(std::panic::AssertUnwindSafe(send))
                    .map_err(|_| MdsError::Internal),
            });
        }
    });
    responses
}

fn timeout_response() -> Response {
    Response::failed(TransportFailure::Timeout)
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
        if past_share(&response, share) {
            return Err(MdsError::response_bodies_exceeded());
        }
        state = state.with_response(request.id(), response)?;
    }
    Ok(state)
}

/// The response is the body failure of a send with a share below the cap of one
/// response: the body passed the share, which a total set.
fn past_share(response: &Response, share: u64) -> bool {
    // A `#[non_exhaustive]` tuple variant of another crate matches in brace form.
    share < MAX_RESPONSE_BYTES
        && matches!(
            response,
            Response::Failed {
                0: TransportFailure::BodyTooLarge,
                ..
            }
        )
}

/// The outcome of one effect send with a body cap of `share`. A body past a share below
/// the cap of one response fails with the error of the bound that set the share: the
/// record bytes of the session when `record_binds`, else the body total of the compile.
fn effect_outcome(
    response: Response,
    share: u64,
    record_binds: bool,
) -> Result<Response, MdsError> {
    if !past_share(&response, share) {
        return Ok(response);
    }
    if record_binds {
        return Err(MdsError::ResourceLimit {
            message: format!(
                "a session records at most {MAX_EFFECT_RECORD_BYTES} bytes of effect answers"
            ),
        });
    }
    Err(MdsError::response_bodies_exceeded())
}
