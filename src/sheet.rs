//! A workbook as its sheets: what each cell holds and how it looks, how
//! wide the columns and how tall the rows are, which cells are one, and
//! what is frozen. `xlsx` and `ods` read a file into this, and `view_sheet`
//! draws it. Without GPUI but for the pictures of the sheet on show, which
//! are kept here as the window draws them.
//!
//! A workbook is not read whole. A thread of its own reads the rows the
//! view asks for and a little more, and puts them into the workbook the
//! window draws from, so that the first rows of a file of any length are
//! there at once and the rest comes as the view nears it.
//!
//! Columns and rows count from nought. Lengths are in pixels of a screen
//! at 96 to the inch, as a sheet at 100 % has them, and a place along a
//! sheet is an `f64`: a million rows is further than an `f32` can tell one
//! pixel from the next. A colour is `0xRRGGBBAA`.

use std::{
    cell::Cell as Held,
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    },
    time::Duration,
};

use gpui::{RenderImage, ScrollHandle};
use zip::{CompressionMethod, ZipArchive};

use crate::{numfmt::Format, slides::PictureFile};

/// The most cells kept of one workbook at a time. Past them the rows
/// furthest from the view are let go of, and read again when the view
/// comes back to them.
pub const MOST_CELLS: usize = 2_000_000;
pub const MOST_SHEETS: usize = 200;
/// The most merged cells of a sheet that are looked at.
pub const MOST_MERGED: usize = 20_000;
/// The most letters kept of one cell.
pub const MOST_CELL_LETTERS: usize = 4_000;
/// The most pictures drawn on one sheet.
pub const MOST_PICTURES: usize = 200;
/// As far as a sheet goes.
pub const COLUMNS: u32 = 16_384;
pub const ROWS: u32 = 1_048_576;
/// The most of one part of a file that is gone through.
pub const MOST_PART: u64 = 2 << 30;

/// The font of a part of a text that names none: the one of its cell.
pub const OF_THE_CELL: u32 = u32::MAX;

pub const WHITE: u32 = 0xFFFF_FFFF;
pub const BLACK: u32 = 0x0000_00FF;
/// The lines between the cells, where the sheet shows them.
pub const GRID: u32 = 0xD4D4_D4FF;

/// The colours a file names by number, as `0xRRGGBB`.
pub const INDEXED: [u32; 64] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x000000,
    0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000,
    0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC,
    0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF,
    0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF,
    0xFF99CC, 0xCC99FF, 0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600,
    0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399,
    0x333333,
];

/// A colour made lighter or darker the way a sheet does it: a tint above
/// nought goes that share of the way to white, and one below it keeps that
/// share less of the light.
pub fn tinted(colour: u32, tint: f32) -> u32 {
    if tint == 0. || !tint.is_finite() {
        return colour;
    }
    let tint = tint.clamp(-1., 1.);
    let [red, green, blue, alpha] = colour.to_be_bytes();
    let [red, green, blue] = [red, green, blue].map(|part| f32::from(part) / 255.);
    let most = red.max(green).max(blue);
    let least = red.min(green).min(blue);
    let light = (most + least) / 2.;
    let spread = most - least;
    let (hue, saturation) = if spread == 0. {
        (0., 0.)
    } else {
        let saturation = if light > 0.5 {
            spread / (2. - most - least)
        } else {
            spread / (most + least)
        };
        let hue = if most == red {
            (green - blue) / spread + if green < blue { 6. } else { 0. }
        } else if most == green {
            (blue - red) / spread + 2.
        } else {
            (red - green) / spread + 4.
        };
        (hue / 6., saturation)
    };
    let light = if tint < 0. {
        light * (1. + tint)
    } else {
        light * (1. - tint) + tint
    };
    let upper = if light < 0.5 {
        light * (1. + saturation)
    } else {
        light + saturation - light * saturation
    };
    let lower = 2. * light - upper;
    let part = |turn: f32| {
        let turn = turn.rem_euclid(1.);
        let value = if turn < 1. / 6. {
            lower + (upper - lower) * 6. * turn
        } else if turn < 0.5 {
            upper
        } else if turn < 2. / 3. {
            lower + (upper - lower) * (2. / 3. - turn) * 6.
        } else {
            lower
        };
        (value.clamp(0., 1.) * 255.).round() as u8
    };
    u32::from_be_bytes([part(hue + 1. / 3.), part(hue), part(hue - 1. / 3.), alpha])
}

/// One colour over another, as much of it as `share` says.
pub fn mixed(over: u32, under: u32, share: f32) -> u32 {
    let (over, under) = (over.to_be_bytes(), under.to_be_bytes());
    let part = |at: usize| {
        (f32::from(over[at]) * share + f32::from(under[at]) * (1. - share)).round() as u8
    };
    u32::from_be_bytes([part(0), part(1), part(2), 0xff])
}

/// The letters of a column: A, B, … Z, AA.
pub fn letters(column: u32) -> String {
    let mut number = column + 1;
    let mut letters = Vec::new();
    while number > 0 {
        number -= 1;
        letters.push(b'A' + (number % 26) as u8);
        number /= 26;
    }
    letters.reverse();
    String::from_utf8(letters).unwrap_or_default()
}

/// The column and the row a cell says it is at, from nought: "BC12" is
/// (54, 11).
pub fn place(reference: &str) -> Option<(u32, u32)> {
    let reference = reference.trim().trim_start_matches('$');
    let digits = reference
        .find(|letter: char| letter.is_ascii_digit())
        .filter(|digits| *digits > 0)?;
    let column =
        reference[..digits]
            .trim_end_matches('$')
            .bytes()
            .try_fold(0u32, |column, letter| {
                letter
                    .is_ascii_alphabetic()
                    .then(|| column * 26 + u32::from(letter.to_ascii_uppercase() - b'A') + 1)
                    .filter(|column| *column <= COLUMNS)
            })?;
    let row: u32 = reference[digits..].parse().ok()?;
    (column >= 1 && (1..=ROWS).contains(&row)).then(|| (column - 1, row - 1))
}

/// The cells a range such as "B2:D5" takes in: its first column and row,
/// then its last.
pub fn range(reference: &str) -> Option<[u32; 4]> {
    let (first, last) = reference.split_once(':').unwrap_or((reference, reference));
    let ((left, top), (right, bottom)) = (place(first)?, place(last)?);
    Some([
        left.min(right),
        top.min(bottom),
        left.max(right),
        top.max(bottom),
    ])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    /// The family as this machine has it. `None` is the one of the window.
    pub family: Option<Arc<str>>,
    /// In points.
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub struck: bool,
    pub colour: u32,
}

impl Default for Font {
    fn default() -> Self {
        Font {
            family: Some(Arc::from("Calibri")),
            size: 11.,
            bold: false,
            italic: false,
            underline: false,
            struck: false,
            colour: BLACK,
        }
    }
}

/// The line at one side of a cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Line {
    #[default]
    None,
    Hair,
    Thin,
    Medium,
    Thick,
    Double,
    Dotted,
    Dashed,
    MediumDashed,
}

