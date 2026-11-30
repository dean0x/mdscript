//! The step API of URL data entries: `compileStep` and `compileFileStep` (one step
//! compile each), the request class `NetRequest`, `send` (one round of requests on the
//! sender pool), `checkNetwork` and `netLimits`.
//!
//! The core is the one parser and writer of each JSON form: the network option, the
//! fetch state and the need form. The addon converts the JS values, calls the core and
//! wraps each request of a need step in a `NetRequest`. A `NetRequest` holds a request
//! that the core derived; JS code can not make one, so `send` sends only the requests
//! of a step.
//!
//! The run key is an input of the step functions only. No message, request object or
//! JSON form of the addon shows it, and no message shows a secret value.

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mds::{FetchContext, FetchState, MdsError, Value};
use mds_fetch::{Delivery, Fetcher};
use napi::bindgen_prelude::*;
use napi::{sys, Env, Property, PropertyAttributes};
use napi_derive::napi;
use serde_json::{Map, Value as Json};

use crate::pool::{self, Job, SendPool, MAX_QUEUED_SENDS};
use crate::{
    check_source_size, create_mds_error, extract_base_path_direct, extract_compile_options_direct,
    extract_vars_direct, option_json, reject_unknown_napi_keys, run_catching, throw_options_error,
    throw_resource_limit,
};

/// The option keys of `compileStep`: the `compile` keys, then `network`.
const COMPILE_STEP_KEYS: [&str; 5] = ["basePath", "vars", "sourceMap", "sourcesContent", "network"];

/// The option keys of `compileFileStep`: the `compileFile` keys, then `network`.
const COMPILE_FILE_STEP_KEYS: [&str; 4] = ["vars", "sourceMap", "sourcesContent", "network"];

/// The result of a core call. The napi prelude names its own `Result`.
type CoreResult<T> = std::result::Result<T, MdsError>;

/// The message of step options with no network option.
const NO_NETWORK: &str = "options needs the key \"network\"";

/// The keys of a request in its template form, the `toJSON` form of a `NetRequest`.
const TEMPLATE_FORM: [&str; 4] = ["id", "method", "template", "origin"];

// ── The request class ─────────────────────────────────────────────────────────

/// One request of a need step: a request that the core derived and that passed each
/// check of the step policy. `send` takes only these objects.
///
/// The getters `id`, `method`, `template` (the URL as declared) and `origin` give the
/// template form, and `toJSON()` gives it as `{ id, method, template, origin }`. The
/// getters `url` (the expanded URL), `headers` and `body` are for a host that sends the
/// request itself, and are not enumerable. A header is `{ name, value }`, or
/// `{ name, secret, prefix }` for a secret header: the request holds no secret value.
/// Each getter is on the prototype, so the object has no own property, and a default
/// `inspect` shows no field (an inspect with `showHidden` and `getters` shows the
/// prototype getters). JS code can not construct the class.
#[napi]
pub struct NetRequest {
    /// The request of the core, for `send`.
    request: mds::Request,
    /// The request in the need form of the core ([`mds::Step::to_canonical_json`]).
    json: Map<String, Json>,
}

#[napi]
impl NetRequest {
    /// The request ID: 64 lower-case hex digits.
    #[napi(getter)]
    pub fn id(&self) -> String {
        self.text("id")
    }

    /// `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE` or `OPTIONS`. Each method other than
    /// `GET` and `HEAD` is an effect method: the step sends it only with the method grant
    /// `allowMethods`.
    #[napi(getter)]
    pub fn method(&self) -> String {
        self.text("method")
    }

    /// The URL as declared, with its `{{…}}` text.
    #[napi(getter)]
    pub fn template(&self) -> String {
        self.text("template")
    }

    /// The origin of the request.
    #[napi(getter)]
    pub fn origin(&self) -> String {
        self.text("origin")
    }

    /// The expanded URL to send. For the sender only: show it to no other sink.
    #[napi(getter, enumerable = false)]
    pub fn url(&self) -> String {
        self.text("url")
    }

