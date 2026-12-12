//! The list of every command, opened over the window: what it holds, its
//! keys, and how it gives a command another key. `src/view_palette.rs`
//! draws it.

use gpui::{AppContext, Context, ScrollStrategy, UniformListScrollHandle, Window};

use crate::{
    app::Estiba,
    commands::{self, Command, SHOW_COMMANDS},
    jump::type_in,
    keys::Change,
    lang::{t, tf},
    settings::Settings,
};

pub struct Palette {
    pub query: String,
    /// What could run where the user was when the list opened.
    here: Vec<&'static Command>,
    /// Those of them that answer what is typed.
    pub rows: Vec<&'static Command>,
    pub cursor: usize,
    pub scroll: UniformListScrollHandle,
    /// Whether the next key is one for the command under the cursor.
    pub asking: bool,
    /// What the last change of a key came to.
    pub note: Option<String>,
}

/// The commands that answer what was typed, the best first. Every word has
/// to be in the name or start a key as it is shown, so `ctrl+c` finds Copy. A
/// name that starts with what was typed comes before one whose words start
/// with it, and that one before the rest. `keys` gives the keys of a command
/// as they are shown.
pub fn answering(
    commands: &[&'static Command],
    query: &str,
    keys: impl Fn(&Command) -> String,
) -> Vec<&'static Command> {
    let query = query.trim().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return commands.to_vec();
    }
    let mut found: Vec<(u8, &'static Command)> = commands
        .iter()
        .filter_map(|&command| {
            let name = t(command.name).to_lowercase();
            let keys = keys(command).to_lowercase();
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
                let here = self.commands_here();
                Some(Palette {
                    query: String::new(),
                    rows: here.clone(),
                    here,
                    cursor: 0,
                    scroll: UniformListScrollHandle::new(),
                    asking: false,
                    note: None,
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
        // The one that shows the list would only open it again.
        if let Some(command) = command.filter(|command| command.id != SHOW_COMMANDS) {
            self.run_command(command, window, cx);
        }
    }

    /// Whether a key is the one that opens a list, which closes it too. A
    /// key that types a character types it into the field of the list.
    pub fn closes_list(&self, id: &str, chord: &str, typed: Option<&str>, plain: bool) -> bool {
        (typed.is_none() || !plain) && self.keys.has(commands::find(id), chord)
    }

    /// Makes the next key one for the command of a row.
    pub fn ask_for_key(&mut self, row: usize) {
        if let Some(palette) = &mut self.palette
            && row < palette.rows.len()
        {
            palette.cursor = row;
            palette.asking = true;
            palette.note = None;
        }
    }

    /// Gives the command under the cursor a key, or takes the key away when
    /// the command has it.
    fn give_key(&mut self, chord: &str, cx: &mut Context<Self>) {
        let Some(palette) = &mut self.palette else {
            return;
        };
        let Some(&command) = palette.rows.get(palette.cursor) else {
            return;
        };
        let key = commands::label(chord);
        palette.note = Some(match self.keys.toggle(command, chord) {
            Change::Given => tf!("{} now runs it.", key),
            Change::TakenAway => tf!("{} no longer runs it.", key),
            Change::Refused(other) => tf!(
                "{} runs another command here: {}. Take it away there first.",
                key,
                t(other)
            ),
        });
        self.keep_keys(cx);
    }

    /// Gives the command of a row the keys it started with.
    pub fn own_keys_again(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(palette) = &mut self.palette else {
            return;
        };
        let Some(&command) = palette.rows.get(row) else {
            return;
        };
        palette.cursor = row;
        palette.asking = false;
        palette.note = match self.keys.reset(command) {
            Ok(true) => Some(t("It has the keys it started with again.").into()),
            Ok(false) => None,
            Err(other) => Some(tf!(
                "A key it started with now runs another command: {}. Take it away there \
                 first.",
                t(other)
            )),
        };
        self.keep_keys(cx);
    }

    fn keep_keys(&self, cx: &mut Context<Self>) {
        let keys = self.keys.kept();
        cx.background_spawn(async move {
            let mut settings = Settings::load();
            if settings.keys != keys {
                settings.keys = keys;
                settings.save();
            }
        })
        .detach();
    }

    /// The keys while the list of commands is open. `chord` is the key as
    /// the table writes it.
    #[allow(clippy::too_many_arguments)]
    pub fn palette_key(
        &mut self,
        key: &str,
        typed: Option<&str>,
        chord: &str,
        control: bool,
        plain: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(palette) = &mut self.palette else {
            return;
        };
        if palette.asking {
            // A key that only holds another down is not one yet.
            if matches!(key, "shift" | "control" | "alt" | "platform" | "function") {
                return;
            }
            palette.asking = false;
            if key != "escape" {
                self.give_key(chord, cx);
            }
            return;
        }
        palette.note = None;
        let last = palette.rows.len().saturating_sub(1);
        let cursor = palette.cursor;
        let before = palette.query.len();
        if self.closes_list(SHOW_COMMANDS, chord, typed, plain) {
            self.palette = None;
            return;
        }
        let Some(palette) = &mut self.palette else {
            return;
        };
        match key {
            "escape" => self.palette = None,
            "down" => palette.cursor = (cursor + 1).min(last),
            "up" => palette.cursor = cursor.saturating_sub(1),
            "pagedown" => palette.cursor = (cursor + 10).min(last),
            "pageup" => palette.cursor = cursor.saturating_sub(10),
            "home" => palette.cursor = 0,
            "end" => palette.cursor = last,
            "enter" => self.run_from_palette(cursor, window, cx),
            "f2" => self.ask_for_key(cursor),
            "delete" => self.own_keys_again(cursor, cx),
            _ => type_in(&mut palette.query, key, typed, control, plain, cx),
        }
        let Some(palette) = &self.palette else {
            return;
        };
        if palette.query.len() != before {
            let rows = answering(&palette.here, &palette.query, |command| {
                self.keys_shown(command)
            });
            if let Some(palette) = &mut self.palette {
                palette.rows = rows;
                palette.cursor = 0;
            }
        }
        if let Some(palette) = &self.palette {
            palette
                .scroll
                .scroll_to_item(palette.cursor, ScrollStrategy::Top);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::COMMANDS;

    fn names(query: &str) -> Vec<&'static str> {
        let all: Vec<&'static Command> = COMMANDS.iter().collect();
        answering(&all, query, |command| commands::labels(command.keys))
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
