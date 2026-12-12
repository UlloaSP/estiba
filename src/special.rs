//! Panes that show something other than a folder on disk. The Recycle Bin is
//! one: a pane lists it under a path of its own, and what can be done there
//! is to put items back or to delete them for good. The inside of an archive
//! is another: its path goes on from the archive's own, as if the archive
//! were a folder, and it is only read.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    rc::Rc,
    time::SystemTime,
};

use gpui::{AppContext as _, Context, SharedString};

use crate::{
    app::{Action, Estiba, Preview, TEXT_PREVIEW_BYTES, Tab, has_extension, is_previewable_image},
    archive, deleted,
    files::{self, Entry},
    listing::NOT_ON_THIS_DISK,
    ops, recycle,
    theme::Category,
};

/// The path a pane has while it shows the Recycle Bin. Explorer knows it by
/// the same name, so it can be typed into the path field of either.
const BIN: &str = "shell:RecycleBinFolder";

pub fn bin() -> PathBuf {
    PathBuf::from(BIN)
}

pub fn is_bin(path: &Path) -> bool {
    path.as_os_str().eq_ignore_ascii_case(BIN)
}

/// What a tab and a crumb call a place that is not a folder on disk.
pub fn name(path: &Path) -> Option<&'static str> {
    is_bin(path).then_some("Recycle Bin")
}

/// The folder above, for the places that have one.
pub fn parent(path: &Path) -> Option<&Path> {
    if is_bin(path) {
        return None;
    }
    path.parent()
}

/// Whether Estiba can be started on `path`: a folder, or an archive or a
/// folder of one, which it shows as folders.
pub fn opens(path: &Path) -> bool {
    path.is_dir() || archive::locate(path).is_some()
}

/// Whether Enter goes into an entry as into a folder, in a pane that is in
/// an archive or not. An archive in the cloud would have to come down to be
/// listed, and one inside another would have to be unpacked.
fn goes_in(entry: &Entry, in_archive: bool) -> bool {
    entry.is_dir || (!entry.cloud && !in_archive && archive::kind_of(&entry.name).is_some())
}

/// The chain of crumbs that leads to `path`.
pub fn crumbs(path: &Path) -> Vec<(String, PathBuf)> {
    match name(path) {
        Some(name) => vec![(name.to_string(), path.to_path_buf())],
        None => files::ancestors(path),
    }
}

/// The Recycle Bin as it was last read.
#[derive(Default)]
pub struct Bin {
    pub items: Rc<Vec<recycle::Item>>,
    by_id: HashMap<PathBuf, usize>,
    /// Bytes and items in it, for the rail.
    pub total: Option<(u64, u64)>,
    /// It was read at least once.
    pub read: bool,
    /// How much it holds was asked at least once.
    asked: bool,
    reading: bool,
    /// Something may have changed in it since it was read.
    stale: bool,
    pub error: Option<SharedString>,
    /// Items are going back or being deleted.
    busy: bool,
}

impl Bin {
    pub fn item(&self, id: &Path) -> Option<&recycle::Item> {
        self.by_id.get(id).map(|&index| &self.items[index])
    }

    /// Whether every one of `paths` is an item of the bin.
    pub fn holds(&self, paths: &[PathBuf]) -> bool {
        !paths.is_empty() && paths.iter().all(|path| self.by_id.contains_key(path))
    }

    /// Has the bin read again before the next frame.
    pub fn changed(&mut self) {
        self.stale = true;
    }

    fn entries(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = self
            .items
            .iter()
            .map(|item| Entry {
                category: if item.is_dir {
                    Category::Other
                } else {
                    Category::from_name(&item.name)
                },
                name: item.name.clone().into(),
                path: item.id.clone(),
                is_dir: item.is_dir,
                size: item.size,
                // The date the list is ordered by is the one that matters
                // here: when it was deleted.
                modified: Some(item.deleted),
                hidden: false,
                cloud: false,
            })
            .collect();
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| files::compare_names(&a.name, &b.name))
                .then_with(|| a.path.cmp(&b.path))
        });
        entries
    }
}