    /// The headers in declaration order, with a secret header as its descriptor. For the
    /// sender only: show them to no other sink.
    #[napi(
        getter,
        enumerable = false,
        ts_return_type = "Array<{ name: string; value?: string; secret?: string; prefix?: string }>"
    )]
    pub fn headers(&self) -> Json {
        self.json.get("headers").cloned().unwrap_or(Json::Null)
    }

    /// The body bytes to send, or `null` for a request with no body. Only a request of an
    /// effect method can have a body. For the sender only: show it to no other sink.
    #[napi(getter, enumerable = false, ts_return_type = "Buffer | null")]
    pub fn body(&self) -> Option<Buffer> {
        self.request.body().map(Buffer::from)
    }

    /// The template form, for `JSON.stringify`: `{ id, method, template, origin }`.
    #[napi(
        js_name = "toJSON",
        ts_return_type = "{ id: string; method: string; template: string; origin: string }"
    )]
    pub fn to_json(&self) -> Json {
        let form = TEMPLATE_FORM
            .iter()
            .filter_map(|key| Some(((*key).to_owned(), self.json.get(*key)?.clone())))
            .collect();
        Json::Object(form)
    }
}

impl NetRequest {
    /// A text field of the need form. The core writes each one.
    fn text(&self, key: &str) -> String {
        self.json
            .get(key)
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned()
    }
}

/// A need step: the requests to send, and the body bytes that the state can still take
/// (`bodyBytesLeft`). A host that sends in parallel gives each send a share of it.
#[napi(object, object_from_js = false)]
pub struct NeedStep {
    #[napi(ts_type = "'need'")]
    pub kind: String,
    pub requests: Vec<NetRequest>,
    pub body_bytes_left: f64,
}

/// The value of a step: the done form of the core, or a need step.
type StepValue = Either<Json, NeedStep>;

/// The step value of the canonical JSON of a step and the requests of a need step. The
/// JSON form lists the requests in the same order.
fn step_value(json: Json, requests: Vec<mds::Request>) -> CoreResult<StepValue> {
    if json.get("kind").and_then(Json::as_str) != Some("need") {
        return Ok(Either::A(json));
    }
    let Json::Object(mut fields) = json else {
        return Err(MdsError::Internal);
    };
    let body_bytes_left = fields
        .get("bodyBytesLeft")
        .and_then(Json::as_f64)
        .ok_or(MdsError::Internal)?;
    let Some(Json::Array(forms)) = fields.remove("requests") else {
        return Err(MdsError::Internal);
    };
    if forms.len() != requests.len() {
        return Err(MdsError::Internal);
    }
    let requests = requests
        .into_iter()
        .zip(forms)
        .map(|(request, form)| match form {
            Json::Object(json) => Ok(NetRequest { request, json }),
            _ => Err(MdsError::Internal),
        })
        .collect::<CoreResult<_>>()?;
    Ok(Either::B(NeedStep {
        kind: "need".to_owned(),
        requests,
        body_bytes_left,
    }))
}

/// Run one step compile and give its step value. `compile` is the core step function.
fn run_step(
    env: &Env,
    state: FetchState,
    compile: impl FnOnce(&FetchState) -> CoreResult<mds::Step>,
) -> napi::Result<StepValue> {
    run_catching(
        env,
        AssertUnwindSafe(move || {
            let step = compile(&state)?;
            let requests = match &step {
                mds::Step::Need(requests) => requests.clone(),
                _ => Vec::new(),
            };
            step_value(step.to_canonical_json(&state), requests)
        }),
    )
}

// ── Step inputs ───────────────────────────────────────────────────────────────

/// Convert a step input, a network option or a fetch state, to JSON. A value that does
/// not convert fails with fixed text: a network option holds secret values and the run
/// key, and the text of the converter can show a value. A pending JS exception passes.
fn step_json<'v>(env: &Env, value: impl JsValue<'v> + Copy, field: &str) -> napi::Result<Json> {
    option_json(env, value).map_err(|error| {
        if error.status == Status::PendingException {
            return error;
        }
        throw_options_error(
            env,
            &format!("invalid {field}: a value is not a JSON value"),
        )
    })
}

