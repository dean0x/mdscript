//! The step engine: the requests of URL data entries and the binding of their responses.
//!
//! A step compile runs the whole resolver once per round. For each URL entry, in level
//! order, it derives the request, checks it against the network policy and looks it up
//! in the responses of the host. An entry with a response binds its value; an entry
//! with no response yet adds its request to the needed list and stays pending, and so
//! does each entry that references a pending entry. The host sends the needed requests
//! and runs the next round with every response it has, so the core keeps no state
//! between rounds.
//!
//! # Sinks of request text
//!
//! The expanded URL, request header values and request body are for the sender only.
//! The needed [`Request`] list and its JSON form ([`Step::to_canonical_json`]) hold
//! secret header descriptors, not secret values. Each other sink has one builder:
//!
//! - Error messages: [`request_label`] builds every message about a request
//!   (`mds::network`, `mds::network_denied`, the redirect limit) from the module, the
//!   entry, the URL as declared and the origin, through `request_location`. The strict
//!   origin refusal of [`check_reference_origins`] uses it too, and names no reference
//!   and no value. The help of
//!   a refusal is the fixed help of its check. A value error of a response names the
//!   entry and never a key path (`DataLabel::error`), and an envelope error names the
//!   field `headers` only. The body encoder (`encode::request_body`) names the module,
//!   the entry and the field `body`, and the type of a refused value, never a value.
//! - Warnings: a step compile adds none. The pending warning of the tooling roles names
//!   the module and the entry only.
//! - `Debug`: `Request` and `CheckedUrl` show the URL as declared and the origin, a text
//!   header value shows no text, a request body shows its length only, [`Response`] and
//!   [`FetchState`] show sizes only, and a secret value and the run key show no value.
//! - Result fields: [`RemoteInput`] holds the template form, and `dependencies` holds
//!   files only.
//! - Lint JSON: the data rules read the declarations, never a response, and name the
//!   entry and the header name, never a value.
//! - JSON form messages: `wire.rs` builds every message of the state, need and network
//!   option forms. A message names a field, with a key that the host wrote wire-escaped,
//!   and shows no value, no request ID and no run key.
//! - The round driver of mds-fetch: its run cap message and the two messages of its
//!   session record (the effect request count and the answer bytes) name the limit
//!   only, and each other error that it gives comes from the core. The record keeps a
//!   recorded response for the next compile of the session only.
//! - The CLI host disk cache: an entry holds the request ID, fetch time, status,
//!   permitted response headers and body. It has no fields for the request URL,
//!   request headers or request body.
//! - The napi request class `NetRequest`: `toJSON` gives the template form, and the
//!   `url` and `headers` getters are for the sender and are not enumerable. A secret
//!   header holds its descriptor only.
//! - The napi `send`: its Promise gives the state form of the core, or rejects with a
//!   core error. Its argument and queue messages name a field or a limit only.
//! - The Python classes `Step`, `Request` and `RequestHeader`: `repr` and `str` give the
//!   template form, and a header shows its name, with the secret name and the prefix of
//!   a secret header, never a value. The `url`, `headers` and `value` getters are for a
//!   host that sends the request itself. A value of the `network` or `state` keyword that
//!   does not convert fails with fixed text that names the keyword only.
//! - The `@mdscript/mds` request object of the WASM backend: `toJSON` and the Node
//!   `inspect` hook give the template form, and `url` and `headers` are not enumerable.
//!   The package adds the same `inspect` hook to the napi `NetRequest`.
//! - The `@mdscript/mds` sender: each platform error becomes a failure kind of the state
//!   form, and no platform error text enters the state or a message.
//! - The `@mdscript/mds` round driver: its body total message names the limit only, and
//!   each other error that it gives comes from the core. It makes the run key and gives
//!   it to no sink.
//! - CLI stderr: the CLI prints the messages above.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use indexmap::IndexMap;

use super::decl::{is_sender_header, BodyTemplate, HeaderSource, RequestTemplate, Source};
use super::encode::{self, FieldLabel, Target};
use super::graph::{Graph, Node};
use super::policy::{
    HopError, Layer, NetworkPolicy, Refusal, ADDRESS_REFUSED, EFFECT_OUTSIDE_ENTRY_MODULE,
    REFERENCE_ORIGIN_REFUSED, SENDER_METHOD_REFUSED, SENDER_REFUSED,
};
use super::request::RunKey;
use super::request::{
    identity_bytes, CacheRule, HeaderValue, Method, Request, RequestHeader, RequestId, RequestParts,
};
use super::url::{self, Host, Origin};
use super::{convert, envelope, Accept, DataInput, DataLabel};
use crate::error::request_location;
use crate::evaluator::budget::{MemBudget, Part};
use crate::limits::{
    MAX_DATA_REFS_PER_ENTRY, MAX_HEADER_VALUE_BYTES, MAX_REDIRECTS, MAX_REQUESTS_PER_COMPILE,
    MAX_RESPONSE_BODY_BYTES_PER_COMPILE, MAX_RESPONSE_BYTES, MAX_RESPONSE_HEADER_BYTES,
    MAX_URL_BYTES,
};
use crate::scope::VarLayer;
use crate::value::{Value, MAX_VALUE_DEPTH};
use crate::{CompileResult, MdsError};

/// The answer of the host to one request. The core checks every cap of the answer
/// again when a step compile reads it. Its `Debug` shows the status and the sizes only.
///
/// This enum is `#[non_exhaustive]`: obtain answers from [`Response::http`] and
/// [`Response::failed`].
#[non_exhaustive]
#[derive(Clone)]
pub enum Response {
    /// An HTTP answer: the status, the headers in received order and the body.
    #[non_exhaustive]
    Http {
        status: u16,
        headers: Vec<(String, Vec<u8>)>,
        body: Vec<u8>,
    },
    /// The request got no HTTP answer.
    #[non_exhaustive]
    Failed(TransportFailure),
}