impl Line {
    /// How thick it is drawn, in pixels of a sheet at 100 %.
    pub fn weight(self) -> f32 {
        match self {
            Line::None => 0.,
            Line::Hair | Line::Thin | Line::Dotted | Line::Dashed => 1.,
            Line::Medium | Line::MediumDashed => 2.,
            Line::Thick | Line::Double => 3.,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edge {
    pub line: Line,
    pub colour: u32,
}

/// Where what a cell says stands between its sides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Across {
    /// Text at the left, numbers at the right, and the rest in the middle.
    #[default]
    General,
    Left,
    Centre,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Down {
    Top,
    Middle,
    #[default]
    Bottom,
}

pub const LEFT: usize = 0;
pub const TOP: usize = 1;
pub const RIGHT: usize = 2;
pub const BOTTOM: usize = 3;

/// How a cell looks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    /// Places in the lists of the workbook.
    pub font: u32,
    pub format: u32,
    pub fill: Option<u32>,
    /// Left, top, right, bottom.
    pub edges: [Edge; 4],
    pub across: Across,
    pub down: Down,
    pub indent: u8,
    pub wraps: bool,
    pub shrinks: bool,
}

impl Style {
    /// Whether a cell of this style shows something while it holds nothing.
    pub fn shows_when_empty(&self) -> bool {
        self.fill.is_some() || self.edges.iter().any(|edge| edge.line != Line::None)
    }
}

/// A text with parts in fonts of their own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub text: Box<str>,
    /// Where each part starts, and its font in the list of the workbook.
    /// What is before the first has the font of the cell.
    pub runs: Box<[(u32, u32)]>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Nothing: the cell is there for its look.
    Blank,
    Number(f64),
    /// A text many cells may have, by its place in the list of the workbook.
    Shared(u32),
    Text(Box<str>),
    /// A number as the file says it is shown.
    Figure(Box<str>),
    Bool(bool),
    Error(Box<str>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub column: u32,
    pub style: u32,
    pub value: Value,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub index: u32,
    /// The style of its cells that are not written.
    pub style: Option<u32>,
    /// By column.
    pub cells: Vec<Cell>,
}

impl Row {
    pub fn cell(&self, column: u32) -> Option<&Cell> {
        self.cells
            .binary_search_by_key(&column, |cell| cell.column)
            .ok()
            .map(|at| &self.cells[at])
    }
}

/// A stretch of columns or rows of one size that is not the usual.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stretch {
    first: u32,
    last: u32,
    size: f32,
    /// Where the first of them starts.
    start: f64,
}

/// The widths of the columns of a sheet, or the heights of its rows: the
/// usual one, and the ones that differ. A hidden one has no size.
#[derive(Clone, Debug, PartialEq)]
pub struct Axis {
    usual: f32,
    odd: Vec<Stretch>,
}

impl Axis {
    pub fn new(usual: f32) -> Axis {
        Axis {
            usual: if usual.is_finite() {
                usual.clamp(1., 2000.)
            } else {
                20.
            },
            odd: Vec::new(),
        }
    }

    /// Gives the ones from `first` to `last` a size. They mostly come in
    /// order, which costs nothing. One that comes late takes the place of
    /// what was said of it before.
    pub fn set(&mut self, first: u32, last: u32, size: f32) {
        let size = if size.is_finite() {
            size.clamp(0., 4000.)
        } else {
            self.usual
        };
        if last < first {
            return;
        }
        let mut start = f64::from(first) * f64::from(self.usual);
        if let Some(before) = self.odd.last_mut() {
            if first <= before.last {
                return self.set_again(first, last, size);
            }
            if size == self.usual {
                return;
            }
            if before.last + 1 == first && before.size == size {
                before.last = last;
                return;
            }
            start = before.start
                + f64::from(before.last - before.first + 1) * f64::from(before.size)
                + f64::from(first - before.last - 1) * f64::from(self.usual);
        }
        if size == self.usual {
            return;
        }
        self.odd.push(Stretch {
            first,
            last,
            size,
            start,
        });
    }

    fn set_again(&mut self, first: u32, last: u32, size: f32) {
        // The stretches that have one of these in them.
        let from = self.odd.partition_point(|stretch| stretch.last < first);
        let to = self.odd.partition_point(|stretch| stretch.first <= last);
        let same = match &self.odd[from..to] {
            [] => size == self.usual,
            [one] => one.first <= first && last <= one.last && one.size == size,
            _ => false,
        };
        if same {
            return;
        }
        let mut put = Vec::with_capacity(3);
        let piece = |first, last, size| Stretch {
            first,
            last,
            size,
            start: 0.,
        };
        if let Some(before) = self.odd[from..to].first()
            && before.first < first
        {
            put.push(piece(before.first, first - 1, before.size));
        }
        if size != self.usual {
            put.push(piece(first, last, size));
        }
        if let Some(after) = self.odd[from..to].last()
            && after.last > last
        {
            put.push(piece(last + 1, after.last, after.size));
        }
        self.odd.splice(from..to, put);
        // Everything from there on starts somewhere else now.
        let usual = f64::from(self.usual);
        for at in from..self.odd.len() {
            let start = match at.checked_sub(1).map(|before| self.odd[before]) {
                Some(before) => {
                    before.start
                        + f64::from(before.last - before.first + 1) * f64::from(before.size)
                        + f64::from(self.odd[at].first - before.last - 1) * usual
                }
                None => f64::from(self.odd[at].first) * usual,
            };
            self.odd[at].start = start;
        }
    }

    /// The stretch that holds this one, or the last before it.
    fn before(&self, index: u32) -> Option<&Stretch> {
        let after = self.odd.partition_point(|stretch| stretch.first <= index);
        after.checked_sub(1).map(|at| &self.odd[at])
    }

    pub fn size(&self, index: u32) -> f32 {
        match self.before(index) {
            Some(stretch) if index <= stretch.last => stretch.size,
            _ => self.usual,
        }
    }

    /// Where this one starts.
    pub fn start(&self, index: u32) -> f64 {
        match self.before(index) {
            Some(stretch) if index <= stretch.last => {
                stretch.start + f64::from(index - stretch.first) * f64::from(stretch.size)
            }
            Some(stretch) => {
                stretch.start
                    + f64::from(stretch.last - stretch.first + 1) * f64::from(stretch.size)
                    + f64::from(index - stretch.last - 1) * f64::from(self.usual)
            }
            None => f64::from(index) * f64::from(self.usual),
        }
    }

    /// The one that is at this place: the last that starts at or before it.
    pub fn at(&self, place: f64) -> u32 {
        let place = place.max(0.);
        let after = self.odd.partition_point(|stretch| stretch.start <= place);
        let usual = f64::from(self.usual);
        let (from, start) = match after.checked_sub(1).map(|at| &self.odd[at]) {
            Some(stretch) => {
                let count = f64::from(stretch.last - stretch.first + 1);
                let end = stretch.start + count * f64::from(stretch.size);
                if place < end {
                    let into = ((place - stretch.start) / f64::from(stretch.size)).floor();
                    return stretch.first + (into as u32).min(stretch.last - stretch.first);
                }
                (stretch.last + 1, end)
            }
            None => (0, 0.),
        };
        let further = ((place - start) / usual)
            .floor()
            .min(f64::from(u32::MAX / 2)) as u32;
        let found = from.saturating_add(further);
        // No further than the next stretch, whatever the rounding says.
        match self.odd.get(after) {
            Some(next) => found.min(next.first.saturating_sub(1)),
            None => found,
        }
    }
}

/// Stretches of rows by their numbers, each from its first row to the one
/// after its last, in order and apart: the rows of a sheet that are read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spans(Vec<(u32, u32)>);

impl Spans {
    pub fn add(&mut self, first: u32, end: u32) {
        if first >= end {
            return;
        }
        let from = self.0.partition_point(|span| span.1 < first);
        let to = self.0.partition_point(|span| span.0 <= end);
        let whole = match &self.0[from..to] {
            [] => (first, end),
            [before, .., after] => (first.min(before.0), end.max(after.1)),
            [one] => (first.min(one.0), end.max(one.1)),
        };
        self.0.splice(from..to, [whole]);
    }

