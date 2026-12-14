//! Application state and everything that changes it. Drawing lives in the
//! `view_*` modules.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant, SystemTime},
};

use gpui::{
    AppContext as _, ClipboardItem, Context, FocusHandle, KeyDownEvent, ListAlignment, ListOffset,
    ListState, Modifiers, RenderImage, ScrollHandle, ScrollStrategy, SharedString, Task,
    UniformListScrollHandle, Window, point, px,
};

use crate::preview::{DocKind, Previews};
use crate::{
    archive,
    carry::{self, Carry},
    caution::Caution,
    cleanup::Cleanup,
    clip, commands,
    compare::Comparison,
    deleted,
    disk::{self, DiskView},
    far::Far,
    files::{self, Bookmark, Drive, Entry, Layout, SortKey},
    find::FindList,
    git::Git,
    instance,
    jump::Places,
    keys::Keys,
    lang::{t, tf, tn},
    media, mft, ops, outside, pack,
    palette::Palette,
    pdf,
    scan::{self, Progress, Scan},
    search::What,
    session,
    settings::{self, Choices, OnEnter, OnSpace, Session, Settings},
    shell,
    sizes::Sizes,
    special::{self, Special},
    sweep::Sweep,
    syntax,
    tags::Tags,
    theme::{
        Category, GRID_PAD, GRID_TILE_W, LIST_SHARE, PANE_MIN_W, PANE_SHARE, PARENT_MIN_W,
        PARENT_SHARE, PREVIEW_MIN_W, SPLIT_PREVIEW_SHARE, column_head_h, grid_row_h, rail_width,
        row_h, status_h, title_bar_h, toolbar_h,
    },
    thumb,
    treemap::{self, Tile},
    update::{self, Release, Track, Version},
    viewer::Viewer,
    watch::Watcher,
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
    /// Audio or video. What plays it is in [`Estiba::media`].
    Media,
    /// The pages of a PDF. Which is at the top, and their pictures, are in
    /// [`Estiba::pdf`].
    Pdf,
    Text {
        /// The rows of the text: its lines, and a line too long for one
        /// row as several.
        lines: Rc<Vec<SharedString>>,
        /// The number of the line each row starts, or none where the row
        /// goes on from the one before.
        numbers: Rc<Vec<u32>>,
        /// What to colour in each line.
        spans: Rc<Vec<Vec<syntax::Span>>>,
        language: Option<&'static str>,
        /// The file goes on, and no more of it will be read.
        truncated: bool,
        /// Where the text is, when its lines wrap.
        scroll: ListState,
        /// The line with the most letters, which says how far the others
        /// go when they do not wrap.
        longest: usize,
        /// The rest of the file, read as the view goes down to it.
        more: Option<More>,
    },
    /// A Markdown file as a page, the text of an Office document, or the
    /// specimen of a font. What was read of it is in [`Estiba::previews`].
    Document,
    /// What is at the top of an archive. What was read of it is in
    /// [`Estiba::previews`].
    Archive,
    /// The bytes of a file that has no other preview. What was read of them
    /// is in [`Estiba::previews`].
    Hex,
    /// An empty file.
    Other,
}

/// The PDF under the cursor: its pages one under the other, and the pictures
/// of the ones in view.
pub struct Pdf {
    pub path: PathBuf,
    /// The page at the top of the view, from zero.
    pub page: u32,
    /// Nought until the document has been opened.
    pub pages: u32,
    /// Width and height of the paper of that page, in millimetres.
    pub paper: (f32, f32),
    pub failed: Option<&'static str>,
    /// Width and height of every page, in 96ths of an inch. A long document
    /// is measured only so far: the rest count as the first page until they
    /// are drawn.
    sizes: Vec<(f32, f32)>,
    pub scroll: ListState,
    /// The width the list has, and how many pixels one of its units takes,
    /// as of the last draw.
    pub room: Rc<Cell<(f32, f32)>>,
    /// The width the heights of the list were worked out for.
    laid_for: f32,
    /// Whether the document has been asked how long it is.
    asked: bool,
    pictures: HashMap<u32, PagePicture>,
    /// The pages the list drew last: the ones in view and their neighbours.
    wanted: Vec<u32>,
    /// The pages Windows could not draw, which are not tried again.
    blank: HashSet<u32>,
}

struct PagePicture {
    picture: Arc<RenderImage>,
    /// The width in pixels it was asked for, which a large page falls short
    /// of.
    asked: u32,
    bytes: usize,
}

impl Pdf {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            page: 0,
            pages: 0,
            paper: (0., 0.),
            failed: None,
            sizes: Vec::new(),
            scroll: ListState::new(0, ListAlignment::Top, px(PDF_OVERDRAW)),
            room: Rc::new(Cell::new((0., 0.))),
            laid_for: 0.,
            asked: false,
            pictures: HashMap::new(),
            wanted: Vec::new(),
            blank: HashSet::new(),
        }
    }

    /// How tall a page is in a list as wide as `width`.
    pub fn height_of(&self, index: u32, width: f32) -> f32 {
        let (across, down) = self.sizes.get(index as usize).copied().unwrap_or((1., 1.));
        (width * down.max(1.) / across.max(1.)).round().max(1.)
    }

    pub fn picture_of(&self, index: u32) -> Option<Arc<RenderImage>> {
        self.pictures.get(&index).map(|page| page.picture.clone())
    }

    /// The list is about to show this page, or keeps it ready next to the
    /// ones it shows.
    pub fn want(&mut self, index: u32) {
        if !self.wanted.contains(&index) {
            self.wanted.push(index);
        }
    }

    /// The width in pixels a page is drawn at for the room there is.
    fn pixels_across(&self) -> u32 {
        let (width, scale) = self.room.get();
        (width * scale).round().max(0.) as u32
    }

    /// The page to draw next: the wanted one nearest the top of the view
    /// that has no picture of the right width, and of two as near the one
    /// below.
    fn next_to_draw(&self) -> Option<u32> {
        let across = self.pixels_across();
        let top = self.page;
        self.wanted
            .iter()
            .copied()
            .filter(|index| !self.blank.contains(index))
            .filter(|index| {
                self.pictures
                    .get(index)
                    .is_none_or(|page| page.asked != across)
            })
            .min_by_key(|&index| {
                if index >= top {
                    (index - top) * 2
                } else {
                    (top - index) * 2 + 1
                }
            })
    }

    /// Lets go of the pictures furthest from the view while they take more
    /// memory than allowed. The ones the list wants stay.
    fn forget_far_pictures(&mut self) -> Vec<Arc<RenderImage>> {
        let mut dropped = Vec::new();
        let mut held: usize = self.pictures.values().map(|page| page.bytes).sum();
        while held > PDF_PICTURES_BYTES {
            let top = self.page;
            let furthest = self
                .pictures
                .keys()
                .copied()
                .filter(|index| !self.wanted.contains(index))
                .max_by_key(|index| index.abs_diff(top));
            let Some(page) = furthest.and_then(|index| self.pictures.remove(&index)) else {
                break;
            };
            held -= page.bytes;
            dropped.push(page.picture);
        }
        dropped
    }
}

/// The audio or video file under the cursor, and what is known about it.
pub struct Media {
    pub path: PathBuf,
    player: media::Player,
    /// As of the last frame that was drawn.
    pub state: media::State,
    /// The newest video frame, or the cover of an audio file.
    pub picture: Option<Arc<RenderImage>>,
    /// The track the pointer is dragging along, if any.
    pub sliding: Option<Slider>,
    /// Play as soon as it has loaded: it was opened before it had.
    play_soon: bool,
    /// Keep drawing until then: an answer to a command is on its way.
    awake_until: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Slider {
    Position,
    Volume,
}

const SEEK_STEP: f64 = 10.;
/// The most pixels one page of a PDF is drawn with. A page wider than that
/// allows is drawn smaller and stretched.
const PDF_PAGE_PIXELS: u32 = 6_000_000;
/// The memory the pictures of one PDF may take before the ones far from the
/// view are let go.
const PDF_PICTURES_BYTES: usize = 128 << 20;
/// How far above and below the view pages are kept drawn, which is a page or
/// two in a pane beside the list.
const PDF_OVERDRAW: f32 = 600.;
/// How many pages of a PDF are measured when it opens. Asking a page its size
/// takes Windows a moment, and a document seldom changes paper that far in.
const PDF_PAGES_MEASURED: u32 = 2000;
const VOLUME_STEP: f64 = 0.1;
/// The longer side of a thumbnail, in pixels: sharp on a screen at twice the
/// scale.
const THUMB_SIDE: u32 = 192;
const THUMBS_AT_ONCE: usize = 4;
/// How many thumbnails stay in memory. Each is at most 144 KB.
const THUMBS_KEPT: usize = 600;

/// How long a burst of changes gets to finish before the folder is read.
const WATCH_SETTLE: Duration = Duration::from_millis(200);
/// A scan takes in what changed on disk this long after it hears of it, and
/// later when taking in the last changes was slow.
const SCAN_SETTLE: Duration = Duration::from_secs(1);

/// A drive that is listened to, and the task that takes in what it reports.
struct Watched {
    watcher: Watcher,
    _reader: Task<()>,
    _scan_reader: Task<()>,
}

/// How far the pointer moves before a press becomes a box.
const BAND_SLACK: f32 = 4.;

/// A box dragged over a pane, which selects what it touches.
pub struct Band {
    pub left: bool,
    /// Where the drag began: across and down from the first entry of the
    /// list, however far the list is scrolled.
    pub from: (f32, f32),
    /// Where the pointer is, in the window.
    pub to: (f32, f32),
    /// What stays selected whatever the box touches: with Ctrl held, what
    /// was selected before.
    kept: HashSet<PathBuf>,
    /// The pointer has gone far enough to mean a box, not a click.
    pub drawn: bool,
    on_entry: bool,
    /// The entry the press took hold of, which a drag carries out of the
    /// window in place of drawing a box.
    grabbed: Option<PathBuf>,
}

struct Thumb {
    /// When the file it was made from last changed.
    modified: Option<SystemTime>,
    /// `None` while Windows is asked, and for a file it has no picture of.
    picture: Option<Arc<RenderImage>>,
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
    /// Where a range being selected starts, as a place in `view`.
    anchor: Option<usize>,
    pub parent: Rc<Vec<Entry>>,
    pub parent_cursor: Option<usize>,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
    pub filter: String,
    pub error: Option<SharedString>,
    pub preview: Preview,
    pub layout: Layout,
    /// The layout to go back to on leaving a place that has its own, such
    /// as the Recycle Bin.
    layout_elsewhere: Option<Layout>,
    /// It shows the inside of an archive: its entries come with their
    /// sizes, and none of them is a file on disk.
    pub packed: bool,
    /// How many entries one line of the list holds: one, or as many
    /// thumbnails as fit across the pane.
    pub across: usize,
    pub scroll: UniformListScrollHandle,
    pub parent_scroll: UniformListScrollHandle,
    /// Where the cursor was the last time each folder was open.
    places: HashMap<PathBuf, PathBuf>,
    /// The pane beside this one, when the tab shows two. This one has the
    /// keys, and everything that acts on a tab acts on it.
    pub other: Option<Box<Tab>>,
    /// Whether `other` is the pane on the left.
    pub other_on_left: bool,
    /// A look through the folder and all below it, when what it found is
    /// what `entries` holds.
    pub sweep: Option<Sweep>,
}

impl Tab {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Tab {
            dir,
            entries: Rc::new(Vec::new()),
            view: Vec::new(),
            sizes: Vec::new(),
            folder_total: 0,
            cursor: 0,
            selected: HashSet::new(),
            anchor: None,
            parent: Rc::new(Vec::new()),
            parent_cursor: None,
            back: Vec::new(),
            forward: Vec::new(),
            filter: String::new(),
            error: None,
            preview: Preview::Empty,
            layout: Layout::default(),
            layout_elsewhere: None,
            packed: false,
            across: 1,
            scroll: UniformListScrollHandle::new(),
            parent_scroll: UniformListScrollHandle::new(),
            places: HashMap::new(),
            other: None,
            other_on_left: false,
            sweep: None,
        }
    }

    /// A fresh tab on the same folder, laid out the same way.
    fn twin(&self) -> Tab {
        Tab {
            layout: self.layout,
            layout_elsewhere: self.layout_elsewhere,
            across: self.across,
            ..Tab::new(self.dir.clone())
        }
    }

    pub fn show_cursor(&self) {
        self.scroll
            .scroll_to_item(self.cursor / self.across, ScrollStrategy::Top);
    }

    /// What the tab strip calls the tab: both folders when it shows two.
    pub fn label(&self) -> String {
        match &self.other {
            Some(other) if self.other_on_left => format!("{} | {}", other.title(), self.title()),
            Some(other) => format!("{} | {}", self.title(), other.title()),
            None => self.title(),
        }
    }

    /// Changes places with the pane beside, which gets the keys. Says
    /// whether there was one.
    fn swap_panes(&mut self) -> bool {
        let Some(mut other) = self.other.take() else {
            return false;
        };
        std::mem::swap(self, &mut *other);
        self.other_on_left = !other.other_on_left;
        self.other = Some(other);
        true
    }

    pub fn title(&self) -> String {
        if let Some(name) = special::name(&self.dir) {
            return name.to_string();
        }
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

    /// What the cursor is on, or was on when the folder was last read: a
    /// tab that has not come to the front yet has read nothing.
    /// Whether this is the folder the pane with the keys is in. Windows does
    /// not tell `d:\photos` from `D:\Photos`.
    pub fn shows(&self, folder: &Path) -> bool {
        self.dir == folder
            || self
                .dir
                .as_os_str()
                .eq_ignore_ascii_case(folder.as_os_str())
    }

    pub fn cursor_path(&self) -> Option<PathBuf> {
        self.current()
            .map(|entry| entry.path.clone())
            .or_else(|| self.places.get(&self.dir).cloned())
    }

    /// Rebuilds `view`: what passes the filter, in the chosen order. `sizes`
    /// has to be filled first, since it is one of the orders.
    pub(crate) fn apply_filter(&mut self, show_hidden: bool, (key, descending): (SortKey, bool)) {
        let needle = self.filter.to_lowercase();
        self.view = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| show_hidden || !entry.hidden)
            .filter(|(_, entry)| needle.is_empty() || entry.name.to_lowercase().contains(&needle))
            .map(|(index, _)| index)
            .collect();
        // A folder is read in the order of its names. What a look finds
        // comes in no order at all.
        if (key, descending) != (SortKey::Name, false) || self.sweep.is_some() {
            let (entries, sizes) = (&self.entries, &self.sizes);
            let row = |index: usize| (&entries[index], sizes.get(index).copied().flatten());
            self.view
                .sort_by(|&a, &b| files::compare_entries(key, descending, row(a), row(b)));
        }
        self.cursor = self.cursor.min(self.view.len().saturating_sub(1));
        self.anchor = None;
    }

    /// Where the list is in the window, as it was last drawn: its left, its
    /// top and its bottom, and how far it is scrolled, which is negative.
    pub fn list_frame(&self) -> (f32, f32, f32, f32) {
        let handle = &self.scroll.0.borrow().base_handle;
        let bounds = handle.bounds();
        (
            bounds.left().into(),
            bounds.top().into(),
            bounds.bottom().into(),
            handle.offset().y.into(),
        )
    }

    /// The places in `view` that a box touches. Its corners are across and
    /// down from the first entry of the list, in a pane `width` wide.
    fn touched(&self, width: f32, a: (f32, f32), b: (f32, f32)) -> Vec<usize> {
        // The first and the last of the lines or columns a stretch covers.
        let span = |from: f32, to: f32, size: f32, count: usize| {
            let (low, high) = (from.min(to), from.max(to));
            let first = (low / size).floor().max(0.) as usize;
            (high >= 0. && first < count).then(|| first..=((high / size) as usize).min(count - 1))
        };
        let (line, columns) = if self.layout == Layout::Grid {
            let tile = (width - 2. * GRID_PAD) / self.across as f32;
            let columns = span(a.0 - GRID_PAD, b.0 - GRID_PAD, tile, self.across);
            (grid_row_h(), columns)
        } else {
            (row_h(), Some(0..=0))
        };
        let lines = span(a.1, b.1, line, self.view.len().div_ceil(self.across));
        let (Some(lines), Some(columns)) = (lines, columns) else {
            return Vec::new();
        };
        lines
            .flat_map(|line| {
                columns
                    .clone()
                    .map(move |column| line * self.across + column)
            })
            .filter(|&place| place < self.view.len())
            .collect()
    }

    pub(crate) fn put_cursor_on(&mut self, path: &Path) {
        if let Some(position) = self
            .view
            .iter()
            .position(|&index| self.entries[index].path == path)
        {
            self.cursor = position;
        }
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
    /// Why to think twice: it belongs to Windows, or a program has it open.
    pub cautions: Vec<Caution>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    Filter,
    /// What the scan is narrowed to, in disk usage.
    ScanFilter,
    Path,
    /// The name of the entry under the cursor, edited in its row.
    Rename,
    /// One of the two fields that rename several at once.
    Bulk,
    /// What to look for below the open folder.
    Search,
}

pub struct Input {
    pub kind: InputKind,
    pub text: String,
    /// Where typing goes: a byte offset into `text`.
    pub caret: usize,
    /// The other end of the selection, which the next key replaces.
    pub anchor: Option<usize>,
}

impl Input {
    fn new(kind: InputKind, text: String) -> Self {
        Input {
            kind,
            caret: text.len(),
            anchor: None,
            text,
        }
    }

    /// With everything before `caret` selected, so that typing replaces it.
    pub(crate) fn selected(kind: InputKind, text: String, caret: usize) -> Self {
        Input {
            kind,
            caret,
            anchor: Some(0),
            text,
        }
    }

    pub fn selection(&self) -> Option<std::ops::Range<usize>> {
        let anchor = self.anchor.filter(|&anchor| anchor != self.caret)?;
        Some(anchor.min(self.caret)..anchor.max(self.caret))
    }

    /// Deletes the selection. Returns whether there was one.
    fn cut_selection(&mut self) -> bool {
        let selection = self.selection();
        self.anchor = None;
        match selection {
            Some(range) => {
                self.caret = range.start;
                self.text.replace_range(range, "");
                true
            }
            None => false,
        }
    }

    fn step(&self, forward: bool) -> usize {
        if forward {
            self.text[self.caret..]
                .chars()
                .next()
                .map_or(self.caret, |c| self.caret + c.len_utf8())
        } else {
            self.text[..self.caret]
                .chars()
                .next_back()
                .map_or(0, |c| self.caret - c.len_utf8())
        }
    }

    fn insert(&mut self, text: &str) {
        self.cut_selection();
        self.text.insert_str(self.caret, text);
        self.caret += text.len();
    }
}

/// What Ctrl+V will put into the folder you are in: the files on the
/// Windows clipboard, whichever program put them there.
pub struct Clip {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
    /// Estiba put them there, so Esc may take them off again.
    pub own: bool,
}

/// A copy or a move, running or waiting its turn.
pub struct Job {
    id: u64,
    pub kind: ops::Kind,
    pub count: usize,
    /// Where the items are going.
    pub folder: PathBuf,
    pub progress: Arc<ops::Progress>,
    /// Held by the user until they let it go on.
    pub paused: bool,
    /// Its turn has come at least once.
    pub started: bool,
    sources: Vec<PathBuf>,
    /// The folder each source goes into, when they do not all go into
    /// `folder`.
    into: Vec<PathBuf>,
    clash: ops::Clash,
}

/// A copy or a move that found names taken where it is going, and waits to
/// hear what to do about them.
pub struct ClashAsk {
    pub kind: ops::Kind,
    pub count: usize,
    sources: Vec<PathBuf>,
    pub folder: PathBuf,
    /// What is there under those names.
    pub taken: Vec<PathBuf>,
    /// Which answer has the focus, as a place in `CLASH_ANSWERS`.
    pub focused: usize,
}

/// The answers to a clash in the order of their buttons. `None` calls the
/// copy off. The last has the focus when the question opens.
pub const CLASH_ANSWERS: [Option<ops::Clash>; 4] = [
    None,
    Some(ops::Clash::Skip),
    Some(ops::Clash::Replace),
    Some(ops::Clash::KeepBoth),
];

/// Several names being changed at once, in a dialog.
pub struct BulkRename {
    paths: Vec<PathBuf>,
    /// The name each one has, and whether it is a folder, in the order of
    /// the list.
    pub old: Vec<(String, bool)>,
    /// The other names in the folder, in lower case.
    others: HashSet<String>,
    pub find: String,
    pub with: String,
    /// Which of the two has the keys: 0 is what to find.
    pub field: usize,
    pub new: Vec<String>,
    pub problems: Vec<Option<&'static str>>,
}

impl BulkRename {
    pub fn changes(&self, index: usize) -> bool {
        self.old[index].0 != self.new[index]
    }

    pub fn changing(&self) -> usize {
        (0..self.old.len())
            .filter(|&index| self.changes(index))
            .count()
    }

    pub fn blocked(&self) -> usize {
        self.problems.iter().flatten().count()
    }
}

/// Something Ctrl+Z can take back.
enum Undo {
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    /// Old and new path of each one of several renamed together.
    Renames(Vec<(PathBuf, PathBuf)>),
    NewFolder(PathBuf),
    /// Where each item came from and where it went.
    Transfer {
        kind: ops::Kind,
        pairs: Vec<(PathBuf, PathBuf)>,
    },
    Recycle {
        paths: Vec<PathBuf>,
        at: SystemTime,
    },
}

/// Files that changed under Estiba's own hands, so that every view can
/// follow without reading the disk again.
#[derive(Default)]
struct Change {
    gone: Vec<PathBuf>,
    appeared: Vec<PathBuf>,
    /// Old and new path of what was renamed or moved. Marks and tabs follow.
    renamed: Vec<(PathBuf, PathBuf)>,
    select: Option<PathBuf>,
}

/// What can be done to the files in browse, from a key or from the menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    /// In Estiba when it can show the file, and as Windows opens it when not.
    Open,
    /// In the program Windows opens the file with.
    OpenOutside,
    /// With a program the user picks from the ones Windows knows.
    OpenWith,
    Copy,
    Cut,
    Paste,
    /// Straight into the folder of the other pane.
    CopyAcross,
    MoveAcross,
    Rename,
    NewFolder,
    /// Into a zip in the folder.
    Compress,
    /// Out of an archive, into the folder.
    Extract,
    Mark,
    Recycle,
    DeleteForever,
    Undo,
    Reveal,
    /// The menu Explorer has for it, drawn by Windows.
    ShellMenu,
    /// Out of the Recycle Bin, back to where it was deleted from.
    Restore,
    Checksums,
    Tags,
    /// The paths of the files, as text on the clipboard.
    CopyPath,
    /// A terminal in the open folder.
    Terminal,
    /// The sheet Windows has for the files.
    Properties,
    /// Keeps what is under the cursor in the rail, or takes it out.
    Pin,
    SelectAll,
    /// Selects what is not selected, and lets go of what is.
    Invert,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::Open => t("Open"),
            Action::OpenOutside => t("Open in its program"),
            Action::OpenWith => t("Open with\u{2026}"),
            Action::Copy => t("Copy"),
            Action::Cut => t("Cut"),
            Action::Paste => t("Paste"),
            Action::CopyAcross => t("Copy to other pane"),
            Action::MoveAcross => t("Move to other pane"),
            Action::Rename => t("Rename"),
            Action::NewFolder => t("New folder"),
            Action::Compress => t("Compress to zip"),
            Action::Extract => t("Extract here"),
            Action::Mark => t("Mark for deletion"),
            Action::Recycle => t("Move to Recycle Bin"),
            Action::DeleteForever => t("Delete permanently"),
            Action::Undo => t("Undo"),
            Action::Reveal => t("Show in Explorer"),
            Action::ShellMenu => t("Windows menu"),
            Action::Restore => t("Restore"),
            Action::Checksums => t("Checksums"),
            Action::Tags => t("Tags"),
            Action::CopyPath => t("Copy path"),
            Action::Terminal => t("Open a terminal here"),
            Action::Properties => t("Properties"),
            Action::Pin => t("Pin to the rail"),
            Action::SelectAll => t("Select all"),
            Action::Invert => t("Invert selection"),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Action::Open => "Enter",
            Action::OpenOutside => "O",
            Action::OpenWith => "Shift+Enter",
            Action::Copy => "Ctrl+C",
            Action::Cut => "Ctrl+X",
            Action::Paste => "Ctrl+V",
            Action::CopyAcross => "Ctrl+Shift+C",
            Action::MoveAcross => "Ctrl+Shift+X",
            Action::Rename => "F2",
            Action::NewFolder => "Ctrl+Shift+N",
            Action::Compress => "Z",
            Action::Extract => "E",
            Action::Mark => "M",
            Action::Recycle => "Del",
            Action::DeleteForever => "Shift+Del",
            Action::Undo => "Ctrl+Z",
            Action::Reveal => "",
            Action::ShellMenu => "Shift+F10",
            Action::Restore => "R",
            Action::Checksums => "#",
            Action::Tags => "T",
            Action::CopyPath => "Y",
            Action::Terminal => "Ctrl+Shift+T",
            Action::Properties => "Alt+Enter",
            Action::Pin => "B",
            Action::SelectAll => "Ctrl+A",
            Action::Invert => "Ctrl+I",
        }
    }
}