impl Response {
    /// An HTTP answer: the status, the headers in received order and the body. The
    /// sender follows no redirect: a redirect answer is given as it is.
    #[must_use]
    pub fn http(status: u16, headers: Vec<(String, Vec<u8>)>, body: Vec<u8>) -> Self {
        Self::Http {
            status,
            headers,
            body,
        }
    }

    /// A request that got no HTTP answer.
    #[must_use]
    pub fn failed(failure: TransportFailure) -> Self {
        Self::Failed(failure)
    }
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Response::Http {
                status,
                headers,
                body,
            } => f
                .debug_struct("Http")
                .field("status", status)
                .field("headers", &headers.len())
                .field("body_bytes", &body.len())
                .finish(),
            Response::Failed(failure) => f.debug_tuple("Failed").field(failure).finish(),
        }
    }
}

/// Why a request got no HTTP answer. The core gives each kind its own fixed message.
///
/// This enum is `#[non_exhaustive]`: new kinds may be added in minor releases.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportFailure {
    Timeout,
    Connect,
    Tls,
    /// An address that the name lookup gave is in a refused range: see
    /// [`NetworkPolicy::check_address`]. One such address fails the request.
    AddressRefused,
    /// The sender refused the origin before any lookup: the origin is not in the allow
    /// list of the sender ([`NetworkPolicy::check_allow_list`]).
    OriginRefused,
    /// The sender refused the method before any lookup: the method grant of the sender
    /// does not allow it ([`NetworkPolicy::check_method`]).
    MethodRefused,
    /// The body is longer than 10 MiB.
    BodyTooLarge,
    /// The status line and the headers are longer than 16 KiB.
    HeadersTooLarge,
    /// The answer is not valid HTTP.
    Protocol,
}

// The size texts of `TransportFailure::kind` name these two caps. A cap change stops the
// build until its text changes too.
const _: () = assert!(MAX_RESPONSE_BYTES == 10_485_760 && MAX_RESPONSE_HEADER_BYTES == 16_384);

impl TransportFailure {
    /// The fixed text of the failure. It never holds response text.
    fn kind(self) -> &'static str {
        match self {
            TransportFailure::Timeout => "the request timed out",
            TransportFailure::Connect => "the connection failed",
            TransportFailure::Tls => "the TLS handshake failed",
            TransportFailure::Protocol => "the response is not valid HTTP",
            TransportFailure::BodyTooLarge => "the response body exceeds 10485760 bytes",
            TransportFailure::HeadersTooLarge => "the response headers exceed 16384 bytes",
            TransportFailure::AddressRefused => ADDRESS_REFUSED.reason(),
            TransportFailure::OriginRefused => SENDER_REFUSED.reason(),
            TransportFailure::MethodRefused => SENDER_METHOD_REFUSED.reason(),
        }
    }
}

/// One URL entry that a step compile bound, in template form: the module, the entry, the
/// URL as declared and its origin. It never holds the expanded URL.
///
/// This type is `#[non_exhaustive]`: obtain values from [`CompileResult::remote_inputs`].
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq, serde::Serialize)]
pub struct RemoteInput {
    /// The project-relative label of the declaring module.
    pub module: String,
    pub entry: String,
    /// The URL as declared, with its `{{…}}` text.
    pub template: String,
    /// The origin of the URL as declared.
    pub origin: String,
    /// The ID of the final request whose answer supplies the envelope, if any.
    /// This field stays in memory and does not appear in debug or serialized output.
    #[serde(skip)]
    pub envelope_request_id: Option<RequestId>,
}

impl fmt::Debug for RemoteInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteInput")
            .field("module", &self.module)
            .field("entry", &self.entry)
            .field("template", &self.template)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

/// The network grant of one run of step compiles: the policy and the per-run key.
///
/// This type is `#[non_exhaustive]`: obtain values from [`FetchContext::new`].
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct FetchContext {
    policy: Arc<NetworkPolicy>,
    key: Arc<RunKey>,
}

impl FetchContext {
    #[must_use]
    pub fn new(policy: NetworkPolicy, key: RunKey) -> Self {
        Self {
            policy: Arc::new(policy),
            key: Arc::new(key),
        }
    }

    /// The policy, for the address check of a sender.
    #[must_use]
    pub fn policy(&self) -> &NetworkPolicy {
        &self.policy
    }

    /// The network state of one step compile with the responses of `state`.
    pub(crate) fn start(&self, state: &FetchState) -> StepCtx {
        StepCtx::new(
            Arc::clone(&self.policy),
            Arc::clone(&self.key),
            Arc::clone(&state.responses),
        )
    }
}

/// The responses that a host has for the requests of a step compile, keyed by request
/// ID. It holds responses only: each step compile derives every request again and runs
/// every check again. The raw bodies of its responses, of every status, are at most
/// 200 MiB in total. Its `Debug` shows the response count and the body bytes only.
///
/// This type is `#[non_exhaustive]`: obtain values from [`FetchState::new`].
#[non_exhaustive]
#[derive(Clone, Default)]
pub struct FetchState {
    responses: Arc<IndexMap<RequestId, Response>>,
    /// The raw body bytes of the responses, every status counted. At most
    /// `MAX_RESPONSE_BODY_BYTES_PER_COMPILE`.
    body_bytes: usize,
}

