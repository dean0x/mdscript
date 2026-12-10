//! The native build's response cache.

use std::ffi::OsString;
use std::fmt;
use std::fs::{self, ReadDir};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mds::{
    CacheRule, MdsError, Request, RequestId, Response, MAX_RESPONSE_BYTES,
    MAX_RESPONSE_HEADER_BYTES,
};
use mds_fetch::ResponseStore;
use ring::{
    hmac,
    rand::{SecureRandom as _, SystemRandom},
};
use subtle::ConstantTimeEq as _;

use crate::input::resolve_directory_argument;
use crate::output::{
    ewriteln, io_cause, reject_forbidden_output_path, reject_non_utf8_output_path, safe_inline,
    safe_path, Panicked, WriteTarget,
};
use crate::write::{
    create_new_private, is_temporary_name, private_folder, read_capped, remove_proven,
    write_private, CappedRead, DirIdentity, NotRemoved, PrivateIo, Removal,
};

const ENTRY_CAP: usize = MAX_RESPONSE_BYTES as usize + 2 * MAX_RESPONSE_HEADER_BYTES + 1024;
const STORE_ENTRIES: usize = 4096;
const STORE_BYTES: u64 = 1024 * 1024 * 1024;
const STORE_NAMES: usize = STORE_ENTRIES + 64;
const CLEAR_NAMES: usize = 8192;
const PREFIX: &[u8; 10] = b"MDSCACHE\x00\x01";
const TAG_BYTES: usize = 32;
const KEY_BYTES: usize = 32;
const ENTRY_DOMAIN: &[u8] = b"mds-cache-entry-1";
const NAME_DOMAIN: &[u8] = b"mds-cache-name-1";
const KEY_REFUSAL: &str = "--cache: the cache key must be a 32-byte file that only you can read";
const MOVED: &str = "the cache folder has changed";

#[derive(Debug)]
struct CacheFolder {
    path: PathBuf,
    identity: DirIdentity,
}

impl CacheFolder {
    fn target(&self, name: impl AsRef<Path>) -> WriteTarget {
        WriteTarget::new(self.path.join(name), PathBuf::from("cache")).below_checked_anchor(
            &self.path,
            0,
            self.identity,
        )
    }

    fn read_dir(&self) -> Result<ReadDir, PrivateIo> {
        if DirIdentity::of(&self.path) != Some(self.identity) {
            return Err(PrivateIo::AnchorMoved);
        }
        let entries = fs::read_dir(&self.path).map_err(PrivateIo::Io)?;
        if DirIdentity::of(&self.path) != Some(self.identity) {
            return Err(PrivateIo::AnchorMoved);
        }
        Ok(entries)
    }
}

fn refusal(message: impl Into<String>) -> MdsError {
    MdsError::Io {
        message: message.into(),
    }
}

pub(crate) fn offline_refusal() -> MdsError {
    refusal("--offline: a request has no fresh cache entry, and the run sends nothing")
}

