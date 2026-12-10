//! The log of what Estiba deleted and how much each deletion took, kept
//! between runs as one line of JSON per deletion. None of this knows about
//! GPUI.

use std::{
    collections::HashSet,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

/// How many items a deletion keeps by name: the largest. The rest are
/// counted, and their size is in the total.
pub const ITEMS_KEPT: usize = 200;
/// How many deletions the log keeps: the newest.
pub const ENTRIES_KEPT: usize = 500;
/// The file is cut back to [`ENTRIES_KEPT`] once it runs this far over.
const SLACK: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub path: PathBuf,
    pub size: u64,
    pub is_dir: bool,
}

/// One deletion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// When, in milliseconds since 1970. It also tells deletions apart.
    pub at: u64,
    /// False for what went to the Recycle Bin.
    pub permanently: bool,
    /// The size of everything that went, listed or not.
    pub freed: u64,
    pub items: Vec<Item>,
    /// How many items went beyond the listed ones.
    #[serde(default)]
    pub more: u64,
}

impl Entry {
    pub fn new(at: SystemTime, permanently: bool, mut items: Vec<Item>) -> Entry {
        let freed = items.iter().map(|item| item.size).sum();
        items.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
        let more = items.len().saturating_sub(ITEMS_KEPT) as u64;
        items.truncate(ITEMS_KEPT);
        Entry {
            at: millis(at),
            permanently,
            freed,
            items,
            more,
        }
    }

    pub fn count(&self) -> u64 {
        self.items.len() as u64 + self.more
    }

    pub fn when(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(self.at)
    }
}

pub fn millis(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// What `path` holds right now. Called just before it is deleted, and for
/// what an undo brought back. A link counts as nothing: deleting it frees
/// nothing of what it points to.
pub fn measure(path: &Path) -> Item {
    let info = fs::symlink_metadata(path).ok();
    let is_dir = info.as_ref().is_some_and(|info| info.is_dir());
    let size = match &info {
        Some(info) if info.file_type().is_symlink() => 0,
        Some(info) if info.is_dir() => size_inside(path),
        Some(info) => info.len(),
        None => 0,
    };
    Item {
        path: path.to_path_buf(),
        size,
        is_dir,
    }
}

fn size_inside(folder: &Path) -> u64 {
    let mut total = 0;
    let mut pending = vec![folder.to_path_buf()];
    while let Some(current) = pending.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                pending.push(entry.path());
            } else if let Ok(info) = entry.metadata() {
                total += info.len();
            }
        }
    }
    total
}

/// Reads the log, oldest first. A line that cannot be read is skipped, so
/// that one bad write does not lose the rest.
pub fn read(file: &Path) -> Vec<Entry> {
    fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// [`read`], and cuts the file back when it has grown past what is kept.
pub fn load(file: &Path) -> Vec<Entry> {
    let mut entries = read(file);
    if entries.len() > ENTRIES_KEPT + SLACK {
        entries.drain(..entries.len() - ENTRIES_KEPT);
        let _ = write_all(file, &entries);
    }
    entries
}

pub fn append(file: &Path, entry: &Entry) -> io::Result<()> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut line = serde_json::to_string(entry)?;
    line.push('\n');
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)?
        .write_all(line.as_bytes())
}

fn write_all(file: &Path, entries: &[Entry]) -> io::Result<()> {
    let mut text = String::new();
    for entry in entries {
        text.push_str(&serde_json::to_string(entry)?);
        text.push('\n');
    }
    fs::write(file, text)
}

/// Takes what an undo brought back from the Recycle Bin out of the deletion
/// made at `at`. A deletion with nothing left leaves the log. Returns
/// whether anything changed.
pub fn restore(entries: &mut Vec<Entry>, at: u64, back: &[Item]) -> bool {
    let Some(index) = entries
        .iter()
        .position(|entry| entry.at == at && !entry.permanently)
    else {
        return false;
    };
    if back.is_empty() {
        return false;
    }
    let entry = &mut entries[index];
    let returned: HashSet<&Path> = back.iter().map(|item| item.path.as_path()).collect();
    let listed = entry.items.len();
    entry
        .items
        .retain(|item| !returned.contains(item.path.as_path()));
    let unlisted = back.len() - (listed - entry.items.len()).min(back.len());
    entry.more = entry.more.saturating_sub(unlisted as u64);
    entry.freed = entry
        .freed
        .saturating_sub(back.iter().map(|item| item.size).sum());
    if entry.count() == 0 {
        entries.remove(index);
    }
    true
}

