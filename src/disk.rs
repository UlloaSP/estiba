//! Disk usage beyond the tree: which list has the keyboard, how far the
//! treemap is zoomed in, and what the scan is narrowed to.

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use gpui::{AppContext as _, Context, ScrollStrategy, UniformListScrollHandle};

use crate::{
    app::Estiba,
    query::Query,
    scan::{self, Scan},
    treemap::FREE_SPACE,
};

/// The file list stops here. It is sorted by size, so what is left out is the
/// small end, and a longer list scrolls badly.
pub const FILES_SHOWN: usize = 100_000;

const WHEEL_ZOOM_EVERY: Duration = Duration::from_millis(220);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pane {
    #[default]
    Tree,
    Types,
    Files,
}

pub struct DiskView {
    /// The list the keys go to.
    pub pane: Pane,
    /// The folder the treemap shows. A node of the shown scan.
    pub zoom: u32,
    /// What the scan is narrowed to, as the user would type it.
    pub filter: String,
    /// The scan with only what passes `filter`. The views show this one when
    /// it is there.
    pub filtered: Option<Arc<Scan>>,
    /// True from the moment the filter changes until its scan is ready.
    pub filtering: bool,
    pub types_cursor: usize,
    pub files_cursor: usize,
    pub types_scroll: UniformListScrollHandle,
    pub files_scroll: UniformListScrollHandle,
    /// Changes whenever the treemap has to be laid out again for a reason
    /// other than the scan itself.
    pub revision: u64,
    /// Which run of the filter is the current one. Older ones are dropped.
    run: u64,
    /// The scan and the generation the state above was last matched to.
    scan_stamp: Option<SystemTime>,
    seen_generation: u64,
    last_wheel_zoom: Instant,
}

impl Default for DiskView {
    fn default() -> Self {
        DiskView {
            pane: Pane::Tree,
            zoom: scan::ROOT,
            filter: String::new(),
            filtered: None,
            filtering: false,
            types_cursor: 0,
            files_cursor: 0,
            types_scroll: UniformListScrollHandle::new(),
            files_scroll: UniformListScrollHandle::new(),
            revision: 0,
            run: 0,
            scan_stamp: None,
            seen_generation: 0,
            last_wheel_zoom: Instant::now(),
        }
    }
}

/// Where the tree, the cursor and the zoom were, by path, so that they can be
/// found again in another scan of the same place.
struct Places {
    expanded: Vec<PathBuf>,
    cursor: Option<PathBuf>,
    zoom: Option<PathBuf>,
}

impl Estiba {
    /// The scan the disk usage views draw: the narrowed one while a filter is
    /// on, the whole one otherwise.
    pub fn shown_scan(&self) -> Option<Arc<Scan>> {
        self.disk.filtered.clone().or_else(|| self.scan.clone())
    }

    /// The folder the treemap starts from.
    pub fn zoom_node(&self, scan: &Scan) -> u32 {
        let zoom = self.disk.zoom;
        if scan.is_attached(zoom) && scan.node(zoom).is_dir {
            zoom
        } else {
            scan::ROOT
        }
    }

    /// The node the keys act on: the tree's cursor, or the file list's.
    pub fn focus_node(&self) -> Option<u32> {
        match self.disk.pane {
            Pane::Files => {
                let scan = self.shown_scan()?;
                scan.largest.get(self.disk.files_cursor).copied()
            }
            _ => self.disk_node(),
        }
    }

    /// Run before every frame. Notices that the scan was replaced or changed
    /// underneath, and brings the zoom and the filter back in line with it.
    pub fn sync_disk(&mut self, cx: &mut Context<Self>) {
        let Some(scan) = self.scan.clone() else {
            if self.disk.scan_stamp.is_some() {
                self.disk = DiskView {
                    revision: self.disk.revision + 1,
                    ..DiskView::default()
                };
            }
            return;
        };
        if self.disk.scan_stamp != Some(scan.finished) {
            self.disk.scan_stamp = Some(scan.finished);
            self.disk.seen_generation = self.scan_generation;
            self.disk.zoom = scan::ROOT;
            self.disk.pane = Pane::Tree;
            self.disk.types_cursor = 0;
            self.disk.files_cursor = 0;
            self.disk.filtered = None;
            self.disk.revision += 1;
            if !self.disk.filter.is_empty() {
                self.refilter(cx);
            }
        } else if self.disk.seen_generation != self.scan_generation {
            self.disk.seen_generation = self.scan_generation;
            if !self.disk.filter.is_empty() {
                self.refilter(cx);
            }
        }
    }

