//! The JSON forms of the step API: the fetch state, the needed request list and the
//! network option.
//!
//! The core is the one parser and serializer of each form, so every host reads and writes
//! them through the same code. Each form is a [`serde_json::Value`]; a host converts its
//! own value with its existing converter and never builds JSON text from caller text. A
//! body crosses as RFC 4648 base64 text with padding, so each byte sequence crosses
//! intact. A response header value crosses as text with one character from U+0000 to
//! U+00FF for each byte.
//!
//! Each refusal is `mds::invalid_options`. Its message names the field, and a key that
//! the host wrote is wire-escaped in it. It never shows a value, a request ID or the run
//! key.

use serde_json::{json, Map, Value as Json};

use super::policy::{
    AllowItem, NetworkPolicy, PolicyError, Secret, SecretValue, METHOD_GRANT_GRAMMAR,
};
use super::request::{HeaderValue, Method, Request, RequestId, RunKey};
use super::step::{FetchState, Response, Step, TransportFailure};
use crate::limits::{MAX_ALLOW_ITEMS, MAX_ALLOW_METHODS, MAX_SECRETS};
use crate::lint::sanitize_control_chars_wire;
use crate::options::{json_type_name, reject_unknown_json_keys};
use crate::MdsError;

// ── The fetch state ─────────────────────────────────────────────────────────────

/// The name of the state in a message.
const STATE: &str = "the fetch state";
/// The name of one response of the state in a message.
const RESPONSE: &str = "a fetch state response";
/// The lowest and the highest status of a response in the state form.
const STATUS_RANGE: std::ops::RangeInclusive<u64> = 100..=599;
// The status text of `parse_response` names these two numbers. A range change stops the
// build until the text changes too.
const _: () = assert!(*STATUS_RANGE.start() == 100 && *STATUS_RANGE.end() == 599);

/// The failure kinds of the state form, in the order of their names in a message.
const FAILURES: [TransportFailure; 9] = [
    TransportFailure::Timeout,
    TransportFailure::Connect,
    TransportFailure::Tls,
    TransportFailure::AddressRefused,
    TransportFailure::OriginRefused,
    TransportFailure::MethodRefused,
    TransportFailure::BodyTooLarge,
    TransportFailure::HeadersTooLarge,
    TransportFailure::Protocol,
];

impl TransportFailure {
    /// The name of the kind in the state form.
    fn wire_name(self) -> &'static str {
        match self {
            TransportFailure::Timeout => "timeout",
            TransportFailure::Connect => "connect",
            TransportFailure::Tls => "tls",
            TransportFailure::AddressRefused => "address-refused",
            TransportFailure::OriginRefused => "origin-refused",
            TransportFailure::MethodRefused => "method-refused",
            TransportFailure::BodyTooLarge => "body-too-large",
            TransportFailure::HeadersTooLarge => "headers-too-large",
            TransportFailure::Protocol => "protocol",
        }
    }

    /// The kind of a name in the state form.
    fn from_wire_name(name: &str) -> Option<Self> {
        FAILURES.into_iter().find(|kind| kind.wire_name() == name)
    }
}

