//! Measuring a drive or folder.
//!
//! This is the folder-by-folder scanner: it walks the tree on every core and
//! works on any file system without special rights. A file with several hard
//! links is counted under the first of its names in the order Windows lists
//! them. What has been found can be read while the walk goes on. `mft.rs`
//! reads the file table of an NTFS drive instead, which is faster and needs
//! administrator rights.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use rayon::prelude::*;

use crate::{
    listing,
    query::Query,
    theme::{CATEGORY_COUNT, Category},
};

pub const ROOT: u32 = 0;
pub(crate) const NO_PARENT: u32 = u32::MAX;

/// The name at the top of a scan that covers several places.
pub const SEVERAL: &str = "All drives";

/// The threads that read folders. A walk keeps all of them waiting on the
/// disk until it ends, so it has its own: anything else that asks rayon for
/// work, such as putting a tree together, would wait behind it.
static WALKERS: LazyLock<rayon::ThreadPool> = LazyLock::new(|| {
    rayon::ThreadPoolBuilder::new()
        .thread_name(|index| format!("walk-{index}"))
        .build()
        .expect("the threads that read folders start")
});

/// The threads that measure one folder for a file list. Half of the cores:
/// nobody asked for this number, so it must not slow down what they did
/// ask for.
static MEASURERS: LazyLock<rayon::ThreadPool> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(2, |cores| cores.get());
    rayon::ThreadPoolBuilder::new()
        .num_threads((cores / 2).max(1))
        .thread_name(|index| format!("measure-{index}"))
        .build()
        .expect("the threads that measure folders start")
});

#[derive(Clone)]
pub struct Node {
    /// Shared with what the walk found, so that a look at a running scan
    /// copies no names.
    pub name: Arc<str>,
    pub parent: u32,
    pub size: u64,
    /// The space taken on disk. For a folder, the sum of what is inside.
    pub allocated: u64,
    /// A second name for a file that was already counted under another. Its
    /// size and space are zero here, so that no byte is counted twice.
    pub linked: bool,
    /// Number of files inside. One for a file.
    pub files: u64,
    pub modified: Option<SystemTime>,
    pub is_dir: bool,
    /// For a folder, the category that holds most of its bytes.
    pub category: Category,
    /// Largest first. Empty for files.
    pub children: Vec<u32>,
    /// Bytes per category. Folders only.
    pub by_category: Option<Box<[u64; CATEGORY_COUNT]>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionStat {
    /// Lower case, without the dot. Empty for files with no extension.
    pub extension: Box<str>,
    pub category: Category,
    pub bytes: u64,
    pub files: u64,
}

#[derive(Clone)]
pub struct Scan {
    pub root: PathBuf,
    pub nodes: Vec<Node>,
    pub extensions: Vec<ExtensionStat>,
    /// Every file, largest first.
    pub largest: Vec<u32>,
    pub finished: SystemTime,
    pub elapsed: Duration,
    /// Folders that could not be opened.
    pub unreadable: u64,
    /// Read from the drive's file table, as a rescan then does again.
    pub from_table: bool,
}

/// Shared with the UI while a scan runs.
#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub cancel: AtomicBool,
    pub current: Mutex<String>,
    unreadable: AtomicU64,
    /// Every folder read so far. A folder comes after the one it is in.
    found: Mutex<Vec<Arc<FoundDir>>>,
}

/// A folder as a walk read it: its own files, and where it hangs.
#[derive(Clone)]
struct FoundDir {
    parent: u32,
    /// Its place among the folders of its parent, in the order Windows
    /// listed them.
    position: u32,
    name: Arc<str>,
    modified: Option<SystemTime>,
    files: Arc<Vec<RawFile>>,
}

/// A file as a walk found it, before it has a place in the tree.
#[derive(Clone)]
pub(crate) struct RawFile {
    pub(crate) name: Arc<str>,
    pub(crate) size: u64,
    pub(crate) allocated: u64,
    pub(crate) modified: Option<SystemTime>,
    /// The number Windows gives the file, the same for each of its hard
    /// links. Zero when there is none.
    pub(crate) id: u64,
    /// Already known to be a second name for a file counted elsewhere.
    pub(crate) linked: bool,
}

pub(crate) struct RawDir {
    pub(crate) name: Arc<str>,
    pub(crate) modified: Option<SystemTime>,
    /// Shared with what the walk found, so that a look at a running scan
    /// copies no list of files.
    pub(crate) files: Arc<Vec<RawFile>>,
    pub(crate) dirs: Vec<RawDir>,
}

/// Where a folder hangs: its parent's number in what was found, and its place
/// among its parent's folders.
#[derive(Clone, Copy)]
struct Slot {
    parent: u32,
    position: u32,
}

fn walk(
    path: &Path,
    name: Arc<str>,
    modified: Option<SystemTime>,
    slot: Slot,
    progress: &Progress,
) {
    if progress.cancel.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(mut current) = progress.current.try_lock() {
        current.clear();
        current.push_str(&path.to_string_lossy());
    }

    let mut files = Vec::new();
    let mut subdirs = Vec::new();
    let mut bytes = 0u64;
    let listed = listing::list(path, |item| {
        if item.is_dir {
            subdirs.push((path.join(&*item.name), item.name, item.modified));
        } else {
            bytes += item.size;
            files.push(RawFile {
                name: item.name,
                size: item.size,
                allocated: item.allocated,
                modified: item.modified,
                id: item.id,
                linked: false,
            });
        }
    });
    if listed.is_err() {
        progress.unreadable.fetch_add(1, Ordering::Relaxed);
    }
    progress
        .files
        .fetch_add(files.len() as u64, Ordering::Relaxed);
    progress.bytes.fetch_add(bytes, Ordering::Relaxed);

    let dir = Arc::new(FoundDir {
        parent: slot.parent,
        position: slot.position,
        name,
        modified,
        files: Arc::new(files),
    });
    let index = {
        let mut found = progress.found.lock().unwrap();
        found.push(dir);
        found.len() as u32 - 1
    };
    subdirs
        .into_par_iter()
        .enumerate()
        .for_each(|(position, (path, name, modified))| {
            let slot = Slot {
                parent: index,
                position: position as u32,
            };
            walk(&path, name, modified, slot, progress)
        });
}

