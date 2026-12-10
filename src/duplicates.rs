//! Files with the same content, found among the files of a scan: first by
//! size, which the scan knows, then by reading them. None of this knows
//! about GPUI.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::Read,
    os::windows::{fs::MetadataExt as _, io::AsRawHandle as _},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::SystemTime,
};

use rayon::prelude::*;
use sha2::{Digest, Sha256};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
};

use crate::scan::Scan;

/// Smaller files are left out. A copy of one gives back next to nothing, and
/// a drive holds so many that reading them would take longer than all the
/// rest.
pub const SMALLEST: u64 = 64 * 1024;
/// How much of a file is read first. Most files of one size already differ
/// here, and are never read whole.
const HEAD: usize = 64 * 1024;
const CHUNK: usize = 1024 * 1024;

/// Offline, or kept in the cloud and fetched when read. Reading one of these
/// would download it.
const NOT_ON_THIS_DISK: u32 = 0x1000 | 0x0004_0000 | 0x0040_0000;

type Digest256 = [u8; 32];
/// The volume a file is on and its number there: the same for every path
/// that leads to one file.
type Identity = (u32, u64);

/// The files of a scan that have the size of another one.
pub struct SameSize {
    pub size: u64,
    pub nodes: Vec<u32>,
}

/// Every group of files of one size, the one that could give back most
/// first, so that the results worth having come early.
pub struct Candidates {
    pub groups: Vec<SameSize>,
    pub files: u64,
    pub bytes: u64,
}

/// One of the files of a group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dupe {
    pub node: u32,
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
}

/// Files with the same content. The oldest comes first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    /// Tells groups apart, and stays when copies leave: the lowest node of
    /// the copies it was found with.
    pub id: u32,
    /// The size of each copy.
    pub size: u64,
    pub copies: Vec<Dupe>,
}

impl Group {
    /// What the copies beyond the first take.
    pub fn extra(&self) -> u64 {
        self.size * (self.copies.len() as u64).saturating_sub(1)
    }
}

/// Shared with the UI while the files are read.
#[derive(Default)]
pub struct Progress {
    /// Candidates dealt with, read or not.
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub stop: AtomicBool,
    found: Mutex<Vec<Group>>,
}

