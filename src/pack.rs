//! Making a zip out of files and folders, and unpacking an archive into a
//! folder. Nothing here knows about GPUI: both run on a background thread as
//! a job of the queue of copies and moves, with its progress, its pause and
//! its answer about a name that is taken.
//!
//! Like a copy, neither overwrites what is already there, and what either
//! leaves half done is taken away again. Unpacking writes plain files and
//! folders only, each below the one name it was given in the folder: no
//! link, and no path that climbs out.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, BufWriter, Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::SystemTime,
};

use chrono::{Datelike, Timelike};

use crate::{
    archive,
    lang::{t, tf, tn},
    listing::NOT_ON_THIS_DISK,
    ops::{self, Clash, Kind, Outcome, Progress},
};

/// How much is read at a time, and so how soon a pause is heard.
const CHUNK: usize = 128 * 1024;

/// From this size on a file is written to a zip in the form that has no
/// limit of 4 GB.
const BIG: u64 = 1 << 31;

type Recycle<'a> = &'a dyn Fn(&Path) -> Result<(), String>;

fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn stopped(progress: &Progress) -> bool {
    progress.cancel.load(Ordering::Relaxed)
}

fn show(progress: &Progress, path: &Path) {
    if let Ok(mut current) = progress.current.try_lock() {
        current.clear();
        current.push_str(&path.to_string_lossy());
    }
}

fn split(each: &[(PathBuf, PathBuf)]) -> Option<(Vec<PathBuf>, &Path)> {
    let (_, folder) = each.first()?;
    let sources = each.iter().map(|(source, _)| source.clone()).collect();
    Some((sources, folder))
}

/// What is in the way of a job of the queue, of whichever kind. A zip and
/// what is unpacked all go into the folder of the first source.
pub fn clashes_each(kind: Kind, each: &[(PathBuf, PathBuf)]) -> Vec<PathBuf> {
    match (kind, split(each)) {
        (Kind::Compress, Some((sources, folder))) => zip_clash(&sources, folder),
        (Kind::Extract, Some((sources, folder))) => unpack_clashes(&sources, folder),
        _ => ops::clashes_each(each),
    }
}

/// `clashes_each`, with one folder for all the sources.
pub fn clashes(kind: Kind, sources: &[PathBuf], folder: &Path) -> Vec<PathBuf> {
    match kind {
        Kind::Compress => zip_clash(sources, folder),
        Kind::Extract => unpack_clashes(sources, folder),
        _ => ops::clashes(sources, folder),
    }
}

/// Does a job of the queue, of whichever kind.
pub fn run(kind: Kind, each: &[(PathBuf, PathBuf)], clash: Clash, progress: &Progress) -> Outcome {
    match (kind, split(each)) {
        (Kind::Compress, Some((sources, folder))) => {
            compress_with(&sources, folder, clash, progress, &ops::recycle)
        }
        (Kind::Extract, Some((sources, folder))) => {
            extract_with(&sources, folder, clash, progress, &ops::recycle)
        }
        _ => ops::transfer_each(kind, each, clash, progress),
    }
}