/// The network grant of a step function: the `network` option of `obj`, with its run
/// key ([`mds::RunKeyRule::Required`]). An absent, `undefined` or `null` option fails.
fn step_context(env: &Env, obj: &Object) -> napi::Result<FetchContext> {
    if !obj.has_named_property("network")? {
        return Err(throw_options_error(env, NO_NETWORK));
    }
    let value: Unknown = obj.get_named_property_unchecked("network")?;
    if matches!(value.get_type()?, ValueType::Undefined | ValueType::Null) {
        return Err(throw_options_error(env, NO_NETWORK));
    }
    let json = step_json(env, value, "options.network")?;
    run_catching(
        env,
        AssertUnwindSafe(move || {
            let network = mds::NetworkOptions::from_json(
                &json,
                mds::NetworkKeys::JS,
                mds::RunKeyRule::Required,
            )?;
            // The required rule gives a run key or an error.
            let (policy, key) = network.into_parts();
            Ok(FetchContext::new(policy, key.ok_or(MdsError::Internal)?))
        }),
    )
}

/// The policy of a sender option: a `network` option with no run key
/// ([`mds::RunKeyRule::Refused`]).
fn sender_policy(env: &Env, network: Unknown) -> napi::Result<mds::NetworkPolicy> {
    let json = step_json(env, network, "network")?;
    run_catching(
        env,
        AssertUnwindSafe(move || {
            mds::NetworkOptions::from_json(&json, mds::NetworkKeys::JS, mds::RunKeyRule::Refused)
                .map(mds::NetworkOptions::into_policy)
        }),
    )
}

/// The fetch state of a step input.
fn step_state(env: &Env, state: Unknown) -> napi::Result<FetchState> {
    let json = step_json(env, state, "state")?;
    run_catching(env, AssertUnwindSafe(move || FetchState::from_json(&json)))
}

/// The options of a step function that both step exports read: `vars`, the source map
/// options and `network`, in that order.
type StepOpts = (
    Option<HashMap<String, Value>>,
    mds::CompileOptions,
    FetchContext,
);

fn parse_step_opts(env: &Env, obj: &Object) -> napi::Result<StepOpts> {
    let vars = extract_vars_direct(env, obj)?;
    let compile_opts = extract_compile_options_direct(env, obj)?;
    let ctx = step_context(env, obj)?;
    Ok((vars, compile_opts, ctx))
}

// ── Step exports ──────────────────────────────────────────────────────────────

/// Run one step compile of an MDS source string: the start or the resume of a compile
/// with URL data entries.
///
/// Each call derives every request again from the source and binds the responses of
/// `state`. A host sends each request of a `need` step (with `send`, or itself), adds
/// each response under its request ID, and calls again with the same options until the
/// step is `done`. Each check runs again on each call.
///
/// ## Arguments
///
/// - `source`: MDS template source text.
/// - `opts`: the `compile` options (`basePath`, `vars`, `sourceMap`, `sourcesContent`)
///   and `network`, which is required: `{ allow, allowImports?, secrets?, runKey,
///   allowMethods?, repeatedBuild?, allowRepeatedMethods?, strictOrigins? }`
///   ([`mds::NetworkOptions::from_json`], JS spelling). `runKey` is 64 lower-case hex
///   digits: make one random key for each compile and keep it for every step of that
///   compile. Never log it. `allowMethods` is the method grant: the effect methods
///   (`POST`, `PUT`, `PATCH`, `DELETE`, `OPTIONS`) that the step can send. A host that
///   compiles again and again sets `repeatedBuild`; then an effect method also needs
///   `allowRepeatedMethods`, and the host keeps its own record of the sent requests.
/// - `state`: the fetch state, `{ responses: {} }` at the start
///   ([`mds::FetchState::from_json`]).
///
/// ## Returns
///
/// `{ kind: "done", result }` ([`mds::Step::to_canonical_json`]), where `result` has the
/// shape of a `compile` result, or `{ kind: "need", requests, bodyBytesLeft }`, where
/// each request is a `NetRequest`.
///
/// On failure, throws a JS `Error` with the same structure as `compile`. Each option
/// error is thrown before the compile starts. A bad network option or state is
/// `mds::invalid_options`, and its message shows no value.
#[napi(js_name = "compileStep")]
pub fn compile_step(
    env: Env,
    source: String,
    opts: Option<Object>,
    state: Unknown,
) -> napi::Result<StepValue> {
    check_source_size(&env, &source)?;
    let Some(obj) = opts else {
        return Err(throw_options_error(&env, NO_NETWORK));
    };
    reject_unknown_napi_keys(&env, &obj, &COMPILE_STEP_KEYS)?;
    let base_path = extract_base_path_direct(&env, &obj)?;
    let (vars, compile_opts, ctx) = parse_step_opts(&env, &obj)?;
    let state = step_state(&env, state)?;
    run_step(&env, state, move |state| {
        mds::compile_step_str(
            &source,
            base_path.as_deref(),
            vars,
            compile_opts,
            &ctx,
            state,
        )
    })
}

