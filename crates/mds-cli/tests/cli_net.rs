//! End-to-end tests of the network of `mds build` (#405): `--allow-net`, the `mds.json`
//! `network` section that can only narrow it, the import opt-in, host secrets, host
//! roots, the proxy variables, and the commands that never send.
//!
//! Every listener is a thread on `127.0.0.1:0` in this process. Each check that a
//! listener got no connection has a control in the same test that shows the listener
//! taking a connection first.

mod common;
use common::{count_occurrences, header_value, mds_bin, read_head, read_request, ChildGuard};

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, MAIN_SEPARATOR_STR};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair, KeyUsagePurpose};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

/// The poll interval of a listener thread.
const POLL: Duration = Duration::from_millis(5);
/// The longest life of a listener thread.
const LIFE: Duration = Duration::from_secs(60);
/// The longest wait for a command that must stop at its argument parse.
const PARSE_WAIT: Duration = Duration::from_secs(10);
/// The body of a plain answer, and the output of `{{u.n}}` over it.
const BODY: &str = r#"{"n": 1}"#;
const RENDERED: &str = "1\n";
/// The secret value of the secret tests. It must never reach stderr.
const SECRET: &str = "planted-secret-405";
/// The environment variable that holds [`SECRET`] for the child.
const SECRET_VAR: &str = "MDS_TEST_NET_TOKEN";
/// The YAML body of the effect tests, and the JSON text that the core sends for it.
const EFFECT_BODY: &str = "{note: fixed}";
const EFFECT_BODY_JSON: &str = r#"{"note":"fixed"}"#;
/// A value that a runtime variable puts in a request body. It must never reach stderr
/// or stdout.
const BODY_MARKER: &str = "planted-body-marker-405";

// ── Listeners ────────────────────────────────────────────────────────────────

/// What a listener saw.
#[derive(Debug, Default)]
struct Seen {
    connections: usize,
    /// The text of each request: the head, and for a plain listener the body after it.
    requests: Vec<String>,
}

/// A listener thread on `127.0.0.1:0`. `serve` handles each connection and gives the
/// request text that it read.
struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    seen: Arc<Mutex<Seen>>,
    thread: JoinHandle<()>,
}

impl Server {
    fn start(serve: impl Fn(TcpStream) -> Option<String> + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Seen::default()));
        let (flag, record) = (Arc::clone(&stop), Arc::clone(&seen));
        let thread = thread::spawn(move || {
            let end = Instant::now() + LIFE;
            // Accept until a stop, then take every connection still in the backlog.
            while Instant::now() < end {
                match listener.accept() {
                    Ok((stream, _)) => {
                        record.lock().unwrap().connections += 1;
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(5)))
                            .unwrap();
                        if let Some(request) = serve(stream) {
                            record.lock().unwrap().requests.push(request);
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        if flag.load(Ordering::SeqCst) {
                            break;
                        }
                        thread::sleep(POLL);
                    }
                    Err(e) => panic!("accept failed: {e}"),
                }
            }
        });
        Self {
            port,
            stop,
            seen,
            thread,
        }
    }

    /// A plain HTTP listener: `reply` gives the answer to a request (the head and the
    /// body), or `None` to close with no answer.
    fn plain(reply: impl Fn(&str) -> Option<Vec<u8>> + Send + 'static) -> Self {
        Self::start(move |mut stream| {
            let request = read_request(&mut stream).ok()?;
            if let Some(bytes) = reply(&request) {
                let _ = stream.write_all(&bytes);
                let _ = stream.flush();
            }
            Some(request)
        })
    }

    /// A plain listener that reads the head of each request and closes, with the body
    /// unread and no answer: the close resets the connection.
    fn reset() -> Self {
        Self::start(|mut stream| read_head(&mut stream).ok())
    }

    /// A plain listener that answers every request with 200 and [`BODY`].
    fn ok() -> Self {
        Self::plain(|_| Some(answer("200 OK", "", BODY)))
    }

    /// A TLS listener that presents the server certificate of `pki`.
    fn tls(pki: &Pki, reply: impl Fn(&str) -> Option<Vec<u8>> + Send + 'static) -> Self {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![pki.server.clone()], pki.key.clone_key())
            .unwrap();
        let config = Arc::new(config);
        Self::start(move |stream| {
            let connection = ServerConnection::new(Arc::clone(&config)).ok()?;
            let mut tls = StreamOwned::new(connection, stream);
            // A failed handshake ends the read: the client refused the certificate.
            let head = read_head(&mut tls).ok().filter(|head| !head.is_empty())?;
            if let Some(bytes) = reply(&head) {
                let _ = tls.write_all(&bytes);
            }
            tls.conn.send_close_notify();
            let _ = tls.flush();
            Some(head)
        })
    }

    /// The connections until now.
    fn connections(&self) -> usize {
        self.seen.lock().unwrap().connections
    }

    /// Stop the listener and give what it saw. It takes every connection that completed
    /// before the stop, so a count with no new connection means that none came.
    fn stop(self) -> Seen {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.join().unwrap();
        Arc::try_unwrap(self.seen).unwrap().into_inner().unwrap()
    }
}

/// The number of requests in `seen` that start with the request line of `method`.
fn count_method(seen: &Seen, method: &str) -> usize {
    let line = format!("{method} ");
    seen.requests
        .iter()
        .filter(|request| request.starts_with(&line))
        .count()
}

/// An HTTP/1.1 answer with `status`, the extra header lines `headers` and `body`.
fn answer(status: &str, headers: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// A test CA, its PEM text, and a server certificate and key that the CA signed.
struct Pki {
    ca_pem: String,
    server: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}

/// A CA and a certificate for `127.0.0.1`, made now: the repository holds no key.
fn pki() -> Pki {
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let ca = CertifiedIssuer::self_signed(ca_params, KeyPair::generate().unwrap()).unwrap();
    let key = KeyPair::generate().unwrap();
    let server = CertificateParams::new(vec!["127.0.0.1".to_owned()])
        .unwrap()
        .signed_by(&key, &ca)
        .unwrap();
    Pki {
        ca_pem: ca.pem(),
        server: server.der().clone(),
        key: PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
    }
}

// ── Projects and runs ────────────────────────────────────────────────────────

/// A project directory (a `.mdsroot` marker) that holds `files`.
fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".mdsroot"), "").unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    dir
}

