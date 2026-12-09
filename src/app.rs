//! Application state and everything that changes it. Drawing lives in the
//! `view_*` modules.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::{Duration, SystemTime},
};

use gpui::{
    AppContext as _, Context, FocusHandle, KeyDownEvent, ScrollStrategy, SharedString,
    UniformListScrollHandle, Window,
};

use crate::{
    files::{self, Bookmark, Drive, Entry},
    scan::{self, Progress, Scan},
    theme::Category,
    treemap::{self, Tile},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Browse,
    Disk,
    Deletion,
}

pub enum Preview {
    Empty,
    Folder {
        entries: Rc<Vec<Entry>>,
        error: Option<SharedString>,
    },
    Image,
    Text {
        lines: Rc<Vec<SharedString>>,
        truncated: bool,
    },
    Other,
}

pub struct Tab {
    pub dir: PathBuf,
    pub entries: Rc<Vec<Entry>>,
    /// Indices into `entries` that pass the filter and the hidden-files rule.
    pub view: Vec<usize>,
    /// Size of each entry in `entries`. Folders have one only after a scan.
    pub sizes: Vec<Option<u64>>,
    pub folder_total: u64,
    pub cursor: usize,
    pub selected: HashSet<PathBuf>,
    pub parent: Rc<Vec<Entry>>,
    pub parent_cursor: Option<usize>,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
    pub filter: String,
    pub error: Option<SharedString>,
    pub preview: Preview,
    pub scroll: UniformListScrollHandle,
    pub parent_scroll: UniformListScrollHandle,
    /// Where the cursor was the last time each folder was open.
    places: HashMap<PathBuf, PathBuf>,
}

impl Tab {
    fn new(dir: PathBuf) -> Self {
        Tab {
            dir,
            entries: Rc::new(Vec::new()),
            view: Vec::new(),
            sizes: Vec::new(),
            folder_total: 0,
            cursor: 0,
            selected: HashSet::new(),
            parent: Rc::new(Vec::new()),
            parent_cursor: None,
            back: Vec::new(),
            forward: Vec::new(),
            filter: String::new(),
            error: None,
            preview: Preview::Empty,
            scroll: UniformListScrollHandle::new(),
            parent_scroll: UniformListScrollHandle::new(),
            places: HashMap::new(),
        }
    }

    pub fn title(&self) -> String {
        match self.dir.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => self
                .dir
                .to_string_lossy()
                .trim_end_matches('\\')
                .to_string(),
        }
    }

    pub fn current(&self) -> Option<&Entry> {
        self.view
            .get(self.cursor)
            .and_then(|&index| self.entries.get(index))
    }

    fn apply_filter(&mut self, show_hidden: bool) {
        let needle = self.filter.to_lowercase();
        self.view = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| show_hidden || !entry.hidden)
            .filter(|(_, entry)| needle.is_empty() || entry.name.to_lowercase().contains(&needle))
            .map(|(index, _)| index)
            .collect();
        self.cursor = self.cursor.min(self.view.len().saturating_sub(1));
    }
}

pub struct Mark {
    pub path: PathBuf,
    pub name: SharedString,
    pub is_dir: bool,
    /// `None` while a folder is still being measured.
    pub size: Option<u64>,
    pub files: u64,
    pub modified: Option<SystemTime>,
    /// Unticked items stay on the list but are not deleted.
    pub keep: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    Filter,
    Path,
}

pub struct Input {
    pub kind: InputKind,
    pub text: String,
}

/// The "delete permanently" dialog. Cancel has the focus when it opens.
pub struct Confirm {
    pub paths: Vec<PathBuf>,
    pub total: u64,
    pub on_delete_button: bool,
}

pub struct Scanning {
    pub root: PathBuf,
    pub progress: Arc<Progress>,
    /// Bytes in use on the volume, when the scan covers a whole drive.
    pub expected: Option<u64>,
}

#[derive(Default)]
pub struct TileCache {
    pub key: (u32, u32, u64),
    pub tiles: Rc<Vec<Tile>>,
    pub origin: (f32, f32),
}

pub struct Estiba {
    pub focus: FocusHandle,
    pub mode: Mode,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub drives: Vec<Drive>,
    pub bookmarks: Vec<Bookmark>,
    pub show_hidden: bool,
    pub input: Option<Input>,
    pub notice: Option<SharedString>,

    pub marks: Vec<Mark>,
    pub marked_paths: HashSet<PathBuf>,
    pub deletion_cursor: usize,
    pub deletion_scroll: UniformListScrollHandle,
    pub confirm: Option<Confirm>,
    pub deleting: bool,