/// Run one step compile of an MDS template file: the start or the resume of a compile
/// with URL data entries, as [`compile_step`] does.
///
/// ## Arguments
///
/// - `path`: path to the `.mds` file to compile.
/// - `opts`: the `compileFile` options (`vars`, `sourceMap`, `sourcesContent`) and
///   `network`, which is required, as for [`compile_step`]. `basePath` is not accepted.
/// - `state`: the fetch state, `{ responses: {} }` at the start.
///
/// ## Returns
///
/// Same shape as [`compile_step`]. Each option error is thrown before the file is read.
#[napi(js_name = "compileFileStep")]
pub fn compile_file_step(
    env: Env,
    path: String,
    opts: Option<Object>,
    state: Unknown,
) -> napi::Result<StepValue> {
    let Some(obj) = opts else {
        return Err(throw_options_error(&env, NO_NETWORK));
    };
    reject_unknown_napi_keys(&env, &obj, &COMPILE_FILE_STEP_KEYS)?;
    let (vars, compile_opts, ctx) = parse_step_opts(&env, &obj)?;
    let state = step_state(&env, state)?;
    let path = PathBuf::from(path);
    run_step(&env, state, move |state| {
        mds::compile_step_native_fs(mds::NativeFs::new(), &path, vars, compile_opts, &ctx, state)
    })
}

/// Check a sender option: a `network` option with no `runKey`
/// ([`mds::RunKeyRule::Refused`]), as `send` reads it. A host that runs the step loop
/// checks the option of a compile with it before any read or send.
///
/// ## Returns
///
/// `null`. On a bad option, throws `mds::invalid_options`, and its message shows no
/// value.
#[napi(js_name = "checkNetwork")]
pub fn check_network(env: Env, network: Unknown) -> napi::Result<Null> {
    sender_policy(&env, network)?;
    Ok(Null)
}

// ── send ──────────────────────────────────────────────────────────────────────

/// The process pool of `send`: at most [`mds::MAX_PARALLEL_SENDS`] worker threads and
/// at most [`MAX_QUEUED_SENDS`] waiting rounds.
static SEND_POOL: SendPool =
    SendPool::new(mds::MAX_PARALLEL_SENDS, MAX_QUEUED_SENDS, pool::spawn_named);

/// The most requests of one `send`: the most requests of one need step.
const MAX_SEND_REQUESTS: usize = mds::MAX_REQUESTS_PER_COMPILE;

/// The message of a `requests` argument that is not a list of `NetRequest` objects.
const NOT_REQUESTS: &str = "requests must be an array of the requests of a need step";

