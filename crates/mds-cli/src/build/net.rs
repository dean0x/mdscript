//! The network of `mds build`: the `--allow-net` flags, the `mds.json` `network` section
//! that can only narrow them, and the step compiles of a run over the round driver of
//! mds-fetch.
//!
//! With no `--allow-net` the network stays off: each compile is a plain compile, and a
//! URL entry with no runtime value fails with `mds::network_denied`, whatever `mds.json`
//! holds. `mds watch`, `mds check`, `mds lint` and `mds fmt` have no network flags and
//! never send.
//!
//! This module and the driver print nothing. Each refusal is an `MdsError` that names a
//! flag, a field, a file or a limit, never a secret value; the core builds every message
//! about a request.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mds::{
    AllowItem, CompileOptions, CompileResult, MdsError, NarrowError, NativeFs, NetworkPolicy,
    Secret, SecretValue, Value,
};
use mds_fetch::{CertificateDer, Driver, Fetcher, SetupError};

use super::config::ProjectConfig;
use crate::output::{io_cause, safe_inline, safe_path};

/// The largest `--tls-root` file: 1 MiB, the cap of `mds.json`.
const MAX_ROOT_FILE_BYTES: u64 = 1024 * 1024;

/// The network flags of `mds build`, as typed.
#[derive(Debug, Default)]
pub(crate) struct NetFlags {
    /// `--allow-net`: the allow items. Empty keeps the network off.
    pub(crate) allow: Vec<String>,
    /// `--allow-net-imports`: URL entries of imported modules can send.
    pub(crate) allow_imports: bool,
    /// `--secret NAME=env:VAR@ORIGIN`, each as typed.
    pub(crate) secrets: Vec<String>,
    /// `--tls-root`: PEM files of extra trust roots.
    pub(crate) tls_roots: Vec<PathBuf>,
}

/// The network grant of one `mds build` run: the round driver of its step compiles, with
/// the policy and the per-run key of every step compile, the sender and the run cap.
pub(crate) struct NetRun {
    driver: Driver,
}

impl NetRun {
    /// The network of a run: `None` with no `--allow-net`. Otherwise the flag grant,
    /// narrowed by the `network` section of the `mds.json` in force, with the host roots
    /// of `--tls-root` and a new run key.
    ///
    /// # Errors
    ///
    /// `mds::invalid_options` for a flag or a `network` key that the narrowing rule
    /// refuses, and `mds::io` or `mds::resource_limit` for a root file that can not be
    /// read. `mds::io` when the system random source fails.
    pub(crate) fn from_flags(
        flags: &NetFlags,
        config: Option<&ProjectConfig>,
    ) -> Result<Option<Self>, MdsError> {
        let Some(policy) = effective_policy(flags, config)? else {
            return Ok(None);
        };
        let (roots, owners) = read_roots(&flags.tls_roots)?;
        let fetcher = Fetcher::new(Arc::new(policy.clone()), &roots)
            .map_err(|reason| root_error(&flags.tls_roots, &owners, reason))?;
        Self::new(policy, fetcher).map(Some)
    }

    fn new(policy: NetworkPolicy, fetcher: Fetcher) -> Result<Self, MdsError> {
        let driver = Driver::for_new_run(policy, fetcher).map_err(|reason| MdsError::Io {
            message: format!("cannot start the network sender: {reason}"),
        })?;
        Ok(Self { driver })
    }
}

/// Compile the native entry `input` with the filesystem that `fs` gives each compile.
/// With `net`, step compiles send the requests of the URL entries; without it, the
/// network stays off.
pub(crate) fn compile_native(
    fs: impl Fn() -> Result<NativeFs, MdsError>,
    input: &Path,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
    net: Option<&NetRun>,
) -> Result<CompileResult, MdsError> {
    match net {
        None => mds::compile_native_fs(fs()?, input, runtime_vars, opts),
        Some(net) => net.driver.drive(|ctx, state| {
            mds::compile_step_native_fs(
                fs()?,
                input,
                runtime_vars.clone(),
                opts.clone(),
                ctx,
                state,
            )
        }),
    }
}

