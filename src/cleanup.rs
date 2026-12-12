//! Clearing out beyond the list of marks: the warnings an item carries, the
//! look at the disk that finds them before anything is deleted, the
//! suggestions a scan gives, the files with the same content, what Windows
//! itself is holding, and the log of what was deleted.

use std::{
    collections::{HashMap, HashSet},
    env,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, atomic::Ordering},
    time::{Duration, SystemTime},
};

use gpui::{AppContext as _, ClipboardItem, Context, ScrollStrategy, UniformListScrollHandle};

use crate::{
    app::{Checked, Confirm, Estiba, Mark, Mode},
    caution::{self, Caution},
    deleted::{self, Entry},
    duplicates, files,
    held::{self, Held},
    lang::{en, t, tf, tn},
    ops,
    scan::Scan,
    settings,
    suggest::{self, Kind, Suggestion},
};

impl Estiba {
    /// Run before every frame. Keeps the suggestions in line with the scan,
    /// and starts the look for warnings that an open dialog is waiting for.
    pub fn sync_cleanup(&mut self, cx: &mut Context<Self>) {
        self.sync_suggestions(cx);
        self.sync_dupes(cx);
        self.load_log(cx);
        let Some(confirm) = &mut self.confirm else {
            return;
        };
        if confirm.checked != Checked::NotYet {
            return;
        }
        confirm.checked = Checked::Looking;
        let paths = confirm.paths.clone();
        cx.spawn(async move |this, cx| {
            let targets = paths.clone();
            let found = cx
                .background_spawn(async move { caution::inspect_all(&targets) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.take_cautions(&paths, &found);
                if let Some(confirm) = &mut this.confirm
                    && confirm.paths == paths
                {
                    confirm.cautions = found;
                    confirm.checked = Checked::Done;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Looks at what was just marked, in the background, and says so when
    /// something on it belongs to Windows or is open in a program.
    pub fn inspect_marks(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let targets = paths.clone();
            let found = cx
                .background_spawn(async move { caution::inspect_all(&targets) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.take_cautions(&paths, &found);
                let warned: Vec<&(PathBuf, Caution)> = found
                    .iter()
                    .filter(|(path, _)| this.is_marked(path))
                    .collect();
                let mut items: Vec<&Path> = warned.iter().map(|(path, _)| path.as_path()).collect();
                items.dedup();
                match (items.as_slice(), warned.first()) {
                    ([only], Some((_, caution))) => {
                        this.notice = Some(
                            tf!(
                                "Marked {}, with a warning: {}.",
                                name_of(only),
                                lower_first(&caution.note())
                            )
                            .into(),
                        );
                    }
                    ([_, ..], _) => {
                        this.notice = Some(
                            tn!(
                                items.len(),
                                "{} marked item carries a warning. The deletion list says why.",
                                "{} marked items carry a warning. The deletion list says why."
                            )
                            .into(),
                        );
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The warnings already found for `paths`, from the marks that carry
    /// them.
    pub fn known_cautions(&self, paths: &[PathBuf]) -> Vec<(PathBuf, Caution)> {
        let paths: HashSet<&PathBuf> = paths.iter().collect();
        self.marks
            .iter()
            .filter(|mark| paths.contains(&mark.path))
            .flat_map(|mark| {
                mark.cautions
                    .iter()
                    .map(|caution| (mark.path.clone(), caution.clone()))
            })
            .collect()
    }

    /// Replaces what the marks among `paths` say with what a fresh look found.
    fn take_cautions(&mut self, paths: &[PathBuf], found: &[(PathBuf, Caution)]) {
        let paths: HashSet<&PathBuf> = paths.iter().collect();
        let mut by_path: HashMap<&PathBuf, Vec<Caution>> = HashMap::new();
        for (path, caution) in found {
            by_path.entry(path).or_default().push(caution.clone());
        }
        for mark in &mut self.marks {
            if paths.contains(&mark.path) {
                mark.cautions = by_path.remove(&mark.path).unwrap_or_default();
            }
        }
    }

    /// Moves to the Recycle Bin, unless something carries a warning: then it
    /// asks first, and says what the warning is.
    pub fn recycle_with_care(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() || self.deleting {
            return;
        }
        self.deleting = true;
        self.notice = Some(t("Looking at what is in use\u{2026}").into());
        cx.spawn(async move |this, cx| {
            let targets = paths.clone();
            let (found, no_bin, total) = cx
                .background_spawn(async move {
                    let no_bin = ops::without_bin(&targets).map(|(place, _)| place);
                    // The question has to name how much would be gone.
                    let total = match no_bin {
                        Some(_) => targets.iter().map(|path| deleted::measure(path).size).sum(),
                        None => 0,
                    };
                    (caution::inspect_all(&targets), no_bin, total)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.deleting = false;
                this.take_cautions(&paths, &found);
                if found.is_empty() && no_bin.is_none() {
                    this.delete_now(paths, false, cx);
                } else {
                    // Where there is no Recycle Bin, deleting is for good,
                    // and that is asked about like any other.
                    this.notice = None;
                    this.confirm = Some(Confirm {
                        paths,
                        total,
                        permanently: no_bin.is_some(),
                        cautions: found,
                        checked: Checked::Done,
                        on_delete_button: false,
                        no_bin,
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The dialog's own button: does what it asked about.
    pub fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(confirm) = self.confirm.take() {
            if self.special.bin.holds(&confirm.paths) {
                self.purge_bin(confirm.paths, cx);
            } else {
                self.delete_now(confirm.paths, confirm.permanently, cx);
            }
        }
    }
}

pub fn name_of(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}

fn lower_first(text: &str) -> String {
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_lowercase().chain(letters).collect(),
        None => String::new(),
    }
}

// ---- Pages and suggestions --------------------------------------------------

/// What the deletion list mode shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Marked,
    Suggestions,
    Duplicates,
    Windows,
    Log,
}

impl Page {
    pub const ALL: [Page; 5] = [
        Page::Marked,
        Page::Suggestions,
        Page::Duplicates,
        Page::Windows,
        Page::Log,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Page::Marked => t("Marked"),
            Page::Suggestions => t("Suggestions"),
            Page::Duplicates => t("Duplicates"),
            Page::Windows => t("Held by Windows"),
            Page::Log => t("Log"),
        }
    }
}

/// A row of the log: a deletion, one of the items it took, or the count of
/// the items it does not list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogRow {
    Entry(usize),
    Item(usize, usize),
    More(usize),
}

/// The log of what was deleted, as the page shows it.
#[derive(Default)]
pub struct Log {
    /// Oldest first, as in the file.
    pub entries: Vec<Entry>,
    /// The deletions that show their items, by when they were made.
    opened: HashSet<u64>,
    /// Newest deletion first.
    pub rows: Vec<LogRow>,
    pub cursor: usize,
    pub scroll: UniformListScrollHandle,
    loading: bool,
    loaded: bool,
}

/// What Windows is holding, as the page shows it.
#[derive(Default)]
pub struct HeldList {
    pub items: Vec<Held>,
    pub cursor: usize,
    /// True until every folder is added up.
    pub looking: bool,
    /// Which look is the current one. Older ones are dropped.
    run: u64,
}

/// The suggestions of one kind, largest first.
pub struct Group {
    pub kind: Kind,
    pub items: Vec<Suggestion>,
    pub size: u64,
}

/// A row of the suggestions list: a group's heading, or one of its items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Group(usize),
    Item(usize, usize),
}

/// A group longer than this starts closed, so that the list opens as an
/// overview.
const OPEN_UP_TO: usize = 12;

#[derive(Default)]
pub struct Cleanup {
    pub page: Page,
    pub groups: Vec<Group>,
    /// Groups opened or closed by hand. The others are open when short.
    opened: HashMap<Kind, bool>,
    pub rows: Vec<Row>,
    pub cursor: usize,
    pub scroll: UniformListScrollHandle,
    /// True while the scan is being looked through.
    pub finding: bool,
    /// Which look is the current one. Older ones are dropped.
    run: u64,
    /// The scan and the generation the suggestions were last matched to.
    scan_stamp: Option<SystemTime>,
    seen_generation: u64,
    pub dupes: Dupes,
    pub held: HeldList,
    pub log: Log,
}

impl Estiba {
    /// Notices that the scan was replaced or changed underneath, and looks
    /// through it again. What a deletion took away leaves the list at once.
    fn sync_suggestions(&mut self, cx: &mut Context<Self>) {
        // What a running scan has found so far is not whole, so nothing is
        // suggested from it.
        let settled = self.scan.as_ref().filter(|_| !self.scan_is_live());
        let stamp = settled.map(|scan| scan.finished);
        if stamp != self.cleanup.scan_stamp {
            self.cleanup.scan_stamp = stamp;
            self.cleanup.seen_generation = self.scan_generation;
            self.cleanup.run += 1;
            self.cleanup.finding = false;
            self.set_suggestions(Vec::new());
            self.find_suggestions(cx);
        } else if self.cleanup.seen_generation != self.scan_generation {
            self.cleanup.seen_generation = self.scan_generation;
            self.prune_suggestions();
            self.find_suggestions(cx);
        }
    }

    fn find_suggestions(&mut self, cx: &mut Context<Self>) {
        if self.scan_is_live() {
            return;
        }
        let Some(scan) = self.scan.clone() else {
            return;
        };
        self.cleanup.run += 1;
        self.cleanup.finding = true;
        let run = self.cleanup.run;
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    suggest::find(&scan, &suggest::Env::of_this_machine(), SystemTime::now())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.cleanup.run != run {
                    return;
                }
                this.cleanup.finding = false;
                this.set_suggestions(found);
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes in what a look found, already in the order of the groups, and
    /// keeps the cursor on what it was on.
    fn set_suggestions(&mut self, found: Vec<Suggestion>) {
        let cursor = self.cleanup_cursor_place();
        let mut groups: Vec<Group> = Vec::new();
        for item in found {
            match groups.last_mut() {
                Some(group) if group.kind == item.kind => {
                    group.size += item.size;
                    group.items.push(item);
                }
                _ => groups.push(Group {
                    kind: item.kind,
                    size: item.size,
                    items: vec![item],
                }),
            }
        }
        self.cleanup.groups = groups;
        self.rebuild_suggestion_rows();
        self.restore_cleanup_cursor(cursor);
    }

    /// Drops what is no longer in the scan, and takes the new size of what
    /// lost a part.
    fn prune_suggestions(&mut self) {
        let Some(scan) = self.scan.clone() else {
            return;
        };
        let cursor = self.cleanup_cursor_place();
        for group in &mut self.cleanup.groups {
            group.items.retain_mut(|item| {
                if !scan.is_attached(item.node) || scan.node(item.node).name != item.name {
                    return false;
                }
                item.size = scan.node(item.node).size;
                item.files = scan.node(item.node).files;
                true
            });
            group.size = group.items.iter().map(|item| item.size).sum();
        }
        self.cleanup.groups.retain(|group| !group.items.is_empty());
        self.rebuild_suggestion_rows();
        self.restore_cleanup_cursor(cursor);
    }

    /// The group under the cursor, and the item when the cursor is on one.
    fn cleanup_cursor_place(&self) -> Option<(Kind, Option<PathBuf>)> {
        let cleanup = &self.cleanup;
        match *cleanup.rows.get(cleanup.cursor)? {
            Row::Group(group) => Some((cleanup.groups[group].kind, None)),
            Row::Item(group, item) => {
                let group = &cleanup.groups[group];
                Some((group.kind, Some(group.items[item].path.clone())))
            }
        }
    }

    fn restore_cleanup_cursor(&mut self, place: Option<(Kind, Option<PathBuf>)>) {
        let cleanup = &mut self.cleanup;
        let found = place.and_then(|(kind, path)| {
            let on_item = cleanup.rows.iter().position(|row| match *row {
                Row::Item(group, item) => {
                    path.as_ref() == Some(&cleanup.groups[group].items[item].path)
                }
                Row::Group(_) => false,
            });
            on_item.or_else(|| {
                cleanup.rows.iter().position(
                    |row| matches!(*row, Row::Group(group) if cleanup.groups[group].kind == kind),
                )
            })
        });
        cleanup.cursor = found
            .unwrap_or(cleanup.cursor)
            .min(cleanup.rows.len().saturating_sub(1));
    }

    pub fn group_is_open(&self, group: &Group) -> bool {
        self.cleanup
            .opened
            .get(&group.kind)
            .copied()
            .unwrap_or(group.items.len() <= OPEN_UP_TO)
    }

    fn rebuild_suggestion_rows(&mut self) {
        let mut rows = Vec::new();
        for (index, group) in self.cleanup.groups.iter().enumerate() {
            rows.push(Row::Group(index));
            if self.group_is_open(group) {
                rows.extend((0..group.items.len()).map(|item| Row::Item(index, item)));
            }
        }
        self.cleanup.rows = rows;
        self.cleanup.cursor = self
            .cleanup
            .cursor
            .min(self.cleanup.rows.len().saturating_sub(1));
    }

    pub fn set_group_open(&mut self, group: usize, open: bool) {
        let Some(kind) = self.cleanup.groups.get(group).map(|group| group.kind) else {
            return;
        };
        self.cleanup.opened.insert(kind, open);
        self.rebuild_suggestion_rows();
        if let Some(position) = self
            .cleanup
            .rows
            .iter()
            .position(|row| *row == Row::Group(group))
        {
            self.cleanup.cursor = position;
        }
    }

    pub fn toggle_group_open(&mut self, group: usize) {
        if let Some(open) = self
            .cleanup
            .groups
            .get(group)
            .map(|group| self.group_is_open(group))
        {
            self.set_group_open(group, !open);
        }
    }

    pub fn set_cleanup_cursor(&mut self, position: usize) {
        let last = self.cleanup.rows.len().saturating_sub(1);
        self.cleanup.cursor = position.min(last);
        self.cleanup
            .scroll
            .scroll_to_item(self.cleanup.cursor, ScrollStrategy::Top);
    }

    pub fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.cleanup.page = page;
        self.input = None;
        if page == Page::Windows && !self.cleanup.held.looking {
            self.look_at_held(cx);
        }
    }

    /// Finds what Windows is holding, then adds up its folders one by one.
    /// The sizes of an earlier look stay on show until the new ones come.
    pub fn look_at_held(&mut self, cx: &mut Context<Self>) {
        self.cleanup.held.run += 1;
        self.cleanup.held.looking = true;
        let run = self.cleanup.held.run;
        let drives: Vec<PathBuf> = self
            .drives
            .iter()
            .filter(|drive| !drive.removable)
            .map(|drive| drive.root.clone())
            .collect();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    let windows = env::var_os("SystemRoot").map(PathBuf::from);
                    held::find(&drives, windows.as_deref())
                })
                .await;
            let folders: Vec<PathBuf> = found
                .iter()
                .filter(|item| item.size == held::Size::Measuring)
                .map(|item| item.path.clone())
                .collect();
            let mut current = this
                .update(cx, |this, cx| {
                    let list = &mut this.cleanup.held;
                    if list.run != run {
                        return false;
                    }
                    let before = std::mem::take(&mut list.items);
                    list.items = found;
                    for item in &mut list.items {
                        if item.size == held::Size::Measuring
                            && let Some(earlier) = before.iter().find(|old| old.path == item.path)
                        {
                            item.size = earlier.size;
                        }
                    }
                    list.cursor = list.cursor.min(list.items.len().saturating_sub(1));
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            for folder in folders {
                if !current {
                    return;
                }
                let target = folder.clone();
                let size = cx
                    .background_spawn(async move { held::measure(&target) })
                    .await;
                current = this
                    .update(cx, |this, cx| {
                        let list = &mut this.cleanup.held;
                        if list.run != run {
                            return false;
                        }
                        if let Some(item) = list.items.iter_mut().find(|item| item.path == folder) {
                            item.size = size;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
            }
            let _ = this.update(cx, |this, cx| {
                if this.cleanup.held.run == run {
                    this.cleanup.held.looking = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Does what the button of a row says. None of them deletes: each one
    /// opens the place where Windows gives the space back, or copies the
    /// command that does.
    pub fn run_held_action(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(item) = self.cleanup.held.items.get(index) else {
            return;
        };
        self.cleanup.held.cursor = index;
        match item.kind.action() {
            held::Action::Copy(command) => {
                cx.write_to_clipboard(ClipboardItem::new_string(command.to_string()));
                self.notice = Some(
                    tf!(
                        "Copied {}. Paste it in a terminal opened as administrator.",
                        command
                    )
                    .into(),
                );
            }
            held::Action::Open(page) => cx.open_url(page),
            held::Action::Run(program) => {
                cx.spawn(async move |this, cx| {
                    let started = cx
                        .background_spawn(async move {
                            let folder = env::var_os("SystemRoot").map(PathBuf::from)?;
                            Command::new(folder.join("System32").join(program))
                                .spawn()
                                .ok()
                        })
                        .await;
                    if started.is_none() {
                        let _ = this.update(cx, |this, cx| {
                            this.notice = Some(tf!("Could not open {}.", program).into());
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
        }
    }

    fn held_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        let last = self.cleanup.held.items.len().saturating_sub(1);
        let cursor = self.cleanup.held.cursor;
        match key {
            "escape" => self.set_mode(Mode::Browse),
            "down" | "j" => self.cleanup.held.cursor = (cursor + 1).min(last),
            "up" | "k" => self.cleanup.held.cursor = cursor.saturating_sub(1),
            "g" if shift => self.cleanup.held.cursor = last,
            "end" => self.cleanup.held.cursor = last,
            "home" | "g" => self.cleanup.held.cursor = 0,
            "enter" => self.run_held_action(cursor, cx),
            "f5" => self.look_at_held(cx),
            _ => {}
        }
    }

    /// How much of what Windows holds could be added up.
    pub fn held_total(&self) -> u64 {
        self.cleanup
            .held
            .items
            .iter()
            .map(|item| item.size.known())
            .sum()
    }

    /// How many items of a group are on the deletion list.
    pub fn marked_in(&self, group: &Group) -> usize {
        group
            .items
            .iter()
            .filter(|item| self.is_marked(&item.path))
            .count()
    }

    /// Puts a whole group on the deletion list, or takes it off when all of
    /// it is there already.
    pub fn toggle_group_marks(&mut self, group: usize, cx: &mut Context<Self>) {
        let Some(group) = self.cleanup.groups.get(group) else {
            return;
        };
        if self.marked_in(group) == group.items.len() {
            let paths: HashSet<PathBuf> =
                group.items.iter().map(|item| item.path.clone()).collect();
            self.marks.retain(|mark| !paths.contains(&mark.path));
            self.rebuild_mark_index();
        } else {
            let items = group.items.clone();
            self.mark_suggestions(items, cx);
        }
    }

    /// Marks or unmarks the suggestion in a row. On a heading, the group.
    pub fn toggle_suggestion(&mut self, row: usize, cx: &mut Context<Self>) {
        match self.cleanup.rows.get(row).copied() {
            Some(Row::Group(group)) => self.toggle_group_marks(group, cx),
            Some(Row::Item(group, item)) => {
                let item = self.cleanup.groups[group].items[item].clone();
                if self.is_marked(&item.path) {
                    self.marks.retain(|mark| mark.path != item.path);
                    self.rebuild_mark_index();
                } else {
                    self.mark_suggestions(vec![item], cx);
                }
            }
            None => {}
        }
    }

    /// Adds suggestions to the deletion list with the sizes the scan gave
    /// them.
    fn mark_suggestions(&mut self, items: Vec<Suggestion>, cx: &mut Context<Self>) {
        let marks = items
            .into_iter()
            .map(|item| Mark {
                name: item.name.to_string().into(),
                path: item.path,
                is_dir: item.is_dir,
                size: Some(item.size),
                files: item.files,
                modified: item.modified,
                keep: true,
                cautions: Vec::new(),
            })
            .collect();
        self.add_marks(marks, cx);
    }

    /// Adds to the deletion list what a page found. As with any mark, a
    /// folder absorbs the marks inside it and nothing is marked inside a
    /// marked folder.
    fn add_marks(&mut self, marks: Vec<Mark>, cx: &mut Context<Self>) {
        let mut folders: HashSet<PathBuf> = self
            .marks
            .iter()
            .filter(|mark| mark.is_dir)
            .map(|mark| mark.path.clone())
            .collect();
        let already = folders.len();
        let mut added = Vec::new();
        for mark in marks {
            let inside_a_mark = mark
                .path
                .ancestors()
                .skip(1)
                .any(|above| folders.contains(above));
            if self.marked_paths.contains(&mark.path) || inside_a_mark {
                continue;
            }
            if mark.is_dir {
                folders.insert(mark.path.clone());
            }
            added.push(mark);
        }
        if folders.len() > already {
            self.marks.retain(|mark| {
                !mark
                    .path
                    .ancestors()
                    .skip(1)
                    .any(|above| folders.contains(above))
            });
        }
        let paths: Vec<PathBuf> = added.iter().map(|mark| mark.path.clone()).collect();
        self.marks.extend(added);
        self.rebuild_mark_index();
        self.inspect_marks(paths, cx);
    }

    pub fn show_suggestion_in_browse(&mut self, row: usize) {
        let Some(Row::Item(group, item)) = self.cleanup.rows.get(row).copied() else {
            return;
        };
        let path = self.cleanup.groups[group].items[item].path.clone();
        self.show_in_browse(path);
    }

    /// Goes to the folder of `path` in Browse, with the cursor on it.
    fn show_in_browse(&mut self, path: PathBuf) {
        self.mode = Mode::Browse;
        match path.parent() {
            Some(parent) => self.navigate(parent.to_path_buf(), Some(path)),
            None => self.navigate(path, None),
        }
    }

    /// The keys of the deletion list mode that are not the list's own.
    /// Returns whether the key was used.
    pub fn cleanup_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) -> bool {
        if key == "tab" {
            let pages = Page::ALL;
            let at = pages
                .iter()
                .position(|&page| page == self.cleanup.page)
                .unwrap_or(0);
            let next = if shift { at + pages.len() - 1 } else { at + 1 } % pages.len();
            self.set_page(pages[next], cx);
            return true;
        }
        match self.cleanup.page {
            Page::Marked => false,
            Page::Suggestions => {
                self.suggestions_key(key, shift, cx);
                true
            }
            Page::Duplicates => {
                self.dupes_key(key, shift, cx);
                true
            }
            Page::Windows => {
                self.held_key(key, shift, cx);
                true
            }
            Page::Log => {
                self.log_key(key, shift);
                true
            }
        }
    }

    fn suggestions_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        let cursor = self.cleanup.cursor;
        let row = self.cleanup.rows.get(cursor).copied();
        match key {
            "escape" => self.set_mode(Mode::Browse),
            "enter" if self.scan.is_none() => self.set_mode(Mode::Disk),
            "down" | "j" => self.set_cleanup_cursor(cursor + 1),
            "up" | "k" => self.set_cleanup_cursor(cursor.saturating_sub(1)),
            "pagedown" => self.set_cleanup_cursor(cursor + 12),
            "pageup" => self.set_cleanup_cursor(cursor.saturating_sub(12)),
            "g" if shift => self.set_cleanup_cursor(usize::MAX),
            "end" => self.set_cleanup_cursor(usize::MAX),
            "home" | "g" => self.set_cleanup_cursor(0),
            "m" | "space" => {
                self.toggle_suggestion(cursor, cx);
                if matches!(row, Some(Row::Item(..))) {
                    self.set_cleanup_cursor(cursor + 1);
                }
            }
            "a" => {
                if let Some(Row::Group(group) | Row::Item(group, _)) = row {
                    self.toggle_group_marks(group, cx);
                }
            }
            "right" | "l" => {
                if let Some(Row::Group(group)) = row {
                    if self.group_is_open(&self.cleanup.groups[group]) {
                        self.set_cleanup_cursor(cursor + 1);
                    } else {
                        self.set_group_open(group, true);
                    }
                }
            }
            "left" | "h" | "backspace" => match row {
                Some(Row::Group(group)) => self.set_group_open(group, false),
                Some(Row::Item(group, _)) => {
                    if let Some(heading) = self
                        .cleanup
                        .rows
                        .iter()
                        .position(|row| *row == Row::Group(group))
                    {
                        self.set_cleanup_cursor(heading);
                    }
                }
                None => {}
            },
            "enter" => match row {
                Some(Row::Group(group)) => self.toggle_group_open(group),
                Some(Row::Item(..)) => self.show_suggestion_in_browse(cursor),
                None => {}
            },
            _ => {}
        }
    }

    /// The key hints the status bar shows in the deletion list mode.
    pub fn cleanup_hints(&self) -> &'static [(&'static str, &'static str)] {
        match self.cleanup.page {
            Page::Marked => &[
                ("Space", en!("Keep or skip")),
                ("Del", en!("Remove from list")),
                ("Enter", en!("Move to Recycle Bin")),
                ("Shift+Del", en!("Delete permanently")),
                ("Tab", en!("Suggestions")),
            ],
            Page::Suggestions => &[
                ("M", en!("Add to the list")),
                ("A", en!("Add the group")),
                ("Enter", en!("Show in browse")),
                ("Tab", en!("Duplicates")),
            ],
            Page::Duplicates => self.dupes_hints(),
            Page::Windows => {
                let held = &self.cleanup.held;
                match held.items.get(held.cursor).map(|item| item.kind.action()) {
                    Some(held::Action::Copy(_)) => &[
                        ("Enter", en!("Copy the command")),
                        ("F5", en!("Look again")),
                        ("Tab", en!("Log")),
                    ],
                    Some(held::Action::Open(_)) => &[
                        ("Enter", en!("Open Storage settings")),
                        ("F5", en!("Look again")),
                        ("Tab", en!("Log")),
                    ],
                    Some(held::Action::Run(_)) => &[
                        ("Enter", en!("Open the setting")),
                        ("F5", en!("Look again")),
                        ("Tab", en!("Log")),
                    ],
                    None => &[("F5", en!("Look again")), ("Tab", en!("Log"))],
                }
            }
            Page::Log => match self.cleanup.log.rows.get(self.cleanup.log.cursor) {
                Some(LogRow::Item(..)) => {
                    &[("Enter", en!("Show where it was")), ("Tab", en!("Marked"))]
                }
                Some(LogRow::Entry(_)) => {
                    &[("Enter", en!("Show what it took")), ("Tab", en!("Marked"))]
                }
                _ => &[("Tab", en!("Marked"))],
            },
        }
    }

    /// What the left end of the status bar says in the deletion list mode.
    pub fn cleanup_summary(&self) -> String {
        match self.cleanup.page {
            Page::Marked => files::plural(self.marks.len() as u64, "item", "items"),
            Page::Suggestions => {
                let (count, size) = self.suggested_total();
                format!(
                    "{}, {}",
                    files::plural(count as u64, "suggestion", "suggestions"),
                    files::format_size(size)
                )
            }
            Page::Duplicates => {
                let (count, extra) = self.dupes_total();
                if count == 0 {
                    return String::new();
                }
                tf!(
                    "{}, {} in extra copies",
                    files::plural(count as u64, "group", "groups"),
                    files::format_size(extra)
                )
            }
            Page::Windows => {
                let held = &self.cleanup.held;
                if held.items.is_empty() {
                    return String::new();
                }
                let items = files::plural(held.items.len() as u64, "item", "items");
                let size = files::format_size(self.held_total());
                if held.looking {
                    tf!("{}, {}, still measuring", items, size)
                } else {
                    format!("{items}, {size}")
                }
            }
            Page::Log => {
                let totals = self.log_totals();
                if totals.deletions == 0 {
                    return String::new();
                }
                format!(
                    "{}, {}",
                    files::plural(totals.deletions as u64, "deletion", "deletions"),
                    files::format_size(totals.for_good + totals.to_bin)
                )
            }
        }
    }

    /// How many suggestions there are and how much they hold together.
    pub fn suggested_total(&self) -> (usize, u64) {
        self.cleanup
            .groups
            .iter()
            .fold((0, 0), |(count, size), group| {
                (count + group.items.len(), size + group.size)
            })
    }
}

// ---- Duplicates ---------------------------------------------------------------

/// A row of the duplicates list: a group's heading, or one of its copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DupeRow {
    Group(usize),
    Copy(usize, usize),
}

/// Where the search for duplicates stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Search {
    #[default]
    NotRun,
    Running,
    Stopped,
    Done,
}

/// Drops the copies that are no longer in the scan, and the groups left with
/// fewer than two.
fn still_there(scan: &Scan, groups: &mut Vec<duplicates::Group>) {
    for group in groups.iter_mut() {
        group.copies.retain(|copy| scan.is_attached(copy.node));
    }
    groups.retain(|group| group.copies.len() > 1);
}

/// The files with the same content, as the page shows them.
#[derive(Default)]
pub struct Dupes {
    /// The group whose extra copies take most comes first.
    pub groups: Vec<duplicates::Group>,
    /// Groups opened or closed by hand. The others are open when short.
    opened: HashMap<u32, bool>,
    pub rows: Vec<DupeRow>,
    pub cursor: usize,
    pub scroll: UniformListScrollHandle,
    pub search: Search,
    /// How many files have the size of another, and what they hold: the
    /// most a search reads.
    pub candidates: Option<(u64, u64)>,
    /// The generation of the scan they are being counted for, meanwhile.
    counting: Option<u64>,
    /// Set while files are read.
    pub progress: Option<Arc<duplicates::Progress>>,
    /// How many files the last search dealt with.
    pub compared: u64,
    /// The scan and the generation the groups were last matched to.
    scan_stamp: Option<SystemTime>,
    seen_generation: u64,
}

impl Estiba {
    /// The scan a search may read from. What a running scan has found so
    /// far is not whole, so nothing is compared in it.
    fn dupes_scan(&self) -> Option<&Arc<Scan>> {
        self.scan.as_ref().filter(|_| !self.scan_is_live())
    }

    /// Notices that the scan was replaced or changed underneath. A new scan
    /// starts from nothing. What a deletion took away leaves the groups at
    /// once, and a group left with one file is no longer one.
    fn sync_dupes(&mut self, cx: &mut Context<Self>) {
        let stamp = self.dupes_scan().map(|scan| scan.finished);
        if stamp != self.cleanup.dupes.scan_stamp {
            self.stop_dupes();
            self.cleanup.dupes = Dupes {
                scan_stamp: stamp,
                seen_generation: self.scan_generation,
                ..Dupes::default()
            };
        } else if self.cleanup.dupes.seen_generation != self.scan_generation {
            self.cleanup.dupes.seen_generation = self.scan_generation;
            self.cleanup.dupes.candidates = None;
            self.prune_dupes();
        }
        let generation = self.scan_generation;
        if self.cleanup.page == Page::Duplicates
            && self.cleanup.dupes.candidates.is_none()
            && self.cleanup.dupes.counting != Some(generation)
            && let Some(scan) = self.dupes_scan().cloned()
        {
            // A scan can change by itself every few seconds, and going
            // through its files is too long for the window to wait on.
            self.cleanup.dupes.counting = Some(generation);
            cx.spawn(async move |this, cx| {
                let counted = cx
                    .background_spawn(async move {
                        let candidates = duplicates::candidates(&scan);
                        (candidates.files, candidates.bytes)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let dupes = &mut this.cleanup.dupes;
                    if dupes.counting == Some(generation) {
                        dupes.counting = None;
                        if this.scan_generation == generation {
                            this.cleanup.dupes.candidates = Some(counted);
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Reads the files of the scan that have the size of another, in the
    /// background, and takes in the groups as they are found.
    pub fn start_dupes(&mut self, cx: &mut Context<Self>) {
        let Some(scan) = self.dupes_scan().cloned() else {
            return;
        };
        self.stop_dupes();
        let progress = Arc::new(duplicates::Progress::default());
        let dupes = &mut self.cleanup.dupes;
        dupes.groups.clear();
        dupes.rows.clear();
        dupes.cursor = 0;
        dupes.compared = 0;
        dupes.search = Search::Running;
        dupes.progress = Some(progress.clone());

        let ticker = progress.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let running = this
                    .update(cx, |this, cx| {
                        let current = this.dupes_run_is(&ticker);
                        if current {
                            this.take_dupes(&ticker);
                            cx.notify();
                        }
                        current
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
            cx.background_spawn(async move {
                let candidates = duplicates::candidates(&scan);
                duplicates::find(&scan, &candidates, &worker);
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if !this.dupes_run_is(&progress) {
                    return;
                }
                this.take_dupes(&progress);
                let dupes = &mut this.cleanup.dupes;
                dupes.compared = progress.files.load(Ordering::Relaxed);
                dupes.search = if progress.stop.load(Ordering::Relaxed) {
                    Search::Stopped
                } else {
                    Search::Done
                };
                dupes.progress = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn dupes_run_is(&self, progress: &Arc<duplicates::Progress>) -> bool {
        self.cleanup
            .dupes
            .progress
            .as_ref()
            .is_some_and(|running| Arc::ptr_eq(running, progress))
    }

    /// Asks a running search to end. It keeps what it found.
    pub fn stop_dupes(&mut self) {
        if let Some(progress) = &self.cleanup.dupes.progress {
            progress.stop.store(true, Ordering::Relaxed);
        }
    }

    /// The scan the groups were found in. Their copies are nodes of it, so
    /// they mean nothing in a scan that took its place: that one is noticed
    /// before the next frame, and the page starts over.
    fn scan_of_dupes(&self) -> Option<Arc<Scan>> {
        self.dupes_scan()
            .filter(|scan| Some(scan.finished) == self.cleanup.dupes.scan_stamp)
            .cloned()
    }

    /// Takes in the groups a search found since the last look.
    fn take_dupes(&mut self, progress: &duplicates::Progress) {
        let mut found = progress.take_found();
        if found.is_empty() {
            return;
        }
        let Some(scan) = self.scan_of_dupes() else {
            return;
        };
        // What was deleted while the search ran is still in the scan the
        // search reads.
        still_there(&scan, &mut found);
        // A cursor that was not moved stays at the top, on the group that
        // gives back most, and does not follow the first one found.
        let place = (self.cleanup.dupes.cursor > 0)
            .then(|| self.dupes_cursor_place())
            .flatten();
        self.cleanup.dupes.groups.extend(found);
        self.order_dupes(place);
    }

    /// Lets go of what a deletion took out of the scan.
    fn prune_dupes(&mut self) {
        let Some(scan) = self.scan_of_dupes() else {
            return;
        };
        let place = self.dupes_cursor_place();
        still_there(&scan, &mut self.cleanup.dupes.groups);
        self.order_dupes(place);
    }

    /// Puts the group whose extra copies take most first, and the cursor
    /// back on what it was on.
    fn order_dupes(&mut self, place: Option<(u32, Option<u32>)>) {
        self.cleanup
            .dupes
            .groups
            .sort_by_key(|group| (std::cmp::Reverse(group.extra()), group.id));
        self.rebuild_dupe_rows();

        let dupes = &mut self.cleanup.dupes;
        let found = place.and_then(|(id, node)| {
            let on_copy = dupes.rows.iter().position(|row| match *row {
                DupeRow::Copy(group, copy) => {
                    dupes.groups[group].id == id
                        && node == Some(dupes.groups[group].copies[copy].node)
                }
                DupeRow::Group(_) => false,
            });
            on_copy.or_else(|| {
                dupes.rows.iter().position(
                    |row| matches!(*row, DupeRow::Group(group) if dupes.groups[group].id == id),
                )
            })
        });
        dupes.cursor = found
            .unwrap_or(dupes.cursor)
            .min(dupes.rows.len().saturating_sub(1));
    }

    /// The group under the cursor, and the copy when the cursor is on one.
    fn dupes_cursor_place(&self) -> Option<(u32, Option<u32>)> {
        let dupes = &self.cleanup.dupes;
        match *dupes.rows.get(dupes.cursor)? {
            DupeRow::Group(group) => Some((dupes.groups[group].id, None)),
            DupeRow::Copy(group, copy) => {
                let group = &dupes.groups[group];
                Some((group.id, Some(group.copies[copy].node)))
            }
        }
    }

    pub fn dupe_group_is_open(&self, group: &duplicates::Group) -> bool {
        self.cleanup
            .dupes
            .opened
            .get(&group.id)
            .copied()
            .unwrap_or(group.copies.len() <= OPEN_UP_TO)
    }

    fn rebuild_dupe_rows(&mut self) {
        let mut rows = Vec::new();
        for (index, group) in self.cleanup.dupes.groups.iter().enumerate() {
            rows.push(DupeRow::Group(index));
            if self.dupe_group_is_open(group) {
                rows.extend((0..group.copies.len()).map(|copy| DupeRow::Copy(index, copy)));
            }
        }
        let dupes = &mut self.cleanup.dupes;
        dupes.rows = rows;
        dupes.cursor = dupes.cursor.min(dupes.rows.len().saturating_sub(1));
    }

    pub fn set_dupe_group_open(&mut self, group: usize, open: bool) {
        let Some(id) = self.cleanup.dupes.groups.get(group).map(|group| group.id) else {
            return;
        };
        self.cleanup.dupes.opened.insert(id, open);
        self.rebuild_dupe_rows();
        if let Some(position) = self
            .cleanup
            .dupes
            .rows
            .iter()
            .position(|row| *row == DupeRow::Group(group))
        {
            self.cleanup.dupes.cursor = position;
        }
    }

    pub fn toggle_dupe_group_open(&mut self, group: usize) {
        if let Some(open) = self
            .cleanup
            .dupes
            .groups
            .get(group)
            .map(|group| self.dupe_group_is_open(group))
        {
            self.set_dupe_group_open(group, !open);
        }
    }

    pub fn set_dupes_cursor(&mut self, position: usize) {
        let dupes = &mut self.cleanup.dupes;
        dupes.cursor = position.min(dupes.rows.len().saturating_sub(1));
        dupes
            .scroll
            .scroll_to_item(dupes.cursor, ScrollStrategy::Top);
    }

    /// Whether a deletion of the list as it is would take `path`: it is
    /// marked, or a folder above it is.
    pub fn is_on_the_list(&self, path: &Path) -> bool {
        path.ancestors().any(|above| self.is_marked(above))
    }

    /// How many copies of a group are on the deletion list.
    pub fn marked_in_dupes(&self, group: &duplicates::Group) -> usize {
        group
            .copies
            .iter()
            .filter(|copy| self.is_on_the_list(&copy.path))
            .count()
    }

    fn mark_of_copy(group: &duplicates::Group, copy: &duplicates::Dupe) -> Mark {
        Mark {
            name: name_of(&copy.path).into(),
            path: copy.path.clone(),
            is_dir: false,
            size: Some(group.size),
            files: 1,
            modified: copy.modified,
            keep: true,
            cautions: Vec::new(),
        }
    }

    /// Marks or unmarks one copy, and says whether it did. The last copy
    /// that is not on the list cannot be marked from here: one has to stay.
    pub fn toggle_dupe(&mut self, row: usize, cx: &mut Context<Self>) -> bool {
        let Some(DupeRow::Copy(group, copy)) = self.cleanup.dupes.rows.get(row).copied() else {
            return false;
        };
        let group = &self.cleanup.dupes.groups[group];
        let copy = &group.copies[copy];
        if self.is_marked(&copy.path) {
            let path = copy.path.clone();
            self.marks.retain(|mark| mark.path != path);
            self.rebuild_mark_index();
            return true;
        }
        if self.is_on_the_list(&copy.path) {
            self.notice = Some(t("It is inside a folder that is on the list.").into());
            return false;
        }
        let others_staying = group
            .copies
            .iter()
            .filter(|other| other.node != copy.node && !self.is_on_the_list(&other.path))
            .count();
        if others_staying == 0 {
            self.notice =
                Some(t("One copy has to stay. Take another one off the list first.").into());
            return false;
        }
        let mark = Self::mark_of_copy(group, copy);
        self.add_marks(vec![mark], cx);
        true
    }

    /// Marks every copy of a group but one: the first that is not on the
    /// list, which is the oldest. When only one is left out already, it
    /// takes the group's copies off the list.
    pub fn toggle_dupe_group_marks(&mut self, group: usize, cx: &mut Context<Self>) {
        let Some(group) = self.cleanup.dupes.groups.get(group) else {
            return;
        };
        let staying: Vec<&duplicates::Dupe> = group
            .copies
            .iter()
            .filter(|copy| !self.is_on_the_list(&copy.path))
            .collect();
        if staying.len() > 1 {
            let marks = staying[1..]
                .iter()
                .map(|copy| Self::mark_of_copy(group, copy))
                .collect();
            self.add_marks(marks, cx);
        } else {
            let paths: HashSet<PathBuf> =
                group.copies.iter().map(|copy| copy.path.clone()).collect();
            self.marks.retain(|mark| !paths.contains(&mark.path));
            self.rebuild_mark_index();
        }
    }

    pub fn show_dupe_in_browse(&mut self, row: usize) {
        if let Some(DupeRow::Copy(group, copy)) = self.cleanup.dupes.rows.get(row).copied() {
            let path = self.cleanup.dupes.groups[group].copies[copy].path.clone();
            self.show_in_browse(path);
        }
    }

    fn dupes_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        let cursor = self.cleanup.dupes.cursor;
        let row = self.cleanup.dupes.rows.get(cursor).copied();
        let running = self.cleanup.dupes.search == Search::Running;
        match key {
            "escape" if running => self.stop_dupes(),
            "escape" => self.set_mode(Mode::Browse),
            "f5" => self.start_dupes(cx),
            "enter" if self.scan.is_none() => self.set_mode(Mode::Disk),
            "enter" if row.is_none() && self.cleanup.dupes.search == Search::NotRun => {
                if !matches!(self.cleanup.dupes.candidates, Some((0, _))) {
                    self.start_dupes(cx);
                }
            }
            "down" | "j" => self.set_dupes_cursor(cursor + 1),
            "up" | "k" => self.set_dupes_cursor(cursor.saturating_sub(1)),
            "pagedown" => self.set_dupes_cursor(cursor + 12),
            "pageup" => self.set_dupes_cursor(cursor.saturating_sub(12)),
            "g" if shift => self.set_dupes_cursor(usize::MAX),
            "end" => self.set_dupes_cursor(usize::MAX),
            "home" | "g" => self.set_dupes_cursor(0),
            "m" | "space" => match row {
                Some(DupeRow::Copy(..)) => {
                    if self.toggle_dupe(cursor, cx) {
                        self.set_dupes_cursor(cursor + 1);
                    }
                }
                Some(DupeRow::Group(group)) => self.toggle_dupe_group_marks(group, cx),
                None => {}
            },
            "a" => {
                if let Some(DupeRow::Group(group) | DupeRow::Copy(group, _)) = row {
                    self.toggle_dupe_group_marks(group, cx);
                }
            }
            "right" | "l" => {
                if let Some(DupeRow::Group(group)) = row {
                    if self.dupe_group_is_open(&self.cleanup.dupes.groups[group]) {
                        self.set_dupes_cursor(cursor + 1);
                    } else {
                        self.set_dupe_group_open(group, true);
                    }
                }
            }
            "left" | "h" | "backspace" => match row {
                Some(DupeRow::Group(group)) => self.set_dupe_group_open(group, false),
                Some(DupeRow::Copy(group, _)) => {
                    if let Some(heading) = self
                        .cleanup
                        .dupes
                        .rows
                        .iter()
                        .position(|row| *row == DupeRow::Group(group))
                    {
                        self.set_dupes_cursor(heading);
                    }
                }
                None => {}
            },
            "enter" => match row {
                Some(DupeRow::Group(group)) => self.toggle_dupe_group_open(group),
                Some(DupeRow::Copy(..)) => self.show_dupe_in_browse(cursor),
                None => {}
            },
            _ => {}
        }
    }

    fn dupes_hints(&self) -> &'static [(&'static str, &'static str)] {
        let dupes = &self.cleanup.dupes;
        let running = dupes.search == Search::Running;
        match dupes.rows.get(dupes.cursor) {
            Some(DupeRow::Copy(..)) if running => &[
                ("Esc", en!("Stop")),
                ("M", en!("Add to the list")),
                ("A", en!("All but one")),
                ("Tab", en!("Held by Windows")),
            ],
            Some(DupeRow::Group(_)) if running => &[
                ("Esc", en!("Stop")),
                ("M", en!("All but one")),
                ("Enter", en!("Open or close")),
                ("Tab", en!("Held by Windows")),
            ],
            Some(DupeRow::Copy(..)) => &[
                ("M", en!("Add to the list")),
                ("A", en!("All but one")),
                ("Enter", en!("Show in browse")),
                ("F5", en!("Look again")),
                ("Tab", en!("Held by Windows")),
            ],
            Some(DupeRow::Group(_)) => &[
                ("M", en!("All but one")),
                ("Enter", en!("Open or close")),
                ("F5", en!("Look again")),
                ("Tab", en!("Held by Windows")),
            ],
            None if running => &[("Esc", en!("Stop")), ("Tab", en!("Held by Windows"))],
            None if self.scan.is_none() && self.scanning.is_none() => &[
                ("Enter", en!("Go to disk usage")),
                ("Tab", en!("Held by Windows")),
            ],
            None if self.dupes_scan().is_none() => &[("Tab", en!("Held by Windows"))],
            None => match (dupes.search, dupes.candidates) {
                (Search::NotRun, Some((0, _))) => &[("Tab", en!("Held by Windows"))],
                (Search::NotRun, _) => &[
                    ("Enter", en!("Look for duplicates")),
                    ("Tab", en!("Held by Windows")),
                ],
                _ => &[("F5", en!("Look again")), ("Tab", en!("Held by Windows"))],
            },
        }
    }

    /// How many groups there are and what their extra copies take.
    pub fn dupes_total(&self) -> (usize, u64) {
        let groups = &self.cleanup.dupes.groups;
        (
            groups.len(),
            groups.iter().map(duplicates::Group::extra).sum(),
        )
    }
}

// ---- The log ------------------------------------------------------------------

/// What the log adds up to.
#[derive(Clone, Copy, Default)]
pub struct LogTotals {
    pub deletions: usize,
    pub for_good: u64,
    pub to_bin: u64,
    pub first: Option<SystemTime>,
}

impl Estiba {
    /// Reads the log once, in the background. What is deleted before it is
    /// read goes to the file after it.
    fn load_log(&mut self, cx: &mut Context<Self>) {
        let log = &mut self.cleanup.log;
        if log.loaded || log.loading {
            return;
        }
        log.loading = true;
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    settings::deleted_log_file().map(|file| deleted::load(&file))
                })
                .await
                .unwrap_or_default();
            let early = this
                .update(cx, |this, cx| {
                    let log = &mut this.cleanup.log;
                    let early = std::mem::replace(&mut log.entries, read);
                    log.entries.extend(early.iter().cloned());
                    log.loading = false;
                    log.loaded = true;
                    this.rebuild_log_rows();
                    cx.notify();
                    early
                })
                .unwrap_or_default();
            cx.background_spawn(async move {
                if let Some(file) = settings::deleted_log_file() {
                    for entry in &early {
                        let _ = deleted::append(&file, entry);
                    }
                }
            })
            .await;
        })
        .detach();
    }

    /// Writes down a deletion that just ended: what is really gone, with the
    /// sizes measured before it went.
    pub fn log_deletion(
        &mut self,
        at: SystemTime,
        permanently: bool,
        items: Vec<deleted::Item>,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        let entry = Entry::new(at, permanently, items);
        self.cleanup.log.entries.push(entry.clone());
        self.rebuild_log_rows();
        if !self.cleanup.log.loaded {
            return;
        }
        cx.background_spawn(async move {
            if let Some(file) = settings::deleted_log_file() {
                let _ = deleted::append(&file, &entry);
            }
        })
        .detach();
    }

    /// Takes what an undo brought back from the Recycle Bin out of the log.
    pub fn unlog_restored(&mut self, at: SystemTime, back: Vec<PathBuf>, cx: &mut Context<Self>) {
        if back.is_empty() {
            return;
        }
        let at = deleted::millis(at);
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_spawn(async move {
                    let items: Vec<deleted::Item> =
                        back.iter().map(|path| deleted::measure(path)).collect();
                    if let Some(file) = settings::deleted_log_file() {
                        let _ = deleted::amend(&file, at, &items);
                    }
                    items
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if deleted::restore(&mut this.cleanup.log.entries, at, &items) {
                    this.rebuild_log_rows();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn rebuild_log_rows(&mut self) {
        let log = &mut self.cleanup.log;
        let mut rows = Vec::new();
        for (index, entry) in log.entries.iter().enumerate().rev() {
            rows.push(LogRow::Entry(index));
            if log.opened.contains(&entry.at) {
                rows.extend((0..entry.items.len()).map(|item| LogRow::Item(index, item)));
                if entry.more > 0 {
                    rows.push(LogRow::More(index));
                }
            }
        }
        log.rows = rows;
        log.cursor = log.cursor.min(log.rows.len().saturating_sub(1));
    }

    pub fn log_entry_is_open(&self, entry: &Entry) -> bool {
        self.cleanup.log.opened.contains(&entry.at)
    }

    pub fn set_log_entry_open(&mut self, entry: usize, open: bool) {
        let Some(at) = self.cleanup.log.entries.get(entry).map(|entry| entry.at) else {
            return;
        };
        if open {
            self.cleanup.log.opened.insert(at);
        } else {
            self.cleanup.log.opened.remove(&at);
        }
        self.rebuild_log_rows();
        if let Some(position) = self
            .cleanup
            .log
            .rows
            .iter()
            .position(|row| *row == LogRow::Entry(entry))
        {
            self.cleanup.log.cursor = position;
        }
    }

    pub fn toggle_log_entry(&mut self, entry: usize) {
        if let Some(open) = self
            .cleanup
            .log
            .entries
            .get(entry)
            .map(|entry| self.log_entry_is_open(entry))
        {
            self.set_log_entry_open(entry, !open);
        }
    }

    pub fn set_log_cursor(&mut self, position: usize) {
        let log = &mut self.cleanup.log;
        log.cursor = position.min(log.rows.len().saturating_sub(1));
        log.scroll.scroll_to_item(log.cursor, ScrollStrategy::Top);
    }

    /// Opens in Browse the folder a deleted item was in, or the nearest one
    /// above it that is still there.
    pub fn show_log_item_place(&mut self, row: usize) {
        let Some(LogRow::Item(entry, item)) = self.cleanup.log.rows.get(row).copied() else {
            return;
        };
        let path = &self.cleanup.log.entries[entry].items[item].path;
        let Some(place) = path.ancestors().skip(1).find(|above| above.is_dir()) else {
            self.notice = Some(t("The folder it was in is gone too.").into());
            return;
        };
        let place = place.to_path_buf();
        self.mode = Mode::Browse;
        self.navigate(place, None);
    }

    fn log_key(&mut self, key: &str, shift: bool) {
        let cursor = self.cleanup.log.cursor;
        let row = self.cleanup.log.rows.get(cursor).copied();
        match key {
            "escape" => self.set_mode(Mode::Browse),
            "down" | "j" => self.set_log_cursor(cursor + 1),
            "up" | "k" => self.set_log_cursor(cursor.saturating_sub(1)),
            "pagedown" => self.set_log_cursor(cursor + 12),
            "pageup" => self.set_log_cursor(cursor.saturating_sub(12)),
            "g" if shift => self.set_log_cursor(usize::MAX),
            "end" => self.set_log_cursor(usize::MAX),
            "home" | "g" => self.set_log_cursor(0),
            "right" | "l" => {
                if let Some(LogRow::Entry(entry)) = row {
                    if self.log_entry_is_open(&self.cleanup.log.entries[entry]) {
                        self.set_log_cursor(cursor + 1);
                    } else {
                        self.set_log_entry_open(entry, true);
                    }
                }
            }
            "left" | "h" | "backspace" => match row {
                Some(LogRow::Entry(entry)) => self.set_log_entry_open(entry, false),
                Some(LogRow::Item(entry, _) | LogRow::More(entry)) => {
                    if let Some(heading) = self
                        .cleanup
                        .log
                        .rows
                        .iter()
                        .position(|row| *row == LogRow::Entry(entry))
                    {
                        self.set_log_cursor(heading);
                    }
                }
                None => {}
            },
            "enter" => match row {
                Some(LogRow::Entry(entry)) => self.toggle_log_entry(entry),
                Some(LogRow::Item(..)) => self.show_log_item_place(cursor),
                Some(LogRow::More(_)) | None => {}
            },
            _ => {}
        }
    }

    pub fn log_totals(&self) -> LogTotals {
        let entries = &self.cleanup.log.entries;
        let mut totals = LogTotals {
            deletions: entries.len(),
            first: entries.first().map(Entry::when),
            ..LogTotals::default()
        };
        for entry in entries {
            if entry.permanently {
                totals.for_good += entry.freed;
            } else {
                totals.to_bin += entry.freed;
            }
        }
        totals
    }
}