/// When an archive was last written and how long it is: what tells that it
/// is no longer the one that was read.
type Stamp = Option<(Option<SystemTime>, u64)>;

fn stamp_of(archive: &Path) -> Stamp {
    let meta = fs::metadata(archive).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

/// An archive that some pane is in.
struct Opened {
    /// What is in it, or why it cannot be read. Nothing until it was read.
    listed: Option<Result<Rc<Vec<archive::Item>>, SharedString>>,
    stamp: Stamp,
    reading: bool,
    /// It has to be read again.
    stale: bool,
}

/// A file of an archive whose start the preview is waiting for.
struct Peek {
    path: PathBuf,
    archive: PathBuf,
    inner: String,
    name: SharedString,
    started: bool,
}

/// A tar or a 7z is read from its start up to the file that is asked for.
/// Past this size, a file in one is not read for its preview.
const PEEK_THROUGH: u64 = 64 * 1024 * 1024;

/// The archives the panes are in, as they were last read.
#[derive(Default)]
pub struct Archives {
    open: HashMap<PathBuf, Opened>,
    peek: Option<Peek>,
    peeking: bool,
}

impl Archives {
    /// The open archive a path goes into. This does not ask the disk.
    pub fn root_of(&self, path: &Path) -> Option<&Path> {
        if self.open.is_empty() {
            return None;
        }
        path.ancestors()
            .find_map(|above| self.open.get_key_value(above))
            .map(|(root, _)| root.as_path())
    }

    /// Whether the archive a pane is in is still being read.
    fn reading(&self, dir: &Path) -> bool {
        self.root_of(dir)
            .and_then(|root| self.open.get(root))
            .is_some_and(|opened| opened.listed.is_none())
    }

    /// What a folder of an open archive lists, as far as it is known.
    fn listing(&self, root: &Path, inner: &str) -> io::Result<Vec<Entry>> {
        match self
            .open
            .get(root)
            .and_then(|opened| opened.listed.as_ref())
        {
            None => Ok(Vec::new()),
            Some(Ok(items)) if archive::has_folder(items, inner) => {
                Ok(packed_entries(root, items, inner))
            }
            Some(Ok(_)) => Err(io::ErrorKind::NotFound.into()),
            Some(Err(why)) => Err(io::Error::new(io::ErrorKind::InvalidData, why.to_string())),
        }
    }

    /// What the preview shows of an entry of an archive: a folder with what
    /// is in it, and a file with what is known of it. The start of a file
    /// that may be text is asked for, and takes the place of that later.
    pub fn preview_of(&mut self, entry: &Entry) -> Preview {
        self.peek = None;
        let Some(root) = self.root_of(&entry.path).map(Path::to_path_buf) else {
            return Preview::Other;
        };
        let Some(inner) = archive::inside(&root, &entry.path) else {
            return Preview::Other;
        };
        if entry.is_dir {
            return match self.listing(&root, &inner) {
                Ok(entries) => Preview::Folder {
                    entries: Rc::new(entries),
                    error: None,
                },
                Err(_) => Preview::Other,
            };
        }
        let direct = archive::kind_of(&root.to_string_lossy()) == Some(archive::Kind::Zip);
        let length = self.open.get(&root).and_then(|opened| opened.stamp);
        let small = length.is_some_and(|(_, length)| length <= PEEK_THROUGH);
        let may_be_text = !matches!(
            entry.category,
            Category::Video | Category::Audio | Category::Archives | Category::Apps
        ) && !is_previewable_image(&entry.name)
            && !has_extension(&entry.name, "pdf");
        if entry.size > 0 && may_be_text && (direct || small) {
            self.peek = Some(Peek {
                path: entry.path.clone(),
                archive: root,
                inner,
                name: entry.name.clone(),
                started: false,
            });
        }
        Preview::Other
    }
}

/// The entries of one folder of an archive, folders first.
pub(crate) fn packed_entries(root: &Path, items: &[archive::Item], inner: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = archive::children(items, inner)
        .map(|item| Entry {
            category: if item.is_dir {
                Category::Other
            } else {
                Category::from_name(item.name())
            },
            name: item.name().to_string().into(),
            path: archive::on_disk(root, &item.path),
            is_dir: item.is_dir,
            size: item.size,
            modified: item.modified,
            hidden: false,
            cloud: false,
        })
        .collect();
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| files::compare_names(&a.name, &b.name))
    });
    entries
}

