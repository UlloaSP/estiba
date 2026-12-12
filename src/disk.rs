//! Disk usage beyond the tree: which list has the keyboard, how far the
//! treemap is zoomed in, and what the scan is narrowed to.

use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use chrono::{DateTime, Local};
use gpui::{AppContext as _, Context, PathPromptOptions, ScrollStrategy, UniformListScrollHandle};

use crate::{
    app::{Estiba, Mode},
    export,
    files::{self, format_size},
    lang::{en, t, tf},
    picture,
    query::Query,
    scan::{self, Scan},
    treemap::{self, FREE_SPACE, Rect},
};

/// The file list stops here. It is sorted by size, so what is left out is the
/// small end, and a longer list scrolls badly.
pub const FILES_SHOWN: usize = 100_000;

const WHEEL_ZOOM_EVERY: Duration = Duration::from_millis(220);

/// How many pixels of the saved picture one unit of the map on screen takes.
const PICTURE_SCALE: f32 = 2.;

/// The files of a scan that were last changed within one span of time.
#[derive(Clone, Debug, PartialEq)]
pub struct AgeBand {
    pub label: &'static str,
    /// The filter that narrows a scan to this band.
    pub filter: &'static str,
    pub bytes: u64,
    pub files: u64,
}

/// Label, filter, and the age in days at which the band ends.
const AGE_BANDS: [(&str, &str, u64); 6] = [
    (en!("Last 30 days"), "newer:30d", 30),
    (en!("1 to 6 months"), "older:30d newer:6m", 180),
    (en!("6 to 12 months"), "older:6m newer:1y", 365),
    (en!("1 to 2 years"), "older:1y newer:2y", 730),
    (en!("2 to 5 years"), "older:2y newer:5y", 1825),
    (en!("Over 5 years"), "older:5y", u64::MAX),
];

/// How much of `scan` falls in each band, newest first. Files without a date
/// are in none.
pub fn age_bands(scan: &Scan, now: SystemTime) -> Vec<AgeBand> {
    let mut bands: Vec<AgeBand> = AGE_BANDS
        .iter()
        .map(|&(label, filter, _)| AgeBand {
            label,
            filter,
            bytes: 0,
            files: 0,
        })
        .collect();
    for &file in &scan.largest {
        let node = scan.node(file);
        let Some(modified) = node.modified else {
            continue;
        };
        let days = now
            .duration_since(modified)
            .map_or(0, |age| age.as_secs() / 86_400);
        let band = AGE_BANDS
            .iter()
            .position(|&(_, _, end)| days < end)
            .unwrap_or(AGE_BANDS.len() - 1);
        bands[band].bytes += node.size;
        bands[band].files += 1;
    }
    bands
}

/// How many bytes a node gained since the earlier scan, given what it
/// measured there. What was not there gained all it has.
pub fn growth(size: u64, was: Option<u64>) -> i64 {
    size as i64 - was.unwrap_or(0) as i64
}

