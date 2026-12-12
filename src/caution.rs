//! What deserves a second look before it is deleted: what belongs to Windows
//! or to an installed program, and what another program has open. Nothing
//! here forbids a deletion, and nothing here knows about GPUI.

use std::{
    fs,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS},
        System::RestartManager::{
            CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources,
            RmStartSession,
        },
    },
    core::{PCWSTR, PWSTR},
};

use crate::{
    files::{from_wide, wide},
    lang::{en, t, tf},
};

const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
const ACCESS_DELETE: u32 = 0x0001_0000;
const SHARE_EVERYTHING: u32 = 0x7;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const ERROR_SHARING_VIOLATION: i32 = 32;
const ERROR_LOCK_VIOLATION: i32 = 33;

/// How far into a folder the search for open files goes. Past either limit
/// the folder gets no warning, which is the honest answer: nobody looked.
const FILES_TRIED: usize = 20_000;
const TIME_TRIED: Duration = Duration::from_secs(1);
/// Windows is asked who holds at most this many files of one folder.
const FILES_ASKED_ABOUT: usize = 48;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caution {
    /// Windows or an installed program owns it. The text says which.
    System(&'static str),
    /// A program has it open, or has a file inside it open. `by` is empty
    /// when Windows does not say which program.
    InUse { by: Vec<String>, inside: bool },
}

impl Caution {
    /// One short line, for a row or a dialog.
    pub fn note(&self) -> String {
        match self {
            Caution::System(note) => t(note).to_string(),
            Caution::InUse { by, inside } => {
                let who = match by.as_slice() {
                    [] => t("another program").to_string(),
                    [one] => one.clone(),
                    [one, other] => tf!("{} and {}", one, other),
                    [one, other, rest @ ..] => tf!("{}, {} and {} more", one, other, rest.len()),
                };
                if *inside {
                    tf!("Has files in use by {}", who)
                } else {
                    tf!("In use by {}", who)
                }
            }
        }
    }
}

/// Where Windows keeps itself and what is installed, on this machine.
pub struct Places {
    windows: Option<PathBuf>,
    programs: Vec<PathBuf>,
    program_data: Option<PathBuf>,
    users: Option<PathBuf>,
}

impl Places {
    pub fn from_env() -> Places {
        let folder = |variable: &str| {
            std::env::var_os(variable)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let mut programs: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
            .into_iter()
            .filter_map(folder)
            .collect();
        programs.dedup();
        Places {
            windows: folder("SystemRoot"),
            programs,
            program_data: folder("ProgramData"),
            users: folder("PUBLIC")
                .or_else(|| folder("USERPROFILE"))
                .and_then(|inside| inside.parent().map(Path::to_path_buf)),
        }
    }

    /// Says why `path` belongs to the system, when it does. `attributes` are
    /// its file attributes, zero when they are not known.
    pub fn system_note(&self, path: &Path, attributes: u32) -> Option<&'static str> {
        let Some(name) = path.file_name() else {
            return Some(en!("A whole drive"));
        };
        let name = name.to_string_lossy().to_lowercase();
        let at_drive_root = path.parent().is_some_and(|drive| drive.parent().is_none());
        if at_drive_root {
            match name.as_str() {
                en!("pagefile.sys") | en!("swapfile.sys") => {
                    return Some(en!("The page file of Windows"));
                }
                en!("hiberfil.sys") => return Some(en!("The hibernation file of Windows")),
                en!("$recycle.bin") => return Some(en!("The Recycle Bin of this drive")),
                "system volume information" => {
                    return Some(en!("Restore points and the search index of this drive"));
                }
                "bootmgr" | "bootnxt" | "boot" | "efi" | "recovery" | "$winreagent" => {
                    return Some(en!("Needed to start or repair Windows"));
                }
                _ => {}
            }
        }
        if let Some(depth) = self.windows.as_deref().and_then(|base| below(path, base)) {
            return Some(match depth {
                0 => en!("The Windows folder"),
                _ => en!("Part of Windows"),
            });
        }
        if let Some(depth) = self.programs.iter().find_map(|base| below(path, base)) {
            return Some(match depth {
                0 => en!("Holds the installed programs"),
                _ => en!("Part of an installed program"),
            });
        }
        if let Some(depth) = self
            .program_data
            .as_deref()
            .and_then(|base| below(path, base))
        {
            return Some(match depth {
                0 => en!("Holds the data of installed programs"),
                _ => en!("Data of an installed program"),
            });
        }
        if let Some(depth) = self.users.as_deref().and_then(|base| below(path, base)) {
            let parent = path
                .parent()
                .and_then(Path::file_name)
                .map(|parent| parent.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            match (depth, name.as_str()) {
                (0, _) => return Some(en!("Holds the files of every user")),
                (1, _) => return Some(en!("A whole user profile")),
                (2, en!("appdata")) => return Some(en!("Settings and data of your programs")),
                (3, "local" | "roaming" | "locallow") if parent == "appdata" => {
                    return Some(en!("Settings and data of your programs"));
                }
                _ => {}
            }
        }
        (attributes & FILE_ATTRIBUTE_SYSTEM != 0)
            .then_some(en!("Marked by Windows as a system file"))
    }
}

/// How many folders below `base` the path is. Zero when it is `base` itself,
/// `None` when it is somewhere else. Windows paths ignore case.
fn below(path: &Path, base: &Path) -> Option<usize> {
    let mut rest = path.components();
    for part in base.components() {
        let own = rest.next()?;
        if !own.as_os_str().eq_ignore_ascii_case(part.as_os_str()) {
            return None;
        }
    }
    Some(rest.count())
}

/// Looks at each path on disk and returns the warnings, each with the path
/// it is about. A path with nothing to say is left out.
pub fn inspect_all(paths: &[PathBuf]) -> Vec<(PathBuf, Caution)> {
    let places = Places::from_env();
    let mut found = Vec::new();
    for path in paths {
        let Ok(meta) = fs::symlink_metadata(path) else {
            continue;
        };
        if let Some(note) = places.system_note(path, meta.file_attributes()) {
            found.push((path.clone(), Caution::System(note)));
        }
        // A link is removed without touching what it points at.
        if meta.file_type().is_symlink() {
            continue;
        }
        if let Some(caution) = in_use(path, meta.is_dir()) {
            found.push((path.clone(), caution));
        }
    }
    found
}

fn in_use(path: &Path, is_dir: bool) -> Option<Caution> {
    let (blocked, programs) = if is_dir {
        open_files_inside(path)
    } else {
        let blocked = is_blocked(path);
        let ask = blocked || runs_as_code(path);
        (
            blocked,
            ask.then(|| path.to_path_buf()).into_iter().collect(),
        )
    };
    let by = if programs.is_empty() {
        Vec::new()
    } else {
        programs_using(&programs)
    };
    (blocked || !by.is_empty()).then_some(Caution::InUse { by, inside: is_dir })
}

/// Whether a program holds the file in a way that stops a deletion. Opening
/// it this way shares everything, so it never gets in that program's way.
fn is_blocked(path: &Path) -> bool {
    let opened = fs::OpenOptions::new()
        .access_mode(ACCESS_DELETE)
        .share_mode(SHARE_EVERYTHING)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path);
    matches!(
        opened.map_err(|error| error.raw_os_error()),
        Err(Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION))
    )
}

