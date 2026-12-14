//! An OpenDocument spreadsheet (ods, its template ots, and fods, which is
//! one XML file) read into the sheets `sheet` describes: the cells with
//! what they show, their fonts, fills and borders, the widths and heights,
//! what is merged and frozen, and the pictures laid on a sheet. Without
//! GPUI.
//!
//! Such a file writes beside each value the text its cell shows, and that
//! text is what is taken. A cell that has none is written by the format of
//! its style. The body may be of any length, and is gone through a piece
//! at a time, as far as the view asks.
//!
//! All the sheets are in one part, one after the other, and a packed part
//! cannot be entered in the middle. So the reader goes past the sheets
//! before the one on show by looking for where each ends, reads of that
//! one the rows that are asked for, and stays there. A sheet further on is
//! reached from where it is, and one further back, or rows further back,
//! from the start of the part. A second reader goes through the part once
//! behind it, by the tags alone and keeping nothing, for the names of the
//! sheets after that one and how many rows each has.

use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use chrono::NaiveDate;
use zip::ZipArchive;

use crate::{
    markup::{Token, Tokens, attribute, decoded, text_of},
    numfmt::{Format, Locale},
    odf::Locked,
    ooxml::decodable,
    sheet::{
        Across, Ask, Axis, BLACK, BOTTOM, Book, COLUMNS, Cell, Down, Edge, Feed, Font, LEFT, Line,
        MOST_MERGED, MOST_PICTURES, MOST_SHEETS, OF_THE_CELL, Origin, Out, Part, Pieces, Placed,
        RIGHT, ROWS, Row, Sheet, Source, Spot, Step, Style, TOP, Text, Value, kept, spot,
    },
    slides::{PictureFile, family_here},
};

/// The most copies kept of a cell that holds nothing and stands for many,
/// and of a row of such cells.
const MOST_BLANK_RUN: u32 = 256;
const MOST_BLANK_ROWS: u32 = 1000;
/// The most of the part that says how the file was last looked at.
const MOST_SETTINGS: u64 = 8 << 20;
/// The most texts with parts in fonts of their own that are kept.
const MOST_TEXTS: u32 = 3_000_000;
/// As far ahead as rows are read and kept rather than read and let go:
/// past the stretch read before the rows asked for.
const NEAR: u32 = BEFORE + 500;
/// How many rows before the ones asked for are read with them when the
/// reader starts over: going back costs the way from the start.
const BEFORE: u32 = 2000;
/// How many rows past the ones asked for the copies of one row are kept.
const AFTER: u32 = 5000;

const CELL: usize = 0;
const COLUMN: usize = 1;
const ROW: usize = 2;
const TABLE: usize = 3;
const TEXT: usize = 4;

fn number<T: std::str::FromStr>(attributes: &str, name: &str) -> Option<T> {
    attribute(attributes, name)?.trim().parse().ok()
}

/// A length such as "2.54cm" in pixels, 96 to the inch.
fn pixels(value: &str) -> Option<f32> {
    let value = value.trim();
    let digits = value.find(|letter: char| letter.is_ascii_alphabetic())?;
    let by = match &value[digits..] {
        "cm" => 96. / 2.54,
        "mm" => 96. / 25.4,
        "in" => 96.,
        "pt" => 96. / 72.,
        "pc" => 16.,
        "px" => 1.,
        _ => return None,
    };
    let length = value[..digits].parse::<f32>().ok()? * by;
    length.is_finite().then_some(length)
}

/// A colour such as "#ff8800".
fn colour(value: &str) -> Option<u32> {
    let hex = value
        .trim()
        .strip_prefix('#')
        .filter(|hex| hex.len() == 6)?;
    Some(u32::from_str_radix(hex, 16).ok()? << 8 | 0xff)
}

/// The line a border such as "0.74pt solid #000000" draws.
fn edge(value: &str) -> Edge {
    let mut points = 0.75;
    let mut kind = "solid";
    let mut tint = BLACK;
    for word in value.split_whitespace() {
        if let Some(found) = colour(word) {
            tint = found;
        } else if let Some(wide) = pixels(word) {
            points = wide * 72. / 96.;
        } else {
            kind = word;
        }
    }
    let line = match kind {
        "none" | "hidden" => Line::None,
        "double" | "double-thin" => Line::Double,
        "dotted" => Line::Dotted,
        "dashed" | "fine-dashed" | "dash-dot" | "dash-dot-dot" if points > 1. => Line::MediumDashed,
        "dashed" | "fine-dashed" | "dash-dot" | "dash-dot-dot" => Line::Dashed,
        _ if points <= 1. => Line::Thin,
        _ if points <= 2. => Line::Medium,
        _ => Line::Thick,
    };
    Edge {
        line,
        colour: if line == Line::None { 0 } else { tint },
    }
}

/// What a style says of the letters, each thing only where it says it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Pen {
    family: Option<Arc<str>>,
    size: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    struck: Option<bool>,
    colour: Option<u32>,
}

impl Pen {
    fn read(&mut self, attributes: &str, faces: &HashMap<String, Arc<str>>) {
        let value = |name: &str| attribute(attributes, name);
        if let Some(name) = value("style:font-name") {
            self.family = faces.get(&*name).cloned().or_else(|| family_here(&name));
        } else if let Some(family) = value("fo:font-family") {
            self.family = family_here(&family);
        }
        if let Some(size) = value("fo:font-size")
            && let Some(points) = size.trim().strip_suffix("pt")
            && let Ok(points) = points.parse::<f32>()
            && (1. ..=409.).contains(&points)
        {
            self.size = Some(points);
        }
        if let Some(weight) = value("fo:font-weight") {
            self.bold = Some(match &*weight {
                "bold" => true,
                weight => weight.parse::<u32>().is_ok_and(|weight| weight >= 600),
            });
        }
        if let Some(slant) = value("fo:font-style") {
            self.italic = Some(matches!(&*slant, "italic" | "oblique"));
        }
        if let Some(line) = value("style:text-underline-style") {
            self.underline = Some(line != "none");
        }
        if let Some(line) =
            value("style:text-line-through-style").or(value("style:text-line-through-type"))
        {
            self.struck = Some(line != "none");
        }
        if let Some(tint) = value("fo:color").and_then(|tint| colour(&tint)) {
            self.colour = Some(tint);
        } else if value("style:use-window-font-color").is_some_and(|window| window == "true") {
            self.colour = Some(BLACK);
        }
    }

    fn take(&mut self, over: &Pen) {
        macro_rules! take {
            ($($field:ident),*) => {$(
                if over.$field.is_some() {
                    self.$field = over.$field.clone();
                }
            )*};
        }
        take!(family, size, bold, italic, underline, struck, colour);
    }

    fn over(&self, font: &Font) -> Font {
        Font {
            family: self.family.clone().or(font.family.clone()),
            size: self.size.unwrap_or(font.size),
            bold: self.bold.unwrap_or(font.bold),
            italic: self.italic.unwrap_or(font.italic),
            underline: self.underline.unwrap_or(font.underline),
            struck: self.struck.unwrap_or(font.struck),
            colour: self.colour.unwrap_or(font.colour),
        }
    }
}

/// A style as the file writes it: what it says, and the style it takes
/// the rest from.
#[derive(Clone, Debug, Default)]
struct Look {
    parent: Option<String>,
    /// The style its numbers are written by.
    data: Option<String>,
    fill: Option<Option<u32>>,
    edges: [Option<Edge>; 4],
    across: Option<Across>,
    /// The side is the one the style names, and not the one the kind of
    /// value has.
    fixed: Option<bool>,
    down: Option<Down>,
    indent: Option<u8>,
    wraps: Option<bool>,
    shrinks: Option<bool>,
    pen: Pen,
    /// The width of a column or the height of a row.
    size: Option<f32>,
    /// A sheet that is not on show, and the colour of its tab.
    hidden: bool,
    tab: Option<u32>,
}

impl Look {
    fn read(&mut self, element: &str, attributes: &str, faces: &HashMap<String, Arc<str>>) {
        let value = |name: &str| attribute(attributes, name);
        match element {
            "style:table-cell-properties" => {
                if let Some(fill) = value("fo:background-color") {
                    self.fill = Some(colour(&fill));
                }
                if let Some(all) = value("fo:border") {
                    self.edges = [Some(edge(&all)); 4];
                }
                for (side, name) in [
                    (LEFT, "fo:border-left"),
                    (TOP, "fo:border-top"),
                    (RIGHT, "fo:border-right"),
                    (BOTTOM, "fo:border-bottom"),
                ] {
                    if let Some(one) = value(name) {
                        self.edges[side] = Some(edge(&one));
                    }
                }
                if let Some(down) = value("style:vertical-align") {
                    self.down = Some(match &*down {
                        "top" => Down::Top,
                        "middle" => Down::Middle,
                        _ => Down::Bottom,
                    });
                }
                if let Some(wrap) = value("fo:wrap-option") {
                    self.wraps = Some(wrap == "wrap");
                }
                if let Some(shrink) = value("style:shrink-to-fit") {
                    self.shrinks = Some(shrink == "true");
                }
                if let Some(source) = value("style:text-align-source") {
                    self.fixed = Some(source == "fix");
                }
            }
            "style:paragraph-properties" => {
                if let Some(across) = value("fo:text-align") {
                    self.across = Some(match &*across {
                        "start" | "left" => Across::Left,
                        "end" | "right" => Across::Right,
                        "center" => Across::Centre,
                        _ => Across::General,
                    });
                }
                if let Some(margin) = value("fo:margin-left").and_then(|margin| pixels(&margin)) {
                    self.indent = Some((margin / 13.3).round().clamp(0., 40.) as u8);
                }
            }
            "style:text-properties" => self.pen.read(attributes, faces),
            "style:table-column-properties" => {
                self.size = value("style:column-width")
                    .and_then(|width| pixels(&width))
                    .or(self.size);
            }
            "style:table-row-properties" => {
                self.size = value("style:row-height")
                    .and_then(|height| pixels(&height))
                    .or(self.size);
            }
            "style:table-properties" => {
                self.hidden = value("table:display").is_some_and(|display| display == "false");
                self.tab = value("table:tab-color")
                    .or(value("tableooo:tab-color"))
                    .and_then(|tint| colour(&tint));
            }
            _ => {}
        }
    }

    fn take(&mut self, over: &Look) {
        macro_rules! take {
            ($($field:ident),*) => {$(
                if over.$field.is_some() {
                    self.$field = over.$field.clone();
                }
            )*};
        }
        take!(
            data, fill, across, fixed, down, indent, wraps, shrinks, size
        );
        for (edge, over) in self.edges.iter_mut().zip(over.edges) {
            *edge = over.or(*edge);
        }
        self.pen.take(&over.pen);
    }
}

/// A style numbers are written by, as the code a format is read from.
#[derive(Clone, Debug, Default)]
struct Data {
    code: String,
    /// The styles that write the numbers a condition such as `>=0` holds
    /// for.
    maps: Vec<(String, String)>,
    colour: Option<&'static str>,
    /// A share of a hundred: its sign takes the number a hundred times.
    percent: bool,
    /// Hours past a day are counted on.
    long: bool,
    general: bool,
}

