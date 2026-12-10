//! What Estiba remembers between runs, kept as JSON under the user's app data
//! folders: the settings, and the session a restart for an update hands over.
//! The log of what was deleted lives next to the settings: `deleted.rs` reads
//! and writes it.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    files::{Layout, SortKey},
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
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            update_track: None,
            sort: SortKey::default(),
            sort_descending: false,
            layout: Layout::default(),
            volume: 1.,
        }
    }
}

/// The tabs and the deletion list, so that a restart loses neither.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<PathBuf>,
    pub active: usize,
    pub marks: Vec<PathBuf>,
}

fn folder(variable: &str) -> Option<PathBuf> {
    let base = std::env::var_os(variable).filter(|value| !value.is_empty())?;
    Some(PathBuf::from(base).join("Estiba"))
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

impl Session {
    pub fn save(&self) -> std::io::Result<()> {
        let path = session_file().ok_or(std::io::ErrorKind::NotFound)?;
        write(&path, self)
    }

    /// Reads the session a restart left, and removes it so that it is used once.
    pub fn take() -> Option<Session> {
        let path = session_file()?;
        let session: Session = read(&path);
        let _ = fs::remove_file(&path);
        (!session.tabs.is_empty()).then_some(session)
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
        };
        write(&path, &settings).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("\"nightly\""));
        let loaded: Settings = read(&path);
        assert_eq!(loaded.update_track, Some(Track::Nightly));
        assert_eq!((loaded.sort, loaded.sort_descending), (SortKey::Size, true));
        assert_eq!(loaded.layout, Layout::Grid);
        assert_eq!(loaded.volume, 0.4);

        // A file from a newer or broken Estiba falls back to the defaults.
        fs::write(&path, "{\"update_track\": \"weekly\", \"theme\": 3}").unwrap();
        let loaded: Settings = read(&path);
        assert_eq!(loaded.update_track, None);
        assert_eq!(loaded.volume, 1.);
        fs::remove_file(&path).unwrap();
    }
}
