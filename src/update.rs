//! Finding, fetching and installing a newer Estiba from its GitHub releases.
//! Nothing here knows about GPUI, and everything that touches the network or
//! the disk is meant to run on a background thread.

use std::{
    cmp::Ordering,
    ffi::OsString,
    fmt, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering as AtomicOrdering},
    time::Duration,
};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::lang::{t, tf};

const REPOSITORY: &str = "UlloaSP/estiba";
const CHECKSUMS: &str = "SHA256SUMS";

/// The version this exe was built as.
pub const RUNNING: &str = env!("CARGO_PKG_VERSION");

/// Only an exe built by the Release workflow replaces itself. A debug build or
/// a local `cargo build --release` never does.
pub const ENABLED: bool =
    cfg!(not(debug_assertions)) && option_env!("ESTIBA_RELEASE_BUILD").is_some();

pub const ARCH: &str = if cfg!(target_arch = "aarch64") {
    "arm64"
} else {
    "x64"
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Track {
    Stable,
    Nightly,
}

impl Track {
    pub fn label(self) -> &'static str {
        match self {
            Track::Stable => t("Stable"),
            Track::Nightly => t("Nightly"),
        }
    }
}

/// `1.2.3`, or `1.2.3-nightly.20261209.41`: the date of the build and the
/// number of the workflow run that made it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Version {
    core: [u64; 3],
    nightly: Option<(u32, u64)>,
}

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let (core, rest) = match text.split_once('-') {
            Some((core, rest)) => (core, Some(rest)),
            None => (text, None),
        };
        let mut numbers = core.split('.').map(parse_number::<u64>);
        let core = [numbers.next()??, numbers.next()??, numbers.next()??];
        if numbers.next().is_some() {
            return None;
        }
        let nightly = match rest {
            None => None,
            Some(rest) => {
                let mut parts = rest.split('.');
                if parts.next() != Some("nightly") {
                    return None;
                }
                let date = parts.next().filter(|date| date.len() == 8)?;
                let stamp = (parse_number(date)?, parse_number(parts.next()?)?);
                if parts.next().is_some() {
                    return None;
                }
                Some(stamp)
            }
        };
        Some(Version { core, nightly })
    }

    pub fn track(&self) -> Track {
        if self.nightly.is_some() {
            Track::Nightly
        } else {
            Track::Stable
        }
    }

    pub fn tag(&self) -> String {
        format!("v{self}")
    }

    pub fn release_page(&self) -> String {
        format!(
            "https://github.com/{REPOSITORY}/releases/tag/{}",
            self.tag()
        )
    }
}

fn parse_number<T: std::str::FromStr>(text: &str) -> Option<T> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

impl Ord for Version {
    /// A nightly comes before the stable release of the same number, as any
    /// pre-release does.
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.nightly, other.nightly) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(&b),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.core;
        write!(f, "{major}.{minor}.{patch}")?;
        if let Some((date, run)) = self.nightly {
            write!(f, "-nightly.{date:08}.{run}")?;
        }
        Ok(())
    }
}

pub fn releases_page() -> String {
    format!("https://github.com/{REPOSITORY}/releases")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// The files attached to it, with their sizes.
    pub assets: Vec<(String, u64)>,
}

impl Release {
    fn has(&self, name: &str) -> bool {
        self.assets.iter().any(|(asset, _)| asset == name)
    }

    pub fn exe_size(&self, arch: &str) -> u64 {
        let name = exe_name(&self.version, arch);
        self.assets
            .iter()
            .find(|(asset, _)| *asset == name)
            .map_or(0, |&(_, size)| size)
    }
}

