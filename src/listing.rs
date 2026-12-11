//! Reading one folder the way a scan needs it: every entry with its size, the
//! space it takes on disk and the number that identifies the file, in one
//! call to Windows per sixty-four kilobytes of names.

use std::{
    io,
    os::windows::ffi::OsStrExt,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_NO_MORE_FILES, HANDLE},
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO,
            FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, FILE_STANDARD_INFO, FileIdBothDirectoryInfo, FileStandardInfo,
            GetCompressedFileSizeW, GetFileInformationByHandleEx, INVALID_FILE_SIZE, OPEN_EXISTING,
        },
    },
    core::PCWSTR,
};

/// Set in the tag of a reparse point that stands for another file or folder:
/// a symlink, a junction or a mounted volume.
pub(crate) const NAME_SURROGATE: u32 = 0x2000_0000;
/// The attributes of a file that is not here: offline, or kept in the cloud
/// and fetched when it is opened or read. Reading one would download it.
pub const NOT_ON_THIS_DISK: u32 = 0x1000 | 0x0004_0000 | 0x0040_0000;
/// Between 1601, where Windows starts counting, and 1970, in units of 100 ns.
const TO_UNIX_EPOCH: i64 = 116_444_736_000_000_000;
const BUFFER_BYTES: usize = 64 * 1024;

pub struct Item {
    pub name: Arc<str>,
    pub is_dir: bool,
    pub size: u64,
    /// The space the file takes on disk. Less than `size` when it is
    /// compressed, sparse or not downloaded, more when it ends mid-cluster.
    pub allocated: u64,
    pub modified: Option<SystemTime>,
    /// The same for every hard link to one file. Zero when the file system
    /// has no such number.
    pub id: u64,
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// The path as Windows takes it. One longer than the old limit needs the
/// prefix that turns the limit off.
pub(crate) fn wide(path: &Path) -> Vec<u16> {
    let raw: Vec<u16> = path.as_os_str().encode_wide().collect();
    let slash = b'\\' as u16;
    let verbatim = raw.starts_with(&[slash, slash, b'?' as u16, slash]);
    let mut wide: Vec<u16> = if raw.len() < 240 || verbatim {
        raw
    } else if raw.starts_with(&[slash, slash]) {
        r"\\?\UNC\"
            .encode_utf16()
            .chain(raw[2..].iter().copied())
            .collect()
    } else {
        r"\\?\".encode_utf16().chain(raw).collect()
    };
    wide.push(0);
    wide
}

pub(crate) fn time(ticks: i64) -> Option<SystemTime> {
    let since = ticks.checked_sub(TO_UNIX_EPOCH)?;
    (since >= 0).then(|| SystemTime::UNIX_EPOCH + Duration::from_nanos(since as u64 * 100))
}

/// Calls `each` with every file and folder directly inside `path`. Symlinks,
/// junctions and mounted volumes are left out: what they point at is counted
/// where it really is.
pub fn list(path: &Path, mut each: impl FnMut(Item)) -> io::Result<()> {
    let name = wide(path);
    let handle = Handle(unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }?);

    // Of u64, so that the records in it are aligned.
    let mut buffer = vec![0u64; BUFFER_BYTES / 8];
    loop {
        let filled = unsafe {
            GetFileInformationByHandleEx(
                handle.0,
                FileIdBothDirectoryInfo,
                buffer.as_mut_ptr().cast(),
                BUFFER_BYTES as u32,
            )
        };
        if let Err(error) = filled {
            if error.code() == ERROR_NO_MORE_FILES.to_hresult() {
                return Ok(());
            }
            return Err(error.into());
        }

        let mut offset = 0usize;
        loop {
            // The records sit inside `buffer`, each at the offset the one
            // before it gives, and each followed by its name.
            let (record, name) = unsafe {
                let at = buffer
                    .as_ptr()
                    .cast::<u8>()
                    .add(offset)
                    .cast::<FILE_ID_BOTH_DIR_INFO>();
                let record = &*at;
                let name = std::slice::from_raw_parts(
                    std::ptr::addr_of!((*at).FileName).cast::<u16>(),
                    record.FileNameLength as usize / 2,
                );
                (record, name)
            };
            let dots = name.iter().all(|&unit| unit == b'.' as u16) && name.len() <= 2;
            let surrogate = record.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                && (record.EaSize & NAME_SURROGATE != 0 || record.EaSize == 0);
            if !dots && !surrogate {
                let is_dir = record.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
                each(Item {
                    name: String::from_utf16_lossy(name).into(),
                    is_dir,
                    size: if is_dir {
                        0
                    } else {
                        record.EndOfFile.max(0) as u64
                    },
                    allocated: if is_dir {
                        0
                    } else {
                        record.AllocationSize.max(0) as u64
                    },
                    modified: time(record.LastWriteTime),
                    id: record.FileId as u64,
                });
            }
            if record.NextEntryOffset == 0 {
                break;
            }
            offset += record.NextEntryOffset as usize;
        }
    }
}