/// The change as the tree shows it. Nothing for what stayed the same.
pub fn change_label(size: u64, was: Option<u64>) -> String {
    match (was, growth(size, was)) {
        (None, _) => "new".into(),
        (_, 0) => String::new(),
        (_, gained) if gained > 0 => format!("+{}", format_size(gained as u64)),
        (_, lost) => format!("\u{2212}{}", format_size(lost.unsigned_abs())),
    }
}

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
    /// Whether the list of file types shows ages instead.
    pub by_age: bool,
    pub ages: Vec<AgeBand>,
    /// The scan and generation `ages` was counted from.
    ages_of: (usize, u64),
    /// The file this scan was read from, when it was not measured just now.
    pub opened_from: Option<PathBuf>,
    /// True when the disk changed faster than the scan could follow, so
    /// that some of its numbers may be old.
    pub missed: bool,
    /// An earlier scan of the same place, to compare this one with.
    pub earlier: Option<Arc<Scan>>,
    /// Whether the tree shows what changed since `earlier`.
    pub comparing: bool,
    /// What each node of the shown scan measured in `earlier`, once counted.
    changes: Option<Vec<Option<u64>>>,
    /// Which count of `changes` is the current one, and the last one asked
    /// for. The first moves whenever the shown scan numbers its nodes anew.
    compare_run: u64,
    compare_asked: Option<u64>,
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
            by_age: false,
            ages: Vec::new(),
            ages_of: (0, 0),
            opened_from: None,
            missed: false,
            earlier: None,
            comparing: false,
            changes: None,
            compare_run: 0,
            compare_asked: None,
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
                    by_age: self.disk.by_age,
                    compare_run: self.disk.compare_run + 1,
                    ..DiskView::default()
                };
            }
            return;
        };
        self.sync_filter(&scan, cx);
        if self.changes_wanted()
            && self.disk.changes.is_none()
            && self.disk.compare_asked != Some(self.disk.compare_run)
        {
            self.count_changes(cx);
        }
        if self.disk.by_age
            && let Some(shown) = self.shown_scan()
        {
            let of = (Arc::as_ptr(&shown) as usize, self.scan_generation);
            if self.disk.ages_of != of {
                self.disk.ages_of = of;
                self.disk.ages = age_bands(&shown, SystemTime::now());
            }
        }
    }

    fn sync_filter(&mut self, scan: &Arc<Scan>, cx: &mut Context<Self>) {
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
        self.forget_changes();
        self.rows.clear();
        self.rebuild_rows();
        if let Some(node) = places.cursor.and_then(|path| scan.find(&path))
            && let Some(position) = self.rows.iter().position(|&(row, _)| row == node)
        {
            self.disk_cursor = position;
        }
        self.rebuild_mark_index();
    }

    /// Puts a newer measurement of the same place on show, and leaves the
    /// tree, the cursor, the zoom and the lists where they were.
    pub fn replace_scan(&mut self, scan: Scan) {
        let narrowed = self.disk.filtered.is_some();
        let places = if narrowed { None } else { self.places() };
        let hover = self
            .hover_node
            .zip(self.scan.as_ref())
            .filter(|&(node, old)| old.is_attached(node))
            .map(|(node, old)| old.path_of(node));
        let lists = (self.disk.types_cursor, self.disk.files_cursor);
        if self.disk.scan_stamp == self.scan.as_ref().map(|old| old.finished) {
            self.disk.scan_stamp = Some(scan.finished);
        }
        self.scan = Some(Arc::new(scan));
        self.scan_generation += 1;
        if narrowed {
            // `sync_disk` narrows the new one, and the views move over then.
            return;
        }
        self.restore_places(places);
        (self.disk.types_cursor, self.disk.files_cursor) = lists;
        self.hover_node = hover.and_then(|path| self.scan.as_ref()?.find(&path));
    }

    /// True while there is an earlier scan to compare with and the user asked
    /// for it. A scan that is still running is not compared: it would show
    /// everything it has not reached yet as lost.
    fn changes_wanted(&self) -> bool {
        self.disk.comparing && self.disk.earlier.is_some() && !self.scan_is_live()
    }

    /// What each node of the shown scan measured in the earlier one, when
    /// the two are being compared and that has been counted.
    pub fn changes(&self) -> Option<&[Option<u64>]> {
        self.disk
            .changes
            .as_deref()
            .filter(|_| self.changes_wanted())
    }

    /// The earlier scan, while this one is being compared with it.
    pub fn compared_with(&self) -> Option<&Arc<Scan>> {
        self.disk.earlier.as_ref().filter(|_| self.changes_wanted())
    }

    /// Drops what was counted for a scan whose nodes are no longer the ones
    /// on show.
    pub fn forget_changes(&mut self) {
        self.disk.changes = None;
        self.disk.compare_run += 1;
    }

    fn count_changes(&mut self, cx: &mut Context<Self>) {
        let (Some(shown), Some(earlier)) = (self.shown_scan(), self.disk.earlier.clone()) else {
            return;
        };
        let run = self.disk.compare_run;
        self.disk.compare_asked = Some(run);
        // Under a filter, the earlier scan is narrowed the same way first.
        let query = self
            .disk
            .filtered
            .is_some()
            .then(|| Query::parse(&self.disk.filter));
        cx.spawn(async move |this, cx| {
            let sizes = cx
                .background_spawn(async move {
                    match query {
                        Some(query) => shown.sizes_in(&earlier.filtered(&query, SystemTime::now())),
                        None => shown.sizes_in(&earlier),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.disk.compare_run != run {
                    return;
                }
                this.disk.changes = Some(sizes);
                this.rebuild_rows();
                cx.notify();
            });
        })
        .detach();
    }

    /// Turns the comparison with the earlier scan on or off. Without an
    /// earlier scan, or when asked to `choose`, it asks for a saved one.
    pub fn toggle_compare(&mut self, choose: bool, cx: &mut Context<Self>) {
        if self.scan_is_live() {
            self.notice = Some(t("The scan is still running. Compare it when it is done.").into());
        } else if choose || self.disk.earlier.is_none() {
            self.choose_earlier_scan(cx);
        } else {
            self.disk.comparing = !self.disk.comparing;
            self.rebuild_rows();
        }
    }

    /// Asks for a table of an earlier scan of the same place, and compares
    /// the scan on show with it.
    fn choose_earlier_scan(&mut self, cx: &mut Context<Self>) {
        if self.scan.is_none() {
            return;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("Compare with").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let name = file_name(&path);
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(tf!("Opening {}.", name).into());
                cx.notify();
            });
            let read = cx.background_spawn(async move { read_saved(&path) }).await;
            let _ = this.update(cx, |this, cx| {
                this.notice = match read {
                    Ok(earlier) => this.compare_with(earlier, &name).err().map(Into::into),
                    Err(problem) => Some(problem.into()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Compares the scan on show with `earlier`, read from the file `name`.
    /// Says why not when the two are not of the same place.
    fn compare_with(&mut self, earlier: Scan, name: &str) -> Result<(), String> {
        let Some(scan) = &self.scan else {
            return Ok(());
        };
        if !same_place(&scan.root, &earlier.root) {
            return Err(tf!(
                "{} is a scan of {}, and this one is of {}.",
                name,
                files::place_name(&earlier.root),
                files::place_name(&scan.root)
            ));
        }
        self.disk.earlier = Some(Arc::new(earlier));
        self.disk.comparing = true;
        self.forget_changes();
        self.rebuild_rows();
        Ok(())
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
            Pane::Types if self.disk.by_age => self.disk.ages.len(),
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
            "a" => {
                self.show_ages(!self.disk.by_age);
                return true;
            }
            "c" => {
                self.toggle_compare(shift, cx);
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
            "enter" | "space" if pane == Pane::Types && self.disk.by_age => {
                if let Some(band) = self.disk.ages.get(cursor) {
                    self.toggle_scan_filter(band.filter.to_string(), cx);
                }
            }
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

    /// Switches the list of file types to ages, or back.
    pub fn show_ages(&mut self, by_age: bool) {
        if self.disk.by_age != by_age {
            self.disk.by_age = by_age;
            self.disk.types_cursor = 0;
            self.disk
                .types_scroll
                .scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    /// The free space the treemap draws next to the scan, if any.
    pub fn map_free(&self, scan: &Scan) -> u64 {
        let whole = self.zoom_node(scan) == scan::ROOT && self.disk.filtered.is_none();
        if self.show_free && whole {
            self.scan_free
        } else {
            0
        }
    }

    /// True, with a word to the user, while the scan on show is not whole.
    fn wait_for_scan(&mut self) -> bool {
        let live = self.scan_is_live();
        if live {
            self.notice = Some(t("The scan is still running. Save it when it is done.").into());
        }
        live
    }

    /// Asks where, then writes what disk usage shows as a table.
    pub fn export_scan(&mut self, cx: &mut Context<Self>) {
        if self.wait_for_scan() {
            return;
        }
        let Some(scan) = self.shown_scan() else {
            return;
        };
        let suggested = format!("{}.csv", suggested_name(&scan));
        let chosen = cx.prompt_for_new_path(&files::home_dir(), Some(&suggested));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let path = with_extension(path, "csv");
            let target = path.clone();
            let written = cx
                .background_spawn(async move {
                    let mut out = BufWriter::new(File::create(&target)?);
                    export::write_csv(&scan, &mut out)?;
                    out.flush()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(saved_notice(&path, written).into());
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks where, then writes the treemap as it is on screen as a picture.
    pub fn save_map_picture(&mut self, cx: &mut Context<Self>) {
        if self.wait_for_scan() {
            return;
        }
        let Some(scan) = self.shown_scan() else {
            return;
        };
        let (width, height, _) = self.tiles.borrow().key;
        if width < 8 || height < 8 || scan.total() == 0 {
            return;
        }
        let zoom = self.zoom_node(&scan);
        let free = self.map_free(&scan);
        let place = scan.path_of(zoom).display().to_string();
        let mut facts = format!(
            "{}   {}",
            format_size(scan.node(zoom).size),
            DateTime::<Local>::from(scan.finished).format("%Y-%m-%d %H:%M")
        );
        if !self.disk.filter.is_empty() {
            facts = format!("{}   {facts}", self.disk.filter);
        }
        let suggested = format!("{}.png", suggested_name(&scan));
        let chosen = cx.prompt_for_new_path(&files::home_dir(), Some(&suggested));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let path = with_extension(path, "png");
            let target = path.clone();
            let written = cx
                .background_spawn(async move {
                    let area = Rect {
                        x: 0.,
                        y: 0.,
                        w: width as f32,
                        h: height as f32,
                    };
                    let tiles = treemap::layout(&scan, zoom, area, free, 1.);
                    let picture = picture::draw(
                        &scan,
                        &tiles,
                        area.w,
                        area.h,
                        PICTURE_SCALE,
                        free,
                        &place,
                        &facts,
                    )
                    .ok_or_else(|| io::Error::other(t("Windows gave no surface to draw on")))?;
                    picture::write_png(&picture, &target)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(saved_notice(&path, written).into());
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks for a table written by `export_scan` or by WizTree, and shows it
    /// as if it had just been scanned.
    pub fn open_saved_scan(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("Open scan").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let name = file_name(&path);
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(tf!("Opening {}.", name).into());
                cx.notify();
            });
            let source = path.clone();
            let read = cx
                .background_spawn(async move { read_saved(&source) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok(scan) => {
                        this.stop_scan();
                        this.notice = None;
                        this.mode = Mode::Disk;
                        this.adopt_scan(scan, 0, Some(path));
                    }
                    Err(problem) => this.notice = Some(problem.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// Reads a table written by `export_scan` or by WizTree.
fn read_saved(path: &Path) -> Result<Scan, String> {
    let file = File::open(path)
        .map_err(|error| tf!("{} could not be opened: {}.", file_name(path), error))?;
    let written = file
        .metadata()
        .and_then(|meta| meta.modified())
        .unwrap_or_else(|_| SystemTime::now());
    export::read_csv(BufReader::new(file), written)
}

/// Whether two scans measured the same drive or folder.
pub fn same_place(one: &Path, other: &Path) -> bool {
    one.as_os_str().eq_ignore_ascii_case(other.as_os_str())
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The scanned folder and the day of the scan, as a file name without its
/// extension.
fn suggested_name(scan: &Scan) -> String {
    let place: String = match scan.root.file_name() {
        _ if scan.covers_several() => "all-drives".into(),
        Some(name) => name.to_string_lossy().into_owned(),
        None => scan
            .root
            .to_string_lossy()
            .chars()
            .filter(|ch| ch.is_alphanumeric())
            .collect(),
    };
    format!(
        "{place}-{}",
        DateTime::<Local>::from(scan.finished).format("%Y-%m-%d")
    )
}

/// The save dialog does not add an extension to a name typed without one.
fn with_extension(mut path: PathBuf, extension: &str) -> PathBuf {
    if path.extension().is_none() {
        path.set_extension(extension);
    }
    path
}

fn saved_notice(path: &Path, written: io::Result<()>) -> String {
    match written {
        Ok(()) => tf!("Saved {}.", file_name(path)),
        Err(error) => tf!("{} could not be saved: {}.", file_name(path), error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn files_fall_in_the_band_of_their_age() {
        let dir = std::env::temp_dir().join(format!("estiba-ages-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("new.txt"), vec![0u8; 10]).unwrap();
        fs::write(dir.join("old.txt"), vec![0u8; 300]).unwrap();
        let mut scan = scan::scan(&dir, &scan::Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        let now = SystemTime::now();
        let old = scan.find(&dir.join("old.txt")).unwrap();
        scan.nodes[old as usize].modified = Some(now - Duration::from_secs(400 * 86_400));

        let bands = age_bands(&scan, now);
        assert_eq!(bands.len(), AGE_BANDS.len());
        assert_eq!((bands[0].bytes, bands[0].files), (10, 1));
        assert_eq!((bands[3].bytes, bands[3].files), (300, 1));
        assert_eq!(bands[3].label, "1 to 2 years");
        // Each band's filter finds the same files.
        for band in &bands {
            let narrowed = scan.filtered(&Query::parse(band.filter), now);
            assert_eq!(narrowed.total(), band.bytes, "{}", band.filter);
        }
    }
}