/// Puts the folders a walk found back into one tree. `None` when it found
/// nothing yet.
fn tree(found: Vec<Arc<FoundDir>>) -> Option<RawDir> {
    let mut places = Vec::with_capacity(found.len());
    let mut built: Vec<Option<(u32, RawDir)>> = found
        .into_iter()
        .map(|dir| {
            let dir = Arc::try_unwrap(dir).unwrap_or_else(|shared| (*shared).clone());
            places.push(dir.parent);
            Some((
                dir.position,
                RawDir {
                    name: dir.name,
                    modified: dir.modified,
                    files: dir.files,
                    dirs: Vec::new(),
                },
            ))
        })
        .collect();
    let mut inside: Vec<Vec<(u32, RawDir)>> = Vec::new();
    inside.resize_with(built.len(), Vec::new);
    // A folder comes after its parent, so going backwards meets every folder
    // once all of its own are in it.
    for index in (0..built.len()).rev() {
        let (position, mut dir) = built[index].take()?;
        let mut dirs = std::mem::take(&mut inside[index]);
        dirs.sort_unstable_by_key(|&(position, _)| position);
        dir.dirs = dirs.into_iter().map(|(_, dir)| dir).collect();
        if index == 0 {
            return Some(dir);
        }
        inside[places[index] as usize].push((position, dir));
    }
    None
}

#[derive(Default)]
struct Totals {
    extensions: HashMap<Box<str>, (u64, u64)>,
    files: Vec<u32>,
    /// The files met so far, by the number Windows gives them.
    seen: HashSet<u64>,
    /// Whether each folder at the top is a place of its own. Two volumes
    /// give the same number to different files.
    several: bool,
}

/// Lower case, without the dot. Empty when the name has none.
pub fn extension_of(name: &str) -> String {
    extension_in(name, &mut [0; EXTENSION_MAX]).to_string()
}

const EXTENSION_MAX: usize = 12;

/// [`extension_of`] written into `buf`, for the loop that runs once per file.
fn extension_in<'a>(name: &str, buf: &'a mut [u8; EXTENSION_MAX]) -> &'a str {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= EXTENSION_MAX => {
            let lower = &mut buf[..ext.len()];
            lower.copy_from_slice(ext.as_bytes());
            lower.make_ascii_lowercase();
            std::str::from_utf8(lower).unwrap_or_default()
        }
        _ => "",
    }
}

fn flatten(raw: RawDir, parent: u32, nodes: &mut Vec<Node>, totals: &mut Totals) -> u32 {
    let index = nodes.len() as u32;
    nodes.push(Node {
        name: raw.name,
        parent,
        size: 0,
        allocated: 0,
        linked: false,
        files: 0,
        modified: raw.modified,
        is_dir: true,
        category: Category::Other,
        children: Vec::new(),
        by_category: None,
    });
    if totals.several && parent == ROOT {
        totals.seen.clear();
    }

    let mut children = Vec::with_capacity(raw.files.len() + raw.dirs.len());
    let mut by_category = [0u64; CATEGORY_COUNT];
    let mut size = 0u64;
    let mut allocated = 0u64;
    let mut files = 0u64;

    for file in raw.files.iter() {
        let mut file = file.clone();
        let category = Category::from_name(&file.name);
        let child = nodes.len() as u32;
        if file.linked || (file.id != 0 && !totals.seen.insert(file.id)) {
            file.linked = true;
            file.size = 0;
            file.allocated = 0;
        }
        by_category[category as usize] += file.size;
        size += file.size;
        allocated += file.allocated;
        files += 1;

        let mut buf = [0; EXTENSION_MAX];
        let extension = extension_in(&file.name, &mut buf);
        match totals.extensions.get_mut(extension) {
            Some(stat) => {
                stat.0 += file.size;
                stat.1 += 1;
            }
            None => {
                totals.extensions.insert(extension.into(), (file.size, 1));
            }
        }

        totals.files.push(child);

        nodes.push(Node {
            name: file.name,
            parent: index,
            size: file.size,
            allocated: file.allocated,
            linked: file.linked,
            files: 1,
            modified: file.modified,
            is_dir: false,
            category,
            children: Vec::new(),
            by_category: None,
        });
        children.push(child);
    }

    for dir in raw.dirs {
        let child = flatten(dir, index, nodes, totals);
        let node = &nodes[child as usize];
        size += node.size;
        allocated += node.allocated;
        files += node.files;
        if let Some(child_categories) = &node.by_category {
            for (sum, bytes) in by_category.iter_mut().zip(child_categories.iter()) {
                *sum += bytes;
            }
        }
        children.push(child);
    }

    children.sort_by_key(|&child| Reverse(nodes[child as usize].size));
    let node = &mut nodes[index as usize];
    node.size = size;
    node.allocated = allocated;
    node.files = files;
    node.category = dominant(&by_category);
    node.children = children;
    node.by_category = Some(Box::new(by_category));
    index
}

fn dominant(by_category: &[u64; CATEGORY_COUNT]) -> Category {
    let mut best = Category::Other;
    let mut best_bytes = 0;
    for category in Category::ALL {
        if by_category[category as usize] > best_bytes {
            best = category;
            best_bytes = by_category[category as usize];
        }
    }
    best
}

fn sorted_extensions(extensions: &HashMap<Box<str>, (u64, u64)>) -> Vec<ExtensionStat> {
    let mut stats: Vec<ExtensionStat> = extensions
        .iter()
        .filter(|(_, (_, files))| *files > 0)
        .map(|(extension, &(bytes, files))| ExtensionStat {
            category: Category::from_extension(extension),
            extension: extension.clone(),
            bytes,
            files,
        })
        .collect();
    stats.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| a.extension.cmp(&b.extension))
    });
    stats
}

/// How much a folder holds with everything below it, and nothing else about
/// it. A file with several names inside the folder counts once. `None` when
/// `cancel` was set meanwhile.
pub fn measure(folder: &Path, cancel: &AtomicBool) -> Option<u64> {
    let seen = Mutex::new(HashSet::new());
    let bytes = MEASURERS.install(|| weigh(folder, cancel, &seen));
    (!cancel.load(Ordering::Relaxed)).then_some(bytes)
}

fn weigh(folder: &Path, cancel: &AtomicBool, seen: &Mutex<HashSet<u64>>) -> u64 {
    if cancel.load(Ordering::Relaxed) {
        return 0;
    }
    let mut files = Vec::new();
    let mut folders = Vec::new();
    let mut bytes = 0u64;
    // A folder that cannot be read counts for nothing, as in a scan.
    let _ = listing::list(folder, |item| {
        if item.is_dir {
            folders.push(folder.join(&*item.name));
        } else if item.id == 0 {
            bytes += item.size;
        } else {
            files.push((item.id, item.size));
        }
    });
    if !files.is_empty() {
        let mut seen = seen.lock().unwrap();
        bytes += files
            .into_iter()
            .filter(|&(id, _)| seen.insert(id))
            .map(|(_, size)| size)
            .sum::<u64>();
    }
    bytes
        + folders
            .into_par_iter()
            .map(|folder| weigh(&folder, cancel, seen))
            .sum::<u64>()
}