impl FetchState {
    /// The start state, with no response.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The state with the response to the request `id` added. A second response for one
    /// ID fails with `mds::invalid_options`. A response past the request cap of a compile
    /// (64) fails with `mds::resource_limit`, and so does a body that takes the raw body
    /// bytes of the state past 200 MiB ([`MdsError::response_bodies_exceeded`]). Every
    /// body counts, of every status: a redirect body and an error body too.
    #[must_use = "a response can be refused"]
    pub fn with_response(mut self, id: RequestId, response: Response) -> Result<Self, MdsError> {
        if self.responses.contains_key(&id) {
            return Err(MdsError::invalid_options(
                "the fetch state already holds a response for this request",
            ));
        }
        if self.responses.len() >= MAX_REQUESTS_PER_COMPILE {
            return Err(MdsError::resource_limit(format!(
                "too many responses in the fetch state (max {MAX_REQUESTS_PER_COMPILE})"
            )));
        }
        let body = match &response {
            Response::Http { body, .. } => body.len(),
            Response::Failed(_) => 0,
        };
        let Some(total @ ..=MAX_RESPONSE_BODY_BYTES_PER_COMPILE) =
            self.body_bytes.checked_add(body)
        else {
            return Err(MdsError::response_bodies_exceeded());
        };
        Arc::make_mut(&mut self.responses).insert(id, response);
        self.body_bytes = total;
        Ok(self)
    }

    /// The response that the host added for `id`, if present.
    #[must_use]
    pub fn response(&self, id: RequestId) -> Option<&Response> {
        self.responses.get(&id)
    }

    /// The raw body bytes that the state can still take, of the 200 MiB total. A host
    /// caps its body reads with it: a host that sends in parallel gives each send a share,
    /// so the bodies in flight can not pass the total.
    #[must_use]
    pub fn body_bytes_left(&self) -> usize {
        MAX_RESPONSE_BODY_BYTES_PER_COMPILE.saturating_sub(self.body_bytes)
    }

    /// The number of responses.
    #[must_use]
    pub fn len(&self) -> usize {
        self.responses.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.responses.is_empty()
    }

    /// Each request ID and its response, for the JSON form of the state.
    pub(crate) fn responses(&self) -> impl Iterator<Item = (&RequestId, &Response)> {
        self.responses.iter()
    }
}

impl fmt::Debug for FetchState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FetchState")
            .field("responses", &self.responses.len())
            .field("body_bytes", &self.body_bytes)
            .finish()
    }
}

/// The result of one step compile.
///
/// This enum is `#[non_exhaustive]`: new variants may be added in minor releases.
#[non_exhaustive]
#[derive(Debug)]
pub enum Step {
    /// Every URL entry is bound and the compile is complete.
    Done(Box<CompileResult>),
    /// The host sends these requests, adds each response to the [`FetchState`] and runs
    /// the next step.
    Need(Vec<Request>),
}

/// The network state of one step compile.
pub(crate) struct StepCtx {
    /// The engine that binds a URL entry. A compile reaches the engine through this
    /// pointer only, and only [`StepCtx::new`] sets it. So a build that calls no step
    /// entry point keeps none of the engine code. The WASM build calls one
    /// (`compileStep`), so it keeps the engine.
    bind: BindFn,
    policy: Arc<NetworkPolicy>,
    key: Arc<RunKey>,
    responses: Arc<IndexMap<RequestId, Response>>,
    /// The requests with no response yet, in derive order, each one once.
    needed: IndexMap<RequestId, Request>,
    /// The IDs of the responses that this compile used.
    consumed: HashSet<RequestId>,
    /// The final binding for each request of a bound chain. The envelope flag stays in
    /// the key because one request can bind a body and an envelope of different shapes.
    memo: HashMap<(RequestId, bool), MemoValue>,
    remote: Vec<RemoteInput>,
}

#[derive(Clone)]
struct MemoValue {
    value: Arc<Value>,
    envelope_request_id: Option<RequestId>,
}

/// The result of a step compile.
#[derive(Debug)]
pub(crate) enum Outcome {
    /// Every URL entry is bound.
    Done(Vec<RemoteInput>),
    /// The host must send these requests and run the next round.
    Need(Vec<Request>),
}

impl StepCtx {
    /// The only place that sets the engine pointer. Code outside `data` reaches it
    /// through [`FetchContext::start`].
    pub(super) fn new(
        policy: Arc<NetworkPolicy>,
        key: Arc<RunKey>,
        responses: Arc<IndexMap<RequestId, Response>>,
    ) -> Self {
        Self {
            bind: bind_with_engine,
            policy,
            key,
            responses,
            needed: IndexMap::new(),
            consumed: HashSet::new(),
            memo: HashMap::new(),
            remote: Vec::new(),
        }
    }

    /// The network policy of the compile, for the checks that read the declarations only.
    pub(crate) fn policy(&self) -> &NetworkPolicy {
        &self.policy
    }

    /// The outcome of a compile that ended with `pending` data. A response that the
    /// compile did not use fails, so a host cannot give a value for a request that the
    /// core did not derive.
    ///
    /// The effect requests (the methods of [`Method::is_effect`]) are a sub-level: when
    /// the compile needs any other request, the outcome holds those only, in derive order,
    /// and the effect requests stay pending. Else it holds the effect requests in derive
    /// order. So the host sends an effect request only in a round with no other request,
    /// and a failed answer of an earlier round fails the compile before the effect request
    /// goes out. Each round still needs at least one new request, so the round bound of a
    /// compile stays `MAX_REQUESTS_PER_COMPILE` plus one.
    pub(crate) fn finish(self, pending: bool) -> Result<Outcome, MdsError> {
        if self.responses.keys().any(|id| !self.consumed.contains(id)) {
            return Err(MdsError::invalid_options(
                "the fetch state holds a response that this compile did not request",
            ));
        }
        match (pending, self.needed.is_empty()) {
            (false, true) => Ok(Outcome::Done(self.remote)),
            (true, false) => {
                let (effects, others): (Vec<Request>, Vec<Request>) = self
                    .needed
                    .into_values()
                    .partition(|request| request.method().is_effect());
                Ok(Outcome::Need(if others.is_empty() {
                    effects
                } else {
                    others
                }))
            }
            // Pending data with no request, or a request with no pending entry.
            _ => Err(MdsError::internal()),
        }
    }

