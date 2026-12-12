use super::{invalid_listing, DirEntry, DirEntryKind, Identity, Listing, ListingError, Pin};
use std::ffi::OsString;
use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::mem::{offset_of, size_of, size_of_val};
use std::os::windows::{
    ffi::{OsStrExt, OsStringExt},
    fs::OpenOptionsExt,
    io::{AsRawHandle, FromRawHandle},
};
use std::path::Path;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    NtOpenFile, FILE_NON_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
};
use windows_sys::Win32::Foundation::{RtlNtStatusToDosError, ERROR_NO_MORE_FILES, UNICODE_STRING};
use windows_sys::Win32::Storage::FileSystem::{
    FileIdBothDirectoryInfo, GetFileInformationByHandle, GetFileInformationByHandleEx, GetFileType,
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_ID_BOTH_DIR_INFO, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK, SYNCHRONIZE,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

pub(in crate::fs) fn file_identity(file: &File, _metadata: &Metadata) -> io::Result<Identity> {
    let handle = file.as_raw_handle();
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns a live handle; info is a writable output of the required size.
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let id = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    // SAFETY: file keeps the handle live during the type query.
    if id == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || unsafe { GetFileType(handle) } != FILE_TYPE_DISK
    {
        return Err(invalid_listing());
    }
    Ok((u64::from(info.dwVolumeSerialNumber), id))
}

pub(super) fn open_directory(path: &Path) -> io::Result<(File, Identity)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() {
        return Err(invalid_listing());
    }
    let id = file_identity(&file, &metadata)?;
    Ok((file, id))
}

pub(super) fn open_canonical_directory(path: &Path) -> io::Result<(File, Identity)> {
    let (file, id) = open_directory(path)?;
    let metadata = file.metadata()?;
    if !crate::fs::opened_file_matches(&file, &metadata, &path.to_owned(), "directory")
        .map_err(|_| invalid_listing())?
    {
        return Err(invalid_listing());
    }
    Ok((file, id))
}

pub(super) fn enumerate(file: File, id: Identity, budget: usize) -> Result<Listing, ListingError> {
    // The API requires a buffer aligned for its 64-bit fields. Zero it before
    // each batch because this API does not report the number of bytes written.
    let mut storage = [0_u64; 1024];
    let mut tail: &[u8] = &[];
    let mut result = Vec::new();
    for _ in 0..budget + 3 {
        if tail.is_empty() {
            storage.fill(0);
            // SAFETY: file owns the handle. The buffer is aligned and writable
            // for the stated size. No slice into it is live during the call.
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    file.as_raw_handle(),
                    FileIdBothDirectoryInfo,
                    storage.as_mut_ptr().cast(),
                    size_of_val(&storage) as u32,
                )
            };
            if ok == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    return Ok(result);
                }
                return Err(ListingError::Io(error));
            }
            // SAFETY: each byte in storage is initialized, and tail borrows it
            // until the batch ends. The slice covers only this allocation.
            tail = unsafe {
                std::slice::from_raw_parts(storage.as_ptr().cast(), size_of_val(&storage))
            };
        }
        let (name, kind, file_id, rest) =
            decode_entry(tail).ok_or_else(|| ListingError::Io(invalid_listing()))?;
        tail = rest;
        if name == "." || name == ".." {
            continue;
        }
        if result.len() == budget {
            return Err(ListingError::Budget(budget));
        }
        let pin = if matches!(kind, DirEntryKind::File | DirEntryKind::Directory) {
            if file_id == 0 {
                return Err(ListingError::Io(invalid_listing()));
            }
            Some(Pin {
                id: (id.0, file_id),
                kind,
            })
        } else {
            None
        };
        result.push((DirEntry::new(name, kind), pin));
    }
    Err(ListingError::Io(invalid_listing()))
}

fn decode_entry(bytes: &[u8]) -> Option<(OsString, DirEntryKind, u64, &[u8])> {
    type Entry = FILE_ID_BOTH_DIR_INFO;
    let next = u32::from_le_bytes(field(bytes, offset_of!(Entry, NextEntryOffset))?) as usize;
    let start = offset_of!(Entry, FileName);
    let length = u32::from_le_bytes(field(bytes, offset_of!(Entry, FileNameLength))?) as usize;
    let end = start.checked_add(length)?;
    if length == 0 || !length.is_multiple_of(2) || next != 0 && (next < end || next >= bytes.len())
    {
        return None;
    }
    let name: Vec<u16> = bytes
        .get(start..end)?
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .collect();
    if name.contains(&0) {
        return None;
    }
    let attrs = u32::from_le_bytes(field(bytes, offset_of!(Entry, FileAttributes))?);
    let kind = if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        DirEntryKind::Symlink
    } else if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
        DirEntryKind::Directory
    } else if attrs & FILE_ATTRIBUTE_DEVICE != 0 {
        DirEntryKind::Other
    } else {
        DirEntryKind::File
    };
    let id = u64::from_le_bytes(field(bytes, offset_of!(Entry, FileId))?);
    Some((
        OsString::from_wide(&name),
        kind,
        id,
        if next == 0 { &[] } else { bytes.get(next..)? },
    ))
}