impl Data {
    /// A text that stands as it is written.
    fn say(&mut self, text: &str) {
        for letter in text.chars() {
            if !(self.percent && letter == '%') {
                self.code.push('\\');
            }
            self.code.push(letter);
        }
    }

    fn read(&mut self, element: &str, attributes: &str) {
        let count = |name: &str| number::<usize>(attributes, name).map(|count| count.min(30));
        let long = attribute(attributes, "number:style").is_some_and(|style| style == "long");
        let code = &mut self.code;
        match element {
            "number:number" => {
                let whole = count("number:min-integer-digits").unwrap_or(1);
                let places = count("number:decimal-places");
                if places.is_none() && !self.percent && code.is_empty() {
                    self.general = true;
                }
                let grouped =
                    attribute(attributes, "number:grouping").is_some_and(|groups| groups == "true");
                if grouped {
                    code.push_str("#,");
                    code.push_str(&"#".repeat(3usize.saturating_sub(whole)));
                } else if whole == 0 {
                    code.push('#');
                }
                code.push_str(&"0".repeat(whole));
                let places = places.unwrap_or(0);
                let least = count("number:min-decimal-places")
                    .unwrap_or(places)
                    .min(places);
                if places > 0 {
                    code.push('.');
                    code.push_str(&"0".repeat(least));
                    code.push_str(&"#".repeat(places - least));
                }
            }
            "number:scientific-number" => {
                code.push_str(&"0".repeat(count("number:min-integer-digits").unwrap_or(1).max(1)));
                let places = count("number:decimal-places").unwrap_or(0);
                if places > 0 {
                    code.push('.');
                    code.push_str(&"0".repeat(places));
                }
                code.push_str("E+");
                code.push_str(&"0".repeat(count("number:min-exponent-digits").unwrap_or(2).max(1)));
            }
            "number:fraction" => {
                if count("number:min-integer-digits").unwrap_or(0) > 0 {
                    code.push_str("# ");
                }
                code.push_str(
                    &"?".repeat(count("number:min-numerator-digits").unwrap_or(1).max(1)),
                );
                code.push('/');
                match number::<u32>(attributes, "number:denominator-value") {
                    Some(under) => code.push_str(&under.to_string()),
                    None => code.push_str(
                        &"?".repeat(count("number:min-denominator-digits").unwrap_or(1).max(1)),
                    ),
                }
            }
            "number:text-content" => code.push('@'),
            "number:boolean" => code.push_str("\"TRUE\";\"TRUE\";\"FALSE\""),
            "number:day" => code.push_str(if long { "dd" } else { "d" }),
            "number:month" => {
                let named =
                    attribute(attributes, "number:textual").is_some_and(|named| named == "true");
                code.push_str(match (named, long) {
                    (true, true) => "mmmm",
                    (true, false) => "mmm",
                    (false, true) => "mm",
                    (false, false) => "m",
                });
            }
            "number:year" => code.push_str(if long { "yyyy" } else { "yy" }),
            "number:day-of-week" => code.push_str(if long { "dddd" } else { "ddd" }),
            "number:hours" => code.push_str(match (self.long, long) {
                (true, true) => "[hh]",
                (true, false) => "[h]",
                (false, true) => "hh",
                (false, false) => "h",
            }),
            "number:minutes" => code.push_str(if long { "mm" } else { "m" }),
            "number:seconds" => {
                code.push_str(if long { "ss" } else { "s" });
                let places = count("number:decimal-places").unwrap_or(0);
                if places > 0 {
                    code.push('.');
                    code.push_str(&"0".repeat(places));
                }
            }
            "number:am-pm" => code.push_str("AM/PM"),
            "style:text-properties" => {
                let tint = attribute(attributes, "fo:color").and_then(|tint| colour(&tint));
                self.colour = match tint {
                    Some(0xff00_00ff) => Some("[Red]"),
                    Some(0x0000_ffff) => Some("[Blue]"),
                    Some(0x00ff_00ff) => Some("[Green]"),
                    Some(0xffff_00ff) => Some("[Yellow]"),
                    Some(0xff00_ffff) => Some("[Magenta]"),
                    Some(0x00ff_ffff) => Some("[Cyan]"),
                    Some(0xffff_ffff) => Some("[White]"),
                    _ => self.colour,
                };
            }
            "style:map" => {
                let condition = attribute(attributes, "style:condition");
                let style = attribute(attributes, "style:apply-style-name");
                if let (Some(condition), Some(style)) = (condition, style)
                    && let Some(condition) = condition.trim().strip_prefix("value()")
                {
                    self.maps
                        .push((condition.replace("!=", "<>"), style.into_owned()));
                }
            }
            _ => {}
        }
    }
}

/// How a sheet was last looked at.
#[derive(Clone, Copy, Debug, Default)]
struct View {
    /// Across and down: whether the split is a freeze, and where it is.
    frozen: [(bool, u32); 2],
    lines: Option<bool>,
}

/// The kind of value a cell says it holds.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    None,
    Number,
    Date,
    Time,
    Bool,
    Text,
    Error,
}

/// The open cell of a sheet.
struct Stands {
    /// How many times it stands for itself.
    copies: u32,
    /// How many columns and rows it takes.
    wide: u32,
    tall: u32,
    /// Whether it is under a merged one.
    covered: bool,
    kind: Kind,
    number: Option<f64>,
    /// The value as the file writes it, for one that is not a number.
    written: Option<String>,
    style: u32,
}

/// What is known of a sheet of the file, whichever reader found it.
struct Known {
    /// How it looks, without its rows.
    sheet: Sheet,
    /// The rows before this one were read at some time, and so was what
    /// stands before the rows.
    passed: u32,
    listed: bool,
    /// The columns and rows that hold something, of those read.
    seen: (u32, u32),
    /// All of it was read from its first row to its last.
    whole: bool,
    /// How many rows hold something, by their tags: as far as they were
    /// gone through, and whether that was to the end.
    counted: u32,
    changed: bool,
}

impl Known {
    /// The sheet as it is known by now.
    fn look(&self) -> Sheet {
        let merged = self.sheet.merged_to();
        let rows = if self.whole {
            self.seen.1
        } else {
            self.seen.1.max(self.counted)
        };
        let mut look = self.sheet.clone();
        look.used = (
            self.seen.0.max(merged.0).min(COLUMNS),
            rows.max(merged.1).min(ROWS),
        );
        look
    }
}

/// The sheet the reader of the rows is after.
#[derive(Clone, Debug, PartialEq)]
enum Want {
    /// The one the file was last on.
    Last,
    First,
    At(usize),
}

/// The sheet that is being read.
struct Open {
    /// Its place among the sheets.
    at: usize,
    /// The rows before this one were read before, and so was what stands
    /// before the rows: what they say of the sheet is known.
    before: u32,
    listed: bool,
    /// Nothing of it was passed over so far.
    all: bool,
    /// The open row is passed over: nothing of it is kept.
    passing: bool,
    /// The style each stretch of columns gives a cell that names none.
    column_styles: Vec<(u32, u32, u32)>,
    /// The next column, of those the sheet lists or of the open row.
    column: u32,
    row: u32,
    in_row: bool,
    /// How many times the open row stands for itself.
    repeated: u32,
    hidden: bool,
    /// The style the open row gives a cell that names none, and that style
    /// when it shows on a cell that holds nothing.
    row_style: Option<u32>,
    row_shows: Option<u32>,
    cells: Vec<Cell>,
    cell: Option<Stands>,
    text: String,
    lines: usize,
    taking: bool,
    /// Where the parts of the text in a font of their own start, and the
    /// fonts of the open ones.
    runs: Vec<(u32, u32)>,
    fonts: Vec<u32>,
    /// The merged cells that reach past the open row and have a look.
    merges: Vec<([u32; 4], u32)>,
    /// The open frame of a picture: where it is and how large.
    frame: Option<[f64; 4]>,
}

struct Reading<'a> {
    book: Book,
    locale: &'a Locale,
    /// Whether the file is one XML document, whose pictures are not parts.
    flat: bool,
    faces: HashMap<String, Arc<str>>,
    looks: [HashMap<String, Look>; 5],
    usual: [Look; 5],
    data: HashMap<String, Data>,
    /// Only the styles with a name of their own are taken: those a part
    /// makes up for its own use are another part's by the same names.
    named_only: bool,
    open_look: Option<(usize, Option<String>, Look)>,
    open_data: Option<(String, Data)>,
    literal: bool,
    cell_styles: HashMap<String, u32>,
    style_keys: HashMap<String, u32>,
    formats: HashMap<String, u32>,
    /// The formats that give a number a colour.
    coloured: HashSet<u32>,
    tinted: HashMap<(u32, u32), u32>,
    wrapped: HashMap<u32, u32>,
    views: HashMap<String, View>,
    active: Option<String>,
    in_tables: bool,
    entry: Option<String>,
    item: Option<String>,
    in_body: bool,
    /// The sheets that are not hidden, as far as they were found.
    known: Vec<Known>,
    /// How many of them were found, with those past the most that show.
    found: usize,
    /// How many of them the reader came to this time through the part.
    tables: usize,
    want: Want,
    /// Of the sheet that is wanted, the rows from this one are kept, and
    /// the copies of one row to before that one.
    from: u32,
    upto: u32,
    /// The rows read since they were last handed over, and the row they
    /// are read from.
    rows: Vec<Row>,
    read_to: u32,
    /// Where the rows stop being kept this time: copies of a row were left
    /// out there.
    short: Option<u32>,
    /// What is ready for the window: a sheet, rows of it, and from which
    /// row to before which they are all there is.
    handed: Vec<(usize, Vec<Row>, u32, u32)>,
    /// How many texts with fonts of their own were made.
    texts: u32,
    /// What stands before the body was read the first time through.
    to_body: bool,
    sheet: Option<Open>,
    /// An element whose insides are passed over, and how deep in it.
    skip: Option<(String, u32)>,
    /// The rest of the open sheet is passed over.
    past: bool,
}

/// A piece of text as XML means it: what is between words is one space.
fn collapsed(piece: &str, into: &mut String) {
    for letter in piece.chars() {
        if letter.is_whitespace() {
            if !into.is_empty() && !into.ends_with([' ', '\n']) {
                into.push(' ');
            }
        } else {
            into.push(letter);
        }
    }
}

/// The day and the hour a value such as "2024-03-15T10:30:00" names, as
/// the number a sheet counts them by.
fn moment(written: &str) -> Option<f64> {
    let written = written.trim();
    let (day, clock) = written.split_once('T').unwrap_or((written, ""));
    let day = NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?;
    let days = (day - NaiveDate::from_ymd_opt(1899, 12, 30)?).num_days() as f64;
    let mut seconds = 0.;
    for (part, by) in clock.split(':').zip([3600., 60., 1.]) {
        seconds += part.trim_end_matches('Z').parse::<f64>().unwrap_or(0.) * by;
    }
    Some(days + seconds / 86_400.)
}