/// What the status bar says once a zip is made or an archive is unpacked.
/// `None` for a copy or a move, which have their own words.
pub fn notice(kind: Kind, outcome: &Outcome) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let count = outcome.done.len() as u64;
    match kind {
        Kind::Compress => parts.push(match outcome.done.first() {
            Some((_, zip)) => tf!("Made {}.", name_of(zip)),
            None if outcome.cancelled => t("Cancelled. No zip was made.").to_string(),
            None if outcome.skipped > 0 => {
                t("No zip was made, because its name was taken.").to_string()
            }
            None if outcome.failures.is_empty() => {
                t("No zip was made: there was nothing to put in it.").to_string()
            }
            None => t("No zip was made.").to_string(),
        }),
        Kind::Extract => {
            match outcome.done.as_slice() {
                [] if outcome.cancelled => {
                    parts.push(format!("{} {}", t("Cancelled."), kind.nothing()));
                }
                [] if outcome.failures.is_empty() && outcome.skipped == 0 => {
                    parts.push(kind.nothing().to_string());
                }
                [] => {}
                // Seen from inside an archive, it lands out of sight.
                [(_, one)] => parts.push(match one.parent() {
                    Some(folder) => {
                        tf!("Extracted {} into {}.", name_of(one), name_of(folder))
                    }
                    None => tf!("Extracted {}.", name_of(one)),
                }),
                [(_, one), ..] => parts.push(match one.parent() {
                    Some(folder) => tn!(
                        count,
                        "Extracted {} item into {}.",
                        "Extracted {} items into {}.",
                        name_of(folder)
                    ),
                    None => kind.did(count),
                }),
            }
            if outcome.cancelled && count > 0 {
                parts.push(t("Cancelled before the rest.").to_string());
            }
            if outcome.skipped > 0 {
                parts.push(tn!(
                    outcome.skipped,
                    "{} item stayed in the archive because the name was taken.",
                    "{} items stayed in the archive because the name was taken."
                ));
            }
        }
        _ => return None,
    }
    if outcome.renamed > 0 {
        parts.push(match kind {
            Kind::Compress => t("It got a number because the name was taken.").to_string(),
            _ => tn!(
                outcome.renamed,
                "{} item got a number because the name was taken.",
                "{} items got a number because the name was taken."
            ),
        });
    }
    if !outcome.replaced.is_empty() {
        parts.push(tn!(
            outcome.replaced.len(),
            "{} item went to the Recycle Bin to make room.",
            "{} items went to the Recycle Bin to make room."
        ));
    }
    if outcome.links_skipped > 0 {
        parts.push(tn!(
            outcome.links_skipped,
            "{} folder link was left out.",
            "{} folder links were left out."
        ));
    }
    if outcome.cloud_skipped > 0 {
        parts.push(tn!(
            outcome.cloud_skipped,
            "{} file in the cloud was left out: Estiba does not download them.",
            "{} files in the cloud were left out: Estiba does not download them."
        ));
    }
    match outcome.failures.as_slice() {
        [] => {}
        [(path, reason)] => parts.push(format!("{}: {reason}", name_of(path))),
        [(path, reason), ..] => parts.push(tf!(
            "{} problems. The first, {}: {}",
            outcome.failures.len(),
            name_of(path),
            reason
        )),
    }
    Some(parts.join(" "))
}

/// What taking a zip or an unpacking back says, once what it made is in
/// the Recycle Bin.
pub fn undone(kind: Kind, gone: u64) -> Option<String> {
    match kind {
        Kind::Compress => Some(t("Moved the zip that was made to the Recycle Bin.").to_string()),
        Kind::Extract => Some(tn!(
            gone,
            "Moved what was extracted to the Recycle Bin: {} item.",
            "Moved what was extracted to the Recycle Bin: {} items."
        )),
        _ => None,
    }
}

/// A file or a folder on its way into a zip.
struct Going {
    from: PathBuf,
    /// Its place in the zip, with `/` between its parts.
    inner: String,
    is_dir: bool,
    size: u64,
    modified: Option<SystemTime>,
}

/// The name of the zip made of `sources` in `folder`: that of the one item
/// it holds, or that of the folder when it holds several.
pub fn zip_name(sources: &[PathBuf], folder: &Path) -> String {
    let base = match sources {
        [one] => {
            let name = name_of(one);
            match name.rsplit_once('.') {
                Some((stem, _)) if !stem.is_empty() && !one.is_dir() => stem.to_string(),
                _ => name,
            }
        }
        _ => folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| t("Archive").to_string()),
    };
    format!("{base}.zip")
}

/// The file that has the name the zip would take. An item that is going
/// into the zip does not count: it is never replaced by it.
fn zip_clash(sources: &[PathBuf], folder: &Path) -> Vec<PathBuf> {
    let there = folder.join(zip_name(sources, folder));
    if exists(&there) && !sources.contains(&there) {
        vec![there]
    } else {
        Vec::new()
    }
}

/// Lists `from` and all below it for the zip. An error comes with the path
/// it was met at.
fn gather(
    from: &Path,
    inner: String,
    plan: &mut Vec<Going>,
    outcome: &mut Outcome,
    progress: &Progress,
) -> Result<(), (PathBuf, io::Error)> {
    let at = |error: io::Error| (from.to_path_buf(), error);
    if stopped(progress) {
        return Err(at(io::ErrorKind::Interrupted.into()));
    }
    let mut meta = fs::symlink_metadata(from).map_err(at)?;
    if meta.file_type().is_symlink() {
        // A junction or a folder link points somewhere else, and going
        // through it could loop. A link to a file goes in as that file.
        if from.is_dir() {
            outcome.links_skipped += 1;
            return Ok(());
        }
        meta = fs::metadata(from).map_err(at)?;
    }
    let modified = meta.modified().ok();
    if meta.is_dir() {
        plan.push(Going {
            from: from.to_path_buf(),
            inner: inner.clone(),
            is_dir: true,
            size: 0,
            modified,
        });
        for item in fs::read_dir(from).map_err(at)? {
            let item = item.map_err(at)?;
            let below = format!("{inner}/{}", item.file_name().to_string_lossy());
            gather(&item.path(), below, plan, outcome, progress)?;
        }
    } else if meta.file_attributes() & NOT_ON_THIS_DISK != 0 {
        // Reading it would download it.
        outcome.cloud_skipped += 1;
    } else {
        plan.push(Going {
            from: from.to_path_buf(),
            inner,
            is_dir: false,
            size: meta.len(),
            modified,
        });
    }
    Ok(())
}

