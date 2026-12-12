//! Build one file or read a source from stdin.

use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};

use miette::Result;

use super::admit::{admit_output, EntryPaths};
use super::config::{compile_inputs, load_config, run_reads, ProjectConfig};
use super::flags::{effective_build_flags, warn_build_flags};
use super::lock::{LockCheck, VariantDisk};
use super::manifest::{
    check_output_size, check_vars_config, manifest_config_path, ManifestTarget, Variant,
    DEFAULT_VARIANT,
};
use super::net::{NetFlags, NetRun};
use super::out_paths::{
    resolve_output_path_for_kind, variant_output_base, warn_output_extension_mismatch, OutputKind,
    VariantOutputDir,
};
use super::record::{variables, CompileCapture, CompileRecord, RunRecord};
use super::source_map::{
    check_stdout_sidecar, compute_source_map_base, file_name_of, map_path_for,
    verify_then_delete_map, write_sidecar_map,
};
use super::stdio::write_output;
use super::tokens::TokenCheck;
use super::vars::{build_runtime_vars_for_manifest, RuntimeVarArgs, RuntimeVars};
use super::{
    build_runtime_vars, compile_to_content, emit_duplicate_var_warnings, run_variants, BuildPass,
    VariantSelection,
};
use crate::output::{
    eprint_error, resolve_output_base, OutputBase, StdoutOutcome, WriteTarget, PANIC_EXIT,
    TOKEN_BUDGET_EXIT,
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

impl BuildRun {
    pub(super) fn all_variants(&self) -> bool {
        matches!(self.variants, Some(VariantSelection::All))
    }

    pub(super) fn load_vars(&self, args: RuntimeVarArgs, record: bool) -> Result<RuntimeVars> {
        let vars = if self.variants.is_some() {
            super::vars::build_runtime_vars_for_variants(args, record)?
        } else if record {
            build_runtime_vars_for_manifest(args)?
        } else {
            build_runtime_vars(args)?
        };
        emit_duplicate_var_warnings(&vars, self.quiet);
        Ok(vars)
    }
}

pub(super) fn run_build_single(input: PathBuf, args: RuntimeVarArgs, run: &BuildRun) -> Result<()> {
    let entry = (input != Path::new("-")).then_some(input.as_path());
    // Stdin has no project config. Its imports resolve from the current directory.
    let config = entry.map(load_config).transpose()?.flatten();
    let selected = run
        .variants
        .as_ref()
        .map(|selection| selection.resolve(run, config.as_ref()))
        .transpose()?;
    let output_base;
    let variant_dir = match &selected {
        Some(selected) if run.output.is_none() => {
            output_base = resolve_output_base(run.out_dir.as_ref(), &config)?;
            Some(VariantOutputDir::require(
                &output_base,
                selected.len() == 1,
            )?)
        }
        _ => None,
    };
    let target = ManifestTarget::for_single(
        run.manifest.as_deref(),
        config.as_ref(),
        entry,
        run.output.as_deref() == Some("-"),
        run.all_variants(),
    )?;
    let mut lock = LockCheck::load_if_locked(run.locked, target.as_ref())?;
    let mut record = target.map(RunRecord::new);
    let vars = run.load_vars(args, record.is_some())?;
    let mut stdout_closed = false;
    let mut build = |name: &str,
                     vars,
                     variant_base: Option<&OutputBase>,
                     shared_net: Option<Option<&NetRun>>| {
        let disk = lock.as_mut().map(|lock| lock.for_variant(name));
        build_single(
            &input,
            run,
            &config,
            vars,
            SinglePass {
                name,
                variant_base,
                shared_net,
                record: record.as_mut(),
                disk,
                stdout_closed: &mut stdout_closed,
            },
        )
    };
    let verdict = if let Some(selected) = selected {
        run_variants(selected, vars, run, config.as_ref(), |name, vars, net| {
            let base = variant_dir
                .as_ref()
                .map(|dir| variant_output_base(dir, name));
            build(name, vars, base.as_ref(), Some(net)).map(BuildPass::Finished)
        })?
    } else {
        build(DEFAULT_VARIANT, vars, None, None)?
    };
    // Named lock runs still compare the variants that completed.
    let verdict = if let Some(record) = record.filter(|_| {
        !stdout_closed && (run.all_variants() || matches!(verdict, 0 | TOKEN_BUDGET_EXIT))
    }) {
        record.finish_run(lock, verdict, run.quiet)?
    } else {
        verdict
    };
    if verdict != 0 {
        crate::output::exit(verdict);
    }
    Ok(())
}

struct SinglePass<'a> {
    name: &'a str,
    variant_base: Option<&'a OutputBase>,
    shared_net: Option<Option<&'a NetRun>>,
    record: Option<&'a mut RunRecord>,
    disk: Option<&'a mut VariantDisk>,
    stdout_closed: &'a mut bool,
}

