//! Compare two compiled variants without creating build artifacts.

use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};

use mds::MdsError;
use miette::Result;

use crate::build::{
    build_runtime_vars_for_variants, compile_to_content, emit_duplicate_var_warnings,
    ensure_existing_mds_file, exit_code, load_config, named_variant, NetFlags, NetRun,
    RuntimeVarArgs, RuntimeVars,
};
use crate::output::{
    catch_compile, eprint_error, higher_ranked_exit_code, render_unified_diff_labeled, safe_path,
    variant_diff_label, write_stdout, Panicked, DIFFERENCE_EXIT, PANIC_EXIT,
};

pub(crate) struct DiffArgs {
    pub(crate) entry: PathBuf,
    pub(crate) variants: [String; 2],
    pub(crate) vars: RuntimeVarArgs,
    pub(crate) from_cache: Vec<String>,
    pub(crate) cache_dir: Option<PathBuf>,
    pub(crate) quiet: bool,
}

pub(crate) fn run_diff(args: DiffArgs) -> Result<i32> {
    let DiffArgs {
        entry,
        variants: [old, new],
        vars,
        from_cache,
        cache_dir,
        quiet,
    } = args;
    let file_required = || MdsError::invalid_options("diff requires a file entry");
    if entry == Path::new("-") {
        return Err(file_required().into());
    }
    ensure_existing_mds_file(&entry)?;
    if !entry.is_file() {
        return Err(file_required().into());
    }

    let config = load_config(&entry)?;
    let (old_name, old) = named_variant(config.as_ref(), &old)?;
    let (new_name, new) = named_variant(config.as_ref(), &new)?;
    let vars = build_runtime_vars_for_variants(vars, false)?;
    emit_duplicate_var_warnings(&vars, quiet);
    let variants = [vars.with_variant(&old.vars)?, vars.with_variant(&new.vars)?];
    let net = NetRun::from_flags(
        &NetFlags {
            allow: from_cache,
            cache: true,
            offline: true,
            cache_dir,
            ..NetFlags::default()
        },
        config.as_ref(),
        true,
        true,
    )?;

    let mut verdict = 0;
    let [old, new] = variants.map(|vars: RuntimeVars| {
        let net = net.as_ref();
        let compiled = catch_compile(
            &entry,
            AssertUnwindSafe(|| {
                compile_to_content(
                    &entry,
                    vars.vars,
                    quiet,
                    mds::CompileOptions::default(),
                    net,
                    None,
                )
            }),
        );
        NetRun::finish_cache_compile(net, compiled.as_ref(), |_| &Ok(()));
        // Reset the per-compile read count even when a compile fails.
        let cache_reads = NetRun::take_cache_reads(net);
        let compiled = compiled.map(|result| {
            let output = result?;
            cache_reads?;
            Ok(output.content)
        });
        let code = match compiled {
            Ok(Ok(content)) => return Some(content),
            Ok(Err(err)) => {
                let code = exit_code(&err);
                eprint_error(err);
                code
            }
            Err(Panicked) => PANIC_EXIT,
        };
        verdict = higher_ranked_exit_code(verdict, code);
        None
    });
    let (Some(old), Some(new)) = (old, new) else {
        return Ok(verdict);
    };
    if old == new {
        if !quiet {
            crate::output::ewriteln!("No differences: {}", safe_path(&entry));
        }
        return Ok(0);
    }

    let old_label = variant_diff_label(&entry, old_name);
    let new_label = variant_diff_label(&entry, new_name);
    let rendered = render_unified_diff_labeled(&old, &new, &old_label, &new_label);
    write_stdout(rendered.as_bytes()).into_batch_result()?;
    if !quiet {
        crate::output::ewriteln!("Differences: {}", safe_path(&entry));
    }
    Ok(DIFFERENCE_EXIT)
}