/// A zip keeps the time on the clock of whoever made it.
fn zip_time(time: SystemTime) -> Option<zip::DateTime> {
    let local = chrono::DateTime::<chrono::Local>::from(time);
    zip::DateTime::from_date_and_time(
        u16::try_from(local.year()).ok()?,
        local.month() as u8,
        local.day() as u8,
        local.hour() as u8,
        local.minute() as u8,
        local.second() as u8,
    )
    .ok()
}

fn zip_error(error: zip::result::ZipError) -> io::Error {
    match error {
        zip::result::ZipError::Io(error) => error,
        other => io::Error::other(other),
    }
}

fn write_zip(
    file: fs::File,
    target: &Path,
    plan: &[Going],
    progress: &Progress,
) -> Result<(), (PathBuf, io::Error)> {
    let to = |error: io::Error| (target.to_path_buf(), error);
    let mut zip = zip::ZipWriter::new(BufWriter::new(file));
    let mut chunk = vec![0u8; CHUNK];
    for going in plan {
        let at = |error: io::Error| (going.from.clone(), error);
        progress.wait();
        if stopped(progress) {
            return Err(at(io::ErrorKind::Interrupted.into()));
        }
        let mut options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(going.size >= BIG);
        if let Some(time) = going.modified.and_then(zip_time) {
            options = options.last_modified_time(time);
        }
        if going.is_dir {
            zip.add_directory(going.inner.as_str(), options)
                .map_err(|error| to(zip_error(error)))?;
            continue;
        }
        show(progress, &going.from);
        let mut from = fs::File::open(&going.from).map_err(at)?;
        zip.start_file(going.inner.as_str(), options)
            .map_err(|error| to(zip_error(error)))?;
        loop {
            progress.wait();
            if stopped(progress) {
                return Err(at(io::ErrorKind::Interrupted.into()));
            }
            let read = match from.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(at(error)),
            };
            zip.write_all(&chunk[..read]).map_err(to)?;
            progress.done.fetch_add(read as u64, Ordering::Relaxed);
        }
    }
    let mut written = zip.finish().map_err(|error| to(zip_error(error)))?;
    written.flush().map_err(to)
}

/// Makes one zip of `sources` in `folder`, named by [`zip_name`]. `clash`
/// says what happens when that name is taken. A file that cannot be read
/// leaves no zip at all: one that lacks a file without saying so would be
/// worse.
fn compress_with(
    sources: &[PathBuf],
    folder: &Path,
    clash: Clash,
    progress: &Progress,
    recycle: Recycle,
) -> Outcome {
    let mut outcome = Outcome::default();
    let mut plan = Vec::new();
    let mut names = HashSet::new();
    for source in sources {
        let problem = match source.file_name() {
            None => Some(t("A drive cannot be compressed.")),
            Some(name) if !names.insert(name.to_string_lossy().to_lowercase()) => {
                Some(t("Two items of one name cannot go into the same zip."))
            }
            Some(_) => None,
        };
        if let Some(problem) = problem {
            outcome.failures.push((source.clone(), problem.to_string()));
            return outcome;
        }
        if let Err((path, error)) =
            gather(source, name_of(source), &mut plan, &mut outcome, progress)
        {
            outcome.cancelled = stopped(progress);
            if !outcome.cancelled {
                outcome.failures.push((path, ops::describe(&error)));
            }
            return outcome;
        }
    }
    if plan.is_empty() {
        return outcome;
    }

    let there = folder.join(zip_name(sources, folder));
    if exists(&there) && clash != Clash::KeepBoth && !sources.contains(&there) {
        if clash == Clash::Skip {
            outcome.skipped += 1;
            return outcome;
        }
        if let Err(reason) = recycle(&there) {
            outcome.failures.push((
                there,
                tf!(
                    "It has the name of the zip and could not go to the Recycle Bin: {}",
                    reason
                ),
            ));
            return outcome;
        }
        outcome.replaced.push(there.clone());
    }
    let target = ops::free_name(folder, &name_of(&there), false);
    if target != there {
        outcome.renamed += 1;
    }
    progress
        .total
        .store(plan.iter().map(|going| going.size).sum(), Ordering::Relaxed);
    let file = match fs::File::create_new(&target) {
        Ok(file) => file,
        Err(error) => {
            outcome.failures.push((target, ops::describe(&error)));
            return outcome;
        }
    };
    match write_zip(file, &target, &plan, progress) {
        Ok(()) => outcome.done.push((sources[0].clone(), target)),
        Err((path, error)) => {
            let _ = fs::remove_file(&target);
            if !stopped(progress) {
                outcome.failures.push((path, ops::describe(&error)));
            }
        }
    }
    outcome.cancelled = stopped(progress);
    outcome
}

