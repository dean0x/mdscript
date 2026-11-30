//! The sender: one ureq agent per request with a fixed configuration.
//!
//! Each request gets its own agent, resolver and connection pool, so no connection or
//! address stays from an earlier request. The agent has no proxy, and its connector
//! chain is TCP then rustls only: no proxy connector is in the chain.

use std::fmt;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mds::{
    HeaderValue, Method, NetworkPolicy, Origin, Request, Response, TransportFailure,
    MAX_RESPONSE_BYTES, MAX_RESPONSE_HEADER_BYTES, REQUEST_TIMEOUT, USER_AGENT,
};
use rustls::pki_types::CertificateDer;
use ureq::config::Config;
use ureq::http::Uri;
use ureq::tls::TlsConfig;
use ureq::typestate::WithoutBody;
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, NextTimeout, RustlsConnector, TcpConnector, Transport,
};
use ureq::{Agent, Body, RequestBuilder};

use crate::resolve::{AddressRefused, CheckedResolver, Lookup, SystemLookup, Target};
use crate::tls::client_config;
use crate::SetupError;

/// The `Accept` of every request: the data formats that the core reads.
const ACCEPT: &str = "application/json, application/yaml, text/plain";
/// The `Accept-Encoding` of every request. The sender decodes no content coding, so the
/// body cap counts the bytes that the core reads.
const ACCEPT_ENCODING: &str = "identity";

/// The delivery state of one request. It starts clear and is set at the first
/// attempt to write the request. Clones share the same state.
#[derive(Clone, Debug, Default)]
pub struct Delivery(Arc<AtomicBool>);

impl Delivery {
    /// True if the request may have reached the server, even if no answer came back.
    #[must_use]
    pub fn may_have_sent(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The sender of the requests of step compiles.
///
/// It checks the origin of each request with [`NetworkPolicy::check_allow_list`] and its
/// method with [`NetworkPolicy::check_method`] before the name lookup, sends the body
/// that the core built, follows no redirect, uses no proxy, checks every address of a
/// lookup with [`NetworkPolicy::check_address`] before it connects, keeps the certificate
/// check on, reads at most the body cap plus one byte and binds each request with a
/// deadline.
///
/// This type is `#[non_exhaustive]`: obtain values from [`Fetcher::new`].
#[non_exhaustive]
#[derive(Clone)]
pub struct Fetcher {
    policy: Arc<NetworkPolicy>,
    tls: TlsConfig,
    lookup: Arc<dyn Lookup>,
    deadline: Duration,
    body_cap: u64,
}

impl fmt::Debug for Fetcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fetcher")
            .field("deadline", &self.deadline)
            .field("body_cap", &self.body_cap)
            .finish_non_exhaustive()
    }
}

