//! Compare compiled variants or revision trees. Write no build files.

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mds::{FileSystem, MdsError, NativeFs};
use miette::Result;

use crate::build::{
    build_runtime_vars_for_variants, check_relative_key, compile_pinned_to_content,
    compile_virtual_to_content, emit_duplicate_var_warnings, ensure_existing_mds_file, exit_code,
    load_config, named_variant, parse_config, readset, CompileOutput, NetFlags, NetRun,
    RuntimeVarArgs, RuntimeVars,
};
use crate::git::{validate_revision, GitRunner, RevisionFiles, GIT_PHASE_BOUND};
use crate::output::{
    catch_compile, diff_label, eprint_error, higher_ranked_exit_code, reject_forbidden_output_path,
    reject_non_utf8_output_path, render_unified_diff_labeled, safe_path, write_stdout, Panicked,
    DIFFERENCE_EXIT, PANIC_EXIT,
};

type Compared = [Result<String, i32>; 2];

pub(crate) enum DiffSides {
    Variants([String; 2]),
    Revisions([String; 2]),
}

pub(crate) struct DiffArgs {
    pub(crate) entry: PathBuf,
    pub(crate) sides: DiffSides,
    pub(crate) vars: RuntimeVarArgs,
    pub(crate) from_cache: Vec<String>,
    pub(crate) cache_dir: Option<PathBuf>,
    pub(crate) quiet: bool,
}

pub(crate) fn run_diff(args: DiffArgs) -> Result<i32> {
    let DiffArgs {
        entry,
        sides,
        vars,
        from_cache,
        cache_dir,
        quiet,
    } = args;
    if entry == Path::new("-") {
        return Err(file_required().into());
    }
    let net_flags = NetFlags {
        allow: from_cache,
        cache: true,
        offline: true,
        cache_dir,
        ..NetFlags::default()
    };
    let (names, compiled) = match sides {
        DiffSides::Variants(names) => {
            let compiled = compare_variants(&entry, &names, vars, &net_flags, quiet)?;
            (names, compiled)
        }
        DiffSides::Revisions(revs) => {
            let compiled = compare_revisions(&entry, &revs, vars, &net_flags, quiet)?;
            (revs, compiled)
        }
    };
    let (old, new) = match compiled {
        [Ok(old), Ok(new)] => (old, new),
        [Err(a), Err(b)] => return Ok(higher_ranked_exit_code(a, b)),
        [Err(code), _] | [_, Err(code)] => return Ok(code),
    };
    if old == new {
        if !quiet {
            crate::output::ewriteln!("No differences: {}", safe_path(&entry));
        }
        return Ok(0);
    }

    let [old_label, new_label] = names.map(|name| diff_label(&entry, &name));
    let rendered = render_unified_diff_labeled(&old, &new, &old_label, &new_label);
    write_stdout(rendered.as_bytes()).into_batch_result()?;
    if !quiet {
        crate::output::ewriteln!("Differences: {}", safe_path(&entry));
    }
    Ok(DIFFERENCE_EXIT)
}

fn file_required() -> MdsError {
    MdsError::invalid_options("diff requires a file entry")
}

fn compare_variants(
    entry: &Path,
    [old, new]: &[String; 2],
    vars: RuntimeVarArgs,
    net_flags: &NetFlags,
    quiet: bool,
) -> Result<Compared> {
    ensure_existing_mds_file(entry)?;
    if !entry.is_file() {
        return Err(file_required().into());
    }
    let config = load_config(entry)?;
    let (_, old) = named_variant(config.as_ref(), old)?;
    let (_, new) = named_variant(config.as_ref(), new)?;
    let vars = build_runtime_vars_for_variants(vars, false)?;
    emit_duplicate_var_warnings(&vars, quiet);
    let variants = [vars.with_variant(&old.vars)?, vars.with_variant(&new.vars)?];
    let net = NetRun::from_flags(net_flags, config.as_ref(), true, true)?;
    Ok(variants.map(|vars| compile_variant(entry, vars, quiet, net.as_ref())))
}

fn compare_revisions(
    entry: &Path,
    [old, new]: &[String; 2],
    vars: RuntimeVarArgs,
    net_flags: &NetFlags,
    quiet: bool,
) -> Result<Compared> {
    let revisions = [validate_revision(old)?, validate_revision(new)?];
    let (dir, absolute) = revision_location(entry)?;
    let vars = build_runtime_vars_for_variants(vars, false)?;
    emit_duplicate_var_warnings(&vars, quiet);
    let trees = GitRunner::new("git", GIT_PHASE_BOUND).read_revisions(&dir, revisions)?;
    let key = revision_entry_key(entry, &absolute, &trees.root)?;
    let [left, right] = trees.files;
    let left_net = revision_net(&left, &key, old, net_flags)?;
    let right_net = revision_net(&right, &key, new, net_flags)?;
    Ok([
        compile_revision(
            entry,
            left,
            &key,
            vars.vars.clone(),
            quiet,
            left_net.as_ref(),
        ),
        compile_revision(entry, right, &key, vars.vars, quiet, right_net.as_ref()),
    ])
}