fn os_var(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

fn user_base(mut var: impl FnMut(&str) -> Option<OsString>) -> Result<PathBuf, MdsError> {
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(value) = var("XDG_CACHE_HOME").filter(|value| !value.is_empty()) {
        return absolute_base("XDG_CACHE_HOME", Some(value));
    }
    #[cfg(windows)]
    {
        absolute_base("LOCALAPPDATA", var("LOCALAPPDATA"))
    }
    #[cfg(target_os = "macos")]
    {
        absolute_base("HOME", var("HOME")).map(|home| home.join("Library/Caches"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        absolute_base("HOME", var("HOME")).map(|home| home.join(".cache"))
    }
}

fn absolute_base(name: &'static str, value: Option<OsString>) -> Result<PathBuf, MdsError> {
    let unavailable = |why: &str| {
        refusal(format!(
            "--cache: the per-user cache folder is unavailable: {name} {why}"
        ))
    };
    let path = PathBuf::from(
        value
            .filter(|v| !v.is_empty())
            .ok_or_else(|| unavailable("is unset"))?,
    );
    mds::reject_forbidden_path("cache environment path", &path, name)
        .map_err(|_| unavailable("holds a forbidden character"))?;
    if !path.is_absolute() {
        return Err(unavailable("is relative"));
    }
    Ok(path)
}

fn folder_cause(failure: &PrivateIo) -> String {
    match failure {
        #[cfg(unix)]
        PrivateIo::FolderNotPrivate => "must belong to you and be closed to other users".into(),
        PrivateIo::Link => "must not be a link".into(),
        _ => private_cause(failure),
    }
}

fn private_cause(failure: &PrivateIo) -> String {
    match failure {
        PrivateIo::Exists => "a file already exists".into(),
        PrivateIo::NotAFile => "an entry is not a regular file".into(),
        PrivateIo::Link => "an entry must not be a link".into(),
        #[cfg(unix)]
        PrivateIo::FolderNotPrivate => "the cache folder is not private".into(),
        PrivateIo::AnchorMoved => MOVED.into(),
        PrivateIo::Io(e) | PrivateIo::NotSynced(e) => io_cause(e),
    }
}

fn user_folder(base: &Path, create: bool) -> Result<Option<CacheFolder>, MdsError> {
    let path = base.join("mds");
    let target = WriteTarget::new(path.clone(), PathBuf::from("mds"));
    let identity = private_folder(&target, create).map_err(|failure| {
        refusal(format!(
            "--cache: the per-user cache folder: {}",
            safe_inline(folder_cause(&failure))
        ))
    })?;
    Ok(identity.map(|identity| CacheFolder { path, identity }))
}

fn project_folder(typed: &Path, create: bool) -> Result<Option<CacheFolder>, MdsError> {
    reject_forbidden_output_path("--cache-dir", typed.as_os_str())?;
    let text = reject_non_utf8_output_path("--cache-dir", typed.as_os_str())?;
    let shown = safe_path(typed);
    let invalid_leaf = || refusal(format!("--cache-dir \"{shown}\": expected a folder name"));
    // `components` drops a final dot. Do not turn `folder/.` into `folder`.
    let last = text
        .trim_end_matches(std::path::is_separator)
        .rsplit(std::path::is_separator)
        .next();
    let Some(Component::Normal(name)) = typed.components().next_back() else {
        return Err(invalid_leaf());
    };
    if matches!(last, Some("." | "..")) {
        return Err(invalid_leaf());
    }
    let parent = typed
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = resolve_directory_argument(parent)?;
    let identity = DirIdentity::of(&parent).ok_or_else(|| {
        refusal(format!(
            "--cache-dir \"{shown}\": cannot check the parent folder"
        ))
    })?;
    let path = parent.join(name);
    let target = WriteTarget::new(path.clone(), typed.to_path_buf())
        .below_checked_anchor(&parent, 0, identity);
    let checked = private_folder(&target, create).map_err(|failure| {
        refusal(format!(
            "--cache-dir \"{shown}\": {}",
            safe_inline(folder_cause(&failure))
        ))
    })?;
    Ok(checked.map(|identity| CacheFolder { path, identity }))
}

fn load_key(target: &WriteTarget) -> Result<hmac::Key, MdsError> {
    load_or_create_key(target, |target| {
        let mut bytes = [0; KEY_BYTES];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| PrivateIo::Io(io::Error::other("cannot make random bytes")))?;
        create_new_private(target, &bytes)
    })
}

fn read_key(target: &WriteTarget) -> Result<Option<hmac::Key>, MdsError> {
    match read_capped(target, KEY_BYTES as u64 + 1) {
        Ok(Some(CappedRead::Bytes {
            bytes,
            private: true,
        })) if bytes.len() == KEY_BYTES => Ok(Some(hmac::Key::new(hmac::HMAC_SHA256, &bytes))),
        Ok(None) => Ok(None),
        Ok(Some(_)) | Err(PrivateIo::Link | PrivateIo::NotAFile) => Err(refusal(KEY_REFUSAL)),
        Err(e) => Err(refusal(format!(
            "--cache: cannot read the cache key: {}",
            safe_inline(private_cause(&e))
        ))),
    }
}

fn load_or_create_key(
    target: &WriteTarget,
    mut create: impl FnMut(&WriteTarget) -> Result<(), PrivateIo>,
) -> Result<hmac::Key, MdsError> {
    const CREATE_ATTEMPTS: usize = 3;
    for attempt in 0..=CREATE_ATTEMPTS {
        if let Some(key) = read_key(target)? {
            return Ok(key);
        }
        if attempt < CREATE_ATTEMPTS {
            match create(target) {
                Ok(()) | Err(PrivateIo::Exists) => (),
                Err(e) => {
                    return Err(refusal(format!(
                        "--cache: cannot create the cache key: {}",
                        safe_inline(private_cause(&e))
                    )))
                }
            }
        }
    }
    Err(refusal(KEY_REFUSAL))
}

fn entry_name(key: &hmac::Key, id: RequestId) -> String {
    let mut mac = hmac::Context::with_key(key);
    mac.update(NAME_DOMAIN);
    mac.update(id.as_hex().as_bytes());
    let mut name = String::with_capacity(2 * TAG_BYTES);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &byte in mac.sign().as_ref() {
        name.push(char::from(HEX[usize::from(byte >> 4)]));
        name.push(char::from(HEX[usize::from(byte & 15)]));
    }
    name
}

// All integers are big endian. Every field after the prefix has a u32 byte length.
fn field(out: &mut Vec<u8>, bytes: &[u8]) -> Option<()> {
    out.extend_from_slice(&u32::try_from(bytes.len()).ok()?.to_be_bytes());
    out.extend_from_slice(bytes);
    Some(())
}

fn encode(key: &hmac::Key, id: RequestId, fetched: u64, answer: &Response) -> Option<Vec<u8>> {
    let Response::Http {
        status: status @ 200..=299,
        headers,
        body,
        ..
    } = answer
    else {
        return None;
    };
    if body.len() > MAX_RESPONSE_BYTES as usize || headers.len() > MAX_RESPONSE_HEADER_BYTES / 4 {
        return None;
    }
    // Use the core's header byte accounting. This bounds the space before allocation.
    let header_bytes = headers.iter().try_fold(0usize, |sum, (name, value)| {
        sum.checked_add(name.len())?
            .checked_add(value.len())?
            .checked_add(4)
    })?;
    if header_bytes > MAX_RESPONSE_HEADER_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(128 + header_bytes + 4 * headers.len() + body.len());
    out.extend_from_slice(PREFIX);
    field(&mut out, id.as_hex().as_bytes())?;
    field(&mut out, &fetched.to_be_bytes())?;
    field(&mut out, &status.to_be_bytes())?;
    field(&mut out, &u32::try_from(headers.len()).ok()?.to_be_bytes())?;
    for (name, value) in headers {
        field(&mut out, name.as_bytes())?;
        field(&mut out, value)?;
    }
    field(&mut out, body)?;
    out.extend_from_slice(entry_tag(key, &out).as_ref());
    Some(out)
}

fn entry_tag(key: &hmac::Key, data: &[u8]) -> hmac::Tag {
    let mut mac = hmac::Context::with_key(key);
    mac.update(ENTRY_DOMAIN);
    mac.update(data);
    mac.sign()
}

fn take_field<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (length, tail) = rest.split_first_chunk::<4>()?;
    let (field, tail) = tail.split_at_checked(u32::from_be_bytes(*length) as usize)?;
    *rest = tail;
    Some(field)
}

fn decode(key: &hmac::Key, id: RequestId, entry: &[u8]) -> Option<(u64, Response)> {
    let tag_start = entry.len().checked_sub(TAG_BYTES)?;
    let (data, tag) = entry.split_at(tag_start);
    if !bool::from(entry_tag(key, data).as_ref().ct_eq(tag)) {
        return None;
    }
    decode_fields(id, data)
}

fn decode_fields(id: RequestId, data: &[u8]) -> Option<(u64, Response)> {
    let mut rest = data.strip_prefix(PREFIX)?;
    if take_field(&mut rest)? != id.as_hex().as_bytes() {
        return None;
    }
    let fetched = u64::from_be_bytes(take_field(&mut rest)?.try_into().ok()?);
    let status = u16::from_be_bytes(take_field(&mut rest)?.try_into().ok()?);
    let count = u32::from_be_bytes(take_field(&mut rest)?.try_into().ok()?) as usize;
    if !(200..=299).contains(&status) || count > MAX_RESPONSE_HEADER_BYTES / 4 {
        return None;
    }
    let mut headers = Vec::with_capacity(count);
    let mut header_bytes = 0;
    for _ in 0..count {
        let name = std::str::from_utf8(take_field(&mut rest)?).ok()?;
        let value = take_field(&mut rest)?;
        header_bytes += name.len() + value.len() + 4;
        if header_bytes > MAX_RESPONSE_HEADER_BYTES || !mds::envelope_keeps_header(name) {
            return None;
        }
        headers.push((name.to_owned(), value.to_vec()));
    }
    let body = take_field(&mut rest)?;
    if !rest.is_empty() || body.len() > MAX_RESPONSE_BYTES as usize {
        return None;
    }
    Some((fetched, Response::http(status, headers, body.to_vec())))
}

fn epoch_nanos(time: SystemTime) -> Option<u64> {
    u64::try_from(time.duration_since(UNIX_EPOCH).ok()?.as_nanos()).ok()
}

fn enabled(rule: CacheRule) -> bool {
    match rule {
        CacheRule::Forever => true,
        CacheRule::Ttl(ttl) => !ttl.is_zero(),
        _ => false,
    }
}

fn fresh(rule: CacheRule, fetched: u64, now: u64, refresh_after: Option<u64>) -> bool {
    let Some(age) = now.checked_sub(fetched) else {
        return false;
    };
    if refresh_after.is_some_and(|start| fetched < start) {
        return false;
    }
    match rule {
        CacheRule::Forever => true,
        CacheRule::Ttl(ttl) => !ttl.is_zero() && Duration::from_nanos(age) <= ttl,
        _ => false,
    }
}

/// The directory and key admitted for one build. Do not show either in `Debug`.
pub(crate) struct DiskCache {
    folder: CacheFolder,
    key: hmac::Key,
    key_path: PathBuf,
    start: SystemTime,
    refresh: bool,
    read_only: bool,
    store: Mutex<StoreState>,
}

impl fmt::Debug for DiskCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiskCache").finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Usage {
    entries: usize,
    bytes: u64,
}

