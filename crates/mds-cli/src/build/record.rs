//! Capture the inputs and artifacts of a manifest compile.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mds::{MdsError, Request, Response};

use super::lock::LockCheck;
use super::manifest::{
    check_distinct, check_key_bytes, check_output_count, check_output_size, check_relative_key,
    check_value_depth, hash_bytes, limits, output_size_floor, relativize, DigestRecord,
    ManifestTarget, OutputRecord, PageRecord, RelativePath, RemoteRecord, Sha256, Unrecorded,
    VariableRecord, Variant,
};
use super::source_map::map_path_for;
use super::vars::{RuntimeVars, VarSource};
use super::CompileOutput;
use crate::output::WriteTarget;
use crate::write::Inputs;

pub(crate) struct CompileCapture {
    pub(super) log: Arc<mds::ReadLog>,
    pub(super) stdin: Option<Sha256>,
    answers: Vec<Answer>,
    hidden_methods: BTreeSet<&'static str>,
}

struct Answer {
    id: mds::RequestId,
    record: RemoteRecord,
    headers: DigestRecord,
}

impl CompileCapture {
    pub(super) fn new() -> Self {
        Self {
            log: Arc::new(mds::ReadLog::with_digest(hash_bytes)),
            stdin: None,
            answers: Vec::new(),
            hidden_methods: BTreeSet::new(),
        }
    }

    /// Use the retained path from the read log, not a new filesystem lookup, for input keys.
    pub(super) fn finish(
        self,
        compiled: Option<&CompileOutput>,
        base: &Path,
        vars_file: Option<&Path>,
    ) -> Result<CompileRecord, MdsError> {
        let mut files = BTreeMap::new();
        let mut inputs = BTreeMap::new();
        let mut outside = 0;
        if let Some(stdin) = self.stdin {
            inputs.insert("stdin".into(), stdin);
        }
        let reads = self.log.digests();
        if let Some(vars_file) = vars_file {
            check_distinct(
                vars_file,
                reads.iter().map(|(path, _)| Path::new(path)),
                "the vars file cannot also be a compile input in a manifest build",
            )?;
        }
        for (path, digest) in reads {
            let Some(digest) = digest else {
                return Err(MdsError::Io {
                    message: "a file changed between reads during the manifest compile".into(),
                });
            };
            let path = PathBuf::from(path);
            match relativize(&path, base) {
                RelativePath::Key(key) => {
                    inputs.insert(key, Sha256(digest));
                }
                RelativePath::Outside => outside += 1,
            }
            files.insert(path, Sha256(digest));
        }
        let page_reads = compiled.map_or(&[][..], |result| result.pages.as_slice());
        let pages = record_pages(page_reads, base, &files, &inputs)?;
        let envelope_ids: BTreeSet<_> = compiled
            .into_iter()
            .flat_map(|result| &result.remote_inputs)
            .filter_map(|input| input.envelope_request_id)
            .collect();
        let mut remote: Vec<_> = self
            .answers
            .into_iter()
            .map(|answer| {
                let mut record = answer.record;
                let hide = self.hidden_methods.contains(record.method.as_str());
                if hide {
                    record.body = DigestRecord::Hidden(Unrecorded::Unrecorded);
                }
                if envelope_ids.contains(&answer.id) {
                    record.headers = Some(if hide {
                        DigestRecord::Hidden(Unrecorded::Unrecorded)
                    } else {
                        answer.headers
                    });
                }
                record
            })
            .collect();
        remote.sort_by(|a, b| {
            (
                &a.template,
                a.method.as_str(),
                a.status,
                &a.body,
                &a.headers,
            )
                .cmp(&(
                    &b.template,
                    b.method.as_str(),
                    b.status,
                    &b.body,
                    &b.headers,
                ))
        });
        Ok(CompileRecord {
            files,
            inputs,
            outside,
            pages,
            remote,
        })
    }
}