    /// The requests that the compile needs so far, in derive order.
    #[cfg(test)]
    pub(crate) fn needed(&self) -> impl Iterator<Item = &Request> {
        self.needed.values()
    }
}

impl StepCtx {
    /// Count one new request ID against `MAX_REQUESTS_PER_COMPILE`, before it is added.
    fn count_new(&self) -> Result<(), MdsError> {
        if self.consumed.len() + self.needed.len() >= MAX_REQUESTS_PER_COMPILE {
            return Err(MdsError::resource_limit(format!(
                "too many requests (max {MAX_REQUESTS_PER_COMPILE} per compile)"
            )));
        }
        Ok(())
    }
}

/// The scope that the references of one entry read, and the facts of its module.
pub(crate) struct EntryScope<'s> {
    pub(crate) runtime: &'s VarLayer,
    /// The frontmatter variables and the entries that are already bound.
    pub(crate) vars: &'s VarLayer,
    /// The entries of this scope that are pending.
    pub(crate) pending: &'s HashSet<String>,
    /// The entry belongs to the module that the compile starts from.
    pub(crate) entry_module: bool,
}

impl<'s> EntryScope<'s> {
    /// The value of a reference path: the root from the runtime layer, else from the
    /// module variables, then each field.
    fn value(&self, path: &str) -> Option<&'s Value> {
        let mut segments = path.split('.');
        let root = segments.next()?;
        let mut value = self.runtime.value(root).or_else(|| self.vars.value(root))?;
        for segment in segments {
            let Value::Object(fields) = value else {
                return None;
            };
            value = fields.get(segment)?;
        }
        Some(value)
    }
}

/// What one URL entry binds.
#[derive(Debug)]
pub(crate) enum Bound {
    Value(Arc<Value>),
    /// The entry waits for a response, of its own request or of an entry it references.
    Pending,
}

/// The message site of one request of a URL entry: the module, the entry, the URL as
/// declared and the origin of the request.
pub(crate) struct RequestLabel<'a> {
    module: &'a str,
    entry: &'a str,
    template: &'a str,
    /// The origin of the request that the message is about.
    origin: String,
    /// The origin of the URL as declared.
    declared: &'a Origin,
}

/// The message site of a request to `origin` for the URL entry of `node`. Every message
/// about a URL entry request is built from it.
fn request_label<'a>(
    node: Node<'a>,
    template: &'a RequestTemplate,
    origin: &'a Origin,
) -> RequestLabel<'a> {
    RequestLabel {
        module: node.module,
        entry: &node.entry.name,
        template: &template.url,
        origin: origin.to_string(),
        declared: origin,
    }
}

impl RequestLabel<'_> {
    fn refused(&self, refusal: Refusal, secret: Option<&str>) -> MdsError {
        MdsError::refused_request(
            self.module,
            self.entry,
            self.template,
            &self.origin,
            refusal,
            secret,
        )
    }

    fn network(&self, kind: &str) -> MdsError {
        MdsError::network(self.module, self.entry, self.template, &self.origin, kind)
    }

    fn limit(&self, what: &str) -> MdsError {
        MdsError::resource_limit(format!(
            "{}: {what}",
            request_location(self.module, self.entry, self.template, &self.origin)
        ))
    }
}

/// Bind the URL entry of `node` from the responses of `ctx`, or add its request to the
/// needed list. `admit_bytes` counts the body bytes of a response against the data byte
/// cap of the compile. A request that fails a check never enters the needed list.
pub(crate) fn bind_url_entry(
    node: Node<'_>,
    template: &RequestTemplate,
    scope: &EntryScope<'_>,
    ctx: &mut StepCtx,
    mem: &mut MemBudget,
    mut admit_bytes: impl FnMut(usize) -> Result<(), MdsError>,
) -> Result<Bound, MdsError> {
    let bind = ctx.bind;
    bind(node, template, scope, ctx, mem, &mut admit_bytes)
}

/// The type of [`StepCtx::bind`].
type BindFn = fn(
    Node<'_>,
    &RequestTemplate,
    &EntryScope<'_>,
    &mut StepCtx,
    &mut MemBudget,
    &mut dyn FnMut(usize) -> Result<(), MdsError>,
) -> Result<Bound, MdsError>;

/// The body of [`bind_url_entry`], through [`StepCtx::bind`].
fn bind_with_engine(
    node: Node<'_>,
    template: &RequestTemplate,
    scope: &EntryScope<'_>,
    ctx: &mut StepCtx,
    mem: &mut MemBudget,
    admit_bytes: &mut dyn FnMut(usize) -> Result<(), MdsError>,
) -> Result<Bound, MdsError> {
    let mark = mem.mark();
    let bound = derive(node, template, scope, ctx, mem, admit_bytes);
    mem.release_to(mark);
    bound
}

