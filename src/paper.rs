//! A text document as the paper it prints on: what its paragraphs and
//! tables say and how each is set, as `docx`, `odt` and `rtf` read it, and
//! the pages that come of laying it out, each a list of words, fills and
//! pictures at their places. `view_paper` draws the pages. Without GPUI but
//! for the pictures on show, which are kept here as the window draws them.
//!
//! Lengths are in points, 72 to the inch. A colour is `0xRRGGBBAA`.
//!
//! The lines are broken here and not by the window, once, at the size the
//! document has: a page is then drawn at any width by multiplying its
//! places, and reads the same at every one. A line can mix sizes and
//! families, since every word is put on the baseline by itself.
//!
//! A document is not laid out whole before it shows. `Layout` takes it a
//! block at a time from whoever reads it and lays out as far as the window
//! asked through a `Feed`, on a thread of the document's own that waits
//! there until the window asks for more: the first pages are there as soon
//! as they are done, and the rest when the view gets near them.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use gpui::RenderImage;

use crate::slides::BLACK;

/// The most pages laid out. A longer document shows its start.
pub const MOST_PAGES: usize = 1200;
/// The most text taken from a document, and the most paragraphs and rows.
pub const MOST_LETTERS: usize = 3_000_000;
pub const MOST_BLOCKS: usize = 80_000;
/// The most picture files of one document.
pub const MOST_PICTURES: usize = 600;
/// How many rows of a long table a reader hands over at a time.
pub const STRETCH: usize = 32;
/// The memory the pictures of one document may take before the ones of
/// pages far from the view are let go.
const PICTURES_BYTES: usize = 128 << 20;
/// The room between the text of a page and the notes at its foot, with the
/// rule that stands in it.
const NOTE_GAP: f32 = 10.;
const EPS: f32 = 0.05;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Raise {
    #[default]
    Level,
    Above,
    Below,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Caps {
    #[default]
    Written,
    Small,
    All,
}

/// How a stretch of text looks.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub family: Arc<str>,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub struck: bool,
    pub colour: u32,
    pub highlight: Option<u32>,
    pub raise: Raise,
    pub caps: Caps,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            family: Arc::from("Times New Roman"),
            size: 10.,
            bold: false,
            italic: false,
            underline: false,
            struck: false,
            colour: BLACK,
            highlight: None,
            raise: Raise::Level,
            caps: Caps::Written,
        }
    }
}

type LookKey = (Arc<str>, u32, u32, Option<u32>, [bool; 4], Raise, Caps);

