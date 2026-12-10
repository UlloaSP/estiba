//! The settings dialog: its rows, which one has the keys, and what choosing a
//! value does. What is chosen is kept by `settings.rs`.

use std::path::Path;

use gpui::{AppContext as _, Context};

use crate::{
    app::{Action, Estiba, is_previewable_image},
    settings::{Choices, OnEnter, OnSpace, Settings, Start},
};

/// One line of the dialog. A new setting is a variant here, with its words
/// in `label`, `values` and `explanation`, and an arm in `chosen` and in
/// `choose`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Start,
    StartFolder,
    Enter,
    Space,
}

impl Row {
    pub fn label(self) -> &'static str {
        match self {
            Row::Start => "Start with",
            Row::StartFolder => "Start folder",
            Row::Enter => "Enter on a picture",
            Row::Space => "Space",
        }
    }

    /// What there is to choose from, in the order it is drawn. A row with a
    /// single value is a button.
    pub fn values(self) -> &'static [&'static str] {
        match self {
            Row::Start => &["Tabs from last time", "One folder"],
            Row::StartFolder => &["Use the open folder"],
            Row::Enter => &["Opens it", "Fills the window"],
            Row::Space => &["Selects", "Looks"],
        }
    }

    /// What the value in force does, in a sentence.
    pub fn explanation(self, chosen: usize) -> &'static str {
        match (self, chosen) {
            (Row::Start, 0) => "Estiba opens the tabs it had when it was closed.",
            (Row::Start, _) => {
                "Estiba opens one folder. A folder it is started with gets a tab next to it."
            }
            (Row::StartFolder, _) => "The folder a start opens, until you choose another.",
            (Row::Enter, 0) => {
                "Enter hands a picture to the program Windows opens it with. F fills the window."
            }
            (Row::Enter, _) => {
                "Enter fills the window with a picture. Enter there hands it to its program."
            }
            (Row::Space, 0) => "Space selects the file under the cursor and moves down.",
            (Row::Space, _) => {
                "Space fills the window with a picture and plays or pauses music and video. \
                 Insert selects."
            }
        }
    }
}

/// The rows these choices leave: the start folder has one only while a start
/// opens it.
pub fn rows(choices: &Choices) -> Vec<Row> {
    let mut rows = vec![Row::Start];
    if choices.start == Start::Folder {
        rows.push(Row::StartFolder);
    }
    rows.extend([Row::Enter, Row::Space]);
    rows
}

/// Which value of a row is in force.
pub fn chosen(choices: &Choices, row: Row) -> usize {
    match row {
        Row::Start => (choices.start == Start::Folder) as usize,
        Row::StartFolder => 0,
        Row::Enter => (choices.enter == OnEnter::Fill) as usize,
        Row::Space => (choices.space == OnSpace::Look) as usize,
    }
}

/// Puts a value of a row in force. `open` is the folder in view, which is
/// what a start folder is chosen from.
pub fn choose(choices: &mut Choices, row: Row, value: usize, open: &Path) {
    match row {
        Row::Start if value == 0 => choices.start = Start::LastTabs,
        Row::Start => {
            choices.start = Start::Folder;
            if choices.start_folder.is_none() && open.is_dir() {
                choices.start_folder = Some(open.to_path_buf());
            }
        }
        Row::StartFolder => {
            if open.is_dir() {
                choices.start_folder = Some(open.to_path_buf());
            }
        }
        Row::Enter if value == 0 => choices.enter = OnEnter::Open,
        Row::Enter => choices.enter = OnEnter::Fill,
        Row::Space if value == 0 => choices.space = OnSpace::Select,
        Row::Space => choices.space = OnSpace::Look,
    }
}

impl Estiba {
    pub fn toggle_settings(&mut self) {
        self.settings_dialog = match self.settings_dialog {
            Some(_) => None,
            None => Some(0),
        };
        self.updates.panel = None;
        self.menu = None;
        self.input = None;
    }

    pub fn choose_setting(&mut self, row: Row, value: usize, cx: &mut Context<Self>) {
        let before = self.choices.clone();
        let open = self.tab().dir.clone();
        choose(&mut self.choices, row, value, &open);
        // Choosing can add or take away a row, and the keys stay on this one.
        self.settings_dialog = rows(&self.choices).iter().position(|&other| other == row);
        if self.choices == before {
            return;
        }
        let choices = self.choices.clone();
        cx.background_spawn(async move {
            Settings::change(|settings| settings.choices = choices);
        })
        .detach();
    }

    pub fn settings_key(&mut self, key: &str, control: bool, cx: &mut Context<Self>) {
        let rows = rows(&self.choices);
        let cursor = self.settings_dialog.unwrap_or(0).min(rows.len() - 1);
        let row = rows[cursor];
        let count = row.values().len();
        let now = chosen(&self.choices, row);
        match key {
            "escape" => self.settings_dialog = None,
            "," if control => self.settings_dialog = None,
            "down" | "j" | "tab" => self.settings_dialog = Some((cursor + 1) % rows.len()),
            "up" | "k" => self.settings_dialog = Some((cursor + rows.len() - 1) % rows.len()),
            "right" | "l" if now + 1 < count => self.choose_setting(row, now + 1, cx),
            "left" | "h" if now > 0 => self.choose_setting(row, now - 1, cx),
            "enter" | "space" => self.choose_setting(row, (now + 1) % count, cx),
            _ => {}
        }
    }

    /// Whether Enter gives what is under the cursor the whole window.
    pub fn enter_fills(&self) -> bool {
        self.choices.enter == OnEnter::Fill
            && self
                .tab()
                .current()
                .is_some_and(|entry| !entry.is_dir && is_previewable_image(&entry.name))
    }

    /// The key the menu shows next to an action, which the settings can move.
    pub fn key_of(&self, action: Action) -> &'static str {
        if action == Action::Open && self.enter_fills() {
            "L"
        } else {
            action.key()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn every_row_can_be_chosen_and_read_back() {
        let open = std::env::temp_dir();
        let mut choices = Choices::default();
        for row in [Row::Start, Row::Enter, Row::Space] {
            assert_eq!(chosen(&choices, row), 0, "{row:?}");
            for value in (0..row.values().len()).rev() {
                choose(&mut choices, row, value, &open);
                assert_eq!(chosen(&choices, row), value, "{row:?}");
            }
        }
    }

    #[test]
    fn one_folder_starts_as_the_open_one_and_brings_its_row() {
        let open = std::env::temp_dir();
        let mut choices = Choices::default();
        assert_eq!(rows(&choices), [Row::Start, Row::Enter, Row::Space]);

        choose(&mut choices, Row::Start, 1, &open);
        assert_eq!(choices.start_folder.as_deref(), Some(open.as_path()));
        assert_eq!(rows(&choices)[1], Row::StartFolder);

        // Going back keeps the folder for the next time, and a folder that
        // is not there is never taken.
        choose(&mut choices, Row::Start, 0, &open);
        choose(&mut choices, Row::Start, 1, Path::new(""));
        choose(
            &mut choices,
            Row::StartFolder,
            0,
            &PathBuf::from(r"Z:\not\there"),
        );
        assert_eq!(choices.start_folder.as_deref(), Some(open.as_path()));
    }
}