/// The rules of a URL entry of `node` when the entry is not in the module that the
/// compile starts from. Every compile runs this on every URL entry, replayed or not, so
/// replay cannot lift a rule. A secret header fails with `mds::data` first. Then an
/// effect method fails with `mds::network_denied` at the method check: only the entry
/// module can send a request that a server can act on.
pub(crate) fn check_entry_module_rules(
    node: Node<'_>,
    template: &RequestTemplate,
    entry_module: bool,
    mem: &mut MemBudget,
) -> Result<(), MdsError> {
    if entry_module {
        return Ok(());
    }
    if template.sends_secret() {
        return Err(MdsError::data(
            node.module,
            Some(&node.entry.name),
            Some("headers"),
            "a secret header is allowed in the entry module only",
            None,
        ));
    }
    if template.method.is_effect() {
        let literal = literal_origin(&template.url, mem)?;
        mem.charge(Part::Temp, Some(origin_text_bytes(&literal)))?;
        return Err(
            request_label(node, template, &literal).refused(EFFECT_OUTSIDE_ENTRY_MODULE, None)
        );
    }
    Ok(())
}

/// The strict origin rule of the URL entry of `node` in `graph`. With the strict origin
/// option of `policy`, a request with a secret header or an effect method fails with
/// `mds::network_denied` at the reference origin check when a reference root is a value
/// of the runtime layer (a replayed entry too) or a URL entry whose literal origin is
/// not the literal origin of this entry. A frontmatter value and local data pass. Only
/// direct references count. The rule reads the declarations and the runtime layer only,
/// so a step compile runs it on every URL entry, replayed or not, before any read or
/// send.
pub(crate) fn check_reference_origins(
    node: Node<'_>,
    template: &RequestTemplate,
    graph: &Graph<'_>,
    runtime: &VarLayer,
    policy: &NetworkPolicy,
    mem: &mut MemBudget,
) -> Result<(), MdsError> {
    if !policy.strict_origins() || !(template.sends_secret() || template.method.is_effect()) {
        return Ok(());
    }
    // The declaration parser keeps at most this many references.
    if template.refs.len() > MAX_DATA_REFS_PER_ENTRY {
        return Err(MdsError::internal());
    }
    let mark = mem.mark();
    let checked = reference_origins(node, template, graph, runtime, mem);
    mem.release_to(mark);
    checked
}

/// The body of [`check_reference_origins`], with its temporary bytes released by the
/// caller.
fn reference_origins(
    node: Node<'_>,
    template: &RequestTemplate,
    graph: &Graph<'_>,
    runtime: &VarLayer,
    mem: &mut MemBudget,
) -> Result<(), MdsError> {
    let literal = literal_origin(&template.url, mem)?;
    for path in &template.refs {
        let root = path.split_once('.').map_or(path.as_str(), |(root, _)| root);
        let refused = runtime.value(root).is_some()
            || match graph.nodes().find(|other| other.entry.name == root) {
                Some(other) => match &other.entry.source {
                    Source::Url(other) => literal_origin(&other.url, mem)? != literal,
                    Source::File(_) => false,
                    // The graph must already have refused this reference.
                    Source::Collection { .. } => true,
                },
                None => false,
            };
        if refused {
            mem.charge(Part::Temp, Some(origin_text_bytes(&literal)))?;
            return Err(
                request_label(node, template, &literal).refused(REFERENCE_ORIGIN_REFUSED, None)
            );
        }
    }
    Ok(())
}

fn derive(
    node: Node<'_>,
    template: &RequestTemplate,
    scope: &EntryScope<'_>,
    ctx: &mut StepCtx,
    mem: &mut MemBudget,
    admit_bytes: impl FnMut(usize) -> Result<(), MdsError>,
) -> Result<Bound, MdsError> {
    let module = node.module;
    let entry = node.entry.name.as_str();
    check_entry_module_rules(node, template, scope.entry_module, mem)?;
    if let Some(header) = template
        .headers
        .iter()
        .find(|header| is_sender_header(&header.name))
    {
        return Err(MdsError::data(
            module,
            Some(entry),
            Some(&header.name),
            "a request cannot set this header",
            None,
        ));
    }
    let literal = literal_origin(&template.url, mem)?;
    mem.charge(Part::Temp, Some(origin_text_bytes(&literal)))?;
    let label = request_label(node, template, &literal);
    let method = template.method;
    ctx.policy
        .check_method(method)
        .map_err(|refusal| label.refused(refusal, None))?;
    let blocked = template.refs.iter().any(|path| {
        let root = path.split_once('.').map_or(path.as_str(), |(root, _)| root);
        scope.pending.contains(root)
    });
    if blocked {
        return Ok(Bound::Pending);
    }

    let url_field = FieldLabel {
        module,
        entry,
        field: "url",
    };
    // The writer can grow its buffer to twice the cap before the cap check refuses.
    mem.charge(Part::Temp, Some(2 * MAX_URL_BYTES))?;
    let text = encode::expand(&template.url, Target::Url, url_field, &mut |path| {
        reference(scope, url_field, path)
    })?;
    mem.charge(Part::Temp, Some(text.len()))?;
    let url = url::parse_absolute(&text)
        .map_err(|refusal| label.refused(Refusal::new(Layer::UrlParser, refusal.reason()), None))?;
    if url.origin() != literal {
        return Err(label.refused(
            Refusal::new(Layer::UrlParser, "the expanded URL has another origin"),
            None,
        ));
    }
    ctx.policy
        .check_origin(&literal, scope.entry_module)
        .map_err(|refusal| label.refused(refusal, None))?;
    let mut headers = request_headers(template, scope, &label, &ctx.policy, mem)?;
    let body = match &template.body {
        Some(body) => {
            let field = FieldLabel {
                module,
                entry,
                field: "body",
            };
            let bytes =
                encode::request_body(body, field, mem, &mut |path| reference(scope, field, path))?;
            add_content_type(&mut headers, body, mem)?;
            Some(bytes)
        }
        None => None,
    };
    let parts = RequestParts {
        method,
        url,
        accept: template.accept,
        headers,
        body,
    };
    let first = new_request(parts, ctx, mem, &label)?;
    let cache = if method.is_effect() || template.sends_secret() {
        CacheRule::Off
    } else {
        template.cache
    };
    let shape = Shape {
        accept: template.accept,
        envelope: template.envelope,
    };
    follow(
        first.with_cache(cache),
        shape,
        node,
        label,
        ctx,
        mem,
        admit_bytes,
    )
}