    pub fn remove(&mut self, first: u32, end: u32) {
        if first >= end {
            return;
        }
        let from = self.0.partition_point(|span| span.1 <= first);
        let to = self.0.partition_point(|span| span.0 < end);
        if from >= to {
            return;
        }
        let (before, after) = (self.0[from], self.0[to - 1]);
        let mut left = Vec::with_capacity(2);
        if before.0 < first {
            left.push((before.0, first));
        }
        if after.1 > end {
            left.push((end, after.1));
        }
        self.0.splice(from..to, left);
    }

    pub fn has(&self, row: u32) -> bool {
        let after = self.0.partition_point(|span| span.0 <= row);
        after.checked_sub(1).is_some_and(|at| row < self.0[at].1)
    }

    /// The first rows from `first` to before `end` that are not in.
    pub fn gap(&self, first: u32, end: u32) -> Option<(u32, u32)> {
        let from = self.0.partition_point(|span| span.1 <= first);
        match self.0.get(from) {
            Some(span) if span.0 <= first => {
                let next = self.0.get(from + 1).map_or(u32::MAX, |next| next.0);
                (span.1 < end).then(|| (span.1, end.min(next)))
            }
            Some(span) => (first < end).then(|| (first, end.min(span.0))),
            None => (first < end).then_some((first, end)),
        }
    }

    /// Whether every row is in.
    #[cfg(test)]
    pub fn all(&self) -> bool {
        self.0 == [(0, u32::MAX)]
    }
}

/// A picture laid on a sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    /// Its place in the list of the workbook.
    pub picture: usize,
    pub x: f64,
    pub y: f64,
    pub wide: f32,
    pub tall: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub name: String,
    /// The colour of its tab.
    pub tab: Option<u32>,
    /// Whether the lines between the cells show.
    pub lines: bool,
    pub columns: Axis,
    pub rows: Axis,
    /// The style of the cells of a column that are not written: the first
    /// and the last column it holds for, and its place in the list.
    pub column_styles: Vec<(u32, u32, u32)>,
    /// The rows that hold something, of those that are read, by their
    /// number.
    pub filled: Vec<Row>,
    /// The rows that are read. One of them that is not in `filled` holds
    /// nothing.
    pub known: Spans,
    /// How many cells `filled` keeps.
    cells: usize,
    /// The cells that are one: the first column and row of each, then the
    /// last.
    pub merged: Vec<[u32; 4]>,
    /// How many columns and rows stay in view.
    pub frozen: (u32, u32),
    /// How many columns and rows hold something, as far as is known: what
    /// the file says of it, or what was found reading.
    pub used: (u32, u32),
    pub pictures: Vec<Placed>,
}

impl Sheet {
    pub fn new(name: String, columns: Axis, rows: Axis) -> Sheet {
        Sheet {
            name,
            tab: None,
            lines: true,
            columns,
            rows,
            column_styles: Vec::new(),
            filled: Vec::new(),
            known: Spans::default(),
            cells: 0,
            merged: Vec::new(),
            frozen: (0, 0),
            used: (0, 0),
            pictures: Vec::new(),
        }
    }

    pub fn row(&self, index: u32) -> Option<&Row> {
        self.filled
            .binary_search_by_key(&index, |row| row.index)
            .ok()
            .map(|at| &self.filled[at])
    }

    /// The style of a cell of this column that is not written.
    pub fn column_style(&self, column: u32) -> Option<u32> {
        let after = self
            .column_styles
            .partition_point(|(first, _, _)| *first <= column);
        let (_, last, style) = self.column_styles.get(after.checked_sub(1)?)?;
        (column <= *last).then_some(*style)
    }

    /// What a row costs of the cells a workbook may keep.
    fn cost(row: &Row) -> usize {
        row.cells.len().max(1)
    }

    /// Takes the rows from `first` to before `end` as read: these are the
    /// ones of them that hold something, in order.
    pub fn take(&mut self, rows: Vec<Row>, first: u32, end: u32) {
        let from = self.filled.partition_point(|row| row.index < first);
        let to = self.filled.partition_point(|row| row.index < end);
        self.cells -= self.filled[from..to].iter().map(Self::cost).sum::<usize>();
        self.cells += rows.iter().map(Self::cost).sum::<usize>();
        self.filled.splice(from..to, rows);
        self.known.add(first, end);
    }

    /// Lets go of the rows from `first` to before `end`, which are then to
    /// be read again.
    pub fn forget(&mut self, first: u32, end: u32) {
        let from = self.filled.partition_point(|row| row.index < first);
        let to = self.filled.partition_point(|row| row.index < end);
        self.cells -= self.filled[from..to].iter().map(Self::cost).sum::<usize>();
        self.filled.drain(from..to);
        self.known.remove(first, end);
        if self.filled.capacity() > 2 * self.filled.len() + 1024 {
            self.filled.shrink_to_fit();
        }
    }

    /// Notes that a row which holds something goes as far as this column.
    pub fn reach(used: &mut (u32, u32), row: &Row) {
        if let Some(last) = row
            .cells
            .iter()
            .rev()
            .find(|cell| cell.value != Value::Blank)
        {
            *used = (used.0.max(last.column + 1), used.1.max(row.index + 1));
        }
    }

    /// As far as the merged cells go.
    pub fn merged_to(&self) -> (u32, u32) {
        self.merged.iter().fold((0, 0), |(right, bottom), merge| {
            (right.max(merge[2] + 1), bottom.max(merge[3] + 1))
        })
    }