/// The space one file takes on disk, as a listing of its folder gives it.
pub fn allocated(path: &Path) -> Option<u64> {
    let name = wide(path);
    // Asked of the file itself, the answer counts whole clusters, as the
    // listing does. A file that cannot be opened is asked about by name,
    // which leaves out the part of its last cluster that it does not fill.
    let opened = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    };
    if let Ok(handle) = opened {
        let mut info = FILE_STANDARD_INFO::default();
        let asked = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileStandardInfo,
                (&raw mut info).cast(),
                size_of::<FILE_STANDARD_INFO>() as u32,
            )
        };
        unsafe {
            let _ = CloseHandle(handle);
        }
        if asked.is_ok() {
            return Some(info.AllocationSize.max(0) as u64);
        }
    }
    let mut high = 0u32;
    let low = unsafe { GetCompressedFileSizeW(PCWSTR(name.as_ptr()), Some(&mut high)) };
    if low == INVALID_FILE_SIZE && io::Error::last_os_error().raw_os_error() != Some(0) {
        return None;
    }
    Some(u64::from(high) << 32 | u64::from(low))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn lists_what_is_inside_and_tells_links_apart() {
        let dir = std::env::temp_dir().join(format!("estiba-listing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("inner")).unwrap();
        fs::write(dir.join("one.bin"), vec![1u8; 9000]).unwrap();
        fs::write(dir.join("other.bin"), vec![1u8; 10]).unwrap();
        let linked = fs::hard_link(dir.join("one.bin"), dir.join("again.bin")).is_ok();

        let mut items = Vec::new();
        list(&dir, |item| items.push(item)).unwrap();
        let on_disk = allocated(&dir.join("one.bin"));
        fs::remove_dir_all(&dir).unwrap();

        items.sort_by(|a, b| a.name.cmp(&b.name));
        let named = |name: &str| items.iter().find(|item| &*item.name == name).unwrap();
        assert_eq!(items.len(), if linked { 4 } else { 3 });
        assert!(named("inner").is_dir);
        let one = named("one.bin");
        assert_eq!(one.size, 9000);
        assert!(one.allocated >= 9000);
        assert!(on_disk.is_some_and(|bytes| bytes >= 9000));
        assert!(one.modified.is_some());
        if linked && one.id != 0 {
            assert_eq!(named("again.bin").id, one.id);
            assert_ne!(named("other.bin").id, one.id);
        }
    }

    #[test]
    fn a_folder_that_is_not_there_is_an_error() {
        let missing = std::env::temp_dir().join("estiba-listing-missing-folder");
        assert!(list(&missing, |_| {}).is_err());
    }

    #[test]
    fn long_paths_get_the_prefix() {
        let short = wide(Path::new(r"C:\short"));
        assert_eq!(String::from_utf16_lossy(&short), "C:\\short\0");
        let deep = format!(r"C:\{}", "a".repeat(300));
        assert!(String::from_utf16_lossy(&wide(Path::new(&deep))).starts_with(r"\\?\C:\a"));
        let share = format!(r"\\server\share\{}", "a".repeat(300));
        assert!(
            String::from_utf16_lossy(&wide(Path::new(&share))).starts_with(r"\\?\UNC\server\share")
        );
    }
}