impl FetchState {
    /// Parse the JSON form of a fetch state: `{"responses": {"<request ID>": <response>}}`.
    /// The start state is `{"responses": {}}`.
    ///
    /// Each key is a request ID of 64 lower-case hex digits. An HTTP response is
    /// `{"status", "headers", "body"}`: a status from 100 to 599, the headers in received
    /// order as `[name, value]` string pairs, and the body as RFC 4648 base64 text with
    /// padding. A header value has one character from U+0000 to U+00FF for each byte. A
    /// request with no HTTP answer is `{"failed": "<kind>"}`, where the kind is `timeout`,
    /// `connect`, `tls`, `address-refused`, `origin-refused`, `method-refused`,
    /// `body-too-large`, `headers-too-large` or `protocol`.
    ///
    /// Each response goes through [`FetchState::with_response`], so its rules and caps
    /// apply. A step checks the header and body caps of a response again when it reads
    /// it, and every check of each request runs again on each step.
    ///
    /// # Errors
    /// `mds::invalid_options` for any other key or form: the message names the field and
    /// never shows a value or a key that is not a field name. The errors of
    /// [`FetchState::with_response`]; a body past [`FetchState::body_bytes_left`] fails
    /// before it is decoded, with the error of the body total.
    #[must_use = "a fetch state can be refused"]
    pub fn from_json(json: &Json) -> Result<Self, MdsError> {
        let fields = object(json, STATE)?;
        known_keys(fields, STATE, &["responses"])?;
        let responses = object(
            required(fields, STATE, "responses")?,
            "the fetch state responses",
        )?;
        let mut state = FetchState::new();
        for (key, response) in responses {
            let id = RequestId::parse_hex(key).map_err(|_| {
                MdsError::invalid_options("the fetch state holds a key that is not a request ID")
            })?;
            let response = parse_response(response, state.body_bytes_left())?;
            state = state.with_response(id, response)?;
        }
        Ok(state)
    }

    /// The JSON form of the state, which [`FetchState::from_json`] reads.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let responses: Map<String, Json> = self
            .responses()
            .map(|(id, response)| (id.as_hex(), response_json(response)))
            .collect();
        json!({ "responses": responses })
    }
}

/// Parse one response of the state form. A body longer than `body_bytes_left` fails
/// before it is decoded, with the error of the body total.
pub(super) fn parse_response(json: &Json, body_bytes_left: usize) -> Result<Response, MdsError> {
    let fields = object(json, RESPONSE)?;
    if let Some(kind) = fields.get("failed") {
        known_keys(fields, RESPONSE, &["failed"])?;
        return kind
            .as_str()
            .and_then(TransportFailure::from_wire_name)
            .map(Response::failed)
            .ok_or_else(|| {
                invalid(format!(
                    "{RESPONSE} failure must be one of: {}",
                    FAILURES.map(TransportFailure::wire_name).join(", ")
                ))
            });
    }
    known_keys(fields, RESPONSE, &["status", "headers", "body"])?;
    let status = required(fields, RESPONSE, "status")?
        .as_u64()
        .filter(|status| STATUS_RANGE.contains(status))
        .and_then(|status| u16::try_from(status).ok())
        .ok_or_else(|| {
            MdsError::invalid_options(
                "a fetch state response status must be an integer from 100 to 599",
            )
        })?;
    let headers = required(fields, RESPONSE, "headers")?;
    let headers = headers
        .as_array()
        .ok_or_else(|| type_error("a fetch state response headers", "an array", headers))?
        .iter()
        .map(parse_header)
        .collect::<Result<Vec<_>, _>>()?;
    let body = required(fields, RESPONSE, "body")?;
    let body = body
        .as_str()
        .ok_or_else(|| type_error("a fetch state response body", "a string", body))?;
    if decoded_len(body) > body_bytes_left {
        return Err(MdsError::response_bodies_exceeded());
    }
    let body = decode(body).ok_or_else(|| {
        MdsError::invalid_options(
            "a fetch state response body must be RFC 4648 base64 text with padding",
        )
    })?;
    Ok(Response::http(status, headers, body))
}

/// One response header of the state form: a name and a value with one character from
/// U+0000 to U+00FF for each byte.
fn parse_header(json: &Json) -> Result<(String, Vec<u8>), MdsError> {
    let Some([Json::String(name), Json::String(value)]) = json.as_array().map(Vec::as_slice) else {
        return Err(MdsError::invalid_options(
            "a fetch state response header must be an array of two strings",
        ));
    };
    let bytes = value
        .chars()
        .map(|ch| u8::try_from(u32::from(ch)).ok())
        .collect::<Option<Vec<u8>>>()
        .ok_or_else(|| {
            MdsError::invalid_options(
                "a fetch state response header value must have characters from U+0000 to U+00FF only",
            )
        })?;
    Ok((name.clone(), bytes))
}

