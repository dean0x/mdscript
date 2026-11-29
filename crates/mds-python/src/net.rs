//! URL data entries in the Python binding: [`compile_step`] (one step compile), its frozen
//! classes [`Step`], [`Request`] and [`RequestHeader`], and the round driver of the
//! `network` keyword of `compile`, `compile_file` and `compile_virtual`.
//!
//! The core is the one parser and writer of each JSON form: the network option, the fetch
//! state and the need form. The binding converts each Python value with `depythonize`
//! (no JSON text), calls the core, and reads the need form of the core into the request
//! classes. The round driver is the one driver of mds-fetch, which the CLI also uses.
//!
//! The run key is an input of [`compile_step`] only. No message, `repr`, `str` or result
//! of the binding shows it, and no message shows a secret value. The expanded URL, the
//! header values and the body of a request are for a host that sends the request itself:
//! only the `url`, `headers`, `value` and `body` getters give them, and no `repr` or `str`
//! shows them.

use std::path::PathBuf;
use std::sync::Arc;

use mds::{
    FetchContext, FetchState, MdsError, NetworkKeys, NetworkOptions, NetworkPolicy, RunKeyRule,
};
use mds_fetch::{Driver, Fetcher};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict};
use pythonize::depythonize;
use serde_json::{Map, Value as Json};

use crate::{
    check_base_path, check_source_size, extract_compile_options, extract_vars, options_error,
    reject_unknown_kwargs, run_catching, CompileResult,
};

// ── The request classes ─────────────────────────────────────────────────────────

/// One header of a [`Request`], in declaration order.
///
/// A text header has a `value`. A secret header has the name of its secret (`secret`)
/// and the literal text before the value (`prefix`), never the value: a host that sends
/// the request itself puts the value of its own secret after the prefix. `repr` shows the
/// name, and the secret name and the prefix of a secret header; it never shows a value,
/// because a value can hold the text of a runtime variable or of a response.
#[pyclass(frozen, skip_from_py_object, module = "markdown_script")]
pub struct RequestHeader {
    #[pyo3(get)]
    name: String,
    #[pyo3(get)]
    value: Option<String>,
    #[pyo3(get)]
    secret: Option<String>,
    #[pyo3(get)]
    prefix: Option<String>,
}

#[pymethods]
impl RequestHeader {
    fn __repr__(&self) -> String {
        match (&self.secret, &self.prefix) {
            (Some(secret), Some(prefix)) => format!(
                "RequestHeader(name={:?}, secret={secret:?}, prefix={prefix:?})",
                self.name
            ),
            _ => format!("RequestHeader(name={:?})", self.name),
        }
    }
}

impl RequestHeader {
    /// A header of the need form of the core: `{name, value}` or `{name, secret, prefix}`.
    fn from_json(json: &Json) -> Self {
        let text = |key: &str| json.get(key).and_then(Json::as_str).map(str::to_owned);
        RequestHeader {
            name: text("name").unwrap_or_default(),
            value: text("value"),
            secret: text("secret"),
            prefix: text("prefix"),
        }
    }
}

/// One request of a need [`Step`]: a request that the core derived and that passed each
/// check of the step policy.
///
/// `id`, `method`, `template` (the URL as declared) and `origin` are the template form,
/// and `repr` and `str` show the template form only. `url` (the expanded URL), `headers`
/// and `body` are for a host that sends the request itself: show them to no other sink.
/// Python code can not construct the class.
#[pyclass(frozen, skip_from_py_object, module = "markdown_script")]
#[derive(Clone)]
pub struct Request {
    /// The request in the need form of the core ([`mds::Step::to_canonical_json`]).
    json: Map<String, Json>,
    /// The body bytes of the core request ([`mds::Request::body`]).
    body: Option<Vec<u8>>,
}

#[pymethods]
impl Request {
    /// The request ID: 64 lower-case hex digits.
    #[getter]
    fn id(&self) -> String {
        self.text("id")
    }

    /// `"GET"`, `"HEAD"`, `"POST"`, `"PUT"`, `"PATCH"`, `"DELETE"` or `"OPTIONS"`. Each
    /// method other than GET and HEAD is an effect method: the step sends it only with the
    /// method grant `allow_methods`.
    #[getter]
    fn method(&self) -> String {
        self.text("method")
    }

    /// The URL as declared, with its `{{…}}` text.
    #[getter]
    fn template(&self) -> String {
        self.text("template")
    }

    /// The origin of the request.
    #[getter]
    fn origin(&self) -> String {
        self.text("origin")
    }

    /// The expanded URL to send. For the sender only.
    #[getter]
    fn url(&self) -> String {
        self.text("url")
    }