pub fn exe_name(version: &Version, arch: &str) -> String {
    format!("estiba-{version}-windows-{arch}.exe")
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ApiReply {
    Many(Vec<ApiRelease>),
    One(ApiRelease),
}

/// Reads what GitHub answers for `/releases` (a list) or `/releases/latest`
/// (one release). Drafts and tags that are neither stable nor nightly, such as
/// previews, are left out.
pub fn parse_releases(json: &str) -> Result<Vec<Release>> {
    let reply: ApiReply =
        serde_json::from_str(json).context(t("GitHub's answer was not a list of releases"))?;
    let releases = match reply {
        ApiReply::Many(releases) => releases,
        ApiReply::One(release) => vec![release],
    };
    Ok(releases
        .into_iter()
        .filter(|release| !release.draft)
        .filter_map(|release| {
            Some(Release {
                version: Version::parse(&release.tag_name)?,
                assets: release
                    .assets
                    .into_iter()
                    .map(|asset| (asset.name, asset.size))
                    .collect(),
            })
        })
        .collect())
}

/// The release to move to: the newest one on the track that is newer than
/// `running` and carries an exe for this machine and the checksums. On the
/// nightly track a newer stable release counts as well.
pub fn pick<'a>(
    releases: &'a [Release],
    running: &Version,
    track: Track,
    arch: &str,
) -> Option<&'a Release> {
    releases
        .iter()
        .filter(|release| track == Track::Nightly || release.version.track() == Track::Stable)
        .filter(|release| release.version > *running)
        .filter(|release| release.has(&exe_name(&release.version, arch)) && release.has(CHECKSUMS))
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// The SHA-256 that a `sha256sum` listing gives for `file`.
pub fn checksum_for(listing: &str, file: &str) -> Option<[u8; 32]> {
    listing.lines().find_map(|line| {
        let (hash, name) = line.split_once(char::is_whitespace)?;
        let name = name.trim_start().trim_start_matches('*').trim_end();
        if name != file || hash.len() != 64 {
            return None;
        }
        let mut bytes = [0u8; 32];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(hash.get(index * 2..index * 2 + 2)?, 16).ok()?;
        }
        Some(bytes)
    })
}

/// What a check learned. `NotModified` means GitHub confirmed that the answer
/// it gave last time still stands; such a request does not count against the
/// hourly limit for anonymous clients.
pub enum Feed {
    NotModified,
    Fresh {
        etag: Option<String>,
        releases: Vec<Release>,
    },
}

fn agent(whole_request: Option<Duration>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .build(),
        )
        .user_agent(concat!("Estiba/", env!("CARGO_PKG_VERSION")))
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(30)))
        .timeout_global(whole_request)
        .build()
        .new_agent()
}

/// One request to GitHub. The stable track asks for the latest release; the
/// nightly track asks for the newest page, which always holds the newest build.
pub fn fetch_releases(track: Track, etag: Option<&str>) -> Result<Feed> {
    let url = match track {
        Track::Stable => format!("https://api.github.com/repos/{REPOSITORY}/releases/latest"),
        Track::Nightly => {
            format!("https://api.github.com/repos/{REPOSITORY}/releases?per_page=30")
        }
    };
    let mut request = agent(Some(Duration::from_secs(60)))
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(etag) = etag {
        request = request.header("If-None-Match", etag);
    }
    let mut response = request.call().context(t("Could not reach GitHub"))?;
    match response.status().as_u16() {
        200 => {
            let etag = response
                .headers()
                .get("etag")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            let body = response
                .body_mut()
                .read_to_string()
                .context(t("Could not read GitHub's answer"))?;
            Ok(Feed::Fresh {
                etag,
                releases: parse_releases(&body)?,
            })
        }
        304 => Ok(Feed::NotModified),
        // No stable release has been published yet.
        404 if track == Track::Stable => Ok(Feed::Fresh {
            etag: None,
            releases: Vec::new(),
        }),
        403 | 429 => bail!(t(
            "GitHub is limiting requests from this network. Try again later."
        )),
        status => bail!(tf!("GitHub answered with status {}.", status)),
    }
}

#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
}

fn asset_url(version: &Version, name: &str) -> String {
    format!(
        "https://github.com/{REPOSITORY}/releases/download/{}/{name}",
        version.tag()
    )
}

