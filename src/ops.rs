//! Copying, moving, renaming and creating. Nothing here knows about GPUI, and
//! all of it is meant to run on a background thread.
//!
//! Nothing in this module overwrites or deletes what was already there: a
//! name that is taken gets a number instead. Only when asked to replace does
//! a copy or a move send what was there to the Recycle Bin first.

use std::{
    collections::{HashMap, HashSet},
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
            COPY_FILE_FAIL_IF_EXISTS, COPYPROGRESSROUTINE_PROGRESS, CopyFileExW, GetDriveTypeW,
            LPPROGRESS_ROUTINE_CALLBACK_REASON, PROGRESS_CANCEL, PROGRESS_CONTINUE,
        },
        UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW},
    },
    core::PCWSTR,
};

use crate::{
    lang::{t, tf, tn},
    listing,
};

const ERROR_NOT_SAME_DEVICE: i32 = 17;
const DRIVE_REMOTE: u32 = 4;

/// The drive or the share a path is on, as Windows wants it named: with the
/// backslash at the end.
fn volume_of(path: &Path) -> Option<PathBuf> {
    let root = path.ancestors().last()?;
    let mut root = root.as_os_str().to_os_string();
    if root.is_empty() {
        return None;
    }
    if !root.to_string_lossy().ends_with('\\') {
        root.push("\\");
    }
    Some(PathBuf::from(root))
}

/// Whether what is deleted at `path` has a Recycle Bin to go to. A network
/// share has none, nor has WSL, nor most memory sticks: asked to recycle
/// there, Windows deletes for good and says nothing.
pub fn has_bin(path: &Path) -> bool {
    let Some(volume) = volume_of(path) else {
        return false;
    };
    let name: Vec<u16> = volume.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut bin = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetDriveTypeW(PCWSTR(name.as_ptr())) != DRIVE_REMOTE
            && SHQueryRecycleBinW(PCWSTR(name.as_ptr()), &mut bin).is_ok()
    }
}

/// The paths that have no Recycle Bin to go to, and the first place found
/// without one, named as the user knows it.
pub fn without_bin(paths: &[PathBuf]) -> Option<(String, Vec<PathBuf>)> {
    let mut known: HashMap<PathBuf, bool> = HashMap::new();
    let mut place = None;
    let mut lost = Vec::new();
    for path in paths {
        let Some(volume) = volume_of(path) else {
            continue;
        };
        if !*known.entry(volume.clone()).or_insert_with(|| has_bin(path)) {
            let name = || volume.to_string_lossy().trim_end_matches('\\').to_string();
            place.get_or_insert_with(name);
            lost.push(path.clone());
        }
    }
    place.map(|place| (place, lost))
}

/// What a job of the queue does. `transfer` does the first two, and
/// `crate::pack` the other two.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Copy,
    Move,
    /// Into a new zip.
    Compress,
    /// Out of an archive.
    Extract,
}

impl Kind {
    /// That it did `count` items, as a sentence.
    pub fn did(self, count: u64) -> String {
        match self {
            Kind::Copy => tn!(count, "Copied {} item.", "Copied {} items."),
            Kind::Move => tn!(count, "Moved {} item.", "Moved {} items."),
            Kind::Compress => tn!(count, "Compressed {} item.", "Compressed {} items."),
            Kind::Extract => tn!(count, "Extracted {} item.", "Extracted {} items."),
        }
    }

    /// That it did nothing, as a sentence.
    pub fn nothing(self) -> &'static str {
        match self {
            Kind::Copy => t("Nothing was copied."),
            Kind::Move => t("Nothing was moved."),
            Kind::Compress => t("Nothing was compressed."),
            Kind::Extract => t("Nothing was extracted."),
        }
    }

    /// What it is doing, and to how many: "Copying 3 items".
    pub fn doing(self, count: u64) -> String {
        match self {
            Kind::Copy => tn!(count, "Copying {} item", "Copying {} items"),
            Kind::Move => tn!(count, "Moving {} item", "Moving {} items"),
            Kind::Compress => tn!(count, "Compressing {} item", "Compressing {} items"),
            Kind::Extract => tn!(count, "Extracting {} item", "Extracting {} items"),
        }
    }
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
    pub(crate) fn wait(&self) {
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
    /// Files kept in the cloud that were left out of a zip: reading one
    /// would download it.
    pub cloud_skipped: u64,
    pub cancelled: bool,
}