    /// The headers in declaration order. For the sender only.
    #[getter]
    fn headers(&self) -> Vec<RequestHeader> {
        self.json
            .get("headers")
            .and_then(Json::as_array)
            .map(|headers| headers.iter().map(RequestHeader::from_json).collect())
            .unwrap_or_default()
    }

    /// The body bytes to send, or `None` for a request with no body. Only a request of an
    /// effect method can have a body. For the sender only.
    #[getter]
    fn body<'py>(&self, py: Python<'py>) -> Option<Bound<'py, PyBytes>> {
        self.body.as_deref().map(|body| PyBytes::new(py, body))
    }

    fn __repr__(&self) -> String {
        format!(
            "Request(id={:?}, method={:?}, template={:?}, origin={:?})",
            self.id(),
            self.method(),
            self.template(),
            self.origin(),
        )
    }
}

impl Request {
    /// A text field of the need form. The core writes each one.
    fn text(&self, key: &str) -> String {
        self.json
            .get(key)
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned()
    }
}

/// The value of one [`compile_step`]: a done step or a need step.
///
/// A done step (`kind == "done"`) has the `result`, a [`CompileResult`], no requests and
/// no `body_bytes_left`. A need step (`kind == "need"`) has no result, the `requests` to
/// send, and `body_bytes_left`: the body bytes that the state can still take. A host that
/// sends in parallel gives each send a share of it.
#[pyclass(frozen, skip_from_py_object, module = "markdown_script")]
pub struct Step {
    /// The canonical JSON form of the step ([`mds::Step::to_canonical_json`]).
    value: Json,
    /// The requests of a need step, in the order of the core; empty for a done step.
    requests: Vec<Request>,
}

impl Step {
    /// The step value of a core step: its canonical JSON form, and for a need step each
    /// request with its need form and its body bytes. The JSON form lists the requests in
    /// the order of the core.
    fn new(step: mds::Step, state: &FetchState) -> Result<Self, MdsError> {
        let bodies: Option<Vec<Option<Vec<u8>>>> = match &step {
            mds::Step::Need(requests) => Some(
                requests
                    .iter()
                    .map(|request| request.body().map(<[u8]>::to_vec))
                    .collect(),
            ),
            _ => None,
        };
        let value = step.to_canonical_json(state);
        let Some(bodies) = bodies else {
            return Ok(Step {
                value,
                requests: Vec::new(),
            });
        };
        let forms = value
            .get("requests")
            .and_then(Json::as_array)
            .ok_or(MdsError::Internal)?;
        if forms.len() != bodies.len() {
            return Err(MdsError::Internal);
        }
        let requests = forms
            .iter()
            .zip(bodies)
            .map(|(form, body)| match form {
                Json::Object(json) => Ok(Request {
                    json: json.clone(),
                    body,
                }),
                _ => Err(MdsError::Internal),
            })
            .collect::<Result<_, _>>()?;
        Ok(Step { value, requests })
    }
}