/// The core requests of the `NetRequest` objects of `value`, an array of at most
/// [`MAX_SEND_REQUESTS`] items. Each other value fails: `send` sends only the requests
/// that a step derived.
fn sent_requests(env: &Env, value: Unknown) -> napi::Result<Vec<mds::Request>> {
    if value.get_type()? != ValueType::Object {
        return Err(throw_options_error(env, NOT_REQUESTS));
    }
    let list = Object::from_raw(env.raw(), value.raw());
    if !list.is_array()? {
        return Err(throw_options_error(env, NOT_REQUESTS));
    }
    let len = list.get_array_length_unchecked()?;
    if len as usize > MAX_SEND_REQUESTS {
        return Err(throw_resource_limit(
            env,
            &format!("one send takes at most {MAX_SEND_REQUESTS} requests"),
        ));
    }
    let mut requests = Vec::with_capacity(len as usize);
    for index in 0..len {
        let item: Unknown = list.get_element(index)?;
        // An item that is not an instance of the class fails before the unwrap. The
        // instance check reads the prototype chain: it refuses each object that JS code
        // makes and that this addon did not wrap as a request.
        if !NetRequest::instance_of(env, &item)? {
            return Err(throw_options_error(env, NOT_REQUESTS));
        }
        // SAFETY: the handle comes from this napi callback and stays alive in its
        // handle scope. A value that is not wrapped fails the unwrap, and the instance
        // check above refuses an object of another class.
        let request =
            unsafe { ClassInstance::<NetRequest>::from_napi_value(env.raw(), item.raw()) }
                .map_err(|_| throw_options_error(env, NOT_REQUESTS))?;
        requests.push(request.request.clone());
    }
    Ok(requests)
}

/// The deadline of a round: `deadline_ms` from now, at most [`mds::COMPILE_DEADLINE`].
fn send_deadline(env: &Env, deadline_ms: f64) -> napi::Result<Instant> {
    // A NaN is not a number of 0 or more.
    if deadline_ms.is_nan() || deadline_ms < 0.0 {
        return Err(throw_options_error(
            env,
            "deadlineMs must be a number of 0 or more",
        ));
    }
    let cap = mds::COMPILE_DEADLINE.as_secs_f64();
    // Here the value is in 0..=cap or is -0. If the conversion refuses -0, zero is the
    // same time.
    let wait = Duration::try_from_secs_f64((deadline_ms / 1000.0).min(cap)).unwrap_or_default();
    run_catching(
        env,
        AssertUnwindSafe(move || Instant::now().checked_add(wait).ok_or(MdsError::Internal)),
    )
}

/// The resolve of the Promise of `send`, on the JS thread.
type Resolve = Box<dyn FnOnce(Env) -> napi::Result<sys::napi_value>>;

/// Attach host data to an object without a change to its JSON form.
fn attach_delivery(env: &Env, raw: sys::napi_value, delivery: &[Delivery]) -> napi::Result<()> {
    let flags: Vec<_> = delivery.iter().map(Delivery::may_have_sent).collect();
    let property = Property::new()
        .with_name(env, "mayHaveSent")?
        .with_property_attributes(PropertyAttributes::Default)
        .with_napi_value(env, flags)?;
    // SAFETY: The caller gives a state or Error object in this JS thread's scope.
    let mut object = unsafe { Object::from_napi_value(env.raw(), raw) }?;
    object.define_properties(&[property])
}

/// Give the canonical state or the normal error. Both carry the delivery state of
/// each request of this call, in request order.
fn settle(
    env: &Env,
    result: CoreResult<FetchState>,
    delivery: &[Delivery],
) -> napi::Result<sys::napi_value> {
    match result {
        Ok(state) => {
            // SAFETY: `env` belongs to this scope on the JS thread.
            let raw = unsafe { Json::to_napi_value(env.raw(), state.to_json()) }?;
            attach_delivery(env, raw, delivery)?;
            Ok(raw)
        }
        Err(error) => {
            let serialized = error.serialize();
            let raw = create_mds_error(env, &serialized);
            if raw.is_null() {
                return Err(napi::Error::new(Status::GenericFailure, serialized.message));
            }
            attach_delivery(env, raw, delivery)?;
            // SAFETY: `raw` is an Error object of this scope on the JS thread.
            let value = unsafe { Unknown::from_napi_value(env.raw(), raw) }?;
            Err(napi::Error::from(value))
        }
    }
}

