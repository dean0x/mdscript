//! The network of `mds build`: the `--allow-net` flags, the `mds.json` `network` section
//! that can only narrow them, and the step compiles of a run over the round driver of
//! mds-fetch.
//!
//! With no `--allow-net` the network stays off: each compile is a plain compile, and a
//! URL entry with no runtime value fails with `mds::network_denied`, whatever `mds.json`
//! holds. `mds watch`, `mds check`, `mds lint` and `mds fmt` have no network flags and
//! never send. `mds watch` keeps the network off, so it never sends an effect request.
//!
//! An effect method (each method other than GET and HEAD) needs `--allow-methods`. A
//! directory build is a repeated build: it compiles more than one template, so an
//! effect method there needs `--allow-repeated-methods` too, and the one driver of the
//! run sends an unchanged effect request once. `mds.json` can not change the method
//! grant, the separate grant or `--strict-origins`: its narrowing keeps all three.
//!
//! Only `--cache` opens a disk store. The driver checks the request policy before it
//! reads an entry. `--refresh` skips entries from earlier runs. `--offline` permits
//! hits but sends no requests. Tool commands have no cache flags.
//!
//! The driver prints nothing. The caller asks for cache notes once after the run.
//! Each refusal is an `MdsError`. The core builds the policy refusals for requests.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mds::{
    AllowItem, CompileOptions, CompileResult, MdsError, Method, NarrowError, NativeFs,
    NetworkPolicy, Secret, SecretValue, Value, METHOD_GRANT_GRAMMAR,
};
use mds_fetch::{CertificateDer, Driver, Fetcher, SetupError};

use super::cache::{offline_refusal, DiskCache};
use super::config::{NetworkConfig, ProjectConfig};
use crate::git::RevisionFiles;
use crate::output::{io_cause, safe_inline, safe_path, Panicked};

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
    /// `--allow-methods`: the effect methods of the method grant, as typed.
    pub(crate) methods: Vec<String>,
    /// `--allow-repeated-methods`: the separate grant of effect methods in a directory
    /// build.
    pub(crate) repeated_methods: bool,
    /// `--strict-origins`: the strict origin option.
    pub(crate) strict_origins: bool,
    /// `--cache`: use the disk response store.
    pub(crate) cache: bool,
    /// `--refresh`: skip entries from earlier runs.
    pub(crate) refresh: bool,
    /// `--offline`: refuse all sends.
    pub(crate) offline: bool,
    /// `--cache-dir`: the folder for entries, as typed.
    pub(crate) cache_dir: Option<PathBuf>,
}

/// The driver and optional disk store of one `mds build` run.
pub(crate) struct NetRun {
    driver: Driver,
    cache: Option<Arc<DiskCache>>,
}

impl NetRun {
    /// The network of a run: `None` with no `--allow-net`. Otherwise the flag grant,
    /// narrowed by the `network` section of the `mds.json` in force, with the host roots
    /// of `--tls-root` and a new run key. With `repeated` (a directory or variant build) the policy
    /// has the repeated-build mark, with the separate grant of `--allow-repeated-methods`.
    /// With `--cache`, open and check the disk store before any request. A read-only
    /// run opens only an existing store.
    ///
    /// # Errors
    ///
    /// `mds::invalid_options` for a flag or a `network` key that the narrowing rule
    /// refuses, and `mds::io` or `mds::resource_limit` for a root file that can not be
    /// read. `mds::io` if the disk store is not available or the random source fails.
    pub(crate) fn from_flags(
        flags: &NetFlags,
        config: Option<&ProjectConfig>,
        repeated: bool,
        read_only: bool,
    ) -> Result<Option<Self>, MdsError> {
        Self::from_network_config(flags, config.and_then(network_config), repeated, read_only)
    }

    pub(crate) fn from_network_config(
        flags: &NetFlags,
        config: Option<(&NetworkConfig, String)>,
        repeated: bool,
        read_only: bool,
    ) -> Result<Option<Self>, MdsError> {
        let Some(policy) = effective_policy(flags, config, repeated)? else {
            return Ok(None);
        };
        let (roots, owners) = read_roots(&flags.tls_roots)?;
        let fetcher = Fetcher::new(Arc::new(policy.clone()), &roots)
            .map_err(|reason| root_error(&flags.tls_roots, &owners, reason))?;
        let cache = if flags.cache {
            DiskCache::open(flags.cache_dir.as_deref(), flags.refresh, read_only)?
        } else {
            None
        };
        Self::new(policy, fetcher, cache, flags.offline).map(Some)
    }