/// The share of a day a length of time such as "PT12H30M00S" is.
fn length(written: &str) -> Option<f64> {
    let (hours, rest) = written.trim().strip_prefix("PT")?.split_once('H')?;
    let (minutes, rest) = rest.split_once('M')?;
    let seconds = rest.strip_suffix('S')?.parse::<f64>().ok()?;
    let (hours, minutes) = (hours.parse::<f64>().ok()?, minutes.parse::<f64>().ok()?);
    Some((hours * 3600. + minutes * 60. + seconds) / 86_400.)
}

impl<'a> Reading<'a> {
    fn new(locale: &'a Locale, flat: bool) -> Self {
        let font = Font {
            family: family_here("Liberation Sans"),
            size: 10.,
            ..Font::default()
        };
        Reading {
            book: Book {
                fonts: vec![font],
                formats: vec![Format::default()],
                styles: vec![Style::default()],
                ..Book::default()
            },
            locale,
            flat,
            faces: HashMap::new(),
            looks: Default::default(),
            usual: Default::default(),
            data: HashMap::new(),
            named_only: false,
            open_look: None,
            open_data: None,
            literal: false,
            cell_styles: HashMap::new(),
            style_keys: HashMap::new(),
            formats: HashMap::new(),
            coloured: HashSet::new(),
            tinted: HashMap::new(),
            wrapped: HashMap::new(),
            views: HashMap::new(),
            active: None,
            in_tables: false,
            entry: None,
            item: None,
            in_body: false,
            known: Vec::new(),
            found: 0,
            tables: 0,
            want: Want::Last,
            from: 0,
            upto: AFTER,
            rows: Vec::new(),
            read_to: 0,
            short: None,
            handed: Vec::new(),
            texts: 0,
            to_body: false,
            sheet: None,
            skip: None,
            past: false,
        }
    }

    /// The code of the format a style writes numbers by.
    fn code_of(&self, name: &str, deep: bool) -> Option<String> {
        let data = self.data.get(name)?;
        let own = if data.general && data.code.chars().all(|letter| "#0,".contains(letter)) {
            "General".to_string()
        } else {
            format!("{}{}", data.colour.unwrap_or(""), data.code)
        };
        if !deep || data.maps.is_empty() {
            return Some(own);
        }
        let mut code = String::new();
        for (condition, style) in data.maps.iter().take(2) {
            if let Some(section) = self.code_of(style, false) {
                code.push_str(&format!("[{condition}]{section};"));
            }
        }
        Some(code + &own)
    }

    /// The place in the workbook of the format a style of numbers gives.
    fn format(&mut self, name: &str) -> u32 {
        if let Some(known) = self.formats.get(name) {
            return *known;
        }
        let index = match self.code_of(name, true) {
            Some(code) => {
                self.book.formats.push(Format::read(&code));
                let index = self.book.formats.len() as u32 - 1;
                if code.contains('[') && self.data.values().any(|data| data.colour.is_some()) {
                    self.coloured.insert(index);
                }
                index
            }
            None => 0,
        };
        self.formats.insert(name.to_string(), index);
        index
    }

    /// All a style of a family says, with what it takes from the ones
    /// before it.
    fn look(&self, family: usize, name: Option<&str>) -> Look {
        let mut chain = Vec::new();
        let mut at = name;
        while let Some(look) = at.and_then(|name| self.looks[family].get(name)) {
            chain.push(look);
            at = look.parent.as_deref();
            if chain.len() > 16 {
                break;
            }
        }
        let mut whole = self.usual[family].clone();
        for look in chain.into_iter().rev() {
            whole.take(look);
            whole.hidden = look.hidden;
            whole.tab = look.tab;
        }
        whole
    }

    /// The place in the workbook of the look a style gives a cell.
    fn cell_style(&mut self, name: &str) -> u32 {
        if let Some(known) = self.cell_styles.get(name) {
            return *known;
        }
        let look = self.look(CELL, Some(name));
        let font = look.pen.over(&self.book.fonts[0]);
        let across = match (look.fixed, look.across) {
            (Some(false), _) | (None, Some(Across::Left)) => Across::General,
            (_, across) => across.unwrap_or_default(),
        };
        let style = Style {
            font: self.book.font_like(font),
            format: look.data.as_deref().map_or(0, |data| self.format(data)),
            fill: look.fill.flatten(),
            edges: look.edges.map(Option::unwrap_or_default),
            across,
            down: look.down.unwrap_or_default(),
            indent: look.indent.unwrap_or(0),
            wraps: look.wraps.unwrap_or(false),
            shrinks: look.shrinks.unwrap_or(false),
        };
        let index = self.book.style_like(style, &mut self.style_keys);
        self.cell_styles.insert(name.to_string(), index);
        index
    }

    fn shows(&self, style: u32) -> bool {
        self.book.style(style).shows_when_empty()
    }

    fn keep_look(&mut self) {
        if let Some((family, name, look)) = self.open_look.take() {
            match name {
                Some(name) => {
                    self.looks[family].insert(name, look);
                }
                None => self.usual[family] = look,
            }
        }
    }

    fn end_cell(&mut self) {
        let Some(open) = &mut self.sheet else {
            return;
        };
        let Some(stands) = open.cell.take() else {
            return;
        };
        open.taking = false;
        let first = open.column.min(COLUMNS - 1);
        let copies = stands.copies.min(COLUMNS - first);
        open.column = open.column.saturating_add(stands.copies).min(COLUMNS);
        let text = std::mem::take(&mut open.text);
        let runs = std::mem::take(&mut open.runs);
        open.fonts.clear();
        if open.hidden {
            return;
        }
        let row = open.row;
        let sheet = &mut self.known[open.at].sheet;
        if stands.covered {
            if open.passing {
                return;
            }
            // A cell under a merged one has the look of that one.
            let under = open.merges.iter().find(|(merge, _)| {
                (merge[0]..=merge[2]).contains(&first) && (merge[1]..=merge[3]).contains(&row)
            });
            if let Some((merge, style)) = under {
                for column in first..=merge[2].min(first + copies - 1) {
                    open.cells.push(Cell {
                        column,
                        style: *style,
                        value: Value::Blank,
                    });
                }
            }
            return;
        }
        let mut style = stands.style;
        if (stands.wide > 1 || stands.tall > 1) && sheet.merged.len() < MOST_MERGED {
            let merge = [
                first,
                row,
                first.saturating_add(stands.wide - 1).min(COLUMNS - 1),
                row.saturating_add(stands.tall - 1).min(ROWS - 1),
            ];
            // One of a row that was read before is known already.
            if row > open.before || (row == open.before && !sheet.merged.contains(&merge)) {
                sheet.merged.push(merge);
            }
            if self.book.style(style).shows_when_empty() {
                open.merges.push((merge, style));
            }
        }
        if open.passing {
            return;
        }
        let text = text.trim_end_matches([' ', '\n']);
        let value = match (stands.kind, text.is_empty()) {
            (Kind::Error, false) => Value::Error(kept(text).into()),
            (Kind::Number | Kind::Date | Kind::Time | Kind::Bool, false) => {
                Value::Figure(kept(text).into())
            }
            (Kind::Number, true) => stands.number.map_or(Value::Blank, Value::Number),
            (Kind::Date | Kind::Time, true) => {
                let written = stands.written.as_deref().unwrap_or_default();
                let dated = self.book.format(self.book.style(style).format).is_date();
                let counted = if stands.kind == Kind::Date {
                    moment(written)
                } else {
                    length(written)
                };
                match counted.filter(|_| dated) {
                    Some(number) => Value::Number(number),
                    None if written.is_empty() => Value::Blank,
                    None => Value::Figure(written.replace('T', " ").into()),
                }
            }
            (Kind::Bool, true) => match stands.written.as_deref() {
                Some("true") => Value::Bool(true),
                Some("false") => Value::Bool(false),
                _ => Value::Blank,
            },
            (_, false) if !runs.is_empty() && self.texts < MOST_TEXTS => {
                self.book.texts.push(Text {
                    text: kept(text).into(),
                    runs: runs.into(),
                });
                self.texts += 1;
                Value::Shared(self.texts - 1)
            }
            (_, false) => Value::Text(kept(text).into()),
            (_, true) => match stands
                .written
                .as_deref()
                .filter(|written| !written.is_empty())
            {
                Some(written) => Value::Text(kept(written).into()),
                None => Value::Blank,
            },
        };
        // The colour a format gives a number is not in the text the file
        // keeps of it.
        if let (Value::Figure(_), Some(number)) = (&value, stands.number) {
            let look = self.book.style(style);
            if self.coloured.contains(&look.format)
                && let Some(tint) = self
                    .book
                    .format(look.format)
                    .number(number, false, self.locale)
                    .colour
            {
                style = match self.tinted.get(&(style, tint)) {
                    Some(known) => *known,
                    None => {
                        let mut look = look.clone();
                        let font = Font {
                            colour: tint,
                            ..self.book.font(look.font).clone()
                        };
                        look.font = self.book.font_like(font);
                        let index = self.book.style_like(look, &mut self.style_keys);
                        self.tinted.insert((style, tint), index);
                        index
                    }
                };
            }
        }
        // A text of several lines shows them all, whatever its cell says.
        if text.contains('\n') && !self.book.style(style).wraps {
            style = match self.wrapped.get(&style) {
                Some(known) => *known,
                None => {
                    let look = Style {
                        wraps: true,
                        ..self.book.style(style).clone()
                    };
                    let index = self.book.style_like(look, &mut self.style_keys);
                    self.wrapped.insert(style, index);
                    index
                }
            };
        }
        let blank = value == Value::Blank;
        if blank && !self.book.style(style).shows_when_empty() {
            return;
        }
        let copies = if blank {
            copies.min(MOST_BLANK_RUN)
        } else {
            copies
        };
        for column in first..first + copies {
            open.cells.push(Cell {
                column,
                style,
                value: value.clone(),
            });
        }
    }

    fn end_row(&mut self) {
        self.end_cell();
        let Some(open) = &mut self.sheet else {
            return;
        };
        if !std::mem::take(&mut open.in_row) {
            return;
        }
        let first = open.row.min(ROWS - 1);
        let repeated = open.repeated.min(ROWS - first);
        open.row = open.row.saturating_add(open.repeated).min(ROWS);
        open.column = 0;
        let cells = std::mem::take(&mut open.cells);
        let next = open.row;
        open.merges.retain(|(merge, _)| merge[3] >= next);
        let known = &mut self.known[open.at];
        known.passed = known.passed.max(next);
        if open.hidden || (cells.is_empty() && open.row_shows.is_none()) {
            return;
        }
        let said = cells.iter().any(|cell| cell.value != Value::Blank);
        let copies = if said {
            repeated
        } else {
            repeated.min(MOST_BLANK_ROWS)
        };
        let mut row = Row {
            index: first + copies - 1,
            style: open.row_shows,
            cells,
        };
        Sheet::reach(&mut known.seen, &row);
        if self.short.is_some() {
            return;
        }
        // Of the copies of a row, those the view may come to soon.
        let end = (first + copies).min(self.upto.max(first + 1));
        for index in first.max(self.from)..end {
            row.index = index;
            self.rows.push(row.clone());
        }
        if end < first + copies {
            self.short = Some(end);
        }
    }

