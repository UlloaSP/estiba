//! What Estiba remembers between runs, kept as JSON under the user's app data
//! folders: the settings, with the user's bookmarks, the session, which is
//! the tabs to open again, and the folders the user has been in. The log of
//! what was deleted lives next to the settings: `deleted.rs` reads and writes
//! it.

use std::{
    collections::BTreeMap,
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
    /// The files the user keeps in the rail, the same.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pinned_files: Vec<PathBuf>,
    /// The keys of each command the user changed, by the name the command
    /// has in `commands.rs`, written as they are there: `ctrl+shift+c`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: BTreeMap<String, Vec<String>>,
    /// Whether the preview lists all that is known of a file under what it
    /// shows of it.
    pub preview_facts: bool,
    /// Whether a line of text longer than the preview goes on below.
    pub wrap_text: bool,
    #[serde(flatten)]
    pub choices: Choices,
}

/// What the settings dialog changes. A new one is a field here, with what it
/// starts as in its `Default`, and a `Row` in `settings_dialog.rs`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    pub start: Start,
    /// The folder `Start::Folder` opens.
    pub start_folder: Option<PathBuf>,
    pub enter: OnEnter,
    pub space: OnSpace,
    pub theme: Look,
    pub text_size: TextSize,
    /// The language, by the code `lang.rs` has for it. `None` is the one
    /// Windows is in.
    pub language: Option<String>,
}

/// What a start opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Start {
    #[default]
    LastTabs,
    Folder,
}

/// What Enter does on a file Estiba can show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnEnter {
    /// Shows it in Estiba, with the whole window. The two names this choice
    /// had when it was about pictures alone both come here.
    #[default]
    #[serde(alias = "fill", alias = "open")]
    Here,
    /// Hands it to the program Windows opens it with.
    Program,
}

/// The theme the window wears.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    #[default]
    Dark,
    Light,
    Contrast,
    /// Light or dark as Windows is, and high contrast while Windows is in
    /// one of its contrast themes.
    Windows,
}

/// How large the text is, and with it what holds text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextSize {
    /// The size Estiba was drawn with.
    #[default]
    Normal,
    Large,
    Larger,
}

impl TextSize {
    /// In hundredths of the size Estiba was drawn with.
    pub fn percent(self) -> u8 {
        match self {
            TextSize::Normal => 100,
            TextSize::Large => 115,
            TextSize::Larger => 130,
        }
    }
}

/// What Space does in a folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnSpace {
    #[default]
    Select,
    /// Gives a picture the whole window, and plays or pauses music and video.
    Look,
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
            pinned_files: Vec::new(),
            keys: BTreeMap::new(),
            preview_facts: false,
            wrap_text: true,
            choices: Choices::default(),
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

pub fn tags_file() -> Option<PathBuf> {
    Some(folder("APPDATA")?.join("tags.json"))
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

    /// Changes what is on disk and leaves the rest of the file as it is.
    /// It reads and writes, so call it from the background.
    pub fn change(edit: impl FnOnce(&mut Settings)) {
        let mut settings = Settings::load();
        edit(&mut settings);
        settings.save();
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

    /// What a start opens: the tabs of last time, or the one folder the
    /// settings name. A restart comes back to its tabs either way.
    pub fn starting(self, choices: &Choices, restarted: bool) -> Session {
        match &choices.start_folder {
            Some(folder) if choices.start == Start::Folder && !restarted => Session {
                tabs: vec![folder.clone()],
                marks: self.marks,
                ..Session::default()
            },
            _ => self,
        }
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
            pinned_files: vec![PathBuf::from(r"D:\work\plan.md")],
            keys: BTreeMap::from([("browse.mark".to_string(), vec!["x".to_string()])]),
            preview_facts: true,
            wrap_text: false,
            choices: Choices {
                start: Start::Folder,
                start_folder: Some(PathBuf::from(r"C:\one")),
                enter: OnEnter::Program,
                space: OnSpace::Look,
                theme: Look::Windows,
                text_size: TextSize::Larger,
                language: Some("es".to_string()),
            },
        };
        write(&path, &settings).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("\"nightly\""));
        let loaded: Settings = read(&path);
        assert_eq!(loaded.update_track, Some(Track::Nightly));
        assert_eq!((loaded.sort, loaded.sort_descending), (SortKey::Size, true));
        assert_eq!(loaded.layout, Layout::Grid);
        assert_eq!(loaded.volume, 0.4);
        assert_eq!(loaded.bookmarks, [PathBuf::from(r"D:\work")]);
        assert_eq!(loaded.pinned_files, settings.pinned_files);
        assert!(loaded.preview_facts && !loaded.wrap_text);
        assert_eq!(loaded.keys, settings.keys);
        assert_eq!(loaded.choices, settings.choices);

        // A file from a newer or broken Estiba falls back to the defaults.
        fs::write(&path, "{\"update_track\": \"weekly\", \"theme\": 3}").unwrap();
        let loaded: Settings = read(&path);
        assert_eq!(loaded.update_track, None);
        assert_eq!(loaded.volume, 1.);
        assert!(!loaded.preview_facts && loaded.wrap_text);

        // One from before a setting existed keeps what it has.
        fs::write(&path, "{\"volume\": 0.5, \"space\": \"look\"}").unwrap();
        let loaded: Settings = read(&path);
        assert_eq!(loaded.volume, 0.5);
        assert_eq!(loaded.choices.space, OnSpace::Look);
        assert_eq!(loaded.choices.enter, OnEnter::Here);

        // What Enter did on a picture, under either of its old names.
        for old in ["open", "fill"] {
            fs::write(&path, format!("{{\"enter\": \"{old}\"}}")).unwrap();
            let loaded: Settings = read(&path);
            assert_eq!(loaded.choices.enter, OnEnter::Here);
        }
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_start_opens_the_tabs_or_the_one_folder() {
        let last = Session {
            tabs: vec![PathBuf::from(r"C:\one"), PathBuf::from(r"C:\two")],
            active: 1,
            marks: vec![PathBuf::from(r"C:\two\x")],
            cursors: vec![None, Some(PathBuf::from(r"C:\two\x"))],
            ..Session::default()
        };
        let copy = || Session {
            tabs: last.tabs.clone(),
            marks: last.marks.clone(),
            cursors: last.cursors.clone(),
            ..Session::default()
        };
        let mut choices = Choices::default();
        assert_eq!(copy().starting(&choices, false).tabs, last.tabs);

        // Asked for one folder before one was named: the tabs still.
        choices.start = Start::Folder;
        assert_eq!(copy().starting(&choices, false).tabs, last.tabs);

        choices.start_folder = Some(PathBuf::from(r"D:\work"));
        let start = copy().starting(&choices, false);
        assert_eq!(start.tabs, [PathBuf::from(r"D:\work")]);
        assert_eq!((start.active, start.cursors.len()), (0, 0));
        assert_eq!(start.marks, last.marks);

        // A restart for an update comes back to where it was.
        assert_eq!(copy().starting(&choices, true).tabs, last.tabs);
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