/// Send one round of the requests of a need step, on the sender pool of the addon.
///
/// The sender is built from `network`, the sender option: the `network` option of the
/// step with no `runKey` ([`mds::RunKeyRule::Refused`]), with the values of the secrets
/// of the step. It checks its own allow list and its own method grant before the name
/// lookup and the connection of each request, so a request whose origin `network` does
/// not allow opens no connection and gets the failure `origin-refused`, and a request
/// whose method `network` does not allow gets `method-refused`. Each request is sent
/// once, with its body, no redirect, no proxy, the address check before each connection
/// and the response body share of [`mds_fetch::send_round`]. Each answer is added to
/// `state` under its request ID.
///
/// ## Arguments
///
/// - `requests`: the `NetRequest` objects of a need step, at most 64. Each other value
///   fails with `mds::invalid_options`.
/// - `network`: the sender option.
/// - `state`: the fetch state of the step.
/// - `deadlineMs`: the time that the round can take, at most 30 000 ms. A round that
///   waits in the queue past its deadline sends nothing: each request gets `timeout`.
///
/// ## Returns
///
/// A Promise of the new fetch state. The state and any round rejection have a
/// non-enumerable `mayHaveSent` array of booleans in request order. A true value means
/// the request may have reached the server. The fetch state JSON stays the same.
///
/// The addon uses its own pool, not the libuv pool.
/// The pool runs up to 8 rounds at once per process, with up to 8 requests in flight
/// per round. This gives up to 8 pool workers, 64 send threads and 64 connections.
/// Up to 256 more rounds can wait. These limits do not cap all process threads or
/// name lookup threads.
///
/// A round past the queue cap rejects with `mds::resource_limit` and sends nothing.
/// The Promise rejects with the core error if a state rule fails, such as the body total.
/// It rejects with `mds::internal` if the round panics or no thread can run it.
///
/// Each argument error throws at once: `send` sends nothing before its arguments pass.
#[napi(
    ts_args_type = "requests: NetRequest[], network: object, state: object, deadlineMs: number",
    ts_return_type = "Promise<{ responses: Record<string, unknown> }>"
)]
pub fn send(
    env: Env,
    requests: Unknown,
    network: Unknown,
    state: Unknown,
    deadline_ms: f64,
) -> napi::Result<sys::napi_value> {
    let requests = sent_requests(&env, requests)?;
    let policy = sender_policy(&env, network)?;
    let state = step_state(&env, state)?;
    let deadline = send_deadline(&env, deadline_ms)?;
    // With no host root, the sender setup can not fail.
    let fetcher = run_catching(
        &env,
        AssertUnwindSafe(move || {
            Fetcher::new(Arc::new(policy), &[]).map_err(|_| MdsError::Internal)
        }),
    )?;
    let (deferred, promise) = env.create_deferred::<sys::napi_value, Resolve>()?;
    let job = Job::new(
        deadline,
        requests.len(),
        Box::new(move |deadline, delivery| {
            mds_fetch::send_round_tracked(&fetcher, &requests, deadline, state, delivery)
        }),
        Box::new(move |result, delivery| {
            deferred.resolve(Box::new(move |env| settle(&env, result, &delivery)))
        }),
    );
    run_catching(
        &env,
        AssertUnwindSafe(move || {
            SEND_POOL.submit(job);
            Ok(())
        }),
    )?;
    Ok(promise.raw())
}

