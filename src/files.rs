//! Reading folders, drives and file metadata.

use std::{
    ffi::OsStr,
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf, Prefix},
    time::SystemTime,
};

use chrono::{DateTime, Local};
use gpui::SharedString;
use serde::{Deserialize, Serialize};
use windows::{
    Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    },
    core::PCWSTR,
};

use crate::{
    lang::{en, t, tf},
    listing::{self, NOT_ON_THIS_DISK},
    theme::Category,
};

const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: SharedString,
    pub path: PathBuf,
    pub is_dir: bool,
    /// Logical size in bytes. Zero for folders; folder sizes come from a scan.
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
    /// Kept somewhere else, such as OneDrive, and fetched when it is read.
    /// Nothing reads one unless the user asks for the file itself.
    pub cloud: bool,
    pub category: Category,
}

/// Lists a folder: folders first, then files, each group by name ignoring case.
pub fn read_dir(path: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(path)? {
        let Ok(item) = item else { continue };
        let Ok(meta) = item.metadata() else { continue };
        let name = item.file_name().to_string_lossy().into_owned();
        let attributes = meta.file_attributes();
        let is_dir = meta.is_dir();
        entries.push(Entry {
            category: if is_dir {
                Category::Other
            } else {
                Category::from_name(&name)
            },
            name: name.into(),
            path: item.path(),
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            modified: meta.modified().ok(),
            hidden: attributes & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0,
            cloud: attributes & NOT_ON_THIS_DISK != 0,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| compare_names(&a.name, &b.name))
    });
    Ok(entries)
}

/// One file or folder, described the way [`read_dir`] describes it.
pub fn entry_at(path: &Path) -> Option<Entry> {
    let meta = fs::symlink_metadata(path).ok()?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    let is_dir = meta.is_dir();
    Some(Entry {
        category: if is_dir {
            Category::Other
        } else {
            Category::from_name(&name)
        },
        name: name.into(),
        path: path.to_path_buf(),
        is_dir,
        size: if is_dir { 0 } else { meta.len() },
        modified: meta.modified().ok(),
        hidden: meta.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0,
        cloud: meta.file_attributes() & NOT_ON_THIS_DISK != 0,
    })
}

/// What the current column is ordered by. Folders always come first.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    #[default]
    Name,
    Size,
    Date,
    Type,
}

impl SortKey {
    pub const ALL: [SortKey; 4] = [SortKey::Name, SortKey::Size, SortKey::Date, SortKey::Type];

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => t("Name"),
            SortKey::Size => t("Size"),
            SortKey::Date => t("Date"),
            SortKey::Type => t("Type"),
        }
    }

    /// Whether this order starts from the top when first chosen: the largest
    /// and the newest are what people look for.
    pub fn starts_descending(self) -> bool {
        matches!(self, SortKey::Size | SortKey::Date)
    }
}

/// How a pane lays out the folder it shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// The folder between its parent and a preview.
    #[default]
    Columns,
    /// One row for each entry, with its date, type and size in columns.
    Details,
    /// A picture for each entry.
    Grid,
}

impl Layout {
    pub fn next(self) -> Layout {
        match self {
            Layout::Columns => Layout::Details,
            Layout::Details => Layout::Grid,
            Layout::Grid => Layout::Columns,
        }
    }
}

/// What an entry is, in words: `PDF file`, `Folder`.
pub fn kind(entry: &Entry) -> String {
    if entry.is_dir {
        return t("Folder").to_string();
    }
    match entry.name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => {
            tf!("{} file", extension.to_uppercase())
        }
        _ => t("File").to_string(),
    }
}

fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => extension.to_lowercase(),
        _ => String::new(),
    }
}