/// A module with one request-map entry `u` for `url`, that renders `{{u.n}}`.
fn entry_module(url: &str) -> String {
    format!("---\ndata:\n  u:\n    url: \"{url}\"\n---\n{{{{u.n}}}}\n")
}

/// A module with one request-map entry `u` that sends `method` to `url`, with the YAML
/// `body` when it is not empty, and that renders `{{u.n}}`.
fn effect_module(url: &str, method: &str, body: &str) -> String {
    let body = if body.is_empty() {
        String::new()
    } else {
        format!("    body: {body}\n")
    };
    format!("---\ndata:\n  u:\n    url: \"{url}\"\n    method: {method}\n{body}---\n{{{{u.n}}}}\n")
}

/// The allow item of a plain listener.
fn http_item(server: &Server) -> String {
    format!("http://127.0.0.1:{}", server.port)
}

/// A plain URL at a listener.
fn http_url(server: &Server, path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", server.port)
}

/// `mds <args>` in `dir`, with no stdin and no proxy variable.
fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = mds_bin();
    cmd.current_dir(dir).args(args).stdin(Stdio::null());
    for var in PROXY_VARS {
        cmd.env_remove(var);
    }
    cmd
}

fn run(dir: &Path, args: &[&str]) -> Output {
    command(dir, args).output().unwrap()
}

/// `mds build main.mds -o - --allow-net <items>` in `dir`, with `extra` args.
fn build(dir: &Path, items: &[&str], extra: &[&str]) -> Output {
    let allow = items.join(",");
    let mut args = vec!["build", "main.mds", "-o", "-", "--allow-net", &allow];
    args.extend_from_slice(extra);
    run(dir, &args)
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The exit code and the stdout of `out`.
fn code_and_stdout(out: &Output) -> (Option<i32>, String) {
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

/// `text` without whitespace or miette's frame marker, so that a message miette wrapped
/// compares equal to the unwrapped one.
fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{2502}')
        .collect()
}

/// Assert that `out` is a success that printed [`RENDERED`].
fn assert_rendered(out: &Output, what: &str) {
    assert_eq!(
        code_and_stdout(out),
        (Some(0), RENDERED.to_owned()),
        "{what}; stderr: {}",
        stderr_of(out)
    );
}

/// Assert that `out` failed with exit 2, `code` and a message that holds `text`.
fn assert_fails(out: &Output, code: &str, text: &str) {
    let stderr = stderr_of(out);
    assert_eq!(code_and_stdout(out), (Some(2), String::new()), "{stderr}");
    assert!(stderr.contains(code), "expected {code}: {stderr}");
    assert!(
        squash(&stderr).contains(&squash(text)),
        "expected {text:?}: {stderr}"
    );
}

/// Assert that neither stream of `out` holds the planted secret value. The messages
/// are fixed text, so a failure does not show the value.
fn assert_no_secret(out: &Output) {
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains(SECRET),
        "stdout must not show the secret value"
    );
    assert!(
        !stderr_of(out).contains(SECRET),
        "stderr must not show the secret value"
    );
}

/// Assert that neither stream of `out` holds [`BODY_MARKER`]. The messages are fixed
/// text, so a failure does not show the value.
fn assert_no_body_marker(out: &Output) {
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains(BODY_MARKER),
        "stdout must not show the body value"
    );
    assert!(
        !stderr_of(out).contains(BODY_MARKER),
        "stderr must not show the body value"
    );
}

/// The proxy variables of common HTTP clients, in both letter cases.
const PROXY_VARS: [&str; 8] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

// ── TP-84, TP-85, TP-99: the flag and mds.json ──────────────────────────────

/// TP-84: with no `--allow-net`, an `mds.json` that allows the listener opens nothing:
/// the build fails with `mds::network_denied`, exit 2, and the listener gets no
/// connection. Control: `--allow-net` with the same origin sends once.
#[test]
fn no_flag_opens_no_connection_whatever_mds_json_allows() {
    let server = Server::ok();
    let config = format!(
        "{{\"network\": {{\"allow\": [\"{}\"]}}}}",
        http_item(&server)
    );
    let dir = project(&[
        ("main.mds", &entry_module(&http_url(&server, "/u"))),
        ("mds.json", &config),
    ]);

    assert_rendered(&build(dir.path(), &[&http_item(&server)], &[]), "control");
    assert_eq!(server.connections(), 1, "control: the flag sends once");

    let out = run(dir.path(), &["build", "main.mds", "-o", "-"]);
    assert_fails(
        &out,
        "mds::network_denied",
        "network access denied for data entries: \"main.mds\", entry \"u\"",
    );
    assert_eq!(server.stop().connections, 1, "no flag: no connection");
}

/// TP-85: an `mds.json` allow list wider than `--allow-net` fails with
/// `mds::invalid_options` and names the item, and `allow_imports: true` without
/// `--allow-net-imports` fails and names the key; a narrower list refuses the origin
/// that it drops. Each sends nothing. Control: equal lists send once.
#[test]
fn mds_json_can_only_narrow_the_flag() {
    let target = Server::ok();
    let other = Server::ok();
    let items = [http_item(&other), http_item(&target)];
    let flags = [items[0].as_str(), items[1].as_str()];
    let dir = project(&[("main.mds", &entry_module(&http_url(&target, "/u")))]);
    let with_config = |config: &str| {
        fs::write(dir.path().join("mds.json"), config).unwrap();
        build(dir.path(), &flags, &[])
    };

    let equal = format!(
        "{{\"network\": {{\"allow\": [\"{}\", \"{}\"]}}}}",
        items[0], items[1]
    );
    assert_rendered(&with_config(&equal), "control: equal lists");
    assert_eq!(target.connections(), 1, "control: equal lists send once");

    let wider = format!(
        "{{\"network\": {{\"allow\": [\"{}\", \"{}\", \"http://127.0.0.1:9\"]}}}}",
        items[0], items[1]
    );
    assert_fails(
        &with_config(&wider),
        "mds::invalid_options",
        &format!(
            ".{MAIN_SEPARATOR_STR}mds.json network.allow[2]: the item permits a request \
             that the --allow-net list refuses"
        ),
    );
    let imports = format!(
        "{{\"network\": {{\"allow\": [\"{}\"], \"allow_imports\": true}}}}",
        items[1]
    );
    assert_fails(
        &with_config(&imports),
        "mds::invalid_options",
        &format!(
            ".{MAIN_SEPARATOR_STR}mds.json network.allow_imports: true needs --allow-net-imports"
        ),
    );
    let narrower = format!("{{\"network\": {{\"allow\": [\"{}\"]}}}}", items[0]);
    assert_fails(
        &with_config(&narrower),
        "mds::network_denied",
        &format!(
            "\"main.mds\", entry \"u\", URL \"{}\", origin \"{}\": allow-list: the origin is not in the allow list",
            http_url(&target, "/u"),
            items[1]
        ),
    );
    assert_eq!(target.stop().connections, 1, "no refused run sends");
    assert_eq!(other.stop().connections, 0);
}