/// Returns `None` when the scan was cancelled.
pub fn scan(root: &Path, progress: &Progress) -> Option<Scan> {
    let started = Instant::now();
    let modified = fs::metadata(root).and_then(|meta| meta.modified()).ok();
    let top = Slot {
        parent: NO_PARENT,
        position: 0,
    };
    WALKERS.install(|| walk(root, root.to_string_lossy().into(), modified, top, progress));
    finish(root.to_path_buf(), started, progress)
}

/// Measures several places as one tree, each of them a folder at the top.
/// The root of that scan is the empty path. `None` when it was cancelled.
pub fn scan_several(roots: &[PathBuf], progress: &Progress) -> Option<Scan> {
    let started = Instant::now();
    progress.found.lock().unwrap().push(Arc::new(FoundDir {
        parent: NO_PARENT,
        position: 0,
        name: SEVERAL.into(),
        modified: None,
        files: Arc::default(),
    }));
    WALKERS.install(|| {
        roots.par_iter().enumerate().for_each(|(position, root)| {
            let modified = fs::metadata(root).and_then(|meta| meta.modified()).ok();
            let slot = Slot {
                parent: ROOT,
                position: position as u32,
            };
            walk(
                root,
                root.to_string_lossy().into(),
                modified,
                slot,
                progress,
            )
        })
    });
    finish(PathBuf::new(), started, progress)
}

fn finish(root: PathBuf, started: Instant, progress: &Progress) -> Option<Scan> {
    let found = std::mem::take(&mut *progress.found.lock().unwrap());
    if progress.cancel.load(Ordering::Relaxed) {
        return None;
    }
    let files = progress.files.load(Ordering::Relaxed) as usize;
    let mut scan = settled(assemble(root, tree(found)?, files), started);
    scan.unreadable = progress.unreadable.load(Ordering::Relaxed);
    Some(scan)
}

fn settled(mut scan: Scan, started: Instant) -> Scan {
    scan.elapsed = started.elapsed();
    // Room for what changes on disk later, so that the first file to be
    // added does not have every node moved to a larger place.
    scan.nodes.reserve(scan.nodes.len() / 16 + 1024);
    scan
}

/// A folder that was found some other way than by walking the tree.
pub(crate) struct Folder {
    /// The place in the list of the folder it is in.
    pub(crate) parent: u32,
    pub(crate) name: Arc<str>,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) files: Vec<RawFile>,
}

/// The scan of `root` from a list of all its folders. The first is `root`
/// itself, and each of the others comes after the one it is in. Folders in
/// the same one keep their order. `None` for an empty list.
pub(crate) fn from_folders(root: PathBuf, folders: Vec<Folder>, started: Instant) -> Option<Scan> {
    let files = folders.iter().map(|folder| folder.files.len()).sum();
    let found = folders.into_iter().enumerate().map(|(position, folder)| {
        Arc::new(FoundDir {
            parent: folder.parent,
            position: position as u32,
            name: folder.name,
            modified: folder.modified,
            files: Arc::new(folder.files),
        })
    });
    Some(settled(
        assemble(root, tree(found.collect())?, files),
        started,
    ))
}

/// What a scan that is still running has found, as a scan of its own. Folders
/// the walk has not reached are missing, and the ones it is inside are not
/// whole yet. `None` before the first folder was read and once the scan is
/// over.
pub fn so_far(root: &Path, progress: &Progress) -> Option<Scan> {
    let found = progress.found.lock().unwrap().clone();
    let files = found.iter().map(|dir| dir.files.len()).sum();
    let mut scan = assemble(root.to_path_buf(), tree(found)?, files);
    scan.unreadable = progress.unreadable.load(Ordering::Relaxed);
    Some(scan)
}

/// Turns what a walk found into the tree the views read.
pub(crate) fn assemble(root: PathBuf, raw: RawDir, files: usize) -> Scan {
    let mut nodes = Vec::with_capacity(files + 1024);
    let mut totals = Totals {
        several: root.as_os_str().is_empty(),
        ..Totals::default()
    };
    flatten(raw, NO_PARENT, &mut nodes, &mut totals);
    nodes.shrink_to_fit();

    let mut largest = totals.files;
    largest.par_sort_unstable_by_key(|&file| (Reverse(nodes[file as usize].size), file));

    Scan {
        root,
        extensions: sorted_extensions(&totals.extensions),
        largest,
        nodes,
        finished: SystemTime::now(),
        elapsed: Duration::ZERO,
        unreadable: 0,
        from_table: false,
    }
}

/// Measures one file or folder as a tree of its own, to be added to a scan
/// with [`Scan::graft`]. `None` when it is gone or the scan was cancelled.
pub fn scan_any(path: &Path, progress: &Progress) -> Option<Scan> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_dir() {
        return scan(path, progress);
    }
    let name = path.file_name()?.to_string_lossy();
    let category = Category::from_name(&name);
    Some(Scan {
        root: path.to_path_buf(),
        extensions: vec![ExtensionStat {
            extension: extension_of(&name).into(),
            category: Category::from_extension(&extension_of(&name)),
            bytes: meta.len(),
            files: 1,
        }],
        largest: vec![ROOT],
        nodes: vec![Node {
            name: name.into(),
            parent: NO_PARENT,
            size: meta.len(),
            allocated: listing::allocated(path).unwrap_or(meta.len()),
            linked: false,
            files: 1,
            modified: meta.modified().ok(),
            is_dir: false,
            category,
            children: Vec::new(),
            by_category: None,
        }],
        finished: SystemTime::now(),
        elapsed: Duration::ZERO,
        unreadable: 0,
        from_table: false,
    })
}

impl Scan {
    pub fn node(&self, index: u32) -> &Node {
        &self.nodes[index as usize]
    }

    pub fn total(&self) -> u64 {
        self.nodes[ROOT as usize].size
    }

    /// The chain from the root down to `index`, both included.
    pub fn lineage(&self, index: u32) -> Vec<u32> {
        let mut chain = vec![index];
        let mut current = index;
        while self.node(current).parent != NO_PARENT {
            current = self.node(current).parent;
            chain.push(current);
        }
        chain.reverse();
        chain
    }

    pub fn path_of(&self, index: u32) -> PathBuf {
        let mut path = self.root.clone();
        for &step in self.lineage(index).iter().skip(1) {
            path.push(&*self.node(step).name);
        }
        path
    }