impl Usage {
    fn measure(folder: &CacheFolder) -> Result<Option<Self>, PrivateIo> {
        Self::measure_entries(folder.read_dir()?, fs::DirEntry::metadata)
    }

    fn measure_entries(
        mut entries: ReadDir,
        mut metadata: impl FnMut(&fs::DirEntry) -> io::Result<fs::Metadata>,
    ) -> Result<Option<Self>, PrivateIo> {
        let mut usage = Self::default();
        for _ in 0..STORE_NAMES {
            let Some(entry) = entries.next() else {
                return Ok(Some(usage));
            };
            let entry = entry.map_err(PrivateIo::Io)?;
            if !digest_name(&entry.file_name()) {
                continue;
            }
            let meta = match metadata(&entry) {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(PrivateIo::Io(e)),
            };
            if meta.is_file() {
                usage.entries += 1;
                usage.bytes = usage.bytes.saturating_add(meta.len());
                if usage.entries >= STORE_ENTRIES || usage.bytes >= STORE_BYTES {
                    return Ok(None);
                }
            }
        }
        Ok(None)
    }

    fn can_add(&self, entries: usize, bytes: u64) -> bool {
        self.entries.saturating_add(entries) <= STORE_ENTRIES
            && self.bytes.saturating_add(bytes) <= STORE_BYTES
    }
}

#[derive(Default)]
enum StoreBudget {
    #[default]
    Unmeasured,
    Measured(Usage),
    Full,
    Unavailable,
}

struct HeldEntry {
    id: RequestId,
    bytes: Vec<u8>,
}

#[derive(Default)]
struct HeldEntries {
    entries: Vec<HeldEntry>,
    bytes: u64,
    refused_bytes: Option<u64>,
}

#[derive(Default)]
struct StoreState {
    /// Entry paths for the current compile's output check.
    reads: Vec<PathBuf>,
    /// One compile holds at most the unused part of the run's 4096 entries and 1 GiB.
    held: HeldEntries,
    budget: StoreBudget,
    failure: Option<PrivateIo>,
}

impl StoreState {
    fn record_failure(&mut self, failure: PrivateIo) {
        if self.failure.is_none() {
            self.failure = Some(failure);
        }
    }
}

impl DiskCache {
    /// In read-only mode, an absent folder or key means there is no store.
    pub(crate) fn open(
        directory: Option<&Path>,
        refresh: bool,
        read_only: bool,
    ) -> Result<Option<Self>, MdsError> {
        Self::open_at_base(&user_base(os_var)?, directory, refresh, read_only)
    }

    fn open_at_base(
        base: &Path,
        directory: Option<&Path>,
        refresh: bool,
        read_only: bool,
    ) -> Result<Option<Self>, MdsError> {
        let start = SystemTime::now();
        let user = user_folder(base, !read_only)?;
        if user.is_none() && !read_only {
            return Err(refusal("--cache: the per-user cache folder is unavailable"));
        }
        let project = if let Some(typed) = directory {
            let Some(folder) = project_folder(typed, !read_only)? else {
                return if read_only {
                    Ok(None)
                } else {
                    Err(refusal("--cache-dir: the cache folder is unavailable"))
                };
            };
            Some(folder)
        } else {
            None
        };
        let Some(user) = user else {
            return Ok(None);
        };
        let target = user.target("key");
        let key = if read_only {
            let Some(key) = read_key(&target)? else {
                return Ok(None);
            };
            key
        } else {
            load_key(&target)?
        };
        Ok(Some(Self::new(
            project.unwrap_or(user),
            key,
            target.path,
            refresh,
            read_only,
            start,
        )))
    }

    fn new(
        folder: CacheFolder,
        key: hmac::Key,
        key_path: PathBuf,
        refresh: bool,
        read_only: bool,
        start: SystemTime,
    ) -> Self {
        Self {
            folder,
            key,
            key_path,
            refresh,
            read_only,
            start,
            store: Mutex::new(StoreState::default()),
        }
    }