/// A running program keeps its exe and its libraries without holding them
/// open, so only Windows can say whether these are in use.
fn runs_as_code(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        ["exe", "dll", "sys", "ocx", "node", "pyd"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// Walks a folder for files that are held open. Returns whether one was
/// found, and the files worth asking Windows about.
fn open_files_inside(folder: &Path) -> (bool, Vec<PathBuf>) {
    let started = Instant::now();
    let mut tried = 0;
    let mut blocked = Vec::new();
    let mut code = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    'walk: while let Some(dir) = pending.pop() {
        let Ok(reader) = fs::read_dir(&dir) else {
            continue;
        };
        for item in reader.flatten() {
            let Ok(kind) = item.file_type() else { continue };
            if kind.is_symlink() {
                continue;
            }
            let path = item.path();
            if kind.is_dir() {
                pending.push(path);
                continue;
            }
            tried += 1;
            if is_blocked(&path) {
                blocked.push(path);
            } else if runs_as_code(&path) && code.len() < FILES_ASKED_ABOUT {
                code.push(path);
            }
            if tried >= FILES_TRIED || blocked.len() >= 8 || started.elapsed() > TIME_TRIED {
                break 'walk;
            }
        }
    }
    let found = !blocked.is_empty();
    blocked.extend(code);
    blocked.truncate(FILES_ASKED_ABOUT);
    (found, blocked)
}

/// Asks the Restart Manager which programs use any of `files`. It answers
/// with the names people know them by, and leaves Estiba itself out.
fn programs_using(files: &[PathBuf]) -> Vec<String> {
    let wide_paths: Vec<Vec<u16>> = files.iter().map(|path| wide(path.as_os_str())).collect();
    let pointers: Vec<PCWSTR> = wide_paths
        .iter()
        .map(|path| PCWSTR(path.as_ptr()))
        .collect();
    let mut names = Vec::new();
    let mut session = 0u32;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    unsafe {
        if RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())) != ERROR_SUCCESS {
            return names;
        }
        if RmRegisterResources(session, Some(&pointers), None, None) == ERROR_SUCCESS {
            let mut infos: Vec<RM_PROCESS_INFO> = Vec::new();
            let (mut needed, mut count, mut reasons) = (0u32, 0u32, 0u32);
            // The list can grow between the call that sizes it and the call
            // that fills it.
            for _ in 0..4 {
                let status = RmGetList(
                    session,
                    &mut needed,
                    &mut count,
                    (!infos.is_empty()).then_some(infos.as_mut_ptr()),
                    &mut reasons,
                );
                if status == ERROR_MORE_DATA {
                    infos = vec![RM_PROCESS_INFO::default(); needed as usize];
                    count = needed;
                    continue;
                }
                if status == ERROR_SUCCESS {
                    for info in infos.iter().take(count as usize) {
                        let name = from_wide(&info.strAppName);
                        if info.Process.dwProcessId != std::process::id()
                            && !name.is_empty()
                            && !names.contains(&name)
                        {
                            names.push(name);
                        }
                    }
                }
                break;
            }
        }
        let _ = RmEndSession(session);
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> Places {
        Places {
            windows: Some(PathBuf::from("C:\\Windows")),
            programs: vec![
                PathBuf::from("C:\\Program Files"),
                PathBuf::from("C:\\Program Files (x86)"),
            ],
            program_data: Some(PathBuf::from("C:\\ProgramData")),
            users: Some(PathBuf::from("C:\\Users")),
        }
    }

    #[test]
    fn system_places_are_named() {
        let places = places();
        let note = |path: &str| places.system_note(Path::new(path), 0);
        assert_eq!(note("C:\\"), Some("A whole drive"));
        assert_eq!(note("C:\\Windows"), Some("The Windows folder"));
        assert_eq!(
            note("c:\\windows\\System32\\drivers\\etc\\hosts"),
            Some("Part of Windows")
        );
        assert_eq!(
            note("C:\\Program Files"),
            Some("Holds the installed programs")
        );
        assert_eq!(
            note("C:\\Program Files (x86)\\Tool\\tool.exe"),
            Some("Part of an installed program")
        );
        assert_eq!(
            note("C:\\ProgramData\\Tool"),
            Some("Data of an installed program")
        );
        assert_eq!(note("C:\\pagefile.sys"), Some("The page file of Windows"));
        assert_eq!(
            note("D:\\$RECYCLE.BIN"),
            Some("The Recycle Bin of this drive")
        );
        assert_eq!(note("C:\\Users\\ana"), Some("A whole user profile"));
        assert_eq!(
            note("C:\\Users\\ana\\AppData\\Local"),
            Some("Settings and data of your programs")
        );
    }

    #[test]
    fn ordinary_places_are_not() {
        let places = places();
        let note = |path: &str| places.system_note(Path::new(path), 0);
        assert_eq!(note("C:\\Users\\ana\\Downloads\\setup.exe"), None);
        assert_eq!(note("C:\\Users\\ana\\AppData\\Local\\Temp"), None);
        assert_eq!(note("C:\\Windows.old"), None);
        assert_eq!(note("D:\\Projects\\Windows"), None);
        assert_eq!(note("D:\\Projects\\local"), None);
        // A page file is one only at the top of a drive.
        assert_eq!(note("D:\\Backups\\pagefile.sys"), None);
        assert_eq!(
            places.system_note(Path::new("D:\\Photos\\desktop.ini"), FILE_ATTRIBUTE_SYSTEM),
            Some("Marked by Windows as a system file")
        );
    }

    #[test]
    fn notes_name_the_programs() {
        let in_use = |by: &[&str], inside| {
            Caution::InUse {
                by: by.iter().map(|name| name.to_string()).collect(),
                inside,
            }
            .note()
        };
        assert_eq!(in_use(&[], false), "In use by another program");
        assert_eq!(in_use(&["Word"], false), "In use by Word");
        assert_eq!(
            in_use(&["Word", "Excel"], true),
            "Has files in use by Word and Excel"
        );
        assert_eq!(
            in_use(&["Word", "Excel", "Code", "Git"], false),
            "In use by Word, Excel and 2 more"
        );
    }

    #[test]
    fn a_file_held_open_is_in_use() {
        let dir = std::env::temp_dir().join(format!("estiba-caution-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("inner")).unwrap();
        let held = dir.join("inner").join("held.txt");
        let free = dir.join("free.txt");
        fs::write(&held, b"held").unwrap();
        fs::write(&free, b"free").unwrap();

        // No sharing at all, as a program that locks its document does.
        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&held)
            .unwrap();
        assert!(is_blocked(&held));
        assert!(!is_blocked(&free));
        let found = inspect_all(&[dir.clone(), held.clone(), free.clone()]);
        assert!(found.iter().any(|(path, caution)| path == &dir
            && matches!(caution, Caution::InUse { inside: true, .. })));
        assert!(found.iter().any(|(path, caution)| path == &held
            && matches!(caution, Caution::InUse { inside: false, .. })));
        assert!(!found.iter().any(|(path, _)| path == &free));

        drop(handle);
        assert!(inspect_all(&[dir.clone(), held]).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
