//! Read revision trees without a checkout.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use mds::{FileSystem, MdsError, VirtualFs};

use crate::build::check_relative_key;
use crate::output::safe_file_display;

#[cfg(test)]
mod fixture_env;

pub(crate) const GIT_PHASE_BOUND: Duration = Duration::from_secs(30);
const CHILD_POLL: Duration = Duration::from_millis(5);
const READER_GRACE: Duration = Duration::from_secs(2);
const MAX_REVISION_BYTES: usize = 256;
const MAX_NAME_PREVIEW_BYTES: usize = 256;
const MAX_SHORT_OUTPUT_BYTES: u64 = 64 * 1024;
const MAX_TREE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_BATCH_HEADER_BYTES: u64 = 128;
const MAX_BLOB_BYTES: u64 = mds::MAX_FILE_SIZE;
const MAX_TOTAL_BLOB_BYTES: u64 = 64 * 1024 * 1024;
const MAX_BLOB_COUNT: usize = 10_000;

const GIT_REQUIRED: &str = "git executable not found";
const LAZY_FETCH_REQUIRED: &str = "git 2.45 or later is required";
const TIME_LIMIT: &str = "git phase exceeded its time limit";
const PROCESS_ERROR: &str = "cannot run git";
const PIPE_ERROR: &str = "cannot read or write git process data";
const OUTPUT_LIMIT: &str = "git output exceeds its byte limit";
const REVISION_ERROR: &str = "cannot resolve git revision";
const ROOT_ERROR: &str = "cannot determine git work tree root";
const TREE_ERROR: &str = "cannot read git revision tree";
const COUNT_LIMIT: &str = "git revision tree exceeds its file limit";
const BATCH_ERROR: &str = "cannot read git blob data";
const MISSING_OBJECT: &str = "git object is missing";
const BLOB_LIMIT: &str = "git blob exceeds its byte limit";
const TOTAL_LIMIT: &str = "git revision blobs exceed their total byte limit";

#[derive(Clone, Copy, Debug)]
pub(crate) struct Revision<'a>(&'a str);

/// Check revision text before the first Git command.
#[must_use = "check both revisions before the first Git command"]
pub(crate) fn validate_revision(rev: &str) -> Result<Revision<'_>, MdsError> {
    if rev.len() > MAX_REVISION_BYTES
        || rev.is_empty()
        || rev.starts_with('-')
        || (rev.starts_with(':') && !rev.starts_with(":/"))
        || rev.chars().any(forbidden)
    {
        return Err(MdsError::Io {
            message: format!("invalid git revision: {}", safe_preview(rev)),
        });
    }
    Ok(Revision(rev))
}

pub(crate) struct RevisionTrees {
    pub(crate) root: PathBuf,
    pub(crate) files: [RevisionFiles; 2],
}

/// The text and oversized keys of one revision, shared across cache rounds.
#[derive(Clone, Debug)]
pub(crate) struct RevisionFiles(Arc<RevisionData>);

#[derive(Debug)]
struct RevisionData {
    fs: VirtualFs,
    oversized: HashSet<String>,
}

impl RevisionFiles {
    fn new(files: HashMap<String, String>, oversized: HashSet<String>) -> Self {
        Self(Arc::new(RevisionData {
            fs: VirtualFs::new(files),
            oversized,
        }))
    }

    fn oversized_error(&self, key: &str) -> Option<MdsError> {
        self.0.oversized.contains(key).then(|| MdsError::Io {
            message: format!("{BLOB_LIMIT}: {}", safe_preview(key)),
        })
    }
}

impl FileSystem for RevisionFiles {
    fn resolve_entry(&self, path: &str) -> Result<String, MdsError> {
        self.0.fs.resolve_entry(path)
    }

    fn normalize_in_dir(&self, dir: &str, relative: &str) -> Result<String, MdsError> {
        self.0.fs.normalize_in_dir(dir, relative)
    }

    fn parent_dir(&self, key: &str) -> String {
        self.0.fs.parent_dir(key)
    }

    fn read(&self, key: &str) -> Result<String, MdsError> {
        match self.oversized_error(key) {
            Some(error) => Err(error),
            None => self.0.fs.read(key),
        }
    }

    fn read_data(&self, key: &str) -> Result<String, MdsError> {
        // Let VirtualFs validate the data key before reporting the size refusal.
        self.0.fs.read_data(key).map_err(|error| match error {
            MdsError::DataFileNotFound { .. } => self.oversized_error(key).unwrap_or(error),
            _ => error,
        })
    }

    fn is_markdown(&self, key: &str) -> bool {
        self.0.fs.is_markdown(key)
    }
}

