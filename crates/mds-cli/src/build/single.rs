//! Build one file or read a source from stdin.

use std::path::{Path, PathBuf};

use miette::Result;

use super::admit::{admit_output, EntryPaths};
use super::config::{compile_inputs, load_config, run_reads, ProjectConfig};
use super::flags::{effective_build_flags, warn_build_flags};
use super::lock::LockCheck;
use super::manifest::{
    check_output_size, check_vars_config, manifest_config_path, ManifestTarget, Variant,
};
use super::net::{NetFlags, NetRun};
use super::out_paths::{
    resolve_output_path_for_kind, variant_output_base, warn_output_extension_mismatch, OutputKind,
};
use super::record::{variables, CompileCapture, CompileRecord};
use super::source_map::{
    check_stdout_sidecar, compute_source_map_base, file_name_of, map_path_for,
    verify_then_delete_map, write_sidecar_map,
};
use super::stdio::write_output;
use super::tokens::TokenCheck;
use super::vars::{build_runtime_vars_for_manifest, RuntimeVarArgs, RuntimeVars};
use super::{
    build_runtime_vars, compile_to_content, emit_duplicate_var_warnings, exit_code, run_variants,
    VariantSelection,
};
use crate::output::{
    eprint_error, higher_ranked_exit_code, resolve_output_base, OutputBase, StdoutOutcome,
    WriteTarget,
};
use crate::write::Inputs;

pub(super) struct BuildRun {
    pub(super) variants: Option<VariantSelection>,
    pub(super) output: Option<String>,
    pub(super) out_dir: Option<PathBuf>,
    pub(super) manifest: Option<PathBuf>,
    pub(super) locked: bool,
    pub(super) tokens: bool,
    pub(super) quiet: bool,
    pub(super) flag_source_map: bool,
    pub(super) no_source_map: bool,
    pub(super) inline: bool,
    pub(super) flag_embed_sources: bool,
    pub(super) net: NetFlags,
}

pub(super) fn run_build_single(input: PathBuf, args: RuntimeVarArgs, run: &BuildRun) -> Result<()> {
    let stdin = input == Path::new("-");
    let entry = (!stdin).then_some(input.as_path());
    // Stdin has no project config. Its imports resolve from the current directory.
    let config = entry.map(load_config).transpose()?.flatten();
    if let Some(selection) = &run.variants {
        let selected = selection.resolve(run, config.as_ref())?;
        let base = if run.output.is_none() {
            resolve_output_base(run.out_dir.as_ref(), &config)?
        } else {
            OutputBase::NextToSource
        };
        return run_variants(
            selected,
            args,
            run,
            config.as_ref(),
            |name, mut vars, net| {
                let parent = mds::effective_parent(&input);
                let base = run
                    .output
                    .is_none()
                    .then(|| variant_output_base(&base, EntryPaths::as_typed(parent), name));
                build_single(
                    &input,
                    run,
                    &config,
                    SingleMode::Variant {
                        vars: &mut vars,
                        base: base.as_ref(),
                        net,
                    },
                )?;
                Ok(0)
            },
        );
    }
    build_single(&input, run, &config, SingleMode::Plain(args))
}

enum SingleMode<'a> {
    Plain(RuntimeVarArgs),
    Variant {
        vars: &'a mut RuntimeVars,
        base: Option<&'a OutputBase>,
        net: Option<&'a NetRun>,
    },
}

