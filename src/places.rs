//! The folders the user has been in, each with how often and when, from
//! which the recent ones are read. Without GPUI.

use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

/// How many folders are remembered. The one left alone longest goes first.
const KEPT: usize = 500;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Visit {
    pub path: PathBuf,
    /// How many times the user stopped there.
    pub visits: u32,
    /// When the last time was, in seconds since 1970.
    pub last: u64,
}

/// The folders the user stopped in, the latest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Visited {
    pub folders: Vec<Visit>,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Windows tells no capital from a small letter in a path, and a folder
/// typed with a `\` at its end is the same folder.
pub fn same(a: &Path, b: &Path) -> bool {
    let key = |path: &Path| {
        path.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    key(a) == key(b)
}

/// What to call a folder in a list: its name, or the drive for a root.
pub fn name_of(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.to_string_lossy().into_owned(),
    }
}

/// The end of a path that fits in `room` characters, cut at a folder when
/// one is near. The end is what tells two paths apart.
pub fn tail(path: &str, room: usize) -> String {
    let count = path.chars().count();
    if count <= room {
        return path.to_string();
    }
    let keep = room.saturating_sub(1).min(count);
    let start = path
        .char_indices()
        .nth(count - keep)
        .map_or(path.len(), |(index, _)| index);
    let kept = &path[start..];
    let kept = match kept.find('\\') {
        Some(at) if at < kept.len() / 2 => &kept[at..],
        _ => kept,
    };
    format!("\u{2026}{kept}")
}

impl Visited {
    /// Counts one more stop in `folder` and puts it first.
    pub fn record(&mut self, folder: &Path, at: u64) {
        let visits = match self.position(folder) {
            Some(index) => self.folders.remove(index).visits.saturating_add(1),
            None => 1,
        };
        self.folders.insert(
            0,
            Visit {
                path: folder.to_path_buf(),
                visits,
                last: at,
            },
        );
        self.folders.truncate(KEPT);
    }

    /// Returns whether it was there.
    pub fn forget(&mut self, folder: &Path) -> bool {
        match self.position(folder) {
            Some(index) => {
                self.folders.remove(index);
                true
            }
            None => false,
        }
    }

    fn position(&self, folder: &Path) -> Option<usize> {
        self.folders
            .iter()
            .position(|visit| same(&visit.path, folder))
    }

    /// The latest folders first, without `here`: nobody goes to where they
    /// already are.
    pub fn recent(&self, here: &Path) -> impl Iterator<Item = &PathBuf> {
        self.folders
            .iter()
            .map(|visit| &visit.path)
            .filter(move |path| !same(path, here))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_folder_comes_first_and_is_counted_once_per_stop() {
        let mut visited = Visited::default();
        visited.record(Path::new(r"C:\one"), 10);
        visited.record(Path::new(r"C:\two"), 20);
        visited.record(Path::new(r"c:\ONE\"), 30);
        assert_eq!(
            visited.folders,
            [
                Visit {
                    path: PathBuf::from(r"c:\ONE\"),
                    visits: 2,
                    last: 30
                },
                Visit {
                    path: PathBuf::from(r"C:\two"),
                    visits: 1,
                    last: 20
                },
            ]
        );
        let recent: Vec<_> = visited.recent(Path::new(r"C:\One")).collect();
        assert_eq!(recent, [Path::new(r"C:\two")]);

        assert!(visited.forget(Path::new(r"C:\TWO")));
        assert!(!visited.forget(Path::new(r"C:\two")));
        assert_eq!(visited.folders.len(), 1);
    }

    #[test]
    fn only_so_many_folders_are_kept() {
        let mut visited = Visited::default();
        for index in 0..KEPT + 20 {
            visited.record(&PathBuf::from(format!(r"C:\{index}")), index as u64);
        }
        assert_eq!(visited.folders.len(), KEPT);
        assert_eq!(
            visited.folders[0].path,
            PathBuf::from(format!(r"C:\{}", KEPT + 19))
        );
        assert_eq!(visited.folders[KEPT - 1].path, PathBuf::from(r"C:\20"));
    }

    #[test]
    fn a_long_path_keeps_its_end() {
        let path = r"C:\Users\someone\projects\estiba";
        assert_eq!(tail(path, 40), path);
        assert_eq!(tail(path, 20), "\u{2026}\\projects\\estiba");
        assert_eq!(tail("averylongfoldername", 8), "\u{2026}dername");
        assert_eq!(tail("abc", 0), "\u{2026}");
    }

    #[test]
    fn a_drive_is_called_by_its_root() {
        assert_eq!(name_of(Path::new(r"D:\")), r"D:\");
        assert_eq!(name_of(Path::new(r"D:\photos\2024")), "2024");
    }
}