/// The menu a right click opens. `None` is a dividing line.
pub struct Menu {
    pub x: f32,
    pub y: f32,
    pub items: Vec<Option<Action>>,
    pub focused: usize,
    /// A window too short for the whole menu scrolls it.
    pub scroll: ScrollHandle,
}

const MENU: [Option<Action>; 33] = [
    Some(Action::Open),
    Some(Action::OpenOutside),
    Some(Action::OpenWith),
    Some(Action::Reveal),
    Some(Action::ShellMenu),
    Some(Action::Terminal),
    Some(Action::Checksums),
    Some(Action::Tags),
    Some(Action::Pin),
    None,
    Some(Action::Copy),
    Some(Action::Cut),
    Some(Action::Paste),
    Some(Action::CopyPath),
    Some(Action::CopyAcross),
    Some(Action::MoveAcross),
    None,
    Some(Action::Rename),
    Some(Action::NewFolder),
    None,
    Some(Action::Compress),
    Some(Action::Extract),
    None,
    Some(Action::SelectAll),
    Some(Action::Invert),
    None,
    Some(Action::Mark),
    Some(Action::Recycle),
    Some(Action::DeleteForever),
    None,
    Some(Action::Undo),
    None,
    Some(Action::Properties),
];

/// The dialog that asks before deleting for good, and before anything that
/// carries a warning goes to the Recycle Bin. Cancel has the focus when it
/// opens.
pub struct Confirm {
    pub paths: Vec<PathBuf>,
    pub total: u64,
    pub permanently: bool,
    /// What deserves care among `paths`.
    pub cautions: Vec<(PathBuf, Caution)>,
    pub checked: Checked,
    pub on_delete_button: bool,
    /// The place that has no Recycle Bin, when that is why this asks.
    pub no_bin: Option<String>,
}

/// How far the look for warnings has got.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Checked {
    NotYet,
    Looking,
    Done,
}

pub struct Scanning {
    pub root: PathBuf,
    pub progress: Arc<Progress>,
    /// Bytes in use on the volume, when the scan covers a whole drive.
    pub expected: Option<u64>,
    /// What was on show before this scan's first results took its place. It
    /// comes back when the scan is stopped.
    pub before: Option<Shown>,
    /// What was deleted while the scan ran. The walk may have counted it
    /// already.
    gone: Vec<PathBuf>,
}

pub struct Shown {
    scan: Option<Arc<Scan>>,
    free: u64,
    opened_from: Option<PathBuf>,
}

pub enum UpdateState {
    /// Nothing to say.
    Idle,
    Downloading {
        version: Version,
        progress: Arc<update::Progress>,
    },
    /// Downloaded and checked against the release's checksums.
    Ready {
        version: Version,
        file: PathBuf,
    },
    /// A newer version is out, but the folder of the exe cannot be written to.
    Blocked {
        version: Version,
    },
    Failed {
        message: SharedString,
    },
    Restarting,
}

/// A control of the About panel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UpdateAction {
    Track(Track),
    Check,
    Restart,
    ReleasePage,
}

pub struct Updates {
    /// The version of this exe, when it came from a release and so updates
    /// itself.
    pub running: Option<Version>,
    pub track: Track,
    pub state: UpdateState,
    pub checking: bool,
    pub checked: Option<SystemTime>,
    /// Why the last check got no answer. Shown in the About panel only: being
    /// offline is not worth interrupting anyone for.
    pub check_error: Option<SharedString>,
    /// The About panel, when open: which of its controls has the focus.
    pub panel: Option<usize>,
    failures: u32,
    /// The track changed while a check or a download was under way.
    recheck: bool,
    /// The last answer from GitHub and its ETag, so the next check can ask
    /// whether anything changed.
    feed: Option<(Track, Option<String>, Rc<Vec<Release>>)>,
}

const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(2 * 60 * 60);
const UPDATE_RETRY_AFTER: Duration = Duration::from_secs(10 * 60);
/// Tells a restarted Estiba to pick up the session its predecessor saved.
const RESTORE_FLAG: &str = "--restore-session";

/// What Estiba was started with: whether it takes the place of a copy that
/// restarted itself, and the folder to open.
pub fn started_with() -> (bool, Option<PathBuf>) {
    let argument = std::env::args_os().nth(1);
    let restarted = argument.as_ref().is_some_and(|flag| flag == RESTORE_FLAG);
    // A copy that is already running does not share this one's folder, so a
    // relative path is settled here.
    let asked = argument
        .and_then(|path| std::path::absolute(shell::folder_named(&path)).ok())
        .filter(|path| special::opens(path));
    (restarted, asked)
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
    /// The folders cloud storage keeps on this computer.
    pub clouds: Vec<crate::cloud::Folder>,
    pub bookmarks: Vec<Bookmark>,
    pub show_hidden: bool,
    pub input: Option<Input>,
    pub notice: Option<SharedString>,
    pub sort: SortKey,
    pub sort_descending: bool,
    pub clipboard: Option<Clip>,
    /// The state of the Windows clipboard when `clipboard` was last read
    /// from it or written to it.
    clipboard_seen: u32,
    /// Copies and moves in the order they were asked for. The first that is
    /// not paused runs, and the rest wait.
    pub jobs: Vec<Job>,
    next_job: u64,
    /// The timer that redraws the progress of a running copy is going.
    ticking: bool,
    /// The list of copies is open, with the cursor on this one.
    pub queue_panel: Option<usize>,
    pub clash: Option<ClashAsk>,
    pub bulk: Option<BulkRename>,
    pub menu: Option<Menu>,
    undo: Vec<Undo>,
    pub media: Option<Media>,
    /// How loud previews play, from 0 to 1.
    pub volume: f64,
    /// What `M` in the volume control goes back to.
    volume_before_mute: f64,
    pub band: Option<Band>,
    /// A box has just been let go, and the click that comes with letting go
    /// is not one.
    band_ended: bool,
    /// The preview lists all that is known of a file under what it shows.
    pub preview_facts: bool,
    /// A line of text longer than the preview goes on below.
    pub wrap_text: bool,
    /// The preview has the whole view, and the lists are away.
    pub wide: bool,
    /// A page that is written as text shows as that text.
    pub as_source: bool,
    pub pdf: Option<Pdf>,
    /// A page is being drawn. One at a time: the cursor can run past many.
    pdf_drawing: bool,
    /// Pictures GPUI still holds a texture for, to be let go on the next draw.
    pub old_pictures: Vec<Arc<RenderImage>>,
    /// How wide the window was at the last draw.
    pub width: f32,
    thumbs: HashMap<PathBuf, Thumb>,
    /// The order the thumbnails were asked for, so that the oldest go first.
    thumb_order: VecDeque<PathBuf>,
    thumbs_loading: usize,
    watching: Vec<Watched>,
    /// Drives that cannot be listened to, so that each is asked only once.
    unwatched: HashSet<PathBuf>,

    pub marks: Vec<Mark>,
    pub marked_paths: HashSet<PathBuf>,
    pub deletion_cursor: usize,
    pub deletion_scroll: UniformListScrollHandle,
    pub confirm: Option<Confirm>,
    pub deleting: bool,

    pub scan: Option<Arc<Scan>>,
    pub disk: DiskView,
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

    pub updates: Updates,
    pub cleanup: Cleanup,
    pub previews: Previews,
    pub session: session::Kept,
    pub sizes: Sizes,
    pub far: Far,
    pub git: Git,
    pub tags: Tags,
    /// The picture that fills the window, when one does.
    pub viewer: Option<Viewer>,
    pub places: Places,
    pub find: Option<FindList>,
    pub compare: Option<Comparison>,
    /// Whether a look below a folder is for text in the files, not names.
    pub search_contents: bool,
    pub palette: Option<Palette>,
    /// The keys the user gave a command in place of its own.
    pub keys: Keys,
    /// What the settings dialog changes, as it is on disk.
    pub choices: Choices,
    /// The row of the settings dialog that has the keys, while it is open.
    pub settings_dialog: Option<usize>,
    /// Whether Estiba is in Explorer's menu and is what opens folders, as
    /// the registry had it when the settings dialog last asked.
    pub shell: Option<shell::State>,
    /// While a change to that is being written.
    pub shell_busy: bool,
    pub special: Special,
    pub carry: Carry,
}

pub const TEXT_PREVIEW_BYTES: usize = 256 * 1024;
const TEXT_PREVIEW_LINES: usize = 4000;
/// How far into a file its text is read as the view goes down. Past it the
/// preview says that it has the start.
const TEXT_MOST_BYTES: u64 = 64 << 20;
/// How many lines before the last one it has the view asks for the next.
pub const TEXT_AHEAD: usize = 400;
/// How long a row of a text may be. A line longer than this goes on in the
/// next row: one row of hundreds of thousands of letters holds up the
/// window while it is laid out.
const TEXT_ROW_BYTES: usize = 2000;

/// What is left to read of a text whose preview has the start.
pub struct More {
    path: PathBuf,
    /// Where in the file the next row starts.
    at: u64,
    /// Whether that row goes on from the last one here.
    open: bool,
    language: Option<&'static syntax::Language>,
    carry: syntax::Carry,
    asked: bool,
}

/// The lines that follow the ones a preview has.
struct Next {
    lines: Vec<SharedString>,
    starts: Vec<bool>,
    spans: Vec<Vec<syntax::Span>>,
    at: u64,
    open: bool,
    carry: syntax::Carry,
    ended: bool,
}

impl Estiba {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (restarted, asked) = started_with();
        let mut session = Session::load();
        if !restarted {
            session.marks.clear();
        }
        let settings = Settings::load();
        crate::look::wear(settings.choices.theme, cx);
        crate::theme::set_text_size(settings.choices.text_size.percent());
        crate::lang::speak(settings.choices.language.as_deref());
        let session = session.starting(&settings.choices, restarted);
        let (mut tabs, active, far) = Self::tabs_to_open(&session, asked);
        let running = Version::parse(update::RUNNING).filter(|_| update::ENABLED);
        for tab in &mut tabs {
            tab.layout = settings.layout;
            if let Some(other) = &mut tab.other {
                other.layout = settings.layout;
            }
        }
        let track = settings.update_track.unwrap_or_else(|| {
            running
                .as_ref()
                .map_or(Track::Stable, |version| version.track())
        });

