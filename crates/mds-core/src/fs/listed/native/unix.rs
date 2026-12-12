use super::{invalid_listing, DirEntry, DirEntryKind, Identity, Listing, ListingError, Pin};
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, CWD};
use std::ffi::{CStr, OsStr};
use std::fs::{File, Metadata};
use std::io;
use std::os::fd::BorrowedFd;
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

pub(super) fn enumerate(file: File, _id: Identity, budget: usize) -> Result<Listing, ListingError> {
    enumerate_with_stat(file, budget, |dir, name| {
        fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)
    })
}

fn enumerate_with_stat(
    file: File,
    budget: usize,
    mut stat_entry: impl FnMut(BorrowedFd<'_>, &CStr) -> rustix::io::Result<fs::Stat>,
) -> Result<Listing, ListingError> {
    let io_error = |e: rustix::io::Errno| ListingError::Io(e.into());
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
            return Err(ListingError::Budget(budget));
        }
        let stat = stat_entry(iter.fd().map_err(io_error)?, entry.file_name()).map_err(io_error)?;
        // Use the stat identity. Overlayfs can report a different inode in readdir.
        let id = stat_identity(&stat);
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
    Err(ListingError::Io(invalid_listing()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_uses_stat_identity_when_dirent_inode_differs() {
        let temp = tempfile::tempdir().unwrap();
        let pages = temp.path().join("pages");
        std::fs::create_dir(&pages).unwrap();
        std::fs::write(pages.join("page.md"), "listed").unwrap();
        let alternate = temp.path().join("alternate.md");
        std::fs::write(&alternate, "stat target").unwrap();
        let stat =
            |dir: BorrowedFd<'_>, name: &CStr| fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW);
        let (file, _) = open_directory(&pages).unwrap();
        let Ok(control) = enumerate_with_stat(file, 1, stat) else {
            panic!("the original listing must succeed");
        };
        let alternate = fs::statat(CWD, alternate, AtFlags::SYMLINK_NOFOLLOW).unwrap();
        let id = stat_identity(&alternate);
        assert_ne!(control[0].1.unwrap().id.1, id.1);

        let (file, _) = open_directory(&pages).unwrap();
        let Ok(listing) = enumerate_with_stat(file, 1, |_, _| Ok(alternate)) else {
            panic!("the listing must accept the no-follow stat identity");
        };
        assert_eq!(
            listing,
            [(
                DirEntry::new("page.md", DirEntryKind::File),
                Some(Pin {
                    id,
                    kind: DirEntryKind::File
                })
            )]
        );
    }
}
