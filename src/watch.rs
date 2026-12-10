//! Hearing from Windows when a folder's contents change.
//!
//! One watcher listens to a whole drive from its root and keeps what happens
//! in the folders it was told about. An open handle on a folder would stop
//! other programs renaming the folders above it; one on the root stops
//! nothing.

use std::{
    collections::{HashMap, HashSet},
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
const ADDED: usize = 1;
const REMOVED: usize = 2;
const RENAMED_FROM: usize = 4;
const RENAMED_TO: usize = 5;
/// A tree with more changes waiting than this is told to measure itself
/// again instead.
const TREE_CHANGES_MAX: usize = 20_000;
/// A folder with changes below more of its folders than this stops telling
/// them apart.
const INSIDE_MAX: usize = 2_000;
/// The most a network drive accepts.
const BUFFER_BYTES: usize = 64 * 1024;

struct Folder {
    path: PathBuf,
    /// The path below the root, in lower case, as Windows reports changes.
    key: String,
    changed: bool,
    /// The folders directly in this one that had something change below
    /// them, by name.
    inside: HashSet<String>,
    /// Any of its folders may have: there were too many to tell apart.
    inside_lost: bool,
}

impl Folder {
    fn new(root: &Path, path: &Path) -> Self {
        Folder {
            path: path.to_path_buf(),
            key: key(root, path),
            changed: false,
            inside: HashSet::new(),
            inside_lost: false,
        }
    }

    fn has_news(&self) -> bool {
        self.changed || self.inside_lost || !self.inside.is_empty()
    }

    /// Notes which of this folder's folders `name` is below, if it is below
    /// one. `name` is in lower case and `written` is the same as Windows
    /// spelled it. Says whether that was news.
    fn note_inside(&mut self, name: &str, written: &str) -> bool {
        if self.inside_lost {
            return false;
        }
        let Some(rest) = name.strip_prefix(self.key.as_str()) else {
            return false;
        };
        let rest = match self.key.is_empty() {
            true => rest,
            false => match rest.strip_prefix('\\') {
                Some(rest) => rest,
                None => return false,
            },
        };
        if !rest.contains('\\') {
            return false;
        }
        // Lower case keeps every separator, so the folder is as many names
        // into the path as the key is long.
        let depth = match self.key.is_empty() {
            true => 0,
            false => self.key.split('\\').count(),
        };
        let Some(folder) = written.split('\\').nth(depth) else {
            return false;
        };
        if self.inside.contains(folder) {
            return false;
        }
        if self.inside.len() >= INSIDE_MAX {
            self.inside.clear();
            self.inside_lost = true;
        } else {
            self.inside.insert(folder.to_string());
        }
        true
    }
}

/// The folders that changed somewhere below, which says that what they hold
/// may weigh something else now.
#[derive(Debug, Default, PartialEq)]
pub struct Inside {
    pub folders: Vec<PathBuf>,
    /// The watched folders where any folder may have changed inside.
    pub lost: Vec<PathBuf>,
}

impl Inside {
    pub fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.lost.is_empty()
    }
}

/// A folder that is watched with everything below it.
struct Tree {
    path: PathBuf,
    key: String,
    /// What changed below, by its path under the root of the drive, and
    /// whether it is new there or took a new name.
    changed: HashMap<String, bool>,
    lost: bool,
}

/// What happened below a watched tree since it was last asked.
#[derive(Debug, Default, PartialEq)]
pub struct TreeChanges {
    /// Each path that changed, and whether it is new or has a new name.
    /// One that is only different inside comes with `false`.
    pub paths: Vec<(PathBuf, bool)>,
    /// Windows had more to say than it could: anything may have changed.
    pub lost: bool,
}

#[derive(Default)]
struct State {
    folders: Vec<Folder>,
    tree: Option<Tree>,
    waker: Option<Waker>,
    tree_waker: Option<Waker>,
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
        let mut before = std::mem::take(&mut state.folders);
        state.folders = wanted
            .map(
                |path| match before.iter().position(|folder| &folder.path == path) {
                    Some(kept) => before.swap_remove(kept),
                    None => Folder::new(&self.0.root, path),
                },
            )
            .collect();
    }
}