fn build_single(
    input: &Path,
    run: &BuildRun,
    config: &Option<ProjectConfig>,
    mode: SingleMode<'_>,
) -> Result<()> {
    let stdin = input == Path::new("-");
    let entry = (!stdin).then_some(input);
    let mut plain_vars;
    let (manifest, lock, vars, variant_base, shared_net) = match mode {
        SingleMode::Plain(args) => {
            let manifest = ManifestTarget::for_single(
                run.manifest.as_deref(),
                config.as_ref(),
                entry,
                run.output.as_deref() == Some("-"),
            )?;
            let lock = LockCheck::load_if_locked(run.locked, manifest.as_ref())?;
            plain_vars = if manifest.is_some() {
                build_runtime_vars_for_manifest(args)?
            } else {
                build_runtime_vars(args)?
            };
            emit_duplicate_var_warnings(&plain_vars, run.quiet);
            (manifest, lock, &mut plain_vars, None, None)
        }
        SingleMode::Variant { vars, base, net } => (None, None, vars, base, Some(net)),
    };
    let mut reads = run_reads(vars.vars_file.as_deref(), config.as_ref());
    let vars_file = vars
        .manifest
        .as_ref()
        .and_then(|vars| vars.file.as_ref())
        .map(|f| f.path.as_path());
    if let Some(vars_file) = vars_file {
        reads.push(vars_file.to_path_buf());
    }
    let variant_dir = match &variant_base {
        Some(OutputBase::Dir {
            canonical,
            shown,
            below_anchor,
        }) => Some((canonical, shown, *below_anchor)),
        _ => None,
    };
    let resolve = |kind| {
        if let Some((dir, shown, below_anchor)) = variant_dir {
            let filename = super::out_paths::derive_output_filename_for_kind(input, kind);
            return Ok(Some(WriteTarget::below_out_dir(
                dir,
                shown,
                below_anchor,
                Path::new(&filename),
            )));
        }
        resolve_output_path_for_kind(
            Some(EntryPaths::as_typed(input)),
            &run.output,
            &run.out_dir,
            config,
            kind,
        )
    };
    let mut variant = Variant::default();
    let mut capture = manifest.as_ref().map(|_| CompileCapture::new());
    if let Some(manifest) = &manifest {
        let config_file = manifest_config_path(config.as_ref())?;
        check_vars_config(vars_file, config_file.as_deref())?;
        reads.extend(config_file);
        manifest.check_distinct(
            entry.into_iter().chain(reads.iter().map(PathBuf::as_path)),
            "manifest path conflicts with an input file",
        )?;
        // The compile determines the output kind. Admit both possible destinations
        // before it can send a request. A .map is either written or checked for cleanup.
        manifest.check_distinct(
            run.net.tls_roots.iter().map(PathBuf::as_path),
            "manifest path conflicts with a trust root file",
        )?;
        let kinds = if run.output.is_some() {
            &[OutputKind::Markdown][..]
        } else {
            &[OutputKind::Markdown, OutputKind::Messages][..]
        };
        for &kind in kinds {
            if let Some(out) = resolve(kind)? {
                manifest.output_key(&out)?;
            }
        }
        let allow = config
            .as_ref()
            .and_then(|c| c.config.build.manifest.as_ref())
            .map_or(&[][..], |m| m.record_values.as_slice());
        variant = variables(vars, allow)?;
    }

    let flags = effective_build_flags(
        config.as_ref(),
        run.flag_source_map,
        run.no_source_map,
        run.flag_embed_sources,
    );
    warn_build_flags(&flags, run.inline, run.quiet);
    let source_map_base = flags
        .use_source_map
        .then(|| {
            if let Some((dir, _, _)) = variant_dir {
                if dir.is_absolute() {
                    return Ok(dir.clone());
                }
                return Ok(crate::output::current_dir()?.join(dir));
            }
            compute_source_map_base(input, &run.output, &run.out_dir, config)
        })
        .transpose()?;
    let opts = mds::CompileOptions::default()
        .with_source_map(flags.use_source_map)
        .with_include_sources_content(flags.use_embed_sources)
        .with_source_map_base(source_map_base);
    let owned_net = if shared_net.is_none() {
        NetRun::from_flags(&run.net, config.as_ref(), false, run.locked)?
    } else {
        None
    };
    let net = shared_net.unwrap_or(owned_net.as_ref());
    let compile = || {
        compile_to_content(
            input,
            vars.vars.take(),
            run.quiet,
            opts,
            net,
            capture.as_mut(),
        )
    };
    let compiled = if shared_net.is_some() {
        crate::output::catch_compile(input, std::panic::AssertUnwindSafe(compile))
    } else {
        Ok(compile())
    };
    let compiled = compiled.map(|compiled| {
        (|| {
            let record = match (capture, &manifest) {
                (Some(capture), Some(manifest)) => {
                    let bound = compiled
                        .as_ref()
                        .map_or(&[][..], |result| result.remote_inputs.as_slice());
                    Some(capture.finish(bound, &manifest.base, vars_file)?)
                }
                _ => None,
            };
            let compiled = compiled?;
            let output = resolve(compiled.kind)?;
            let checked = TokenCheck::for_build(run.tokens, config.as_ref()).check_main_output(
                compiled,
                output.as_ref(),
                stdin,
                flags.use_source_map && run.inline,
            );
            Ok((checked, output, record))
        })()
    });
    NetRun::finish_cache_compile(net, compiled.as_ref(), |(checked, _, _)| &checked.budget);
    if shared_net.is_none() {
        NetRun::print_cache_notes(net, run.quiet);
    }
    let cache_reads = NetRun::take_cache_reads(net);
    let Ok(compiled) = compiled else {
        // The panic hook reported the failure and set the final exit code.
        return Ok(());
    };
    let (checked, output, record) = compiled?;
    let compiled = checked.compiled;
    let budget = checked.budget;
    let cache_reads = cache_reads?;
    let mut inputs = compile_inputs(entry, &compiled.dependencies, &reads);
    if let (Some(manifest), Some(record)) = (&manifest, &record) {
        let extra_reads = record.files().chain(&cache_reads).chain(&run.net.tls_roots);
        manifest.check_distinct(
            extra_reads.map(PathBuf::as_path),
            "manifest path conflicts with a file this compile reads",
        )?;
        inputs = inputs
            .with_files(record.files().cloned().collect())
            .with_files(run.net.tls_roots.clone());
    }
    let inputs = inputs.with_files(cache_reads);
    let written_path = output.as_ref().map(|t| t.path.as_path());
    if let Some(entry) = entry {
        admit_output(
            written_path,
            EntryPaths::as_typed(entry),
            &run.output,
            compiled.kind,
            run.quiet,
        )?;
    } else {
        warn_output_extension_mismatch(&run.output, compiled.kind, run.quiet);
    }
    let source_map = compiled.source_map;
    let sidecar = if flags.use_source_map && !run.inline {
        if output.is_some() {
            source_map.as_ref().map(mds::SourceMap::to_json)
        } else {
            check_stdout_sidecar(
                source_map.is_some(),
                run.flag_source_map,
                config.as_ref(),
                run.quiet,
            )?;
            None
        }
    } else {
        None
    };
    let artifact = Artifacts {
        output,
        content: compiled.content,
        sidecar,
        remove_stale_map: !stdin && (!flags.use_source_map || run.inline),
    };
    match (lock, manifest, record) {
        (Some(mut lock), Some(mut manifest), Some(record)) => {
            for (key, target) in artifact.record(&mut manifest, &record, entry, variant)? {
                lock.read_output(key, &target);
            }
            let Some(mismatch) = lock.finish(&manifest.manifest)? else {
                return budget;
            };
            let mismatch = miette::Report::new(mismatch);
            if let Err(breach) = budget {
                let mismatch_code = exit_code(&mismatch);
                let breach_code = exit_code(&breach);
                if higher_ranked_exit_code(mismatch_code, breach_code) == breach_code {
                    return Err(breach);
                }
                eprint_error(breach);
            }
            Err(mismatch)
        }
        (None, Some(mut manifest), Some(record)) => {
            let targets = artifact.record(&mut manifest, &record, entry, variant)?;
            budget?;
            artifact.write_recorded(manifest, &inputs, targets, run.quiet)
        }
        (None, None, None) => {
            budget?;
            artifact.write(&inputs, run.quiet)
        }
        _ => Err(mds::MdsError::Internal.into()),
    }
}