impl Look {
    fn key(&self) -> LookKey {
        (
            self.family.clone(),
            self.size.to_bits(),
            self.colour,
            self.highlight,
            [self.bold, self.italic, self.underline, self.struck],
            self.raise,
            self.caps,
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Align {
    #[default]
    Left,
    Centre,
    Right,
    Both,
}

/// The height of a line: so many times what its letters ask for, a length,
/// or no less than a length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Leading {
    Times(f32),
    Exactly(f32),
    AtLeast(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stop {
    Left,
    Centre,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tab {
    /// From the left edge of the text of the page or the cell.
    pub at: f32,
    pub stop: Stop,
    /// What fills the room it leaves: the dots of a table of contents.
    pub leader: Option<char>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub colour: u32,
    pub width: f32,
    /// The room between it and the text, for the edge of a paragraph.
    pub space: f32,
}

/// Where across the page a picture stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Across {
    Left,
    Centre,
    Right,
    /// From the left edge of the text.
    At(f32),
    /// From the left edge of the paper.
    OnPage(f32),
}

/// Where down the page a picture that takes no room stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Down {
    /// From the top of its paragraph.
    Line(f32),
    /// From the top of the text of the page.
    Body(f32),
    /// From the top of the paper.
    Page(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// In the line, as a letter is.
    Inline,
    /// On a line of its own before the text of its paragraph.
    Apart(Across),
    /// Over the page or behind its text, taking no room.
    Over {
        across: Across,
        down: Down,
        behind: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// Its place in the list of picture files of the document.
    pub file: usize,
    pub wide: f32,
    pub tall: f32,
    pub place: Place,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Text(String, Look),
    Tab(Look),
    /// The line ends here.
    Line,
    /// The page ends here.
    Page,
    Picture(Picture),
    /// The number of the page it is on, and how many there are.
    PageNumber(Look),
    PageCount(Look),
    /// A note whose text goes to the foot of the page this is on.
    Note(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Paragraph {
    pub items: Vec<Item>,
    pub align: Align,
    /// The room at the left and the right of its lines, and how much further
    /// in the first one starts: less than nothing where the rest hang.
    pub left: f32,
    pub right: f32,
    pub first: f32,
    pub before: f32,
    pub after: f32,
    pub leading: Leading,
    pub tabs: Vec<Tab>,
    pub page_before: bool,
    pub with_next: bool,
    pub whole: bool,
    /// No single line of it is left alone on a page.
    pub widows: bool,
    pub fill: Option<u32>,
    /// Left, top, right, bottom.
    pub edges: [Option<Edge>; 4],
    /// No room between it and a neighbour of the same kind.
    pub tight: bool,
    /// What tells its kind from the others, for `tight`.
    pub kind: u32,
    /// The look an empty line of it has.
    pub mark: Look,
}

impl Default for Paragraph {
    fn default() -> Self {
        Paragraph {
            items: Vec::new(),
            align: Align::Left,
            left: 0.,
            right: 0.,
            first: 0.,
            before: 0.,
            after: 0.,
            leading: Leading::Times(1.),
            tabs: Vec::new(),
            page_before: false,
            with_next: false,
            whole: false,
            widows: true,
            fill: None,
            edges: [None; 4],
            tight: false,
            kind: 0,
            mark: Look::default(),
        }
    }
}

impl Paragraph {
    /// Whether it draws a box of its own, and the same as another.
    fn boxed_as(&self, other: &Paragraph) -> bool {
        (self.fill.is_some() || self.edges.iter().any(Option::is_some))
            && self.fill == other.fill
            && self.edges == other.edges
            && self.left.min(self.left + self.first) == other.left.min(other.left + other.first)
            && self.right == other.right
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Anchor {
    #[default]
    Top,
    Middle,
    Bottom,
}

/// Whether a cell is one with the cells under it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Joined {
    #[default]
    No,
    Starts,
    GoesOn,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub blocks: Vec<Block>,
    /// How many columns it takes.
    pub span: usize,
    pub joined: Joined,
    pub fill: Option<u32>,
    /// Left, top, right, bottom.
    pub edges: [Option<Edge>; 4],
    pub insets: [f32; 4],
    pub anchor: Anchor,
}

impl Default for Cell {
    fn default() -> Self {
        Cell {
            blocks: Vec::new(),
            span: 1,
            joined: Joined::No,
            fill: None,
            edges: [None; 4],
            insets: [5.4, 0., 5.4, 0.],
            anchor: Anchor::Top,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// The least it is tall.
    pub least: f32,
    /// It comes again at the top of each page the table goes on to.
    pub head: bool,
    /// It is not cut where a page ends.
    pub whole: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<f32>,
    pub rows: Vec<Row>,
    pub indent: f32,
    pub align: Align,
    /// How much of the width it is given it takes, where it says so and
    /// not how wide its columns are. Nothing where the columns say.
    pub share: f32,
    /// These are the next rows of the table before it, which a reader
    /// hands over a stretch at a time: they stand in its columns, under
    /// its head.
    pub goes_on: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Paragraph(Paragraph),
    Table(Table),
    /// From here on the paper is that of another section.
    Section(usize),
}

/// The paper of a stretch of the document, and what stands at the head and
/// the foot of each of its pages.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub size: (f32, f32),
    /// Left, top, right, bottom.
    pub margins: [f32; 4],
    /// How far from the top of the paper the head starts, and how far from
    /// its bottom the foot ends.
    pub head_at: f32,
    pub foot_at: f32,
    /// The room kept between the head and the text, and the text and the
    /// foot.
    pub head_gap: f32,
    pub foot_gap: f32,
    pub head: Vec<Block>,
    pub foot: Vec<Block>,
    /// What its first page has instead.
    pub first_head: Option<Vec<Block>>,
    pub first_foot: Option<Vec<Block>>,
    /// It starts on a page of its own.
    pub new_page: bool,
}

impl Default for Section {
    fn default() -> Self {
        Section {
            size: (612., 792.),
            margins: [72.; 4],
            head_at: 36.,
            foot_at: 36.,
            head_gap: 0.,
            foot_gap: 0.,
            head: Vec::new(),
            foot: Vec::new(),
            first_head: None,
            first_foot: None,
            new_page: true,
        }
    }
}

impl Section {
    /// With sides a page can be laid out on, whatever the file says.
    pub fn sound(mut self) -> Self {
        let sane = |side: f32, usual: f32| {
            if side.is_finite() && (36. ..=14_400.).contains(&side) {
                side
            } else {
                usual
            }
        };
        self.size = (sane(self.size.0, 612.), sane(self.size.1, 792.));
        for (place, margin) in self.margins.iter_mut().enumerate() {
            let of = if place % 2 == 0 {
                self.size.0
            } else {
                self.size.1
            };
            if !margin.is_finite() || *margin < 0. || *margin > of * 0.45 {
                *margin = (of * 0.1).min(72.);
            }
        }
        for edge in [&mut self.head_at, &mut self.foot_at] {
            if !edge.is_finite() || *edge < 0. || *edge > self.size.1 * 0.4 {
                *edge = 36.;
            }
        }
        self
    }
}

/// Where the bytes of a picture are.
#[derive(Clone, Debug, PartialEq)]
pub enum Kept {
    /// A part of the zip the document is.
    Part(String),
    /// In the text of the document itself.
    Bytes(Arc<[u8]>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PictureFile {
    pub kept: Kept,
    /// How much is cut off its left, top, right and bottom, as shares of
    /// its width and height.
    pub crop: [f32; 4],
    /// How much of the width of the paper it is drawn across.
    pub share: f32,
}

/// The kind of letters a family has, which says what stands in for it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Unknown,
    Serif,
    Sans,
    Mono,
    Script,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paper {
    pub sections: Vec<Section>,
    pub blocks: Vec<Block>,
    /// The notes that go to the foot of a page.
    pub notes: Vec<Vec<Block>>,
    pub pictures: Vec<PictureFile>,
    /// The kind of each family the document names, by its name in small
    /// letters.
    pub kinds: HashMap<String, Kind>,
    /// How far apart the tab stops are where a paragraph sets none.
    pub tab: f32,
    /// There was more than is taken.
    pub cut: bool,
    /// How many pages the file says it had when it was last written.
    pub said: Option<usize>,
}

impl Paper {
    /// The place of a picture file in the list, which it joins when it is
    /// new. `None` once the list is full.
    pub fn picture(&mut self, kept: Kept, crop: [f32; 4], wide: f32) -> Option<usize> {
        let across = self.sections.first().map_or(612., |section| section.size.0);
        let share = if wide.is_finite() && across > 0. {
            (wide / across).clamp(0.02, 1.)
        } else {
            1.
        };
        let known = self
            .pictures
            .iter()
            .position(|file| file.kept == kept && file.crop == crop);
        match known {
            Some(index) => {
                let file = &mut self.pictures[index];
                file.share = file.share.max(share);
                Some(index)
            }
            None if self.pictures.len() >= MOST_PICTURES => None,
            None => {
                self.pictures.push(PictureFile { kept, crop, share });
                Some(self.pictures.len() - 1)
            }
        }
    }
}

/// The family that stands in for one this machine does not have: the one
/// it was cut to match where there is such, and otherwise one of its kind.
/// `has` says whether a family is here.
pub fn stand_in(family: &str, kind: Kind, has: &dyn Fn(&str) -> bool) -> Arc<str> {
    let family = family.trim().trim_matches(['\'', '"']);
    if !family.is_empty() && family.len() <= 64 && has(family) {
        return Arc::from(family);
    }
    let name = family.to_ascii_lowercase();
    let like: &[&str] = match name.as_str() {
        "liberation sans" | "helvetica" | "helvetica neue" | "arimo" | "nimbus sans"
        | "freesans" | "albany" => &["Arial"],
        "liberation serif" | "tinos" | "times" | "nimbus roman" | "freeserif"
        | "linux libertine" | "linux libertine g" | "thorndale" => &["Times New Roman"],
        "liberation mono" | "cousine" | "courier" | "nimbus mono" | "freemono" | "cumberland" => {
            &["Courier New"]
        }
        "calibri" | "calibri light" => &["Calibri", "Carlito", "Segoe UI"],
        "carlito" => &["Calibri"],
        "cambria" => &["Caladea", "Times New Roman"],
        "caladea" => &["Cambria"],
        "aptos" | "aptos display" | "aptos narrow" | "aptos light" => &["Calibri", "Segoe UI"],
        "liberation sans narrow" => &["Arial Narrow", "Arial"],
        "dejavu sans"
        | "noto sans"
        | "open sans"
        | "roboto"
        | "lato"
        | "source sans pro"
        | "ubuntu"
        | "inter"
        | "bitstream vera sans" => &["Segoe UI", "Arial"],
        "dejavu serif"
        | "noto serif"
        | "source serif pro"
        | "bitstream vera serif"
        | "garamond"
        | "eb garamond" => &["Georgia", "Times New Roman"],
        "dejavu sans mono" | "noto sans mono" | "source code pro" | "menlo" | "monaco"
        | "roboto mono" | "ubuntu mono" => &["Consolas", "Courier New"],
        "opensymbol" | "starsymbol" => &["Segoe UI Symbol"],
        _ => &[],
    };
    if let Some(found) = like.iter().find(|like| has(like)) {
        return Arc::from(*found);
    }
    let kind = match kind {
        Kind::Unknown => {
            let has_word = |word: &str| name.contains(word);
            if has_word("mono") || has_word("courier") || has_word("consol") || has_word("code") {
                Kind::Mono
            } else if has_word("sans") || has_word("gothic") || has_word("grotesk") {
                Kind::Sans
            } else if has_word("serif") || has_word("roman") || has_word("times") {
                Kind::Serif
            } else {
                Kind::Unknown
            }
        }
        known => known,
    };
    let of_kind: &[&str] = match kind {
        Kind::Serif => &["Times New Roman", "Cambria", "Georgia"],
        Kind::Mono => &["Consolas", "Courier New"],
        Kind::Script => &["Segoe Script", "Segoe Print"],
        Kind::Sans | Kind::Unknown => &["Calibri", "Arial"],
    };
    Arc::from(
        of_kind
            .iter()
            .find(|like| has(like))
            .copied()
            .unwrap_or("Segoe UI"),
    )
}

/// The letters of one family, upright or not.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Face {
    pub family: Arc<str>,
    pub bold: bool,
    pub italic: bool,
}

/// What the layout asks of the fonts of this machine. Lengths are shares of
/// the size of the letters.
pub trait Measure {
    /// The family this machine draws one of a document with.
    fn family(&mut self, family: &str, kind: Kind) -> Arc<str>;
    /// How far its letters go above the baseline and below it, and the room
    /// it asks for between two lines.
    fn tall(&mut self, face: &Face) -> [f32; 3];
    fn wide(&mut self, face: &Face, text: &str) -> f32;
}

/// One thing drawn on a page, from the top left of the paper.
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    /// Words at their baseline, in a look of the list and a size of their
    /// own.
    Text {
        x: f32,
        y: f32,
        size: f32,
        look: u32,
        text: Arc<str>,
    },
    Fill {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        colour: u32,
    },
    Picture {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        file: usize,
    },
}

impl Mark {
    fn shift(&mut self, across: f32, down: f32) {
        match self {
            Mark::Text { x, y, .. } | Mark::Fill { x, y, .. } | Mark::Picture { x, y, .. } => {
                *x += across;
                *y += down;
            }
        }
    }

    fn moved(mut self, across: f32, down: f32) -> Mark {
        self.shift(across, down);
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub size: (f32, f32),
    /// Its head and its foot, which are drawn first: behind the text, as
    /// the paper of a letter is. They are apart because they are made
    /// again once the document knows how many pages it has.
    pub margin: Vec<Mark>,
    pub marks: Vec<Mark>,
}

impl Page {
    /// What it draws, in the order it is drawn.
    pub fn drawn(&self) -> impl Iterator<Item = &Mark> + '_ {
        self.margin.iter().chain(&self.marks)
    }

    /// The pictures the page draws, as places in the list of the document.
    pub fn pictures(&self) -> impl Iterator<Item = usize> + '_ {
        self.drawn().filter_map(|mark| match mark {
            Mark::Picture { file, .. } => Some(*file),
            _ => None,
        })
    }

    /// All its words, for the tests.
    #[cfg(test)]
    pub fn words(&self) -> String {
        let mut words = String::new();
        for mark in self.drawn() {
            if let Mark::Text { text, .. } = mark {
                words.push_str(text);
                if !text.ends_with(' ') {
                    words.push(' ');
                }
            }
        }
        words.trim_end().to_string()
    }
}

/// A document laid out in one go.
#[cfg(test)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Laid {
    pub pages: Vec<Page>,
    /// The looks its words are in, with the families this machine has.
    pub looks: Vec<Look>,
    pub pictures: Vec<PictureFile>,
    /// There is more of the document than the pages show.
    pub cut: bool,
}

/// A band of a page that is not cut: a line of text, or a row of a table,
/// with what is drawn in it from its top left.
#[derive(Clone, Debug, Default)]
struct Strip {
    /// The room above it, which the top of a page takes away.
    before: f32,
    height: f32,
    marks: Vec<Mark>,
    /// What stands at a place of the page whatever the strip's own.
    fixed: Vec<Mark>,
    notes: Vec<usize>,
    then_page: bool,
}

fn tall_of(strips: &[Strip]) -> f32 {
    strips.iter().map(|strip| strip.before + strip.height).sum()
}

#[derive(Clone)]
struct CellBox {
    x: f32,
    wide: f32,
    strips: Vec<Strip>,
    fill: Option<u32>,
    edges: [Option<Edge>; 4],
    insets: [f32; 4],
    anchor: Anchor,
    open_top: bool,
    open_bottom: bool,
}

impl CellBox {
    fn tall(&self) -> f32 {
        self.insets[1] + self.insets[3] + tall_of(&self.strips)
    }
}

#[derive(Clone)]
struct RowBox {
    cells: Vec<CellBox>,
    least: f32,
    whole: bool,
    head: bool,
}

impl RowBox {
    fn tall(&self) -> f32 {
        self.cells
            .iter()
            .map(CellBox::tall)
            .fold(self.least, f32::max)
    }

    /// The row as one band.
    fn strip(self) -> Strip {
        let tall = self.tall();
        let mut strip = Strip {
            height: tall,
            ..Strip::default()
        };
        let mut inside = Vec::new();
        let mut lines = Vec::new();
        for cell in self.cells {
            if let Some(colour) = cell.fill {
                strip.marks.push(Mark::Fill {
                    x: cell.x,
                    y: 0.,
                    w: cell.wide,
                    h: tall,
                    colour,
                });
            }
            let spare = (tall - cell.tall()).max(0.);
            let mut y = cell.insets[1]
                + match cell.anchor {
                    Anchor::Top => 0.,
                    Anchor::Middle => spare / 2.,
                    Anchor::Bottom => spare,
                };
            for part in cell.strips {
                y += part.before;
                inside.extend(
                    part.marks
                        .into_iter()
                        .map(|mark| mark.moved(cell.x + cell.insets[0], y)),
                );
                strip.fixed.extend(part.fixed);
                strip.notes.extend(part.notes);
                y += part.height;
            }
            let [left, top, right, bottom] = cell.edges;
            let mut line = |edge: Option<Edge>, x: f32, y: f32, w: f32, h: f32| {
                if let Some(edge) = edge.filter(|edge| edge.width > 0.) {
                    let half = edge.width / 2.;
                    lines.push(Mark::Fill {
                        x: x - half,
                        y: y - half,
                        w: w + edge.width,
                        h: h + edge.width,
                        colour: edge.colour,
                    });
                }
            };
            if !cell.open_top {
                line(top, cell.x, 0., cell.wide, 0.);
            }
            if !cell.open_bottom {
                line(bottom, cell.x, tall, cell.wide, 0.);
            }
            line(left, cell.x, 0., 0., tall);
            line(right, cell.x + cell.wide, 0., 0., tall);
        }
        strip.marks.extend(inside);
        strip.marks.extend(lines);
        strip
    }

    /// The part of the row that fits in a room, and the rest of it. `None`
    /// when a cell would have nothing in the first part.
    fn split(&self, room: f32) -> Option<(RowBox, RowBox)> {
        let mut first = self.clone();
        let mut rest = self.clone();
        let mut cut = false;
        for (place, cell) in self.cells.iter().enumerate() {
            let avail = room - cell.insets[1] - cell.insets[3];
            let (mut used, mut fit) = (0., 0);
            for strip in &cell.strips {
                used += strip.before + strip.height;
                if used > avail + EPS {
                    break;
                }
                fit += 1;
            }
            if fit == 0 && !cell.strips.is_empty() {
                return None;
            }
            cut |= fit < cell.strips.len();
            first.cells[place].strips.truncate(fit);
            rest.cells[place].strips.drain(..fit);
        }
        if !cut {
            return None;
        }
        first.least = 0.;
        rest.least = 0.;
        Some((first, rest))
    }
}

enum Flow {
    Lines {
        strips: Vec<Strip>,
        with_next: bool,
        whole: bool,
        widows: bool,
        page_before: bool,
    },
    Rows {
        rows: Vec<RowBox>,
        /// Where its columns start and the last ends.
        starts: Vec<f32>,
        /// The head of the table these rows go on from.
        head: Option<Vec<Strip>>,
    },
    Turn(usize),
}

/// What a paragraph has beside it, which changes its room and its box.
#[derive(Clone, Copy, Default)]
struct Near {
    boxed_before: bool,
    boxed_after: bool,
    no_before: bool,
    no_after: bool,
}

fn near(before: Option<&Block>, this: &Block, after: Option<&Block>) -> Near {
    let Block::Paragraph(this) = this else {
        return Near::default();
    };
    fn beside(other: Option<&Block>) -> Option<&Paragraph> {
        match other {
            Some(Block::Paragraph(other)) => Some(other),
            _ => None,
        }
    }
    let before = beside(before);
    let after = beside(after);
    let tight = |other: Option<&Paragraph>| {
        this.tight && other.is_some_and(|other| other.kind == this.kind)
    };
    Near {
        boxed_before: before.is_some_and(|other| this.boxed_as(other)),
        boxed_after: after.is_some_and(|other| this.boxed_as(other)),
        no_before: tight(before),
        no_after: tight(after),
    }
}

fn near_in(blocks: &[Block], place: usize) -> Near {
    let before = place.checked_sub(1).and_then(|at| blocks.get(at));
    near(before, &blocks[place], blocks.get(place + 1))
}

#[derive(Clone)]
enum What {
    Text(String),
    Tab,
    Picture(usize),
    Line,
    Page,
    Note(usize),
}

#[derive(Clone)]
struct Atom {
    what: What,
    look: u32,
    /// The size it is drawn in, and how far above the baseline of the line
    /// its own is.
    size: f32,
    rise: f32,
    width: f32,
    /// How much of the width is the space at its end.
    space: f32,
    /// A line may end after it.
    ends: bool,
    /// What it asks of the line: above the baseline, below it, between.
    tall: [f32; 3],
}

struct Placed {
    atom: usize,
    x: f32,
    width: f32,
}

#[derive(Default)]
struct Line {
    placed: Vec<Placed>,
    /// Where its text ends, without the space after the last word.
    end: f32,
    /// The paragraph, or the line itself, was ended here: it is not spread.
    last: bool,
    then_page: bool,
    /// The first of its atoms that stands after its last tab.
    loose_from: usize,
}

struct Known {
    face: usize,
    tall: [f32; 3],
}

struct FaceKept {
    face: Face,
    tall: [f32; 3],
    space: f32,
    widths: HashMap<Box<str>, f32>,
}

#[derive(Clone, Copy, Default)]
struct Geometry {
    size: (f32, f32),
    left: f32,
    top: f32,
    bottom: f32,
    wide: f32,
}

/// What is kept of a page that is done, to make its head and foot again.
#[derive(Clone, Copy)]
struct Turned {
    section: usize,
    /// It is the first of its section.
    first: bool,
    /// How many pages its head or its foot says there are, where one of
    /// them says: nothing while nobody knows.
    counts: Option<Option<usize>>,
}

/// How many blocks beyond the one being laid out have to be there, unless
/// the document ends before: the next, for what a paragraph has beside it,
/// and those a paragraph that stays with its next is weighed with.
const KEEP: usize = 8;

/// The layout of a document that is handed over a stretch at a time, and
/// stops wherever it is asked to: `take` gives it blocks, `go` lays them
/// out, `hand` gives back the pages that are done.
struct Engine<'a> {
    measure: &'a mut dyn Measure,
    stop: &'a AtomicBool,
    // What the reader has handed over.
    tab: f32,
    kinds: HashMap<String, Kind>,
    sections: Vec<Rc<Section>>,
    /// The text of each note, until it is put at the foot of its page.
    note_texts: Vec<Vec<Block>>,
    /// The blocks that are not laid out yet, the one before them, and
    /// those laid out ahead of their turn to see how much room they need.
    pending: VecDeque<Block>,
    before: Option<Block>,
    ahead: VecDeque<Flow>,
    /// No more blocks will come.
    ended: bool,
    begun: bool,
    finished: bool,
    /// There was more of the document than was read.
    cut: bool,
    /// How many pages the file says it has, until it is known better.
    said: Option<usize>,
    looks: Vec<Look>,
    looks_handed: usize,
    known: HashMap<LookKey, u32>,
    kept: Vec<Known>,
    faces: Vec<FaceKept>,
    face_of: HashMap<Face, usize>,
    families: HashMap<Arc<str>, Arc<str>>,
    /// The page a head or a foot is laid out for, and how many there are.
    numbers: (usize, Option<usize>),
    /// What was laid out last asked how many there are.
    counted: bool,
    // The pages.
    /// Those that are done and not handed over yet.
    pages: Vec<Page>,
    turned: Vec<Turned>,
    /// The heads and feet of pages handed over that were made again.
    remade: Vec<(usize, Vec<Mark>)>,
    /// Where the columns of the table last laid out start, and its head.
    table: Option<(Vec<f32>, Vec<Strip>)>,
    marks: Vec<Mark>,
    notes: Vec<Strip>,
    notes_tall: f32,
    noted: HashSet<usize>,
    y: f32,
    empty: bool,
    /// The page was started because the one before was full.
    soft: bool,
    geometry: Geometry,
    section: usize,
    first_of_section: bool,
    full: bool,
}

/// What `Engine::hand` gives.
struct Handed {
    pages: Vec<Page>,
    remade: Vec<(usize, Vec<Mark>)>,
    /// The looks, when there are more than last time.
    looks: Option<Vec<Look>>,
}

impl<'a> Engine<'a> {
    fn new(measure: &'a mut dyn Measure, stop: &'a AtomicBool) -> Self {
        Engine {
            measure,
            stop,
            tab: 36.,
            kinds: HashMap::new(),
            sections: Vec::new(),
            note_texts: Vec::new(),
            pending: VecDeque::new(),
            before: None,
            ahead: VecDeque::new(),
            ended: false,
            begun: false,
            finished: false,
            cut: false,
            said: None,
            looks: Vec::new(),
            looks_handed: 0,
            known: HashMap::new(),
            kept: Vec::new(),
            faces: Vec::new(),
            face_of: HashMap::new(),
            families: HashMap::new(),
            numbers: (1, Some(1)),
            counted: false,
            pages: Vec::new(),
            turned: Vec::new(),
            remade: Vec::new(),
            table: None,
            marks: Vec::new(),
            notes: Vec::new(),
            notes_tall: 0.,
            noted: HashSet::new(),
            y: 0.,
            empty: true,
            soft: false,
            geometry: Geometry::default(),
            section: 0,
            first_of_section: true,
            full: false,
        }
    }

    fn look(&mut self, look: &Look) -> u32 {
        let key = look.key();
        if let Some(id) = self.known.get(&key) {
            return *id;
        }
        let family = match self.families.get(&look.family) {
            Some(here) => here.clone(),
            None => {
                let kind = self
                    .kinds
                    .get(&look.family.to_lowercase())
                    .copied()
                    .unwrap_or_default();
                let here = self.measure.family(&look.family, kind);
                self.families.insert(look.family.clone(), here.clone());
                here
            }
        };
        let face = Face {
            family: family.clone(),
            bold: look.bold,
            italic: look.italic,
        };
        let face = match self.face_of.get(&face) {
            Some(place) => *place,
            None => {
                let tall = self.measure.tall(&face);
                let space = self.measure.wide(&face, " ");
                self.faces.push(FaceKept {
                    face: face.clone(),
                    tall,
                    space,
                    widths: HashMap::new(),
                });
                self.face_of.insert(face, self.faces.len() - 1);
                self.faces.len() - 1
            }
        };
        let id = self.looks.len() as u32;
        self.kept.push(Known {
            face,
            tall: self.faces[face].tall.map(|share| share * look.size),
        });
        self.looks.push(Look {
            family,
            ..look.clone()
        });
        self.known.insert(key, id);
        id
    }

    fn wide(&mut self, look: u32, size: f32, text: &str) -> f32 {
        if text.is_empty() {
            return 0.;
        }
        let kept = &mut self.faces[self.kept[look as usize].face];
        let share = match kept.widths.get(text) {
            Some(share) => *share,
            None => {
                let share = self.measure.wide(&kept.face, text);
                kept.widths.insert(text.into(), share);
                share
            }
        };
        share * size
    }

    /// The words of a stretch of text as atoms: each word with the space
    /// after it, which is where a line may end.
    fn words(&mut self, text: &str, look: &Look, atoms: &mut Vec<Atom>) {
        let id = self.look(look);
        let base = look.size;
        let (size, rise) = match look.raise {
            Raise::Level => (base, 0.),
            Raise::Above => (base * 0.65, base * 0.33),
            Raise::Below => (base * 0.65, -base * 0.14),
        };
        let tall = self.kept[id as usize].tall;
        let space = self.faces[self.kept[id as usize].face].space;
        let upper;
        let text = if look.caps == Caps::All {
            upper = text.to_uppercase();
            &upper
        } else {
            text
        };
        let square = |letter: char| matches!(letter, '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}');
        let mut rest = text;
        while !rest.is_empty() {
            // A word ends at its last space, after a hyphen inside it, and
            // after each letter of the scripts that have no spaces.
            let mut end = rest.len();
            let mut letters = rest.char_indices().peekable();
            let mut spaced = false;
            while let Some((at, letter)) = letters.next() {
                let next = letters.peek().map(|(_, next)| *next);
                if letter == ' ' {
                    spaced = true;
                    if next != Some(' ') {
                        end = at + 1;
                        break;
                    }
                } else if spaced {
                    end = at;
                    break;
                } else if square(letter)
                    || (matches!(letter, '-' | '\u{2010}' | '\u{2013}' | '\u{2014}')
                        && at > 0
                        && next.is_some_and(|next| next.is_alphanumeric()))
                {
                    end = at + letter.len_utf8();
                    break;
                }
            }
            let word = &rest[..end];
            rest = &rest[end..];
            let bare = word.trim_end_matches(' ');
            let spaces = (word.len() - bare.len()) as f32 * space * size;
            let ends = spaces > 0.
                || bare.ends_with(|last: char| {
                    square(last) || matches!(last, '-' | '\u{2010}' | '\u{2013}' | '\u{2014}')
                });
            if look.caps == Caps::Small && bare.chars().any(char::is_lowercase) {
                // Small letters are drawn as capitals of a smaller size.
                let mut pieces: Vec<(String, bool)> = Vec::new();
                for letter in bare.chars() {
                    let small = letter.is_lowercase();
                    match pieces.last_mut() {
                        Some((piece, was)) if *was == small => piece.extend(letter.to_uppercase()),
                        _ => pieces.push((letter.to_uppercase().collect(), small)),
                    }
                }
                let count = pieces.len();
                for (place, (piece, small)) in pieces.into_iter().enumerate() {
                    let size = if small { size * 0.8 } else { size };
                    let last = place + 1 == count;
                    let width = self.wide(id, size, &piece) + if last { spaces } else { 0. };
                    atoms.push(Atom {
                        what: What::Text(piece),
                        look: id,
                        size,
                        rise,
                        width,
                        space: if last { spaces } else { 0. },
                        ends: last && ends,
                        tall,
                    });
                }
                continue;
            }
            let width = self.wide(id, size, bare) + spaces;
            atoms.push(Atom {
                what: What::Text(bare.to_string()),
                look: id,
                size,
                rise,
                width,
                space: spaces,
                ends,
                tall,
            });
        }
    }

    fn atoms(&mut self, paragraph: &Paragraph, room: f32) -> (Vec<Atom>, Vec<Picture>) {
        let mut atoms = Vec::new();
        let mut apart = Vec::new();
        let bare = |what: What, look: u32, tall: [f32; 3]| Atom {
            what,
            look,
            size: 0.,
            rise: 0.,
            width: 0.,
            space: 0.,
            ends: true,
            tall,
        };
        let mark = self.look(&paragraph.mark);
        for item in &paragraph.items {
            match item {
                Item::Text(text, look) => self.words(text, look, &mut atoms),
                Item::PageNumber(look) => {
                    let number = self.numbers.0.to_string();
                    self.words(&number, look, &mut atoms);
                }
                Item::PageCount(look) => {
                    self.counted = true;
                    if let Some(count) = self.numbers.1 {
                        self.words(&count.to_string(), look, &mut atoms);
                    }
                }
                Item::Tab(look) => {
                    let id = self.look(look);
                    let tall = self.kept[id as usize].tall;
                    atoms.push(Atom {
                        size: look.size,
                        ..bare(What::Tab, id, tall)
                    });
                }
                Item::Line => atoms.push(bare(What::Line, mark, [0.; 3])),
                Item::Page => atoms.push(bare(What::Page, mark, [0.; 3])),
                Item::Note(note) => atoms.push(Atom {
                    ends: false,
                    ..bare(What::Note(*note), mark, [0.; 3])
                }),
                Item::Picture(picture) => match picture.place {
                    Place::Inline => {
                        let (wide, tall) = fitted(picture, room, self.body_tall());
                        atoms.push(Atom {
                            width: wide,
                            ..bare(What::Picture(picture.file), mark, [tall, 0., 0.])
                        });
                    }
                    _ => apart.push(picture.clone()),
                },
            }
        }
        (atoms, apart)
    }

    fn body_tall(&self) -> f32 {
        (self.geometry.bottom - self.geometry.top).max(72.)
    }

    /// The lines of a paragraph in a room so wide, each a band of its own.
    /// `origin` is where the left of the room is on the paper.
    fn paragraph(
        &mut self,
        paragraph: &Paragraph,
        wide: f32,
        origin: f32,
        near: Near,
    ) -> Vec<Strip> {
        let wide = wide.max(12.);
        let limit = (wide - paragraph.right).max(24.);
        let left = paragraph.left.clamp(-72., limit - 12.);
        let first = (left + paragraph.first).clamp(-72., limit - 12.);
        let (mut atoms, apart) = self.atoms(paragraph, limit - left.max(first));
        let usual = if self.tab > 1. { self.tab } else { 36. };
        let next_stop = |x: f32| -> Tab {
            if let Some(tab) = paragraph.tabs.iter().find(|tab| tab.at > x + 0.5) {
                return *tab;
            }
            let at = if x < left - 0.5 {
                left
            } else {
                ((x + 0.5) / usual).floor() * usual + usual
            };
            Tab {
                at,
                stop: Stop::Left,
                leader: None,
            }
        };

        let mut lines: Vec<Line> = Vec::new();
        let mut line = Line::default();
        let mut x = first;
        // The atoms after a tab that stand against its stop: where they
        // start in the line, the stop, and where the tab was.
        let mut group: Option<(usize, Stop, f32, f32)> = None;
        // The dots of each tab of the line: the atom, and its leader.
        let mut leaders: Vec<Vec<(usize, char)>> = vec![Vec::new()];
        fn settle(
            line: &mut Line,
            atoms: &[Atom],
            x: &mut f32,
            group: &mut Option<(usize, Stop, f32, f32)>,
        ) {
            let Some((from, stop, at, tab_x)) = group.take() else {
                return;
            };
            let trailing = line.placed[from..]
                .iter()
                .rev()
                .find(|placed| matches!(atoms[placed.atom].what, What::Text(_) | What::Picture(_)))
                .map_or(0., |placed| atoms[placed.atom].space);
            let run = *x - trailing - tab_x;
            let by = match stop {
                Stop::Right => at - tab_x - run,
                Stop::Centre => at - tab_x - run / 2.,
                Stop::Left => 0.,
            }
            .max(0.);
            for placed in &mut line.placed[from..] {
                placed.x += by;
            }
            if from > 0 {
                line.placed[from - 1].width = by;
            }
            *x += by;
        }
        macro_rules! close {
            ($last:expr, $page:expr) => {{
                settle(&mut line, &atoms, &mut x, &mut group);
                let trailing = line
                    .placed
                    .iter()
                    .rev()
                    .find(|placed| !matches!(atoms[placed.atom].what, What::Note(_)))
                    .map_or(0., |placed| atoms[placed.atom].space);
                line.end = x - trailing;
                line.last = $last;
                line.then_page = $page;
                lines.push(std::mem::take(&mut line));
                leaders.push(Vec::new());
                // The last line of all starts nothing.
                #[allow(unused_assignments)]
                {
                    x = left;
                }
            }};
        }
        let mut at = 0;
        while at < atoms.len() {
            if lines.len() > 20_000 {
                break;
            }
            match atoms[at].what {
                What::Line => {
                    close!(true, false);
                    at += 1;
                }
                What::Page => {
                    close!(true, true);
                    at += 1;
                }
                What::Note(_) => {
                    line.placed.push(Placed {
                        atom: at,
                        x,
                        width: 0.,
                    });
                    at += 1;
                }
                What::Tab => {
                    settle(&mut line, &atoms, &mut x, &mut group);
                    let tab = next_stop(x);
                    if tab.at > limit + EPS && !line.placed.is_empty() {
                        close!(false, false);
                        at += 1;
                        continue;
                    }
                    let to = tab.at.min(limit.max(x));
                    if let Some(leader) = tab.leader {
                        leaders
                            .last_mut()
                            .unwrap()
                            .push((line.placed.len(), leader));
                    }
                    match tab.stop {
                        Stop::Left => {
                            line.placed.push(Placed {
                                atom: at,
                                x,
                                width: to - x,
                            });
                            x = to;
                        }
                        stop => {
                            line.placed.push(Placed {
                                atom: at,
                                x,
                                width: 0.,
                            });
                            group = Some((line.placed.len(), stop, to, x));
                        }
                    }
                    line.loose_from = line.placed.len();
                    at += 1;
                }
                What::Text(_) | What::Picture(_) => {
                    let atom = &atoms[at];
                    let fits = x + atom.width - atom.space <= limit + EPS;
                    let has = line.placed.iter().any(|placed| {
                        matches!(atoms[placed.atom].what, What::Text(_) | What::Picture(_))
                    });
                    if !fits && has {
                        let before = line
                            .placed
                            .iter()
                            .rev()
                            .find(|placed| !matches!(atoms[placed.atom].what, What::Note(_)))
                            .map(|placed| &atoms[placed.atom]);
                        if before.is_none_or(|before| before.ends) {
                            close!(false, false);
                            continue;
                        }
                        // The word goes on from the atom before: the line
                        // ends at the last place it may.
                        let back = line.placed[..line.placed.len() - 1]
                            .iter()
                            .rposition(|placed| {
                                atoms[placed.atom].ends
                                    && matches!(
                                        atoms[placed.atom].what,
                                        What::Text(_) | What::Picture(_)
                                    )
                            })
                            .filter(|back| *back + 1 >= line.loose_from);
                        if let Some(back) = back {
                            at = line.placed[back + 1].atom;
                            x = line.placed[back + 1].x;
                            line.placed.truncate(back + 1);
                            if group.is_some_and(|(from, ..)| from > line.placed.len()) {
                                group = None;
                            }
                            close!(false, false);
                            continue;
                        }
                    }
                    if !fits && let What::Text(text) = &atoms[at].what {
                        // A word longer than the line is cut where the line
                        // ends.
                        let room = limit - x;
                        let (look, size) = (atoms[at].look, atoms[at].size);
                        let text = text.clone();
                        let mut cut = 0;
                        for (place, letter) in text.char_indices() {
                            let end = place + letter.len_utf8();
                            if self.wide(look, size, &text[..end]) > room + EPS {
                                break;
                            }
                            cut = end;
                        }
                        if cut == 0 && has {
                            close!(false, false);
                            continue;
                        }
                        if cut == 0 {
                            cut = text.chars().next().map_or(0, char::len_utf8);
                        }
                        if cut > 0 && cut < text.len() {
                            let mut head = atoms[at].clone();
                            head.width = self.wide(look, size, &text[..cut]);
                            head.what = What::Text(text[..cut].to_string());
                            head.space = 0.;
                            head.ends = true;
                            let tail = &mut atoms[at];
                            tail.width = self.wide(look, size, &text[cut..]) + tail.space;
                            tail.what = What::Text(text[cut..].to_string());
                            atoms.insert(at, head);
                        }
                    }
                    let atom = &atoms[at];
                    line.placed.push(Placed {
                        atom: at,
                        x,
                        width: atom.width,
                    });
                    x += atom.width;
                    at += 1;
                }
            }
        }
        // The end of a paragraph right after the end of a page stays on
        // that page.
        if !(line.placed.is_empty() && lines.last().is_some_and(|last| last.then_page)) {
            close!(true, false);
        }

        // The bands.
        let mark = self.look(&paragraph.mark);
        let mark_tall = self.kept[mark as usize].tall;
        let box_left = left.min(first);
        let boxed = paragraph.fill.is_some() || paragraph.edges.iter().any(Option::is_some);
        let [edge_left, edge_top, edge_right, edge_bottom] = paragraph.edges;
        let out = |edge: Option<Edge>| edge.map_or(0., |edge| edge.space + edge.width);
        let (box_x, box_w) = (
            box_left - out(edge_left),
            limit - box_left + out(edge_left) + out(edge_right),
        );
        let count = lines.len();
        let mut strips: Vec<Strip> = Vec::with_capacity(count + apart.len());
        // The pictures that have a line of their own, and the ones that
        // take no room.
        let mut over: Vec<(Mark, bool)> = Vec::new();
        let mut fixed = Vec::new();
        for picture in apart {
            let place_x = |across: Across, picture_wide: f32| match across {
                Across::Left => 0.,
                Across::Centre => (wide - picture_wide) / 2.,
                Across::Right => wide - picture_wide,
                Across::At(x) => x,
                Across::OnPage(x) => x - origin,
            };
            match picture.place {
                Place::Apart(across) => {
                    let (picture_wide, tall) = fitted(&picture, wide, self.body_tall());
                    let x = place_x(across, picture_wide).clamp(0., (wide - picture_wide).max(0.));
                    strips.push(Strip {
                        height: tall,
                        marks: vec![Mark::Picture {
                            x,
                            y: 0.,
                            w: picture_wide,
                            h: tall,
                            file: picture.file,
                        }],
                        ..Strip::default()
                    });
                }
                Place::Over {
                    across,
                    down,
                    behind,
                } => {
                    let x = place_x(across, picture.wide);
                    let mark = |y: f32| Mark::Picture {
                        x,
                        y,
                        w: picture.wide,
                        h: picture.tall,
                        file: picture.file,
                    };
                    match down {
                        Down::Line(y) => over.push((mark(y), behind)),
                        Down::Body(y) => fixed.push(mark(y).moved(origin, self.geometry.top)),
                        Down::Page(y) => fixed.push(mark(y).moved(origin, 0.)),
                    }
                }
                Place::Inline => {}
            }
        }
        let pictures_first = strips.len();
        for (number, line) in lines.into_iter().enumerate() {
            // How tall the line is, and where its baseline.
            let mut tall = [0f32; 3];
            let mut any = false;
            for placed in &line.placed {
                let atom = &atoms[placed.atom];
                if matches!(atom.what, What::Text(_) | What::Tab | What::Picture(_)) {
                    any = true;
                    for (most, own) in tall.iter_mut().zip(atom.tall) {
                        *most = most.max(own);
                    }
                }
            }
            if !any {
                tall = mark_tall;
            }
            let [above, below, between] = tall;
            let natural = above + below + between;
            // What a line is taller than its letters ask for is above them.
            let height = match paragraph.leading {
                Leading::Times(times) => natural * times.clamp(0.1, 20.),
                Leading::Exactly(height) => height,
                Leading::AtLeast(least) => natural.max(least),
            }
            .max(1.);
            let baseline = above + height - natural;
            // Where the line starts: at the middle, at the right, or spread
            // from side to side.
            let spare = limit - line.end;
            let shift = match paragraph.align {
                Align::Centre => (spare / 2.).max(0.),
                Align::Right => spare.max(0.),
                Align::Left | Align::Both => 0.,
            };
            let gaps: Vec<usize> = line
                .placed
                .iter()
                .enumerate()
                .skip(line.loose_from)
                .filter(|(_, placed)| atoms[placed.atom].space > 0.)
                .map(|(place, _)| place)
                .collect();
            let last_word = line.placed.iter().rposition(|placed| {
                matches!(atoms[placed.atom].what, What::Text(_) | What::Picture(_))
            });
            let gaps = gaps
                .into_iter()
                .filter(|place| last_word.is_some_and(|last| *place < last))
                .count();
            let spread = if paragraph.align == Align::Both && !line.last && gaps > 0 && spare > 0. {
                spare / gaps as f32
            } else {
                0.
            };

            let mut under = Vec::new();
            let mut words: Vec<Mark> = Vec::new();
            let mut strokes: Vec<Mark> = Vec::new();
            let mut strip = Strip {
                height,
                then_page: line.then_page,
                ..Strip::default()
            };
            let mut pushed = shift;
            // Where the piece of text being gathered ends, to tell whether
            // the next goes on from it.
            let mut open: Option<(u32, f32, f32, f32)> = None;
            let tabs = &leaders[number];
            for (place, placed) in line.placed.iter().enumerate() {
                let atom = &atoms[placed.atom];
                let x = placed.x + pushed;
                let look = &self.looks[atom.look as usize];
                let (underline, struck, highlight, colour) =
                    (look.underline, look.struck, look.highlight, look.colour);
                let is_last = last_word == Some(place);
                // What is drawn under and through a word goes on over the
                // space after it, but for the last of the line.
                let drawn = if is_last {
                    placed.width - atom.space
                } else {
                    placed.width
                        + if atom.space > 0. && place >= line.loose_from {
                            spread
                        } else {
                            0.
                        }
                };
                match &atom.what {
                    What::Text(text) => {
                        let y = baseline - atom.rise;
                        let goes_on = open.is_some_and(|(look, size, open_y, end)| {
                            look == atom.look
                                && size == atom.size
                                && open_y == y
                                && (end - x).abs() < 0.01
                        });
                        match words.last_mut() {
                            Some(Mark::Text { text: gathered, .. }) if goes_on => {
                                let mut whole =
                                    String::with_capacity(gathered.len() + text.len() + 1);
                                whole.push_str(gathered);
                                whole.push_str(text);
                                *gathered = Arc::from(whole);
                            }
                            _ => words.push(Mark::Text {
                                x,
                                y,
                                size: atom.size,
                                look: atom.look,
                                text: Arc::from(text.as_str()),
                            }),
                        }
                        open = Some((atom.look, atom.size, y, x + placed.width));
                        // The space after a word is in the piece, so that
                        // the next word goes on from it.
                        if atom.space > 0.
                            && spread == 0.
                            && !is_last
                            && let Some(Mark::Text { text: gathered, .. }) = words.last_mut()
                        {
                            let spaces = (atom.space
                                / (self.faces[self.kept[atom.look as usize].face].space
                                    * atom.size)
                                    .max(0.01))
                            .round() as usize;
                            let mut whole = String::with_capacity(gathered.len() + spaces);
                            whole.push_str(gathered);
                            whole.extend(std::iter::repeat_n(' ', spaces.max(1)));
                            *gathered = Arc::from(whole);
                        } else if atom.space > 0. {
                            open = None;
                        }
                    }
                    What::Picture(file) => {
                        open = None;
                        words.push(Mark::Picture {
                            x,
                            y: baseline - atom.tall[0],
                            w: placed.width,
                            h: atom.tall[0],
                            file: *file,
                        });
                    }
                    What::Tab => {
                        open = None;
                        if let Some((_, leader)) = tabs.iter().find(|(tab, _)| *tab == place) {
                            let dot = leader.to_string();
                            let each = self.wide(atom.look, atom.size, &dot).max(0.5);
                            let dots = ((placed.width - each) / each).floor();
                            if dots >= 1. {
                                let text: String =
                                    std::iter::repeat_n(*leader, dots as usize).collect();
                                words.push(Mark::Text {
                                    x: x + placed.width - dots * each - each / 2.,
                                    y: baseline,
                                    size: atom.size,
                                    look: atom.look,
                                    text: Arc::from(text),
                                });
                            }
                        }
                    }
                    What::Note(note) => strip.notes.push(*note),
                    What::Line | What::Page => {}
                }
                if matches!(atom.what, What::Text(_) | What::Tab) && drawn > 0. {
                    let size = self.looks[atom.look as usize].size;
                    let band = |into: &mut Vec<Mark>, y: f32, h: f32, colour: u32| {
                        if let Some(Mark::Fill {
                            x: last_x,
                            y: last_y,
                            w,
                            h: last_h,
                            colour: last_colour,
                        }) = into.last_mut()
                            && *last_y == y
                            && *last_h == h
                            && *last_colour == colour
                            && (*last_x + *w - x).abs() < 0.01
                        {
                            *w += drawn;
                            return;
                        }
                        into.push(Mark::Fill {
                            x,
                            y,
                            w: drawn,
                            h,
                            colour,
                        });
                    };
                    if let Some(highlight) = highlight {
                        band(
                            &mut under,
                            baseline - atom.tall[0],
                            atom.tall[0] + atom.tall[1],
                            highlight,
                        );
                    }
                    let stroke = (size / 16.).max(0.5);
                    if underline {
                        band(
                            &mut strokes,
                            baseline + size * 0.1 - atom.rise,
                            stroke,
                            colour,
                        );
                    }
                    if struck && matches!(atom.what, What::Text(_)) {
                        band(
                            &mut strokes,
                            baseline - size * 0.28 - atom.rise,
                            stroke,
                            colour,
                        );
                    }
                }
                if atom.space > 0. && place >= line.loose_from && !is_last {
                    pushed += spread;
                }
            }
            strip.marks = under;
            strip.marks.extend(words);
            strip.marks.extend(strokes);
            strips.push(strip);
        }

        // The room around the paragraph, and its box.
        let before = if near.no_before { 0. } else { paragraph.before };
        let after = if near.no_after { 0. } else { paragraph.after };
        let text_from = pictures_first.min(strips.len().saturating_sub(1));
        if let Some(strip) = strips.get_mut(text_from) {
            for (mark, behind) in over {
                if behind {
                    strip.marks.insert(0, mark);
                } else {
                    strip.marks.push(mark);
                }
            }
            strip.fixed = fixed;
        }
        let last = strips.len() - 1;
        if boxed {
            let top = if near.boxed_before { 0. } else { out(edge_top) };
            let bottom = if near.boxed_after {
                0.
            } else {
                out(edge_bottom)
            };
            for (place, strip) in strips.iter_mut().enumerate() {
                let above = if place == 0 { top } else { 0. };
                let below = if place == last { bottom } else { 0. };
                // What joins it to the paragraph above is its own room
                // above, filled as it is.
                let joined = if place == 0 && near.boxed_before {
                    before
                } else {
                    0.
                };
                let closing = if place == last && near.boxed_after {
                    after
                } else {
                    0.
                };
                for mark in &mut strip.marks {
                    mark.shift(0., above);
                }
                let tall = strip.height + above + below;
                let (y, h) = (-joined, tall + joined + closing);
                let mut drawn = Vec::new();
                if let Some(colour) = paragraph.fill {
                    drawn.push(Mark::Fill {
                        x: box_x,
                        y,
                        w: box_w,
                        h,
                        colour,
                    });
                }
                let mut edge = |edge: Option<Edge>, x: f32, y: f32, w: f32, h: f32| {
                    if let Some(edge) = edge.filter(|edge| edge.width > 0.) {
                        drawn.push(Mark::Fill {
                            x,
                            y,
                            w: if w == 0. { edge.width } else { w },
                            h: if h == 0. { edge.width } else { h },
                            colour: edge.colour,
                        });
                    }
                };
                edge(edge_left, box_x, y, 0., h);
                edge(
                    edge_right,
                    box_x + box_w - edge_right.map_or(0., |edge| edge.width),
                    y,
                    0.,
                    h,
                );
                if place == 0 && !near.boxed_before {
                    edge(edge_top, box_x, 0., box_w, 0.);
                }
                if place == last && !near.boxed_after {
                    edge(
                        edge_bottom,
                        box_x,
                        tall - edge_bottom.map_or(0., |edge| edge.width),
                        box_w,
                        0.,
                    );
                }
                drawn.append(&mut strip.marks);
                strip.marks = drawn;
                strip.height = tall;
            }
        }
        strips[0].before = before;
        strips[last].height += after;
        strips
    }

    /// The rows of a table in a room so wide, and where its columns start
    /// and the last ends. `starts` are those of the table whose rows these
    /// go on from.
    fn table(
        &mut self,
        table: &Table,
        wide: f32,
        origin: f32,
        starts: Option<Vec<f32>>,
    ) -> (Vec<RowBox>, Vec<f32>) {
        let starts = match starts.filter(|starts| starts.len() > 1) {
            Some(starts) => starts,
            None => starts_of(table, wide),
        };
        if starts.len() < 2 {
            return (Vec::new(), starts);
        }
        let columns = starts.len() - 1;

        // What is left of a cell that goes on in the rows under it, by the
        // column it starts in.
        let mut carried: HashMap<usize, Vec<Strip>> = HashMap::new();
        let mut rows = Vec::with_capacity(table.rows.len());
        for (number, row) in table.rows.iter().enumerate() {
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            let goes_on = |column: usize| {
                table.rows.get(number + 1).is_some_and(|next| {
                    let mut at = 0;
                    next.cells.iter().any(|cell| {
                        let here = at == column && cell.joined == Joined::GoesOn;
                        at += cell.span.max(1);
                        here
                    })
                })
            };
            let mut boxes = Vec::with_capacity(row.cells.len());
            // The cells whose text goes on below: their place in the row,
            // and whether they start here.
            let mut open = Vec::new();
            let mut column = 0;
            for cell in &row.cells {
                let span = cell.span.max(1);
                let end = (column + span).min(columns);
                if column >= columns {
                    break;
                }
                let (x, cell_wide) = (starts[column], starts[end] - starts[column]);
                let inside = (cell_wide - cell.insets[0] - cell.insets[2]).max(6.);
                let strips = match cell.joined {
                    Joined::GoesOn => carried.remove(&column).unwrap_or_default(),
                    _ => self.stack(&cell.blocks, inside, origin + x + cell.insets[0]),
                };
                let on = cell.joined != Joined::No && goes_on(column);
                if on {
                    open.push((boxes.len(), column, cell.joined == Joined::Starts));
                }
                boxes.push(CellBox {
                    x,
                    wide: cell_wide,
                    strips,
                    fill: cell.fill,
                    edges: cell.edges,
                    insets: cell.insets,
                    anchor: if cell.joined == Joined::No {
                        cell.anchor
                    } else {
                        Anchor::Top
                    },
                    open_top: cell.joined == Joined::GoesOn,
                    open_bottom: on,
                });
                column = end;
            }
            // A cell that goes on below gives this row what fits in it.
            let settled = boxes
                .iter()
                .enumerate()
                .filter(|(place, _)| !open.iter().any(|(at, ..)| at == place))
                .map(|(_, cell)| cell.tall())
                .fold(row.least, f32::max);
            for (place, column, starts_here) in open {
                let cell = &mut boxes[place];
                let room = settled - cell.insets[1] - cell.insets[3];
                let (mut used, mut fit) = (0., 0);
                for strip in &cell.strips {
                    used += strip.before + strip.height;
                    if used > room + EPS && !(fit == 0 && starts_here) {
                        break;
                    }
                    fit += 1;
                }
                let rest = cell.strips.split_off(fit.min(cell.strips.len()));
                carried.insert(column, rest);
            }
            rows.push(RowBox {
                cells: boxes,
                least: row.least,
                whole: row.whole,
                head: row.head,
            });
        }
        (rows, starts)
    }

    /// Blocks one under the other where no page ends: in a cell, a note, a
    /// head or a foot.
    fn stack(&mut self, blocks: &[Block], wide: f32, origin: f32) -> Vec<Strip> {
        let mut strips = Vec::new();
        for (place, block) in blocks.iter().enumerate() {
            match block {
                Block::Paragraph(paragraph) => {
                    let near = near_in(blocks, place);
                    strips.extend(self.paragraph(paragraph, wide, origin, near));
                }
                Block::Table(table) => {
                    let (rows, _) = self.table(table, wide, origin, None);
                    strips.extend(rows.into_iter().map(RowBox::strip));
                }
                Block::Section(_) => {}
            }
        }
        strips
    }

    // The pages.

    fn room(&self) -> f32 {
        self.geometry.bottom - self.notes_tall - self.y
    }

    /// Makes the paper that of a section, with the room its head and its
    /// foot leave.
    fn enter(&mut self, section: usize) {
        let Some(about) = self.sections.get(section).cloned() else {
            return;
        };
        self.section = section;
        self.first_of_section = true;
        let [left, top, right, bottom] = about.margins;
        let wide = (about.size.0 - left - right).max(36.);
        self.geometry = Geometry {
            size: about.size,
            left,
            top,
            bottom: about.size.1 - bottom,
            wide,
        };
        let numbers = std::mem::replace(&mut self.numbers, (1, Some(1)));
        let head = tall_of(&self.stack(&about.head, wide, left));
        let foot = tall_of(&self.stack(&about.foot, wide, left));
        self.numbers = numbers;
        let from = if head > 0. {
            top.max(about.head_at + head + about.head_gap)
        } else {
            top
        };
        let to = about.size.1
            - if foot > 0. {
                bottom.max(about.foot_at + foot + about.foot_gap)
            } else {
                bottom
            };
        // A head and a foot that leave no room are not believed.
        if to - from >= about.size.1 * 0.3 {
            self.geometry.top = from;
            self.geometry.bottom = to;
        }
    }

    /// Ends the page and starts the next.
    fn turn(&mut self, soft: bool) {
        if self.full {
            return;
        }
        let mut marks = std::mem::take(&mut self.marks);
        if !self.notes.is_empty() {
            let mut y = self.geometry.bottom - self.notes_tall;
            marks.push(Mark::Fill {
                x: self.geometry.left,
                y: y + NOTE_GAP / 2.,
                w: 144f32.min(self.geometry.wide),
                h: 0.5,
                colour: BLACK,
            });
            y += NOTE_GAP;
            for strip in std::mem::take(&mut self.notes) {
                y += strip.before;
                marks.extend(
                    strip
                        .marks
                        .into_iter()
                        .map(|mark| mark.moved(self.geometry.left, y)),
                );
                y += strip.height;
            }
        }
        // Its head and its foot, with the count the file gives while the
        // pages are not all there.
        let number = self.turned.len() + 1;
        let (section, first) = (self.section, self.first_of_section);
        let count = self.said.filter(|said| *said >= number);
        let (margin, counted) = self.margin(section, first, number, count);
        self.pages.push(Page {
            size: self.geometry.size,
            margin,
            marks,
        });
        self.turned.push(Turned {
            section,
            first,
            counts: counted.then_some(count),
        });
        // There are more pages than the file says: its count is taken
        // back from the pages that show it.
        if self.said.is_some_and(|said| said < number) {
            self.said = None;
            self.recount(None);
        }
        self.first_of_section = false;
        self.notes_tall = 0.;
        self.y = self.geometry.top;
        self.empty = true;
        self.soft = soft;
        if self.turned.len() >= MOST_PAGES {
            self.full = true;
        }
    }

    /// The head and the foot of a page, and whether they say how many
    /// pages there are.
    fn margin(
        &mut self,
        section: usize,
        first: bool,
        number: usize,
        count: Option<usize>,
    ) -> (Vec<Mark>, bool) {
        let Some(about) = self.sections.get(section).cloned() else {
            return (Vec::new(), false);
        };
        let numbers = std::mem::replace(&mut self.numbers, (number, count));
        self.counted = false;
        let [left, _, right, _] = about.margins;
        let wide = (about.size.0 - left - right).max(36.);
        let head = match &about.first_head {
            Some(head) if first => head,
            _ => &about.head,
        };
        let foot = match &about.first_foot {
            Some(foot) if first => foot,
            _ => &about.foot,
        };
        let mut drawn = Vec::new();
        let mut y = about.head_at;
        for strip in self.stack(head, wide, left) {
            y += strip.before;
            drawn.extend(strip.marks.into_iter().map(|mark| mark.moved(left, y)));
            drawn.extend(strip.fixed);
            y += strip.height;
        }
        let strips = self.stack(foot, wide, left);
        let mut y = about.size.1 - about.foot_at - tall_of(&strips);
        for strip in strips {
            y += strip.before;
            drawn.extend(strip.marks.into_iter().map(|mark| mark.moved(left, y)));
            drawn.extend(strip.fixed);
            y += strip.height;
        }
        self.numbers = numbers;
        (drawn, self.counted)
    }

    /// Makes again the heads and the feet that say how many pages there
    /// are, where they say another number than this.
    fn recount(&mut self, count: Option<usize>) {
        let handed = self.turned.len() - self.pages.len();
        for number in 0..self.turned.len() {
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            let Turned {
                section,
                first,
                counts,
            } = self.turned[number];
            if counts.is_none_or(|shown| shown == count) {
                continue;
            }
            let (margin, _) = self.margin(section, first, number + 1, count);
            self.turned[number].counts = Some(count);
            match number.checked_sub(handed) {
                Some(kept) => self.pages[kept].margin = margin,
                None => self.remade.push((number, margin)),
            }
        }
    }

    fn place(&mut self, strip: Strip) {
        if self.full {
            return;
        }
        let mut noted = Vec::new();
        for note in &strip.notes {
            if self.noted.insert(*note)
                && let Some(blocks) = self.note_texts.get_mut(*note).map(std::mem::take)
            {
                noted.extend(self.stack(&blocks, self.geometry.wide, self.geometry.left));
            }
        }
        let noted_tall = tall_of(&noted);
        let lead = |notes: &[Strip]| {
            if notes.is_empty() && noted_tall > 0. {
                NOTE_GAP
            } else {
                0.
            }
        };
        let mut before = if self.empty && self.soft {
            0.
        } else {
            strip.before
        };
        if !self.empty
            && self.y + before + strip.height + noted_tall + lead(&self.notes)
                > self.geometry.bottom - self.notes_tall + EPS
        {
            self.turn(true);
            if self.full {
                return;
            }
            before = 0.;
        }
        self.y += before;
        let (x, y) = (self.geometry.left, self.y);
        self.marks
            .extend(strip.marks.into_iter().map(|mark| mark.moved(x, y)));
        self.marks.extend(strip.fixed);
        self.y += strip.height;
        self.notes_tall += lead(&self.notes) + noted_tall;
        self.notes.extend(noted);
        self.empty = false;
        if strip.then_page {
            self.turn(false);
        }
    }

    /// Puts the lines of a paragraph on the pages. `after` is the room what
    /// comes next needs on the same page.
    fn lines(&mut self, mut strips: Vec<Strip>, whole: bool, widows: bool, after: f32) {
        if strips.is_empty() {
            return;
        }
        if !self.empty {
            let total = tall_of(&strips);
            let room = self.room();
            let full = self.geometry.bottom - self.geometry.top;
            let count = strips.len();
            let (mut used, mut fit) = (0., 0);
            for strip in &strips {
                used += strip.before + strip.height;
                if used > room + EPS {
                    break;
                }
                fit += 1;
            }
            let broken = strips[..fit].iter().any(|strip| strip.then_page);
            if fit == count {
                if after > 0. && total + after > room + EPS && total + after <= full {
                    self.turn(true);
                }
            } else if !broken {
                let mut keep = fit;
                if whole && total <= full {
                    keep = 0;
                } else if widows {
                    if keep < 2 {
                        keep = 0;
                    } else if count - keep < 2 {
                        keep = count.saturating_sub(2);
                        if keep < 2 {
                            keep = 0;
                        }
                    }
                }
                if keep == 0 {
                    self.turn(true);
                } else if keep < fit {
                    for strip in strips.drain(..keep) {
                        self.place(strip);
                    }
                    self.turn(true);
                }
            }
        }
        for strip in strips {
            self.place(strip);
        }
    }

    /// Puts the rows of a table on the pages. A row that does not fit goes
    /// on to the next page from where a line of each of its cells ends.
    /// `kept` is the head of the table these rows go on from. Gives back
    /// the head that comes again at the top of each page.
    fn rows(&mut self, rows: Vec<RowBox>, kept: Option<Vec<Strip>>) -> Vec<Strip> {
        let full = self.geometry.bottom - self.geometry.top;
        let (heads, head) = match kept {
            Some(head) => (0, head),
            None => {
                let heads = rows.iter().take_while(|row| row.head).count();
                let head: Vec<Strip> = rows[..heads].iter().cloned().map(RowBox::strip).collect();
                if tall_of(&head) < full / 3. {
                    (heads, head)
                } else {
                    (heads, Vec::new())
                }
            }
        };
        for (number, row) in rows.into_iter().enumerate() {
            let mut row = row;
            let mut fresh = false;
            loop {
                if self.full || self.stop.load(Ordering::Relaxed) {
                    return head;
                }
                let room = self.room();
                if row.tall() <= room + EPS {
                    self.place(row.strip());
                    break;
                }
                let too_tall = row.tall() > full - tall_of(&head);
                let again = |engine: &mut Self| {
                    if number >= heads {
                        for strip in head.iter().cloned() {
                            engine.place(strip);
                        }
                    }
                };
                if (!row.whole || too_tall)
                    && let Some((first, rest)) = row.split(room)
                {
                    self.place(first.strip());
                    self.turn(true);
                    again(self);
                    row = rest;
                    fresh = true;
                    continue;
                }
                if self.empty || fresh {
                    self.place(row.strip());
                    break;
                }
                self.turn(true);
                again(self);
                fresh = true;
            }
        }
        head
    }

    /// What the next block is on the paper as it is now.
    fn flow(&mut self) -> Option<Flow> {
        let block = self.pending.pop_front()?;
        let (wide, left) = (self.geometry.wide, self.geometry.left);
        let flow = match &block {
            Block::Paragraph(paragraph) => {
                let near = near(self.before.as_ref(), &block, self.pending.front());
                Flow::Lines {
                    strips: self.paragraph(paragraph, wide, left, near),
                    with_next: paragraph.with_next,
                    whole: paragraph.whole,
                    widows: paragraph.widows,
                    page_before: paragraph.page_before,
                }
            }
            Block::Table(table) => {
                let (starts, head) = match &self.table {
                    Some((starts, head)) if table.goes_on => {
                        (Some(starts.clone()), Some(head.clone()))
                    }
                    _ => (None, None),
                };
                let (rows, starts) = self.table(table, wide, left, starts);
                Flow::Rows { rows, starts, head }
            }
            Block::Section(section) => Flow::Turn(*section),
        };
        self.before = Some(block);
        Some(flow)
    }

    /// Takes what a paper has gained since it was last taken from: its
    /// blocks, and what they point at. `ended` says no more will come.
    fn take(&mut self, paper: &mut Paper, ended: bool) {
        if !self.begun {
            // Until the text begins, a reader may still change the paper
            // it begins on.
            self.sections.clear();
            self.said = paper.said;
        }
        let known = self.sections.len();
        self.sections
            .extend(paper.sections.iter().skip(known).cloned().map(Rc::new));
        let known = self.note_texts.len();
        self.note_texts
            .extend(paper.notes.iter_mut().skip(known).map(std::mem::take));
        if self.kinds.len() != paper.kinds.len() {
            self.kinds = paper.kinds.clone();
        }
        self.tab = paper.tab;
        self.cut |= paper.cut;
        self.pending.extend(paper.blocks.drain(..));
        self.ended |= ended;
    }

    /// Lays out what it has until so many pages are done, or until the
    /// document ends. Says whether it has to be given more of it first.
    fn go(&mut self, pages: usize) -> bool {
        loop {
            if self.finished || self.stop.load(Ordering::Relaxed) {
                return false;
            }
            if self.full {
                self.finish();
                return false;
            }
            if self.turned.len() >= pages {
                return false;
            }
            if !self.ended && self.pending.len() <= KEEP {
                return true;
            }
            if !self.begun {
                if self.sections.is_empty() {
                    self.sections.push(Rc::new(Section::default()));
                }
                self.enter(0);
                self.y = self.geometry.top;
                self.empty = true;
                self.begun = true;
            }
            if !self.step() {
                self.finish();
                return false;
            }
        }
    }

    /// Puts the next block on the pages. False when there is none left.
    fn step(&mut self) -> bool {
        let Some(flow) = self.ahead.pop_front().or_else(|| self.flow()) else {
            return false;
        };
        match flow {
            Flow::Turn(section) => {
                self.table = None;
                let Some(about) = self.sections.get(section).cloned() else {
                    return true;
                };
                let same = self
                    .sections
                    .get(self.section)
                    .is_some_and(|now| now.size == about.size && now.margins == about.margins);
                if (about.new_page || !same) && !self.empty {
                    self.turn(false);
                }
                self.enter(section);
                if self.empty {
                    self.y = self.geometry.top;
                }
            }
            Flow::Rows { rows, starts, head } => {
                let head = self.rows(rows, head);
                self.table = Some((starts, head));
            }
            Flow::Lines {
                strips,
                with_next,
                whole,
                widows,
                page_before,
            } => {
                self.table = None;
                if page_before && !self.empty {
                    self.turn(false);
                }
                // What has to be on the same page as this: the
                // paragraphs that stay with their next, and the start
                // of what they lead to.
                let mut after = 0.;
                if with_next {
                    let mut at = 0;
                    loop {
                        if at >= self.ahead.len() {
                            if at >= 6 {
                                break;
                            }
                            let Some(flow) = self.flow() else {
                                break;
                            };
                            self.ahead.push_back(flow);
                        }
                        match &self.ahead[at] {
                            Flow::Lines {
                                strips,
                                with_next: true,
                                page_before: false,
                                ..
                            } => after += tall_of(strips),
                            Flow::Lines {
                                strips,
                                page_before: false,
                                ..
                            } => {
                                let lines = if strips.len() <= 3 { strips.len() } else { 2 };
                                after += tall_of(&strips[..lines]);
                                break;
                            }
                            Flow::Rows { rows, .. } => {
                                after += rows.first().map_or(0., RowBox::tall);
                                break;
                            }
                            _ => break,
                        }
                        at += 1;
                    }
                }
                self.lines(strips, whole, widows, after);
            }
        }
        true
    }

    /// Ends the last page, and gives every page that says how many there
    /// are the number there turned out to be.
    fn finish(&mut self) {
        if self.finished {
            return;
        }
        if !self.empty || self.turned.is_empty() || !self.notes.is_empty() {
            self.turn(false);
        }
        self.said = None;
        self.recount(Some(self.turned.len()));
        self.finished = true;
    }

    /// The pages done since it was last asked, and what changed on those
    /// it gave before.
    fn hand(&mut self) -> Handed {
        let grew = self.looks.len() != self.looks_handed;
        self.looks_handed = self.looks.len();
        Handed {
            pages: std::mem::take(&mut self.pages),
            remade: std::mem::take(&mut self.remade),
            looks: grew.then(|| self.looks.clone()),
        }
    }
}

/// Where the columns of a table start in a room so wide, and where the
/// last ends. Nothing for a table without cells.
fn starts_of(table: &Table, wide: f32) -> Vec<f32> {
    let cells_across = table
        .rows
        .iter()
        .map(|row| row.cells.iter().map(|cell| cell.span.max(1)).sum::<usize>())
        .max()
        .unwrap_or(0);
    if cells_across == 0 {
        return Vec::new();
    }
    let mut columns: Vec<f32> = table
        .columns
        .iter()
        .map(|column| {
            if column.is_finite() {
                column.max(2.)
            } else {
                36.
            }
        })
        .collect();
    if columns.len() < cells_across {
        let usual = if columns.is_empty() {
            wide / cells_across as f32
        } else {
            columns.iter().sum::<f32>() / columns.len() as f32
        };
        columns.resize(cells_across, usual);
    }
    let mut total: f32 = columns.iter().sum();
    let asked = wide * table.share.clamp(0., 1.);
    if total > wide + 0.5 || asked > 1. {
        let wide = if asked > 1. { asked } else { wide };
        let by = wide / total;
        for column in &mut columns {
            *column *= by;
        }
        total = wide;
    }
    let x0 = match table.align {
        Align::Centre => (wide - total) / 2.,
        Align::Right => wide - total,
        _ => table.indent.clamp(-36., (wide - total).max(0.)),
    };
    let mut starts = Vec::with_capacity(columns.len() + 1);
    let mut x = x0;
    for column in &columns {
        starts.push(x);
        x += column;
    }
    starts.push(x);
    starts
}

/// The width and height a picture is drawn at in a room: its own, or
/// smaller where it does not fit.
fn fitted(picture: &Picture, wide: f32, tall: f32) -> (f32, f32) {
    let (own_wide, own_tall) = (picture.wide.max(1.), picture.tall.max(1.));
    let by = (wide.max(12.) / own_wide)
        .min(tall.max(12.) / own_tall)
        .min(1.);
    (own_wide * by, own_tall * by)
}

/// Lays a document out into its pages in one go. `None` when it is told
/// to stop.
#[cfg(test)]
pub fn lay_out(paper: &Paper, measure: &mut dyn Measure, stop: &AtomicBool) -> Option<Laid> {
    let mut paper = paper.clone();
    let mut engine = Engine::new(measure, stop);
    engine.take(&mut paper, true);
    engine.go(usize::MAX);
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    Some(Laid {
        cut: engine.cut || engine.full,
        pages: engine.pages,
        looks: engine.looks,
        pictures: paper.pictures,
    })
}

/// How many pages are laid out before they are handed over, where more
/// than that are asked for: the window has them a few at a time.
const BATCH: usize = 16;

#[derive(Default)]
struct Fed {
    /// How many pages the window asks for.
    wanted: usize,
    /// How many it was given.
    given: usize,
    // What it has not taken yet.
    pages: Vec<Page>,
    remade: Vec<(usize, Vec<Mark>)>,
    looks: Option<Vec<Look>>,
    pictures: Option<Vec<PictureFile>>,
    said: Option<usize>,
    /// The pages are all there, and whether they are the whole document.
    whole: Option<bool>,
    /// There are no pages and will be none, and why where that is known.
    failed: Option<Option<&'static str>>,
    news: bool,
}

/// What the window that shows a document and the thread that lays it out
/// tell each other: one how far it wants the pages, the other the pages.
#[derive(Default)]
pub struct Feed {
    fed: Mutex<Fed>,
    told: Condvar,
    /// Nobody looks at the document any more.
    pub stop: AtomicBool,
}

/// What the start of a document came to.
pub enum First {
    Pages,
    /// There is nothing in it to lay out.
    Nothing,
    Failed(&'static str),
    Stopped,
}

/// What a window gains of a document since it last asked.
pub struct News {
    pub pages: Vec<Page>,
    /// The heads and feet of earlier pages that changed, by page.
    pub remade: Vec<(usize, Vec<Mark>)>,
    pub looks: Option<Vec<Look>>,
    pub pictures: Option<Vec<PictureFile>>,
    pub said: Option<usize>,
    pub whole: Option<bool>,
}

impl Feed {
    fn fed(&self) -> MutexGuard<'_, Fed> {
        self.fed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // The side of the window.

    /// Waits for the first pages, for as long as `stop` allows.
    pub fn first(&self, pages: usize, stop: &AtomicBool) -> First {
        self.want(pages);
        let mut fed = self.fed();
        loop {
            if let Some(failed) = fed.failed {
                return failed.map_or(First::Nothing, First::Failed);
            }
            if fed.given > 0 {
                return First::Pages;
            }
            if stop.load(Ordering::Relaxed) {
                drop(fed);
                self.leave();
                return First::Stopped;
            }
            fed = self
                .told
                .wait_timeout(fed, Duration::from_millis(40))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Asks for the pages up to one. It never asks for fewer than before.
    pub fn want(&self, pages: usize) {
        let mut fed = self.fed();
        if pages > fed.wanted {
            fed.wanted = pages;
            self.told.notify_all();
        }
    }

    pub fn take(&self) -> Option<News> {
        let mut fed = self.fed();
        if !std::mem::take(&mut fed.news) {
            return None;
        }
        Some(News {
            pages: std::mem::take(&mut fed.pages),
            remade: std::mem::take(&mut fed.remade),
            looks: fed.looks.take(),
            pictures: fed.pictures.take(),
            said: fed.said,
            whole: fed.whole,
        })
    }

    /// Lets the document go: its thread ends at the next thing it does.
    pub fn leave(&self) {
        let _fed = self.fed();
        self.stop.store(true, Ordering::Relaxed);
        self.told.notify_all();
    }

    // The side of the thread.

    /// Waits until more pages are asked for than were given. `None` when
    /// the window let go.
    fn wait(&self, done: usize) -> Option<usize> {
        let mut fed = self.fed();
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return None;
            }
            if fed.wanted > done {
                return Some(fed.wanted);
            }
            fed = self.told.wait(fed).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn give(
        &self,
        handed: Handed,
        pictures: Option<Vec<PictureFile>>,
        said: Option<usize>,
        whole: Option<bool>,
    ) {
        let mut fed = self.fed();
        fed.given += handed.pages.len();
        fed.pages.extend(handed.pages);
        fed.remade.extend(handed.remade);
        if handed.looks.is_some() {
            fed.looks = handed.looks;
        }
        if pictures.is_some() {
            fed.pictures = pictures;
        }
        fed.said = said;
        fed.whole = whole;
        fed.news = true;
        self.told.notify_all();
    }

    /// Says there are no pages, and why where that is known.
    pub fn fail(&self, reason: Option<&'static str>) {
        let mut fed = self.fed();
        if fed.given == 0 && fed.failed.is_none() {
            fed.failed = Some(reason);
        }
        self.told.notify_all();
    }

    /// Says nothing more will come, whatever state that leaves: called
    /// when the thread ends, so that no window waits for one that is gone.
    pub fn end(&self) {
        let mut fed = self.fed();
        if fed.given == 0 {
            fed.failed.get_or_insert(None);
        } else if fed.whole.is_none() {
            fed.whole = Some(false);
            fed.news = true;
        }
        self.told.notify_all();
    }
}

/// The hold a window has on a document being laid out. Dropping it lets
/// the document go.
pub struct Asked(pub Arc<Feed>);

impl Drop for Asked {
    fn drop(&mut self) {
        self.0.leave();
    }
}

/// The layout of a document as far as the window asks through `feed`, and
/// no further. Whoever reads the document gives it what was read with
/// `put`, a block or so at a time, and that call only comes back when the
/// layout needs more of the document to go on: until the window asks for
/// more pages it waits there, so the reader is never more than the few
/// blocks ahead that the layout has to see. `end` says the document is
/// over.
pub struct Layout<'a> {
    engine: Engine<'a>,
    feed: &'a Feed,
    /// There was a block.
    any: bool,
    /// How many pictures there are and how wide they are drawn, as the
    /// window was last told.
    pictures: (usize, f32),
}

impl<'a> Layout<'a> {
    pub fn new(measure: &'a mut dyn Measure, feed: &'a Feed) -> Self {
        Layout {
            engine: Engine::new(measure, &feed.stop),
            feed,
            any: false,
            pictures: (0, 0.),
        }
    }

    /// Takes the blocks a paper has gained, and lays out until more are
    /// needed. False when no more are: the pages are full, or the window
    /// let go.
    pub fn put(&mut self, paper: &mut Paper) -> bool {
        self.work(paper, false);
        !self.engine.finished && !self.feed.stop.load(Ordering::Relaxed)
    }

    /// Takes what is left of a document, and lays it out to its end as
    /// the window asks for it.
    pub fn end(&mut self, paper: &mut Paper) {
        self.work(paper, true);
    }

    fn work(&mut self, paper: &mut Paper, ended: bool) {
        if self.engine.finished {
            return;
        }
        self.any |= !paper.blocks.is_empty();
        self.engine.take(paper, ended);
        loop {
            // Pages go to the window a few at a time, however many it
            // asked for: it has the first of them while the rest are
            // laid out.
            let given = self.engine.turned.len() - self.engine.pages.len();
            let Some(wanted) = self.feed.wait(given) else {
                return;
            };
            if self.engine.go(wanted.min(given + BATCH)) || self.feed.stop.load(Ordering::Relaxed) {
                return;
            }
            let finished = self.engine.finished;
            if finished && !self.any {
                self.feed.fail(None);
                return;
            }
            let now = (
                paper.pictures.len(),
                paper.pictures.iter().map(|file| file.share).sum::<f32>(),
            );
            let changed = std::mem::replace(&mut self.pictures, now) != now;
            let whole = finished.then_some(!(self.engine.cut || self.engine.full));
            self.feed.give(
                self.engine.hand(),
                changed.then(|| paper.pictures.clone()),
                self.engine.said,
                whole,
            );
            if finished {
                return;
            }
        }
    }
}

struct Held {
    picture: Arc<RenderImage>,
    bytes: usize,
    /// The draw that last asked for it.
    seen: u64,
}

/// A document on show: the pages of it that are laid out so far, and the
/// pictures of the ones in view and near it.
pub struct Sheets {
    pub pages: Vec<Arc<Page>>,
    /// The looks the words of the pages are in, with the families this
    /// machine has.
    pub looks: Arc<[Look]>,
    pub files: Arc<[PictureFile]>,
    asked: Asked,
    /// How many pages were asked for.
    asked_for: usize,
    /// The pages are all there, and whether they are the whole document.
    pub whole: Option<bool>,
    /// How many pages the file says it has, while that can be believed.
    pub said: Option<usize>,
    /// How far the view was asked to go beyond the pages there were, in
    /// pixels: it goes there as they come.
    pub owed: f32,
    /// Something is waiting for the pages that were asked for.
    pub watching: bool,
    held: HashMap<usize, Held>,
    /// The pictures the pages that were painted asked for. The pages say so
    /// as they are painted, which is after this was last looked at.
    pub wanted: Rc<RefCell<Vec<usize>>>,
    /// The pictures that could not be decoded, which are not tried again.
    blank: HashSet<usize>,
    draw: u64,
    /// One is being decoded.
    pub loading: bool,
    /// The width the heights of the list were worked out for.
    laid_for: f32,
}

impl Sheets {
    /// The pages of a document that has its first ones.
    pub fn new(asked: Asked) -> Self {
        let mut sheets = Sheets {
            pages: Vec::new(),
            looks: Arc::from([]),
            files: Arc::from([]),
            asked_for: 0,
            asked,
            whole: None,
            said: None,
            owed: 0.,
            watching: false,
            held: HashMap::new(),
            wanted: Rc::default(),
            blank: HashSet::new(),
            draw: 0,
            loading: false,
            laid_for: 0.,
        };
        sheets.gain();
        sheets.asked_for = sheets.pages.len();
        sheets
    }

    /// Takes what was laid out since it last did. Says how many pages
    /// that added, or nothing when no news came.
    pub fn gain(&mut self) -> Option<usize> {
        let news = self.asked.0.take()?;
        let added = news.pages.len();
        self.pages.extend(news.pages.into_iter().map(Arc::new));
        for (page, margin) in news.remade {
            if let Some(page) = self.pages.get_mut(page) {
                Arc::make_mut(page).margin = margin;
            }
        }
        if let Some(looks) = news.looks {
            self.looks = looks.into();
        }
        if let Some(files) = news.pictures {
            self.files = files.into();
        }
        self.said = news.said;
        self.whole = news.whole;
        Some(added)
    }

    /// Asks for the pages up to one, where they are not all there.
    pub fn want(&mut self, pages: usize) {
        if self.whole.is_none() && pages > self.asked_for {
            self.asked_for = pages;
            self.asked.0.want(pages);
        }
    }

    /// Notes that the view was sent so far beyond the pages there are, in
    /// pixels, or that it turned back. It goes there as they come.
    pub fn owe(&mut self, more: f32) {
        if self.whole.is_some() || more < 0. {
            self.owed = 0.;
        } else {
            self.owed += more;
        }
    }

    /// Pages were asked for that have not come.
    pub fn waiting(&self) -> bool {
        self.whole.is_none() && self.pages.len() < self.asked_for
    }

    /// Before a draw. Says whether the room is another than the list was
    /// laid out for.
    pub fn begin(&mut self, wide: f32) -> bool {
        self.draw += 1;
        for index in self.wanted.borrow_mut().drain(..) {
            if let Some(held) = self.held.get_mut(&index) {
                held.seen = self.draw;
            }
        }
        std::mem::replace(&mut self.laid_for, wide) != wide
    }

    pub fn picture(&self, index: usize) -> Option<Arc<RenderImage>> {
        self.held.get(&index).map(|held| held.picture.clone())
    }

    /// The picture to decode next: the first the pages asked for that is
    /// neither held nor known to be undrawable.
    pub fn next(&self) -> Option<usize> {
        self.wanted
            .borrow()
            .iter()
            .copied()
            .find(|index| !self.held.contains_key(index) && !self.blank.contains(index))
    }

    /// Takes a picture that was decoded, or notes that it could not be.
    /// Gives back the ones let go to make room.
    pub fn take(
        &mut self,
        index: usize,
        picture: Option<Arc<RenderImage>>,
    ) -> Vec<Arc<RenderImage>> {
        let Some(picture) = picture else {
            self.blank.insert(index);
            return Vec::new();
        };
        let bytes = picture.as_bytes(0).map_or(0, <[u8]>::len);
        let held = Held {
            picture,
            bytes,
            seen: self.draw,
        };
        let mut dropped: Vec<_> = self
            .held
            .insert(index, held)
            .map(|old| old.picture)
            .into_iter()
            .collect();
        let wanted = self.wanted.borrow();
        let mut total: usize = self.held.values().map(|held| held.bytes).sum();
        while total > PICTURES_BYTES {
            let oldest = self
                .held
                .iter()
                .filter(|(index, _)| !wanted.contains(index))
                .min_by_key(|(_, held)| held.seen)
                .map(|(index, _)| *index);
            let Some(gone) = oldest.and_then(|index| self.held.remove(&index)) else {
                break;
            };
            total -= gone.bytes;
            dropped.push(gone.picture);
        }
        dropped
    }

    /// Every picture it holds, for the window to let go of.
    pub fn pictures(self) -> Vec<Arc<RenderImage>> {
        self.held.into_values().map(|held| held.picture).collect()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Letters half as wide as they are tall, in any family.
    pub struct Even;

    impl Measure for Even {
        fn family(&mut self, family: &str, _: Kind) -> Arc<str> {
            Arc::from(family)
        }

        fn tall(&mut self, _: &Face) -> [f32; 3] {
            [0.8, 0.2, 0.]
        }

        fn wide(&mut self, _: &Face, text: &str) -> f32 {
            text.chars().count() as f32 * 0.5
        }
    }

    fn look(size: f32) -> Look {
        Look {
            size,
            ..Look::default()
        }
    }

    fn text(words: &str, size: f32) -> Paragraph {
        Paragraph {
            items: vec![Item::Text(words.into(), look(size))],
            mark: look(size),
            widows: false,
            ..Paragraph::default()
        }
    }

    /// A paper 200 wide and 140 tall with 20 around: text 160 by 100.
    fn small(blocks: Vec<Block>) -> Paper {
        Paper {
            sections: vec![Section {
                size: (200., 140.),
                margins: [20.; 4],
                head_at: 5.,
                foot_at: 5.,
                ..Section::default()
            }],
            blocks,
            tab: 36.,
            ..Paper::default()
        }
    }

    fn laid(paper: &Paper) -> Laid {
        lay_out(paper, &mut Even, &AtomicBool::new(false)).unwrap()
    }

    fn texts(page: &Page) -> Vec<(f32, f32, &str)> {
        page.drawn()
            .filter_map(|mark| match mark {
                Mark::Text { x, y, text, .. } => Some((*x, *y, &**text)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn words_wrap_where_the_line_ends_and_stand_on_its_baseline() {
        // Letters of 10 are 5 wide: 32 to a line of 160.
        let paper = small(vec![Block::Paragraph(text(
            "aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii",
            10.,
        ))]);
        let laid = laid(&paper);
        assert_eq!(laid.pages.len(), 1);
        assert_eq!(
            texts(&laid.pages[0]),
            vec![
                (20., 28., "aaaa bbbb cccc dddd eeee ffff"),
                (20., 38., "gggg hhhh iiii")
            ]
        );
    }

    #[test]
    fn a_line_mixes_sizes_on_one_baseline() {
        let mut paragraph = text("small ", 10.);
        paragraph.items.push(Item::Text("BIG".into(), look(30.)));
        paragraph.items.push(Item::Text(" end".into(), look(10.)));
        let laid = laid(&small(vec![Block::Paragraph(paragraph)]));
        // The line is as tall as its largest letters, and all stand on the
        // baseline those give: 24 below the top.
        assert_eq!(
            texts(&laid.pages[0]),
            vec![(20., 44., "small "), (50., 44., "BIG"), (95., 44., " end")]
        );
    }

    #[test]
    fn lines_are_set_left_right_centred_and_spread() {
        let set = |align: Align| {
            let paragraph = Paragraph {
                align,
                ..text("aaaa bbbb cccc dddd eeee ffff gggg hhhh", 10.)
            };
            let laid = laid(&small(vec![Block::Paragraph(paragraph)]));
            texts(&laid.pages[0])
                .into_iter()
                .map(|(x, _, text)| (x, text.to_string()))
                .collect::<Vec<_>>()
        };
        // The first line is 29 letters, 145 wide, in a room of 160.
        assert_eq!(set(Align::Right)[0].0, 35.);
        assert_eq!(set(Align::Centre)[0].0, 27.5);
        let spread = set(Align::Both);
        // Six words with five gaps share the 15 left over: 3 each. The
        // last line is not spread.
        assert_eq!(spread[0], (20., "aaaa".to_string()));
        assert_eq!(spread[1], (48., "bbbb".to_string()));
        assert_eq!(spread[5], (160., "ffff".to_string()));
        assert_eq!(spread[6], (20., "gggg hhhh".to_string()));
    }

    #[test]
    fn indents_hang_and_tabs_go_to_their_stops() {
        let mut paragraph = text("1.", 10.);
        paragraph.items.push(Item::Tab(look(10.)));
        paragraph.items.push(Item::Text(
            "aaaa bbbb cccc dddd eeee ffff gggg".into(),
            look(10.),
        ));
        paragraph.left = 30.;
        paragraph.first = -20.;
        let laid = laid(&small(vec![Block::Paragraph(paragraph)]));
        // The number hangs at 10, the text starts at the indent, and so
        // does the second line.
        assert_eq!(
            texts(&laid.pages[0]),
            vec![
                (30., 28., "1."),
                (50., 28., "aaaa bbbb cccc dddd eeee"),
                (50., 38., "ffff gggg")
            ]
        );

        let mut paragraph = text("Chapter", 10.);
        paragraph.items.push(Item::Tab(look(10.)));
        paragraph.items.push(Item::Text("12".into(), look(10.)));
        paragraph.tabs = vec![Tab {
            at: 160.,
            stop: Stop::Right,
            leader: Some('.'),
        }];
        let laid = self::laid(&small(vec![Block::Paragraph(paragraph)]));
        let found = texts(&laid.pages[0]);
        assert_eq!(found[0], (20., 28., "Chapter"));
        // The number ends at the stop, and dots fill the room before it.
        assert_eq!(found[2], (170., 28., "12"));
        assert!(found[1].2.chars().all(|dot| dot == '.') && found[1].2.len() > 10);
        assert!(found[1].0 > 55. && found[1].0 + found[1].2.len() as f32 * 5. <= 170.);
    }

    #[test]
    fn a_full_page_goes_on_to_the_next_and_a_break_starts_one() {
        // Lines of 10 in a room of 100: ten to a page.
        let lines = |count: usize| {
            let mut paragraph = text("", 10.);
            paragraph.items.clear();
            for line in 0..count {
                if line > 0 {
                    paragraph.items.push(Item::Line);
                }
                paragraph
                    .items
                    .push(Item::Text(format!("line{line}"), look(10.)));
            }
            paragraph
        };
        let laid = laid(&small(vec![Block::Paragraph(lines(23))]));
        assert_eq!(laid.pages.len(), 3);
        let counts: Vec<usize> = laid.pages.iter().map(|page| texts(page).len()).collect();
        assert_eq!(counts, [10, 10, 3]);
        // No line stands across the end of a page.
        for page in &laid.pages {
            assert!(texts(page).iter().all(|(_, y, _)| *y > 20. && *y <= 120.));
        }

        let mut second = text("second", 10.);
        second.page_before = true;
        let mut cut = text("before", 10.);
        cut.items.push(Item::Page);
        cut.items.push(Item::Text("after".into(), look(10.)));
        let laid = self::laid(&small(vec![
            Block::Paragraph(text("first", 10.)),
            Block::Paragraph(second),
            Block::Paragraph(cut),
        ]));
        let words: Vec<String> = laid.pages.iter().map(Page::words).collect();
        assert_eq!(words, ["first", "second before", "after"]);
    }

    #[test]
    fn no_line_is_left_alone_and_a_heading_stays_with_its_text() {
        let lines = |count: usize, widows: bool| {
            let mut paragraph = text("", 10.);
            paragraph.items.clear();
            paragraph.widows = widows;
            for line in 0..count {
                if line > 0 {
                    paragraph.items.push(Item::Line);
                }
                paragraph.items.push(Item::Text("x".into(), look(10.)));
            }
            paragraph
        };
        let pages = |blocks: Vec<Block>| -> Vec<usize> {
            laid(&small(blocks))
                .pages
                .iter()
                .map(|page| texts(page).len())
                .collect()
        };
        // Nine lines, then four: one would fit, and two are kept together
        // on each side instead.
        let split = pages(vec![
            Block::Paragraph(lines(9, false)),
            Block::Paragraph(lines(4, true)),
        ]);
        assert_eq!(split, [9, 4]);
        let split = pages(vec![
            Block::Paragraph(lines(7, false)),
            Block::Paragraph(lines(4, true)),
        ]);
        assert_eq!(split, [9, 2]);
        // A heading at the foot of a page goes with what it heads.
        let mut heading = lines(1, false);
        heading.with_next = true;
        let split = pages(vec![
            Block::Paragraph(lines(9, false)),
            Block::Paragraph(heading),
            Block::Paragraph(lines(3, true)),
        ]);
        assert_eq!(split, [9, 4]);
    }

    #[test]
    fn room_around_paragraphs_adds_up_and_the_top_of_a_page_takes_it_away() {
        let mut first = text("one", 10.);
        first.after = 6.;
        let mut second = text("two", 10.);
        second.before = 4.;
        second.leading = Leading::Times(2.);
        let mut third = text("three", 10.);
        third.leading = Leading::Exactly(30.);
        let laid = laid(&small(vec![
            Block::Paragraph(first),
            Block::Paragraph(second),
            Block::Paragraph(third),
        ]));
        // 28, then the room after the first and before the second, and a
        // line twice as tall with its text at its foot, as is the text of
        // the line of 30.
        assert_eq!(
            texts(&laid.pages[0]),
            vec![(20., 28., "one"), (20., 58., "two"), (20., 88., "three")]
        );
    }

    fn cell(words: &str) -> Cell {
        Cell {
            blocks: vec![Block::Paragraph(text(words, 10.))],
            insets: [2., 1., 2., 1.],
            ..Cell::default()
        }
    }

    #[test]
    fn a_table_has_its_columns_its_merged_cells_and_its_lines() {
        let edge = Some(Edge {
            colour: BLACK,
            width: 1.,
            space: 0.,
        });
        let mut wide = cell("both");
        wide.span = 2;
        wide.fill = Some(0xFF00_00FF);
        wide.edges = [edge; 4];
        let mut tall = cell("aaaa bbbb cccc");
        tall.joined = Joined::Starts;
        let mut under = cell("");
        under.blocks.clear();
        under.joined = Joined::GoesOn;
        let table = Table {
            share: 0.,
            columns: vec![40., 60.],
            rows: vec![
                Row {
                    cells: vec![wide],
                    ..Row::default()
                },
                Row {
                    cells: vec![tall, cell("right")],
                    ..Row::default()
                },
                Row {
                    cells: vec![under, cell("low")],
                    ..Row::default()
                },
            ],
            indent: 10.,
            align: Align::Left,
            goes_on: false,
        };
        let laid = laid(&small(vec![Block::Table(table)]));
        let page = &laid.pages[0];
        // The merged cell is 100 wide from the indent, 12 tall, filled.
        assert_eq!(
            page.marks[0],
            Mark::Fill {
                x: 30.,
                y: 20.,
                w: 100.,
                h: 12.,
                colour: 0xFF00_00FF
            }
        );
        // The text of the cell that goes on below is cut to its column of
        // 36 and flows from the second row into the third.
        assert_eq!(
            texts(page),
            vec![
                (32., 29., "both"),
                (32., 41., "aaaa"),
                (72., 41., "right"),
                (32., 53., "bbbb"),
                (32., 63., "cccc"),
                (72., 53., "low"),
            ]
        );
        // Four lines around the first cell.
        let lines = page
            .marks
            .iter()
            .filter(|mark| matches!(mark, Mark::Fill { colour, .. } if *colour == BLACK))
            .count();
        assert_eq!(lines, 4);
    }

    #[test]
    fn a_row_too_tall_for_what_is_left_goes_on_from_a_line_of_its_own() {
        let mut long = cell("");
        long.blocks = (0..8)
            .map(|line| Block::Paragraph(text(&format!("l{line}"), 10.)))
            .collect();
        let table = Table {
            columns: vec![80., 80.],
            rows: vec![Row {
                cells: vec![long, cell("side")],
                ..Row::default()
            }],
            ..Table::default()
        };
        let mut filler = text("", 10.);
        filler.items = vec![
            Item::Text("f".into(), look(10.)),
            Item::Line,
            Item::Text("f".into(), look(10.)),
            Item::Line,
            Item::Text("f".into(), look(10.)),
            Item::Line,
            Item::Text("f".into(), look(10.)),
            Item::Line,
            Item::Text("f".into(), look(10.)),
        ];
        let laid = laid(&small(vec![Block::Paragraph(filler), Block::Table(table)]));
        assert_eq!(laid.pages.len(), 2);
        // Five lines of filler leave room for four lines of the row and
        // its insets: the other four go on at the top of the next page.
        assert_eq!(laid.pages[0].words(), "f f f f f l0 l1 l2 l3 side");
        assert_eq!(laid.pages[1].words(), "l4 l5 l6 l7");
        assert_eq!(texts(&laid.pages[1])[0].1, 29.);
    }

    #[test]
    fn notes_go_to_the_foot_of_their_page_and_heads_count_the_pages() {
        let mut noted = text("text", 10.);
        noted.items.push(Item::Note(0));
        let number = Paragraph {
            items: vec![
                Item::PageNumber(look(10.)),
                Item::Text(" of ".into(), look(10.)),
                Item::PageCount(look(10.)),
            ],
            mark: look(10.),
            ..Paragraph::default()
        };
        let mut second = text("next", 10.);
        second.page_before = true;
        let mut paper = small(vec![Block::Paragraph(noted), Block::Paragraph(second)]);
        paper.notes = vec![vec![Block::Paragraph(text("the note", 10.))]];
        paper.sections[0].foot = vec![Block::Paragraph(number)];
        let laid = laid(&paper);
        assert_eq!(laid.pages.len(), 2);
        // The foot is drawn first: it stands 5 above the end of the paper.
        let first = texts(&laid.pages[0]);
        assert_eq!(first[0], (20., 133., "1 of 2"));
        assert_eq!(first[1], (20., 28., "text"));
        // The note ends where the text of the page does, at 120.
        assert_eq!(first[2], (20., 118., "the note"));
        assert_eq!(texts(&laid.pages[1])[0].2, "2 of 2");
    }

    #[test]
    fn another_section_has_its_own_paper() {
        let mut paper = small(vec![
            Block::Paragraph(text("upright", 10.)),
            Block::Section(1),
            Block::Paragraph(text("lying", 10.)),
        ]);
        paper.sections.push(Section {
            size: (300., 140.),
            margins: [30.; 4],
            ..paper.sections[0].clone()
        });
        let laid = laid(&paper);
        let sizes: Vec<(f32, f32)> = laid.pages.iter().map(|page| page.size).collect();
        assert_eq!(sizes, [(200., 140.), (300., 140.)]);
        assert_eq!(texts(&laid.pages[1]), vec![(30., 38., "lying")]);
    }

    #[test]
    fn small_capitals_marks_and_what_is_raised_are_drawn_as_such() {
        let mut paragraph = text("", 10.);
        paragraph.items = vec![
            Item::Text(
                "Ab ".into(),
                Look {
                    caps: Caps::Small,
                    underline: true,
                    ..look(10.)
                },
            ),
            Item::Text(
                "2".into(),
                Look {
                    raise: Raise::Above,
                    highlight: Some(0xFFFF_00FF),
                    ..look(10.)
                },
            ),
        ];
        let laid = laid(&small(vec![Block::Paragraph(paragraph)]));
        let page = &laid.pages[0];
        let found: Vec<(f32, f32, f32, &str)> = page
            .marks
            .iter()
            .filter_map(|mark| match mark {
                Mark::Text {
                    x, y, size, text, ..
                } => Some((*x, *y, *size, &**text)),
                _ => None,
            })
            .collect();
        assert_eq!(found[0], (20., 28., 10., "A"));
        assert_eq!(found[1], (25., 28., 8., "B "));
        let (x, y, size, text) = found[2];
        assert_eq!((x, text), (34., "2"));
        assert!((y - 24.7).abs() < 0.01 && (size - 6.5).abs() < 0.01);
        // The mark behind the raised figure comes first, and the line
        // under the first word last.
        assert!(matches!(
            page.marks[0],
            Mark::Fill {
                colour: 0xFFFF_00FF,
                ..
            }
        ));
        assert!(matches!(
            page.marks.last(),
            Some(Mark::Fill { colour: BLACK, .. })
        ));
    }

    #[test]
    fn a_family_this_machine_lacks_has_one_stand_in_for_it() {
        let has = |family: &str| matches!(family, "Arial" | "Times New Roman" | "Consolas");
        assert_eq!(&*stand_in("Arial", Kind::Unknown, &has), "Arial");
        assert_eq!(&*stand_in("Liberation Sans", Kind::Unknown, &has), "Arial");
        assert_eq!(
            &*stand_in("'Liberation Serif'", Kind::Unknown, &has),
            "Times New Roman"
        );
        assert_eq!(&*stand_in("Fira Code", Kind::Unknown, &has), "Consolas");
        assert_eq!(&*stand_in("Bookerly", Kind::Serif, &has), "Times New Roman");
        assert_eq!(&*stand_in("Nobody Sans", Kind::Unknown, &has), "Arial");
        assert_eq!(&*stand_in("", Kind::Unknown, &|_| false), "Segoe UI");
    }

    #[test]
    fn a_long_document_is_cut_and_says_so() {
        let mut paragraph = text("", 10.);
        paragraph.items.clear();
        for _ in 0..(MOST_PAGES * 10 + 50) {
            paragraph.items.push(Item::Text("x".into(), look(10.)));
            paragraph.items.push(Item::Line);
        }
        let laid = laid(&small(vec![Block::Paragraph(paragraph)]));
        assert_eq!(laid.pages.len(), MOST_PAGES);
        assert!(laid.cut);
        let stopped = lay_out(
            &small(vec![Block::Paragraph(text("x", 10.))]),
            &mut Even,
            &AtomicBool::new(true),
        );
        assert!(stopped.is_none());
    }

    /// The pages of a paper whose blocks come one at a time and whose
    /// pages are asked for one at a time, as a window has them: with the
    /// heads and feet that were made again put where they belong.
    fn stepped(paper: &Paper) -> Vec<Page> {
        let stop = AtomicBool::new(false);
        let mut even = Even;
        let mut engine = Engine::new(&mut even, &stop);
        let mut rest: VecDeque<Block> = paper.blocks.iter().cloned().collect();
        let mut paper = Paper {
            blocks: Vec::new(),
            ..paper.clone()
        };
        let mut pages: Vec<Page> = Vec::new();
        let mut wanted = 1;
        while !engine.finished {
            while engine.go(wanted) {
                paper.blocks.extend(rest.pop_front());
                engine.take(&mut paper, rest.is_empty());
            }
            let handed = engine.hand();
            pages.extend(handed.pages);
            for (page, margin) in handed.remade {
                pages[page].margin = margin;
            }
            wanted += 1;
        }
        pages
    }

    fn count_at_the_foot(paper: &mut Paper) {
        let count = Paragraph {
            items: vec![
                Item::PageNumber(look(10.)),
                Item::Text(" of ".into(), look(10.)),
                Item::PageCount(look(10.)),
            ],
            mark: look(10.),
            ..Paragraph::default()
        };
        paper.sections[0].foot = vec![Block::Paragraph(count)];
    }

    fn rows(from: usize, to: usize) -> Vec<Row> {
        (from..to)
            .map(|row| Row {
                cells: vec![cell(&format!("r{row}")), cell("b")],
                head: row == 0,
                ..Row::default()
            })
            .collect()
    }

    /// Everything that looks ahead or back: paragraphs that stay with the
    /// next, a list drawn tight, notes, a table in stretches, another
    /// section, and feet that count the pages.
    fn mixed() -> Paper {
        let mut blocks = Vec::new();
        for number in 0..60 {
            let mut paragraph = text(&format!("p{number} aaaa bbbb cccc dddd eeee"), 10.);
            paragraph.before = 4.;
            paragraph.after = 3.;
            paragraph.widows = number % 3 == 0;
            paragraph.with_next = number % 7 < 3;
            paragraph.whole = number % 11 == 0;
            paragraph.tight = number % 5 < 2;
            if number % 9 == 4 {
                paragraph.items.push(Item::Note(number / 9));
            }
            blocks.push(Block::Paragraph(paragraph));
            if number == 20 {
                for stretch in 0..5 {
                    blocks.push(Block::Table(Table {
                        columns: vec![60., 60.],
                        rows: rows(stretch * 5, stretch * 5 + 5),
                        goes_on: stretch > 0,
                        ..Table::default()
                    }));
                }
            }
            if number == 40 {
                blocks.push(Block::Section(1));
            }
        }
        let mut paper = small(blocks);
        paper.notes = (0..7)
            .map(|note| vec![Block::Paragraph(text(&format!("note {note}"), 8.))])
            .collect();
        count_at_the_foot(&mut paper);
        paper.sections.push(Section {
            size: (260., 160.),
            ..paper.sections[0].clone()
        });
        paper
    }

    #[test]
    fn a_document_laid_out_a_page_at_a_time_has_the_pages_of_one_go() {
        let paper = mixed();
        let whole = laid(&paper).pages;
        assert!(whole.len() > 12);
        let last = texts(&whole[whole.len() - 1]);
        assert_eq!(
            last[0].2,
            format!("{} of {}", whole.len(), whole.len()).as_str()
        );
        assert_eq!(stepped(&paper), whole);
        // And with a count from the file that is too low, and one that is
        // too high: both give way to the real one.
        for said in [3, 500] {
            let said = Paper {
                said: Some(said),
                ..paper.clone()
            };
            assert_eq!(stepped(&said), whole);
        }
    }

    #[test]
    fn a_table_handed_over_in_stretches_is_the_table_in_one() {
        let one = Table {
            columns: vec![60., 60.],
            rows: rows(0, 30),
            ..Table::default()
        };
        let stretches = (0..6)
            .map(|stretch| {
                Block::Table(Table {
                    columns: vec![60., 60.],
                    rows: rows(stretch * 5, stretch * 5 + 5),
                    goes_on: stretch > 0,
                    ..Table::default()
                })
            })
            .collect();
        let whole = laid(&small(vec![Block::Table(one)])).pages;
        assert!(whole.len() > 3);
        // The head comes again on each page.
        assert!(whole[2].words().starts_with("r0 b "));
        assert_eq!(laid(&small(stretches)).pages, whole);
    }

    #[test]
    fn the_count_of_the_file_stands_in_until_the_pages_are_counted() {
        let mut paper = a_page_each(5);
        paper.said = Some(3);
        let stop = AtomicBool::new(false);
        let mut even = Even;
        let mut engine = Engine::new(&mut even, &stop);
        engine.take(&mut paper, true);
        let foot = |page: &Page| texts(page)[0].2.trim_end().to_string();

        assert!(!engine.go(2));
        let first = engine.hand();
        assert_eq!(first.pages.len(), 2);
        assert_eq!(foot(&first.pages[0]), "1 of 3");
        assert!(first.remade.is_empty());

        // A fourth page: the file was wrong, and no page says how many
        // there are until they are counted, those handed over neither.
        assert!(!engine.go(4));
        let next = engine.hand();
        assert_eq!(foot(&next.pages[0]), "3 of");
        assert_eq!(foot(&next.pages[1]), "4 of");
        let remade: Vec<usize> = next.remade.iter().map(|(page, _)| *page).collect();
        assert_eq!(remade, [0, 1]);

        assert!(!engine.go(6));
        assert!(engine.finished);
        let last = engine.hand();
        assert_eq!(foot(&last.pages[0]), "5 of 5");
        let remade: Vec<usize> = last.remade.iter().map(|(page, _)| *page).collect();
        assert_eq!(remade, [0, 1, 2, 3]);
        let Mark::Text { text, .. } = &last.remade[3].1[0] else {
            panic!()
        };
        assert_eq!(&**text, "4 of 5");
    }

    /// Waits for news of a document, which a thread is laying out.
    fn news(feed: &Feed) -> News {
        for _ in 0..5000 {
            if let Some(news) = feed.take() {
                return news;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("no pages came");
    }

    fn a_page_each(pages: usize) -> Paper {
        let mut paper = small(
            (0..pages)
                .map(|number| {
                    let mut paragraph = text(&format!("p{number}"), 10.);
                    paragraph.page_before = true;
                    Block::Paragraph(paragraph)
                })
                .collect(),
        );
        count_at_the_foot(&mut paper);
        paper
    }

    /// Hands a paper to its layout a block at a time, as a reader does.
    fn read(paper: Paper, feed: &Feed) {
        let mut even = Even;
        let mut layout = Layout::new(&mut even, feed);
        let mut rest: VecDeque<Block> = paper.blocks.iter().cloned().collect();
        let mut paper = Paper {
            blocks: Vec::new(),
            ..paper
        };
        while let Some(block) = rest.pop_front() {
            paper.blocks.push(block);
            if !layout.put(&mut paper) {
                return;
            }
        }
        layout.end(&mut paper);
    }

    #[test]
    fn pages_come_as_far_as_they_are_asked_for_and_stop_when_let_go() {
        let feed = Feed::default();
        let never = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                read(a_page_each(40), &feed);
                feed.end();
            });
            assert!(matches!(feed.first(3, &never), First::Pages));
            let first = news(&feed);
            assert_eq!((first.pages.len(), first.whole), (3, None));
            // No further than asked.
            std::thread::sleep(Duration::from_millis(30));
            assert!(feed.take().is_none());
            feed.want(5);
            let next = news(&feed);
            assert_eq!((next.pages.len(), next.whole), (2, None));
            assert_eq!(next.pages[1].words(), "5 of p4");
            // Let go in the middle: the thread ends, which the scope
            // waits for, and says the pages are not the whole document.
            feed.leave();
        });
        assert_eq!(feed.take().map(|news| news.whole), Some(Some(false)));
    }

    #[test]
    fn pages_asked_for_far_ahead_come_a_few_at_a_time() {
        let feed = Feed::default();
        feed.want(1000);
        let mut even = Even;
        let mut layout = Layout::new(&mut even, &feed);
        let whole = a_page_each(60);
        let mut paper = Paper {
            blocks: Vec::new(),
            ..whole.clone()
        };
        let mut came = Vec::new();
        for block in whole.blocks {
            paper.blocks.push(block);
            assert!(layout.put(&mut paper));
            came.extend(feed.take().map(|news| news.pages.len()));
        }
        layout.end(&mut paper);
        came.extend(feed.take().map(|news| news.pages.len()));
        assert_eq!(came, [16, 16, 16, 12]);
    }

    #[test]
    fn a_document_that_ends_before_what_was_asked_says_it_is_whole() {
        let feed = Feed::default();
        let never = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                read(a_page_each(4), &feed);
                feed.end();
            });
            assert!(matches!(feed.first(100, &never), First::Pages));
        });
        let all = feed.take().unwrap();
        assert_eq!((all.pages.len(), all.whole), (4, Some(true)));
        assert_eq!(all.pages[0].words(), "1 of 4 p0");

        // Nothing in it, a reader that fails, and a wait that is given up.
        let empty = Feed::default();
        empty.want(8);
        read(Paper::default(), &empty);
        assert!(matches!(empty.first(8, &never), First::Nothing));
        let broken = Feed::default();
        broken.fail(Some("broken"));
        assert!(matches!(broken.first(8, &never), First::Failed("broken")));
        let slow = Feed::default();
        assert!(matches!(
            slow.first(8, &AtomicBool::new(true)),
            First::Stopped
        ));
        assert!(slow.stop.load(Ordering::Relaxed));
    }
}