impl Fetcher {
    /// A sender for the requests of step compiles. `host_roots` join the Mozilla roots;
    /// no root comes from the environment or the system.
    ///
    /// The sender checks the allow list and the method grant of `policy` again for each
    /// request, before the name lookup and the connection, so a sender with a narrower
    /// policy than the [`mds::FetchContext`] of the step compiles sends nothing that its
    /// own policy refuses: a refused origin gets [`TransportFailure::OriginRefused`], and
    /// a refused method ([`NetworkPolicy::check_method`], the repeated-build check too)
    /// gets [`TransportFailure::MethodRefused`]. The sender also uses `policy` for the
    /// address check and to bind the secret headers.
    ///
    /// # Errors
    ///
    /// [`SetupError::Root`] when a host root is not a valid trust anchor.
    pub fn new(
        policy: Arc<NetworkPolicy>,
        host_roots: &[CertificateDer<'_>],
    ) -> Result<Self, SetupError> {
        Ok(Self {
            policy,
            tls: client_config(host_roots)?,
            lookup: Arc::new(SystemLookup::new()),
            deadline: REQUEST_TIMEOUT,
            body_cap: MAX_RESPONSE_BYTES,
        })
    }

    /// The sender with `lookup` for host names.
    #[must_use]
    pub fn with_lookup(self, lookup: impl Lookup + 'static) -> Self {
        Self {
            lookup: Arc::new(lookup),
            ..self
        }
    }

    /// The sender with a request deadline of at most `deadline`. It can only narrow the
    /// core deadline of 10 s.
    #[must_use]
    pub fn with_deadline(self, deadline: Duration) -> Self {
        Self {
            deadline: deadline.min(REQUEST_TIMEOUT),
            ..self
        }
    }

    /// The sender with a body cap of at most `cap` bytes. It can only narrow the core
    /// cap of 10 MiB.
    #[must_use]
    pub fn with_body_cap(self, cap: u64) -> Self {
        Self {
            body_cap: cap.min(MAX_RESPONSE_BYTES),
            ..self
        }
    }

    /// Send `request` and give its response for the next step. The request ends before
    /// `deadline` and before the request deadline of the sender. A redirect answer comes
    /// back as it is: the core checks each hop, and an effect request follows none.
    ///
    /// POST, PUT and PATCH send the body of the request, or an empty body when it has
    /// none. DELETE and OPTIONS send the body only when the request has one. The core adds
    /// the `content-type` header of a body, so the sender adds no `content-type`.
    ///
    /// The sender binds each secret header again for the request origin before it
    /// writes the header; a header that does not bind sends nothing. Every failure is a
    /// fixed [`TransportFailure`]: no error text of a lower layer is in the response.
    #[must_use]
    pub fn send(&self, request: &Request, deadline: Instant) -> Response {
        self.send_tracked(request, deadline, None)
    }

    pub(crate) fn send_tracked(
        &self,
        request: &Request,
        deadline: Instant,
        delivery: Option<&Delivery>,
    ) -> Response {
        self.try_send(request, deadline, delivery)
            .unwrap_or_else(Response::failed)
    }

    fn try_send(
        &self,
        request: &Request,
        deadline: Instant,
        delivery: Option<&Delivery>,
    ) -> Result<Response, TransportFailure> {
        let now = Instant::now();
        let deadline = deadline.min(
            now.checked_add(self.deadline)
                .ok_or(TransportFailure::Timeout)?,
        );
        if now >= deadline {
            return Err(TransportFailure::Timeout);
        }
        let url = request.url();
        let origin = url.origin();
        // The sender checks its own allow list before the URI parse, the name lookup and
        // the agent, so a refused origin gets no lookup and no connection.
        self.policy
            .check_allow_list(&origin)
            .map_err(|_| TransportFailure::OriginRefused)?;
        // The method check of the sender binds before the URI parse and the name lookup
        // too, so a method that its own grant refuses gets no lookup and no connection.
        self.policy
            .check_method(request.method())
            .map_err(|_| TransportFailure::MethodRefused)?;
        let uri: Uri = url
            .to_text()
            .parse()
            .map_err(|_| TransportFailure::Connect)?;
        // The URI that ureq reads must name the origin that the core checked.
        let target = Target::of(&uri)
            .filter(|target| names_origin(target, &origin))
            .ok_or(TransportFailure::Connect)?;
        let headers = request
            .headers()
            .iter()
            .map(|header| {
                Ok((
                    header.name(),
                    header_text(&self.policy, header.value(), &origin)?,
                ))
            })
            .collect::<Result<Vec<_>, TransportFailure>>()?;
        let timeout = deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or(TransportFailure::Timeout)?;
        let agent = self.agent(
            timeout,
            target,
            Dispatch {
                deadline,
                delivery: delivery.cloned(),
            },
        );
        // POST, PUT and PATCH always send a body, an empty one when the request has none.
        // The core adds the `content-type` of a body, so the sender adds none.
        let body = request.body();
        let body_or_empty = body.unwrap_or_default();
        let response = match request.method() {
            Method::Get => with_headers(agent.get(uri), &headers).call(),
            Method::Head => with_headers(agent.head(uri), &headers).call(),
            Method::Post => with_headers(agent.post(uri), &headers).send(body_or_empty),
            Method::Put => with_headers(agent.put(uri), &headers).send(body_or_empty),
            Method::Patch => with_headers(agent.patch(uri), &headers).send(body_or_empty),
            Method::Delete => send_optional_body(with_headers(agent.delete(uri), &headers), body),
            Method::Options => send_optional_body(with_headers(agent.options(uri), &headers), body),
            // A method of a later core release is not sent.
            _ => return Err(TransportFailure::Connect),
        }
        .map_err(failure_of)?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| (name.as_str().to_owned(), value.as_bytes().to_vec()))
            .collect();
        let body = read_body(response.into_body(), self.body_cap)?;
        Ok(Response::http(status, headers, body))
    }

    /// The agent of one request: no proxy, no redirect, no idle connection, the header
    /// cap, the deadline, fixed request headers and a resolver for `target` only.
    fn agent(&self, timeout: Duration, target: Target, dispatch: Dispatch) -> Agent {
        let config = Config::builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .max_idle_connections(0)
            .max_idle_connections_per_host(0)
            .max_response_header_size(MAX_RESPONSE_HEADER_BYTES)
            .timeout_global(Some(timeout))
            .user_agent(USER_AGENT)
            .accept(ACCEPT)
            .accept_encoding(ACCEPT_ENCODING)
            .tls_config(self.tls.clone())
            .build();
        let connector =
            ().chain(TcpConnector::default())
                .chain(RustlsConnector::default())
                .chain(dispatch);
        let resolver = CheckedResolver {
            policy: Arc::clone(&self.policy),
            lookup: Arc::clone(&self.lookup),
            target,
        };
        Agent::with_parts(config, connector, resolver)
    }
}