    pub fn parent_of(&self, index: u32) -> Option<u32> {
        let parent = self.node(index).parent;
        (parent != NO_PARENT).then_some(parent)
    }

    /// True for a scan of several places, each a folder at the top.
    pub fn covers_several(&self) -> bool {
        self.root.as_os_str().is_empty()
    }

    /// True for what stands for a whole scanned place, such as a drive: the
    /// top of the scan, and each folder under it when it covers several.
    pub fn is_place(&self, index: u32) -> bool {
        index == ROOT || (self.covers_several() && self.node(index).parent == ROOT)
    }

    pub fn find(&self, path: &Path) -> Option<u32> {
        let (mut current, rest) = if self.covers_several() {
            let top = &self.node(ROOT).children;
            top.iter().find_map(|&place| {
                let rest = path.strip_prefix(&*self.node(place).name).ok()?;
                Some((place, rest))
            })?
        } else {
            (ROOT, path.strip_prefix(&self.root).ok()?)
        };
        for component in rest.components() {
            let name = component.as_os_str().to_string_lossy();
            let children = &self.node(current).children;
            let exact = children
                .iter()
                .find(|&&child| *self.node(child).name == *name);
            current = *exact.or_else(|| {
                let name = name.to_lowercase();
                children
                    .iter()
                    .find(|&&child| self.node(child).name.to_lowercase() == name)
            })?;
        }
        Some(current)
    }