/// The headers of the first request of a URL entry, in declaration order: each text
/// header expanded through the header encoder, and each secret header bound to the
/// declared origin and bounded by `MAX_HEADER_VALUE_BYTES`, as a descriptor only.
fn request_headers(
    template: &RequestTemplate,
    scope: &EntryScope<'_>,
    label: &RequestLabel<'_>,
    policy: &NetworkPolicy,
    mem: &mut MemBudget,
) -> Result<Vec<RequestHeader>, MdsError> {
    mem.charge(
        Part::Temp,
        template
            .headers
            .len()
            .checked_mul(size_of::<RequestHeader>()),
    )?;
    let mut headers = Vec::with_capacity(template.headers.len());
    for header in &template.headers {
        let field = FieldLabel {
            module: label.module,
            entry: label.entry,
            field: &header.name,
        };
        let value = match &header.value {
            HeaderSource::Text(text) => {
                mem.charge(Part::Temp, Some(2 * MAX_HEADER_VALUE_BYTES))?;
                HeaderValue::Text(encode::expand(text, Target::Header, field, &mut |path| {
                    reference(scope, field, path)
                })?)
            }
            HeaderSource::Secret { name, prefix } => {
                let secret = policy
                    .bind_secret(name, label.declared)
                    .map_err(|refusal| label.refused(refusal, Some(name)))?;
                if prefix.len() + secret.expose_for_send().len() > MAX_HEADER_VALUE_BYTES {
                    return Err(field.limit("header value", MAX_HEADER_VALUE_BYTES));
                }
                mem.charge(Part::Temp, name.len().checked_add(prefix.len()))?;
                HeaderValue::Secret {
                    name: name.clone(),
                    prefix: prefix.clone(),
                }
            }
        };
        mem.charge(Part::Temp, Some(header.name.len()))?;
        headers.push(RequestHeader::new(header.name.clone(), value));
    }
    Ok(headers)
}

/// Add the `content-type` of `body` when the declaration names none: JSON for a mapping
/// body and UTF-8 text for a string body. The header is a text header of the identity,
/// so every sender sends the same header and none adds its own.
fn add_content_type(
    headers: &mut Vec<RequestHeader>,
    body: &BodyTemplate,
    mem: &mut MemBudget,
) -> Result<(), MdsError> {
    if headers
        .iter()
        .any(|header| header.name().eq_ignore_ascii_case("content-type"))
    {
        return Ok(());
    }
    let value = match body {
        BodyTemplate::Json(_) => "application/json",
        BodyTemplate::Text(_) => "text/plain; charset=utf-8",
    };
    let header = RequestHeader::new("content-type".to_owned(), HeaderValue::Text(value.into()));
    mem.charge(Part::Temp, header_bytes(&header))?;
    headers.push(header);
    Ok(())
}

/// The value form of a URL entry: the body format and the envelope flag.
#[derive(Clone, Copy)]
struct Shape {
    accept: Accept,
    envelope: bool,
}

/// The value of the reference `path` of a template field. A path that names no value
/// fails: a request never sends a guessed text.
fn reference<'s>(
    scope: &EntryScope<'s>,
    field: FieldLabel<'_>,
    path: &str,
) -> Result<&'s Value, MdsError> {
    scope.value(path).ok_or_else(|| {
        MdsError::data(
            field.module,
            Some(field.entry),
            Some(field.field),
            &format!(
                "the reference \"{}\" names no value",
                crate::sanitize_control_chars_wire(path)
            ),
            None,
        )
    })
}