    /// Hands over the rows read of a sheet, which are all there is of it
    /// to before `end`.
    fn hand(&mut self, at: usize, end: u32) {
        let end = self.short.unwrap_or(end);
        if end > self.read_to {
            let rows = std::mem::take(&mut self.rows);
            self.handed.push((at, rows, self.read_to, end));
            self.read_to = end;
        }
    }

    fn end_table(&mut self) {
        self.past = false;
        self.skip = None;
        let Some(open) = self.sheet.take() else {
            return;
        };
        let known = &mut self.known[open.at];
        known.passed = ROWS;
        known.listed = true;
        known.whole |= open.all && self.short.is_none();
        known.changed = true;
        self.hand(open.at, u32::MAX);
    }

    /// Leaves the sheet that is open for another one, or for other rows
    /// of it: the rest of it is passed over.
    fn leave(&mut self) {
        if self.sheet.take().is_some() {
            self.past = true;
        }
        self.skip = None;
        self.rows.clear();
        self.short = None;
    }

    /// Starts over at the start of the part.
    fn rewind(&mut self) {
        self.leave();
        self.past = false;
        self.tables = 0;
        self.in_body = false;
        self.to_body = true;
        self.open_look = None;
        self.open_data = None;
        self.item = None;
    }

    /// Goes on in the open sheet for rows further down: the ones before
    /// them are read and let go.
    fn ahead(&mut self, first: u32) {
        if let Some(open) = &mut self.sheet {
            open.all = false;
        }
        self.rows.clear();
        (self.from, self.read_to) = (first, first);
    }