/// TP-99: an unknown key in the `network` section fails config loading and sends
/// nothing. Control: without the section, the request is sent.
#[test]
fn an_unknown_network_key_fails_and_sends_nothing() {
    let server = Server::ok();
    let dir = project(&[("main.mds", &entry_module(&http_url(&server, "/u")))]);
    let item = http_item(&server);

    assert_rendered(&build(dir.path(), &[&item], &[]), "control: no section");
    assert_eq!(server.connections(), 1);

    let config = format!("{{\"network\": {{\"allow\": [\"{item}\"], \"allow_all\": true}}}}");
    fs::write(dir.path().join("mds.json"), config).unwrap();
    let out = build(dir.path(), &[&item], &[]);
    let stderr = stderr_of(&out);
    assert_eq!(code_and_stdout(&out), (Some(1), String::new()), "{stderr}");
    assert!(
        stderr.contains("invalid mds.json") && stderr.contains("unknown field `allow_all`"),
        "{stderr}"
    );
    assert_eq!(
        server.stop().connections,
        1,
        "the refused config sends nothing"
    );
}

// ── TP-87, TP-88, TP-95..TP-98: requests ────────────────────────────────────

/// TP-87: a redirect to an origin that is not in the allow list fails with
/// `mds::network_denied` (`redirect-check`), and its target gets no connection.
/// Control: with the target in the list, the redirect is followed once.
#[test]
fn a_redirect_to_an_unlisted_origin_fails_with_no_connection() {
    let target = Server::ok();
    let location = http_url(&target, "/to");
    let start = Server::plain(move |_| {
        Some(answer(
            "302 Found",
            &format!("Location: {location}\r\n"),
            "",
        ))
    });
    let dir = project(&[("main.mds", &entry_module(&http_url(&start, "/from")))]);

    assert_rendered(
        &build(dir.path(), &[&http_item(&start), &http_item(&target)], &[]),
        "control: a listed target",
    );
    assert_eq!(
        target.connections(),
        1,
        "control: the redirect is followed once"
    );

    assert_fails(
        &build(dir.path(), &[&http_item(&start)], &[]),
        "mds::network_denied",
        "redirect-check: the redirect target is not in the allow list",
    );
    assert_eq!(
        target.stop().connections,
        1,
        "the unlisted target gets nothing"
    );
    assert_eq!(start.stop().connections, 2);
}

/// The source of the secret tests: `a` sends the host secret `TOKEN` to the TLS
/// listener, and `b` puts a value of its response in the URL of the second listener.
fn secret_chain(tls_port: u16, path: &str, next: &Server) -> String {
    format!(
        "---\ndata:\n  a:\n    url: \"https://127.0.0.1:{tls_port}{path}\"\n    headers:\n      Authorization: {{secret: TOKEN, prefix: \"Bearer \"}}\n  b:\n    url: \"{}/{{{{a.x}}}}\"\n---\n{{{{b.n}}}}\n",
        http_url(next, "/b")
    )
}

/// TP-88, TP-98: a listener that echoes the secret header fails the response check
/// (`mds::network_denied`), the second listener of the chain gets no connection, and
/// stderr holds no secret value. A TLS listener with a CA that the sender does not know
/// fails with `mds::network`. Controls: with `--tls-root`, a fixed answer reaches the
/// second listener once, and the bound listener got the secret.
#[test]
fn an_echoed_secret_stops_the_chain_and_tls_needs_the_host_root() {
    let pki = pki();
    let tls = Server::tls(&pki, |head| {
        let x = if head.starts_with("GET /echo ") {
            header_value(head, "authorization").unwrap_or("").to_owned()
        } else {
            "fixed".to_owned()
        };
        Some(answer("200 OK", "", &format!("{{\"x\": \"{x}\"}}")))
    });
    let next = Server::ok();
    let tls_origin = format!("https://127.0.0.1:{}", tls.port);
    let dir = project(&[
        ("echo.mds", &secret_chain(tls.port, "/echo", &next)),
        ("fixed.mds", &secret_chain(tls.port, "/fixed", &next)),
        ("ca.pem", &pki.ca_pem),
    ]);
    let allow = format!("{tls_origin},{}", http_item(&next));
    let secret = format!("TOKEN=env:{SECRET_VAR}@{tls_origin}");
    let send = |source: &str, roots: bool| {
        let mut args = vec!["build", source, "-o", "-", "--allow-net", &allow];
        args.extend_from_slice(&["--secret", &secret]);
        if roots {
            args.extend_from_slice(&["--tls-root", "ca.pem"]);
        }
        command(dir.path(), &args)
            .env(SECRET_VAR, SECRET)
            .output()
            .unwrap()
    };

    // Check for the value first in each run, with a fixed message, so that no failure
    // message below can show it.
    let out = send("fixed.mds", true);
    assert_no_secret(&out);
    assert_rendered(&out, "control: a fixed answer");
    assert_eq!(
        next.connections(),
        1,
        "control: the chain reaches the second listener"
    );

    let out = send("echo.mds", true);
    assert_no_secret(&out);
    assert_fails(
        &out,
        "mds::network_denied",
        "response-check: the response holds the value of a host secret",
    );

    let out = send("fixed.mds", false);
    assert_no_secret(&out);
    assert_fails(&out, "mds::network", "the TLS handshake failed");

    assert_eq!(
        next.stop().connections,
        1,
        "no refused run reaches the second listener"
    );
    // Each head holds the secret header, so these messages are fixed text.
    let seen = tls.stop();
    let bound = format!("Bearer {SECRET}");
    assert_eq!(
        seen.requests.len(),
        2,
        "the bound listener must get two requests"
    );
    assert!(
        seen.requests
            .iter()
            .all(|head| header_value(head, "authorization") == Some(bound.as_str())),
        "the bound listener must get the secret header"
    );
}

