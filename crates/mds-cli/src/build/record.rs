//! Capture the inputs and artifacts of a manifest compile.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mds::{MdsError, Request, Response};

use super::manifest::{
    hash_bytes, relativize, DigestRecord, OutputRecord, RelativePath, RemoteRecord, Sha256,
    Unrecorded, VariableRecord, Variant,
};
use super::vars::{RuntimeVars, VarSource};

pub(crate) struct CompileCapture {
    pub(super) log: Arc<mds::ReadLog>,
    pub(super) stdin: Option<Sha256>,
    answers: Vec<Answer>,
}

struct Answer {
    origin: String,
    record: RemoteRecord,
    headers: DigestRecord,
}

impl CompileCapture {
    pub(super) fn new() -> Self {
        Self {
            log: Arc::new(mds::ReadLog::with_digest(hash_bytes)),
            stdin: None,
            answers: Vec::new(),
        }
    }

    /// Use the retained path from the read log, not a new filesystem lookup, for input keys.
    pub(super) fn finish(
        self,
        bound: &[mds::RemoteInput],
        base: &Path,
        vars_file: Option<&Path>,
    ) -> Result<CompileRecord, MdsError> {
        let mut files = Vec::new();
        let mut inputs = BTreeMap::new();
        let mut outside = 0;
        if let Some(stdin) = self.stdin {
            inputs.insert("stdin".into(), stdin);
        }
        let base = mds::display_native_path(base);
        for (path, digest) in self.log.digests() {
            let Some(digest) = digest else {
                return Err(MdsError::Io {
                    message: "a file changed between reads during the manifest compile".into(),
                });
            };
            let path = PathBuf::from(path);
            if Some(path.as_path()) != vars_file {
                match relativize(&path, &base) {
                    RelativePath::Key(key) => {
                        inputs.insert(key, Sha256(digest));
                    }
                    RelativePath::Outside => outside += 1,
                }
            }
            files.push(path);
        }
        let envelope: BTreeSet<_> = bound
            .iter()
            .filter(|input| input.envelope)
            .map(|input| (input.template.as_str(), input.origin.as_str()))
            .collect();
        let mut remote: Vec<_> = self
            .answers
            .into_iter()
            .map(|answer| {
                let mut record = answer.record;
                if envelope.contains(&(record.template.as_str(), answer.origin.as_str())) {
                    record.headers = Some(answer.headers);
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
            remote,
        })
    }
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
                let hide = secret_header || holds_secret;
                capture.answers.push(Answer {
                    origin: request.url().origin().to_string(),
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
    pub(super) files: Vec<PathBuf>,
    inputs: BTreeMap<String, Sha256>,
    outside: usize,
    remote: Vec<RemoteRecord>,
}

impl CompileRecord {
    pub(super) fn artifact(&self, entry: &str, content: &str) -> OutputRecord {
        OutputRecord {
            bytes: content.len() as u64,
            entry: entry.to_owned(),
            inputs: self.inputs.clone(),
            inputs_outside_base: self.outside,
            remote: self.remote.clone(),
            sha256: Sha256(hash_bytes(content.as_bytes())),
        }
    }
}

pub(super) fn variables(vars: &RuntimeVars, allow: &[String]) -> Variant {
    let allow: BTreeSet<_> = allow.iter().map(String::as_str).collect();
    let mut variant = Variant::default();
    let Some(provenance) = &vars.manifest else {
        return variant;
    };
    for (name, value) in vars.vars.iter().flatten() {
        let record = if allow.contains(name.as_str())
            || provenance.sources.get(name) == Some(&VarSource::Variant)
        {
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
    variant
}
