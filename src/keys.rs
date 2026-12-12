//! The keys the user gave a command in place of the ones it starts with,
//! without GPUI. The table in `commands.rs` has what each command starts
//! with, and only the commands the user changed are kept here.

use std::collections::BTreeMap;

use crate::commands::{COMMANDS, Command, chord, pressed};

#[derive(Default)]
pub struct Keys {
    /// The keys of each command the user changed, by its name in the table.
    /// A command with none is here with an empty list.
    changed: BTreeMap<&'static str, Vec<String>>,
}

/// What pressing a key for a command did to its keys.
#[derive(Debug, PartialEq)]
pub enum Change {
    Given,
    TakenAway,
    /// Another command that applies in the same place has the key.
    Refused(&'static str),
}

/// Whether a key is written the way `commands::chord` writes it.
fn well_written(key: &str) -> bool {
    let pressed = pressed(key);
    let name = pressed.key;
    !name.is_empty()
        && (name == "+" || !name.contains('+'))
        && !name.contains(char::is_whitespace)
        && name.to_lowercase() == name
        && chord(
            name,
            pressed.typed,
            pressed.shift,
            pressed.control,
            pressed.alt,
        ) == key
}

impl Keys {
    /// The keys as the settings have them. A command that is no longer in the
    /// table is dropped, and so is a key that cannot be pressed.
    pub fn from_kept(kept: &BTreeMap<String, Vec<String>>) -> Keys {
        let mut keys = Keys::default();
        for command in COMMANDS {
            let Some(theirs) = kept.get(command.id) else {
                continue;
            };
            let mut own: Vec<String> = Vec::new();
            for key in theirs {
                if well_written(key) && !own.contains(key) {
                    own.push(key.clone());
                }
            }
            keys.set(command, own);
        }
        keys
    }

    /// What goes to the settings.
    pub fn kept(&self) -> BTreeMap<String, Vec<String>> {
        self.changed
            .iter()
            .map(|(id, keys)| (id.to_string(), keys.clone()))
            .collect()
    }

    pub fn untouched(&self) -> bool {
        self.changed.is_empty()
    }

    pub fn changed(&self, command: &Command) -> bool {
        self.changed.contains_key(command.id)
    }

    /// The keys that run a command now.
    pub fn of<'a>(&'a self, command: &'a Command) -> Vec<&'a str> {
        match self.changed.get(command.id) {
            Some(keys) => keys.iter().map(String::as_str).collect(),
            None => command.keys.to_vec(),
        }
    }

    pub fn has(&self, command: &Command, key: &str) -> bool {
        match self.changed.get(command.id) {
            Some(keys) => keys.iter().any(|own| own == key),
            None => command.keys.contains(&key),
        }
    }

    /// The other command that has a key somewhere this one applies.
    pub fn holder(&self, key: &str, command: &Command) -> Option<&'static Command> {
        COMMANDS.iter().find(|other| {
            other.id != command.id && other.scope.meets(command.scope) && self.has(other, key)
        })
    }

    fn set(&mut self, command: &'static Command, keys: Vec<String>) {
        let as_it_starts = keys.len() == command.keys.len()
            && command
                .keys
                .iter()
                .all(|key| keys.iter().any(|own| own == key));
        if as_it_starts {
            self.changed.remove(command.id);
        } else {
            self.changed.insert(command.id, keys);
        }
    }

    /// Gives a command a key, or takes the key away when it has it.
    pub fn toggle(&mut self, command: &'static Command, key: &str) -> Change {
        let mut keys: Vec<String> = self.of(command).into_iter().map(str::to_string).collect();
        if let Some(at) = keys.iter().position(|own| own == key) {
            keys.remove(at);
            self.set(command, keys);
            return Change::TakenAway;
        }
        if let Some(other) = self.holder(key, command) {
            return Change::Refused(other.name);
        }
        keys.push(key.to_string());
        self.set(command, keys);
        Change::Given
    }