    pub scan: Option<Rc<Scan>>,
    /// Changes whenever the scan does, so cached layouts know to rebuild.
    pub scan_generation: u64,
    pub scan_free: u64,
    /// Whether the treemap gives free space a block of its own.
    pub show_free: bool,
    pub scanning: Option<Scanning>,
    pub expanded: HashSet<u32>,
    /// Visible tree rows: node and depth.
    pub rows: Vec<(u32, u16)>,
    pub disk_cursor: usize,
    pub tree_scroll: UniformListScrollHandle,
    pub tiles: Rc<RefCell<TileCache>>,
    pub hover_node: Option<u32>,
    pub marked_nodes: Rc<HashSet<u32>>,
}

const TEXT_PREVIEW_BYTES: usize = 96 * 1024;
const TEXT_PREVIEW_LINES: usize = 400;

impl Estiba {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut app = Estiba {
            focus: cx.focus_handle(),
            mode: Mode::Browse,
            tabs: vec![Tab::new(start_dir())],
            active: 0,
            drives: files::drives(),
            bookmarks: files::bookmarks(),
            show_hidden: false,
            input: None,
            notice: None,
            marks: Vec::new(),
            marked_paths: HashSet::new(),
            deletion_cursor: 0,
            deletion_scroll: UniformListScrollHandle::new(),
            confirm: None,
            deleting: false,
            scan: None,
            scan_generation: 0,
            scan_free: 0,
            show_free: false,
            scanning: None,
            expanded: HashSet::new(),
            rows: Vec::new(),
            disk_cursor: 0,
            tree_scroll: UniformListScrollHandle::new(),
            tiles: Rc::new(RefCell::new(TileCache::default())),
            hover_node: None,
            marked_nodes: Rc::new(HashSet::new()),
        };
        app.reload_tab(None);
        app
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    // ---- Browsing ----------------------------------------------------------

    /// Re-reads the active tab's folder. `select` puts the cursor on that path.
    pub fn reload_tab(&mut self, select: Option<PathBuf>) {
        let show_hidden = self.show_hidden;
        let scan = self.scan.clone();
        let tab = &mut self.tabs[self.active];
        let wanted = select
            .or_else(|| tab.current().map(|entry| entry.path.clone()))
            .or_else(|| tab.places.get(&tab.dir).cloned());

        match files::read_dir(&tab.dir) {
            Ok(entries) => {
                tab.entries = Rc::new(entries);
                tab.error = None;
            }
            Err(error) => {
                tab.entries = Rc::new(Vec::new());
                tab.error = Some(read_error(&error).into());
            }
        }
        tab.selected
            .retain(|path| tab.entries.iter().any(|entry| &entry.path == path));
        tab.apply_filter(show_hidden);
        if let Some(wanted) = wanted
            && let Some(position) = tab
                .view
                .iter()
                .position(|&index| tab.entries[index].path == wanted)
        {
            tab.cursor = position;
        }

        match tab.dir.parent() {
            Some(parent) => {
                let entries = files::read_dir(parent).unwrap_or_default();
                let visible: Vec<Entry> = entries
                    .into_iter()
                    .filter(|entry| show_hidden || !entry.hidden || entry.path == tab.dir)
                    .collect();
                tab.parent_cursor = visible.iter().position(|entry| entry.path == tab.dir);
                tab.parent = Rc::new(visible);
            }
            None => {
                tab.parent = Rc::new(Vec::new());
                tab.parent_cursor = None;
            }
        }

        Self::fill_sizes(tab, scan.as_deref());
        tab.scroll.scroll_to_item(tab.cursor, ScrollStrategy::Top);
        if let Some(cursor) = tab.parent_cursor {
            tab.parent_scroll
                .scroll_to_item(cursor, ScrollStrategy::Center);
        }
        self.refresh_preview();
    }

    fn fill_sizes(tab: &mut Tab, scan: Option<&Scan>) {
        let folder = scan.and_then(|scan| scan.find(&tab.dir).map(|node| (scan, node)));
        let known: HashMap<String, u64> = match folder {
            Some((scan, node)) => scan
                .node(node)
                .children
                .iter()
                .map(|&child| scan.node(child))
                .filter(|child| child.is_dir)
                .map(|child| (child.name.to_lowercase(), child.size))
                .collect(),
            None => HashMap::new(),
        };
        tab.sizes = tab
            .entries
            .iter()
            .map(|entry| {
                if entry.is_dir {
                    known.get(&entry.name.to_lowercase()).copied()
                } else {
                    Some(entry.size)
                }
            })
            .collect();
        tab.folder_total = tab.sizes.iter().flatten().sum();
    }

    fn refresh_sizes(&mut self) {
        let scan = self.scan.clone();
        for tab in &mut self.tabs {
            Self::fill_sizes(tab, scan.as_deref());
        }
    }

