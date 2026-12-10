//! Copying, moving, renaming and creating. Nothing here knows about GPUI, and
//! all of it is meant to run on a background thread.
//!
//! Nothing in this module overwrites or deletes what was already there: a
//! name that is taken gets a number instead. Only when asked to replace does
//! a copy or a move send what was there to the Recycle Bin first.

use std::{
    ffi::c_void,
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            COPY_FILE_FAIL_IF_EXISTS, COPYPROGRESSROUTINE_PROGRESS, CopyFileExW,
            LPPROGRESS_ROUTINE_CALLBACK_REASON, PROGRESS_CANCEL, PROGRESS_CONTINUE,
        },
    },
    core::PCWSTR,
};

const ERROR_NOT_SAME_DEVICE: i32 = 17;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Copy,
    Move,
}

/// What happens to an item whose name is taken where it is going.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Clash {
    /// It gets a number, and both stay.
    #[default]
    KeepBoth,
    /// It stays where it was.
    Skip,
    /// What was there goes to the Recycle Bin, and it takes the name.
    Replace,
}

/// Shared with the UI while a copy or a move runs.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
    /// Set to make the copy wait where it is, and cleared to let it go on.
    pub hold: AtomicBool,
    /// The file being written.
    pub current: Mutex<String>,
}

impl Progress {
    /// Stays here for as long as the copy is held and not cancelled.
    fn wait(&self) {
        while self.hold.load(Ordering::Relaxed) && !self.cancel.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}

#[derive(Default, Debug)]
pub struct Outcome {
    /// Where each top-level item came from and where it is now.
    pub done: Vec<(PathBuf, PathBuf)>,
    pub failures: Vec<(PathBuf, String)>,
    /// Items that got a new name because theirs was taken.
    pub renamed: usize,
    /// Items left where they were because their name was taken.
    pub skipped: usize,
    /// What went to the Recycle Bin to make room.
    pub replaced: Vec<PathBuf>,
    /// Junctions and folder links that were left out of a copy.
    pub links_skipped: u64,
    pub cancelled: bool,
}

/// Why a name cannot be used for a file, or `None` when it can.
pub fn name_problem(name: &str) -> Option<&'static str> {
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if name.trim().is_empty() {
        return Some("A name cannot be empty.");
    }
    if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(|c| c < ' ')
    {
        return Some("A name cannot contain \\ / : * ? \" < > |");
    }
    if name.ends_with(['.', ' ']) {
        return Some("A name cannot end with a dot or a space.");
    }
    let stem = name.split('.').next().unwrap_or(name);
    if RESERVED.iter().any(|word| word.eq_ignore_ascii_case(stem)) {
        return Some("Windows keeps that name for itself.");
    }
    None
}

/// `name` if it is free in `folder`, else `name (2)`, `name (3)`… with the
/// number before the extension.
pub fn free_name(folder: &Path, name: &str, is_dir: bool) -> PathBuf {
    let plain = folder.join(name);
    if fs::symlink_metadata(&plain).is_err() {
        return plain;
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !is_dir && !stem.is_empty() => (stem, Some(extension)),
        _ => (name, None),
    };
    (2..)
        .map(|number| match extension {
            Some(extension) => folder.join(format!("{stem} ({number}).{extension}")),
            None => folder.join(format!("{stem} ({number})")),
        })
        .find(|candidate| fs::symlink_metadata(candidate).is_err())
        .expect("some number is always free")
}

pub fn new_folder(parent: &Path) -> io::Result<PathBuf> {
    let path = free_name(parent, "New folder", true);
    fs::create_dir(&path)?;
    Ok(path)
}

/// Gives `path` a new name in the same folder. Refuses a name that is taken,
/// except when only the case of the letters changes.
pub fn rename(path: &Path, name: &str) -> io::Result<PathBuf> {
    let target = path.with_file_name(name);
    let same = path
        .file_name()
        .is_some_and(|old| old.to_string_lossy().to_lowercase() == name.to_lowercase());
    if !same && fs::symlink_metadata(&target).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(path, &target)?;
    Ok(target)
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Bytes in `path`, not following links. Stops early when cancelled.
fn measure(path: &Path, progress: &Progress) -> u64 {
    if progress.cancel.load(Ordering::Relaxed) {
        return 0;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        0
    } else if meta.is_dir() {
        fs::read_dir(path)
            .map(|items| {
                items
                    .flatten()
                    .map(|item| measure(&item.path(), progress))
                    .sum()
            })
            .unwrap_or(0)
    } else {
        meta.len()
    }
}

struct FileProgress<'a> {
    progress: &'a Progress,
    /// Bytes of this file already counted.
    counted: u64,
}