impl Watcher {
    /// Says which folder matters with everything below it, or that none
    /// does. One outside this drive is none.
    pub fn watch_tree(&self, folder: Option<&Path>) {
        let folder = folder.filter(|folder| folder.starts_with(&self.0.root));
        let mut state = self.0.state.lock().unwrap();
        if state.tree.as_ref().map(|tree| tree.path.as_path()) == folder {
            return;
        }
        state.tree = folder.map(|path| Tree {
            path: path.to_path_buf(),
            key: key(&self.0.root, path),
            changed: HashMap::new(),
            lost: false,
        });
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
    /// Waits until one of the folders has changed, or something below one
    /// of the folders in it.
    pub async fn wait(&self) {
        poll_fn(|context| {
            let mut state = self.0.state.lock().unwrap();
            if state.folders.iter().any(Folder::has_news) {
                Poll::Ready(())
            } else {
                state.waker = Some(context.waker().clone());
                Poll::Pending
            }
        })
        .await;
    }

    /// Waits until something has changed below the watched tree.
    pub async fn wait_tree(&self) {
        poll_fn(|context| {
            let mut state = self.0.state.lock().unwrap();
            let waiting = |tree: &Tree| tree.lost || !tree.changed.is_empty();
            if state.tree.as_ref().is_some_and(waiting) {
                Poll::Ready(())
            } else {
                state.tree_waker = Some(context.waker().clone());
                Poll::Pending
            }
        })
        .await;
    }

    /// What changed below the watched tree since the last time this was
    /// asked, and the folder that tree starts at.
    pub fn take_tree(&self) -> Option<(PathBuf, TreeChanges)> {
        let mut state = self.0.state.lock().unwrap();
        let tree = state.tree.as_mut()?;
        let changes = TreeChanges {
            paths: std::mem::take(&mut tree.changed)
                .into_iter()
                .map(|(name, new)| (self.0.root.join(name), new))
                .collect(),
            lost: std::mem::take(&mut tree.lost),
        };
        Some((tree.path.clone(), changes))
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

    /// The folders in the watched ones that changed somewhere below since
    /// the last time this was asked.
    pub fn take_inside(&self) -> Inside {
        let mut state = self.0.state.lock().unwrap();
        let mut inside = Inside::default();
        for folder in &mut state.folders {
            if std::mem::take(&mut folder.inside_lost) {
                inside.lost.push(folder.path.clone());
            }
            let names = folder.inside.drain();
            inside
                .folders
                .extend(names.map(|name| folder.path.join(name)));
        }
        inside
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
        let state = &mut *state;
        if mark(&mut state.folders, state.tree.as_mut(), bytes)
            && let Some(waker) = state.waker.take()
        {
            waker.wake();
        }
        if state
            .tree
            .as_ref()
            .is_some_and(|tree| tree.lost || !tree.changed.is_empty())
            && let Some(waker) = state.tree_waker.take()
        {
            waker.wake();
        }
    }
}

/// Marks the folders that the records name something in, and the ones that
/// went away themselves or with a folder above them. Says whether any was
/// marked. What the records name below `tree` is noted there. No records at
/// all means Windows had more to say than fitted: then every folder may have
/// changed, and anything in the tree.
fn mark(folders: &mut [Folder], mut tree: Option<&mut Tree>, records: &[u8]) -> bool {
    let mut any = false;
    if records.is_empty() {
        for folder in folders.iter_mut() {
            folder.changed = true;
            folder.inside.clear();
            folder.inside_lost = true;
            any = true;
        }
        if let Some(tree) = tree {
            tree.changed.clear();
            tree.lost = true;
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
        let written = String::from_utf16_lossy(&name);
        let name = written.to_lowercase();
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
            any |= folder.note_inside(&name, &written);
        }
        if let Some(tree) = tree.as_deref_mut()
            && !tree.lost
            && name
                .strip_prefix(tree.key.as_str())
                .is_some_and(|rest| tree.key.is_empty() || rest.starts_with('\\'))
        {
            *tree.changed.entry(written).or_default() |= matches!(action, ADDED | RENAMED_TO);
            if tree.changed.len() > TREE_CHANGES_MAX {
                tree.changed.clear();
                tree.lost = true;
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
            .map(|path| Folder::new(root, Path::new(path)))
            .collect()
    }

    #[test]
    fn a_change_marks_the_folder_it_is_in() {
        let root = Path::new(r"C:\");
        let mut watched = folders(root, &[r"C:\", r"C:\Quay\Hold", r"C:\Quay"]);
        let mut records = record(r"quay\HOLD\crate.txt", ADDED, false);
        records.extend(record(r"quay\hold\deep\far.txt", ADDED, true));
        assert!(mark(&mut watched, None, &records));
        let changed: Vec<bool> = watched.iter().map(|folder| folder.changed).collect();
        assert_eq!(changed, [false, true, false]);

        // Something at the top of the drive is in the root.
        let mut watched = folders(root, &[r"C:\", r"C:\Quay"]);
        assert!(mark(
            &mut watched,
            None,
            &record("pagefile.sys", ADDED, true)
        ));
        assert!(watched[0].changed && !watched[1].changed);
    }

    #[test]
    fn a_folder_goes_with_the_one_above_it() {
        let root = Path::new(r"C:\");
        let mut watched = folders(root, &[r"C:\Quay\Hold", r"C:\Quayside"]);
        assert!(mark(
            &mut watched,
            None,
            &record("quay", RENAMED_FROM, true)
        ));
        assert!(watched[0].changed && !watched[1].changed);

        let mut watched = folders(root, &[r"C:\Quay\Hold"]);
        assert!(mark(
            &mut watched,
            None,
            &record(r"Quay\Hold", REMOVED, true)
        ));

        // A folder above that only got something new did not go anywhere.
        let mut watched = folders(root, &[r"C:\Quay\Hold"]);
        assert!(!mark(&mut watched, None, &record("quay", 3, true)));
    }

    #[test]
    fn a_tree_notes_what_changed_below_it() {
        let mut tree = Tree {
            path: PathBuf::from(r"C:\Quay"),
            key: "quay".into(),
            changed: HashMap::new(),
            lost: false,
        };
        let mut records = record(r"Quay\Hold\crate.txt", ADDED, false);
        records.extend(record(r"Quay\Hold\crate.txt", 3, false));
        records.extend(record(r"Quay\log.txt", 3, false));
        records.extend(record(r"Quayside\far.txt", ADDED, false));
        records.extend(record("quay", 3, true));
        mark(&mut [], Some(&mut tree), &records);
        let mut changed: Vec<(&str, bool)> = tree
            .changed
            .iter()
            .map(|(name, &new)| (name.as_str(), new))
            .collect();
        changed.sort();
        assert_eq!(
            changed,
            [(r"Quay\Hold\crate.txt", true), (r"Quay\log.txt", false)]
        );

        mark(&mut [], Some(&mut tree), &[]);
        assert!(tree.lost && tree.changed.is_empty());
    }

    #[test]
    fn a_change_deep_down_names_the_folder_it_is_below() {
        let root = Path::new(r"C:\");
        let mut watched = folders(root, &[r"C:\", r"C:\Quay", r"C:\Quay\Hold"]);
        let mut records = record(r"quay\HOLD\Deep\far.txt", 3, false);
        records.extend(record(r"Quay\Hold\Deep\Down\far.txt", ADDED, false));
        records.extend(record(r"Quayside\far.txt", ADDED, false));
        records.extend(record(r"Quay\crate.txt", ADDED, true));
        assert!(mark(&mut watched, None, &records));
        let inside = |folder: &Folder| {
            let mut names: Vec<&str> = folder.inside.iter().map(String::as_str).collect();
            names.sort();
            names.join(",")
        };
        // A file directly in a watched folder is that folder's own change.
        assert_eq!(inside(&watched[0]), "Quay,Quayside,quay");
        assert_eq!(inside(&watched[1]), "HOLD,Hold");
        assert_eq!(inside(&watched[2]), "Deep");
        assert!(watched[1].changed && !watched[2].changed);

        // Told again, it is no news.
        watched[1].changed = false;
        assert!(!mark(
            &mut watched,
            None,
            &record(r"Quay\Hold\Deep\far.txt", 3, true)
        ));
    }

    #[test]
    fn nothing_readable_marks_every_folder() {
        let root = Path::new(r"C:\");
        let mut watched = folders(root, &[r"C:\Quay", r"C:\Hold"]);
        assert!(mark(&mut watched, None, &[]));
        assert!(
            watched
                .iter()
                .all(|folder| folder.changed && folder.inside_lost)
        );
        assert!(!mark(&mut [], None, &[]));
    }
}