    /// How wide and how tall the part of the sheet is that the view goes
    /// over: what holds something, its pictures, and a little more.
    pub fn extent(&self) -> (f64, f64) {
        let (mut wide, mut tall) = (
            self.columns.start((self.used.0 + 2).min(COLUMNS)),
            self.rows.start((self.used.1 + 4).min(ROWS)),
        );
        for picture in &self.pictures {
            wide = wide.max(picture.x + f64::from(picture.wide) + 16.);
            tall = tall.max(picture.y + f64::from(picture.tall) + 16.);
        }
        (wide, tall)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Book {
    /// The sheets that are not hidden.
    pub sheets: Vec<Sheet>,
    /// The sheet the file was last on.
    pub on: usize,
    pub styles: Vec<Style>,
    /// The first is the font of a cell that names none.
    pub fonts: Vec<Font>,
    pub formats: Vec<Format>,
    pub texts: Vec<Text>,
    /// The picture files the sheets draw, each of them once.
    pub pictures: Vec<PictureFile>,
    /// Dates count from the start of 1904.
    pub from_1904: bool,
    /// How many sheets there are past the ones taken.
    pub more: usize,
}

impl Book {
    pub fn style(&self, index: u32) -> &Style {
        static PLAIN: std::sync::OnceLock<Style> = std::sync::OnceLock::new();
        self.styles
            .get(index as usize)
            .unwrap_or_else(|| PLAIN.get_or_init(Style::default))
    }

    pub fn font(&self, index: u32) -> &Font {
        static PLAIN: std::sync::OnceLock<Font> = std::sync::OnceLock::new();
        self.fonts
            .get(index as usize)
            .or(self.fonts.first())
            .unwrap_or_else(|| PLAIN.get_or_init(Font::default))
    }

    pub fn format(&self, index: u32) -> &Format {
        static PLAIN: std::sync::OnceLock<Format> = std::sync::OnceLock::new();
        self.formats
            .get(index as usize)
            .unwrap_or_else(|| PLAIN.get_or_init(Format::default))
    }

    /// The place of a style in the list, which it joins when it is new.
    pub fn style_like(&mut self, style: Style, known: &mut HashMap<String, u32>) -> u32 {
        let key = format!("{style:?}");
        *known.entry(key).or_insert_with(|| {
            self.styles.push(style);
            self.styles.len() as u32 - 1
        })
    }

    pub fn font_like(&mut self, font: Font) -> u32 {
        match self.fonts.iter().position(|known| *known == font) {
            Some(at) => at as u32,
            None => {
                self.fonts.push(font);
                self.fonts.len() as u32 - 1
            }
        }
    }
}

/// A text no longer than a cell is kept.
pub fn kept(text: &str) -> &str {
    match text.char_indices().nth(MOST_CELL_LETTERS) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

/// A part of a file handed over a piece at a time, each piece ending where
/// an element closes, so that a sheet of any length is gone through
/// without holding all of it. Whoever reads the pieces keeps what is open
/// from one to the next. The first pieces are short, so that the first rows
/// of a sheet are there soon.
pub struct Pieces<R> {
    part: R,
    held: Vec<u8>,
    /// How much of what is held was handed over, and goes at the next.
    given: usize,
    read: u64,
    step: usize,
    ended: bool,
}

impl<R: Read> Pieces<R> {
    const FIRST: usize = 64 << 10;
    const STEP: usize = 1 << 20;
    /// What is held with no element closing in it before it is handed
    /// over as it is.
    const MOST_HELD: usize = 64 << 20;

    pub fn new(part: R) -> Self {
        Pieces {
            part,
            held: Vec::new(),
            given: 0,
            read: 0,
            step: Self::FIRST,
            ended: false,
        }
    }

    /// The next piece. `None` at the end of the part, and past the most of
    /// one that is gone through.
    pub fn next(&mut self) -> Option<&str> {
        self.held.drain(..self.given);
        self.given = 0;
        while !self.ended && !self.cut() {
            let before = self.held.len();
            self.held.resize(before + self.step, 0);
            let mut got = 0;
            // A full step at a time, however the reader hands its bytes out.
            while got < self.step {
                match self.part.read(&mut self.held[before + got..]) {
                    Ok(0) | Err(_) => {
                        self.ended = true;
                        break;
                    }
                    Ok(count) => got += count,
                }
            }
            self.held.truncate(before + got);
            let first = self.read == 0;
            self.read += got as u64;
            self.step = (self.step * 2).min(Self::STEP);
            if self.read > MOST_PART {
                self.ended = true;
                self.held.clear();
            }
            if first
                && (self.held.starts_with(&[0xff, 0xfe]) || self.held.starts_with(&[0xfe, 0xff]))
            {
                // Two bytes a letter, which hardly any file is written in:
                // all of it at once.
                let _ = (&mut self.part).take(64 << 20).read_to_end(&mut self.held);
                self.held = crate::markup::text_of(&self.held).into_bytes();
                self.ended = true;
            }
        }
        if self.given == 0 {
            // The end of the part: what is left of it.
            self.given = self.held.len();
        }
        if self.given == 0 {
            return None;
        }
        if std::str::from_utf8(&self.held[..self.given]).is_err() {
            let mended = String::from_utf8_lossy(&self.held[..self.given]).into_owned();
            self.held.splice(..self.given, mended.bytes());
            self.given = mended.len();
        }
        std::str::from_utf8(&self.held[..self.given]).ok()
    }

    /// Finds the end of the last tag that closes an element in what was
    /// read since the last piece. A `<` stands nowhere else, so what is cut
    /// there is cut between two tokens.
    fn cut(&mut self) -> bool {
        let mut upto = self.held.len();
        while let Some(open) = self.held[..upto].windows(2).rposition(|pair| pair == b"</") {
            if let Some(close) = self.held[open..].iter().position(|byte| *byte == b'>') {
                self.given = open + close + 1;
                return true;
            }
            upto = open;
        }
        if self.held.len() > Self::MOST_HELD {
            self.given = self.held.len();
        }
        self.given > 0
    }

    /// Has the next piece start at this place of the last one, for a
    /// reader that wants what is from there on read another way.
    pub fn back_to(&mut self, at: usize) {
        self.given = self.given.min(at);
    }
}

/// Where the bytes of a workbook are. A part that is read on its own, at
/// its own pace, opens them for itself.
#[derive(Clone)]
pub enum Origin {
    File(PathBuf),
    #[cfg(test)]
    Held(Arc<[u8]>),
}

pub trait Bytes: Read + Seek + Send {}

impl<T: Read + Seek + Send> Bytes for T {}

/// Where a part of a zip is in its file.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    start: u64,
    packed: u64,
    deflated: bool,
}

/// Where a part of a zip is, when it is packed in a way that is read here.
pub fn spot<R: Read + Seek>(zip: &mut ZipArchive<R>, name: &str) -> Option<Spot> {
    let entry = zip.by_name(name).ok()?;
    let deflated = match entry.compression() {
        CompressionMethod::Stored => false,
        CompressionMethod::Deflated => true,
        _ => return None,
    };
    (!entry.encrypted()).then_some(())?;
    Some(Spot {
        start: entry.data_start()?,
        packed: entry.compressed_size(),
        deflated,
    })
}

pub type Part = Box<dyn Read + Send>;

impl Origin {
    pub fn open(&self) -> Option<Box<dyn Bytes>> {
        match self {
            Origin::File(path) => Some(Box::new(BufReader::new(File::open(path).ok()?))),
            #[cfg(test)]
            Origin::Held(bytes) => Some(Box::new(std::io::Cursor::new(bytes.clone()))),
        }
    }

    /// A part of the zip as it is unpacked, from its start.
    pub fn part(&self, spot: Spot) -> Option<Part> {
        let mut bytes = self.open()?;
        bytes.seek(SeekFrom::Start(spot.start)).ok()?;
        let packed = bytes.take(spot.packed);
        Some(if spot.deflated {
            Box::new(flate2::read::DeflateDecoder::new(packed))
        } else {
            Box::new(packed)
        })
    }
}

/// What the view shows of a workbook, which is what is read of it first:
/// a sheet, and its first and its last row in view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ask {
    pub sheet: usize,
    pub first: u32,
    pub last: u32,
    /// The view stays at the end of the sheet, wherever that turns out to
    /// be.
    pub end: bool,
}

impl Ask {
    /// The rows that are read for it: the frozen ones, which are always in
    /// view, and those in view with a little before and more after.
    fn wanted(&self, frozen: u32) -> [(u32, u32); 2] {
        let rows = self.last.saturating_sub(self.first).min(2000) + 1;
        [
            (0, frozen.min(1000)),
            (
                self.first.saturating_sub(rows + 50),
                self.last.saturating_add(2 * rows + 100),
            ),
        ]
    }
}

/// What a reader says after a step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// There is more to read of what is asked.
    More,
    /// What is asked is there, and more of the file is looked through
    /// behind it.
    Behind,
    /// Nothing is left to do until something else is asked.
    Rest,
    /// The file holds no sheet.
    Nothing,
}