/// The network limits of the core, for a host driver, so that the host keeps no copy of
/// them ([`mds::REQUEST_TIMEOUT`], [`mds::COMPILE_DEADLINE`], [`mds::MAX_PARALLEL_SENDS`],
/// [`mds::MAX_REQUESTS_PER_COMPILE`], [`mds::MAX_RESPONSE_BYTES`],
/// [`mds::MAX_REQUEST_BODY_BYTES`], [`mds::MAX_EFFECT_SENDS_PER_SESSION`],
/// [`mds::MAX_EFFECT_RECORD_BYTES`]).
#[napi(object, object_from_js = false)]
pub struct NetLimits {
    pub request_timeout_ms: f64,
    pub compile_deadline_ms: f64,
    pub max_parallel_sends: f64,
    pub max_requests_per_compile: f64,
    pub max_response_bytes: f64,
    pub max_request_body_bytes: f64,
    pub max_effect_sends_per_session: f64,
    pub max_effect_record_bytes: f64,
}

/// The network limits of the core: `{ requestTimeoutMs, compileDeadlineMs,
/// maxParallelSends, maxRequestsPerCompile, maxResponseBytes, maxRequestBodyBytes,
/// maxEffectSendsPerSession, maxEffectRecordBytes }`, the driver limits of the WASM
/// `netLimits`. The last two bound the record of effect requests that a host driver
/// keeps for a repeated build. The WASM object also gives the caps of the sender of the
/// JS host.
#[napi(js_name = "netLimits")]
pub fn net_limits() -> NetLimits {
    NetLimits {
        request_timeout_ms: mds::REQUEST_TIMEOUT.as_millis() as f64,
        compile_deadline_ms: mds::COMPILE_DEADLINE.as_millis() as f64,
        max_parallel_sends: mds::MAX_PARALLEL_SENDS as f64,
        max_requests_per_compile: mds::MAX_REQUESTS_PER_COMPILE as f64,
        max_response_bytes: mds::MAX_RESPONSE_BYTES as f64,
        max_request_body_bytes: mds::MAX_REQUEST_BODY_BYTES as f64,
        max_effect_sends_per_session: mds::MAX_EFFECT_SENDS_PER_SESSION as f64,
        max_effect_record_bytes: mds::MAX_EFFECT_RECORD_BYTES as f64,
    }
}

#[cfg(test)]
mod tests {
    use super::{COMPILE_FILE_STEP_KEYS, COMPILE_STEP_KEYS};
    use crate::{COMPILE_FILE_KEYS, COMPILE_KEYS};
    use serde_json::{json, Value as Json};

    /// The step key lists are the sync lists, in the same order, then `network`.
    #[test]
    fn the_step_key_lists_are_the_sync_lists_then_network() {
        assert_eq!(COMPILE_STEP_KEYS[..4], COMPILE_KEYS);
        assert_eq!(COMPILE_FILE_STEP_KEYS[..3], COMPILE_FILE_KEYS);
        assert_eq!(COMPILE_STEP_KEYS[4], "network");
        assert_eq!(COMPILE_FILE_STEP_KEYS[3], "network");
    }

    /// The core output that the napi step tests compare the addon with.
    const FIXTURE: &str = include_str!("../__test__/fixtures/step-core.json");

    /// The failure kinds of the state form, each a `{failed}` answer of the fixture.
    const FAILURES: [(&str, mds::TransportFailure); 9] = [
        ("timeout", mds::TransportFailure::Timeout),
        ("connect", mds::TransportFailure::Connect),
        ("tls", mds::TransportFailure::Tls),
        ("address-refused", mds::TransportFailure::AddressRefused),
        ("origin-refused", mds::TransportFailure::OriginRefused),
        ("method-refused", mds::TransportFailure::MethodRefused),
        ("body-too-large", mds::TransportFailure::BodyTooLarge),
        ("headers-too-large", mds::TransportFailure::HeadersTooLarge),
        ("protocol", mds::TransportFailure::Protocol),
    ];

    fn text(json: &Json) -> &str {
        json.as_str().unwrap()
    }