#[pymethods]
impl Step {
    /// `"done"` or `"need"`.
    #[getter]
    fn kind(&self) -> String {
        self.value
            .get("kind")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    /// The result of a done step, or `None` for a need step.
    #[getter]
    fn result(&self) -> Option<CompileResult> {
        self.value.get("result").map(|value| CompileResult {
            value: value.clone(),
        })
    }

    /// The requests of a need step, in the order of the core; empty for a done step.
    #[getter]
    fn requests(&self) -> Vec<Request> {
        self.requests.clone()
    }

    /// The body bytes that the state of a need step can still take, or `None` for a done
    /// step.
    #[getter]
    fn body_bytes_left(&self) -> Option<u64> {
        self.value.get("bodyBytesLeft").and_then(Json::as_u64)
    }

    fn __repr__(&self) -> String {
        match self.result() {
            Some(result) => format!("Step(kind=\"done\", result={})", result.__repr__()),
            None => {
                let requests: Vec<String> = self.requests.iter().map(Request::__repr__).collect();
                format!(
                    "Step(kind=\"need\", requests=[{}], body_bytes_left={})",
                    requests.join(", "),
                    self.body_bytes_left().unwrap_or_default(),
                )
            }
        }
    }
}

// ── Step inputs ─────────────────────────────────────────────────────────────────

/// Convert a step input, a network option or a fetch state, to JSON. A value that does not
/// convert fails with fixed text: a network option holds secret values and the run key,
/// and the text of the converter can show a value.
fn step_json(py: Python<'_>, value: &Bound<'_, PyAny>, field: &str) -> PyResult<Json> {
    depythonize(value)
        .map_err(|_| options_error(py, &format!("invalid {field}: a value is not a JSON value")))
}

/// The network grant of the `network` keyword of a compile function, or `None` when the
/// keyword is absent or `None`: then the network stays off. The driver makes its own run
/// key, so `run_key` is an unknown key ([`RunKeyRule::Refused`]).
pub(crate) fn driver_policy(
    py: Python<'_>,
    network: Option<&Bound<'_, PyAny>>,
) -> PyResult<Option<NetworkPolicy>> {
    let Some(value) = network.filter(|value| !value.is_none()) else {
        return Ok(None);
    };
    let json = step_json(py, value, "network")?;
    run_catching(py, move || {
        NetworkOptions::from_json(&json, NetworkKeys::PYTHON, RunKeyRule::Refused)
            .map(NetworkOptions::into_policy)
    })
    .map(Some)
}

/// The network grant of [`compile_step`]: the `network` option with its run key
/// ([`RunKeyRule::Required`]).
fn step_context(py: Python<'_>, network: &Bound<'_, PyAny>) -> PyResult<FetchContext> {
    let json = step_json(py, network, "network")?;
    run_catching(py, move || {
        let (policy, key) =
            NetworkOptions::from_json(&json, NetworkKeys::PYTHON, RunKeyRule::Required)?
                .into_parts();
        // The required rule gives a run key or an error.
        Ok(FetchContext::new(policy, key.ok_or(MdsError::Internal)?))
    })
}

/// The fetch state of a step: the start state when `state` is absent or `None`.
fn step_state(py: Python<'_>, state: Option<&Bound<'_, PyAny>>) -> PyResult<FetchState> {
    let Some(value) = state.filter(|value| !value.is_none()) else {
        return Ok(FetchState::new());
    };
    let json = step_json(py, value, "state")?;
    run_catching(py, move || FetchState::from_json(&json))
}

// ── The round driver ────────────────────────────────────────────────────────────

/// Run the step compiles of one compile to the end with the grant `policy`, over the
/// sender of mds-fetch with this policy and no host root, and with a new run key.
///
/// The caller runs it inside `run_catching`, so the GIL is released for the whole loop.
/// The driver keeps the rules of the CLI: the run cap, one deadline for the network work
/// of the compile, and the body share of each send.
pub(crate) fn drive(
    policy: NetworkPolicy,
    step: impl FnMut(&FetchContext, &FetchState) -> Result<mds::Step, MdsError>,
) -> Result<mds::CompileResult, MdsError> {
    // With no host root, the sender setup does not fail.
    let fetcher = Fetcher::new(Arc::new(policy.clone()), &[]).map_err(|_| MdsError::Internal)?;
    Driver::for_new_run(policy, fetcher)
        .map_err(|reason| MdsError::Io {
            message: format!("cannot start the network sender: {reason}"),
        })?
        .drive(step)
}

// ── compile_step ────────────────────────────────────────────────────────────────

/// Run one step compile of an MDS source string: the start or the resume of a compile
/// with URL data entries.
///
/// Each call derives every request again from the source and binds the responses of
/// `state`. A host sends each request of a need step itself, adds each response under its
/// request ID, and calls again with the same arguments until the step is done. Each check
/// runs again on each call.
///
/// `vars`, `base_path`, `source_map` and `sources_content` are as for `compile`.
/// `network` is required: `{"allow": [...], "allow_imports": bool, "secrets": {...},
/// "run_key": str, "allow_methods": [...], "strict_origins": bool}`
/// ([`mds::NetworkOptions::from_json`], Python spelling). `run_key` is 64 lower-case hex
/// digits: make one random key for each compile and keep it for every step of that
/// compile. Never log it. `state` is the fetch state as a `dict`, the start state when
/// `None` ([`mds::FetchState::from_json`]).
///
/// Returns a [`Step`]. Each option error is raised before the compile starts; a bad
/// network option or state is `mds::invalid_options`, and its message shows no value.
#[pyfunction]
#[pyo3(signature = (source, *, vars=None, base_path=None, network, state=None, source_map=false, sources_content=false, **kwargs))]
#[allow(clippy::too_many_arguments)] // one parameter for each keyword argument
pub(crate) fn compile_step(
    py: Python<'_>,
    source: String,
    vars: Option<Bound<'_, PyAny>>,
    base_path: Option<PathBuf>,
    network: Bound<'_, PyAny>,
    state: Option<Bound<'_, PyAny>>,
    source_map: bool,
    sources_content: bool,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Step> {
    reject_unknown_kwargs("compile_step", kwargs)?;
    check_source_size(py, &source)?;
    check_base_path(py, &base_path)?;
    let vars = extract_vars(py, vars.as_ref())?;
    let compile_opts = extract_compile_options(py, source_map, sources_content)?;
    let ctx = step_context(py, &network)?;
    let state = step_state(py, state.as_ref())?;
    run_catching(py, move || {
        let step = mds::compile_step_str(
            &source,
            base_path.as_deref(),
            vars,
            compile_opts,
            &ctx,
            &state,
        )?;
        Step::new(step, &state)
    })
}