/// Observe writes after the resolver and the connection setup. These steps do not
/// send the HTTP request.
#[derive(Clone, Debug)]
struct Dispatch {
    deadline: Instant,
    delivery: Option<Delivery>,
}

impl<T: Transport> Connector<T> for Dispatch {
    type Out = ObservedTransport<T>;

    fn connect(
        &self,
        _: &ConnectionDetails,
        chained: Option<T>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        Ok(chained.map(|inner| ObservedTransport {
            inner,
            dispatch: self.clone(),
        }))
    }
}

#[derive(Debug)]
struct ObservedTransport<T> {
    inner: T,
    dispatch: Dispatch,
}

impl<T: Transport> Transport for ObservedTransport<T> {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.inner.buffers()
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        if Instant::now() >= self.dispatch.deadline {
            return Err(ureq::Error::Timeout(timeout.reason));
        }
        if let Some(delivery) = &self.dispatch.delivery {
            delivery.0.store(true, Ordering::Relaxed);
        }
        self.inner.transmit_output(amount, timeout)
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        self.inner.await_input(timeout)
    }

    fn is_open(&mut self) -> bool {
        self.inner.is_open()
    }

    fn is_tls(&self) -> bool {
        self.inner.is_tls()
    }
}

/// The target is the host and the port of `origin`.
fn names_origin(target: &Target, origin: &Origin) -> bool {
    let host = origin.host().to_string();
    let host = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(&host);
    target.host == host && target.port == origin.port()
}

/// The text that a header sends: a text value as it is, or the prefix and then the
/// value of the host secret that binds to `origin`.
fn header_text(
    policy: &NetworkPolicy,
    value: &HeaderValue,
    origin: &Origin,
) -> Result<String, TransportFailure> {
    match value {
        HeaderValue::Text(text) => Ok(text.clone()),
        HeaderValue::Secret { name, prefix } => {
            let secret = policy
                .bind_secret(name, origin)
                .map_err(|_| TransportFailure::Connect)?;
            Ok(format!("{prefix}{}", secret.expose_for_send()))
        }
        _ => Err(TransportFailure::Connect),
    }
}

/// `builder` with `headers`, each a name and its final text.
fn with_headers<B>(builder: RequestBuilder<B>, headers: &[(&str, String)]) -> RequestBuilder<B> {
    headers.iter().fold(builder, |builder, (name, value)| {
        builder.header(*name, value)
    })
}

/// Send a DELETE or an OPTIONS request: with the body of the request when it has one,
/// else with no body and no length.
fn send_optional_body(
    builder: RequestBuilder<WithoutBody>,
    body: Option<&[u8]>,
) -> Result<ureq::http::Response<Body>, ureq::Error> {
    match body {
        Some(body) => builder.force_send_body().send(body),
        None => builder.call(),
    }
}

/// The body, read to at most `cap` plus one byte. A longer body fails the request.
fn read_body(body: Body, cap: u64) -> Result<Vec<u8>, TransportFailure> {
    let mut bytes = Vec::new();
    body.into_reader()
        .take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| failure_of(ureq::Error::from(error)))?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > cap) {
        return Err(TransportFailure::BodyTooLarge);
    }
    Ok(bytes)
}

/// The fixed failure of a ureq error. No error text crosses.
fn failure_of(error: ureq::Error) -> TransportFailure {
    match error {
        ureq::Error::Timeout(_) | ureq::Error::BodyStalled => TransportFailure::Timeout,
        ureq::Error::Other(inner) if inner.is::<AddressRefused>() => {
            TransportFailure::AddressRefused
        }
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::Other(_) => {
            TransportFailure::Connect
        }
        ureq::Error::Tls(_)
        | ureq::Error::Pem(_)
        | ureq::Error::Rustls(_)
        | ureq::Error::TlsRequired => TransportFailure::Tls,
        ureq::Error::LargeResponseHeader(..) => TransportFailure::HeadersTooLarge,
        ureq::Error::BodyExceedsLimit(_) => TransportFailure::BodyTooLarge,
        ureq::Error::Io(error) => io_failure(&error),
        _ => TransportFailure::Protocol,
    }
}

/// The failure of an I/O error. A TLS error of the handshake comes as an I/O error that
/// holds the rustls error.
fn io_failure(error: &io::Error) -> TransportFailure {
    if error
        .get_ref()
        .is_some_and(|inner| inner.is::<rustls::Error>())
    {
        return TransportFailure::Tls;
    }
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => TransportFailure::Timeout,
        io::ErrorKind::InvalidData => TransportFailure::Protocol,
        _ => TransportFailure::Connect,
    }
}