struct Artifacts {
    output: Option<WriteTarget>,
    content: String,
    sidecar: Option<String>,
    remove_stale_map: bool,
}

impl Artifacts {
    fn write(&self, inputs: &Inputs, quiet: bool) -> Result<()> {
        write_output(self.output.as_ref(), &self.content, inputs, quiet, true)?;
        if let Some(out) = &self.output {
            if let Some(json) = &self.sidecar {
                write_sidecar_map(out, json, inputs, quiet)?;
            } else if self.remove_stale_map {
                verify_then_delete_map(&out.sibling(map_path_for), &file_name_of(out), quiet)?;
            }
        }
        Ok(())
    }

    fn record(
        &self,
        manifest: &mut ManifestTarget,
        record: &CompileRecord,
        entry: Option<&Path>,
        mut variant: Variant,
    ) -> Result<Vec<(String, WriteTarget)>, mds::MdsError> {
        check_output_size(self.content.len() as u64)?;
        let entry = entry.map_or_else(
            || Ok("stdin".into()),
            |path| manifest.file_key(path, "entry is outside the manifest base"),
        )?;
        let mut targets = Vec::with_capacity(2);
        let key = if let Some(out) = &self.output {
            let key = manifest.output_key(out)?;
            targets.push((key.clone(), out.clone()));
            if let Some(sidecar) = &self.sidecar {
                check_output_size(sidecar.len() as u64)?;
                let map = out.sibling(map_path_for);
                let map_key =
                    manifest.file_key(&map.path, "source map is outside the manifest base")?;
                variant
                    .outputs
                    .insert(map_key.clone(), record.artifact(&entry, sidecar));
                targets.push((map_key, map));
            }
            key
        } else {
            "stdout".into()
        };
        variant
            .outputs
            .insert(key, record.artifact(&entry, &self.content));
        manifest.manifest.variants.insert("default".into(), variant);
        Ok(targets)
    }

    fn write_recorded(
        &self,
        manifest: ManifestTarget,
        inputs: &Inputs,
        targets: Vec<(String, WriteTarget)>,
        quiet: bool,
    ) -> Result<()> {
        if self.output.is_some() {
            self.write(
                &inputs
                    .clone()
                    .with_files(vec![manifest.target.path.clone()]),
                quiet,
            )?;
        } else {
            let outcome = crate::output::write_stdout(self.content.as_bytes());
            let written = matches!(outcome, StdoutOutcome::Written);
            outcome.into_batch_result()?;
            if !written {
                return Ok(());
            }
        }
        let paths = targets.into_iter().map(|(_, target)| target.path).collect();
        manifest.write(&inputs.clone().with_files(paths), quiet)?;
        Ok(())
    }
}