    fn places(&self) -> Option<Places> {
        let scan = self.shown_scan()?;
        Some(Places {
            expanded: self
                .expanded
                .iter()
                .filter(|&&node| node != scan::ROOT && scan.is_attached(node))
                .map(|&node| scan.path_of(node))
                .collect(),
            cursor: self.disk_node().map(|node| scan.path_of(node)),
            zoom: (self.zoom_node(&scan) != scan::ROOT).then(|| scan.path_of(self.disk.zoom)),
        })
    }

    fn restore_places(&mut self, places: Option<Places>) {
        let Some(scan) = self.shown_scan() else {
            return;
        };
        let places = places.unwrap_or(Places {
            expanded: Vec::new(),
            cursor: None,
            zoom: None,
        });
        self.expanded = HashSet::from([scan::ROOT]);
        self.expanded
            .extend(places.expanded.iter().filter_map(|path| scan.find(path)));
        self.disk.zoom = places
            .zoom
            .and_then(|path| scan.find(&path))
            .unwrap_or(scan::ROOT);
        self.disk.types_cursor = 0;
        self.disk.files_cursor = 0;
        self.disk.revision += 1;
        self.hover_node = None;
        self.rows.clear();
        self.rebuild_rows();
        if let Some(node) = places.cursor.and_then(|path| scan.find(&path))
            && let Some(position) = self.rows.iter().position(|&(row, _)| row == node)
        {
            self.disk_cursor = position;
        }
        self.rebuild_mark_index();
    }

    /// Narrows the scan to `filter`, or shows all of it again when the text
    /// is empty.
    pub fn set_scan_filter(&mut self, filter: String, cx: &mut Context<Self>) {
        let filter = filter.trim().to_string();
        if filter == self.disk.filter {
            return;
        }
        self.disk.filter = filter;
        if Query::parse(&self.disk.filter).is_empty() {
            self.disk.run += 1;
            self.disk.filtering = false;
            if self.disk.filtered.is_some() {
                let places = self.places();
                self.disk.filtered = None;
                self.restore_places(places);
            }
        } else {
            self.refilter(cx);
        }
    }