fn record_pages(
    reads: &[mds::PageRecord],
    base: &Path,
    files: &BTreeMap<PathBuf, Sha256>,
    inputs: &BTreeMap<String, Sha256>,
) -> Result<BTreeMap<String, PageRecord>, MdsError> {
    fn label(value: &str) -> String {
        if value.len() <= limits::MAX_PAGE_LABEL_BYTES {
            value.into()
        } else {
            Unrecorded::TEXT.into()
        }
    }

    let mut pages = BTreeMap::new();
    for page in reads {
        let path = Path::new(mds::PageRecord::read_key(page));
        if !files.contains_key(path) {
            return Err(MdsError::Internal);
        }
        if let RelativePath::Key(key) = relativize(path, base) {
            check_relative_key(&key)?;
            check_key_bytes(&page.id)?;
            // A map with keys from `inputs` cannot have more entries than `inputs`.
            if !inputs.contains_key(&key) {
                return Err(MdsError::Internal);
            }
            pages.insert(
                key,
                PageRecord {
                    id: page.id.clone(),
                    status: label(&page.status),
                    page_type: label(&page.page_type),
                },
            );
        }
    }
    Ok(pages)
}

pub(super) fn observer(
    capture: Option<&mut CompileCapture>,
) -> Option<impl FnMut(&Request, &Response, bool) + '_> {
    capture.map(|capture| {
        move |request: &Request, response: &Response, holds_secret| {
            if let Response::Http {
                status,
                headers,
                body,
                ..
            } = response
            {
                let secret_header = request
                    .headers()
                    .iter()
                    .any(|header| matches!(header.value(), mds::HeaderValue::Secret { .. }));
                // A redirect can share a request ID with a direct entry under a different
                // template. Use the method for the whole compile so that shared answers
                // get the same markers. A redirect preserves the method.
                if secret_header && !request.method().is_effect() && (300..400).contains(status) {
                    capture.hidden_methods.insert(request.method().as_str());
                }
                let hide = secret_header || holds_secret;
                capture.answers.push(Answer {
                    id: request.id(),
                    record: RemoteRecord {
                        body: if hide {
                            DigestRecord::Hidden(Unrecorded::Unrecorded)
                        } else {
                            DigestRecord::Digest(Sha256(hash_bytes(body)))
                        },
                        headers: None,
                        method: request.method(),
                        status: *status,
                        template: request.template().to_owned(),
                    },
                    headers: if hide {
                        DigestRecord::Hidden(Unrecorded::Unrecorded)
                    } else {
                        DigestRecord::Digest(hash_headers(headers))
                    },
                });
            }
        }
    })
}

