//! Taking Explorer's place: the registry values that put "Open in Estiba" in
//! the menu of a folder, and the ones that send folders and Win+E to Estiba.
//! All of them are the user's own (`HKEY_CURRENT_USER`), so nothing here
//! needs administrator rights, and what was there before is kept to be put
//! back. Nothing here knows about GPUI.

use std::{ffi::OsStr, io, path::Path};

use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ,
            RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW, RegDeleteKeyW, RegDeleteTreeW,
            RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegSetKeyValueW,
        },
        UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify},
    },
    core::PCWSTR,
};

use crate::files::{from_wide, wide};

/// The user's part of the registry, or something that stands in for it in a
/// test. Keys are paths below the root, and the value with no name is the
/// one Windows calls the default.
pub trait Registry {
    fn read(&self, key: &str, name: &str) -> Option<String>;
    fn write(&mut self, key: &str, name: &str, value: &str) -> io::Result<()>;
    /// Removes one value. One that is not there is no error.
    fn remove(&mut self, key: &str, name: &str) -> io::Result<()>;
    /// Removes a key with everything under it. One that is not there is no
    /// error.
    fn remove_key(&mut self, key: &str) -> io::Result<()>;
    /// Whether a key is there with no value and no key under it.
    fn is_empty(&self, key: &str) -> bool;
}

const CLASSES: &str = r"Software\Classes";
/// The name of the entry in a folder's menu, as the registry knows it.
const VERB: &str = "estiba";
/// What Windows starts for Win+E. A command of the user's own takes the
/// place of Explorer's, and the empty `DelegateExecute` is what makes Windows
/// run the command instead of the handler it names for everyone.
const NEW_WINDOW: &str =
    r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command";
/// Where the values that Estiba replaced are kept until they are put back.
const KEPT: &str = r"Software\Estiba\Before";
/// The command for Win+E as Estiba wrote it, which is how it knows the
/// command is still its own.
const WROTE: &str = r"Software\Estiba\Wrote";
const KEPT_IN: &str = r"Software\Estiba";

/// A value as it is written: the key, the name and the text.
pub type Value = (String, &'static str, String);

fn class(path: &str) -> String {
    format!(r"{CLASSES}\{path}")
}

/// What puts "Open in Estiba" in the menu of a folder, of a drive and of the
/// empty space inside a folder.
pub fn menu_values(exe: &Path) -> Vec<Value> {
    let exe = exe.display();
    let mut values = Vec::new();
    for (place, folder) in [
        (r"Directory\shell", "%1"),
        (r"Drive\shell", "%1"),
        (r"Directory\Background\shell", "%V"),
    ] {
        let verb = class(&format!(r"{place}\{VERB}"));
        values.push((verb.clone(), "", "Open in Estiba".to_string()));
        values.push((verb.clone(), "Icon", format!("{exe}")));
        values.push((
            format!(r"{verb}\command"),
            "",
            format!("\"{exe}\" \"{folder}\""),
        ));
    }
    values
}

/// What makes that entry the one a folder or a drive opens with, and Win+E
/// start Estiba.
pub fn default_values(exe: &Path) -> Vec<Value> {
    vec![
        (class(r"Directory\shell"), "", VERB.to_string()),
        (class(r"Drive\shell"), "", VERB.to_string()),
        (NEW_WINDOW.to_string(), "", format!("\"{}\"", exe.display())),
        (NEW_WINDOW.to_string(), "DelegateExecute", String::new()),
    ]
}

/// Whether a value that is there now was written by an Estiba, this one or
/// one that has moved since.
fn is_ours(registry: &impl Registry, key: &str, name: &str) -> bool {
    let Some(now) = registry.read(key, name) else {
        return false;
    };
    // The entry in the menu has a name no other program uses.
    if key != NEW_WINDOW {
        return now == VERB;
    }
    // A command for Win+E can be any program's, so Estiba notes the one it
    // wrote. The value next to the command is whoever's the command is.
    let wrote = |name: &str| {
        let wrote = registry.read(WROTE, &kept_name(key, name));
        wrote.is_some() && wrote == registry.read(key, name)
    };
    wrote("") && (name.is_empty() || wrote(name))
}

fn kept_name(key: &str, name: &str) -> String {
    format!("{key}|{name}")
}

/// Where things stand for this exe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// Explorer's menu has "Open in Estiba" and it starts this exe.
    pub in_menu: bool,
    /// Folders, drives and Win+E open this exe.
    pub default: bool,
}