    /// [`Scan::find`] for many paths at once. Thousands of them in one
    /// folder would otherwise each walk all of its children.
    pub fn find_all<'a>(&self, paths: impl IntoIterator<Item = &'a Path>) -> HashSet<u32> {
        self.find_each(paths).into_iter().flatten().collect()
    }

    /// [`Scan::find_all`] that keeps the order: one answer for each path.
    pub fn find_each<'a>(&self, paths: impl IntoIterator<Item = &'a Path>) -> Vec<Option<u32>> {
        let mut folders: HashMap<&Path, Option<HashMap<String, u32>>> = HashMap::new();
        paths
            .into_iter()
            .map(|path| {
                let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                    return self.find(path);
                };
                if path == self.root {
                    return Some(ROOT);
                }
                let children = folders.entry(parent).or_insert_with(|| {
                    let folder = self.find(parent)?;
                    let children = &self.node(folder).children;
                    Some(
                        children
                            .iter()
                            .map(|&child| (self.node(child).name.to_lowercase(), child))
                            .collect(),
                    )
                });
                let name = name.to_string_lossy().to_lowercase();
                children.as_ref()?.get(&name).copied()
            })
            .collect()
    }

    /// Whether `index` is `ancestor` or somewhere inside it.
    pub fn is_inside(&self, mut index: u32, ancestor: u32) -> bool {
        loop {
            if index == ancestor {
                return true;
            }
            match self.parent_of(index) {
                Some(parent) => index = parent,
                None => return false,
            }
        }
    }

    /// False for a node that [`Scan::remove`] took out, and for what was
    /// inside it.
    pub fn is_attached(&self, index: u32) -> bool {
        (index as usize) < self.nodes.len() && self.is_inside(index, ROOT)
    }

    /// What each node of this scan measured in `before`, an earlier scan of
    /// the same place. `None` for what was not there. A name has to be the
    /// same to the letter, so a renamed folder counts as a new one.
    pub fn sizes_in(&self, before: &Scan) -> Vec<Option<u64>> {
        let mut sizes = vec![None; self.nodes.len()];
        let mut pending = vec![(ROOT, ROOT)];
        while let Some((now, then)) = pending.pop() {
            sizes[now as usize] = Some(before.node(then).size);
            let children = &self.node(now).children;
            if children.is_empty() {
                continue;
            }
            let earlier: HashMap<&str, u32> = before
                .node(then)
                .children
                .iter()
                .map(|&child| (&*before.node(child).name, child))
                .collect();
            for &child in children {
                let info = self.node(child);
                let Some(&was) = earlier.get(&*info.name) else {
                    continue;
                };
                if before.node(was).is_dir != info.is_dir {
                    continue;
                }
                if info.is_dir {
                    pending.push((child, was));
                } else {
                    sizes[child as usize] = Some(before.node(was).size);
                }
            }
        }
        sizes
    }

    /// The same scan with only the files that pass `query`, and the folders
    /// that still hold something. Node numbers are not the same as here.
    pub fn filtered(&self, query: &Query, now: SystemTime) -> Scan {
        let root = self.node(ROOT);
        let raw = self
            .matching(ROOT, query, now, 0)
            .unwrap_or_else(|| RawDir {
                name: root.name.clone(),
                modified: root.modified,
                files: Arc::default(),
                dirs: Vec::new(),
            });
        let mut scan = assemble(self.root.clone(), raw, 0);
        scan.finished = self.finished;
        scan.elapsed = self.elapsed;
        scan.unreadable = self.unreadable;
        scan.from_table = self.from_table;
        scan
    }

    fn matching(&self, index: u32, query: &Query, now: SystemTime, words: u32) -> Option<RawDir> {
        let node = self.node(index);
        // The name of a scanned place is a whole path, and not somewhere to
        // look for words.
        let words = if self.is_place(index) {
            0
        } else {
            words | query.words_in(&node.name)
        };
        let mut dir = RawDir {
            name: node.name.clone(),
            modified: node.modified,
            files: Arc::default(),
            dirs: Vec::new(),
        };
        let mut files = Vec::new();
        for &child in &node.children {
            let info = self.node(child);
            if info.is_dir {
                dir.dirs.extend(self.matching(child, query, now, words));
            } else if query.accepts(&info.name, info.size, info.modified, now, words) {
                files.push(RawFile {
                    name: info.name.clone(),
                    size: info.size,
                    allocated: info.allocated,
                    modified: info.modified,
                    id: 0,
                    linked: info.linked,
                });
            }
        }
        dir.files = Arc::new(files);
        (index == ROOT || !dir.files.is_empty() || !dir.dirs.is_empty()).then_some(dir)
    }

    /// Adds a tree that was measured on its own as a child of `parent`, under
    /// the name it has on disk. The opposite of [`Scan::remove`]: a file that
    /// was copied, moved or renamed shows up without a new scan.
    pub fn graft(&mut self, parent: u32, other: Scan) {
        self.change(&[], &[], vec![(parent, other)]);
    }

    /// Takes a deleted file or folder out of the totals. The root stays.
    pub fn remove(&mut self, index: u32) {
        self.change(&[index], &[], Vec::new());
    }

    /// [`Scan::remove`] and [`Scan::graft`] for many at once: `gone` leaves
    /// first, then the files of `resized` take their new size where they
    /// are, then each tree of `added` is hung under its parent. The lists of
    /// every file and of the extensions are gone through once, however many
    /// changes there are.
    pub fn change(&mut self, gone: &[u32], resized: &[Resized], added: Vec<(u32, Scan)>) {
        // Bytes and files that each extension gains.
        let mut extensions: HashMap<Box<str>, (i64, i64)> = HashMap::new();
        // The files that leave the list of every file, and the ones that
        // enter it. A resized file does both.
        let mut lost: Vec<u32> = Vec::new();
        let mut fresh: Vec<u32> = Vec::new();
        let mut touched: Vec<u32> = Vec::new();

        for &index in gone {
            if !self.is_attached(index) {
                continue;
            }
            let Some(parent) = self.parent_of(index) else {
                continue;
            };
            let mut pending = vec![index];
            while let Some(current) = pending.pop() {
                let node = self.node(current);
                if node.is_dir {
                    pending.extend_from_slice(&node.children);
                } else {
                    lost.push(current);
                    let stat = extensions
                        .entry(extension_of(&node.name).into())
                        .or_default();
                    stat.0 -= node.size as i64;
                    stat.1 -= 1;
                }
            }
            let sums = self.sums(index);
            self.nodes[parent as usize]
                .children
                .retain(|&child| child != index);
            // Cut loose, so that nothing takes it for part of the scan any more.
            self.nodes[index as usize].parent = NO_PARENT;
            self.add_up(parent, &sums, false, &mut touched);
        }

        // Where the files that leave the list of every file are in it. A
        // resized file leaves too, and comes back where its new size puts
        // it. All are looked up before any size changes, while the list is
        // still in the order they are searched by.
        let resized: Vec<&Resized> = resized
            .iter()
            .filter(|file| self.is_attached(file.node) && !self.node(file.node).is_dir)
            .collect();
        let leaving = lost.iter().copied();
        let leaving = leaving.chain(resized.iter().map(|file| file.node));
        let places: Vec<usize> = leaving.filter_map(|file| self.listed_at(file)).collect();
        self.unlist(places);

        for file in resized {
            let Some(parent) = self.parent_of(file.node) else {
                continue;
            };
            let before = self.sums(file.node);
            let node = &mut self.nodes[file.node as usize];
            node.size = file.size;
            node.allocated = file.allocated;
            node.modified = file.modified;
            let after = self.sums(file.node);
            self.add_up(parent, &before, false, &mut touched);
            self.add_up(parent, &after, true, &mut touched);
            let stat = extensions
                .entry(extension_of(&self.node(file.node).name).into())
                .or_default();
            stat.0 += after.size as i64 - before.size as i64;
            fresh.push(file.node);
        }

        for (parent, other) in added {
            let Some(name) = other.root.file_name() else {
                continue;
            };
            if !self.is_attached(parent) || !self.node(parent).is_dir {
                continue;
            }
            let offset = self.nodes.len() as u32;
            self.nodes.extend(other.nodes.into_iter().map(|mut node| {
                node.parent = match node.parent {
                    NO_PARENT => parent,
                    inner => inner + offset,
                };
                for child in &mut node.children {
                    *child += offset;
                }
                node
            }));
            self.nodes[offset as usize].name = name.to_string_lossy().into();
            for stat in other.extensions {
                let sum = extensions.entry(stat.extension).or_default();
                sum.0 += stat.bytes as i64;
                sum.1 += stat.files as i64;
            }
            fresh.extend(other.largest.into_iter().map(|file| file + offset));
            let sums = self.sums(offset);
            self.nodes[parent as usize].children.push(offset);
            self.add_up(parent, &sums, true, &mut touched);
        }

        for (extension, (bytes, files)) in extensions {
            let known = self
                .extensions
                .iter_mut()
                .find(|stat| stat.extension == extension);
            match known {
                Some(stat) => {
                    stat.bytes = stat.bytes.saturating_add_signed(bytes);
                    stat.files = stat.files.saturating_add_signed(files);
                }
                None if files > 0 => self.extensions.push(ExtensionStat {
                    category: Category::from_extension(&extension),
                    extension,
                    bytes: bytes.max(0) as u64,
                    files: files as u64,
                }),
                None => {}
            }
        }
        self.extensions.retain(|stat| stat.files > 0);
        self.extensions.sort_by(|a, b| {
            b.bytes
                .cmp(&a.bytes)
                .then_with(|| a.extension.cmp(&b.extension))
        });

        self.list(fresh);

        touched.sort_unstable();
        touched.dedup();
        for folder in touched {
            let mut children = std::mem::take(&mut self.nodes[folder as usize].children);
            children.sort_by_key(|&child| Reverse(self.nodes[child as usize].size));
            self.nodes[folder as usize].children = children;
        }
    }

    /// Where a file is in the list of every file. It has to have the size
    /// it had when the list was last put in order.
    fn listed_at(&self, file: u32) -> Option<usize> {
        let rank = |file: u32| (Reverse(self.nodes[file as usize].size), file);
        self.largest
            .binary_search_by(|&other| rank(other).cmp(&rank(file)))
            .ok()
    }

    /// Takes the files at these places out of the list of every file, in one
    /// pass that moves what stays and looks at none of it.
    fn unlist(&mut self, mut places: Vec<usize>) {
        places.sort_unstable();
        places.dedup();
        let Some(&first) = places.first() else {
            return;
        };
        let mut write = first;
        let ends = places.iter().skip(1).copied();
        for (&place, end) in places.iter().zip(ends.chain([self.largest.len()])) {
            self.largest.copy_within(place + 1..end, write);
            write += end - place - 1;
        }
        self.largest.truncate(write);
    }

    /// Puts files into the list of every file, each where its size says, in
    /// one pass that moves what is there and looks at none of it.
    fn list(&mut self, mut files: Vec<u32>) {
        let rank = |file: u32| (Reverse(self.nodes[file as usize].size), file);
        files.sort_unstable_by_key(|&file| rank(file));
        files.dedup();
        let places: Vec<usize> = files
            .iter()
            .map(|&file| {
                self.largest
                    .partition_point(|&other| rank(other) < rank(file))
            })
            .collect();
        let old = self.largest.len();
        self.largest.resize(old + files.len(), 0);
        // From the end, so that nothing is written over before it has moved.
        let mut end = old;
        for (ahead, (&file, &place)) in files.iter().zip(&places).enumerate().rev() {
            self.largest.copy_within(place..end, place + ahead + 1);
            self.largest[place + ahead] = file;
            end = place;
        }
    }

    /// What a node adds to every folder above it.
    fn sums(&self, index: u32) -> Sums {
        let node = self.node(index);
        let mut by_category = [0u64; CATEGORY_COUNT];
        match &node.by_category {
            Some(categories) => by_category = **categories,
            None => by_category[node.category as usize] = node.size,
        }
        Sums {
            size: node.size,
            allocated: node.allocated,
            files: node.files,
            by_category,
        }
    }

    /// Adds `sums` to `folder` and every folder above it, or takes them off.
    /// The folders are noted in `touched`: their children are out of order.
    fn add_up(&mut self, folder: u32, sums: &Sums, plus: bool, touched: &mut Vec<u32>) {
        let apply = |total: &mut u64, part: u64| {
            *total = if plus {
                *total + part
            } else {
                total.saturating_sub(part)
            };
        };
        let mut current = Some(folder);
        while let Some(ancestor) = current {
            let node = &mut self.nodes[ancestor as usize];
            apply(&mut node.size, sums.size);
            apply(&mut node.allocated, sums.allocated);
            apply(&mut node.files, sums.files);
            if let Some(categories) = &mut node.by_category {
                for (sum, &bytes) in categories.iter_mut().zip(&sums.by_category) {
                    apply(sum, bytes);
                }
                node.category = dominant(categories);
            }
            touched.push(ancestor);
            current = self.parent_of(ancestor);
        }
    }
}