        let mut app = Estiba {
            focus: cx.focus_handle(),
            mode: Mode::Browse,
            active,
            tabs,
            drives: files::drives(false),
            clouds: crate::cloud::folders(),
            bookmarks: files::bookmarks(),
            show_hidden: false,
            input: None,
            notice: None,
            sort: settings.sort,
            sort_descending: settings.sort_descending,
            media: None,
            volume: settings.volume.clamp(0., 1.),
            volume_before_mute: 1.,
            band: None,
            band_ended: false,
            preview_facts: settings.preview_facts,
            wrap_text: settings.wrap_text,
            wide: false,
            as_source: false,
            pdf: None,
            pdf_drawing: false,
            old_pictures: Vec::new(),
            viewer: None,
            choices: settings.choices.clone(),
            settings_dialog: None,
            shell: None,
            shell_busy: false,
            width: 0.,
            thumbs: HashMap::new(),
            thumb_order: VecDeque::new(),
            thumbs_loading: 0,
            watching: Vec::new(),
            unwatched: HashSet::new(),
            clipboard: None,
            clipboard_seen: 0,
            jobs: Vec::new(),
            next_job: 0,
            ticking: false,
            queue_panel: None,
            clash: None,
            bulk: None,
            menu: None,
            undo: Vec::new(),
            marks: Vec::new(),
            marked_paths: HashSet::new(),
            deletion_cursor: 0,
            deletion_scroll: UniformListScrollHandle::new(),
            confirm: None,
            deleting: false,
            scan: None,
            disk: DiskView::default(),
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
            updates: Updates {
                running,
                track,
                state: UpdateState::Idle,
                checking: false,
                checked: None,
                check_error: None,
                panel: None,
                failures: 0,
                recheck: false,
                feed: None,
            },
            cleanup: Cleanup::default(),
            previews: Previews::default(),
            session: session::Kept::default(),
            places: Places::load(&settings),
            find: None,
            compare: None,
            search_contents: false,
            palette: None,
            keys: Keys::from_kept(&settings.keys),
            sizes: Sizes::default(),
            far: Far::default(),
            special: Special::default(),
            carry: Carry::default(),
            git: Git::default(),
            tags: Tags::load(),
        };
        // The pane beside is read here. The one with the keys is read when
        // its tab comes to the front.
        for index in 0..app.tabs.len() {
            if app.tabs[index].swap_panes() {
                app.active = index;
                app.reload_pane(None);
                app.tabs[index].swap_panes();
            }
        }
        app.active = active;
        app.reload_tab(None);
        app.keep_session_on_close(cx);
        let marks: Vec<Entry> = session
            .marks
            .iter()
            .filter_map(|path| files::entry_at(path))
            .collect();
        app.toggle_marks(marks, cx);
        app.keep_up_to_date(cx);
        app.open_far_tabs(far, cx);
        app
    }

    /// The tabs of last time that are still there, and the one in front.
    /// A folder Estiba was started with comes to the front: its own tab if
    /// it had one, a new one if not. The folders on another machine come
    /// last, each with whether it goes in front: they get their tab once
    /// they have answered, so that one that does not cannot hold the start.
    fn tabs_to_open(
        session: &Session,
        asked: Option<PathBuf>,
    ) -> (Vec<Tab>, usize, Vec<(PathBuf, bool)>) {
        let mut tabs: Vec<Tab> = Vec::new();
        let mut active = 0;
        let mut far: Vec<(PathBuf, bool)> = Vec::new();
        let asked = match asked {
            Some(asked) if files::is_far(&asked) => {
                far.push((asked, true));
                None
            }
            asked => asked,
        };
        for (index, dir) in session.tabs.iter().enumerate() {
            if files::is_far(dir) {
                if !far.iter().any(|(folder, _)| folder == dir) {
                    far.push((dir.clone(), false));
                }
                continue;
            }
            if !dir.is_dir() {
                continue;
            }
            if index <= session.active {
                active = tabs.len();
            }
            let mut tab = Tab::new(dir.clone());
            if let Some(Some(cursor)) = session.cursors.get(index) {
                tab.places.insert(dir.clone(), cursor.clone());
            }
            if let Some(Some(beside)) = session.beside.get(index)
                && !files::is_far(beside)
                && beside.is_dir()
            {
                tab.other = Some(Box::new(Tab::new(beside.clone())));
                tab.other_on_left = session.beside_on_left.get(index) == Some(&true);
            }
            tabs.push(tab);
        }
        if let Some(asked) = asked {
            match tabs.iter().position(|tab| tab.shows(&asked)) {
                Some(open) => active = open,
                None => {
                    active = tabs.len();
                    tabs.push(Tab::new(asked));
                }
            }
        }
        if tabs.is_empty() {
            tabs.push(Tab::new(files::home_dir()));
        }
        (tabs, active, far)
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
        self.reload_pane(select);
        self.refresh_preview();
    }

    /// Re-reads the folder without touching the preview, which a tab or a
    /// pane out of sight does not have.
    fn reload_pane(&mut self, select: Option<PathBuf>) {
        let show_hidden = self.show_hidden;
        let order = (self.sort, self.sort_descending);
        let scan = self.settled_scan();
        let dir = self.tabs[self.active].dir.clone();
        // What a look found stays as it is: only looking again changes it.
        let swept = self.tabs[self.active].sweep.is_some();
        let listed = (!swept).then(|| self.read_place(&dir));
        let above = special::parent(&dir).map(|parent| self.read_place(parent).unwrap_or_default());
        let packed = self.special.archives.root_of(&dir).is_some();
        let tab = &mut self.tabs[self.active];
        let wanted = select
            .or_else(|| tab.current().map(|entry| entry.path.clone()))
            .or_else(|| tab.places.get(&tab.dir).cloned());
        // The Recycle Bin is a list with columns of its own, whatever the
        // layout of the folders around it.
        let before = tab.layout;
        tab.packed = packed;
        match (special::is_bin(&tab.dir), tab.layout_elsewhere) {
            (true, None) => {
                tab.layout_elsewhere = Some(std::mem::replace(&mut tab.layout, Layout::Details));
            }
            (false, Some(layout)) => {
                tab.layout = layout;
                tab.layout_elsewhere = None;
            }
            _ => {}
        }
        if tab.layout != before {
            // Never what `fit_panes` finds, so that it puts the cursor in view.
            tab.across = usize::MAX;
        }

        if let Some(listed) = listed {
            match listed {
                Ok(entries) => {
                    tab.entries = Rc::new(entries);
                    tab.error = None;
                }
                Err(error) => {
                    tab.entries = Rc::new(Vec::new());
                    tab.error = Some(read_error(&error).into());
                }
            }
        }
        tab.selected
            .retain(|path| tab.entries.iter().any(|entry| &entry.path == path));
        Self::fill_sizes(tab, scan.as_deref(), &self.sizes);
        tab.apply_filter(show_hidden, order);
        if let Some(wanted) = wanted {
            tab.put_cursor_on(&wanted);
        }

        match above {
            Some(entries) => {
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

        tab.show_cursor();
        if let Some(cursor) = tab.parent_cursor {
            tab.parent_scroll
                .scroll_to_item(cursor, ScrollStrategy::Center);
        }
    }

    /// Run before every frame: listens for changes in the folders on show,
    /// and stops listening to the drives none of them is on.
    pub fn sync_watches(&mut self, cx: &mut Context<Self>) {
        let mut folders: Vec<PathBuf> = Vec::new();
        if self.mode == Mode::Browse {
            let tab = self.tab();
            for pane in std::iter::once(tab).chain(tab.other.as_deref()) {
                if special::is_bin(&pane.dir) || pane.packed {
                    continue;
                }
                folders.push(pane.dir.clone());
                folders.extend(pane.dir.parent().map(Path::to_path_buf));
            }
            let previewed = tab.current().filter(|entry| entry.is_dir);
            folders.extend(previewed.map(|entry| entry.path.clone()));
        }
        folders.sort();
        folders.dedup();
        // What a scan measured is listened to with all that is in it, so
        // that the scan keeps up with the disk.
        let places = self.scan_places();
        self.watching.retain(|watched| {
            folders
                .iter()
                .chain(&places)
                .any(|folder| folder.starts_with(watched.watcher.root()))
        });
        for folder in folders.iter().chain(&places) {
            let Some(root) = folder.ancestors().last() else {
                continue;
            };
            let listening = |watched: &Watched| watched.watcher.root() == root;
            if self.unwatched.contains(root) || self.watching.iter().any(listening) {
                continue;
            }
            let Some(watcher) = Watcher::new(root) else {
                self.unwatched.insert(root.to_path_buf());
                continue;
            };
            let changes = watcher.changes();
            let reader = cx.spawn(async move |this, cx| {
                loop {
                    changes.wait().await;
                    cx.background_executor().timer(WATCH_SETTLE).await;
                    for folder in changes.take() {
                        let target = folder.clone();
                        let read = cx
                            .background_spawn(async move { files::read_dir(&target) })
                            .await;
                        let taken = this.update(cx, |this, cx| {
                            this.folder_changed(&folder, read);
                            cx.notify();
                        });
                        if taken.is_err() {
                            return;
                        }
                    }
                    let inside = changes.take_inside();
                    if !inside.is_empty()
                        && this
                            .update(cx, |this, cx| this.changed_inside(inside, cx))
                            .is_err()
                    {
                        return;
                    }
                }
            });
            let changes = watcher.changes();
            let scan_reader = cx.spawn(async move |this, cx| {
                let mut pause = SCAN_SETTLE;
                loop {
                    changes.wait_tree().await;
                    cx.background_executor().timer(pause).await;
                    // What changes while a scan runs waits for it to end.
                    let Ok(ready) = this.update(cx, |this, _| this.scanning.is_none()) else {
                        return;
                    };
                    if !ready {
                        continue;
                    }
                    let Some((place, heard)) = changes.take_tree() else {
                        continue;
                    };
                    let missed = heard.lost;
                    let measured = cx
                        .background_spawn(async move { measure_changes(heard.paths) })
                        .await;
                    let mut measured = Some(measured);
                    // A scan that a background task is reading would have
                    // to be copied whole to be changed. The change waits
                    // until the task lets go.
                    let began = loop {
                        let began = Instant::now();
                        let taken = this.update(cx, |this, cx| {
                            if this.scan_is_lent() {
                                return false;
                            }
                            this.scan_changed(&place, measured.take().unwrap_or_default(), missed);
                            cx.notify();
                            true
                        });
                        match taken {
                            Ok(true) => break began,
                            Ok(false) => cx.background_executor().timer(WATCH_SETTLE).await,
                            Err(_) => return,
                        }
                    };
                    let cost = began.elapsed();
                    // Whatever looks through the scan after a change does so
                    // now, in the background. How long that takes says how
                    // often the scan can afford to change.
                    let mut lent = Duration::ZERO;
                    while lent < SCAN_SETTLE * 30 {
                        cx.background_executor().timer(WATCH_SETTLE).await;
                        let Ok(busy) = this.update(cx, |this, _| this.scan_is_lent()) else {
                            return;
                        };
                        if !busy {
                            break;
                        }
                        lent += WATCH_SETTLE;
                    }
                    pause = SCAN_SETTLE.max(cost * 20).max(lent * 4);
                }
            });
            self.watching.push(Watched {
                watcher,
                _reader: reader,
                _scan_reader: scan_reader,
            });
        }
        for watched in &self.watching {
            watched.watcher.watch(&folders);
            let root = watched.watcher.root();
            watched.watcher.watch_tree(
                places
                    .iter()
                    .find(|place| place.starts_with(root))
                    .map(PathBuf::as_path),
            );
        }
    }

    /// The folders a scan measured, or is measuring, straight from the disk.
    /// None for a scan that was read from a file.
    fn scan_places(&self) -> Vec<PathBuf> {
        let root = match (&self.scanning, &self.scan) {
            (Some(scanning), _) => &scanning.root,
            (None, Some(scan)) if self.disk.opened_from.is_none() => &scan.root,
            _ => return Vec::new(),
        };
        if root.as_os_str().is_empty() {
            self.drives.iter().map(|drive| drive.root.clone()).collect()
        } else {
            vec![root.clone()]
        }
    }

    /// Whether the scan on show takes in what changes on disk by itself.
    pub fn scan_is_followed(&self) -> bool {
        let places = self.scan_places();
        let heard = |place: &PathBuf| {
            let listening = |watched: &Watched| place.starts_with(watched.watcher.root());
            self.watching.iter().any(listening)
        };
        !places.is_empty() && places.iter().all(heard)
    }

    /// True while a background task reads the scan, so that changing it
    /// would mean copying all of it first.
    fn scan_is_lent(&self) -> bool {
        self.scan
            .as_ref()
            .is_some_and(|scan| Arc::strong_count(scan) > 1)
    }

    /// Takes into the scan what changed on disk below `place`: each path
    /// with what it measures now, or nothing when it is gone.
    fn scan_changed(&mut self, place: &Path, measured: Vec<(PathBuf, Option<Scan>)>, missed: bool) {
        if self.scanning.is_some() || self.disk.opened_from.is_some() {
            return;
        }
        let Some(scan) = &mut self.scan else {
            return;
        };
        let covers = scan.covers_several() || scan.root == place;
        if !covers {
            return;
        }
        self.disk.missed |= missed;
        let paths = || measured.iter().map(|(path, _)| path.as_path());
        let nodes = scan.find_each(paths());
        let parents = scan.find_each(paths().map(|path| path.parent().unwrap_or(path)));
        let (mut gone, mut resized, mut added) = (Vec::new(), Vec::new(), Vec::new());
        for (((_, tree), node), parent) in measured.into_iter().zip(nodes).zip(parents) {
            let node = node.filter(|&node| node != scan::ROOT && !scan.is_place(node));
            match (tree, node) {
                (None, Some(node)) => gone.push(node),
                (None, None) => {}
                (Some(tree), Some(node))
                    if !tree.node(scan::ROOT).is_dir && !scan.node(node).is_dir =>
                {
                    let (now, was) = (tree.node(scan::ROOT), scan.node(node));
                    // A hard link was counted under another name.
                    if !was.linked && (now.size, now.allocated) != (was.size, was.allocated) {
                        resized.push(scan::Resized {
                            node,
                            size: now.size,
                            allocated: now.allocated,
                            modified: now.modified,
                        });
                    }
                }
                (Some(tree), node) => {
                    gone.extend(node);
                    added.extend(parent.map(|parent| (parent, tree)));
                }
            }
        }
        if gone.is_empty() && resized.is_empty() && added.is_empty() {
            return;
        }
        Arc::make_mut(scan).change(&gone, &resized, added);
        self.scan_generation += 1;
        let root = scan.root.clone();
        self.scan_free = self.space_under(&root).map_or(0, |(free, _)| free);
        self.rebuild_mark_index();
        self.rebuild_rows();
        self.refresh_sizes();
    }

    /// Takes in a fresh reading of a folder that has changed, wherever it is
    /// on show: as the folder of a pane, as a parent column, or in the
    /// preview. The cursor stays on its entry, and the list where it was.
    fn folder_changed(&mut self, folder: &Path, read: std::io::Result<Vec<Entry>>) {
        self.git.touched(folder);
        let Ok(entries) = read else {
            // Gone, or closed to us: a pane that showed it climbs to what
            // is left.
            let shown = |tab: &Tab| {
                tab.dir == folder || tab.other.as_ref().is_some_and(|other| other.dir == folder)
            };
            if self.tabs.iter().any(shown) {
                self.after_files_changed(None);
            }
            return;
        };
        let show_hidden = self.show_hidden;
        let order = (self.sort, self.sort_descending);
        let scan = self.scan.clone();
        let under_cursor = |tab: &Tab| {
            tab.current()
                .map(|entry| (entry.path.clone(), entry.modified, entry.size))
        };
        let before = under_cursor(self.tab());
        let entries = Rc::new(entries);
        let measured = &self.sizes;
        Self::each_pane(&mut self.tabs, |tab| {
            if tab.dir == folder && tab.sweep.is_none() {
                let keep = tab.current().map(|entry| entry.path.clone());
                tab.entries = entries.clone();
                tab.error = None;
                tab.selected
                    .retain(|path| entries.iter().any(|entry| &entry.path == path));
                Self::fill_sizes(tab, scan.as_deref(), measured);
                tab.apply_filter(show_hidden, order);
                if let Some(keep) = keep {
                    tab.put_cursor_on(&keep);
                }
            } else if tab.dir.parent() == Some(folder) {
                let visible: Vec<Entry> = entries
                    .iter()
                    .filter(|entry| show_hidden || !entry.hidden || entry.path == tab.dir)
                    .cloned()
                    .collect();
                tab.parent_cursor = visible.iter().position(|entry| entry.path == tab.dir);
                tab.parent = Rc::new(visible);
            }
        });
        let tab = self.tab();
        if under_cursor(tab) != before || tab.current().is_some_and(|entry| entry.path == folder) {
            self.refresh_preview();
        }
    }

    /// Runs `change` on every pane of every tab, the ones out of sight too.
    pub(crate) fn each_pane(tabs: &mut [Tab], mut change: impl FnMut(&mut Tab)) {
        for tab in tabs {
            change(tab);
            if let Some(other) = &mut tab.other {
                change(other);
            }
        }
    }

    /// The size of each entry of a pane. A folder has the one the scan
    /// gives it, and where no scan covers it, the one it was measured at.
    pub(crate) fn fill_sizes(tab: &mut Tab, scan: Option<&Scan>, measured: &Sizes) {
        // What is in the Recycle Bin or in an archive comes with its size,
        // folders too.
        if special::is_bin(&tab.dir) || tab.packed {
            tab.sizes = tab.entries.iter().map(|entry| Some(entry.size)).collect();
            tab.folder_total = tab.sizes.iter().flatten().sum();
            return;
        }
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
        // What a look found is anywhere below the folder, so a folder among
        // it is asked for by its own path.
        let anywhere = tab.sweep.is_some();
        tab.sizes = tab
            .entries
            .iter()
            .map(|entry| {
                if entry.is_dir && anywhere {
                    scan.and_then(|scan| Some(scan.node(scan.find(&entry.path)?).size))
                        .or_else(|| measured.of(&entry.path))
                } else if entry.is_dir {
                    known
                        .get(&entry.name.to_lowercase())
                        .copied()
                        .or_else(|| measured.of(&entry.path))
                } else {
                    Some(entry.size)
                }
            })
            .collect();
        tab.folder_total = tab.sizes.iter().flatten().sum();
    }

    pub(crate) fn refresh_sizes(&mut self) {
        let scan = self.settled_scan();
        let measured = &self.sizes;
        Self::each_pane(&mut self.tabs, |tab| {
            Self::fill_sizes(tab, scan.as_deref(), measured);
        });
        if self.sort == SortKey::Size {
            self.resort();
        }
    }

    /// Puts every tab in the chosen order again, keeping each cursor on its
    /// entry.
    fn resort(&mut self) {
        let show_hidden = self.show_hidden;
        let order = (self.sort, self.sort_descending);
        Self::each_pane(&mut self.tabs, |tab| {
            let keep = tab.current().map(|entry| entry.path.clone());
            tab.apply_filter(show_hidden, order);
            if let Some(keep) = keep {
                tab.put_cursor_on(&keep);
            }
            tab.show_cursor();
        });
    }

    /// Orders the current column by `key`. Choosing the same key again turns
    /// the order around.
    pub fn set_sort(&mut self, key: SortKey, cx: &mut Context<Self>) {
        if key == self.sort {
            self.sort_descending = !self.sort_descending;
        } else {
            self.sort = key;
            self.sort_descending = key.starts_descending();
        }
        self.resort();
        let (sort, sort_descending) = (self.sort, self.sort_descending);
        cx.background_spawn(async move {
            let mut settings = Settings::load();
            settings.sort = sort;
            settings.sort_descending = sort_descending;
            settings.save();
        })
        .detach();
    }

    /// Lays out the pane with the keys another way. A new tab starts the same
    /// way, in this run and the next.
    pub fn set_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.input = None;
        if self.in_bin() {
            self.notice = Some(t("The Recycle Bin is always a list.").into());
            return;
        }
        let tab = &mut self.tabs[self.active];
        tab.layout = layout;
        // Never what `fit_panes` finds, so that it puts the cursor in view.
        tab.across = usize::MAX;
        self.fit_panes(self.width);
        cx.background_spawn(async move {
            let mut settings = Settings::load();
            settings.layout = layout;
            settings.save();
        })
        .detach();
    }

    /// How wide the columns of Browse are: the parent column, the pane on
    /// the left and the pane on the right. The preview has the rest. Only
    /// the columns layout shows the parent, and one pane counts as the left.
    pub fn browse_widths(&self) -> (f32, f32, f32) {
        let rail = rail_width(self.width);
        let room = (self.width - rail).max(0.);
        let tab = self.tab();
        let wide = |tab: &Tab| tab.layout != Layout::Columns;
        match &tab.other {
            None if wide(tab) => (0., room - (room * LIST_SHARE).max(PREVIEW_MIN_W), 0.),
            None => (
                (room * PARENT_SHARE).max(PARENT_MIN_W),
                (room * LIST_SHARE).max(PANE_MIN_W),
                0.,
            ),
            Some(other) if wide(tab) || wide(other) => {
                let preview = (room * SPLIT_PREVIEW_SHARE).max(PREVIEW_MIN_W);
                let pane = ((room - preview) / 2.).max(PANE_MIN_W);
                (0., pane, pane)
            }
            Some(_) => {
                let pane = (room * PANE_SHARE).max(PANE_MIN_W);
                (0., pane, pane)
            }
        }
    }

    pub fn pane_width(&self, left: bool) -> f32 {
        let (_, left_pane, right_pane) = self.browse_widths();
        if left { left_pane } else { right_pane }
    }

    /// Run before every frame, with the width of the window: settles how
    /// many thumbnails fit across each pane on show.
    pub fn fit_panes(&mut self, width: f32) {
        self.width = width;
        let (_, left, right) = self.browse_widths();
        let fit = |tab: &mut Tab, width: f32| {
            let across = match tab.layout {
                Layout::Grid => (((width - 2. * GRID_PAD) / GRID_TILE_W) as usize).max(1),
                _ => 1,
            };
            if across != tab.across {
                tab.across = across;
                tab.show_cursor();
            }
        };
        let tab = &mut self.tabs[self.active];
        let other_on_left = tab.other.is_some() && tab.other_on_left;
        fit(tab, if other_on_left { right } else { left });
        if let Some(other) = &mut tab.other {
            fit(other, if other_on_left { left } else { right });
        }
    }

    /// The thumbnail of a photo or a video, once Windows has handed it over.
    /// Asking is what starts the reading, a few files at a time: the grid
    /// asks again on every draw for the files it shows.
    pub fn thumbnail(&mut self, entry: &Entry, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if entry.is_dir || !matches!(entry.category, Category::Images | Category::Video) {
            return None;
        }
        if let Some(thumb) = self.thumbs.get(&entry.path)
            && thumb.modified == entry.modified
        {
            return thumb.picture.clone();
        }
        if self.thumbs_loading >= THUMBS_AT_ONCE {
            return None;
        }
        self.thumbs_loading += 1;
        let (path, modified) = (entry.path.clone(), entry.modified);
        let waiting = Thumb {
            modified,
            picture: None,
        };
        match self.thumbs.insert(path.clone(), waiting) {
            Some(stale) => self.old_pictures.extend(stale.picture),
            None => self.thumb_order.push_back(path.clone()),
        }
        while self.thumbs.len() > THUMBS_KEPT
            && let Some(oldest) = self.thumb_order.pop_front()
        {
            let dropped = self.thumbs.remove(&oldest).and_then(|thumb| thumb.picture);
            self.old_pictures.extend(dropped);
        }
        cx.spawn(async move |this, cx| {
            let file = path.clone();
            let picture = cx
                .background_spawn(async move {
                    let thumbnail = thumb::read(&file, THUMB_SIDE)?;
                    let pixels = image::RgbaImage::from_raw(
                        thumbnail.width,
                        thumbnail.height,
                        thumbnail.bgra,
                    )?;
                    Some(Arc::new(RenderImage::new(smallvec::smallvec![
                        image::Frame::new(pixels)
                    ])))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.thumbs_loading -= 1;
                match this.thumbs.get_mut(&path) {
                    Some(thumb) if thumb.modified == modified => thumb.picture = picture,
                    _ => this.old_pictures.extend(picture),
                }
                cx.notify();
            });
        })
        .detach();
        None
    }

    /// Reads the next lines of the text in the preview, in the background.
    /// The view asks when it draws a line near the last one it has.
    pub fn more_text(&mut self, cx: &mut Context<Self>) {
        let Preview::Text {
            more: Some(more), ..
        } = &mut self.tabs[self.active].preview
        else {
            return;
        };
        if more.asked {
            return;
        }
        more.asked = true;
        let (path, at, open) = (more.path.clone(), more.at, more.open);
        let (language, carry) = (more.language, more.carry.clone());
        cx.spawn(async move |this, cx| {
            let file = path.clone();
            let next = cx
                .background_spawn(async move { read_more_text(&file, at, open, language, carry) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // The cursor may be on another file by now.
                for tab in &mut this.tabs {
                    let Preview::Text {
                        lines,
                        numbers,
                        spans,
                        truncated,
                        scroll,
                        longest,
                        more,
                        ..
                    } = &mut tab.preview
                    else {
                        continue;
                    };
                    if !more
                        .as_ref()
                        .is_some_and(|more| more.asked && more.at == at && more.path == path)
                    {
                        continue;
                    }
                    let Some(next) = next else {
                        *more = None;
                        *truncated = true;
                        break;
                    };
                    let old = lines.len();
                    let grown = Rc::make_mut(lines);
                    let widest = grown.get(*longest).map_or(0, |line| line.len());
                    if let Some(index) =
                        (0..next.lines.len()).max_by_key(|&index| next.lines[index].len())
                        && next.lines[index].len() > widest
                    {
                        *longest = old + index;
                    }
                    grown.extend(next.lines);
                    number_rows(Rc::make_mut(numbers), &next.starts);
                    Rc::make_mut(spans).extend(next.spans);
                    scroll.splice(old..old, grown.len() - old);
                    if next.ended {
                        *more = None;
                    } else if next.at >= TEXT_MOST_BYTES {
                        *more = None;
                        *truncated = true;
                    } else if let Some(more) = more {
                        more.at = next.at;
                        more.open = next.open;
                        more.carry = next.carry;
                        more.asked = false;
                    }
                    break;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_preview(&mut self) {
        let tab = &mut self.tabs[self.active];
        let show_hidden = self.show_hidden;
        let as_source = self.as_source;
        tab.preview = match tab.current() {
            None => Preview::Empty,
            Some(entry) if tab.packed => self.special.archives.preview_of(entry),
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
            // Showing what is in a file that lives in the cloud would
            // download it.
            Some(entry) if entry.cloud => Preview::Other,
            Some(entry) if is_previewable_image(&entry.name) => Preview::Image,
            Some(entry) if has_extension(&entry.name, "pdf") => Preview::Pdf,
            Some(entry) => match entry.category {
                Category::Video | Category::Audio => Preview::Media,
                _ if entry.size == 0 => Preview::Other,
                _ if as_source && page_and_source(&entry.name) => {
                    read_text_preview(&entry.path, &entry.name).unwrap_or(Preview::Hex)
                }
                _ if DocKind::of(&entry.name).is_some() => Preview::Document,
                _ if archive::kind_of(&entry.name).is_some() => Preview::Archive,
                Category::Archives | Category::Apps => Preview::Hex,
                _ => read_text_preview(&entry.path, &entry.name).unwrap_or(Preview::Hex),
            },
        };
        let document = match (&tab.preview, tab.current()) {
            (Preview::Pdf, Some(entry)) => Some(entry.path.clone()),
            _ => None,
        };
        if document.as_ref() != self.pdf.as_ref().map(|pdf| &pdf.path) {
            if let Some(old) = self.pdf.take() {
                self.old_pictures
                    .extend(old.pictures.into_values().map(|page| page.picture));
            }
            self.pdf = document.map(Pdf::new);
        }
        let tab = &self.tabs[self.active];
        let playable = match (&tab.preview, tab.current()) {
            (Preview::Media, Some(entry)) => Some((entry.path.clone(), entry.category)),
            _ => None,
        };
        if playable.as_ref().map(|(path, _)| path) == self.media.as_ref().map(|media| &media.path) {
            return;
        }
        self.close_media();
        if let Some((path, category)) = playable {
            self.media = Some(Media {
                player: media::Player::open(path.clone(), self.volume, category == Category::Audio),
                path,
                state: media::State {
                    volume: self.volume,
                    ..media::State::default()
                },
                picture: None,
                sliding: None,
                play_soon: false,
                awake_until: Instant::now(),
            });
        }
    }

    fn close_media(&mut self) -> Option<media::Player> {
        let media = self.media.take()?;
        self.old_pictures.extend(media.picture);
        Some(media.player)
    }

    /// Lets go of the file being played, and waits until Windows agrees.
    /// A file that is open cannot be deleted, moved or renamed.
    pub fn release_media(&mut self) {
        if let Some(player) = self.close_media() {
            player.release();
        }
    }

    /// Run before every frame. Opens the document the first time, and after
    /// that keeps the page at the top of the view and the heights of the
    /// list in step with what the user did.
    pub fn sync_pdf(&mut self, cx: &mut Context<Self>) {
        let Some(pdf) = &mut self.pdf else {
            return;
        };
        if pdf.failed.is_some() {
            return;
        }
        if !pdf.asked {
            pdf.asked = true;
            let path = pdf.path.clone();
            cx.spawn(async move |this, cx| {
                let target = path.clone();
                let outline = cx
                    .background_spawn(async move { pdf::outline(&target, PDF_PAGES_MEASURED) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(pdf) = &mut this.pdf
                        && pdf.path == path
                    {
                        match outline {
                            Ok(outline) if outline.pages > 0 && !outline.sizes.is_empty() => {
                                pdf.pages = outline.pages;
                                pdf.sizes = outline.sizes;
                                let first = pdf.sizes[0];
                                pdf.sizes.resize(outline.pages as usize, first);
                                pdf.scroll.reset(outline.pages as usize);
                            }
                            Ok(_) => pdf.failed = Some(t(pdf::UNREADABLE)),
                            Err(why) => pdf.failed = Some(t(why)),
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        if pdf.pages == 0 {
            return;
        }
        let (width, _) = pdf.room.get();
        if width != pdf.laid_for {
            pdf.laid_for = width;
            pdf.scroll.remeasure();
        }
        pdf.page = (pdf.scroll.logical_scroll_top().item_ix as u32).min(pdf.pages - 1);
        pdf.paper = pdf::millimetres(pdf.sizes[pdf.page as usize]);
        pdf.wanted.clear();
    }

    /// Draws the next page the list is waiting for, in the background, one
    /// at a time. Called when the list has said which pages it shows, and
    /// again when a page is done.
    pub fn draw_pdf_pages(&mut self, cx: &mut Context<Self>) {
        let Some(pdf) = &self.pdf else {
            return;
        };
        if self.pdf_drawing || pdf.failed.is_some() {
            return;
        }
        let across = pdf.pixels_across();
        let Some(index) = pdf.next_to_draw().filter(|_| across > 0) else {
            return;
        };
        self.pdf_drawing = true;
        let path = pdf.path.clone();
        cx.spawn(async move |this, cx| {
            let target = path.clone();
            let drawn = cx
                .background_spawn(async move {
                    pdf::render(&target, index, across, PDF_PAGE_PIXELS).map(|page| {
                        let bytes = page.bgra.len();
                        let picture =
                            image::RgbaImage::from_raw(page.width, page.height, page.bgra).map(
                                |pixels| {
                                    Arc::new(RenderImage::new(smallvec::smallvec![
                                        image::Frame::new(pixels)
                                    ]))
                                },
                            );
                        (page.size, picture, bytes)
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pdf_drawing = false;
                if let Some(pdf) = &mut this.pdf
                    && pdf.path == path
                {
                    match drawn {
                        Ok((size, Some(picture), bytes)) => {
                            let page = PagePicture {
                                picture,
                                asked: across,
                                bytes,
                            };
                            let old = pdf.pictures.insert(index, page);
                            this.old_pictures.extend(old.map(|page| page.picture));
                            // A page past the ones that were measured.
                            if let Some(known) = pdf.sizes.get_mut(index as usize)
                                && *known != size
                            {
                                *known = size;
                                let place = index as usize;
                                pdf.scroll.remeasure_items(place..place + 1);
                            }
                            this.old_pictures.extend(pdf.forget_far_pictures());
                        }
                        // One page that cannot be drawn leaves the others
                        // on show. The first one says the document cannot.
                        Err(why) if pdf.pictures.is_empty() && pdf.blank.is_empty() => {
                            pdf.failed = Some(t(why));
                        }
                        _ => {
                            pdf.blank.insert(index);
                        }
                    }
                }
                this.draw_pdf_pages(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Goes `by` pages forward in the PDF on show, or back. Going back from
    /// the middle of a page goes to its top first.
    pub fn turn_page(&mut self, by: i32) {
        if let Some(pdf) = &mut self.pdf
            && pdf.pages > 0
        {
            let top = pdf.scroll.logical_scroll_top();
            let to = if by < 0 && top.offset_in_item > px(1.) {
                pdf.page.saturating_add_signed(by + 1)
            } else {
                pdf.page.saturating_add_signed(by)
            }
            .min(pdf.pages - 1);
            pdf.scroll.scroll_to(ListOffset {
                item_ix: to as usize,
                offset_in_item: px(0.),
            });
            pdf.page = to;
        }
    }

    /// Takes in what the player has found since the last draw, and asks for
    /// another draw while more is on its way.
    pub fn pump_media(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for picture in self.old_pictures.drain(..) {
            cx.drop_image(picture, Some(window));
        }
        let Some(media) = &mut self.media else {
            return;
        };
        let newest = media
            .player
            .take_frame()
            .or_else(|| media.player.take_cover());
        if let Some(frame) = newest
            && let Some(pixels) = image::RgbaImage::from_raw(frame.width, frame.height, frame.bgra)
        {
            let picture = Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(
                pixels
            )]));
            if let Some(old) = media.picture.replace(picture) {
                cx.drop_image(old, Some(window));
            }
        }
        media.state = media.player.state();
        if media.play_soon && media.state.loaded {
            media.play_soon = false;
            media.player.play();
            media.awake_until = Instant::now() + Duration::from_millis(600);
        }
        if media.play_soon
            || media.state.busy()
            || media.sliding.is_some()
            || Instant::now() < media.awake_until
        {
            window.request_animation_frame();
        }
    }

    fn with_media(&mut self, act: impl FnOnce(&mut Media)) {
        if let Some(media) = &mut self.media
            && media.state.loaded
        {
            act(media);
            media.awake_until = Instant::now() + Duration::from_millis(600);
        }
    }

    pub fn toggle_playing(&mut self) {
        self.with_media(|media| {
            if media.state.playing {
                media.player.pause();
            } else {
                media.player.play();
            }
        });
    }

    pub fn seek_to(&mut self, seconds: f64) {
        self.with_media(|media| {
            let seconds = seconds.clamp(0., media.state.duration);
            media.player.seek(seconds);
            media.state.position = seconds;
        });
    }

    pub fn seek_by(&mut self, seconds: f64) {
        if let Some(media) = &self.media {
            self.seek_to(media.state.position + seconds);
        }
    }

    /// How wide the preview is.
    pub fn preview_width(&self) -> f32 {
        let room = (self.width - rail_width(self.width)).max(0.);
        if self.wide {
            return room;
        }
        let (parent, left, right) = self.browse_widths();
        (room - parent - left - right).max(PREVIEW_MIN_W)
    }

    /// Gives the preview the whole view, or the lists their place back. A
    /// picture fills the window instead, with its own keys.
    pub fn fill_window(&mut self) {
        self.open_viewer();
        if self.viewer.is_none() && !matches!(self.tab().preview, Preview::Empty) {
            self.wide = !self.wide;
        }
    }

    fn keep_preview(&self, cx: &mut Context<Self>) {
        let (facts, wrap) = (self.preview_facts, self.wrap_text);
        cx.background_spawn(async move {
            let mut settings = Settings::load();
            settings.preview_facts = facts;
            settings.wrap_text = wrap;
            settings.save();
        })
        .detach();
    }

    /// Shows all that is known of the file under what the preview shows of
    /// it, or leaves the room to that.
    pub fn toggle_preview_facts(&mut self, cx: &mut Context<Self>) {
        self.preview_facts = !self.preview_facts;
        self.keep_preview(cx);
    }

    pub fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        self.wrap_text = !self.wrap_text;
        self.keep_preview(cx);
    }

    /// Goes between a page and the text it is written as.
    pub fn toggle_source(&mut self) {
        let both = self
            .tab()
            .current()
            .is_some_and(|entry| !entry.is_dir && page_and_source(&entry.name));
        if both {
            self.as_source = !self.as_source;
            self.refresh_preview();
        }
    }

    /// `keep` writes the level to the settings; a drag only does so when it
    /// ends.
    pub fn set_volume(&mut self, volume: f64, keep: bool, cx: &mut Context<Self>) {
        // Whole hundredths, so ten steps down from full end at silence.
        let volume = (volume.clamp(0., 1.) * 100.).round() / 100.;
        self.volume = volume;
        if let Some(media) = &mut self.media {
            media.player.set_volume(volume);
            media.state.volume = volume;
            media.awake_until = Instant::now() + Duration::from_millis(600);
        }
        if keep {
            cx.background_spawn(async move {
                let mut settings = Settings::load();
                settings.volume = volume;
                settings.save();
            })
            .detach();
        }
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        if self.volume > 0. {
            self.volume_before_mute = self.volume;
            self.set_volume(0., true, cx);
        } else {
            self.set_volume(self.volume_before_mute.max(VOLUME_STEP), true, cx);
        }
    }

    /// A press or a drag on one of the tracks of the player. `fraction` is
    /// how far along the track the pointer is.
    pub fn slide(&mut self, slider: Slider, fraction: f32, cx: &mut Context<Self>) {
        let Some(media) = &mut self.media else {
            return;
        };
        media.sliding = Some(slider);
        match slider {
            Slider::Position => {
                let duration = media.state.duration;
                self.seek_to(duration * fraction as f64);
            }
            Slider::Volume => self.set_volume(fraction as f64, false, cx),
        }
    }

    pub fn end_slide(&mut self, cx: &mut Context<Self>) {
        let Some(slider) = self.media.as_mut().and_then(|media| media.sliding.take()) else {
            return;
        };
        if slider == Slider::Volume {
            self.set_volume(self.volume, true, cx);
        }
    }

    pub fn navigate(&mut self, dir: PathBuf, select: Option<PathBuf>) {
        let dir = if special::is_bin(&dir) {
            special::bin()
        } else {
            dir
        };
        if !self.can_show(&dir) {
            self.notice = Some(tf!("{} is not a folder that can be opened.", dir.display()).into());
            return;
        }
        let tab = &mut self.tabs[self.active];
        // Going anywhere, even to the folder that was looked through, puts
        // an end to the look.
        let swept = tab.sweep.take().is_some();
        let elsewhere = dir != tab.dir;
        if elsewhere {
            if let Some(path) = tab.current().map(|entry| entry.path.clone())
                && !swept
            {
                tab.places.insert(tab.dir.clone(), path);
            }
            let previous = std::mem::replace(&mut tab.dir, dir);
            tab.back.push(previous);
            tab.forward.clear();
        }
        if elsewhere || swept {
            tab.filter.clear();
            tab.selected.clear();
            tab.cursor = 0;
            tab.entries = Rc::new(Vec::new());
            tab.view.clear();
        }
        self.notice = None;
        // An archive is listed a moment later, and the cursor goes to what
        // was asked for then.
        if let Some(path) = &select {
            let tab = &mut self.tabs[self.active];
            tab.places.insert(tab.dir.clone(), path.clone());
        }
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
        tab.sweep = None;
        tab.filter.clear();
        tab.selected.clear();
        tab.cursor = 0;
        tab.entries = Rc::new(Vec::new());
        tab.view.clear();
        self.reload_tab(Some(came_from));
    }

    pub fn go_parent(&mut self) {
        let dir = self.tab().dir.clone();
        if let Some(parent) = special::parent(&dir) {
            self.navigate(parent.to_path_buf(), Some(dir));
        }
    }

    pub fn open_current(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.tab().current().cloned() else {
            return;
        };
        if self.in_bin() {
            self.notice = Some(t("Restore it with R to open it where it was.").into());
        } else if self.opens_as_folder(&entry) {
            self.navigate(entry.path, None);
        } else if self.in_archive() {
            self.notice = Some(t("Extract the archive to open what is in it.").into());
        } else {
            cx.open_with_system(&entry.path);
        }
    }

    /// Whether Estiba has a view of its own for the file under the cursor: a
    /// picture, music, a video, a PDF, a document or text.
    fn shows_here(&self) -> bool {
        let tab = self.tab();
        tab.current()
            .is_some_and(|entry| !entry.is_dir && !self.opens_as_folder(entry))
            && matches!(
                tab.preview,
                Preview::Image
                    | Preview::Media
                    | Preview::Pdf
                    | Preview::Text { .. }
                    | Preview::Document
            )
    }

    /// What Enter and a second press in a row do. A file Estiba can show
    /// gets the whole window, unless the settings hand it to its program,
    /// and music or a video starts to play. Anything else opens as it
    /// always did: a folder in the list, a program by running.
    pub fn enter_current(&mut self, cx: &mut Context<Self>) {
        if self.choices.enter == OnEnter::Program || !self.shows_here() {
            self.open_current(cx);
        } else if self.wide {
            // It has the window already, so Enter is for what it does there.
            self.toggle_playing();
        } else {
            self.open_viewer();
            if self.viewer.is_none() {
                self.wide = true;
                self.play_soon();
            }
        }
    }

    /// Starts the music or the video under the cursor, now or when it has
    /// loaded.
    fn play_soon(&mut self) {
        if let Some(media) = &mut self.media {
            if !media.state.loaded {
                media.play_soon = true;
            } else if !media.state.playing {
                self.toggle_playing();
            }
        }
    }

    /// What Space does when the settings give it to looking: a picture fills
    /// the window, and music and video play or pause.
    fn look_at_current(&mut self) {
        self.open_viewer();
        if self.viewer.is_none() {
            self.toggle_playing();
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
            tab.show_cursor();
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

    /// Selects what lies between two places in the list, and nothing else.
    /// The first is where a longer or shorter range starts from next time.
    fn select_range(&mut self, from: usize, to: usize) {
        let tab = &mut self.tabs[self.active];
        let (first, last) = (from.min(to), from.max(to));
        tab.selected = tab
            .view
            .iter()
            .skip(first)
            .take(last - first + 1)
            .map(|&index| tab.entries[index].path.clone())
            .collect();
        tab.anchor = Some(from);
    }

    /// A click on an entry: it gets the cursor and what was selected is let
    /// go. With Shift it selects from the last such click to here, and with
    /// Ctrl it adds the entry to the selection or takes it out.
    pub fn click_entry(
        &mut self,
        left: bool,
        place: usize,
        modifiers: Modifiers,
        count: usize,
        cx: &mut Context<Self>,
    ) {
        let boxed = self.band.as_ref().is_some_and(|band| band.drawn);
        if std::mem::take(&mut self.band_ended) || boxed {
            return;
        }
        self.input = None;
        self.focus_pane(left);
        let tab = self.tab();
        let from = tab.anchor.unwrap_or(tab.cursor);
        self.set_cursor(place);
        if modifiers.shift {
            self.select_range(from, place);
        } else if modifiers.control {
            self.toggle_selected(place);
            self.tab_mut().anchor = Some(place);
        } else {
            let tab = self.tab_mut();
            tab.selected.clear();
            tab.anchor = Some(place);
            if count >= 2 {
                self.enter_current(cx);
            }
        }
    }

    /// A press in the pane with the keys, which a drag turns into a box.
    pub fn start_band(&mut self, left: bool, x: f32, y: f32, keep: bool) {
        self.band_ended = false;
        if self.input.is_some() {
            return;
        }
        let width = self.pane_width(left);
        let tab = self.tab();
        let (list_left, list_top, _, scrolled) = tab.list_frame();
        let from = (x - list_left, y - list_top - scrolled);
        let on = tab.touched(width, from, from);
        let grabbed = on
            .first()
            .filter(|_| !keep)
            .and_then(|&place| carry::grabbed(tab, place, from.0));
        self.band = Some(Band {
            left,
            from,
            to: (x, y),
            kept: if keep {
                tab.selected.clone()
            } else {
                HashSet::new()
            },
            drawn: false,
            on_entry: !on.is_empty(),
            grabbed,
        });
    }

    /// The pointer has moved with the button down: the box follows it and
    /// selects what it touches. Past the top or the bottom of the list, the
    /// list moves too.
    pub fn drag_band(&mut self, x: f32, y: f32) {
        let Some(left) = self.band.as_ref().map(|band| band.left) else {
            return;
        };
        let width = self.pane_width(left);
        let tab = &mut self.tabs[self.active];
        let Some(band) = &mut self.band else {
            return;
        };
        band.to = (x, y);
        let (list_left, list_top, list_bottom, mut scrolled) = tab.list_frame();
        let far = |to: (f32, f32)| (to.0 - band.from.0).abs().max((to.1 - band.from.1).abs());
        if !band.drawn && far((x - list_left, y - list_top - scrolled)) < BAND_SLACK {
            return;
        }
        if let Some(path) = band.grabbed.take() {
            self.band = None;
            self.drag_out(path);
            return;
        }
        band.drawn = true;
        if y < list_top || y > list_bottom {
            let handle = &tab.scroll.0.borrow().base_handle;
            let step = if y < list_top { row_h() } else { -row_h() };
            let furthest = -f32::from(handle.max_offset().y);
            scrolled = (scrolled + step).clamp(furthest.min(0.), 0.);
            handle.set_offset(point(handle.offset().x, px(scrolled)));
        }
        let to = (x - list_left, y - list_top - scrolled);
        let mut selected = band.kept.clone();
        selected.extend(
            tab.touched(width, band.from, to)
                .into_iter()
                .map(|place| tab.entries[tab.view[place]].path.clone()),
        );
        tab.selected = selected;
    }

    /// The button is up. A press that never became a box, on no entry, lets
    /// the selection go.
    pub fn end_band(&mut self) {
        let Some(band) = self.band.take() else {
            return;
        };
        if band.drawn {
            self.band_ended = true;
        } else if !band.on_entry {
            self.tab_mut().selected = band.kept;
        }
    }

    /// The selection, or the item under the cursor when nothing is selected.
    pub(crate) fn targets(&self) -> Vec<Entry> {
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
        let tab = self.tab().twin();
        self.tabs.insert(self.active + 1, tab);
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
        // The tab that comes to the front may not have been read yet: one
        // that was reopened is read when it is first shown.
        self.reload_tab(None);
    }

    pub fn select_tab(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
            self.reload_tab(None);
        }
    }

    /// Does what the copies of Estiba started after this one were asked to
    /// do. They have left: this one comes to the front in their place.
    pub fn hear_other_copies(
        &mut self,
        others: instance::Listener,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let asked = others.next().await;
                let heard = this.update_in(cx, |this, window, cx| {
                    this.open_from_elsewhere(asked, cx);
                    window.activate_window();
                    cx.notify();
                });
                if heard.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// A folder opens in a tab in front: its own if it has one, a new one at
    /// the end if not. A question about a deletion does not stay up over a
    /// folder it was not asked in.
    fn open_from_elsewhere(&mut self, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        let folder = match folder {
            Some(folder) if files::is_far(&folder) => {
                self.open_far_tabs(vec![(folder, true)], cx);
                return;
            }
            folder => folder,
        };
        let Some(folder) = folder.filter(|folder| special::opens(folder)) else {
            return;
        };
        self.confirm = None;
        self.menu = None;
        self.mode = Mode::Browse;
        self.input = None;
        let open = self.tabs.iter().position(|tab| tab.shows(&folder));
        let index = open.unwrap_or_else(|| {
            let mut tab = Tab::new(folder);
            tab.layout = self.tab().layout;
            self.tabs.push(tab);
            self.tabs.len() - 1
        });
        self.select_tab(index);
    }

    /// The pane on one side when the tab shows two, and whether it has the
    /// keys. With one pane, that pane on either side.
    pub fn pane(&self, left: bool) -> (&Tab, bool) {
        let tab = self.tab();
        match &tab.other {
            Some(other) if tab.other_on_left == left => (other, false),
            _ => (tab, true),
        }
    }

    /// Gives the keys to the pane on one side, if it does not have them.
    pub fn focus_pane(&mut self, left: bool) {
        if !self.pane(left).1 {
            self.switch_pane();
        }
    }

    /// The folder of the pane beside the one with the keys.
    pub fn other_dir(&self) -> Option<&Path> {
        self.tab().other.as_deref().map(|other| other.dir.as_path())
    }

    /// Opens a second pane on the same folder and gives it the keys, or
    /// closes the pane that does not have them.
    pub fn toggle_second_pane(&mut self) {
        self.input = None;
        let tab = &mut self.tabs[self.active];
        if tab.other.take().is_some() {
            return;
        }
        let select = tab.current().map(|entry| entry.path.clone());
        tab.other = Some(Box::new(tab.twin()));
        tab.other_on_left = false;
        tab.swap_panes();
        self.reload_tab(select);
    }

    /// Gives the keys to the other pane.
    pub fn switch_pane(&mut self) {
        if self.tabs[self.active].swap_panes() {
            self.input = None;
            self.reload_tab(None);
        }
    }

    /// Closes the pane on one side. The one that stays has the keys.
    pub fn close_pane(&mut self, left: bool) {
        if self.tab().other.is_some() {
            self.focus_pane(!left);
            self.tabs[self.active].other = None;
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.input = None;
        if mode == Mode::Browse {
            self.reload_tab(None);
        } else if let Some(media) = &self.media
            && media.state.playing
        {
            // The player is out of sight in the other views.
            self.toggle_playing();
        }
    }

    /// Reads the drives of this computer again. The network drives keep
    /// what they said last until they have answered in the background.
    pub fn refresh_drives(&mut self) {
        self.drives.retain(|drive| drive.far);
        self.drives.extend(files::drives(false));
        self.drives.sort_by_key(|drive| drive.letter);
        self.clouds = crate::cloud::folders();
        self.far.drives_read = false;
        self.unwatched.clear();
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
        let nodes = match &self.shown_scan() {
            Some(scan) => scan.find_all(self.marks.iter().map(|mark| mark.path.as_path())),
            None => HashSet::new(),
        };
        self.marked_nodes = Rc::new(nodes);
        self.deletion_cursor = self.deletion_cursor.min(self.marks.len().saturating_sub(1));
    }

    /// Marks or unmarks. A folder absorbs marks inside it, and marking
    /// something inside a marked folder does nothing.
    pub fn toggle_marks(&mut self, entries: Vec<Entry>, cx: &mut Context<Self>) {
        let mut added = Vec::new();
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
                .settled_scan()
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
            added.push(entry.path.clone());
            self.marks.push(Mark {
                path: entry.path,
                name: entry.name,
                is_dir: entry.is_dir,
                size,
                files,
                modified: entry.modified,
                keep: true,
                cautions: Vec::new(),
            });
        }
        self.rebuild_mark_index();
        self.inspect_marks(added, cx);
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
                cautions: self.known_cautions(&paths),
                paths,
                total,
                permanently: true,
                checked: Checked::NotYet,
                on_delete_button: false,
                no_bin: None,
            });
        }
    }

    pub fn ask_permanent_delete_of_list(&mut self) {
        self.ask_permanent_delete(self.kept_marks(), self.marked_total());
    }

    pub fn recycle_list(&mut self, cx: &mut Context<Self>) {
        self.delete(self.kept_marks(), false, cx);
    }

    /// Deletes for good, or moves to the Recycle Bin after looking for
    /// anything that carries a warning. What does is asked about first.
    pub fn delete(&mut self, paths: Vec<PathBuf>, permanently: bool, cx: &mut Context<Self>) {
        if permanently {
            self.delete_now(paths, true, cx);
        } else {
            self.recycle_with_care(paths, cx);
        }
    }

    /// Deletes in the background, then brings every view up to date.
    pub fn delete_now(&mut self, paths: Vec<PathBuf>, permanently: bool, cx: &mut Context<Self>) {
        if paths.is_empty() || self.deleting {
            return;
        }
        self.release_media();
        self.confirm = None;
        self.deleting = true;
        self.notice = Some(if permanently {
            t("Deleting…").into()
        } else {
            t("Moving to the Recycle Bin…").into()
        });
        let started = SystemTime::now();
        cx.spawn(async move |this, cx| {
            let (failures, gone) = cx
                .background_spawn(async move {
                    let mut before: Vec<deleted::Item> =
                        paths.iter().map(|path| deleted::measure(path)).collect();
                    let failures = delete_paths(&paths, permanently);
                    before.retain(|item| !item.path.exists());
                    (failures, before)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let logged = gone.clone();
                let gone: Vec<PathBuf> = gone.into_iter().map(|item| item.path).collect();
                this.finish_delete(&gone, failures, permanently);
                this.log_deletion(started, permanently, logged, cx);
                if !permanently && !gone.is_empty() {
                    this.undo.push(Undo::Recycle {
                        paths: gone,
                        at: started,
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes the paths that are really gone out of the scan and the marks.
    fn finish_delete(
        &mut self,
        gone: &[PathBuf],
        failures: Vec<(PathBuf, String)>,
        permanently: bool,
    ) {
        self.deleting = false;
        let mut freed = 0;

        if let Some(scan) = &mut self.scan {
            let scan = Arc::make_mut(scan);
            for path in gone {
                if let Some(node) = scan.find(path) {
                    freed += scan.node(node).size;
                    scan.remove(node);
                }
            }
            self.scan_generation += 1;
        }
        self.tell_running_scan(gone, &[]);
        self.sizes_touched(gone);
        let gone_paths: HashSet<&Path> = gone.iter().map(PathBuf::as_path).collect();
        if self.scan.is_none() {
            freed += self
                .marks
                .iter()
                .filter(|mark| gone_paths.contains(mark.path.as_path()))
                .filter_map(|mark| mark.size)
                .sum::<u64>();
        }
        self.marks.retain(|mark| {
            !mark
                .path
                .ancestors()
                .any(|above| gone_paths.contains(above))
        });
        Self::each_pane(&mut self.tabs, |tab| tab.sweep_changed(gone, &[]));
        self.tags.changed(gone, &[]);
        self.after_files_changed(None);

        self.notice = Some(match failures.first() {
            Some((path, reason)) if failures.len() == 1 => {
                tf!("Could not delete {}: {}", path.display(), reason).into()
            }
            Some((_, reason)) => tf!(
                "{} items could not be deleted. First problem: {}",
                failures.len(),
                reason
            )
            .into(),
            None => {
                let count = gone.len();
                let amount = files::format_size(freed);
                match (permanently, freed > 0) {
                    (true, true) => {
                        tn!(
                            count,
                            "Deleted {} item, {}.",
                            "Deleted {} items, {}.",
                            amount
                        )
                    }
                    (true, false) => tn!(count, "Deleted {} item.", "Deleted {} items."),
                    (false, true) => tn!(
                        count,
                        "Moved {} item, {} to the Recycle Bin.",
                        "Moved {} items, {} to the Recycle Bin.",
                        amount
                    ),
                    (false, false) => tn!(
                        count,
                        "Moved {} item to the Recycle Bin.",
                        "Moved {} items to the Recycle Bin."
                    ),
                }
                .into()
            }
        });
    }

    /// Brings the lists, the totals and every tab up to date after files
    /// changed. `select` puts the active tab's cursor on that path.
    fn after_files_changed(&mut self, select: Option<PathBuf>) {
        self.special.bin.changed();
        self.rebuild_mark_index();
        self.rebuild_rows();
        self.refresh_drives();
        if let Some(scan) = &self.scan
            && self.disk.opened_from.is_none()
            && !self.scan_is_live()
        {
            let root = scan.root.clone();
            self.scan_free = self.space_under(&root).map_or(0, |(free, _)| free);
        }
        for index in 0..self.tabs.len() {
            let active = std::mem::replace(&mut self.active, index);
            // With two panes, the one beside comes first and the one with
            // the keys last, so that it ends up where it was.
            let panes = if self.tabs[index].other.is_some() {
                2
            } else {
                1
            };
            for pane in 1..=panes {
                if panes == 2 {
                    self.tabs[index].swap_panes();
                }
                while !self.can_show(&self.tabs[index].dir) {
                    let Some(parent) = self.tabs[index].dir.parent().map(Path::to_path_buf) else {
                        break;
                    };
                    self.tabs[index].dir = parent;
                    self.tabs[index].sweep = None;
                }
                self.reload_pane(select.clone().filter(|_| index == active && pane == panes));
            }
            self.active = active;
        }
        self.refresh_preview();
    }

    // ---- Copying, moving, renaming -----------------------------------------

    /// Follows a change Estiba made itself: marks and tabs move with what was
    /// renamed, the scan loses what is gone, and what appeared inside the
    /// scanned folder is measured in the background and added to it.
    fn files_changed(&mut self, change: Change, cx: &mut Context<Self>) {
        let moved = |path: &Path| {
            change.renamed.iter().find_map(|(from, to)| {
                path.strip_prefix(from).ok().map(|rest| {
                    if rest.as_os_str().is_empty() {
                        to.clone()
                    } else {
                        to.join(rest)
                    }
                })
            })
        };
        for mark in &mut self.marks {
            if let Some(path) = moved(&mark.path) {
                if let Some(name) = path.file_name() {
                    mark.name = name.to_string_lossy().into_owned().into();
                }
                mark.path = path;
            }
        }
        self.marks
            .retain(|mark| !change.gone.iter().any(|path| mark.path.starts_with(path)));
        Self::each_pane(&mut self.tabs, |tab| {
            if let Some(dir) = moved(&tab.dir) {
                tab.dir = dir;
            }
            tab.selected.clear();
            tab.sweep_changed(&change.gone, &change.renamed);
        });
        self.tags.changed(&change.gone, &change.renamed);
        if self.places.follow(moved) {
            self.keep_bookmarks(cx);
        }
        self.git.touched_everywhere();
        self.sync_clipboard();
        if let Some(clip) = &mut self.clipboard {
            let before = clip.paths.len();
            clip.paths
                .retain(|path| !change.gone.iter().any(|gone| path.starts_with(gone)));
            // What is gone cannot be pasted, here or anywhere else. The
            // list another program wrote is only ever emptied, since it may
            // hold more than names.
            if clip.paths.is_empty() {
                clip::clear();
                self.clipboard = None;
            } else if clip.own && clip.paths.len() < before {
                clip::write(&clip.paths, clip.cut);
            }
            self.clipboard_seen = clip::sequence();
        }

        let mut measure = Vec::new();
        if let Some(scan) = &mut self.scan {
            let inside = |path: &PathBuf| path.starts_with(&scan.root) && *path != scan.root;
            if change.gone.iter().chain(&change.appeared).any(inside) {
                let scan = Arc::make_mut(scan);
                for path in change.gone.iter().chain(&change.appeared) {
                    if let Some(node) = scan.find(path) {
                        scan.remove(node);
                    }
                }
                measure = change
                    .appeared
                    .iter()
                    .filter(|path| {
                        path.parent()
                            .is_some_and(|parent| scan.find(parent).is_some())
                    })
                    .cloned()
                    .collect();
                self.scan_generation += 1;
            }
        }
        self.tell_running_scan(&change.gone, &change.appeared);
        let renamed = change.renamed.iter().flat_map(|(from, to)| [from, to]);
        self.sizes_touched(change.gone.iter().chain(&change.appeared).chain(renamed));
        self.after_files_changed(change.select);

        if measure.is_empty() {
            return;
        }
        let generation = self.scan_generation;
        cx.spawn(async move |this, cx| {
            let measured = cx
                .background_spawn(async move {
                    measure
                        .into_iter()
                        .filter_map(|path| scan::scan_any(&path, &Progress::default()))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Anything else that touched the scan meanwhile makes these
                // numbers doubtful. A rescan puts them right.
                if this.scan_generation != generation {
                    return;
                }
                let Some(scan) = &mut this.scan else { return };
                let scan = Arc::make_mut(scan);
                for tree in measured {
                    let parent = tree.root.parent().and_then(|parent| scan.find(parent));
                    if let Some(parent) = parent
                        && scan.find(&tree.root).is_none()
                    {
                        scan.graft(parent, tree);
                    }
                }
                this.scan_generation += 1;
                this.rebuild_mark_index();
                this.rebuild_rows();
                this.refresh_sizes();
                cx.notify();
            });
        })
        .detach();
    }

    /// Follows files that came back from somewhere Estiba does not list as
    /// a folder, such as the Recycle Bin.
    pub fn files_appeared(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.files_changed(
            Change {
                appeared: paths,
                ..Change::default()
            },
            cx,
        );
    }

    pub fn copy_to_clipboard(&mut self, cut: bool) {
        let paths: Vec<PathBuf> = self.targets().into_iter().map(|entry| entry.path).collect();
        if paths.is_empty() {
            return;
        }
        if !clip::write(&paths, cut) {
            self.notice = Some(t("Another program is using the clipboard. Try once more.").into());
            return;
        }
        self.clipboard_seen = clip::sequence();
        self.notice = Some(
            if cut {
                tn!(
                    paths.len(),
                    "{} item ready to move. Ctrl+V pastes it here or in another program.",
                    "{} items ready to move. Ctrl+V pastes them here or in another program."
                )
            } else {
                tn!(
                    paths.len(),
                    "{} item ready to copy. Ctrl+V pastes it here or in another program.",
                    "{} items ready to copy. Ctrl+V pastes them here or in another program."
                )
            }
            .into(),
        );
        self.clipboard = Some(Clip {
            paths,
            cut,
            own: true,
        });
    }

    /// Looks at the Windows clipboard again when it has changed, so that
    /// what another program copied or cut can be pasted here.
    pub fn sync_clipboard(&mut self) {
        let sequence = clip::sequence();
        if sequence == self.clipboard_seen {
            return;
        }
        self.clipboard_seen = sequence;
        self.clipboard = clip::read().map(|files| Clip {
            paths: files.paths,
            cut: files.cut,
            own: false,
        });
    }

    /// Copies or moves what Ctrl+C or Ctrl+X took into the folder of the
    /// active tab, in the background.
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(why) = self.place_refuses() {
            self.notice = Some(why.into());
            return;
        }
        self.end_sweep(None);
        self.sync_clipboard();
        let Some(clip) = &self.clipboard else {
            self.notice = Some(
                t("No files to paste. Copy with Ctrl+C or cut with Ctrl+X first, here or in another program.")
                    .into(),
            );
            return;
        };
        let kind = if clip.cut {
            ops::Kind::Move
        } else {
            ops::Kind::Copy
        };
        let sources = clip.paths.clone();
        let folder = self.tab().dir.clone();
        self.transfer(kind, sources, folder, cx);
    }

    /// Copies or moves `sources` into `folder`, in the background and in its
    /// turn. When names are taken there, it asks what to do first.
    pub(crate) fn transfer(
        &mut self,
        kind: ops::Kind,
        sources: Vec<PathBuf>,
        folder: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.notice = None;
        cx.spawn(async move |this, cx| {
            let (sources, folder, taken) = cx
                .background_spawn(async move {
                    let taken = pack::clashes(kind, &sources, &folder);
                    (sources, folder, taken)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if taken.is_empty() {
                    this.queue_job(kind, sources, folder, ops::Clash::KeepBoth, cx);
                } else {
                    this.menu = None;
                    this.clash = Some(ClashAsk {
                        kind,
                        count: sources.len(),
                        sources,
                        folder,
                        taken,
                        focused: CLASH_ANSWERS.len() - 1,
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes the answer to a clash, as a place in `CLASH_ANSWERS`.
    pub fn answer_clash(&mut self, answer: usize, cx: &mut Context<Self>) {
        let Some(ask) = self.clash.take() else {
            return;
        };
        match CLASH_ANSWERS.get(answer).copied().flatten() {
            Some(clash) => self.queue_job(ask.kind, ask.sources, ask.folder, clash, cx),
            None => {
                self.notice = Some(ask.kind.nothing().into());
            }
        }
    }

    fn clash_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(ask) = &mut self.clash else {
            return;
        };
        let last = CLASH_ANSWERS.len() - 1;
        match key {
            "escape" => self.answer_clash(0, cx),
            "left" | "up" => ask.focused = ask.focused.saturating_sub(1),
            "right" | "down" => ask.focused = (ask.focused + 1).min(last),
            "tab" => ask.focused = (ask.focused + 1) % (last + 1),
            "enter" | "space" => {
                let focused = ask.focused;
                self.answer_clash(focused, cx);
            }
            "s" => self.answer_clash(1, cx),
            "r" => self.answer_clash(2, cx),
            "k" => self.answer_clash(3, cx),
            _ => {}
        }
    }

    fn queue_job(
        &mut self,
        kind: ops::Kind,
        sources: Vec<PathBuf>,
        folder: PathBuf,
        clash: ops::Clash,
        cx: &mut Context<Self>,
    ) {
        self.queue_job_each(kind, sources, Vec::new(), folder, clash, cx);
    }

    /// `queue_job`, with a folder of its own for each source: `into` has
    /// one for each, somewhere below `folder`.
    pub(crate) fn queue_job_each(
        &mut self,
        kind: ops::Kind,
        sources: Vec<PathBuf>,
        into: Vec<PathBuf>,
        folder: PathBuf,
        clash: ops::Clash,
        cx: &mut Context<Self>,
    ) {
        self.next_job += 1;
        self.jobs.push(Job {
            id: self.next_job,
            kind,
            count: sources.len(),
            folder,
            progress: Arc::new(ops::Progress::default()),
            paused: false,
            started: false,
            sources,
            into,
            clash,
        });
        self.notice = None;
        self.run_queue(cx);
    }

    /// The copy or move that has its turn: the first that is not paused.
    pub fn running_job(&self) -> Option<usize> {
        self.jobs.iter().position(|job| !job.paused)
    }

    /// Gives the turn to the first copy that is not paused and holds the
    /// rest where they are. Run after anything that changes the list.
    fn run_queue(&mut self, cx: &mut Context<Self>) {
        let runner = self.running_job();
        for (index, job) in self.jobs.iter().enumerate() {
            job.progress
                .hold
                .store(Some(index) != runner, Ordering::Relaxed);
        }
        if let Some(cursor) = &mut self.queue_panel {
            *cursor = (*cursor).min(self.jobs.len().saturating_sub(1));
        }
        let Some(runner) = runner else {
            return;
        };
        if !self.ticking {
            self.ticking = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let running = this
                        .update(cx, |this, cx| {
                            cx.notify();
                            this.ticking = this.running_job().is_some();
                            this.ticking
                        })
                        .unwrap_or(false);
                    if !running {
                        break;
                    }
                }
            })
            .detach();
        }

        let job = &mut self.jobs[runner];
        if job.started {
            return;
        }
        job.started = true;
        let (id, kind, clash) = (job.id, job.kind, job.clash);
        let sources = std::mem::take(&mut job.sources);
        let into = std::mem::take(&mut job.into);
        let (folder, progress) = (job.folder.clone(), job.progress.clone());
        if kind == ops::Kind::Move {
            self.release_media();
        }
        let started = SystemTime::now();
        cx.spawn(async move |this, cx| {
            let (outcome, replaced) = cx
                .background_spawn(async move {
                    // What a replace sends to the Recycle Bin is measured
                    // for the log while it is still there.
                    let mut into = into.into_iter();
                    let each: Vec<(PathBuf, PathBuf)> = sources
                        .into_iter()
                        .map(|source| (source, into.next().unwrap_or_else(|| folder.clone())))
                        .collect();
                    let mut before: Vec<deleted::Item> = if clash == ops::Clash::Replace {
                        pack::clashes_each(kind, &each)
                            .iter()
                            .map(|path| deleted::measure(path))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let outcome = pack::run(kind, &each, clash, &progress);
                    before.retain(|item| outcome.replaced.contains(&item.path));
                    (outcome, before)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.finish_transfer(id, kind, started, outcome, replaced, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Pauses a copy, or lets a paused one go on when its turn comes.
    pub fn pause_job(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(job) = self.jobs.get_mut(index) {
            job.paused = !job.paused;
            self.run_queue(cx);
        }
    }

    /// Stops a copy. One whose turn never came just leaves the list.
    pub fn cancel_job(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.get(index) else {
            return;
        };
        if job.started {
            job.progress.cancel.store(true, Ordering::Relaxed);
        } else {
            self.jobs.remove(index);
        }
        self.run_queue(cx);
    }

    /// The copy the status bar shows: the one running, or else the first.
    pub fn shown_job(&self) -> Option<usize> {
        self.running_job().or((!self.jobs.is_empty()).then_some(0))
    }

    pub fn toggle_queue_panel(&mut self) {
        self.queue_panel = match self.queue_panel {
            Some(_) => None,
            None => Some(self.shown_job().unwrap_or(0)),
        };
        self.menu = None;
    }

    fn queue_key(&mut self, key: &str, control: bool, cx: &mut Context<Self>) {
        let Some(cursor) = self.queue_panel else {
            return;
        };
        let last = self.jobs.len().saturating_sub(1);
        match key {
            "escape" => self.queue_panel = None,
            "j" if control => self.queue_panel = None,
            "down" | "j" => self.queue_panel = Some((cursor + 1).min(last)),
            "up" | "k" => self.queue_panel = Some(cursor.saturating_sub(1)),
            "home" => self.queue_panel = Some(0),
            "end" => self.queue_panel = Some(last),
            "space" | "p" | "enter" => self.pause_job(cursor, cx),
            "delete" | "backspace" | "x" => self.cancel_job(cursor, cx),
            _ => {}
        }
    }

    fn finish_transfer(
        &mut self,
        id: u64,
        kind: ops::Kind,
        started: SystemTime,
        outcome: ops::Outcome,
        replaced: Vec<deleted::Item>,
        cx: &mut Context<Self>,
    ) {
        self.jobs.retain(|job| job.id != id);
        let count = outcome.done.len() as u64;
        let mut parts = Vec::new();
        if count > 0 {
            parts.push(kind.did(count));
        } else if outcome.failures.is_empty() && !outcome.cancelled {
            parts.push(kind.nothing().to_string());
        }
        if outcome.cancelled {
            parts.push(if count > 0 {
                t("Cancelled before the rest.").to_string()
            } else {
                format!("{} {}", t("Cancelled."), kind.nothing())
            });
        }
        if outcome.renamed > 0 {
            parts.push(tn!(
                outcome.renamed,
                "{} item got a number because the name was taken.",
                "{} items got a number because the name was taken."
            ));
        }
        if outcome.skipped > 0 {
            parts.push(tn!(
                outcome.skipped,
                "{} item stayed where it was because the name was taken.",
                "{} items stayed where they were because the name was taken."
            ));
        }
        if !outcome.replaced.is_empty() {
            parts.push(tn!(
                outcome.replaced.len(),
                "{} item went to the Recycle Bin to make room.",
                "{} items went to the Recycle Bin to make room."
            ));
        }
        if outcome.links_skipped > 0 {
            parts.push(tn!(
                outcome.links_skipped,
                "{} folder link was left out.",
                "{} folder links were left out."
            ));
        }
        match outcome.failures.as_slice() {
            [] => {}
            [(path, reason)] => parts.push(tf!(
                "{} stayed where it was: {}",
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy(),
                reason
            )),
            [(_, reason), ..] => parts.push(tf!(
                "{} items stayed where they were. First problem: {}",
                outcome.failures.len(),
                reason
            )),
        }
        let told = pack::notice(kind, &outcome).unwrap_or_else(|| parts.join(" "));
        self.notice = Some(told.into());

        let moved = kind == ops::Kind::Move;
        let mut gone = outcome.replaced.clone();
        if moved {
            gone.extend(outcome.done.iter().map(|(from, _)| from.clone()));
        }
        let change = Change {
            gone,
            appeared: outcome.done.iter().map(|(_, to)| to.clone()).collect(),
            renamed: if moved {
                outcome.done.clone()
            } else {
                Vec::new()
            },
            select: outcome.done.first().map(|(_, to)| to.clone()),
        };
        // Two steps to take back: the copy first, then what made room for it.
        if !outcome.replaced.is_empty() {
            self.undo.push(Undo::Recycle {
                paths: outcome.replaced,
                at: started,
            });
        }
        if !outcome.done.is_empty() {
            self.undo.push(Undo::Transfer {
                kind,
                pairs: outcome.done,
            });
        }
        self.log_deletion(started, false, replaced, cx);
        self.files_changed(change, cx);
        self.run_queue(cx);
    }

    /// Edits the name of the entry under the cursor in its row. The name is
    /// selected up to the extension, so that typing replaces it.
    pub fn start_rename(&mut self) {
        if self.tab().selected.len() > 1 {
            self.start_bulk_rename();
            return;
        }
        let Some(entry) = self.tab().current() else {
            return;
        };
        let name = entry.name.to_string();
        let caret = match name.rfind('.') {
            Some(dot) if dot > 0 && !entry.is_dir => dot,
            _ => name.len(),
        };
        self.input = Some(Input::selected(InputKind::Rename, name, caret));
    }

    fn commit_rename(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(entry) = self.tab().current().cloned() else {
            return;
        };
        let name = name.trim().to_string();
        if name == *entry.name {
            return;
        }
        if let Some(problem) = ops::name_problem(&name) {
            self.notice = Some(problem.into());
            self.input = Some(Input::new(InputKind::Rename, name));
            return;
        }
        self.release_media();
        cx.spawn(async move |this, cx| {
            let from = entry.path.clone();
            let wanted = name.clone();
            let renamed = cx
                .background_spawn(async move { ops::rename(&from, &wanted) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match renamed {
                    Ok(to) => {
                        this.notice = None;
                        this.undo.push(Undo::Rename {
                            from: entry.path.clone(),
                            to: to.clone(),
                        });
                        this.files_changed(
                            Change {
                                gone: vec![entry.path.clone()],
                                appeared: vec![to.clone()],
                                renamed: vec![(entry.path, to.clone())],
                                select: Some(to),
                            },
                            cx,
                        );
                    }
                    Err(error) => {
                        this.notice = Some(
                            match error.kind() {
                                std::io::ErrorKind::AlreadyExists => tf!(
                                    "There is already something named \u{201c}{}\u{201d} here.",
                                    name
                                ),
                                std::io::ErrorKind::PermissionDenied => {
                                    t("Windows does not allow renaming this. It may be in use.")
                                        .to_string()
                                }
                                _ => tf!("Could not rename: {}", error),
                            }
                            .into(),
                        );
                        this.reload_tab(None);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the dialog that renames everything selected.
    fn start_bulk_rename(&mut self) {
        let tab = self.tab();
        let targets = self.targets();
        let old: Vec<(String, bool)> = targets
            .iter()
            .map(|entry| (entry.name.to_string(), entry.is_dir))
            .collect();
        self.bulk = Some(BulkRename {
            paths: targets.into_iter().map(|entry| entry.path).collect(),
            others: tab
                .entries
                .iter()
                .filter(|entry| !tab.selected.contains(&entry.path))
                .map(|entry| entry.name.to_lowercase())
                .collect(),
            find: String::new(),
            with: String::new(),
            field: 0,
            new: old.iter().map(|(name, _)| name.clone()).collect(),
            problems: vec![None; old.len()],
            old,
        });
        self.input = Some(Input::new(InputKind::Bulk, String::new()));
    }

    /// Gives the keys to one of the two fields of the dialog.
    pub fn bulk_field(&mut self, field: usize) {
        let Some(bulk) = &mut self.bulk else {
            return;
        };
        bulk.field = field;
        let text = if field == 0 { &bulk.find } else { &bulk.with };
        self.input = Some(Input::new(InputKind::Bulk, text.clone()));
    }

    pub fn close_bulk(&mut self) {
        self.bulk = None;
        self.input = None;
    }

    fn bulk_key(
        &mut self,
        key: &str,
        typed: Option<&str>,
        control: bool,
        plain: bool,
        cx: &mut Context<Self>,
    ) {
        match key {
            "escape" => self.close_bulk(),
            "enter" => self.commit_bulk(cx),
            "tab" | "down" | "up" => {
                let field = self.bulk.as_ref().map_or(0, |bulk| 1 - bulk.field);
                self.bulk_field(field);
            }
            _ => {
                self.input_key(key, typed, control, plain, cx);
                let (Some(bulk), Some(input)) = (&mut self.bulk, &self.input) else {
                    return;
                };
                if bulk.field == 0 {
                    bulk.find.clone_from(&input.text);
                } else {
                    bulk.with.clone_from(&input.text);
                }
                bulk.new = ops::new_names(&bulk.old, &bulk.find, &bulk.with);
                bulk.problems = ops::rename_problems(&bulk.old, &bulk.new, &bulk.others);
            }
        }
    }

    /// Renames what the dialog shows, unless a name cannot be given.
    pub fn commit_bulk(&mut self, cx: &mut Context<Self>) {
        let Some(bulk) = &self.bulk else {
            return;
        };
        if bulk.blocked() > 0 || bulk.changing() == 0 {
            return;
        }
        let pairs: Vec<(PathBuf, String)> = (0..bulk.old.len())
            .filter(|&index| bulk.changes(index))
            .map(|index| (bulk.paths[index].clone(), bulk.new[index].clone()))
            .collect();
        self.close_bulk();
        self.release_media();
        cx.spawn(async move |this, cx| {
            let (done, failures) = cx
                .background_spawn(async move { ops::rename_all(&pairs) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut notice = if done.is_empty() {
                    t("Nothing was renamed.").to_string()
                } else {
                    tn!(done.len(), "Renamed {} item.", "Renamed {} items.")
                };
                if let Some((_, error)) = failures.first() {
                    let why = match error.kind() {
                        std::io::ErrorKind::AlreadyExists => {
                            t("the new one was taken.").to_string()
                        }
                        std::io::ErrorKind::PermissionDenied => {
                            t("Windows did not allow it. It may be in use.").to_string()
                        }
                        _ => error.to_string(),
                    };
                    notice.push(' ');
                    notice.push_str(&tn!(
                        failures.len(),
                        "{} item kept its name: {}",
                        "{} items kept their names: {}",
                        why
                    ));
                }
                this.notice = Some(notice.into());
                if done.is_empty() {
                    this.reload_tab(None);
                } else {
                    this.undo.push(Undo::Renames(done.clone()));
                    this.files_changed(
                        Change {
                            gone: done.iter().map(|(from, _)| from.clone()).collect(),
                            appeared: done.iter().map(|(_, to)| to.clone()).collect(),
                            select: done.first().map(|(_, to)| to.clone()),
                            renamed: done,
                        },
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Makes "New folder" in the active tab and starts renaming it, as
    /// Explorer does.
    pub fn new_folder(&mut self, cx: &mut Context<Self>) {
        if let Some(why) = self.place_refuses() {
            self.notice = Some(why.into());
            return;
        }
        // It is made in the folder itself, which then has to be on show.
        self.end_sweep(None);
        let dir = self.tab().dir.clone();
        cx.spawn(async move |this, cx| {
            let created = cx
                .background_spawn(async move { ops::new_folder(&dir) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match created {
                    Ok(path) => {
                        this.mode = Mode::Browse;
                        this.notice = None;
                        this.undo.push(Undo::NewFolder(path.clone()));
                        // A filter or the hidden-files rule could keep the
                        // new folder out of sight.
                        this.tab_mut().filter.clear();
                        this.files_changed(
                            Change {
                                appeared: vec![path.clone()],
                                select: Some(path.clone()),
                                ..Change::default()
                            },
                            cx,
                        );
                        if this.tab().current().is_some_and(|entry| entry.path == path) {
                            this.start_rename();
                        }
                    }
                    Err(error) => {
                        this.notice = Some(
                            match error.kind() {
                                std::io::ErrorKind::PermissionDenied => {
                                    t("Windows does not allow new folders here.").to_string()
                                }
                                _ => tf!("Could not create a folder: {}", error),
                            }
                            .into(),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes back the last copy, move, rename, new folder or trip to the
    /// Recycle Bin. A copy is undone by sending the copies to the Recycle Bin.
    pub fn undo(&mut self, cx: &mut Context<Self>) {
        if !self.jobs.is_empty() || self.deleting {
            self.notice = Some(t("Wait for the running operation to finish.").into());
            return;
        }
        let Some(step) = self.undo.pop() else {
            self.notice = Some(t("Nothing to undo.").into());
            return;
        };
        self.release_media();
        let recycled_at = match &step {
            Undo::Recycle { at, .. } => Some(*at),
            _ => None,
        };
        cx.spawn(async move |this, cx| {
            let (change, notice) = cx.background_spawn(async move { undo_step(step) }).await;
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(notice.into());
                if let Some(at) = recycled_at {
                    this.unlog_restored(at, change.appeared.clone(), cx);
                }
                this.files_changed(change, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn action_enabled(&self, action: Action) -> bool {
        if let Some(allowed) = self.place_allows(action) {
            return allowed;
        }
        let on_entry = self.tab().current().is_some();
        match action {
            Action::Paste => self.clipboard.is_some(),
            Action::CopyAcross | Action::MoveAcross => on_entry && self.other_dir().is_some(),
            Action::NewFolder | Action::Terminal => self.tab().error.is_none(),
            Action::OpenWith | Action::OpenOutside => {
                self.tab().current().is_some_and(|entry| !entry.is_dir)
            }
            Action::Undo => !self.undo.is_empty(),
            Action::Recycle | Action::DeleteForever => on_entry && !self.deleting,
            Action::Checksums => self.can_checksum(),
            Action::Extract => self.can_extract(),
            _ => on_entry,
        }
    }

    pub fn run_action(&mut self, action: Action, cx: &mut Context<Self>) {
        // These say why when there is nothing for them to do.
        let explains = matches!(action, Action::Paste | Action::Undo | Action::Extract);
        if !self.action_enabled(action) && !explains {
            return;
        }
        match action {
            Action::Open => self.enter_current(cx),
            Action::OpenOutside => self.open_current(cx),
            Action::Reveal => {
                if let Some(entry) = self.tab().current() {
                    cx.reveal_path(&entry.path);
                }
            }
            Action::ShellMenu => self.shell_menu(),
            Action::Checksums => self.checksums(cx),
            Action::Tags => self.tag_selection(),
            Action::OpenWith => {
                if let Some(entry) = self.tab().current() {
                    outside::open_with(entry.path.clone());
                }
            }
            Action::CopyPath => {
                let paths: Vec<PathBuf> =
                    self.targets().into_iter().map(|entry| entry.path).collect();
                cx.write_to_clipboard(ClipboardItem::new_string(outside::as_text(&paths)));
                self.notice = Some(tn!(paths.len(), "Path copied.", "{} paths copied.").into());
            }
            Action::Terminal => {
                let dir = self.tab().dir.clone();
                cx.spawn(async move |this, cx| {
                    let started = cx
                        .background_spawn(async move { outside::terminal(&dir) })
                        .await;
                    if started.is_err() {
                        let _ = this.update(cx, |this, cx| {
                            this.notice = Some(t("Windows could not start a terminal.").into());
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            Action::Properties => {
                let paths = self.targets().into_iter().map(|entry| entry.path).collect();
                outside::properties(paths);
            }
            Action::Pin => self.toggle_pin(cx),
            Action::Copy => self.copy_to_clipboard(false),
            Action::Cut => self.copy_to_clipboard(true),
            Action::Paste => self.paste(cx),
            Action::CopyAcross | Action::MoveAcross => {
                if let Some(folder) = self.other_dir().map(Path::to_path_buf) {
                    let sources = self.targets().into_iter().map(|entry| entry.path).collect();
                    let kind = if action == Action::MoveAcross {
                        ops::Kind::Move
                    } else {
                        ops::Kind::Copy
                    };
                    self.transfer(kind, sources, folder, cx);
                }
            }
            Action::SelectAll | Action::Invert => {
                let tab = &mut self.tabs[self.active];
                tab.selected = tab
                    .view
                    .iter()
                    .map(|&index| &tab.entries[index].path)
                    .filter(|path| action == Action::SelectAll || !tab.selected.contains(*path))
                    .cloned()
                    .collect();
            }
            Action::Restore => self.restore_from_bin(cx),
            Action::Compress => self.compress(cx),
            Action::Extract => self.extract(cx),
            Action::Rename => self.start_rename(),
            Action::NewFolder => self.new_folder(cx),
            Action::Undo => self.undo(cx),
            Action::Mark => {
                let targets = self.targets();
                self.toggle_marks(targets, cx);
                if self.tab().selected.is_empty() {
                    self.move_cursor(1);
                }
                self.tab_mut().selected.clear();
            }
            Action::Recycle | Action::DeleteForever => {
                let targets = self.targets();
                let total = targets.iter().map(|entry| entry.size).sum();
                let paths: Vec<PathBuf> = targets.into_iter().map(|entry| entry.path).collect();
                // What is in the Recycle Bin can only go for good.
                if action == Action::DeleteForever || self.in_bin() {
                    self.ask_permanent_delete(paths, total);
                } else {
                    self.delete(paths, false, cx);
                }
            }
        }
    }

    /// Opens the menu at a point of the window, for the entry under the
    /// cursor.
    pub fn open_menu(&mut self, x: f32, y: f32) {
        self.input = None;
        self.carry.menu_at = (x, y);
        // What goes to the other pane is only offered when there is one.
        let across =
            |item: &Option<Action>| matches!(item, Some(Action::CopyAcross | Action::MoveAcross));
        let split = self.other_dir().is_some();
        let items: Vec<Option<Action>> = self.place_menu().unwrap_or_else(|| {
            MENU.into_iter()
                .filter(|item| split || !across(item))
                .collect()
        });
        let focused = items
            .iter()
            .position(|item| item.is_some_and(|action| self.action_enabled(action)))
            .unwrap_or(0);
        self.menu = Some(Menu {
            x,
            y,
            items,
            focused,
            scroll: ScrollHandle::new(),
        });
    }

    fn menu_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(menu) = &self.menu else { return };
        let count = menu.items.len();
        let usable =
            |index: usize| menu.items[index].is_some_and(|action| self.action_enabled(action));
        let walk = |forward: bool| {
            (1..=count)
                .map(|step| {
                    if forward {
                        (menu.focused + step) % count
                    } else {
                        (menu.focused + count - step) % count
                    }
                })
                .find(|&index| usable(index))
        };
        match key {
            "down" | "j" | "tab" => {
                if let Some(next) = walk(true) {
                    menu.scroll.scroll_to_item(next);
                    self.menu.as_mut().unwrap().focused = next;
                }
            }
            "up" | "k" => {
                if let Some(previous) = walk(false) {
                    menu.scroll.scroll_to_item(previous);
                    self.menu.as_mut().unwrap().focused = previous;
                }
            }
            "enter" | "space" => {
                let action = menu.items[menu.focused];
                self.menu = None;
                if let Some(action) = action {
                    self.run_action(action, cx);
                }
            }
            // The key that opened this menu, again: the menu of Windows.
            "f10" | "apps" | "menu" => {
                self.menu = None;
                self.run_action(Action::ShellMenu, cx);
            }
            _ => self.menu = None,
        }
    }

    // ---- Disk usage --------------------------------------------------------

    pub fn start_scan(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.begin_scan(root, false, cx);
    }

    /// Measures a whole NTFS drive from its file table, which takes
    /// administrator rights.
    pub fn start_fast_scan(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.begin_scan(root, true, cx);
    }

    /// Measures what is on show again, the way it was measured.
    pub fn rescan(&mut self, cx: &mut Context<Self>) {
        if let Some(scan) = &self.scan {
            self.begin_scan(scan.root.clone(), scan.from_table, cx);
        }
    }

    fn begin_scan(&mut self, root: PathBuf, from_table: bool, cx: &mut Context<Self>) {
        if special::is_bin(&root) {
            self.notice = Some(t("The Recycle Bin is not a folder a scan can measure.").into());
            return;
        }
        if self.off_disk(&root) {
            self.notice =
                Some(t("A scan measures folders on disk, not what is in an archive.").into());
            return;
        }
        self.stop_scan();
        let progress = Arc::new(Progress::default());
        // The empty path stands for every drive, as it does in the scan.
        let several = root.as_os_str().is_empty();
        let places: Vec<PathBuf> = if several {
            self.refresh_drives();
            self.drives.iter().map(|drive| drive.root.clone()).collect()
        } else {
            Vec::new()
        };
        let expected = self
            .space_under(&root)
            .map(|(free, total)| total.saturating_sub(free));
        self.scanning = Some(Scanning {
            root: root.clone(),
            progress: progress.clone(),
            expected,
            before: None,
            gone: Vec::new(),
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
                        this.is_running(&ticker)
                    })
                    .unwrap_or(false);
                if !running {
                    break;
                }
            }
        })
        .detach();

        // What the scan has found so far goes on show while it runs. Putting
        // it together takes longer the more there is, so the looks are spaced
        // by what the last one cost.
        let watched = progress.clone();
        let place = root.clone();
        cx.spawn(async move |this, cx| {
            let mut pause = Duration::from_millis(400);
            loop {
                cx.background_executor().timer(pause).await;
                let (worker, target) = (watched.clone(), place.clone());
                let began = Instant::now();
                let partial = cx
                    .background_spawn(async move { scan::so_far(&target, &worker) })
                    .await;
                pause = (began.elapsed() * 4).max(Duration::from_secs(1));
                let running = this
                    .update(cx, |this, cx| {
                        if !this.is_running(&watched) {
                            return false;
                        }
                        if let Some(partial) = partial {
                            this.show_partial(partial);
                            cx.notify();
                        }
                        true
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
            let (result, notice) = cx
                .background_spawn(async move {
                    if several {
                        (scan::scan_several(&places, &worker), None)
                    } else if from_table {
                        scan_from_table(&target, &worker)
                    } else {
                        (scan::scan(&target, &worker), None)
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.is_running(&progress) {
                    return;
                }
                let Some(mut scan) = result else {
                    this.stop_scan();
                    this.notice = notice;
                    cx.notify();
                    return;
                };
                let Some(scanning) = this.scanning.take() else {
                    return;
                };
                let free = this.space_under(&root).map_or(0, |(free, _)| free);
                forget(&mut scan, &scanning.gone);
                this.disk.missed = false;
                // The scan this one replaces is what it is compared with,
                // unless the user is already comparing with another. A scan
                // too short for a first look replaces the one still on show.
                let replaced = match &scanning.before {
                    Some(before) => before.scan.clone(),
                    None => this.scan.clone(),
                }
                .filter(|before| disk::same_place(&before.root, &scan.root));
                let again = replaced.is_some();
                if let Some(before) = replaced
                    && !this.disk.comparing
                {
                    this.disk.earlier = Some(before);
                }
                if scanning.before.is_some() || again {
                    this.scan_free = free;
                    this.disk.opened_from = None;
                    this.replace_scan(scan);
                    this.refresh_sizes();
                } else {
                    this.adopt_scan(scan, free, None);
                }
                if notice.is_some() {
                    this.notice = notice;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Free and total bytes of what a scan of `root` covers, when that is a
    /// whole drive or all of them. `None` for a folder.
    fn space_under(&self, root: &Path) -> Option<(u64, u64)> {
        if root.as_os_str().is_empty() {
            let drives = self.drives.iter();
            let spaces = drives.filter_map(|drive| files::disk_space(&drive.root));
            Some(spaces.fold((0, 0), |sum, space| (sum.0 + space.0, sum.1 + space.1)))
        } else if root.parent().is_none() {
            files::disk_space(root)
        } else {
            None
        }
    }

    /// True while disk usage asks what to scan.
    pub fn choosing_scan(&self) -> bool {
        self.scan.is_none() && self.scanning.is_none()
    }

    fn is_running(&self, progress: &Arc<Progress>) -> bool {
        self.scanning
            .as_ref()
            .is_some_and(|scanning| Arc::ptr_eq(&scanning.progress, progress))
    }

    /// True while disk usage shows what a running scan has found so far.
    pub fn scan_is_live(&self) -> bool {
        matches!(&self.scanning, Some(scanning) if scanning.before.is_some())
    }

    /// The scan whose numbers are final: not the one that is still running.
    pub(crate) fn settled_scan(&self) -> Option<Arc<Scan>> {
        match &self.scanning {
            Some(Scanning {
                before: Some(before),
                ..
            }) => before.scan.clone(),
            _ => self.scan.clone(),
        }
    }

    fn show_partial(&mut self, mut partial: Scan) {
        let Some(scanning) = &mut self.scanning else {
            return;
        };
        forget(&mut partial, &scanning.gone);
        if scanning.before.is_some() {
            self.replace_scan(partial);
            return;
        }
        scanning.before = Some(Shown {
            scan: self.scan.take(),
            free: self.scan_free,
            opened_from: self.disk.opened_from.take(),
        });
        self.adopt_scan(partial, 0, None);
    }

    /// Has a running scan leave out what was deleted meanwhile, and takes it
    /// out of the scan that waits behind the running one.
    fn tell_running_scan(&mut self, gone: &[PathBuf], appeared: &[PathBuf]) {
        let Some(scanning) = &mut self.scanning else {
            return;
        };
        scanning.gone.retain(|path| !appeared.contains(path));
        scanning.gone.extend(
            gone.iter()
                .filter(|path| path.starts_with(&scanning.root))
                .cloned(),
        );
        if let Some(Shown {
            scan: Some(scan), ..
        }) = &mut scanning.before
        {
            forget(Arc::make_mut(scan), gone);
        }
    }

    /// Makes `scan` the one every view shows. `opened_from` is the file it
    /// was read from, when it was not measured just now.
    pub fn adopt_scan(&mut self, scan: Scan, free: u64, opened_from: Option<PathBuf>) {
        self.show_scan(Some(Arc::new(scan)), free, opened_from);
    }

    /// Leaves disk usage with nothing measured, ready to choose what to scan.
    pub fn close_scan(&mut self) {
        self.show_scan(None, 0, None);
    }

    fn show_scan(&mut self, scan: Option<Arc<Scan>>, free: u64, opened_from: Option<PathBuf>) {
        self.scan_free = free;
        self.scan = scan;
        self.disk.opened_from = opened_from;
        self.disk.filtered = None;
        self.disk.missed = false;
        let earlier = self.disk.earlier.as_ref().map(|earlier| &earlier.root);
        let same = self.scan.as_ref().map(|scan| &scan.root).zip(earlier);
        if !same.is_some_and(|(now, then)| disk::same_place(now, then)) {
            self.disk.earlier = None;
            self.disk.comparing = false;
        }
        self.forget_changes();
        self.scan_generation += 1;
        self.expanded = HashSet::from([scan::ROOT]);
        self.disk_cursor = 0;
        self.hover_node = None;
        self.rebuild_rows();
        self.rebuild_mark_index();
        self.refresh_sizes();
    }

    /// Stops a running scan and puts back what was on show before it.
    pub fn stop_scan(&mut self) {
        let Some(scanning) = self.scanning.take() else {
            return;
        };
        scanning.progress.cancel.store(true, Ordering::Relaxed);
        if let Some(before) = scanning.before {
            self.show_scan(before.scan, before.free, before.opened_from);
        }
    }

    pub fn rebuild_rows(&mut self) {
        let selected = self.rows.get(self.disk_cursor).map(|&(node, _)| node);
        self.rows.clear();
        let Some(scan) = self.shown_scan() else {
            return;
        };
        // While two scans are compared, what grew the most comes first.
        let changes = self.changes();
        let mut rows = Vec::new();
        let mut pending = vec![(scan::ROOT, 0u16)];
        while let Some((node, depth)) = pending.pop() {
            rows.push((node, depth));
            if !self.expanded.contains(&node) {
                continue;
            }
            let children = &scan.node(node).children;
            let Some(changes) = changes else {
                pending.extend(children.iter().rev().map(|&child| (child, depth + 1)));
                continue;
            };
            // Reversed first, so that what changed the same stays by size.
            let mut children: Vec<u32> = children.iter().rev().copied().collect();
            children.sort_by_cached_key(|&child| {
                let was = changes.get(child as usize).copied().flatten();
                disk::growth(scan.node(child).size, was)
            });
            pending.extend(children.into_iter().map(|child| (child, depth + 1)));
        }
        self.rows = rows;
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
        let Some(scan) = self.shown_scan() else {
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
        let (Some(scan), Some(node)) = (self.shown_scan(), self.disk_node()) else {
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
        let (Some(scan), Some(node)) = (self.shown_scan(), self.disk_node()) else {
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
        let Some(scan) = self.shown_scan() else {
            return;
        };
        let path = scan.path_of(node);
        if path.as_os_str().is_empty() {
            return;
        }
        self.mode = Mode::Browse;
        match path.parent() {
            Some(parent) if node != scan::ROOT => self.navigate(parent.to_path_buf(), Some(path)),
            _ => self.navigate(path, None),
        }
    }

    pub fn node_entry(&self, node: u32) -> Option<Entry> {
        let scan = self.shown_scan()?;
        // A scanned place is not something to mark or delete: it is the
        // folder the user chose, or a whole drive.
        if node == treemap::FREE_SPACE || scan.is_place(node) {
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
            cloud: false,
            category: info.category,
        })
    }

    pub fn toggle_node_mark(&mut self, node: u32, cx: &mut Context<Self>) {
        if let Some(entry) = self.node_entry(node) {
            self.toggle_marks(vec![entry], cx);
        }
    }

    // ---- Updates ------------------------------------------------------------

    /// Checks when Estiba starts and every two hours after that, and sooner
    /// after a failure. Does nothing in a build that did not come from a
    /// release.
    fn keep_up_to_date(&mut self, cx: &mut Context<Self>) {
        let Some(running) = self.updates.running.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_spawn(async move {
                if let Ok(exe) = std::env::current_exe() {
                    update::remove_previous(&exe);
                }
                if let Some(folder) = settings::downloads_folder() {
                    update::tidy_downloads(&folder, &running, update::ARCH);
                }
            })
            .await;
            loop {
                let Ok(check) = this.update(cx, |this, cx| this.check_for_updates(cx)) else {
                    break;
                };
                check.await;
                let Ok(failures) = this.update(cx, |this, _| this.updates.failures) else {
                    break;
                };
                let wait = match failures {
                    0 => UPDATE_CHECK_EVERY,
                    failures => {
                        (UPDATE_RETRY_AFTER * (1 << (failures - 1).min(4))).min(UPDATE_CHECK_EVERY)
                    }
                };
                cx.background_executor().timer(wait).await;
            }
        })
        .detach();
    }

    /// Asks GitHub once, and downloads what it finds. The task ends when
    /// there is nothing left to do for this check.
    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let busy = self.updates.checking
            || matches!(
                self.updates.state,
                UpdateState::Downloading { .. } | UpdateState::Restarting
            );
        let Some(running) = self.updates.running.clone().filter(|_| !busy) else {
            return Task::ready(());
        };
        self.updates.checking = true;
        self.updates.recheck = false;
        let track = self.updates.track;
        let etag = self
            .updates
            .feed
            .as_ref()
            .filter(|(feed_track, _, _)| *feed_track == track)
            .and_then(|(_, etag, _)| etag.clone());

        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_spawn(async move { update::fetch_releases(track, etag.as_deref()) })
                .await;
            let Ok(Some((release, progress))) = this.update(cx, |this, cx| {
                cx.notify();
                this.finish_check(track, &running, fetched, cx)
            }) else {
                return;
            };

            let version = release.version.clone();
            let worker = progress.clone();
            let downloaded = cx
                .background_spawn(async move {
                    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
                    if !update::can_replace(&exe) {
                        return Ok(None);
                    }
                    let folder = settings::downloads_folder()
                        .ok_or(t("Windows did not say where app data is kept."))?;
                    update::download(&release, update::ARCH, &folder, &worker)
                        .map(Some)
                        .map_err(|error| format!("{error:#}"))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let current = matches!(
                    &this.updates.state,
                    UpdateState::Downloading { progress: shown, .. } if Arc::ptr_eq(shown, &progress)
                );
                if !current {
                    return;
                }
                this.updates.state = match downloaded {
                    Ok(Some(file)) => UpdateState::Ready { version, file },
                    Ok(None) => UpdateState::Blocked { version },
                    Err(message) => {
                        this.updates.failures += 1;
                        UpdateState::Failed {
                            message: message.into(),
                        }
                    }
                };
                if this.updates.recheck {
                    this.check_for_updates(cx).detach();
                }
                cx.notify();
            });
        })
    }

    /// Takes in the answer to a check. Returns the release to download, if
    /// there is one that is not here yet.
    fn finish_check(
        &mut self,
        track: Track,
        running: &Version,
        fetched: anyhow::Result<update::Feed>,
        cx: &mut Context<Self>,
    ) -> Option<(Release, Arc<update::Progress>)> {
        self.updates.checking = false;
        if self.updates.recheck || track != self.updates.track {
            self.check_for_updates(cx).detach();
            return None;
        }
        let releases = match fetched {
            Ok(update::Feed::Fresh { etag, releases }) => {
                let releases = Rc::new(releases);
                self.updates.feed = Some((track, etag, releases.clone()));
                releases
            }
            Ok(update::Feed::NotModified) => match &self.updates.feed {
                Some((_, _, releases)) => releases.clone(),
                None => Rc::new(Vec::new()),
            },
            Err(error) => {
                self.updates.failures += 1;
                self.updates.check_error = Some(format!("{error:#}").into());
                return None;
            }
        };
        self.updates.failures = 0;
        self.updates.check_error = None;
        self.updates.checked = Some(SystemTime::now());

        let Some(release) = update::pick(&releases, running, track, update::ARCH) else {
            self.updates.state = UpdateState::Idle;
            return None;
        };
        let settled = match &self.updates.state {
            UpdateState::Ready { version, .. } | UpdateState::Blocked { version } => {
                *version == release.version
            }
            _ => false,
        };
        if settled {
            return None;
        }
        let progress = Arc::new(update::Progress::default());
        self.updates.state = UpdateState::Downloading {
            version: release.version.clone(),
            progress: progress.clone(),
        };

        let ticker = progress.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let downloading = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        matches!(
                            &this.updates.state,
                            UpdateState::Downloading { progress, .. } if Arc::ptr_eq(progress, &ticker)
                        )
                    })
                    .unwrap_or(false);
                if !downloading {
                    break;
                }
            }
        })
        .detach();
        Some((release.clone(), progress))
    }

    pub fn set_update_track(&mut self, track: Track, cx: &mut Context<Self>) {
        if track == self.updates.track {
            return;
        }
        self.updates.track = track;
        self.updates.recheck = true;
        cx.background_spawn(async move {
            let mut settings = Settings::load();
            settings.update_track = Some(track);
            settings.save();
        })
        .detach();
        self.check_for_updates(cx).detach();
    }

    /// Swaps the exe for the downloaded one and starts it with the same tabs
    /// and the same deletion list.
    pub fn restart_to_update(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Ready { version, file } = &self.updates.state else {
            return;
        };
        if self.deleting {
            self.notice = Some(t("Wait for the deletion to finish before restarting.").into());
            return;
        }
        let (version, file) = (version.clone(), file.clone());
        let session = self.session(true);
        self.updates.state = UpdateState::Restarting;
        cx.spawn(async move |this, cx| {
            let swapped = cx
                .background_spawn(async move {
                    let exe = std::env::current_exe()?;
                    update::install(&file, &exe)?;
                    let mut next = std::process::Command::new(&exe);
                    if session.save().is_ok() {
                        next.arg(RESTORE_FLAG);
                    }
                    if let Err(error) = next.spawn() {
                        let _ = update::roll_back(&exe);
                        return Err(error);
                    }
                    Ok(())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match swapped {
                    Ok(()) => cx.quit(),
                    Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                        this.updates.state = UpdateState::Blocked { version };
                    }
                    Err(error) => {
                        this.updates.state = UpdateState::Failed {
                            message: tf!("The update could not be installed: {}", error).into(),
                        };
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The sentence the About panel shows about updates.
    pub fn update_status(&self) -> String {
        let updates = &self.updates;
        if updates.running.is_none() {
            return t("This build did not come from a release, so it does not update itself.")
                .to_string();
        }
        match &updates.state {
            UpdateState::Restarting => t("Restarting\u{2026}").to_string(),
            UpdateState::Downloading { version, progress } => {
                let done = progress.done.load(Ordering::Relaxed);
                let total = progress.total.load(Ordering::Relaxed);
                tf!(
                    "Downloading {}: {} of {}",
                    version,
                    files::format_size(done),
                    files::format_size(total)
                )
            }
            UpdateState::Ready { version, .. } => {
                tf!("{} is downloaded and checked. Restart to use it.", version)
            }
            UpdateState::Blocked { version } => tf!(
                "{} is out, but Windows does not let Estiba write to the folder it runs from, so it cannot replace itself. Download it from the release page.",
                version
            ),
            UpdateState::Failed { message } => message.to_string(),
            UpdateState::Idle if updates.checking => t("Checking\u{2026}").to_string(),
            UpdateState::Idle => match (&updates.check_error, updates.checked) {
                (Some(error), _) => tf!("Could not check. {}", error),
                (None, Some(checked)) => {
                    tf!("Up to date. Checked at {}.", files::format_clock(checked))
                }
                (None, None) => t("Not checked yet.").to_string(),
            },
        }
    }

    /// The controls of the About panel, in the order the keyboard walks them.
    pub fn update_actions(&self) -> Vec<UpdateAction> {
        let mut actions = Vec::new();
        if self.updates.running.is_some() {
            actions.push(UpdateAction::Track(Track::Stable));
            actions.push(UpdateAction::Track(Track::Nightly));
            match self.updates.state {
                UpdateState::Ready { .. } => actions.push(UpdateAction::Restart),
                UpdateState::Downloading { .. } | UpdateState::Restarting => {}
                _ => actions.push(UpdateAction::Check),
            }
        }
        actions.push(UpdateAction::ReleasePage);
        actions
    }

    pub fn toggle_about(&mut self) {
        self.updates.panel = match self.updates.panel {
            Some(_) => None,
            None => {
                let actions = self.update_actions();
                let main = actions
                    .iter()
                    .position(|action| !matches!(action, UpdateAction::Track(_)))
                    .unwrap_or(0);
                let blocked = matches!(self.updates.state, UpdateState::Blocked { .. });
                Some(if blocked { actions.len() - 1 } else { main })
            }
        };
        self.input = None;
        self.settings_dialog = None;
    }

    pub fn run_update_action(&mut self, action: UpdateAction, cx: &mut Context<Self>) {
        match action {
            UpdateAction::Track(track) => self.set_update_track(track, cx),
            UpdateAction::Check => {
                // Asking by hand tries again what an earlier check gave up on.
                if matches!(
                    self.updates.state,
                    UpdateState::Blocked { .. } | UpdateState::Failed { .. }
                ) {
                    self.updates.state = UpdateState::Idle;
                }
                self.check_for_updates(cx).detach();
            }
            UpdateAction::Restart => self.restart_to_update(cx),
            UpdateAction::ReleasePage => {
                let page = match &self.updates.state {
                    UpdateState::Ready { version, .. }
                    | UpdateState::Blocked { version }
                    | UpdateState::Downloading { version, .. } => version.release_page(),
                    _ => update::releases_page(),
                };
                cx.open_url(&page);
            }
        }
    }

    fn about_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let actions = self.update_actions();
        let focused = self.updates.panel.unwrap_or(0).min(actions.len() - 1);
        match key {
            "escape" | "f1" => self.updates.panel = None,
            "tab" | "right" | "down" | "l" | "j" => {
                self.updates.panel = Some((focused + 1) % actions.len());
            }
            "left" | "up" | "h" | "k" => {
                self.updates.panel = Some((focused + actions.len() - 1) % actions.len());
            }
            "enter" | "space" => {
                self.run_update_action(actions[focused], cx);
                let after = self.update_actions();
                self.updates.panel = Some(
                    after
                        .iter()
                        .position(|action| *action == actions[focused])
                        .unwrap_or(after.len() - 1),
                );
            }
            _ => {}
        }
    }

    // ---- Keyboard ----------------------------------------------------------

    pub fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let key = keystroke.key.as_str();
        let typed = keystroke.key_char.as_deref();
        let modifiers = keystroke.modifiers;
        // AltGr arrives as Ctrl and Alt with a character: # and \ on a
        // Spanish keyboard. That is typing, not a shortcut.
        let alt_gr = modifiers.control && modifiers.alt && typed.is_some();
        let typing_control = modifiers.control && !alt_gr;
        let plain = !modifiers.platform && (alt_gr || (!modifiers.control && !modifiers.alt));
        // AltGr types a character. It holds no Ctrl and no Alt of a shortcut.
        let (control, alt) = if alt_gr {
            (false, false)
        } else {
            (modifiers.control, modifiers.alt)
        };
        let chord = commands::chord(key, typed, modifiers.shift, control, alt);
        cx.notify();

        if self.confirm.is_some() {
            self.confirm_key(key, cx);
            return;
        }
        if self.clash.is_some() {
            self.clash_key(key, cx);
            return;
        }
        // The key that opens a list or a panel closes it, whichever key the
        // user gave it.
        if self.places.list.is_some() {
            if self.closes_list("go-to", &chord, typed, plain) {
                self.places.list = None;
            } else {
                self.places_key(key, typed, typing_control, plain, cx);
            }
            return;
        }
        if self.find.is_some() {
            if self.closes_list("find", &chord, typed, plain) {
                self.find = None;
            } else {
                self.find_key(key, typed, typing_control, plain, cx);
            }
            return;
        }
        if self.tags.list.is_some() {
            if self.closes_list("browse.tags", &chord, typed, plain) {
                self.tags.list = None;
            } else {
                self.tags_key(key, typed, typing_control, plain, cx);
            }
            return;
        }
        if self.compare.is_some() {
            if self.closes_list("compare-panes", &chord, typed, plain) {
                self.compare = None;
            } else {
                self.compare_key(key, modifiers.shift, cx);
            }
            return;
        }
        if self.queue_panel.is_some() {
            if self.closes_list("copies", &chord, typed, plain) {
                self.queue_panel = None;
            } else {
                self.queue_key(key, modifiers.control, cx);
            }
            return;
        }
        if self.updates.panel.is_some() {
            if self.closes_list("about", &chord, typed, plain) {
                self.updates.panel = None;
            } else {
                self.about_key(key, cx);
            }
            return;
        }
        if self.settings_dialog.is_some() {
            if self.closes_list("settings", &chord, typed, plain) {
                self.settings_dialog = None;
            } else {
                self.settings_key(key, modifiers.control, cx);
            }
            return;
        }
        if self.menu.is_some() {
            self.menu_key(key, cx);
            return;
        }
        if self.bulk.is_some() {
            self.bulk_key(key, typed, typing_control, plain, cx);
            return;
        }
        if self.input.is_some() {
            self.input_key(key, typed, typing_control, plain, cx);
            return;
        }
        if self.palette.is_some() {
            self.palette_key(key, typed, &chord, typing_control, plain, window, cx);
            return;
        }

        match self.command_for(&chord) {
            // A key the command starts with does what it always did.
            Some(command) if command.keys.contains(&chord.as_str()) => {
                self.act(key, typed, modifiers.shift, control, alt, window, cx);
            }
            // A key the user gave it does what its first key does.
            Some(command) => self.run_command(command, window, cx),
            // A character AltGr typed with nowhere to go, or a key the user
            // took away from its command and gave to no other.
            None if alt_gr || self.starts_with_key(&chord) => {}
            // A key that no row of the table has still gets here, so that
            // one added without its row works until it has it. Give it the
            // row: the list of commands only knows the table, and only a key
            // in the table can be changed.
            None => self.act(key, typed, modifiers.shift, control, alt, window, cx),
        }
    }

    /// What a key does where no dialog, list or field takes it. `on_key` and
    /// the list of commands both end here.
    #[allow(clippy::too_many_arguments)]
    pub fn act(
        &mut self,
        key: &str,
        typed: Option<&str>,
        shift: bool,
        control: bool,
        alt: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if control && !alt {
            match key {
                "1" => self.set_mode(Mode::Browse),
                "2" => self.set_mode(Mode::Disk),
                "3" => self.set_mode(Mode::Deletion),
                "t" if shift && self.mode == Mode::Browse => {
                    self.run_action(Action::Terminal, cx);
                }
                "t" => {
                    self.mode = Mode::Browse;
                    self.new_tab();
                }
                "w" => self.close_tab(self.active, cx),
                "tab" => {
                    let count = self.tabs.len();
                    let next = if shift {
                        (self.active + count - 1) % count
                    } else {
                        (self.active + 1) % count
                    };
                    self.select_tab(next);
                }
                "l" => self.edit_path(),
                "d" if shift && self.mode == Mode::Browse => self.compare_panes(cx),
                "d" => self.toggle_bookmark(cx),
                "g" => self.toggle_places(),
                "p" if shift => self.toggle_palette(),
                "p" => self.toggle_find(),
                "s" if shift && self.mode == Mode::Disk => self.save_map_picture(cx),
                "s" if self.mode == Mode::Disk => self.export_scan(cx),
                "o" if self.mode == Mode::Disk => self.open_saved_scan(cx),
                "a" if self.mode == Mode::Disk && self.choosing_scan() => {
                    self.start_scan(PathBuf::new(), cx)
                }
                "h" => {
                    self.show_hidden = !self.show_hidden;
                    self.reload_tab(None);
                    // A look left the hidden ones out, or took them in.
                    self.sweep_again(cx);
                }
                "r" => {
                    self.refresh_drives();
                    self.reload_tab(None);
                    self.measure_again();
                }
                "f" if shift && self.mode == Mode::Browse => self.toggle_flat(cx),
                "f" if self.mode == Mode::Browse => self.edit_search(),
                "enter" if self.mode == Mode::Browse => self.show_in_its_folder(),
                "a" if self.mode == Mode::Browse => self.run_action(Action::SelectAll, cx),
                "i" if self.mode == Mode::Browse => self.run_action(Action::Invert, cx),
                "c" if shift && self.mode == Mode::Browse => {
                    self.run_action(Action::CopyAcross, cx);
                }
                "x" if shift && self.mode == Mode::Browse => {
                    self.run_action(Action::MoveAcross, cx);
                }
                "c" if self.mode == Mode::Browse => self.run_action(Action::Copy, cx),
                "x" if self.mode == Mode::Browse => self.run_action(Action::Cut, cx),
                "v" if self.mode == Mode::Browse => self.run_action(Action::Paste, cx),
                "n" if shift && self.mode == Mode::Browse => {
                    self.run_action(Action::NewFolder, cx);
                }
                "z" => self.run_action(Action::Undo, cx),
                "q" => cx.quit(),
                "j" => self.toggle_queue_panel(),
                "b" => self.toggle_bin(),
                "," => self.toggle_settings(cx),
                "up" | "down" | "left" | "right" | "home" | "end" | "pageup" | "pagedown"
                    if self.in_scope(commands::Scope::Sheets) =>
                {
                    self.sheet_key(key);
                }
                _ => {}
            }
            return;
        }
        if key == "f1" {
            self.toggle_about();
            return;
        }
        if alt {
            match key {
                "left" => self.go_back(),
                "right" => self.go_forward(),
                "up" => self.go_parent(),
                "d" => self.edit_path(),
                "1" => self.set_mode(Mode::Browse),
                "2" => self.set_mode(Mode::Disk),
                "3" => self.set_mode(Mode::Deletion),
                "enter" if self.mode == Mode::Browse && self.viewer.is_none() => {
                    self.run_action(Action::Properties, cx);
                }
                _ => {}
            }
            return;
        }

        if typed == Some("?") {
            self.toggle_palette();
            return;
        }

        match self.mode {
            Mode::Browse => self.browse_key(key, typed, shift, window, cx),
            Mode::Disk if typed == Some("/") && self.scan.is_some() => self.edit_filter(),
            Mode::Disk => self.disk_key(key, shift, cx),
            Mode::Deletion => self.deletion_key(key, shift, cx),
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
        if self.viewer.is_some() {
            self.viewer_key(key, shift, cx);
            return;
        }
        let height = f32::from(window.viewport_size().height);
        let grid = self.tab().layout == Layout::Grid;
        let across = self.tab().across as isize;
        let page = if grid {
            let list = height - title_bar_h() - toolbar_h() - column_head_h() - status_h();
            ((list / grid_row_h()) as isize).max(1) * across
        } else {
            (height / row_h()) as isize - 6
        };
        if typed == Some("/") {
            self.input = Some(Input::new(InputKind::Filter, self.tab().filter.clone()));
            return;
        }
        if typed == Some("#") {
            self.checksums(cx);
            return;
        }
        // With Shift, a key that moves the cursor selects from where the
        // first such key found it to where this one leaves it.
        let moves = matches!(key, "down" | "up" | "pagedown" | "pageup" | "home" | "end")
            || (grid && matches!(key, "left" | "right"));
        if shift && moves {
            let tab = self.tab();
            let from = tab.anchor.unwrap_or(tab.cursor);
            self.browse_key(key, typed, false, window, cx);
            self.select_range(from, self.tab().cursor);
            return;
        }
        self.tab_mut().anchor = None;
        match key {
            "f10" if shift => self.open_menu_at_cursor(window),
            "apps" | "menu" => self.open_menu_at_cursor(window),
            "f2" => self.run_action(Action::Rename, cx),
            "f3" => self.toggle_second_pane(),
            "f" => self.fill_window(),
            "i" => self.toggle_preview_facts(cx),
            "w" => self.toggle_wrap(cx),
            "c" => self.toggle_source(),
            "tab" => self.switch_pane(),
            "p" if self.media.is_some() => self.toggle_playing(),
            // Keys that need no modifier on a Spanish keyboard either.
            "," if self.media.is_some() => self.seek_by(-SEEK_STEP),
            "." if self.media.is_some() => self.seek_by(SEEK_STEP),
            "-" if self.media.is_some() => self.set_volume(self.volume - VOLUME_STEP, true, cx),
            "+" | "=" if self.media.is_some() => {
                self.set_volume(self.volume + VOLUME_STEP, true, cx);
            }
            "," if self.pdf.is_some() => self.turn_page(-1),
            "." if self.pdf.is_some() => self.turn_page(1),
            "," if self.previews.slides().is_some() => self.turn_slide(-1),
            "." if self.previews.slides().is_some() => self.turn_slide(1),
            "," if self.previews.sheets().is_some() => self.turn_sheet(-1),
            "." if self.previews.sheets().is_some() => self.turn_sheet(1),
            "," if self.previews.hex.is_some() => self.hex_page(-1),
            "." if self.previews.hex.is_some() => self.hex_page(1),
            "," if self.previews.has_page() => self.document_page(-1.),
            "." if self.previews.has_page() => self.document_page(1.),
            "s" if shift => self.set_sort(self.sort, cx),
            "s" => {
                let position = SortKey::ALL
                    .iter()
                    .position(|&key| key == self.sort)
                    .unwrap_or(0);
                self.set_sort(SortKey::ALL[(position + 1) % SortKey::ALL.len()], cx);
            }
            "v" => self.set_layout(self.tab().layout.next(), cx),
            // Thumbnails run both ways, so the arrows move among them and
            // only Enter and Backspace change folder.
            "down" | "j" if grid => self.move_cursor(across),
            "up" | "k" if grid => self.move_cursor(-across),
            "right" | "l" if grid => self.move_cursor(1),
            "left" | "h" if grid => self.move_cursor(-1),
            "down" | "j" => self.move_cursor(1),
            "up" | "k" => self.move_cursor(-1),
            "pagedown" => self.move_cursor(page.max(1)),
            "pageup" => self.move_cursor(-page.max(1)),
            "g" if shift => self.set_cursor(usize::MAX),
            "end" => self.set_cursor(usize::MAX),
            "home" | "g" => self.set_cursor(0),
            "enter" if shift => self.run_action(Action::OpenWith, cx),
            "enter" | "right" | "l" => self.enter_current(cx),
            "o" => self.run_action(Action::OpenOutside, cx),
            "left" | "h" | "backspace" => self.go_parent(),
            "space" if self.choices.space == OnSpace::Look => self.look_at_current(),
            "space" | "insert" => {
                let cursor = self.tab().cursor;
                self.toggle_selected(cursor);
                self.move_cursor(1);
            }
            "m" => self.run_action(Action::Mark, cx),
            "y" => self.run_action(Action::CopyPath, cx),
            "b" => self.run_action(Action::Pin, cx),
            "t" if shift => self.toggle_tag_list(),
            "t" => self.run_action(Action::Tags, cx),
            "r" => self.run_action(Action::Restore, cx),
            "z" => self.run_action(Action::Compress, cx),
            "e" => self.run_action(Action::Extract, cx),
            "delete" if shift => self.run_action(Action::DeleteForever, cx),
            "delete" => self.run_action(Action::Recycle, cx),
            "f5" if self.tab().sweep.is_some() => self.sweep_again(cx),
            "f5" => {
                self.refresh_drives();
                self.reload_tab(None);
                self.measure_again();
                self.git.touched_everywhere();
            }
            "escape" => {
                // One thing per press: the selection and the filter first,
                // then what a look found, and a running copy only when
                // there is nothing else to drop.
                let tab = self.tab();
                if self.wide {
                    self.wide = false;
                } else if !tab.selected.is_empty() || !tab.filter.is_empty() {
                    self.tab_mut().selected.clear();
                    if !self.tab().filter.is_empty() {
                        self.set_filter(String::new());
                    }
                } else if tab.sweep.is_some() {
                    self.end_sweep(None);
                } else if let Some(job) = self.shown_job() {
                    self.cancel_job(job, cx);
                } else if self.clipboard.as_ref().is_some_and(|clip| clip.own) {
                    clip::clear();
                    self.clipboard = None;
                    self.clipboard_seen = clip::sequence();
                    self.notice = None;
                } else {
                    self.notice = None;
                }
            }
            _ => {}
        }
    }

    /// Opens the menu next to the cursor, for the Menu key and Shift+F10.
    fn open_menu_at_cursor(&mut self, window: &Window) {
        let width = f32::from(window.viewport_size().width);
        let rail = rail_width(width);
        let (parent, left, right) = self.browse_widths();
        let tab = self.tab();
        // What lies to the left of the pane with the keys, and its width.
        let (before, pane) = match &tab.other {
            Some(_) if tab.other_on_left => (left, right),
            _ => (parent, left),
        };
        let scrolled = f32::from(tab.scroll.0.borrow().base_handle.offset().y);
        let top = title_bar_h() + toolbar_h() + column_head_h();
        let (x, y) = if tab.layout == Layout::Grid {
            let tile = (pane - 2. * GRID_PAD) / tab.across as f32;
            let across = (tab.cursor % tab.across) as f32;
            let down = (tab.cursor / tab.across) as f32;
            (
                GRID_PAD + (across + 0.5) * tile,
                (down + 0.75) * grid_row_h() + scrolled,
            )
        } else {
            (48., (tab.cursor + 1) as f32 * row_h() + scrolled)
        };
        self.open_menu(rail + before + x, top + y.max(0.));
    }

    fn disk_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        // With results on show, Escape first backs out of the filter, the
        // zoom and the lists, as it does once the scan is done.
        if key == "escape" && self.scanning.is_some() && !self.scan_is_live() {
            self.stop_scan();
            return;
        }
        if self.choosing_scan() {
            let drive = self.drives.iter().find(|drive| {
                let mut letter = [0; 4];
                key.eq_ignore_ascii_case(drive.letter.encode_utf8(&mut letter))
            });
            let drive = drive.map(|drive| (drive.root.clone(), drive.has_file_table));
            match (key, drive) {
                ("enter", _) => {
                    let folder = self.tab().dir.clone();
                    self.start_scan(folder, cx);
                }
                (_, Some((root, true))) if shift => self.start_fast_scan(root, cx),
                (_, Some((root, _))) => self.start_scan(root, cx),
                _ => {}
            }
            return;
        }
        if self.disk_pane_key(key, shift, cx) {
            return;
        }
        match key {
            "escape" => self.stop_scan(),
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
                    if entry.is_dir && self.scan_is_live() {
                        self.notice = Some(
                            t(
                                "This folder is still being measured. Delete it when the scan is \
                               done, or mark it with M.",
                            )
                            .into(),
                        );
                    } else if shift {
                        self.ask_permanent_delete(vec![entry.path], entry.size);
                    } else {
                        self.delete(vec![entry.path], false, cx);
                    }
                }
            }
            "f5" => self.rescan(cx),
            _ => {}
        }
    }

    fn deletion_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        if self.cleanup_key(key, shift, cx) {
            return;
        }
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
                if self.confirm.as_ref().is_some_and(|c| c.on_delete_button) {
                    self.confirm_delete(cx);
                } else {
                    self.confirm = None;
                }
            }
            _ => {}
        }
    }

    pub fn edit_path(&mut self) {
        self.mode = Mode::Browse;
        let path = self.tab().dir.to_string_lossy().into_owned();
        let end = path.len();
        self.input = Some(Input::selected(InputKind::Path, path, end));
    }

    pub fn edit_filter(&mut self) {
        if self.mode == Mode::Disk && self.scan.is_some() {
            self.input = Some(Input::new(InputKind::ScanFilter, self.disk.filter.clone()));
            return;
        }
        self.mode = Mode::Browse;
        self.input = Some(Input::new(InputKind::Filter, self.tab().filter.clone()));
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
                match kind {
                    InputKind::Filter => self.set_filter(String::new()),
                    InputKind::ScanFilter => self.set_scan_filter(String::new(), cx),
                    _ => {}
                }
                return;
            }
            "enter" => {
                let text = input.text.trim().trim_matches('"').to_string();
                self.input = None;
                match kind {
                    InputKind::Path if !text.is_empty() => {
                        self.open_place(PathBuf::from(text), cx);
                    }
                    InputKind::Rename => self.commit_rename(text, cx),
                    InputKind::Search if self.search_contents => {
                        self.sweep(What::Contents(text), cx);
                    }
                    InputKind::Search => self.sweep(What::Names(text), cx),
                    _ => {}
                }
                return;
            }
            "tab" if kind == InputKind::Search => {
                self.search_contents = !self.search_contents;
                return;
            }
            "a" if control => {
                input.anchor = Some(0);
                input.caret = input.text.len();
            }
            "backspace" | "delete" if input.cut_selection() => {}
            "backspace" if control => {
                let before = &input.text[..input.caret];
                let trimmed = before.trim_end_matches(['\\', '/', ' ']);
                let cut = trimmed.rfind(['\\', '/', ' ']).map_or(0, |index| index + 1);
                input.text.replace_range(cut..input.caret, "");
                input.caret = cut;
            }
            "backspace" => {
                let start = input.step(false);
                input.text.replace_range(start..input.caret, "");
                input.caret = start;
            }
            "delete" => {
                let end = input.step(true);
                input.text.replace_range(input.caret..end, "");
            }
            "left" | "right" | "home" | "end" => {
                let selection = input.selection();
                input.anchor = None;
                input.caret = match (key, selection) {
                    ("left", Some(range)) => range.start,
                    ("right", Some(range)) => range.end,
                    ("left", None) => input.step(false),
                    ("right", None) => input.step(true),
                    ("home", _) => 0,
                    _ => input.text.len(),
                };
            }
            "v" if control => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    input.insert(text.lines().next().unwrap_or(""));
                }
            }
            "down" | "up" if kind == InputKind::Filter => {
                let delta = if key == "down" { 1 } else { -1 };
                self.move_cursor(delta);
                return;
            }
            _ => {
                if plain && let Some(typed) = typed {
                    input.insert(typed);
                }
            }
        }
        match kind {
            InputKind::Filter => {
                let text = input.text.clone();
                self.set_filter(text);
            }
            InputKind::ScanFilter => {
                let text = input.text.clone();
                self.set_scan_filter(text, cx);
            }
            _ => {}
        }
    }

    fn set_filter(&mut self, filter: String) {
        let show_hidden = self.show_hidden;
        let order = (self.sort, self.sort_descending);
        let tab = self.tab_mut();
        let keep = tab.current().map(|entry| entry.path.clone());
        tab.filter = filter;
        tab.apply_filter(show_hidden, order);
        if let Some(keep) = keep {
            tab.put_cursor_on(&keep);
        }
        tab.show_cursor();
        self.refresh_preview();
    }
}

pub fn read_error(error: &std::io::Error) -> String {
    match error.kind() {
        // What an archive says of itself is a sentence already.
        std::io::ErrorKind::InvalidData => error.to_string(),
        std::io::ErrorKind::PermissionDenied => {
            t("Windows keeps this folder closed to your account.").to_string()
        }
        std::io::ErrorKind::NotFound => t("This folder no longer exists.").to_string(),
        _ => tf!("This folder could not be read: {}", error),
    }
}

pub fn is_previewable_image(name: &str) -> bool {
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "svg"
    ) || crate::wic::Kind::of(name).is_some()
}

/// Whether a file shows as a page and is written as text a person reads.
pub fn page_and_source(name: &str) -> bool {
    matches!(DocKind::of(name), Some(DocKind::Markdown | DocKind::Html))
}

pub fn has_extension(name: &str, wanted: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case(wanted))
}

/// The start of a file as the preview of a text, when it is one. The rest
/// is read as the view goes down to it.
fn read_text_preview(path: &Path, name: &str) -> Option<Preview> {
    use std::io::Read;
    let mut buffer = Vec::with_capacity(TEXT_PREVIEW_BYTES);
    fs::File::open(path)
        .ok()?
        .take(TEXT_PREVIEW_BYTES as u64)
        .read_to_end(&mut buffer)
        .ok()?;
    text_start(&buffer, name, Some(path))
}

/// The start of a file as the preview of a text, when it is one.
pub fn text_preview(buffer: Vec<u8>, name: &str) -> Option<Preview> {
    text_start(&buffer, name, None)
}

/// That preview from the first bytes of the file. With the path of the
/// file, the rest can be read later. Without, the preview is its start.
fn text_start(buffer: &[u8], name: &str, path: Option<&Path>) -> Option<Preview> {
    if buffer.is_empty() || buffer.contains(&0) {
        return None;
    }
    let last = buffer.len() < TEXT_PREVIEW_BYTES;
    let taken = take_lines(buffer, last, false);
    let language = syntax::language(name);
    let mut carry = syntax::Carry::Nothing;
    let spans = language.map_or_else(Vec::new, |language| {
        language.highlight_on(&taken.rows, &mut carry)
    });
    let longest = (0..taken.rows.len())
        .max_by_key(|&index| taken.rows[index].len())
        .unwrap_or(0);
    let mut numbers = Vec::new();
    number_rows(&mut numbers, &taken.starts);
    let goes_on = !last || taken.bytes < buffer.len();
    let more = path.filter(|_| goes_on).map(|path| More {
        path: path.to_path_buf(),
        at: taken.bytes as u64,
        open: taken.open,
        language,
        carry,
        asked: false,
    });
    Some(Preview::Text {
        scroll: ListState::new(taken.rows.len(), ListAlignment::Top, px(600.)),
        longest,
        lines: Rc::new(taken.rows),
        numbers: Rc::new(numbers),
        spans: Rc::new(spans),
        language: language.map(|language| language.name),
        truncated: goes_on && more.is_none(),
        more,
    })
}

/// Rows taken from some bytes of a text.
struct Taken {
    rows: Vec<SharedString>,
    /// Whether each row starts a line or goes on from the row before.
    starts: Vec<bool>,
    /// How many of the bytes the rows are.
    bytes: usize,
    /// Whether the last row is a line cut short, which goes on in the bytes
    /// that follow.
    open: bool,
}

/// The whole lines at the start of some bytes of a text, as 4,000 rows at
/// most. `last` says that the bytes reach the end of the file, where a line
/// needs no break after it, and `open` that they start inside a line.
fn take_lines(bytes: &[u8], last: bool, mut open: bool) -> Taken {
    let (mut rows, mut starts) = (Vec::new(), Vec::new());
    let mut at = 0;
    while at < bytes.len() && rows.len() < TEXT_PREVIEW_LINES {
        // Two bytes more, so that a line of just that length has its break.
        let window = &bytes[at..bytes.len().min(at + TEXT_ROW_BYTES + 2)];
        let (end, next, whole) = match window.iter().position(|&byte| byte == b'\n') {
            Some(length) => (at + length, at + length + 1, true),
            None if window.len() > TEXT_ROW_BYTES => {
                let end = at + whole_letters(&window[..TEXT_ROW_BYTES]);
                (end, end, false)
            }
            None if last => (bytes.len(), bytes.len(), true),
            // The rest of this line is in the bytes that follow.
            None => break,
        };
        let row = String::from_utf8_lossy(&bytes[at..end]);
        let row = row.strip_suffix('\r').filter(|_| whole).unwrap_or(&row);
        rows.push(row.replace('\t', "    ").into());
        starts.push(!open);
        open = !whole;
        at = next;
    }
    Taken {
        rows,
        starts,
        bytes: at,
        open,
    }
}

/// Gives each new row the number of the line it starts, counted on from the
/// rows before, or none where it goes on from the row before it.
fn number_rows(numbers: &mut Vec<u32>, starts: &[bool]) {
    let mut number = last_line(numbers);
    numbers.extend(starts.iter().map(|&start| {
        if start {
            number += 1;
            number
        } else {
            0
        }
    }));
}

/// The number of the last line among some rows.
pub fn last_line(numbers: &[u32]) -> u32 {
    numbers
        .iter()
        .rev()
        .find(|number| **number != 0)
        .copied()
        .unwrap_or(0)
}

/// How many of some bytes of UTF-8 are whole letters: all of them, or all
/// but the letter the end cuts in two.
fn whole_letters(bytes: &[u8]) -> usize {
    let tail = bytes.len().saturating_sub(4);
    let Some(start) = bytes[tail..].iter().rposition(|byte| byte & 0xC0 != 0x80) else {
        return bytes.len();
    };
    let start = tail + start;
    let needs = match bytes[start] {
        0xF0.. => 4,
        0xE0.. => 3,
        0xC0.. => 2,
        _ => 1,
    };
    if start > 0 && bytes.len() - start < needs {
        start
    } else {
        bytes.len()
    }
}

/// The rows of a text from a place in its file on, or nothing when the
/// file cannot be read there or what follows is not text.
fn read_more_text(
    path: &Path,
    at: u64,
    open: bool,
    language: Option<&'static syntax::Language>,
    mut carry: syntax::Carry,
) -> Option<Next> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut buffer = Vec::with_capacity(TEXT_PREVIEW_BYTES);
    file.take(TEXT_PREVIEW_BYTES as u64)
        .read_to_end(&mut buffer)
        .ok()?;
    if buffer.contains(&0) {
        return None;
    }
    let last = buffer.len() < TEXT_PREVIEW_BYTES;
    let taken = take_lines(&buffer, last, open);
    let spans = language.map_or_else(Vec::new, |language| {
        language.highlight_on(&taken.rows, &mut carry)
    });
    Some(Next {
        ended: last && taken.bytes == buffer.len(),
        at: at + taken.bytes as u64,
        open: taken.open,
        lines: taken.rows,
        starts: taken.starts,
        spans,
        carry,
    })
}

/// Takes one step back and says what changed and what to tell the user.
fn undo_step(step: Undo) -> (Change, String) {
    let name = |path: &Path| {
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned()
    };
    match step {
        Undo::Rename { from, to } => match ops::rename(&to, &name(&from)) {
            Ok(back) => (
                Change {
                    gone: vec![to.clone()],
                    appeared: vec![back.clone()],
                    renamed: vec![(to, back.clone())],
                    select: Some(back),
                },
                tf!("Renamed back to {}.", name(&from)),
            ),
            Err(error) => (
                Change::default(),
                tf!("Could not rename {} back: {}", name(&to), error),
            ),
        },
        Undo::Renames(pairs) => {
            let back: Vec<(PathBuf, String)> = pairs
                .iter()
                .map(|(from, to)| (to.clone(), name(from)))
                .collect();
            let (done, failures) = ops::rename_all(&back);
            let mut message = tn!(done.len(), "Gave {} name back.", "Gave {} names back.");
            if !failures.is_empty() {
                message.push(' ');
                message.push_str(&tn!(
                    failures.len(),
                    "{} item could not be renamed back.",
                    "{} items could not be renamed back."
                ));
            }
            (
                Change {
                    gone: done.iter().map(|(from, _)| from.clone()).collect(),
                    appeared: done.iter().map(|(_, to)| to.clone()).collect(),
                    select: done.first().map(|(_, to)| to.clone()),
                    renamed: done,
                },
                message,
            )
        }
        Undo::NewFolder(path) => match fs::remove_dir(&path) {
            Ok(()) => (
                Change {
                    gone: vec![path.clone()],
                    ..Change::default()
                },
                tf!("Removed {}.", name(&path)),
            ),
            Err(_) => (
                Change::default(),
                tf!("{} is not empty any more, so it stays.", name(&path)),
            ),
        },
        Undo::Transfer {
            kind: kind @ (ops::Kind::Copy | ops::Kind::Compress | ops::Kind::Extract),
            pairs,
        } => {
            let copies: Vec<PathBuf> = pairs
                .into_iter()
                .map(|(_, copy)| copy)
                .filter(|copy| fs::symlink_metadata(copy).is_ok())
                .collect();
            let failures = delete_paths(&copies, false);
            let gone: Vec<PathBuf> = copies.into_iter().filter(|copy| !copy.exists()).collect();
            let notice = match failures.first() {
                Some((_, reason)) => tf!("Could not take every copy back: {}", reason),
                None => pack::undone(kind, gone.len() as u64).unwrap_or_else(|| {
                    tn!(
                        gone.len(),
                        "Undid the copy: moved {} copy to the Recycle Bin.",
                        "Undid the copy: moved {} copies to the Recycle Bin."
                    )
                }),
            };
            (
                Change {
                    gone,
                    ..Change::default()
                },
                notice,
            )
        }
        Undo::Transfer {
            kind: ops::Kind::Move,
            pairs,
        } => {
            let mut change = Change::default();
            let mut stuck = 0u64;
            for (from, to) in pairs {
                let back = fs::symlink_metadata(&from).is_err()
                    && (fs::rename(&to, &from).is_ok()
                        || from.parent().is_some_and(|folder| {
                            // Another volume: copy back, then remove.
                            let moved = ops::transfer(
                                ops::Kind::Move,
                                std::slice::from_ref(&to),
                                folder,
                                ops::Clash::KeepBoth,
                                &ops::Progress::default(),
                            );
                            moved
                                .done
                                .first()
                                .is_some_and(|(_, landed)| fs::rename(landed, &from).is_ok())
                        }));
                if back {
                    change.gone.push(to.clone());
                    change.appeared.push(from.clone());
                    change.select.get_or_insert(from.clone());
                    change.renamed.push((to, from));
                } else {
                    stuck += 1;
                }
            }
            let notice = if stuck == 0 {
                tn!(
                    change.appeared.len(),
                    "Moved {} item back.",
                    "Moved {} items back."
                )
            } else {
                tn!(
                    stuck,
                    "{} item could not go back: the place is taken or the item is gone.",
                    "{} items could not go back: the place is taken or the item is gone."
                )
            };
            (change, notice)
        }
        Undo::Recycle { paths, at } => {
            let since = at
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs() as i64)
                - 2;
            let wanted: HashSet<&PathBuf> = paths.iter().collect();
            // The Recycle Bin may hold several items that came from one
            // path, and it restores none of them when asked for two. The
            // one this step sent there is the first since then: a later one
            // is a copy that took its place and was deleted in turn.
            let mut found: HashMap<PathBuf, trash::TrashItem> = HashMap::new();
            for item in trash::os_limited::list().unwrap_or_default() {
                let path = item.original_path();
                if item.time_deleted < since || !wanted.contains(&path) {
                    continue;
                }
                let earlier = found
                    .get(&path)
                    .is_none_or(|other| item.time_deleted < other.time_deleted);
                if earlier {
                    found.insert(path, item);
                }
            }
            let restored = trash::os_limited::restore_all(found.into_values());
            let back: Vec<PathBuf> = paths.into_iter().filter(|path| path.exists()).collect();
            let notice = match restored {
                Ok(()) if !back.is_empty() => tn!(
                    back.len(),
                    "Restored {} item from the Recycle Bin.",
                    "Restored {} items from the Recycle Bin."
                ),
                Ok(()) => t("Nothing to restore: the Recycle Bin no longer has it.").to_string(),
                Err(error) => tf!("Could not restore from the Recycle Bin: {}", error),
            };
            (
                Change {
                    select: back.first().cloned(),
                    appeared: back,
                    ..Change::default()
                },
                notice,
            )
        }
    }
}

/// Takes out of `scan` what is no longer on the disk.
/// Measures each path that changed on disk. A path comes with whether it is
/// new where it is. The answer has nothing for a path that is gone, and
/// leaves out what needs no measuring: a folder that only changed inside,
/// since what changed in it comes by itself, and what is inside a folder
/// that is measured or gone as a whole.
fn measure_changes(mut paths: Vec<(PathBuf, bool)>) -> Vec<(PathBuf, Option<Scan>)> {
    paths.sort();
    let mut measured: Vec<(PathBuf, Option<Scan>)> = Vec::new();
    let mut whole: Option<PathBuf> = None;
    for (path, new) in paths {
        if whole.as_ref().is_some_and(|whole| path.starts_with(whole)) {
            continue;
        }
        let is_dir = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta.is_dir(),
            Err(_) => {
                whole = Some(path.clone());
                measured.push((path, None));
                continue;
            }
        };
        if is_dir && !new {
            continue;
        }
        let tree = scan::scan_any(&path, &Progress::default());
        if is_dir || tree.is_none() {
            whole = Some(path.clone());
        }
        measured.push((path, tree));
    }
    measured
}

/// Measures a drive from its file table, and folder by folder when the table
/// cannot be read. With the scan comes what the user has to be told.
fn scan_from_table(root: &Path, progress: &Progress) -> (Option<Scan>, Option<SharedString>) {
    match mft::scan(root, progress) {
        Ok(scan) => (scan, None),
        Err(mft::Failed::Declined) => (
            None,
            Some(t("A fast scan needs administrator rights.").into()),
        ),
        Err(mft::Failed::Unreadable(error)) => {
            progress.files.store(0, Ordering::Relaxed);
            progress.bytes.store(0, Ordering::Relaxed);
            let scan = scan::scan(root, progress);
            let notice = scan.is_some().then(|| {
                tf!(
                    "Scanned folder by folder: the file table of {} could not be read ({}).",
                    files::place_name(root),
                    error
                )
                .into()
            });
            (scan, notice)
        }
    }
}

fn forget(scan: &mut Scan, gone: &[PathBuf]) {
    for path in gone {
        if let Some(node) = scan.find(path) {
            scan.remove(node);
        }
    }
}

fn delete_paths(paths: &[PathBuf], permanently: bool) -> Vec<(PathBuf, String)> {
    let mut failures = Vec::new();
    // Asked to recycle where there is no bin, Windows deletes for good.
    let lost = match permanently {
        true => Vec::new(),
        false => ops::without_bin(paths).map_or(Vec::new(), |(_, lost)| lost),
    };
    for path in paths {
        let result = if lost.contains(path) {
            Err(t("There is no Recycle Bin there.").to_string())
        } else if !permanently {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_taken_whole_until_the_file_ends() {
        let taken = take_lines(b"one\r\ntwo\n\tthr", false, false);
        assert_eq!(taken.rows, ["one", "two"]);
        assert_eq!((taken.bytes, taken.open), (9, false));
        let taken = take_lines(b"one\r\ntwo\n\tthr", true, false);
        assert_eq!(taken.rows, ["one", "two", "    thr"]);
        assert_eq!(taken.starts, [true, true, true]);
        assert_eq!(taken.bytes, 13);
        let many = "x\n".repeat(TEXT_PREVIEW_LINES + 5);
        let taken = take_lines(many.as_bytes(), true, false);
        assert_eq!(
            (taken.rows.len(), taken.bytes),
            (TEXT_PREVIEW_LINES, 2 * TEXT_PREVIEW_LINES)
        );
    }

    #[test]
    fn a_line_too_long_for_a_row_goes_on_in_the_next() {
        // The second row would end inside the "ñ", so it ends before it.
        let long = format!(
            "{}ñ{}\nshort",
            "a".repeat(2 * TEXT_ROW_BYTES - 1),
            "b".repeat(10)
        );
        let taken = take_lines(long.as_bytes(), true, false);
        let lengths: Vec<usize> = taken.rows.iter().map(|row| row.len()).collect();
        assert_eq!(lengths, [TEXT_ROW_BYTES, TEXT_ROW_BYTES - 1, 12, 5]);
        assert_eq!(taken.starts, [true, false, false, true]);
        let mut numbers = vec![7, 0];
        number_rows(&mut numbers, &taken.starts);
        assert_eq!(numbers, [7, 0, 8, 0, 0, 9]);
        assert_eq!(last_line(&numbers), 9);
        // A line of just the length of a row is one row.
        let fits = format!("{}\r\nnext", "a".repeat(TEXT_ROW_BYTES));
        assert_eq!(
            take_lines(fits.as_bytes(), true, false).starts,
            [true, true]
        );
        // Bytes that end inside a long line leave it open for the next.
        let cut = take_lines("a".repeat(TEXT_ROW_BYTES + 500).as_bytes(), false, true);
        assert_eq!(
            (cut.starts.as_slice(), cut.bytes, cut.open),
            ([false].as_slice(), TEXT_ROW_BYTES, true)
        );
    }

    #[test]
    fn a_long_text_is_read_on_from_where_the_preview_stopped() {
        let path = std::env::temp_dir().join(format!("estiba-text-{}.rs", std::process::id()));
        let mut text: String = (0..60_000)
            .map(|line| format!("let line_{line} = \"año\"; /* open\n   still */\n"))
            .collect();
        text.push_str(&"ñ".repeat(300_000));
        text.push_str("\nlast");
        fs::write(&path, &text).unwrap();
        let Some(Preview::Text {
            lines,
            numbers,
            truncated,
            more: Some(more),
            ..
        }) = read_text_preview(&path, "long.rs")
        else {
            panic!("a text with more to read");
        };
        assert!(!truncated);
        let mut rows: Vec<SharedString> = lines.to_vec();
        let mut numbers = numbers.to_vec();
        let (mut at, mut open, mut carry) = (more.at, more.open, more.carry);
        loop {
            let next = read_more_text(&path, at, open, more.language, carry).unwrap();
            assert_eq!(next.spans.len(), next.lines.len());
            rows.extend(next.lines);
            number_rows(&mut numbers, &next.starts);
            if next.ended {
                break;
            }
            assert!(next.at > at);
            (at, open, carry) = (next.at, next.open, next.carry);
        }
        fs::remove_file(&path).unwrap();
        // Put together again, the rows are the lines of the file.
        let mut read: Vec<String> = Vec::new();
        for (row, number) in rows.iter().zip(&numbers) {
            match number {
                0 => read.last_mut().unwrap().push_str(row),
                _ => read.push(row.to_string()),
            }
        }
        let whole: Vec<&str> = text.lines().collect();
        assert_eq!(read.len(), whole.len());
        assert_eq!(last_line(&numbers) as usize, whole.len());
        assert!(read.iter().zip(&whole).all(|(read, whole)| read == whole));
    }

    fn sheet(bytes: usize) -> PagePicture {
        let pixels = image::RgbaImage::new(1, 1);
        PagePicture {
            picture: Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(
                pixels
            )])),
            asked: 400,
            bytes,
        }
    }

    #[test]
    fn a_pdf_draws_what_is_in_view_first_and_forgets_what_is_far() {
        let mut pdf = Pdf::new(PathBuf::from("paper.pdf"));
        pdf.pages = 40;
        pdf.sizes = vec![(595., 842.); 40];
        pdf.room.set((400., 1.));
        pdf.page = 10;
        assert_eq!(pdf.height_of(0, 595.), 842.);
        for index in [9, 10, 11, 12] {
            pdf.want(index);
        }
        // The nearest to the top of the view first, and of two as near the
        // one below.
        for expected in [10, 11, 9, 12] {
            assert_eq!(pdf.next_to_draw(), Some(expected));
            pdf.pictures.insert(expected, sheet(1));
        }
        assert_eq!(pdf.next_to_draw(), None);
        // A wider room wants them again, but for the page that has no
        // picture to give.
        pdf.room.set((800., 1.));
        assert_eq!(pdf.next_to_draw(), Some(10));
        pdf.blank.insert(10);
        assert_eq!(pdf.next_to_draw(), Some(11));

        let large = PDF_PICTURES_BYTES / 4;
        for index in [0, 9, 10, 11, 12, 30] {
            pdf.pictures.insert(index, sheet(large));
        }
        assert_eq!(pdf.forget_far_pictures().len(), 2);
        let mut kept: Vec<u32> = pdf.pictures.keys().copied().collect();
        kept.sort_unstable();
        assert_eq!(kept, [9, 10, 11, 12]);
        // What the list shows stays, however much it takes.
        for index in [9, 10, 11, 12] {
            pdf.pictures.insert(index, sheet(PDF_PICTURES_BYTES));
        }
        assert!(pdf.forget_far_pictures().is_empty());
    }

    #[test]
    fn panes_change_places_and_keep_their_sides() {
        let mut tab = Tab::new(PathBuf::from("left"));
        assert!(!tab.swap_panes());
        tab.other = Some(Box::new(Tab::new(PathBuf::from("right"))));
        assert_eq!(tab.label(), "left | right");

        assert!(tab.swap_panes());
        assert_eq!(tab.dir, PathBuf::from("right"));
        assert!(tab.other_on_left);
        assert_eq!(tab.label(), "left | right");

        assert!(tab.swap_panes());
        assert_eq!(tab.dir, PathBuf::from("left"));
        assert!(!tab.other_on_left);
        assert!(
            tab.other
                .as_ref()
                .is_some_and(|other| other.other.is_none())
        );
    }

    #[test]
    fn the_tabs_of_last_time_open_again_without_the_ones_that_are_gone() {
        let root = std::env::temp_dir().join(format!("estiba-tabs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for name in ["one", "two", "three"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        let session = Session {
            tabs: vec![root.join("one"), root.join("gone"), root.join("two")],
            active: 1,
            cursors: vec![Some(root.join("one").join("file")), None, None],
            beside: vec![None, None, Some(root.join("three"))],
            beside_on_left: vec![false, false, true],
            ..Session::default()
        };

        let (tabs, active, _) = Estiba::tabs_to_open(&session, None);
        let dirs: Vec<&Path> = tabs.iter().map(|tab| tab.dir.as_path()).collect();
        assert_eq!(dirs, [root.join("one"), root.join("two")]);
        // The tab in front is gone, so the one before it comes to the front.
        assert_eq!(active, 0);
        assert_eq!(
            tabs[0].places[&root.join("one")],
            root.join("one").join("file")
        );
        assert_eq!(
            tabs[1].other.as_ref().map(|other| other.dir.clone()),
            Some(root.join("three"))
        );
        assert!(tabs[1].other_on_left && !tabs[0].other_on_left);

        // A folder Estiba is started with goes to its own tab, or a new one.
        let (tabs, active, _) = Estiba::tabs_to_open(&session, Some(root.join("two")));
        assert_eq!((tabs.len(), active), (2, 1));
        let (tabs, active, _) = Estiba::tabs_to_open(&session, Some(root.join("three")));
        assert_eq!((tabs.len(), active), (3, 2));
        assert_eq!(tabs[2].dir, root.join("three"));

        let (tabs, active, _) = Estiba::tabs_to_open(&Session::default(), None);
        assert_eq!((tabs.len(), active), (1, 0));

        // A folder on another machine is not asked about at the start. It
        // comes back to be opened once it has answered.
        let share = PathBuf::from(r"\\nowhere.invalid\hold\crates");
        let session = Session {
            tabs: vec![share.clone(), root.join("one")],
            active: 0,
            ..Session::default()
        };
        let (tabs, _, far) = Estiba::tabs_to_open(&session, Some(share.join("tea")));
        assert_eq!(tabs.len(), 1);
        assert_eq!(far, [(share.join("tea"), true), (share, false)]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_box_touches_the_rows_and_the_thumbnails_under_it() {
        let mut tab = Tab::new(PathBuf::from("folder"));
        tab.view = (0..10).collect();
        let (a, b) = ((40., row_h() * 1.5), (5., row_h() * 3.2));
        assert_eq!(tab.touched(300., a, b), vec![1, 2, 3]);
        assert_eq!(tab.touched(300., b, a), vec![1, 2, 3]);
        let row = |line: f32| (0., row_h() * line);
        assert_eq!(tab.touched(300., row(8.5), row(40.)), vec![8, 9]);
        assert_eq!(tab.touched(300., row(-2.), row(0.5)), vec![0]);
        assert!(tab.touched(300., row(10.5), row(12.)).is_empty());
        assert!(tab.touched(300., row(-2.), row(-0.1)).is_empty());

        tab.layout = Layout::Grid;
        tab.across = 4;
        let width = 4. * GRID_TILE_W + 2. * GRID_PAD;
        let tile = |column: f32, line: f32| (GRID_PAD + GRID_TILE_W * column, grid_row_h() * line);
        assert_eq!(
            tab.touched(width, tile(1.5, 0.5), tile(2.5, 1.5)),
            vec![1, 2, 5, 6]
        );
        // The last line has two thumbnails.
        assert_eq!(
            tab.touched(width, tile(0.5, 2.5), tile(3.5, 2.5)),
            vec![8, 9]
        );
    }
}