/// Why a name cannot be used for a file, or `None` when it can.
pub fn name_problem(name: &str) -> Option<&'static str> {
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if name.trim().is_empty() {
        return Some(t("A name cannot be empty."));
    }
    if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(|c| c < ' ')
    {
        return Some(t("A name cannot contain \\ / : * ? \" < > |"));
    }
    if name.ends_with(['.', ' ']) {
        return Some(t("A name cannot end with a dot or a space."));
    }
    let stem = name.split('.').next().unwrap_or(name);
    if RESERVED.iter().any(|word| word.eq_ignore_ascii_case(stem)) {
        return Some(t("Windows keeps that name for itself."));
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
    let path = free_name(parent, t("New folder"), true);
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

/// The names a rename of several gives, in the order of `names`, each with
/// whether it is a folder. With `find` empty, `with` is the whole new name,
/// and a file keeps its extension. With text in `find`, every place it shows
/// in a name, in either case, becomes `with`. In `with`, `*` stands for the
/// name as it is, without the extension of a file, and a run of `#` for the
/// place in the list, with as many digits as there are `#`.
pub fn new_names(names: &[(String, bool)], find: &str, with: &str) -> Vec<String> {
    names
        .iter()
        .enumerate()
        .map(|(index, (name, is_dir))| {
            let (stem, extension) = match name.rsplit_once('.') {
                Some((stem, extension)) if !is_dir && !stem.is_empty() => (stem, Some(extension)),
                _ => (name.as_str(), None),
            };
            let text = fill(with, stem, index + 1);
            match (find.is_empty(), extension) {
                (true, _) if with.is_empty() => name.clone(),
                (true, Some(extension)) => format!("{text}.{extension}"),
                (true, None) => text,
                (false, _) => replace_any_case(name, find, &text),
            }
        })
        .collect()
}

fn fill(pattern: &str, stem: &str, number: usize) -> String {
    let mut filled = String::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => filled.push_str(stem),
            '#' => {
                let mut width = 1;
                while chars.next_if_eq(&'#').is_some() {
                    width += 1;
                }
                filled.push_str(&format!("{number:0width$}"));
            }
            _ => filled.push(c),
        }
    }
    filled
}

