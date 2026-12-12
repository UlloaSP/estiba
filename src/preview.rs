//! What the preview works out in the background for the file under the
//! cursor, beyond the page of a PDF and the player: the bytes of a file
//! that has no other preview, what a photo says about itself, a picture
//! only Windows decodes, the page of a document or the specimen of a font,
//! what is at the top of an archive, and the checksums of a file when they
//! are asked for.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    io::Read as _,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use gpui::{
    AppContext as _, ClipboardItem, Context, ListAlignment, ListState, Pixels, RenderImage,
    ScrollDelta, SharedString, SvgRenderer, px,
};
use image::Frame;

use crate::{
    app::{Estiba, Preview},
    archive, checksum, details,
    files::{self, Entry, format_size},
    font, hex,
    markdown::{self, Block, Part, Rich},
    office, special, wic,
};

/// The height of a line of bytes, the same as a line of code.
pub fn hex_line_h() -> f32 {
    18. * crate::theme::text_scale()
}
/// The pieces of a file kept in memory: those on show and their neighbours.
const PIECES_KEPT: usize = 24;
/// The longest side of a picture Windows decodes for the preview. The whole
/// window asks for it again, larger.
const PICTURE_SIDE: u32 = 1600;
/// How much of a Markdown file is read. A longer one shows its start.
const MARKDOWN_BYTES: u64 = 192 * 1024;
/// A tar is read from its start to its end to say what is in it. Past this
/// size, one is not read for its preview.
const TAR_LISTED: u64 = 256 * 1024 * 1024;

#[derive(Default)]
pub struct Previews {
    pub hex: Option<Hex>,
    pub sums: Option<Checksums>,
    pub photo: Option<Photo>,
    pub picture: Option<Picture>,
    /// Windows is decoding a picture. One at a time: the next waits, and by
    /// then the cursor may be somewhere else.
    decoding: bool,
    pub document: Option<Document>,
    /// A document is being read. One at a time, as with the pictures.
    reading: bool,
    pub packed: Option<Packed>,
    /// An archive is being listed. One at a time, as with the pictures.
    listing: bool,
}

/// The archive under the cursor, and what is at the top of it.
pub struct Packed {
    pub path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    pub state: PackedState,
    asked: bool,
}

pub enum PackedState {
    Reading,
    Listed(Rc<Top>),
    Failed(SharedString),
}

/// What an archive holds, as its preview says it.
pub struct Top {
    /// What is at the top of it, folders first, a folder with the size of
    /// everything in it.
    pub entries: Vec<Entry>,
    /// The folders and the files in all of it, however deep.
    pub folders: u64,
    pub files: u64,
    /// The size of its files once unpacked.
    pub unpacked: u64,
    /// Files that take a password to read.
    pub locked: u64,
}

/// Lists an archive on disk and sums up what is in it.
fn top_of(path: &Path) -> Result<Top, String> {
    let items = special::list_archive(path)?;
    let files = || items.iter().filter(|item| !item.is_dir);
    Ok(Top {
        entries: special::packed_entries(path, &items, ""),
        folders: (items.len() - files().count()) as u64,
        files: files().count() as u64,
        unpacked: files().map(|item| item.size).sum(),
        locked: files().filter(|item| item.locked).count() as u64,
    })
}

/// The kinds of file shown as a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocKind {
    Markdown,
    Office,
    Font,
}

impl DocKind {
    pub fn of(name: &str) -> Option<DocKind> {
        let (_, extension) = name.rsplit_once('.')?;
        if matches!(extension.to_ascii_lowercase().as_str(), "md" | "markdown") {
            Some(DocKind::Markdown)
        } else if office::reads(name) {
            Some(DocKind::Office)
        } else if font::reads(name) {
            Some(DocKind::Font)
        } else {
            None
        }
    }
}