/// TP-95: an origin that is not in the allow list fails with `mds::network_denied`
/// (`allow-list`), exit 2, and sends nothing; a listed listener that closes with no
/// answer fails with `mds::network`, exit 2. Control: the listed origin sends once.
#[test]
fn an_unlisted_origin_is_denied_and_no_answer_is_a_network_failure() {
    let server = Server::ok();
    let silent = Server::plain(|_| None);
    let dir = project(&[("main.mds", &entry_module(&http_url(&server, "/u")))]);

    assert_rendered(&build(dir.path(), &[&http_item(&server)], &[]), "control");
    assert_eq!(server.connections(), 1);
    assert_fails(
        &build(dir.path(), &[&http_item(&silent)], &[]),
        "mds::network_denied",
        "allow-list: the origin is not in the allow list",
    );
    assert_eq!(
        server.stop().connections,
        1,
        "the unlisted origin gets nothing"
    );

    fs::write(
        dir.path().join("main.mds"),
        entry_module(&http_url(&silent, "/u")),
    )
    .unwrap();
    let out = build(dir.path(), &[&http_item(&silent)], &[]);
    let stderr = stderr_of(&out);
    assert_eq!(code_and_stdout(&out), (Some(2), String::new()), "{stderr}");
    assert!(stderr.contains("mds::network"), "{stderr}");
    assert!(!stderr.contains("mds::network_denied"), "{stderr}");
    assert_eq!(silent.stop().connections, 1);
}

/// TP-96: a response value in the URL of the next request, which gets 404, is absent
/// from stderr. Control: stderr names the URL template, and the listener got the value.
#[test]
fn a_response_value_in_a_failed_url_never_reaches_stderr() {
    const MARKER: &str = "marker-from-response-405";
    let first = Server::plain(|_| Some(answer("200 OK", "", &format!("{{\"x\": \"{MARKER}\"}}"))));
    let second = Server::plain(|_| Some(answer("404 Not Found", "", "")));
    let template = format!("{}/{{{{a.x}}}}", http_url(&second, "/b"));
    let source = format!(
        "---\ndata:\n  a:\n    url: \"{}\"\n  b:\n    url: \"{template}\"\n---\n{{{{b.n}}}}\n",
        http_url(&first, "/a")
    );
    let dir = project(&[("main.mds", &source)]);

    let out = build(dir.path(), &[&http_item(&first), &http_item(&second)], &[]);
    // Check for the value first, with fixed messages, so that no failure message below
    // can show it. The request head holds the value, so its messages are fixed too.
    assert!(
        !stderr_of(&out).contains(MARKER),
        "stderr must not show the response value"
    );
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains(MARKER),
        "stdout must not show the response value"
    );
    assert_fails(&out, "mds::network", &format!("URL \"{template}\""));
    assert!(
        squash(&stderr_of(&out)).contains("theserveransweredwithHTTPstatus404"),
        "stderr must name the status of the answer"
    );
    let seen = second.stop();
    assert_eq!(
        seen.requests.len(),
        1,
        "the second listener must get one request"
    );
    assert!(
        seen.requests[0].starts_with(&format!("GET /b/{MARKER} ")),
        "control: the second listener must get the response value"
    );
    first.stop();
}

/// TP-96, the lint JSON: `mds lint --format json` of a project whose next URL holds a
/// response value shows no response value. Lint reads the declarations and sends
/// nothing, so its JSON names the entry of the URL template, with a span on its key.
/// Non-vacuity: `mds build --allow-net` of the same project first sends the value in the
/// URL of the next request. Test-side control: the same check finds the value when a
/// declaration of the project holds it.
#[test]
fn the_lint_json_names_the_entry_of_a_failed_url_and_no_response_value() {
    const MARKER: &str = "marker_from_response_405";
    let first = Server::plain(|_| Some(answer("200 OK", "", &format!("{{\"x\": \"{MARKER}\"}}"))));
    let second = Server::plain(|_| Some(answer("404 Not Found", "", "")));
    let template = format!("{}/{{{{a.x}}}}", http_url(&second, "/b"));
    let source = format!(
        "---\ndata:\n  a:\n    url: \"{}\"\n  b:\n    url: \"{template}\"\n---\n{{{{b.n}}}}\n",
        http_url(&first, "/a")
    );
    let dir = project(&[("main.mds", &source)]);
    // Check for the value first in each run, with fixed messages, so that no failure
    // message below can show it.
    let lint_json = |dir: &Path| {
        let out = run(dir, &["lint", "main.mds", "--format", "json"]);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        (stdout, stderr_of(&out))
    };

    let out = build(dir.path(), &[&http_item(&first), &http_item(&second)], &[]);
    assert!(
        !stderr_of(&out).contains(MARKER),
        "the build stderr must not show the response value"
    );
    assert_fails(&out, "mds::network", &format!("URL \"{template}\""));
    let seen = second.stop();
    assert!(
        seen.requests.len() == 1 && seen.requests[0].starts_with(&format!("GET /b/{MARKER} ")),
        "non-vacuity: the next request must hold the response value"
    );
    first.stop();

    let (stdout, stderr) = lint_json(dir.path());
    assert!(
        !stdout.contains(MARKER),
        "the lint JSON must not show the response value"
    );
    assert!(
        !stderr.contains(MARKER),
        "the lint stderr must not show the response value"
    );
    let json: serde_json::Value =
        serde_json::from_str(&stdout).expect("lint --format json must give JSON");
    assert!(
        !json.to_string().contains(MARKER),
        "the decoded lint JSON must not show the response value"
    );
    let diagnostics = json["files"][0]["diagnostics"]
        .as_array()
        .expect("the lint JSON must list the diagnostics of main.mds");
    let messages: Vec<&str> = diagnostics
        .iter()
        .filter_map(|d| d["message"].as_str())
        .collect();
    assert_eq!(
        messages,
        [
            "Data entry 'a' requests an http URL.",
            "Data entry 'b' requests an http URL."
        ],
        "control: the lint JSON names the entry of each URL"
    );
    let offset = diagnostics[1]["span"]["offset"]
        .as_u64()
        .and_then(|offset| usize::try_from(offset).ok())
        .expect("the finding of b must have a span");
    assert_eq!(
        source.get(offset..offset + 2),
        Some("b:"),
        "control: the span of b is on its key"
    );

    let declared = source
        .replace("  b:\n", &format!("  {MARKER}:\n"))
        .replace("{{b.n}}", &format!("{{{{{MARKER}.n}}}}"));
    let declared = project(&[("main.mds", &declared)]);
    let (stdout, _) = lint_json(declared.path());
    assert!(
        stdout.contains(&format!("Data entry '{MARKER}' requests an http URL.")),
        "control: the check finds the value in a declaration"
    );
}