/// One thing to take out of an archive.
struct Pick {
    /// What was asked for: the archive, or a path that goes into it.
    source: PathBuf,
    /// Where in the archive it is. Empty for all of it.
    inner: String,
    /// The name it gets in the folder.
    name: String,
    is_dir: bool,
    size: u64,
}

/// What comes out of one archive.
struct Unpacking {
    archive: PathBuf,
    picks: Vec<Pick>,
    /// What was asked for and is not in the archive.
    missing: Vec<PathBuf>,
}

/// The name of an archive without what says it is one.
fn stem_of(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let stem = [".tar.gz", ".tgz", ".zip", ".7z", ".tar"]
        .iter()
        .find(|suffix| lower.ends_with(*suffix))
        .map_or(name, |suffix| &name[..name.len() - suffix.len()])
        .trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        t("Archive").to_string()
    } else {
        stem.to_string()
    }
}

/// The archives that `sources` come out of, in their order, and where in
/// each they are. A source that is an archive stands for all of it.
fn archives_of(sources: &[PathBuf]) -> Vec<(PathBuf, Vec<(PathBuf, String)>)> {
    let mut found: Vec<(PathBuf, Vec<(PathBuf, String)>)> = Vec::new();
    let mut places: HashMap<PathBuf, usize> = HashMap::new();
    for source in sources {
        let (archive, inner) = match archive::locate(source) {
            Some(place) => place,
            None => (source.clone(), String::new()),
        };
        let place = *places.entry(archive.clone()).or_insert_with(|| {
            found.push((archive, Vec::new()));
            found.len() - 1
        });
        found[place].1.push((source.clone(), inner));
    }
    found
}

/// Reads what an archive holds and settles what comes out of it. All of an
/// archive that has one thing at its top is that thing. All of one that has
/// several is a folder with the name of the archive, so that they do not
/// scatter among what is already in the folder.
fn unpacking(archive: &Path, wanted: Vec<(PathBuf, String)>) -> Result<Unpacking, String> {
    let meta = fs::metadata(archive).map_err(|error| ops::describe(&error))?;
    if meta.file_attributes() & NOT_ON_THIS_DISK != 0 {
        return Err(t(
            "It is in the cloud, not on this disk. Open it or copy it, and it comes down.",
        )
        .to_string());
    }
    let items = archive::list(archive)?;
    let mut unpacking = Unpacking {
        archive: archive.to_path_buf(),
        picks: Vec::new(),
        missing: Vec::new(),
    };
    for (source, inner) in wanted {
        let of = |item: &archive::Item, source: PathBuf| Pick {
            source,
            inner: item.path.clone(),
            name: item.name().to_string(),
            is_dir: item.is_dir,
            size: item.size,
        };
        if inner.is_empty() {
            let mut top = archive::children(&items, "");
            unpacking.picks.push(match (top.next(), top.next()) {
                (Some(only), None) => of(only, source),
                _ => Pick {
                    source,
                    inner,
                    name: stem_of(&name_of(archive)),
                    is_dir: true,
                    size: items
                        .iter()
                        .filter(|item| !item.is_dir)
                        .map(|item| item.size)
                        .sum(),
                },
            });
        } else {
            match items.binary_search_by(|item| item.path.as_str().cmp(&inner)) {
                Ok(at) => unpacking.picks.push(of(&items[at], source)),
                Err(_) => unpacking.missing.push(source),
            }
        }
    }
    Ok(unpacking)
}

fn unpack_clashes(sources: &[PathBuf], folder: &Path) -> Vec<PathBuf> {
    archives_of(sources)
        .into_iter()
        .filter_map(|(archive, wanted)| unpacking(&archive, wanted).ok())
        .flat_map(|unpacking| unpacking.picks)
        .map(|pick| folder.join(pick.name))
        .filter(|there| exists(there))
        .collect()
}