unsafe extern "system" fn on_progress(
    _total: i64,
    transferred: i64,
    _stream_size: i64,
    _stream_transferred: i64,
    _stream: u32,
    _reason: LPPROGRESS_ROUTINE_CALLBACK_REASON,
    _source: HANDLE,
    _destination: HANDLE,
    data: *const c_void,
) -> COPYPROGRESSROUTINE_PROGRESS {
    // SAFETY: `data` is the `FileProgress` that `copy_file` keeps alive for
    // the whole call to `CopyFileExW`, which is the only caller.
    let state = unsafe { &mut *(data as *mut FileProgress) };
    let transferred = transferred.max(0) as u64;
    state
        .progress
        .done
        .fetch_add(transferred.saturating_sub(state.counted), Ordering::Relaxed);
    state.counted = transferred;
    state.progress.wait();
    if state.progress.cancel.load(Ordering::Relaxed) {
        PROGRESS_CANCEL
    } else {
        PROGRESS_CONTINUE
    }
}

/// Copies one file with its dates and attributes. Fails if `to` exists.
fn copy_file(from: &Path, to: &Path, progress: &Progress) -> io::Result<()> {
    if let Ok(mut current) = progress.current.try_lock() {
        current.clear();
        current.push_str(&from.to_string_lossy());
    }
    let size = fs::metadata(from).map_or(0, |meta| meta.len());
    let mut state = FileProgress {
        progress,
        counted: 0,
    };
    let (from_wide, to_wide) = (wide(from), wide(to));
    let copied = unsafe {
        CopyFileExW(
            PCWSTR(from_wide.as_ptr()),
            PCWSTR(to_wide.as_ptr()),
            Some(on_progress),
            Some(&mut state as *mut FileProgress as *const c_void),
            None,
            COPY_FILE_FAIL_IF_EXISTS,
        )
    };
    match copied {
        Ok(()) => {
            progress
                .done
                .fetch_add(size.saturating_sub(state.counted), Ordering::Relaxed);
            Ok(())
        }
        Err(error) => {
            if progress.cancel.load(Ordering::Relaxed) {
                let _ = fs::remove_file(to);
                return Err(io::ErrorKind::Interrupted.into());
            }
            Err(io::Error::from_raw_os_error(error.code().0 & 0xFFFF))
        }
    }
}

fn copy_tree(from: &Path, to: &Path, progress: &Progress, outcome: &mut Outcome) -> io::Result<()> {
    progress.wait();
    if progress.cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let meta = fs::symlink_metadata(from)?;
    if !meta.is_dir() {
        return copy_file(from, to, progress);
    }
    fs::create_dir(to)?;
    for item in fs::read_dir(from)? {
        let item = item?;
        let kind = item.file_type()?;
        // A junction or a folder link points somewhere else. Copying through
        // it could loop or copy a whole drive.
        if kind.is_symlink() && item.path().is_dir() {
            outcome.links_skipped += 1;
            continue;
        }
        copy_tree(&item.path(), &to.join(item.file_name()), progress, outcome)?;
    }
    Ok(())
}

fn describe(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied => "Windows does not allow it.".to_string(),
        io::ErrorKind::NotFound => "It is no longer there.".to_string(),
        io::ErrorKind::AlreadyExists => "The name is taken.".to_string(),
        io::ErrorKind::StorageFull => "The disk is full.".to_string(),
        _ => error.to_string(),
    }
}

/// Whether putting `source` into `folder` meets something with its name.
/// An item already in that folder does not count: a copy of it gets a
/// number, and a move of it is nothing to do.
fn in_the_way(source: &Path, folder: &Path) -> Option<PathBuf> {
    if source.parent() == Some(folder) || folder.starts_with(source) {
        return None;
    }
    let there = folder.join(source.file_name()?);
    fs::symlink_metadata(&there).is_ok().then_some(there)
}