/// The document under the cursor: a Markdown file, an Office document or a
/// font, and what was made of it in the background.
pub struct Document {
    pub path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    pub kind: DocKind,
    pub state: DocState,
    /// What a font says about itself, for the list of facts.
    facts: Vec<(&'static str, String)>,
    asked: bool,
    stop: Arc<AtomicBool>,
    /// Where the page is scrolled to. Only the blocks on show are drawn.
    pub scroll: ListState,
    /// The width and height the specimen of a font had at the last draw, and
    /// the ones it was drawn for.
    pub room: Rc<Cell<(f32, f32)>>,
    drawn_for: (f32, f32),
}

pub enum DocState {
    Reading,
    Page {
        blocks: Rc<Vec<Block>>,
        /// There is more in the file than the page shows.
        cut: bool,
    },
    Specimen(Arc<RenderImage>),
    Failed(&'static str),
}

enum Made {
    Page(Vec<Block>, bool),
    Specimen(Arc<RenderImage>, Vec<(&'static str, String)>),
}

/// Reads a document and makes what the preview draws of it.
fn make(
    path: &Path,
    kind: DocKind,
    room: (f32, f32),
    stop: &AtomicBool,
    drawings: &SvgRenderer,
) -> Result<Made, &'static str> {
    const WORDLESS: &str = "This file has no text to show.";
    match kind {
        DocKind::Markdown => {
            let mut bytes = Vec::new();
            std::fs::File::open(path)
                .and_then(|file| file.take(MARKDOWN_BYTES).read_to_end(&mut bytes))
                .map_err(|_| "This file could not be read.")?;
            let text = String::from_utf8_lossy(&bytes);
            let (blocks, cut) = markdown::blocks(text.trim_start_matches('\u{feff}'));
            if blocks.is_empty() {
                return Err(WORDLESS);
            }
            Ok(Made::Page(
                blocks,
                cut || bytes.len() as u64 == MARKDOWN_BYTES,
            ))
        }
        DocKind::Office => {
            let text = office::text(path, stop)?;
            let blocks = text
                .paragraphs
                .into_iter()
                .map(|paragraph| Block {
                    depth: 0,
                    marker: None,
                    quoted: false,
                    part: Part::Paragraph(Rich::plain(paragraph)),
                })
                .collect();
            Ok(Made::Page(blocks, text.cut))
        }
        DocKind::Font => {
            let font = font::read(path, room.0, room.1)?;
            let picture = drawings
                .render_single_frame(font.specimen.as_bytes(), 1.)
                .map_err(|_| font::UNDRAWABLE)?;
            Ok(Made::Specimen(picture, font.facts))
        }
    }
}

impl Previews {
    /// Whether the preview is a page of text, which the keys go through.
    pub fn has_page(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(|document| matches!(document.state, DocState::Page { .. }))
    }

    /// Has the specimen of a font drawn again. It is a picture in the colour
    /// of the text, so a change of theme asks for it.
    pub fn draw_specimen_again(&mut self) {
        if let Some(document) = &mut self.document {
            document.drawn_for = (0., 0.);
        }
    }

    /// Whether that page is longer than its room.
    pub fn page_scrolls(&self) -> bool {
        self.has_page()
            && self
                .document
                .as_ref()
                .is_some_and(|document| document.scroll.max_offset_for_scrollbar().y > px(0.))
    }
}

/// The picture under the cursor when it is of a kind only Windows decodes.
pub struct Picture {
    pub path: PathBuf,
    modified: Option<SystemTime>,
    pub state: PictureState,
    asked: bool,
    stop: Arc<AtomicBool>,
}

pub enum PictureState {
    Reading,
    Shown(Arc<RenderImage>),
    Failed(&'static str),
}

/// The picture under the cursor and what it says about itself, as lines
/// for the list of facts. They are empty until Windows has read the file.
pub struct Photo {
    pub path: PathBuf,
    modified: Option<SystemTime>,
    pub facts: Vec<(&'static str, String)>,
}

/// The checksums of the file under the cursor, from when they are asked for
/// until the cursor leaves the file.
pub struct Checksums {
    pub path: PathBuf,
    pub size: u64,
    modified: Option<SystemTime>,
    pub state: SumState,
    /// The one the key copies next.
    pub next: Sum,
    /// How much of the file has gone by.
    pub read: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

pub enum SumState {
    Reading,
    Done(checksum::Sums),
    Failed(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sum {
    Sha256,
    Md5,
}

impl Sum {
    pub const BOTH: [Sum; 2] = [Sum::Sha256, Sum::Md5];

    pub fn label(self) -> &'static str {
        match self {
            Sum::Sha256 => "SHA-256",
            Sum::Md5 => "MD5",
        }
    }

    pub fn of(self, sums: &checksum::Sums) -> &str {
        match self {
            Sum::Sha256 => &sums.sha256,
            Sum::Md5 => &sums.md5,
        }
    }
}

impl Drop for Checksums {
    /// Whoever is still reading the file for these stops.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The room the bytes had at the last draw, which says how many fit.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Room {
    pub width: f32,
    pub height: f32,
    /// How wide one character of the mono face is.
    pub advance: f32,
}

/// The file whose bytes are on show, and the part of it read so far.
pub struct Hex {
    pub path: PathBuf,
    pub size: u64,
    modified: Option<SystemTime>,
    /// The offset of the first byte on show.
    pub top: u64,
    /// The part of a line the wheel has turned and not yet moved.
    turned: f32,
    pieces: HashMap<u64, Arc<Vec<u8>>>,
    asked: HashSet<u64>,
    pub failed: Option<&'static str>,
    pub room: Rc<Cell<Room>>,
}

impl Hex {
    fn new(path: PathBuf, size: u64, modified: Option<SystemTime>) -> Self {
        Hex {
            path,
            size,
            modified,
            top: 0,
            turned: 0.,
            pieces: HashMap::new(),
            asked: HashSet::new(),
            failed: None,
            room: Rc::new(Cell::new(Room::default())),
        }
    }

