//! What a finished scan holds that is usually safe to clear: temp files,
//! caches, old downloads, installers of what is already installed, empty
//! folders, and what developer tools leave behind. Finding marks nothing.
//! The user reviews the list. Nothing here knows about GPUI.

use std::{
    collections::HashSet,
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use windows::{
    Win32::{
        Foundation::ERROR_SUCCESS,
        Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY,
            KEY_WOW64_64KEY, REG_SAM_FLAGS, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
            RegGetValueW, RegOpenKeyExW,
        },
    },
    core::{PCWSTR, PWSTR, w},
};

use crate::{
    files::{from_wide, wide},
    lang::{en, t, tf},
    scan::{self, Scan},
};

const DAY: u64 = 24 * 60 * 60;
/// A temp file younger than this may belong to something still running.
const TEMP_LEFT_ALONE: Duration = Duration::from_secs(7 * DAY);
const DOWNLOAD_IS_OLD: Duration = Duration::from_secs(180 * DAY);
/// A cache smaller than this is not worth a row.
const CACHE_WORTH_A_ROW: u64 = 1024 * 1024;
/// How many folders the check of one "empty" folder may open.
const EMPTY_FOLDERS_OPENED: usize = 2_000;
const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Temp,
    Cache,
    Download,
    Installer,
    Empty,
    Build,
    Packages,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Temp,
        Kind::Cache,
        Kind::Download,
        Kind::Installer,
        Kind::Empty,
        Kind::Build,
        Kind::Packages,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Kind::Temp => t("Temporary files"),
            Kind::Cache => t("Caches"),
            Kind::Download => t("Old downloads"),
            Kind::Installer => t("Installers already installed"),
            Kind::Empty => t("Empty folders"),
            Kind::Build => t("Build output and dependencies"),
            Kind::Packages => t("Package caches"),
        }
    }

    /// What the group holds and what deleting it costs, in one sentence.
    pub fn about(self) -> &'static str {
        match self {
            Kind::Temp => t("In a temp folder and not touched for a week."),
            Kind::Cache => t("Programs fill these again as you use them."),
            Kind::Download => t("In Downloads and not touched for six months."),
            Kind::Installer => t("The program each one installs is on this computer."),
            Kind::Empty => t("No file anywhere inside."),
            Kind::Build => t("A project's tools make these again."),
            Kind::Packages => t("Downloaded again the next time a build needs them."),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Suggestion {
    pub kind: Kind,
    /// Its node in the scan it was found in.
    pub node: u32,
    pub path: PathBuf,
    pub name: Arc<str>,
    pub is_dir: bool,
    pub size: u64,
    pub files: u64,
    pub modified: Option<SystemTime>,
    /// Why it is suggested, in a few words.
    pub why: String,
}

/// A program Windows lists as installed.
#[derive(Clone, Debug)]
pub struct Installed {
    pub name: String,
}

/// What the finder has to know about the machine. The two functions look at
/// the disk, and a test replaces them.
pub struct Env {
    pub temp: Vec<PathBuf>,
    pub downloads: Option<PathBuf>,
    pub desktop: Option<PathBuf>,
    /// Windows and the installed programs: nothing in here is suggested.
    pub system: Vec<PathBuf>,
    pub installed: Vec<Installed>,
    /// The product an exe says it belongs to.
    pub product_name: fn(&Path) -> Option<String>,
    /// Whether a folder the scan found no file in holds nothing at all.
    pub truly_empty: fn(&Path) -> bool,
}

impl Env {
    pub fn of_this_machine() -> Env {
        let folder = |variable: &str| {
            std::env::var_os(variable)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let windows = folder("SystemRoot");
        let home = folder("USERPROFILE");
        let mut temp: Vec<PathBuf> = [
            folder("TEMP"),
            folder("TMP"),
            windows.as_ref().map(|windows| windows.join("Temp")),
        ]
        .into_iter()
        .flatten()
        .collect();
        temp.dedup();
        let mut system: Vec<PathBuf> = [
            windows,
            folder("ProgramFiles"),
            folder("ProgramFiles(x86)"),
            folder("ProgramW6432"),
            folder("ProgramData"),
        ]
        .into_iter()
        .flatten()
        .collect();
        system.dedup();
        Env {
            temp,
            downloads: home.as_ref().map(|home| home.join("Downloads")),
            desktop: home.as_ref().map(|home| home.join("Desktop")),
            system,
            installed: installed_programs(),
            product_name,
            truly_empty,
        }
    }
}

/// A folder that tools make inside a project, and the file next to it that
/// proves the project is of that kind.
struct Leftover {
    names: &'static [&'static str],
    proof: Proof,
    why: &'static str,
}

enum Proof {
    None,
    /// A file with one of these names sits next to the folder.
    Beside(&'static [&'static str]),
    /// A file with one of these extensions sits next to the folder.
    BesideWithExtension(&'static [&'static str]),
    /// A file with one of these names sits in the folder.
    Inside(&'static [&'static str]),
}