/// Orders two entries of one folder. `sizes` are the sizes the rows show, so
/// that a folder measured by a scan sorts by what it holds.
pub fn compare_entries(
    key: SortKey,
    descending: bool,
    a: (&Entry, Option<u64>),
    b: (&Entry, Option<u64>),
) -> std::cmp::Ordering {
    let by_name = || compare_names(&a.0.name, &b.0.name);
    let by_key = match key {
        SortKey::Name => by_name(),
        SortKey::Size => a.1.cmp(&b.1),
        SortKey::Date => a.0.modified.cmp(&b.0.modified),
        SortKey::Type => extension(&a.0.name).cmp(&extension(&b.0.name)),
    };
    let by_key = if descending { by_key.reverse() } else { by_key };
    b.0.is_dir.cmp(&a.0.is_dir).then(by_key).then_with(by_name)
}

pub fn compare_names(a: &str, b: &str) -> std::cmp::Ordering {
    let lower = |s: &str| s.chars().flat_map(char::to_lowercase).collect::<String>();
    lower(a).cmp(&lower(b)).then_with(|| a.cmp(b))
}

#[derive(Clone, Debug)]
pub struct Drive {
    /// Root path, for example `C:\`.
    pub root: PathBuf,
    pub letter: char,
    pub label: String,
    pub file_system: String,
    pub total: u64,
    pub free: u64,
    pub removable: bool,
    /// A drive on another machine, which may take long to answer, or never.
    pub far: bool,
    /// An NTFS drive of this computer, which can be measured from its file
    /// table.
    pub has_file_table: bool,
}

impl Drive {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }

    pub fn display_name(&self) -> String {
        if self.label.is_empty() {
            tf!("Local disk ({}:)", self.letter)
        } else {
            format!("{} ({}:)", self.label, self.letter)
        }
    }
}

pub fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// The drives of this computer, or the network drives: `far` says which.
/// Listing the first asks nothing of another machine.
pub fn drives(far: bool) -> Vec<Drive> {
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for index in 0..26u8 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let letter = (b'A' + index) as char;
        let root = PathBuf::from(format!("{letter}:\\"));
        let root_wide = wide(root.as_os_str());
        let root_ptr = PCWSTR(root_wide.as_ptr());
        let kind = unsafe { GetDriveTypeW(root_ptr) };
        if !matches!(kind, DRIVE_REMOVABLE | DRIVE_FIXED | DRIVE_REMOTE)
            || (kind == DRIVE_REMOTE) != far
        {
            continue;
        }
        let Some((free, total)) = disk_space(&root) else {
            continue;
        };
        let mut label = [0u16; 261];
        let mut file_system = [0u16; 261];
        let _ = unsafe {
            GetVolumeInformationW(
                root_ptr,
                Some(&mut label),
                None,
                None,
                None,
                Some(&mut file_system),
            )
        };
        let file_system = from_wide(&file_system);
        drives.push(Drive {
            root,
            letter,
            label: from_wide(&label),
            has_file_table: file_system == "NTFS" && kind != DRIVE_REMOTE,
            file_system,
            total,
            free,
            removable: kind == DRIVE_REMOVABLE,
            far,
        });
    }
    drives
}

/// Free and total bytes of the volume that holds `path`.
/// What to call a scanned place in a sentence: the folder's own name, the
/// drive, or all of them for the empty path.
/// Whether a path is on another machine: a share, a network drive with a
/// letter, or WSL. Finding out asks nothing of that machine.
pub fn is_far(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
            unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_REMOTE }
        }
        _ => false,
    }
}

/// The drive or the share a path is on, as the user knows it: `C:` or
/// `\\server\share`.
pub fn volume_name(path: &Path) -> String {
    let root = path.ancestors().last().unwrap_or(path);
    root.to_string_lossy().trim_end_matches('\\').to_string()
}

pub fn place_name(root: &Path) -> String {
    if root.as_os_str().is_empty() {
        return t("all drives").into();
    }
    match root.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => root.display().to_string(),
    }
}

/// Free and total bytes of the volume `path` is on.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let path_wide = listing::wide(path);
    let mut free = 0u64;
    let mut total = 0u64;
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(path_wide.as_ptr()),
            None,
            Some(&mut total),
            Some(&mut free),
        )
    }
    .ok()?;
    Some((free, total))
}

