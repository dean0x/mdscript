//! Shared loopback listeners and CLI assertions for network tests.

use crate::common::{mds_bin, read_request};
use std::fs;
use std::io::{ErrorKind, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair, KeyUsagePurpose};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

pub const POLL: Duration = Duration::from_millis(5);
const LIFE: Duration = Duration::from_secs(60);
pub const BODY: &str = r#"{"n": 1}"#;
pub const RENDERED: &str = "1\n";
pub const SECRET: &str = "planted-secret-405";
pub const SECRET_VAR: &str = "MDS_TEST_NET_TOKEN";

// ── Listeners ────────────────────────────────────────────────────────────────

/// What a listener saw.
#[derive(Default)]
pub struct Seen {
    pub connections: usize,
    /// The head of each request and the body the listener reads.
    pub requests: Vec<String>,
}

/// A listener thread on `127.0.0.1:0`. `serve` handles each connection and gives the
/// request text that it read.
pub struct Server {
    pub port: u16,
    stop: Arc<AtomicBool>,
    seen: Arc<Mutex<Seen>>,
    thread: JoinHandle<()>,
}

impl Server {
    pub fn start(serve: impl Fn(TcpStream) -> Option<String> + Send + 'static) -> Self {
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
    pub fn plain(reply: impl Fn(&str) -> Option<Vec<u8>> + Send + 'static) -> Self {
        Self::start(move |mut stream| {
            let request = read_request(&mut stream).ok()?;
            if let Some(bytes) = reply(&request) {
                let _ = stream.write_all(&bytes);
                let _ = stream.flush();
            }
            Some(request)
        })
    }

    /// A plain listener that answers every request with 200 and [`BODY`].
    pub fn ok() -> Self {
        Self::plain(|_| Some(answer("200 OK", "", BODY)))
    }

    /// A TLS listener that presents the server certificate of `pki`.
    pub fn tls(pki: &Pki, reply: impl Fn(&str) -> Option<Vec<u8>> + Send + 'static) -> Self {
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
            let request = read_request(&mut tls)
                .ok()
                .filter(|text| !text.is_empty())?;
            if let Some(bytes) = reply(&request) {
                let _ = tls.write_all(&bytes);
            }
            tls.conn.send_close_notify();
            let _ = tls.flush();
            Some(request)
        })
    }

    /// The connections until now.
    pub fn connections(&self) -> usize {
        self.seen.lock().unwrap().connections
    }

    /// Stop the listener and give what it saw. It takes every connection that completed
    /// before the stop, so a count with no new connection means that none came.
    pub fn stop(self) -> Seen {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.join().unwrap();
        Arc::into_inner(self.seen)
            .expect("the listener must release its request record")
            .into_inner()
            .expect("the request record must not be poisoned")
    }
}

/// The number of requests in `seen` that start with the request line of `method`.
pub fn count_method(seen: &Seen, method: &str) -> usize {
    let line = format!("{method} ");
    seen.requests
        .iter()
        .filter(|request| request.starts_with(&line))
        .count()
}

/// An HTTP/1.1 answer with `status`, the extra header lines `headers` and `body`.
pub fn answer(status: &str, headers: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// A test CA, its PEM text, and a server certificate and key that the CA signed.
pub struct Pki {
    pub ca_pem: String,
    server: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}

/// A CA and a certificate for `127.0.0.1`, made now: the repository holds no key.
pub fn pki() -> Pki {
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
pub fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".mdsroot"), "").unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    dir
}

/// A module with one request-map entry `u` for `url`, that renders `{{u.n}}`.
pub fn entry_module(url: &str) -> String {
    format!("---\ndata:\n  u:\n    url: \"{url}\"\n---\n{{{{u.n}}}}\n")
}

/// A module with one request-map entry `u` that sends `method` to `url`, with the YAML
/// `body` when it is not empty, and that renders `{{u.n}}`.
pub fn effect_module(url: &str, method: &str, body: &str) -> String {
    let body = if body.is_empty() {
        String::new()
    } else {
        format!("    body: {body}\n")
    };
    format!("---\ndata:\n  u:\n    url: \"{url}\"\n    method: {method}\n{body}---\n{{{{u.n}}}}\n")
}

/// The allow item of a plain listener.
pub fn http_item(server: &Server) -> String {
    format!("http://127.0.0.1:{}", server.port)
}

/// A plain URL at a listener.
pub fn http_url(server: &Server, path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", server.port)
}

/// `mds <args>` in `dir`, with no stdin and no proxy variable.
pub fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = mds_bin();
    cmd.current_dir(dir).args(args).stdin(Stdio::null());
    for var in PROXY_VARS {
        cmd.env_remove(var);
    }
    cmd
}

pub fn run(dir: &Path, args: &[&str]) -> Output {
    command(dir, args).output().unwrap()
}

/// `mds build main.mds -o - --allow-net <items>` in `dir`, with `extra` args.
pub fn build(dir: &Path, items: &[&str], extra: &[&str]) -> Output {
    let allow = items.join(",");
    let mut args = vec!["build", "main.mds", "-o", "-", "--allow-net", &allow];
    args.extend_from_slice(extra);
    run(dir, &args)
}

pub fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The exit code and the stdout of `out`.
pub fn code_and_stdout(out: &Output) -> (Option<i32>, String) {
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

/// `text` without whitespace or miette's frame marker, so that a message miette wrapped
/// compares equal to the unwrapped one.
pub fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{2502}')
        .collect()
}

/// Assert that `out` is a success that printed [`RENDERED`].
pub fn assert_rendered(out: &Output, what: &str) {
    assert_eq!(
        code_and_stdout(out),
        (Some(0), RENDERED.to_owned()),
        "{what}; stderr: {}",
        stderr_of(out)
    );
}

/// Assert that `out` failed with exit 2, `code` and a message that holds `text`.
pub fn assert_fails(out: &Output, code: &str, text: &str) {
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
pub fn assert_no_secret(out: &Output) {
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains(SECRET),
        "stdout must not show the secret value"
    );
    assert!(
        !stderr_of(out).contains(SECRET),
        "stderr must not show the secret value"
    );
}

/// The proxy variables of common HTTP clients, in both letter cases.
pub const PROXY_VARS: [&str; 8] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

pub fn cache_command(dir: &Path, home: &Path, args: &[&str]) -> Command {
    let mut cmd = command(dir, args);
    cmd.env("HOME", home)
        .env("LOCALAPPDATA", home)
        .env("XDG_CACHE_HOME", home);
    cmd
}

pub fn cached_module(server: &Server) -> String {
    format!(
        "---\ndata:\n  u: {{url: '{}', cache: forever}}\n---\n{{{{u.n}}}}\n",
        http_url(server, "/u")
    )
}