/// A file read into sheets a little at a time. A step is short, a piece of
/// one part, so that what the view asks next never waits long.
pub trait Source: Send + 'static {
    /// Reads a little more of what is asked, or of the sheet the file was
    /// last on while nothing is.
    fn step(&mut self, ask: Option<Ask>, out: &mut Out) -> Step;
}

/// The workbook the window draws from, as the reader fills it.
pub struct Out {
    book: Arc<Mutex<Book>>,
    stamp: Arc<AtomicU64>,
}

fn locked(book: &Mutex<Book>) -> MutexGuard<'_, Book> {
    book.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Out {
    fn changed(&self) {
        self.stamp.fetch_add(1, Ordering::Relaxed);
    }

    /// Hands over what is new in the lists of the reader's own workbook:
    /// its texts, which it then lets go of, and the end of the others.
    pub fn lists(&mut self, own: &mut Book) {
        let mut book = locked(&self.book);
        let book = &mut *book;
        fn tail<T: Clone>(into: &mut Vec<T>, from: &[T]) {
            if into.len() < from.len() {
                into.extend_from_slice(&from[into.len()..]);
            }
        }
        tail(&mut book.styles, &own.styles);
        tail(&mut book.fonts, &own.fonts);
        tail(&mut book.formats, &own.formats);
        book.texts.append(&mut own.texts);
        if book.pictures != own.pictures {
            book.pictures.clone_from(&own.pictures);
        }
        (book.on, book.more, book.from_1904) = (own.on, own.more, own.from_1904);
        self.changed();
    }

    /// Says how a sheet looks apart from its rows. A sheet comes after the
    /// ones before it.
    pub fn sheet(&mut self, at: usize, mut look: Sheet) {
        let mut book = locked(&self.book);
        match book.sheets.get_mut(at) {
            Some(sheet) => {
                std::mem::swap(&mut look.filled, &mut sheet.filled);
                std::mem::swap(&mut look.known, &mut sheet.known);
                look.cells = sheet.cells;
                *sheet = look;
            }
            None => book.sheets.push(look),
        }
        self.changed();
    }

    /// Hands over the rows of a sheet from `first` to before `end`.
    pub fn rows(&mut self, at: usize, rows: Vec<Row>, first: u32, end: u32) {
        if let Some(sheet) = locked(&self.book).sheets.get_mut(at) {
            sheet.take(rows, first, end);
        }
        self.changed();
    }

    /// The first rows that are asked for and not read.
    pub fn missing(&self, ask: Ask) -> Option<(u32, u32)> {
        let book = locked(&self.book);
        let Some(sheet) = book.sheets.get(ask.sheet) else {
            return Some((0, 1));
        };
        ask.wanted(sheet.frozen.1)
            .into_iter()
            .find_map(|(first, end)| sheet.known.gap(first, end))
    }

    /// Lets go of rows far from what is asked while more cells are kept
    /// than a workbook may: first those of the other sheets, then those of
    /// this one that are furthest from the view.
    fn trim(&mut self, ask: Ask, most: usize) {
        let mut book = locked(&self.book);
        let kept: usize = book.sheets.iter().map(|sheet| sheet.cells).sum();
        if kept <= most {
            return;
        }
        // A little more than is over, so that not every piece read lets go
        // of one.
        let mut over = kept - most + most / 8;
        for (at, sheet) in book.sheets.iter_mut().enumerate() {
            if at != ask.sheet && over > 0 && sheet.cells > 0 {
                over = over.saturating_sub(sheet.cells);
                sheet.forget(0, u32::MAX);
            }
        }
        let Some(sheet) = book.sheets.get_mut(ask.sheet).filter(|_| over > 0) else {
            return self.changed();
        };
        let [head, near] = ask.wanted(sheet.frozen.1);
        let at = |row: u32| sheet.filled.partition_point(|held| held.index < row);
        let (first, before, after) = (at(head.1), at(near.0), at(near.1));
        let (mut from, mut to) = (first, sheet.filled.len());
        while over > 0 {
            let front = (from < before).then(|| near.0 - sheet.filled[from].index);
            let back = (to > after.max(from)).then(|| sheet.filled[to - 1].index - near.1);
            let row = match (front, back) {
                (None, None) => break,
                (Some(front), Some(back)) if back >= front => {
                    to -= 1;
                    to
                }
                (None, Some(_)) => {
                    to -= 1;
                    to
                }
                (Some(_), _) => {
                    from += 1;
                    from - 1
                }
            };
            over = over.saturating_sub(Sheet::cost(&sheet.filled[row]));
        }
        if to < sheet.filled.len() {
            let row = sheet.filled[to].index;
            sheet.forget(row, u32::MAX);
        }
        if from > first {
            let row = sheet.filled[from - 1].index;
            sheet.forget(head.1, row + 1);
        }
        self.changed();
    }
}

/// A workbook that is being read: what is read of it so far, and the way
/// to ask for more. The reader stops when this is let go of.
pub struct Feed {
    book: Arc<Mutex<Book>>,
    asks: Sender<Ask>,
    stamp: Arc<AtomicU64>,
    /// How many times it was asked, and how many of those the reader had
    /// heard when it last had nothing left to do.
    sent: AtomicU64,
    rested: Arc<AtomicU64>,
}