pub struct Bookmark {
    pub label: &'static str,
    pub icon: &'static str,
    pub path: PathBuf,
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\"))
}

pub fn bookmarks() -> Vec<Bookmark> {
    let home = home_dir();
    let candidates = [
        (en!("Home"), "icons/house.svg", home.clone()),
        (en!("Desktop"), "icons/monitor.svg", home.join("Desktop")),
        (
            en!("Downloads"),
            "icons/download.svg",
            home.join("Downloads"),
        ),
        (
            en!("Documents"),
            "icons/file-text.svg",
            home.join("Documents"),
        ),
        (en!("Pictures"), "icons/image.svg", home.join("Pictures")),
        (en!("Videos"), "icons/film.svg", home.join("Videos")),
        (en!("Music"), "icons/music.svg", home.join("Music")),
    ];
    candidates
        .into_iter()
        .filter(|(_, _, path)| path.is_dir())
        .map(|(label, icon, path)| Bookmark { label, icon, path })
        .collect()
}

/// Sizes the way Explorer shows them: binary units, three significant digits.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 999.5 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 99.95 {
        format!("{value:.0} {}", UNITS[unit])
    } else if value >= 9.995 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

pub fn format_count(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A length of time as a player shows it: `0:07`, `4:06`, `1:02:45`.
pub fn format_duration(seconds: f64) -> String {
    let seconds = if seconds.is_finite() {
        seconds.max(0.) as u64
    } else {
        0
    };
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// A number of things in the language in force: `1 file`, `2,100 files`.
pub fn plural(count: u64, one: &'static str, many: &'static str) -> String {
    if count == 1 {
        format!("1 {}", t(one))
    } else {
        format!("{} {}", format_count(count), t(many))
    }
}

pub fn format_time(time: Option<SystemTime>) -> String {
    match time {
        Some(time) => DateTime::<Local>::from(time)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        None => String::new(),
    }
}

pub fn format_date(time: Option<SystemTime>) -> String {
    match time {
        Some(time) => DateTime::<Local>::from(time).format("%Y-%m-%d").to_string(),
        None => String::new(),
    }
}

pub fn format_clock(time: SystemTime) -> String {
    DateTime::<Local>::from(time).format("%H:%M").to_string()
}

/// The folder chain from the drive root down to `path`, for the breadcrumb.
pub fn ancestors(path: &Path) -> Vec<(String, PathBuf)> {
    let mut chain: Vec<(String, PathBuf)> = path
        .ancestors()
        .map(|ancestor| {
            let label = match ancestor.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => ancestor
                    .to_string_lossy()
                    .trim_end_matches('\\')
                    .to_string(),
            };
            (label, ancestor.to_path_buf())
        })
        .collect();
    chain.reverse();
    chain
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(format_duration(0.), "0:00");
        assert_eq!(format_duration(7.9), "0:07");
        assert_eq!(format_duration(246.), "4:06");
        assert_eq!(format_duration(3765.), "1:02:45");
        assert_eq!(format_duration(f64::NAN), "0:00");
    }

    #[test]
    fn a_share_is_far_and_a_disk_is_not() {
        assert!(is_far(Path::new(r"\\server\hold\crates")));
        assert!(is_far(Path::new(r"\\wsl.localhost\Ubuntu\home")));
        assert!(!is_far(Path::new("crates")));
        assert_eq!(
            volume_name(Path::new(r"\\server\hold\crates")),
            r"\\server\hold"
        );
        assert_eq!(volume_name(Path::new(r"C:\crates\tea")), "C:");
    }

    #[test]
    fn a_file_that_is_not_on_this_disk_says_so() {
        use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, SetFileAttributesW};

        let dir = std::env::temp_dir().join(format!("estiba-cloud-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("here.txt"), b"tea").unwrap();
        fs::write(dir.join("away.txt"), b"salt").unwrap();
        let away = wide(dir.join("away.txt").as_os_str());
        unsafe { SetFileAttributesW(PCWSTR(away.as_ptr()), FILE_ATTRIBUTE_OFFLINE) }.unwrap();

        let listed = read_dir(&dir).unwrap();
        let alone = entry_at(&dir.join("away.txt")).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        let cloud: Vec<(&str, bool)> = listed
            .iter()
            .map(|entry| (&*entry.name, entry.cloud))
            .collect();
        assert_eq!(cloud, [("away.txt", true), ("here.txt", false)]);
        assert!(alone.cloud);
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1024), "1.00 KB");
        assert_eq!(format_size(1536), "1.50 KB");
        assert_eq!(format_size(10 * 1024 * 1024), "10.0 MB");
        assert_eq!(format_size(113 * 1024 * 1024 * 1024), "113 GB");
        assert_eq!(format_size(1000 * 1024), "0.98 MB");
    }

    #[test]
    fn counts() {
        assert_eq!(format_count(7), "7");
        assert_eq!(format_count(1234), "1,234");
        assert_eq!(format_count(1234567), "1,234,567");
        assert_eq!(plural(1, "file", "files"), "1 file");
        assert_eq!(plural(2100, "file", "files"), "2,100 files");
    }

    #[test]
    fn breadcrumb() {
        let chain = ancestors(Path::new("C:\\Users\\ana\\Downloads"));
        let labels: Vec<&str> = chain.iter().map(|(label, _)| label.as_str()).collect();
        assert_eq!(labels, ["C:", "Users", "ana", "Downloads"]);
        assert_eq!(chain[0].1, PathBuf::from("C:\\"));
    }

    #[test]
    fn sort_orders() {
        let entry = |name: &str, is_dir: bool, age: u64| Entry {
            name: name.to_string().into(),
            path: PathBuf::from(name),
            is_dir,
            size: 0,
            modified: Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(age)),
            hidden: false,
            cloud: false,
            category: Category::Other,
        };
        let entries = [
            (entry("b.txt", false, 30), Some(10)),
            (entry("a.rs", false, 10), Some(300)),
            (entry("Zeta", true, 20), None),
            (entry("c.TXT", false, 40), Some(20)),
            (entry("alpha", true, 50), Some(5)),
        ];
        let sorted = |key, descending| {
            let mut order: Vec<usize> = (0..entries.len()).collect();
            order.sort_by(|&a, &b| {
                compare_entries(
                    key,
                    descending,
                    (&entries[a].0, entries[a].1),
                    (&entries[b].0, entries[b].1),
                )
            });
            order
                .into_iter()
                .map(|index| entries[index].0.name.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            sorted(SortKey::Name, false),
            ["alpha", "Zeta", "a.rs", "b.txt", "c.TXT"]
        );
        assert_eq!(
            sorted(SortKey::Name, true),
            ["Zeta", "alpha", "c.TXT", "b.txt", "a.rs"]
        );
        assert_eq!(
            sorted(SortKey::Size, true),
            ["alpha", "Zeta", "a.rs", "c.TXT", "b.txt"]
        );
        assert_eq!(
            sorted(SortKey::Date, true),
            ["alpha", "Zeta", "c.TXT", "b.txt", "a.rs"]
        );
        assert_eq!(
            sorted(SortKey::Type, false),
            ["alpha", "Zeta", "a.rs", "b.txt", "c.TXT"]
        );
    }

    #[test]
    fn folders_sort_first() {
        let dir = std::env::temp_dir().join(format!("estiba-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("zeta")).unwrap();
        fs::write(dir.join("Alpha.txt"), b"hello").unwrap();
        fs::write(dir.join("beta.rs"), b"fn main() {}").unwrap();
        let names: Vec<String> = read_dir(&dir)
            .unwrap()
            .into_iter()
            .map(|entry| entry.name.to_string())
            .collect();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names, ["zeta", "Alpha.txt", "beta.rs"]);
    }
}