fn response_json(response: &Response) -> Json {
    match response {
        Response::Http {
            status,
            headers,
            body,
        } => {
            let headers: Vec<Json> = headers
                .iter()
                .map(|(name, value)| {
                    let text: String = value.iter().copied().map(char::from).collect();
                    json!([name, text])
                })
                .collect();
            json!({ "status": status, "headers": headers, "body": encode(body) })
        }
        Response::Failed(failure) => json!({ "failed": failure.wire_name() }),
    }
}

// ── The needed request list ─────────────────────────────────────────────────────

impl Step {
    /// The JSON form of the step for a host: `{"kind": "done", "result": <result>}` with
    /// the result of [`crate::CompileResult::to_canonical_json`], or
    /// `{"kind": "need", "requests": [...], "bodyBytesLeft": n}`.
    ///
    /// `state` is the state that the step ran with, and `bodyBytesLeft` is its
    /// [`FetchState::body_bytes_left`]: a host that sends in parallel gives each send a
    /// share of it, so the bodies in flight can not pass the total.
    ///
    /// Each request is `{"id", "method", "url", "template", "origin", "headers"}`: the
    /// request ID, the method name, the expanded URL to send, the URL as declared, the
    /// origin of the request and the headers in declaration order. A text header is
    /// `{"name", "value"}`. A secret header is `{"name", "secret", "prefix"}`: the secret
    /// name and the literal prefix, never the value; the sender binds the value with
    /// [`NetworkPolicy::bind_secret`]. A request with a body also has `"body"`: the body
    /// bytes as base64 text. A request with no body has no `body` key. The request list
    /// is for the sender only: the expanded URL, the header values and the body reach no
    /// other sink. `template` and `origin` are display text and are wire-escaped. A need
    /// holds effect requests only when it holds no other request
    /// ([`crate::Method::is_effect`]).
    #[must_use]
    pub fn to_canonical_json(self, state: &FetchState) -> Json {
        match self {
            Step::Done(result) => json!({ "kind": "done", "result": result.to_canonical_json() }),
            Step::Need(requests) => {
                let requests: Vec<Json> = requests.iter().map(request_json).collect();
                json!({
                    "kind": "need",
                    "requests": requests,
                    "bodyBytesLeft": state.body_bytes_left(),
                })
            }
        }
    }
}

fn request_json(request: &Request) -> Json {
    let wire = |text: &str| Json::String(sanitize_control_chars_wire(text).into_owned());
    let headers: Vec<Json> = request
        .headers()
        .iter()
        .map(|header| match header.value() {
            HeaderValue::Text(text) => json!({ "name": header.name(), "value": text }),
            HeaderValue::Secret { name, prefix } => {
                json!({ "name": header.name(), "secret": name, "prefix": prefix })
            }
        })
        .collect();
    let mut form = json!({
        "id": request.id().as_hex(),
        "method": request.method().as_str(),
        "url": request.url().to_text(),
        "template": wire(request.template()),
        "origin": wire(&request.url().origin().to_string()),
        "headers": headers,
    });
    if let (Some(body), Json::Object(fields)) = (request.body(), &mut form) {
        fields.insert("body".to_owned(), Json::String(encode(body)));
    }
    form
}

// ── The network option ──────────────────────────────────────────────────────────

/// The name of the network option in a message.
const NETWORK: &str = "network";

/// The key names of the network option on one host surface. Each error of
/// [`NetworkOptions::from_json`] names a key in the spelling of its surface.
///
/// This type is `#[non_exhaustive]`: use [`NetworkKeys::JS`] or [`NetworkKeys::PYTHON`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetworkKeys {
    allow: &'static str,
    allow_imports: &'static str,
    secrets: &'static str,
    run_key: &'static str,
    value: &'static str,
    origin: &'static str,
    allow_methods: &'static str,
    /// `None` on a surface that has no repeated build: the key is then unknown.
    repeated_build: Option<&'static str>,
    /// `None` on a surface that has no repeated build: the key is then unknown.
    allow_repeated_methods: Option<&'static str>,
    strict_origins: &'static str,
}

