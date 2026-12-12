use super::{
    invalid_listing, read_error, too_many_entries, DirEntry, DirEntryKind, Identity, Listing, Pin,
};
use crate::MdsError;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, CWD};
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub(in crate::fs) fn file_identity(_file: &File, metadata: &Metadata) -> io::Result<Identity> {
    Ok(crate::fs::lookup_file_id(metadata, Path::new("")))
}

const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

pub(super) fn open_directory(path: &Path) -> io::Result<(File, Identity)> {
    directory_identity(fs::openat(CWD, path, DIRECTORY_FLAGS, Mode::empty())?)
}

pub(super) fn open_canonical_directory(path: &Path) -> io::Result<(File, Identity)> {
    use std::path::Component;

    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return Err(invalid_listing());
    }
    let mut fd = fs::openat(CWD, "/", DIRECTORY_FLAGS, Mode::empty())?;
    // Do not let a changed ancestor redirect the canonical path after lookup.
    for component in components {
        let Component::Normal(name) = component else {
            return Err(invalid_listing());
        };
        fd = fs::openat(&fd, name, DIRECTORY_FLAGS, Mode::empty())?;
    }
    directory_identity(fd)
}

fn directory_identity(fd: rustix::fd::OwnedFd) -> io::Result<(File, Identity)> {
    let file = File::from(fd);
    let id = file_identity(&file, &file.metadata()?)?;
    Ok((file, id))
}

pub(super) fn enumerate(
    file: File,
    _id: Identity,
    budget: usize,
    display: &str,
) -> Result<Listing, MdsError> {
    let io_error = |e: rustix::io::Errno| read_error(display, e.into());
    let mut iter = Dir::new(file).map_err(io_error)?;
    let mut result = Vec::new();
    // The only entries not counted are the two operating system dot entries.
    for _ in 0..budget + 3 {
        let Some(entry) = iter.read().transpose().map_err(io_error)? else {
            return Ok(result);
        };
        let name = entry.file_name().to_bytes();
        if matches!(name, b"." | b"..") {
            continue;
        }
        if result.len() == budget {
            return Err(too_many_entries(display, budget));
        }
        let stat = fs::statat(
            iter.fd().map_err(io_error)?,
            entry.file_name(),
            AtFlags::SYMLINK_NOFOLLOW,
        )
        .map_err(io_error)?;
        let id = stat_identity(&stat);
        if id.1 != entry.ino() {
            return Err(read_error(display, invalid_listing()));
        }
        let kind = match FileType::from_raw_mode(stat.st_mode) {
            FileType::RegularFile => DirEntryKind::File,
            FileType::Directory => DirEntryKind::Directory,
            FileType::Symlink => DirEntryKind::Symlink,
            _ => DirEntryKind::Other,
        };
        let pin = matches!(kind, DirEntryKind::File | DirEntryKind::Directory)
            .then_some(Pin { id, kind });
        result.push((DirEntry::new(OsStr::from_bytes(name), kind), pin));
    }
    Err(read_error(display, invalid_listing()))
}

#[allow(clippy::unnecessary_cast)] // stat fields vary by Unix target.
fn stat_identity(stat: &fs::Stat) -> Identity {
    (stat.st_dev as u64, stat.st_ino as u64)
}

pub(super) fn open_candidate(directory: &File, name: &str, expected: Identity) -> io::Result<File> {
    let stat = fs::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || stat_identity(&stat) != expected
    {
        return Err(invalid_listing());
    }
    Ok(File::from(fs::openat(
        directory,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?))
}
