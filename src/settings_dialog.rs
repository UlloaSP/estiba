//! The settings dialog: its rows, which one has the keys, and what choosing a
//! value does. What is chosen is kept by `settings.rs`.

use std::path::Path;

use gpui::{AppContext as _, Context};

use crate::{
    app::{Action, Estiba, is_previewable_image},
    lang::{self, en, t, tf},
    settings::{Choices, Look, OnEnter, OnSpace, Settings, Start, TextSize},
    shell,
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
    Theme,
    TextSize,
    Language,
    /// "Open in Estiba" in the menu of a folder in Explorer.
    Menu,
    /// Whether folders and Win+E open Estiba.
    Default,
}

impl Row {
    pub fn label(self) -> &'static str {
        match self {
            Row::Start => t("Start with"),
            Row::StartFolder => t("Start folder"),
            Row::Enter => t("Enter on a file"),
            Row::Space => t("Space"),
            Row::Theme => t("Theme"),
            Row::TextSize => t("Text size"),
            Row::Language => t("Language"),
            Row::Menu => t("Explorer's menu"),
            Row::Default => t("Default file manager"),
        }
    }

    /// A row with one thing to press instead of values to choose from.
    pub fn is_button(self) -> bool {
        matches!(self, Row::StartFolder | Row::Menu | Row::Default)
    }

    /// What there is to choose from, in the order it is drawn.
    pub fn values(self) -> Vec<&'static str> {
        let values: &[&str] = match self {
            Row::Start => &[en!("Tabs from last time"), en!("One folder")],
            Row::Enter => &[en!("Shows it here"), en!("Opens its program")],
            Row::Space => &[en!("Selects"), en!("Looks")],
            Row::Theme => &[
                en!("Dark"),
                en!("Light"),
                en!("High contrast"),
                en!("As Windows"),
            ],
            Row::TextSize => &["100 %", "115 %", "130 %"],
            // A language keeps the name it gives itself.
            Row::Language => lang::choices(),
            Row::StartFolder | Row::Menu | Row::Default => &[],
        };
        values.iter().map(|&value| t(value)).collect()
    }

    /// What the value in force does, in a sentence.
    pub fn explanation(self, chosen: usize) -> &'static str {
        t(match (self, chosen) {
            (Row::Start, 0) => en!("Estiba opens the tabs it had when it was closed."),
            (Row::Start, _) => {
                en!("Estiba opens one folder. A folder it is started with gets a tab next to it.")
            }
            (Row::StartFolder, _) => en!("The folder a start opens, until you choose another."),
            (Row::Enter, 0) => en!(
                "Enter shows a picture, music, a video, a PDF, a document or text in Estiba, with \
                 the whole window. O hands it to its program."
            ),
            (Row::Enter, _) => en!(
                "Enter hands a file to the program Windows opens it with. F shows it in Estiba, \
                 with the whole window."
            ),
            (Row::Space, 0) => en!("Space selects the file under the cursor and moves down."),
            (Row::Space, _) => en!(
                "Space fills the window with a picture and plays or pauses music and video. \
                 Insert selects."
            ),
            (Row::Theme, 0) => en!("The window is dark. Estiba was drawn this way first."),
            (Row::Theme, 1) => en!("The window is light, and the cursor is a dark bar."),
            (Row::Theme, 2) => en!(
                "Black with white text and lines you can see. The file types keep their colours."
            ),
            (Row::Theme, _) => en!(
                "Light or dark as Windows is, and high contrast while Windows is in one of \
                 its contrast themes."
            ),
            (Row::TextSize, 0) => en!("Text is the size Estiba was drawn with."),
            (Row::TextSize, _) => en!(
                "Text is larger, and so are the rows, the buttons and the icons that go with it."
            ),
            (Row::Language, 0) => en!("Estiba speaks English, which it was written in."),
            (Row::Language, chosen) if chosen <= lang::LANGUAGES.len() => {
                en!("Estiba speaks this language. What it has no words for yet stays in English.")
            }
            (Row::Language, _) => {
                en!("The language Windows is in, when Estiba speaks it. English when it does not.")
            }
            (Row::Menu, 0) => en!(
                "Puts Open in Estiba in the menu of a folder in Explorer. Windows 11 keeps it \
                 under Show more options."
            ),
            (Row::Menu, _) => en!(
                "A folder in Explorer has Open in Estiba in its menu. Windows 11 keeps it \
                 under Show more options."
            ),
            (Row::Default, 0) => en!(
                "Win+E and a folder opened from another program go to Estiba. What was set \
                 before is kept and can be put back here."
            ),
            (Row::Default, _) => en!(
                "Win+E and folders come here. Give them back before you move or delete \
                 estiba.exe, or folders stop opening."
            ),
        })
    }
}