    /// The grant of `allow` (a list of allow items) with the run key of the fixture, and
    /// the secret `TOKEN` for the first item when `secret` is given.
    fn context(allow: &Json, run_key: &str, secret: Option<&str>) -> mds::FetchContext {
        let items: Vec<mds::AllowItem> = allow
            .as_array()
            .unwrap()
            .iter()
            .map(|item| mds::AllowItem::parse(text(item)).unwrap())
            .collect();
        let origin = items[0].origin();
        let mut policy = mds::NetworkPolicy::new(items).unwrap();
        if let Some(value) = secret {
            let value = mds::SecretValue::new(value.to_owned()).unwrap();
            let secret = mds::Secret::new("TOKEN", value, origin).unwrap();
            policy = policy.with_secret(secret).unwrap();
        }
        mds::FetchContext::new(policy, mds::RunKey::parse_hex(run_key).unwrap())
    }

    fn step(
        source: &str,
        ctx: &mds::FetchContext,
        state: &mds::FetchState,
    ) -> Result<mds::Step, mds::MdsError> {
        let options = mds::CompileOptions::default();
        mds::compile_step_str(source, None, None, options, ctx, state)
    }

    fn error_form(error: &mds::MdsError) -> Json {
        let error = error.serialize();
        json!({ "code": error.code, "message": error.message, "help": error.help })
    }

    /// The outputs of the fixture, built from its inputs with the core types.
    fn core_outputs(inputs: &Json) -> Json {
        let run_key = text(&inputs["runKey"]);
        let secret = text(&inputs["secretValue"]);
        let start = mds::FetchState::new();

        let need_input = &inputs["need"];
        let ctx = context(&need_input["allow"], run_key, Some(secret));
        let need = step(text(&need_input["source"]), &ctx, &start)
            .unwrap()
            .to_canonical_json(&start);

        let refusal = &inputs["refusal"];
        let source = text(&refusal["source"]);
        let ctx = context(&refusal["allow"], run_key, None);
        let mds::Step::Need(requests) = step(source, &ctx, &start).unwrap() else {
            panic!("the refusal source needs one request");
        };
        let refusals: serde_json::Map<String, Json> = FAILURES
            .iter()
            .map(|(name, failure)| {
                let state = mds::FetchState::new()
                    .with_response(requests[0].id(), mds::Response::failed(*failure))
                    .unwrap();
                let error = step(source, &ctx, &state).unwrap_err();
                ((*name).to_owned(), error_form(&error))
            })
            .collect();

        let denied = &inputs["denied"];
        let ctx = context(&denied["allow"], run_key, None);
        let denied = step(text(&denied["source"]), &ctx, &start).unwrap_err();

        json!({
            "need": need,
            "refusals": refusals,
            "denied": error_form(&denied),
            // Integers: the JSON text of the file holds integers, and a JS number of an
            // integer value equals them.
            "limits": {
                "requestTimeoutMs": mds::REQUEST_TIMEOUT.as_millis(),
                "compileDeadlineMs": mds::COMPILE_DEADLINE.as_millis(),
                "maxParallelSends": mds::MAX_PARALLEL_SENDS,
                "maxRequestsPerCompile": mds::MAX_REQUESTS_PER_COMPILE,
                "maxResponseBytes": mds::MAX_RESPONSE_BYTES,
                "maxRequestBodyBytes": mds::MAX_REQUEST_BODY_BYTES,
                "maxEffectSendsPerSession": mds::MAX_EFFECT_SENDS_PER_SESSION,
                "maxEffectRecordBytes": mds::MAX_EFFECT_RECORD_BYTES,
            },
        })
    }

    /// The outputs of the fixture are the outputs of the core for its inputs. The secret
    /// value and the run key are absent from them, each checked first.
    #[test]
    fn the_step_fixture_is_the_core_output() {
        let file: Json = serde_json::from_str(FIXTURE).unwrap();
        let built = core_outputs(&file["inputs"]);
        let shown = built.to_string();
        let secret = text(&file["inputs"]["secretValue"]);
        let run_key = text(&file["inputs"]["runKey"]);
        assert!(
            !shown.contains(secret),
            "the core outputs hold no secret value"
        );
        assert!(!shown.contains(run_key), "the core outputs hold no run key");
        assert!(
            shown.contains("\"secret\":\"TOKEN\""),
            "control: the need form names the secret"
        );
        assert_eq!(built, file["outputs"]);
    }
}