/// Use an existing directory to find the repository, not to open the entry.
fn revision_location(entry: &Path) -> Result<(PathBuf, PathBuf), MdsError> {
    reject_forbidden_output_path("path", entry.as_os_str())?;
    let text = reject_non_utf8_output_path("path", entry.as_os_str())?;
    if matches!(
        text.rsplit(std::path::is_separator).next(),
        Some("" | "." | "..")
    ) || entry.file_name().is_none()
    {
        return Err(file_required());
    }
    if entry.extension() != Some(std::ffi::OsStr::new("mds")) {
        return Err(MdsError::not_mds_file(safe_path(entry)));
    }
    let no_dir = || MdsError::Io {
        message: format!("cannot determine Git directory for {}", safe_path(entry)),
    };
    let absolute = std::path::absolute(entry).map_err(|_| no_dir())?;
    for ancestor in absolute.ancestors().skip(1).take(mds::MAX_TRAVERSAL_DEPTH) {
        match ancestor.canonicalize() {
            Ok(dir) if dir.is_dir() => return Ok((dir, absolute)),
            Ok(_) => continue,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                continue
            }
            Err(_) => return Err(no_dir()),
        }
    }
    Err(no_dir())
}

fn revision_entry_key(entry: &Path, absolute: &Path, root: &Path) -> Result<String, MdsError> {
    let outside = || MdsError::Io {
        message: format!("diff entry is not a Git tree path: {}", safe_path(entry)),
    };
    let root = root.canonicalize().map_err(|_| outside())?;
    // Find the root as the entry names it. Keep the suffix from the typed path.
    // A directory link below the root must not change a key in the revision.
    let typed_root = absolute
        .ancestors()
        .skip(1)
        .take(mds::MAX_TRAVERSAL_DEPTH)
        .filter(|dir| dir.canonicalize().is_ok_and(|dir| dir == root))
        .last()
        .ok_or_else(outside)?;
    let relative = absolute.strip_prefix(typed_root).map_err(|_| outside())?;
    let mut components = Vec::new();
    for component in relative.components() {
        match component {
            std::path::Component::Normal(name) => {
                components.push(name.to_str().ok_or_else(outside)?)
            }
            std::path::Component::ParentDir => {
                components.pop().ok_or_else(outside)?;
            }
            _ => return Err(outside()),
        }
    }
    let key = components.join("/");
    check_relative_key(&key).map_err(|_| outside())?;
    Ok(key)
}

fn revision_net(
    files: &RevisionFiles,
    entry_key: &str,
    rev: &str,
    flags: &NetFlags,
) -> Result<Option<NetRun>> {
    let mut key = entry_key;
    for _ in 0..mds::MAX_TRAVERSAL_DEPTH {
        let parent = key.rsplit_once('/').map_or("", |(parent, _)| parent);
        let candidate = if parent.is_empty() {
            "mds.json".to_owned()
        } else {
            format!("{parent}/mds.json")
        };
        match files.read(&candidate) {
            Ok(text) => {
                let shown = diff_label(Path::new(&candidate), rev);
                let config = parse_config(text.as_bytes(), &shown)?;
                let network = config.network.as_ref().map(|section| (section, shown));
                return Ok(NetRun::from_network_config(flags, network, true, true)?);
            }
            Err(MdsError::ModuleNotFound { .. }) => {}
            Err(error) => return Err(error.into()),
        }
        if parent.is_empty() {
            break;
        }
        key = parent;
    }
    Ok(NetRun::from_network_config(flags, None, true, true)?)
}

fn compile_variant(
    entry: &Path,
    vars: RuntimeVars,
    quiet: bool,
    net: Option<&NetRun>,
) -> Result<String, i32> {
    let reads = match readset::walk_read_set(NativeFs::new(), entry, vars.vars.as_ref(), None) {
        Ok((reads, Ok(()))) => Arc::new(reads),
        Ok((_, Err(error))) => return finish_compile(net, Ok(Err(error.into()))),
        Err(panicked) => return finish_compile(net, Err(panicked)),
    };
    crate::output::pause_after_admission();
    let fs = || Ok(NativeFs::new().with_read_admission(Arc::clone(&reads)));
    let compiled = catch_compile(
        entry,
        AssertUnwindSafe(|| {
            compile_pinned_to_content(
                fs,
                entry,
                vars.vars,
                quiet,
                mds::CompileOptions::default(),
                net,
                None,
            )
        }),
    );
    finish_compile(net, compiled)
}

fn compile_revision(
    entry: &Path,
    files: RevisionFiles,
    key: &str,
    vars: Option<HashMap<String, mds::Value>>,
    quiet: bool,
    net: Option<&NetRun>,
) -> Result<String, i32> {
    let compiled = catch_compile(
        entry,
        AssertUnwindSafe(|| compile_virtual_to_content(files, key, vars, quiet, net)),
    );
    finish_compile(net, compiled)
}

fn finish_compile(
    net: Option<&NetRun>,
    compiled: Result<Result<CompileOutput>, Panicked>,
) -> Result<String, i32> {
    NetRun::finish_cache_compile(net, compiled.as_ref(), |_| &Ok(()));
    // Reset the per-compile read count even if the compile fails.
    let cache_reads = NetRun::take_cache_reads(net);
    let output = compiled.map_err(|Panicked| PANIC_EXIT)?;
    output
        .and_then(|output| {
            cache_reads?;
            Ok(output.content)
        })
        .map_err(|error| {
            let code = exit_code(&error);
            eprint_error(error);
            code
        })
}
