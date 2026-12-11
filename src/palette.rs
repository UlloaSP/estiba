//! The list of every command, opened over the window: what it holds, and
//! its keys. `src/view_palette.rs` draws it.

use gpui::{Context, ScrollStrategy, UniformListScrollHandle, Window};

use crate::{
    app::Estiba,
    commands::{self, Command, SHOW_COMMANDS},
    jump::type_in,
};

pub struct Palette {
    pub query: String,
    /// What could run where the user was when the list opened.
    here: Vec<&'static Command>,
    /// Those of them that answer what is typed.
    pub rows: Vec<&'static Command>,
    pub cursor: usize,
    pub scroll: UniformListScrollHandle,
}

/// The commands that answer what was typed, the best first. Every word has
/// to be in the name or start a key as it is shown, so `ctrl+c` finds Copy. A
/// name that starts with what was typed comes before one whose words start
/// with it, and that one before the rest.
pub fn answering(commands: &[&'static Command], query: &str) -> Vec<&'static Command> {
    let query = query.trim().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return commands.to_vec();
    }
    let mut found: Vec<(u8, &'static Command)> = commands
        .iter()
        .filter_map(|&command| {
            let name = command.name.to_lowercase();
            let keys = commands::labels(command.keys).to_lowercase();
            let all = words.iter().all(|word| {
                name.contains(word) || keys.split("  ").any(|key| key.starts_with(word))
            });
            let starts = |word: &&str| {
                name.split(|letter: char| !letter.is_alphanumeric())
                    .any(|part| part.starts_with(*word))
            };
            let tier = if name.starts_with(&query) {
                0
            } else if words.iter().all(starts) {
                1
            } else {
                2
            };
            all.then_some((tier, command))
        })
        .collect();
    found.sort_by_key(|&(tier, _)| tier);
    found.into_iter().map(|(_, command)| command).collect()
}

impl Estiba {
    pub fn toggle_palette(&mut self) {
        self.palette = match self.palette {
            Some(_) => None,
            None => {
                let here: Vec<&'static Command> = self
                    .commands_here()
                    .into_iter()
                    .filter(|command| command.id != SHOW_COMMANDS)
                    .collect();
                Some(Palette {
                    query: String::new(),
                    rows: here.clone(),
                    here,
                    cursor: 0,
                    scroll: UniformListScrollHandle::new(),
                })
            }
        };
        self.menu = None;
        self.input = None;
        self.queue_panel = None;
        self.updates.panel = None;
        self.settings_dialog = None;
        self.places.list = None;
        self.find = None;
    }

    /// Runs the command of a row of the list, which closes.
    pub fn run_from_palette(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let command = self
            .palette
            .as_ref()
            .and_then(|palette| palette.rows.get(row).copied());
        self.palette = None;
        if let Some(command) = command {
            self.run_command(command, window, cx);
        }
    }

    /// The keys while the list of commands is open.
    #[allow(clippy::too_many_arguments)]
    pub fn palette_key(
        &mut self,
        key: &str,
        typed: Option<&str>,
        shift: bool,
        control: bool,
        plain: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(palette) = &mut self.palette else {
            return;
        };
        let last = palette.rows.len().saturating_sub(1);
        let cursor = palette.cursor;
        let before = palette.query.len();
        // The key that opened the list closes it, unless it is one that types.
        let chord = commands::chord(key, None, shift, control, false);
        let closes = !plain || typed.is_none();
        if closes && commands::find(SHOW_COMMANDS).keys.contains(&chord.as_str()) {
            self.palette = None;
            return;
        }
        match key {
            "escape" => self.palette = None,
            "down" => palette.cursor = (cursor + 1).min(last),
            "up" => palette.cursor = cursor.saturating_sub(1),
            "pagedown" => palette.cursor = (cursor + 10).min(last),
            "pageup" => palette.cursor = cursor.saturating_sub(10),
            "home" => palette.cursor = 0,
            "end" => palette.cursor = last,
            "enter" => self.run_from_palette(cursor, window, cx),
            _ => type_in(&mut palette.query, key, typed, control, plain, cx),
        }
        let Some(palette) = &mut self.palette else {
            return;
        };
        if palette.query.len() != before {
            palette.rows = answering(&palette.here, &palette.query);
            palette.cursor = 0;
        }
        palette
            .scroll
            .scroll_to_item(palette.cursor, ScrollStrategy::Top);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::COMMANDS;

    fn names(query: &str) -> Vec<&'static str> {
        let all: Vec<&'static Command> = COMMANDS.iter().collect();
        answering(&all, query)
            .into_iter()
            .map(|command| command.id)
            .collect()
    }

    #[test]
    fn nothing_typed_lists_every_command_in_the_order_of_the_table() {
        assert_eq!(names("").len(), COMMANDS.len());
        assert_eq!(names("  ")[0], COMMANDS[0].id);
    }

    #[test]
    fn a_command_is_found_by_its_name_or_by_its_key() {
        assert_eq!(names("new fol"), ["new-folder"]);
        assert_eq!(names("FOLDER new"), ["new-folder"]);
        assert_eq!(names("ctrl+shift+n"), ["new-folder"]);
        assert!(names("f2").contains(&"browse.rename"));
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn a_name_that_starts_with_what_was_typed_comes_first() {
        let found = names("cop");
        assert_eq!(found[..2], ["copy", "copy-across"]);
        assert!(found.contains(&"copies"));
        // A word that starts with it comes before one that only has it.
        let found = names("age");
        let starts = found.iter().position(|id| *id == "disk.ages");
        let inside = found.iter().position(|id| *id == "browse.page-down");
        assert!(starts.is_some() && starts < inside);
    }
}
