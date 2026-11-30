//! The requests of network data entries and their identity.
//!
//! A request carries a descriptor of each secret header, never the secret value. The
//! request ID is the SHA-256 digest of the exact request. A secret header enters the
//! digest as its name, its prefix and the HMAC-SHA-256 of its value under the per-run
//! key, so two requests that differ in one header value have two IDs, and an ID permits
//! no offline guess of a short secret.

use std::error::Error;
use std::fmt;
use std::time::Duration;

use super::digest::{hex, hmac_sha256, sha256};
use super::policy::{NetworkPolicy, Refusal, SecretValue};
use super::url::{CheckedUrl, Host};
use super::Accept;

/// The `User-Agent` of every request of every sender: `mds-fetch/` and the release
/// version, for example `mds-fetch/0.7.0`. All crates of the workspace share one
/// version. The Rust sender of `mds-fetch` sends this text, and the WASM `netLimits`
/// gives it to the JS sender of `@mdscript/mds`, so a server sees one name for all
/// hosts.
pub const USER_AGENT: &str = concat!("mds-fetch/", env!("CARGO_PKG_VERSION"));

/// The per-run key of the keyed hash of secret header values. The host makes it from a
/// random source once per run and keeps it for every step of one compile. Its `Debug`
/// shows no key, and it has no text form: the core never writes it to a message, a
/// warning, a result or a JSON form.
///
/// This type is `#[non_exhaustive]`: obtain keys from [`RunKey::from_bytes`] or
/// [`RunKey::parse_hex`].
#[non_exhaustive]
pub struct RunKey([u8; 32]);

impl RunKey {
    /// A key of 32 bytes from a random source.
    #[must_use]
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Parse a key from exactly 64 lower-case hex digits, the rule of
    /// [`RequestId::parse_hex`].
    #[must_use = "a run key can be refused"]
    pub fn parse_hex(text: &str) -> Result<Self, RequestIdError> {
        parse_hex_32(text).map(Self)
    }
}

impl fmt::Debug for RunKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RunKey(..)")
    }
}

/// The cache rule of a network request.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheRule {
    /// Do not cache the response.
    Off,
    /// Keep the response fresh for this duration.
    Ttl(Duration),
    /// Keep the response fresh without a time limit.
    Forever,
}

impl CacheRule {
    pub(crate) fn stricter(self, other: Self) -> Self {
        match (self, other) {
            (Self::Off, _) | (_, Self::Off) => Self::Off,
            (Self::Ttl(a), Self::Ttl(b)) => Self::Ttl(a.min(b)),
            (Self::Forever, rule) | (rule, Self::Forever) => rule,
        }
    }
}

/// The method of a request. GET and HEAD read. Each other method is an effect method
/// ([`Method::is_effect`]): the server can act on it, so it needs the method grant of the
/// host ([`NetworkPolicy::check_method`]).
///
/// This enum is `#[non_exhaustive]`: new methods may be added in minor releases.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    Get,
    Head,
    Post,
    Put,
    Patch,
    Delete,
    Options,
}

/// Each method, in the order of the method grammar.
const METHODS: [Method; 7] = [
    Method::Get,
    Method::Head,
    Method::Post,
    Method::Put,
    Method::Patch,
    Method::Delete,
    Method::Options,
];

impl Method {
    /// The method of an exact upper-case name: `GET`, `HEAD`, `POST`, `PUT`, `PATCH`,
    /// `DELETE` or `OPTIONS`. Each other text, a lower-case name too, is `None`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        METHODS.into_iter().find(|method| method.as_str() == text)
    }

    /// The method name, in upper case.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Head => "HEAD",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
            Method::Options => "OPTIONS",
        }
    }

    /// Each method other than GET and HEAD, OPTIONS too: the core can not know what a
    /// server does with such a request, so it takes the stricter rule. An effect method
    /// needs the method grant, follows no redirect and goes out only in a round with no
    /// other request.
    #[must_use]
    pub const fn is_effect(self) -> bool {
        !matches!(self, Method::Get | Method::Head)
    }
}

/// The longest method name.
const MAX_METHOD_BYTES: usize = "OPTIONS".len();

