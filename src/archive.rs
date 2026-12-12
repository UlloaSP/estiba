//! Archives read as folders: zip, 7z, and tar, plain or gzipped. What is in
//! one is listed without unpacking it, one entry of it is read into memory,
//! and all of it is handed over a file at a time to whoever unpacks it.
//! Nothing here knows about GPUI, and all of it is meant to run on a
//! background thread: a tar has to be read through to be listed, and so does
//! a 7z up to the entry that is asked for.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use chrono::TimeZone;

use crate::lang::{en, t};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zip,
    SevenZ,
    Tar,
    TarGz,
}

/// The kind of archive a name says it is.
pub fn kind_of(name: &str) -> Option<Kind> {
    let name = name.to_ascii_lowercase();
    let ends = |suffix: &str| name.len() > suffix.len() && name.ends_with(suffix);
    if ends(".zip") {
        Some(Kind::Zip)
    } else if ends(".7z") {
        Some(Kind::SevenZ)
    } else if ends(".tar.gz") || ends(".tgz") {
        Some(Kind::TarGz)
    } else if ends(".tar") {
        Some(Kind::Tar)
    } else {
        None
    }
}

fn kind_of_file(archive: &Path) -> Result<Kind, String> {
    archive
        .file_name()
        .and_then(|name| kind_of(&name.to_string_lossy()))
        .ok_or_else(|| t("This is not an archive Estiba can read.").to_string())
}

/// Something in an archive.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Where it is in the archive: its folders and its name with `/` between
    /// them, and none at either end.
    pub path: String,
    pub is_dir: bool,
    /// Its size once unpacked. For a folder, everything in it.
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// It takes a password to read.
    pub locked: bool,
}

impl Item {
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// The folder of the archive it is in. The top one is empty.
    pub fn folder(&self) -> &str {
        self.path.rfind('/').map_or("", |cut| &self.path[..cut])
    }
}

/// Everything in an archive, folders included, in the order of their paths.
/// A folder the archive does not list but has files in is there too.
pub fn list(archive: &Path) -> Result<Vec<Item>, String> {
    let found = match kind_of_file(archive)? {
        Kind::Zip => list_zip(archive),
        Kind::SevenZ => list_7z(archive),
        kind => list_tar(archive, kind),
    }?;
    Ok(finish(found))
}

/// The start of one file of an archive, `limit` bytes at most. `inner` is
/// the `path` of its [`Item`].
pub fn read(archive: &Path, inner: &str, limit: usize) -> Result<Vec<u8>, String> {
    match kind_of_file(archive)? {
        Kind::Zip => read_zip(archive, inner, limit),
        Kind::SevenZ => read_7z(archive, inner, limit),
        kind => read_tar(archive, kind, inner, limit),
    }
}

/// Reads an archive through and hands over each folder and each file of it
/// as it comes by, a file with its bytes. `take` answers whether to go on.
/// What [`list`] leaves out is left out here too, but nothing is put in
/// order, a folder the archive only implies is not handed over, and a file
/// that is there twice comes twice.
pub fn each(
    archive: &Path,
    take: &mut dyn FnMut(&Item, &mut dyn Read) -> io::Result<bool>,
) -> Result<(), String> {
    match kind_of_file(archive)? {
        Kind::Zip => each_zip(archive, take),
        Kind::SevenZ => each_7z(archive, take),
        kind => each_tar(archive, kind, take),
    }
}

/// What is directly in a folder of an archive. The top one is empty.
pub fn children<'a>(items: &'a [Item], folder: &'a str) -> impl Iterator<Item = &'a Item> {
    items.iter().filter(move |item| item.folder() == folder)
}

/// Whether an archive has that folder. It always has the top one.
pub fn has_folder(items: &[Item], folder: &str) -> bool {
    folder.is_empty()
        || items
            .binary_search_by(|item| item.path.as_str().cmp(folder))
            .is_ok_and(|at| items[at].is_dir)
}

