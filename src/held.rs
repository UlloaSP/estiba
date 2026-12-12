//! What Windows itself keeps on a drive, how much each takes, and how each is
//! given back. Estiba only shows these: nothing here deletes. None of it
//! knows about GPUI.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::lang::t;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Hibernation,
    PageFile,
    UpdateDownloads,
    PreviousWindows,
    UpgradeFiles,
    RestorePoints,
}

/// What the button of a row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Puts a command on the clipboard, for a terminal opened as
    /// administrator.
    Copy(&'static str),
    /// Starts a program of Windows, by its file name in System32.
    Run(&'static str),
    /// Opens a page of Settings.
    Open(&'static str),
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::Copy(_) => t("Copy the command"),
            Action::Run("SystemPropertiesPerformance.exe") => t("Open Performance Options"),
            Action::Run(_) => t("Open System Protection"),
            Action::Open(_) => t("Open Storage settings"),
        }
    }
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Kind::Hibernation => t("Hibernation file"),
            Kind::PageFile => t("Page file"),
            Kind::UpdateDownloads => t("Windows Update downloads"),
            Kind::PreviousWindows => t("Previous Windows installation"),
            Kind::UpgradeFiles => t("Windows upgrade files"),
            Kind::RestorePoints => t("Restore points"),
        }
    }

    /// What it is for.
    pub fn about(self) -> &'static str {
        match self {
            Kind::Hibernation => t(
                "Windows writes the memory here to hibernate, and to start fast after a shutdown.",
            ),
            Kind::PageFile => t("Memory on disk, for when the real memory fills up."),
            Kind::UpdateDownloads => {
                t("Updates that Windows downloaded. It keeps them after they are installed.")
            }
            Kind::PreviousWindows => {
                t("The Windows from before the last upgrade, kept in case you go back to it.")
            }
            Kind::UpgradeFiles => t("What an upgrade of Windows downloaded and worked with."),
            Kind::RestorePoints => {
                t("Copies of system files from before updates and installs, to return to.")
            }
        }
    }

    /// How the space is given back.
    pub fn how(self) -> &'static str {
        match self {
            Kind::Hibernation => t(
                "Turning hibernation off removes the file: run powercfg /hibernate off in a terminal opened as administrator. Fast startup goes with it.",
            ),
            Kind::PageFile => t(
                "Its size is set in Performance Options: Advanced, then Virtual memory. A smaller one takes effect after a restart.",
            ),
            Kind::UpdateDownloads => {
                t("Storage settings clear them: Cleanup recommendations, or Temporary files.")
            }
            Kind::PreviousWindows => t(
                "Storage settings remove it, under Cleanup recommendations. Windows also removes it by itself some days after the upgrade.",
            ),
            Kind::UpgradeFiles => t("Storage settings remove them, under Cleanup recommendations."),
            Kind::RestorePoints => t(
                "System Protection sets how much they may take, and deletes them: choose the drive, then Configure.",
            ),
        }
    }

    pub fn action(self) -> Action {
        match self {
            Kind::Hibernation => Action::Copy("powercfg /hibernate off"),
            Kind::PageFile => Action::Run("SystemPropertiesPerformance.exe"),
            Kind::RestorePoints => Action::Run("SystemPropertiesProtection.exe"),
            Kind::UpdateDownloads | Kind::PreviousWindows | Kind::UpgradeFiles => {
                Action::Open("ms-settings:storagesense")
            }
        }
    }
}

/// How much one of them takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Known(u64),
    /// A folder that is still being added up.
    Measuring,
    /// Windows shows part of it only to an administrator. The number is what
    /// could be read.
    Partly(u64),
    /// Windows shows none of it without administrator rights.
    Hidden,
}