impl Feed {
    /// Starts reading on a thread of its own, and comes back when the
    /// first rows of the sheet the file was last on are there. `None` for a
    /// file with no sheet, and when told to stop before that.
    pub fn start(source: impl Source, stop: &AtomicBool) -> Option<Feed> {
        let book = Arc::new(Mutex::new(Book::default()));
        let stamp = Arc::new(AtomicU64::new(0));
        let rested = Arc::new(AtomicU64::new(u64::MAX));
        let (asks, asked) = mpsc::channel();
        let (ready, shown) = mpsc::channel();
        let out = Out {
            book: book.clone(),
            stamp: stamp.clone(),
        };
        let resting = rested.clone();
        std::thread::Builder::new()
            .name("sheets".into())
            .spawn(move || read(source, out, &asked, &ready, &resting))
            .ok()?;
        let feed = Feed {
            book,
            asks,
            stamp,
            sent: AtomicU64::new(0),
            rested,
        };
        loop {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            match shown.recv_timeout(Duration::from_millis(20)) {
                Ok(true) => return Some(feed),
                Ok(false) | Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    pub fn book(&self) -> MutexGuard<'_, Book> {
        locked(&self.book)
    }

    pub fn shared(&self) -> Arc<Mutex<Book>> {
        self.book.clone()
    }

    pub fn ask(&self, ask: Ask) {
        self.sent.fetch_add(1, Ordering::Relaxed);
        let _ = self.asks.send(ask);
    }

    /// A number that is another one whenever more was read.
    pub fn stamp(&self) -> u64 {
        self.stamp.load(Ordering::Relaxed)
    }

    /// Whether the reader is at work, or about to be.
    pub fn busy(&self) -> bool {
        self.sent.load(Ordering::Relaxed) != self.rested.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
impl Feed {
    /// Waits for the reader to have nothing left to do.
    pub fn settle(&self) {
        while self.busy() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn rows(&self, sheet: usize, first: u32, last: u32) {
        self.ask(Ask {
            sheet,
            first,
            last,
            end: false,
        });
        self.settle();
    }

    /// The workbook once the first rows of each of its sheets were asked
    /// for.
    pub fn whole(&self) -> Book {
        self.settle();
        let mut asked = 0;
        while asked < self.book().sheets.len() {
            self.rows(asked, 0, 200);
            asked += 1;
        }
        self.book().clone()
    }
}

/// The life of the thread that reads a workbook: a step at a time of what
/// was last asked, until nobody holds the other end.
fn read(
    mut source: impl Source,
    mut out: Out,
    asked: &Receiver<Ask>,
    ready: &Sender<bool>,
    rested: &AtomicU64,
) {
    let mut ask = None;
    let mut heard = 0;
    let mut shown = false;
    loop {
        loop {
            match asked.try_recv() {
                Ok(next) => (ask, heard) = (Some(next), heard + 1),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        let step = source.step(ask, &mut out);
        if let Some(ask) = ask {
            out.trim(ask, MOST_CELLS);
        }
        match step {
            Step::Nothing => {
                let _ = ready.send(false);
                return;
            }
            Step::More => {}
            Step::Behind | Step::Rest => {
                if !std::mem::replace(&mut shown, true) {
                    let _ = ready.send(true);
                }
            }
        }
        if step == Step::Rest {
            rested.store(heard, Ordering::Relaxed);
            match asked.recv() {
                Ok(next) => (ask, heard) = (Some(next), heard + 1),
                Err(_) => return,
            }
        }
    }
}

/// How one sheet of a workbook on show is looked at.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    /// How far it is scrolled across and down, in its own pixels. Further
    /// down than the sheet goes is its end, wherever that turns out to be.
    pub scrolled: (f64, f64),
    /// The row at the top of what scrolls and how far into it the view
    /// starts, which is where the view stays when rows above it turn out
    /// to be of another height.
    pub top: Option<(u32, f64)>,
}

/// A workbook on show: which of its sheets, how far each is scrolled, and
/// the pictures of the one in view.
pub struct Show {
    pub feed: Feed,
    /// The sheet on show.
    pub on: usize,
    places: Vec<Place>,
    /// The bar the pointer holds, across or down, and where along its thumb.
    pub held: Option<(bool, f32)>,
    /// Where the row of tabs is scrolled to.
    pub tabs: ScrollHandle,
    pictures: HashMap<usize, Arc<RenderImage>>,
    /// The pictures that could not be decoded, which are not tried again.
    blank: HashSet<usize>,
    /// One is being decoded.
    pub loading: bool,
    /// What the reader was last asked for.
    asked: Held<Option<Ask>>,
    /// What was read when the window last looked.
    pub seen: u64,
}

impl Show {
    pub fn new(feed: Feed) -> Self {
        let on = {
            let book = feed.book();
            book.on.min(book.sheets.len().saturating_sub(1))
        };
        Show {
            feed,
            on,
            places: Vec::new(),
            held: None,
            tabs: ScrollHandle::new(),
            pictures: HashMap::new(),
            blank: HashSet::new(),
            loading: false,
            asked: Held::new(None),
            seen: 0,
        }
    }

    /// How the sheet on show is looked at.
    pub fn place(&self) -> Place {
        self.places.get(self.on).copied().unwrap_or_default()
    }

    pub fn place_mut(&mut self) -> &mut Place {
        if self.places.len() <= self.on {
            self.places.resize(self.on + 1, Place::default());
        }
        &mut self.places[self.on]
    }

    /// Asks the reader for these rows of the sheet on show, when they are
    /// not what it was last asked for.
    pub fn ask(&self, first: u32, last: u32) {
        let ask = Ask {
            sheet: self.on,
            first,
            last,
            end: self.place().scrolled.1 == f64::MAX,
        };
        if self.asked.replace(Some(ask)) != Some(ask) {
            self.feed.ask(ask);
        }
    }

    pub fn picture(&self, index: usize) -> Option<Arc<RenderImage>> {
        self.pictures.get(&index).cloned()
    }

    /// The picture to decode next: the first of the sheet on show that is
    /// neither held nor known to be undrawable.
    pub fn next(&self) -> Option<(usize, PictureFile)> {
        let book = self.feed.book();
        book.sheets
            .get(self.on)?
            .pictures
            .iter()
            .map(|placed| placed.picture)
            .find(|index| !self.pictures.contains_key(index) && !self.blank.contains(index))
            .and_then(|index| Some((index, book.pictures.get(index)?.clone())))
    }

    /// Takes a picture that was decoded, or notes that it could not be.
    pub fn take(&mut self, index: usize, picture: Option<Arc<RenderImage>>) {
        match picture {
            Some(picture) => {
                self.pictures.insert(index, picture);
            }
            None => {
                self.blank.insert(index);
            }
        }
    }

    /// Goes to another sheet, and gives back the pictures of the one that
    /// was on show, for the window to let go of.
    pub fn turn_to(&mut self, sheet: usize) -> Vec<Arc<RenderImage>> {
        if sheet == self.on || sheet >= self.feed.book().sheets.len() {
            return Vec::new();
        }
        self.on = sheet;
        self.held = None;
        self.pictures.drain().map(|(_, picture)| picture).collect()
    }

    /// Every picture it holds, for the window to let go of.
    pub fn pictures(self) -> Vec<Arc<RenderImage>> {
        self.pictures.into_values().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tint_goes_towards_white_or_keeps_less_light() {
        assert_eq!(tinted(0x4472_C4FF, 0.), 0x4472_C4FF);
        // The accents of a theme at 40 % and 80 % lighter, and 25 % darker,
        // each within a step or two of what Excel makes of them: it counts
        // in whole steps of its own.
        for (colour, tint, wanted) in [
            (0x4472_C4FF, 0.3999, 0x8EA9_DBFF_u32),
            (0x4472_C4FF, 0.7999, 0xD9E1_F2FF),
            (0x4472_C4FF, -0.2499, 0x3054_96FF),
            (0xED7D_31FF, 0.5999, 0xF8CB_ADFF),
            (0xFFFF_FFFF, -0.1499, 0xD9D9_D9FF),
            (0x0000_00FF, 0.5, 0x8080_80FF),
        ] {
            let made = tinted(colour, tint).to_be_bytes();
            let near = made
                .iter()
                .zip(wanted.to_be_bytes())
                .all(|(made, wanted)| made.abs_diff(wanted) <= 2);
            assert!(near, "{colour:08X} by {tint} is {made:02X?}");
        }
        assert_eq!(tinted(0x1234_5680, 1.), 0xFFFF_FF80);
        assert_eq!(mixed(0x0000_00FF, 0xFFFF_FFFF, 0.25), 0xBFBF_BFFF);
    }

    #[test]
    fn columns_are_lettered_and_cells_found() {
        assert_eq!(letters(0), "A");
        assert_eq!(letters(25), "Z");
        assert_eq!(letters(26), "AA");
        assert_eq!(letters(16_383), "XFD");
        assert_eq!(place("A1"), Some((0, 0)));
        assert_eq!(place("bc12"), Some((54, 11)));
        assert_eq!(place("$D$7"), Some((3, 6)));
        assert_eq!(place("12"), None);
        assert_eq!(place("A0"), None);
        assert_eq!(place("XFE1"), None);
        assert_eq!(range("B2:D5"), Some([1, 1, 3, 4]));
        assert_eq!(range("D5:B2"), Some([1, 1, 3, 4]));
        assert_eq!(range("C3"), Some([2, 2, 2, 2]));
    }

    #[test]
    fn an_axis_knows_where_each_one_starts_and_which_is_where() {
        let mut axis = Axis::new(20.);
        axis.set(2, 3, 50.);
        axis.set(4, 4, 50.);
        axis.set(6, 6, 0.);
        // One of the usual size is not kept, and one said again as it was
        // changes nothing.
        axis.set(8, 8, 20.);
        axis.set(100, 100, 30.);
        axis.set(3, 4, 50.);
        axis.set(50, 60, 20.);
        assert_eq!(axis.odd.len(), 3);
        let sizes: Vec<f32> = (0..9).map(|index| axis.size(index)).collect();
        assert_eq!(sizes, [20., 20., 50., 50., 50., 20., 0., 20., 20.]);
        let starts: Vec<f64> = (0..9).map(|index| axis.start(index)).collect();
        assert_eq!(starts, [0., 20., 40., 90., 140., 190., 210., 210., 230.]);
        assert_eq!(axis.start(100), 210. + 93. * 20.);
        assert_eq!(axis.start(101), 210. + 93. * 20. + 30.);
        for (place, index) in [
            (0., 0),
            (19.9, 0),
            (20., 1),
            (40., 2),
            (89., 2),
            (90., 3),
            (189., 4),
            (190., 5),
            // A hidden one is never the one at a place.
            (210., 7),
            (229., 7),
            (230., 8),
            (2070., 100),
            (2099., 100),
            (2100., 101),
        ] {
            assert_eq!(axis.at(place), index, "at {place}");
        }
        // A million rows on: no pixel is lost on the way.
        let far = Axis::new(20.);
        assert_eq!(far.start(1_048_575), 20_971_500.);
        assert_eq!(far.at(20_971_519.), 1_048_575);
    }

    #[test]
    fn an_axis_takes_what_is_said_late_of_one_that_was_passed() {
        // The same in any order: a reader that goes back finds a height it
        // did not know, among the ones it did.
        let said = [
            (2, 5, 50.),
            (10, 10, 0.),
            (20, 29, 30.),
            (4, 4, 10.),
            (0, 0, 5.),
            (22, 40, 20.),
            (10, 10, 20.),
            (15, 15, 7.),
        ];
        let mut late = Axis::new(20.);
        for (first, last, size) in said {
            late.set(first, last, size);
        }
        let sizes: Vec<f32> = (0..45).map(|index| late.size(index)).collect();
        let mut wanted = vec![20.; 45];
        for (first, last, size) in said {
            wanted[first as usize..=last as usize].fill(size);
        }
        assert_eq!(sizes, wanted);
        let mut start = 0.;
        for (index, size) in wanted.iter().enumerate() {
            assert_eq!(late.start(index as u32), start, "start of {index}");
            if *size > 0. {
                assert_eq!(late.at(start), index as u32, "at {start}");
            }
            start += f64::from(*size);
        }
    }

    #[test]
    fn the_rows_that_are_read_are_kept_as_stretches() {
        let mut rows = Spans::default();
        rows.add(10, 20);
        rows.add(30, 40);
        rows.add(5, 5);
        assert_eq!(rows.0, [(10, 20), (30, 40)]);
        assert!(rows.has(10) && rows.has(19) && !rows.has(20) && !rows.has(9));
        assert_eq!(rows.gap(0, 50), Some((0, 10)));
        assert_eq!(rows.gap(12, 50), Some((20, 30)));
        assert_eq!(rows.gap(12, 18), None);
        assert_eq!(rows.gap(35, 50), Some((40, 50)));
        assert_eq!(rows.gap(25, 28), Some((25, 28)));
        assert_eq!(rows.gap(50, 50), None);
        // One that touches two makes them one.
        rows.add(20, 30);
        assert_eq!(rows.0, [(10, 40)]);
        rows.add(0, 5);
        rows.add(4, 12);
        assert_eq!(rows.0, [(0, 40)]);
        rows.remove(10, 15);
        rows.remove(0, 2);
        rows.remove(38, 90);
        assert_eq!(rows.0, [(2, 10), (15, 38)]);
        rows.remove(5, 20);
        assert_eq!(rows.0, [(2, 5), (20, 38)]);
        assert!(!rows.all());
        rows.add(0, u32::MAX);
        assert!(rows.all());
    }

    fn row(index: u32, cells: &[(u32, Value)]) -> Row {
        Row {
            index,
            style: None,
            cells: cells
                .iter()
                .map(|(column, value)| Cell {
                    column: *column,
                    style: 0,
                    value: value.clone(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_sheet_takes_rows_as_they_are_read_and_lets_go_of_them() {
        let mut sheet = Sheet::new("S".into(), Axis::new(64.), Axis::new(20.));
        let one = Value::Number(1.);
        sheet.take(
            vec![
                row(1, &[(0, Value::Bool(true)), (2, Value::Text("x".into()))]),
                row(4, &[(1, one.clone()), (7, Value::Blank)]),
            ],
            0,
            6,
        );
        sheet.take(vec![row(40, &[(0, one.clone())])], 30, u32::MAX);
        assert_eq!((sheet.filled.len(), sheet.cells), (3, 5));
        assert!(sheet.known.has(5) && !sheet.known.has(6) && sheet.known.has(1_000_000));
        assert_eq!(
            sheet
                .row(4)
                .and_then(|row| row.cell(1))
                .map(|cell| &cell.value),
            Some(&one)
        );
        assert!(sheet.row(4).is_some_and(|row| row.cell(2).is_none()));
        // Read again, a stretch takes the place of what was there of it.
        sheet.take(vec![row(2, &[(0, one.clone())])], 0, 4);
        let rows: Vec<u32> = sheet.filled.iter().map(|row| row.index).collect();
        assert_eq!((rows, sheet.cells), (vec![2, 4, 40], 4));
        sheet.forget(3, 35);
        let rows: Vec<u32> = sheet.filled.iter().map(|row| row.index).collect();
        assert_eq!((rows, sheet.cells), (vec![2, 40], 2));
        assert!(sheet.known.has(2) && !sheet.known.has(4) && sheet.known.has(35));
        // How far it goes is said by whoever reads it.
        let mut used = (0, 0);
        Sheet::reach(&mut used, &row(4, &[(1, one), (7, Value::Blank)]));
        Sheet::reach(&mut used, &row(9, &[(30, Value::Blank)]));
        assert_eq!(used, (2, 5));
        sheet.used = used;
        sheet.merged = vec![[2, 1, 4, 1]];
        assert_eq!(sheet.merged_to(), (5, 2));
        sheet.column_styles = vec![(0, 1, 1), (5, 7, 2)];
        assert_eq!(sheet.column_style(1), Some(1));
        assert_eq!(sheet.column_style(6), Some(2));
        assert_eq!(sheet.column_style(4), None);
        assert_eq!(sheet.extent(), (4. * 64., 9. * 20.));
    }

    #[test]
    fn a_part_is_handed_over_in_pieces_that_end_where_an_element_closes() {
        let row = "<row><c>1</c></row>";
        let part = format!("<sheet>{}</sheet><after/>", row.repeat(200_000));
        let mut pieces = Pieces::new(part.as_bytes());
        let (mut rows, mut seen) = (0, Vec::new());
        while let Some(piece) = pieces.next() {
            rows += piece.matches("<row>").count();
            seen.push((
                piece.len(),
                piece[piece.len().saturating_sub(8)..].to_string(),
            ));
        }
        assert!(rows == 200_000 && seen.len() > 5);
        // The first one is short, so that the first rows are there soon.
        assert!(seen[0].0 <= 64 << 10 && seen[3].0 > seen[0].0);
        assert_eq!(seen.last().map(|(_, end)| end.as_str()), Some("<after/>"));
        assert!(
            seen[..seen.len() - 1]
                .iter()
                .all(|(_, end)| end.ends_with('>'))
        );
        assert!(Pieces::new(&b""[..]).next().is_none());
        // A piece is taken up again from where its reader says.
        let mut pieces = Pieces::new(part.as_bytes());
        let first = pieces.next().unwrap();
        let at = first.rfind("<row>").unwrap();
        pieces.back_to(at);
        let mut again = pieces.next().unwrap().to_string();
        assert!(again.starts_with("<row>"));
        again.push_str(pieces.next().unwrap());
        assert!(again.starts_with(&row.repeat(3)));
        // Two bytes a letter, and bytes that are no letters at all.
        let wide: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain("<a>é</a>".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(Pieces::new(&wide[..]).next(), Some("<a>é</a>"));
        let mut broken = Pieces::new(&b"<a>\xff</a><b/>"[..]);
        assert_eq!(broken.next(), Some("<a>\u{fffd}</a><b/>"));
        assert!(broken.next().is_none());
    }

    fn out(rows: u32, cells: u32) -> Out {
        let mut sheet = Sheet::new("S".into(), Axis::new(64.), Axis::new(20.));
        sheet.frozen = (0, 2);
        let filled = (0..rows)
            .map(|index| {
                let cells: Vec<(u32, Value)> = (0..cells)
                    .map(|column| (column, Value::Bool(true)))
                    .collect();
                row(index, &cells)
            })
            .collect();
        sheet.take(filled, 0, u32::MAX);
        let mut other = Sheet::new("T".into(), Axis::new(64.), Axis::new(20.));
        other.take(vec![row(0, &[(0, Value::Bool(true))])], 0, u32::MAX);
        Out {
            book: Arc::new(Mutex::new(Book {
                sheets: vec![sheet, other],
                ..Book::default()
            })),
            stamp: Arc::new(AtomicU64::new(0)),
        }
    }

    #[test]
    fn rows_far_from_the_view_are_let_go_when_too_many_cells_are_kept() {
        // A thousand rows of ten cells, and room for four thousand cells:
        // the view is in the middle.
        let mut out = out(1000, 10);
        let ask = Ask {
            sheet: 0,
            first: 500,
            last: 519,
            end: false,
        };
        assert_eq!(out.missing(ask), None);
        out.trim(ask, 20_000);
        assert_eq!(locked(&out.book).sheets[0].filled.len(), 1000);
        out.trim(ask, 4000);
        let book = locked(&out.book);
        let (sheet, other) = (&book.sheets[0], &book.sheets[1]);
        // The other sheet goes first, then the rows furthest away. The
        // frozen rows and the ones around the view stay.
        assert!(other.filled.is_empty() && !other.known.has(0));
        assert!(sheet.cells <= 4000 && sheet.cells >= 3000);
        let kept: Vec<u32> = sheet.filled.iter().map(|row| row.index).collect();
        assert_eq!(kept[..2], [0, 1]);
        let (near, far) = (kept[2], *kept.last().unwrap());
        assert!(near > 2 && near <= 430 && (660..999).contains(&far));
        assert_eq!(kept.len() as u32, 2 + far - near + 1);
        assert!(sheet.known.has(1) && !sheet.known.has(2) && sheet.known.has(near));
        assert!(sheet.known.has(far) && !sheet.known.has(far + 1));
        drop(book);
        // What was let go of is asked for again when the view comes to it.
        let back = Ask {
            sheet: 0,
            first: 10,
            last: 20,
            end: false,
        };
        assert_eq!(out.missing(back), Some((2, 142)));
        assert!(near > 142);
    }

    /// A file of one sheet with a row for every number, read a hundred
    /// rows a step.
    struct Counting {
        empty: bool,
        steps: Arc<AtomicU64>,
        gone: Arc<AtomicBool>,
        listed: bool,
    }

    impl Source for Counting {
        fn step(&mut self, ask: Option<Ask>, out: &mut Out) -> Step {
            self.steps.fetch_add(1, Ordering::Relaxed);
            if self.empty {
                return Step::Nothing;
            }
            if !std::mem::replace(&mut self.listed, true) {
                out.sheet(0, Sheet::new("S".into(), Axis::new(64.), Axis::new(20.)));
            }
            let ask = ask.unwrap_or(Ask {
                sheet: 0,
                first: 0,
                last: 9,
                end: false,
            });
            match out.missing(ask) {
                Some((first, end)) => {
                    let end = end.min(first + 100);
                    let rows = (first..end)
                        .map(|index| row(index, &[(0, Value::Number(f64::from(index)))]))
                        .collect();
                    out.rows(0, rows, first, end);
                    Step::More
                }
                None => Step::Rest,
            }
        }
    }

    impl Drop for Counting {
        fn drop(&mut self) {
            self.gone.store(true, Ordering::Relaxed);
        }
    }

    #[test]
    fn a_reader_reads_what_is_asked_and_stops_when_nobody_listens() {
        let (gone, steps) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicU64::new(0)),
        );
        let source = |empty: bool, gone: &Arc<AtomicBool>| Counting {
            empty,
            steps: steps.clone(),
            gone: gone.clone(),
            listed: false,
        };
        let go = AtomicBool::new(false);
        let feed = Feed::start(source(false, &gone), &go).unwrap();
        feed.settle();
        // The first rows and a little more, and nothing past them.
        let read = |feed: &Feed| feed.book().sheets[0].filled.len();
        let first = read(&feed);
        assert!((10..200).contains(&first), "{first} rows");
        let before = (feed.stamp(), steps.load(Ordering::Relaxed));
        feed.rows(0, 5000, 5020);
        assert!(feed.stamp() > before.0);
        {
            let book = feed.book();
            let sheet = &book.sheets[0];
            assert!(sheet.known.has(5010) && !sheet.known.has(3000));
            assert_eq!(
                sheet.row(5010).map(|row| &row.cells[0].value),
                Some(&Value::Number(5010.))
            );
            assert!(sheet.filled.len() < 500);
        }
        // Asked for the same again, it has nothing to do.
        let steps_before = steps.load(Ordering::Relaxed);
        feed.rows(0, 5000, 5020);
        assert_eq!(steps.load(Ordering::Relaxed), steps_before + 1);
        // Let go of, its thread ends and the file is closed.
        drop(feed);
        for _ in 0..2000 {
            if gone.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(gone.load(Ordering::Relaxed));
        // Told to stop, nothing comes back, and neither does it of a file
        // with no sheet.
        let other = Arc::new(AtomicBool::new(false));
        assert!(Feed::start(source(false, &other), &AtomicBool::new(true)).is_none());
        assert!(Feed::start(source(true, &other), &go).is_none());
    }
}