fn replace_any_case(name: &str, find: &str, with: &str) -> String {
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    let mut replaced = String::new();
    let mut rest = name;
    while let Some(first) = rest.chars().next() {
        let mut tail = rest.chars();
        if find
            .chars()
            .all(|wanted| tail.next().is_some_and(|c| same(c, wanted)))
        {
            replaced.push_str(with);
            rest = tail.as_str();
        } else {
            replaced.push(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    replaced
}

/// What stops each new name from being given, if anything. `others` holds
/// the names in the folder that are not being renamed, in lower case. A name
/// that stays as it is has no problem.
pub fn rename_problems(
    old: &[(String, bool)],
    new: &[String],
    others: &HashSet<String>,
) -> Vec<Option<&'static str>> {
    let mut wanted: HashMap<String, usize> = HashMap::new();
    for name in new {
        *wanted.entry(name.to_lowercase()).or_default() += 1;
    }
    old.iter()
        .zip(new)
        .map(|((old, _), new)| {
            if old == new {
                return None;
            }
            let lower = new.to_lowercase();
            if let Some(problem) = name_problem(new) {
                Some(problem)
            } else if wanted[&lower] > 1 {
                Some(t("Two would get this name."))
            } else if others.contains(&lower) {
                Some(t("Something here has this name."))
            } else {
                None
            }
        })
        .collect()
}

/// Gives each path its new name, in the folder it is in. A name that another
/// of them still has is reached through a spare name, so that two can swap
/// and a numbered row can shift. Returns the old and new path of what was
/// renamed, and what could not be.
#[allow(clippy::type_complexity)]
pub fn rename_all(
    pairs: &[(PathBuf, String)],
) -> (Vec<(PathBuf, PathBuf)>, Vec<(PathBuf, io::Error)>) {
    let lower = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    let held: HashSet<String> = pairs.iter().map(|(path, _)| lower(path)).collect();
    let mut done = Vec::new();
    let mut failures = Vec::new();
    let mut parked = Vec::new();
    for (index, (from, name)) in pairs.iter().enumerate() {
        let wanted = name.to_lowercase();
        if wanted != lower(from) && held.contains(&wanted) {
            let spare = from.with_file_name(format!("{}.renaming-{index}", lower(from)));
            match fs::rename(from, &spare) {
                Ok(()) => parked.push((spare, from, name)),
                Err(error) => failures.push((from.clone(), error)),
            }
        } else {
            match rename(from, name) {
                Ok(to) => done.push((from.clone(), to)),
                Err(error) => failures.push((from.clone(), error)),
            }
        }
    }
    for (spare, from, name) in parked {
        let target = from.with_file_name(name);
        let moved = if fs::symlink_metadata(&target).is_ok() {
            Err(io::ErrorKind::AlreadyExists.into())
        } else {
            fs::rename(&spare, &target)
        };
        match moved {
            Ok(()) => done.push((from.clone(), target)),
            Err(error) => {
                let _ = fs::rename(&spare, from);
                failures.push((from.clone(), error));
            }
        }
    }
    (done, failures)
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
    let (from_wide, to_wide) = (listing::wide(from), listing::wide(to));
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

pub(crate) fn describe(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied => t("Windows does not allow it.").to_string(),
        io::ErrorKind::NotFound => t("It is no longer there.").to_string(),
        io::ErrorKind::AlreadyExists => t("The name is taken.").to_string(),
        io::ErrorKind::StorageFull => t("The disk is full.").to_string(),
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
    transfer_each(kind, &each_into(sources, folder), clash, progress)
}

fn each_into(sources: &[PathBuf], folder: &Path) -> Vec<(PathBuf, PathBuf)> {
    sources
        .iter()
        .map(|source| (source.clone(), folder.to_path_buf()))
        .collect()
}

/// What is in the way of each source in the folder it is going to.
pub fn clashes_each(each: &[(PathBuf, PathBuf)]) -> Vec<PathBuf> {
    each.iter()
        .filter_map(|(source, folder)| in_the_way(source, folder))
        .collect()
}

/// `transfer`, with a folder of its own for each source to go into.
pub fn transfer_each(
    kind: Kind,
    each: &[(PathBuf, PathBuf)],
    clash: Clash,
    progress: &Progress,
) -> Outcome {
    transfer_each_with(kind, each, clash, progress, &recycle)
}

/// Sends what is in the way of a copy to the Recycle Bin.
pub(crate) fn recycle(path: &Path) -> Result<(), String> {
    // Without a bin Windows would delete what is there for good.
    if !has_bin(path) {
        return Err(t("There is no Recycle Bin here to put it in.").to_string());
    }
    trash::delete(path).map_err(|error| error.to_string())
}

/// `transfer`, with the way to the Recycle Bin handed in.
#[cfg(test)]
fn transfer_with(
    kind: Kind,
    sources: &[PathBuf],
    folder: &Path,
    clash: Clash,
    progress: &Progress,
    recycle: &dyn Fn(&Path) -> Result<(), String>,
) -> Outcome {
    transfer_each_with(kind, &each_into(sources, folder), clash, progress, recycle)
}

fn transfer_each_with(
    kind: Kind,
    each: &[(PathBuf, PathBuf)],
    clash: Clash,
    progress: &Progress,
    recycle: &dyn Fn(&Path) -> Result<(), String>,
) -> Outcome {
    let mut outcome = Outcome::default();

    // A move within one volume is a rename and needs no byte count.
    let mut plan = Vec::new();
    for (source, folder) in each {
        let folder = folder.as_path();
        let Some(name) = source.file_name() else {
            outcome
                .failures
                .push((source.clone(), t("A drive cannot be copied.").to_string()));
            continue;
        };
        if folder.starts_with(source) {
            outcome.failures.push((
                source.clone(),
                t("A folder cannot go inside itself.").to_string(),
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
                    tf!(
                        "What has its name could not go to the Recycle Bin: {}",
                        reason
                    ),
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
                            tf!("It was copied, but the original stayed: {}", error),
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
    fn a_copy_goes_through_a_path_longer_than_the_old_limit() {
        let folder = scratch("long");
        let mut deep = folder.clone();
        for level in 0..5 {
            deep.push(format!(
                "{level}-a-folder-with-a-name-of-about-sixty-characters-to-go-deep"
            ));
        }
        fs::create_dir_all(&deep).unwrap();
        assert!(deep.as_os_str().len() > 300);
        fs::write(deep.join("crate.txt"), b"tea").unwrap();
        let to = deep.join("hold");
        fs::create_dir(&to).unwrap();

        let outcome = transfer(
            Kind::Copy,
            &[deep.join("crate.txt")],
            &to,
            Clash::KeepBoth,
            &Progress::default(),
        );
        let copied = fs::read(to.join("crate.txt"));
        fs::remove_dir_all(&folder).unwrap();

        assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
        assert_eq!(copied.unwrap(), b"tea");
    }

    #[test]
    fn a_share_has_no_recycle_bin() {
        assert_eq!(
            volume_of(Path::new(r"\\server\hold\crates\tea.txt")),
            Some(PathBuf::from(r"\\server\hold\"))
        );
        assert_eq!(
            volume_of(Path::new(r"C:\crates")),
            Some(PathBuf::from(r"C:\"))
        );
        assert_eq!(volume_of(Path::new("crates")), None);

        let far = PathBuf::from(r"\\localhost\C$\crates\tea.txt");
        assert!(!has_bin(&far));
        let (place, lost) = without_bin(std::slice::from_ref(&far)).unwrap();
        assert_eq!(place, r"\\localhost\C$");
        assert_eq!(lost, [far]);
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

    #[test]
    fn several_get_a_name_from_a_pattern_or_a_replacement() {
        let names = [
            ("IMG_0412.JPG".to_string(), false),
            ("img_0413.jpg".to_string(), false),
            ("img.d".to_string(), true),
        ];
        assert_eq!(
            new_names(&names, "", "Trip ##"),
            ["Trip 01.JPG", "Trip 02.jpg", "Trip 03"]
        );
        assert_eq!(
            new_names(&names, "", "# *"),
            ["1 IMG_0412.JPG", "2 img_0413.jpg", "3 img.d"]
        );
        assert_eq!(
            new_names(&names, "img_", "Trip "),
            ["Trip 0412.JPG", "Trip 0413.jpg", "img.d"]
        );
        assert_eq!(
            new_names(&names, ".jpg", ""),
            ["IMG_0412", "img_0413", "img.d"]
        );
        let untouched: Vec<String> = names.iter().map(|(name, _)| name.clone()).collect();
        assert_eq!(new_names(&names, "", ""), untouched);
    }

    #[test]
    fn a_name_that_cannot_be_given_says_why() {
        let old = ["a.txt", "b.txt", "c.txt", "d.txt"].map(|name| (name.to_string(), false));
        let new = ["same.txt", "SAME.txt", "c.txt", "Kept.txt"].map(String::from);
        let others = HashSet::from(["kept.txt".to_string()]);
        let problems = rename_problems(&old, &new, &others);
        assert!(problems[0].is_some() && problems[1].is_some());
        assert_eq!(problems[2], None);
        assert!(problems[3].is_some());

        let shifted = ["b.txt", "c.txt", "d.txt", "e.txt"].map(String::from);
        assert!(
            rename_problems(&old, &shifted, &others)
                .iter()
                .all(Option::is_none)
        );
        assert!(rename_problems(&old[..1], &["a?.txt".to_string()], &others)[0].is_some());
    }

    #[test]
    fn several_renamed_at_once_can_swap_and_shift() {
        let folder = scratch("bulk");
        let at = |name: &str| folder.join("to").join(name);
        for name in ["1.txt", "2.txt", "3.txt", "x.txt"] {
            fs::write(at(name), name).unwrap();
        }
        let (done, failures) = rename_all(&[
            (at("1.txt"), "2.txt".to_string()),
            (at("2.txt"), "3.txt".to_string()),
            (at("3.txt"), "1.txt".to_string()),
        ]);
        assert!(failures.is_empty());
        assert_eq!(done.len(), 3);
        assert_eq!(fs::read_to_string(at("2.txt")).unwrap(), "1.txt");
        assert_eq!(fs::read_to_string(at("3.txt")).unwrap(), "2.txt");
        assert_eq!(fs::read_to_string(at("1.txt")).unwrap(), "3.txt");

        let (done, failures) = rename_all(&[
            (at("1.txt"), "x.txt".to_string()),
            (at("2.txt"), "Two.txt".to_string()),
        ]);
        assert_eq!(done, [(at("2.txt"), at("Two.txt"))]);
        assert_eq!(failures.len(), 1);
        assert_eq!(fs::read_to_string(at("1.txt")).unwrap(), "3.txt");
        assert_eq!(fs::read_to_string(at("x.txt")).unwrap(), "x.txt");
        assert_eq!(fs::read_dir(folder.join("to")).unwrap().count(), 4);
        fs::remove_dir_all(&folder).unwrap();
    }
}