/// Unpacks `sources` into `folder`: archives, or paths that go into one.
/// `clash` says what happens to what comes out under a name that is taken.
fn extract_with(
    sources: &[PathBuf],
    folder: &Path,
    clash: Clash,
    progress: &Progress,
    recycle: Recycle,
) -> Outcome {
    let mut outcome = Outcome::default();
    let mut work = Vec::new();
    for (archive, wanted) in archives_of(sources) {
        if stopped(progress) {
            break;
        }
        match unpacking(&archive, wanted) {
            Ok(unpacking) => {
                for source in &unpacking.missing {
                    outcome.failures.push((
                        source.clone(),
                        t("The archive no longer has it.").to_string(),
                    ));
                }
                work.push(unpacking);
            }
            Err(reason) => outcome.failures.push((archive, reason)),
        }
    }
    progress.total.store(
        work.iter()
            .flat_map(|unpacking| &unpacking.picks)
            .map(|pick| pick.size)
            .sum(),
        Ordering::Relaxed,
    );
    // What this run has put in the folder is never what a later archive of
    // the same run replaces.
    let mut made = HashSet::new();
    for unpacking in work {
        progress.wait();
        if stopped(progress) {
            break;
        }
        unpack(
            unpacking,
            folder,
            clash,
            progress,
            recycle,
            &mut made,
            &mut outcome,
        );
    }
    outcome.cancelled = stopped(progress);
    outcome
}

/// Where a pick lands in the folder.
struct Landing {
    source: PathBuf,
    target: PathBuf,
    /// Its place among the picks.
    order: usize,
    /// Something of it is on disk, and it is this run that put it there.
    begun: bool,
}

/// How much of a path of an archive is the pick it belongs to: the longest
/// of its folders, or all of it, that was picked.
fn picked(landings: &HashMap<String, Landing>, path: &str) -> Option<usize> {
    let mut end = path.len();
    loop {
        if landings.contains_key(&path[..end]) {
            return Some(end);
        }
        match path[..end].rfind('/') {
            Some(cut) => end = cut,
            None => return landings.contains_key("").then_some(0),
        }
    }
}