    pub(super) fn take_reads(&self) -> Result<Vec<PathBuf>, MdsError> {
        let mut state = self.store.lock().map_err(|_| MdsError::Internal)?;
        let mut reads = std::mem::take(&mut state.reads);
        reads.push(self.key_path.clone());
        Ok(reads)
    }

    fn lookup_entry(&self, id: RequestId, rule: CacheRule) -> Result<Option<Response>, MdsError> {
        if !enabled(rule) {
            return Ok(None);
        }
        let target = self.folder.target(entry_name(&self.key, id));
        {
            let mut state = self.store.lock().map_err(|_| MdsError::Internal)?;
            if state.reads.len() >= mds::MAX_REQUESTS_PER_COMPILE {
                return Err(MdsError::Internal);
            }
            state.reads.push(target.path.clone());
        }
        let read = read_capped(&target, ENTRY_CAP as u64 + 1).map_err(|failure| {
            refusal(format!(
                "cannot read the response cache: {}",
                safe_inline(private_cause(&failure))
            ))
        })?;
        let Some(CappedRead::Bytes { bytes, .. }) = read else {
            return Ok(None);
        };
        if bytes.len() > ENTRY_CAP {
            return Ok(None);
        }
        let Some((fetched, response)) = decode(&self.key, id, &bytes) else {
            return Ok(None);
        };
        let Some(now) = epoch_nanos(SystemTime::now()) else {
            return Ok(None);
        };
        let refresh_after = if self.refresh {
            let Some(start) = epoch_nanos(self.start) else {
                return Ok(None);
            };
            Some(start)
        } else {
            None
        };
        Ok(fresh(rule, fetched, now, refresh_after).then_some(response))
    }

    fn hold_entry(&self, id: RequestId, rule: CacheRule, response: &Response) {
        if self.read_only || !enabled(rule) {
            return;
        }
        let Ok(mut state) = self.store.lock() else {
            return;
        };
        if matches!(state.budget, StoreBudget::Unmeasured) {
            state.budget = match Usage::measure(&self.folder) {
                Ok(Some(usage)) => StoreBudget::Measured(usage),
                Ok(None) => StoreBudget::Full,
                Err(failure) => {
                    state.record_failure(failure);
                    StoreBudget::Unavailable
                }
            };
        }
        let StoreBudget::Measured(usage) = &state.budget else {
            return;
        };
        if state.held.refused_bytes.is_some() {
            return;
        }
        let Some(bytes) = epoch_nanos(SystemTime::now().max(self.start))
            .and_then(|time| encode(&self.key, id, time, response))
        else {
            state.record_failure(PrivateIo::Io(io::ErrorKind::InvalidData.into()));
            return;
        };
        let len = bytes.len() as u64;
        let next_bytes = state.held.bytes + len;
        if !usage.can_add(state.held.entries.len() + 1, next_bytes) {
            state.held.refused_bytes = Some(len);
            return;
        }
        state.held.entries.push(HeldEntry { id, bytes });
        state.held.bytes = next_bytes;
    }

    /// Write or discard the entries of this compile, outside its panic boundary.
    pub(super) fn finish_compile<T>(&self, compiled: Result<&miette::Result<T>, &Panicked>) {
        if self.read_only {
            return;
        }
        let Ok(mut state) = self.store.lock() else {
            return;
        };
        let held = std::mem::take(&mut state.held);
        if !matches!(compiled, Ok(Ok(_))) {
            return;
        }
        for HeldEntry { id, bytes } in held.entries {
            let target = self.folder.target(entry_name(&self.key, id));
            match write_private(&target, &bytes) {
                Ok(()) => {
                    if let StoreBudget::Measured(usage) = &mut state.budget {
                        usage.entries += 1;
                        usage.bytes += bytes.len() as u64;
                    }
                }
                Err(failure) => state.record_failure(failure),
            }
        }
        // A failed write does not use any of the run's budget.
        if let (Some(len), StoreBudget::Measured(usage)) = (held.refused_bytes, &state.budget) {
            if !usage.can_add(1, len) {
                state.budget = StoreBudget::Full;
            }
        }
    }

    pub(crate) fn print_notes(&self, quiet: bool) {
        if quiet {
            return;
        }
        let Ok(mut state) = self.store.lock() else {
            return;
        };
        if matches!(state.budget, StoreBudget::Full) {
            ewriteln!("notice: the response cache is full (4096 entries or 1 GiB); new responses are not stored");
            state.budget = StoreBudget::Unavailable;
        }
        if let Some(failure) = state.failure.take() {
            ewriteln!(
                "warning: a response could not be stored in the response cache: {}",
                safe_inline(private_cause(&failure))
            );
        }
    }

    #[cfg(test)]
    fn full(&self) -> bool {
        matches!(self.store.lock().unwrap().budget, StoreBudget::Full)
    }

    #[cfg(test)]
    fn write_failed(&self) -> bool {
        self.store.lock().unwrap().failure.is_some()
    }

    #[cfg(test)]
    fn set_usage(&self, entries: usize, bytes: u64) {
        self.store.lock().unwrap().budget = StoreBudget::Measured(Usage { entries, bytes });
    }
}

impl ResponseStore for DiskCache {
    fn lookup(&self, request: &Request) -> Result<Option<Response>, MdsError> {
        self.lookup_entry(request.id(), request.cache())
    }

    fn store(&self, request: &Request, response: &Response) {
        self.hold_entry(request.id(), request.cache(), response);
    }
}

fn digest_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| RequestId::parse_hex(name).is_ok())
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ClearCounts {
    removed: usize,
    kept: usize,
    capped: bool,
}

fn clear(folder: &CacheFolder) -> Result<ClearCounts, MdsError> {
    clear_with(folder, |target| remove_proven(target, has_entry_prefix))
}

fn has_entry_prefix(file: &mut fs::File) -> io::Result<bool> {
    let size = PREFIX.len() as u64;
    Ok(mds::read_at_most(file, size, size)? == PREFIX)
}