/// Downloads the exe of `release` into `folder` and returns its path. The file
/// only gets its final name after its SHA-256 matched the release's checksums.
pub fn download(
    release: &Release,
    arch: &str,
    folder: &Path,
    progress: &Progress,
) -> Result<PathBuf> {
    let name = exe_name(&release.version, arch);
    let target = folder.join(&name);
    progress
        .total
        .store(release.exe_size(arch), AtomicOrdering::Relaxed);

    let mut response = agent(Some(Duration::from_secs(60)))
        .get(asset_url(&release.version, CHECKSUMS))
        .call()
        .context(t("Could not download the checksums"))?;
    if response.status().as_u16() != 200 {
        bail!(tf!(
            "The checksums could not be downloaded (status {}).",
            response.status().as_u16()
        ));
    }
    let listing = response
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_string()
        .context(t("Could not read the checksums"))?;
    let expected = checksum_for(&listing, &name)
        .ok_or_else(|| anyhow!(tf!("The release has no checksum for {}.", name)))?;

    fs::create_dir_all(folder).context(t("Could not create the folder for updates"))?;
    if hash_file(&target).is_ok_and(|hash| hash == expected) {
        let size = fs::metadata(&target).map_or(0, |meta| meta.len());
        progress.total.store(size, AtomicOrdering::Relaxed);
        progress.done.store(size, AtomicOrdering::Relaxed);
        return Ok(target);
    }

    let response = agent(None)
        .get(asset_url(&release.version, &name))
        .call()
        .context(t("Could not download the update"))?;
    if response.status().as_u16() != 200 {
        bail!(tf!(
            "The update could not be downloaded (status {}).",
            response.status().as_u16()
        ));
    }
    if let Some(length) = response.body().content_length() {
        progress.total.store(length, AtomicOrdering::Relaxed);
    }
    let partial = folder.join(format!("{name}.part"));
    let written = (|| -> Result<[u8; 32]> {
        let mut file = fs::File::create(&partial).context(t("Could not write the update"))?;
        let mut reader = response.into_body().into_reader();
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = reader
                .read(&mut buffer)
                .context(t("The download was interrupted"))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            file.write_all(&buffer[..read])
                .context(t("Could not write the update"))?;
            progress
                .done
                .fetch_add(read as u64, AtomicOrdering::Relaxed);
        }
        file.flush().context(t("Could not write the update"))?;
        Ok(hasher.finalize().into())
    })();
    let result = written.and_then(|hash| {
        if hash != expected {
            bail!(t(
                "The download does not match the release's checksum, so it was discarded."
            ));
        }
        let _ = fs::remove_file(&target);
        fs::rename(&partial, &target).context(t("Could not keep the downloaded update"))?;
        Ok(target)
    });
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

fn hash_file(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(hasher.finalize().into());
        }
        hasher.update(&buffer[..read]);
    }
}

/// Where the exe that was running before an update waits until the new one
/// has started.
fn previous_exe(exe: &Path) -> PathBuf {
    let mut name = OsString::from(exe.as_os_str());
    name.push(".old");
    PathBuf::from(name)
}

/// Whether Estiba may create files next to its exe, which replacing it needs.
pub fn can_replace(exe: &Path) -> bool {
    let Some(folder) = exe.parent() else {
        return false;
    };
    let probe = folder.join(format!(".estiba-update-{}", std::process::id()));
    let writable = fs::File::create(&probe).is_ok();
    let _ = fs::remove_file(&probe);
    writable
}

/// Puts `new` where `exe` is. Windows lets a running exe be renamed, so the
/// running one steps aside as `<name>.old` and stays there until
/// [`remove_previous`] is called by the version that replaced it.
pub fn install(new: &Path, exe: &Path) -> io::Result<()> {
    let previous = previous_exe(exe);
    match fs::remove_file(&previous) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    fs::rename(exe, &previous)?;
    if let Err(error) = fs::copy(new, exe) {
        let _ = fs::remove_file(exe);
        let _ = fs::rename(&previous, exe);
        return Err(error);
    }
    Ok(())
}

/// Undoes [`install`], for when the new exe would not start.
pub fn roll_back(exe: &Path) -> io::Result<()> {
    let previous = previous_exe(exe);
    let _ = fs::remove_file(exe);
    fs::rename(previous, exe)
}

/// Deletes the exe an update left behind. The version that was replaced may
/// still be closing, so this tries for a few seconds.
pub fn remove_previous(exe: &Path) {
    let previous = previous_exe(exe);
    for _ in 0..20 {
        match fs::remove_file(&previous) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                std::thread::sleep(Duration::from_millis(500));
            }
            _ => return,
        }
    }
}