    pub fn refresh_preview(&mut self) {
        let tab = &mut self.tabs[self.active];
        let show_hidden = self.show_hidden;
        tab.preview = match tab.current() {
            None => Preview::Empty,
            Some(entry) if entry.is_dir => match files::read_dir(&entry.path) {
                Ok(entries) => Preview::Folder {
                    entries: Rc::new(
                        entries
                            .into_iter()
                            .filter(|entry| show_hidden || !entry.hidden)
                            .collect(),
                    ),
                    error: None,
                },
                Err(error) => Preview::Folder {
                    entries: Rc::new(Vec::new()),
                    error: Some(read_error(&error).into()),
                },
            },
            Some(entry) if is_previewable_image(&entry.name) => Preview::Image,
            Some(entry) => match entry.category {
                Category::Video | Category::Audio | Category::Archives | Category::Apps => {
                    Preview::Other
                }
                _ => read_text_preview(&entry.path).unwrap_or(Preview::Other),
            },
        };
    }

    pub fn navigate(&mut self, dir: PathBuf, select: Option<PathBuf>) {
        if !dir.is_dir() {
            self.notice =
                Some(format!("{} is not a folder that can be opened.", dir.display()).into());
            return;
        }
        let tab = &mut self.tabs[self.active];
        if dir != tab.dir {
            if let Some(path) = tab.current().map(|entry| entry.path.clone()) {
                tab.places.insert(tab.dir.clone(), path);
            }
            let previous = std::mem::replace(&mut tab.dir, dir);
            tab.back.push(previous);
            tab.forward.clear();
            tab.filter.clear();
            tab.selected.clear();
            tab.cursor = 0;
            tab.entries = Rc::new(Vec::new());
            tab.view.clear();
        }
        self.notice = None;
        self.reload_tab(select);
    }

    pub fn go_back(&mut self) {
        let tab = &mut self.tabs[self.active];
        let Some(previous) = tab.back.pop() else {
            return;
        };
        let here = std::mem::replace(&mut tab.dir, previous);
        tab.forward.push(here.clone());
        self.after_history_move(here);
    }

    pub fn go_forward(&mut self) {
        let tab = &mut self.tabs[self.active];
        let Some(next) = tab.forward.pop() else {
            return;
        };
        let here = std::mem::replace(&mut tab.dir, next);
        tab.back.push(here.clone());
        self.after_history_move(here);
    }

    fn after_history_move(&mut self, came_from: PathBuf) {
        let tab = &mut self.tabs[self.active];
        tab.filter.clear();
        tab.selected.clear();
        tab.cursor = 0;
        tab.entries = Rc::new(Vec::new());
        tab.view.clear();
        self.reload_tab(Some(came_from));
    }

    pub fn go_parent(&mut self) {
        let dir = self.tab().dir.clone();
        if let Some(parent) = dir.parent() {
            self.navigate(parent.to_path_buf(), Some(dir));
        }
    }

    pub fn open_current(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.tab().current().cloned() else {
            return;
        };
        if entry.is_dir {
            self.navigate(entry.path, None);
        } else {
            cx.open_with_system(&entry.path);
        }
    }

    pub fn set_cursor(&mut self, position: usize) {
        let tab = &mut self.tabs[self.active];
        if tab.view.is_empty() {
            return;
        }
        let position = position.min(tab.view.len() - 1);
        if position != tab.cursor {
            tab.cursor = position;
            tab.scroll.scroll_to_item(position, ScrollStrategy::Top);
            self.refresh_preview();
        }
    }

    fn move_cursor(&mut self, delta: isize) {
        let cursor = self.tab().cursor as isize;
        self.set_cursor((cursor + delta).max(0) as usize);
    }

    fn toggle_selected(&mut self, position: usize) {
        let tab = &mut self.tabs[self.active];
        let Some(path) = tab
            .view
            .get(position)
            .map(|&index| tab.entries[index].path.clone())
        else {
            return;
        };
        if !tab.selected.remove(&path) {
            tab.selected.insert(path);
        }
    }

    /// The selection, or the item under the cursor when nothing is selected.
    fn targets(&self) -> Vec<Entry> {
        let tab = self.tab();
        if tab.selected.is_empty() {
            tab.current().cloned().into_iter().collect()
        } else {
            tab.entries
                .iter()
                .filter(|entry| tab.selected.contains(&entry.path))
                .cloned()
                .collect()
        }
    }

    pub fn new_tab(&mut self) {
        let dir = self.tab().dir.clone();
        self.tabs.insert(self.active + 1, Tab::new(dir));
        self.active += 1;
        self.reload_tab(None);
    }