const NODE_PROJECT: Proof = Proof::Beside(&["package.json"]);

const LEFTOVERS: &[Leftover] = &[
    Leftover {
        names: &["node_modules"],
        proof: NODE_PROJECT,
        why: en!("Node packages. npm install brings them back"),
    },
    Leftover {
        names: &[
            ".next",
            ".nuxt",
            ".turbo",
            ".parcel-cache",
            ".svelte-kit",
            ".angular",
        ],
        proof: NODE_PROJECT,
        why: en!("Build cache of a web project"),
    },
    Leftover {
        names: &["target"],
        proof: Proof::Beside(&["cargo.toml"]),
        why: en!("Rust build output. cargo build makes it again"),
    },
    Leftover {
        names: &["target"],
        proof: Proof::Inside(&["cachedir.tag", ".rustc_info.json"]),
        why: en!("Rust build output. cargo build makes it again"),
    },
    Leftover {
        names: &[".venv", "venv"],
        proof: Proof::Inside(&["pyvenv.cfg"]),
        why: en!("Python environment. Make it again and reinstall its packages"),
    },
    Leftover {
        names: &[
            "__pycache__",
            ".pytest_cache",
            ".mypy_cache",
            ".ruff_cache",
            ".tox",
        ],
        proof: Proof::None,
        why: en!("Python tool cache"),
    },
    Leftover {
        names: &[".gradle", "build"],
        proof: Proof::Beside(&[
            "build.gradle",
            "build.gradle.kts",
            "settings.gradle",
            "settings.gradle.kts",
        ]),
        why: en!("Gradle build output"),
    },
    Leftover {
        names: &["bin", "obj"],
        proof: Proof::BesideWithExtension(&["csproj", "fsproj", "vbproj"]),
        why: en!(".NET build output. dotnet build makes it again"),
    },
    Leftover {
        names: &[".dart_tool"],
        proof: Proof::Beside(&["pubspec.yaml"]),
        why: en!("Dart tool cache"),
    },
    Leftover {
        names: &[".zig-cache", "zig-cache", "zig-out"],
        proof: Proof::Beside(&["build.zig"]),
        why: en!("Zig build output"),
    },
];

/// Where package managers keep what they downloaded: the last folders of the
/// path, and whose it is.
const PACKAGE_CACHES: &[(&[&str], &str)] = &[
    (&[".cargo", "registry"], en!("Crates downloaded by cargo")),
    (&[".cargo", "git"], en!("Git checkouts of cargo")),
    (&[".npm", "_cacache"], en!("npm cache")),
    (&["npm-cache"], en!("npm cache")),
    (&["pnpm", "store"], en!("pnpm store")),
    (&["pnpm-cache"], en!("pnpm cache")),
    (&["yarn", "cache"], en!("Yarn cache")),
    (&["pip", "cache"], en!("pip cache")),
    (&["uv", "cache"], en!("uv cache")),
    (&["pypoetry", "cache"], en!("Poetry cache")),
    (&[".gradle", "caches"], en!("Gradle cache")),
    (&[".m2", "repository"], en!("Maven repository")),
    (&[".nuget", "packages"], en!("NuGet packages")),
    (&["nuget", "v3-cache"], en!("NuGet cache")),
    (&["go", "pkg", "mod"], en!("Go modules")),
    (&["go-build"], en!("Go build cache")),
];

/// Folders of a profile that programs use as a cache.
const CACHE_NAMES: &[&str] = &[
    "cache",
    "code cache",
    "gpucache",
    "shadercache",
    "grshadercache",
    "graphitedawncache",
    "dawncache",
    "dawngraphitecache",
    "dawnwebgpucache",
    "inetcache",
    "d3dscache",
];