/// Splits a path that goes into an archive: the archive, which is a file on
/// disk, and where in it the rest of the path leads. This asks the disk.
pub fn locate(path: &Path) -> Option<(PathBuf, String)> {
    let archive = path.ancestors().find(|ancestor| {
        ancestor
            .file_name()
            .is_some_and(|name| kind_of(&name.to_string_lossy()).is_some())
            && ancestor.is_file()
    })?;
    Some((archive.to_path_buf(), inside(archive, path)?))
}

/// Where in `archive` a path under it leads.
pub fn inside(archive: &Path, path: &Path) -> Option<String> {
    let rest = path.strip_prefix(archive).ok()?;
    let parts: Vec<String> = rest
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    Some(parts.join("/"))
}

/// A path of an archive as a path under the archive on disk.
pub fn on_disk(archive: &Path, inner: &str) -> PathBuf {
    let mut path = archive.to_path_buf();
    path.extend(inner.split('/').filter(|part| !part.is_empty()));
    path
}

fn said(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// A path as an archive gives it, with `/` between its parts. One that
/// climbs out of the archive, or has a part Windows cannot name, is left
/// out of the list.
fn tidy(raw: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in raw.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            part if part.contains(':') => return None,
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Puts what an archive lists in order, adds the folders it only implies,
/// and gives each folder the size of what is in it.
fn finish(found: Vec<Item>) -> Vec<Item> {
    let mut items: BTreeMap<String, Item> = BTreeMap::new();
    for mut item in found {
        // Two entries with one name: the first one stands.
        if !item.is_dir && items.contains_key(&item.path) {
            continue;
        }
        let mut end = item.path.len();
        while let Some(cut) = item.path[..end].rfind('/') {
            let above = &item.path[..cut];
            let folder = items.entry(above.to_string()).or_insert_with(|| Item {
                path: above.to_string(),
                is_dir: true,
                size: 0,
                modified: None,
                locked: false,
            });
            folder.is_dir = true;
            if !item.is_dir {
                folder.size += item.size;
            }
            end = cut;
        }
        if item.is_dir {
            item.size = 0;
        }
        match items.get_mut(&item.path) {
            // A folder that was made for what is in it, and is now listed.
            Some(known) => known.modified = known.modified.or(item.modified),
            None => {
                items.insert(item.path.clone(), item);
            }
        }
    }
    items.into_values().collect()
}

fn list_zip(archive: &Path) -> Result<Vec<Item>, String> {
    let file = File::open(archive).map_err(said)?;
    let zip = zip::ZipArchive::new(BufReader::new(file)).map_err(said)?;
    let mut items = Vec::with_capacity(zip.len());
    for index in 0..zip.len() {
        let Ok(entry) = zip.by_index_data(index) else {
            continue;
        };
        let Some(path) = entry.name().ok().and_then(|name| tidy(&name)) else {
            continue;
        };
        // A link is left out, as in a tar: there is nothing of its own in it.
        if entry.is_symlink() {
            continue;
        }
        items.push(Item {
            path,
            is_dir: entry.is_dir(),
            size: entry.size(),
            modified: entry.last_modified().and_then(zip_time),
            locked: entry.encrypted(),
        });
    }
    Ok(items)
}

/// A zip keeps the time on the clock of whoever made it.
fn zip_time(time: zip::DateTime) -> Option<SystemTime> {
    let day = chrono::NaiveDate::from_ymd_opt(
        i32::from(time.year()),
        u32::from(time.month()),
        u32::from(time.day()),
    )?;
    let moment = day.and_hms_opt(
        u32::from(time.hour()),
        u32::from(time.minute()),
        u32::from(time.second()),
    )?;
    let local = chrono::Local.from_local_datetime(&moment).earliest()?;
    Some(SystemTime::from(local))
}

fn read_zip(archive: &Path, inner: &str, limit: usize) -> Result<Vec<u8>, String> {
    let file = File::open(archive).map_err(said)?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(said)?;
    let index = (0..zip.len())
        .find(|&index| {
            zip.by_index_data(index).is_ok_and(|entry| {
                !entry.is_dir()
                    && entry.name().ok().and_then(|name| tidy(&name)).as_deref() == Some(inner)
            })
        })
        .ok_or_else(not_there)?;
    let entry = zip.by_index(index).map_err(said)?;
    start_of(entry, limit)
}

fn each_zip(
    archive: &Path,
    take: &mut dyn FnMut(&Item, &mut dyn Read) -> io::Result<bool>,
) -> Result<(), String> {
    let file = File::open(archive).map_err(said)?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(said)?;
    for index in 0..zip.len() {
        let item = {
            let Ok(entry) = zip.by_index_data(index) else {
                continue;
            };
            let Some(path) = entry.name().ok().and_then(|name| tidy(&name)) else {
                continue;
            };
            if entry.is_symlink() {
                continue;
            }
            Item {
                path,
                is_dir: entry.is_dir(),
                size: entry.size(),
                modified: entry.last_modified().and_then(zip_time),
                locked: entry.encrypted(),
            }
        };
        if item.locked {
            return Err(t(LOCKED).to_string());
        }
        let mut entry = zip.by_index(index).map_err(said)?;
        if !take(&item, &mut entry).map_err(said)? {
            break;
        }
    }
    Ok(())
}

fn item_of_7z(entry: &sevenz_rust2::ArchiveEntry) -> Option<Item> {
    if entry.is_anti_item {
        return None;
    }
    Some(Item {
        path: tidy(&entry.name)?,
        is_dir: entry.is_directory,
        size: entry.size,
        modified: entry
            .has_last_modified_date
            .then(|| SystemTime::from(entry.last_modified_date)),
        locked: false,
    })
}

fn list_7z(archive: &Path) -> Result<Vec<Item>, String> {
    let read = sevenz_rust2::Archive::open(archive).map_err(said)?;
    Ok(read.files.iter().filter_map(item_of_7z).collect())
}

fn each_7z(
    archive: &Path,
    take: &mut dyn FnMut(&Item, &mut dyn Read) -> io::Result<bool>,
) -> Result<(), String> {
    let mut reader = sevenz_rust2::ArchiveReader::open(archive, sevenz_rust2::Password::empty())
        .map_err(said)?;
    reader
        .for_each_entries_with_decision(|entry, data| {
            let Some(item) = item_of_7z(entry) else {
                return Ok(sevenz_rust2::EntryDecision::Continue);
            };
            Ok(if take(&item, data)? {
                sevenz_rust2::EntryDecision::Continue
            } else {
                sevenz_rust2::EntryDecision::Stop
            })
        })
        .map_err(said)
}

fn read_7z(archive: &Path, inner: &str, limit: usize) -> Result<Vec<u8>, String> {
    let mut reader = sevenz_rust2::ArchiveReader::open(archive, sevenz_rust2::Password::empty())
        .map_err(said)?;
    let mut found = None;
    reader
        .for_each_entries_with_decision(|entry, data| {
            if entry.is_directory || tidy(&entry.name).as_deref() != Some(inner) {
                return Ok(sevenz_rust2::EntryDecision::Continue);
            }
            let mut bytes = Vec::new();
            data.take(limit as u64).read_to_end(&mut bytes)?;
            found = Some(bytes);
            Ok(sevenz_rust2::EntryDecision::Stop)
        })
        .map_err(said)?;
    found.ok_or_else(not_there)
}

fn tar_of(archive: &Path, kind: Kind) -> Result<tar::Archive<Box<dyn Read>>, String> {
    let file = BufReader::new(File::open(archive).map_err(said)?);
    let bytes: Box<dyn Read> = match kind {
        Kind::TarGz => Box::new(flate2::read::MultiGzDecoder::new(file)),
        _ => Box::new(file),
    };
    Ok(tar::Archive::new(bytes))
}

/// Links and devices are left out: there is nothing of theirs to read.
fn tar_path<R: Read>(entry: &tar::Entry<'_, R>) -> Option<(String, bool)> {
    let kind = entry.header().entry_type();
    if !(kind.is_dir() || kind.is_file() || kind.is_contiguous() || kind.is_gnu_sparse()) {
        return None;
    }
    let path = tidy(&String::from_utf8_lossy(&entry.path_bytes()))?;
    Some((path, kind.is_dir()))
}

fn item_of_tar<R: Read>(entry: &tar::Entry<'_, R>) -> Option<Item> {
    let (path, is_dir) = tar_path(entry)?;
    let modified = entry.header().mtime().ok();
    Some(Item {
        path,
        is_dir,
        size: entry.size(),
        modified: modified.map(|seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)),
        locked: false,
    })
}

fn list_tar(archive: &Path, kind: Kind) -> Result<Vec<Item>, String> {
    let mut items = Vec::new();
    each_tar(archive, kind, &mut |item, _| {
        items.push(item.clone());
        Ok(true)
    })?;
    Ok(items)
}

fn each_tar(
    archive: &Path,
    kind: Kind,
    take: &mut dyn FnMut(&Item, &mut dyn Read) -> io::Result<bool>,
) -> Result<(), String> {
    let mut tar = tar_of(archive, kind)?;
    for entry in tar.entries().map_err(said)? {
        let mut entry = entry.map_err(said)?;
        let Some(item) = item_of_tar(&entry) else {
            continue;
        };
        if !take(&item, &mut entry).map_err(said)? {
            break;
        }
    }
    Ok(())
}

fn read_tar(archive: &Path, kind: Kind, inner: &str, limit: usize) -> Result<Vec<u8>, String> {
    let mut tar = tar_of(archive, kind)?;
    for entry in tar.entries().map_err(said)? {
        let entry = entry.map_err(said)?;
        if tar_path(&entry).is_some_and(|(path, is_dir)| !is_dir && path == inner) {
            return start_of(entry, limit);
        }
    }
    Err(not_there())
}

fn start_of(data: impl Read, limit: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    data.take(limit as u64)
        .read_to_end(&mut bytes)
        .map_err(said)?;
    Ok(bytes)
}

const LOCKED: &str = en!("It is locked with a password, and Estiba does not ask for one.");

fn not_there() -> String {
    t("The archive has no such file.").to_string()
}

#[cfg(test)]
pub mod tests {
    use std::{fs, io::Write};

    use super::*;

    /// What every archive of the tests holds: a file at the top, a folder
    /// the archive lists with a file in it, and a folder it only implies.
    pub const FILES: [(&str, &[u8]); 3] = [
        ("readme.txt", b"stowed"),
        ("src/main.rs", b"fn main() {}\n"),
        ("deep/down/data.bin", &[7; 300]),
    ];

    pub fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("estiba-archive-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub fn write_zip(path: &Path) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.add_directory("src/", options).unwrap();
        for (name, bytes) in FILES {
            zip.start_file(name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    pub fn write_tar(to: impl Write) {
        let mut tar = tar::Builder::new(to);
        let mut folder = tar::Header::new_gnu();
        folder.set_entry_type(tar::EntryType::Directory);
        folder.set_size(0);
        folder.set_mode(0o755);
        folder.set_mtime(1_700_000_000);
        tar.append_data(&mut folder, "src/", std::io::empty())
            .unwrap();
        for (name, bytes) in FILES {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(1_700_000_000);
            tar.append_data(&mut header, name, bytes).unwrap();
        }
        tar.into_inner().unwrap().flush().unwrap();
    }

    pub fn write_7z(path: &Path) {
        let mut writer = sevenz_rust2::ArchiveWriter::create(path).unwrap();
        writer
            .push_archive_entry::<&[u8]>(sevenz_rust2::ArchiveEntry::new_directory("src"), None)
            .unwrap();
        for (name, bytes) in FILES {
            writer
                .push_archive_entry(sevenz_rust2::ArchiveEntry::new_file(name), Some(bytes))
                .unwrap();
        }
        writer.finish().unwrap();
    }

    fn check(archive: &Path) {
        let items = list(archive).unwrap();
        let shown: Vec<(&str, bool, u64)> = items
            .iter()
            .map(|item| (item.path.as_str(), item.is_dir, item.size))
            .collect();
        assert_eq!(
            shown,
            [
                ("deep", true, 300),
                ("deep/down", true, 300),
                ("deep/down/data.bin", false, 300),
                ("readme.txt", false, 6),
                ("src", true, 13),
                ("src/main.rs", false, 13),
            ],
            "{}",
            archive.display()
        );
        let top: Vec<&str> = children(&items, "").map(Item::name).collect();
        assert_eq!(top, ["deep", "readme.txt", "src"]);
        let below: Vec<&str> = children(&items, "deep/down").map(Item::name).collect();
        assert_eq!(below, ["data.bin"]);
        assert!(has_folder(&items, "") && has_folder(&items, "deep/down"));
        assert!(!has_folder(&items, "readme.txt") && !has_folder(&items, "nowhere"));

        assert_eq!(read(archive, "readme.txt", 1024).unwrap(), b"stowed");
        assert_eq!(read(archive, "src/main.rs", 2).unwrap(), b"fn");
        assert_eq!(read(archive, "deep/down/data.bin", 1024).unwrap(), [7; 300]);
        assert!(read(archive, "src", 16).is_err());
        assert!(read(archive, "missing.txt", 16).is_err());
    }

    #[test]
    fn a_zip_lists_and_reads_like_a_folder() {
        let dir = scratch("zip");
        write_zip(&dir.join("hold.zip"));
        check(&dir.join("hold.zip"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_tar_lists_and_reads_like_a_folder_gzipped_or_not() {
        let dir = scratch("tar");
        write_tar(File::create(dir.join("hold.tar")).unwrap());
        check(&dir.join("hold.tar"));
        for name in ["hold.tar.gz", "hold.TGZ"] {
            let packed = File::create(dir.join(name)).unwrap();
            let mut gz = flate2::write::GzEncoder::new(packed, flate2::Compression::fast());
            write_tar(&mut gz);
            gz.finish().unwrap();
            check(&dir.join(name));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_7z_lists_and_reads_like_a_folder() {
        let dir = scratch("7z");
        write_7z(&dir.join("hold.7z"));
        check(&dir.join("hold.7z"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_name_says_which_archives_can_be_read() {
        assert_eq!(kind_of("Photos.ZIP"), Some(Kind::Zip));
        assert_eq!(kind_of("backup.7z"), Some(Kind::SevenZ));
        assert_eq!(kind_of("src.tar"), Some(Kind::Tar));
        assert_eq!(kind_of("src.tar.gz"), Some(Kind::TarGz));
        assert_eq!(kind_of("src.tgz"), Some(Kind::TarGz));
        assert_eq!(kind_of("notes.gz"), None);
        assert_eq!(kind_of("film.rar"), None);
        assert_eq!(kind_of(".zip"), None);
    }

    #[test]
    fn a_path_that_climbs_out_of_the_archive_is_not_listed() {
        assert_eq!(tidy("./a/b/"), Some("a/b".to_string()));
        assert_eq!(tidy(r"a\b.txt"), Some("a/b.txt".to_string()));
        assert_eq!(tidy("/etc/passwd"), Some("etc/passwd".to_string()));
        assert_eq!(tidy("../outside.txt"), None);
        assert_eq!(tidy("a/../../outside.txt"), None);
        assert_eq!(tidy("C:/Windows/system.ini"), None);
        assert_eq!(tidy("./"), None);
    }

    #[test]
    fn a_path_into_an_archive_is_split_at_the_archive() {
        let dir = scratch("locate");
        let archive = dir.join("hold.zip");
        write_zip(&archive);
        assert_eq!(locate(&archive), Some((archive.clone(), String::new())));
        assert_eq!(
            locate(&archive.join("deep").join("down")),
            Some((archive.clone(), "deep/down".to_string()))
        );
        assert_eq!(
            on_disk(&archive, "deep/down"),
            archive.join("deep").join("down")
        );
        assert_eq!(on_disk(&archive, ""), archive);
        // A folder with the name of an archive is a folder.
        let folder = dir.join("folder.zip");
        fs::create_dir(&folder).unwrap();
        assert_eq!(locate(&folder.join("inside")), None);
        assert_eq!(locate(&dir), None);
        fs::remove_dir_all(dir).unwrap();
    }
}