    fn new(
        policy: NetworkPolicy,
        fetcher: Fetcher,
        cache: Option<DiskCache>,
        offline: bool,
    ) -> Result<Self, MdsError> {
        let mut driver = Driver::for_new_run(policy, fetcher).map_err(|reason| MdsError::Io {
            message: format!("cannot start the network sender: {reason}"),
        })?;
        let cache = cache.map(Arc::new);
        if let Some(cache) = &cache {
            driver = driver.with_store(cache.clone());
        }
        let driver = if offline {
            driver.with_offline(offline_refusal())
        } else {
            driver
        };
        Ok(Self { driver, cache })
    }

    /// Enable cache writes after the directory generator proof. Keep the same driver
    /// and its recorded effects from the generator compiles.
    pub(super) fn enable_directory_cache(mut self, flags: &NetFlags) -> Result<Self, MdsError> {
        if flags.cache {
            let cache = DiskCache::open(flags.cache_dir.as_deref(), flags.refresh, false)?
                .ok_or(MdsError::Internal)?;
            let cache = Arc::new(cache);
            self.driver = self.driver.with_store(cache.clone());
            self.cache = Some(cache);
        }
        Ok(self)
    }

    /// Discard held responses if the compile fails, panics, or exceeds its output budget.
    pub(crate) fn finish_cache_compile<T>(
        net: Option<&Self>,
        compiled: Result<&miette::Result<T>, &Panicked>,
        budget: impl FnOnce(&T) -> &miette::Result<()>,
    ) {
        if let Some(cache) = net.and_then(|net| net.cache.as_deref()) {
            match compiled {
                Ok(Ok(output)) => cache.finish_compile(Ok(budget(output))),
                failure => cache.finish_compile(failure),
            }
        }
    }

    /// Take the cache paths for the output check at the end of each compile.
    pub(crate) fn take_cache_reads(net: Option<&Self>) -> Result<Vec<PathBuf>, MdsError> {
        net.and_then(|net| net.cache.as_ref())
            .map_or_else(|| Ok(Vec::new()), |cache| cache.take_reads())
    }

    pub(super) fn print_cache_notes(net: Option<&Self>, quiet: bool) {
        if let Some(cache) = net.and_then(|net| net.cache.as_deref()) {
            cache.print_notes(quiet);
        }
    }
}

fn drive(
    net: &NetRun,
    step: impl FnMut(&mds::FetchContext, &mds::FetchState) -> Result<mds::Step, MdsError>,
    observe: Option<impl FnMut(&mds::Request, &mds::Response, bool)>,
) -> Result<CompileResult, MdsError> {
    match observe {
        Some(mut observe) => net.driver.drive_observed(step, &mut observe),
        None => net.driver.drive(step),
    }
}

/// Compile the native entry with the filesystem that `fs` gives each round.
pub(super) fn compile_native(
    fs: impl Fn() -> Result<NativeFs, MdsError>,
    input: &Path,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
    net: Option<&NetRun>,
    observe: Option<impl FnMut(&mds::Request, &mds::Response, bool)>,
) -> Result<CompileResult, MdsError> {
    match net {
        None => mds::compile_native_fs(fs()?, input, runtime_vars, opts),
        Some(net) => drive(
            net,
            |ctx, state| {
                mds::compile_step_native_fs(
                    fs()?,
                    input,
                    runtime_vars.clone(),
                    opts.clone(),
                    ctx,
                    state,
                )
            },
            observe,
        ),
    }
}

/// Compile stdin with the working directory as its base.
pub(super) fn compile_source_text(
    fs: impl Fn() -> NativeFs,
    source: &str,
    runtime_vars: Option<HashMap<String, Value>>,
    opts: CompileOptions,
    net: Option<&NetRun>,
    observe: Option<impl FnMut(&mds::Request, &mds::Response, bool)>,
) -> Result<CompileResult, MdsError> {
    match net {
        None => mds::compile_str_native_fs(fs(), source, None, runtime_vars, opts),
        Some(net) => drive(
            net,
            |ctx, state| {
                mds::compile_step_str_native_fs(
                    fs(),
                    source,
                    None,
                    runtime_vars.clone(),
                    opts.clone(),
                    ctx,
                    state,
                )
            },
            observe,
        ),
    }
}