    /// What is said of how the file was last looked at.
    fn setting(&mut self, value: &str) {
        let Some(item) = &self.item else {
            return;
        };
        let value = value.trim();
        match (&self.entry, item.as_str()) {
            (None, "ActiveTable") => self.active = Some(value.to_string()),
            (Some(entry), item) => {
                let view = self.views.entry(entry.clone()).or_default();
                let count = || value.parse::<u32>().unwrap_or(0);
                match item {
                    "HorizontalSplitMode" => view.frozen[0].0 = value == "2",
                    "VerticalSplitMode" => view.frozen[1].0 = value == "2",
                    "HorizontalSplitPosition" => view.frozen[0].1 = count(),
                    "VerticalSplitPosition" => view.frozen[1].1 = count(),
                    "ShowGrid" => view.lines = Some(value != "false"),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Notes a sheet that was not known: its name, its tab and how it
    /// was last looked at.
    fn list(&mut self, attributes: &str, look: &Look) {
        let name = attribute(attributes, "table:name").unwrap_or_default();
        let mut sheet = Sheet::new(
            name.into_owned(),
            Axis::new(self.usual[COLUMN].size.unwrap_or(85.)),
            Axis::new(self.usual[ROW].size.unwrap_or(17.)),
        );
        sheet.tab = look.tab;
        if let Some(view) = self.views.get(&sheet.name) {
            let frozen = |(frozen, at): (bool, u32)| if frozen { at } else { 0 };
            // Never more than is there.
            sheet.frozen = (
                frozen(view.frozen[0]).min(COLUMNS / 2),
                frozen(view.frozen[1]).min(ROWS / 2),
            );
            sheet.lines = view.lines.unwrap_or(true);
        }
        self.known.push(Known {
            sheet,
            passed: 0,
            listed: false,
            seen: (0, 0),
            whole: false,
            counted: 0,
            changed: true,
        });
    }

    /// The place among the sheets of one that opens, which is noted when
    /// it is new. `None` for one that is hidden or past the most that show.
    fn table(&mut self, attributes: &str, at: usize) -> Option<usize> {
        let look = self.look(TABLE, attribute(attributes, "table:style-name").as_deref());
        if look.hidden {
            return None;
        }
        self.found = self.found.max(at + 1);
        if at >= MOST_SHEETS {
            return None;
        }
        if at == self.known.len() {
            self.list(attributes, &look);
        }
        Some(at)
    }

    fn open_table(&mut self, attributes: &str) {
        // Passed over, unless it is the one to read.
        self.past = true;
        let at = self.table(attributes, self.tables);
        // A hidden one has no place among the sheets.
        self.tables += usize::from(at.is_some() || self.tables >= MOST_SHEETS);
        let Some(at) = at else {
            return;
        };
        let Some(known) = self.known.get(at) else {
            return;
        };
        let wanted = match &self.want {
            Want::Last => self
                .active
                .as_ref()
                .is_none_or(|active| *active == known.sheet.name),
            Want::First => true,
            Want::At(wanted) => *wanted == at,
        };
        if !wanted {
            return;
        }
        if self.want != Want::At(at) {
            self.want = Want::At(at);
            self.book.on = at;
        }
        self.past = false;
        self.rows.clear();
        self.read_to = self.from;
        self.short = None;
        self.sheet = Some(Open {
            at,
            before: known.passed,
            listed: known.listed,
            all: self.from == 0,
            passing: false,
            column_styles: Vec::new(),
            column: 0,
            row: 0,
            in_row: false,
            repeated: 1,
            hidden: false,
            row_style: None,
            row_shows: None,
            cells: Vec::new(),
            cell: None,
            text: String::new(),
            lines: 0,
            taking: false,
            runs: Vec::new(),
            fonts: Vec::new(),
            merges: Vec::new(),
            frame: None,
        });
    }

    /// An element inside a sheet.
    fn in_table(&mut self, name: &str, attributes: &str, closed: bool) {
        let Some(open) = &mut self.sheet else {
            return;
        };
        let value = |name: &str| attribute(attributes, name);
        let times = |name: &str| number::<u32>(attributes, name).unwrap_or(1).max(1);
        let away = || {
            matches!(
                value("table:visibility").as_deref(),
                Some("collapse" | "filter")
            )
        };
        if name.starts_with("draw:") {
            let length = |name: &str| value(name).and_then(|length| pixels(&length));
            match name {
                "draw:frame" if !closed && open.frame.is_none() => {
                    // A picture in a cell is placed from the corner of it.
                    let sheet = &self.known[open.at].sheet;
                    let (left, top) = if open.in_row {
                        (
                            sheet.columns.start(open.column.min(COLUMNS)),
                            sheet.rows.start(open.row.min(ROWS)),
                        )
                    } else {
                        (0., 0.)
                    };
                    open.frame = Some([
                        left + f64::from(length("svg:x").unwrap_or(0.)),
                        top + f64::from(length("svg:y").unwrap_or(0.)),
                        f64::from(length("svg:width").unwrap_or(0.)),
                        f64::from(length("svg:height").unwrap_or(0.)),
                    ]);
                }
                "draw:image" => {
                    let file = value("xlink:href");
                    let sheet = &mut self.known[open.at].sheet;
                    if let (Some([x, y, wide, tall]), Some(file), false) =
                        (open.frame, file, self.flat)
                        && wide >= 1.
                        && tall >= 1.
                        && decodable(&file)
                        && sheet.pictures.len() < MOST_PICTURES
                    {
                        let part = file.trim_start_matches("./").to_string();
                        let share = (wide as f32 / 1920.).clamp(0.02, 1.);
                        let known = self
                            .book
                            .pictures
                            .iter()
                            .position(|known| known.part == part);
                        let picture = match known {
                            Some(index) => {
                                let known = &mut self.book.pictures[index];
                                known.share = known.share.max(share);
                                index
                            }
                            None => {
                                self.book.pictures.push(PictureFile {
                                    part,
                                    crop: [0.; 4],
                                    share,
                                });
                                self.book.pictures.len() - 1
                            }
                        };
                        let placed = Placed {
                            picture,
                            x,
                            y,
                            wide: wide as f32,
                            tall: tall as f32,
                        };
                        // The rows may be read more than once.
                        if !sheet.pictures.contains(&placed) {
                            sheet.pictures.push(placed);
                        }
                        // One picture a frame: the rest of it is other
                        // ways of drawing the same.
                        open.frame = Some([x, y, 0., 0.]);
                    }
                }
                _ if !closed && open.frame.is_none() => self.skip = Some((name.to_string(), 1)),
                _ => {}
            }
            return;
        }
        if open.frame.is_some() {
            return;
        }
        match name {
            // What is written beside a cell, what a cell held before a
            // change, and what another file said when it was last asked.
            "office:annotation"
            | "office:forms"
            | "table:tracked-changes"
            | "table:dde-links"
            | "table:table-source"
            | "table:scenario"
                if !closed =>
            {
                self.skip = Some((name.to_string(), 1));
            }
            "table:table-column" if !open.in_row => {
                let first = open.column.min(COLUMNS - 1);
                let last = first.saturating_add(times("table:number-columns-repeated") - 1);
                let last = last.min(COLUMNS - 1);
                open.column = last + 1;
                let hidden = away();
                let style = value("table:style-name");
                let cells = value("table:default-cell-style-name");
                let width = self.look(COLUMN, style.as_deref()).size;
                let cells = cells.map(|cells| self.cell_style(&cells));
                let shows = cells.filter(|cells| self.shows(*cells));
                let Some(open) = &mut self.sheet else {
                    return;
                };
                let sheet = &mut self.known[open.at].sheet;
                if hidden {
                    sheet.columns.set(first, last, 0.);
                } else if let Some(width) = width {
                    sheet.columns.set(first, last, width.round());
                }
                if let Some(cells) = cells {
                    open.column_styles.push((first, last, cells));
                }
                if let Some(shows) = shows
                    && !open.listed
                {
                    sheet.column_styles.push((first, last, shows));
                    sheet.column_styles.sort_by_key(|(first, _, _)| *first);
                }
            }
            "table:table-row" => {
                self.end_row();
                let style = value("table:style-name");
                let cells = value("table:default-cell-style-name");
                let height = self.look(ROW, style.as_deref()).size;
                let cells = cells.map(|cells| self.cell_style(&cells));
                let shows = cells.filter(|cells| self.shows(*cells));
                let Some(open) = &mut self.sheet else {
                    return;
                };
                open.in_row = true;
                open.column = 0;
                open.repeated = times("table:number-rows-repeated");
                open.hidden = away();
                open.row_style = cells;
                open.row_shows = shows;
                let first = open.row.min(ROWS - 1);
                let last = first.saturating_add(open.repeated - 1).min(ROWS - 1);
                open.passing = self.short.is_some() || last < self.from;
                let known = &mut self.known[open.at];
                known.listed = true;
                if open.hidden {
                    known.sheet.rows.set(first, last, 0.);
                } else if let Some(height) = height {
                    known.sheet.rows.set(first, last, height.round());
                }
                if closed {
                    self.end_row();
                }
            }
            "table:table-cell" | "table:covered-table-cell" if open.in_row => {
                self.end_cell();
                let kind = value("calcext:value-type")
                    .filter(|kind| kind == "error")
                    .or(value("office:value-type"))
                    .or(value("calcext:value-type"));
                let kind = match kind.as_deref() {
                    Some("float" | "percentage" | "currency") => Kind::Number,
                    Some("date") => Kind::Date,
                    Some("time") => Kind::Time,
                    Some("boolean") => Kind::Bool,
                    Some("string") => Kind::Text,
                    Some("error") => Kind::Error,
                    _ => Kind::None,
                };
                let written = match kind {
                    Kind::Date => value("office:date-value"),
                    Kind::Time => value("office:time-value"),
                    Kind::Bool => value("office:boolean-value"),
                    Kind::Text => value("office:string-value"),
                    _ => None,
                };
                let named = value("table:style-name");
                let Some(open) = &self.sheet else {
                    return;
                };
                let column = open.column;
                let from_column = || {
                    let after = open
                        .column_styles
                        .partition_point(|(first, _, _)| *first <= column);
                    let (_, last, style) = open.column_styles.get(after.checked_sub(1)?)?;
                    (column <= *last).then_some(*style)
                };
                let inherited = open.row_style.or_else(from_column);
                let style = match (named, inherited) {
                    (Some(named), _) => self.cell_style(&named),
                    (None, Some(inherited)) => inherited,
                    (None, None) => self.cell_style("Default"),
                };
                let Some(open) = &mut self.sheet else {
                    return;
                };
                open.cell = Some(Stands {
                    copies: times("table:number-columns-repeated"),
                    wide: times("table:number-columns-spanned"),
                    tall: times("table:number-rows-spanned"),
                    covered: name == "table:covered-table-cell",
                    kind,
                    number: number(attributes, "office:value"),
                    written: written.map(|written| written.into_owned()),
                    style,
                });
                open.text.clear();
                open.lines = 0;
                if closed {
                    self.end_cell();
                }
            }
            "text:p" | "text:h" if open.cell.is_some() => {
                if open.lines > 0 {
                    open.text.push('\n');
                }
                open.lines += 1;
                open.taking = !closed && !open.passing;
            }
            "text:s" if open.taking => {
                let spaces = number::<usize>(attributes, "text:c").unwrap_or(1);
                open.text.push_str(&" ".repeat(spaces.min(200)));
            }
            "text:tab" if open.taking => open.text.push(' '),
            "text:line-break" if open.taking => open.text.push('\n'),
            "text:span" if open.taking && !closed => {
                let pen = value("text:style-name")
                    .map(|style| self.look(TEXT, Some(&style)).pen)
                    .filter(|pen| *pen != Pen::default());
                let Some(open) = &mut self.sheet else {
                    return;
                };
                let font = match (pen, &open.cell) {
                    (Some(pen), Some(stands)) => {
                        let of_cell = self.book.font(self.book.style(stands.style).font);
                        let font = pen.over(of_cell);
                        self.book.font_like(font)
                    }
                    _ => open.fonts.last().copied().unwrap_or(OF_THE_CELL),
                };
                if font != open.fonts.last().copied().unwrap_or(OF_THE_CELL) {
                    open.runs.push((open.text.len() as u32, font));
                }
                open.fonts.push(font);
            }
            _ => {}
        }
    }

    fn open(&mut self, name: &str, attributes: &str, closed: bool) {
        if let Some((_, data)) = &mut self.open_data {
            match name {
                "number:text" | "number:currency-symbol" => self.literal = !closed,
                _ => data.read(name, attributes),
            }
            return;
        }
        if let Some((_, _, look)) = &mut self.open_look {
            look.read(name, attributes, &self.faces);
            return;
        }
        if self.sheet.is_some() {
            return self.in_table(name, attributes, closed);
        }
        let value = |name: &str| attribute(attributes, name).map(|value| value.into_owned());
        match name {
            "office:automatic-styles" | "office:master-styles" if self.named_only && !closed => {
                self.skip = Some((name.to_string(), 1));
            }
            "office:spreadsheet" => self.in_body = !closed,
            "table:table" if self.in_body && !closed => self.open_table(attributes),
            "style:font-face" => {
                let family = value("svg:font-family").and_then(|family| family_here(&family));
                if let (Some(name), Some(family)) = (value("style:name"), family) {
                    self.faces.insert(name, family);
                }
            }
            "style:style" | "style:default-style" => {
                let family = match value("style:family").as_deref() {
                    Some("table-cell") => CELL,
                    Some("table-column") => COLUMN,
                    Some("table-row") => ROW,
                    Some("table") => TABLE,
                    Some("text") => TEXT,
                    _ => return,
                };
                let named = name == "style:style";
                let name = value("style:name").filter(|_| named);
                if named && name.is_none() {
                    return;
                }
                let look = Look {
                    parent: value("style:parent-style-name"),
                    data: value("style:data-style-name"),
                    ..Look::default()
                };
                self.open_look = Some((family, name, look));
                if closed {
                    self.keep_look();
                }
            }
            "number:number-style"
            | "number:currency-style"
            | "number:percentage-style"
            | "number:date-style"
            | "number:time-style"
            | "number:boolean-style"
            | "number:text-style"
                if !closed =>
            {
                let data = Data {
                    percent: name == "number:percentage-style",
                    long: name == "number:time-style"
                        && value("number:truncate-on-overflow").as_deref() == Some("false"),
                    ..Data::default()
                };
                self.open_data = value("style:name").map(|name| (name, data));
            }
            "config:config-item-map-named" => {
                self.in_tables = !closed && value("config:name").as_deref() == Some("Tables");
            }
            "config:config-item-map-entry" if self.in_tables && !closed => {
                self.entry = value("config:name");
            }
            "config:config-item" if !closed => self.item = value("config:name"),
            _ => {}
        }
    }

    fn close(&mut self, name: &str) {
        if self.open_data.is_some() {
            match name {
                "number:text" | "number:currency-symbol" => self.literal = false,
                _ if name.ends_with("-style") => {
                    self.literal = false;
                    if let Some((name, data)) = self.open_data.take() {
                        self.data.insert(name, data);
                    }
                }
                _ => {}
            }
            return;
        }
        if self.open_look.is_some() {
            if matches!(name, "style:style" | "style:default-style") {
                self.keep_look();
            }
            return;
        }
        if let Some(open) = &mut self.sheet {
            if open.frame.is_some() {
                if name == "draw:frame" {
                    open.frame = None;
                }
                return;
            }
            match name {
                "text:p" | "text:h" => open.taking = false,
                "text:span" if open.taking => {
                    let before = open.fonts.pop();
                    let now = open.fonts.last().copied().unwrap_or(OF_THE_CELL);
                    if before.is_some_and(|before| before != now) {
                        open.runs.push((open.text.len() as u32, now));
                    }
                }
                "table:table-cell" | "table:covered-table-cell" => self.end_cell(),
                "table:table-row" => self.end_row(),
                "table:table" => {
                    self.end_row();
                    self.end_table();
                }
                _ => {}
            }
            return;
        }
        match name {
            "office:spreadsheet" => self.in_body = false,
            "config:config-item" => self.item = None,
            "config:config-item-map-entry" => self.entry = None,
            "config:config-item-map-named" => self.in_tables = false,
            _ => {}
        }
    }

    fn say(&mut self, text: &str) {
        if self.literal {
            if let Some((_, data)) = &mut self.open_data {
                data.say(text);
            }
        } else if self.item.is_some() {
            self.setting(text);
        } else if let Some(open) = &mut self.sheet
            && open.taking
            && open.frame.is_none()
        {
            collapsed(text, &mut open.text);
        }
    }

    fn read(&mut self, piece: &str) {
        let mut piece = piece;
        if self.to_body {
            // The styles before the body are read already.
            match piece.find("<office:body") {
                Some(body) => piece = &piece[body..],
                None => return,
            }
            self.to_body = false;
        }
        if self.past {
            // All that is asked of the rest of a sheet is where it ends.
            match piece.find("</table:table>") {
                Some(end) => piece = &piece[end..],
                None => return,
            }
        }
        'rows: loop {
            for token in Tokens::new(piece) {
                if self.past {
                    if token == Token::Close("table:table") {
                        self.end_table();
                    }
                    continue;
                }
                if let Some((skipped, depth)) = &mut self.skip {
                    match token {
                        Token::Open { name, closed, .. } if name == skipped && !closed => {
                            *depth += 1
                        }
                        Token::Close(name) if name == skipped => {
                            *depth -= 1;
                            if *depth == 0 {
                                self.skip = None;
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                match token {
                    Token::Open {
                        name,
                        attributes,
                        closed,
                    } => {
                        self.open(name, attributes, closed);
                        if name == "table:table-row"
                            && !closed
                            && let Some(end) = self.row_end(piece, attributes)
                        {
                            piece = &piece[end..];
                            continue 'rows;
                        }
                    }
                    Token::Close(name) => self.close(name),
                    Token::Text(text) => self.say(&decoded(text)),
                    Token::Raw(text) => self.say(text),
                }
            }
            break;
        }
    }

    /// Where the row that was just opened ends in this piece, when nothing
    /// of it is kept and it holds nothing but plain cells: a merged cell, a
    /// picture and a sheet inside a cell are noted even in a row passed
    /// over.
    fn row_end(&self, piece: &str, attributes: &str) -> Option<usize> {
        let open = self.sheet.as_ref()?;
        if !(open.in_row && open.passing) || self.skip.is_some() {
            return None;
        }
        let from =
            (attributes.as_ptr() as usize).checked_sub(piece.as_ptr() as usize)? + attributes.len();
        let inside = piece.get(from..)?;
        let end = inside.find("</table:table-row>")?;
        let inside = &inside[..end];
        ["spanned", "<draw:", "<table:table ", "<table:table>"]
            .iter()
            .all(|mark| !inside.contains(mark))
            .then_some(from + end)
    }

    /// Goes through a short part. The answer is whether it was not told to
    /// stop.
    fn part(&mut self, part: impl Read, stop: &AtomicBool) -> bool {
        let mut pieces = Pieces::new(part);
        while let Some(piece) = pieces.next() {
            self.read(piece);
            if stop.load(Ordering::Relaxed) {
                break;
            }
        }
        self.skip = None;
        self.open_look = None;
        self.open_data = None;
        self.item = None;
        !stop.load(Ordering::Relaxed)
    }

    /// Goes through a piece of the body by its tags alone, for the sheets
    /// it opens and how many rows of each hold something.
    fn scan(&mut self, piece: &str, seen: &mut Seen) {
        const TABLE: &str = "<table:table ";
        const ROW: &str = "<table:table-row";
        const END: &str = "</table:table>";
        let find = |tag: &str, from: usize| piece[from..].find(tag).map(|found| from + found);
        // A tag of a row, and not of what is named like one.
        let row_from = |mut from: usize| {
            loop {
                let found = find(ROW, from)?;
                from = found + ROW.len();
                if piece[from..].starts_with([' ', '>', '/']) {
                    return Some(found);
                }
            }
        };
        let (mut table, mut row, mut end) = (find(TABLE, 0), row_from(0), find(END, 0));
        let mut at = 0;
        loop {
            let next = [table, row, end].into_iter().flatten().min();
            let upto = next.unwrap_or(piece.len());
            // What stands before the next tag is of the open row.
            if seen.in_row && piece[at..upto].contains("<text:p") {
                seen.last = seen.row;
            }
            let Some(next) = next else {
                break;
            };
            let tag_end = piece[next..]
                .find('>')
                .map_or(piece.len(), |close| next + close + 1);
            if end == Some(next) {
                if let Some(index) = seen.open.take().flatten() {
                    self.count(index, seen.last);
                }
                seen.in_row = false;
                end = find(END, tag_end);
            } else if table == Some(next) {
                // A sheet inside a cell of another is of that one.
                if seen.open.is_none() {
                    let attributes = &piece[next + TABLE.len()..tag_end - 1];
                    let index = self.table(attributes, seen.tables);
                    seen.tables += usize::from(index.is_some() || seen.tables >= MOST_SHEETS);
                    seen.open = Some(index);
                    (seen.row, seen.last, seen.in_row) = (0, 0, false);
                }
                table = find(TABLE, tag_end);
            } else {
                let attributes = &piece[next + ROW.len()..tag_end - 1];
                let copies = if attributes.contains("rows-repeated") {
                    number::<u32>(attributes, "table:number-rows-repeated").unwrap_or(1)
                } else {
                    1
                };
                seen.row = seen.row.saturating_add(copies.max(1)).min(ROWS);
                seen.in_row = true;
                row = row_from(tag_end);
            }
            at = tag_end;
        }
        if let Some(Some(index)) = seen.open {
            self.count(index, seen.last);
        }
    }

    /// Notes how many rows of a sheet hold something, by their tags.
    fn count(&mut self, index: usize, rows: u32) {
        if let Some(known) = self.known.get_mut(index)
            && known.counted < rows
        {
            known.counted = rows;
            known.changed = true;
        }
    }
}

/// Where the reader that goes by the tags alone is.
#[derive(Default)]
struct Seen {
    /// How many sheets that are not hidden it came to.
    tables: usize,
    /// The open one: its place among the sheets, when it has one.
    open: Option<Option<usize>>,
    /// The row after the open one, and the one after the last that holds
    /// something.
    row: u32,
    last: u32,
    in_row: bool,
}

/// An OpenDocument spreadsheet as it is read: a step at a time, what the
/// view asks.
struct Workbook {
    reading: Reading<'static>,
    origin: Origin,
    /// Where the body is in the zip. A file that is one XML document is
    /// its own body.
    spot: Option<Spot>,
    /// The reader of the rows, and whether it is at the end of the part.
    body: Option<Pieces<Part>>,
    ended: bool,
    /// The reader that goes through the part behind it.
    scout: Option<(Pieces<Part>, Seen)>,
    scouted: bool,
}

impl Workbook {
    fn open(
        origin: Origin,
        flat: bool,
        locale: &'static Locale,
        stop: &AtomicBool,
    ) -> Result<Option<Workbook>, Locked> {
        let mut reading = Reading::new(locale, flat);
        let mut spot = None;
        if !flat {
            let Some(mut zip) = origin.open().and_then(|file| ZipArchive::new(file).ok()) else {
                return Ok(None);
            };
            // A file with a password says how each part is locked, or is
            // one locked part.
            let mut manifest = Vec::new();
            if let Ok(part) = zip.by_name("META-INF/manifest.xml") {
                let _ = part.take(4 << 20).read_to_end(&mut manifest);
            }
            if zip.by_name("encrypted-package").is_ok()
                || text_of(&manifest).contains("encryption-data")
            {
                return Err(Locked);
            }
            if let Ok(part) = zip.by_name("settings.xml") {
                reading.part(part.take(MOST_SETTINGS), stop);
            }
            if let Ok(part) = zip.by_name("styles.xml") {
                reading.named_only = true;
                reading.part(part, stop);
                reading.named_only = false;
            }
            spot = self::spot(&mut zip, "content.xml");
            if spot.is_none() {
                return Ok(None);
            }
        }
        Ok(Some(Workbook {
            reading,
            origin,
            spot,
            body: None,
            ended: false,
            scout: None,
            scouted: false,
        }))
    }

    /// The body from its start.
    fn body(&self) -> Option<Pieces<Part>> {
        let part: Part = match self.spot {
            Some(spot) => self.origin.part(spot)?,
            None => Box::new(self.origin.open()?),
        };
        Some(Pieces::new(part))
    }

    /// Hands over what the readers found since the last time.
    fn hand(&mut self, out: &mut Out) {
        let reading = &mut self.reading;
        reading.book.more = reading.found.saturating_sub(MOST_SHEETS);
        out.lists(&mut reading.book);
        for (at, known) in reading.known.iter_mut().enumerate() {
            if std::mem::take(&mut known.changed) {
                out.sheet(at, known.look());
            }
        }
        for (at, rows, first, end) in reading.handed.drain(..) {
            out.rows(at, rows, first, end);
        }
    }

    /// Has the reader of the rows be where it can go on to the rows of a
    /// sheet from `first`.
    fn aim(&mut self, sheet: usize, first: u32, end: u32) {
        let reading = &mut self.reading;
        reading.upto = end.saturating_add(AFTER);
        let open = reading.sheet.as_ref().map(|open| open.at);
        if open == Some(sheet) && reading.want == Want::At(sheet) {
            if reading.short.is_none() && first >= reading.read_to {
                if first > reading.read_to.saturating_add(NEAR) {
                    reading.ahead(first);
                }
                return;
            }
        } else if !self.ended && sheet >= reading.tables {
            // It is further on in the part.
            reading.leave();
            if reading.want != Want::At(sheet) || reading.from > first {
                (reading.want, reading.from) = (Want::At(sheet), first);
            }
            return;
        }
        // Back to the start: the rows are behind, or the sheet is.
        reading.rewind();
        reading.want = Want::At(sheet);
        reading.from = first.saturating_sub(BEFORE);
        self.body = None;
        self.ended = false;
    }

    /// Takes the reader of the rows a piece further. Whether there was one.
    fn read_on(&mut self, out: &mut Out) -> bool {
        if self.body.is_none() && !self.ended {
            self.body = self.body();
        }
        let reading = &mut self.reading;
        let Some(piece) = self.body.as_mut().and_then(Pieces::next) else {
            // A file cut short leaves its last sheet open.
            reading.end_row();
            reading.end_table();
            self.ended = true;
            self.hand(out);
            return false;
        };
        reading.read(piece);
        if let Some(open) = &reading.sheet {
            let (at, row) = (open.at, open.row);
            reading.known[at].changed = true;
            reading.hand(at, row);
        }
        self.hand(out);
        true
    }

    /// Goes a piece further through the part behind the reader of the
    /// rows. Whether there was something left to look for.
    fn look_on(&mut self, out: &mut Out) -> bool {
        if self.scouted {
            return false;
        }
        if self.scout.is_none() {
            self.scout = self.body().map(|body| (body, Seen::default()));
        }
        let piece = self.scout.as_mut().and_then(|(body, seen)| {
            let piece = body.next()?;
            Some((piece, seen))
        });
        match piece {
            Some((piece, seen)) => self.reading.scan(piece, seen),
            None => {
                self.scouted = true;
                self.scout = None;
            }
        }
        self.hand(out);
        true
    }
}

impl Source for Workbook {
    fn step(&mut self, ask: Option<Ask>, out: &mut Out) -> Step {
        let ask = ask.or(match self.reading.want {
            Want::At(sheet) => Some(Ask {
                sheet,
                first: 0,
                last: 60,
                end: false,
            }),
            _ => None,
        });
        let Some(ask) = ask else {
            // The sheet the file was last on is yet to be found.
            if !self.read_on(out) {
                if self.reading.known.is_empty() || self.reading.want == Want::First {
                    return Step::Nothing;
                }
                // It is not there: the first one, then.
                self.reading.rewind();
                self.reading.want = Want::First;
                (self.body, self.ended) = (None, false);
            }
            return Step::More;
        };
        if ask.sheet >= self.reading.known.len() {
            return Step::Rest;
        }
        if let Some((first, end)) = out.missing(ask) {
            // For a view that stays at the end of the sheet, where it ends
            // is found first: every row on the way there would otherwise
            // be read for it, as the last one known of moves on.
            if ask.end && !self.scouted && self.look_on(out) {
                return Step::More;
            }
            self.aim(ask.sheet, first, end);
            if !self.read_on(out) && out.missing(ask).is_some_and(|gap| gap.0 == first) {
                // The part ends before them: there is nothing there.
                out.rows(ask.sheet, Vec::new(), first, u32::MAX);
            }
            return Step::More;
        }
        if self.look_on(out) {
            Step::Behind
        } else {
            Step::Rest
        }
    }
}

/// The workbook of a file whose name says it is one, read as far as its
/// first rows. `None` when the file is not what its name says, or when
/// told to stop.
pub fn read(path: &Path, stop: &AtomicBool) -> Result<Option<Feed>, Locked> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let flat = match extension.as_deref() {
        Some("ods" | "ots") => false,
        Some("fods") => true,
        _ => return Ok(None),
    };
    let origin = Origin::File(path.to_path_buf());
    let book = Workbook::open(origin, flat, Locale::here(), stop)?;
    Ok(book.and_then(|book| Feed::start(book, stop)))
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use super::*;

    /// A file as it is read: its first rows are there.
    fn feed(origin: Origin, flat: bool) -> Result<Option<Feed>, Locked> {
        let stop = AtomicBool::new(false);
        let locale: &'static Locale = Box::leak(Box::new(Locale::english()));
        let book = Workbook::open(origin, flat, locale, &stop)?;
        Ok(book.and_then(|book| Feed::start(book, &stop)))
    }

    fn zipped(parts: &[(&str, &[u8])]) -> Origin {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in parts {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        Origin::Held(zip.finish().unwrap().into_inner().into())
    }

    fn read_parts(parts: &[(&str, &[u8])]) -> Result<Option<Book>, Locked> {
        Ok(feed(zipped(parts), false)?.map(|feed| feed.whole()))
    }

    const STYLES: &str = r##"<office:document-styles><office:font-face-decls>
        <style:font-face style:name="Body" svg:font-family="'Liberation Sans'"/></office:font-face-decls>
        <office:styles>
        <style:default-style style:family="table-cell"><style:text-properties style:font-name="Body" fo:font-size="10pt"/></style:default-style>
        <number:number-style style:name="N0"><number:number number:min-integer-digits="1"/></number:number-style>
        <style:style style:name="Default" style:family="table-cell"/>
        <style:style style:name="Heading" style:family="table-cell" style:parent-style-name="Default">
          <style:table-cell-properties fo:background-color="#ffcc00" fo:border-bottom="1.5pt solid #333333"/>
          <style:text-properties fo:font-weight="bold" fo:font-size="12pt" fo:color="#102030"/></style:style>
        </office:styles>
        <office:automatic-styles><style:style style:name="ce1" style:family="table-cell">
          <style:table-cell-properties fo:background-color="#000000"/></style:style></office:automatic-styles>
        </office:document-styles>"##;

    fn content(styles: &str, body: &str) -> String {
        format!(
            r#"<office:document-content><office:automatic-styles>{styles}</office:automatic-styles>
            <office:body><office:spreadsheet>{body}</office:spreadsheet></office:body></office:document-content>"#
        )
    }

    fn book(styles: &str, body: &str) -> Book {
        read_parts(&[
            ("styles.xml", STYLES.as_bytes()),
            ("content.xml", content(styles, body).as_bytes()),
        ])
        .unwrap()
        .unwrap()
    }

    fn said(sheet: &Sheet) -> Vec<(u32, Vec<(u32, Value)>)> {
        sheet
            .filled
            .iter()
            .map(|row| {
                let cells = row
                    .cells
                    .iter()
                    .map(|cell| (cell.column, cell.value.clone()))
                    .collect();
                (row.index, cells)
            })
            .collect()
    }

    #[test]
    fn a_cell_shows_the_text_the_file_keeps_of_it() {
        let book = book(
            "",
            r#"<table:table table:name="One"><table:table-column table:number-columns-repeated="4"/>
            <table:table-row>
              <table:table-cell office:value-type="string"><text:p>Name</text:p></table:table-cell>
              <table:table-cell office:value-type="float" office:value="1234.5"><text:p>1.234,50 €</text:p></table:table-cell>
              <table:table-cell table:number-columns-repeated="2"/>
              <table:table-cell office:value-type="date" office:date-value="2024-03-15"><text:p>15/03/24</text:p></table:table-cell>
            </table:table-row>
            <table:table-row table:number-rows-repeated="3"/>
            <table:table-row>
              <table:table-cell office:value-type="float" office:value="2" table:number-columns-repeated="3"><text:p>2</text:p></table:table-cell>
              <table:table-cell office:value-type="string"><text:p>two  <text:s text:c="2"/>lines</text:p><text:p>here<text:line-break/>too</text:p>
                <office:annotation><text:p>a note</text:p></office:annotation></table:table-cell>
              <table:table-cell office:value-type="boolean" office:boolean-value="true"/>
              <table:table-cell office:value-type="string" calcext:value-type="error"><text:p>#DIV/0!</text:p></table:table-cell>
              <table:table-cell office:value-type="float" office:value="0.5"/>
            </table:table-row></table:table>"#,
        );
        let sheet = &book.sheets[0];
        assert_eq!(sheet.name, "One");
        assert_eq!(
            said(sheet),
            [
                (
                    0,
                    vec![
                        (0, Value::Text("Name".into())),
                        (1, Value::Figure("1.234,50 €".into())),
                        (4, Value::Figure("15/03/24".into())),
                    ]
                ),
                (
                    4,
                    vec![
                        (0, Value::Figure("2".into())),
                        (1, Value::Figure("2".into())),
                        (2, Value::Figure("2".into())),
                        (3, Value::Text("two   lines\nhere\ntoo".into())),
                        (4, Value::Bool(true)),
                        (5, Value::Error("#DIV/0!".into())),
                        (6, Value::Number(0.5)),
                    ]
                ),
            ]
        );
        assert_eq!(sheet.used, (7, 5));
        // A text of several lines shows them all.
        let lines = sheet.filled[1].cells[3].style;
        assert!(book.style(lines).wraps);
        // The font is the one the file calls by its own name, as this
        // machine has it.
        let font = book.font(book.style(sheet.filled[0].cells[0].style).font);
        assert_eq!((font.family.as_deref(), font.size), (Some("Arial"), 10.));
    }

    #[test]
    fn a_cell_takes_its_look_from_its_style_and_the_ones_before_it() {
        let book = book(
            r##"<style:style style:name="co1" style:family="table-column"><style:table-column-properties style:column-width="2.54cm"/></style:style>
            <style:style style:name="ro1" style:family="table-row"><style:table-row-properties style:row-height="0.75in"/></style:style>
            <style:style style:name="ta1" style:family="table"><style:table-properties table:display="true" tableooo:tab-color="#00ff00"/></style:style>
            <style:style style:name="ta2" style:family="table"><style:table-properties table:display="false"/></style:style>
            <style:style style:name="T1" style:family="text"><style:text-properties fo:font-style="italic"/></style:style>
            <style:style style:name="ce1" style:family="table-cell" style:parent-style-name="Heading">
              <style:table-cell-properties style:text-align-source="fix" style:vertical-align="middle" fo:wrap-option="wrap" fo:border="0.74pt solid #ff0000" fo:border-left="none"/>
              <style:paragraph-properties fo:text-align="center"/>
              <style:text-properties fo:font-size="14pt" style:text-underline-style="solid"/></style:style>
            <style:style style:name="ce2" style:family="table-cell"><style:paragraph-properties fo:text-align="start"/></style:style>"##,
            r#"<table:table table:name="Away" table:style-name="ta2"><table:table-row><table:table-cell office:value-type="string"><text:p>x</text:p></table:table-cell></table:table-row></table:table>
            <table:table table:name="Shown" table:style-name="ta1">
            <table:table-column table:style-name="co1" table:number-columns-repeated="2"/>
            <table:table-column table:visibility="collapse"/>
            <table:table-column table:default-cell-style-name="ce1"/>
            <table:table-row table:style-name="ro1">
              <table:table-cell table:style-name="ce1" office:value-type="string"><text:p>plain <text:span text:style-name="T1">slanted</text:span> plain</text:p></table:table-cell>
              <table:table-cell table:style-name="ce2" office:value-type="float" office:value="1"><text:p>1</text:p></table:table-cell>
              <table:table-cell/>
              <table:table-cell office:value-type="string"><text:p>by the column</text:p></table:table-cell>
            </table:table-row>
            <table:table-row table:visibility="filter"><table:table-cell office:value-type="string"><text:p>hidden</text:p></table:table-cell></table:table-row>
            </table:table>"#,
        );
        assert_eq!(book.sheets.len(), 1);
        let sheet = &book.sheets[0];
        assert_eq!(
            (sheet.name.as_str(), sheet.tab),
            ("Shown", Some(0x00ff_00ff))
        );
        let widths: Vec<f32> = (0..5).map(|column| sheet.columns.size(column)).collect();
        assert_eq!(widths, [96., 96., 0., 85., 85.]);
        assert_eq!((sheet.rows.size(0), sheet.rows.size(1)), (72., 0.));
        assert_eq!(sheet.filled.len(), 1);
        let cells = &sheet.filled[0].cells;
        let style = book.style(cells[0].style);
        assert_eq!(style.fill, Some(0xffcc_00ff));
        assert_eq!(
            (style.across, style.down, style.wraps),
            (Across::Centre, Down::Middle, true)
        );
        let red = Edge {
            line: Line::Thin,
            colour: 0xff00_00ff,
        };
        assert_eq!(style.edges, [Edge::default(), red, red, red]);
        let font = book.font(style.font);
        assert_eq!(
            (font.size, font.bold, font.underline, font.colour),
            (14., true, true, 0x1020_30ff)
        );
        // The part in a font of its own.
        let Value::Shared(text) = cells[0].value else {
            panic!("{:?}", cells[0].value);
        };
        let text = &book.texts[text as usize];
        assert_eq!(&*text.text, "plain slanted plain");
        assert_eq!(text.runs.len(), 2);
        assert_eq!((text.runs[0].0, text.runs[1]), (6, (13, OF_THE_CELL)));
        assert!(book.font(text.runs[0].1).italic && book.font(text.runs[0].1).bold);
        // A side that is the one of every text is no side of its own.
        assert_eq!(book.style(cells[1].style).across, Across::General);
        // A cell that names no style has the one of its column.
        assert_eq!(cells[2].column, 3);
        assert_eq!(cells[2].style, cells[0].style);
        assert_eq!(sheet.column_style(3), Some(cells[0].style));
        // The styles a part makes up for itself are not another part's.
        assert_ne!(style.fill, Some(0x0000_00ff));
    }

    #[test]
    fn merged_cells_repeats_and_what_is_frozen() {
        let settings = r#"<office:document-settings><office:settings><config:config-item-set config:name="ooo:view-settings">
            <config:config-item-map-indexed config:name="Views"><config:config-item-map-entry>
            <config:config-item-map-named config:name="Tables"><config:config-item-map-entry config:name="Two">
              <config:config-item config:name="HorizontalSplitMode" config:type="short">2</config:config-item>
              <config:config-item config:name="VerticalSplitMode" config:type="short">2</config:config-item>
              <config:config-item config:name="HorizontalSplitPosition" config:type="int">1</config:config-item>
              <config:config-item config:name="VerticalSplitPosition" config:type="int">3</config:config-item>
              <config:config-item config:name="ShowGrid" config:type="boolean">false</config:config-item>
            </config:config-item-map-entry></config:config-item-map-named>
            <config:config-item config:name="ActiveTable" config:type="string">Two</config:config-item>
            <config:config-item config:name="ShowGrid" config:type="boolean">true</config:config-item>
            </config:config-item-map-entry></config:config-item-map-indexed></config:config-item-set></office:settings></office:document-settings>"#;
        let body = r##"<table:table table:name="One"><table:table-row><table:table-cell office:value-type="string"><text:p>a</text:p></table:table-cell></table:table-row></table:table>
            <table:table table:name="Two">
            <table:table-row>
              <table:table-cell table:style-name="box" table:number-columns-spanned="2" table:number-rows-spanned="2" office:value-type="string"><text:p>wide</text:p></table:table-cell>
              <table:covered-table-cell/>
              <table:table-cell table:style-name="box" table:number-columns-repeated="16382"/>
            </table:table-row>
            <table:table-row><table:covered-table-cell table:number-columns-repeated="2"/></table:table-row>
            <table:table-row table:number-rows-repeated="1048000" table:default-cell-style-name="box"/>
            <table:table-row table:number-rows-repeated="5"><table:table-cell office:value-type="float" office:value="7"><text:p>7</text:p></table:table-cell></table:table-row>
            </table:table>"##;
        let styles = r##"<style:style style:name="box" style:family="table-cell"><style:table-cell-properties fo:border="2.5pt double #000000"/></style:style>"##;
        let feed = feed(
            zipped(&[
                ("settings.xml", settings.as_bytes()),
                ("styles.xml", STYLES.as_bytes()),
                ("content.xml", content(styles, body).as_bytes()),
            ]),
            false,
        )
        .unwrap()
        .unwrap();
        let book = feed.whole();
        // Of a row that stands for five a million rows down, one copy is
        // kept until the view goes there.
        assert_eq!(
            book.sheets[1].filled.len(),
            2 + MOST_BLANK_ROWS as usize + 1
        );
        feed.rows(1, 1_048_000, 1_048_020);
        let book = feed.book().clone();
        assert_eq!(book.on, 1);
        assert!(book.sheets[0].lines && book.sheets[0].frozen == (0, 0));
        let sheet = &book.sheets[1];
        assert_eq!((sheet.frozen, sheet.lines), ((1, 3), false));
        assert_eq!(sheet.merged, [[0, 0, 1, 1]]);
        // The cells under the merged one have its lines, and a cell that
        // holds nothing and stands for thousands is kept a few times.
        let columns = |row: usize| -> Vec<u32> {
            sheet.filled[row]
                .cells
                .iter()
                .map(|cell| cell.column)
                .collect()
        };
        assert_eq!(columns(0).len(), 2 + MOST_BLANK_RUN as usize);
        assert_eq!(columns(1), [0, 1]);
        assert_eq!(
            book.style(sheet.filled[1].cells[0].style).edges[TOP].line,
            Line::Double
        );
        // So is a row of nothing but a look, and the rows after it are
        // where the file says.
        assert_eq!(sheet.filled.len(), 2 + MOST_BLANK_ROWS as usize + 5);
        let last = sheet.filled.last().unwrap();
        assert_eq!(
            (last.index, &last.cells[0].value),
            (1_048_006, &Value::Figure("7".into()))
        );
        assert_eq!(sheet.used, (2, 1_048_007));
    }

    #[test]
    fn a_cell_with_no_text_is_written_by_the_format_of_its_style() {
        let styles = r##"<number:number-style style:name="N1P0"><number:number number:decimal-places="2" number:min-integer-digits="1" number:grouping="true"/><number:text> kr</number:text></number:number-style>
            <number:number-style style:name="N1"><style:text-properties fo:color="#ff0000"/><number:text>-</number:text><number:number number:decimal-places="2" number:min-integer-digits="1" number:grouping="true"/><number:text> kr</number:text><style:map style:condition="value()&gt;=0" style:apply-style-name="N1P0"/></number:number-style>
            <number:percentage-style style:name="N2"><number:number number:decimal-places="1" number:min-integer-digits="1"/><number:text>%</number:text></number:percentage-style>
            <number:date-style style:name="N3"><number:day number:style="long"/><number:text>/</number:text><number:month number:style="long"/><number:text>/</number:text><number:year number:style="long"/><number:text> </number:text><number:hours number:style="long"/><number:text>:</number:text><number:minutes number:style="long"/></number:date-style>
            <number:time-style style:name="N4" number:truncate-on-overflow="false"><number:hours/><number:text>:</number:text><number:minutes number:style="long"/><number:text>:</number:text><number:seconds number:style="long"/></number:time-style>
            <style:style style:name="money" style:family="table-cell" style:data-style-name="N1"/>
            <style:style style:name="share" style:family="table-cell" style:data-style-name="N2"/>
            <style:style style:name="day" style:family="table-cell" style:data-style-name="N3"/>
            <style:style style:name="span" style:family="table-cell" style:data-style-name="N4"/>
            <style:style style:name="usual" style:family="table-cell" style:data-style-name="N0"/>"##;
        let book = book(
            styles,
            r#"<table:table table:name="S"><table:table-row>
              <table:table-cell table:style-name="money" office:value-type="currency" office:value="1234.5"/>
              <table:table-cell table:style-name="money" office:value-type="currency" office:value="-2"/>
              <table:table-cell table:style-name="share" office:value-type="percentage" office:value="0.125"/>
              <table:table-cell table:style-name="day" office:value-type="date" office:date-value="2024-03-15T18:05:00"/>
              <table:table-cell table:style-name="span" office:value-type="time" office:time-value="PT30H05M09S"/>
              <table:table-cell table:style-name="usual" office:value-type="float" office:value="0.25"/>
              <table:table-cell office:value-type="date" office:date-value="2024-03-15"/>
              <table:table-cell table:style-name="money" office:value-type="currency" office:value="-3"><text:p>-3,00 kr</text:p></table:table-cell>
            </table:table-row></table:table>"#,
        );
        let locale = Locale::english();
        let cells = &book.sheets[0].filled[0].cells;
        let shown: Vec<String> = cells
            .iter()
            .map(|cell| match &cell.value {
                Value::Number(number) => {
                    let format = book.format(book.style(cell.style).format);
                    format.number(*number, false, &locale).text
                }
                Value::Figure(text) => format!("as written: {text}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            shown,
            [
                "1,234.50 kr",
                "-2.00 kr",
                "12.5%",
                "15/03/2024 18:05",
                "30:05:09",
                "0.25",
                "as written: 2024-03-15",
                "as written: -3,00 kr",
            ]
        );
        // What is below zero is red by the format, and stays so where the
        // file keeps the text.
        let format = book.format(book.style(cells[1].style).format);
        assert_eq!(format.number(-2., false, &locale).colour, Some(0xff00_00ff));
        assert_eq!(format.number(2., false, &locale).colour, None);
        assert_eq!(
            book.font(book.style(cells[7].style).font).colour,
            0xff00_00ff
        );
        assert_eq!(book.font(book.style(cells[0].style).font).colour, BLACK);
    }

    #[test]
    fn a_locked_file_says_so_and_a_flat_one_is_read() {
        let manifest = r#"<manifest:manifest><manifest:file-entry manifest:full-path="content.xml">
            <manifest:encryption-data/></manifest:file-entry></manifest:manifest>"#;
        let locked = read_parts(&[
            ("META-INF/manifest.xml", manifest.as_bytes()),
            ("content.xml", b"\x01\x02"),
        ]);
        assert_eq!(locked, Err(Locked));
        assert_eq!(read_parts(&[("mimetype", b"x")]), Ok(None));
        let flat = r##"<office:document><office:settings><config:config-item config:name="ActiveTable">B</config:config-item></office:settings>
            <office:styles><style:style style:name="Default" style:family="table-cell"><style:text-properties fo:font-weight="bold"/></style:style></office:styles>
            <office:automatic-styles/><office:body><office:spreadsheet>
            <table:table table:name="A"><table:shapes><draw:frame svg:x="1in" svg:y="1in" svg:width="2in" svg:height="1in"><draw:image><office:binary-data>AAAA</office:binary-data><text:p>no</text:p></draw:image></draw:frame></table:shapes>
              <table:table-row><table:table-cell office:value-type="string"><text:p>a</text:p></table:table-cell></table:table-row></table:table>
            <table:table table:name="B"><table:table-row><table:table-cell office:value-type="string"><text:p>b</text:p>"##;
        let book = feed(Origin::Held(flat.as_bytes().into()), true)
            .unwrap()
            .unwrap()
            .whole();
        assert_eq!(book.on, 1);
        let names: Vec<&str> = book
            .sheets
            .iter()
            .map(|sheet| sheet.name.as_str())
            .collect();
        assert_eq!(names, ["A", "B"]);
        assert!(book.sheets[0].pictures.is_empty());
        let cell = &book.sheets[1].filled[0].cells[0];
        assert_eq!(cell.value, Value::Text("b".into()));
        assert!(book.font(book.style(cell.style).font).bold);
    }

    #[test]
    fn a_sheet_is_read_when_it_is_asked_for_and_as_far_as_it_is() {
        let settings = r#"<office:document-settings><office:settings>
            <config:config-item config:name="ActiveTable" config:type="string">Two</config:config-item>
            </office:settings></office:document-settings>"#;
        let table = |name: &str, rows: u32| {
            let mut table = format!(r#"<table:table table:name="{name}">"#);
            for row in 0..rows {
                let merged = if row == 20_000 {
                    r#" table:number-rows-spanned="5500""#
                } else {
                    ""
                };
                table.push_str(&format!(
                    r#"<table:table-row><table:table-cell office:value-type="string"{merged}><text:p>{name} {row}</text:p></table:table-cell></table:table-row>"#
                ));
            }
            table
                + r#"<table:table-row table:number-rows-repeated="1000000"><table:table-cell/></table:table-row></table:table>"#
        };
        let body = table("One", 3) + &table("Two", 30_000) + &table("Three", 700);
        let feed = feed(
            zipped(&[
                ("settings.xml", settings.as_bytes()),
                ("styles.xml", STYLES.as_bytes()),
                ("content.xml", content("", &body).as_bytes()),
            ]),
            false,
        )
        .unwrap()
        .unwrap();
        feed.settle();
        let text = |sheet: usize, row: u32| {
            let book = feed.book();
            match &book.sheets[sheet].row(row)?.cells[0].value {
                Value::Text(text) => Some(text.to_string()),
                _ => None,
            }
        };
        let known = |sheet: usize, row: u32| feed.book().sheets[sheet].known.has(row);
        {
            // The sheet the file was last on has its first rows. The others
            // have their tabs and how many rows hold something, and no row.
            let book = feed.book();
            let names: Vec<&str> = book.sheets.iter().map(|sheet| &*sheet.name).collect();
            assert_eq!((names, book.on), (vec!["One", "Two", "Three"], 1));
            let rows: Vec<u32> = book.sheets.iter().map(|sheet| sheet.used.1).collect();
            assert_eq!(rows, [3, 30_000, 700]);
            let kept: Vec<usize> = book.sheets.iter().map(|sheet| sheet.filled.len()).collect();
            assert!(kept[0] == 0 && kept[2] == 0 && (100..20_000).contains(&kept[1]));
        }
        assert_eq!(text(1, 0).as_deref(), Some("Two 0"));
        assert!(!known(0, 0) && known(1, 100) && !known(1, 25_000) && !known(2, 0));
        // Further down, then a sheet further on, then one further back.
        feed.rows(1, 25_000, 25_040);
        assert_eq!(text(1, 25_020).as_deref(), Some("Two 25020"));
        assert!(known(1, 24_990) && !known(1, 15_000));
        // A merged cell of a row passed on the way reaches the rows read.
        assert_eq!(feed.book().sheets[1].merged, [[0, 20_000, 0, 25_499]]);
        feed.rows(2, 0, 40);
        assert_eq!(text(2, 699).as_deref(), Some("Three 699"));
        assert!(known(2, 2_000_000));
        feed.rows(0, 0, 40);
        assert_eq!(text(0, 2).as_deref(), Some("One 2"));
        // And rows that were passed.
        feed.rows(1, 15_000, 15_040);
        assert_eq!(text(1, 15_010).as_deref(), Some("Two 15010"));
        assert!(known(1, 13_500) && !known(1, 5_000));
    }

    #[test]
    fn a_picture_is_placed_from_the_corner_of_its_cell() {
        let book = book(
            r##"<style:style style:name="co1" style:family="table-column"><style:table-column-properties style:column-width="1in"/></style:style>
            <style:style style:name="ro1" style:family="table-row"><style:table-row-properties style:row-height="0.5in"/></style:style>"##,
            r#"<table:table table:name="S"><table:table-column table:style-name="co1" table:number-columns-repeated="8"/>
            <table:table-row table:style-name="ro1" table:number-rows-repeated="2"/>
            <table:table-row table:style-name="ro1"><table:table-cell table:number-columns-repeated="2"/>
              <table:table-cell><draw:frame svg:x="0.25in" svg:y="0.125in" svg:width="2in" svg:height="1in">
                <draw:image xlink:href="Pictures/one.png"><text:p/></draw:image>
                <draw:image xlink:href="Pictures/one.svg"/></draw:frame>
                <draw:custom-shape><text:p>in a shape</text:p></draw:custom-shape><text:p>beside</text:p></table:table-cell>
            </table:table-row></table:table>"#,
        );
        let sheet = &book.sheets[0];
        assert_eq!(
            sheet.pictures,
            [Placed {
                picture: 0,
                x: 2. * 96. + 24.,
                y: 96. + 12.,
                wide: 192.,
                tall: 96.,
            }]
        );
        assert_eq!(book.pictures[0].part, "Pictures/one.png");
        assert_eq!(said(sheet), [(2, vec![(2, Value::Text("beside".into()))])]);
    }
}