impl NetworkKeys {
    /// The spelling of the JavaScript surfaces (napi, WASM and `@mdscript/mds`): `allow`,
    /// `allowImports`, `secrets`, `runKey`, `allowMethods`, `repeatedBuild`,
    /// `allowRepeatedMethods` and `strictOrigins`, and `value` and `origin` in each
    /// secret.
    pub const JS: Self = Self {
        allow: "allow",
        allow_imports: "allowImports",
        secrets: "secrets",
        run_key: "runKey",
        value: "value",
        origin: "origin",
        allow_methods: "allowMethods",
        repeated_build: Some("repeatedBuild"),
        allow_repeated_methods: Some("allowRepeatedMethods"),
        strict_origins: "strictOrigins",
    };

    /// The spelling of the Python surface: `allow`, `allow_imports`, `secrets`,
    /// `run_key`, `allow_methods` and `strict_origins`, and `value` and `origin` in each
    /// secret. Python has no repeated build, so it has no key for the mark or its
    /// separate grant.
    pub const PYTHON: Self = Self {
        allow: "allow",
        allow_imports: "allow_imports",
        secrets: "secrets",
        run_key: "run_key",
        value: "value",
        origin: "origin",
        allow_methods: "allow_methods",
        repeated_build: None,
        allow_repeated_methods: None,
        strict_origins: "strict_origins",
    };
}

/// The rule of the run key key in a network option.
///
/// This enum is `#[non_exhaustive]`: new rules may be added in minor releases.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunKeyRule {
    /// A step function: the option must hold the run key, 64 lower-case hex digits. The
    /// caller keeps one key for every step of one compile.
    Required,
    /// A loop driver, which makes its own run key: the run key key is an unknown key.
    Refused,
}

/// The network option of a host compile: the network policy and, for a step function,
/// the run key. The option is the grant: with no option, nothing is sent.
///
/// Its `Debug` shows no secret value and no run key. This type is `#[non_exhaustive]`:
/// obtain values from [`NetworkOptions::from_json`].
#[non_exhaustive]
#[derive(Debug)]
pub struct NetworkOptions {
    policy: NetworkPolicy,
    run_key: Option<RunKey>,
}