/// Deletes downloads that are of no use any more: anything that is not an exe
/// newer than the running version.
pub fn tidy_downloads(folder: &Path, running: &Version, arch: &str) {
    let Ok(items) = fs::read_dir(folder) else {
        return;
    };
    for item in items.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        let version = name
            .strip_prefix("estiba-")
            .and_then(|rest| rest.strip_suffix(&format!("-windows-{arch}.exe")))
            .and_then(Version::parse);
        if !version.is_some_and(|version| version > *running) {
            let _ = fs::remove_file(item.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
    }

    fn release(text: &str) -> Release {
        let version = version(text);
        Release {
            assets: vec![
                (exe_name(&version, "x64"), 20_000_000),
                (exe_name(&version, "arm64"), 19_000_000),
                (CHECKSUMS.to_string(), 400),
            ],
            version,
        }
    }

    #[test]
    fn versions_parse_and_print() {
        for text in ["0.1.0", "12.0.34", "0.2.0-nightly.20261209.41"] {
            assert_eq!(version(text).to_string(), text);
        }
        assert_eq!(version("v1.2.3"), version("1.2.3"));
        assert_eq!(version("0.1.0").track(), Track::Stable);
        assert_eq!(version("0.1.0-nightly.20261209.1").track(), Track::Nightly);
        assert_eq!(
            version("0.1.0-nightly.20261209.1").tag(),
            "v0.1.0-nightly.20261209.1"
        );
        for text in [
            "",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1.2.3-preview.20261209.4",
            "1.2.3-nightly.2026129.4",
            "1.2.3-nightly.20261209",
            "1.2.3-nightly.20261209.4.5",
            "1.2.3-nightly.20261209.+4",
            "1.2.3-rc.1",
        ] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
    }

    #[test]
    fn versions_order() {
        let ascending = [
            "0.1.0-nightly.20261209.41",
            "0.1.0",
            "0.1.1-nightly.20261209.42",
            "0.1.1-nightly.20261209.100",
            "0.1.1-nightly.20261210.43",
            "0.1.1",
            "0.2.0-nightly.20261101.7",
            "0.10.0",
            "1.0.0",
        ];
        for pair in ascending.windows(2) {
            assert!(
                version(pair[0]) < version(pair[1]),
                "{} < {}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn picks_the_newest_on_the_track() {
        let releases = [
            release("0.1.1-nightly.20261211.50"),
            release("0.1.1-nightly.20261210.47"),
            release("0.1.0"),
            release("0.1.0-nightly.20261201.9"),
        ];
        let picked = |running: &str, track| {
            pick(&releases, &version(running), track, "x64")
                .map(|release| release.version.to_string())
        };

        assert_eq!(
            picked("0.1.0-nightly.20261201.9", Track::Nightly).as_deref(),
            Some("0.1.1-nightly.20261211.50")
        );
        assert_eq!(
            picked("0.1.0-nightly.20261201.9", Track::Stable).as_deref(),
            Some("0.1.0")
        );
        assert_eq!(picked("0.1.0", Track::Stable), None);
        assert_eq!(
            picked("0.1.0", Track::Nightly).as_deref(),
            Some("0.1.1-nightly.20261211.50")
        );
        assert_eq!(picked("0.1.1-nightly.20261211.50", Track::Nightly), None);
        // Going back to stable never installs something older.
        assert_eq!(picked("0.1.1-nightly.20261210.47", Track::Stable), None);
    }

    #[test]
    fn a_newer_stable_counts_on_the_nightly_track() {
        let releases = [release("0.2.0"), release("0.2.0-nightly.20261220.80")];
        let picked = pick(
            &releases,
            &version("0.2.0-nightly.20261220.80"),
            Track::Nightly,
            "x64",
        );
        assert_eq!(
            picked.map(|release| release.version.to_string()).as_deref(),
            Some("0.2.0")
        );
    }

    #[test]
    fn skips_releases_without_the_files() {
        let mut no_checksums = release("0.3.0");
        no_checksums.assets.retain(|(name, _)| name != CHECKSUMS);
        let mut no_arm = release("0.2.0");
        no_arm.assets.retain(|(name, _)| !name.contains("arm64"));
        let releases = [no_checksums, no_arm, release("0.1.5")];
        let picked = |arch| {
            pick(&releases, &version("0.1.0"), Track::Stable, arch)
                .map(|release| release.version.to_string())
        };
        assert_eq!(picked("x64").as_deref(), Some("0.2.0"));
        assert_eq!(picked("arm64").as_deref(), Some("0.1.5"));
    }

    #[test]
    fn reads_github_answers() {
        let list = r#"[
            {"tag_name": "v0.1.1-nightly.20261210.47", "draft": false, "prerelease": true,
             "assets": [{"name": "SHA256SUMS", "size": 410, "browser_download_url": "https://example.invalid/x"},
                        {"name": "estiba-0.1.1-nightly.20261210.47-windows-x64.exe", "size": 21000000}]},
            {"tag_name": "v0.1.1-preview.20261210.46", "draft": false, "assets": []},
            {"tag_name": "v0.3.0", "draft": true, "assets": []},
            {"tag_name": "v0.1.0", "assets": []}
        ]"#;
        let releases = parse_releases(list).unwrap();
        let versions: Vec<String> = releases
            .iter()
            .map(|release| release.version.to_string())
            .collect();
        assert_eq!(versions, ["0.1.1-nightly.20261210.47", "0.1.0"]);
        assert_eq!(releases[0].exe_size("x64"), 21_000_000);
        assert_eq!(releases[0].exe_size("arm64"), 0);

        let one = r#"{"tag_name": "v0.1.0", "draft": false, "assets": []}"#;
        assert_eq!(parse_releases(one).unwrap().len(), 1);
        assert!(parse_releases(r#"{"message": "Not Found"}"#).is_err());
        assert!(parse_releases("<html>").is_err());
    }

    #[test]
    fn finds_a_checksum() {
        let listing = "\
0f343b0931126a20f133d67c2b018a3b5e1c4ef3a2b1c0d9e8f7a6b5c4d3e2f1  estiba-0.1.0-windows-arm64.exe
a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90 *estiba-0.1.0-windows-x64.exe\r
nothex00e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90  estiba-0.1.0-windows-x64.zip
";
        let hash = checksum_for(listing, "estiba-0.1.0-windows-x64.exe").unwrap();
        assert_eq!(hash[..4], [0xa1, 0xb2, 0xc3, 0xd4]);
        assert_eq!(hash[31], 0x90);
        assert!(checksum_for(listing, "estiba-0.1.0-windows-arm64.exe").is_some());
        assert_eq!(checksum_for(listing, "estiba-0.1.0-windows-x64.zip"), None);
        assert_eq!(checksum_for(listing, "windows-x64.exe"), None);
    }

    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("estiba-update-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn swaps_the_exe_and_cleans_up() {
        let folder = scratch("swap");
        let exe = folder.join("estiba.exe");
        let new = folder.join("downloaded.exe");
        fs::write(&exe, b"old").unwrap();
        fs::write(&new, b"new").unwrap();
        // What an earlier update left behind must not get in the way.
        fs::write(previous_exe(&exe), b"older").unwrap();

        assert!(can_replace(&exe));
        install(&new, &exe).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(fs::read(previous_exe(&exe)).unwrap(), b"old");

        roll_back(&exe).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"old");
        assert!(!previous_exe(&exe).exists());

        install(&new, &exe).unwrap();
        remove_previous(&exe);
        assert!(!previous_exe(&exe).exists());
        assert_eq!(fs::read(&exe).unwrap(), b"new");

        // A download that is gone leaves the running exe in place.
        assert!(install(&folder.join("missing.exe"), &exe).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert!(!previous_exe(&exe).exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn keeps_only_newer_downloads() {
        let folder = scratch("tidy");
        let names = [
            "estiba-0.1.0-windows-x64.exe",
            "estiba-0.2.0-windows-x64.exe",
            "estiba-0.2.0-windows-arm64.exe",
            "estiba-0.3.0-windows-x64.exe.part",
        ];
        for name in names {
            fs::write(folder.join(name), b"x").unwrap();
        }
        tidy_downloads(&folder, &version("0.1.0"), "x64");
        let mut left: Vec<String> = fs::read_dir(&folder)
            .unwrap()
            .map(|item| item.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["estiba-0.2.0-windows-x64.exe"]);
        fs::remove_dir_all(&folder).unwrap();
    }
}