/// Follow the redirect chain of `request` through the responses of `ctx`, at most
/// `MAX_REDIRECTS` hops. Each hop is a new request with its own ID and checks. With the
/// envelope, the final answer binds as `{status, headers, body}` for any status from
/// 200 to 599; without it, a status that is not 2xx fails.
///
/// An effect request follows no redirect: the server already acted on it, so the core
/// never starts a second request for it. Its redirect answer binds as the envelope, or
/// fails as a status that is not 2xx.
fn follow(
    mut request: Request,
    shape: Shape,
    node: Node<'_>,
    mut label: RequestLabel<'_>,
    ctx: &mut StepCtx,
    mem: &mut MemBudget,
    mut admit_bytes: impl FnMut(usize) -> Result<(), MdsError>,
) -> Result<Bound, MdsError> {
    let responses = Arc::clone(&ctx.responses);
    let mut chain = [None; MAX_REDIRECTS + 1];
    for hop in 0..=MAX_REDIRECTS {
        let id = request.id();
        chain[hop] = Some(id);
        if let Some(value) = ctx.memo.get(&(id, shape.envelope)) {
            return bind_value(value.clone(), &chain[..=hop], node, &label, ctx, mem);
        }
        if let Some(needed) = ctx.needed.get_mut(&id) {
            needed.merge_cache(request.cache());
            return Ok(Bound::Pending);
        }
        let Some(response) = responses.get(&id) else {
            ctx.count_new()?;
            mem.charge(Part::Buffers, retained_bytes(&request))?;
            ctx.needed.insert(id, request);
            return Ok(Bound::Pending);
        };
        if !ctx.consumed.contains(&id) {
            ctx.count_new()?;
            mem.charge(Part::Buffers, Some(2 * size_of::<RequestId>()))?;
            ctx.consumed.insert(id);
        }
        let (status, headers, body) = match response {
            Response::Failed(TransportFailure::AddressRefused) => {
                return Err(label.refused(ADDRESS_REFUSED, None));
            }
            Response::Failed(TransportFailure::OriginRefused) => {
                return Err(label.refused(SENDER_REFUSED, None));
            }
            Response::Failed(TransportFailure::MethodRefused) => {
                return Err(label.refused(SENDER_METHOD_REFUSED, None));
            }
            Response::Failed(failure) => return Err(label.network(failure.kind())),
            Response::Http {
                status,
                headers,
                body,
            } => (*status, headers, body),
        };
        let header_bytes = headers.iter().try_fold(0usize, |sum, (name, value)| {
            sum.checked_add(name.len())?.checked_add(value.len() + 4)
        });
        if header_bytes.is_none_or(|bytes| bytes > MAX_RESPONSE_HEADER_BYTES) {
            return Err(label.network(TransportFailure::HeadersTooLarge.kind()));
        }
        // The body cap applies to every status, a redirect answer too.
        if u64::try_from(body.len()).map_or(true, |len| len > MAX_RESPONSE_BYTES) {
            return Err(label.network(TransportFailure::BodyTooLarge.kind()));
        }
        let bound = match status {
            301 | 302 | 303 | 307 | 308 if !request.method().is_effect() => {
                let next = redirect(&request, shape.accept, headers, hop, &label, ctx, mem)?;
                let origin = next.url().origin();
                mem.charge(Part::Temp, Some(origin_text_bytes(&origin)))?;
                label.origin = origin.to_string();
                request = next;
                continue;
            }
            200..=299 => true,
            300..=599 => shape.envelope,
            _ => false,
        };
        if !bound {
            return Err(label.network(&format!("the server answered with HTTP status {status}")));
        }
        let data = DataLabel {
            module: node.module,
            entry: &node.entry.name,
            input: DataInput::Response,
        };
        // A HEAD answer has no body, so its envelope holds `body: null`.
        let value = if request.method() == Method::Head {
            Value::Null
        } else {
            admit_bytes(body.len())?;
            convert(body, shape.accept, data, mem)?
        };
        let value = if shape.envelope {
            envelope::envelope(status, headers, value, data, mem)?
        } else {
            value
        };
        if let Some(secret) = scan_secrets(&value, &ctx.policy)? {
            return Err(label.refused(response_check(), Some(secret)));
        }
        mem.charge(
            Part::Buffers,
            Some(size_of::<Value>() + 2 * size_of::<usize>()),
        )?;
        let binding = MemoValue {
            value: Arc::new(value),
            envelope_request_id: shape.envelope.then_some(id),
        };
        return bind_value(binding, &chain[..=hop], node, &label, ctx, mem);
    }
    // The hop check refuses the hop past `MAX_REDIRECTS`, so the loop always returns.
    Err(MdsError::internal())
}

/// The next request of a redirect response to `request`, after the location, the hop
/// and the header checks.
fn redirect(
    request: &Request,
    accept: Accept,
    headers: &[(String, Vec<u8>)],
    hop: usize,
    label: &RequestLabel<'_>,
    ctx: &StepCtx,
    mem: &mut MemBudget,
) -> Result<Request, MdsError> {
    let mut locations = headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("location"));
    let (Some((_, location)), None) = (locations.next(), locations.next()) else {
        return Err(label.refused(
            Refusal::new(
                Layer::RedirectCheck,
                "a redirect needs exactly one location header",
            ),
            None,
        ));
    };
    let Ok(location) = std::str::from_utf8(location) else {
        return Err(label.refused(
            Refusal::new(
                Layer::UrlParser,
                "URL can contain only visible ASCII characters",
            ),
            None,
        ));
    };
    if let Some(secret) = find_secret(location, &ctx.policy) {
        return Err(label.refused(response_check(), Some(secret)));
    }
    mem.charge(
        Part::Temp,
        location
            .len()
            .checked_add(origin_text_bytes(&request.url().origin()))
            .and_then(|bytes| bytes.checked_mul(2)),
    )?;
    let next = url::parse_location(request.url(), location)
        .map_err(|refusal| label.refused(Refusal::new(Layer::UrlParser, refusal.reason()), None))?;
    let rule = ctx
        .policy
        .check_hop(request.url(), &next, hop + 1)
        .map_err(|error| match error {
            HopError::TooMany => label.limit(&format!(
                "too many redirects (max {MAX_REDIRECTS} per entry)"
            )),
            HopError::Refused(refusal) => label.refused(refusal, None),
        })?;
    let mut kept = Vec::with_capacity(request.headers().len());
    for header in request.headers() {
        let secret = matches!(header.value(), HeaderValue::Secret { .. });
        if rule.keeps_header(header.name(), secret) {
            mem.charge(Part::Temp, header_bytes(header))?;
            kept.push(header.clone());
        }
    }
    // Only a GET or HEAD request follows a redirect, and neither has a body.
    let parts = RequestParts {
        method: request.method(),
        url: next,
        accept,
        headers: kept,
        body: None,
    };
    new_request(parts, ctx, mem, label)
}

/// Build a request after a charge of the bound of its identity text.
fn new_request(
    parts: RequestParts,
    ctx: &StepCtx,
    mem: &mut MemBudget,
    label: &RequestLabel<'_>,
) -> Result<Request, MdsError> {
    mem.charge(Part::Temp, identity_bytes(&parts.url, &parts.headers))?;
    mem.charge(Part::Temp, Some(label.template.len()))?;
    Request::new(parts, label.template, &ctx.key, &ctx.policy)
        .map_err(|refusal| label.refused(refusal, None))
}