/// [`restore`] on the file. It reads the file again first, so that what
/// another window of Estiba logged meanwhile stays.
pub fn amend(file: &Path, at: u64, back: &[Item]) -> io::Result<()> {
    let mut entries = read(file);
    if restore(&mut entries, at, back) {
        write_all(file, &entries)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str, size: u64) -> Item {
        Item {
            path: PathBuf::from(path),
            size,
            is_dir: false,
        }
    }

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn an_entry_keeps_the_largest_and_counts_the_rest() {
        let items = (0..ITEMS_KEPT as u64 + 50)
            .map(|index| item(&format!("C:/demo/{index}.tmp"), index))
            .collect();
        let entry = Entry::new(at(10), true, items);
        assert_eq!(entry.at, 10_000);
        assert_eq!(entry.items.len(), ITEMS_KEPT);
        assert_eq!(entry.more, 50);
        assert_eq!(entry.count(), ITEMS_KEPT as u64 + 50);
        assert_eq!(entry.items[0].size, ITEMS_KEPT as u64 + 49);
        assert_eq!(entry.freed, (0..ITEMS_KEPT as u64 + 50).sum::<u64>());
    }

    #[test]
    fn the_file_survives_a_round_trip_and_a_bad_line() {
        let file =
            std::env::temp_dir().join(format!("estiba-deleted-{}.jsonl", std::process::id()));
        let _ = fs::remove_file(&file);
        let first = Entry::new(at(1), false, vec![item("C:/demo/a.iso", 300)]);
        let second = Entry::new(at(2), true, vec![item("C:/demo/b.zip", 20)]);
        append(&file, &first).unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(b"{ cut short\n")
            .unwrap();
        append(&file, &second).unwrap();
        assert_eq!(read(&file), [first.clone(), second.clone()]);

        amend(&file, first.at, &first.items).unwrap();
        assert_eq!(read(&file), [second]);
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn a_long_file_is_cut_back_to_the_newest() {
        let file =
            std::env::temp_dir().join(format!("estiba-deleted-long-{}.jsonl", std::process::id()));
        let entries: Vec<Entry> = (0..(ENTRIES_KEPT + SLACK + 1) as u64)
            .map(|index| Entry::new(at(index), true, vec![item("C:/demo/a", 1)]))
            .collect();
        write_all(&file, &entries).unwrap();
        let loaded = load(&file);
        assert_eq!(loaded.len(), ENTRIES_KEPT);
        assert_eq!(loaded.last(), entries.last());
        assert_eq!(read(&file).len(), ENTRIES_KEPT);
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn an_undo_takes_back_what_it_restored() {
        let recycled = Entry::new(
            at(5),
            false,
            vec![
                item("C:/demo/a", 100),
                item("C:/demo/b", 40),
                item("C:/demo/c", 2),
            ],
        );
        let for_good = Entry::new(at(5), true, vec![item("C:/demo/z", 7)]);
        let mut entries = vec![for_good.clone(), recycled];

        assert!(!restore(&mut entries, 4_000, &[item("C:/demo/a", 100)]));
        assert!(restore(&mut entries, 5_000, &[item("C:/demo/b", 40)]));
        assert_eq!(entries[1].freed, 102);
        assert_eq!(entries[1].count(), 2);

        assert!(restore(
            &mut entries,
            5_000,
            &[item("C:/demo/a", 100), item("C:/demo/c", 2)]
        ));
        assert_eq!(entries, [for_good]);
    }

    #[test]
    fn an_undo_counts_down_what_was_not_listed() {
        let items = (0..ITEMS_KEPT as u64 + 2)
            .map(|index| item(&format!("C:/demo/{index:04}.tmp"), 10))
            .collect();
        let mut entries = vec![Entry::new(at(1), false, items)];
        assert_eq!(entries[0].more, 2);
        let unlisted = item(&format!("C:/demo/{:04}.tmp", ITEMS_KEPT + 1), 10);
        assert!(restore(&mut entries, 1_000, &[unlisted]));
        assert_eq!(entries[0].more, 1);
        assert_eq!(entries[0].items.len(), ITEMS_KEPT);
        assert_eq!(entries[0].freed, (ITEMS_KEPT as u64 + 1) * 10);
    }

    #[test]
    fn measures_a_file_and_a_folder() {
        let dir =
            std::env::temp_dir().join(format!("estiba-deleted-measure-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("inner/deep")).unwrap();
        fs::write(dir.join("a.bin"), vec![0u8; 30]).unwrap();
        fs::write(dir.join("inner/deep/b.bin"), vec![0u8; 12]).unwrap();

        let folder = measure(&dir);
        assert!(folder.is_dir);
        assert_eq!(folder.size, 42);
        let file = measure(&dir.join("a.bin"));
        assert_eq!((file.is_dir, file.size), (false, 30));
        assert_eq!(measure(&dir.join("missing")).size, 0);
        fs::remove_dir_all(&dir).unwrap();
    }
}