// The identity bound counts `MAX_METHOD_BYTES` for the method, and the method grant has
// one place for each effect method. A new method stops the build until both still hold.
const _: () = {
    let mut effects = 0;
    let mut at = 0;
    while at < METHODS.len() {
        assert!(METHODS[at].as_str().len() <= MAX_METHOD_BYTES);
        if METHODS[at].is_effect() {
            effects += 1;
        }
        at += 1;
    }
    assert!(effects == crate::limits::MAX_ALLOW_METHODS);
};

/// The identity of a request: a SHA-256 digest of the exact request.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RequestId([u8; 32]);

impl RequestId {
    /// The ID as 64 lower-case hex digits.
    #[must_use]
    pub fn as_hex(&self) -> String {
        hex(&self.0)
    }

    /// Parse an ID from exactly 64 lower-case hex digits.
    #[must_use = "an ID can be refused"]
    pub fn parse_hex(text: &str) -> Result<Self, RequestIdError> {
        parse_hex_32(text).map(Self)
    }
}

/// The 32 bytes of exactly 64 lower-case hex digits.
fn parse_hex_32(text: &str) -> Result<[u8; 32], RequestIdError> {
    let (pairs, []) = text.as_bytes().as_chunks::<2>() else {
        return Err(RequestIdError);
    };
    let mut bytes = [0u8; 32];
    if pairs.len() != bytes.len() {
        return Err(RequestIdError);
    }
    for (byte, &[high, low]) in bytes.iter_mut().zip(pairs) {
        *byte = (lower_hex_digit(high).ok_or(RequestIdError)? << 4)
            | lower_hex_digit(low).ok_or(RequestIdError)?;
    }
    Ok(bytes)
}

impl fmt::Debug for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RequestId({})", self.as_hex())
    }
}

/// Text that is not 64 lower-case hex digits.
///
/// This type is `#[non_exhaustive]` and cannot be built outside the core.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestIdError;

impl fmt::Display for RequestIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a request ID is 64 lower-case hex digits")
    }
}

impl Error for RequestIdError {}

/// The value of a request header. Its `Debug` shows the secret name and the prefix of a
/// secret value, and never the text of a text value.
///
/// This enum is `#[non_exhaustive]`: new value kinds may be added in minor releases.
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq)]
pub enum HeaderValue {
    /// The final header text.
    Text(String),
    /// A host secret: the secret name and the literal prefix, never the value. The
    /// sender writes the prefix and then the value of the bound secret.
    Secret { name: String, prefix: String },
}

impl fmt::Debug for HeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HeaderValue::Text(_) => f.write_str("Text(..)"),
            HeaderValue::Secret { name, prefix } => f
                .debug_struct("Secret")
                .field("name", name)
                .field("prefix", prefix)
                .finish(),
        }
    }
}

/// One header of a request.
///
/// This type is `#[non_exhaustive]`: obtain headers from [`Request::headers`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestHeader {
    name: String,
    value: HeaderValue,
}

impl RequestHeader {
    /// The header name as declared.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn value(&self) -> &HeaderValue {
        &self.value
    }
}

impl RequestHeader {
    pub(crate) fn new(name: String, value: HeaderValue) -> Self {
        Self { name, value }
    }
}

/// A request that the core needs and that passed every policy check.
///
/// Its `Debug` shows the ID, the method, the URL as declared, the origin, the header
/// names and the body length, never the expanded path or query, a header value or a
/// body byte.
///
/// This type is `#[non_exhaustive]`: obtain requests from the core.
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    id: RequestId,
    method: Method,
    /// The URL as declared, with its `{{…}}` text.
    template: String,
    url: CheckedUrl,
    accept: Accept,
    headers: Vec<RequestHeader>,
    body: Option<Vec<u8>>,
    cache: CacheRule,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("id", &self.id)
            .field("method", &self.method)
            .field("template", &self.template)
            .field("origin", &format_args!("{}", self.url.origin()))
            .field("headers", &self.headers)
            .field("body_bytes", &self.body.as_ref().map(Vec::len))
            .finish_non_exhaustive()
    }
}

impl Request {
    #[must_use]
    pub fn id(&self) -> RequestId {
        self.id
    }

    #[must_use]
    pub fn method(&self) -> Method {
        self.method
    }

    /// The strictest cache rule of the entries that need this request in the round.
    /// Effect requests, requests with a secret header, and redirect hops have rule off.
    #[must_use]
    pub fn cache(&self) -> CacheRule {
        self.cache
    }

    /// The URL as declared, with its `{{…}}` text. A message about the request shows
    /// this text and the origin, never the URL of [`Request::url`].
    #[must_use]
    pub fn template(&self) -> &str {
        &self.template
    }

