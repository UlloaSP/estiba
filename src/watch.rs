//! Hearing from Windows when a folder's contents change.
//!
//! One watcher listens to a whole drive from its root and keeps what happens
//! in the folders it was told about. An open handle on a folder would stop
//! other programs renaming the folders above it; one on the root stops
//! nothing.

use std::{
    ffi::c_void,
    future::poll_fn,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Poll, Waker},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY,
            FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
            FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW, OPEN_EXISTING, ReadDirectoryChangesW,
        },
        System::IO::CancelIoEx,
    },
    core::PCWSTR,
};

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_CDROM: u32 = 5;
/// What Windows says happened to a name: it is gone, or it was the old name
/// of something renamed.
const REMOVED: usize = 2;
const RENAMED_FROM: usize = 4;
/// The most a network drive accepts.
const BUFFER_BYTES: usize = 64 * 1024;

struct Folder {
    path: PathBuf,
    /// The path below the root, in lower case, as Windows reports changes.
    key: String,
    changed: bool,
}

#[derive(Default)]
struct State {
    folders: Vec<Folder>,
    waker: Option<Waker>,
}

struct Root(HANDLE);

// A handle is a number that any thread may use.
unsafe impl Send for Root {}
unsafe impl Sync for Root {}

impl Drop for Root {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct Shared {
    root: PathBuf,
    handle: Root,
    state: Mutex<State>,
    stopped: AtomicBool,
}

pub struct Watcher(Arc<Shared>);

/// The side of a watcher that waits for changes.
#[derive(Clone)]
pub struct Changes(Arc<Shared>);

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

impl Watcher {
    /// Starts listening to the drive with this root. `None` for a drive that
    /// can be taken out, which an open handle would keep from being ejected,
    /// and for one that Windows will not report on.
    pub fn new(root: &Path) -> Option<Watcher> {
        let name = wide(root);
        let handle = unsafe {
            if matches!(
                GetDriveTypeW(PCWSTR(name.as_ptr())),
                DRIVE_REMOVABLE | DRIVE_CDROM
            ) {
                return None;
            }
            CreateFileW(
                PCWSTR(name.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
            .ok()?
        };
        let shared = Arc::new(Shared {
            root: root.to_path_buf(),
            handle: Root(handle),
            state: Mutex::default(),
            stopped: AtomicBool::new(false),
        });
        let listener = shared.clone();
        std::thread::Builder::new()
            .name("watch".into())
            .spawn(move || listen(&listener))
            .ok()?;
        Some(Watcher(shared))
    }

    pub fn root(&self) -> &Path {
        &self.0.root
    }

    pub fn changes(&self) -> Changes {
        Changes(self.0.clone())
    }

    /// Says which folders matter. The ones outside this drive are left out.
    pub fn watch(&self, folders: &[PathBuf]) {
        let mut state = self.0.state.lock().unwrap();
        let wanted = folders
            .iter()
            .filter(|folder| folder.starts_with(&self.0.root));
        if wanted
            .clone()
            .eq(state.folders.iter().map(|folder| &folder.path))
        {
            return;
        }
        // A change that nobody has taken in yet stays with its folder.
        let waiting: Vec<PathBuf> = state
            .folders
            .iter()
            .filter(|folder| folder.changed)
            .map(|folder| folder.path.clone())
            .collect();
        state.folders = wanted
            .map(|path| Folder {
                key: key(&self.0.root, path),
                path: path.clone(),
                changed: waiting.contains(path),
            })
            .collect();
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.0.stopped.store(true, Ordering::Relaxed);
        // Ends the wait the listener is in. Between two waits there is none
        // to end, and it stops at the next change on the drive instead.
        unsafe {
            let _ = CancelIoEx(self.0.handle.0, None);
        }
    }
}

impl Changes {
    /// Waits until one of the folders has changed.
    pub async fn wait(&self) {
        poll_fn(|context| {
            let mut state = self.0.state.lock().unwrap();
            if state.folders.iter().any(|folder| folder.changed) {
                Poll::Ready(())
            } else {
                state.waker = Some(context.waker().clone());
                Poll::Pending
            }
        })
        .await;
    }

    /// The folders that changed since the last time this was asked.
    pub fn take(&self) -> Vec<PathBuf> {
        let mut state = self.0.state.lock().unwrap();
        state
            .folders
            .iter_mut()
            .filter_map(|folder| std::mem::take(&mut folder.changed).then(|| folder.path.clone()))
            .collect()
    }
}

fn key(root: &Path, folder: &Path) -> String {
    folder
        .strip_prefix(root)
        .unwrap_or(folder)
        .to_string_lossy()
        .to_lowercase()
}

fn listen(shared: &Shared) {
    // Windows wants the records on a four-byte boundary.
    let mut buffer = vec![0u32; BUFFER_BYTES / 4];
    loop {
        let mut filled = 0u32;
        let read = unsafe {
            ReadDirectoryChangesW(
                shared.handle.0,
                buffer.as_mut_ptr() as *mut c_void,
                BUFFER_BYTES as u32,
                true,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_SIZE
                    | FILE_NOTIFY_CHANGE_LAST_WRITE,
                Some(&mut filled),
                None,
                None,
            )
        };
        if shared.stopped.load(Ordering::Relaxed) || read.is_err() {
            return;
        }
        let bytes =
            unsafe { std::slice::from_raw_parts(buffer.as_ptr() as *const u8, filled as usize) };
        let mut state = shared.state.lock().unwrap();
        if mark(&mut state.folders, bytes)
            && let Some(waker) = state.waker.take()
        {
            waker.wake();
        }
    }
}

/// Marks the folders that the records name something in, and the ones that
/// went away themselves or with a folder above them. Says whether any was
/// marked. No records at all means Windows had more to say than fitted:
/// then every folder may have changed.
fn mark(folders: &mut [Folder], records: &[u8]) -> bool {
    let mut any = false;
    if records.is_empty() {
        for folder in folders.iter_mut() {
            folder.changed = true;
            any = true;
        }
        return any;
    }
    let number = |at: usize| {
        records
            .get(at..at + 4)
            .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize)
    };
    let mut at = 0;
    // Each record: where the next one is, what happened, the length of the
    // name in bytes, and the name.
    while let (Some(next), Some(action), Some(length)) =
        (number(at), number(at + 4), number(at + 8))
    {
        let Some(name) = records.get(at + 12..at + 12 + length) else {
            break;
        };
        let name: Vec<u16> = name
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect();
        let name = String::from_utf16_lossy(&name).to_lowercase();
        let parent = name.rsplit_once('\\').map_or("", |(parent, _)| parent);
        let gone = matches!(action, REMOVED | RENAMED_FROM);
        for folder in folders.iter_mut() {
            let below = folder
                .key
                .strip_prefix(name.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'));
            if folder.key == parent || (gone && below) {
                folder.changed = true;
                any = true;
            }
        }
        if next == 0 {
            break;
        }
        at += next;
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDED: usize = 1;

    fn record(name: &str, action: usize, last: bool) -> Vec<u8> {
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let length = (12 + name.len()).next_multiple_of(4);
        let mut bytes = Vec::new();
        bytes.extend((if last { 0 } else { length as u32 }).to_le_bytes());
        bytes.extend((action as u32).to_le_bytes());
        bytes.extend((name.len() as u32).to_le_bytes());
        bytes.extend(name);
        bytes.resize(length, 0);
        bytes
    }

    fn folders(root: &Path, paths: &[&str]) -> Vec<Folder> {
        paths
            .iter()
            .map(|path| Folder {
                path: PathBuf::from(path),
                key: key(root, Path::new(path)),
                changed: false,
            })
            .collect()
    }

    #[test]
    fn a_change_marks_the_folder_it_is_in() {
        let root = Path::new(r"C:\");
        let mut watched = folders(root, &[r"C:\", r"C:\Quay\Hold", r"C:\Quay"]);
        let mut records = record(r"quay\HOLD\crate.txt", ADDED, false);
        records.extend(record(r"quay\hold\deep\far.txt", ADDED, true));
        assert!(mark(&mut watched, &records));
        let changed: Vec<bool> = watched.iter().map(|folder| folder.changed).collect();
        assert_eq!(changed, [false, true, false]);

        // Something at the top of the drive is in the root.
        let mut watched = folders(root, &[r"C:\", r"C:\Quay"]);
        assert!(mark(&mut watched, &record("pagefile.sys", ADDED, true)));
        assert!(watched[0].changed && !watched[1].changed);
    }

    #[test]
    fn a_folder_goes_with_the_one_above_it() {
        let root = Path::new(r"C:\");
        let mut watched = folders(root, &[r"C:\Quay\Hold", r"C:\Quayside"]);
        assert!(mark(&mut watched, &record("quay", RENAMED_FROM, true)));
        assert!(watched[0].changed && !watched[1].changed);

        let mut watched = folders(root, &[r"C:\Quay\Hold"]);
        assert!(mark(&mut watched, &record(r"Quay\Hold", REMOVED, true)));

        // A folder above that only got something new did not go anywhere.
        let mut watched = folders(root, &[r"C:\Quay\Hold"]);
        assert!(!mark(&mut watched, &record("quay", 3, true)));
    }

    #[test]
    fn nothing_readable_marks_every_folder() {
        let root = Path::new(r"C:\");
        let mut watched = folders(root, &[r"C:\Quay", r"C:\Hold"]);
        assert!(mark(&mut watched, &[]));
        assert!(watched.iter().all(|folder| folder.changed));
        assert!(!mark(&mut [], &[]));
    }
}