/// Folder names that say nothing about whose cache it is.
const NOT_A_PROGRAM: &[&str] = &[
    "user data",
    "default",
    "network",
    "service worker",
    "ebwebview",
    "local",
    "roaming",
    "locallow",
    "appdata",
    "localcache",
    "packages",
    "ac",
    "data",
];

const INSTALLER_EXTENSIONS: &[&str] = &["exe", "msi", "msix", "msixbundle", "appx", "appxbundle"];

/// Words in the name of an installer that are not part of the product's.
const NOT_A_PRODUCT_WORD: &[&str] = &[
    "setup",
    "installer",
    "install",
    "installation",
    "x64",
    "x86",
    "win",
    "win32",
    "win64",
    "windows",
    "amd64",
    "arm64",
    "bit",
    "user",
    "system",
    "latest",
    "stable",
    "release",
    "full",
    "offline",
    "online",
    "web",
    "en",
    "us",
    "msi",
    "exe",
    "for",
    "the",
    "and",
    "redistributable",
    "redist",
];

/// Everything the scan holds that is worth suggesting, grouped by kind in
/// the order of [`Kind::ALL`], largest first inside each kind.
pub fn find(scan: &Scan, env: &Env, now: SystemTime) -> Vec<Suggestion> {
    let mut found = Vec::new();
    let mut taken: HashSet<u32> = HashSet::new();
    let age = |modified: Option<SystemTime>| modified.and_then(|at| now.duration_since(at).ok());
    let suggestion = |kind: Kind, node: u32, why: String| {
        let info = scan.node(node);
        Suggestion {
            kind,
            node,
            path: scan.path_of(node),
            name: info.name.clone(),
            is_dir: info.is_dir,
            size: info.size,
            files: info.files,
            modified: info.modified,
            why,
        }
    };

    let temp_folders: Vec<u32> = env.temp.iter().filter_map(|dir| scan.find(dir)).collect();
    for &folder in &temp_folders {
        for &child in &scan.node(folder).children {
            let info = scan.node(child);
            if let Some(age) = age(info.modified).filter(|&age| age >= TEMP_LEFT_ALONE)
                && info.size > 0
                && taken.insert(child)
            {
                found.push(suggestion(
                    Kind::Temp,
                    child,
                    tf!("Not touched for {}", age_text(age)),
                ));
            }
        }
    }

    for folder in [&env.downloads, &env.desktop].into_iter().flatten() {
        let Some(folder) = scan.find(folder) else {
            continue;
        };
        let mut pending = vec![folder];
        while let Some(dir) = pending.pop() {
            for &child in &scan.node(dir).children {
                let info = scan.node(child);
                if info.is_dir {
                    pending.push(child);
                } else if is_installer(&info.name)
                    && let Some(program) = installed_match(&info.name, &scan.path_of(child), env)
                    && taken.insert(child)
                {
                    found.push(suggestion(
                        Kind::Installer,
                        child,
                        tf!("{} is installed", program.name),
                    ));
                }
            }
        }
    }

    if let Some(folder) = env.downloads.as_deref().and_then(|dir| scan.find(dir)) {
        for &child in &scan.node(folder).children {
            let info = scan.node(child);
            if let Some(age) = age(info.modified).filter(|&age| age >= DOWNLOAD_IS_OLD)
                && taken.insert(child)
            {
                found.push(suggestion(
                    Kind::Download,
                    child,
                    tf!("Not touched for {}", age_text(age)),
                ));
            }
        }
    }

    let mut walk = Walk {
        scan,
        env,
        skip: env
            .system
            .iter()
            .chain(&env.temp)
            .filter_map(|dir| scan.find(dir))
            .collect(),
        names: Vec::new(),
        found: Vec::new(),
    };
    walk.folder(scan::ROOT, false);
    for (kind, node, why) in walk.found {
        if taken.insert(node) {
            found.push(suggestion(kind, node, why));
        }
    }

    let order = |kind: Kind| Kind::ALL.iter().position(|&other| other == kind);
    found.sort_by(|a, b| {
        order(a.kind)
            .cmp(&order(b.kind))
            .then_with(|| b.size.cmp(&a.size))
            .then_with(|| a.path.cmp(&b.path))
    });
    found
}

/// The walk for what is found by name: caches, developer leftovers and empty
/// folders. It stops at the first hit on the way down, so nothing is listed
/// inside something that is.
struct Walk<'a> {
    scan: &'a Scan,
    env: &'a Env,
    skip: HashSet<u32>,
    /// Lower-case names of the folders above the one being looked at.
    names: Vec<String>,
    found: Vec<(Kind, u32, String)>,
}