/// Compile `source` (stdin) with the working directory as its base, as
/// [`compile_native`] compiles a file.
pub(crate) fn compile_source_text(
    source: &str,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
    net: Option<&NetRun>,
) -> Result<CompileResult, MdsError> {
    match net {
        None => mds::compile_str_with_deps_opts(source, None, runtime_vars, opts),
        Some(net) => net.driver.drive(|ctx, state| {
            mds::compile_step_str(source, None, runtime_vars.clone(), opts.clone(), ctx, state)
        }),
    }
}

/// The policy of a run: `None` with no `--allow-net`, so `mds.json` never opens the
/// network. Otherwise the flag grant, narrowed by the `network` section of `config`.
fn effective_policy(
    flags: &NetFlags,
    config: Option<&ProjectConfig>,
) -> Result<Option<NetworkPolicy>, MdsError> {
    if flags.allow.is_empty() {
        return Ok(None);
    }
    let mut items = Vec::with_capacity(flags.allow.len());
    for text in &flags.allow {
        match AllowItem::parse(text) {
            Ok(item) => items.push(item),
            Err(reason) => {
                return Err(refused(format!(
                    "--allow-net item \"{}\": {reason}",
                    safe_inline(text)
                )))
            }
        }
    }
    let mut policy = NetworkPolicy::new(items.clone())
        .map_err(|reason| refused(format!("--allow-net: {reason}")))?
        .with_imports(flags.allow_imports);
    for (index, text) in flags.secrets.iter().enumerate() {
        let (name, secret) = parse_secret(index, text)?;
        policy = policy.with_secret(secret).map_err(|reason| {
            refused(format!(
                "--secret[{index}] \"{}\": {reason}",
                safe_inline(name)
            ))
        })?;
    }
    let Some((section, shown)) = config.and_then(|config| {
        let section = config.config.network.as_ref()?;
        Some((section, safe_path(&config.shown_file())))
    }) else {
        return Ok(Some(policy));
    };
    let narrower = section.allow.clone().unwrap_or(items);
    let imports = section.allow_imports.unwrap_or(flags.allow_imports);
    policy
        .narrow(narrower, imports)
        .map(Some)
        .map_err(|reason| {
            refused(match reason {
                NarrowError::ItemNotAllowed { index } => format!(
                    "{shown} network.allow[{index}]: the item permits a request that the \
                 --allow-net list refuses"
                ),
                NarrowError::ImportsNotAllowed => {
                    format!("{shown} network.allow_imports: true needs --allow-net-imports")
                }
                other => format!("{shown} network.allow: {other}"),
            })
        })
}

/// One `--secret NAME=env:VAR@ORIGIN` at `index`: the host secret `NAME`, with the
/// value of the environment variable `VAR`, for requests to `ORIGIN` only. A message
/// names the index, `NAME` and `VAR`, never the value, and never the flag text, which
/// can hold a value typed by mistake.
fn parse_secret(index: usize, text: &str) -> Result<(&str, Secret), MdsError> {
    let malformed = || refused(format!("--secret[{index}]: expected NAME=env:VAR@ORIGIN"));
    let (name, rest) = text.split_once('=').ok_or_else(malformed)?;
    let (var, origin) = rest
        .strip_prefix("env:")
        .and_then(|rest| rest.split_once('@'))
        .ok_or_else(malformed)?;
    let at = |what: String| {
        refused(format!(
            "--secret[{index}] \"{}\": {what}",
            safe_inline(name)
        ))
    };
    // A text that is not a variable name can be a value typed in place of VAR, so the
    // message does not show it.
    if !is_env_name(var) {
        return Err(at(
            "the text after env: is not an environment variable name".to_owned(),
        ));
    }
    let origin = AllowItem::parse(origin)
        .map_err(|reason| at(format!("the origin: {reason}")))?
        .origin();
    let value = std::env::var_os(var)
        .ok_or_else(|| at(format!("the environment variable {var} is not set")))?;
    let value = value
        .into_string()
        .ok()
        .and_then(|value| SecretValue::new(value).ok())
        .ok_or_else(|| {
            at(format!(
                "the environment variable {var} must hold one or more visible ASCII characters"
            ))
        })?;
    let secret = Secret::new(name, value, origin).map_err(|reason| at(format!("{reason}")))?;
    Ok((name, secret))
}