/// Run all Git reads against one deadline.
pub(crate) struct GitRunner {
    program: OsString,
    since: Instant,
    bound: Duration,
    #[cfg(test)]
    fixture_home: Option<PathBuf>,
}

impl GitRunner {
    #[must_use]
    pub(crate) fn new(program: impl AsRef<OsStr>, bound: Duration) -> Self {
        Self {
            program: program.as_ref().to_owned(),
            since: Instant::now(),
            bound: bound.min(GIT_PHASE_BOUND),
            #[cfg(test)]
            fixture_home: None,
        }
    }

    #[must_use = "do not compile incomplete revision trees"]
    pub(crate) fn read_revisions(
        &self,
        entry_dir: &Path,
        [left, right]: [Revision<'_>; 2],
    ) -> Result<RevisionTrees, MdsError> {
        let dir = mds::display_native_path(entry_dir);
        if std::str::from_utf8(dir.as_os_str().as_encoded_bytes())
            .map_or(true, |dir| dir.chars().any(forbidden))
        {
            return Err(git_error(ROOT_ERROR));
        }
        self.probe_lazy_fetch()?;
        let left = self.resolve_revision(&dir, left)?;
        let right = self.resolve_revision(&dir, right)?;
        let output = self.read_stdout(
            Some(&dir),
            &["rev-parse", "--show-toplevel"],
            MAX_SHORT_OUTPUT_BYTES,
            ROOT_ERROR,
        )?;
        let root = git_line(&output, ROOT_ERROR)?;
        if !Path::new(root).is_absolute() || root.chars().any(forbidden) {
            return Err(git_error(ROOT_ERROR));
        }
        let files = [self.read_tree(&dir, &left)?, self.read_tree(&dir, &right)?];
        self.time_left()?;
        Ok(RevisionTrees {
            root: root.into(),
            files,
        })
    }

    fn probe_lazy_fetch(&self) -> Result<(), MdsError> {
        self.read_stdout(
            None,
            &["version"],
            MAX_SHORT_OUTPUT_BYTES,
            LAZY_FETCH_REQUIRED,
        )?;
        Ok(())
    }

    fn resolve_revision(&self, dir: &Path, revision: Revision<'_>) -> Result<String, MdsError> {
        let commit = format!("{}^{{commit}}", revision.0);
        let output = self.read_stdout(
            Some(dir),
            &["rev-parse", "--verify", "--end-of-options", &commit],
            MAX_SHORT_OUTPUT_BYTES,
            REVISION_ERROR,
        )?;
        let oid = git_line(&output, REVISION_ERROR)?;
        if !matches!(oid.len(), 40 | 64) || !is_hex(oid) {
            return Err(git_error(REVISION_ERROR));
        }
        Ok(oid.to_owned())
    }

    fn read_tree(&self, dir: &Path, oid: &str) -> Result<RevisionFiles, MdsError> {
        let output = self.read_stdout(
            Some(dir),
            &["ls-tree", "-r", "-z", "--full-tree", oid],
            MAX_TREE_BYTES,
            TREE_ERROR,
        )?;
        let entries = parse_tree(&output, oid.len())?;
        if entries.is_empty() {
            return Ok(RevisionFiles::new(HashMap::new(), HashSet::new()));
        }
        self.run_git(
            Some(dir),
            &["cat-file", "--batch-command"],
            Stdio::piped(),
            BATCH_ERROR,
            move |child_out, child_in| {
                let child_in = child_in.ok_or_else(|| git_error(PIPE_ERROR))?;
                read_blobs(
                    child_in,
                    BufReader::new(child_out),
                    entries,
                    MAX_TOTAL_BLOB_BYTES,
                )
            },
        )
    }

    fn read_stdout(
        &self,
        dir: Option<&Path>,
        args: &[&str],
        cap: u64,
        status_error: &'static str,
    ) -> Result<Vec<u8>, MdsError> {
        self.run_git(
            dir,
            args,
            Stdio::null(),
            status_error,
            move |child_out, _| {
                let mut output = Vec::new();
                child_out
                    .take(cap + 1)
                    .read_to_end(&mut output)
                    .map_err(|_| git_error(PIPE_ERROR))?;
                if output.len() as u64 > cap {
                    return Err(git_error(OUTPUT_LIMIT));
                }
                Ok(output)
            },
        )
    }

    fn run_git<T: Send + 'static>(
        &self,
        dir: Option<&Path>,
        args: &[&str],
        stdin: Stdio,
        status_error: &'static str,
        read: impl FnOnce(ChildStdout, Option<ChildStdin>) -> Result<T, MdsError> + Send + 'static,
    ) -> Result<T, MdsError> {
        self.time_left()?;
        let mut cmd = Command::new(&self.program);
        #[cfg(test)]
        if let Some(home) = &self.fixture_home {
            fixture_env::git_fixture_env(&mut cmd, home);
        }
        cmd.args(["--no-lazy-fetch", "-c", "core.fsmonitor=false"]);
        if let Some(dir) = dir {
            cmd.arg("-C").arg(dir);
        }
        cmd.args(args)
            .envs([
                ("GIT_TERMINAL_PROMPT", "0"),
                ("GIT_OPTIONAL_LOCKS", "0"),
                ("GIT_NO_REPLACE_OBJECTS", "1"),
                ("GIT_NO_LAZY_FETCH", "1"),
                ("GIT_TRACE", "0"),
                ("GIT_TRACE2", "0"),
                ("GIT_TRACE2_EVENT", "0"),
                ("GIT_TRACE2_PERF", "0"),
            ])
            // Keep the selected handles on Git for Windows.
            .env_remove("GIT_REDIRECT_STDIN")
            .env_remove("GIT_REDIRECT_STDOUT")
            .env_remove("GIT_REDIRECT_STDERR")
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Git can open a trace file even for a read command.
        for (key, _) in std::env::vars_os() {
            if key
                .as_encoded_bytes()
                .get(..10)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"GIT_TRACE_"))
            {
                cmd.env_remove(key);
            }
        }
        let child = cmd.spawn().map_err(|error| {
            git_error(if error.kind() == io::ErrorKind::NotFound {
                GIT_REQUIRED
            } else {
                PROCESS_ERROR
            })
        })?;
        self.collect_child(child, status_error, read)
    }

    fn collect_child<T: Send + 'static>(
        &self,
        mut child: Child,
        status_error: &'static str,
        read: impl FnOnce(ChildStdout, Option<ChildStdin>) -> Result<T, MdsError> + Send + 'static,
    ) -> Result<T, MdsError> {
        let mut worker = None;
        let result = (|| {
            let child_out = child.stdout.take().ok_or_else(|| git_error(PIPE_ERROR))?;
            let child_in = child.stdin.take();
            let (tx, rx) = mpsc::sync_channel(1);
            worker = Some(
                thread::Builder::new()
                    .spawn(move || {
                        // The receiver can go away at the deadline.
                        let _ = tx.send(read(child_out, child_in));
                    })
                    .map_err(|_| git_error(PROCESS_ERROR))?,
            );
            let result = rx.recv_timeout(self.time_left()?).map_err(|error| {
                git_error(match error {
                    RecvTimeoutError::Timeout => TIME_LIMIT,
                    RecvTimeoutError::Disconnected => PIPE_ERROR,
                })
            })??;
            if !self.wait_for_git(&mut child)?.success() {
                return Err(git_error(status_error));
            }
            Ok(result)
        })();
        let reaped = if result.is_err() {
            // Git may have exited already. Wait in either case to reap the child.
            let _ = child.kill();
            child
                .wait()
                .map(|_| ())
                .map_err(|_| git_error(PROCESS_ERROR))
        } else {
            Ok(())
        };
        if let Some(worker) = worker {
            finish_reader(worker)?;
        }
        reaped?;
        result
    }

    fn time_left(&self) -> Result<Duration, MdsError> {
        self.bound
            .checked_sub(self.since.elapsed())
            .filter(|left| !left.is_zero())
            .ok_or_else(|| git_error(TIME_LIMIT))
    }

    fn wait_for_git(&self, child: &mut Child) -> Result<ExitStatus, MdsError> {
        // EOF does not mean that the child has exited.
        let attempts = self.time_left()?.as_nanos().div_ceil(CHILD_POLL.as_nanos());
        for _ in 0..=attempts {
            let remaining = self.time_left()?;
            if let Some(status) = child.try_wait().map_err(|_| git_error(PROCESS_ERROR))? {
                return Ok(status);
            }
            thread::sleep(remaining.min(CHILD_POLL));
        }
        Err(git_error(TIME_LIMIT))
    }
}