/// TP-97: a URL entry of an imported module fails without `--allow-net-imports`
/// (`import-opt-in`) and sends nothing. Control: with the opt-in it sends once.
#[test]
fn an_imported_url_entry_needs_the_import_opt_in() {
    let server = Server::ok();
    let dir = project(&[
        ("main.mds", "@import \"./lib.mds\" as lib\n@include lib\n"),
        ("lib.mds", &entry_module(&http_url(&server, "/lib"))),
    ]);
    let item = http_item(&server);

    assert_rendered(
        &build(dir.path(), &[&item], &["--allow-net-imports"]),
        "control: the opt-in",
    );
    assert_eq!(server.connections(), 1);
    assert_fails(
        &build(dir.path(), &[&item], &[]),
        "mds::network_denied",
        "import-opt-in: a network entry of an imported module needs the import opt-in",
    );
    assert_eq!(server.stop().connections, 1, "no opt-in: no connection");
}

/// The proxy variables of the child change no target: the request goes to the listed
/// listener, and the proxy listener gets no connection. Test-side control: a connection
/// to the proxy listener is seen.
#[test]
fn proxy_variables_change_no_target() {
    let target = Server::ok();
    let proxy = Server::plain(|_| Some(answer("200 OK", "", r#"{"n": 2}"#)));
    drop(TcpStream::connect(("127.0.0.1", proxy.port)).unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    while proxy.connections() == 0 && Instant::now() < deadline {
        thread::sleep(POLL);
    }
    assert_eq!(
        proxy.connections(),
        1,
        "control: the proxy listener sees a connection"
    );

    let dir = project(&[("main.mds", &entry_module(&http_url(&target, "/u")))]);
    let allow = http_item(&target);
    let mut cmd = command(
        dir.path(),
        &["build", "main.mds", "-o", "-", "--allow-net", &allow],
    );
    let proxy_url = http_url(&proxy, "");
    for var in PROXY_VARS {
        if !var.eq_ignore_ascii_case("NO_PROXY") {
            cmd.env(var, &proxy_url);
        }
    }
    assert_rendered(&cmd.output().unwrap(), "the target answers");
    assert_eq!(target.stop().connections, 1);
    assert_eq!(proxy.stop().connections, 1, "the proxy gets no request");
}

/// A stdin build and a directory build send too: stdin through the string step
/// compile, a directory build once per file, each file pinned to its walk entry.
#[test]
fn stdin_and_directory_builds_send() {
    let server = Server::ok();
    let module = entry_module(&http_url(&server, "/u"));
    let dir = project(&[("a.mds", &module), ("b.mds", &module)]);
    let item = http_item(&server);

    let mut child = command(dir.path(), &["build", "-", "--allow-net", &item])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(module.as_bytes())
        .unwrap();
    assert_rendered(&child.wait_with_output().unwrap(), "stdin");
    assert_eq!(server.connections(), 1);

    let out = run(dir.path(), &["build", ".", "--allow-net", &item]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr_of(&out));
    for name in ["a.md", "b.md"] {
        assert_eq!(fs::read_to_string(dir.path().join(name)).unwrap(), RENDERED);
    }
    assert_eq!(server.stop().connections, 3);
}

// ── TP-101..TP-105, TP-131, TP-135, TP-142: effect methods ──────────────────

/// TP-101: a POST entry with `--allow-net` and no `--allow-methods` fails with
/// `mds::network_denied` (`method`) and opens no connection. Control: with
/// `--allow-methods=POST` the listener gets one POST with the body.
#[test]
fn an_effect_method_needs_the_method_grant() {
    let server = Server::ok();
    let url = http_url(&server, "/u");
    let dir = project(&[("main.mds", &effect_module(&url, "POST", EFFECT_BODY))]);
    let item = http_item(&server);

    assert_rendered(
        &build(dir.path(), &[&item], &["--allow-methods=POST"]),
        "control: the method grant",
    );
    assert_eq!(server.connections(), 1, "control: the grant sends once");
    assert_fails(
        &build(dir.path(), &[&item], &[]),
        "mds::network_denied",
        "method: the method is not in the method grant of the host",
    );
    let seen = server.stop();
    assert_eq!(seen.connections, 1, "no method grant: no connection");
    assert_eq!(count_method(&seen, "POST"), 1, "control: one POST");
    assert!(
        seen.requests[0].starts_with("POST /u ")
            && seen.requests[0].ends_with(&format!("\r\n\r\n{EFFECT_BODY_JSON}")),
        "control: the POST holds the JSON body"
    );
}

/// TP-101: a POST is sent once. An answer of 302 fails with `mds::network`, and the
/// redirect target gets no connection; a reset fails with `mds::network`, and the
/// listener gets no second connection. Control: a GET to the same 302 listener follows
/// the redirect once.
#[test]
fn an_effect_request_follows_no_redirect_and_is_not_sent_again() {
    let target = Server::ok();
    let location = http_url(&target, "/to");
    let start = Server::plain(move |_| {
        Some(answer(
            "302 Found",
            &format!("Location: {location}\r\n"),
            "",
        ))
    });
    let items = [http_item(&start), http_item(&target)];
    let flags = [items[0].as_str(), items[1].as_str()];
    let from = http_url(&start, "/from");
    let dir = project(&[("main.mds", &entry_module(&from))]);

    assert_rendered(&build(dir.path(), &flags, &[]), "control: a GET follows");
    assert_eq!(target.connections(), 1, "control: the GET follows once");

    fs::write(
        dir.path().join("main.mds"),
        effect_module(&from, "POST", EFFECT_BODY),
    )
    .unwrap();
    assert_fails(
        &build(dir.path(), &flags, &["--allow-methods=POST"]),
        "mds::network",
        "the server answered with HTTP status 302",
    );
    assert_eq!(target.stop().connections, 1, "a POST follows no redirect");
    let seen = start.stop();
    assert_eq!(seen.connections, 2, "the 302 listener gets one POST");
    assert_eq!(count_method(&seen, "POST"), 1);

    let reset = Server::reset();
    fs::write(
        dir.path().join("main.mds"),
        effect_module(&http_url(&reset, "/u"), "POST", EFFECT_BODY),
    )
    .unwrap();
    let out = build(dir.path(), &[&http_item(&reset)], &["--allow-methods=POST"]);
    let stderr = stderr_of(&out);
    assert_eq!(code_and_stdout(&out), (Some(2), String::new()), "{stderr}");
    assert!(stderr.contains("mds::network"), "{stderr}");
    assert!(!stderr.contains("mds::network_denied"), "{stderr}");
    assert_eq!(
        reset.stop().connections,
        1,
        "a reset POST is not sent again"
    );
}

/// TP-102: a level with a GET and a POST sends the POST only after the GET: a GET that
/// gets 500 fails the build with `mds::network`, and the POST listener gets no
/// connection. Control: with a GET answer of 200 the POST is sent once.
#[test]
fn an_effect_request_waits_for_the_other_requests_of_its_level() {
    let reads = Server::ok();
    let failing = Server::plain(|_| Some(answer("500 Internal Server Error", "", "")));
    let writes = Server::ok();
    let source = |read: &Server| {
        format!(
            "---\ndata:\n  g:\n    url: \"{}\"\n  p:\n    url: \"{}\"\n    method: POST\n    body: {EFFECT_BODY}\n---\n{{{{g.n}}}} {{{{p.n}}}}\n",
            http_url(read, "/g"),
            http_url(&writes, "/p")
        )
    };
    let dir = project(&[("main.mds", &source(&reads))]);
    let items = [http_item(&reads), http_item(&failing), http_item(&writes)];
    let flags = [items[0].as_str(), items[1].as_str(), items[2].as_str()];

    let out = build(dir.path(), &flags, &["--allow-methods=POST"]);
    assert_eq!(
        code_and_stdout(&out),
        (Some(0), "1 1\n".to_owned()),
        "control: {}",
        stderr_of(&out)
    );
    assert_eq!(writes.connections(), 1, "control: the POST is sent once");

    fs::write(dir.path().join("main.mds"), source(&failing)).unwrap();
    assert_fails(
        &build(dir.path(), &flags, &["--allow-methods=POST"]),
        "mds::network",
        "the server answered with HTTP status 500",
    );
    assert_eq!(failing.stop().connections, 1);
    assert_eq!(
        writes.stop().connections,
        1,
        "a failed GET of the level sends no POST"
    );
    assert_eq!(reads.stop().connections, 1);
}

/// TP-104: with `--strict-origins`, a DELETE that references a URL entry of another
/// origin fails with `mds::network_denied` (`reference-origin`) before any send.
/// Controls: without the option the same DELETE is sent once, and with the option a
/// DELETE that references an entry of its own origin is sent once.
#[test]
fn strict_origins_refuse_a_cross_origin_effect_request_before_any_send() {
    let one = Server::ok();
    let two = Server::ok();
    let source = |first: &Server| {
        format!(
            "---\ndata:\n  a:\n    url: \"{}\"\n  d:\n    url: \"{}/{{{{a.n}}}}\"\n    method: DELETE\n---\n{{{{d.n}}}}\n",
            http_url(first, "/a"),
            http_url(&two, "/items")
        )
    };
    let dir = project(&[("main.mds", &source(&one))]);
    let items = [http_item(&one), http_item(&two)];
    let flags = [items[0].as_str(), items[1].as_str()];

    assert_rendered(
        &build(dir.path(), &flags, &["--allow-methods=DELETE"]),
        "control: no strict option",
    );
    assert_eq!(two.connections(), 1, "control: the DELETE is sent once");

    assert_fails(
        &build(
            dir.path(),
            &flags,
            &["--allow-methods=DELETE", "--strict-origins"],
        ),
        "mds::network_denied",
        "reference-origin: a secret or effect request references a value of another \
         origin or a runtime value",
    );
    assert_eq!(one.connections(), 1, "the strict refusal sends no GET");
    assert_eq!(two.connections(), 1, "the strict refusal sends no DELETE");

    fs::write(dir.path().join("main.mds"), source(&two)).unwrap();
    assert_rendered(
        &build(
            dir.path(),
            &flags,
            &["--allow-methods=DELETE", "--strict-origins"],
        ),
        "control: the same origin",
    );
    let seen = two.stop();
    assert_eq!(
        count_method(&seen, "DELETE"),
        2,
        "control: the same-origin DELETE is sent once"
    );
    assert_eq!(one.stop().connections, 1);
}

/// TP-105: a DELETE entry of an imported module fails with `mds::network_denied`
/// (`method`) and opens no connection, also with `--allow-net-imports`. Control: the
/// same entry in the entry module is sent once.
#[test]
fn an_effect_method_in_an_imported_module_is_refused() {
    let server = Server::ok();
    let module = effect_module(&http_url(&server, "/d"), "DELETE", "");
    let entry = project(&[("main.mds", &module)]);
    let imported = project(&[
        ("main.mds", "@import \"./lib.mds\" as lib\n@include lib\n"),
        ("lib.mds", &module),
    ]);
    let item = http_item(&server);

    assert_rendered(
        &build(entry.path(), &[&item], &["--allow-methods=DELETE"]),
        "control: the entry module",
    );
    assert_eq!(server.connections(), 1, "control: the DELETE is sent once");
    for extra in [
        &["--allow-methods=DELETE", "--allow-net-imports"][..],
        &["--allow-methods=DELETE"],
    ] {
        assert_fails(
            &build(imported.path(), &[&item], extra),
            "mds::network_denied",
            "method: an effect method is allowed in the entry module only",
        );
    }
    assert_eq!(
        server.stop().connections,
        1,
        "an imported DELETE opens no connection"
    );
}

/// TP-131: a refused `--allow-methods` list fails with `mds::invalid_options`, exit 2,
/// names the flag and shows no more of the flag text than one item. Each refusal sends
/// nothing. `--allow-repeated-methods` needs `--allow-methods`. Control: POST alone is
/// sent once.
#[test]
fn a_refused_method_grant_names_the_flag_and_one_item_at_most() {
    let server = Server::ok();
    let url = http_url(&server, "/u");
    let dir = project(&[("main.mds", &effect_module(&url, "POST", EFFECT_BODY))]);
    let item = http_item(&server);

    assert_rendered(
        &build(dir.path(), &[&item], &["--allow-methods=POST"]),
        "control: POST alone",
    );
    for (list, text) in [
        ("GET", "--allow-methods: GET and HEAD need no method grant"),
        (
            "POST,POST",
            "--allow-methods: a method grant names a method twice",
        ),
        (
            "POST,PUT,PATCH,DELETE,OPTIONS,POST",
            "--allow-methods: a method grant has at most 5 methods",
        ),
        (
            "POST,TRACE",
            "--allow-methods item \"TRACE\": expected POST, PUT, PATCH, DELETE or OPTIONS",
        ),
        (
            "post",
            "--allow-methods item \"post\": expected POST, PUT, PATCH, DELETE or OPTIONS",
        ),
    ] {
        let out = build(dir.path(), &[&item], &[&format!("--allow-methods={list}")]);
        assert_fails(&out, "mds::invalid_options", text);
        assert!(
            !list.contains(',') || !stderr_of(&out).contains(list),
            "{list}: the message shows one item at most"
        );
    }
    let out = build(dir.path(), &[&item], &["--allow-repeated-methods"]);
    let stderr = stderr_of(&out);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("required arguments were not provided")
            && stderr.contains("--allow-methods"),
        "{stderr}"
    );
    assert_eq!(server.stop().connections, 1, "no refused list sends");
}

/// TP-135: a directory build is a repeated build. With `--allow-methods=POST` alone, a
/// POST entry fails with `mds::network_denied` (`repeated-build`) and sends nothing.
/// With `--allow-repeated-methods`, two files with the same POST and body send it once
/// in the run. Control: two different bodies send twice.
#[test]
fn a_directory_build_sends_an_unchanged_effect_request_once_with_the_separate_grant() {
    let server = Server::ok();
    let url = http_url(&server, "/u");
    let module = effect_module(&url, "POST", EFFECT_BODY);
    let dir = project(&[("a.mds", &module), ("b.mds", &module)]);
    let item = http_item(&server);
    let directory = |extra: &[&str]| {
        let mut args = vec!["build", ".", "--allow-net", &item, "--allow-methods=POST"];
        args.extend_from_slice(extra);
        run(dir.path(), &args)
    };

    let out = directory(&["--allow-repeated-methods"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr_of(&out));
    for name in ["a.md", "b.md"] {
        assert_eq!(fs::read_to_string(dir.path().join(name)).unwrap(), RENDERED);
    }
    assert_eq!(server.connections(), 1, "one run sends the same POST once");

    let out = directory(&[]);
    let stderr = stderr_of(&out);
    assert_eq!(code_and_stdout(&out), (Some(2), String::new()), "{stderr}");
    assert!(stderr.contains("mds::network_denied"), "{stderr}");
    assert_eq!(
        count_occurrences(
            &squash(&stderr),
            &squash(
                "repeated-build: an effect method in a repeated build needs its separate grant"
            )
        ),
        2,
        "{stderr}"
    );
    assert_eq!(server.connections(), 1, "no separate grant: no POST");

    fs::write(
        dir.path().join("b.mds"),
        effect_module(&url, "POST", "{note: other}"),
    )
    .unwrap();
    let out = directory(&["--allow-repeated-methods"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr_of(&out));
    let seen = server.stop();
    assert_eq!(
        count_method(&seen, "POST"),
        3,
        "control: two bodies send twice in a new run"
    );
}

/// TP-142: a value that a runtime variable puts in a request body is absent from stderr
/// and stdout, of a POST that gets 500 and of a POST that the method grant refuses.
/// Each absence is checked first, with fixed messages. Control: the listener received
/// the value.
#[test]
fn a_request_body_value_never_reaches_stderr_or_stdout() {
    let server = Server::plain(|_| Some(answer("500 Internal Server Error", "", "")));
    let url = http_url(&server, "/u");
    let dir = project(&[(
        "main.mds",
        &effect_module(&url, "POST", "{note: \"{{note}}\"}"),
    )]);
    let item = http_item(&server);
    let set = format!("note={BODY_MARKER}");

    let out = build(
        dir.path(),
        &[&item],
        &["--allow-methods=POST", "--set", &set],
    );
    assert_no_body_marker(&out);
    assert_fails(
        &out,
        "mds::network",
        "the server answered with HTTP status 500",
    );
    let out = build(dir.path(), &[&item], &["--set", &set]);
    assert_no_body_marker(&out);
    assert_fails(
        &out,
        "mds::network_denied",
        "method: the method is not in the method grant of the host",
    );
    // The request holds the value, so these messages are fixed text.
    let seen = server.stop();
    assert_eq!(seen.requests.len(), 1, "the listener must get one request");
    assert!(
        seen.requests[0].contains(BODY_MARKER),
        "control: the listener must get the body value"
    );
}

// ── Cache flags and run wiring ───────────────────────────────────────────────

fn cache_command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = command(dir, args);
    cmd.env("HOME", dir)
        .env("LOCALAPPDATA", dir)
        .env_remove("XDG_CACHE_HOME");
    cmd
}

fn cached_module(server: &Server) -> String {
    format!(
        "---\ndata:\n  u: {{url: '{}', cache: forever}}\n---\n{{{{u.n}}}}\n",
        http_url(server, "/u")
    )
}

#[test]
fn build_help_lists_the_cache_flags_and_an_example() {
    let dir = project(&[]);
    let out = run(dir.path(), &["build", "--help"]);
    let (code, help) = code_and_stdout(&out);
    assert_eq!(code, Some(0));
    for line in [
        "--cache",
        "--offline",
        "--refresh",
        "--cache-dir <DIR>",
        "--allow-net api.example --cache",
    ] {
        assert!(help.contains(line), "missing from build help: {line}");
    }
}

#[test]
fn cache_flags_require_their_grants_and_offline_conflicts_with_refresh() {
    let dir = project(&[("main.mds", "Hello\n")]);
    let build = |flags: &[&str]| {
        cache_command(dir.path(), &["build", "main.mds", "-o", "-"])
            .args(flags)
            .output()
            .unwrap()
    };
    for (flags, required) in [
        (&["--cache"][..], "--allow-net"),
        (&["--allow-net", "api.test", "--refresh"], "--cache"),
        (&["--allow-net", "api.test", "--offline"], "--cache"),
        (
            &["--allow-net", "api.test", "--cache-dir", "entries"],
            "--cache",
        ),
    ] {
        let out = build(flags);
        let stderr = stderr_of(&out);
        assert_eq!(out.status.code(), Some(2), "{flags:?}: {stderr}");
        assert!(
            stderr.contains("required arguments were not provided"),
            "{stderr}"
        );
        assert!(stderr.contains(required), "{stderr}");
    }
    let out = build(&[
        "--allow-net",
        "api.test",
        "--cache",
        "--offline",
        "--refresh",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_of(&out).contains("cannot be used with"));
    for mode in ["--offline", "--refresh"] {
        let out = build(&["--allow-net", "api.test", "--cache", mode]);
        assert_eq!(
            code_and_stdout(&out),
            (Some(0), "Hello\n".into()),
            "{}",
            stderr_of(&out)
        );
    }
}

#[test]
fn an_unavailable_user_cache_stops_only_a_cache_build() {
    let server = Server::ok();
    let dir = project(&[("main.mds", &entry_module(&http_url(&server, "/u")))]);
    let item = http_item(&server);
    let build = |flags: &[&str]| {
        cache_command(
            dir.path(),
            &["build", "main.mds", "-o", "-", "--allow-net", &item],
        )
        .env("HOME", "relative")
        .env("LOCALAPPDATA", "relative")
        .args(flags)
        .output()
        .unwrap()
    };
    assert_fails(
        &build(&["--cache"]),
        "mds::io",
        "the per-user cache folder is unavailable",
    );
    assert_rendered(&build(&[]), "control: the cache is off without the flag");
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn a_cached_response_serves_file_and_stdin_builds_until_clear() {
    let server = Server::ok();
    let source = cached_module(&server);
    let dir = project(&[("main.mds", &source)]);
    let item = http_item(&server);
    let build = |input| {
        cache_command(
            dir.path(),
            &[
                "build",
                input,
                "-o",
                "-",
                "--allow-net",
                &item,
                "--cache",
                "--cache-dir",
                "entries",
            ],
        )
    };
    assert_rendered(&build("main.mds").output().unwrap(), "seed the cache");
    assert_rendered(
        &build("main.mds").arg("--offline").output().unwrap(),
        "file hit",
    );
    let mut stdin = build("-")
        .arg("--offline")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    stdin
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    assert_rendered(&stdin.wait_with_output().unwrap(), "stdin hit");

    let cleared = run(dir.path(), &["cache", "clear", "--cache-dir", "entries"]);
    assert_eq!(code_and_stdout(&cleared), (Some(0), String::new()));
    assert!(stderr_of(&cleared).contains("removed 1 cache entries; kept 0 files"));
    assert_fails(
        &build("main.mds").arg("--offline").output().unwrap(),
        "mds::io",
        "--offline: a request has no fresh cache entry, and the run sends nothing",
    );
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn a_directory_build_with_a_failed_file_reports_the_cache_notice_once() {
    let server = Server::ok();
    let source = cached_module(&server);
    let dir = project(&[
        ("a.mds", &source),
        ("b.mds", "{{missing}}\n"),
        ("c.mds", &source),
    ]);
    let item = http_item(&server);
    let args = ["--allow-net", &item, "--cache", "--cache-dir", "entries"];
    let init = cache_command(dir.path(), &["build", "a.mds", "-o", "-"])
        .args(args)
        .output()
        .unwrap();
    assert_rendered(&init, "control: the cache is not full");
    let notice = "notice: the response cache is full (4096 entries or 1 GiB)";
    assert_eq!(count_occurrences(&stderr_of(&init), notice), 0);
    for i in 0..4096 {
        fs::write(dir.path().join("entries").join(format!("{i:064x}")), []).unwrap();
    }
    let out = cache_command(dir.path(), &["build", "."])
        .args(args)
        .arg("--refresh")
        .output()
        .unwrap();
    let stderr = stderr_of(&out);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("2 built, 1 failed"), "{stderr}");
    assert_eq!(count_occurrences(&stderr, notice), 1, "{stderr}");
}

// ── Commands that never send ─────────────────────────────────────────────────

/// `mds check`, `mds lint` and `mds fmt --check` open no connection, and the parser
/// refuses `--allow-net` on them and on `mds watch`. The other network flags need
/// `--allow-net`. Control: `mds build --allow-net` sends once.
#[test]
fn tooling_never_sends_and_refuses_the_network_flags() {
    let server = Server::ok();
    let dir = project(&[("main.mds", &entry_module(&http_url(&server, "/u")))]);
    let item = http_item(&server);

    assert_rendered(&build(dir.path(), &[&item], &[]), "control");
    assert_eq!(server.connections(), 1);

    for args in [
        &["check", "main.mds"][..],
        &["lint", "main.mds"],
        &["fmt", "--check", "main.mds"],
    ] {
        let out = run(dir.path(), args);
        assert!(
            matches!(out.status.code(), Some(0 | 1)),
            "{args:?}: {}",
            stderr_of(&out)
        );
        let mut flagged = args.to_vec();
        flagged.extend_from_slice(&["--allow-net", &item]);
        let out = run(dir.path(), &flagged);
        assert_eq!(out.status.code(), Some(2), "{flagged:?}");
        assert!(
            stderr_of(&out).contains("unexpected argument '--allow-net'"),
            "{flagged:?}: {}",
            stderr_of(&out)
        );
    }
    // A watch that takes the flag runs until it is stopped, so the wait has a bound.
    let mut watch = ChildGuard(
        command(dir.path(), &["watch", "main.mds", "--allow-net", &item])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let end = Instant::now() + PARSE_WAIT;
    let mut status = None;
    for _ in 0..PARSE_WAIT.as_millis().div_ceil(POLL.as_millis()) {
        status = watch.0.try_wait().unwrap();
        if status.is_some() || Instant::now() >= end {
            break;
        }
        thread::sleep(POLL);
    }
    let Some(status) = status else {
        watch.kill_and_wait();
        panic!("mds watch must refuse --allow-net at parse time");
    };
    let mut stderr = String::new();
    watch
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert_eq!(status.code(), Some(2));
    assert!(stderr.contains("unexpected argument '--allow-net'"));

    for flag in [
        &["--allow-net-imports"][..],
        &["--secret", "TOKEN=env:VAR@api.example"],
        &["--tls-root", "ca.pem"],
        &["--allow-methods", "POST"],
        &["--strict-origins"],
    ] {
        let mut args = vec!["build", "main.mds", "-o", "-"];
        args.extend_from_slice(flag);
        let out = run(dir.path(), &args);
        let stderr = stderr_of(&out);
        assert_eq!(out.status.code(), Some(2), "{flag:?}");
        // The parser can also suggest `--allow-net` for a flag that it does not know, so
        // the check names the missing-argument error too.
        assert!(
            stderr.contains("required arguments were not provided")
                && stderr.contains("--allow-net"),
            "{flag:?}: {stderr}"
        );
    }
    assert_eq!(server.stop().connections, 1, "no tooling command sends");
}
