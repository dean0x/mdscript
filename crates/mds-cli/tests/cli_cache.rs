//! End-to-end tests of the disk response cache. Each child uses a temporary user folder.

mod common;
#[path = "net_listener/mod.rs"]
mod net_listener;

use common::{count_occurrences, header_value, spawn_watch_ready, ChildGuard};
use net_listener::{
    answer, assert_fails, assert_no_secret, assert_rendered, cache_command, cached_module,
    code_and_stdout, count_method, effect_module, entry_module, http_item, http_url, pki, project,
    run_with_stdin, squash, stderr_of, Server, BODY, POLL, RENDERED, SECRET, SECRET_VAR,
};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf, MAIN_SEPARATOR_STR};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const OFFLINE: &str = "--offline: a request has no fresh cache entry, and the run sends nothing";
const FULL: &str = "notice: the response cache is full (4096 entries or 1 GiB)";
const CACHE_READ: &str = "cannot read the response cache";
const RESPONSE_CHECK: &str = "response-check: the response holds the value of a host secret";

struct Project {
    dir: tempfile::TempDir,
    home: tempfile::TempDir,
    allow: String,
}

impl Project {
    fn new(server: &Server) -> Self {
        Self {
            dir: project(&[("main.mds", &cached_module(server))]),
            home: tempfile::tempdir().unwrap(),
            allow: http_item(server),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn user(&self) -> PathBuf {
        let base = self.home.path();
        #[cfg(target_os = "macos")]
        let base = base.join("Library/Caches");
        base.join("mds")
    }

    fn cmd(&self, args: &[&str]) -> Command {
        cache_command(self.dir.path(), self.home.path(), args)
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn cache(&self, input: &str, flags: &[&str]) -> Command {
        let mut cmd = self.cmd(&["build", input]);
        if input != "." {
            cmd.args(["-o", "-"]);
        }
        cmd.args(["--allow-net", &self.allow, "--cache"])
            .args(flags);
        cmd
    }

    fn fetch(&self, flags: &[&str]) -> Output {
        self.cache("main.mds", flags).output().unwrap()
    }

    fn build_without_cache(&self) -> Output {
        self.run(&["build", "main.mds", "-o", "-", "--allow-net", &self.allow])
    }

    fn set(&self, text: &str) {
        fs::write(self.path("main.mds"), text).unwrap();
    }
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().as_encoded_bytes();
            name.len() == 64 && name.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
        .collect()
}

fn one_entry(dir: &Path) -> PathBuf {
    let mut found = entries(dir);
    assert_eq!(found.len(), 1, "expected one cache entry");
    found.pop().unwrap()
}

fn module(url: &str, fields: &str, expr: &str) -> String {
    format!("---\ndata:\n  u: {{url: '{url}'{fields}}}\n---\n{{{{{expr}}}}}\n")
}

fn assert_success(out: &Output, text: &str) {
    assert_eq!(
        code_and_stdout(out),
        (Some(0), text.into()),
        "{}",
        stderr_of(out)
    );
}

fn assert_hidden(out: &Output, markers: &[&str]) {
    let stdout = squash(&String::from_utf8_lossy(&out.stdout));
    let stderr = squash(&stderr_of(out));
    for marker in markers {
        let marker = squash(marker);
        assert!(!marker.is_empty(), "a fixture marker must not be empty");
        assert!(
            !stdout.contains(&marker) && !stderr.contains(&marker),
            "the command must not print a fixture marker"
        );
    }
}

fn assert_clear(out: &Output, removed: usize, kept: usize) {
    assert_success(out, "");
    assert!(stderr_of(out).contains(&format!(
        "removed {removed} cache entries; kept {kept} files"
    )));
}

#[test]
fn default_cache_ignores_the_project_entry() {
    let server = Server::ok();
    let p = Project::new(&server);
    let project_flags = ["--cache-dir", "entries"];
    assert_rendered(&p.fetch(&project_flags), "store a project entry");
    one_entry(&p.path("entries"));
    assert_rendered(
        &p.fetch(&["--cache-dir", "entries", "--offline"]),
        "project hit",
    );
    assert_eq!(server.connections(), 1);
    assert_rendered(&p.fetch(&[]), "default cache miss");
    one_entry(&p.user());
    assert_rendered(&p.fetch(&["--offline"]), "default cache hit");
    assert_eq!(server.stop().connections, 2);
}

#[cfg(unix)]
fn mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
fn bits(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[cfg(unix)]
#[test]
fn a_project_entry_replacement_and_the_user_key_have_private_modes() {
    let server = Server::ok();
    let p = Project::new(&server);
    let flags = ["--cache-dir", "entries"];
    assert_rendered(&p.fetch(&flags), "seed");
    let entry = one_entry(&p.path("entries"));
    fs::write(&entry, b"replace this fixture").unwrap();
    mode(&entry, 0o644);
    assert_eq!(bits(&entry), 0o644);
    assert_rendered(&p.fetch(&flags), "replace");
    assert_eq!(bits(&entry), 0o600);
    assert_eq!(bits(&p.user()), 0o700);
    assert_eq!(bits(&p.user().join("key")), 0o600);
    assert!(!p.path("entries/key").exists() && !p.path("key").exists());
    assert_rendered(
        &p.fetch(&["--cache-dir", "entries", "--offline"]),
        "replacement hit",
    );
    assert_eq!(server.stop().connections, 2);
}

#[test]
fn cache_build_outputs_keep_the_key_and_the_entry() {
    let server = Server::ok();
    let p = Project::new(&server);
    let flags = ["--cache-dir", "entries"];
    assert_rendered(&p.fetch(&flags), "seed");
    let build_to = |input, target: &Path| {
        let mut cmd = p.cmd(&[
            "build",
            input,
            "--allow-net",
            &p.allow,
            "--cache",
            "--offline",
        ]);
        cmd.args(flags).arg("-o").arg(target);
        cmd
    };
    let key = p.user().join("key");
    for target in [&key, &one_entry(&p.path("entries"))] {
        let before = fs::read(target).unwrap();
        assert_fails(
            &build_to("main.mds", target).output().unwrap(),
            "mds::io",
            "refusing to replace a file this run reads",
        );
        assert!(
            fs::read(target).unwrap() == before,
            "cache file must stay unchanged"
        );
    }

    let before = fs::read(&key).unwrap();
    let out = run_with_stdin(&mut build_to("-", &key), &cached_module(&server));
    assert_fails(
        &out,
        "mds::io",
        &format!(
            "cannot write {}{MAIN_SEPARATOR_STR}key: refusing to replace a file this run reads",
            p.user().display()
        ),
    );
    assert!(fs::read(&key).unwrap() == before, "key must stay unchanged");

    let rendered = p.path("rendered.md");
    assert_eq!(
        build_to("main.mds", &rendered)
            .output()
            .unwrap()
            .status
            .code(),
        Some(0)
    );
    assert_eq!(fs::read_to_string(rendered).unwrap(), RENDERED);
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn offline_still_requires_the_cached_origin() {
    let server = Server::ok();
    let mut p = Project::new(&server);
    assert_rendered(&p.fetch(&[]), "seed");
    assert_rendered(&p.fetch(&["--offline"]), "listed origin hits");
    p.allow = "api.test".into();
    assert_fails(
        &p.fetch(&["--offline"]),
        "mds::network_denied",
        "allow-list",
    );
    assert_eq!(server.stop().connections, 1);
}

fn run_bounded(cmd: &mut Command) -> Output {
    let mut child = ChildGuard(
        cmd.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    for _ in 0..Duration::from_secs(10)
        .as_millis()
        .div_ceil(POLL.as_millis())
    {
        if let Some(status) = child.0.try_wait().unwrap() {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            child
                .0
                .stdout
                .take()
                .unwrap()
                .read_to_end(&mut stdout)
                .unwrap();
            child
                .0
                .stderr
                .take()
                .unwrap()
                .read_to_end(&mut stderr)
                .unwrap();
            return Output {
                status,
                stdout,
                stderr,
            };
        }
        std::thread::sleep(POLL);
    }
    panic!("the command did not stop within the test limit");
}

#[cfg(unix)]
#[test]
fn offline_refuses_a_link_or_pipe_at_the_entry_name() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    let server = Server::ok();
    let p = Project::new(&server);
    assert_rendered(&p.fetch(&[]), "seed");
    assert_rendered(&p.fetch(&["--offline"]), "regular file hits");
    let entry = one_entry(&p.user());
    let saved = p.path("saved");
    fs::copy(&entry, &saved).unwrap();
    fs::remove_file(&entry).unwrap();
    symlink(&saved, &entry).unwrap();
    assert_fails(
        &run_bounded(&mut p.cache("main.mds", &["--offline"])),
        "mds::io",
        CACHE_READ,
    );
    fs::remove_file(&entry).unwrap();
    let name = std::ffi::CString::new(entry.as_os_str().as_bytes()).unwrap();
    // SAFETY: `name` is a live, NUL-terminated path in the temporary folder.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert_fails(
        &run_bounded(&mut p.cache("main.mds", &["--offline"])),
        "mds::io",
        CACHE_READ,
    );
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn only_enabled_builds_read_the_cache() {
    let server = Server::ok();
    let p = Project::new(&server);
    assert_rendered(&p.fetch(&[]), "seed");
    let entry = one_entry(&p.user());
    fs::remove_file(&entry).unwrap();
    fs::create_dir(&entry).unwrap();
    assert_fails(&p.fetch(&[]), "mds::io", CACHE_READ);
    assert_rendered(
        &p.build_without_cache(),
        "the plain network build ignores the defect",
    );
    for (args, code) in [
        (&["check", "main.mds"][..], 0),
        (&["lint", "main.mds"][..], 1),
        (&["fmt", "--check", "main.mds"][..], 0),
    ] {
        let out = p.run(args);
        assert_eq!(
            out.status.code(),
            Some(code),
            "{args:?}: {}",
            stderr_of(&out)
        );
        assert!(!stderr_of(&out).contains(CACHE_READ));
    }
    let (child, tap, _) = spawn_watch_ready(p.cmd(&["watch", "main.mds"]).stdout(Stdio::null()));
    let mut child = ChildGuard(child);
    assert!(!tap.finish_text(&mut child).contains(CACHE_READ));
    assert!(entry.is_dir());
    assert_eq!(server.stop().connections, 2);
}

#[test]
fn tooling_refuses_each_cache_flag_after_a_valid_build() {
    let server = Server::ok();
    let p = Project::new(&server);
    assert_rendered(
        &p.fetch(&["--cache-dir", "entries", "--refresh"]),
        "valid flags",
    );
    assert_rendered(
        &p.fetch(&["--cache-dir", "entries", "--offline"]),
        "valid offline",
    );
    for tool in ["check", "lint", "fmt", "watch"] {
        for flags in [
            &["--cache"][..],
            &["--refresh"],
            &["--offline"],
            &["--cache-dir", "entries"],
        ] {
            let out = run_bounded(p.cmd(&[tool, "main.mds"]).args(flags));
            assert_eq!(out.status.code(), Some(2));
            assert!(stderr_of(&out).contains(&format!("unexpected argument '{}'", flags[0])));
        }
    }
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn offline_misses_when_missing_or_stale_and_hits_when_fresh() {
    let server = Server::ok();
    let p = Project::new(&server);
    assert_fails(&p.fetch(&["--offline"]), "mds::io", OFFLINE);
    assert_rendered(&p.fetch(&[]), "seed");
    let path = one_entry(&p.user());
    let seeded = fs::read(&path).unwrap();
    assert_rendered(&p.fetch(&["--offline"]), "fresh");
    assert!(
        fs::read(&path).unwrap() == seeded,
        "a hit does not rewrite the entry"
    );
    let url = http_url(&server, "/u");
    std::thread::sleep(Duration::from_secs(1));
    p.set(&module(&url, ", cache: 1s", "u.n"));
    assert_fails(&p.fetch(&["--offline"]), "mds::io", OFFLINE);
    p.set(&cached_module(&server));
    assert_rendered(
        &p.fetch(&["--offline"]),
        "the same entry is fresh under a longer rule",
    );
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn offline_refuses_uncached_get_and_single_file_post() {
    let server = Server::ok();
    let p = Project::new(&server);
    let url = http_url(&server, "/u");
    for (text, grant) in [
        (entry_module(&url), &[][..]),
        (
            effect_module(&url, "POST", "{note: fixed}"),
            &["--allow-methods", "POST"][..],
        ),
    ] {
        p.set(&text);
        let before = server.connections();
        assert_fails(
            &p.cache("main.mds", grant)
                .arg("--offline")
                .output()
                .unwrap(),
            "mds::io",
            OFFLINE,
        );
        assert_eq!(server.connections(), before);
        assert_rendered(&p.fetch(grant), "online control sends");
        assert_eq!(server.connections(), before + 1);
    }
    let seen = server.stop();
    assert_eq!(seen.connections, 2);
    assert_eq!(count_method(&seen, "POST"), 1);
}

#[test]
fn offline_refuses_a_directory_post_with_both_grants() {
    let server = Server::ok();
    let p = Project::new(&server);
    p.set(&effect_module(
        &http_url(&server, "/u"),
        "POST",
        "{note: fixed}",
    ));
    let grants = ["--allow-methods", "POST", "--allow-repeated-methods"];
    let out = p.cache(".", &grants).arg("--offline").output().unwrap();
    assert_eq!(server.connections(), 0);
    assert!(!p.path("main.md").exists());
    let control = p.cache(".", &grants).output().unwrap();
    assert_success(&control, "");
    assert_eq!(fs::read_to_string(p.path("main.md")).unwrap(), RENDERED);
    let seen = server.stop();
    assert_eq!(seen.connections, 1);
    assert_eq!(count_method(&seen, "POST"), 1);
    assert_fails(&out, "mds::io", OFFLINE);
}

#[test]
fn refresh_sends_once_and_both_files_get_the_new_response() {
    let calls = AtomicUsize::new(0);
    let server = Server::plain(move |_| {
        let n = calls.fetch_add(1, Ordering::Relaxed) + 1;
        Some(answer("200 OK", "", &format!(r#"{{"n": {n}}}"#)))
    });
    let p = Project::new(&server);
    fs::copy(p.path("main.mds"), p.path("second.mds")).unwrap();
    assert_rendered(&p.fetch(&[]), "old entry");
    assert_success(&p.cache(".", &[]).output().unwrap(), "");
    assert_eq!(server.connections(), 1);
    assert_success(&p.cache(".", &["--refresh"]).output().unwrap(), "");
    for name in ["main.md", "second.md"] {
        assert_eq!(fs::read_to_string(p.path(name)).unwrap(), "2\n");
    }
    assert_success(&p.fetch(&["--offline"]), "2\n");
    assert_eq!(server.stop().connections, 2);
}

#[test]
fn the_strictest_shared_rule_can_turn_a_hit_into_one_send() {
    let server = Server::ok();
    let p = Project::new(&server);
    let url = http_url(&server, "/u");
    assert_rendered(&p.fetch(&[]), "seed");
    for (rule, connections) in [("1h", 1), ("off", 2)] {
        p.set(&format!("---\ndata:\n  u: {{url: '{url}', cache: 1h}}\n  v: {{url: '{url}', cache: {rule}}}\n---\n{{{{u.n}}}} {{{{v.n}}}}\n"));
        assert_success(&p.fetch(&[]), "1 1\n");
        assert_eq!(server.connections(), connections);
    }
    assert_eq!(server.stop().connections, 2);
}

#[test]
fn the_cache_needs_both_a_flag_and_a_positive_rule() {
    let server = Server::ok();
    let p = Project::new(&server);
    for _ in 0..2 {
        assert_rendered(&p.build_without_cache(), "cache field alone");
    }
    assert!(!p.user().exists());
    let url = http_url(&server, "/u");
    for field in ["", ", cache: off", ", cache: 0s"] {
        p.set(&module(&url, field, "u.n"));
        assert_rendered(&p.fetch(&[]), "no active rule");
        assert!(entries(&p.user()).is_empty());
    }
    p.set(&cached_module(&server));
    assert_rendered(&p.fetch(&[]), "active rule stores");
    one_entry(&p.user());
    assert_rendered(&p.fetch(&["--offline"]), "active rule hits");
    assert_eq!(server.stop().connections, 6);
}

#[test]
fn effect_methods_refuse_the_cache_field_in_build_and_check() {
    let server = Server::ok();
    let p = Project::new(&server);
    let url = http_url(&server, "/u");
    assert_success(&p.run(&["check", "main.mds"]), "");
    assert_rendered(&p.fetch(&[]), "GET accepts the field");
    for method in ["POST", "PUT", "PATCH", "DELETE", "OPTIONS"] {
        p.set(&module(
            &url,
            &format!(", method: {method}, cache: 1h"),
            "u.n",
        ));
        for out in [
            p.run(&["check", "main.mds"]),
            p.fetch(&["--allow-methods", method]),
        ] {
            let stderr = stderr_of(&out);
            assert_eq!(code_and_stdout(&out), (Some(1), String::new()), "{stderr}");
            assert!(stderr.contains("mds::data"), "{stderr}");
            let text = squash(&stderr);
            assert!(text.contains("aneffectrequestcannotbecached"), "{stderr}");
            assert!(text.contains("field\"cache\""), "{stderr}");
        }
    }
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn only_eligible_successes_leave_cache_entries() {
    let next = Server::ok();
    let location = format!("Location: {}\r\n", http_url(&next, "/hop"));
    let server = Server::plain(move |head| {
        Some(if head.starts_with("GET /missing ") {
            answer("404 Not Found", "", BODY)
        } else if head.starts_with("GET /redirect ") {
            answer("302 Found", &location, "")
        } else {
            answer("200 OK", "", BODY)
        })
    });
    let mut p = Project::new(&server);
    p.allow = format!("{},{}", p.allow, http_item(&next));
    p.set(&module(
        &http_url(&server, "/missing"),
        ", cache: 1h, envelope: true",
        "u.status",
    ));
    assert_success(&p.fetch(&[]), "404\n");
    assert!(entries(&p.user()).is_empty());
    p.set(&module(
        &http_url(&server, "/redirect"),
        ", cache: 1h",
        "u.n",
    ));
    assert_rendered(&p.fetch(&[]), "the hop renders");
    assert!(entries(&p.user()).is_empty());
    p.set(&cached_module(&server));
    assert_rendered(&p.fetch(&[]), "a direct response stores");
    one_entry(&p.user());
    assert_rendered(&p.fetch(&["--offline"]), "the direct response hits");
    assert_eq!(server.stop().connections, 3);
    assert_eq!(next.stop().connections, 1);
}

#[test]
fn a_secret_header_request_does_not_store_but_a_plain_request_does() {
    let cert = pki();
    let saw_header = std::sync::Arc::new(AtomicUsize::new(0));
    let observed = saw_header.clone();
    let server = Server::tls(&cert, move |head| {
        if header_value(head, "authorization") == Some(SECRET) {
            observed.fetch_add(1, Ordering::Relaxed);
        }
        Some(answer("200 OK", "", BODY))
    });
    let mut p = Project::new(&server);
    p.allow = format!("https://127.0.0.1:{}", server.port);
    let url = format!("{}/u", p.allow);
    fs::write(p.path("ca.pem"), cert.ca_pem).unwrap();
    let secret = format!("TOKEN=env:{SECRET_VAR}@{}", p.allow);
    let flags = ["--tls-root", "ca.pem", "--secret", &secret];
    let build = |extra| {
        let out = p
            .cache("main.mds", &flags)
            .args(extra)
            .env(SECRET_VAR, SECRET)
            .output()
            .unwrap();
        assert_no_secret(&out);
        out
    };
    p.set(&module(
        &url,
        ", cache: 1h, headers: {Authorization: {secret: TOKEN, prefix: ''}}",
        "u.n",
    ));
    assert_rendered(&build(&[][..]), "secret request renders");
    assert!(entries(&p.user()).is_empty());
    p.set(&module(&url, ", cache: 1h", "u.n"));
    assert_rendered(&build(&[]), "plain request stores");
    one_entry(&p.user());
    assert_rendered(&build(&["--offline"]), "plain request hits");
    assert_eq!(server.stop().connections, 2);
    assert_eq!(saw_header.load(Ordering::Relaxed), 1);
}

#[test]
fn response_body_and_header_secrets_block_storage() {
    let escaped = SECRET.replace('-', &format!("\\u{:04x}", u32::from('-')));
    assert!(
        !escaped.contains(SECRET),
        "the fixture must hide the raw value"
    );
    assert!(serde_json::from_str::<String>(&format!(r#""{escaped}""#)).unwrap() == SECRET);
    let wire_value = escaped.clone();
    let server = Server::plain(move |head| {
        Some(if head.starts_with("GET /plain ") {
            answer("200 OK", "X-Note: clean\r\n", BODY)
        } else if head.starts_with("GET /header ") {
            answer("200 OK", &format!("X-Note: {SECRET}\r\n"), BODY)
        } else {
            let value = if head.starts_with("GET /escaped ") {
                &wire_value
            } else {
                SECRET
            };
            answer("200 OK", "", &format!(r#"{{"n": 1, "note": "{value}"}}"#))
        })
    });
    let mut p = Project::new(&server);
    p.allow.push_str(",api.test");
    let binding = format!("TOKEN=env:{SECRET_VAR}@https://api.test");
    for path in ["/raw", "/escaped", "/header", "/plain"] {
        p.set(&module(&http_url(&server, path), ", cache: 1h", "u.n"));
        let out = p
            .cache("main.mds", &["--secret", &binding])
            .env(SECRET_VAR, SECRET)
            .output()
            .unwrap();
        assert_no_secret(&out);
        assert_hidden(&out, &[&escaped]);
        match path {
            "/raw" | "/escaped" => assert_fails(&out, "mds::network_denied", RESPONSE_CHECK),
            _ => assert_rendered(&out, "the header is not part of the render"),
        }
        if path == "/plain" {
            one_entry(&p.user());
        } else {
            assert!(entries(&p.user()).is_empty());
        }
    }
    assert_rendered(&p.fetch(&["--offline"]), "the clean response hits");
    assert_eq!(server.stop().connections, 4);
}

#[test]
fn a_data_step_failure_leaves_no_entry_for_the_failed_file() {
    let server = Server::plain(|head| {
        Some(if head.starts_with("GET /bad ") {
            answer("404 Not Found", "", BODY)
        } else {
            answer("200 OK", "", BODY)
        })
    });
    let p = Project::new(&server);
    let source = cached_module(&server);
    let bad = format!("---\ndata:\n  u: {{url: '{}', cache: 1h}}\n  bad: {{url: '{}'}}\n---\n{{{{u.n}}}} {{{{bad.n}}}}\n", http_url(&server, "/u"), http_url(&server, "/bad"));
    p.set(&bad);
    fs::write(
        p.path("second.mds"),
        entry_module(&http_url(&server, "/second")),
    )
    .unwrap();
    let out = p.cache(".", &[]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_of(&out).contains("1 built, 1 failed"));
    assert!(squash(&stderr_of(&out)).contains(&squash("HTTP status 404")));
    assert_eq!(fs::read_to_string(p.path("second.md")).unwrap(), RENDERED);
    assert!(!p.path("main.md").exists());
    assert_eq!(server.connections(), 3);
    assert!(entries(&p.user()).is_empty());
    p.set(&source);
    assert_rendered(&p.fetch(&[]), "the successful compile stores the response");
    one_entry(&p.user());
    let seen = server.stop();
    assert_eq!(seen.connections, 4);
    assert!(seen.requests[2].starts_with("GET /second "));
}

fn assert_tampered_miss(p: &Project) {
    assert_fails(&p.fetch(&["--offline"]), "mds::io", OFFLINE);
    let out = p.fetch(&[]);
    assert_rendered(&out, "a miss sends and replaces the entry");
    assert!(stderr_of(&out).is_empty());
}

fn field_start(bytes: &[u8], text: &[u8]) -> usize {
    bytes
        .windows(text.len())
        .position(|window| window == text)
        .unwrap()
}

#[test]
fn changed_entry_bytes_are_misses_at_the_real_entry_name() {
    const HEADER: &str = "fixture-header-value";
    let server = Server::plain(|_| Some(answer("200 OK", &format!("X-Note: {HEADER}\r\n"), BODY)));
    let p = Project::new(&server);
    assert_rendered(&p.fetch(&[]), "seed");
    let entry = one_entry(&p.user());
    let intact = fs::read(&entry).unwrap();
    assert_rendered(&p.fetch(&["--offline"]), "control: intact file hits");
    // The length-prefixed ID, fetch time and status follow the format tag.
    let at_fetch_time = b"MDSCACHE\0\x01".len() + 4 + 64 + 4;
    let at_status = at_fetch_time + 8 + 4;
    assert_eq!(&intact[at_status..at_status + 2], &200u16.to_be_bytes());
    for at in [
        at_fetch_time,
        at_status + 1,
        field_start(&intact, HEADER.as_bytes()),
        field_start(&intact, BODY.as_bytes()),
        intact.len() - 1,
    ] {
        let before = server.connections();
        let mut changed = intact.clone();
        changed[at] ^= 1;
        fs::write(&entry, changed).unwrap();
        assert_tampered_miss(&p);
        assert_eq!(server.connections(), before + 1);
    }
    let other_url = http_url(&server, "/other");
    p.set(&module(&other_url, ", cache: 1h", "u.n"));
    assert_rendered(&p.fetch(&[]), "seed a second request name");
    let other = entries(&p.user())
        .into_iter()
        .find(|path| *path != entry)
        .unwrap();
    // Put the valid first entry at the exact name of a different request.
    fs::remove_file(&other).unwrap();
    fs::rename(&entry, &other).unwrap();
    assert_tampered_miss(&p);
    assert_eq!(server.connections(), 8);
    fs::write(&other, &intact[..10]).unwrap();
    assert_tampered_miss(&p);
    assert_eq!(server.connections(), 9);
    File::options()
        .write(true)
        .open(&other)
        .unwrap()
        .set_len(mds::MAX_RESPONSE_BYTES + 2 * mds::MAX_RESPONSE_HEADER_BYTES as u64 + 1025)
        .unwrap();
    assert_tampered_miss(&p);
    assert_rendered(&p.fetch(&["--offline"]), "the last replacement hits");
    assert_eq!(server.stop().connections, 10);
}

#[test]
fn a_project_entry_with_a_wrong_tag_is_a_silent_miss() {
    let server = Server::ok();
    let p = Project::new(&server);
    let flags = ["--cache-dir", "entries"];
    assert_rendered(&p.fetch(&flags), "seed project file");
    let entry = one_entry(&p.path("entries"));
    assert_rendered(&p.fetch(&flags), "valid file hits");
    assert_eq!(server.connections(), 1);
    let mut bytes = fs::read(&entry).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&entry, bytes).unwrap();
    let out = p.fetch(&flags);
    assert_rendered(&out, "invalid tag is a miss");
    assert!(stderr_of(&out).is_empty());
    assert_rendered(
        &p.fetch(&["--cache-dir", "entries", "--offline"]),
        "replacement hits",
    );
    assert_eq!(server.stop().connections, 2);
}

#[test]
fn the_stored_file_contains_only_permitted_response_data() {
    const PATH_MARKER: &str = "request-path-marker";
    const QUERY_MARKER: &str = "request-query-marker";
    const REQUEST_MARKER: &str = "request-header-marker";
    const COOKIE_MARKER: &str = "response-cookie-marker";
    const KEPT: &str = "retained-header-value";
    let server = Server::plain(|_| {
        Some(answer(
            "200 OK",
            &format!("Set-Cookie: a={COOKIE_MARKER}\r\nX-Note: {KEPT}\r\n"),
            BODY,
        ))
    });
    let p = Project::new(&server);
    let url = http_url(&server, &format!("/{PATH_MARKER}?q={QUERY_MARKER}"));
    p.set(&module(
        &url,
        &format!(", cache: 1h, headers: {{X-Test-Request: {REQUEST_MARKER}}}"),
        "u.n",
    ));
    let out = p.fetch(&[]);
    assert_hidden(
        &out,
        &[PATH_MARKER, QUERY_MARKER, REQUEST_MARKER, COOKIE_MARKER],
    );
    assert_rendered(&out, "response stores");
    let file = fs::read(one_entry(&p.user())).unwrap();
    let has = |part: &str| {
        file.windows(part.len())
            .any(|bytes| bytes == part.as_bytes())
    };
    for absent in [
        &url,
        PATH_MARKER,
        QUERY_MARKER,
        "x-test-request",
        REQUEST_MARKER,
        "set-cookie",
        COOKIE_MARKER,
    ] {
        assert!(!has(absent), "the file must omit the fixture field");
    }
    assert!(has(KEPT) && has(BODY));
    let seen = server.stop();
    assert_eq!(seen.connections, 1);
    assert!(seen.requests[0].contains(QUERY_MARKER));
    assert!(header_value(&seen.requests[0], "x-test-request") == Some(REQUEST_MARKER));
}

#[test]
fn no_store_in_a_list_of_directives_prevents_a_store() {
    for (directives, stores) in [
        ("public,  No-StOrE , max-age=60", false),
        ("max-age=60", true),
    ] {
        let server = Server::plain(move |_| {
            Some(answer(
                "200 OK",
                &format!("Cache-Control: {directives}\r\n"),
                BODY,
            ))
        });
        let p = Project::new(&server);
        for _ in 0..2 {
            assert_rendered(&p.fetch(&[]), "both response forms render");
        }
        assert_eq!(entries(&p.user()).len(), usize::from(stores));
        assert_eq!(server.stop().connections, if stores { 1 } else { 2 });
    }
}

#[test]
fn clear_removes_entries_but_keeps_the_key_and_other_files() {
    let server = Server::ok();
    let p = Project::new(&server);
    assert_clear(&p.run(&["cache", "clear"]), 0, 0);
    assert_clear(&p.run(&["cache", "clear", "--cache-dir", "missing"]), 0, 0);
    assert!(!p.user().exists() && !p.path("missing").exists());
    assert_rendered(&p.fetch(&[]), "seed default entry");
    let entry = one_entry(&p.user());
    let key = p.user().join("key");
    let original_key = fs::read(&key).unwrap();
    let other = p.user().join("keep.txt");
    let no_tag = p.user().join("a".repeat(64));
    fs::write(&other, b"keep").unwrap();
    fs::write(&no_tag, b"not an entry").unwrap();
    assert_clear(&p.run(&["cache", "clear"]), 1, 3);
    assert!(!entry.exists());
    assert!(
        fs::read(&key).unwrap() == original_key,
        "the key must stay unchanged"
    );
    assert_eq!(fs::read(other).unwrap(), b"keep");
    assert_eq!(fs::read(no_tag).unwrap(), b"not an entry");
    assert_eq!(server.stop().connections, 1);
}

#[cfg(unix)]
#[test]
fn clear_keeps_a_link_with_an_entry_name() {
    let server = Server::ok();
    let p = Project::new(&server);
    assert_rendered(&p.fetch(&[]), "seed");
    let entry = one_entry(&p.user());
    let target = p.path("saved");
    fs::copy(&entry, &target).unwrap();
    fs::remove_file(&entry).unwrap();
    std::os::unix::fs::symlink(&target, &entry).unwrap();
    assert_clear(&p.run(&["cache", "clear"]), 0, 2);
    assert_eq!(fs::read_link(&entry).unwrap(), target);
    fs::remove_file(&entry).unwrap();
    fs::copy(&target, &entry).unwrap();
    assert_clear(&p.run(&["cache", "clear"]), 1, 1);
    assert!(!entry.exists() && target.is_file());
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn a_project_cache_uses_the_per_user_key_on_every_platform() {
    let server = Server::ok();
    let p = Project::new(&server);
    let flags = ["--cache-dir", "entries"];
    assert_rendered(&p.fetch(&flags), "seed project file");
    let entry = one_entry(&p.path("entries"));
    let key = p.user().join("key");
    assert_eq!(fs::metadata(&key).unwrap().len(), 32);
    assert!(!p.path("key").exists() && !p.path("entries/key").exists());
    assert!(entries(&p.user()).is_empty());
    let other = p.path("entries/keep.txt");
    fs::write(&other, b"kept").unwrap();
    assert_clear(&p.run(&["cache", "clear", "--cache-dir", "entries"]), 1, 1);
    assert!(!entry.exists() && key.is_file());
    assert_eq!(fs::read(other).unwrap(), b"kept");
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn the_active_user_base_refuses_absent_or_unsuitable_values() {
    let server = Server::ok();
    let p = Project::new(&server);
    let var = if cfg!(windows) {
        "LOCALAPPDATA"
    } else {
        "HOME"
    };
    // On XDG hosts an empty XDG base selects the HOME fallback.
    for (value, why) in [
        (None, "is unset"),
        (Some(""), "is unset"),
        (Some("relative-fixture"), "is relative"),
        (Some("hidden\tfixture"), "holds a forbidden character"),
    ] {
        let mut cmd = p.cache("main.mds", &[]);
        cmd.env("XDG_CACHE_HOME", "");
        if let Some(value) = value {
            cmd.env(var, value);
        } else {
            cmd.env_remove(var);
        }
        let out = cmd.output().unwrap();
        assert_hidden(
            &out,
            &[
                "relative-fixture",
                "hidden",
                p.home.path().to_str().unwrap(),
            ],
        );
        assert_fails(
            &out,
            "mds::io",
            &format!("the per-user cache folder is unavailable: {var} {why}"),
        );
        assert_eq!(fs::read_dir(p.home.path()).unwrap().count(), 0);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = p
            .cache("main.mds", &[])
            .env("XDG_CACHE_HOME", "relative-fixture")
            .output()
            .unwrap();
        assert_hidden(&out, &["relative-fixture", p.home.path().to_str().unwrap()]);
        assert_fails(
            &out,
            "mds::io",
            "the per-user cache folder is unavailable: XDG_CACHE_HOME is relative",
        );
        assert_eq!(fs::read_dir(p.home.path()).unwrap().count(), 0);
        let out = p
            .cache("main.mds", &[])
            .env("XDG_CACHE_HOME", "")
            .output()
            .unwrap();
        assert_rendered(&out, "absolute HOME fallback");
        one_entry(&p.home.path().join(".cache/mds"));
    }
    assert_eq!(
        server.connections(),
        usize::from(cfg!(all(unix, not(target_os = "macos"))))
    );
    assert_rendered(&p.fetch(&[]), "absolute base");
    one_entry(&p.user());
    assert_eq!(
        server.stop().connections,
        1 + usize::from(cfg!(all(unix, not(target_os = "macos"))))
    );
}

#[cfg(unix)]
#[test]
fn cache_setup_refuses_unsuitable_keys_and_user_folders() {
    use std::os::unix::fs::symlink;

    let server = Server::ok();
    let p = Project::new(&server);
    assert_rendered(&p.fetch(&[]), "seed valid key and response");
    let user = p.user();
    let key = user.join("key");
    let original = fs::read(&key).unwrap();
    assert_rendered(&p.fetch(&["--offline"]), "valid key hits");
    let assert_key_refusal = |out: Output| {
        assert_hidden(&out, &[user.to_str().unwrap()]);
        assert_fails(
            &out,
            "mds::io",
            "the cache key must be a 32-byte file that only you can read",
        );
    };
    for (size, perms) in [(0, 0o600), (31, 0o600), (32, 0o644)] {
        fs::write(&key, &original[..size]).unwrap();
        mode(&key, perms);
        assert_key_refusal(p.fetch(&[]));
        assert_eq!(fs::metadata(&key).unwrap().len(), size as u64);
        assert_eq!(bits(&key), perms);
    }
    mode(&key, 0o600);
    fs::write(&key, &original).unwrap();
    let saved_key = p.path("saved-key");
    fs::rename(&key, &saved_key).unwrap();
    symlink(&saved_key, &key).unwrap();
    assert_key_refusal(p.fetch(&[]));
    assert_eq!(fs::read_link(&key).unwrap(), saved_key);
    assert!(
        fs::read(&saved_key).unwrap() == original,
        "the target must stay unchanged"
    );
    fs::remove_file(&key).unwrap();
    fs::rename(saved_key, &key).unwrap();
    mode(&user, 0o750);
    let out = p.fetch(&[]);
    assert_hidden(&out, &[user.to_str().unwrap()]);
    assert_fails(
        &out,
        "mds::io",
        "must belong to you and be closed to other users",
    );
    assert_eq!(bits(&user), 0o750);
    mode(&user, 0o700);
    let saved = p.home.path().join("saved");
    fs::rename(&user, &saved).unwrap();
    symlink(&saved, &user).unwrap();
    let out = p.fetch(&[]);
    assert_hidden(&out, &[user.to_str().unwrap()]);
    assert_fails(&out, "mds::io", "per-user cache folder: must not be a link");
    assert_eq!(fs::read_link(&user).unwrap(), saved);
    fs::remove_file(&user).unwrap();
    fs::rename(saved, &user).unwrap();
    assert_rendered(&p.fetch(&["--offline"]), "restored key and folder hit");
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn cache_dir_refuses_a_root_for_build_and_clear() {
    let server = Server::ok();
    let p = Project::new(&server);
    let root = p.dir.path().ancestors().last().unwrap();
    let child = root.join("mds-fixture-not-created");
    assert!(!child.exists());
    assert_fails(
        &p.fetch(&["--cache-dir", child.to_str().unwrap()]),
        "mds::io",
        "filesystem root",
    );
    assert_fails(
        &p.run(&["cache", "clear", "--cache-dir", root.to_str().unwrap()]),
        "mds::io",
        "expected a folder name",
    );
    assert!(!child.exists());
    assert_eq!(server.connections(), 0);
    assert_rendered(
        &p.fetch(&["--cache-dir", "entries"]),
        "a real folder stores",
    );
    assert_clear(&p.run(&["cache", "clear", "--cache-dir", "entries"]), 1, 0);
    assert_eq!(server.stop().connections, 1);
}

#[cfg(unix)]
#[test]
fn cache_dir_refuses_a_link_for_build_and_clear() {
    use std::os::unix::fs::symlink;

    let server = Server::ok();
    let p = Project::new(&server);
    assert_rendered(&p.fetch(&["--cache-dir", "real"]), "a real folder stores");
    let entry = one_entry(&p.path("real"));
    let intact = fs::read(&entry).unwrap();
    symlink(p.path("real"), p.path("entries")).unwrap();
    for out in [
        p.fetch(&["--cache-dir", "entries"]),
        p.run(&["cache", "clear", "--cache-dir", "entries"]),
    ] {
        assert_fails(
            &out,
            "mds::io",
            "--cache-dir \"entries\": must not be a link",
        );
        assert!(
            fs::read(&entry).unwrap() == intact,
            "the entry must stay unchanged"
        );
    }
    assert!(!p.path("real/key").exists());
    assert_clear(&p.run(&["cache", "clear", "--cache-dir", "real"]), 1, 0);
    assert!(!entry.exists());
    assert_eq!(server.stop().connections, 1);
}

#[cfg(unix)]
#[test]
fn an_existing_project_folder_must_be_private() {
    let server = Server::ok();
    let p = Project::new(&server);
    let folder = p.path("entries");
    fs::create_dir(&folder).unwrap();
    mode(&folder, 0o755);
    let flags = ["--cache-dir", "entries"];
    assert_fails(
        &p.fetch(&flags),
        "mds::io",
        "--cache-dir \"entries\": must belong to you and be closed to other users",
    );
    assert_eq!(server.connections(), 0);
    assert_eq!(bits(&folder), 0o755);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    mode(&folder, 0o700);
    assert_rendered(&p.fetch(&flags), "private folder stores");
    one_entry(&folder);
    assert_eq!(server.stop().connections, 1);
}

#[test]
fn cache_messages_show_only_the_typed_project_path() {
    const URL: &str = "cache-url-fixture";
    const HEADER: &str = "cache-header-fixture";
    const BODY_MARKER: &str = "cache-body-fixture";
    let server = Server::plain(|_| {
        Some(answer(
            "200 OK",
            &format!("X-Note: {HEADER}\r\n"),
            &format!(r#"{{"n": 1, "note": "{BODY_MARKER}"}}"#),
        ))
    });
    let p = Project::new(&server);
    p.set(&module(
        &http_url(&server, &format!("/{URL}")),
        ", cache: 1h",
        "u.n",
    ));
    let out = p.fetch(&[]);
    assert_hidden(
        &out,
        &[URL, HEADER, BODY_MARKER, p.home.path().to_str().unwrap()],
    );
    assert_rendered(&out, "seed");
    let user = p.user();
    let entry = one_entry(&user);
    let markers = [
        user.to_str().unwrap(),
        entry.file_name().unwrap().to_str().unwrap(),
        URL,
        HEADER,
        BODY_MARKER,
    ];
    fs::remove_file(&entry).unwrap();
    let out = p.fetch(&["--offline"]);
    assert_hidden(&out, &markers);
    assert_fails(&out, "mds::io", OFFLINE);
    fs::create_dir(&entry).unwrap();
    let out = p.fetch(&[]);
    assert_hidden(&out, &markers);
    assert_fails(&out, "mds::io", CACHE_READ);
    fs::write(p.path("not-a-folder"), []).unwrap();
    let typed = format!(".{MAIN_SEPARATOR_STR}not-a-folder");
    let out = p.fetch(&["--cache-dir", &typed]);
    assert_hidden(&out, &markers);
    assert_fails(&out, "mds::io", &format!("--cache-dir \"{typed}\":"));
    assert_eq!(server.stop().connections, 1);
}

fn new_url(p: &Project, server: &Server, path: &str) {
    p.set(&module(&http_url(server, path), ", cache: 1h", "u.n"));
}

fn assert_full_build(p: &Project, server: &Server) {
    let before = server.connections();
    new_url(p, server, "/new");
    let out = p.cache("main.mds", &[]).output().unwrap();
    assert_rendered(&out, "a full cache does not block the build");
    assert_eq!(count_occurrences(&stderr_of(&out), FULL), 1);
    assert_eq!(server.connections(), before + 1);
}

#[test]
fn entry_and_byte_limits_each_prevent_the_next_store() {
    let server = Server::ok();
    for cap in ["entries", "bytes"] {
        let p = Project::new(&server);
        let seed = p.fetch(&[]);
        assert_rendered(&seed, "below the cap stores");
        assert_eq!(count_occurrences(&stderr_of(&seed), FULL), 0);
        let user = p.user();
        let entry = one_entry(&user);
        if cap == "entries" {
            for i in 0..4095 {
                File::create_new(user.join(format!("{i:064x}"))).unwrap();
            }
        } else {
            File::options()
                .write(true)
                .open(&entry)
                .unwrap()
                .set_len(1024 * 1024 * 1024 + 1)
                .unwrap();
        }
        let before = entries(&user).len();
        assert_full_build(&p, &server);
        assert_eq!(entries(&user).len(), before);
    }
    assert_eq!(server.stop().connections, 4);
}

#[test]
fn more_names_than_the_store_walk_limit_count_as_full() {
    let server = Server::ok();
    let p = Project::new(&server);
    let seed = p.fetch(&[]);
    assert_rendered(&seed, "below the walk limit stores");
    assert_eq!(count_occurrences(&stderr_of(&seed), FULL), 0);
    let user = p.user();
    let entry = one_entry(&user);
    for i in 0..4161 {
        File::create_new(user.join(format!("other-{i}"))).unwrap();
    }
    assert_full_build(&p, &server);
    assert_eq!(one_entry(&user), entry);
    assert_eq!(server.stop().connections, 2);
}

#[test]
fn clear_reports_when_the_walk_stops_at_its_limit() {
    const NOTICE: &str = "notice: the response cache clear walk reached its limit (8192 names)";
    let server = Server::ok();
    let p = Project::new(&server);
    assert_rendered(&p.fetch(&["--cache-dir", "entries"]), "seed");
    let clear = || p.run(&["cache", "clear", "--cache-dir", "entries"]);
    let out = clear();
    assert_clear(&out, 1, 0);
    assert!(!stderr_of(&out).contains(NOTICE));
    for i in 0..8193 {
        File::create_new(p.path("entries").join(format!("other-{i}"))).unwrap();
    }
    let out = clear();
    assert_clear(&out, 0, 8192);
    assert_eq!(count_occurrences(&stderr_of(&out), NOTICE), 1);
    assert_eq!(fs::read_dir(p.path("entries")).unwrap().count(), 8193);
    assert_eq!(server.stop().connections, 1);
}

#[cfg(unix)]
#[test]
fn the_selected_cache_folder_must_allow_reads_before_the_build() {
    if rustix::process::geteuid().is_root() {
        eprintln!("skip: the effective user is root and can read the folder");
        return;
    }
    let server = Server::ok();
    let p = Project::new(&server);
    p.set(&entry_module(&http_url(&server, "/u")));
    let folder = p.path("entries");
    fs::create_dir(&folder).unwrap();
    let flags = ["--cache-dir", "entries"];
    for permissions in [0o400, 0o300] {
        mode(&folder, permissions);
        let out = p.fetch(&flags);
        mode(&folder, 0o700);
        assert_fails(&out, "mds::io", "--cache-dir");
        assert_eq!(server.connections(), 0);
    }
    assert_rendered(&p.fetch(&flags), "the accessible folder permits the build");
    assert_eq!(server.stop().connections, 1);
}

#[cfg(unix)]
#[test]
fn a_read_only_cache_warns_once_and_keeps_both_renders() {
    if rustix::process::geteuid().is_root() {
        eprintln!("skip: the effective user is root and can write to the folder");
        return;
    }
    const WARNING: &str = "warning: a response could not be stored in the response cache";
    let server = Server::ok();
    let p = Project::new(&server);
    fs::write(
        p.path("second.mds"),
        module(&http_url(&server, "/second"), ", cache: forever", "u.n"),
    )
    .unwrap();
    let folder = p.path("entries");
    fs::create_dir(&folder).unwrap();
    let flags = ["--cache-dir", "entries"];
    mode(&folder, 0o500);
    let out = p.cache(".", &flags).output().unwrap();
    mode(&folder, 0o700);
    assert_eq!(out.status.code(), Some(0), "{}", stderr_of(&out));
    for name in ["main.md", "second.md"] {
        assert_eq!(fs::read_to_string(p.path(name)).unwrap(), RENDERED);
    }
    assert_eq!(count_occurrences(&stderr_of(&out), WARNING), 1);
    assert!(entries(&folder).is_empty());
    assert_eq!(server.connections(), 2);

    let out = p.cache(".", &flags).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr_of(&out));
    assert_eq!(count_occurrences(&stderr_of(&out), WARNING), 0);
    assert_eq!(entries(&folder).len(), 2);
    let out = p
        .cache(".", &["--cache-dir", "entries", "--offline"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr_of(&out));
    assert_eq!(server.stop().connections, 4);
}