/// What is in `folder` under the name of one of `sources`.
pub fn clashes(sources: &[PathBuf], folder: &Path) -> Vec<PathBuf> {
    sources
        .iter()
        .filter_map(|source| in_the_way(source, folder))
        .collect()
}

/// Copies or moves `sources` into `folder`. `clash` says what happens to an
/// item whose name is taken there. A folder is never put inside itself.
pub fn transfer(
    kind: Kind,
    sources: &[PathBuf],
    folder: &Path,
    clash: Clash,
    progress: &Progress,
) -> Outcome {
    transfer_with(kind, sources, folder, clash, progress, &|path| {
        trash::delete(path).map_err(|error| error.to_string())
    })
}

/// `transfer`, with the way to the Recycle Bin handed in.
fn transfer_with(
    kind: Kind,
    sources: &[PathBuf],
    folder: &Path,
    clash: Clash,
    progress: &Progress,
    recycle: &dyn Fn(&Path) -> Result<(), String>,
) -> Outcome {
    let mut outcome = Outcome::default();

    // A move within one volume is a rename and needs no byte count.
    let mut plan = Vec::new();
    for source in sources {
        let Some(name) = source.file_name() else {
            outcome
                .failures
                .push((source.clone(), "A drive cannot be copied.".to_string()));
            continue;
        };
        if folder.starts_with(source) {
            outcome.failures.push((
                source.clone(),
                "A folder cannot go inside itself.".to_string(),
            ));
            continue;
        }
        if kind == Kind::Move && source.parent() == Some(folder) {
            continue;
        }
        let is_dir = fs::symlink_metadata(source).is_ok_and(|meta| meta.is_dir());
        // Replacing what holds the source would take the source with it.
        let taken = in_the_way(source, folder).filter(|there| !source.starts_with(there));
        if let (Some(there), true) = (&taken, clash != Clash::KeepBoth) {
            if clash == Clash::Skip {
                outcome.skipped += 1;
                continue;
            }
            if let Err(reason) = recycle(there) {
                outcome.failures.push((
                    source.clone(),
                    format!("What has its name could not go to the Recycle Bin: {reason}"),
                ));
                continue;
            }
            outcome.replaced.push(there.clone());
        }
        let target = free_name(folder, &name.to_string_lossy(), is_dir);
        if target.file_name() != Some(name) {
            outcome.renamed += 1;
        }
        if kind == Kind::Move {
            match fs::rename(source, &target) {
                Ok(()) => {
                    outcome.done.push((source.clone(), target));
                    continue;
                }
                Err(error) if error.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE) => {}
                Err(error) => {
                    outcome.failures.push((source.clone(), describe(&error)));
                    continue;
                }
            }
        }
        plan.push((source.clone(), target));
    }

    let total: u64 = plan
        .iter()
        .map(|(source, _)| measure(source, progress))
        .sum();
    progress.total.store(total, Ordering::Relaxed);

    for (source, target) in plan {
        progress.wait();
        if progress.cancel.load(Ordering::Relaxed) {
            break;
        }
        match copy_tree(&source, &target, progress, &mut outcome) {
            Ok(()) => {
                if kind == Kind::Move {
                    let removed = if target.is_dir() {
                        fs::remove_dir_all(&source)
                    } else {
                        fs::remove_file(&source)
                    };
                    if let Err(error) = removed {
                        outcome.failures.push((
                            source.clone(),
                            format!("It was copied, but the original stayed: {error}"),
                        ));
                    }
                }
                outcome.done.push((source, target));
            }
            Err(error) => {
                // Half a copy is worse than none. What was written so far
                // is ours alone, since the target did not exist before.
                let _ = if target.is_dir() {
                    fs::remove_dir_all(&target)
                } else {
                    fs::remove_file(&target)
                };
                if error.kind() != io::ErrorKind::Interrupted {
                    outcome.failures.push((source, describe(&error)));
                }
            }
        }
    }
    outcome.cancelled = progress.cancel.load(Ordering::Relaxed);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("estiba-ops-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("from/album/disc")).unwrap();
        fs::create_dir_all(folder.join("to")).unwrap();
        fs::write(folder.join("from/album/disc/track.flac"), vec![7u8; 3000]).unwrap();
        fs::write(folder.join("from/album/cover.png"), vec![1u8; 500]).unwrap();
        fs::write(folder.join("from/notes.txt"), b"hello").unwrap();
        folder
    }

    #[test]
    fn names() {
        assert_eq!(name_problem("notes.txt"), None);
        assert_eq!(name_problem(".gitignore"), None);
        assert!(name_problem("").is_some());
        assert!(name_problem("   ").is_some());
        assert!(name_problem("a/b").is_some());
        assert!(name_problem("what?.txt").is_some());
        assert!(name_problem("trailing.").is_some());
        assert!(name_problem("nul.txt").is_some());
        assert_eq!(name_problem("nullable.txt"), None);
    }

    #[test]
    fn taken_names_get_a_number() {
        let folder = scratch("names");
        let from = folder.join("from");
        assert_eq!(free_name(&from, "new.txt", false), from.join("new.txt"));
        assert_eq!(
            free_name(&from, "notes.txt", false),
            from.join("notes (2).txt")
        );
        fs::write(from.join("notes (2).txt"), b"x").unwrap();
        assert_eq!(
            free_name(&from, "notes.txt", false),
            from.join("notes (3).txt")
        );
        assert_eq!(free_name(&from, "album", true), from.join("album (2)"));
        fs::create_dir(from.join("v1.2")).unwrap();
        assert_eq!(free_name(&from, "v1.2", true), from.join("v1.2 (2)"));

        let created = new_folder(&from).unwrap();
        assert_eq!(created, from.join("New folder"));
        assert_eq!(new_folder(&from).unwrap(), from.join("New folder (2)"));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn renames_without_overwriting() {
        let folder = scratch("rename");
        let notes = folder.join("from/notes.txt");
        fs::write(folder.join("from/other.txt"), b"other").unwrap();
        let error = rename(&notes, "other.txt").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(folder.join("from/other.txt")).unwrap(), b"other");

        let renamed = rename(&notes, "Notes.TXT").unwrap();
        let listed: Vec<String> = fs::read_dir(folder.join("from"))
            .unwrap()
            .map(|item| item.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(listed.contains(&"Notes.TXT".to_string()), "{listed:?}");
        assert_eq!(fs::read(renamed).unwrap(), b"hello");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn copies_a_tree_and_keeps_both_on_a_clash() {
        let folder = scratch("copy");
        let (from, to) = (folder.join("from"), folder.join("to"));
        let sources = [from.join("album"), from.join("notes.txt")];
        let progress = Progress::default();

        let first = transfer(Kind::Copy, &sources, &to, Clash::KeepBoth, &progress);
        assert!(first.failures.is_empty(), "{:?}", first.failures);
        assert_eq!(first.done.len(), 2);
        assert_eq!(first.renamed, 0);
        assert_eq!(progress.total.load(Ordering::Relaxed), 3505);
        assert_eq!(progress.done.load(Ordering::Relaxed), 3505);
        assert_eq!(
            fs::read(to.join("album/disc/track.flac")).unwrap(),
            vec![7u8; 3000]
        );
        assert!(from.join("album/cover.png").exists());

        assert_eq!(
            clashes(&sources, &to),
            [to.join("album"), to.join("notes.txt")]
        );
        assert!(clashes(&[to.join("notes.txt")], &to).is_empty());
        let keep = Clash::KeepBoth;
        let second = transfer(Kind::Copy, &sources, &to, keep, &Progress::default());
        assert_eq!(second.renamed, 2);
        assert!(to.join("album (2)/cover.png").exists());
        assert_eq!(fs::read(to.join("notes (2).txt")).unwrap(), b"hello");
        assert_eq!(fs::read(to.join("notes.txt")).unwrap(), b"hello");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn moves_and_refuses_the_impossible() {
        let folder = scratch("move");
        let (from, to) = (folder.join("from"), folder.join("to"));

        let moved = transfer(
            Kind::Move,
            &[from.join("album"), from.join("notes.txt")],
            &to,
            Clash::KeepBoth,
            &Progress::default(),
        );
        assert!(moved.failures.is_empty(), "{:?}", moved.failures);
        assert_eq!(moved.done[0], (from.join("album"), to.join("album")));
        assert!(!from.join("album").exists());
        assert!(to.join("album/disc/track.flac").exists());
        assert!(to.join("notes.txt").exists());

        // Into the folder it is already in: nothing to do, nothing renamed.
        let same = transfer(
            Kind::Move,
            &[to.join("notes.txt")],
            &to,
            Clash::Replace,
            &Progress::default(),
        );
        assert!(same.done.is_empty() && same.failures.is_empty() && same.renamed == 0);

        let inside = transfer(
            Kind::Copy,
            &[to.join("album")],
            &to.join("album/disc"),
            Clash::KeepBoth,
            &Progress::default(),
        );
        assert_eq!(inside.failures.len(), 1);
        assert!(inside.done.is_empty());
        assert!(!to.join("album/disc/album").exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_cancelled_copy_leaves_nothing_behind() {
        let folder = scratch("cancel");
        let (from, to) = (folder.join("from"), folder.join("to"));
        let progress = Progress::default();
        progress.cancel.store(true, Ordering::Relaxed);
        let sources = [from.join("album")];
        let outcome = transfer(Kind::Copy, &sources, &to, Clash::KeepBoth, &progress);
        assert!(outcome.cancelled);
        assert!(outcome.done.is_empty() && outcome.failures.is_empty());
        assert!(!to.join("album").exists());
        assert!(from.join("album/disc/track.flac").exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_taken_name_is_skipped_or_replaced_when_asked() {
        let folder = scratch("clash");
        let (from, to, bin) = (folder.join("from"), folder.join("to"), folder.join("bin"));
        fs::create_dir(&bin).unwrap();
        fs::write(to.join("notes.txt"), b"older").unwrap();
        fs::create_dir(to.join("album")).unwrap();
        fs::write(to.join("album/old.png"), b"old").unwrap();
        let sources = [from.join("album"), from.join("notes.txt")];
        // The Recycle Bin of a test is a folder beside it.
        let aside = |path: &Path| {
            fs::rename(path, bin.join(path.file_name().unwrap())).map_err(|error| error.to_string())
        };
        let run =
            |kind, clash| transfer_with(kind, &sources, &to, clash, &Progress::default(), &aside);

        let skipped = run(Kind::Move, Clash::Skip);
        assert_eq!(skipped.skipped, 2);
        assert!(skipped.done.is_empty() && skipped.replaced.is_empty());
        assert_eq!(fs::read(to.join("notes.txt")).unwrap(), b"older");
        assert!(from.join("notes.txt").exists());

        let replaced = run(Kind::Copy, Clash::Replace);
        assert!(replaced.failures.is_empty(), "{:?}", replaced.failures);
        assert_eq!(replaced.replaced, [to.join("album"), to.join("notes.txt")]);
        assert_eq!(replaced.renamed, 0);
        assert_eq!(fs::read(to.join("notes.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(bin.join("notes.txt")).unwrap(), b"older");
        assert!(to.join("album/cover.png").exists());
        assert!(!to.join("album/old.png").exists());
        assert!(bin.join("album/old.png").exists());

        // Nothing is replaced when the way to the Recycle Bin fails.
        let refuse = |_: &Path| Err("no bin".to_string());
        let kept = transfer_with(
            Kind::Copy,
            &sources[1..],
            &to,
            Clash::Replace,
            &Progress::default(),
            &refuse,
        );
        assert_eq!(kept.failures.len(), 1);
        assert!(kept.done.is_empty() && !to.join("notes (2).txt").exists());

        // A folder is never replaced by something inside it.
        let inner = [to.join("album/disc/album")];
        fs::create_dir(&inner[0]).unwrap();
        let outer = to.join("album/disc");
        let up = transfer_with(
            Kind::Copy,
            &inner,
            &to,
            Clash::Replace,
            &Progress::default(),
            &aside,
        );
        assert!(up.replaced.is_empty());
        assert_eq!(up.done, [(inner[0].clone(), to.join("album (2)"))]);
        assert!(outer.exists());
        fs::remove_dir_all(&folder).unwrap();
    }
}