/// The values of `Row::Theme`, in the order it names them.
const THEMES: [Look; 4] = [Look::Dark, Look::Light, Look::Contrast, Look::Windows];

/// The values of `Row::TextSize`, in the order it names them.
const TEXT_SIZES: [TextSize; 3] = [TextSize::Normal, TextSize::Large, TextSize::Larger];

/// The rows these choices leave: the start folder has one only while a start
/// opens it.
pub fn rows(choices: &Choices) -> Vec<Row> {
    let mut rows = vec![Row::Start];
    if choices.start == Start::Folder {
        rows.push(Row::StartFolder);
    }
    rows.extend([
        Row::Enter,
        Row::Space,
        Row::Theme,
        Row::TextSize,
        Row::Language,
        Row::Menu,
        Row::Default,
    ]);
    rows
}

/// Which value of a row is in force.
pub fn chosen(choices: &Choices, row: Row) -> usize {
    match row {
        Row::Start => (choices.start == Start::Folder) as usize,
        Row::StartFolder | Row::Menu | Row::Default => 0,
        Row::Enter => (choices.enter == OnEnter::Program) as usize,
        Row::Space => (choices.space == OnSpace::Look) as usize,
        Row::Theme => THEMES
            .iter()
            .position(|&look| look == choices.theme)
            .unwrap_or(0),
        Row::TextSize => TEXT_SIZES
            .iter()
            .position(|&size| size == choices.text_size)
            .unwrap_or(0),
        Row::Language => lang::choice_of(choices.language.as_deref()),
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
        Row::Enter if value == 0 => choices.enter = OnEnter::Here,
        Row::Enter => choices.enter = OnEnter::Program,
        Row::Space if value == 0 => choices.space = OnSpace::Select,
        Row::Space => choices.space = OnSpace::Look,
        Row::Theme => choices.theme = THEMES[value.min(THEMES.len() - 1)],
        Row::TextSize => choices.text_size = TEXT_SIZES[value.min(TEXT_SIZES.len() - 1)],
        Row::Language => choices.language = lang::code_of(value),
        // These two are kept by Windows, not in the settings.
        Row::Menu | Row::Default => {}
    }
}