#[derive(Default)]
pub struct Special {
    pub bin: Bin,
    pub archives: Archives,
}

const ARCHIVE_MENU: [Option<Action>; 6] = [
    Some(Action::Open),
    None,
    Some(Action::Extract),
    None,
    Some(Action::SelectAll),
    Some(Action::Invert),
];

const BIN_MENU: [Option<Action>; 8] = [
    Some(Action::Restore),
    None,
    Some(Action::SelectAll),
    Some(Action::Invert),
    None,
    Some(Action::DeleteForever),
    None,
    Some(Action::Undo),
];

impl Estiba {
    /// Whether the pane with the keys shows the Recycle Bin.
    pub fn in_bin(&self) -> bool {
        is_bin(&self.tab().dir)
    }

    /// Whether the pane with the keys shows the inside of an archive.
    pub fn in_archive(&self) -> bool {
        self.tab().packed
    }

    /// Whether `dir` is somewhere a pane can show that is not a folder on
    /// disk. This does not ask the disk: an archive counts once a pane has
    /// been in it.
    pub fn off_disk(&self, dir: &Path) -> bool {
        is_bin(dir) || self.special.archives.root_of(dir).is_some()
    }

    /// Whether a pane can show `dir`.
    pub fn can_show(&self, dir: &Path) -> bool {
        is_bin(dir) || opens(dir)
    }

    /// Whether Enter on `entry` goes into it as into a folder.
    pub fn opens_as_folder(&self, entry: &Entry) -> bool {
        goes_in(entry, self.in_archive())
    }

    /// What a pane on `dir` lists. The Recycle Bin and the inside of an
    /// archive come from memory, and are read behind the window.
    pub fn read_place(&mut self, dir: &Path) -> io::Result<Vec<Entry>> {
        if is_bin(dir) {
            self.special.bin.stale = true;
            return Ok(self.special.bin.entries());
        }
        let archives = &mut self.special.archives;
        let known = archives.root_of(dir).map(Path::to_path_buf);
        if known.is_none() {
            match files::read_dir(dir) {
                Ok(entries) => return Ok(entries),
                Err(error) if archive::locate(dir).is_none() => return Err(error),
                Err(_) => {}
            }
        }
        let located = match known {
            Some(root) => archive::inside(&root, dir).map(|inner| (root, inner)),
            None => archive::locate(dir),
        };
        let Some((root, inner)) = located else {
            return Err(io::ErrorKind::NotFound.into());
        };
        let stamp = stamp_of(&root);
        let opened = archives.open.entry(root.clone()).or_insert(Opened {
            listed: None,
            stamp,
            reading: false,
            stale: false,
        });
        // It changed on disk, or it could not be read and may be now.
        if opened.stamp != stamp || matches!(opened.listed, Some(Err(_))) {
            opened.stamp = stamp;
            opened.stale = true;
        }
        archives.listing(&root, &inner)
    }

