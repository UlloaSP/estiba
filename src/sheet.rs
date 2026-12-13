//! A workbook as its sheets: what each cell holds and how it looks, how
//! wide the columns and how tall the rows are, which cells are one, and
//! what is frozen. `xlsx` and `ods` read a file into this, and `view_sheet`
//! draws it. Without GPUI but for the pictures of the sheet on show, which
//! are kept here as the window draws them.
//!
//! Columns and rows count from nought. Lengths are in pixels of a screen
//! at 96 to the inch, as a sheet at 100 % has them, and a place along a
//! sheet is an `f64`: a million rows is further than an `f32` can tell one
//! pixel from the next. A colour is `0xRRGGBBAA`.

use std::{
    collections::{HashMap, HashSet},
    io::Read,
    sync::Arc,
};

use gpui::{RenderImage, ScrollHandle};

use crate::{numfmt::Format, slides::PictureFile};

/// The most cells kept of one workbook. Past them a sheet shows its first
/// rows, and the sheets after it nothing.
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

    /// Gives the ones from `first` to `last` a size. They come in order: one
    /// that starts before the end of the last is left out.
    pub fn set(&mut self, first: u32, last: u32, size: f32) {
        let size = if size.is_finite() {
            size.clamp(0., 4000.)
        } else {
            self.usual
        };
        if last < first || size == self.usual {
            return;
        }
        let mut start = f64::from(first) * f64::from(self.usual);
        if let Some(before) = self.odd.last_mut() {
            if first <= before.last {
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
        self.odd.push(Stretch {
            first,
            last,
            size,
            start,
        });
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
    /// The rows that hold something, by their number.
    pub filled: Vec<Row>,
    /// The cells that are one: the first column and row of each, then the
    /// last.
    pub merged: Vec<[u32; 4]>,
    /// How many columns and rows stay in view.
    pub frozen: (u32, u32),
    /// How many columns and rows hold something.
    pub used: (u32, u32),
    /// The rows that were taken, when the sheet has more, and how many it
    /// says it has.
    pub cut: Option<(u32, Option<u32>)>,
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
            merged: Vec::new(),
            frozen: (0, 0),
            used: (0, 0),
            cut: None,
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

    /// Settles what is known once all of the sheet is read: how far it
    /// goes, and what is frozen, which is never more than is there.
    pub fn settle(&mut self) {
        self.filled.sort_by_key(|row| row.index);
        self.filled.dedup_by_key(|row| row.index);
        let said = |cell: &Cell| cell.value != Value::Blank;
        let rows = self
            .filled
            .iter()
            .rev()
            .find(|row| row.cells.iter().any(said))
            .map_or(0, |row| row.index + 1);
        let columns = self
            .filled
            .iter()
            .filter_map(|row| row.cells.iter().rev().find(|cell| said(cell)))
            .map(|cell| cell.column + 1)
            .max()
            .unwrap_or(0);
        let merged = self.merged.iter().fold((0, 0), |(right, bottom), merge| {
            (right.max(merge[2] + 1), bottom.max(merge[3] + 1))
        });
        self.used = (
            columns.max(merged.0).min(COLUMNS),
            rows.max(merged.1).min(ROWS),
        );
        self.column_styles.sort_by_key(|(first, _, _)| *first);
        self.frozen = (self.frozen.0.min(COLUMNS / 2), self.frozen.1.min(ROWS / 2));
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

/// Hands a part of a file over a piece at a time, each piece ending where
/// an element closes, so that a sheet of any length is gone through
/// without holding all of it. Whoever reads the pieces keeps what is open
/// from one to the next. `each` says whether to go on. The answer is
/// whether all of the part was handed over.
pub fn pieces(mut part: impl Read, mut each: impl FnMut(&str) -> bool) -> bool {
    const STEP: usize = 1 << 20;
    /// What is held with no element closing in it before it is handed
    /// over as it is.
    const MOST_HELD: usize = 64 << 20;
    let mut held: Vec<u8> = Vec::new();
    let mut read = 0u64;
    let mut hand = |bytes: &[u8]| match std::str::from_utf8(bytes) {
        Ok(text) => each(text),
        Err(_) => each(&String::from_utf8_lossy(bytes)),
    };
    loop {
        let before = held.len();
        held.resize(before + STEP, 0);
        let mut got = 0;
        // A full step at a time, however the reader hands its bytes out.
        while got < STEP {
            match part.read(&mut held[before + got..]) {
                Ok(0) | Err(_) => break,
                Ok(count) => got += count,
            }
        }
        held.truncate(before + got);
        read += got as u64;
        if got == 0 {
            return held.is_empty() || hand(&held);
        }
        if read == got as u64
            && (held.starts_with(&[0xff, 0xfe]) || held.starts_with(&[0xfe, 0xff]))
        {
            // Two bytes a letter, which hardly any file is written in: all
            // of it at once.
            let _ = part.take(64 << 20).read_to_end(&mut held);
            return each(&crate::markup::text_of(&held));
        }
        // The end of the last tag that closes an element. A `<` stands
        // nowhere else, so what is cut there is cut between two tokens.
        let mut end = None;
        let mut upto = held.len();
        while let Some(open) = held[..upto].windows(2).rposition(|pair| pair == b"</") {
            if let Some(close) = held[open..].iter().position(|byte| *byte == b'>') {
                end = Some(open + close + 1);
                break;
            }
            upto = open;
        }
        match end {
            Some(end) => {
                if !hand(&held[..end]) {
                    return false;
                }
                held.drain(..end);
            }
            None if held.len() > MOST_HELD => {
                if !hand(&held) {
                    return false;
                }
                held.clear();
            }
            None => {}
        }
        if read > MOST_PART {
            return false;
        }
    }
}

/// A workbook on show: which of its sheets, how far each is scrolled, and
/// the pictures of the one in view.
pub struct Show {
    pub book: Arc<Book>,
    /// The sheet on show.
    pub on: usize,
    /// How far each sheet is scrolled across and down, in its own pixels.
    pub scrolled: Vec<(f64, f64)>,
    /// The bar the pointer holds, across or down, and where along its thumb.
    pub held: Option<(bool, f32)>,
    /// Where the row of tabs is scrolled to.
    pub tabs: ScrollHandle,
    pictures: HashMap<usize, Arc<RenderImage>>,
    /// The pictures that could not be decoded, which are not tried again.
    blank: HashSet<usize>,
    /// One is being decoded.
    pub loading: bool,
}

impl Show {
    pub fn new(book: Book) -> Self {
        let sheets = book.sheets.len();
        Show {
            on: book.on.min(sheets.saturating_sub(1)),
            scrolled: vec![(0., 0.); sheets],
            book: Arc::new(book),
            held: None,
            tabs: ScrollHandle::new(),
            pictures: HashMap::new(),
            blank: HashSet::new(),
            loading: false,
        }
    }

    pub fn sheet(&self) -> Option<&Sheet> {
        self.book.sheets.get(self.on)
    }

    pub fn picture(&self, index: usize) -> Option<Arc<RenderImage>> {
        self.pictures.get(&index).cloned()
    }

    /// The picture to decode next: the first of the sheet on show that is
    /// neither held nor known to be undrawable.
    pub fn next(&self) -> Option<usize> {
        self.sheet()?
            .pictures
            .iter()
            .map(|placed| placed.picture)
            .find(|index| !self.pictures.contains_key(index) && !self.blank.contains(index))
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
        if sheet == self.on || sheet >= self.book.sheets.len() {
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
        // One that starts inside the last is left out, and so is one of the
        // usual size.
        axis.set(6, 9, 10.);
        axis.set(8, 8, 20.);
        axis.set(100, 100, 30.);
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
    fn a_sheet_knows_how_far_it_goes() {
        let cell = |column: u32, value: Value| Cell {
            column,
            style: 0,
            value,
        };
        let mut sheet = Sheet::new("S".into(), Axis::new(64.), Axis::new(20.));
        sheet.filled = vec![
            Row {
                index: 4,
                style: None,
                cells: vec![cell(1, Value::Number(1.)), cell(7, Value::Blank)],
            },
            Row {
                index: 1,
                style: Some(3),
                cells: vec![cell(0, Value::Bool(true)), cell(2, Value::Text("x".into()))],
            },
            Row {
                index: 9,
                style: None,
                cells: vec![cell(0, Value::Blank)],
            },
        ];
        sheet.merged = vec![[2, 1, 4, 1]];
        sheet.column_styles = vec![(5, 7, 2), (0, 1, 1)];
        sheet.settle();
        assert_eq!(sheet.used, (5, 5));
        assert_eq!(
            sheet
                .row(4)
                .and_then(|row| row.cell(1))
                .map(|cell| &cell.value),
            Some(&Value::Number(1.))
        );
        assert!(sheet.row(4).is_some_and(|row| row.cell(2).is_none()));
        assert_eq!(sheet.column_style(1), Some(1));
        assert_eq!(sheet.column_style(6), Some(2));
        assert_eq!(sheet.column_style(4), None);
        assert_eq!(sheet.extent(), (7. * 64., 9. * 20.));
    }

    #[test]
    fn a_part_is_handed_over_in_pieces_that_end_where_an_element_closes() {
        let row = "<row><c>1</c></row>";
        let part = format!("<sheet>{}</sheet><after/>", row.repeat(200_000));
        let mut rows = 0;
        let mut seen = Vec::new();
        let whole = pieces(part.as_bytes(), |piece| {
            rows += piece.matches("<row>").count();
            seen.push(piece[piece.len().saturating_sub(8)..].to_string());
            true
        });
        assert!(whole && rows == 200_000 && seen.len() > 3);
        assert_eq!(seen.last().map(String::as_str), Some("<after/>"));
        assert!(seen[..seen.len() - 1].iter().all(|end| end.ends_with('>')));
        // Told to stop, it stops.
        let mut seen = 0;
        let whole = pieces(part.as_bytes(), |_| {
            seen += 1;
            false
        });
        assert!(!whole && seen == 1);
        assert!(pieces(&b""[..], |_| unreachable!()));
    }
}