impl Walk<'_> {
    fn folder(&mut self, node: u32, in_profile_data: bool) {
        let scan = self.scan;
        for &child in &scan.node(node).children {
            let info = scan.node(child);
            if !info.is_dir || self.skip.contains(&child) {
                continue;
            }
            let name = info.name.to_lowercase();
            // What a drive keeps for itself, and a repository's own store.
            if name == ".git" || name == "system volume information" || name.starts_with('$') {
                continue;
            }
            if info.files == 0 {
                if !in_profile_data && (self.env.truly_empty)(&scan.path_of(child)) {
                    self.found
                        .push((Kind::Empty, child, t("Nothing inside").to_string()));
                }
                continue;
            }
            if let Some(why) = self.package_cache(&name) {
                self.found.push((Kind::Packages, child, t(why).to_string()));
                continue;
            }
            if !in_profile_data && let Some(why) = self.leftover(node, child, &name) {
                self.found.push((Kind::Build, child, t(why).to_string()));
                continue;
            }
            if in_profile_data && CACHE_NAMES.contains(&name.as_str()) {
                if info.size >= CACHE_WORTH_A_ROW {
                    let why = match self.program() {
                        Some(program) => tf!("Cache of {}", program),
                        None => t("Cache").to_string(),
                    };
                    self.found.push((Kind::Cache, child, why));
                }
                continue;
            }
            let in_profile_data = in_profile_data || name == "appdata";
            self.names.push(name);
            self.folder(child, in_profile_data);
            self.names.pop();
        }
    }

    fn package_cache(&self, name: &str) -> Option<&'static str> {
        PACKAGE_CACHES.iter().find_map(|(tail, why)| {
            let (last, above) = tail.split_last()?;
            let fits = *last == name
                && above.len() <= self.names.len()
                && above
                    .iter()
                    .rev()
                    .zip(self.names.iter().rev())
                    .all(|(wanted, own)| wanted == own);
            fits.then_some(*why)
        })
    }

    fn leftover(&self, parent: u32, node: u32, name: &str) -> Option<&'static str> {
        if name.starts_with("cmake-build-") {
            return Some(en!("CMake build output"));
        }
        let scan = self.scan;
        let has_file = |folder: u32, fits: &dyn Fn(&str) -> bool| {
            scan.node(folder).children.iter().any(|&child| {
                let info = scan.node(child);
                !info.is_dir && fits(&info.name.to_lowercase())
            })
        };
        LEFTOVERS
            .iter()
            .filter(|leftover| leftover.names.contains(&name))
            .find(|leftover| match leftover.proof {
                Proof::None => true,
                Proof::Beside(files) => has_file(parent, &|file| files.contains(&file)),
                Proof::BesideWithExtension(extensions) => has_file(parent, &|file| {
                    extensions.contains(&scan::extension_of(file).as_str())
                }),
                Proof::Inside(files) => has_file(node, &|file| files.contains(&file)),
            })
            .map(|leftover| leftover.why)
    }

    /// The nearest folder above whose name says which program this is.
    fn program(&self) -> Option<String> {
        let scan = self.scan;
        let mut node = scan::ROOT;
        let mut named = None;
        // The names are lower case. The scan has them as they are written.
        for name in &self.names {
            node = *scan.node(node).children.iter().find(|&&child| {
                scan.node(child).is_dir && scan.node(child).name.to_lowercase() == *name
            })?;
            if !NOT_A_PROGRAM.contains(&name.as_str()) && !name.starts_with("profile ") {
                named = Some(scan.node(node).name.to_string());
            }
        }
        named
    }
}

fn is_installer(name: &str) -> bool {
    INSTALLER_EXTENSIONS.contains(&scan::extension_of(name).as_str())
}

/// The installed program a file is the installer of, judged by the product
/// its version details name and then by its file name.
fn installed_match<'a>(name: &str, path: &Path, env: &'a Env) -> Option<&'a Installed> {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    (env.product_name)(path)
        .and_then(|product| program_named(&product, &env.installed))
        .or_else(|| program_named(stem, &env.installed))
}