    pub fn digits(&self) -> usize {
        hex::offset_digits(self.size)
    }

    /// How many bytes a line holds in the room there is. Before the first
    /// draw has measured it, the narrowest.
    pub fn per_line(&self) -> usize {
        let room = self.room.get();
        let columns = if room.advance > 0. {
            (room.width / room.advance) as usize
        } else {
            0
        };
        hex::bytes_per_line(columns, self.digits())
    }

    /// How many whole lines fit.
    pub fn lines_shown(&self) -> u64 {
        ((self.room.get().height / hex_line_h()) as u64).max(1)
    }

    fn lines(&self) -> u64 {
        self.size.div_ceil(self.per_line() as u64)
    }

    /// Whether there is more than fits, so that the keys have somewhere to go.
    pub fn scrolls(&self) -> bool {
        self.failed.is_none() && self.lines() > self.lines_shown()
    }

    /// The bytes of the line that starts at `offset`, once they are read.
    pub fn line_bytes(&self, offset: u64) -> Option<&[u8]> {
        let piece = self.pieces.get(&(offset / hex::PIECE))?;
        let start = ((offset % hex::PIECE) as usize).min(piece.len());
        let end = (start + self.per_line()).min(piece.len());
        Some(&piece[start..end])
    }

    /// Moves by lines, and stops at either end with the last line at the
    /// bottom.
    fn scroll(&mut self, lines: i64) {
        let per_line = self.per_line() as u64;
        let last = self.lines().saturating_sub(self.lines_shown());
        let line = (self.top / per_line).saturating_add_signed(lines).min(last);
        self.top = line * per_line;
    }
}

impl Estiba {
    /// Run before every frame. Opens the bytes of the file under the cursor
    /// when that is its preview, lets go of them when it is not, and reads
    /// the part on show.
    pub fn sync_previews(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab();
        let wanted = match (&tab.preview, tab.current()) {
            (Preview::Hex, Some(entry)) => Some((entry.path.clone(), entry.size, entry.modified)),
            _ => None,
        };
        let current = tab
            .current()
            .map(|entry| (&entry.path, entry.size, entry.modified));
        // Checksums are of the file as it was read. They go when the cursor
        // leaves it, and when it is written to.
        if self
            .previews
            .sums
            .as_ref()
            .is_some_and(|sums| current != Some((&sums.path, sums.size, sums.modified)))
        {
            self.previews.sums = None;
        }
        self.sync_photo(cx);
        self.sync_picture(cx);
        self.sync_document(cx);
        self.sync_packed(cx);
        let Some((path, size, modified)) = wanted else {
            self.previews.hex = None;
            return;
        };
        let hex = match &mut self.previews.hex {
            Some(hex) if hex.path == path => {
                // The file was written to: what was read is stale.
                if hex.size != size || hex.modified != modified {
                    hex.size = size;
                    hex.modified = modified;
                    hex.pieces.clear();
                    hex.asked.clear();
                    hex.failed = None;
                }
                hex
            }
            slot => slot.insert(Hex::new(path, size, modified)),
        };
        // A narrower line after a resize leaves the top in the middle of one.
        hex.scroll(0);
        if hex.failed.is_some() {
            return;
        }
        let shown = hex.lines_shown() * hex.per_line() as u64;
        let first = hex.top / hex::PIECE;
        let last = (hex.top + shown).min(hex.size.saturating_sub(1)) / hex::PIECE;
        if hex.pieces.len() > PIECES_KEPT {
            hex.pieces
                .retain(|piece, _| piece.abs_diff(first) <= PIECES_KEPT as u64 / 4);
        }
        for piece in first..=last {
            if hex.pieces.contains_key(&piece) || !hex.asked.insert(piece) {
                continue;
            }
            let path = hex.path.clone();
            cx.spawn(async move |this, cx| {
                let target = path.clone();
                let read = cx
                    .background_spawn(async move { hex::read_piece(&target, piece) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    // The cursor may be on another file by now.
                    let Some(hex) = &mut this.previews.hex else {
                        return;
                    };
                    if hex.path != path || !hex.asked.remove(&piece) {
                        return;
                    }
                    match read {
                        Ok(bytes) => {
                            hex.pieces.insert(piece, Arc::new(bytes));
                        }
                        Err(error) => {
                            hex.failed = Some(match error.kind() {
                                std::io::ErrorKind::PermissionDenied => {
                                    "Windows keeps this file closed to your account."
                                }
                                std::io::ErrorKind::NotFound => "This file no longer exists.",
                                _ => {
                                    "This file could not be read. Another program may have it \
                                      open."
                                }
                            });
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Asks Windows what the picture under the cursor says about itself,
    /// once for each picture and each time it changes.
    fn sync_photo(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab();
        let wanted = match (&tab.preview, tab.current()) {
            (Preview::Image, Some(entry)) => Some((entry.path.clone(), entry.modified)),
            _ => None,
        };
        let Some((path, modified)) = wanted else {
            self.previews.photo = None;
            return;
        };
        if self
            .previews
            .photo
            .as_ref()
            .is_some_and(|photo| photo.path == path && photo.modified == modified)
        {
            return;
        }
        self.previews.photo = Some(Photo {
            path: path.clone(),
            modified,
            facts: Vec::new(),
        });
        cx.spawn(async move |this, cx| {
            let target = path.clone();
            let facts = cx
                .background_spawn(async move { details::photo(&target).facts() })
                .await;
            let _ = this.update(cx, |this, cx| {
                // The cursor may be on another picture by now.
                if let Some(photo) = &mut this.previews.photo
                    && photo.path == path
                    && photo.modified == modified
                {
                    photo.facts = facts;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Has Windows decode the picture under the cursor when it is of a kind
    /// only Windows reads, and lets go of the one the cursor left.
    fn sync_picture(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab();
        let wanted = match (&tab.preview, tab.current()) {
            (Preview::Image, Some(entry)) if wic::reads(&entry.path) => {
                Some((&entry.path, entry.modified))
            }
            _ => None,
        };
        let shown = self.previews.picture.as_ref();
        if shown.map(|picture| (&picture.path, picture.modified)) != wanted {
            let next = wanted.map(|(path, modified)| Picture {
                path: path.clone(),
                modified,
                state: PictureState::Reading,
                asked: false,
                stop: Arc::new(AtomicBool::new(false)),
            });
            if let Some(old) = std::mem::replace(&mut self.previews.picture, next) {
                old.stop.store(true, Ordering::Relaxed);
                if let PictureState::Shown(picture) = old.state {
                    self.old_pictures.push(picture);
                }
            }
        }
        let Some(picture) = &mut self.previews.picture else {
            return;
        };
        if picture.asked || self.previews.decoding {
            return;
        }
        picture.asked = true;
        self.previews.decoding = true;
        let (path, stop) = (picture.path.clone(), picture.stop.clone());
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn({
                    let stop = stop.clone();
                    async move { wic::read(&path, PICTURE_SIDE, &stop) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.previews.decoding = false;
                cx.notify();
                // The cursor may be on another picture by now.
                let Some(picture) = &mut this.previews.picture else {
                    return;
                };
                if !Arc::ptr_eq(&picture.stop, &stop) {
                    return;
                }
                picture.state = match read {
                    Ok(read) => {
                        PictureState::Shown(Arc::new(RenderImage::new([Frame::new(read.pixels)])))
                    }
                    Err(reason) => PictureState::Failed(reason),
                };
            });
        })
        .detach();
    }

    /// Reads the document under the cursor in the background, lets go of the
    /// one the cursor left, and draws the specimen of a font again when its
    /// room changes.
    fn sync_document(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab();
        let wanted = match (&tab.preview, tab.current()) {
            (Preview::Document, Some(entry)) => {
                DocKind::of(&entry.name).map(|kind| (&entry.path, entry.size, entry.modified, kind))
            }
            _ => None,
        };
        let shown = self.previews.document.as_ref();
        if shown.map(|shown| (&shown.path, shown.size, shown.modified))
            != wanted.map(|(path, size, modified, _)| (path, size, modified))
        {
            let next = wanted.map(|(path, size, modified, kind)| Document {
                path: path.clone(),
                size,
                modified,
                kind,
                state: DocState::Reading,
                facts: Vec::new(),
                asked: false,
                stop: Arc::new(AtomicBool::new(false)),
                scroll: ListState::new(0, ListAlignment::Top, px(400.)),
                room: Rc::new(Cell::new((0., 0.))),
                drawn_for: (0., 0.),
            });
            if let Some(old) = std::mem::replace(&mut self.previews.document, next) {
                old.stop.store(true, Ordering::Relaxed);
                if let DocState::Specimen(picture) = old.state {
                    self.old_pictures.push(picture);
                }
            }
        }
        let Some(document) = &mut self.previews.document else {
            return;
        };
        let room = document.room.get();
        if document.kind == DocKind::Font {
            // The first draw measures the room. Until then there is no
            // telling how wide the lines may be.
            if room.0 < 1. || room.1 < 1. {
                return;
            }
            if room != document.drawn_for && !self.previews.reading {
                document.asked = false;
            }
        }
        if document.asked || self.previews.reading {
            return;
        }
        document.asked = true;
        document.drawn_for = room;
        self.previews.reading = true;
        let (path, kind, stop) = (document.path.clone(), document.kind, document.stop.clone());
        let drawings = cx.svg_renderer();
        cx.spawn(async move |this, cx| {
            let made = cx
                .background_spawn({
                    let stop = stop.clone();
                    async move { make(&path, kind, room, &stop, &drawings) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.previews.reading = false;
                cx.notify();
                // The cursor may be on another file by now.
                let Some(document) = &mut this.previews.document else {
                    return;
                };
                if !Arc::ptr_eq(&document.stop, &stop) {
                    return;
                }
                let state = match made {
                    Ok(Made::Page(blocks, cut)) => {
                        // Every block is measured once, so that a screen
                        // forward is a screen and not a guess.
                        document.scroll =
                            ListState::new(blocks.len(), ListAlignment::Top, px(400.))
                                .measure_all();
                        DocState::Page {
                            blocks: Rc::new(blocks),
                            cut,
                        }
                    }
                    Ok(Made::Specimen(picture, facts)) => {
                        document.facts = facts;
                        DocState::Specimen(picture)
                    }
                    Err(reason) => DocState::Failed(reason),
                };
                if let DocState::Specimen(old) = std::mem::replace(&mut document.state, state) {
                    this.old_pictures.push(old);
                }
            });
        })
        .detach();
    }

    /// Lists the archive under the cursor in the background, and lets go of
    /// the one the cursor left.
    fn sync_packed(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab();
        let wanted = match (&tab.preview, tab.current()) {
            (Preview::Archive, Some(entry)) => Some((&entry.path, entry.size, entry.modified)),
            _ => None,
        };
        let shown = self.previews.packed.as_ref();
        if shown.map(|shown| (&shown.path, shown.size, shown.modified)) != wanted {
            self.previews.packed = wanted.map(|(path, size, modified)| Packed {
                path: path.clone(),
                size,
                modified,
                state: PackedState::Reading,
                asked: false,
            });
        }
        let Some(packed) = &mut self.previews.packed else {
            return;
        };
        if packed.asked || self.previews.listing {
            return;
        }
        packed.asked = true;
        let read_through = matches!(
            archive::kind_of(&packed.path.to_string_lossy()),
            Some(archive::Kind::Tar | archive::Kind::TarGz)
        );
        if read_through && packed.size > TAR_LISTED {
            packed.state = PackedState::Failed(
                "A tar this large is not read for its preview. Open it to see what is in it."
                    .into(),
            );
            return;
        }
        self.previews.listing = true;
        let (path, size, modified) = (packed.path.clone(), packed.size, packed.modified);
        cx.spawn(async move |this, cx| {
            let target = path.clone();
            let listed = cx.background_spawn(async move { top_of(&target) }).await;
            let _ = this.update(cx, |this, cx| {
                this.previews.listing = false;
                cx.notify();
                // The cursor may be on another file by now.
                let Some(packed) = &mut this.previews.packed else {
                    return;
                };
                if (&packed.path, packed.size, packed.modified) != (&path, size, modified) {
                    return;
                }
                packed.state = match listed {
                    Ok(top) => PackedState::Listed(Rc::new(top)),
                    Err(reason) => PackedState::Failed(reason.into()),
                };
            });
        })
        .detach();
    }

    /// What the archive under the cursor holds, when it has been listed.
    pub fn archive_facts(&self, path: &Path) -> Vec<(&'static str, String)> {
        let Some(Packed {
            state: PackedState::Listed(top),
            ..
        }) = self
            .previews
            .packed
            .as_ref()
            .filter(|packed| packed.path == path)
        else {
            return Vec::new();
        };
        let mut facts = vec![
            (
                "Contains",
                format!(
                    "{}, {}",
                    files::plural(top.folders, "folder", "folders"),
                    files::plural(top.files, "file", "files")
                ),
            ),
            ("Unpacked", format_size(top.unpacked)),
        ];
        if top.locked > 0 {
            facts.push((
                "Password",
                if top.locked == top.files {
                    "Every file needs it".to_string()
                } else {
                    format!("{} need it", files::plural(top.locked, "file", "files"))
                },
            ));
        }
        facts
    }

    /// What the font under the cursor says about itself, when it has been
    /// read.
    pub fn document_facts(&self, path: &Path) -> Vec<(&'static str, String)> {
        match &self.previews.document {
            Some(document) if document.path == path => document.facts.clone(),
            _ => Vec::new(),
        }
    }

    /// Goes one screen of the document forward, or back.
    pub fn document_page(&mut self, by: f32) {
        if let Some(document) = &self.previews.document {
            let scroll = &document.scroll;
            let screen = (scroll.viewport_bounds().size.height - px(40.)).max(px(40.));
            // No further than the last screen: the end of the page stays at
            // the bottom of its room.
            let left =
                scroll.max_offset_for_scrollbar().y + scroll.scroll_px_offset_for_scrollbar().y;
            scroll.scroll_by((screen * by).min(left.max(px(0.))));
        }
    }

    /// Why Windows could not decode the picture under the cursor, when it
    /// could not.
    pub fn picture_failed(&self, path: &std::path::Path) -> Option<&'static str> {
        match &self.previews.picture {
            Some(picture) if picture.path == path => match picture.state {
                PictureState::Failed(reason) => Some(reason),
                _ => None,
            },
            _ => None,
        }
    }

    /// What the picture under the cursor says about itself, when it has
    /// been read.
    pub fn photo_facts(&self, path: &std::path::Path) -> Vec<(&'static str, String)> {
        match &self.previews.photo {
            Some(photo) if photo.path == path => photo.facts.clone(),
            _ => Vec::new(),
        }
    }

    /// Goes one screen of bytes forward, or back.
    pub fn hex_page(&mut self, by: i64) {
        if let Some(hex) = &mut self.previews.hex {
            let screen = hex.lines_shown().saturating_sub(1).max(1) as i64;
            hex.scroll(by * screen);
        }
    }

    /// Whether the file under the cursor can have its checksums worked out.
    pub fn can_checksum(&self) -> bool {
        self.tab()
            .current()
            .is_some_and(|entry| !entry.is_dir && !entry.cloud)
    }

    /// What the key and the button do: reads the file under the cursor and
    /// works out its checksums, or, when they are there, copies one.
    pub fn checksums(&mut self, cx: &mut Context<Self>) {
        if self.in_archive() {
            self.notice =
                Some("Extract the archive to work out the checksums of this file.".into());
            return;
        }
        let Some(entry) = self.tab().current().filter(|entry| !entry.is_dir) else {
            return;
        };
        let (path, size, modified) = (entry.path.clone(), entry.size, entry.modified);
        if entry.cloud {
            self.notice = Some(
                "This file is in the cloud. Working out its checksums would download it.".into(),
            );
            return;
        }
        if let Some(sums) = &self.previews.sums {
            match sums.state {
                SumState::Reading => return,
                SumState::Done(_) => {
                    let next = sums.next;
                    return self.copy_checksum(next, cx);
                }
                SumState::Failed(_) => {}
            }
        }
        let read = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        self.previews.sums = Some(Checksums {
            path: path.clone(),
            size,
            modified,
            state: SumState::Reading,
            next: Sum::Sha256,
            read: read.clone(),
            stop: stop.clone(),
        });
        let ours = |this: &mut Estiba, stop: &Arc<AtomicBool>| {
            this.previews
                .sums
                .as_ref()
                .is_some_and(|sums| Arc::ptr_eq(&sums.stop, stop))
        };
        // The file is read in the background, and the window is drawn a few
        // times a second meanwhile to show how far it is.
        cx.spawn({
            let stop = stop.clone();
            async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let reading = this.update(cx, |this, cx| {
                        let reading = ours(this, &stop)
                            && this
                                .previews
                                .sums
                                .as_ref()
                                .is_some_and(|sums| matches!(sums.state, SumState::Reading));
                        if reading {
                            cx.notify();
                        }
                        reading
                    });
                    if !reading.unwrap_or(false) {
                        break;
                    }
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let worked = cx
                .background_spawn({
                    let stop = stop.clone();
                    async move { checksum::of_file(&path, &read, &stop) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !ours(this, &stop) {
                    return;
                }
                if let Some(sums) = &mut this.previews.sums {
                    sums.state = match worked {
                        Ok(Some(found)) => SumState::Done(found),
                        // Stopped: the cursor left, and these are on their way out.
                        Ok(None) => return,
                        Err(error) => SumState::Failed(match error.kind() {
                            std::io::ErrorKind::PermissionDenied => {
                                "Windows keeps this file closed to your account."
                            }
                            std::io::ErrorKind::NotFound => "This file no longer exists.",
                            _ => "This file could not be read to the end.",
                        }),
                    };
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts one of the checksums on the clipboard, and makes the other the
    /// one the key copies next.
    pub fn copy_checksum(&mut self, which: Sum, cx: &mut Context<Self>) {
        let Some(sums) = &mut self.previews.sums else {
            return;
        };
        let SumState::Done(found) = &sums.state else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(which.of(found).to_string()));
        sums.next = match which {
            Sum::Sha256 => Sum::Md5,
            Sum::Md5 => Sum::Sha256,
        };
        self.notice = Some(format!("{} copied.", which.label()).into());
    }

    pub fn hex_wheel(&mut self, delta: ScrollDelta) {
        if let Some(hex) = &mut self.previews.hex {
            let down: Pixels = delta.pixel_delta(px(hex_line_h())).y;
            hex.turned -= f32::from(down) / hex_line_h();
            let lines = hex.turned.trunc();
            hex.turned -= lines;
            hex.scroll(lines as i64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::{FILES, scratch, write_zip};

    #[test]
    fn an_archive_is_summed_up_for_its_preview() {
        let dir = scratch("top");
        let zip = dir.join("stowed.zip");
        write_zip(&zip);
        let top = top_of(&zip).unwrap();
        assert_eq!((top.folders, top.files, top.locked), (3, 3, 0));
        let unpacked: usize = FILES.iter().map(|(_, bytes)| bytes.len()).sum();
        assert_eq!(top.unpacked, unpacked as u64);
        let names: Vec<&str> = top.entries.iter().map(|entry| &*entry.name).collect();
        assert_eq!(names, ["deep", "src", "readme.txt"]);
        assert_eq!(top.entries[0].size, 300);
        let _ = std::fs::remove_dir_all(dir);
    }
}
