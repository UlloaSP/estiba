//! The folders the user has been in, each with how often and when, the
//! latest first, and which of them answer a few typed letters. Without GPUI.

use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

/// How many folders are remembered. Past that, the one that weighs least
/// is let go.
const KEPT: usize = 500;

const HOUR: u64 = 60 * 60;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Visit {
    pub path: PathBuf,
    /// How many times the user stopped there.
    pub visits: u32,
    /// When the last time was, in seconds since 1970.
    pub last: u64,
}

impl Visit {
    /// How much the folder is used: every visit counts, and for more the
    /// more recent the last one is. This is how zoxide weighs a folder.
    pub fn weight(&self, now: u64) -> f32 {
        let age = now.saturating_sub(self.last);
        let recency = match age {
            _ if age < HOUR => 4.,
            _ if age < DAY => 2.,
            _ if age < WEEK => 0.5,
            _ => 0.25,
        };
        self.visits as f32 * recency
    }
}

/// How well a folder answers the words that were typed, in small letters,
/// or `None` when it does not. The last word has to be in the folder's own
/// name, or in the name it goes by in the rail, and the ones before it in
/// the path of the folder it is in, in the order typed. A name that is the word counts for most, then one
/// that starts with it, then one with a word that does.
pub fn answers(words: &[String], path: &Path, label: &str) -> Option<f32> {
    let (last, before) = words.split_last()?;
    let name = name_of(path).to_lowercase();
    let label = label.to_lowercase();
    let fit = |name: &str| -> Option<f32> {
        let at = name.find(last.as_str())?;
        Some(if name == last {
            4.
        } else if at == 0 {
            3.
        } else if name[..at]
            .chars()
            .next_back()
            .is_some_and(|before| !before.is_alphanumeric())
        {
            2.
        } else {
            1.
        })
    };
    let fit = match (fit(&name), fit(&label)) {
        (Some(a), Some(b)) => a.max(b),
        (a, b) => a.or(b)?,
    };
    let way = path
        .parent()
        .map(|parent| parent.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let mut rest = way.as_str();
    for word in before {
        let at = rest.find(word.as_str())?;
        rest = &rest[at + word.len()..];
    }
    Some(fit)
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
        if self.folders.len() > KEPT {
            let lightest = self
                .folders
                .iter()
                .enumerate()
                .skip(1)
                .rev()
                .min_by(|(_, a), (_, b)| a.weight(at).total_cmp(&b.weight(at)))
                .map(|(index, _)| index);
            if let Some(lightest) = lightest {
                self.folders.remove(lightest);
            }
        }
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
        assert!(visited.forget(Path::new(r"C:\TWO")));
        assert!(!visited.forget(Path::new(r"C:\two")));
        assert_eq!(visited.folders.len(), 1);
    }

    #[test]
    fn past_the_limit_the_folder_that_weighs_least_goes() {
        let mut visited = Visited::default();
        // An old folder that was visited often outweighs newer ones seen once.
        for _ in 0..40 {
            visited.record(Path::new(r"C:\often"), 0);
        }
        for index in 0..KEPT + 20 {
            visited.record(
                &PathBuf::from(format!(r"C:\{index}")),
                2 * WEEK + index as u64,
            );
        }
        assert_eq!(visited.folders.len(), KEPT);
        assert_eq!(
            visited.folders[0].path,
            PathBuf::from(format!(r"C:\{}", KEPT + 19))
        );
        let kept = |name: &str| {
            visited
                .folders
                .iter()
                .any(|visit| visit.path == Path::new(name))
        };
        assert!(kept(r"C:\often"));
        assert!(!kept(r"C:\0") && !kept(r"C:\20") && kept(r"C:\21"));
    }

    #[test]
    fn a_folder_weighs_more_the_more_and_the_later_it_was_visited() {
        let visit = |visits, last| Visit {
            path: PathBuf::new(),
            visits,
            last,
        };
        let now = 10 * WEEK;
        assert_eq!(visit(3, now - 60).weight(now), 12.);
        assert_eq!(visit(3, now - 2 * HOUR).weight(now), 6.);
        assert_eq!(visit(3, now - 2 * DAY).weight(now), 1.5);
        assert_eq!(visit(3, now - 2 * WEEK).weight(now), 0.75);
        // A clock that went back does not make a visit old.
        assert_eq!(visit(1, now + 60).weight(now), 4.);
    }

    #[test]
    fn typed_words_find_a_folder_by_its_name_and_what_it_is_in() {
        let words = |text: &str| -> Vec<String> {
            text.split_whitespace().map(str::to_lowercase).collect()
        };
        let path = Path::new(r"D:\Work\estiba\design-notes");
        let fit = |text: &str| answers(&words(text), path, "design-notes");
        assert_eq!(fit("design-notes"), Some(4.));
        assert_eq!(fit("DES"), Some(3.));
        assert_eq!(fit("notes"), Some(2.));
        assert_eq!(fit("sign"), Some(1.));
        // The last word is for the name, the ones before for the way there.
        assert_eq!(fit("estiba"), None);
        assert_eq!(fit("work est des"), Some(3.));
        assert_eq!(fit("est work des"), None);
        assert_eq!(fit("des notes"), None);
        assert_eq!(fit(""), None);
        // A bookmark answers to the name the rail gives it.
        let home = Path::new(r"C:\Users\someone");
        assert_eq!(answers(&words("home"), home, "Home"), Some(4.));
        assert_eq!(answers(&words("some"), home, "Home"), Some(3.));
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