/// A helper can still own the pipe after the direct child exits.
fn finish_reader(worker: thread::JoinHandle<()>) -> Result<(), MdsError> {
    let start = Instant::now();
    let polls = READER_GRACE.as_nanos().div_ceil(CHILD_POLL.as_nanos());
    for _ in 0..=polls {
        if worker.is_finished() {
            return worker.join().map_err(|_| git_error(PIPE_ERROR));
        }
        let remaining = READER_GRACE.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(CHILD_POLL));
    }
    Err(git_error(TIME_LIMIT))
}

fn git_error(message: &'static str) -> MdsError {
    MdsError::Io {
        message: message.into(),
    }
}

fn forbidden(ch: char) -> bool {
    ch.is_control() || mds::is_forbidden_path_char(ch)
}

fn git_line<'a>(output: &'a [u8], error: &'static str) -> Result<&'a str, MdsError> {
    let line = output.strip_suffix(b"\n").ok_or_else(|| git_error(error))?;
    std::str::from_utf8(line).map_err(|_| git_error(error))
}

fn is_hex(oid: &str) -> bool {
    oid.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_tree(output: &[u8], oid_bytes: usize) -> Result<BTreeMap<String, String>, MdsError> {
    let mut entries = BTreeMap::new();
    if output.is_empty() {
        return Ok(entries);
    }
    let output = output
        .strip_suffix(b"\0")
        .ok_or_else(|| git_error(TREE_ERROR))?;
    for record in output.split(|&b| b == 0) {
        let split = record
            .iter()
            .position(|&b| b == b'\t')
            .ok_or_else(|| git_error(TREE_ERROR))?;
        let (metadata, name) = (&record[..split], &record[split + 1..]);
        if metadata.starts_with(b"120000 blob ") || metadata.starts_with(b"160000 commit ") {
            continue;
        }
        let id = metadata
            .strip_prefix(b"100644 blob ")
            .or_else(|| metadata.strip_prefix(b"100755 blob "))
            .ok_or_else(|| git_error(TREE_ERROR))?;
        if ![b".mds".as_slice(), b".md", b".json", b".yaml", b".yml"]
            .iter()
            .any(|ext| name.ends_with(ext))
        {
            continue;
        }
        if entries.len() == MAX_BLOB_COUNT {
            return Err(git_error(COUNT_LIMIT));
        }
        let key = tree_key(name)?;
        let id = std::str::from_utf8(id).map_err(|_| git_error(TREE_ERROR))?;
        if id.len() != oid_bytes
            || !is_hex(id)
            || entries.insert(key.to_owned(), id.to_owned()).is_some()
        {
            return Err(git_error(TREE_ERROR));
        }
    }
    Ok(entries)
}

fn tree_key(name: &[u8]) -> Result<&str, MdsError> {
    let key = std::str::from_utf8(name).map_err(|_| MdsError::Io {
        message: format!(
            "invalid git tree name: {}",
            name[..name.len().min(MAX_NAME_PREVIEW_BYTES)].escape_ascii()
        ),
    })?;
    check_relative_key(key).map_err(|_| MdsError::Io {
        message: format!("invalid git tree name: {}", safe_preview(key)),
    })?;
    Ok(key)
}

fn safe_preview(text: &str) -> String {
    let end = (0..=text.len().min(MAX_NAME_PREVIEW_BYTES))
        .rev()
        .find(|&index| text.is_char_boundary(index))
        .unwrap_or(0);
    safe_file_display(&text[..end])
}

fn read_blobs(
    mut input: impl Write,
    mut output: impl BufRead,
    entries: BTreeMap<String, String>,
    mut budget: u64,
) -> Result<RevisionFiles, MdsError> {
    let mut files = HashMap::with_capacity(entries.len());
    let mut oversized = HashSet::new();
    let mut header = Vec::with_capacity(MAX_BATCH_HEADER_BYTES as usize);
    for (key, oid) in entries {
        let size = batch_size(&mut input, &mut output, &mut header, "info", &oid)?;
        if size > MAX_BLOB_BYTES {
            oversized.insert(key);
            continue;
        }
        // Git sends one response per request without --buffer. Check the content
        // header against the preflight before allocating or reading the body.
        if batch_size(&mut input, &mut output, &mut header, "contents", &oid)? != size {
            return Err(git_error(BATCH_ERROR));
        }
        let mut blob = vec![0; size as usize];
        output
            .read_exact(&mut blob)
            .map_err(|_| git_error(BATCH_ERROR))?;
        let mut delimiter = [0];
        output
            .read_exact(&mut delimiter)
            .map_err(|_| git_error(BATCH_ERROR))?;
        if delimiter != *b"\n" {
            return Err(git_error(BATCH_ERROR));
        }
        if let Ok(text) = String::from_utf8(blob) {
            budget = budget
                .checked_sub(size)
                .ok_or_else(|| git_error(TOTAL_LIMIT))?;
            files.insert(key, text);
        }
    }
    drop(input);
    // A complete batch has no more output after the last blob.
    if !output
        .fill_buf()
        .map_err(|_| git_error(PIPE_ERROR))?
        .is_empty()
    {
        return Err(git_error(BATCH_ERROR));
    }
    Ok(RevisionFiles::new(files, oversized))
}

fn batch_size(
    input: &mut impl Write,
    output: &mut impl BufRead,
    header: &mut Vec<u8>,
    command: &str,
    oid: &str,
) -> Result<u64, MdsError> {
    writeln!(input, "{command} {oid}")
        .and_then(|()| input.flush())
        .map_err(|_| git_error(PIPE_ERROR))?;
    header.clear();
    output
        .take(MAX_BATCH_HEADER_BYTES)
        .read_until(b'\n', header)
        .map_err(|_| git_error(PIPE_ERROR))?;
    blob_size(header, oid)
}

fn blob_size(header: &[u8], oid: &str) -> Result<u64, MdsError> {
    let line = git_line(header, BATCH_ERROR)?;
    let fields = line
        .strip_prefix(oid)
        .ok_or_else(|| git_error(BATCH_ERROR))?;
    if fields == " missing" {
        return Err(git_error(MISSING_OBJECT));
    }
    fields
        .strip_prefix(" blob ")
        .filter(|text| text.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| git_error(BATCH_ERROR))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::exit_code;

    const OID: &str = "1234567890123456789012345678901234567890";

    fn io_message(error: MdsError) -> String {
        let MdsError::Io { ref message } = error else {
            panic!("expected a Git I/O error");
        };
        let message = message.clone();
        assert_eq!(exit_code(&error.into()), 2);
        message
    }

    #[test]
    fn git_revision_check_refuses_invalid_text_before_git() {
        let bidi = char::from_u32(0x202e).unwrap();
        let forbidden = format!("bad{bidi}ref");
        for rev in [
            "",
            "-option",
            "HEAD\n",
            "HEAD\t",
            &"x".repeat(257),
            &forbidden,
        ] {
            let error = validate_revision(rev).expect_err("invalid revision text must be refused");
            let message = io_message(error);
            assert!(message.starts_with("invalid git revision:"));
            assert!(!message.chars().any(char::is_control));
            assert!(!message.contains(bidi));
        }
        assert_eq!(validate_revision(&"x".repeat(256)).unwrap().0.len(), 256);
        for rev in ["HEAD~1", "HEAD:main.mds", ":/first"] {
            assert_eq!(validate_revision(rev).unwrap().0, rev);
        }
    }

    #[test]
    fn git_probe_reports_missing_executable() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing-git.exe");
        let error = GitRunner::new(missing, GIT_PHASE_BOUND)
            .probe_lazy_fetch()
            .unwrap_err();
        assert_eq!(io_message(error), "git executable not found");
    }

    #[test]
    fn git_tree_refuses_invalid_kept_names_and_skips_special_modes() {
        let record = |mode, kind, name: &[u8]| {
            let mut bytes = format!("{mode} {kind} {OID}\t").into_bytes();
            bytes.extend_from_slice(name);
            bytes.push(0);
            bytes
        };
        for (name, shown) in [
            (b"../entry.mds".as_slice(), "../entry.mds"),
            (b"bad\tname.mds".as_slice(), r"bad\u0009name.mds"),
            (b"bad\xff.mds".as_slice(), r"bad\xff.mds"),
        ] {
            let bytes = record("100644", "blob", name);
            let error = parse_tree(&bytes, OID.len()).unwrap_err();
            assert_eq!(io_message(error), format!("invalid git tree name: {shown}"));
        }
        let mut bytes = record("120000", "blob", b"link.mds");
        bytes.extend(record("160000", "commit", b"submodule.mds"));
        bytes.extend(record("100755", "blob", b"entry.mds"));
        assert_eq!(
            parse_tree(&bytes, OID.len()).unwrap(),
            BTreeMap::from([("entry.mds".into(), OID.into())])
        );
    }

    #[test]
    fn git_tree_refuses_an_unsupported_mode_and_type() {
        let tree = format!("100644 tree {OID}\tentry.mds\0");
        let error = parse_tree(tree.as_bytes(), OID.len()).unwrap_err();
        assert_eq!(io_message(error), TREE_ERROR);
    }

    #[test]
    fn git_tree_refuses_a_short_object_id() {
        let tree = format!("100644 blob {}\tentry.mds\0", &OID[..39]);
        let error = parse_tree(tree.as_bytes(), OID.len()).unwrap_err();
        assert_eq!(io_message(error), TREE_ERROR);
    }

    #[test]
    fn git_tree_refuses_a_duplicate_key() {
        let first = format!("100644 blob {OID}\tentry.mds\0");
        let tree = first.repeat(2);
        let error = parse_tree(tree.as_bytes(), OID.len()).unwrap_err();
        assert_eq!(io_message(error), TREE_ERROR);
    }

    #[test]
    fn git_batch_header_checks_object_and_byte_cap() {
        let header = format!("{OID} blob {MAX_BLOB_BYTES}\n");
        assert_eq!(blob_size(header.as_bytes(), OID).unwrap(), MAX_BLOB_BYTES);
        assert_eq!(
            io_message(blob_size(header.as_bytes(), "wrong-oid").unwrap_err()),
            BATCH_ERROR
        );
        let missing = format!("{OID} missing\n");
        assert_eq!(
            io_message(blob_size(missing.as_bytes(), OID).unwrap_err()),
            MISSING_OBJECT
        );

        let long = format!(
            "{OID} blob {}1\n",
            "0".repeat(MAX_BATCH_HEADER_BYTES as usize)
        );
        let mut output = long.as_bytes();
        let error =
            batch_size(&mut Vec::new(), &mut output, &mut Vec::new(), "info", OID).unwrap_err();
        assert_eq!(io_message(error), BATCH_ERROR);
        assert_eq!(output.len(), long.len() - MAX_BATCH_HEADER_BYTES as usize);
    }

    fn assert_batch_error(batch: &str) {
        let entries = BTreeMap::from([("entry.mds".into(), OID.into())]);
        let error = read_blobs(io::sink(), batch.as_bytes(), entries, 16).unwrap_err();
        assert_eq!(io_message(error), BATCH_ERROR);
    }

    #[test]
    fn git_batch_refuses_a_wrong_blob_delimiter() {
        assert_batch_error(&format!("{OID} blob 1\n{OID} blob 1\nxy"));
    }

    #[test]
    fn git_batch_refuses_trailing_bytes() {
        assert_batch_error(&format!("{OID} blob 1\n{OID} blob 1\nx\ny"));
    }

    #[test]
    fn git_batch_refuses_a_truncated_blob() {
        assert_batch_error(&format!("{OID} blob 3\n{OID} blob 3\nx"));
    }

    const OTHER_OID: &str = "2345678901234567890123456789012345678901";

    #[test]
    fn git_batch_refuses_a_preflight_header_for_another_object() {
        assert_batch_error(&format!("{OTHER_OID} blob 1\n{OID} blob 1\nx\n"));
    }

    #[test]
    fn git_batch_refuses_a_contents_header_for_another_object() {
        assert_batch_error(&format!("{OID} blob 1\n{OTHER_OID} blob 1\nx\n"));
    }

    #[test]
    fn git_batch_refuses_a_preflight_header_for_a_non_blob() {
        assert_batch_error(&format!("{OID} tree 1\n{OID} blob 1\nx\n"));
    }

    #[test]
    fn git_batch_refuses_a_preflight_header_with_an_invalid_size() {
        assert_batch_error(&format!("{OID} blob +1\n{OID} blob 1\nx\n"));
    }

    #[test]
    fn git_batch_refuses_a_contents_size_that_differs_from_preflight() {
        assert_batch_error(&format!("{OID} blob 1\n{OID} blob 2\nx\n"));
    }

    #[test]
    fn git_batch_does_not_request_oversize_contents() {
        let small_oid = "2345678901234567890123456789012345678901";
        let entries = BTreeMap::from([
            ("large.md".into(), OID.into()),
            ("small.md".into(), small_oid.into()),
        ]);
        let info = format!(
            "{OID} blob {}\n{small_oid} blob 1\n{small_oid} blob 1\nx\n",
            MAX_BLOB_BYTES + 1
        );
        let mut requests = Vec::new();
        let files = read_blobs(&mut requests, info.as_bytes(), entries, 1).unwrap();
        assert_eq!(
            requests,
            format!("info {OID}\ninfo {small_oid}\ncontents {small_oid}\n").as_bytes()
        );
        assert_eq!(files.read("small.md").unwrap(), "x");
        assert_eq!(
            io_message(files.read("large.md").unwrap_err()),
            format!("{BLOB_LIMIT}: large.md")
        );
    }

    #[test]
    fn git_batch_counts_only_kept_text_bytes() {
        let entries = BTreeMap::from([
            ("a.md".into(), OID.into()),
            ("b.md".into(), OID.into()),
            ("c.md".into(), OID.into()),
        ]);
        let headers = format!("{OID} blob 1\n{OID} blob 1\n");
        let mut batch = headers.as_bytes().to_vec();
        batch.extend([255, b'\n']);
        batch.extend(format!("{headers}b\n{headers}c\n").bytes());
        let read = |budget| read_blobs(Vec::new(), batch.as_slice(), entries.clone(), budget);
        let files = read(2).unwrap();
        assert!(matches!(
            files.read("a.md"),
            Err(MdsError::ModuleNotFound { .. })
        ));
        assert_eq!(files.read("b.md").unwrap(), "b");
        assert_eq!(files.read("c.md").unwrap(), "c");
        assert_eq!(io_message(read(1).unwrap_err()), TOTAL_LIMIT);
    }

    fn git_fixture(repo: &Path, args: &[&str]) {
        let mut cmd = Command::new("git");
        fixture_env::git_fixture_env(&mut cmd, repo);
        let output = cmd
            .current_dir(repo)
            .arg("-c")
            .arg("core.autocrlf=false")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "fixture Git failed: {args:?}");
    }

    #[test]
    fn git_reads_raw_text_from_two_revisions() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "git::tests::git_revision_read_launcher",
            ])
            .env("GIT_DIR", file.path().join("git"))
            .env("GIT_INDEX_FILE", file.path().join("index"))
            .output()
            .unwrap();
        let result = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{result}");
        assert!(result.contains("1 passed"), "{result}");
    }

    #[test]
    #[ignore = "child process for git_reads_raw_text_from_two_revisions"]
    fn git_revision_read_launcher() {
        let repo = tempfile::tempdir().unwrap();
        let dir = repo.path();
        git_fixture(dir, &["init", "-q"]);
        let commit = [
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture",
        ];
        let source = dir.join("entry.mds");
        std::fs::write(dir.join(".gitattributes"), "*.mds text eol=crlf\n").unwrap();
        std::fs::write(dir.join("mds.json"), "{}\n").unwrap();
        std::fs::write(dir.join("skip.txt"), "skip\n").unwrap();
        std::fs::write(dir.join("binary.yaml"), [255]).unwrap();
        std::fs::write(&source, "old\n").unwrap();
        git_fixture(dir, &["add", "."]);
        git_fixture(dir, &commit);
        std::fs::write(&source, "new\n").unwrap();
        git_fixture(dir, &["add", "entry.mds"]);
        git_fixture(dir, &commit);
        std::fs::remove_file(source).unwrap();

        let mut runner = GitRunner::new("git", GIT_PHASE_BOUND);
        runner.fixture_home = Some(dir.into());
        let trees = runner
            .read_revisions(
                dir,
                [
                    validate_revision("HEAD~1").unwrap(),
                    validate_revision("HEAD").unwrap(),
                ],
            )
            .unwrap();
        assert_eq!(
            trees.root.canonicalize().unwrap(),
            dir.canonicalize().unwrap()
        );
        for (files, text) in trees.files.iter().zip(["old\n", "new\n"]) {
            assert_eq!(files.read("entry.mds").unwrap(), text);
            assert_eq!(files.read("mds.json").unwrap(), "{}\n");
            for key in ["skip.txt", "binary.yaml"] {
                assert!(matches!(
                    files.read(key),
                    Err(MdsError::ModuleNotFound { .. })
                ));
            }
        }
    }

    // Run this test as a child process so the fixture needs no shell on Windows.
    #[test]
    #[ignore = "child process for git_timeout_bounds_reader_cleanup"]
    fn git_stdout_launcher() {
        assert!(Command::new("git")
            .args(["hash-object", "--stdin"])
            .status()
            .unwrap()
            .success());
    }

    #[test]
    fn git_timeout_bounds_reader_cleanup() {
        let (input, release) = io::pipe().unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "git::tests::git_stdout_launcher",
                "--nocapture",
            ])
            .stdin(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let bound = Duration::from_secs(2);
        let margin = Duration::from_secs(2);
        let (verdict_tx, verdict_rx) = mpsc::channel();
        let (bytes_tx, bytes_rx) = mpsc::channel();
        let runner = GitRunner::new("git", bound);
        let start = runner.since;
        let supervisor = thread::spawn(move || {
            let result = runner.collect_child(child, PROCESS_ERROR, move |mut child_out, _| {
                let mut bytes = Vec::new();
                child_out.read_to_end(&mut bytes).unwrap();
                bytes_tx.send(bytes).unwrap();
                Ok(())
            });
            verdict_tx.send((result, start.elapsed())).unwrap();
        });
        let maximum = bound + READER_GRACE + margin;
        let verdict = verdict_rx.recv_timeout(maximum);
        let pending = matches!(bytes_rx.try_recv(), Err(mpsc::TryRecvError::Empty));
        // Close the helper's input even if the deadline check failed. Git exits at EOF.
        drop(release);
        assert!(pending, "the reader did not wait for the helper");
        let bytes = bytes_rx.recv_timeout(bound + margin).unwrap();
        supervisor.join().unwrap();
        let (result, elapsed) =
            verdict.expect("the supervisor must return before the helper exits");
        assert_eq!(io_message(result.unwrap_err()), TIME_LIMIT);
        assert!(elapsed <= maximum, "cleanup took {elapsed:?}");
        // The Git helper wrote its object ID before it closed the last stdout handle.
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text
            .split_ascii_whitespace()
            .any(|s| matches!(s.len(), 40 | 64) && is_hex(s)));
    }

    #[cfg(unix)]
    fn shim(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn git_probe_requires_lazy_fetch_switch() {
        let dir = tempfile::tempdir().unwrap();
        let old = shim(dir.path(), "old-git", "exit 129");
        let current = shim(
            dir.path(),
            "current-git",
            r#"
            test "$#" = 4 && test "$1" = --no-lazy-fetch && test "$2" = -c || exit 1
            test "$3" = core.fsmonitor=false && test "$4" = version || exit 1
            test "$GIT_NO_LAZY_FETCH:$GIT_TERMINAL_PROMPT:$GIT_OPTIONAL_LOCKS:$GIT_NO_REPLACE_OBJECTS" = 1:0:0:1 || exit 1
            if read -r line; then exit 1; fi
            printf 'git version 2.45.0.vendor\n'
        "#,
        );
        let bound = Duration::from_secs(2);
        assert_eq!(
            io_message(GitRunner::new(old, bound).probe_lazy_fetch().unwrap_err()),
            "git 2.45 or later is required"
        );
        GitRunner::new(current, bound).probe_lazy_fetch().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn git_runner_does_not_look_up_the_configured_file_monitor() {
        let repo = tempfile::tempdir().unwrap();
        let dir = repo.path();
        let monitor = "./mds-test-missing-fsmonitor";
        git_fixture(dir, &["init", "-q"]);
        std::fs::write(dir.join("main.mds"), "entry\n").unwrap();
        git_fixture(dir, &["add", "main.mds"]);
        git_fixture(dir, &["config", "core.fsmonitor", monitor]);

        let args = ["rev-parse", "--verify", ":main.mds"];
        let mut git = Command::new("git");
        fixture_env::git_fixture_env(&mut git, dir);
        let control = git.current_dir(dir).args(args).output().unwrap();
        let diagnostics = String::from_utf8_lossy(&control.stderr);
        assert!(control.status.success(), "{diagnostics}");
        assert!(
            diagnostics.contains(monitor),
            "plain Git must try the configured path: {diagnostics}"
        );

        // Capture real Git's stderr before the runner discards it.
        let program = shim(dir, "capture-git", r#"exec git "$@" 2>"$0.stderr""#);
        let mut runner = GitRunner::new(&program, GIT_PHASE_BOUND);
        runner.fixture_home = Some(dir.into());
        let bytes = runner
            .read_stdout(Some(dir), &args, MAX_SHORT_OUTPUT_BYTES, REVISION_ERROR)
            .unwrap();
        assert_eq!(bytes, control.stdout);
        let diagnostics = std::fs::read_to_string(program.with_extension("stderr")).unwrap();
        assert!(
            !diagnostics.contains(monitor),
            "the runner must skip the monitor lookup"
        );
    }

    #[cfg(unix)]
    #[test]
    fn git_reader_error_kills_and_reaps_the_direct_child() {
        let child = Command::new("/bin/sleep")
            .arg("15")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = rustix::process::Pid::from_raw(child.id().try_into().unwrap()).unwrap();
        let start = Instant::now();
        let error = GitRunner::new("git", GIT_PHASE_BOUND)
            .collect_child::<()>(child, PROCESS_ERROR, |_, _| Err(git_error(BATCH_ERROR)))
            .unwrap_err();
        assert_eq!(io_message(error), BATCH_ERROR);
        assert_eq!(
            rustix::process::test_kill_process(pid),
            Err(rustix::io::Errno::SRCH)
        );
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the child exited on its own"
        );
    }

    #[cfg(unix)]
    #[test]
    fn git_timeout_kills_and_reaps_child_with_or_without_stdout() {
        let dir = tempfile::tempdir().unwrap();
        let fast = shim(dir.path(), "fast-git", "exit 0");
        let bound = Duration::from_millis(800);
        GitRunner::new(fast, bound).probe_lazy_fetch().unwrap();

        for (name, redirect) in [("open-stdout", ""), ("closed-stdout", "1>&-")] {
            // Replace the shim so the child keeps the same PID and has no descendants.
            let body = format!("printf '%s\\n' \"$$\" > \"$0.pid\"\nexec /bin/sleep 15 {redirect}");
            let slow = shim(dir.path(), name, &body);
            let error = GitRunner::new(&slow, bound).probe_lazy_fetch().unwrap_err();
            assert_eq!(io_message(error), "git phase exceeded its time limit");
            let pid = std::fs::read_to_string(slow.with_extension("pid")).unwrap();
            let pid = rustix::process::Pid::from_raw(pid.trim().parse().unwrap()).unwrap();
            assert_eq!(
                rustix::process::test_kill_process(pid),
                Err(rustix::io::Errno::SRCH)
            );
        }
    }
}
