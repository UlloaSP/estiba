//! Measuring a drive or folder.
//!
//! This is the folder-by-folder scanner: it walks the tree on every core and
//! works on any file system without special rights. A file with several hard
//! links is counted under the first of its names that the walk meets. Reading the NTFS file
//! table directly is faster and is tracked in ROADMAP.md.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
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
const NO_PARENT: u32 = u32::MAX;

#[derive(Clone)]
pub struct Node {
    pub name: Box<str>,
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
}

/// Shared with the UI while a scan runs.
#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub cancel: AtomicBool,
    pub current: Mutex<String>,
    unreadable: AtomicU64,
}

/// A file as a walk found it, before it has a place in the tree.
pub(crate) struct RawFile {
    pub(crate) name: Box<str>,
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
    pub(crate) name: Box<str>,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) files: Vec<RawFile>,
    pub(crate) dirs: Vec<RawDir>,
}

fn walk(path: &Path, name: Box<str>, modified: Option<SystemTime>, progress: &Progress) -> RawDir {
    let mut dir = RawDir {
        name,
        modified,
        files: Vec::new(),
        dirs: Vec::new(),
    };
    if progress.cancel.load(Ordering::Relaxed) {
        return dir;
    }
    if let Ok(mut current) = progress.current.try_lock() {
        current.clear();
        current.push_str(&path.to_string_lossy());
    }

    let mut subdirs = Vec::new();
    let mut bytes = 0u64;
    let listed = listing::list(path, |item| {
        if item.is_dir {
            subdirs.push((path.join(&*item.name), item.name, item.modified));
        } else {
            bytes += item.size;
            dir.files.push(RawFile {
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
        .fetch_add(dir.files.len() as u64, Ordering::Relaxed);
    progress.bytes.fetch_add(bytes, Ordering::Relaxed);
    dir.dirs = subdirs
        .into_par_iter()
        .map(|(path, name, modified)| walk(&path, name, modified, progress))
        .collect();
    dir
}

#[derive(Default)]
struct Totals {
    extensions: HashMap<Box<str>, (u64, u64)>,
    files: Vec<u32>,
    /// The files met so far, by the number Windows gives them.
    seen: HashSet<u64>,
}

/// Lower case, without the dot. Empty when the name has none.
pub fn extension_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 12 => ext.to_ascii_lowercase(),
        _ => String::new(),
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

    let mut children = Vec::with_capacity(raw.files.len() + raw.dirs.len());
    let mut by_category = [0u64; CATEGORY_COUNT];
    let mut size = 0u64;
    let mut allocated = 0u64;
    let mut files = 0u64;

    for mut file in raw.files {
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

        let stat = totals
            .extensions
            .entry(extension_of(&file.name).into())
            .or_default();
        stat.0 += file.size;
        stat.1 += 1;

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

/// Returns `None` when the scan was cancelled.
pub fn scan(root: &Path, progress: &Progress) -> Option<Scan> {
    let started = Instant::now();
    let modified = fs::metadata(root).and_then(|meta| meta.modified()).ok();
    let raw = walk(root, root.to_string_lossy().into(), modified, progress);
    if progress.cancel.load(Ordering::Relaxed) {
        return None;
    }
    let files = progress.files.load(Ordering::Relaxed) as usize;
    let mut scan = assemble(root.to_path_buf(), raw, files);
    scan.elapsed = started.elapsed();
    scan.unreadable = progress.unreadable.load(Ordering::Relaxed);
    Some(scan)
}

/// Turns what a walk found into the tree the views read.
pub(crate) fn assemble(root: PathBuf, raw: RawDir, files: usize) -> Scan {
    let mut nodes = Vec::with_capacity(files + 1024);
    let mut totals = Totals::default();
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

    pub fn find(&self, path: &Path) -> Option<u32> {
        let rest = path.strip_prefix(&self.root).ok()?;
        let mut current = ROOT;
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
        let mut folders: HashMap<&Path, Option<HashMap<String, u32>>> = HashMap::new();
        paths
            .into_iter()
            .filter_map(|path| {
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

    /// The same scan with only the files that pass `query`, and the folders
    /// that still hold something. Node numbers are not the same as here.
    pub fn filtered(&self, query: &Query, now: SystemTime) -> Scan {
        let root = self.node(ROOT);
        let raw = self
            .matching(ROOT, query, now, 0)
            .unwrap_or_else(|| RawDir {
                name: root.name.clone(),
                modified: root.modified,
                files: Vec::new(),
                dirs: Vec::new(),
            });
        let mut scan = assemble(self.root.clone(), raw, 0);
        scan.finished = self.finished;
        scan.elapsed = self.elapsed;
        scan.unreadable = self.unreadable;
        scan
    }

    fn matching(&self, index: u32, query: &Query, now: SystemTime, words: u32) -> Option<RawDir> {
        let node = self.node(index);
        // The scanned folder's own name is a whole path, and not a place to
        // look for words.
        let words = if index == ROOT {
            0
        } else {
            words | query.words_in(&node.name)
        };
        let mut dir = RawDir {
            name: node.name.clone(),
            modified: node.modified,
            files: Vec::new(),
            dirs: Vec::new(),
        };
        for &child in &node.children {
            let info = self.node(child);
            if info.is_dir {
                dir.dirs.extend(self.matching(child, query, now, words));
            } else if query.accepts(&info.name, info.size, info.modified, now, words) {
                dir.files.push(RawFile {
                    name: info.name.clone(),
                    size: info.size,
                    allocated: info.allocated,
                    modified: info.modified,
                    id: 0,
                    linked: info.linked,
                });
            }
        }
        (index == ROOT || !dir.files.is_empty() || !dir.dirs.is_empty()).then_some(dir)
    }

    /// Adds a tree that was measured on its own as a child of `parent`, under
    /// the name it has on disk. The opposite of [`Scan::remove`]: a file that
    /// was copied, moved or renamed shows up without a new scan.
    pub fn graft(&mut self, parent: u32, other: Scan) {
        let Some(name) = other.root.file_name() else {
            return;
        };
        let offset = self.nodes.len() as u32;
        let size = other.total();
        let allocated = other.node(ROOT).allocated;
        let files = other.node(ROOT).files;
        let mut by_category = [0u64; CATEGORY_COUNT];
        match &other.node(ROOT).by_category {
            Some(categories) => by_category = **categories,
            None => by_category[other.node(ROOT).category as usize] = size,
        }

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

        for added in other.extensions {
            match self
                .extensions
                .iter_mut()
                .find(|stat| stat.extension == added.extension)
            {
                Some(stat) => {
                    stat.bytes += added.bytes;
                    stat.files += added.files;
                }
                None => self.extensions.push(added),
            }
        }
        self.extensions.sort_by(|a, b| {
            b.bytes
                .cmp(&a.bytes)
                .then_with(|| a.extension.cmp(&b.extension))
        });

        self.largest
            .extend(other.largest.into_iter().map(|file| file + offset));
        let mut largest = std::mem::take(&mut self.largest);
        largest.par_sort_unstable_by_key(|&file| (Reverse(self.nodes[file as usize].size), file));
        self.largest = largest;

        self.nodes[parent as usize].children.push(offset);
        let mut current = Some(parent);
        while let Some(ancestor) = current {
            let node = &mut self.nodes[ancestor as usize];
            node.size += size;
            node.allocated += allocated;
            node.files += files;
            if let Some(categories) = &mut node.by_category {
                for (sum, bytes) in categories.iter_mut().zip(by_category) {
                    *sum += bytes;
                }
                node.category = dominant(categories);
            }
            let mut children = std::mem::take(&mut self.nodes[ancestor as usize].children);
            children.sort_by_key(|&child| Reverse(self.nodes[child as usize].size));
            self.nodes[ancestor as usize].children = children;
            current = self.parent_of(ancestor);
        }
    }

    /// Takes a deleted file or folder out of the totals. The root stays.
    pub fn remove(&mut self, index: u32) {
        let Some(parent) = self.parent_of(index) else {
            return;
        };
        let size = self.node(index).size;
        let allocated = self.node(index).allocated;
        let files = self.node(index).files;
        let mut by_category = [0u64; CATEGORY_COUNT];
        match &self.node(index).by_category {
            Some(categories) => by_category = **categories,
            None => by_category[self.node(index).category as usize] = size,
        }

        let mut extensions: HashMap<Box<str>, (u64, u64)> = HashMap::new();
        let mut gone: HashSet<u32> = HashSet::new();
        let mut pending = vec![index];
        while let Some(current) = pending.pop() {
            let node = self.node(current);
            if node.is_dir {
                pending.extend_from_slice(&node.children);
            } else {
                gone.insert(current);
                let stat = extensions
                    .entry(extension_of(&node.name).into())
                    .or_default();
                stat.0 += node.size;
                stat.1 += 1;
            }
        }
        for stat in &mut self.extensions {
            if let Some(&(bytes, count)) = extensions.get(&stat.extension) {
                stat.bytes = stat.bytes.saturating_sub(bytes);
                stat.files = stat.files.saturating_sub(count);
            }
        }
        self.extensions.retain(|stat| stat.files > 0);
        self.extensions.sort_by(|a, b| {
            b.bytes
                .cmp(&a.bytes)
                .then_with(|| a.extension.cmp(&b.extension))
        });

        self.largest.retain(|file| !gone.contains(file));

        self.nodes[parent as usize]
            .children
            .retain(|&child| child != index);
        // Cut loose, so that nothing takes it for part of the scan any more.
        self.nodes[index as usize].parent = NO_PARENT;
        let mut current = Some(parent);
        while let Some(ancestor) = current {
            let node = &mut self.nodes[ancestor as usize];
            node.size = node.size.saturating_sub(size);
            node.allocated = node.allocated.saturating_sub(allocated);
            node.files = node.files.saturating_sub(files);
            if let Some(categories) = &mut node.by_category {
                for (sum, bytes) in categories.iter_mut().zip(by_category) {
                    *sum = sum.saturating_sub(bytes);
                }
                node.category = dominant(categories);
            }
            let children = std::mem::take(&mut self.nodes[ancestor as usize].children);
            let mut children = children;
            children.sort_by_key(|&child| Reverse(self.nodes[child as usize].size));
            self.nodes[ancestor as usize].children = children;
            current = self.parent_of(ancestor);
        }
    }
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
    fn cancelled_scan_returns_nothing() {
        let dir = fixture("cancel");
        let progress = Progress::default();
        progress.cancel.store(true, Ordering::Relaxed);
        assert!(scan(&dir, &progress).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }
}
