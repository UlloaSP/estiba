//! The folders that cloud storage keeps on this computer: OneDrive, Dropbox,
//! iCloud Drive and any other program that tells Windows where its folder
//! is. Without GPUI.
//!
//! Nothing here talks to a provider. The program of each one keeps its
//! folder in step, and Windows lists those folders in the registry.

use std::path::{Path, PathBuf};

use windows::{
    Win32::{
        Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS},
        System::Registry::{
            HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, RRF_RT_REG_EXPAND_SZ,
            RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegGetValueW, RegOpenKeyExW,
        },
        UI::Shell::SHLoadIndirectString,
    },
    core::{PCWSTR, PWSTR},
};

use crate::files::{from_wide, wide};

pub struct Folder {
    /// What the provider calls it: "OneDrive - Personal".
    pub name: String,
    pub path: PathBuf,
}

const ROOTS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager";
/// More keys or values than this under one key are not looked at.
const MOST: u32 = 64;

/// One provider as the registry has it.
struct Found {
    /// Its key: the provider, the user and the account, with `!` between.
    key: String,
    name: Option<String>,
    /// The folder of each user of this computer who has one.
    folders: Vec<String>,
}

/// The cloud folders this user can open, by name.
pub fn folders() -> Vec<Folder> {
    pick(read(), |path| path.is_dir())
}

fn pick(found: Vec<Found>, there: impl Fn(&Path) -> bool) -> Vec<Folder> {
    let mut folders: Vec<Folder> = Vec::new();
    for provider in found {
        // A name Windows could not look up still starts with its `@`.
        let name = provider
            .name
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty() && !name.starts_with('@'))
            .or_else(|| provider.key.split('!').next().map(str::to_string))
            .filter(|name| !name.is_empty());
        let Some(name) = name else { continue };
        for folder in provider.folders {
            let path = PathBuf::from(folder);
            let known = folders.iter().any(|known| {
                known
                    .path
                    .as_os_str()
                    .eq_ignore_ascii_case(path.as_os_str())
            });
            if !known && there(&path) {
                folders.push(Folder {
                    name: name.clone(),
                    path,
                });
            }
        }
    }
    folders.sort_by_key(|folder| folder.name.to_lowercase());
    folders
}

fn read() -> Vec<Found> {
    let Some(roots) = Key::open(ROOTS) else {
        return Vec::new();
    };
    roots
        .keys()
        .into_iter()
        .map(|key| {
            let below = format!(r"{ROOTS}\{key}");
            Found {
                name: text(&below, "DisplayNameResource").map(named),
                folders: Key::open(&format!(r"{below}\UserSyncRoots"))
                    .map(|roots| roots.texts())
                    .unwrap_or_default(),
                key,
            }
        })
        .collect()
}

/// A name written as `@file,-number` is kept in that file, in the language
/// of this Windows.
fn named(name: String) -> String {
    if !name.starts_with('@') {
        return name;
    }
    let source = wide(name.as_ref());
    let mut out = [0u16; 512];
    match unsafe { SHLoadIndirectString(PCWSTR(source.as_ptr()), &mut out, None) } {
        Ok(()) => from_wide(&out),
        Err(_) => name,
    }
}

fn text(key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key.as_ref()), wide(name.as_ref()));
    let kinds = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    unsafe {
        let mut bytes = 0u32;
        let sized = RegGetValueW(
            HKEY_LOCAL_MACHINE,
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
            HKEY_LOCAL_MACHINE,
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

/// A key of the registry that everyone on this computer shares, open to be
/// read.
struct Key(HKEY);

impl Key {
    fn open(path: &str) -> Option<Key> {
        let path = wide(path.as_ref());
        let mut opened = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(path.as_ptr()),
                None,
                KEY_READ,
                &mut opened,
            )
        };
        (status == ERROR_SUCCESS).then_some(Key(opened))
    }

    /// The names of the keys under this one.
    fn keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        for index in 0..MOST {
            let mut name = [0u16; 512];
            let mut length = name.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status == ERROR_SUCCESS {
                keys.push(from_wide(&name));
            }
        }
        keys
    }

    /// The values of this key that are text, whatever their names.
    fn texts(&self) -> Vec<String> {
        let mut texts = Vec::new();
        for index in 0..MOST {
            let mut name = [0u16; 512];
            let mut name_length = name.len() as u32;
            let mut data = [0u16; 1024];
            // One short of the whole, so that the text always ends in a zero.
            let mut bytes = (data.len() * 2 - 2) as u32;
            let mut kind = 0u32;
            let status = unsafe {
                RegEnumValueW(
                    self.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut name_length,
                    None,
                    Some(&mut kind),
                    Some(data.as_mut_ptr().cast()),
                    Some(&mut bytes),
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status == ERROR_SUCCESS && (kind == REG_SZ.0 || kind == REG_EXPAND_SZ.0) {
                texts.push(from_wide(&data));
            }
        }
        texts
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(key: &str, name: Option<&str>, folders: &[&str]) -> Found {
        Found {
            key: key.to_string(),
            name: name.map(str::to_string),
            folders: folders.iter().map(|folder| folder.to_string()).collect(),
        }
    }

    fn listed(found: Vec<Found>) -> Vec<(String, String)> {
        pick(found, |path| !path.starts_with(r"C:\Users\other"))
            .into_iter()
            .map(|folder| (folder.name, folder.path.to_string_lossy().into_owned()))
            .collect()
    }

    #[test]
    fn a_folder_takes_the_name_its_provider_gives() {
        let folders = listed(vec![
            found(
                "OneDrive!S-1-5-21-1!Personal",
                Some("OneDrive - Personal"),
                &[r"C:\Users\ana\OneDrive"],
            ),
            found("Dropbox!S-1-5-21-1!1", None, &[r"D:\Dropbox"]),
            found(
                "iCloudDrive!S-1-5-21-1!x",
                Some("@C:\\gone.dll,-12"),
                &[r"C:\Users\ana\iCloudDrive"],
            ),
        ]);
        assert_eq!(
            folders,
            [
                ("Dropbox".to_string(), r"D:\Dropbox".to_string()),
                (
                    "iCloudDrive".to_string(),
                    r"C:\Users\ana\iCloudDrive".to_string()
                ),
                (
                    "OneDrive - Personal".to_string(),
                    r"C:\Users\ana\OneDrive".to_string()
                ),
            ]
        );
    }

    #[test]
    fn a_folder_that_is_not_there_or_comes_twice_is_left_out() {
        let folders = listed(vec![
            found(
                "OneDrive!S-1-5-21-1!Personal",
                Some("OneDrive"),
                &[r"C:\Users\other\OneDrive", r"C:\Users\ana\OneDrive"],
            ),
            found(
                "OneDrive!S-1-5-21-1!Again",
                Some("OneDrive again"),
                &[r"c:\users\ana\onedrive"],
            ),
            found("!S-1-5-21-1!x", None, &[r"D:\Nameless"]),
        ]);
        assert_eq!(
            folders,
            [("OneDrive".to_string(), r"C:\Users\ana\OneDrive".to_string())]
        );
    }
}