fn clear_with(
    folder: &CacheFolder,
    mut remove: impl FnMut(&WriteTarget) -> Result<Removal, NotRemoved>,
) -> Result<ClearCounts, MdsError> {
    let mut counts = ClearCounts::default();
    let walk_failed = |failure| {
        refusal(format!(
            "cannot list the response cache: {}",
            safe_inline(private_cause(&failure))
        ))
    };
    let entries = folder.read_dir().map_err(walk_failed)?;
    for (index, entry) in entries.take(CLEAR_NAMES).enumerate() {
        counts.capped = index + 1 == CLEAR_NAMES;
        let name = entry
            .map_err(PrivateIo::Io)
            .map_err(walk_failed)?
            .file_name();
        if !digest_name(&name) && !is_temporary_name(&name) {
            counts.kept += 1;
            continue;
        }
        match remove(&folder.target(&name)) {
            Ok(Removal::Removed) => counts.removed += 1,
            Ok(Removal::Kept)
            | Err(NotRemoved::Changed | NotRemoved::Link | NotRemoved::NotAFile) => {
                counts.kept += 1;
            }
            Ok(Removal::Missing) => (),
            Err(_) => {
                return Err(refusal(
                    "cannot clear the response cache: an entry could not be removed",
                ))
            }
        }
    }
    Ok(counts)
}