/// The installed program whose name holds every word of `wanted`. Among
/// several, the one with the fewest other words.
fn program_named<'a>(wanted: &str, installed: &'a [Installed]) -> Option<&'a Installed> {
    let wanted = product_words(wanted);
    if wanted.iter().map(String::len).sum::<usize>() < 3 {
        return None;
    }
    installed
        .iter()
        .filter_map(|program| {
            let own = product_words(&program.name);
            wanted
                .iter()
                .all(|word| own.contains(word))
                .then_some((own.len(), program))
        })
        .min_by_key(|(words, _)| *words)
        .map(|(_, program)| program)
}

/// The words of a product name: lower case, split at anything that is not a
/// letter or a digit and where a capital follows a small letter, without
/// version numbers and without words such as "setup" and "x64".
fn product_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut previous_lower = false;
    for letter in text.chars().chain(std::iter::once(' ')) {
        let breaks = !letter.is_alphanumeric() || (letter.is_uppercase() && previous_lower);
        if breaks && !word.is_empty() {
            let finished = std::mem::take(&mut word);
            let is_version = finished.starts_with(|first: char| first.is_ascii_digit());
            if !is_version
                && !NOT_A_PRODUCT_WORD.contains(&finished.as_str())
                && !words.contains(&finished)
            {
                words.push(finished);
            }
        }
        if letter.is_alphanumeric() {
            word.extend(letter.to_lowercase());
        }
        previous_lower = letter.is_lowercase();
    }
    words
}

/// How long ago, in the unit people would say it in.
pub fn age_text(age: Duration) -> String {
    let days = age.as_secs() / DAY;
    let (count, one, many) = match days {
        0..=13 => (days, en!("day"), en!("days")),
        14..=59 => (days / 7, en!("week"), en!("weeks")),
        60..=729 => (days / 30, en!("month"), en!("months")),
        _ => (days / 365, en!("year"), en!("years")),
    };
    crate::files::plural(count, one, many)
}

/// Whether a folder holds nothing but folders that hold nothing. The scan
/// cannot tell: it also finds no file in a folder it could not open, or in
/// one that holds only a link.
fn truly_empty(path: &Path) -> bool {
    let mut opened = 0;
    let mut pending = vec![path.to_path_buf()];
    while let Some(dir) = pending.pop() {
        opened += 1;
        if opened > EMPTY_FOLDERS_OPENED {
            return false;
        }
        let Ok(reader) = fs::read_dir(&dir) else {
            return false;
        };
        for item in reader {
            let Ok(item) = item else { return false };
            match item.file_type() {
                Ok(kind) if kind.is_dir() && !kind.is_symlink() => pending.push(item.path()),
                _ => return false,
            }
        }
    }
    true
}

/// The product name in an exe's version details. A file that would have to
/// be downloaded first is not read.
fn product_name(path: &Path) -> Option<String> {
    let attributes = fs::symlink_metadata(path).ok()?.file_attributes();
    if attributes & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS) != 0 {
        return None;
    }
    let file = wide(path.as_os_str());
    let file = PCWSTR(file.as_ptr());
    unsafe {
        let size = GetFileVersionInfoSizeW(file, None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(file, None, size, block.as_mut_ptr().cast()).ok()?;

        let mut value = std::ptr::null_mut();
        let mut length = 0u32;
        let found = VerQueryValueW(
            block.as_ptr().cast(),
            w!("\\VarFileInfo\\Translation"),
            &mut value,
            &mut length,
        );
        if !found.as_bool() || length < 4 || value.is_null() {
            return None;
        }
        let translation = std::slice::from_raw_parts(value as *const u16, 2);
        let key = format!(
            "\\StringFileInfo\\{:04x}{:04x}\\ProductName",
            translation[0], translation[1]
        );
        let key = wide(std::ffi::OsStr::new(&key));
        let found = VerQueryValueW(
            block.as_ptr().cast(),
            PCWSTR(key.as_ptr()),
            &mut value,
            &mut length,
        );
        if !found.as_bool() || length == 0 || value.is_null() {
            return None;
        }
        let name = from_wide(std::slice::from_raw_parts(
            value as *const u16,
            length as usize,
        ));
        let name = name.trim().to_string();
        (!name.is_empty()).then_some(name)
    }
}