fn field<const N: usize>(bytes: &[u8], offset: usize) -> Option<[u8; N]> {
    bytes.get(offset..offset + N)?.try_into().ok()
}

pub(super) fn open_candidate(
    directory: &File,
    name: &str,
    _expected: Identity,
) -> io::Result<File> {
    // Win32 path opens cannot take a parent handle. This NT open takes the
    // exact single name and a verified directory as RootDirectory.
    let mut wide: Vec<u16> = std::ffi::OsStr::new(name).encode_wide().collect();
    let length = u16::try_from(size_of_val(wide.as_slice())).map_err(|_| invalid_listing())?;
    let mut name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: wide.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: directory.as_raw_handle(),
        ObjectName: &mut name,
        ..OBJECT_ATTRIBUTES::default()
    };
    let mut status = IO_STATUS_BLOCK::default();
    let mut opened = std::ptr::null_mut();
    // SAFETY: all pointers refer to live inputs or writable outputs of the
    // required types. directory and the counted UTF-16 name outlive the call.
    let result = unsafe {
        NtOpenFile(
            &mut opened,
            FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attributes,
            &mut status,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
        )
    };
    if result < 0 {
        // SAFETY: this conversion takes a status value and dereferences no pointers.
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(result) } as i32,
        ));
    }
    if opened.is_null() {
        return Err(invalid_listing());
    }
    // SAFETY: a successful NtOpenFile transfers ownership of this live handle.
    Ok(unsafe { File::from_raw_handle(opened) })
}

#[cfg(test)]
mod tests {
    use super::*;

    type Entry = FILE_ID_BOTH_DIR_INFO;
    const STRIDE: usize = size_of::<Entry>();
    const NAME: usize = offset_of!(Entry, FileName);
    const LENGTH: usize = offset_of!(Entry, FileNameLength);
    const NEXT: usize = offset_of!(Entry, NextEntryOffset);

    fn put<const N: usize>(bytes: &mut [u8], offset: usize, value: [u8; N]) {
        bytes[offset..offset + N].copy_from_slice(&value);
    }

    fn record(name: u16, id: u64, attrs: u32, next: u32) -> [u8; STRIDE] {
        let mut bytes = [0; STRIDE];
        put(&mut bytes, NAME, name.to_le_bytes());
        put(&mut bytes, LENGTH, 2_u32.to_le_bytes());
        put(&mut bytes, NEXT, next.to_le_bytes());
        put(&mut bytes, offset_of!(Entry, FileId), id.to_le_bytes());
        put(
            &mut bytes,
            offset_of!(Entry, FileAttributes),
            attrs.to_le_bytes(),
        );
        bytes
    }

    #[test]
    fn decode_entry_accepts_two_records_and_refuses_invalid_fields() {
        let valid = [
            record(u16::from(b'a'), 11, 0, STRIDE as u32),
            record(u16::from(b'b'), 22, FILE_ATTRIBUTE_DIRECTORY, 0),
        ]
        .concat();
        let (name, kind, id, rest) = decode_entry(&valid).unwrap();
        assert_eq!((name, kind, id), ("a".into(), DirEntryKind::File, 11));
        assert_eq!(rest, &valid[STRIDE..]);
        let (name, kind, id, rest) = decode_entry(rest).unwrap();
        assert_eq!((name, kind, id), ("b".into(), DirEntryKind::Directory, 22));
        assert!(rest.is_empty());

        // Change one field of the same valid record for each case.
        for (label, offset, value) in [
            ("zero name length", LENGTH, 0),
            ("odd name length", LENGTH, 3),
            ("next offset inside name", NEXT, NAME as u32 + 1),
            ("next offset at buffer end", NEXT, valid.len() as u32),
            ("next offset past buffer", NEXT, valid.len() as u32 + 8),
        ] {
            let mut bytes = valid.clone();
            put(&mut bytes, offset, value.to_le_bytes());
            assert!(decode_entry(&bytes).is_none(), "{label}");
        }
        let mut bytes = valid;
        put(&mut bytes, NAME, 0_u16.to_le_bytes());
        assert!(decode_entry(&bytes).is_none(), "embedded NUL");
    }
}