    /// Turns the filter for one extension or category on, or off when it is
    /// the one already on.
    pub fn toggle_scan_filter(&mut self, filter: String, cx: &mut Context<Self>) {
        if self.disk.filter == filter {
            self.set_scan_filter(String::new(), cx);
        } else {
            self.set_scan_filter(filter, cx);
        }
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let Some(whole) = self.scan.clone() else {
            return;
        };
        let query = Query::parse(&self.disk.filter);
        if query.is_empty() {
            return;
        }
        self.disk.run += 1;
        self.disk.filtering = true;
        let run = self.disk.run;
        cx.spawn(async move |this, cx| {
            let narrowed = cx
                .background_spawn(async move { whole.filtered(&query, SystemTime::now()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.disk.run != run {
                    return;
                }
                let places = this.places();
                this.disk.filtering = false;
                this.disk.filtered = Some(Arc::new(narrowed));
                this.restore_places(places);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_zoom(&mut self, node: u32) {
        let Some(scan) = self.shown_scan() else {
            return;
        };
        let node = if scan.is_attached(node) && scan.node(node).is_dir {
            node
        } else {
            scan::ROOT
        };
        if node != self.disk.zoom {
            self.disk.zoom = node;
            self.disk.revision += 1;
            self.hover_node = None;
        }
    }

    /// One step from the zoomed folder towards `target`.
    pub fn zoom_towards(&mut self, target: u32) {
        let Some(scan) = self.shown_scan() else {
            return;
        };
        if target == FREE_SPACE || !scan.is_attached(target) {
            return;
        }
        let zoom = self.zoom_node(&scan);
        let lineage = scan.lineage(target);
        let Some(depth) = lineage.iter().position(|&node| node == zoom) else {
            return;
        };
        if let Some(&next) = lineage.get(depth + 1)
            && scan.node(next).is_dir
            && !scan.node(next).children.is_empty()
        {
            self.set_zoom(next);
        }
    }

    pub fn zoom_out(&mut self) {
        let Some(scan) = self.shown_scan() else {
            return;
        };
        let zoom = self.zoom_node(&scan);
        if let Some(parent) = scan.parent_of(zoom) {
            self.set_zoom(parent);
        }
    }

    /// The mouse wheel over the treemap. A wheel sends a burst of events, and
    /// one turn should be one level.
    pub fn wheel_zoom(&mut self, inwards: bool, target: Option<u32>) {
        if self.disk.last_wheel_zoom.elapsed() < WHEEL_ZOOM_EVERY {
            return;
        }
        self.disk.last_wheel_zoom = Instant::now();
        match (inwards, target) {
            (true, Some(target)) => self.zoom_towards(target),
            (true, None) => {}
            (false, _) => self.zoom_out(),
        }
    }

    fn pane_len(&self, pane: Pane) -> usize {
        let Some(scan) = self.shown_scan() else {
            return 0;
        };
        match pane {
            Pane::Tree => self.rows.len(),
            Pane::Types => scan.extensions.len(),
            Pane::Files => scan.largest.len().min(FILES_SHOWN),
        }
    }

    pub fn set_pane_cursor(&mut self, pane: Pane, position: usize) {
        let last = self.pane_len(pane).saturating_sub(1);
        let position = position.min(last);
        self.disk.pane = pane;
        match pane {
            Pane::Tree => self.set_disk_cursor(position),
            Pane::Types => {
                self.disk.types_cursor = position;
                self.disk
                    .types_scroll
                    .scroll_to_item(position, ScrollStrategy::Top);
            }
            Pane::Files => {
                self.disk.files_cursor = position;
                self.disk
                    .files_scroll
                    .scroll_to_item(position, ScrollStrategy::Top);
            }
        }
    }

    /// The keys of disk usage that are not the tree's own. Returns whether the
    /// key was used.
    pub fn disk_pane_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) -> bool {
        if self.scan.is_none() {
            return false;
        }
        match key {
            "tab" => {
                let order = [Pane::Tree, Pane::Types, Pane::Files];
                let at = order
                    .iter()
                    .position(|&pane| pane == self.disk.pane)
                    .unwrap_or(0);
                let next = if shift { at + order.len() - 1 } else { at + 1 } % order.len();
                self.disk.pane = order[next];
                return true;
            }
            "z" if shift => {
                self.zoom_out();
                return true;
            }
            "z" => {
                if let (Some(scan), Some(node)) = (self.shown_scan(), self.focus_node()) {
                    let folder = if scan.node(node).is_dir {
                        Some(node)
                    } else {
                        scan.parent_of(node)
                    };
                    self.set_zoom(folder.unwrap_or(scan::ROOT));
                }
                return true;
            }
            "escape" => {
                if !self.disk.filter.is_empty() {
                    self.set_scan_filter(String::new(), cx);
                } else if self.disk.zoom != scan::ROOT {
                    self.set_zoom(scan::ROOT);
                } else if self.disk.pane != Pane::Tree {
                    self.disk.pane = Pane::Tree;
                } else {
                    return false;
                }
                return true;
            }
            _ => {}
        }

        let pane = self.disk.pane;
        if pane == Pane::Tree {
            return false;
        }
        let cursor = match pane {
            Pane::Types => self.disk.types_cursor,
            _ => self.disk.files_cursor,
        };
        match key {
            "down" | "j" => self.set_pane_cursor(pane, cursor + 1),
            "up" | "k" => self.set_pane_cursor(pane, cursor.saturating_sub(1)),
            "pagedown" => self.set_pane_cursor(pane, cursor + 10),
            "pageup" => self.set_pane_cursor(pane, cursor.saturating_sub(10)),
            "g" if shift => self.set_pane_cursor(pane, usize::MAX),
            "end" => self.set_pane_cursor(pane, usize::MAX),
            "home" | "g" => self.set_pane_cursor(pane, 0),
            "enter" | "space" if pane == Pane::Types => {
                if let Some(scan) = self.shown_scan()
                    && let Some(stat) = scan.extensions.get(cursor)
                {
                    self.toggle_scan_filter(Query::for_extension(&stat.extension), cx);
                }
            }
            "enter" => {
                if let Some(node) = self.focus_node() {
                    self.show_node_in_browse(node);
                }
            }
            "right" | "l" => {
                if let Some(node) = self.focus_node() {
                    self.disk.pane = Pane::Tree;
                    self.reveal_node(node);
                }
            }
            "left" | "h" => self.disk.pane = Pane::Tree,
            "m" | "space" => {
                if let Some(node) = self.focus_node() {
                    self.toggle_node_mark(node, cx);
                    self.set_pane_cursor(pane, cursor + 1);
                }
            }
            "delete" => {
                if let Some(entry) = self.focus_node().and_then(|node| self.node_entry(node)) {
                    if shift {
                        self.ask_permanent_delete(vec![entry.path], entry.size);
                    } else {
                        self.delete(vec![entry.path], false, cx);
                    }
                }
            }
            "f5" => return false,
            _ => {}
        }
        true
    }
}