    /// Gives a command the keys it starts with. Says whether that changed
    /// anything, and names the command that has one of them now when it
    /// cannot be done.
    pub fn reset(&mut self, command: &'static Command) -> Result<bool, &'static str> {
        if !self.changed(command) {
            return Ok(false);
        }
        for key in command.keys {
            if let Some(other) = self.holder(key, command) {
                return Err(other.name);
            }
        }
        self.changed.remove(command.id);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::find;

    #[test]
    fn a_command_has_the_keys_it_starts_with_until_one_is_changed() {
        let mut keys = Keys::default();
        let mark = find("browse.mark");
        assert_eq!(keys.of(mark), ["m"]);
        assert!(keys.untouched());

        assert_eq!(keys.toggle(mark, "x"), Change::Given);
        assert_eq!(keys.of(mark), ["m", "x"]);
        assert_eq!(keys.toggle(mark, "m"), Change::TakenAway);
        assert_eq!(keys.of(mark), ["x"]);
        assert!(keys.has(mark, "x") && !keys.has(mark, "m"));
        assert!(keys.changed(mark));

        // Back to what it starts with, it is no longer kept.
        assert_eq!(keys.toggle(mark, "m"), Change::Given);
        assert_eq!(keys.toggle(mark, "x"), Change::TakenAway);
        assert!(keys.untouched());
    }

    #[test]
    fn a_key_another_command_has_in_the_same_place_is_refused() {
        let mut keys = Keys::default();
        let mark = find("browse.mark");
        // Down in the folder list, and Copy wherever Browse is.
        assert_eq!(keys.toggle(mark, "j"), Change::Refused("Move down"));
        assert_eq!(keys.toggle(mark, "ctrl+c"), Change::Refused("Copy"));
        assert_eq!(
            keys.toggle(mark, "ctrl+g"),
            Change::Refused("Go to a folder by name")
        );
        // The ages are a key of disk usage, where the folder list is not.
        assert_eq!(keys.toggle(mark, "a"), Change::Given);
        assert!(keys.has(find("disk.ages"), "a"));

        // Once Down lets go of it, the key is free.
        let down = find("browse.down");
        assert_eq!(keys.toggle(down, "j"), Change::TakenAway);
        assert_eq!(keys.toggle(mark, "j"), Change::Given);
        // And Down cannot have its own keys back while Mark has one.
        assert_eq!(keys.reset(down), Err("Mark or unmark for deletion"));
        assert_eq!(keys.toggle(mark, "j"), Change::TakenAway);
        assert_eq!(keys.reset(down), Ok(true));
        assert_eq!(keys.reset(down), Ok(false));
        assert_eq!(keys.of(down), ["down", "j"]);
    }

    #[test]
    fn the_keys_come_back_from_the_settings_as_they_went() {
        let mut keys = Keys::default();
        let mark = find("browse.mark");
        keys.toggle(mark, "x");
        keys.toggle(mark, "m");
        let quit = find("quit");
        keys.toggle(quit, "ctrl+q");
        let kept = keys.kept();
        assert_eq!(kept["browse.mark"], ["x"]);
        assert!(kept["quit"].is_empty());

        let again = Keys::from_kept(&kept);
        assert_eq!(again.of(mark), ["x"]);
        assert!(again.of(quit).is_empty());
        assert_eq!(again.of(find("copy")), ["ctrl+c"]);
    }

    #[test]
    fn what_the_settings_have_that_cannot_be_is_dropped() {
        let mut kept = BTreeMap::new();
        kept.insert("no-such-command".to_string(), vec!["x".to_string()]);
        kept.insert(
            "browse.mark".to_string(),
            vec![
                "x".to_string(),
                "x".to_string(),
                "shift+ctrl+x".to_string(),
                "".to_string(),
                "ctrl+".to_string(),
            ],
        );
        // The keys it starts with, in another order, are no change.
        kept.insert(
            "browse.down".to_string(),
            vec!["j".to_string(), "down".to_string()],
        );
        let keys = Keys::from_kept(&kept);
        assert_eq!(keys.of(find("browse.mark")), ["x"]);
        assert!(!keys.changed(find("browse.down")));
        assert_eq!(keys.kept().len(), 1);
    }
}