pub(super) fn compile_virtual(
    files: RevisionFiles,
    entry: &str,
    runtime_vars: Option<HashMap<String, Value>>,
    net: Option<&NetRun>,
) -> Result<CompileResult, MdsError> {
    let opts = CompileOptions::default();
    match net {
        None => mds::compile_virtual_fs(files, entry, runtime_vars, opts),
        Some(net) => net.driver.drive(|ctx, state| {
            mds::compile_step_virtual_fs(
                files.clone(),
                entry,
                runtime_vars.clone(),
                opts.clone(),
                ctx,
                state,
            )
        }),
    }
}

fn network_config(config: &ProjectConfig) -> Option<(&NetworkConfig, String)> {
    let section = config.config.network.as_ref()?;
    Some((section, safe_path(&config.shown_file())))
}

/// The policy of a run: `None` with no flag grant. Otherwise the flag grant,
/// narrowed by the `network` section of `config`.
fn effective_policy(
    flags: &NetFlags,
    config: Option<(&NetworkConfig, String)>,
    repeated: bool,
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
        .with_imports(flags.allow_imports)
        .with_methods(parse_methods(&flags.methods)?)
        .map_err(|reason| refused(format!("--allow-methods: {reason}")))?
        .with_strict_origins(flags.strict_origins);
    if repeated {
        policy = policy.for_repeated_build(flags.repeated_methods);
    }
    for (index, text) in flags.secrets.iter().enumerate() {
        let (name, secret) = parse_secret(index, text)?;
        policy = policy.with_secret(secret).map_err(|reason| {
            refused(format!(
                "--secret[{index}] \"{}\": {reason}",
                safe_inline(name)
            ))
        })?;
    }
    let Some((section, shown)) = config else {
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

/// The methods of the `--allow-methods` items. An item that is not an exact upper-case
/// method name fails, and the message shows that item only. The list rules (at most 5
/// methods, no GET or HEAD, no repeat) are the rules of `NetworkPolicy::with_methods`.
fn parse_methods(texts: &[String]) -> Result<Vec<Method>, MdsError> {
    texts
        .iter()
        .map(|text| {
            Method::parse(text).ok_or_else(|| {
                refused(format!(
                    "--allow-methods item \"{}\": {METHOD_GRANT_GRAMMAR}",
                    safe_inline(text)
                ))
            })
        })
        .collect()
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

    /// `allow` with the method grant `methods`.
    fn granted(allow: &[&str], methods: &[&str]) -> NetFlags {
        NetFlags {
            methods: methods.iter().map(|method| (*method).to_owned()).collect(),
            ..flags(allow)
        }
    }

    /// The policy of `flags` with no `mds.json`.
    fn policy_of(flags: &NetFlags, repeated: bool) -> NetworkPolicy {
        effective_policy(flags, None, repeated)
            .unwrap()
            .expect("the flags open the network")
    }

    /// The layer name of the method check of `method` under `policy`, or `None` when the
    /// check passes.
    fn method_layer(policy: &NetworkPolicy, method: Method) -> Option<&'static str> {
        policy
            .check_method(method)
            .err()
            .map(|refusal| refusal.layer().name())
    }

    /// The first step of `source` with the runtime variables `vars` under `run`: the
    /// request count of its `Need`, or the error of the step. The probe stops the drive
    /// before any send.
    fn first_step(
        run: &NetRun,
        source: &str,
        vars: &HashMap<String, Value>,
    ) -> Result<usize, MdsError> {
        let mut count = None;
        let result = run.driver.drive(|ctx, state| {
            let step = mds::compile_step_str(
                source,
                None,
                Some(vars.clone()),
                CompileOptions::default(),
                ctx,
                state,
            )?;
            let mds::Step::Need(requests) = step else {
                panic!("the fixture must need a request");
            };
            count = Some(requests.len());
            Err(MdsError::Internal)
        });
        match (result, count) {
            (Err(MdsError::Internal), Some(count)) => Ok(count),
            (Err(error), None) => Err(error),
            _ => panic!("the probe must stop before the send"),
        }
    }

    /// A directory build marks the policy as the policy of a repeated build: an effect
    /// method in the grant then needs the separate grant, at `repeated-build`. With
    /// `--allow-repeated-methods` it passes, and a method that is not in the grant still
    /// fails at `method`. Control: a single-file build gets no mark, also with the
    /// separate grant.
    #[test]
    fn a_directory_build_needs_the_separate_grant() {
        let grant = granted(&["api.example"], &["POST"]);
        let single = policy_of(&grant, false);
        assert!(!single.is_repeated_build(), "control: no mark");
        assert_eq!(method_layer(&single, Method::Post), None, "control: POST");

        let directory = policy_of(&grant, true);
        assert!(directory.is_repeated_build());
        assert_eq!(
            method_layer(&directory, Method::Post),
            Some("repeated-build")
        );
        assert_eq!(method_layer(&directory, Method::Get), None);

        let separate = NetFlags {
            repeated_methods: true,
            ..grant
        };
        let directory = policy_of(&separate, true);
        assert_eq!(method_layer(&directory, Method::Post), None);
        assert_eq!(method_layer(&directory, Method::Delete), Some("method"));
        assert!(
            !policy_of(&separate, false).is_repeated_build(),
            "the separate grant marks no single-file build"
        );
    }

    /// The `mds.json` narrowing keeps the method grant, the repeated-build mark with its
    /// separate grant, and the strict origin option: with a narrower `network.allow`, a
    /// DELETE that references a runtime value fails at `reference-origin` before its
    /// request. Control: with no strict option the same step needs the request.
    #[test]
    fn the_mds_json_narrowing_keeps_the_method_grant_and_the_strict_option() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("mds.json"),
            r#"{"network": {"allow": ["api.example"]}}"#,
        )
        .unwrap();
        let config = super::super::load_config(dir.path()).unwrap();
        let grant = || NetFlags {
            repeated_methods: true,
            ..granted(&["api.example", "other.example"], &["DELETE"])
        };
        let strict = NetFlags {
            strict_origins: true,
            ..grant()
        };
        let policy = effective_policy(&strict, config.as_ref().and_then(network_config), true)
            .unwrap()
            .expect("the flags open the network");
        assert!(policy.is_repeated_build());
        assert_eq!(method_layer(&policy, Method::Delete), None);
        assert_eq!(method_layer(&policy, Method::Post), Some("method"));

        let source = "---\ndata:\n  d: {url: 'https://api.example/items/{{id}}', method: DELETE}\n---\n{{d}}\n";
        let vars = HashMap::from([("id".to_owned(), Value::Number(7.0))]);
        let run = |flags: &NetFlags| {
            NetRun::from_flags(flags, config.as_ref(), true, false)
                .unwrap()
                .expect("the flags open the network")
        };
        assert_eq!(
            first_step(&run(&grant()), source, &vars).unwrap(),
            1,
            "control: with no strict option the step needs the DELETE"
        );
        let error = first_step(&run(&strict), source, &vars).unwrap_err();
        assert_eq!(code(&error), "mds::network_denied");
        assert!(
            error.to_string().contains("reference-origin"),
            "the narrowed policy keeps the strict option: {error}"
        );
    }

    /// A `--allow-methods` item that is not an effect method name fails with
    /// `mds::invalid_options` and shows that item only; a list rule of the core names the
    /// flag. Control: POST passes.
    #[test]
    fn a_refused_method_item_names_the_flag_and_the_item() {
        assert!(effective_policy(&granted(&["api.example"], &["POST"]), None, false).is_ok());
        let error = effective_policy(&granted(&["api.example"], &["POST", "TRACE"]), None, false)
            .unwrap_err();
        assert_eq!(code(&error), "mds::invalid_options");
        assert!(
            error.to_string().contains(
                "--allow-methods item \"TRACE\": expected POST, PUT, PATCH, DELETE or OPTIONS"
            ),
            "{error}"
        );
        let error =
            effective_policy(&granted(&["api.example"], &["HEAD"]), None, false).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("--allow-methods: GET and HEAD need no method grant"),
            "{error}"
        );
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
        assert!(
            NetRun::from_flags(&flags(&[]), config.as_ref(), false, false)
                .unwrap()
                .is_none()
        );
        let control = NetRun::from_flags(
            &NetFlags {
                allow_imports: true,
                ..flags(&["api.example"])
            },
            config.as_ref(),
            false,
            false,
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
            NetRun::new(policy.clone(), fetcher, None, false).expect("the CLI run must start")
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
        let error =
            effective_policy(&flags(&["api.example", "HTTP://x"]), None, false).unwrap_err();
        assert_eq!(code(&error), "mds::invalid_options");
        assert!(
            error.to_string().contains("--allow-net item \"HTTP://x\""),
            "{error}"
        );
        assert!(effective_policy(&flags(&["api.example"]), None, false).is_ok());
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
        let error = effective_policy(&unset, None, false).unwrap_err();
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
        let Err(error) = effective_policy(&typed_value, None, false) else {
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
        let Err(error) = effective_policy(&value_as_var, None, false) else {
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
