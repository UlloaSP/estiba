//! The Recycle Bin: what is in it, putting items back where they were, and
//! deleting them for good. Nothing here knows about GPUI, and all of it is
//! meant to run on a background thread.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use windows::{
    Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW},
    core::PCWSTR,
};

use crate::lang::t;

/// Something in the Recycle Bin.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// The file Windows keeps it in while it is there, which tells it from
    /// every other item: two can come from the same place.
    pub id: PathBuf,
    pub name: String,
    /// The folder it was deleted from.
    pub from: PathBuf,
    pub deleted: SystemTime,
    pub is_dir: bool,
    /// For a folder, all that is in it.
    pub size: u64,
}

impl Item {
    /// Where it was, and where restoring puts it.
    pub fn original(&self) -> PathBuf {
        self.from.join(&self.name)
    }

    fn for_trash(&self) -> trash::TrashItem {
        let deleted = self.deleted.duration_since(SystemTime::UNIX_EPOCH);
        trash::TrashItem {
            id: self.id.clone().into_os_string(),
            name: self.name.clone().into(),
            original_parent: self.from.clone(),
            time_deleted: deleted.map_or(0, |elapsed| elapsed.as_secs() as i64),
        }
    }
}

/// Everything in the Recycle Bin of this user, on every drive.
pub fn list() -> Result<Vec<Item>, String> {
    let listed = trash::os_limited::list().map_err(|error| error.to_string())?;
    Ok(listed
        .into_iter()
        .map(|item| {
            let id = PathBuf::from(&item.id);
            let meta = fs::symlink_metadata(&id).ok();
            let is_dir = meta.as_ref().is_some_and(|meta| meta.is_dir());
            let size = record_of(&id)
                .and_then(|record| fs::read(record).ok())
                .and_then(|bytes| recorded_size(&bytes))
                .or(meta.filter(|_| !is_dir).map(|meta| meta.len()))
                .unwrap_or(0);
            Item {
                name: item.name.to_string_lossy().into_owned(),
                from: item.original_parent,
                deleted: SystemTime::UNIX_EPOCH
                    + Duration::from_secs(item.time_deleted.max(0) as u64),
                is_dir,
                size,
                id,
            }
        })
        .collect())
}

/// Beside each item, as `$R…`, Windows keeps a record of it as `$I…`.
fn record_of(id: &Path) -> Option<PathBuf> {
    let name = id.file_name()?.to_str()?;
    let rest = name.strip_prefix("$R")?;
    Some(id.with_file_name(format!("$I{rest}")))
}

/// The size a record gives for its item: eight bytes of version, then the
/// size, which for a folder counts everything in it.
fn recorded_size(record: &[u8]) -> Option<u64> {
    let version = u64::from_le_bytes(record.get(..8)?.try_into().ok()?);
    let size = u64::from_le_bytes(record.get(8..16)?.try_into().ok()?);
    matches!(version, 1 | 2).then_some(size)
}

/// How much the Recycle Bin holds and in how many items, on every drive.
pub fn total() -> Option<(u64, u64)> {
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..SHQUERYRBINFO::default()
    };
    unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.ok()?;
    Some((info.i64Size.max(0) as u64, info.i64NumItems.max(0) as u64))
}

#[derive(Debug, Default)]
pub struct Restored {
    /// What went back, and where it is now.
    pub back: Vec<(PathBuf, PathBuf)>,
    /// How many stayed in the bin because something has their name where
    /// they were.
    pub taken: usize,
    pub failures: Vec<(String, String)>,
}

/// Puts items back where they were deleted from. One whose place is taken
/// stays in the bin: nothing is overwritten and nothing gets another name.
pub fn restore(items: &[Item]) -> Restored {
    let mut restored = Restored::default();
    for item in items {
        let original = item.original();
        if fs::symlink_metadata(&original).is_ok() {
            restored.taken += 1;
            continue;
        }
        // The folder it was in may be gone too.
        let _ = fs::create_dir_all(&item.from);
        match trash::os_limited::restore_all([item.for_trash()]) {
            Ok(()) if fs::symlink_metadata(&original).is_ok() => {
                restored.back.push((item.id.clone(), original));
            }
            Ok(()) => restored
                .failures
                .push((item.name.clone(), t("Windows did not put it back.").into())),
            Err(error) => restored
                .failures
                .push((item.name.clone(), error.to_string())),
        }
    }
    restored
}

/// Deletes items of the Recycle Bin for good. Returns the ones that are
/// gone, and why the rest are not.
pub fn purge(items: &[Item]) -> (Vec<PathBuf>, Option<String>) {
    let failure = trash::os_limited::purge_all(items.iter().map(Item::for_trash))
        .err()
        .map(|error| error.to_string());
    let gone = items
        .iter()
        .filter(|item| fs::symlink_metadata(&item.id).is_err())
        .map(|item| item.id.clone())
        .collect();
    (gone, failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_gives_the_size_of_its_item() {
        let mut record = Vec::new();
        record.extend(2u64.to_le_bytes());
        record.extend(4_096u64.to_le_bytes());
        record.extend([0; 12]);
        assert_eq!(recorded_size(&record), Some(4_096));
        record[0] = 1;
        assert_eq!(recorded_size(&record), Some(4_096));
        record[0] = 7;
        assert_eq!(recorded_size(&record), None);
        assert_eq!(recorded_size(&record[..12]), None);

        assert_eq!(
            record_of(Path::new(r"C:\$Recycle.Bin\S-1-5-21\$RAB12CD.txt")),
            Some(PathBuf::from(r"C:\$Recycle.Bin\S-1-5-21\$IAB12CD.txt"))
        );
        assert_eq!(record_of(Path::new(r"C:\folder\notes.txt")), None);
    }

    // The bin of whoever is at the machine is only read, never changed.
    #[test]
    fn the_bin_lists_items_by_the_file_that_holds_them() {
        let items = list().unwrap();
        for item in &items {
            assert!(item.id.is_absolute());
            assert!(!item.name.is_empty());
        }
        let ids: std::collections::HashSet<&PathBuf> = items.iter().map(|item| &item.id).collect();
        assert_eq!(ids.len(), items.len());
        assert!(total().is_some());
    }
}