/// `var` is a portable environment variable name: an ASCII letter or `_`, then ASCII
/// letters, digits or `_`.
fn is_env_name(var: &str) -> bool {
    let mut bytes = var.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// The roots of the `--tls-root` files, and for each root the index of its file.
fn read_roots(paths: &[PathBuf]) -> Result<(Vec<CertificateDer<'static>>, Vec<usize>), MdsError> {
    let mut roots = Vec::new();
    let mut owners = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let bytes = read_root_file(path)?;
        let parsed = mds_fetch::parse_pem_roots(&bytes)
            .map_err(|reason| refused(format!("--tls-root file {}: {reason}", safe_path(path))))?;
        owners.extend(std::iter::repeat_n(index, parsed.len()));
        roots.extend(parsed);
    }
    Ok((roots, owners))
}

/// The refusal of the sender setup: a root that is not a valid trust anchor names its
/// file.
fn root_error(paths: &[PathBuf], owners: &[usize], reason: SetupError) -> MdsError {
    let file = match reason {
        SetupError::Root { index } => owners.get(index).and_then(|owner| paths.get(*owner)),
        _ => None,
    };
    match file {
        Some(path) => refused(format!(
            "--tls-root file {}: a root is not a valid trust anchor",
            safe_path(path)
        )),
        None => refused(format!("--tls-root: {reason}")),
    }
}