impl Estiba {
    pub fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_dialog = match self.settings_dialog {
            Some(_) => None,
            None => Some(0),
        };
        self.updates.panel = None;
        self.menu = None;
        self.input = None;
        self.palette = None;
        if self.settings_dialog.is_some() {
            self.read_shell(cx);
        }
    }

    /// Asks Windows whether Estiba is in Explorer's menu and whether folders
    /// open in it. Another program can have changed either since last time.
    fn read_shell(&mut self, cx: &mut Context<Self>) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let state = cx
                .background_spawn(async move { shell::state(&shell::User, &exe) })
                .await;
            this.update(cx, |this, cx| {
                this.shell = Some(state);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Which value of a row is in force, for the rows Windows keeps too.
    pub fn setting_now(&self, row: Row) -> usize {
        let shell = self.shell.unwrap_or_default();
        match row {
            Row::Menu => shell.in_menu as usize,
            Row::Default => shell.default as usize,
            _ => chosen(&self.choices, row),
        }
    }

    /// What a row with a button says next to it, and what is on the button.
    /// There is no button while there is nothing to press.
    pub fn setting_button(&self, row: Row) -> (String, Option<&'static str>) {
        let ready = self.shell.is_some() && !self.shell_busy;
        let on = self.setting_now(row) == 1;
        match row {
            Row::StartFolder => (
                self.choices
                    .start_folder
                    .as_ref()
                    .map(|folder| folder.display().to_string())
                    .unwrap_or_default(),
                Some(t("Use the open folder")),
            ),
            Row::Menu | Row::Default if !ready => (t("Asking Windows\u{2026}").to_string(), None),
            Row::Menu if on => (String::new(), Some(t("Remove Open in Estiba"))),
            Row::Menu => (String::new(), Some(t("Add Open in Estiba"))),
            Row::Default if on => ("Estiba".to_string(), Some(t("Give folders back"))),
            Row::Default => (String::new(), Some(t("Make Estiba the default"))),
            _ => (String::new(), None),
        }
    }

    /// Does what the button of a row says.
    pub fn press_setting(&mut self, row: Row, cx: &mut Context<Self>) {
        match row {
            Row::Menu | Row::Default => self.change_shell(row, cx),
            _ => self.choose_setting(row, 0, cx),
        }
    }

    /// Writes to the registry what the button of the row says, or takes it
    /// back, and reads how things stand afterwards.
    fn change_shell(&mut self, row: Row, cx: &mut Context<Self>) {
        let (Some(_), false, Ok(exe)) = (self.shell, self.shell_busy, std::env::current_exe())
        else {
            return;
        };
        let on = self.setting_now(row) == 1;
        self.shell_busy = true;
        cx.spawn(async move |this, cx| {
            let (done, state) = cx
                .background_spawn(async move {
                    let mut registry = shell::User;
                    let done = match (row, on) {
                        (Row::Menu, false) => shell::add_to_menu(&mut registry, &exe),
                        (Row::Menu, true) => shell::remove_from_menu(&mut registry, &exe),
                        (_, false) => shell::take_over(&mut registry, &exe),
                        (_, true) => shell::give_back(&mut registry, &exe),
                    };
                    shell::tell_explorer();
                    (done, shell::state(&registry, &exe))
                })
                .await;
            this.update(cx, |this, cx| {
                this.shell_busy = false;
                this.shell = Some(state);
                if let Err(error) = done {
                    this.notice = Some(tf!("Windows did not take the change: {}", error).into());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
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
        self.wear_theme(cx);
        self.wear_text_size(cx);
        if lang::speak(self.choices.language.as_deref()) {
            cx.refresh_windows();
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
        let button = row.is_button();
        match key {
            "escape" => self.settings_dialog = None,
            "," if control => self.settings_dialog = None,
            "down" | "j" | "tab" => self.settings_dialog = Some((cursor + 1) % rows.len()),
            "up" | "k" => self.settings_dialog = Some((cursor + rows.len() - 1) % rows.len()),
            "right" | "l" if now + 1 < count => self.choose_setting(row, now + 1, cx),
            "left" | "h" if now > 0 => self.choose_setting(row, now - 1, cx),
            "enter" | "space" if button => self.press_setting(row, cx),
            "enter" | "space" => self.choose_setting(row, (now + 1) % count, cx),
            _ => {}
        }
    }

    /// Whether Enter gives the picture under the cursor the whole window.
    pub fn enter_fills(&self) -> bool {
        self.choices.enter == OnEnter::Here
            && self
                .tab()
                .current()
                .is_some_and(|entry| !entry.is_dir && is_previewable_image(&entry.name))
    }

    /// The key the menu shows next to an action, which the settings can move.
    pub fn key_of(&self, action: Action) -> &'static str {
        action.key()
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
        for row in [
            Row::Start,
            Row::Enter,
            Row::Space,
            Row::Theme,
            Row::TextSize,
            Row::Language,
        ] {
            // The language starts as the one Windows is in, which is last.
            let start = match row {
                Row::Language => row.values().len() - 1,
                _ => 0,
            };
            assert_eq!(chosen(&choices, row), start, "{row:?}");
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
        assert_eq!(
            rows(&choices),
            [
                Row::Start,
                Row::Enter,
                Row::Space,
                Row::Theme,
                Row::TextSize,
                Row::Language,
                Row::Menu,
                Row::Default
            ]
        );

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