/// A file that is still where it was, with what it measures now.
pub struct Resized {
    pub node: u32,
    pub size: u64,
    pub allocated: u64,
    pub modified: Option<SystemTime>,
}

struct Sums {
    size: u64,
    allocated: u64,
    files: u64,
    by_category: [u64; CATEGORY_COUNT],
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("estiba-scan-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("media/clips")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("media/clips/holiday.mp4"), vec![0u8; 5000]).unwrap();
        fs::write(dir.join("media/cover.png"), vec![0u8; 700]).unwrap();
        fs::write(dir.join("src/main.rs"), vec![0u8; 300]).unwrap();
        fs::write(dir.join("notes.txt"), vec![0u8; 40]).unwrap();
        dir
    }

    #[test]
    fn totals_and_order() {
        let dir = fixture("totals");
        let scan = scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(scan.total(), 6040);
        assert_eq!(scan.node(ROOT).files, 4);
        let top: Vec<&str> = scan
            .node(ROOT)
            .children
            .iter()
            .map(|&child| &*scan.node(child).name)
            .collect();
        assert_eq!(top, ["media", "src", "notes.txt"]);

        let media = scan.find(&dir.join("media")).unwrap();
        assert_eq!(scan.node(media).size, 5700);
        assert_eq!(scan.node(media).category, Category::Video);
        assert_eq!(scan.path_of(media), dir.join("media"));

        let largest = scan.largest[0];
        assert_eq!(&*scan.node(largest).name, "holiday.mp4");
        assert_eq!(scan.extensions[0].extension.as_ref(), "mp4");
        assert_eq!(scan.extensions[0].bytes, 5000);
    }

    #[test]
    fn find_ignores_case() {
        let dir = fixture("case");
        let scan = scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(scan.find(&dir.join("MEDIA").join("Cover.PNG")).is_some());
        assert!(scan.find(&dir.join("missing")).is_none());

        let wanted = [
            dir.clone(),
            dir.join("MEDIA").join("Cover.PNG"),
            dir.join("media/clips"),
            dir.join("missing"),
            dir.join("missing/inside"),
        ];
        let found = scan.find_all(wanted.iter().map(PathBuf::as_path));
        let one_by_one: HashSet<u32> = wanted.iter().filter_map(|path| scan.find(path)).collect();
        assert_eq!(found, one_by_one);
        assert_eq!(found.len(), 3);
    }

    #[test]
    fn removing_updates_every_total() {
        let dir = fixture("remove");
        let mut scan = scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        let clips = scan.find(&dir.join("media/clips")).unwrap();
        scan.remove(clips);

        assert_eq!(scan.total(), 1040);
        assert_eq!(scan.node(ROOT).files, 3);
        let media = scan.find(&dir.join("media")).unwrap();
        assert_eq!(scan.node(media).size, 700);
        assert_eq!(scan.node(media).category, Category::Images);
        assert!(scan.extensions.iter().all(|stat| &*stat.extension != "mp4"));
        assert!(
            scan.largest
                .iter()
                .all(|&file| &*scan.node(file).name != "holiday.mp4")
        );
        let top: Vec<&str> = scan
            .node(ROOT)
            .children
            .iter()
            .map(|&child| &*scan.node(child).name)
            .collect();
        assert_eq!(top, ["media", "src", "notes.txt"]);
    }

    #[test]
    fn every_file_is_listed_largest_first() {
        let dir = fixture("files");
        let scan = scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        let names: Vec<&str> = scan
            .largest
            .iter()
            .map(|&file| &*scan.node(file).name)
            .collect();
        assert_eq!(names, ["holiday.mp4", "cover.png", "main.rs", "notes.txt"]);
    }

    #[test]
    fn what_was_removed_is_no_longer_attached() {
        let dir = fixture("attached");
        let mut scan = scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        let media = scan.find(&dir.join("media")).unwrap();
        let clips = scan.find(&dir.join("media/clips")).unwrap();
        let video = scan.find(&dir.join("media/clips/holiday.mp4")).unwrap();
        assert!(scan.is_attached(video));
        scan.remove(clips);
        assert!(!scan.is_attached(clips));
        assert!(!scan.is_attached(video));
        assert!(scan.is_attached(media));
        assert!(!scan.is_attached(9999));
    }

    #[test]
    fn a_filtered_scan_keeps_only_what_passes() {
        let dir = fixture("filtered");
        let whole = scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        let now = SystemTime::now();

        let videos = whole.filtered(&Query::parse("type:video"), now);
        assert_eq!(videos.total(), 5000);
        assert_eq!(videos.node(ROOT).files, 1);
        assert_eq!(videos.root, whole.root);
        assert!(videos.find(&dir.join("media/clips/holiday.mp4")).is_some());
        // Folders left with nothing in them are gone too.
        assert!(videos.find(&dir.join("src")).is_none());
        assert_eq!(videos.extensions.len(), 1);
        assert_eq!(videos.largest.len(), 1);

        // A word found in a folder's name takes everything inside it.
        let media = whole.filtered(&Query::parse("MEDIA"), now);
        assert_eq!(media.total(), 5700);
        let small = whole.filtered(&Query::parse("media <1kb"), now);
        assert_eq!(small.total(), 700);

        let nothing = whole.filtered(&Query::parse("no-such-thing"), now);
        assert_eq!(nothing.total(), 0);
        assert!(nothing.node(ROOT).children.is_empty());
    }