pub fn state(registry: &impl Registry, exe: &Path) -> State {
    let all = |values: Vec<Value>| {
        values
            .iter()
            .all(|(key, name, value)| registry.read(key, name).as_ref() == Some(value))
    };
    let in_menu = all(menu_values(exe));
    State {
        in_menu,
        default: in_menu && all(default_values(exe)),
    }
}

pub fn add_to_menu(registry: &mut impl Registry, exe: &Path) -> io::Result<()> {
    for (key, name, value) in menu_values(exe) {
        registry.write(&key, name, &value)?;
    }
    Ok(())
}

/// Takes the entry out of the menu. Folders open through it while Estiba is
/// the default, so they are given back first.
pub fn remove_from_menu(registry: &mut impl Registry, exe: &Path) -> io::Result<()> {
    give_back(registry, exe)?;
    for place in [
        r"Directory\shell",
        r"Drive\shell",
        r"Directory\Background\shell",
    ] {
        let place = class(place);
        registry.remove_key(&format!(r"{place}\{VERB}"))?;
        prune(registry, &place)?;
    }
    Ok(())
}

/// Sends folders, drives and Win+E to this exe, and keeps what each value
/// was so that `give_back` can put it back.
pub fn take_over(registry: &mut impl Registry, exe: &Path) -> io::Result<()> {
    add_to_menu(registry, exe)?;
    let values = default_values(exe);
    // Whose each value is, asked before any is written: the command for
    // Win+E tells whose the value next to it is.
    let ours: Vec<bool> = values
        .iter()
        .map(|(key, name, _)| is_ours(registry, key, name))
        .collect();
    for ((key, name, value), ours) in values.into_iter().zip(ours) {
        // What an Estiba wrote is not what was there before it.
        if !ours {
            match registry.read(&key, name) {
                Some(before) => registry.write(KEPT, &kept_name(&key, name), &before)?,
                None => registry.remove(KEPT, &kept_name(&key, name))?,
            }
        }
        registry.write(&key, name, &value)?;
        if key == NEW_WINDOW {
            registry.write(WROTE, &kept_name(&key, name), &value)?;
        }
    }
    Ok(())
}

/// Puts back what `take_over` replaced. A value another program has changed
/// since is that program's, and stays.
pub fn give_back(registry: &mut impl Registry, exe: &Path) -> io::Result<()> {
    let values = default_values(exe);
    let ours: Vec<bool> = values
        .iter()
        .map(|(key, name, _)| is_ours(registry, key, name))
        .collect();
    for ((key, name, _), ours) in values.into_iter().zip(ours) {
        if ours {
            match registry.read(KEPT, &kept_name(&key, name)) {
                Some(before) => registry.write(&key, name, &before)?,
                None => registry.remove(&key, name)?,
            }
            prune(registry, &key)?;
        }
        // Estiba's notes go either way: they are about a value that is no
        // longer its own.
        registry.remove(KEPT, &kept_name(&key, name))?;
        registry.remove(WROTE, &kept_name(&key, name))?;
    }
    for key in [KEPT, WROTE, KEPT_IN] {
        if registry.is_empty(key) {
            registry.remove_key(key)?;
        }
    }
    Ok(())
}

/// Removes a key that was left with nothing in it, and the ones above it
/// that are left the same way. An empty key of the user's can hide the one
/// Windows has for everyone.
fn prune(registry: &mut impl Registry, key: &str) -> io::Result<()> {
    let mut key = key;
    while key.len() > CLASSES.len() + 1 && registry.is_empty(key) {
        registry.remove_key(key)?;
        match key.rsplit_once('\\') {
            Some((parent, _)) => key = parent,
            None => break,
        }
    }
    Ok(())
}

/// The folder a command line names. Windows hands a drive over as `"C:\"`,
/// and the rules for a command line read that last `\"` as a quote inside
/// the name, which no folder has.
pub fn folder_named(argument: &OsStr) -> std::path::PathBuf {
    match argument.to_str().and_then(|text| text.strip_suffix('"')) {
        Some(drive) => format!("{drive}\\").into(),
        None => argument.into(),
    }
}

/// `HKEY_CURRENT_USER` itself.
pub struct User;

fn failed(status: WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(status.0 as i32)
}