pub(super) fn run_clear(directory: Option<&Path>, quiet: bool) -> Result<(), MdsError> {
    let folder = match directory {
        Some(typed) => project_folder(typed, false)?,
        None => user_folder(&user_base(os_var)?, false)?,
    };
    let counts = folder.as_ref().map(clear).transpose()?.unwrap_or_default();
    if !quiet {
        let ClearCounts {
            removed,
            kept,
            capped,
        } = counts;
        ewriteln!(
            "removed {} cache entries; kept {} files",
            safe_inline(removed),
            safe_inline(kept)
        );
        if capped {
            ewriteln!("notice: the response cache clear walk reached its limit (8192 names)");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;
    use std::fs;
    use std::time::Duration;

    thread_local! {
        // Track only allocations on the test thread and only during decode.
        static LARGEST_ALLOC: Cell<Option<usize>> = const { Cell::new(None) };
    }

    struct MeasureAlloc;

    // SAFETY: Only System allocates and frees pointers. The counter observes layout sizes.
    unsafe impl GlobalAlloc for MeasureAlloc {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = LARGEST_ALLOC.try_with(|largest| {
                if let Some(size) = largest.get() {
                    largest.set(Some(size.max(layout.size())));
                }
            });
            // SAFETY: The caller upholds System's allocation contract.
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            // SAFETY: System allocated this pointer with this layout.
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: MeasureAlloc = MeasureAlloc;

    fn key(byte: u8) -> hmac::Key {
        hmac::Key::new(hmac::HMAC_SHA256, &[byte; 32])
    }

    fn request_id(byte: char) -> RequestId {
        RequestId::parse_hex(&byte.to_string().repeat(64)).unwrap()
    }

    fn folder(dir: &Path) -> CacheFolder {
        CacheFolder {
            path: dir.to_path_buf(),
            identity: DirIdentity::of(dir).unwrap(),
        }
    }

    fn cache(dir: &Path) -> DiskCache {
        DiskCache::new(
            folder(dir),
            key(1),
            dir.join("key"),
            false,
            false,
            SystemTime::now(),
        )
    }

    fn answer() -> Response {
        Response::http(
            203,
            vec![("x-label".into(), b"label".to_vec())],
            b"data".to_vec(),
        )
    }

    fn message(error: MdsError) -> String {
        let MdsError::Io { message } = error else {
            panic!("expected an I/O refusal");
        };
        message
    }

    #[test]
    fn the_user_base_requires_an_absolute_path_and_does_not_show_its_value() {
        for (value, why) in [
            (None, "unset"),
            (Some(""), "unset"),
            (Some("private-marker"), "relative"),
            (Some("private\tmarker"), "holds a forbidden character"),
        ] {
            let text = message(user_base(|_| value.map(OsString::from)).unwrap_err());
            assert!(!text.contains("private"));
            assert!(text.ends_with(why));
        }
        let dir = tempfile::tempdir().unwrap();
        let base = user_base(|_| Some(dir.path().as_os_str().to_owned())).unwrap();
        #[cfg(windows)]
        assert_eq!(
            user_base(|var| (var == "LOCALAPPDATA").then(|| dir.path().as_os_str().to_owned()))
                .unwrap(),
            dir.path()
        );
        #[cfg(target_os = "macos")]
        assert_eq!(base, dir.path().join("Library/Caches"));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(base, dir.path());
        #[cfg(all(unix, not(target_os = "macos")))]
        assert_eq!(
            user_base(|var| (var == "HOME").then(|| dir.path().as_os_str().to_owned())).unwrap(),
            dir.path().join(".cache")
        );
    }

    #[test]
    fn a_key_is_created_once_and_a_lost_create_reads_the_winner() {
        let dir = tempfile::tempdir().unwrap();
        let target = folder(dir.path()).target("key");
        let created = load_key(&target).unwrap();
        assert_eq!(fs::metadata(&target.path).unwrap().len(), 32);
        let existing = load_or_create_key(&target, |_| panic!("the key exists")).unwrap();
        let id = request_id('a');
        assert_eq!(entry_name(&existing, id), entry_name(&created, id));
        let race = folder(dir.path()).target("race");
        let winner = load_or_create_key(&race, |t| {
            crate::write::create_new_private(t, &[7; 32]).unwrap();
            Err(crate::write::PrivateIo::Exists)
        })
        .unwrap();
        assert_eq!(entry_name(&winner, id), entry_name(&key(7), id));
        assert_ne!(entry_name(&winner, id), entry_name(&existing, id));
    }

    #[test]
    fn an_invalid_key_is_refused_without_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let target = folder(dir.path()).target("key");
        let valid = [4; 32];
        for bytes in [&valid[..0], &valid[..31], &[0; 33], &valid] {
            crate::write::create_new_private(&target, bytes).unwrap();
            if bytes.len() == 32 {
                assert!(load_key(&target).is_ok());
            } else {
                assert!(message(load_key(&target).unwrap_err()).contains("32-byte file"));
                assert!(fs::read(&target.path).unwrap() == bytes);
            }
            fs::remove_file(&target.path).unwrap();
        }
    }

    #[test]
    fn folder_clear_never_creates_and_bad_leaves_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("entries");
        assert!(project_folder(&at, false).unwrap().is_none());
        assert!(!at.exists());
        assert!(user_folder(&at, false).unwrap().is_none());
        assert!(!at.exists());
        assert!(project_folder(&at, true).unwrap().is_some());
        for bad in [
            at.join("."),
            at.join(".."),
            PathBuf::from("."),
            PathBuf::from(".."),
            at.ancestors().last().unwrap().to_owned(),
        ] {
            assert!(message(project_folder(&bad, false).unwrap_err()).contains("--cache-dir"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_open_project_folder_and_a_link_fail_the_private_folder_check() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("entries");
        let link = dir.path().join("link");
        project_folder(&at, true).unwrap().unwrap();
        symlink(&at, &link).unwrap();
        assert!(message(project_folder(&link, true).unwrap_err()).contains("must not be a link"));
        fs::set_permissions(&at, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(message(project_folder(&at, true).unwrap_err()).contains("closed to other users"));
        fs::set_permissions(&at, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(project_folder(&at, true).unwrap().is_some());
    }

    #[test]
    fn the_entry_checks_its_tag_and_request_id() {
        let id = request_id('a');
        let key = key(7);
        let bytes = encode(&key, id, 42, &answer()).unwrap();
        let (data, tag) = bytes.split_at(bytes.len() - TAG_BYTES);
        let legacy_input = [b"mds-cache-entry-1".as_slice(), data].concat();
        assert!(hmac::verify(&key, &legacy_input, tag).is_ok());
        let (
            fetched,
            Response::Http {
                status,
                headers,
                body,
                ..
            },
        ) = decode(&key, id, &bytes).unwrap()
        else {
            panic!("expected an HTTP entry");
        };
        assert_eq!(
            (fetched, status, headers.len(), body.as_slice()),
            (42, 203, 1, &b"data"[..])
        );
        for offset in [
            0,
            8,
            14,
            82,
            94,
            108,
            119,
            bytes.len() - 33,
            bytes.len() - 1,
        ] {
            let mut changed = bytes.clone();
            changed[offset] ^= 1;
            assert!(decode(&key, id, &changed).is_none());
        }
        assert!(decode(&key, request_id('b'), &bytes).is_none());
        assert!(decode(&key, id, &bytes[..bytes.len() - 1]).is_none());
    }

    #[test]
    fn entry_verification_does_not_copy_the_payload() {
        const BODY_BYTES: usize = 1024 * 1024;
        let id = request_id('a');
        let key = key(7);
        let answer = Response::http(200, Vec::new(), vec![b'x'; BODY_BYTES]);
        let mut entry = encode(&key, id, 42, &answer).unwrap();

        let decode_measured = |entry: &[u8]| {
            LARGEST_ALLOC.set(Some(0));
            let response = decode(&key, id, entry);
            (response, LARGEST_ALLOC.replace(None).unwrap())
        };
        let (response, largest) = decode_measured(&entry);
        assert!(
            matches!(response, Some((42, Response::Http { body, .. })) if body.len() == BODY_BYTES)
        );
        assert!(
            largest <= BODY_BYTES,
            "decode allocated {largest} bytes in one block"
        );

        let last = entry.last_mut().unwrap();
        *last ^= 1;
        let (response, largest) = decode_measured(&entry);
        assert!(response.is_none());
        assert!(
            largest < BODY_BYTES,
            "an invalid tag allowed a payload allocation"
        );
    }

    #[test]
    fn the_verified_payload_must_have_complete_and_valid_fields() {
        let id = request_id('a');
        let payload = |status: u16, count: u32, header: &[u8]| {
            let mut data = PREFIX.to_vec();
            for bytes in [
                id.as_hex().as_bytes(),
                &42u64.to_be_bytes(),
                &status.to_be_bytes(),
                &count.to_be_bytes(),
                header,
                b"value",
                b"body",
            ] {
                field(&mut data, bytes).unwrap();
            }
            data
        };
        let good = payload(200, 1, b"x-label");
        assert!(decode_fields(id, &good).is_some());
        for end in 0..good.len() {
            assert!(decode_fields(id, &good[..end]).is_none());
        }
        for other in [
            payload(304, 1, b"x-label"),
            payload(200, u32::MAX, b"x-label"),
            payload(200, 1, b"Set-Cookie"),
            payload(200, 1, &[255]),
            [good.as_slice(), &[0]].concat(),
        ] {
            assert!(decode_fields(id, &other).is_none());
        }
    }

    #[test]
    fn a_full_size_response_hits_and_an_oversize_file_misses() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(dir.path());
        let id = request_id('a');
        let rule = CacheRule::Forever;
        let header = "x-label";
        let answer = Response::http(
            200,
            vec![(
                header.into(),
                vec![b'x'; MAX_RESPONSE_HEADER_BYTES - header.len() - 4],
            )],
            vec![b'x'; MAX_RESPONSE_BYTES as usize],
        );
        cache.hold_entry(id, rule, &answer);
        cache.finish_compile(Ok(&Ok(())));
        let Some(Response::Http { body, headers, .. }) = cache.lookup_entry(id, rule).unwrap()
        else {
            panic!("expected the full size entry to hit");
        };
        assert_eq!(body.len(), MAX_RESPONSE_BYTES as usize);
        assert_eq!(
            headers[0].1.len() + header.len() + 4,
            MAX_RESPONSE_HEADER_BYTES
        );
        let path = dir.path().join(entry_name(&key(1), id));
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(ENTRY_CAP as u64 + 1)
            .unwrap();
        assert!(cache.lookup_entry(id, rule).unwrap().is_none());
    }

    #[test]
    fn freshness_checks_future_time_ttl_and_refresh_start() {
        let ttl = CacheRule::Ttl(Duration::from_nanos(10));
        assert!(!fresh(CacheRule::Forever, 11, 10, None));
        assert!(fresh(ttl, 10, 20, None));
        assert!(!fresh(ttl, 10, 21, None));
        assert!(fresh(CacheRule::Ttl(Duration::MAX), 0, u64::MAX, None));
        assert!(!fresh(CacheRule::Forever, 10, 20, Some(11)));
        assert!(fresh(CacheRule::Forever, 11, 20, Some(11)));
        assert!(!fresh(CacheRule::Off, 10, 10, None));
        assert!(!fresh(CacheRule::Ttl(Duration::ZERO), 10, 10, None));
    }

    #[test]
    fn a_non_file_read_refusal_is_not_the_offline_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(dir.path());
        let id = request_id('a');
        let rule = CacheRule::Forever;
        cache.hold_entry(id, rule, &answer());
        cache.finish_compile(Ok(&Ok(())));
        assert!(cache.lookup_entry(id, rule).unwrap().is_some());
        let path = dir.path().join(entry_name(&key(1), id));
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let read = message(cache.lookup_entry(id, rule).unwrap_err());
        assert_eq!(
            read,
            "cannot read the response cache: an entry is not a regular file"
        );
        assert_eq!(
            message(offline_refusal()),
            "--offline: a request has no fresh cache entry, and the run sends nothing"
        );
    }

    #[test]
    fn a_read_only_store_does_not_write_cache_files() {
        let dir = tempfile::tempdir().unwrap();
        let writable = DiskCache::open_at_base(dir.path(), None, false, false)
            .unwrap()
            .unwrap();
        let read_only = DiskCache::open_at_base(dir.path(), None, false, true)
            .unwrap()
            .unwrap();
        let id = request_id('a');
        let rule = CacheRule::Forever;
        let response = answer();
        let key = fs::read(&writable.key_path).unwrap();
        let entry = writable.folder.path.join(entry_name(&writable.key, id));

        read_only.hold_entry(id, rule, &response);
        read_only.finish_compile(Ok(&Ok(())));
        assert_eq!(fs::read_dir(&writable.folder.path).unwrap().count(), 1);
        assert!(
            fs::read(&writable.key_path).unwrap() == key,
            "key must stay the same"
        );

        writable.hold_entry(id, rule, &response);
        writable.finish_compile(Ok(&Ok(())));
        assert!(entry.is_file());
        assert!(read_only.lookup_entry(id, rule).unwrap().is_some());
    }

    #[test]
    fn a_failed_compile_writes_no_cache_entry() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(dir.path());
        let caught = crate::output::catch_compile(
            Path::new("fixture.mds"),
            std::panic::AssertUnwindSafe(|| {
                cache.hold_entry(request_id('a'), CacheRule::Forever, &answer());
                Err::<(), _>(MdsError::Internal.into())
            }),
        );
        assert!(matches!(caught, Ok(Err(_))));
        assert_only_later_compile_writes(dir.path(), &cache, caught.as_ref());
    }

    #[test]
    fn a_panicked_compile_writes_no_cache_entry() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(dir.path());
        let caught: Result<miette::Result<()>, _> = crate::output::catch_compile(
            Path::new("fixture.mds"),
            std::panic::AssertUnwindSafe(|| {
                cache.hold_entry(request_id('a'), CacheRule::Forever, &answer());
                panic!("fixture compile panic");
            }),
        );
        assert!(caught.is_err());
        assert_only_later_compile_writes(dir.path(), &cache, caught.as_ref());
    }

    fn assert_only_later_compile_writes(
        dir: &Path,
        cache: &DiskCache,
        compiled: Result<&miette::Result<()>, &Panicked>,
    ) {
        cache.finish_compile(compiled);
        assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
        let id = request_id('b');
        cache.hold_entry(id, CacheRule::Forever, &answer());
        assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
        cache.finish_compile(Ok(&Ok(())));
        let paths: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(paths, [dir.join(entry_name(&key(1), id))]);
    }

    #[test]
    fn a_store_cannot_go_past_either_limit_and_a_store_that_fits_is_made() {
        let id = request_id('a');
        let rule = CacheRule::Forever;
        let bytes = encode(&key(1), id, 0, &answer()).unwrap().len() as u64;
        for (entries, used, fits) in [
            (STORE_ENTRIES, 0, false),
            (0, STORE_BYTES - bytes + 1, false),
            (STORE_ENTRIES - 1, 0, true),
            (0, STORE_BYTES - bytes, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let cache = cache(dir.path());
            cache.set_usage(entries, used);
            let next = request_id('b');
            cache.hold_entry(id, rule, &answer());
            cache.hold_entry(next, rule, &answer());
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
            cache.finish_compile(Ok(&Ok(())));
            assert_eq!(cache.lookup_entry(id, rule).unwrap().is_some(), fits);
            assert!(cache.lookup_entry(next, rule).unwrap().is_none());
            assert!(cache.full());
        }
    }

    #[test]
    fn an_entry_write_uses_the_last_slot_for_the_run() {
        assert_only_first_compile_stores(STORE_ENTRIES - 1, 0);
    }

    #[test]
    fn an_entry_write_uses_the_last_bytes_for_the_run() {
        let bytes = encode(&key(1), request_id('a'), 0, &answer())
            .unwrap()
            .len() as u64;
        assert_only_first_compile_stores(0, STORE_BYTES - bytes);
    }

    fn assert_only_first_compile_stores(entries: usize, bytes: u64) {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(dir.path());
        cache.set_usage(entries, bytes);
        let rule = CacheRule::Forever;
        let first = request_id('a');
        let next = request_id('b');

        cache.hold_entry(first, rule, &answer());
        cache.finish_compile(Ok(&Ok(())));
        assert!(cache.lookup_entry(first, rule).unwrap().is_some());
        assert!(!cache.full());
        cache.hold_entry(next, rule, &answer());
        cache.finish_compile(Ok(&Ok(())));
        assert!(cache.lookup_entry(next, rule).unwrap().is_none());
        assert!(cache.full());
    }

    #[test]
    fn a_store_failure_records_a_warning_and_a_later_store_can_succeed() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(dir.path());
        let blocked = request_id('a');
        fs::create_dir(dir.path().join(entry_name(&key(1), blocked))).unwrap();
        cache.set_usage(STORE_ENTRIES - 1, 0);
        let id = request_id('b');
        cache.hold_entry(blocked, CacheRule::Forever, &answer());
        cache.hold_entry(id, CacheRule::Forever, &answer());
        cache.finish_compile(Ok(&Ok(())));
        assert!(cache.write_failed());
        assert!(!cache.full());
        assert!(cache
            .lookup_entry(id, CacheRule::Forever)
            .unwrap()
            .is_none());
        cache.hold_entry(id, CacheRule::Forever, &answer());
        cache.finish_compile(Ok(&Ok(())));
        assert!(cache
            .lookup_entry(id, CacheRule::Forever)
            .unwrap()
            .is_some());
    }

    #[test]
    fn a_missing_entry_does_not_stop_the_budget_scan() {
        let dir = tempfile::tempdir().unwrap();
        let vanished = request_id('a').as_hex();
        fs::write(dir.path().join(&vanished), PREFIX).unwrap();
        fs::write(dir.path().join(request_id('b').as_hex()), PREFIX).unwrap();
        let folder = folder(dir.path());

        let usage = Usage::measure_entries(folder.read_dir().unwrap(), |entry| {
            if entry.file_name() == vanished.as_str() {
                fs::remove_file(entry.path())?;
                // Windows can return metadata from the listing without another stat.
                return fs::symlink_metadata(entry.path());
            }
            entry.metadata()
        })
        .unwrap()
        .unwrap();
        assert_eq!((usage.entries, usage.bytes), (1, PREFIX.len() as u64));
    }

    #[test]
    fn a_metadata_error_other_than_not_found_stops_the_budget_scan() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(request_id('a').as_hex()), PREFIX).unwrap();
        let listed = folder(dir.path()).read_dir().unwrap();

        let result =
            Usage::measure_entries(listed, |_| Err(io::ErrorKind::PermissionDenied.into()));
        assert!(
            matches!(result, Err(PrivateIo::Io(e)) if e.kind() == io::ErrorKind::PermissionDenied)
        );
    }

    #[test]
    fn clear_keeps_a_changed_entry_and_removes_an_unchanged_entry() {
        let dir = tempfile::tempdir().unwrap();
        let changed = dir.path().join(request_id('a').as_hex());
        let unchanged = dir.path().join(request_id('b').as_hex());
        fs::write(&changed, PREFIX).unwrap();
        fs::write(&unchanged, PREFIX).unwrap();
        let folder = folder(dir.path());

        let counts = clear_with(&folder, |target| {
            remove_proven(target, |file| {
                let proven = has_entry_prefix(file)?;
                if target.path == changed {
                    fs::write(&changed, b"changed entry bytes")?;
                }
                Ok(proven)
            })
        })
        .unwrap();
        assert_eq!(
            counts,
            ClearCounts {
                removed: 1,
                kept: 1,
                capped: false
            }
        );
        assert_eq!(fs::read(changed).unwrap(), b"changed entry bytes");
        assert!(!unchanged.exists());
    }

    #[test]
    fn clear_reports_a_removal_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(request_id('a').as_hex());
        fs::write(&path, PREFIX).unwrap();

        let result = clear_with(&folder(dir.path()), |target| {
            remove_proven(target, |_| Err(io::ErrorKind::PermissionDenied.into()))
        });
        assert!(matches!(result, Err(MdsError::Io { .. })));
        assert!(path.is_file());
    }

    #[cfg(windows)]
    #[test]
    fn clear_removes_a_temporary_file_from_the_windows_writer() {
        use std::io::Write as _;

        let dir = tempfile::tempdir().unwrap();
        let mut temp = crate::write::create_temporary_file(dir.path()).unwrap();
        temp.write_all(PREFIX).unwrap();
        let (file, path) = temp.keep().unwrap();
        drop(file);

        assert_eq!(clear(&folder(dir.path())).unwrap().removed, 1);
        assert!(!path.exists());
    }

    #[test]
    fn clear_removes_only_regular_cache_files_with_the_format_prefix() {
        use crate::write::{TEMP_PREFIX, TEMP_SUFFIX};

        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join(request_id('a').as_hex());
        let bad_tag = dir.path().join(request_id('b').as_hex());
        let directory = dir.path().join(request_id('c').as_hex());
        let wrong_version = dir.path().join(request_id('d').as_hex());
        let key_path = dir.path().join("key");
        let unrelated = dir.path().join(format!("{TEMP_PREFIX}test{TEMP_SUFFIX}"));
        #[cfg(unix)]
        let [temp, incomplete, bad_alphabet, temp_dir] = [
            "0123456789abcdef",
            "0123456789abcdee",
            "0123456789abcdg0",
            "0123456789abcded",
        ];
        #[cfg(windows)]
        let [temp, incomplete, bad_alphabet, temp_dir] = ["aZ09Xy", "aZ09Xz", "aZ09_X", "aZ09Xd"];
        let [temp, incomplete, bad_alphabet, temp_dir] = [temp, incomplete, bad_alphabet, temp_dir]
            .map(|part| dir.path().join(format!("{TEMP_PREFIX}{part}{TEMP_SUFFIX}")));
        let upper = dir.path().join("E".repeat(64));
        for path in [&good, &key_path, &temp, &unrelated, &bad_alphabet, &upper] {
            fs::write(path, PREFIX).unwrap();
        }
        fs::write(&incomplete, &PREFIX[..9]).unwrap();
        fs::write(&bad_tag, &PREFIX[..9]).unwrap();
        fs::write(&wrong_version, b"MDSCACHE\x00\x02").unwrap();
        fs::create_dir(&directory).unwrap();
        fs::create_dir(&temp_dir).unwrap();
        let kept = vec![
            bad_tag,
            directory,
            key_path,
            wrong_version,
            incomplete,
            unrelated,
            bad_alphabet,
            temp_dir,
            upper,
        ];
        #[cfg(unix)]
        let kept = {
            let mut kept = kept;
            let link = dir.path().join(request_id('f').as_hex());
            std::os::unix::fs::symlink(dir.path().join("key"), &link).unwrap();
            kept.push(link);
            kept
        };
        assert_eq!(
            clear(&folder(dir.path())).unwrap(),
            ClearCounts {
                removed: 2,
                kept: kept.len(),
                capped: false
            }
        );
        assert!(!good.exists());
        assert!(!temp.exists());
        for path in kept {
            assert!(fs::symlink_metadata(path).is_ok());
        }
    }
}