    pub fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.tabs.len() == 1 {
            cx.quit();
            return;
        }
        self.tabs.remove(index);
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
    }

    pub fn select_tab(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
            self.reload_tab(None);
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.input = None;
        if mode == Mode::Browse {
            self.reload_tab(None);
        }
    }

    pub fn refresh_drives(&mut self) {
        self.drives = files::drives();
    }

    // ---- Marking and deleting ---------------------------------------------

    pub fn marked_total(&self) -> u64 {
        self.marks
            .iter()
            .filter(|mark| mark.keep)
            .filter_map(|mark| mark.size)
            .sum()
    }

    pub fn is_marked(&self, path: &Path) -> bool {
        self.marked_paths.contains(path)
    }

    pub fn rebuild_mark_index(&mut self) {
        self.marks
            .sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
        self.marked_paths = self.marks.iter().map(|mark| mark.path.clone()).collect();
        let nodes = match &self.scan {
            Some(scan) => self
                .marks
                .iter()
                .filter_map(|mark| scan.find(&mark.path))
                .collect(),
            None => HashSet::new(),
        };
        self.marked_nodes = Rc::new(nodes);
        self.deletion_cursor = self.deletion_cursor.min(self.marks.len().saturating_sub(1));
    }

    /// Marks or unmarks. A folder absorbs marks inside it, and marking
    /// something inside a marked folder does nothing.
    pub fn toggle_marks(&mut self, entries: Vec<Entry>, cx: &mut Context<Self>) {
        for entry in entries {
            if let Some(position) = self.marks.iter().position(|mark| mark.path == entry.path) {
                self.marks.remove(position);
                continue;
            }
            if self
                .marks
                .iter()
                .any(|mark| mark.is_dir && entry.path.starts_with(&mark.path))
            {
                continue;
            }
            self.marks
                .retain(|mark| !mark.path.starts_with(&entry.path));

            let scanned = self
                .scan
                .as_ref()
                .and_then(|scan| scan.find(&entry.path).map(|node| scan.node(node)))
                .map(|node| (node.size, node.files));
            let (size, files) = match (entry.is_dir, scanned) {
                (false, _) => (Some(entry.size), 1),
                (true, Some((size, files))) => (Some(size), files),
                (true, None) => (None, 0),
            };
            if size.is_none() {
                self.measure_mark(entry.path.clone(), cx);
            }
            self.marks.push(Mark {
                path: entry.path,
                name: entry.name,
                is_dir: entry.is_dir,
                size,
                files,
                modified: entry.modified,
                keep: true,
            });
        }
        self.rebuild_mark_index();
    }

    fn measure_mark(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let target = path.clone();
            let measured = cx
                .background_spawn(async move {
                    scan::scan(&target, &Progress::default())
                        .map(|scan| (scan.total(), scan.node(scan::ROOT).files))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some((size, files)) = measured
                    && let Some(mark) = this.marks.iter_mut().find(|mark| mark.path == path)
                {
                    mark.size = Some(size);
                    mark.files = files;
                    this.rebuild_mark_index();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn kept_marks(&self) -> Vec<PathBuf> {
        self.marks
            .iter()
            .filter(|mark| mark.keep)
            .map(|mark| mark.path.clone())
            .collect()
    }

    pub fn ask_permanent_delete(&mut self, paths: Vec<PathBuf>, total: u64) {
        if !paths.is_empty() && !self.deleting {
            self.confirm = Some(Confirm {
                paths,
                total,
                on_delete_button: false,
            });
        }
    }

    pub fn ask_permanent_delete_of_list(&mut self) {
        self.ask_permanent_delete(self.kept_marks(), self.marked_total());
    }

    pub fn recycle_list(&mut self, cx: &mut Context<Self>) {
        self.delete(self.kept_marks(), false, cx);
    }

    /// Deletes in the background, then brings every view up to date.
    pub fn delete(&mut self, paths: Vec<PathBuf>, permanently: bool, cx: &mut Context<Self>) {
        if paths.is_empty() || self.deleting {
            return;
        }
        self.confirm = None;
        self.deleting = true;
        self.notice = Some(if permanently {
            "Deleting…".into()
        } else {
            "Moving to the Recycle Bin…".into()
        });
        cx.spawn(async move |this, cx| {
            let targets = paths.clone();
            let failures = cx
                .background_spawn(async move { delete_paths(&targets, permanently) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.finish_delete(paths, failures, permanently);
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_delete(
        &mut self,
        paths: Vec<PathBuf>,
        failures: Vec<(PathBuf, String)>,
        permanently: bool,
    ) {
        self.deleting = false;
        let gone: Vec<PathBuf> = paths.into_iter().filter(|path| !path.exists()).collect();
        let mut freed = 0;

        if let Some(scan) = &mut self.scan {
            let scan = Rc::make_mut(scan);
            for path in &gone {
                if let Some(node) = scan.find(path) {
                    freed += scan.node(node).size;
                    scan.remove(node);
                }
            }
            self.scan_generation += 1;
        }
        for path in &gone {
            if let Some(mark) = self.marks.iter().find(|mark| &mark.path == path)
                && self.scan.is_none()
            {
                freed += mark.size.unwrap_or(0);
            }
        }
        self.marks
            .retain(|mark| !gone.iter().any(|path| mark.path.starts_with(path)));
        self.rebuild_mark_index();
        self.rebuild_rows();
        self.refresh_drives();
        if let Some(scan) = &self.scan {
            self.scan_free = files::disk_space(&scan.root).map_or(0, |(free, _)| free);
        }
        for index in 0..self.tabs.len() {
            let active = std::mem::replace(&mut self.active, index);
            while !self.tabs[index].dir.is_dir() {
                let Some(parent) = self.tabs[index].dir.parent().map(Path::to_path_buf) else {
                    break;
                };
                self.tabs[index].dir = parent;
            }
            self.reload_tab(None);
            self.active = active;
        }

        self.notice = Some(match failures.first() {
            Some((path, reason)) if failures.len() == 1 => {
                format!("Could not delete {}: {reason}", path.display()).into()
            }
            Some((_, reason)) => format!(
                "{} items could not be deleted. First problem: {reason}",
                failures.len()
            )
            .into(),
            None => {
                let what = files::plural(gone.len() as u64, "item", "items");
                let amount = if freed > 0 {
                    format!(", {}", files::format_size(freed))
                } else {
                    String::new()
                };
                if permanently {
                    format!("Deleted {what}{amount}.").into()
                } else {
                    format!("Moved {what}{amount} to the Recycle Bin.").into()
                }
            }
        });
    }

    // ---- Disk usage --------------------------------------------------------

    pub fn start_scan(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if let Some(running) = &self.scanning {
            running.progress.cancel.store(true, Ordering::Relaxed);
        }
        let progress = Arc::new(Progress::default());
        let is_drive_root = root.parent().is_none();
        let expected = files::disk_space(&root)
            .filter(|_| is_drive_root)
            .map(|(free, total)| total.saturating_sub(free));
        self.scanning = Some(Scanning {
            root: root.clone(),
            progress: progress.clone(),
            expected,
        });
        self.mode = Mode::Disk;
        self.notice = None;

        let ticker = progress.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let running = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.scanning
                            .as_ref()
                            .is_some_and(|scanning| Arc::ptr_eq(&scanning.progress, &ticker))
                    })
                    .unwrap_or(false);
                if !running {
                    break;
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let worker = progress.clone();
            let target = root.clone();
            let result = cx
                .background_spawn(async move { scan::scan(&target, &worker) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let current = this
                    .scanning
                    .as_ref()
                    .is_some_and(|scanning| Arc::ptr_eq(&scanning.progress, &progress));
                if !current {
                    return;
                }
                this.scanning = None;
                if let Some(scan) = result {
                    this.scan_free = if is_drive_root {
                        files::disk_space(&root).map_or(0, |(free, _)| free)
                    } else {
                        0
                    };
                    this.scan = Some(Rc::new(scan));
                    this.scan_generation += 1;
                    this.expanded = HashSet::from([scan::ROOT]);
                    this.disk_cursor = 0;
                    this.hover_node = None;
                    this.rebuild_rows();
                    this.rebuild_mark_index();
                    this.refresh_sizes();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn stop_scan(&mut self) {
        if let Some(scanning) = self.scanning.take() {
            scanning.progress.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn rebuild_rows(&mut self) {
        let selected = self.rows.get(self.disk_cursor).map(|&(node, _)| node);
        self.rows.clear();
        let Some(scan) = self.scan.clone() else {
            return;
        };
        let mut pending = vec![(scan::ROOT, 0u16)];
        while let Some((node, depth)) = pending.pop() {
            self.rows.push((node, depth));
            if self.expanded.contains(&node) {
                let children = &scan.node(node).children;
                pending.extend(children.iter().rev().map(|&child| (child, depth + 1)));
            }
        }
        self.disk_cursor = selected
            .and_then(|node| self.rows.iter().position(|&(row, _)| row == node))
            .unwrap_or(0)
            .min(self.rows.len().saturating_sub(1));
    }

    pub fn disk_node(&self) -> Option<u32> {
        self.rows.get(self.disk_cursor).map(|&(node, _)| node)
    }

    pub fn set_disk_cursor(&mut self, position: usize) {
        if self.rows.is_empty() {
            return;
        }
        self.disk_cursor = position.min(self.rows.len() - 1);
        self.tree_scroll
            .scroll_to_item(self.disk_cursor, ScrollStrategy::Top);
    }

    /// Puts the tree cursor on `node`, opening the folders above it.
    pub fn reveal_node(&mut self, node: u32) {
        let Some(scan) = self.scan.clone() else {
            return;
        };
        let lineage = scan.lineage(node);
        for &ancestor in &lineage[..lineage.len() - 1] {
            self.expanded.insert(ancestor);
        }
        self.rebuild_rows();
        if let Some(position) = self.rows.iter().position(|&(row, _)| row == node) {
            self.disk_cursor = position;
            self.tree_scroll
                .scroll_to_item(position, ScrollStrategy::Center);
        }
    }

    pub fn toggle_expanded(&mut self, node: u32) {
        if !self.expanded.remove(&node) {
            self.expanded.insert(node);
        }
        self.rebuild_rows();
    }

    fn disk_expand(&mut self) {
        let (Some(scan), Some(node)) = (self.scan.clone(), self.disk_node()) else {
            return;
        };
        if !scan.node(node).is_dir || scan.node(node).children.is_empty() {
            return;
        }
        if self.expanded.insert(node) {
            self.rebuild_rows();
        } else {
            self.set_disk_cursor(self.disk_cursor + 1);
        }
    }

    fn disk_collapse(&mut self) {
        let (Some(scan), Some(node)) = (self.scan.clone(), self.disk_node()) else {
            return;
        };
        if self.expanded.remove(&node) {
            self.rebuild_rows();
        } else if let Some(parent) = scan.parent_of(node)
            && let Some(position) = self.rows.iter().position(|&(row, _)| row == parent)
        {
            self.set_disk_cursor(position);
        }
    }

    pub fn show_node_in_browse(&mut self, node: u32) {
        let Some(scan) = self.scan.clone() else {
            return;
        };
        let path = scan.path_of(node);
        self.mode = Mode::Browse;
        match path.parent() {
            Some(parent) if node != scan::ROOT => self.navigate(parent.to_path_buf(), Some(path)),
            _ => self.navigate(path, None),
        }
    }

    fn node_entry(&self, node: u32) -> Option<Entry> {
        let scan = self.scan.as_ref()?;
        if node == scan::ROOT || node == treemap::FREE_SPACE {
            return None;
        }
        let info = scan.node(node);
        Some(Entry {
            name: info.name.to_string().into(),
            path: scan.path_of(node),
            is_dir: info.is_dir,
            size: info.size,
            modified: info.modified,
            hidden: false,
            category: info.category,
        })
    }

    pub fn toggle_node_mark(&mut self, node: u32, cx: &mut Context<Self>) {
        if let Some(entry) = self.node_entry(node) {
            self.toggle_marks(vec![entry], cx);
        }
    }

    // ---- Keyboard ----------------------------------------------------------

    pub fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let key = keystroke.key.as_str();
        let typed = keystroke.key_char.as_deref();
        let modifiers = keystroke.modifiers;
        let plain = !modifiers.control && !modifiers.alt && !modifiers.platform;
        cx.notify();

        if self.confirm.is_some() {
            self.confirm_key(key, cx);
            return;
        }
        if self.input.is_some() {
            self.input_key(key, typed, modifiers.control, plain, cx);
            return;
        }

        if modifiers.control && !modifiers.alt {
            match key {
                "1" => self.set_mode(Mode::Browse),
                "2" => self.set_mode(Mode::Disk),
                "3" => self.set_mode(Mode::Deletion),
                "t" => {
                    self.mode = Mode::Browse;
                    self.new_tab();
                }
                "w" => self.close_tab(self.active, cx),
                "tab" => {
                    let count = self.tabs.len();
                    let next = if modifiers.shift {
                        (self.active + count - 1) % count
                    } else {
                        (self.active + 1) % count
                    };
                    self.select_tab(next);
                }
                "l" => self.edit_path(),
                "h" => {
                    self.show_hidden = !self.show_hidden;
                    self.reload_tab(None);
                }
                "r" => {
                    self.refresh_drives();
                    self.reload_tab(None);
                }
                "a" if self.mode == Mode::Browse => {
                    let tab = &mut self.tabs[self.active];
                    tab.selected = tab
                        .view
                        .iter()
                        .map(|&index| tab.entries[index].path.clone())
                        .collect();
                }
                "q" => cx.quit(),
                _ => {}
            }
            return;
        }
        if modifiers.alt {
            match key {
                "left" => self.go_back(),
                "right" => self.go_forward(),
                "up" => self.go_parent(),
                "d" => self.edit_path(),
                "1" => self.set_mode(Mode::Browse),
                "2" => self.set_mode(Mode::Disk),
                "3" => self.set_mode(Mode::Deletion),
                _ => {}
            }
            return;
        }

        match self.mode {
            Mode::Browse => self.browse_key(key, typed, modifiers.shift, window, cx),
            Mode::Disk => self.disk_key(key, modifiers.shift, cx),
            Mode::Deletion => self.deletion_key(key, modifiers.shift, cx),
        }
    }

    fn browse_key(
        &mut self,
        key: &str,
        typed: Option<&str>,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = (f32::from(window.viewport_size().height) / crate::theme::ROW_H) as isize - 6;
        if typed == Some("/") {
            self.input = Some(Input {
                kind: InputKind::Filter,
                text: self.tab().filter.clone(),
            });
            return;
        }
        match key {
            "down" | "up" if shift => {
                let cursor = self.tab().cursor;
                self.toggle_selected(cursor);
                self.move_cursor(if key == "down" { 1 } else { -1 });
            }
            "down" | "j" => self.move_cursor(1),
            "up" | "k" => self.move_cursor(-1),
            "pagedown" => self.move_cursor(page.max(1)),
            "pageup" => self.move_cursor(-page.max(1)),
            "g" if shift => self.set_cursor(usize::MAX),
            "end" => self.set_cursor(usize::MAX),
            "home" | "g" => self.set_cursor(0),
            "right" | "l" | "enter" => self.open_current(cx),
            "left" | "h" | "backspace" => self.go_parent(),
            "space" => {
                let cursor = self.tab().cursor;
                self.toggle_selected(cursor);
                self.move_cursor(1);
            }
            "m" => {
                let targets = self.targets();
                self.toggle_marks(targets, cx);
                if self.tab().selected.is_empty() {
                    self.move_cursor(1);
                }
                self.tab_mut().selected.clear();
            }
            "delete" => {
                let targets = self.targets();
                let total = targets.iter().map(|entry| entry.size).sum();
                let paths: Vec<PathBuf> = targets.into_iter().map(|entry| entry.path).collect();
                if shift {
                    self.ask_permanent_delete(paths, total);
                } else {
                    self.delete(paths, false, cx);
                }
            }
            "f5" => {
                self.refresh_drives();
                self.reload_tab(None);
            }
            "escape" => {
                let show_hidden = self.show_hidden;
                let tab = self.tab_mut();
                tab.selected.clear();
                if !tab.filter.is_empty() {
                    tab.filter.clear();
                    tab.apply_filter(show_hidden);
                    self.refresh_preview();
                }
                self.notice = None;
            }
            _ => {}
        }
    }

    fn disk_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        if key == "escape" && self.scanning.is_some() {
            self.stop_scan();
            return;
        }
        match key {
            "down" | "j" => self.set_disk_cursor(self.disk_cursor + 1),
            "up" | "k" => self.set_disk_cursor(self.disk_cursor.saturating_sub(1)),
            "pagedown" => self.set_disk_cursor(self.disk_cursor + 20),
            "pageup" => self.set_disk_cursor(self.disk_cursor.saturating_sub(20)),
            "g" if shift => self.set_disk_cursor(usize::MAX),
            "end" => self.set_disk_cursor(usize::MAX),
            "home" | "g" => self.set_disk_cursor(0),
            "right" | "l" => self.disk_expand(),
            "left" | "h" | "backspace" => self.disk_collapse(),
            "enter" => {
                if let Some(node) = self.disk_node() {
                    self.show_node_in_browse(node);
                }
            }
            "m" | "space" => {
                if let Some(node) = self.disk_node() {
                    self.toggle_node_mark(node, cx);
                    self.set_disk_cursor(self.disk_cursor + 1);
                }
            }
            "delete" => {
                if let Some(entry) = self.disk_node().and_then(|node| self.node_entry(node)) {
                    if shift {
                        self.ask_permanent_delete(vec![entry.path], entry.size);
                    } else {
                        self.delete(vec![entry.path], false, cx);
                    }
                }
            }
            "f5" => {
                if let Some(scan) = &self.scan {
                    let root = scan.root.clone();
                    self.start_scan(root, cx);
                }
            }
            _ => {}
        }
    }

    fn deletion_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        let last = self.marks.len().saturating_sub(1);
        let mut moved = true;
        match key {
            "down" | "j" => self.deletion_cursor = (self.deletion_cursor + 1).min(last),
            "up" | "k" => self.deletion_cursor = self.deletion_cursor.saturating_sub(1),
            "g" if shift => self.deletion_cursor = last,
            "end" => self.deletion_cursor = last,
            "home" | "g" => self.deletion_cursor = 0,
            "space" => {
                if let Some(mark) = self.marks.get_mut(self.deletion_cursor) {
                    mark.keep = !mark.keep;
                }
            }
            "delete" if shift => self.ask_permanent_delete_of_list(),
            "delete" | "m" | "backspace" => {
                if self.deletion_cursor < self.marks.len() {
                    self.marks.remove(self.deletion_cursor);
                    self.rebuild_mark_index();
                }
            }
            "enter" => self.recycle_list(cx),
            "escape" => self.set_mode(Mode::Browse),
            _ => moved = false,
        }
        if moved {
            self.deletion_scroll
                .scroll_to_item(self.deletion_cursor, ScrollStrategy::Top);
        }
    }

    fn confirm_key(&mut self, key: &str, cx: &mut Context<Self>) {
        match key {
            "escape" => self.confirm = None,
            "tab" | "left" | "right" | "h" | "l" => {
                if let Some(confirm) = &mut self.confirm {
                    confirm.on_delete_button = !confirm.on_delete_button;
                }
            }
            "enter" | "space" => {
                let Some(confirm) = self.confirm.take() else {
                    return;
                };
                if confirm.on_delete_button {
                    self.delete(confirm.paths, true, cx);
                }
            }
            _ => {}
        }
    }

    pub fn edit_path(&mut self) {
        self.mode = Mode::Browse;
        self.input = Some(Input {
            kind: InputKind::Path,
            text: self.tab().dir.to_string_lossy().into_owned(),
        });
    }

    pub fn edit_filter(&mut self) {
        self.mode = Mode::Browse;
        self.input = Some(Input {
            kind: InputKind::Filter,
            text: self.tab().filter.clone(),
        });
    }

    fn input_key(
        &mut self,
        key: &str,
        typed: Option<&str>,
        control: bool,
        plain: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = &mut self.input else { return };
        let kind = input.kind;
        match key {
            "escape" => {
                self.input = None;
                if kind == InputKind::Filter {
                    self.set_filter(String::new());
                }
                return;
            }
            "enter" => {
                let text = input.text.trim().trim_matches('"').to_string();
                self.input = None;
                if kind == InputKind::Path && !text.is_empty() {
                    let path = PathBuf::from(text);
                    if path.is_file() {
                        match path.parent() {
                            Some(parent) => self.navigate(parent.to_path_buf(), Some(path)),
                            None => self.navigate(path, None),
                        }
                    } else {
                        self.navigate(path, None);
                    }
                }
                return;
            }
            "backspace" if control => {
                let trimmed = input.text.trim_end_matches(['\\', '/', ' ']);
                let cut = trimmed.rfind(['\\', '/', ' ']).map_or(0, |index| index + 1);
                input.text.truncate(cut);
            }
            "backspace" => {
                input.text.pop();
            }
            "v" if control => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    input.text.push_str(text.lines().next().unwrap_or(""));
                }
            }
            "down" | "up" if kind == InputKind::Filter => {
                let delta = if key == "down" { 1 } else { -1 };
                self.move_cursor(delta);
                return;
            }
            _ => {
                if plain && let Some(typed) = typed {
                    input.text.push_str(typed);
                }
            }
        }
        if kind == InputKind::Filter {
            let text = input.text.clone();
            self.set_filter(text);
        }
    }

    fn set_filter(&mut self, filter: String) {
        let show_hidden = self.show_hidden;
        let tab = self.tab_mut();
        let keep = tab.current().map(|entry| entry.path.clone());
        tab.filter = filter;
        tab.apply_filter(show_hidden);
        if let Some(keep) = keep
            && let Some(position) = tab
                .view
                .iter()
                .position(|&index| tab.entries[index].path == keep)
        {
            tab.cursor = position;
        }
        tab.scroll.scroll_to_item(tab.cursor, ScrollStrategy::Top);
        self.refresh_preview();
    }
}

/// The folder given on the command line, or the home folder.
fn start_dir() -> PathBuf {
    std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .unwrap_or_else(files::home_dir)
}

fn read_error(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::PermissionDenied => {
            "Windows keeps this folder closed to your account.".to_string()
        }
        std::io::ErrorKind::NotFound => "This folder no longer exists.".to_string(),
        _ => format!("This folder could not be read: {error}"),
    }
}

fn is_previewable_image(name: &str) -> bool {
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "svg"
    )
}

fn read_text_preview(path: &Path) -> Option<Preview> {
    use std::io::Read;
    let mut buffer = Vec::with_capacity(TEXT_PREVIEW_BYTES);
    fs::File::open(path)
        .ok()?
        .take(TEXT_PREVIEW_BYTES as u64)
        .read_to_end(&mut buffer)
        .ok()?;
    if buffer.is_empty() || buffer.contains(&0) {
        return None;
    }
    let cut = buffer.len() == TEXT_PREVIEW_BYTES;
    let text = String::from_utf8_lossy(&buffer);
    let mut lines: Vec<SharedString> = text
        .lines()
        .take(TEXT_PREVIEW_LINES + 1)
        .map(|line| line.replace('\t', "    ").into())
        .collect();
    let truncated = cut || lines.len() > TEXT_PREVIEW_LINES;
    lines.truncate(TEXT_PREVIEW_LINES);
    Some(Preview::Text {
        lines: Rc::new(lines),
        truncated,
    })
}

fn delete_paths(paths: &[PathBuf], permanently: bool) -> Vec<(PathBuf, String)> {
    let mut failures = Vec::new();
    for path in paths {
        let result = if !permanently {
            trash::delete(path).map_err(|error| error.to_string())
        } else if path.is_dir() {
            fs::remove_dir_all(path).map_err(|error| error.to_string())
        } else {
            fs::remove_file(path).map_err(|error| error.to_string())
        };
        if let Err(reason) = result {
            failures.push((path.clone(), reason));
        }
    }
    failures
}