fn done(status: WIN32_ERROR) -> io::Result<()> {
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(failed(status))
    }
}

impl Registry for User {
    fn read(&self, key: &str, name: &str) -> Option<String> {
        let (key, name) = (wide(key.as_ref()), wide(name.as_ref()));
        let kinds = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
        unsafe {
            let mut bytes = 0u32;
            let sized = RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                kinds,
                None,
                None,
                Some(&mut bytes),
            );
            if sized != ERROR_SUCCESS {
                return None;
            }
            let mut text = vec![0u16; bytes as usize / 2 + 1];
            let mut bytes = (text.len() * 2) as u32;
            let read = RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                kinds,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut bytes),
            );
            (read == ERROR_SUCCESS).then(|| from_wide(&text))
        }
    }

    fn write(&mut self, key: &str, name: &str, value: &str) -> io::Result<()> {
        let (key, name, value) = (
            wide(key.as_ref()),
            wide(name.as_ref()),
            wide(value.as_ref()),
        );
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                REG_SZ.0,
                Some(value.as_ptr().cast()),
                (value.len() * 2) as u32,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(failed(status))
        }
    }

    fn remove(&mut self, key: &str, name: &str) -> io::Result<()> {
        let (key, name) = (wide(key.as_ref()), wide(name.as_ref()));
        done(unsafe {
            RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
            )
        })
    }

    fn remove_key(&mut self, key: &str) -> io::Result<()> {
        let key = wide(key.as_ref());
        // Everything under it, and then the key, whichever of the two the
        // first call leaves.
        done(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) })?;
        done(unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) })
    }

    fn is_empty(&self, key: &str) -> bool {
        let key = wide(key.as_ref());
        unsafe {
            let mut opened = HKEY::default();
            let status = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                None,
                KEY_READ,
                &mut opened,
            );
            if status != ERROR_SUCCESS {
                return false;
            }
            let (mut keys, mut values) = (0u32, 0u32);
            let counted = RegQueryInfoKeyW(
                opened,
                None,
                None,
                None,
                Some(&mut keys),
                None,
                None,
                Some(&mut values),
                None,
                None,
                None,
                None,
            );
            let _ = RegCloseKey(opened);
            counted == ERROR_SUCCESS && keys == 0 && values == 0
        }
    }
}