impl Progress {
    /// The groups found since the last call.
    pub fn take_found(&self) -> Vec<Group> {
        std::mem::take(
            &mut *self
                .found
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }
}

/// Groups the files of a scan by size, which costs no reading. A second name
/// of a file already counted is not a copy of it, and is left out.
pub fn candidates(scan: &Scan) -> Candidates {
    let mut groups: Vec<SameSize> = Vec::new();
    for &file in &scan.largest {
        let node = scan.node(file);
        if node.size < SMALLEST {
            break;
        }
        if node.is_dir || node.linked {
            continue;
        }
        match groups.last_mut() {
            Some(group) if group.size == node.size => group.nodes.push(file),
            _ => {
                if groups.last().is_some_and(|group| group.nodes.len() < 2) {
                    groups.pop();
                }
                groups.push(SameSize {
                    size: node.size,
                    nodes: vec![file],
                });
            }
        }
    }
    if groups.last().is_some_and(|group| group.nodes.len() < 2) {
        groups.pop();
    }
    groups.sort_by_key(|group| std::cmp::Reverse(group.size * (group.nodes.len() as u64 - 1)));
    Candidates {
        files: groups.iter().map(|group| group.nodes.len() as u64).sum(),
        bytes: groups
            .iter()
            .map(|group| group.size * group.nodes.len() as u64)
            .sum(),
        groups,
    }
}

/// Reads the candidates and leaves the groups with the same content in
/// `progress`, as they are found. It uses every core, and returns early when
/// `progress.stop` is set.
pub fn find(scan: &Scan, candidates: &Candidates, progress: &Progress) {
    candidates.groups.iter().par_bridge().for_each(|same| {
        if progress.stop.load(Ordering::Relaxed) {
            return;
        }
        let files: Vec<(u32, PathBuf)> = same
            .nodes
            .iter()
            .map(|&node| (node, scan.path_of(node)))
            .collect();
        let whole_in_head = same.size <= HEAD as u64;

        for alike in by_digest(&files, same.size, false, progress) {
            let groups = if whole_in_head {
                vec![alike]
            } else {
                by_digest(&alike, same.size, true, progress)
            };
            for group in groups {
                let mut copies: Vec<Dupe> = group
                    .into_iter()
                    .map(|(node, path)| Dupe {
                        node,
                        modified: scan.node(node).modified,
                        path,
                    })
                    .collect();
                copies.sort_by(|a, b| {
                    (a.modified, a.path.as_os_str().len(), &a.path).cmp(&(
                        b.modified,
                        b.path.as_os_str().len(),
                        &b.path,
                    ))
                });
                let found = Group {
                    id: copies.iter().map(|copy| copy.node).min().unwrap_or(0),
                    size: same.size,
                    copies,
                };
                progress
                    .found
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(found);
            }
        }
        if !progress.stop.load(Ordering::Relaxed) {
            progress
                .files
                .fetch_add(same.nodes.len() as u64, Ordering::Relaxed);
        }
    });
}

/// Splits files of one size into the sets that share a digest, and drops
/// the ones that share it with no other. A path to a file that another path
/// already led to is dropped too: a drive under a second letter, or a hard
/// link the scan could not tell, is not a copy.
fn by_digest(
    files: &[(u32, PathBuf)],
    size: u64,
    whole: bool,
    progress: &Progress,
) -> Vec<Vec<(u32, PathBuf)>> {
    let mut sets: HashMap<Digest256, Vec<(u32, PathBuf)>> = HashMap::new();
    let mut seen: HashSet<Identity> = HashSet::new();
    for (node, path) in files {
        if let Some((digest, identity)) = digest(path, size, whole, progress)
            && identity.is_none_or(|identity| seen.insert(identity))
        {
            sets.entry(digest).or_default().push((*node, path.clone()));
        }
    }
    let mut sets: Vec<_> = sets.into_values().filter(|set| set.len() > 1).collect();
    sets.sort_by_key(|set| set[0].0);
    sets
}

/// The SHA-256 of the first block of a file, or of all of it. `None` for a
/// file that cannot be read, that is not on this disk, or that is no longer
/// the size the scan saw: it is then not the file the scan saw.
fn digest(
    path: &Path,
    size: u64,
    whole: bool,
    progress: &Progress,
) -> Option<(Digest256, Option<Identity>)> {
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() != size || info.file_attributes() & NOT_ON_THIS_DISK != 0 {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let identity = identity(&file);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; if whole { CHUNK } else { HEAD }];
    let mut left = if whole { size } else { size.min(HEAD as u64) };
    while left > 0 {
        if progress.stop.load(Ordering::Relaxed) {
            return None;
        }
        let wanted = left.min(buffer.len() as u64) as usize;
        let read = file.read(&mut buffer[..wanted]).ok()?;
        if read == 0 {
            return None;
        }
        hasher.update(&buffer[..read]);
        progress.bytes.fetch_add(read as u64, Ordering::Relaxed);
        left -= read as u64;
    }
    Some((hasher.finalize().into(), identity))
}

/// `None` where the file system gives files no number.
fn identity(file: &File) -> Option<Identity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
    let number = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    (number != 0).then_some((info.dwVolumeSerialNumber, number))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan;

    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("estiba-dupes-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("photos/backup")).unwrap();
        dir
    }

    fn bytes(length: usize, seed: u8) -> Vec<u8> {
        (0..length)
            .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    }