/// Writes what `data` gives into `file`. `false` when it was stopped.
fn pour(
    data: &mut dyn Read,
    mut file: &fs::File,
    chunk: &mut [u8],
    progress: &Progress,
) -> io::Result<bool> {
    loop {
        progress.wait();
        if stopped(progress) {
            return Ok(false);
        }
        let read = match data.read(chunk) {
            Ok(0) => return Ok(true),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        file.write_all(&chunk[..read])?;
        progress.done.fetch_add(read as u64, Ordering::Relaxed);
    }
}

fn unpack(
    unpacking: Unpacking,
    folder: &Path,
    clash: Clash,
    progress: &Progress,
    recycle: Recycle,
    made: &mut HashSet<PathBuf>,
    outcome: &mut Outcome,
) {
    let mut landings: HashMap<String, Landing> = HashMap::new();
    for (order, pick) in unpacking.picks.into_iter().enumerate() {
        let skip = |outcome: &mut Outcome, reason: String| {
            progress.done.fetch_add(pick.size, Ordering::Relaxed);
            outcome.failures.push((pick.source.clone(), reason));
        };
        if let Some(problem) = ops::name_problem(&pick.name) {
            skip(outcome, problem.to_string());
            continue;
        }
        let there = folder.join(&pick.name);
        if exists(&there) && clash != Clash::KeepBoth && !made.contains(&there) {
            if clash == Clash::Skip {
                progress.done.fetch_add(pick.size, Ordering::Relaxed);
                outcome.skipped += 1;
                continue;
            }
            if let Err(reason) = recycle(&there) {
                skip(
                    outcome,
                    tf!(
                        "What has its name could not go to the Recycle Bin: {}",
                        reason
                    ),
                );
                continue;
            }
            outcome.replaced.push(there.clone());
        }
        let target = ops::free_name(folder, &pick.name, pick.is_dir);
        if target != there {
            outcome.renamed += 1;
        }
        // A folder is made now, so that all that is written is below a
        // folder that was not there before.
        if pick.is_dir
            && let Err(error) = fs::create_dir(&target)
        {
            skip(outcome, ops::describe(&error));
            continue;
        }
        made.insert(target.clone());
        landings.insert(
            pick.inner,
            Landing {
                source: pick.source,
                target,
                order,
                begun: pick.is_dir,
            },
        );
    }
    if landings.is_empty() {
        return;
    }

    // Files of the archive that could not be written and were passed over.
    let mut left = 0u64;
    let mut chunk = vec![0u8; CHUNK];
    let read = archive::each(&unpacking.archive, &mut |item, data| {
        progress.wait();
        if stopped(progress) {
            return Ok(false);
        }
        let Some(cut) = picked(&landings, &item.path) else {
            return Ok(true);
        };
        let Some(landing) = landings.get_mut(&item.path[..cut]) else {
            return Ok(true);
        };
        let mut to = landing.target.clone();
        for part in item.path[cut..].split('/').filter(|part| !part.is_empty()) {
            // A name Windows cannot give a file, or would quietly change.
            if ops::name_problem(part).is_some() {
                left += 1;
                return Ok(true);
            }
            to.push(part);
        }
        if item.is_dir {
            fs::create_dir_all(&to)?;
            return Ok(true);
        }
        if let Some(above) = to.parent() {
            fs::create_dir_all(above)?;
        }
        // Never over a file that is there: the second of two with one name
        // is passed over.
        let file = match fs::File::create_new(&to) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                left += 1;
                return Ok(true);
            }
            Err(error) => return Err(error),
        };
        landing.begun = true;
        show(progress, &to);
        if !pour(data, &file, &mut chunk, progress)? {
            return Ok(false);
        }
        if let Some(time) = item.modified {
            let _ = file.set_modified(time);
        }
        Ok(true)
    });

    let mut landings: Vec<Landing> = landings.into_values().collect();
    landings.sort_by_key(|landing| landing.order);
    if read.is_err() || stopped(progress) {
        // Half of an archive is worse than none of it, and what was written
        // is this run's alone.
        for landing in landings.iter().filter(|landing| landing.begun) {
            let _ = if landing.target.is_dir() {
                fs::remove_dir_all(&landing.target)
            } else {
                fs::remove_file(&landing.target)
            };
            made.remove(&landing.target);
        }
        if let (Err(reason), false) = (read, stopped(progress)) {
            outcome.failures.push((unpacking.archive, reason));
        }
        return;
    }
    for landing in landings {
        if landing.begun {
            outcome.done.push((landing.source, landing.target));
        } else {
            outcome.failures.push((
                landing.source,
                t("The archive no longer has it.").to_string(),
            ));
        }
    }
    if left > 0 {
        outcome.failures.push((
            unpacking.archive,
            tn!(
                left,
                "{} file was left in it: the name is one Windows cannot use, or is there twice.",
                "{} files were left in it: the name is one Windows cannot use, or is there twice."
            ),
        ));
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, fs::File};

    use super::*;
    use crate::archive::tests::{FILES, scratch, write_7z, write_tar, write_zip};

    const NO_BIN: Recycle<'static> = &|_| Err("no bin in a test".to_string());

    fn compress(sources: &[PathBuf], folder: &Path, clash: Clash) -> Outcome {
        compress_with(sources, folder, clash, &Progress::default(), NO_BIN)
    }

    fn extract(sources: &[PathBuf], folder: &Path, clash: Clash) -> Outcome {
        extract_with(sources, folder, clash, &Progress::default(), NO_BIN)
    }

    fn holds_the_files(folder: &Path) {
        for (name, bytes) in FILES {
            assert_eq!(
                fs::read(archive::on_disk(folder, name)).unwrap(),
                bytes,
                "{name} in {}",
                folder.display()
            );
        }
    }

    #[test]
    fn a_zip_is_named_after_the_one_item_or_after_the_folder() {
        let dir = scratch("pack-name");
        fs::create_dir(dir.join("v1.2")).unwrap();
        fs::write(dir.join("notes.txt"), b"tea").unwrap();
        assert_eq!(zip_name(&[dir.join("notes.txt")], &dir), "notes.zip");
        assert_eq!(zip_name(&[dir.join("v1.2")], &dir), "v1.2.zip");
        assert_eq!(zip_name(&[dir.join(".env")], &dir), ".env.zip");
        assert_eq!(
            zip_name(&[dir.join("notes.txt"), dir.join("v1.2")], &dir),
            format!("{}.zip", name_of(&dir))
        );
        assert_eq!(zip_name(&[], Path::new(r"C:\")), "Archive.zip");
        assert_eq!(stem_of("Photos.TAR.GZ"), "Photos");
        assert_eq!(stem_of("src.tgz"), "src");
        assert_eq!(stem_of("odd. .zip"), "odd");
        assert_eq!(stem_of(". .7z"), "Archive");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_compressed_comes_out_as_it_went_in() {
        let dir = scratch("pack-round");
        let from = dir.join("from");
        for (name, bytes) in FILES {
            let path = archive::on_disk(&from, name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        fs::create_dir(from.join("empty")).unwrap();
        let sources: Vec<PathBuf> = ["deep", "empty", "readme.txt", "src"]
            .iter()
            .map(|name| from.join(name))
            .collect();

        let progress = Progress::default();
        let outcome = compress_with(&sources, &from, Clash::KeepBoth, &progress, NO_BIN);
        let zip = from.join("from.zip");
        assert_eq!(outcome.done, [(sources[0].clone(), zip.clone())]);
        assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
        assert_eq!(progress.total.load(Ordering::Relaxed), 319);
        assert_eq!(progress.done.load(Ordering::Relaxed), 319);
        let listed = archive::list(&zip).unwrap();
        assert!(
            listed
                .iter()
                .any(|item| item.path == "empty" && item.is_dir)
        );
        assert!(
            listed
                .iter()
                .all(|item| item.is_dir || item.modified.is_some())
        );

        // The name is taken now: asked again, the zip gets a number, or is
        // not made, or what is there goes to the bin first.
        assert_eq!(clashes(Kind::Compress, &sources, &from), vec![zip.clone()]);
        let again = compress(&sources, &from, Clash::KeepBoth);
        assert_eq!(again.done[0].1, from.join("from (2).zip"));
        assert_eq!(again.renamed, 1);
        let skipped = compress(&sources, &from, Clash::Skip);
        assert!(skipped.done.is_empty() && skipped.skipped == 1);
        let stuck = compress(&sources, &from, Clash::Replace);
        assert!(stuck.done.is_empty() && stuck.failures.len() == 1);
        let binned = RefCell::new(Vec::new());
        let replaced = compress_with(
            &sources,
            &from,
            Clash::Replace,
            &Progress::default(),
            &|path| {
                binned.borrow_mut().push(path.to_path_buf());
                fs::remove_file(path).map_err(|error| error.to_string())
            },
        );
        assert_eq!(*binned.borrow(), vec![zip.clone()]);
        assert_eq!(replaced.done[0].1, zip);
        assert_eq!(replaced.replaced, vec![zip.clone()]);

        // Several things at the top come out in a folder named after the zip.
        let out = dir.join("out");
        fs::create_dir(&out).unwrap();
        let unpacked = extract(std::slice::from_ref(&zip), &out, Clash::KeepBoth);
        assert_eq!(unpacked.done, [(zip.clone(), out.join("from"))]);
        holds_the_files(&out.join("from"));
        assert!(out.join("from").join("empty").is_dir());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_kind_of_archive_unpacks_whole_or_in_part() {
        let dir = scratch("pack-kinds");
        write_zip(&dir.join("hold.zip"));
        write_tar(File::create(dir.join("hold.tar")).unwrap());
        let packed = File::create(dir.join("hold.tar.gz")).unwrap();
        let mut gz = flate2::write::GzEncoder::new(packed, flate2::Compression::fast());
        write_tar(&mut gz);
        gz.finish().unwrap();
        write_7z(&dir.join("hold.7z"));

        for name in ["hold.zip", "hold.tar", "hold.tar.gz", "hold.7z"] {
            let archive = dir.join(name);
            let out = dir.join(format!("out-{name}"));
            fs::create_dir(&out).unwrap();
            let progress = Progress::default();
            let whole = extract_with(
                std::slice::from_ref(&archive),
                &out,
                Clash::KeepBoth,
                &progress,
                NO_BIN,
            );
            assert_eq!(whole.done, [(archive.clone(), out.join("hold"))], "{name}");
            assert!(whole.failures.is_empty(), "{name}: {:?}", whole.failures);
            assert_eq!(progress.done.load(Ordering::Relaxed), 319, "{name}");
            holds_the_files(&out.join("hold"));

            // A folder and a file of it, asked for by their paths into it.
            let part = dir.join(format!("part-{name}"));
            fs::create_dir(&part).unwrap();
            let sources = [archive.join("deep"), archive.join("src").join("main.rs")];
            let some = extract(&sources, &part, Clash::KeepBoth);
            assert_eq!(
                some.done,
                [
                    (sources[0].clone(), part.join("deep")),
                    (sources[1].clone(), part.join("main.rs")),
                ],
                "{name}"
            );
            assert_eq!(
                fs::read(part.join("deep").join("down").join("data.bin")).unwrap(),
                [7; 300]
            );
            assert_eq!(fs::read(part.join("main.rs")).unwrap(), b"fn main() {}\n");
            assert!(!part.join("readme.txt").exists() && !part.join("src").exists());
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_name_that_is_taken_is_kept_skipped_or_replaced() {
        let dir = scratch("pack-clash");
        let archive = dir.join("hold.zip");
        write_zip(&archive);
        let sources = [archive.clone()];
        fs::create_dir(dir.join("hold")).unwrap();
        fs::write(dir.join("hold").join("mine.txt"), b"mine").unwrap();

        assert_eq!(clashes(Kind::Extract, &sources, &dir), [dir.join("hold")]);
        let skipped = extract(&sources, &dir, Clash::Skip);
        assert!(skipped.done.is_empty() && skipped.skipped == 1);
        let kept = extract(&sources, &dir, Clash::KeepBoth);
        assert_eq!(kept.done, [(archive.clone(), dir.join("hold (2)"))]);
        assert_eq!(kept.renamed, 1);
        holds_the_files(&dir.join("hold (2)"));
        assert_eq!(
            fs::read(dir.join("hold").join("mine.txt")).unwrap(),
            b"mine"
        );

        // Without a bin to send it to, what is there stays and nothing
        // is unpacked over it.
        let stuck = extract(&sources, &dir, Clash::Replace);
        assert!(stuck.done.is_empty() && stuck.failures.len() == 1);
        assert_eq!(
            fs::read(dir.join("hold").join("mine.txt")).unwrap(),
            b"mine"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_is_written_outside_the_folder_it_was_given() {
        let dir = scratch("pack-hostile");
        let archive = dir.join("trap.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for name in [
            "../escaped.txt",
            "fine/../../escaped.txt",
            "C:/escaped.txt",
            "/rooted.txt",
            "fine/NUL",
            "fine/ends. ",
            "fine/kept.txt",
            // The same file again, in a spelling the writer lets through.
            "fine/./kept.txt",
            "fine/KEPT.TXT",
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(b"x").unwrap();
        }
        zip.finish().unwrap();
        let out = dir.join("out");
        fs::create_dir(&out).unwrap();

        let outcome = extract(std::slice::from_ref(&archive), &out, Clash::KeepBoth);
        assert_eq!(outcome.done, [(archive.clone(), out.join("trap"))]);
        assert!(!dir.join("escaped.txt").exists() && !out.join("escaped.txt").exists());
        let mut written: Vec<String> = fs::read_dir(out.join("trap").join("fine"))
            .unwrap()
            .map(|item| item.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        written.sort();
        assert_eq!(written, ["kept.txt"]);
        assert!(out.join("trap").join("rooted.txt").is_file());
        // The device name, the name with a space at its end and the two
        // that are the same file again.
        assert_eq!(outcome.failures.len(), 1, "{:?}", outcome.failures);
        assert!(
            outcome.failures[0].1.starts_with("4 files were left in it"),
            "{:?}",
            outcome.failures
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_stop_leaves_nothing_half_done() {
        let dir = scratch("pack-stop");
        let archive = dir.join("hold.zip");
        write_zip(&archive);
        let out = dir.join("out");
        fs::create_dir(&out).unwrap();
        fs::write(dir.join("notes.txt"), vec![3u8; 4000]).unwrap();
        let progress = Progress::default();
        progress.cancel.store(true, Ordering::Relaxed);

        let unpacked = extract_with(&[archive], &out, Clash::KeepBoth, &progress, NO_BIN);
        assert!(unpacked.cancelled && unpacked.done.is_empty() && unpacked.failures.is_empty());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        let zipped = compress_with(
            &[dir.join("notes.txt")],
            &out,
            Clash::KeepBoth,
            &progress,
            NO_BIN,
        );
        assert!(zipped.cancelled && zipped.done.is_empty() && zipped.failures.is_empty());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);

        // A broken archive, and one that is not there, say so.
        fs::write(dir.join("broken.zip"), b"not a zip").unwrap();
        let broken = extract(
            &[dir.join("broken.zip"), dir.join("gone.zip")],
            &out,
            Clash::KeepBoth,
        );
        assert_eq!(broken.failures.len(), 2);
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        assert_eq!(
            notice(Kind::Extract, &broken).unwrap().split(' ').next(),
            Some("2")
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