    #[test]
    fn grafting_undoes_removing() {
        let dir = fixture("graft");
        let whole = scan(&dir, &Progress::default()).unwrap();
        let mut scan = whole.clone();

        scan.remove(scan.find(&dir.join("media")).unwrap());
        scan.remove(scan.find(&dir.join("notes.txt")).unwrap());
        assert_eq!(scan.total(), 300);

        let media = scan_any(&dir.join("media"), &Progress::default()).unwrap();
        let notes = scan_any(&dir.join("notes.txt"), &Progress::default()).unwrap();
        scan.graft(ROOT, media);
        scan.graft(ROOT, notes);
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(scan.total(), whole.total());
        assert_eq!(scan.node(ROOT).files, 4);
        assert_eq!(scan.node(ROOT).by_category, whole.node(ROOT).by_category);
        assert_eq!(scan.extensions, whole.extensions);
        let names = |scan: &Scan, nodes: &[u32]| -> Vec<String> {
            nodes
                .iter()
                .map(|&node| scan.node(node).name.to_string())
                .collect()
        };
        assert_eq!(
            names(&scan, &scan.node(ROOT).children),
            ["media", "src", "notes.txt"]
        );
        assert_eq!(names(&scan, &scan.largest), names(&whole, &whole.largest));
        let clip = scan.find(&dir.join("media/clips/holiday.mp4")).unwrap();
        assert_eq!(scan.path_of(clip), dir.join("media/clips/holiday.mp4"));
        assert_eq!(scan.node(scan.find(&dir.join("media")).unwrap()).size, 5700);
    }

    #[test]
    fn many_changes_at_once_match_a_new_scan() {
        let dir = fixture("batch");
        let mut scan = scan(&dir, &Progress::default()).unwrap();
        let film = dir.join("media/clips/holiday.mp4");
        fs::write(&film, vec![0u8; 9000]).unwrap();
        fs::remove_file(dir.join("notes.txt")).unwrap();
        fs::create_dir_all(dir.join("docs/old")).unwrap();
        fs::write(dir.join("docs/old/plan.pdf"), vec![0u8; 800]).unwrap();

        let gone = [
            scan.find(&film).unwrap(),
            scan.find(&dir.join("notes.txt")).unwrap(),
        ];
        let clips = scan.find(&dir.join("media/clips")).unwrap();
        let measured = |path: PathBuf| scan_any(&path, &Progress::default()).unwrap();
        let added = vec![
            (clips, measured(film.clone())),
            (ROOT, measured(dir.join("docs"))),
        ];
        let other = scan.find(&dir.join("src/main.rs")).unwrap();
        let resized = [Resized {
            node: other,
            size: 7000,
            allocated: 8192,
            modified: None,
        }];
        fs::write(dir.join("src/main.rs"), vec![0u8; 7000]).unwrap();
        scan.change(&gone, &resized, added);
        let whole = super::scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(scan.total(), whole.total());
        assert_eq!(scan.node(ROOT).files, whole.node(ROOT).files);
        assert_eq!(scan.node(ROOT).by_category, whole.node(ROOT).by_category);
        assert_eq!(scan.extensions, whole.extensions);
        let names = |scan: &Scan, nodes: &[u32]| -> Vec<String> {
            nodes
                .iter()
                .map(|&node| scan.node(node).name.to_string())
                .collect()
        };
        assert_eq!(
            names(&scan, &scan.node(ROOT).children),
            ["media", "src", "docs"]
        );
        assert_eq!(scan.node(other).size, 7000);
        assert_eq!(names(&scan, &scan.largest), names(&whole, &whole.largest));
        assert_eq!(scan.node(scan.find(&film).unwrap()).size, 9000);
    }

    #[test]
    fn many_files_changed_at_once_match_a_new_scan() {
        let dir = fixture("many");
        let count = 40;
        for file in 0..count {
            fs::write(dir.join(format!("src/old{file}.rs")), vec![0u8; 10 + file]).unwrap();
            fs::write(
                dir.join(format!("src/keep{file}.rs")),
                vec![0u8; 500 + file],
            )
            .unwrap();
        }
        let mut scan = scan(&dir, &Progress::default()).unwrap();

        let (mut gone, mut resized, mut added) = (Vec::new(), Vec::new(), Vec::new());
        let src = scan.find(&dir.join("src")).unwrap();
        for file in 0..count {
            let old = dir.join(format!("src/old{file}.rs"));
            gone.push(scan.find(&old).unwrap());
            fs::remove_file(old).unwrap();

            let keep = dir.join(format!("src/keep{file}.rs"));
            fs::write(&keep, vec![0u8; 9000 - file * 7]).unwrap();
            let now = scan_any(&keep, &Progress::default()).unwrap();
            resized.push(Resized {
                node: scan.find(&keep).unwrap(),
                size: now.total(),
                allocated: now.node(ROOT).allocated,
                modified: now.node(ROOT).modified,
            });

            let new = dir.join(format!("src/new{file}.txt"));
            fs::write(&new, vec![0u8; 3000 + file]).unwrap();
            added.push((src, scan_any(&new, &Progress::default()).unwrap()));
        }
        scan.change(&gone, &resized, added);
        let whole = super::scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(scan.total(), whole.total());
        assert_eq!(scan.node(ROOT).allocated, whole.node(ROOT).allocated);
        assert_eq!(scan.node(ROOT).files, whole.node(ROOT).files);
        assert_eq!(scan.extensions, whole.extensions);
        let names = |scan: &Scan, nodes: &[u32]| -> Vec<String> {
            nodes
                .iter()
                .map(|&node| scan.node(node).name.to_string())
                .collect()
        };
        let sizes = |scan: &Scan| -> Vec<u64> {
            scan.largest
                .iter()
                .map(|&file| scan.node(file).size)
                .collect()
        };
        assert_eq!(sizes(&scan), sizes(&whole));
        let src = scan.find(&dir.join("src")).unwrap();
        let fresh = whole.find(&dir.join("src")).unwrap();
        assert_eq!(
            names(&scan, &scan.node(src).children),
            names(&whole, &whole.node(fresh).children)
        );
    }