impl NetworkOptions {
    /// Parse a network option. In the JavaScript spelling, the form is:
    ///
    /// ```json
    /// {"allow": ["api.example"], "allowImports": false,
    ///  "secrets": {"TOKEN": {"value": "...", "origin": "api.example"}},
    ///  "runKey": "<64 lower-case hex digits>",
    ///  "allowMethods": ["POST"], "repeatedBuild": false,
    ///  "allowRepeatedMethods": false, "strictOrigins": false}
    /// ```
    ///
    /// `allow` holds 1 to 64 allow items ([`AllowItem::parse`]). `allowImports` is the
    /// import opt-in, false when absent. `secrets` holds at most 16 host secrets, each
    /// with its value ([`SecretValue::new`]) and the allow item of its one origin
    /// ([`Secret::new`]). `rule` sets the run key key ([`RunKeyRule`]). `allowMethods`
    /// is the method grant ([`NetworkPolicy::with_methods`]): 0 to 5 effect method
    /// names, empty when absent. `repeatedBuild` marks a repeated build and
    /// `allowRepeatedMethods` is its separate grant
    /// ([`NetworkPolicy::for_repeated_build`]); the separate grant has no effect without
    /// the mark. `strictOrigins` is the strict origin option
    /// ([`NetworkPolicy::with_strict_origins`]). Each of these is false when absent.
    /// `keys` gives the spelling of each key; a key that a surface does not have is
    /// unknown there.
    ///
    /// # Errors
    /// `mds::invalid_options` for an unknown key, a missing key or a value that a rule
    /// refuses. The message names the field path, such as `network.allow[2]` or
    /// `network.secrets.NAME.origin`, with a secret name wire-escaped. It never shows a
    /// secret value, an allow item, a method name or the run key.
    #[must_use = "a network option can be refused"]
    pub fn from_json(json: &Json, keys: NetworkKeys, rule: RunKeyRule) -> Result<Self, MdsError> {
        let fields = object(json, NETWORK)?;
        let mut known = vec![keys.allow, keys.allow_imports, keys.secrets];
        if matches!(rule, RunKeyRule::Required) {
            known.push(keys.run_key);
        }
        known.push(keys.allow_methods);
        known.extend(keys.repeated_build);
        known.extend(keys.allow_repeated_methods);
        known.push(keys.strict_origins);
        known_keys(fields, NETWORK, &known)?;

        let allow_path = format!("{NETWORK}.{}", keys.allow);
        let items = allow_items(required(fields, NETWORK, keys.allow)?, &allow_path)?;
        let imports = flag(fields, Some(keys.allow_imports))?;
        let mut policy = NetworkPolicy::new(items)
            .map_err(|error| invalid(format!("{allow_path}: {error}")))?
            .with_imports(imports);
        if let Some(secrets) = fields.get(keys.secrets) {
            let path = format!("{NETWORK}.{}", keys.secrets);
            policy = with_secrets(policy, secrets, keys, &path)?;
        }
        if let Some(methods) = fields.get(keys.allow_methods) {
            let path = format!("{NETWORK}.{}", keys.allow_methods);
            policy = policy
                .with_methods(method_names(methods, &path)?)
                .map_err(|error| invalid(format!("{path}: {error}")))?;
        }
        let repeated_methods = flag(fields, keys.allow_repeated_methods)?;
        if flag(fields, keys.repeated_build)? {
            policy = policy.for_repeated_build(repeated_methods);
        }
        policy = policy.with_strict_origins(flag(fields, Some(keys.strict_origins))?);
        let run_key = match rule {
            RunKeyRule::Required => {
                let path = format!("{NETWORK}.{}", keys.run_key);
                Some(run_key(required(fields, NETWORK, keys.run_key)?, &path)?)
            }
            RunKeyRule::Refused => None,
        };
        Ok(Self { policy, run_key })
    }

    #[must_use]
    pub fn policy(&self) -> &NetworkPolicy {
        &self.policy
    }

    #[must_use]
    pub fn into_policy(self) -> NetworkPolicy {
        self.policy
    }

    /// The run key of a step function option. `None` for a loop driver option.
    #[must_use]
    pub fn run_key(&self) -> Option<&RunKey> {
        self.run_key.as_ref()
    }

    /// The policy and the run key, for [`FetchContext::new`](crate::FetchContext::new).
    #[must_use]
    pub fn into_parts(self) -> (NetworkPolicy, Option<RunKey>) {
        (self.policy, self.run_key)
    }
}

/// The allow items of `json`, an array of at most 64 strings.
fn allow_items(json: &Json, path: &str) -> Result<Vec<AllowItem>, MdsError> {
    let list = json
        .as_array()
        .ok_or_else(|| type_error(path, "an array", json))?;
    if list.len() > MAX_ALLOW_ITEMS {
        return Err(invalid(format!("{path}: {}", PolicyError::TooManyItems)));
    }
    list.iter()
        .enumerate()
        .map(|(index, item)| {
            let at = format!("{path}[{index}]");
            let text = item
                .as_str()
                .ok_or_else(|| type_error(&at, "a string", item))?;
            AllowItem::parse(text).map_err(|error| invalid(format!("{at}: {error}")))
        })
        .collect()
}