    fn names(group: &Group) -> Vec<String> {
        let mut names: Vec<String> = group
            .copies
            .iter()
            .map(|copy| {
                copy.path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn finds_the_same_content_and_nothing_else() {
        let dir = fixture("find");
        let big = bytes(300_000, 1);
        let mut other_end = big.clone();
        *other_end.last_mut().unwrap() ^= 1;
        let mut other_start = big.clone();
        other_start[0] ^= 1;
        let small = bytes(70_000, 9);

        fs::write(dir.join("photos/beach.raw"), &big).unwrap();
        fs::write(dir.join("photos/backup/beach copy.raw"), &big).unwrap();
        fs::write(dir.join("photos/same size, other end.raw"), &other_end).unwrap();
        fs::write(dir.join("photos/same size, other start.raw"), &other_start).unwrap();
        fs::hard_link(
            dir.join("photos/beach.raw"),
            dir.join("photos/beach link.raw"),
        )
        .unwrap();
        for name in ["a.doc", "b.doc", "photos/c.doc"] {
            fs::write(dir.join(name), &small).unwrap();
        }
        fs::write(dir.join("alone.doc"), bytes(70_000, 3)).unwrap();
        fs::write(dir.join("tiny 1.txt"), bytes(900, 5)).unwrap();
        fs::write(dir.join("tiny 2.txt"), bytes(900, 5)).unwrap();
        fs::write(dir.join("empty 1"), b"").unwrap();
        fs::write(dir.join("empty 2"), b"").unwrap();

        let scan = scan::scan(&dir, &scan::Progress::default()).unwrap();
        let candidates = candidates(&scan);
        assert_eq!(candidates.groups.len(), 2);
        assert_eq!(candidates.groups[0].size, 300_000);
        assert_eq!(candidates.files, 4 + 4);

        let progress = Progress::default();
        find(&scan, &candidates, &progress);
        fs::remove_dir_all(&dir).unwrap();

        let mut found = progress.take_found();
        found.sort_by_key(|group| std::cmp::Reverse(group.extra()));
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].size, 300_000);
        assert_eq!(found[0].extra(), 300_000);
        assert_eq!(found[0].copies.len(), 2);
        assert!(names(&found[0]).contains(&"beach copy.raw".to_string()));
        assert_eq!(names(&found[1]), ["a.doc", "b.doc", "c.doc"]);
        assert_eq!(found[1].extra(), 140_000);
        assert_eq!(progress.files.load(Ordering::Relaxed), 8);
        assert!(progress.take_found().is_empty());
    }

    #[test]
    fn two_paths_to_one_file_are_not_copies() {
        let dir = fixture("links");
        fs::write(dir.join("one.bin"), bytes(80_000, 6)).unwrap();
        if fs::hard_link(dir.join("one.bin"), dir.join("again.bin")).is_err() {
            fs::remove_dir_all(&dir).unwrap();
            return;
        }
        // As a scan would give them if it had not seen the link.
        let files = [(1, dir.join("one.bin")), (2, dir.join("again.bin"))];
        let sets = by_digest(&files, 80_000, true, &Progress::default());
        fs::remove_dir_all(&dir).unwrap();
        assert!(sets.is_empty());
    }

    #[test]
    fn a_file_that_changed_since_the_scan_is_left_out() {
        let dir = fixture("changed");
        let content = bytes(80_000, 2);
        fs::write(dir.join("one.bin"), &content).unwrap();
        fs::write(dir.join("two.bin"), &content).unwrap();
        let scan = scan::scan(&dir, &scan::Progress::default()).unwrap();
        fs::write(dir.join("two.bin"), bytes(90_000, 2)).unwrap();

        let progress = Progress::default();
        find(&scan, &candidates(&scan), &progress);
        fs::remove_dir_all(&dir).unwrap();
        assert!(progress.take_found().is_empty());
    }

    #[test]
    fn stopping_reads_nothing_more() {
        let dir = fixture("stop");
        let content = bytes(80_000, 4);
        fs::write(dir.join("one.bin"), &content).unwrap();
        fs::write(dir.join("two.bin"), &content).unwrap();
        let scan = scan::scan(&dir, &scan::Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        let progress = Progress::default();
        progress.stop.store(true, Ordering::Relaxed);
        find(&scan, &candidates(&scan), &progress);
        assert!(progress.take_found().is_empty());
        assert_eq!(progress.bytes.load(Ordering::Relaxed), 0);
    }
}