impl Size {
    pub fn known(self) -> u64 {
        match self {
            Size::Known(size) | Size::Partly(size) => size,
            Size::Measuring | Size::Hidden => 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub kind: Kind,
    pub path: PathBuf,
    /// A second file counted with it, by its name: the swap file next to the
    /// page file.
    pub with: Option<&'static str>,
    pub is_dir: bool,
    pub size: Size,
}

/// What is there, without measuring the folders: those come back as
/// [`Size::Measuring`], for [`measure`]. `system_root` is the Windows folder.
pub fn find(drives: &[PathBuf], system_root: Option<&Path>) -> Vec<Held> {
    let system_drive = system_root.and_then(Path::parent);
    let mut found = Vec::new();
    let folder = |kind: Kind, path: PathBuf| Held {
        kind,
        path,
        with: None,
        is_dir: true,
        size: Size::Measuring,
    };

    if let Some(drive) = system_drive
        && let Some(size) = files_at_root(drive, &["hiberfil.sys"])[0]
    {
        found.push(Held {
            kind: Kind::Hibernation,
            path: drive.join("hiberfil.sys"),
            with: None,
            is_dir: false,
            size: Size::Known(size),
        });
    }
    for drive in drives {
        let [page, swap] = files_at_root(drive, &["pagefile.sys", "swapfile.sys"])[..] else {
            continue;
        };
        if let Some(page) = page {
            found.push(Held {
                kind: Kind::PageFile,
                path: drive.join("pagefile.sys"),
                with: swap.map(|_| "swapfile.sys"),
                is_dir: false,
                size: Size::Known(page + swap.unwrap_or(0)),
            });
        }
    }
    if let Some(root) = system_root {
        let downloads = root.join("SoftwareDistribution").join("Download");
        if downloads.is_dir() {
            found.push(folder(Kind::UpdateDownloads, downloads));
        }
    }
    if let Some(drive) = system_drive {
        let previous = drive.join("Windows.old");
        if previous.is_dir() {
            found.push(folder(Kind::PreviousWindows, previous));
        }
        for name in ["$Windows.~BT", "$Windows.~WS"] {
            let path = drive.join(name);
            if path.is_dir() {
                found.push(folder(Kind::UpgradeFiles, path));
            }
        }
        found.push(folder(
            Kind::RestorePoints,
            drive.join("System Volume Information"),
        ));
    }
    found
}

/// The sizes of files at the root of a drive, by name. They are read from
/// the folder's listing: the page file cannot be opened while Windows runs.
fn files_at_root(drive: &Path, names: &[&str]) -> Vec<Option<u64>> {
    let mut sizes = vec![None; names.len()];
    let Ok(entries) = fs::read_dir(drive) else {
        return sizes;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(at) = names
            .iter()
            .position(|wanted| name.eq_ignore_ascii_case(wanted))
        else {
            continue;
        };
        if let Ok(info) = entry.metadata()
            && info.is_file()
        {
            sizes[at] = Some(info.len());
        }
    }
    sizes
}

/// Adds up a folder. It does not follow links, and it says so when Windows
/// kept part of it, or all of it, to itself.
pub fn measure(folder: &Path) -> Size {
    let mut total = 0;
    let mut refused = false;
    let mut read_any = false;
    let mut pending = vec![folder.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries = match fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(error) => {
                refused |= error.kind() == io::ErrorKind::PermissionDenied;
                continue;
            }
        };
        read_any = true;
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                pending.push(entry.path());
            } else if let Ok(info) = entry.metadata() {
                total += info.len();
            }
        }
    }
    match (refused, read_any) {
        (false, _) => Size::Known(total),
        (true, true) => Size::Partly(total),
        (true, false) => Size::Hidden,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("estiba-held-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_what_is_there_and_measures_it() {
        let dir = fixture("find");
        let system = dir.join("C");
        let data = dir.join("D");
        let downloads = system.join("Windows/SoftwareDistribution/Download");
        fs::create_dir_all(downloads.join("abc")).unwrap();
        fs::create_dir_all(system.join("Windows.old/Users")).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::write(system.join("hiberfil.sys"), vec![0u8; 300]).unwrap();
        fs::write(system.join("PAGEFILE.SYS"), vec![0u8; 200]).unwrap();
        fs::write(system.join("swapfile.sys"), vec![0u8; 16]).unwrap();
        fs::write(data.join("pagefile.sys"), vec![0u8; 50]).unwrap();
        fs::write(downloads.join("abc/update.cab"), vec![0u8; 70]).unwrap();
        fs::write(downloads.join("more.cab"), vec![0u8; 30]).unwrap();

        let found = find(
            &[system.clone(), data.clone()],
            Some(&system.join("Windows")),
        );
        let kinds: Vec<Kind> = found.iter().map(|held| held.kind).collect();
        assert_eq!(
            kinds,
            [
                Kind::Hibernation,
                Kind::PageFile,
                Kind::PageFile,
                Kind::UpdateDownloads,
                Kind::PreviousWindows,
                Kind::RestorePoints,
            ]
        );
        assert_eq!(found[0].size, Size::Known(300));
        assert_eq!(found[1].size, Size::Known(216));
        assert_eq!(found[1].with, Some("swapfile.sys"));
        assert_eq!(found[2].path, data.join("pagefile.sys"));
        assert_eq!(found[2].with, None);
        assert_eq!(found[3].size, Size::Measuring);

        assert_eq!(measure(&found[3].path), Size::Known(100));
        assert_eq!(measure(&found[4].path), Size::Known(0));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_without_a_windows_folder_but_page_files() {
        let dir = fixture("bare");
        fs::write(dir.join("pagefile.sys"), vec![0u8; 10]).unwrap();
        let found = find(std::slice::from_ref(&dir), None);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, Kind::PageFile);
        fs::remove_dir_all(&dir).unwrap();
    }
}