fn build_single(
    input: &Path,
    run: &BuildRun,
    config: &Option<ProjectConfig>,
    vars: RuntimeVars,
    pass: SinglePass<'_>,
) -> Result<i32> {
    let stdin = input == Path::new("-");
    let entry = (!stdin).then_some(input);
    let SinglePass {
        name,
        variant_base,
        shared_net,
        record: run_record,
        disk,
        stdout_closed,
    } = pass;
    let manifest = run_record.as_ref().map(|record| &record.target);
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
    if let Some(manifest) = manifest {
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
        variant = variables(&vars, allow)?;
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
    let runtime_vars = vars.vars;
    let compiled = if shared_net.is_some() {
        crate::output::catch_compile(
            input,
            AssertUnwindSafe(|| {
                compile_to_content(input, runtime_vars, run.quiet, opts, net, capture.as_mut())
            }),
        )
    } else {
        Ok(compile_to_content(
            input,
            runtime_vars,
            run.quiet,
            opts,
            net,
            capture.as_mut(),
        ))
    };
    let compiled = compiled.map(|compiled| {
        (|| {
            let record = match (capture, run_record.as_ref()) {
                (Some(capture), Some(run_record)) => {
                    let record = capture.finish(
                        compiled.as_ref().ok(),
                        &run_record.target.base,
                        vars_file,
                    )?;
                    run_record.check_compile(&record)?;
                    Some(record)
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
        // The panic hook reported the failure. Do not publish a manifest.
        return Ok(PANIC_EXIT);
    };
    let (checked, output, record) = compiled?;
    let compiled = checked.compiled;
    let budget = checked.budget;
    let cache_reads = cache_reads?;
    let mut inputs = compile_inputs(entry, &compiled.dependencies, &reads);
    if let (Some(run_record), Some(record)) = (&run_record, &record) {
        let extra_reads = cache_reads.iter().chain(&run.net.tls_roots);
        run_record.target.check_distinct(
            extra_reads.map(PathBuf::as_path),
            "manifest path conflicts with a file this compile reads",
        )?;
        inputs = inputs
            .with_files(record.files().cloned().collect())
            .with_files(run.net.tls_roots.clone());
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
    if disk.is_none() {
        let sidecar_target = output
            .as_ref()
            .filter(|_| sidecar.is_some())
            .map(|target| target.sibling(super::source_map::map_path_for));
        super::readset::guard_collection_outputs(
            &compiled.dependency_dirs,
            &compiled.watch_paths,
            output
                .iter()
                .chain(sidecar_target.iter())
                .chain(manifest.map(|manifest| &manifest.target)),
            Some(crate::output::RootPaths::as_typed(mds::effective_parent(
                input,
            ))),
        )?;
    }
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
    let artifact = Artifacts {
        output,
        content: compiled.content,
        sidecar,
        remove_stale_map: !stdin && (!flags.use_source_map || run.inline),
    };
    match (disk, run_record, record) {
        (disk, Some(run_record), Some(record)) => {
            let (variant, targets) =
                artifact.record(&run_record.target, &record, entry, variant)?;
            run_record
                .target
                .manifest
                .variants
                .insert(name.to_owned(), variant);
            run_record.remember_compile(&record);
            if let Some(disk) = disk {
                for (key, target) in targets {
                    disk.read_output(key, &target);
                }
                if let Err(breach) = budget {
                    let code = super::exit_code(&breach);
                    eprint_error(breach);
                    return Ok(code);
                }
            } else {
                budget?;
                *stdout_closed = !artifact.write_recorded(
                    &run_record.target,
                    &inputs.with_files(cache_reads.clone()),
                    run.quiet,
                )?;
                run_record.protect(
                    reads
                        .into_iter()
                        .chain(cache_reads)
                        .chain(run.net.tls_roots.iter().cloned()),
                );
                run_record.protect(targets.into_iter().map(|(_, target)| target.path));
            }
        }
        (None, None, None) => {
            budget?;
            artifact.write(&inputs.with_files(cache_reads), run.quiet)?;
        }
        _ => return Err(mds::MdsError::Internal.into()),
    }
    Ok(0)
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
        manifest: &ManifestTarget,
        record: &CompileRecord,
        entry: Option<&Path>,
        mut variant: Variant,
    ) -> Result<(Variant, Vec<(String, WriteTarget)>), mds::MdsError> {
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
        Ok((variant, targets))
    }

    fn write_recorded(
        &self,
        manifest: &ManifestTarget,
        inputs: &Inputs,
        quiet: bool,
    ) -> Result<bool> {
        if self.output.is_some() {
            self.write(
                &inputs
                    .clone()
                    .with_files(vec![manifest.target.path.clone()]),
                quiet,
            )?;
            Ok(true)
        } else {
            let outcome = crate::output::write_stdout(self.content.as_bytes());
            let written = matches!(outcome, StdoutOutcome::Written);
            outcome.into_batch_result()?;
            Ok(written)
        }
    }
}