    /// Why nothing can be put into the folder of the pane with the keys, when
    /// it is not a folder on disk.
    pub fn place_refuses(&self) -> Option<&'static str> {
        if self.in_bin() {
            Some("Nothing can be put into the Recycle Bin from here. Delete it where it is.")
        } else if self.in_archive() {
            Some("An archive is only read here. Nothing in it can be changed.")
        } else {
            None
        }
    }

    /// What the preview says of a file it shows nothing of, where the place
    /// has a say in it.
    pub fn place_note(&self) -> Option<&'static str> {
        self.in_archive()
            .then_some("In an archive. Extract it to open this file.")
    }

    /// Whether what is selected, or else what is under the cursor, can be
    /// unpacked: anything in an archive, and archives that are on this disk.
    pub fn can_extract(&self) -> bool {
        let targets = self.targets();
        !targets.is_empty()
            && (self.in_archive()
                || (!self.in_bin()
                    && targets
                        .iter()
                        .all(|entry| goes_in(entry, false) && !entry.is_dir)))
    }

    /// Makes one zip of what is selected, or else of what is under the
    /// cursor, in the folder of the pane. It runs in the queue of copies.
    pub fn compress(&mut self, cx: &mut Context<Self>) {
        let sources: Vec<PathBuf> = self.targets().into_iter().map(|entry| entry.path).collect();
        if sources.is_empty() {
            return;
        }
        let folder = self.tab().dir.clone();
        self.end_sweep(None);
        self.transfer(ops::Kind::Compress, sources, folder, cx);
    }

    /// Unpacks the archives that are selected, or else the one under the
    /// cursor, into the folder of the pane. In an archive, it unpacks what
    /// is selected there into the folder the archive is in.
    pub fn extract(&mut self, cx: &mut Context<Self>) {
        let targets = self.targets();
        if targets.is_empty() || self.in_bin() {
            return;
        }
        let dir = &self.tab().dir;
        let folder = if self.in_archive() {
            let root = self.special.archives.root_of(dir);
            root.and_then(Path::parent).map(Path::to_path_buf)
        } else if targets.iter().any(|entry| entry.cloud) {
            self.notice = Some(
                "An archive in the cloud is not extracted: Estiba does not download it. Open \
                 it or copy it, and it comes down."
                    .into(),
            );
            return;
        } else if !self.can_extract() {
            self.notice = Some("Only a zip, a 7z or a tar can be extracted.".into());
            return;
        } else {
            Some(dir.clone())
        };
        let Some(folder) = folder else {
            return;
        };
        let sources = targets.into_iter().map(|entry| entry.path).collect();
        self.end_sweep(None);
        self.transfer(ops::Kind::Extract, sources, folder, cx);
    }

    /// Whether the pane with the keys is somewhere with no folders to look
    /// below, which it then says.
    pub fn nothing_below(&mut self) -> bool {
        let place = name(&self.tab().dir);
        if let Some(place) = place {
            self.notice = Some(format!("The {place} has no folders to look below.").into());
        } else if self.in_archive() {
            self.notice = Some("Estiba does not look below a folder of an archive.".into());
        }
        place.is_some() || self.in_archive()
    }

    /// Whether `action` can run where the pane with the keys is, for the
    /// places that have a say in it.
    pub fn place_allows(&self, action: Action) -> Option<bool> {
        let across = matches!(action, Action::CopyAcross | Action::MoveAcross);
        if across && self.other_dir().is_some_and(|dir| self.off_disk(dir)) {
            return Some(false);
        }
        if self.in_archive() {
            let on_entry = self.tab().current().is_some();
            return match action {
                Action::Open | Action::Extract | Action::SelectAll | Action::Invert => {
                    Some(on_entry)
                }
                Action::Undo => None,
                _ => Some(false),
            };
        }
        if !self.in_bin() {
            return (action == Action::Restore).then_some(false);
        }
        let on_entry = self.tab().current().is_some();
        let free = !self.special.bin.busy && !self.deleting;
        Some(match action {
            Action::Restore | Action::Recycle | Action::DeleteForever => on_entry && free,
            Action::SelectAll | Action::Invert => on_entry,
            Action::Undo => return None,
            _ => false,
        })
    }

    /// The menu of a place that has its own.
    pub fn place_menu(&self) -> Option<Vec<Option<Action>>> {
        if self.in_archive() {
            return Some(ARCHIVE_MENU.to_vec());
        }
        self.in_bin().then(|| BIN_MENU.to_vec())
    }

    /// What the list says while it has nothing to show.
    pub fn empty_message(&self, tab: &Tab) -> String {
        let bin = &self.special.bin;
        if !tab.filter.is_empty() {
            format!("Nothing here matches \u{201c}{}\u{201d}.", tab.filter)
        } else if self.special.archives.reading(&tab.dir) {
            "Reading the archive\u{2026}".to_string()
        } else if !is_bin(&tab.dir) {
            "This folder is empty.".to_string()
        } else if let Some(error) = &bin.error {
            format!("The Recycle Bin could not be read: {error}")
        } else if bin.read {
            "The Recycle Bin is empty.".to_string()
        } else {
            "Reading the Recycle Bin\u{2026}".to_string()
        }
    }

    /// Opens the Recycle Bin in the pane with the keys, or goes back to
    /// where that pane was.
    pub fn toggle_bin(&mut self) {
        self.mode = crate::app::Mode::Browse;
        if self.in_bin() {
            self.go_back();
        } else {
            self.navigate(bin(), None);
        }
    }

    /// Run before every frame: reads the Recycle Bin again when it may have
    /// changed. The list is read only while a pane shows it, and how much it
    /// holds always, for the rail.
    pub fn sync_special(&mut self, cx: &mut Context<Self>) {
        self.sync_archives(cx);
        let bin = &mut self.special.bin;
        if bin.reading || (bin.asked && !bin.stale) {
            return;
        }
        bin.reading = true;
        bin.asked = true;
        bin.stale = false;
        let mut shown = false;
        Self::each_pane(&mut self.tabs, |tab| shown |= is_bin(&tab.dir));
        cx.spawn(async move |this, cx| {
            let (total, listed) = cx
                .background_spawn(async move {
                    let listed = shown.then(recycle::list);
                    (recycle::total(), listed)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.special.bin.reading = false;
                this.special.bin.total = total.or(this.special.bin.total);
                match listed {
                    Some(Ok(items)) => this.take_bin(items),
                    Some(Err(error)) => {
                        this.special.bin.error = Some(error.into());
                        this.special.bin.read = true;
                    }
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads the archives the panes are in, forgets the ones no pane is in
    /// any more, and reads the start of the file the preview waits for.
    fn sync_archives(&mut self, cx: &mut Context<Self>) {
        if self.special.archives.open.is_empty() {
            return;
        }
        let archives = &self.special.archives;
        let mut shown: HashSet<PathBuf> = HashSet::new();
        Self::each_pane(&mut self.tabs, |tab| {
            shown.extend(archives.root_of(&tab.dir).map(Path::to_path_buf));
        });
        let archives = &mut self.special.archives;
        archives.open.retain(|root, _| shown.contains(root));
        for (root, opened) in &mut archives.open {
            if opened.reading || (opened.listed.is_some() && !opened.stale) {
                continue;
            }
            opened.reading = true;
            opened.stale = false;
            let root = root.clone();
            cx.spawn(async move |this, cx| {
                let archive = root.clone();
                let (listed, stamp) = cx
                    .background_spawn(async move {
                        let stamp = stamp_of(&archive);
                        (list_archive(&archive), stamp)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.take_archive(&root, listed, stamp);
                    cx.notify();
                });
            })
            .detach();
        }

        if archives.peeking {
            return;
        }
        let Some(peek) = archives.peek.as_mut().filter(|peek| !peek.started) else {
            return;
        };
        peek.started = true;
        archives.peeking = true;
        let (path, name) = (peek.path.clone(), peek.name.clone());
        let (archive, inner) = (peek.archive.clone(), peek.inner.clone());
        cx.spawn(async move |this, cx| {
            let start = cx
                .background_spawn(async move {
                    archive::read(&archive, &inner, TEXT_PREVIEW_BYTES).ok()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let archives = &mut this.special.archives;
                archives.peeking = false;
                // The cursor went on to another file meanwhile.
                if archives.peek.as_ref().is_none_or(|peek| peek.path != path) {
                    cx.notify();
                    return;
                }
                archives.peek = None;
                let text = start.and_then(|bytes| crate::app::text_preview(bytes, &name));
                let tab = this.tab_mut();
                if let Some(text) = text
                    && tab.current().is_some_and(|entry| entry.path == path)
                {
                    tab.preview = text;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes in what an archive lists, in every pane that is in it. Each
    /// cursor stays on its entry.
    fn take_archive(
        &mut self,
        root: &Path,
        listed: Result<Vec<archive::Item>, String>,
        stamp: Stamp,
    ) {
        let archives = &mut self.special.archives;
        let Some(opened) = archives.open.get_mut(root) else {
            return;
        };
        opened.reading = false;
        opened.stale |= opened.stamp != stamp;
        opened.listed = Some(listed.map(Rc::new).map_err(SharedString::from));
        let archives = &self.special.archives;
        let measured = &self.sizes;
        let show_hidden = self.show_hidden;
        let order = (self.sort, self.sort_descending);
        Self::each_pane(&mut self.tabs, |tab| {
            let Some(inner) = archive::inside(root, &tab.dir) else {
                return;
            };
            // The column of the folder above, when that is in the archive too.
            let above = tab
                .dir
                .parent()
                .and_then(|above| archive::inside(root, above));
            if let Some(above) = above {
                let entries = archives.listing(root, &above).unwrap_or_default();
                tab.parent_cursor = entries.iter().position(|entry| entry.path == tab.dir);
                tab.parent = Rc::new(entries);
            }
            let keep = tab.cursor_path();
            let before = tab.cursor;
            match archives.listing(root, &inner) {
                Ok(entries) => {
                    tab.entries = Rc::new(entries);
                    tab.error = None;
                }
                Err(error) => {
                    tab.entries = Rc::new(Vec::new());
                    tab.error = Some(crate::app::read_error(&error).into());
                }
            }
            tab.selected
                .retain(|path| tab.entries.iter().any(|entry| &entry.path == path));
            Self::fill_sizes(tab, None, measured);
            tab.apply_filter(show_hidden, order);
            if let Some(keep) = keep {
                tab.put_cursor_on(&keep);
            }
            if tab.cursor != before {
                tab.show_cursor();
            }
        });
        if self.in_archive() {
            self.refresh_preview();
        }
    }

    /// Takes in a fresh reading of the Recycle Bin, in every pane that shows
    /// it. Each cursor stays on its item.
    fn take_bin(&mut self, items: Vec<recycle::Item>) {
        let bin = &mut self.special.bin;
        bin.by_id = items
            .iter()
            .enumerate()
            .map(|(index, item)| (item.id.clone(), index))
            .collect();
        bin.items = Rc::new(items);
        bin.read = true;
        bin.error = None;
        let entries = Rc::new(bin.entries());
        let measured = &self.sizes;
        let show_hidden = self.show_hidden;
        let order = (self.sort, self.sort_descending);
        Self::each_pane(&mut self.tabs, |tab| {
            if !is_bin(&tab.dir) {
                return;
            }
            let keep = tab.cursor_path();
            let before = tab.cursor;
            tab.entries = entries.clone();
            tab.error = None;
            tab.selected
                .retain(|path| entries.iter().any(|entry| &entry.path == path));
            Self::fill_sizes(tab, None, measured);
            tab.apply_filter(show_hidden, order);
            if let Some(keep) = keep {
                tab.put_cursor_on(&keep);
            }
            // The list keeps how far it is scrolled, and the item with the
            // cursor may now be somewhere else in it.
            if tab.cursor != before {
                tab.show_cursor();
            }
        });
        if self.in_bin() {
            self.refresh_preview();
        }
    }

    /// The items of the bin among what is selected, or under the cursor.
    fn bin_targets(&self) -> Vec<recycle::Item> {
        let bin = &self.special.bin;
        let tab = self.tab();
        let under_cursor = tab.current().map(|entry| &entry.path);
        let chosen: Vec<&PathBuf> = if tab.selected.is_empty() {
            under_cursor.into_iter().collect()
        } else {
            tab.entries
                .iter()
                .map(|entry| &entry.path)
                .filter(|path| tab.selected.contains(*path))
                .collect()
        };
        chosen
            .into_iter()
            .filter_map(|id| bin.item(id).cloned())
            .collect()
    }

    /// Puts what is selected in the Recycle Bin back where it was deleted
    /// from, in the background.
    pub fn restore_from_bin(&mut self, cx: &mut Context<Self>) {
        let items = self.bin_targets();
        if items.is_empty() || self.special.bin.busy {
            return;
        }
        self.special.bin.busy = true;
        self.notice = Some("Restoring\u{2026}".into());
        cx.spawn(async move |this, cx| {
            let restored = cx
                .background_spawn(async move { recycle::restore(&items) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.special.bin.busy = false;
                this.special.bin.stale = true;
                this.notice = Some(restore_notice(&restored).into());
                let back = restored.back.into_iter().map(|(_, path)| path).collect();
                this.files_appeared(back, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Deletes items of the Recycle Bin for good, after the dialog asked.
    pub fn purge_bin(&mut self, ids: Vec<PathBuf>, cx: &mut Context<Self>) {
        let items: Vec<recycle::Item> = ids
            .iter()
            .filter_map(|id| self.special.bin.item(id).cloned())
            .collect();
        if items.is_empty() || self.deleting {
            return;
        }
        self.release_media();
        self.deleting = true;
        self.notice = Some("Deleting\u{2026}".into());
        let started = SystemTime::now();
        cx.spawn(async move |this, cx| {
            let (items, gone, failure) = cx
                .background_spawn(async move {
                    let (gone, failure) = recycle::purge(&items);
                    (items, gone, failure)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.deleting = false;
                this.special.bin.stale = true;
                let logged: Vec<deleted::Item> = items
                    .iter()
                    .filter(|item| gone.contains(&item.id))
                    .map(|item| deleted::Item {
                        path: item.original(),
                        size: item.size,
                        is_dir: item.is_dir,
                    })
                    .collect();
                let freed: u64 = logged.iter().map(|item| item.size).sum();
                this.notice = Some(
                    match failure {
                        Some(reason) if gone.is_empty() => {
                            format!("Nothing was deleted: {reason}")
                        }
                        Some(reason) => format!(
                            "Deleted {} of {}. The rest stayed: {reason}",
                            gone.len(),
                            files::plural(items.len() as u64, "item", "items")
                        ),
                        None => format!(
                            "Deleted {}, {}, for good.",
                            files::plural(gone.len() as u64, "item", "items"),
                            files::format_size(freed)
                        ),
                    }
                    .into(),
                );
                this.log_deletion(started, true, logged, cx);
                this.refresh_drives();
                cx.notify();
            });
        })
        .detach();
    }
}

/// What an archive lists. One that is kept in the cloud is not read: that
/// would download it.
pub(crate) fn list_archive(archive: &Path) -> Result<Vec<archive::Item>, String> {
    let in_cloud =
        fs::metadata(archive).is_ok_and(|meta| meta.file_attributes() & NOT_ON_THIS_DISK != 0);
    if in_cloud {
        return Err(
            "This archive is in the cloud, not on this disk. Estiba does not download it to \
             look inside: open it, or copy it, and it comes down."
                .to_string(),
        );
    }
    archive::list(archive).map_err(|error| format!("This archive could not be read: {error}"))
}

fn restore_notice(restored: &recycle::Restored) -> String {
    let mut parts = Vec::new();
    let back = restored.back.len() as u64;
    if back > 0 {
        parts.push(format!(
            "Restored {}.",
            files::plural(back, "item", "items")
        ));
    }
    if restored.taken > 0 {
        parts.push(format!(
            "{} stayed in the Recycle Bin: something has {} where {}.",
            files::plural(restored.taken as u64, "item", "items"),
            if restored.taken == 1 {
                "its name"
            } else {
                "their names"
            },
            if restored.taken == 1 {
                "it was"
            } else {
                "they were"
            },
        ));
    }
    match restored.failures.as_slice() {
        [] => {}
        [(name, reason)] => parts.push(format!("{name} could not go back: {reason}")),
        [(_, reason), ..] => parts.push(format!(
            "{} items could not go back. First problem: {reason}",
            restored.failures.len()
        )),
    }
    if parts.is_empty() {
        parts.push("Nothing was restored.".to_string());
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bin_is_a_place_of_its_own() {
        assert!(is_bin(&bin()));
        assert!(is_bin(Path::new("shell:recyclebinfolder")));
        assert!(!is_bin(Path::new(r"C:\$Recycle.Bin")));
        assert_eq!(parent(&bin()), None);
        assert_eq!(
            parent(Path::new(r"C:\demo\notes")),
            Some(Path::new(r"C:\demo"))
        );
        assert_eq!(crumbs(&bin()), [("Recycle Bin".to_string(), bin())]);
        assert_eq!(crumbs(Path::new(r"C:\demo")).len(), 2);
    }

    #[test]
    fn enter_goes_into_an_archive_that_is_on_this_disk_and_not_in_another() {
        let entry = |name: &str, is_dir: bool, cloud: bool| Entry {
            name: name.to_string().into(),
            path: PathBuf::from(r"C:\demo").join(name),
            is_dir,
            size: 10,
            modified: None,
            hidden: false,
            cloud,
            category: Category::from_name(name),
        };
        assert!(goes_in(&entry("photos", true, false), false));
        assert!(goes_in(&entry("photos", true, false), true));
        assert!(goes_in(&entry("hold.zip", false, false), false));
        assert!(goes_in(&entry("hold.tar.gz", false, false), false));
        assert!(!goes_in(&entry("hold.zip", false, true), false));
        assert!(!goes_in(&entry("hold.zip", false, false), true));
        assert!(!goes_in(&entry("notes.txt", false, false), false));
    }

    #[test]
    fn a_folder_of_an_archive_lists_its_own_entries_with_folders_first() {
        let item = |path: &str, is_dir: bool, size: u64| archive::Item {
            path: path.to_string(),
            is_dir,
            size,
            modified: None,
            locked: false,
        };
        let items = [
            item("docs", true, 30),
            item("docs/b.md", false, 10),
            item("docs/pictures", true, 20),
            item("docs/pictures/chart.png", false, 20),
            item("readme.txt", false, 5),
        ];
        let root = Path::new(r"C:\demo\hold.zip");
        let top = packed_entries(root, &items, "");
        let names: Vec<&str> = top.iter().map(|entry| &*entry.name).collect();
        assert_eq!(names, ["docs", "readme.txt"]);
        assert_eq!((top[0].is_dir, top[0].size), (true, 30));
        let docs = packed_entries(root, &items, "docs");
        let names: Vec<&str> = docs.iter().map(|entry| &*entry.name).collect();
        assert_eq!(names, ["pictures", "b.md"]);
        assert_eq!(docs[1].path, root.join("docs").join("b.md"));
    }

    #[test]
    fn what_went_back_and_what_stayed_is_said_in_one_line() {
        let mut restored = recycle::Restored::default();
        assert_eq!(restore_notice(&restored), "Nothing was restored.");
        restored
            .back
            .push((PathBuf::from("id"), PathBuf::from("notes.txt")));
        restored.taken = 2;
        assert_eq!(
            restore_notice(&restored),
            "Restored 1 item. 2 items stayed in the Recycle Bin: something has their names where they were."
        );
    }

    #[test]
    fn items_list_with_folders_first_and_the_date_they_were_deleted() {
        let item = |name: &str, is_dir: bool, size: u64| recycle::Item {
            id: PathBuf::from(format!(r"C:\$Recycle.Bin\S-1\$R{name}")),
            name: name.to_string(),
            from: PathBuf::from(r"C:\demo"),
            deleted: SystemTime::UNIX_EPOCH,
            is_dir,
            size,
        };
        let bin = Bin {
            items: Rc::new(vec![
                item("b.txt", false, 5),
                item("album", true, 900),
                item("a.txt", false, 7),
            ]),
            ..Bin::default()
        };
        let entries = bin.entries();
        let names: Vec<&str> = entries.iter().map(|entry| &*entry.name).collect();
        assert_eq!(names, ["album", "a.txt", "b.txt"]);
        assert_eq!(entries[0].size, 900);
        assert_eq!(entries[0].modified, Some(SystemTime::UNIX_EPOCH));
    }
}