    #[test]
    fn a_hard_link_is_counted_once() {
        let dir = fixture("links");
        if fs::hard_link(
            dir.join("media/clips/holiday.mp4"),
            dir.join("src/same-film.mp4"),
        )
        .is_err()
        {
            fs::remove_dir_all(&dir).unwrap();
            return;
        }
        let scan = scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(scan.total(), 6040);
        assert_eq!(scan.node(ROOT).files, 5);
        let first = scan.find(&dir.join("media/clips/holiday.mp4")).unwrap();
        let second = scan.find(&dir.join("src/same-film.mp4")).unwrap();
        assert!(!scan.node(first).linked);
        assert_eq!(scan.node(first).size, 5000);
        assert!(scan.node(second).linked);
        assert_eq!(scan.node(second).size, 0);
        assert_eq!(scan.node(second).allocated, 0);
        let src = scan.find(&dir.join("src")).unwrap();
        assert_eq!(scan.node(src).size, 300);

        // Narrowing the scan does not bring the second name's bytes back.
        let films = scan.filtered(&Query::parse(".mp4"), SystemTime::now());
        assert_eq!(films.total(), 5000);
        assert_eq!(films.node(ROOT).files, 2);
    }

    #[test]
    fn a_folder_is_measured_without_a_tree() {
        let dir = fixture("measure");
        // Where hard links cannot be made there is none to count twice.
        let _ = fs::hard_link(
            dir.join("media/clips/holiday.mp4"),
            dir.join("media/same-film.mp4"),
        );
        let whole = measure(&dir, &AtomicBool::new(false));
        let media = measure(&dir.join("media"), &AtomicBool::new(false));
        let stopped = measure(&dir, &AtomicBool::new(true));
        let missing = measure(&dir.join("nowhere"), &AtomicBool::new(false));
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(whole, Some(6040));
        assert_eq!(media, Some(5700));
        assert_eq!(stopped, None);
        assert_eq!(missing, Some(0));
    }

    #[test]
    fn space_on_disk_adds_up() {
        let dir = fixture("allocated");
        let mut scan = scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        let film = scan.find(&dir.join("media/clips/holiday.mp4")).unwrap();
        let on_disk = scan.node(film).allocated;
        assert!(on_disk >= 5000);
        let whole = scan.node(ROOT).allocated;
        let sum: u64 = scan
            .largest
            .iter()
            .map(|&file| scan.node(file).allocated)
            .sum();
        assert_eq!(whole, sum);

        scan.remove(scan.find(&dir.join("media/clips")).unwrap());
        assert_eq!(scan.node(ROOT).allocated, whole - on_disk);
    }

    #[test]
    fn a_running_scan_can_be_read() {
        let dir = fixture("so-far");
        let progress = Progress::default();
        assert!(so_far(&dir, &progress).is_none());

        let top = Slot {
            parent: NO_PARENT,
            position: 0,
        };
        walk(&dir, dir.to_string_lossy().into(), None, top, &progress);
        // A look leaves what was found where it is, for the next one.
        let looks = [so_far(&dir, &progress), so_far(&dir, &progress)];
        let whole = scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        let names = |scan: &Scan, index: u32| -> Vec<String> {
            let children = &scan.node(index).children;
            children
                .iter()
                .map(|&child| scan.node(child).name.to_string())
                .collect()
        };
        for look in looks {
            let look = look.unwrap();
            assert_eq!(look.total(), whole.total());
            assert_eq!(look.node(ROOT).files, 4);
            assert_eq!(names(&look, ROOT), names(&whole, ROOT));
            let media = look.find(&dir.join("media")).unwrap();
            assert_eq!(look.node(media).size, 5700);
            assert_eq!(look.largest.len(), 4);
        }
    }

    #[test]
    fn several_places_make_one_tree() {
        let first = fixture("several-a");
        let second = fixture("several-b");
        fs::write(second.join("extra.iso"), vec![0u8; 9000]).unwrap();
        let progress = Progress::default();
        let scan = scan_several(&[first.clone(), second.clone()], &progress).unwrap();
        fs::remove_dir_all(&first).unwrap();
        fs::remove_dir_all(&second).unwrap();

        assert!(scan.covers_several());
        assert_eq!(scan.total(), 6040 + 6040 + 9000);
        assert_eq!(scan.node(ROOT).files, 9);
        let top = &scan.node(ROOT).children;
        assert_eq!(top.len(), 2);
        assert_eq!(scan.path_of(top[0]), second);
        assert_eq!(scan.node(top[0]).size, 15040);
        assert!(scan.is_place(top[1]) && scan.is_place(ROOT));

        let film = scan.find(&first.join("media/clips/holiday.mp4")).unwrap();
        assert_eq!(scan.node(film).size, 5000);
        assert!(!scan.is_place(film));
        assert_eq!(scan.path_of(film), first.join("media/clips/holiday.mp4"));
        assert!(scan.find(Path::new("Z:\\nowhere")).is_none());

        let films = scan.filtered(&Query::parse(".mp4"), SystemTime::now());
        assert!(films.covers_several());
        assert_eq!(films.total(), 10000);
        assert!(
            films
                .find(&second.join("media/clips/holiday.mp4"))
                .is_some()
        );
    }

    #[test]
    fn a_scan_knows_what_it_measured_before() {
        let dir = fixture("before");
        let before = scan(&dir, &Progress::default()).unwrap();
        fs::write(dir.join("media/clips/holiday.mp4"), vec![0u8; 8000]).unwrap();
        fs::write(dir.join("media/clips/party.mp4"), vec![0u8; 100]).unwrap();
        fs::remove_file(dir.join("src/main.rs")).unwrap();
        fs::remove_file(dir.join("notes.txt")).unwrap();
        fs::create_dir(dir.join("notes.txt")).unwrap();
        let after = scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        let sizes = after.sizes_in(&before);
        let was = |path: &str| sizes[after.find(&dir.join(path)).unwrap() as usize];
        assert_eq!(sizes[ROOT as usize], Some(6040));
        assert_eq!(was("media"), Some(5700));
        assert_eq!(was("media/clips/holiday.mp4"), Some(5000));
        assert_eq!(was("media/clips/party.mp4"), None);
        assert_eq!(was("src"), Some(300));
        // A folder that took the name of a file is not that file.
        assert_eq!(was("notes.txt"), None);
    }

    #[test]
    fn cancelled_scan_returns_nothing() {
        let dir = fixture("cancel");
        let progress = Progress::default();
        progress.cancel.store(true, Ordering::Relaxed);
        assert!(scan(&dir, &progress).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }
}
