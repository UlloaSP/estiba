//! What Estiba remembers between runs, kept as JSON under the user's app data
//! folders: the settings, with the user's bookmarks, the session, which is
//! the tabs to open again, and the folders the user has been in. The log of
//! what was deleted lives next to the settings: `deleted.rs` reads and writes
//! it.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    files::{Layout, SortKey},
    places::Visited,
    update::Track,
};

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `None` follows the running build: a nightly stays on nightlies.
    pub update_track: Option<Track>,
    pub sort: SortKey,
    pub sort_descending: bool,
    /// The layout a new tab starts in: the one chosen last.
    pub layout: Layout,
    /// How loud previews play, from 0 to 1.
    pub volume: f64,
    /// The folders the user keeps in the rail, in the order they were added.
    pub bookmarks: Vec<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            update_track: None,
            sort: SortKey::default(),
            sort_descending: false,
            layout: Layout::default(),
            volume: 1.,
            bookmarks: Vec::new(),
        }
    }
}

/// The tabs, so that the next start opens them again, and the deletion list
/// when the start is a restart for an update. `cursors` and `beside` go by
/// the place in `tabs`, so that an older Estiba still reads the file.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<PathBuf>,
    pub active: usize,
    pub marks: Vec<PathBuf>,
    /// What the cursor of each tab was on.
    pub cursors: Vec<Option<PathBuf>>,
    /// The folder of the second pane, for each tab that shows two.
    pub beside: Vec<Option<PathBuf>>,
    /// Whether that pane is the one on the left.
    pub beside_on_left: Vec<bool>,
}

fn folder(variable: &str) -> Option<PathBuf> {
    let base = std::env::var_os(variable).filter(|value| !value.is_empty())?;
    Some(PathBuf::from(base).join("Estiba"))
}

/// Where the settings are kept, which is what tells one set of them from
/// another.
pub fn settings_folder() -> PathBuf {
    folder("APPDATA").unwrap_or_default()
}

fn settings_file() -> Option<PathBuf> {
    Some(folder("APPDATA")?.join("settings.json"))
}

fn session_file() -> Option<PathBuf> {
    Some(folder("LOCALAPPDATA")?.join("session.json"))
}

pub fn deleted_log_file() -> Option<PathBuf> {
    Some(folder("APPDATA")?.join("deleted.jsonl"))
}

fn visited_file() -> Option<PathBuf> {
    Some(folder("APPDATA")?.join("visited.json"))
}

pub fn downloads_folder() -> Option<PathBuf> {
    Some(folder("LOCALAPPDATA")?.join("updates"))
}

fn read<T: DeserializeOwned + Default>(path: &Path) -> T {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serde_json::to_string_pretty(value)?)
}

impl Settings {
    pub fn load() -> Settings {
        settings_file().map(|path| read(&path)).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Some(path) = settings_file() {
            let _ = write(&path, self);
        }
    }
}

impl Visited {
    pub fn load() -> Visited {
        visited_file().map(|path| read(&path)).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Some(path) = visited_file() {
            let _ = write(&path, self);
        }
    }
}

impl Session {
    pub fn save(&self) -> std::io::Result<()> {
        let path = session_file().ok_or(std::io::ErrorKind::NotFound)?;
        write(&path, self)
    }

    pub fn load() -> Session {
        session_file().map(|path| read(&path)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip() {
        let path =
            std::env::temp_dir().join(format!("estiba-settings-{}.json", std::process::id()));
        let settings = Settings {
            update_track: Some(Track::Nightly),
            sort: SortKey::Size,
            sort_descending: true,
            layout: Layout::Grid,
            volume: 0.4,
            bookmarks: vec![PathBuf::from(r"D:\work")],
        };
        write(&path, &settings).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("\"nightly\""));
        let loaded: Settings = read(&path);
        assert_eq!(loaded.update_track, Some(Track::Nightly));
        assert_eq!((loaded.sort, loaded.sort_descending), (SortKey::Size, true));
        assert_eq!(loaded.layout, Layout::Grid);
        assert_eq!(loaded.volume, 0.4);
        assert_eq!(loaded.bookmarks, [PathBuf::from(r"D:\work")]);

        // A file from a newer or broken Estiba falls back to the defaults.
        fs::write(&path, "{\"update_track\": \"weekly\", \"theme\": 3}").unwrap();
        let loaded: Settings = read(&path);
        assert_eq!(loaded.update_track, None);
        assert_eq!(loaded.volume, 1.);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_session_from_an_older_estiba_still_opens() {
        let path = std::env::temp_dir().join(format!("estiba-session-{}.json", std::process::id()));
        fs::write(
            &path,
            r#"{"tabs": ["C:\\one", "C:\\two"], "active": 1, "marks": ["C:\\two\\x"]}"#,
        )
        .unwrap();
        let old: Session = read(&path);
        assert_eq!(
            old.tabs,
            [PathBuf::from(r"C:\one"), PathBuf::from(r"C:\two")]
        );
        assert_eq!((old.active, old.marks.len()), (1, 1));
        assert!(old.cursors.is_empty() && old.beside.is_empty() && old.beside_on_left.is_empty());

        let session = Session {
            cursors: vec![None, Some(PathBuf::from(r"C:\two\x"))],
            beside: vec![Some(PathBuf::from(r"D:\")), None],
            beside_on_left: vec![true, false],
            ..old
        };
        write(&path, &session).unwrap();
        assert_eq!(read::<Session>(&path), session);
        fs::remove_file(&path).unwrap();
    }
}