    #[must_use]
    pub fn url(&self) -> &CheckedUrl {
        &self.url
    }

    /// The headers in declaration order. For a request with a body and no declared
    /// `content-type`, the last header is the `content-type` that the core adds.
    #[must_use]
    pub fn headers(&self) -> &[RequestHeader] {
        &self.headers
    }

    /// The body bytes, at most [`crate::MAX_REQUEST_BODY_BYTES`], for the sender only. Only
    /// a request of an effect method ([`Method::is_effect`]) can have a body.
    #[must_use]
    pub fn body(&self) -> Option<&[u8]> {
        self.body.as_deref()
    }
}

/// The parts of a request that its identity reads, before the secret binding.
pub(crate) struct RequestParts {
    pub(crate) method: Method,
    pub(crate) url: CheckedUrl,
    pub(crate) accept: Accept,
    pub(crate) headers: Vec<RequestHeader>,
    pub(crate) body: Option<Vec<u8>>,
}

impl Request {
    /// A request with its ID. `template` is the URL as declared, for messages only: it is
    /// not part of the identity. Each secret header must name a host secret that is
    /// bound to the origin of the URL; else the request fails the secret binding.
    pub(crate) fn new(
        parts: RequestParts,
        template: &str,
        key: &RunKey,
        policy: &NetworkPolicy,
    ) -> Result<Self, Refusal> {
        let RequestParts {
            method,
            url,
            accept,
            headers,
            body,
        } = parts;
        let origin = url.origin();
        let mut keys = Vec::with_capacity(headers.len());
        for header in &headers {
            let value = match &header.value {
                HeaderValue::Text(text) => Part::Text(text),
                HeaderValue::Secret { name, prefix } => Part::Secret {
                    name,
                    prefix,
                    value: policy.bind_secret(name, &origin)?,
                },
            };
            keys.push(header_key(&header.name, value, key));
        }
        Ok(Self {
            id: identity(method, &url, accept, keys, body.as_deref()),
            method,
            template: template.to_owned(),
            url,
            accept,
            headers,
            body,
            cache: CacheRule::Off,
        })
    }

    #[must_use]
    pub(crate) fn with_cache(mut self, cache: CacheRule) -> Self {
        self.cache = cache;
        self
    }

    pub(crate) fn merge_cache(&mut self, cache: CacheRule) {
        self.cache = self.cache.stricter(cache);
    }
}

/// The version tag of the canonical text. Change it with any change of the text.
const IDENTITY_VERSION: &str = "mds-request-1";

/// The fields of the canonical text apart from the header keys: the version tag, the
/// method, the URL, the format, the header count and the body.
const FIXED_FIELDS: usize = 6;

/// The longest decimal length of a `usize`, for a netstring prefix.
const MAX_LENGTH_DIGITS: usize = 20;

/// The longest text of a host IP address: an IPv6 address with its brackets.
const MAX_IP_HOST_BYTES: usize = 47;

/// An upper bound of the bytes that the identity of a request with `url` and `headers`
/// allocates while [`Request::new`] builds it: the URL text, each header key and the
/// canonical text, each counted at twice its length for buffer growth. A secret header
/// counts the hex HMAC of its value, never the value. The digest reads the body bytes in
/// place, so the body adds nothing. The caller charges this bound before it builds the
/// request. `None` is a count past the address space.
pub(crate) fn identity_bytes(url: &CheckedUrl, headers: &[RequestHeader]) -> Option<usize> {
    let host = match &url.host {
        Host::Name(name) => name.len(),
        Host::V4(_) | Host::V6(_) => MAX_IP_HOST_BYTES,
    };
    // `https://`, the host, `:` and five port digits, the path, `?` and the query.
    let url_text = host
        .checked_add("https://:65535?".len())?
        .checked_add(url.path.len())?
        .checked_add(url.query.as_ref().map_or(0, String::len))?;
    let mut keys = 0usize;
    for header in headers {
        let parts = match &header.value {
            HeaderValue::Text(text) => netstring_len(text)?,
            HeaderValue::Secret { name, prefix } => netstring_len(name)?
                .checked_add(netstring_len(prefix)?)?
                .checked_add(MAX_LENGTH_DIGITS + 1 + HMAC_HEX_BYTES)?,
        };
        // The lower-case name, NUL and the kind byte, the name netstring and the parts,
        // and the lower-case copy and the hex HMAC that the key is built from.
        let key = header
            .name
            .len()
            .checked_mul(2)?
            .checked_add(2)?
            .checked_add(netstring_len(&header.name)?)?
            .checked_add(parts)?
            .checked_add(HMAC_HEX_BYTES)?;
        keys = keys.checked_add(key)?.checked_add(size_of::<String>())?;
    }
    let fields = FIXED_FIELDS.checked_add(headers.len())?.checked_mul(8)?;
    let text = fields
        .checked_add(IDENTITY_VERSION.len() + MAX_METHOD_BYTES + "json".len() + 8)?
        .checked_add(url_text)?
        .checked_add(keys)?;
    url_text
        .checked_add(keys)?
        .checked_add(text)?
        .checked_mul(2)
}