/// The bytes of one `--tls-root` file, read as the `--vars` file is: a forbidden path
/// character and a symlink are refused, the file must be a regular file, and the read
/// stops one byte past the cap.
fn read_root_file(path: &Path) -> Result<Vec<u8>, MdsError> {
    let shown = safe_path(path);
    let canonical = NativeFs::check_symlink(path).map_err(|e| match e {
        MdsError::ImportError { .. } => MdsError::Io {
            message: format!("--tls-root file must not be a symlink: \"{shown}\""),
        },
        other => other,
    })?;
    let cannot_read = |e: std::io::Error| MdsError::Io {
        message: format!(
            "cannot read --tls-root file {shown}: {}",
            safe_inline(io_cause(&e))
        ),
    };
    let not_regular = || MdsError::Io {
        message: format!("--tls-root file {shown} is not a regular file"),
    };
    // A named pipe would block the open, so the type is checked first, and again on
    // the opened file.
    if !std::fs::symlink_metadata(&canonical)
        .map_err(cannot_read)?
        .is_file()
    {
        return Err(not_regular());
    }
    let mut file = std::fs::File::open(&canonical).map_err(cannot_read)?;
    let metadata = file.metadata().map_err(cannot_read)?;
    if !metadata.is_file() {
        return Err(not_regular());
    }
    let too_large = || MdsError::ResourceLimit {
        message: format!(
            "--tls-root file {shown} exceeds maximum size of {MAX_ROOT_FILE_BYTES} bytes"
        ),
    };
    if metadata.len() > MAX_ROOT_FILE_BYTES {
        return Err(too_large());
    }
    let bytes = mds::read_at_most(&mut file, MAX_ROOT_FILE_BYTES + 1, metadata.len())
        .map_err(cannot_read)?;
    if bytes.len() as u64 > MAX_ROOT_FILE_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

/// A refused network option: `mds::invalid_options`, exit 2. The message is fixed text,
/// a flag or field name, and flag text escaped through `safe_inline`.
fn refused(message: String) -> MdsError {
    MdsError::invalid_options(&message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(allow: &[&str]) -> NetFlags {
        NetFlags {
            allow: allow.iter().map(|item| (*item).to_owned()).collect(),
            ..NetFlags::default()
        }
    }

    fn code(error: &MdsError) -> String {
        error.serialize().code
    }

    /// The network stays off with no `--allow-net`, also when `mds.json` names an
    /// origin and the import opt-in. Control: with the flag the run has a sender.
    #[test]
    fn no_flag_keeps_the_network_off() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("mds.json"),
            r#"{"network": {"allow": ["api.example"], "allow_imports": true}}"#,
        )
        .unwrap();
        let config = super::super::load_config(dir.path()).unwrap();
        assert!(NetRun::from_flags(&flags(&[]), config.as_ref())
            .unwrap()
            .is_none());
        let control = NetRun::from_flags(
            &NetFlags {
                allow_imports: true,
                ..flags(&["api.example"])
            },
            config.as_ref(),
        );
        assert!(
            control.unwrap().is_some(),
            "control: the flag opens the network"
        );
    }

    #[test]
    fn two_cli_runs_get_distinct_secret_request_ids() {
        let item = AllowItem::parse("api.test").unwrap();
        let secret = Secret::new(
            "token",
            SecretValue::new("fixture-value".into()).unwrap(),
            item.origin(),
        )
        .unwrap();
        let policy = NetworkPolicy::new(vec![item])
            .unwrap()
            .with_secret(secret)
            .unwrap();
        let source = "---\ndata:\n  item: {url: 'https://api.test/item', headers: {Authorization: {secret: token, prefix: 'Bearer '}}}\n---\n{{item}}\n";
        let new_run = || {
            let fetcher = Fetcher::new(Arc::new(policy.clone()), &[]).unwrap();
            NetRun::new(policy.clone(), fetcher).expect("the CLI run must start")
        };
        let request_id = |run: &NetRun| {
            let mut id = None;
            let result = run.driver.drive(|ctx, state| {
                let Ok(mds::Step::Need(requests)) = mds::compile_step_str(
                    source,
                    None,
                    None,
                    CompileOptions::default(),
                    ctx,
                    state,
                ) else {
                    panic!("the fixture must need a request");
                };
                let [request] = requests.as_slice() else {
                    panic!("the fixture must need exactly one request");
                };
                id = Some(request.id());
                Err(MdsError::Internal)
            });
            assert!(
                matches!(result, Err(MdsError::Internal)),
                "the probe must stop before the send"
            );
            id.expect("the step must give an ID")
        };
        let first = new_run();
        let second = new_run();
        let id = request_id(&first);
        assert!(
            id == request_id(&first),
            "one CLI run must keep its request ID"
        );
        assert!(
            id != request_id(&second),
            "each CLI run must have a distinct request ID"
        );
    }

    /// A refused `--allow-net` item fails with `mds::invalid_options` and its fixed
    /// reason. Control: a valid item passes.
    #[test]
    fn a_refused_allow_item_names_the_flag() {
        let error = effective_policy(&flags(&["api.example", "HTTP://x"]), None).unwrap_err();
        assert_eq!(code(&error), "mds::invalid_options");
        assert!(
            error.to_string().contains("--allow-net item \"HTTP://x\""),
            "{error}"
        );
        assert!(effective_policy(&flags(&["api.example"]), None).is_ok());
    }

    /// A `--secret` with no variable set names the secret and the variable; a value typed
    /// in place of `env:VAR` is never shown. Each assertion message is fixed text, and the
    /// check for the value comes first, so a failure can not show the value.
    #[test]
    fn a_secret_flag_names_the_secret_and_the_variable_never_a_value() {
        let unset = NetFlags {
            secrets: vec!["TOKEN=env:MDS_TEST_UNSET_VARIABLE_405@https://api.example".into()],
            ..flags(&["api.example"])
        };
        let error = effective_policy(&unset, None).unwrap_err();
        assert_eq!(
            code(&error),
            "mds::invalid_options",
            "an unset variable is a refused option"
        );
        let text = error.to_string();
        assert!(
            text.contains("--secret[0] \"TOKEN\""),
            "the message must name the secret"
        );
        assert!(
            text.contains("MDS_TEST_UNSET_VARIABLE_405 is not set"),
            "the message must name the variable"
        );

        let typed_value = NetFlags {
            secrets: vec!["TOKEN=planted-secret-value".into()],
            ..flags(&["api.example"])
        };
        let Err(error) = effective_policy(&typed_value, None) else {
            panic!("a value typed in place of env:VAR must be refused");
        };
        let text = error.to_string();
        assert!(
            !text.contains("planted-secret-value"),
            "the message must not show the value"
        );
        assert!(
            text.contains("--secret[0]: expected NAME=env:VAR@ORIGIN"),
            "the message must name the flag form"
        );

        let value_as_var = NetFlags {
            secrets: vec!["TOKEN=env:planted-secret-value@https://api.example".into()],
            ..flags(&["api.example"])
        };
        let Err(error) = effective_policy(&value_as_var, None) else {
            panic!("a value typed in place of VAR must be refused");
        };
        let text = error.to_string();
        assert!(
            !text.contains("planted-secret-value"),
            "the message must not show the value"
        );
        assert_eq!(
            code(&error),
            "mds::invalid_options",
            "a value in place of VAR is a refused option"
        );
        assert!(
            text.contains(
                "--secret[0] \"TOKEN\": the text after env: is not an environment variable name"
            ),
            "the message must name the secret and the reason"
        );
    }
}