/// The effect methods of `json`, an array of at most 5 method names. The length check
/// binds first, then each name; the grant rules come after, in
/// [`NetworkPolicy::with_methods`]. A message never shows a name.
fn method_names(json: &Json, path: &str) -> Result<Vec<Method>, MdsError> {
    let list = json
        .as_array()
        .ok_or_else(|| type_error(path, "an array", json))?;
    if list.len() > MAX_ALLOW_METHODS {
        return Err(invalid(format!("{path}: {}", PolicyError::TooManyMethods)));
    }
    list.iter()
        .enumerate()
        .map(|(index, item)| {
            let at = format!("{path}[{index}]");
            let text = item
                .as_str()
                .ok_or_else(|| type_error(&at, "a string", item))?;
            Method::parse(text).ok_or_else(|| invalid(format!("{at}: {METHOD_GRANT_GRAMMAR}")))
        })
        .collect()
}

/// The boolean of the key `key` of `fields`, false when the key is absent or the surface
/// has no such key.
fn flag(fields: &Map<String, Json>, key: Option<&str>) -> Result<bool, MdsError> {
    let Some(key) = key else {
        return Ok(false);
    };
    match fields.get(key) {
        None => Ok(false),
        Some(Json::Bool(value)) => Ok(*value),
        Some(other) => Err(type_error(&format!("{NETWORK}.{key}"), "a boolean", other)),
    }
}

/// `policy` with each host secret of `json`, an object of at most 16 secrets.
fn with_secrets(
    mut policy: NetworkPolicy,
    json: &Json,
    keys: NetworkKeys,
    path: &str,
) -> Result<NetworkPolicy, MdsError> {
    let secrets = object(json, path)?;
    if secrets.len() > MAX_SECRETS {
        return Err(invalid(format!("{path}: {}", PolicyError::TooManySecrets)));
    }
    for (name, entry) in secrets {
        let at = format!("{path}.{}", sanitize_control_chars_wire(name));
        let secret = secret(name, entry, keys, &at)?;
        policy = policy
            .with_secret(secret)
            .map_err(|error| invalid(format!("{path}: {error}")))?;
    }
    Ok(policy)
}

/// The host secret `name` of `json`: `{value, origin}`. `path` names the secret.
fn secret(name: &str, json: &Json, keys: NetworkKeys, path: &str) -> Result<Secret, MdsError> {
    let fields = object(json, path)?;
    known_keys(fields, path, &[keys.value, keys.origin])?;
    let value_path = format!("{path}.{}", keys.value);
    let value = string(required(fields, path, keys.value)?, &value_path)?;
    let value = SecretValue::new(value.to_owned())
        .map_err(|error| invalid(format!("{value_path}: {error}")))?;
    let origin_path = format!("{path}.{}", keys.origin);
    let origin = string(required(fields, path, keys.origin)?, &origin_path)?;
    let origin = AllowItem::parse(origin)
        .map_err(|error| invalid(format!("{origin_path}: {error}")))?
        .origin();
    Secret::new(name, value, origin).map_err(|error| match error {
        PolicyError::SecretScheme => invalid(format!("{origin_path}: {error}")),
        _ => invalid(format!("{path}: {error}")),
    })
}

/// The run key of `json`, 64 lower-case hex digits. The message never shows the text.
fn run_key(json: &Json, path: &str) -> Result<RunKey, MdsError> {
    RunKey::parse_hex(string(json, path)?)
        .map_err(|_| invalid(format!("{path} must be 64 lower-case hex digits")))
}

// ── Shared helpers ──────────────────────────────────────────────────────────────

fn invalid(message: String) -> MdsError {
    MdsError::invalid_options(&message)
}

/// `{what} must be {expected}, got <type>`: the message names the JSON type, never the
/// value.
fn type_error(what: &str, expected: &str, got: &Json) -> MdsError {
    invalid(format!(
        "{what} must be {expected}, got {}",
        json_type_name(got)
    ))
}