/// Hash kept headers by lower-case name. Keep the received order of repeated names.
/// Frame each name and raw value with its byte count to keep field boundaries distinct.
fn hash_headers(headers: &[(String, Vec<u8>)]) -> Sha256 {
    let mut kept: Vec<_> = headers
        .iter()
        .filter(|(name, _)| mds::envelope_keeps_header(name))
        .map(|(name, value)| (name.to_ascii_lowercase(), value))
        .collect();
    kept.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    for (name, value) in kept {
        for bytes in [name.as_bytes(), value.as_slice()] {
            hash.update(&(bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        }
    }
    let mut bytes = [0; 32];
    bytes.copy_from_slice(hash.finish().as_ref());
    Sha256(bytes)
}

pub(super) struct CompileRecord {
    files: BTreeMap<PathBuf, Sha256>,
    inputs: BTreeMap<String, Sha256>,
    outside: usize,
    pages: BTreeMap<String, PageRecord>,
    remote: Vec<RemoteRecord>,
}

impl CompileRecord {
    pub(super) fn files(&self) -> impl Iterator<Item = &PathBuf> {
        self.files.keys()
    }

    pub(super) fn artifact(&self, entry: &str, content: &str) -> OutputRecord {
        OutputRecord {
            bytes: content.len() as u64,
            entry: entry.to_owned(),
            inputs: self.inputs.clone(),
            inputs_outside_base: self.outside,
            pages: self.pages.clone(),
            remote: self.remote.clone(),
            sha256: Sha256(hash_bytes(content.as_bytes())),
        }
    }
}

/// Keep the whole run's file identities until the final write or lock comparison.
pub(super) struct RunRecord {
    pub(super) target: ManifestTarget,
    protected: BTreeSet<PathBuf>,
    digests: BTreeMap<PathBuf, Sha256>,
    encoded_size_floor: usize,
    output_count: usize,
}

impl RunRecord {
    pub(super) fn new(target: ManifestTarget) -> Self {
        Self {
            target,
            protected: BTreeSet::new(),
            digests: BTreeMap::new(),
            encoded_size_floor: 0,
            output_count: 0,
        }
    }

    pub(super) fn protect(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.protected.extend(paths);
    }

    pub(super) fn check_compile(&self, record: &CompileRecord) -> Result<(), MdsError> {
        self.target.check_distinct(
            record.files().map(PathBuf::as_path),
            "manifest path conflicts with a file this compile reads",
        )?;
        for (path, digest) in &record.files {
            if self.digests.get(path).is_some_and(|known| known != digest) {
                return Err(MdsError::Io {
                    message: if self.target.manifest.run.variants {
                        "a file changed between variant compiles"
                    } else {
                        "a file changed between directory compiles"
                    }
                    .into(),
                });
            }
        }
        Ok(())
    }

    pub(super) fn remember_compile(&mut self, record: &CompileRecord) {
        self.digests.extend(
            record
                .files
                .iter()
                .map(|(path, digest)| (path.clone(), *digest)),
        );
    }

    pub(super) fn finish_run(
        self,
        lock: Option<LockCheck>,
        verdict: i32,
        quiet: bool,
    ) -> miette::Result<i32> {
        if let Some(lock) = lock {
            if let Some(mismatch) = lock.finish(&self.target.manifest)? {
                if crate::output::higher_ranked_exit_code(verdict, crate::output::DIFFERENCE_EXIT)
                    == crate::output::DIFFERENCE_EXIT
                {
                    return Err(mismatch.into());
                }
            }
        } else if verdict == 0 {
            let inputs = Inputs::new(self.protected.into_iter().chain(self.digests.into_keys()));
            self.target.write(&inputs, quiet)?;
        }
        Ok(verdict)
    }
}

/// Collect records for one directory pass without retaining compiled output text.
pub(super) struct DirectoryRecord<'a> {
    run: &'a mut RunRecord,
    pub(super) vars_file: Option<PathBuf>,
    variant: Variant,
}

pub(super) enum ArtifactError {
    File(MdsError),
    SizeLimit,
}

impl From<MdsError> for ArtifactError {
    fn from(error: MdsError) -> Self {
        Self::File(error)
    }
}

impl<'a> DirectoryRecord<'a> {
    pub(super) fn new(
        run: &'a mut RunRecord,
        vars: &RuntimeVars,
        allow: &[String],
    ) -> Result<Self, MdsError> {
        let variant = variables(vars, allow)?;
        let vars_file = vars
            .manifest
            .as_ref()
            .and_then(|vars| vars.file.as_ref())
            .map(|file| file.path.clone());
        Ok(Self {
            run,
            vars_file,
            variant,
        })
    }

    pub(super) fn finish_compile(
        &self,
        capture: CompileCapture,
        compiled: Option<&CompileOutput>,
    ) -> Result<CompileRecord, MdsError> {
        let record = capture.finish(compiled, &self.target().base, self.vars_file.as_deref())?;
        self.run.check_compile(&record)?;
        Ok(record)
    }

    pub(super) fn artifacts(
        &mut self,
        record: &CompileRecord,
        file: &Path,
        target: &WriteTarget,
        content: &str,
        sidecar: Option<&str>,
        cache_reads: &[PathBuf],
    ) -> Result<(String, Option<String>), ArtifactError> {
        self.run.target.check_distinct(
            cache_reads.iter().map(PathBuf::as_path),
            "manifest path conflicts with a file this compile reads",
        )?;
        check_output_size(content.len() as u64)?;
        let key = self.run.target.output_key(target)?;
        self.check_new_output_key(&key)?;
        let entry = self
            .run
            .target
            .file_key(file, "entry is outside the manifest base")?;
        let map = sidecar
            .map(|json| {
                check_output_size(json.len() as u64)?;
                let map = target.sibling(map_path_for);
                let map_key = self
                    .run
                    .target
                    .file_key(&map.path, "source map is outside the manifest base")?;
                self.check_new_output_key(&map_key)?;
                if map_key == key {
                    return Err(duplicate_output_key());
                }
                Ok((map, map_key, json))
            })
            .transpose()?;
        let copies = 1 + usize::from(map.is_some());
        check_output_count(self.run.output_count + self.variant.outputs.len() + copies)?;
        let per_output = output_size_floor(&entry, &record.inputs, &record.pages, &record.remote)?;
        let added =
            per_output * copies + key.len() + map.as_ref().map_or(0, |(_, key, _)| key.len());
        self.run.encoded_size_floor = next_size_floor(self.run.encoded_size_floor, added)?;

        self.run.remember_compile(record);
        let map_key = map.map(|(map, map_key, json)| {
            self.run.protected.insert(map.path);
            self.variant
                .outputs
                .insert(map_key.clone(), record.artifact(&entry, json));
            map_key
        });
        self.run.protected.insert(target.path.clone());
        self.run.protected.extend(cache_reads.iter().cloned());
        self.variant
            .outputs
            .insert(key.clone(), record.artifact(&entry, content));
        Ok((key, map_key))
    }

    fn check_new_output_key(&self, key: &str) -> Result<(), MdsError> {
        if self.variant.outputs.contains_key(key) {
            return Err(duplicate_output_key());
        }
        Ok(())
    }

    pub(super) fn target(&self) -> &ManifestTarget {
        &self.run.target
    }

    pub(super) fn finish(self, name: &str) {
        self.run.output_count += self.variant.outputs.len();
        self.run
            .target
            .manifest
            .variants
            .insert(name.to_owned(), self.variant);
    }
}

fn next_size_floor(current: usize, added: usize) -> Result<usize, ArtifactError> {
    let next = current.saturating_add(added);
    if next > limits::MAX_FILE_SIZE as usize {
        return Err(ArtifactError::SizeLimit);
    }
    Ok(next)
}

fn duplicate_output_key() -> MdsError {
    MdsError::Io {
        message: "directory manifest has a duplicate output key".into(),
    }
}

#[must_use = "recorded value limits must be checked before compilation"]
pub(super) fn variables(vars: &RuntimeVars, allow: &[String]) -> Result<Variant, MdsError> {
    let allow: BTreeSet<_> = allow.iter().map(String::as_str).collect();
    let mut variant = Variant::default();
    let Some(provenance) = &vars.manifest else {
        return Ok(variant);
    };
    for (name, value) in vars.vars.iter().flatten() {
        let record = if allow.contains(name.as_str())
            || provenance.sources.get(name) == Some(&VarSource::Variant)
        {
            check_value_depth(value, 0)?;
            VariableRecord::Recorded {
                value: value.clone(),
            }
        } else {
            VariableRecord::Hidden(Unrecorded::Unrecorded)
        };
        variant.variables.insert(name.clone(), record);
    }
    variant.vars_file = provenance.file.as_ref().map(|file| {
        if file.keys.iter().all(|key| allow.contains(key.as_str())) {
            DigestRecord::Digest(Sha256(file.digest))
        } else {
            DigestRecord::Hidden(Unrecorded::Unrecorded)
        }
    });
    Ok(variant)
}

#[cfg(test)]
mod tests {
    use super::super::manifest::size_error;
    use super::*;

    fn run_record(base: &Path) -> RunRecord {
        RunRecord::new(
            ManifestTarget::for_directory(Some(&base.join("ship.json")), None, base, false)
                .unwrap()
                .unwrap(),
        )
    }

    fn directory_record(run: &mut RunRecord) -> DirectoryRecord<'_> {
        DirectoryRecord {
            run,
            vars_file: None,
            variant: Variant::default(),
        }
    }

    fn compile_record() -> CompileRecord {
        CompileRecord {
            files: BTreeMap::new(),
            inputs: BTreeMap::new(),
            outside: 0,
            pages: BTreeMap::new(),
            remote: Vec::new(),
        }
    }

    fn record_artifacts(
        dir: &mut DirectoryRecord<'_>,
        record: &CompileRecord,
        sidecar: Option<&str>,
    ) -> miette::Result<()> {
        let file = dir.target().base.join("new.mds");
        let target = WriteTarget::as_typed(file.with_extension("md"));
        dir.artifacts(record, &file, &target, "output", sidecar, &[])
            .map(|_| ())
            .map_err(|error| match error {
                ArtifactError::File(error) => error.into(),
                ArtifactError::SizeLimit => size_error().into(),
            })
    }

    fn assert_limit_error(result: miette::Result<()>, label: &str) {
        let err = result.expect_err("the limit must refuse the record");
        assert_eq!(err.code().unwrap().to_string(), "mds::resource_limit");
        assert!(err.to_string().contains(label));
        assert_eq!(crate::build::exit_code(&err), 3);
    }

    #[test]
    fn page_records_need_a_digest_of_the_canonical_read() {
        let base = Path::new("base");
        let page = mds::PageRecord::new(
            "display.md".into(),
            "rule".into(),
            "Rule".into(),
            "stable".into(),
            "base/rule.md".into(),
        );
        let inputs = BTreeMap::from([("rule.md".into(), Sha256([0; 32]))]);
        let mut files = BTreeMap::from([(PathBuf::from("display.md"), Sha256([0; 32]))]);
        let pages = [page];

        assert!(matches!(
            record_pages(&pages, base, &files, &inputs),
            Err(MdsError::Internal)
        ));
        files.insert(PathBuf::from("base/rule.md"), Sha256([0; 32]));
        assert_eq!(
            record_pages(&pages, base, &files, &inputs).unwrap()["rule.md"].id,
            "rule"
        );
        assert!(
            record_pages(&pages, Path::new("outside"), &files, &BTreeMap::new())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn page_input_hash_uses_the_single_read_log_digest() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        const PAGE: &[u8] = b"---\r\ntype: Rule\r\n---\r\nPage body\r\n";
        const DIGEST: [u8; 32] = [0x5a; 32];
        static PAGE_DIGESTS: AtomicUsize = AtomicUsize::new(0);
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let entry = base.join("main.mds");
        let page = base.join("rule.md");
        std::fs::write(base.join(".mdsroot"), "").unwrap();
        std::fs::write(&entry, "@import \"./rule.md\" as p\n{{p.body}}\n").unwrap();
        std::fs::write(&page, PAGE).unwrap();
        let capture = CompileCapture {
            log: Arc::new(mds::ReadLog::with_digest(|bytes| {
                if bytes == PAGE {
                    PAGE_DIGESTS.fetch_add(1, Ordering::Relaxed);
                    DIGEST
                } else {
                    hash_bytes(bytes)
                }
            })),
            ..CompileCapture::new()
        };
        let compiled = super::super::compile_native_to_content(
            mds::NativeFs::new().with_read_log(Arc::clone(&capture.log)),
            &entry,
            None,
            true,
            mds::CompileOptions::default(),
        )
        .unwrap();
        assert_eq!(compiled.pages.len(), 1);
        let page_key = compiled.pages[0].read_key();
        let records: Vec<_> = capture
            .log
            .digests()
            .into_iter()
            .filter(|(key, _)| key == page_key)
            .collect();
        assert_eq!(records, [(page_key.to_owned(), Some(DIGEST))]);
        assert_ne!(hash_bytes(PAGE), DIGEST);

        // Only the digest of the original bytes can supply the manifest input now.
        std::fs::remove_file(page).unwrap();
        let record = capture.finish(Some(&compiled), &base, None).unwrap();
        assert_eq!(
            record.artifact("main.mds", &compiled.content).inputs["rule.md"],
            Sha256(DIGEST)
        );
        assert_eq!(PAGE_DIGESTS.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn directory_record_accounts_for_pages_before_inserting_artifacts() {
        let tmp = tempfile::tempdir().unwrap();
        let mut run = run_record(&tmp.path().canonicalize().unwrap());
        let mut dir = directory_record(&mut run);
        let mut record = compile_record();
        record.inputs.insert("rule.md".into(), Sha256([0; 32]));
        let base =
            output_size_floor("new.mds", &record.inputs, &record.pages, &record.remote).unwrap();
        dir.run.encoded_size_floor = limits::MAX_FILE_SIZE as usize - base - "new.md".len();
        record.pages.insert(
            "rule.md".into(),
            PageRecord {
                id: "rule".into(),
                status: "stable".into(),
                page_type: "Rule".into(),
            },
        );

        assert_limit_error(
            record_artifacts(&mut dir, &record, None),
            "manifest exceeds maximum size",
        );
        assert!(dir.variant.outputs.is_empty());
        record.pages.clear();
        record_artifacts(&mut dir, &record, None).unwrap();
        assert_eq!(dir.run.encoded_size_floor, limits::MAX_FILE_SIZE as usize);
    }

    #[test]
    fn directory_record_stops_at_the_output_count_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let mut run = run_record(&tmp.path().canonicalize().unwrap());
        let mut dir = directory_record(&mut run);
        let record = compile_record();
        for n in 0..limits::MAX_OUTPUTS - 1 {
            dir.variant
                .outputs
                .insert(format!("{n}.md"), record.artifact("old.mds", "old"));
        }
        assert_limit_error(
            record_artifacts(&mut dir, &record, Some("map")),
            "output count",
        );
        assert_eq!(dir.variant.outputs.len(), limits::MAX_OUTPUTS - 1);
        record_artifacts(&mut dir, &record, None).unwrap();
        assert_eq!(dir.variant.outputs.len(), limits::MAX_OUTPUTS);
    }

    #[test]
    fn directory_output_count_spans_variant_passes() {
        let tmp = tempfile::tempdir().unwrap();
        let mut run = run_record(&tmp.path().canonicalize().unwrap());
        let mut first = directory_record(&mut run);
        let mut record = compile_record();
        // Seed the count without reaching the independent byte limit first.
        for n in 0..limits::MAX_OUTPUTS - 3 {
            first
                .variant
                .outputs
                .insert(format!("{n}.md"), record.artifact("old.mds", "old"));
        }
        record_artifacts(&mut first, &record, None).unwrap();
        first.finish("first");

        let mut second = directory_record(&mut run);
        record_artifacts(&mut second, &record, Some("map")).unwrap();
        assert_eq!(
            second.run.output_count + second.variant.outputs.len(),
            limits::MAX_OUTPUTS
        );
        let floor = second.run.encoded_size_floor;
        let file = second.target().base.join("refused.mds");
        let target = WriteTarget::as_typed(file.with_extension("md"));
        record.files.insert(file.clone(), Sha256([0; 32]));
        let Err(ArtifactError::File(error)) =
            second.artifacts(&record, &file, &target, "output", None, &[])
        else {
            panic!("the next output must exceed the run's output count limit");
        };
        assert_limit_error(Err(error.into()), "output count");
        assert_eq!(second.run.encoded_size_floor, floor);
        assert!(!second.run.digests.contains_key(&file));
        assert!(!second.run.protected.contains(&target.path));
        second.finish("second");
        assert_eq!(run.output_count, limits::MAX_OUTPUTS);
        assert_eq!(
            run.target.manifest.variants["first"].outputs.len(),
            limits::MAX_OUTPUTS - 2
        );
        assert_eq!(run.target.manifest.variants["second"].outputs.len(), 2);
    }

    #[test]
    fn directory_record_refuses_an_output_over_the_input_count_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let mut run = run_record(&tmp.path().canonicalize().unwrap());
        let mut dir = directory_record(&mut run);
        let mut record = compile_record();
        for n in 0..limits::MAX_INPUTS_PER_OUTPUT {
            record.inputs.insert(format!("{n}.mds"), Sha256([0; 32]));
        }
        record.inputs.insert("extra.mds".into(), Sha256([0; 32]));
        assert_limit_error(record_artifacts(&mut dir, &record, None), "input count");
        assert!(dir.variant.outputs.is_empty());
        record.inputs.remove("extra.mds");
        record_artifacts(&mut dir, &record, None).unwrap();
    }

    #[test]
    fn directory_size_floor_accepts_the_limit_but_not_one_more_byte() {
        let cap = limits::MAX_FILE_SIZE as usize;
        assert!(matches!(next_size_floor(cap - 1, 1), Ok(total) if total == cap));
        assert!(matches!(
            next_size_floor(cap, 1),
            Err(ArtifactError::SizeLimit)
        ));
    }

    #[test]
    fn directory_record_refuses_a_batch_that_exceeds_the_size_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let mut run = run_record(&tmp.path().canonicalize().unwrap());
        let mut dir = directory_record(&mut run);
        let mut record = compile_record();
        for n in 0..1_300 {
            let key = format!("{n:04}{}", "a".repeat(limits::MAX_KEY_BYTES - 4));
            record.inputs.insert(key, Sha256([0; 32]));
        }
        record
            .files
            .insert(tmp.path().join("new.mds"), Sha256([0; 32]));

        assert_limit_error(
            record_artifacts(&mut dir, &record, Some("map")),
            "manifest exceeds maximum size",
        );
        assert!(dir.variant.outputs.is_empty());
        assert!(dir.run.digests.is_empty());
        assert!(dir.run.protected.is_empty());
        record_artifacts(&mut dir, &record, None).unwrap();
        assert_eq!(dir.variant.outputs.len(), 1);
    }

    #[test]
    fn directory_record_checks_input_key_bytes_before_insert() {
        let tmp = tempfile::tempdir().unwrap();
        let mut run = run_record(&tmp.path().canonicalize().unwrap());
        let mut dir = directory_record(&mut run);
        let mut record = compile_record();
        record
            .inputs
            .insert("a".repeat(limits::MAX_KEY_BYTES + 1), Sha256([0; 32]));
        assert_limit_error(
            record_artifacts(&mut dir, &record, None),
            "manifest key bytes",
        );
        assert!(dir.variant.outputs.is_empty());
        record.inputs.clear();
        record
            .inputs
            .insert("a".repeat(limits::MAX_KEY_BYTES), Sha256([0; 32]));
        record_artifacts(&mut dir, &record, None).unwrap();
    }

    #[test]
    fn directory_record_checks_template_bytes_before_insert() {
        let tmp = tempfile::tempdir().unwrap();
        let mut run = run_record(&tmp.path().canonicalize().unwrap());
        let mut dir = directory_record(&mut run);
        let mut record = compile_record();
        record.remote.push(RemoteRecord {
            body: DigestRecord::Hidden(Unrecorded::Unrecorded),
            headers: None,
            method: mds::Method::Get,
            status: 200,
            template: "a".repeat(limits::MAX_TEMPLATE_BYTES + 1),
        });
        assert_limit_error(
            record_artifacts(&mut dir, &record, None),
            "manifest template bytes",
        );
        assert!(dir.variant.outputs.is_empty());
        record.remote[0].template.pop();
        record_artifacts(&mut dir, &record, None).unwrap();
    }

    #[test]
    fn directory_record_refuses_an_output_over_the_remote_count_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let mut run = run_record(&tmp.path().canonicalize().unwrap());
        let mut dir = directory_record(&mut run);
        let mut record = compile_record();
        record.remote = vec![
            RemoteRecord {
                body: DigestRecord::Hidden(Unrecorded::Unrecorded),
                headers: None,
                method: mds::Method::Get,
                status: 200,
                template: "https://example.test".into(),
            };
            limits::MAX_REMOTE_PER_OUTPUT + 1
        ];
        assert_limit_error(record_artifacts(&mut dir, &record, None), "remote count");
        assert!(dir.variant.outputs.is_empty());
        record.remote.pop();
        record_artifacts(&mut dir, &record, None).unwrap();
    }
}