/// Tells Explorer that what opens a folder has changed, so that it does not
/// wait for the next sign-in to notice.
pub fn tell_explorer() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// A registry in memory: the values of each key, by name. A key is there
    /// while it has a value or a key under it, as one made by a write is.
    #[derive(Clone, Debug, Default, PartialEq)]
    struct Memory(BTreeMap<String, BTreeMap<String, String>>);

    impl Memory {
        fn with(values: &[(&str, &str, &str)]) -> Memory {
            let mut memory = Memory::default();
            for (key, name, value) in values {
                memory.write(key, name, value).unwrap();
            }
            memory
        }

        fn has_under(&self, key: &str) -> bool {
            let under = format!("{key}\\");
            self.0.keys().any(|other| other.starts_with(&under))
        }
    }

    impl Registry for Memory {
        fn read(&self, key: &str, name: &str) -> Option<String> {
            self.0.get(key)?.get(name).cloned()
        }

        fn write(&mut self, key: &str, name: &str, value: &str) -> io::Result<()> {
            // Writing makes the keys above too, as Windows does.
            let mut above = key;
            while let Some((parent, _)) = above.rsplit_once('\\') {
                self.0.entry(parent.to_string()).or_default();
                above = parent;
            }
            self.0
                .entry(key.to_string())
                .or_default()
                .insert(name.to_string(), value.to_string());
            Ok(())
        }

        fn remove(&mut self, key: &str, name: &str) -> io::Result<()> {
            if let Some(values) = self.0.get_mut(key) {
                values.remove(name);
            }
            Ok(())
        }

        fn remove_key(&mut self, key: &str) -> io::Result<()> {
            let under = format!("{key}\\");
            self.0
                .retain(|other, _| other != key && !other.starts_with(&under));
            Ok(())
        }

        fn is_empty(&self, key: &str) -> bool {
            self.0.get(key).is_some_and(BTreeMap::is_empty) && !self.has_under(key)
        }
    }

    const EXE: &str = r"C:\Tools\estiba.exe";
    const WIN_E: &str = r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command";

    /// What was there before any Estiba: the keys every account has.
    fn untouched() -> Memory {
        let mut memory = Memory::default();
        memory.0.entry("Software".to_string()).or_default();
        memory.0.entry(CLASSES.to_string()).or_default();
        memory
    }

    #[test]
    fn the_values_are_these_and_no_others() {
        let exe = Path::new(EXE);
        let menu = menu_values(exe);
        let text: Vec<(&str, &str, &str)> = menu
            .iter()
            .map(|(key, name, value)| (key.as_str(), *name, value.as_str()))
            .collect();
        assert_eq!(
            text,
            [
                (
                    r"Software\Classes\Directory\shell\estiba",
                    "",
                    "Open in Estiba"
                ),
                (r"Software\Classes\Directory\shell\estiba", "Icon", EXE),
                (
                    r"Software\Classes\Directory\shell\estiba\command",
                    "",
                    r#""C:\Tools\estiba.exe" "%1""#
                ),
                (r"Software\Classes\Drive\shell\estiba", "", "Open in Estiba"),
                (r"Software\Classes\Drive\shell\estiba", "Icon", EXE),
                (
                    r"Software\Classes\Drive\shell\estiba\command",
                    "",
                    r#""C:\Tools\estiba.exe" "%1""#
                ),
                (
                    r"Software\Classes\Directory\Background\shell\estiba",
                    "",
                    "Open in Estiba"
                ),
                (
                    r"Software\Classes\Directory\Background\shell\estiba",
                    "Icon",
                    EXE
                ),
                (
                    r"Software\Classes\Directory\Background\shell\estiba\command",
                    "",
                    r#""C:\Tools\estiba.exe" "%V""#
                ),
            ]
        );
        let default = default_values(exe);
        let text: Vec<(&str, &str, &str)> = default
            .iter()
            .map(|(key, name, value)| (key.as_str(), *name, value.as_str()))
            .collect();
        assert_eq!(
            text,
            [
                (r"Software\Classes\Directory\shell", "", "estiba"),
                (r"Software\Classes\Drive\shell", "", "estiba"),
                (WIN_E, "", r#""C:\Tools\estiba.exe""#),
                (WIN_E, "DelegateExecute", ""),
            ]
        );
        // Every one is the user's own, and none is outside the classes.
        for (key, _, _) in menu.iter().chain(&default) {
            assert!(key.starts_with(r"Software\Classes\"), "{key}");
        }
    }

    #[test]
    fn taking_over_and_giving_back_leaves_no_trace() {
        let exe = Path::new(EXE);
        let mut registry = untouched();
        assert_eq!(state(&registry, exe), State::default());

        add_to_menu(&mut registry, exe).unwrap();
        assert_eq!(
            state(&registry, exe),
            State {
                in_menu: true,
                default: false
            }
        );

        take_over(&mut registry, exe).unwrap();
        assert_eq!(
            state(&registry, exe),
            State {
                in_menu: true,
                default: true
            }
        );
        // Twice is the same as once, and keeps nothing of Estiba's as what
        // was there before.
        let once = registry.clone();
        take_over(&mut registry, exe).unwrap();
        assert_eq!(registry, once);

        give_back(&mut registry, exe).unwrap();
        assert_eq!(
            state(&registry, exe),
            State {
                in_menu: true,
                default: false
            }
        );
        assert_eq!(registry.read(r"Software\Classes\Directory\shell", ""), None);
        assert!(!registry.0.keys().any(|key| key.contains("52205fd8")));
        assert!(!registry.0.contains_key(KEPT_IN));

        remove_from_menu(&mut registry, exe).unwrap();
        assert_eq!(registry, untouched());
    }

    #[test]
    fn what_another_file_manager_had_set_comes_back() {
        let exe = Path::new(EXE);
        let other = [
            (r"Software\Classes\Directory\shell", "", "other"),
            (
                r"Software\Classes\Directory\shell\other\command",
                "",
                r#""C:\Other\other.exe" "%1""#,
            ),
            (WIN_E, "", r#""C:\Other\other.exe""#),
            (WIN_E, "DelegateExecute", ""),
        ];
        let before = Memory::with(&other);
        let mut registry = before.clone();

        take_over(&mut registry, exe).unwrap();
        assert!(state(&registry, exe).default);
        assert_eq!(
            registry.read(r"Software\Classes\Directory\shell\other\command", ""),
            Some(r#""C:\Other\other.exe" "%1""#.to_string())
        );

        // Removing the entry while Estiba is the default gives back first.
        remove_from_menu(&mut registry, exe).unwrap();
        assert_eq!(registry, before);
    }

    #[test]
    fn what_another_program_set_since_is_left_alone() {
        let exe = Path::new(EXE);
        let mut registry = untouched();
        take_over(&mut registry, exe).unwrap();
        registry
            .write(r"Software\Classes\Directory\shell", "", "other")
            .unwrap();
        registry
            .write(WIN_E, "", r#""C:\Other\other.exe""#)
            .unwrap();
        assert!(!state(&registry, exe).default);

        give_back(&mut registry, exe).unwrap();
        assert_eq!(
            registry.read(r"Software\Classes\Directory\shell", ""),
            Some("other".to_string())
        );
        assert_eq!(
            registry.read(WIN_E, ""),
            Some(r#""C:\Other\other.exe""#.to_string())
        );
        assert_eq!(registry.read(WIN_E, "DelegateExecute"), Some(String::new()));
        // The drive was still Estiba's, and is given back.
        assert_eq!(registry.read(r"Software\Classes\Drive\shell", ""), None);
    }

    #[test]
    fn an_estiba_that_moved_is_replaced_not_kept() {
        // Under another name too: a download keeps the name of its release.
        let (old, new) = (Path::new(r"D:\Old\estiba-x64.exe"), Path::new(EXE));
        let mut registry = Memory::with(&[(r"Software\Classes\Drive\shell", "", "other")]);
        let before = registry.clone();
        take_over(&mut registry, old).unwrap();
        assert!(!state(&registry, new).in_menu);

        take_over(&mut registry, new).unwrap();
        assert!(state(&registry, new).default);
        assert!(!state(&registry, old).default);

        remove_from_menu(&mut registry, new).unwrap();
        assert_eq!(registry, before);
    }

    #[test]
    fn the_users_registry_reads_what_is_there() {
        // Every account has this one. Nothing is written.
        assert!(User.read("Environment", "TEMP").is_some());
        assert_eq!(User.read("Environment", "Estiba has no such value"), None);
        assert_eq!(User.read(r"Software\Estiba has no such key", ""), None);
        assert!(!User.is_empty("Environment"));
        assert!(!User.is_empty(r"Software\Estiba has no such key"));
    }

    /// The same round trip in the registry itself, which only a machine that
    /// is thrown away afterwards may run: GitHub's, never a person's.
    #[test]
    fn the_round_trip_holds_in_a_real_registry() {
        if std::env::var_os("GITHUB_ACTIONS").is_none() {
            return;
        }
        let exe = Path::new(EXE);
        let mut registry = User;
        assert_eq!(state(&registry, exe), State::default());
        let before: Vec<Option<String>> = default_values(exe)
            .iter()
            .map(|(key, name, _)| registry.read(key, name))
            .collect();

        take_over(&mut registry, exe).unwrap();
        assert!(state(&registry, exe).default);
        assert_eq!(registry.read(WIN_E, "DelegateExecute"), Some(String::new()));

        give_back(&mut registry, exe).unwrap();
        assert_eq!(
            state(&registry, exe),
            State {
                in_menu: true,
                default: false
            }
        );
        let after: Vec<Option<String>> = default_values(exe)
            .iter()
            .map(|(key, name, _)| registry.read(key, name))
            .collect();
        assert_eq!(after, before);

        remove_from_menu(&mut registry, exe).unwrap();
        assert_eq!(state(&registry, exe), State::default());
        for (key, name, _) in menu_values(exe) {
            assert_eq!(registry.read(&key, name), None, "{key}");
        }
        assert_eq!(registry.read(KEPT_IN, ""), None);
        for key in [KEPT_IN, KEPT, WROTE] {
            assert!(!registry.is_empty(key), "{key}");
        }
    }

    #[test]
    fn a_drive_handed_over_in_quotes_is_still_a_drive() {
        // `estiba.exe "C:\"` arrives as `C:"`.
        assert_eq!(folder_named(OsStr::new("C:\"")), Path::new(r"C:\"));
        assert_eq!(
            folder_named(OsStr::new(r"C:\Photos")),
            Path::new(r"C:\Photos")
        );
    }
}