fn object<'j>(json: &'j Json, what: &str) -> Result<&'j Map<String, Json>, MdsError> {
    json.as_object()
        .ok_or_else(|| type_error(what, "an object", json))
}

fn string<'j>(json: &'j Json, what: &str) -> Result<&'j str, MdsError> {
    json.as_str()
        .ok_or_else(|| type_error(what, "a string", json))
}

/// The value of the key `key` of `fields`. `key` is a fixed key name.
fn required<'j>(
    fields: &'j Map<String, Json>,
    what: &str,
    key: &str,
) -> Result<&'j Json, MdsError> {
    fields
        .get(key)
        .ok_or_else(|| invalid(format!("{what} needs the key \"{key}\"")))
}

/// Refuse each key of `fields` that is not in `known`. The message names every unknown
/// key, wire-escaped.
fn known_keys(fields: &Map<String, Json>, what: &str, known: &[&str]) -> Result<(), MdsError> {
    reject_unknown_json_keys(fields, known).map_err(|message| invalid(format!("{what}: {message}")))
}

// ── Base64 ──────────────────────────────────────────────────────────────────────

/// RFC 4648 standard base64 text of `bytes`, with padding.
pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3).saturating_mul(4));
    for chunk in bytes.chunks(3) {
        let mut group = [0u8; 3];
        for (slot, byte) in group.iter_mut().zip(chunk) {
            *slot = *byte;
        }
        let [a, b, c] = group;
        let sextets = [
            a >> 2,
            (a & 0x03) << 4 | b >> 4,
            (b & 0x0f) << 2 | c >> 6,
            c & 0x3f,
        ];
        // A chunk of n bytes gives n + 1 characters, then padding to 4.
        for (index, sextet) in sextets.into_iter().enumerate() {
            out.push(if index <= chunk.len() {
                symbol(sextet)
            } else {
                '='
            });
        }
    }
    out
}

/// The bytes of RFC 4648 standard base64 text with padding. Text with a character
/// outside the alphabet, padding that is not at the end, a length that is not a multiple
/// of 4 or pad bits that are not zero is refused. The loop is bounded by the text length.
pub(crate) fn decode(text: &str) -> Option<Vec<u8>> {
    let (groups, []) = text.as_bytes().as_chunks::<4>() else {
        return None;
    };
    let mut out = Vec::with_capacity(groups.len().saturating_mul(3));
    let last = groups.len().checked_sub(1);
    for (index, group) in groups.iter().enumerate() {
        let pad = match group {
            [_, _, b'=', b'='] => 2,
            [_, _, _, b'='] => 1,
            _ => 0,
        };
        if pad > 0 && Some(index) != last {
            return None;
        }
        let mut bits = 0u32;
        for &byte in group.iter().take(4 - pad) {
            bits = bits << 6 | u32::from(sextet(byte)?);
        }
        bits <<= 6 * pad;
        // The bits past the last whole byte must be zero, so each text has one form.
        if bits & ((1 << (8 * pad)) - 1) != 0 {
            return None;
        }
        out.extend(bits.to_be_bytes().into_iter().skip(1).take(3 - pad));
    }
    Some(out)
}

/// The byte count that base64 text of a good form decodes to.
fn decoded_len(text: &str) -> usize {
    let pad = text
        .bytes()
        .rev()
        .take(2)
        .take_while(|&byte| byte == b'=')
        .count();
    (text.len() / 4).saturating_mul(3).saturating_sub(pad)
}

/// The base64 character of a value from 0 to 63.
fn symbol(sextet: u8) -> char {
    char::from(match sextet {
        0..=25 => b'A' + sextet,
        26..=51 => b'a' + (sextet - 26),
        52..=61 => b'0' + (sextet - 52),
        62 => b'+',
        _ => b'/',
    })
}

/// The value of a base64 character, or `None` for a byte outside the alphabet.
fn sextet(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}