/// The hex digits of one HMAC-SHA-256 value.
const HMAC_HEX_BYTES: usize = 64;

/// An upper bound of the netstring of `text`: its length digits, `:` and its bytes.
fn netstring_len(text: &str) -> Option<usize> {
    text.len().checked_add(MAX_LENGTH_DIGITS + 1)
}

/// The SHA-256 digest of the canonical text of a request. The text is a sequence of
/// fields, each its byte length as a u64 big-endian number and then its bytes: the
/// version tag, the method, the URL text, the format (`json`, `yaml` or `text`), the
/// header count as a u64 big-endian number, each header key in byte order, and the body
/// bytes. The body field is empty for a request with no body, so its text is the text
/// that it had before requests had bodies, and its ID stays the same.
fn identity(
    method: Method,
    url: &CheckedUrl,
    accept: Accept,
    mut keys: Vec<String>,
    body: Option<&[u8]>,
) -> RequestId {
    // The keys are strings, so this sort is the one string sort that the crate has, and
    // the WASM build carries no other sort code for it.
    keys.sort_unstable();
    let mut text = Vec::new();
    let count = u64::try_from(keys.len()).unwrap_or(u64::MAX).to_be_bytes();
    for part in [
        IDENTITY_VERSION.as_bytes(),
        method.as_str().as_bytes(),
        url.to_text().as_bytes(),
        accept_name(accept).as_bytes(),
        &count,
    ] {
        push_field(&mut text, part);
    }
    for header in &keys {
        push_field(&mut text, header.as_bytes());
    }
    // The body is the last field: its length goes into the text, and the digest reads
    // the bytes in place, so a large body is not copied.
    let body = body.unwrap_or_default();
    let length = u64::try_from(body.len()).unwrap_or(u64::MAX);
    text.extend_from_slice(&length.to_be_bytes());
    RequestId(sha256(&[&text, body]))
}

/// The value of one header as the identity reads it.
enum Part<'a> {
    Text(&'a str),
    Secret {
        name: &'a str,
        prefix: &'a str,
        value: &'a SecretValue,
    },
}

/// The key of one header: the lower-case name and NUL, so that the keys sort in
/// lower-case name order, and then the parts as netstrings (byte length, `:`, bytes).
/// A text header gives `t`, the name and the text. A secret header gives `s`, the name,
/// the secret name, the prefix and the hex HMAC-SHA-256 of the value under the run key.
fn header_key(name: &str, value: Part<'_>, key: &RunKey) -> String {
    let name = name.to_ascii_lowercase();
    let mut text = format!("{name}\0");
    match value {
        Part::Secret {
            name: secret,
            prefix,
            value,
        } => {
            let hmac = hex(&hmac_sha256(&key.0, &[value.expose_for_send().as_bytes()]));
            text.push('s');
            for part in [name.as_str(), secret, prefix, &hmac] {
                push_netstring(&mut text, part);
            }
        }
        Part::Text(value) => {
            text.push('t');
            for part in [name.as_str(), value] {
                push_netstring(&mut text, part);
            }
        }
    }
    text
}

fn push_field(out: &mut Vec<u8>, bytes: &[u8]) {
    let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(bytes);
}

fn push_netstring(out: &mut String, text: &str) {
    out.push_str(&text.len().to_string());
    out.push(':');
    out.push_str(text);
}

fn accept_name(accept: Accept) -> &'static str {
    match accept {
        Accept::Json => "json",
        Accept::Yaml => "yaml",
        Accept::Text => "text",
    }
}

fn lower_hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}