/// The programs under "Installed apps", from the three places the registry
/// keeps them.
fn installed_programs() -> Vec<Installed> {
    let mut programs: Vec<Installed> = Vec::new();
    let views: [(HKEY, REG_SAM_FLAGS); 3] = [
        (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
        (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
        (HKEY_CURRENT_USER, REG_SAM_FLAGS(0)),
    ];
    for (root, view) in views {
        unsafe {
            let mut key = HKEY::default();
            let opened = RegOpenKeyExW(
                root,
                w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
                None,
                KEY_READ | view,
                &mut key,
            );
            if opened != ERROR_SUCCESS {
                continue;
            }
            for index in 0.. {
                let mut subkey = [0u16; 256];
                let mut length = subkey.len() as u32;
                let status = RegEnumKeyExW(
                    key,
                    index,
                    Some(PWSTR(subkey.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                );
                if status != ERROR_SUCCESS {
                    break;
                }
                let mut name = [0u16; 512];
                let mut bytes = (name.len() * 2) as u32;
                let read = RegGetValueW(
                    key,
                    PCWSTR(subkey.as_ptr()),
                    w!("DisplayName"),
                    RRF_RT_REG_SZ,
                    None,
                    Some(name.as_mut_ptr().cast()),
                    Some(&mut bytes),
                );
                let name = from_wide(&name);
                if read == ERROR_SUCCESS
                    && !name.trim().is_empty()
                    && !programs.iter().any(|program| program.name == name)
                {
                    programs.push(Installed { name });
                }
            }
            let _ = RegCloseKey(key);
        }
    }
    programs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::Progress;

    fn old(path: &Path, days: u64) {
        let at = SystemTime::now() - Duration::from_secs(days * DAY);
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(at).unwrap();
    }

    fn write(root: &Path, file: &str, bytes: usize) -> PathBuf {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, vec![0u8; bytes]).unwrap();
        path
    }

    fn env(root: &Path) -> Env {
        Env {
            temp: vec![root.join("Users/ana/AppData/Local/Temp")],
            downloads: Some(root.join("Users/ana/Downloads")),
            desktop: Some(root.join("Users/ana/Desktop")),
            system: vec![root.join("Windows"), root.join("Program Files")],
            installed: vec![
                Installed {
                    name: "Git".to_string(),
                },
                Installed {
                    name: "GitHub Desktop".to_string(),
                },
                Installed {
                    name: "Microsoft Visual Studio Code (User)".to_string(),
                },
            ],
            product_name: |path| {
                path.to_string_lossy()
                    .contains("VSCodeUserSetup")
                    .then(|| "Visual Studio Code".to_string())
            },
            truly_empty,
        }
    }

    #[test]
    fn finds_each_kind_once() {
        let root = std::env::temp_dir().join(format!("estiba-suggest-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);

        old(
            &write(&root, "Users/ana/AppData/Local/Temp/old.tmp", 500),
            30,
        );
        write(&root, "Users/ana/AppData/Local/Temp/fresh.tmp", 500);
        write(
            &root,
            "Users/ana/AppData/Local/Vendor/Browser/User Data/Default/Cache/data_0",
            2 * 1024 * 1024,
        );
        write(&root, "Users/ana/AppData/Roaming/Small/Cache/data_0", 10);
        old(&write(&root, "Users/ana/Downloads/holiday.zip", 900), 400);
        write(&root, "Users/ana/Downloads/new.zip", 900);
        old(
            &write(&root, "Users/ana/Downloads/Git-2.47.0-64-bit.exe", 700),
            400,
        );
        write(&root, "Users/ana/Desktop/VSCodeUserSetup-x64-1.95.exe", 600);
        write(&root, "Users/ana/Downloads/unknown-setup.exe", 100);
        fs::create_dir_all(root.join("Users/ana/Documents/empty/inner")).unwrap();
        write(&root, "Users/ana/Documents/letter.txt", 5);
        fs::create_dir_all(root.join("Users/ana/AppData/Roaming/App/empty")).unwrap();
        fs::create_dir_all(root.join("Windows/empty")).unwrap();
        write(&root, "work/shop/package.json", 2);
        write(&root, "work/shop/node_modules/left-pad/index.js", 300);
        write(
            &root,
            "work/shop/node_modules/left-pad/node_modules/x.js",
            3,
        );
        write(&root, "work/engine/Cargo.toml", 2);
        write(&root, "work/engine/target/debug/engine.exe", 800);
        write(&root, "work/notes/target/plan.txt", 5);
        write(&root, "work/tool/.venv/pyvenv.cfg", 5);
        write(&root, "work/tool/__pycache__/tool.pyc", 5);
        fs::create_dir_all(root.join("work/repo/.git/refs/tags")).unwrap();
        write(&root, "work/repo/.git/HEAD", 5);
        write(&root, "Program Files/nodejs/package.json", 2);
        write(&root, "Program Files/nodejs/node_modules/npm/index.js", 50);
        write(&root, "Users/ana/.cargo/registry/cache/a.crate", 400);
        write(&root, "Users/ana/AppData/Local/pip/cache/http/a", 40);

        let scan = scan::scan(&root, &Progress::default()).unwrap();
        let found = find(&scan, &env(&root), SystemTime::now());
        fs::remove_dir_all(&root).unwrap();

        let of = |kind: Kind| -> Vec<String> {
            found
                .iter()
                .filter(|suggestion| suggestion.kind == kind)
                .map(|suggestion| {
                    suggestion
                        .path
                        .strip_prefix(&root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect()
        };
        assert_eq!(of(Kind::Temp), ["Users/ana/AppData/Local/Temp/old.tmp"]);
        assert_eq!(
            of(Kind::Cache),
            ["Users/ana/AppData/Local/Vendor/Browser/User Data/Default/Cache"]
        );
        assert_eq!(of(Kind::Download), ["Users/ana/Downloads/holiday.zip"]);
        assert_eq!(
            of(Kind::Installer),
            [
                "Users/ana/Downloads/Git-2.47.0-64-bit.exe",
                "Users/ana/Desktop/VSCodeUserSetup-x64-1.95.exe"
            ]
        );
        assert_eq!(of(Kind::Empty), ["Users/ana/Documents/empty"]);
        assert_eq!(
            of(Kind::Build),
            [
                "work/engine/target",
                "work/shop/node_modules",
                "work/tool/.venv",
                "work/tool/__pycache__"
            ]
        );
        assert_eq!(
            of(Kind::Packages),
            [
                "Users/ana/.cargo/registry",
                "Users/ana/AppData/Local/pip/cache"
            ]
        );

        let why = |end: &str| {
            found
                .iter()
                .find(|suggestion| suggestion.path.ends_with(end))
                .map(|suggestion| suggestion.why.clone())
                .unwrap()
        };
        assert_eq!(why("Cache"), "Cache of Browser");
        assert_eq!(why("Git-2.47.0-64-bit.exe"), "Git is installed");
        assert_eq!(
            why("VSCodeUserSetup-x64-1.95.exe"),
            "Microsoft Visual Studio Code (User) is installed"
        );
        assert_eq!(why("old.tmp"), "Not touched for 4 weeks");
    }

    #[test]
    fn a_folder_with_only_a_link_is_not_empty() {
        let root = std::env::temp_dir().join(format!("estiba-empty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("bare/inner")).unwrap();
        fs::create_dir_all(root.join("held")).unwrap();
        fs::write(root.join("held/file.txt"), b"x").unwrap();
        assert!(truly_empty(&root.join("bare")));
        assert!(!truly_empty(&root.join("held")));
        assert!(!truly_empty(&root.join("missing")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn product_words_drop_versions_and_noise() {
        assert_eq!(product_words("Git-2.47.0-64-bit.exe"), ["git"]);
        assert_eq!(product_words("VSCodeUserSetup-x64-1.95"), ["vscode"]);
        assert_eq!(
            product_words("Microsoft Visual Studio Code (User)"),
            ["microsoft", "visual", "studio", "code"]
        );
        assert_eq!(product_words("7z2408-x64"), Vec::<String>::new());
    }

    #[test]
    fn the_closest_program_wins() {
        let installed: Vec<Installed> = ["Git LFS", "Git", "GitHub Desktop"]
            .into_iter()
            .map(|name| Installed {
                name: name.to_string(),
            })
            .collect();
        let named = |wanted: &str| program_named(wanted, &installed).map(|p| p.name.as_str());
        assert_eq!(named("Git-2.47.0-64-bit"), Some("Git"));
        assert_eq!(named("GitHubDesktopSetup-x64"), Some("GitHub Desktop"));
        assert_eq!(named("Blender 4.2"), None);
        assert_eq!(named("setup"), None);
    }

    #[test]
    fn ages_read_as_people_say_them() {
        let days = |count: u64| age_text(Duration::from_secs(count * DAY));
        assert_eq!(days(1), "1 day");
        assert_eq!(days(9), "9 days");
        assert_eq!(days(30), "4 weeks");
        assert_eq!(days(200), "6 months");
        assert_eq!(days(800), "2 years");
    }
}