/// Bind `value` for the entry of `node`: keep it for each request ID of the chain and
/// add the remote input of the entry.
fn bind_value(
    binding: MemoValue,
    chain: &[Option<RequestId>],
    node: Node<'_>,
    label: &RequestLabel<'_>,
    ctx: &mut StepCtx,
    mem: &mut MemBudget,
) -> Result<Bound, MdsError> {
    let envelope = binding.envelope_request_id.is_some();
    for id in chain.iter().flatten() {
        if let Entry::Vacant(slot) = ctx.memo.entry((*id, envelope)) {
            mem.charge(
                Part::Buffers,
                Some(2 * size_of::<((RequestId, bool), MemoValue, usize)>()),
            )?;
            slot.insert(binding.clone());
        }
    }
    let template = label.template;
    mem.charge(Part::Temp, Some(origin_text_bytes(label.declared)))?;
    let origin = label.declared.to_string();
    let bytes = node
        .module
        .len()
        .checked_add(node.entry.name.len())
        .and_then(|sum| sum.checked_add(template.len()))
        .and_then(|sum| sum.checked_add(origin.len()))
        .and_then(|sum| sum.checked_add(2 * size_of::<RemoteInput>()));
    mem.charge(Part::Buffers, bytes)?;
    ctx.remote.push(RemoteInput {
        module: node.module.to_owned(),
        entry: node.entry.name.clone(),
        template: template.to_owned(),
        origin,
        envelope_request_id: binding.envelope_request_id,
    });
    Ok(Bound::Value(binding.value))
}

/// The name of the first host secret whose value is in `value`, in a string or in an
/// object key, as an exact byte match. A changed form of the value (base64, percent
/// encoding, a split over two strings) is not found. The walk is bounded by
/// `MAX_VALUE_DEPTH`; a deeper value fails closed.
fn scan_secrets<'p>(value: &Value, policy: &'p NetworkPolicy) -> Result<Option<&'p str>, MdsError> {
    fn walk<'p>(
        value: &Value,
        policy: &'p NetworkPolicy,
        depth: usize,
    ) -> Result<Option<&'p str>, MdsError> {
        if depth > MAX_VALUE_DEPTH {
            return Err(MdsError::internal());
        }
        match value {
            Value::String(text) => Ok(find_secret(text, policy)),
            Value::Array(items) => {
                for item in items {
                    if let Some(name) = walk(item, policy, depth + 1)? {
                        return Ok(Some(name));
                    }
                }
                Ok(None)
            }
            Value::Object(fields) => {
                for (key, item) in fields {
                    if let Some(name) = find_secret(key, policy) {
                        return Ok(Some(name));
                    }
                    if let Some(name) = walk(item, policy, depth + 1)? {
                        return Ok(Some(name));
                    }
                }
                Ok(None)
            }
            Value::Number(_) | Value::Boolean(_) | Value::Null => Ok(None),
        }
    }
    walk(value, policy, 0)
}

/// The name of the first host secret whose value is in `text`, as an exact byte match.
fn find_secret<'p>(text: &str, policy: &'p NetworkPolicy) -> Option<&'p str> {
    policy.secret_name_in(text)
}

fn response_check() -> Refusal {
    Refusal::new(
        Layer::ResponseCheck,
        "the response holds the value of a host secret",
    )
}

/// The origin of the literal URL of a template: the declaration parser keeps the
/// authority literal, so a failure here is an internal error. The lint facts read the
/// origin of each URL entry with it too.
pub(crate) fn literal_origin(template: &str, mem: &mut MemBudget) -> Result<Origin, MdsError> {
    let scheme = if template.starts_with("https://") {
        "https://".len()
    } else if template.starts_with("http://") {
        "http://".len()
    } else {
        return Err(MdsError::internal());
    };
    let end = template[scheme..]
        .find(['/', '?'])
        .map_or(template.len(), |index| scheme + index);
    mem.charge(Part::Temp, Some(end + 1))?;
    url::parse_absolute(&template[..end])
        .map(|url| url.origin())
        .map_err(|_| MdsError::internal())
}

/// An upper bound of the text of `origin`: the scheme, the host and a port.
fn origin_text_bytes(origin: &Origin) -> usize {
    let host = match &origin.host {
        Host::Name(name) => name.len(),
        Host::V4(_) | Host::V6(_) => 47,
    };
    host + "https://:65535".len()
}

/// An upper bound of the bytes of one header.
fn header_bytes(header: &RequestHeader) -> Option<usize> {
    let value = match header.value() {
        HeaderValue::Text(text) => text.len(),
        HeaderValue::Secret { name, prefix } => name.len().checked_add(prefix.len())?,
    };
    header
        .name()
        .len()
        .checked_add(value)?
        .checked_add(size_of::<RequestHeader>())
}

/// An upper bound of the bytes that a request in the needed list holds.
fn retained_bytes(request: &Request) -> Option<usize> {
    let url = request.url();
    let host = match &url.host {
        Host::Name(name) => name.len(),
        Host::V4(_) | Host::V6(_) => 0,
    };
    let mut bytes = host
        .checked_add(url.path().len())?
        .checked_add(request.template().len())?
        .checked_add(url.query().map_or(0, str::len))?
        .checked_add(request.body().map_or(0, <[u8]>::len))?
        .checked_add(2 * size_of::<(RequestId, Request, usize)>())?;
    for header in request.headers() {
        bytes = bytes.checked_add(header_bytes(header)?)?;
    }
    Some(bytes)
}
