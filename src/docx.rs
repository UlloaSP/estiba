//! A Word document (docx, docm and their templates) read into `paper`: its
//! paper, its paragraphs with the look each stretch of them has, its lists
//! with their numbers, its tables, pictures, notes, heads and feet. Without
//! GPUI.
//!
//! What a stretch of text looks like is said in up to five places, each
//! over the one before: what the document is like where nothing is said,
//! the style of the table it is in, the style of its paragraph and the
//! styles that one is based on, the style of the stretch, and the stretch
//! itself. A paragraph is set the same way, with the level of its list
//! between its style and itself.
//!
//! The parts that say how things look are read whole and at once, and so
//! is the paper of every section, which a section says where it ends. The
//! text is read a block at a time, as whoever lays it out takes it, and a
//! note where the text calls it.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufReader, Read, Seek},
    path::Path,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{
    markdown::{in_letters, in_roman},
    markup::{Token, Tokens, attribute},
    ooxml::{Package, decodable},
    paper::{
        Across, Align, Anchor, Block, Caps, Cell, Down, Edge, Item, Joined, Kept, Kind, Leading,
        Look, MOST_BLOCKS, MOST_LETTERS, MOST_PAGES, Paper, Paragraph, Picture, Place, Raise, Row,
        STRETCH, Section, Stop, Tab, Table,
    },
    slides::{BLACK, Element, bullet_sign},
};

/// What stands where the number of a note goes, until the note is given
/// one.
const NUMBER: &str = "\u{0}";

/// The source of each element right inside the first element of a name:
/// its name, and the text from its first `<` to the end of its closing
/// tag. A document is read a block at a time through this, so that the
/// tree of each is small and let go before the next, and no further than
/// the block that was asked for.
pub struct Inner<'a> {
    xml: &'a str,
    tokens: Tokens<'a>,
    depth: usize,
    open: Option<(&'a str, usize)>,
    done: bool,
}

pub fn each<'a>(xml: &'a str, outer: &str) -> Inner<'a> {
    let mut tokens = Tokens::new(xml);
    let mut done = true;
    for token in tokens.by_ref() {
        if let Token::Open { name, closed, .. } = token
            && name == outer
        {
            done = closed;
            break;
        }
    }
    Inner {
        xml,
        tokens,
        depth: 0,
        open: None,
        done,
    }
}

impl<'a> Iterator for Inner<'a> {
    type Item = (&'a str, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let xml = self.xml;
        let base = xml.as_ptr() as usize;
        let within = |part: &str| {
            let at = part.as_ptr() as usize;
            (at >= base && at <= base + xml.len()).then(|| at - base)
        };
        for token in self.tokens.by_ref() {
            match token {
                Token::Open {
                    name,
                    attributes,
                    closed,
                } => {
                    if self.depth > 0 {
                        self.depth += usize::from(!closed);
                        continue;
                    }
                    let Some(start) = within(name).map(|at| at.saturating_sub(1)) else {
                        continue;
                    };
                    if closed {
                        let end = within(attributes).map_or(start, |at| at + attributes.len() + 2);
                        return Some((name, &xml[start..end.min(xml.len())]));
                    }
                    self.open = Some((name, start));
                    self.depth = 1;
                }
                Token::Close(name) => {
                    if self.depth == 0 {
                        self.done = true;
                        return None;
                    }
                    self.depth -= 1;
                    if self.depth == 0
                        && let Some((opened, start)) = self.open.take()
                    {
                        let end = within(name).map_or(xml.len(), |at| at + name.len() + 1);
                        return Some((opened, &xml[start..end.min(xml.len())]));
                    }
                }
                _ => {}
            }
        }
        self.done = true;
        // A file cut short leaves its last block open.
        self.open.take().map(|(name, start)| (name, &xml[start..]))
    }
}

/// All of them at once.
#[cfg(test)]
fn inner<'a>(xml: &'a str, outer: &str) -> Vec<(&'a str, &'a str)> {
    each(xml, outer).collect()
}

fn val<'e>(element: &Element<'e>) -> Option<Cow<'e, str>> {
    element.get("w:val")
}

/// A length written in twentieths of a point.
fn twips(element: &Element, name: &str) -> Option<f32> {
    element
        .number::<f32>(name)
        .filter(|length| length.is_finite())
        .map(|length| length / 20.)
}

/// A length of a drawing: 12,700 of its units make a point.
fn emu(element: &Element, name: &str) -> Option<f32> {
    element
        .number::<f32>(name)
        .filter(|length| length.is_finite())
        .map(|length| length / 12_700.)
}

/// Whether a switch such as `<w:b/>` or `<w:b w:val="0"/>` is on.
fn switched(element: &Element) -> bool {
    element.on("w:val").unwrap_or(true)
}

fn hex(text: &str) -> Option<u32> {
    let text = text.trim().trim_start_matches('#');
    (text.len() == 6)
        .then(|| u32::from_str_radix(text, 16).ok())
        .flatten()
        .map(|colour| colour << 8 | 0xff)
}

/// The colours a text is marked with, by the names Word gives them.
fn marker(name: &str) -> Option<u32> {
    Some(match name {
        "yellow" => 0xFFFF_00FF,
        "green" => 0x00FF_00FF,
        "cyan" => 0x00FF_FFFF,
        "magenta" => 0xFF00_FFFF,
        "blue" => 0x0000_FFFF,
        "red" => 0xFF00_00FF,
        "darkBlue" => 0x0000_80FF,
        "darkCyan" => 0x0080_80FF,
        "darkGreen" => 0x0080_00FF,
        "darkMagenta" => 0x8000_80FF,
        "darkRed" => 0x8000_00FF,
        "darkYellow" => 0x8080_00FF,
        "darkGray" => 0x8080_80FF,
        "lightGray" => 0xC0C0_C0FF,
        "black" => 0x0000_00FF,
        "white" => 0xFFFF_FFFF,
        _ => return None,
    })
}

/// One colour laid over another, as much of it as `share` says.
pub fn mixed(over: u32, under: u32, share: f32) -> u32 {
    let part = |colour: u32, by: u32| ((colour >> by) & 0xff) as f32;
    let mix = |by: u32| {
        (part(over, by) * share + part(under, by) * (1. - share))
            .round()
            .clamp(0., 255.) as u32
    };
    mix(24) << 24 | mix(16) << 16 | mix(8) << 8 | 0xff
}

/// The fonts and the colours of the theme of a document.
#[derive(Default)]
struct Theme {
    major: Option<Arc<str>>,
    minor: Option<Arc<str>>,
    colours: HashMap<String, u32>,
}

fn theme(xml: &str) -> Theme {
    let tree = Element::parse(xml);
    let mut theme = Theme::default();
    let latin = |font: &str| {
        tree.find(font)
            .and_then(|font| font.child("a:latin"))
            .and_then(|latin| latin.get("typeface"))
            .filter(|face| !face.is_empty())
            .map(|face| Arc::from(&*face))
    };
    theme.major = latin("a:majorFont");
    theme.minor = latin("a:minorFont");
    if let Some(scheme) = tree.find("a:clrScheme") {
        for colour in scheme.elements() {
            let said = colour.elements().find_map(|kind| match kind.name {
                "a:srgbClr" => kind.get("val").and_then(|val| hex(&val)),
                "a:sysClr" => kind.get("lastClr").and_then(|val| hex(&val)),
                _ => None,
            });
            if let Some(said) = said {
                let name = colour.name.trim_start_matches("a:");
                theme.colours.insert(name.to_string(), said);
            }
        }
    }
    theme
}

impl Theme {
    /// A colour by the name a document uses for it.
    fn colour(&self, name: &str) -> Option<u32> {
        let name = match name {
            "dark1" | "text1" | "tx1" => "dk1",
            "light1" | "background1" | "bg1" => "lt1",
            "dark2" | "text2" | "tx2" => "dk2",
            "light2" | "background2" | "bg2" => "lt2",
            "hyperlink" => "hlink",
            "followedHyperlink" => "folHlink",
            name => name,
        };
        self.colours.get(name).copied()
    }

    /// The colour an element says with `w:val`, `w:color` or `w:fill`, or
    /// by the name of one of the theme, lighter or darker as it says.
    fn said(&self, element: &Element, plain: &str, named: &str) -> Option<u32> {
        if let Some(colour) = element.get(plain).and_then(|plain| hex(&plain)) {
            return Some(colour);
        }
        let colour = self.colour(&element.get(named)?)?;
        let share = |name: &str| {
            element
                .get(name)
                .and_then(|share| u32::from_str_radix(&share, 16).ok())
                .map(|share| share.min(255) as f32 / 255.)
        };
        let prefix = named.trim_end_matches("Color").trim_end_matches("Fill");
        Some(
            if let Some(tint) = share(&format!("{prefix}Tint")).filter(|tint| *tint < 1.) {
                mixed(colour, 0xFFFF_FFFF, tint)
            } else if let Some(shade) = share(&format!("{prefix}Shade")).filter(|shade| *shade < 1.)
            {
                mixed(colour, BLACK, shade)
            } else {
                colour
            },
        )
    }
}

/// How letters look, as far as one place says it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Letters {
    pub family: Option<Arc<str>>,
    pub size: Option<f32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub struck: Option<bool>,
    pub colour: Option<u32>,
    pub highlight: Option<Option<u32>>,
    pub raise: Option<Raise>,
    pub caps: Option<Caps>,
    pub hidden: Option<bool>,
}

/// Takes what `over` says where it says something.
macro_rules! take {
    ($under:expr, $over:expr, $($field:ident),+) => {
        $(if $over.$field.is_some() {
            $under.$field = $over.$field.clone();
        })+
    };
}

impl Letters {
    pub fn with(&mut self, over: &Letters) {
        take!(
            self, over, family, size, bold, italic, underline, struck, colour, highlight, raise,
            caps, hidden
        );
    }

    pub fn look(&self) -> Look {
        Look {
            family: self
                .family
                .clone()
                .unwrap_or_else(|| Arc::from("Times New Roman")),
            size: self.size.unwrap_or(10.).clamp(1., 600.),
            bold: self.bold.unwrap_or(false),
            italic: self.italic.unwrap_or(false),
            underline: self.underline.unwrap_or(false),
            struck: self.struck.unwrap_or(false),
            colour: self.colour.unwrap_or(BLACK),
            highlight: self.highlight.flatten(),
            raise: self.raise.unwrap_or_default(),
            caps: self.caps.unwrap_or_default(),
        }
    }
}

/// A tab stop as a place sets it, or takes it away.
pub type TabSaid = (f32, Option<(Stop, Option<char>)>);

/// How a paragraph is set, as far as one place says it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Setting {
    pub align: Option<Align>,
    pub left: Option<f32>,
    pub right: Option<f32>,
    pub first: Option<f32>,
    pub before: Option<f32>,
    pub after: Option<f32>,
    pub leading: Option<Leading>,
    pub tabs: Vec<TabSaid>,
    pub list: Option<String>,
    pub level: Option<usize>,
    pub page_before: Option<bool>,
    pub with_next: Option<bool>,
    pub whole: Option<bool>,
    pub widows: Option<bool>,
    pub fill: Option<Option<u32>>,
    /// Left, top, right, bottom.
    pub edges: [Option<Option<Edge>>; 4],
    pub tight: Option<bool>,
}

impl Setting {
    pub fn with(&mut self, over: &Setting) {
        take!(
            self,
            over,
            align,
            left,
            right,
            first,
            before,
            after,
            leading,
            list,
            level,
            page_before,
            with_next,
            whole,
            widows,
            fill,
            tight
        );
        for (edge, over) in self.edges.iter_mut().zip(&over.edges) {
            if over.is_some() {
                *edge = *over;
            }
        }
        for (at, what) in &over.tabs {
            self.tabs.retain(|(known, _)| (known - at).abs() > 0.5);
            self.tabs.push((*at, *what));
        }
    }

    /// Only where it stands and how far in: what a level of a list says
    /// besides its tab stops.
    fn indents(&self) -> Setting {
        Setting {
            left: self.left,
            right: self.right,
            first: self.first,
            ..Setting::default()
        }
    }
}

/// What a style of a table says of its cells, of all of them or of a part
/// such as its first row.
#[derive(Clone, Debug, Default, PartialEq)]
struct Part {
    letters: Letters,
    setting: Setting,
    fill: Option<Option<u32>>,
    /// Left, top, right, bottom, between rows, between columns.
    edges: [Option<Option<Edge>>; 6],
}

impl Part {
    fn with(&mut self, over: &Part) {
        self.letters.with(&over.letters);
        self.setting.with(&over.setting);
        if over.fill.is_some() {
            self.fill = over.fill;
        }
        for (edge, over) in self.edges.iter_mut().zip(&over.edges) {
            if over.is_some() {
                *edge = *over;
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Grid {
    whole: Part,
    parts: HashMap<String, Part>,
    /// The lines of the table itself: around it and between its cells.
    edges: [Option<Option<Edge>>; 6],
    insets: [Option<f32>; 4],
    indent: Option<f32>,
    align: Option<Align>,
    /// How many rows, and how many columns, make a band.
    bands: (Option<usize>, Option<usize>),
}

impl Grid {
    fn with(&mut self, over: &Grid) {
        self.whole.with(&over.whole);
        for (name, part) in &over.parts {
            self.parts.entry(name.clone()).or_default().with(part);
        }
        for (edge, over) in self.edges.iter_mut().zip(&over.edges) {
            if over.is_some() {
                *edge = *over;
            }
        }
        for (inset, over) in self.insets.iter_mut().zip(&over.insets) {
            if over.is_some() {
                *inset = *over;
            }
        }
        if over.indent.is_some() {
            self.indent = over.indent;
        }
        if over.align.is_some() {
            self.align = over.align;
        }
        if over.bands.0.is_some() {
            self.bands.0 = over.bands.0;
        }
        if over.bands.1.is_some() {
            self.bands.1 = over.bands.1;
        }
    }
}

#[derive(Clone, Default)]
struct Style {
    based: Option<String>,
    letters: Letters,
    setting: Setting,
    grid: Grid,
}

#[derive(Default)]
struct Styles {
    all: HashMap<String, Style>,
    /// The styles of a paragraph and of a table that names none.
    usual: Option<String>,
    usual_table: Option<String>,
    /// What the document is like where no style says.
    letters: Letters,
    setting: Setting,
    settled: HashMap<String, Rc<Style>>,
}

impl Styles {
    /// What a style comes to with the ones it is based on under it.
    fn settled(&mut self, id: &str) -> Rc<Style> {
        if let Some(known) = self.settled.get(id) {
            return known.clone();
        }
        let mut chain = Vec::new();
        let mut next = Some(id);
        while let Some(style) = next.and_then(|id| self.all.get(id)) {
            chain.push(style);
            if chain.len() >= 24 {
                break;
            }
            next = style.based.as_deref();
        }
        let mut all = Style::default();
        for style in chain.into_iter().rev() {
            all.letters.with(&style.letters);
            all.setting.with(&style.setting);
            all.grid.with(&style.grid);
        }
        let all = Rc::new(all);
        self.settled.insert(id.to_string(), all.clone());
        all
    }
}

/// What stands between the number of a list and its text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Follow {
    #[default]
    Tab,
    Space,
    Nothing,
}

#[derive(Clone, Debug)]
struct Level {
    start: u64,
    format: String,
    text: String,
    follow: Follow,
    setting: Setting,
    letters: Letters,
    /// The style whose paragraphs are at this level.
    style: Option<String>,
    /// Every number of it is written in digits.
    legal: bool,
}

impl Level {
    fn of(level: usize) -> Level {
        Level {
            start: 1,
            format: "decimal".into(),
            text: format!("%{}.", level + 1),
            follow: Follow::Tab,
            setting: Setting::default(),
            letters: Letters::default(),
            style: None,
            legal: false,
        }
    }
}

#[derive(Default)]
struct OneList {
    kind: String,
    levels: HashMap<usize, Level>,
    starts: HashMap<usize, u64>,
}

#[derive(Default)]
struct Lists {
    /// The levels of each kind of list.
    kinds: HashMap<String, Vec<Level>>,
    /// The kinds that take their levels from the list of a style.
    linked: HashMap<String, String>,
    lists: HashMap<String, OneList>,
    /// Where each kind has counted to, level by level.
    counts: HashMap<String, [Option<u64>; 9]>,
    /// The lists that have started over at a level.
    started: HashSet<(String, usize)>,
}

fn written(count: u64, format: &str) -> String {
    match format {
        "lowerLetter" => in_letters(count),
        "upperLetter" => in_letters(count).to_uppercase(),
        "lowerRoman" => in_roman(count),
        "upperRoman" => in_roman(count).to_uppercase(),
        "decimalZero" => format!("{count:02}"),
        "ordinal" => {
            let end = match (count % 10, count % 100) {
                (1, tens) if tens != 11 => "st",
                (2, tens) if tens != 12 => "nd",
                (3, tens) if tens != 13 => "rd",
                _ => "th",
            };
            format!("{count}{end}")
        }
        "none" => String::new(),
        _ => count.to_string(),
    }
}

impl Lists {
    fn kind_of(&self, list: &str) -> Option<&str> {
        let kind = &self.lists.get(list)?.kind;
        Some(self.linked.get(kind).unwrap_or(kind))
    }

    fn level(&self, list: &str, level: usize) -> Option<&Level> {
        let one = self.lists.get(list)?;
        one.levels
            .get(&level)
            .or_else(|| self.kinds.get(self.kind_of(list)?)?.get(level))
    }

    /// The level a style stands for in a list.
    fn level_of(&self, list: &str, style: &str) -> Option<usize> {
        self.kinds
            .get(self.kind_of(list)?)?
            .iter()
            .position(|level| level.style.as_deref() == Some(style))
    }

    /// Counts one more item of a list at a level, and gives what stands
    /// before it.
    fn next(&mut self, list: &str, level: usize) -> Option<String> {
        let level = level.min(8);
        let kind = self.kind_of(list)?.to_string();
        let start = |lists: &Lists, at: usize| {
            lists
                .lists
                .get(list)
                .and_then(|one| one.starts.get(&at).copied())
                .or_else(|| lists.level(list, at).map(|level| level.start))
                .unwrap_or(1)
        };
        let starts_over = self
            .lists
            .get(list)
            .is_some_and(|one| one.starts.contains_key(&level))
            && self.started.insert((list.to_string(), level));
        let starts: Vec<u64> = (0..=level).map(|at| start(self, at)).collect();
        let counts = self.counts.entry(kind).or_default();
        if starts_over {
            counts[level] = None;
        }
        for (above, count) in counts[..level].iter_mut().enumerate() {
            count.get_or_insert(starts[above]);
        }
        counts[level] = Some(match counts[level] {
            Some(count) => count + 1,
            None => starts[level],
        });
        for below in &mut counts[level + 1..] {
            *below = None;
        }
        let counts = *counts;
        let this = self.level(list, level)?;
        if this.format == "bullet" {
            return Some(this.text.clone());
        }
        let mut label = String::new();
        let mut letters = this.text.chars().peekable();
        while let Some(letter) = letters.next() {
            match (letter, letters.peek().and_then(|next| next.to_digit(10))) {
                ('%', Some(place @ 1..=9)) => {
                    letters.next();
                    let place = place as usize - 1;
                    let format = match self.level(list, place) {
                        Some(_) if this.legal && place != level => "decimal",
                        Some(above) => above.format.as_str(),
                        None => "decimal",
                    };
                    label.push_str(&written(counts[place].unwrap_or(1), format));
                }
                _ => label.push(letter),
            }
        }
        Some(label)
    }
}

/// What a part of a table style says, with the look of its text.
#[derive(Clone, Default)]
struct Around {
    letters: Letters,
    setting: Setting,
}

struct Field {
    says: String,
    /// What it shows has begun.
    shown: bool,
    /// What it shows is worked out here, and what the file has is skipped.
    skip: bool,
}

/// How much of a table style a table shows.
#[derive(Clone, Copy)]
struct Shown {
    first_row: bool,
    last_row: bool,
    first_column: bool,
    last_column: bool,
    rows: bool,
    columns: bool,
}

/// The notes of a part as they are written, each read when the text
/// calls it.
#[derive(Default)]
struct Notes {
    xml: Rc<str>,
    /// The parts the part points at.
    relations: HashMap<String, String>,
    /// Where each starts and ends in the text, by the name it is called
    /// by.
    at: HashMap<String, (usize, usize)>,
    /// What the element of one is called.
    one: &'static str,
}

struct Reader<'a> {
    stop: &'a AtomicBool,
    /// Who takes what is read, a block or so at a time, and says whether
    /// to go on.
    sink: &'a mut dyn FnMut(&mut Paper) -> bool,
    styles: Styles,
    lists: Lists,
    theme: Theme,
    paper: Paper,
    /// The parts the part being read points at.
    relations: HashMap<String, String>,
    letters: usize,
    blocks: usize,
    full: bool,
    /// What is read is a head or a foot, where the number of the page is
    /// worked out.
    margin: bool,
    /// How deep in a cell, a box or a note what is read is: nothing for
    /// the text of the body itself.
    deep: usize,
    fields: Vec<Field>,
    footnotes: Notes,
    endnotes: Notes,
    noted: usize,
    ended: Vec<Vec<Block>>,
    /// The text boxes of the paragraph being read.
    boxes: Vec<Block>,
    /// The heads and feet read so far, by their part.
    margins: HashMap<String, Vec<Block>>,
    /// What the last section had at its head and its foot, which the next
    /// has too where it says nothing.
    heads: [Option<Vec<Block>>; 2],
    feet: [Option<Vec<Block>>; 2],
}

fn edge(element: &Element, theme: &Theme) -> Option<Edge> {
    let kind = val(element)?;
    if matches!(&*kind, "nil" | "none") {
        return None;
    }
    let width = element
        .number::<f32>("w:sz")
        .map_or(0.5, |eighths| (eighths / 8.).clamp(0.25, 12.));
    Some(Edge {
        colour: theme
            .said(element, "w:color", "w:themeColor")
            .unwrap_or(BLACK),
        width,
        space: element
            .number::<f32>("w:space")
            .unwrap_or(0.)
            .clamp(0., 31.),
    })
}

/// The edges a `w:pBdr`, `w:tblBorders` or `w:tcBorders` says, in the order
/// left, top, right, bottom, between rows, between columns.
fn edges(element: &Element, theme: &Theme) -> [Option<Option<Edge>>; 6] {
    let mut found = [None; 6];
    for side in element.elements() {
        let place = match side.name {
            "w:left" | "w:start" => 0,
            "w:top" => 1,
            "w:right" | "w:end" => 2,
            "w:bottom" => 3,
            "w:insideH" => 4,
            "w:insideV" => 5,
            _ => continue,
        };
        found[place] = Some(edge(side, theme));
    }
    found
}

/// What fills a paragraph or a cell: `None` where the element says there
/// is nothing.
fn shade(element: &Element, theme: &Theme) -> Option<u32> {
    let fill = theme.said(element, "w:fill", "w:themeFill");
    let ink = theme
        .said(element, "w:color", "w:themeColor")
        .unwrap_or(BLACK);
    let kind = val(element).unwrap_or(Cow::Borrowed("clear"));
    match &*kind {
        "solid" => Some(ink),
        kind => match kind
            .strip_prefix("pct")
            .and_then(|share| share.parse::<f32>().ok())
        {
            Some(share) => Some(mixed(
                ink,
                fill.unwrap_or(0xFFFF_FFFF),
                (share / 100.).clamp(0., 1.),
            )),
            None => fill,
        },
    }
}

fn letters(element: &Element, theme: &Theme) -> Letters {
    let mut letters = Letters::default();
    for said in element.elements() {
        match said.name {
            "w:rFonts" => {
                let themed = said
                    .get("w:asciiTheme")
                    .or_else(|| said.get("w:hAnsiTheme"))
                    .and_then(|name| {
                        if name.starts_with("major") {
                            theme.major.clone()
                        } else {
                            theme.minor.clone()
                        }
                    });
                let named = || {
                    said.get("w:ascii")
                        .or_else(|| said.get("w:hAnsi"))
                        .filter(|family| !family.is_empty())
                        .map(|family| Arc::from(&*family))
                };
                if let Some(family) = themed.or_else(named) {
                    letters.family = Some(family);
                }
            }
            "w:sz" => {
                letters.size = said
                    .number::<f32>("w:val")
                    .filter(|size| size.is_finite() && *size > 0.)
                    .map(|half| half / 2.);
            }
            "w:b" => letters.bold = Some(switched(said)),
            "w:i" => letters.italic = Some(switched(said)),
            "w:strike" | "w:dstrike" => letters.struck = Some(switched(said)),
            "w:u" => letters.underline = Some(val(said).is_none_or(|kind| kind != "none")),
            "w:caps" => {
                if switched(said) {
                    letters.caps = Some(Caps::All);
                } else if letters.caps != Some(Caps::Small) {
                    letters.caps = Some(Caps::Written);
                }
            }
            "w:smallCaps" => {
                if switched(said) {
                    letters.caps = Some(Caps::Small);
                } else if letters.caps != Some(Caps::All) {
                    letters.caps = Some(Caps::Written);
                }
            }
            "w:vanish" => letters.hidden = Some(switched(said)),
            "w:color" => {
                letters.colour = Some(theme.said(said, "w:val", "w:themeColor").unwrap_or(BLACK));
            }
            "w:highlight" => {
                letters.highlight = Some(val(said).and_then(|name| marker(&name)));
            }
            "w:shd" => {
                if letters.highlight.is_none() {
                    letters.highlight = Some(shade(said, theme));
                }
            }
            "w:vertAlign" => {
                letters.raise = Some(match val(said).as_deref() {
                    Some("superscript") => Raise::Above,
                    Some("subscript") => Raise::Below,
                    _ => Raise::Level,
                });
            }
            _ => {}
        }
    }
    letters
}

fn setting(element: &Element, theme: &Theme) -> Setting {
    let mut setting = Setting::default();
    for said in element.elements() {
        match said.name {
            "w:jc" => {
                setting.align = Some(match val(said).as_deref() {
                    Some("center") => Align::Centre,
                    Some("right" | "end") => Align::Right,
                    Some("both" | "distribute") => Align::Both,
                    _ => Align::Left,
                });
            }
            "w:ind" => {
                let length = |names: [&str; 2]| names.iter().find_map(|name| twips(said, name));
                if let Some(left) = length(["w:left", "w:start"]) {
                    setting.left = Some(left);
                }
                if let Some(right) = length(["w:right", "w:end"]) {
                    setting.right = Some(right);
                }
                if let Some(hanging) = twips(said, "w:hanging") {
                    setting.first = Some(-hanging);
                } else if let Some(first) = twips(said, "w:firstLine") {
                    setting.first = Some(first);
                }
            }
            "w:spacing" => {
                if let Some(before) = twips(said, "w:before") {
                    setting.before = Some(before.max(0.));
                }
                if let Some(after) = twips(said, "w:after") {
                    setting.after = Some(after.max(0.));
                }
                // What a page of the web would leave around a paragraph.
                if said.on("w:beforeAutospacing") == Some(true) {
                    setting.before = Some(14.);
                }
                if said.on("w:afterAutospacing") == Some(true) {
                    setting.after = Some(14.);
                }
                if let Some(line) = said.number::<f32>("w:line").filter(|line| *line > 0.) {
                    setting.leading = Some(match said.get("w:lineRule").as_deref() {
                        Some("exact") => Leading::Exactly(line / 20.),
                        Some("atLeast") => Leading::AtLeast(line / 20.),
                        _ => Leading::Times(line / 240.),
                    });
                }
            }
            "w:tabs" => {
                for tab in said.all("w:tab") {
                    let Some(at) = twips(tab, "w:pos") else {
                        continue;
                    };
                    let stop = match val(tab).as_deref() {
                        Some("clear") => None,
                        Some("center") => Some(Stop::Centre),
                        Some("right" | "end" | "decimal") => Some(Stop::Right),
                        _ => Some(Stop::Left),
                    };
                    let leader = match tab.get("w:leader").as_deref() {
                        Some("dot") => Some('.'),
                        Some("hyphen") => Some('-'),
                        Some("underscore" | "heavy") => Some('_'),
                        Some("middleDot") => Some('\u{b7}'),
                        _ => None,
                    };
                    setting.tabs.push((at, stop.map(|stop| (stop, leader))));
                }
            }
            "w:numPr" => {
                if let Some(list) = said.child("w:numId").and_then(val) {
                    setting.list = Some(list.into_owned());
                }
                if let Some(level) = said.child("w:ilvl").and_then(|level| level.number("w:val")) {
                    setting.level = Some(level);
                }
            }
            "w:pageBreakBefore" => setting.page_before = Some(switched(said)),
            "w:keepNext" => setting.with_next = Some(switched(said)),
            "w:keepLines" => setting.whole = Some(switched(said)),
            "w:widowControl" => setting.widows = Some(switched(said)),
            "w:contextualSpacing" => setting.tight = Some(switched(said)),
            "w:shd" => setting.fill = Some(shade(said, theme)),
            "w:pBdr" => {
                let [left, top, right, bottom, ..] = edges(said, theme);
                setting.edges = [left, top, right, bottom];
            }
            _ => {}
        }
    }
    setting
}

/// What the properties of a cell, in a style or in the cell, say of its
/// fill and its lines.
fn part_of(style: &Element, theme: &Theme) -> Part {
    let mut part = Part::default();
    if let Some(said) = style.child("w:rPr") {
        part.letters = letters(said, theme);
    }
    if let Some(said) = style.child("w:pPr") {
        part.setting = setting(said, theme);
    }
    if let Some(cell) = style.child("w:tcPr") {
        if let Some(said) = cell.child("w:shd") {
            part.fill = Some(shade(said, theme));
        }
        if let Some(said) = cell.child("w:tcBorders") {
            part.edges = edges(said, theme);
        }
    }
    part
}

/// What `w:tblPr` says of the table itself.
fn grid_of(table: &Element, theme: &Theme, grid: &mut Grid) {
    if let Some(said) = table.child("w:tblBorders") {
        for (edge, said) in grid.edges.iter_mut().zip(edges(said, theme)) {
            if said.is_some() {
                *edge = said;
            }
        }
    }
    if let Some(said) = table.child("w:tblCellMar") {
        for side in said.elements() {
            let place = match side.name {
                "w:left" | "w:start" => 0,
                "w:top" => 1,
                "w:right" | "w:end" => 2,
                "w:bottom" => 3,
                _ => continue,
            };
            grid.insets[place] = twips(side, "w:w").map(|inset| inset.clamp(0., 72.));
        }
    }
    if let Some(indent) = table.child("w:tblInd").and_then(|said| twips(said, "w:w")) {
        grid.indent = Some(indent);
    }
    if let Some(said) = table.child("w:jc").and_then(val) {
        grid.align = Some(match &*said {
            "center" => Align::Centre,
            "right" | "end" => Align::Right,
            _ => Align::Left,
        });
    }
    let band = |name: &str| {
        table
            .child(name)
            .and_then(|band| band.number::<usize>("w:val"))
            .map(|band| band.clamp(1, 64))
    };
    if let Some(rows) = band("w:tblStyleRowBandSize") {
        grid.bands.0 = Some(rows);
    }
    if let Some(columns) = band("w:tblStyleColBandSize") {
        grid.bands.1 = Some(columns);
    }
}

fn styles(xml: &str, theme: &Theme) -> Styles {
    let tree = Element::parse(xml);
    let mut styles = Styles::default();
    let Some(root) = tree.child("w:styles") else {
        return styles;
    };
    if let Some(usual) = root.child("w:docDefaults") {
        if let Some(said) = usual.path(&["w:rPrDefault", "w:rPr"]) {
            styles.letters = letters(said, theme);
        }
        if let Some(said) = usual.path(&["w:pPrDefault", "w:pPr"]) {
            styles.setting = setting(said, theme);
        }
    }
    for style in root.all("w:style") {
        let Some(id) = style.get("w:styleId") else {
            continue;
        };
        let kind = style.get("w:type").unwrap_or(Cow::Borrowed("paragraph"));
        if style.on("w:default") == Some(true) {
            match &*kind {
                "paragraph" => styles.usual = Some(id.to_string()),
                "table" => styles.usual_table = Some(id.to_string()),
                _ => {}
            }
        }
        let mut read = Style {
            based: style.child("w:basedOn").and_then(val).map(Cow::into_owned),
            ..Style::default()
        };
        let whole = part_of(style, theme);
        read.letters = whole.letters.clone();
        read.setting = whole.setting.clone();
        if kind == "table" {
            read.grid.whole = whole;
            if let Some(table) = style.child("w:tblPr") {
                grid_of(table, theme, &mut read.grid);
            }
            for part in style.all("w:tblStylePr") {
                if let Some(name) = part.get("w:type") {
                    read.grid
                        .parts
                        .insert(name.into_owned(), part_of(part, theme));
                }
            }
        }
        styles.all.insert(id.into_owned(), read);
    }
    styles
}

fn level_of(element: &Element, theme: &Theme, known: Level) -> Level {
    let mut level = known;
    for said in element.elements() {
        match said.name {
            "w:start" => level.start = said.number("w:val").unwrap_or(1),
            "w:numFmt" => level.format = val(said).unwrap_or_default().into_owned(),
            "w:lvlText" => level.text = val(said).unwrap_or_default().into_owned(),
            "w:suff" => {
                level.follow = match val(said).as_deref() {
                    Some("space") => Follow::Space,
                    Some("nothing") => Follow::Nothing,
                    _ => Follow::Tab,
                };
            }
            "w:pStyle" => level.style = val(said).map(Cow::into_owned),
            "w:isLgl" => level.legal = switched(said),
            "w:pPr" => level.setting = setting(said, theme),
            "w:rPr" => level.letters = letters(said, theme),
            _ => {}
        }
    }
    level
}

fn lists(xml: &str, theme: &Theme, styles: &Styles) -> Lists {
    let tree = Element::parse(xml);
    let mut lists = Lists::default();
    let Some(root) = tree.child("w:numbering") else {
        return lists;
    };
    // The kinds that are the list of a style, by the name of the style.
    let mut of_style: HashMap<String, String> = HashMap::new();
    let mut links: Vec<(String, String)> = Vec::new();
    for kind in root.all("w:abstractNum") {
        let Some(id) = kind.get("w:abstractNumId") else {
            continue;
        };
        let mut levels: Vec<Level> = (0..9).map(Level::of).collect();
        for level in kind.all("w:lvl") {
            let at = level.number::<usize>("w:ilvl").unwrap_or(0).min(8);
            levels[at] = level_of(level, theme, Level::of(at));
        }
        if let Some(style) = kind.child("w:styleLink").and_then(val) {
            of_style.insert(style.into_owned(), id.to_string());
        }
        if let Some(style) = kind.child("w:numStyleLink").and_then(val) {
            links.push((id.to_string(), style.into_owned()));
        }
        lists.kinds.insert(id.into_owned(), levels);
    }
    for list in root.all("w:num") {
        let (Some(id), Some(kind)) = (
            list.get("w:numId"),
            list.child("w:abstractNumId").and_then(val),
        ) else {
            continue;
        };
        let mut one = OneList {
            kind: kind.into_owned(),
            ..OneList::default()
        };
        for over in list.all("w:lvlOverride") {
            let at = over.number::<usize>("w:ilvl").unwrap_or(0).min(8);
            if let Some(start) = over
                .child("w:startOverride")
                .and_then(|start| start.number("w:val"))
            {
                one.starts.insert(at, start);
            }
            if let Some(level) = over.child("w:lvl") {
                let known = lists
                    .kinds
                    .get(&one.kind)
                    .map_or_else(|| Level::of(at), |levels| levels[at].clone());
                one.levels.insert(at, level_of(level, theme, known));
            }
        }
        lists.lists.insert(id.into_owned(), one);
    }
    for (kind, style) in links {
        // The list the style is in says which kind has the levels.
        let through = styles
            .all
            .get(&style)
            .and_then(|style| style.setting.list.as_ref())
            .and_then(|list| lists.lists.get(list))
            .map(|one| one.kind.clone());
        if let Some(target) = through.or_else(|| of_style.get(&style).cloned())
            && target != kind
        {
            lists.linked.insert(kind, target);
        }
    }
    lists
}

/// A length a drawing of the old kind writes in its style: "120pt", "2in".
fn styled(style: &str, name: &str) -> Option<f32> {
    let said = style.split(';').find_map(|pair| {
        let (key, said) = pair.split_once(':')?;
        (key.trim() == name).then_some(said.trim())
    })?;
    let digits = said
        .find(|letter: char| letter.is_ascii_alphabetic())
        .unwrap_or(said.len());
    let length: f32 = said[..digits].trim().parse().ok()?;
    let points = match &said[digits..] {
        "in" => length * 72.,
        "cm" => length * 72. / 2.54,
        "mm" => length * 72. / 25.4,
        "px" => length * 0.75,
        "pc" => length * 12.,
        _ => length,
    };
    points.is_finite().then_some(points)
}

impl Reader<'_> {
    /// Hands over what was read so far. The reading ends where nobody
    /// wants more.
    fn flush(&mut self) {
        if !(self.sink)(&mut self.paper) {
            self.full = true;
        }
    }

    /// The text of a note, read where it is first called.
    fn note(&mut self, foot: bool, id: &str) -> Option<Vec<Block>> {
        let notes = if foot {
            &mut self.footnotes
        } else {
            &mut self.endnotes
        };
        let (from, to) = notes.at.remove(id)?;
        let (xml, one) = (notes.xml.clone(), notes.one);
        let theirs = std::mem::take(&mut notes.relations);
        let body = std::mem::replace(&mut self.relations, theirs);
        // The paragraph that calls the note waits for it.
        let waiting = std::mem::take(&mut self.boxes);
        let fields = std::mem::take(&mut self.fields);
        self.deep += 1;
        let tree = Element::parse(&xml[from..to]);
        let blocks = tree
            .child(one)
            .map(|note| self.blocks(note, None))
            .unwrap_or_default();
        self.deep -= 1;
        self.boxes = waiting;
        self.fields = fields;
        let theirs = std::mem::replace(&mut self.relations, body);
        if foot {
            self.footnotes.relations = theirs;
        } else {
            self.endnotes.relations = theirs;
        }
        Some(blocks)
    }

    fn count(&mut self, letters: usize) {
        self.letters += letters;
        if self.letters >= MOST_LETTERS || self.blocks >= MOST_BLOCKS {
            self.full = true;
        }
    }

    /// The blocks right inside an element: its paragraphs and tables, and
    /// those of what only wraps them.
    fn blocks(&mut self, element: &Element, around: Option<&Around>) -> Vec<Block> {
        let mut blocks = Vec::new();
        self.blocks_into(element, around, &mut blocks);
        blocks
    }

    fn blocks_into(&mut self, element: &Element, around: Option<&Around>, blocks: &mut Vec<Block>) {
        for child in element.elements() {
            if self.full || self.stop.load(Ordering::Relaxed) {
                return;
            }
            match child.name {
                "w:p" => {
                    let paragraph = self.paragraph(child, around);
                    blocks.append(&mut self.boxes);
                    self.blocks += 1;
                    blocks.push(Block::Paragraph(paragraph));
                }
                "w:tbl" => {
                    self.table(child, blocks);
                }
                "w:sdt" => {
                    if let Some(content) = child.child("w:sdtContent") {
                        self.blocks_into(content, around, blocks);
                    }
                }
                "w:ins" | "w:moveTo" | "w:customXml" | "w:smartTag" | "w:sdtContent" => {
                    self.blocks_into(child, around, blocks);
                }
                "mc:AlternateContent" => {
                    if let Some(chosen) = child.child("mc:Choice").or(child.child("mc:Fallback")) {
                        self.blocks_into(chosen, around, blocks);
                    }
                }
                _ => {}
            }
        }
    }

    fn paragraph(&mut self, element: &Element, around: Option<&Around>) -> Paragraph {
        let said = element.child("w:pPr");
        let style_id = said
            .and_then(|said| said.child("w:pStyle"))
            .and_then(val)
            .map(Cow::into_owned)
            .or_else(|| self.styles.usual.clone());
        let style = style_id
            .as_deref()
            .map(|id| self.styles.settled(id))
            .unwrap_or_default();
        let direct = said
            .map(|said| setting(said, &self.theme))
            .unwrap_or_default();
        // The list it is in, and how deep.
        let from_style = direct.list.is_none();
        let list = direct
            .list
            .clone()
            .or_else(|| style.setting.list.clone())
            .filter(|list| list != "0");
        let level = list.as_deref().map(|list| {
            direct
                .level
                .or(if from_style {
                    style.setting.level
                } else {
                    None
                })
                .or_else(|| {
                    style_id
                        .as_deref()
                        .and_then(|style| self.lists.level_of(list, style))
                })
                .unwrap_or(0)
                .min(8)
        });
        let of_level = list
            .as_deref()
            .zip(level)
            .and_then(|(list, level)| self.lists.level(list, level))
            .cloned();

        let mut all = self.styles.setting.clone();
        let mut base = self.styles.letters.clone();
        if let Some(around) = around {
            all.with(&around.setting);
            base.with(&around.letters);
        }
        // A list a style puts its paragraphs in sets them under the style,
        // and one a paragraph is put in by itself sets them over it.
        match &of_level {
            Some(level) if from_style => {
                all.with(&level.setting.indents());
                all.with(&style.setting);
                all.tabs.extend(level.setting.tabs.iter().copied());
            }
            Some(level) => {
                all.with(&style.setting);
                all.with(&level.setting);
            }
            None => all.with(&style.setting),
        }
        all.with(&direct);
        base.with(&style.letters);
        let mut mark = base.clone();
        if let Some(said) = said.and_then(|said| said.child("w:rPr")) {
            mark.with(&letters(said, &self.theme));
        }

        let mut items = Vec::new();
        if let (Some(list), Some(level), Some(of_level)) = (&list, level, &of_level)
            && let Some(label) = self.lists.next(list, level)
        {
            let mut look = mark.clone();
            // The sign of a list has the size of its text, but not what
            // was done to single words of it.
            look.underline = None;
            look.highlight = None;
            let symbols = of_level.letters.family.clone();
            look.with(&of_level.letters);
            let label = if of_level.format == "bullet" {
                let sign = bullet_sign(&label, symbols.as_deref());
                if sign != label {
                    look.family = mark.family.clone();
                }
                sign
            } else {
                label
            };
            if !label.is_empty() {
                let look = look.look();
                match of_level.follow {
                    Follow::Tab => {
                        items.push(Item::Text(label, look.clone()));
                        items.push(Item::Tab(look));
                    }
                    Follow::Space => items.push(Item::Text(format!("{label} "), look)),
                    Follow::Nothing => items.push(Item::Text(label, look)),
                }
            }
        }
        self.fields.clear();
        self.inline(element, &base, &mut items);

        let mut tabs: Vec<Tab> = all
            .tabs
            .iter()
            .filter_map(|(at, what)| {
                what.map(|(stop, leader)| Tab {
                    at: *at,
                    stop,
                    leader,
                })
            })
            .collect();
        tabs.sort_by(|one, other| one.at.total_cmp(&other.at));
        let kind = style_id.as_deref().map_or(0, |id| {
            id.bytes()
                .fold(17u32, |sum, byte| sum.wrapping_mul(31) + u32::from(byte))
        });
        let side = |place: usize| all.edges[place].flatten();
        Paragraph {
            items,
            align: all.align.unwrap_or_default(),
            left: all.left.unwrap_or(0.),
            right: all.right.unwrap_or(0.),
            first: all.first.unwrap_or(0.),
            before: all.before.unwrap_or(0.),
            after: all.after.unwrap_or(0.),
            leading: all.leading.unwrap_or(Leading::Times(1.)),
            tabs,
            page_before: all.page_before.unwrap_or(false),
            with_next: all.with_next.unwrap_or(false),
            whole: all.whole.unwrap_or(false),
            widows: all.widows.unwrap_or(true),
            fill: all.fill.flatten(),
            edges: [side(0), side(1), side(2), side(3)],
            tight: all.tight.unwrap_or(false),
            kind,
            mark: mark.look(),
        }
    }

    /// Whether what a run says is on show: not inside the words a field is
    /// worked out from, nor where the field is worked out here.
    fn showing(&self) -> bool {
        self.fields.iter().all(|field| field.shown && !field.skip)
    }

    /// What a field shows when it is worked out here: the number of the
    /// page and how many there are, at a head or a foot.
    fn worked_out(&self, says: &str, look: &Look) -> Option<Item> {
        if !self.margin {
            return None;
        }
        match says
            .split_whitespace()
            .next()?
            .to_ascii_uppercase()
            .as_str()
        {
            "PAGE" => Some(Item::PageNumber(look.clone())),
            "NUMPAGES" | "SECTIONPAGES" => Some(Item::PageCount(look.clone())),
            _ => None,
        }
    }

    /// What stands in the lines of a paragraph: its runs, and what wraps
    /// them.
    fn inline(&mut self, element: &Element, base: &Letters, items: &mut Vec<Item>) {
        for child in element.elements() {
            match child.name {
                "w:r" => self.run(child, base, items),
                "w:hyperlink" | "w:ins" | "w:moveTo" | "w:smartTag" | "w:customXml"
                | "w:sdtContent" | "w:bdo" | "w:dir" => self.inline(child, base, items),
                "w:sdt" => {
                    if let Some(content) = child.child("w:sdtContent") {
                        self.inline(content, base, items);
                    }
                }
                "w:fldSimple" => {
                    let says = child.get("w:instr").unwrap_or_default();
                    match self.worked_out(&says, &base.look()) {
                        Some(item) => items.push(item),
                        None => self.inline(child, base, items),
                    }
                }
                "m:oMath" | "m:oMathPara" => {
                    let mut text = String::new();
                    fn gather(element: &Element, text: &mut String) {
                        for child in element.elements() {
                            if child.name == "m:t" {
                                text.push_str(&child.text());
                            } else {
                                gather(child, text);
                            }
                        }
                    }
                    gather(child, &mut text);
                    if !text.is_empty() && self.showing() {
                        self.count(text.len());
                        items.push(Item::Text(text, base.look()));
                    }
                }
                "mc:AlternateContent" => {
                    if let Some(chosen) = child.child("mc:Choice").or(child.child("mc:Fallback")) {
                        self.inline(chosen, base, items);
                    }
                }
                _ => {}
            }
        }
    }

    fn run(&mut self, element: &Element, base: &Letters, items: &mut Vec<Item>) {
        let mut all = base.clone();
        if let Some(said) = element.child("w:rPr") {
            if let Some(style) = said.child("w:rStyle").and_then(val) {
                all.with(&self.styles.settled(&style).letters);
            }
            all.with(&letters(said, &self.theme));
        }
        let hidden = all.hidden == Some(true);
        let look = all.look();
        let push = |reader: &mut Self, text: &str, items: &mut Vec<Item>| {
            if text.is_empty() || hidden || !reader.showing() {
                return;
            }
            reader.count(text.len());
            match items.last_mut() {
                Some(Item::Text(before, known)) if *known == look => before.push_str(text),
                _ => items.push(Item::Text(text.to_string(), look.clone())),
            }
        };
        for child in element.elements() {
            match child.name {
                "w:t" => {
                    let text = child.text();
                    if text.contains(['\n', '\t', '\r']) {
                        push(self, &text.replace(['\n', '\t', '\r'], " "), items);
                    } else {
                        push(self, &text, items);
                    }
                }
                "w:tab" if !hidden && self.showing() => items.push(Item::Tab(look.clone())),
                "w:br" | "w:cr" if !hidden && self.showing() => {
                    items.push(match child.get("w:type").as_deref() {
                        Some("page" | "column") => Item::Page,
                        _ => Item::Line,
                    });
                }
                "w:noBreakHyphen" => push(self, "\u{2011}", items),
                "w:sym" => {
                    let sign = child
                        .get("w:char")
                        .and_then(|code| u32::from_str_radix(&code, 16).ok())
                        .and_then(char::from_u32)
                        .map(String::from)
                        .unwrap_or_default();
                    let family = child.get("w:font");
                    push(self, &bullet_sign(&sign, family.as_deref()), items);
                }
                "w:fldChar" => match child.get("w:fldCharType").as_deref() {
                    Some("begin") => self.fields.push(Field {
                        says: String::new(),
                        shown: false,
                        skip: false,
                    }),
                    Some("separate") => {
                        let outer = self.fields.len() <= 1 || {
                            let above = &self.fields[self.fields.len() - 2];
                            above.shown && !above.skip
                        };
                        let item = self
                            .fields
                            .last()
                            .filter(|_| outer && !hidden)
                            .and_then(|field| self.worked_out(&field.says, &look));
                        if let Some(field) = self.fields.last_mut() {
                            field.shown = true;
                            field.skip = item.is_some();
                        }
                        items.extend(item);
                    }
                    Some("end") => {
                        // A field with nothing to show is still worked out.
                        if let Some(field) = self.fields.pop()
                            && !field.shown
                            && self.showing()
                            && let Some(item) = self.worked_out(&field.says, &look)
                        {
                            items.push(item);
                        }
                    }
                    _ => {}
                },
                "w:instrText" => {
                    if let Some(field) = self.fields.last_mut()
                        && !field.shown
                    {
                        field.says.push_str(&child.text());
                    }
                }
                "w:footnoteReference" | "w:endnoteReference" if !hidden && self.showing() => {
                    let Some(id) = child.get("w:id") else {
                        continue;
                    };
                    let custom = child.on("w:customMarkFollows") == Some(true);
                    let foot = child.name == "w:footnoteReference";
                    let Some(mut body) = self.note(foot, &id) else {
                        continue;
                    };
                    let number = if foot {
                        self.noted += 1;
                        self.noted.to_string()
                    } else {
                        in_roman(self.ended.len() as u64 + 1)
                    };
                    numbered(&mut body, &number);
                    if !custom {
                        items.push(Item::Text(number, look.clone()));
                    }
                    if foot {
                        self.paper.notes.push(body);
                        items.push(Item::Note(self.paper.notes.len() - 1));
                    } else {
                        self.ended.push(body);
                    }
                }
                "w:footnoteRef" | "w:endnoteRef" => push(self, NUMBER, items),
                "w:drawing" if !hidden && self.showing() => self.drawing(child, items),
                "w:pict" | "w:object" if !hidden && self.showing() => {
                    self.old_drawing(child, items)
                }
                "mc:AlternateContent" => {
                    if let Some(chosen) = child.child("mc:Choice").or(child.child("mc:Fallback")) {
                        self.run_drawings(chosen, items);
                    }
                }
                "w:ruby" => {
                    if let Some(under) = child.child("w:rubyBase") {
                        self.inline(under, base, items);
                    }
                }
                _ => {}
            }
        }
    }

    fn run_drawings(&mut self, element: &Element, items: &mut Vec<Item>) {
        if !self.showing() {
            return;
        }
        for child in element.elements() {
            match child.name {
                "w:drawing" => self.drawing(child, items),
                "w:pict" | "w:object" => self.old_drawing(child, items),
                _ => {}
            }
        }
    }

    /// The colour a shape is filled or drawn with.
    fn drawn_colour(&self, element: &Element) -> Option<u32> {
        let solid = element.child("a:solidFill")?;
        solid.elements().find_map(|kind| match kind.name {
            "a:srgbClr" => kind.get("val").and_then(|val| hex(&val)),
            "a:schemeClr" => kind.get("val").and_then(|name| self.theme.colour(&name)),
            "a:sysClr" => kind.get("lastClr").and_then(|val| hex(&val)),
            _ => None,
        })
    }

    fn drawing(&mut self, element: &Element, items: &mut Vec<Item>) {
        for frame in element.elements() {
            let inline = match frame.name {
                "wp:inline" => true,
                "wp:anchor" => false,
                _ => continue,
            };
            let extent = frame.child("wp:extent");
            let wide = extent.and_then(|extent| emu(extent, "cx")).unwrap_or(0.);
            let tall = extent.and_then(|extent| emu(extent, "cy")).unwrap_or(0.);
            let place = if inline {
                Place::Inline
            } else {
                anchored(frame)
            };
            let Some(data) = frame.find("a:graphicData") else {
                continue;
            };
            for held in data.elements() {
                match held.name {
                    "pic:pic" => self.picture(held, wide, tall, place, items),
                    "wps:wsp" => self.text_box(held, wide, place),
                    "wpg:wgp" | "wpc:wpc" => {
                        // The size of each thing in a group is written in
                        // the group's own units.
                        let scale = held
                            .path(&["wpg:grpSpPr", "a:xfrm", "a:chExt"])
                            .and_then(|inner| emu(inner, "cx"))
                            .filter(|inner| *inner > 0.)
                            .map_or(1., |inner| wide / inner);
                        self.group(held, scale, place, items);
                    }
                    _ => {}
                }
            }
        }
    }

    fn group(&mut self, element: &Element, scale: f32, place: Place, items: &mut Vec<Item>) {
        let own = |shape: &Element, properties: &str| {
            shape
                .path(&[properties, "a:xfrm", "a:ext"])
                .map(|extent| {
                    (
                        emu(extent, "cx").unwrap_or(0.) * scale,
                        emu(extent, "cy").unwrap_or(0.) * scale,
                    )
                })
                .unwrap_or((0., 0.))
        };
        let apart = match place {
            Place::Inline => Place::Inline,
            _ => Place::Apart(Across::Centre),
        };
        for child in element.elements() {
            match child.name {
                "pic:pic" => {
                    let (wide, tall) = own(child, "pic:spPr");
                    self.picture(child, wide, tall, apart, items);
                }
                "wps:wsp" => {
                    let (wide, _) = own(child, "wps:spPr");
                    self.text_box(child, wide, place);
                }
                "wpg:grpSp" => self.group(child, scale, place, items),
                _ => {}
            }
        }
    }

    fn picture(
        &mut self,
        element: &Element,
        wide: f32,
        tall: f32,
        place: Place,
        items: &mut Vec<Item>,
    ) {
        let Some(fill) = element.child("pic:blipFill") else {
            return;
        };
        let Some(part) = fill
            .child("a:blip")
            .and_then(|blip| blip.get("r:embed"))
            .and_then(|id| self.relations.get(&*id))
            .filter(|part| decodable(part))
            .cloned()
        else {
            return;
        };
        if wide < 1. || tall < 1. {
            return;
        }
        let crop = fill.child("a:srcRect").map_or([0.; 4], |cut| {
            ["l", "t", "r", "b"].map(|side| {
                cut.number::<f32>(side)
                    .map_or(0., |share| (share / 100_000.).clamp(0., 0.95))
            })
        });
        if let Some(file) = self.paper.picture(Kept::Part(part), crop, wide) {
            items.push(Item::Picture(Picture {
                file,
                wide,
                tall,
                place,
            }));
        }
    }

    /// A box of text as a table of one cell, which stands before its
    /// paragraph.
    fn text_box(&mut self, shape: &Element, wide: f32, place: Place) {
        let Some(content) = shape.find("w:txbxContent") else {
            return;
        };
        let properties = shape.child("wps:spPr");
        let fill = properties.and_then(|properties| self.drawn_colour(properties));
        let line = properties
            .and_then(|properties| properties.child("a:ln"))
            .filter(|line| line.child("a:noFill").is_none())
            .and_then(|line| {
                Some(Edge {
                    colour: self.drawn_colour(line)?,
                    width: emu(line, "w").unwrap_or(0.75).clamp(0.25, 12.),
                    space: 0.,
                })
            });
        let body = shape.child("wps:bodyPr");
        let inset = |name: &str, usual: f32| {
            body.and_then(|body| emu(body, name))
                .unwrap_or(usual)
                .clamp(0., 72.)
        };
        let insets = [
            inset("lIns", 7.2),
            inset("tIns", 3.6),
            inset("rIns", 7.2),
            inset("bIns", 3.6),
        ];
        self.boxed(content, wide, place, fill, line, insets);
    }

    fn boxed(
        &mut self,
        content: &Element,
        wide: f32,
        place: Place,
        fill: Option<u32>,
        line: Option<Edge>,
        insets: [f32; 4],
    ) {
        // The boxes of the paragraph around this one wait for it.
        let waiting = std::mem::take(&mut self.boxes);
        let fields = std::mem::take(&mut self.fields);
        self.deep += 1;
        let blocks = self.blocks(content, None);
        self.deep -= 1;
        self.boxes = waiting;
        self.fields = fields;
        if blocks.is_empty() {
            return;
        }
        let across = match place {
            Place::Apart(across) | Place::Over { across, .. } => across,
            Place::Inline => Across::Left,
        };
        let (indent, align) = match across {
            Across::Left => (0., Align::Left),
            Across::Centre => (0., Align::Centre),
            Across::Right => (0., Align::Right),
            Across::At(x) => (x, Align::Left),
            Across::OnPage(_) => (0., Align::Left),
        };
        self.boxes.push(Block::Table(Table {
            columns: vec![if wide >= 12. { wide } else { 144. }],
            rows: vec![Row {
                cells: vec![Cell {
                    blocks,
                    fill,
                    edges: [line; 4],
                    insets,
                    ..Cell::default()
                }],
                ..Row::default()
            }],
            indent,
            align,
            share: 0.,
            goes_on: false,
        }));
    }

    /// A drawing of the kind Word wrote before 2007: a picture, or a box
    /// of text.
    fn old_drawing(&mut self, element: &Element, items: &mut Vec<Item>) {
        for shape in element.elements() {
            let style = shape.get("style").unwrap_or_default();
            let wide = styled(&style, "width").unwrap_or(0.);
            let tall = styled(&style, "height").unwrap_or(0.);
            let loose = style.contains("position:absolute");
            if let Some(part) = shape
                .find("v:imagedata")
                .and_then(|data| data.get("r:id"))
                .and_then(|id| self.relations.get(&*id))
                .filter(|part| decodable(part))
                .cloned()
            {
                if wide >= 1.
                    && tall >= 1.
                    && let Some(file) = self.paper.picture(Kept::Part(part), [0.; 4], wide)
                {
                    let place = if loose {
                        Place::Over {
                            across: if style.contains("mso-position-horizontal:center") {
                                Across::Centre
                            } else {
                                Across::At(styled(&style, "margin-left").unwrap_or(0.))
                            },
                            down: Down::Line(styled(&style, "margin-top").unwrap_or(0.)),
                            behind: true,
                        }
                    } else {
                        Place::Inline
                    };
                    items.push(Item::Picture(Picture {
                        file,
                        wide,
                        tall,
                        place,
                    }));
                }
            } else if let Some(content) = shape.find("w:txbxContent") {
                let fill = shape.get("fillcolor").and_then(|colour| hex(&colour));
                let line = (shape.on("stroked") != Some(false)).then_some(Edge {
                    colour: shape
                        .get("strokecolor")
                        .and_then(|colour| hex(&colour))
                        .unwrap_or(BLACK),
                    width: 0.75,
                    space: 0.,
                });
                let place = if loose {
                    Place::Apart(Across::At(styled(&style, "margin-left").unwrap_or(0.)))
                } else {
                    Place::Inline
                };
                self.boxed(content, wide, place, fill, line, [7.2, 3.6, 7.2, 3.6]);
            }
        }
    }

    fn table(&mut self, element: &Element, blocks: &mut Vec<Block>) {
        let said = element.child("w:tblPr");
        let style = said
            .and_then(|said| said.child("w:tblStyle"))
            .and_then(val)
            .map(Cow::into_owned)
            .or_else(|| self.styles.usual_table.clone());
        let mut grid = style
            .as_deref()
            .map(|id| self.styles.settled(id).grid.clone())
            .unwrap_or_default();
        // The lines a table style draws are those of all its cells.
        for (edge, of_style) in grid.edges.iter_mut().zip(grid.whole.edges) {
            if edge.is_none() {
                *edge = of_style;
            }
        }
        let mut shown = Shown {
            first_row: true,
            last_row: false,
            first_column: true,
            last_column: false,
            rows: true,
            columns: false,
        };
        let mut share = 0.;
        let mut fixed = false;
        if let Some(said) = said {
            grid_of(said, &self.theme, &mut grid);
            fixed = said
                .child("w:tblLayout")
                .and_then(|layout| layout.get("w:type"))
                .is_some_and(|kind| kind == "fixed");
            if let Some(look) = said.child("w:tblLook") {
                let bits = val(look)
                    .and_then(|bits| u32::from_str_radix(&bits, 16).ok())
                    .unwrap_or(0x04A0);
                let says = |name: &str, bit: u32| look.on(name).unwrap_or(bits & bit != 0);
                shown = Shown {
                    first_row: says("w:firstRow", 0x20),
                    last_row: says("w:lastRow", 0x40),
                    first_column: says("w:firstColumn", 0x80),
                    last_column: says("w:lastColumn", 0x100),
                    rows: !says("w:noHBand", 0x200),
                    columns: !says("w:noVBand", 0x400),
                };
            }
            if let Some(width) = said.child("w:tblW")
                && width.get("w:type").as_deref() == Some("pct")
            {
                // Fiftieths of a hundredth, or a figure with its sign.
                let said = width.get("w:w").unwrap_or_default();
                share = match said.strip_suffix('%') {
                    Some(percent) => percent.trim().parse::<f32>().unwrap_or(0.) / 100.,
                    None => said.trim().parse::<f32>().unwrap_or(0.) / 5000.,
                }
                .clamp(0., 1.);
            }
        }
        let mut columns: Vec<f32> = element
            .child("w:tblGrid")
            .map(|said| {
                said.all("w:gridCol")
                    .map(|column| twips(column, "w:w").unwrap_or(0.).max(0.))
                    .collect()
            })
            .unwrap_or_default();

        let mut raw_rows = Vec::new();
        fn rows_in<'e, 't>(element: &'e Element<'t>, rows: &mut Vec<&'e Element<'t>>) {
            for child in element.elements() {
                match child.name {
                    "w:tr" => rows.push(child),
                    "w:sdt" | "w:sdtContent" | "w:ins" | "w:moveTo" | "w:customXml" => {
                        rows_in(child, rows);
                    }
                    _ => {}
                }
            }
        }
        rows_in(element, &mut raw_rows);
        let row_count = raw_rows.len();
        if row_count == 0 {
            return;
        }
        let across = |row: &Element| -> usize {
            let mut cells = Vec::new();
            cells_in(row, &mut cells);
            cells
                .iter()
                .map(|cell| {
                    cell.path(&["w:tcPr", "w:gridSpan"])
                        .and_then(|span| span.number::<usize>("w:val"))
                        .unwrap_or(1)
                        .clamp(1, 64)
                })
                .sum::<usize>()
                + row
                    .path(&["w:trPr", "w:gridBefore"])
                    .and_then(|before| before.number::<usize>("w:val"))
                    .unwrap_or(0)
                    .min(64)
        };
        let column_count = raw_rows
            .iter()
            .map(|row| across(row))
            .max()
            .unwrap_or(0)
            .max(columns.len());
        if columns.iter().all(|column| *column < 1.) {
            columns.clear();
        }
        let (band_rows, band_columns) = (grid.bands.0.unwrap_or(1), grid.bands.1.unwrap_or(1));
        let usual_insets = [
            grid.insets[0].unwrap_or(5.4),
            grid.insets[1].unwrap_or(0.),
            grid.insets[2].unwrap_or(5.4),
            grid.insets[3].unwrap_or(0.),
        ];
        // The widths the cells ask for are the table's where it has no
        // grid, and where its grid is not what holds its columns.
        let mut said_widths: Vec<(f32, bool)> = Vec::new();
        for raw in &raw_rows {
            let mut column = raw
                .path(&["w:trPr", "w:gridBefore"])
                .and_then(|before| before.number::<usize>("w:val"))
                .unwrap_or(0)
                .min(64);
            let mut raw_cells = Vec::new();
            cells_in(raw, &mut raw_cells);
            for raw_cell in raw_cells {
                let about = raw_cell.child("w:tcPr");
                let span = about
                    .and_then(|about| about.child("w:gridSpan"))
                    .and_then(|span| span.number::<usize>("w:val"))
                    .unwrap_or(1)
                    .clamp(1, 64);
                let end = column + span;
                let width = about
                    .and_then(|about| about.child("w:tcW"))
                    .filter(|said| said.get("w:type").is_none_or(|kind| kind == "dxa"))
                    .and_then(|said| twips(said, "w:w"))
                    .filter(|width| *width >= 1.);
                if let Some(width) = width {
                    // A cell of one column says how wide the column is,
                    // and one of several only about how wide.
                    for at in column..end.min(64) {
                        if said_widths.len() <= at {
                            said_widths.resize(at + 1, (0., false));
                        }
                        if !said_widths[at].1 {
                            said_widths[at] = (width / span as f32, span == 1);
                        }
                    }
                }
                column = end;
            }
        }
        let said_widths: Vec<f32> = said_widths.into_iter().map(|(width, _)| width).collect();
        let all_said = column_count > 0
            && said_widths.len() >= column_count
            && said_widths.iter().all(|width| *width >= 1.);
        if columns.is_empty() {
            if all_said {
                columns = said_widths;
            } else {
                columns = vec![468. / column_count.max(1) as f32; column_count];
                share = 1.;
            }
        } else if !fixed
            && all_said
            && columns.len() == said_widths.len()
            && columns
                .iter()
                .zip(&said_widths)
                .any(|(grid, said)| (grid - said).abs() > 1.)
        {
            columns = said_widths;
        }
        let (indent, align) = (grid.indent.unwrap_or(0.), grid.align.unwrap_or_default());
        let mut rows = Vec::new();
        // Rows of it were handed over already.
        let mut handed = false;
        for (number, raw) in raw_rows.iter().enumerate() {
            if self.full || self.stop.load(Ordering::Relaxed) {
                break;
            }
            self.blocks += 1;
            let about = raw.child("w:trPr");
            let mut row = Row::default();
            if let Some(about) = about {
                if let Some(height) = about.child("w:trHeight") {
                    row.least = twips(height, "w:val").unwrap_or(0.).clamp(0., 1440.);
                }
                row.head = about.child("w:tblHeader").is_some_and(switched);
                row.whole = about.child("w:cantSplit").is_some_and(switched);
            }
            let mut column = about
                .and_then(|about| about.child("w:gridBefore"))
                .and_then(|before| before.number::<usize>("w:val"))
                .unwrap_or(0)
                .min(64);
            if column > 0 {
                row.cells.push(Cell {
                    span: column,
                    ..Cell::default()
                });
            }
            let mut raw_cells = Vec::new();
            cells_in(raw, &mut raw_cells);
            for raw_cell in raw_cells {
                let about = raw_cell.child("w:tcPr");
                let span = about
                    .and_then(|about| about.child("w:gridSpan"))
                    .and_then(|span| span.number::<usize>("w:val"))
                    .unwrap_or(1)
                    .clamp(1, 64);
                let end = column + span;
                // The parts of the table style the cell is in, each over
                // the one before.
                let first_row = shown.first_row && number == 0;
                let last_row = shown.last_row && number + 1 == row_count && row_count > 1;
                let first_column = shown.first_column && column == 0;
                let last_column = shown.last_column && end >= column_count && column_count > 1;
                let mut part = grid.whole.clone();
                let over = |name: &str, part: &mut Part| {
                    if let Some(said) = grid.parts.get(name) {
                        part.with(said);
                        true
                    } else {
                        false
                    }
                };
                // Which of the lines of a part are the cell's own: those
                // between its rows are, in a band of columns, and so on.
                let mut cell_edges = [
                    if column == 0 {
                        grid.edges[0]
                    } else {
                        grid.edges[5]
                    },
                    if number == 0 {
                        grid.edges[1]
                    } else {
                        grid.edges[4]
                    },
                    if end >= column_count {
                        grid.edges[2]
                    } else {
                        grid.edges[5]
                    },
                    if number + 1 == row_count {
                        grid.edges[3]
                    } else {
                        grid.edges[4]
                    },
                ];
                let lines = |said: &[Option<Option<Edge>>; 6],
                             rows: bool,
                             edges: &mut [Option<Option<Edge>>; 4]| {
                    let pick = |outer: Option<Option<Edge>>,
                                inner: Option<Option<Edge>>,
                                at_edge: bool| {
                        if at_edge {
                            outer.or(inner)
                        } else {
                            inner.or(outer)
                        }
                    };
                    let sides = if rows {
                        [
                            pick(said[0], said[5], column == 0),
                            said[1],
                            pick(said[2], said[5], end >= column_count),
                            said[3],
                        ]
                    } else {
                        [
                            said[0],
                            pick(said[1], said[4], number == 0),
                            said[2],
                            pick(said[3], said[4], number + 1 == row_count),
                        ]
                    };
                    for (edge, side) in edges.iter_mut().zip(sides) {
                        if side.is_some() {
                            *edge = side;
                        }
                    }
                };
                if shown.columns && !first_column && !last_column {
                    let band = (column - usize::from(shown.first_column)) / band_columns;
                    let name = if band % 2 == 0 {
                        "band1Vert"
                    } else {
                        "band2Vert"
                    };
                    if over(name, &mut part) {
                        lines(&grid.parts[name].edges, false, &mut cell_edges);
                    }
                }
                if shown.rows && !first_row && !last_row {
                    let band = (number - usize::from(shown.first_row)) / band_rows;
                    let name = if band % 2 == 0 {
                        "band1Horz"
                    } else {
                        "band2Horz"
                    };
                    if over(name, &mut part) {
                        lines(&grid.parts[name].edges, true, &mut cell_edges);
                    }
                }
                for (name, applies, rows) in [
                    ("firstRow", first_row, true),
                    ("lastRow", last_row, true),
                    ("firstCol", first_column, false),
                    ("lastCol", last_column, false),
                ] {
                    if applies && over(name, &mut part) {
                        lines(&grid.parts[name].edges, rows, &mut cell_edges);
                    }
                }
                let mut cell = Cell {
                    span,
                    insets: usual_insets,
                    ..Cell::default()
                };
                if let Some(about) = about {
                    if let Some(said) = about.child("w:shd") {
                        part.fill = Some(shade(said, &self.theme));
                    }
                    if let Some(said) = about.child("w:tcBorders") {
                        let said = edges(said, &self.theme);
                        for (edge, side) in cell_edges.iter_mut().zip(&said[..4]) {
                            if side.is_some() {
                                *edge = *side;
                            }
                        }
                    }
                    if let Some(merged) = about.child("w:vMerge") {
                        cell.joined = if val(merged).as_deref() == Some("restart") {
                            Joined::Starts
                        } else {
                            Joined::GoesOn
                        };
                    }
                    if let Some(said) = about.child("w:tcMar") {
                        for side in said.elements() {
                            let place = match side.name {
                                "w:left" | "w:start" => 0,
                                "w:top" => 1,
                                "w:right" | "w:end" => 2,
                                "w:bottom" => 3,
                                _ => continue,
                            };
                            if let Some(inset) = twips(side, "w:w") {
                                cell.insets[place] = inset.clamp(0., 72.);
                            }
                        }
                    }
                    cell.anchor = match about.child("w:vAlign").and_then(val).as_deref() {
                        Some("center") => Anchor::Middle,
                        Some("bottom") => Anchor::Bottom,
                        _ => Anchor::Top,
                    };
                }
                cell.fill = part.fill.flatten();
                cell.edges = cell_edges.map(Option::flatten);
                if cell.joined != Joined::GoesOn {
                    let around = Around {
                        letters: part.letters,
                        setting: part.setting,
                    };
                    self.deep += 1;
                    cell.blocks = self.blocks(raw_cell, Some(&around));
                    self.deep -= 1;
                }
                row.cells.push(cell);
                column = end;
            }
            rows.push(row);
            // A long table of the body is handed over a stretch at a time,
            // between two rows that share no cell.
            if self.deep == 0
                && rows.len() >= STRETCH
                && raw_rows.get(number + 1).is_some_and(|next| !goes_on(next))
            {
                alone(&mut rows);
                self.paper.blocks.append(blocks);
                self.paper.blocks.push(Block::Table(Table {
                    columns: columns.clone(),
                    rows: std::mem::take(&mut rows),
                    indent,
                    align,
                    share,
                    goes_on: handed,
                }));
                handed = true;
                self.flush();
            }
        }
        alone(&mut rows);
        if !rows.is_empty() || !handed {
            blocks.push(Block::Table(Table {
                columns,
                rows,
                indent,
                align,
                share,
                goes_on: handed,
            }));
        }
    }

    /// A head or a foot, read from its part.
    fn margin<R: Read + Seek>(
        &mut self,
        package: &mut Package<R>,
        part: &str,
        root: &str,
    ) -> Vec<Block> {
        if let Some(known) = self.margins.get(part) {
            return known.clone();
        }
        let Some((xml, _)) = package.text(part) else {
            return Vec::new();
        };
        let relations = package.relations(part);
        let body = std::mem::replace(&mut self.relations, relations);
        self.deep += 1;
        let was = std::mem::replace(&mut self.margin, true);
        let tree = Element::parse(&xml);
        let blocks = tree
            .child(root)
            .map(|root| self.blocks(root, None))
            .unwrap_or_default();
        self.margin = was;
        self.deep -= 1;
        self.relations = body;
        self.margins.insert(part.to_string(), blocks.clone());
        blocks
    }

    /// The paper of a section, and what stands at its head and its foot.
    fn section<R: Read + Seek>(&mut self, package: &mut Package<R>, said: &Element) -> Section {
        let mut section = Section::default();
        if let Some(size) = said.child("w:pgSz") {
            section.size = (
                twips(size, "w:w").unwrap_or(612.),
                twips(size, "w:h").unwrap_or(792.),
            );
        }
        if let Some(margins) = said.child("w:pgMar") {
            let side = |name: &str, usual: f32| twips(margins, name).map_or(usual, f32::abs);
            section.margins = [
                side("w:left", 72.) + side("w:gutter", 0.),
                side("w:top", 72.),
                side("w:right", 72.),
                side("w:bottom", 72.),
            ];
            section.head_at = side("w:header", 36.);
            section.foot_at = side("w:footer", 36.);
        }
        section.new_page = said
            .child("w:type")
            .and_then(val)
            .is_none_or(|kind| kind != "continuous");
        let own_first = said.child("w:titlePg").is_some_and(switched);
        for (name, root, kept) in [
            ("w:headerReference", "w:hdr", 0),
            ("w:footerReference", "w:ftr", 1),
        ] {
            for reference in said.all(name) {
                let Some(part) = reference
                    .get("r:id")
                    .and_then(|id| self.relations.get(&*id))
                    .cloned()
                else {
                    continue;
                };
                let place = match reference.get("w:type").as_deref() {
                    Some("first") => 1,
                    Some("even") => continue,
                    _ => 0,
                };
                let blocks = self.margin(package, &part, root);
                if kept == 0 {
                    self.heads[place] = Some(blocks);
                } else {
                    self.feet[place] = Some(blocks);
                }
            }
        }
        section.head = self.heads[0].clone().unwrap_or_default();
        section.foot = self.feet[0].clone().unwrap_or_default();
        if own_first {
            section.first_head = Some(self.heads[1].clone().unwrap_or_default());
            section.first_foot = Some(self.feet[1].clone().unwrap_or_default());
        }
        section.sound()
    }
}

/// The notes of a part of a document, found and not read yet.
fn notes<R: Read + Seek>(
    package: &mut Package<R>,
    folder: &str,
    name: &str,
    root: &str,
    one: &'static str,
) -> Notes {
    let part = format!("{folder}{name}");
    let Some((xml, _)) = package.text(&part) else {
        return Notes::default();
    };
    let base = xml.as_ptr() as usize;
    let mut at = HashMap::new();
    for (kind, source) in each(&xml, root) {
        if kind != one {
            continue;
        }
        let Some(Token::Open { attributes, .. }) = Tokens::new(source).next() else {
            continue;
        };
        // The line between the text and the notes is a note too.
        if attribute(attributes, "w:type").is_some_and(|kind| kind != "normal") {
            continue;
        }
        if let Some(id) = attribute(attributes, "w:id") {
            let from = source.as_ptr() as usize - base;
            at.insert(id.into_owned(), (from, from + source.len()));
        }
    }
    Notes {
        relations: package.relations(&part),
        xml: xml.into(),
        at,
        one,
    }
}

/// Whether a cell of a row goes on from the one above it.
fn goes_on(row: &Element) -> bool {
    let mut cells = Vec::new();
    cells_in(row, &mut cells);
    cells.iter().any(|cell| {
        cell.path(&["w:tcPr", "w:vMerge"])
            .is_some_and(|merged| val(merged).as_deref() != Some("restart"))
    })
}

/// Makes a cell that starts nothing and goes on from nothing stand alone.
fn alone(rows: &mut [Row]) {
    for number in 0..rows.len() {
        let mut column = 0;
        for place in 0..rows[number].cells.len() {
            let (span, joined) = {
                let cell = &rows[number].cells[place];
                (cell.span, cell.joined)
            };
            if joined == Joined::GoesOn {
                let above = number.checked_sub(1).is_some_and(|above| {
                    let mut at = 0;
                    rows[above].cells.iter().any(|cell| {
                        let here = at == column && cell.joined != Joined::No;
                        at += cell.span;
                        here
                    })
                });
                if !above {
                    rows[number].cells[place].joined = Joined::No;
                }
            }
            column += span;
        }
    }
}

fn cells_in<'e, 't>(row: &'e Element<'t>, cells: &mut Vec<&'e Element<'t>>) {
    for child in row.elements() {
        match child.name {
            "w:tc" => cells.push(child),
            "w:sdt" | "w:sdtContent" | "w:ins" | "w:moveTo" | "w:customXml" => {
                cells_in(child, cells);
            }
            _ => {}
        }
    }
}

/// Writes the number of a note where its text keeps the place for it.
fn numbered(blocks: &mut [Block], number: &str) {
    for block in blocks {
        let Block::Paragraph(paragraph) = block else {
            continue;
        };
        for item in &mut paragraph.items {
            if let Item::Text(text, _) = item
                && text.contains(NUMBER)
            {
                *text = text.replace(NUMBER, number);
                return;
            }
        }
    }
}

/// Where a drawing that is not in the line stands.
fn anchored(frame: &Element) -> Place {
    let behind = frame.on("behindDoc") == Some(true);
    let offset = |position: &Element| {
        position
            .child("wp:posOffset")
            .and_then(|offset| offset.text().trim().parse::<f32>().ok())
            .map(|offset| offset / 12_700.)
    };
    let across = frame
        .child("wp:positionH")
        .map_or(Across::Left, |position| {
            let from = position.get("relativeFrom").unwrap_or_default();
            let aligned = position.child("wp:align").map(|align| align.text());
            match (aligned.as_deref().map(str::trim), offset(position)) {
                (Some("center"), _) => Across::Centre,
                (Some("right" | "outside"), _) => Across::Right,
                (Some(_), _) => Across::Left,
                (None, Some(offset)) if matches!(&*from, "page" | "leftMargin") => {
                    Across::OnPage(offset)
                }
                (None, Some(offset)) => Across::At(offset),
                (None, None) => Across::Left,
            }
        });
    let takes_room = frame.elements().any(|child| {
        matches!(
            child.name,
            "wp:wrapSquare" | "wp:wrapTight" | "wp:wrapThrough" | "wp:wrapTopAndBottom"
        )
    });
    if takes_room {
        return Place::Apart(across);
    }
    let down = frame
        .child("wp:positionV")
        .map_or(Down::Line(0.), |position| {
            let from = position.get("relativeFrom").unwrap_or_default();
            let offset = offset(position).unwrap_or(0.);
            match &*from {
                "page" | "topMargin" => Down::Page(offset),
                "margin" => Down::Body(offset),
                _ => Down::Line(offset),
            }
        });
    Place::Over {
        across,
        down,
        behind,
    }
}

/// The kind of each family a document names, from the table of its fonts.
fn kinds(xml: &str) -> HashMap<String, Kind> {
    let tree = Element::parse(xml);
    let mut kinds = HashMap::new();
    for font in tree
        .child("w:fonts")
        .into_iter()
        .flat_map(|fonts| fonts.all("w:font"))
    {
        let Some(name) = font.get("w:name") else {
            continue;
        };
        let fixed = font.child("w:pitch").and_then(val).as_deref() == Some("fixed");
        let kind = match font.child("w:family").and_then(val).as_deref() {
            _ if fixed => Kind::Mono,
            Some("roman") => Kind::Serif,
            Some("swiss") => Kind::Sans,
            Some("modern") => Kind::Mono,
            Some("script") => Kind::Script,
            _ => Kind::Unknown,
        };
        kinds.insert(name.to_lowercase(), kind);
    }
    kinds
}

/// Where each `w:sectPr` of a body starts and ends, in the order they
/// stand in: the paper of a section is said where the section ends, so
/// they are looked for ahead of the reading.
fn sections_said(xml: &str) -> Vec<(usize, usize)> {
    const OPEN: &str = "<w:sectPr";
    const CLOSE: &str = "</w:sectPr>";
    let bytes = xml.as_bytes();
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = xml[from..].find(OPEN) {
        let start = from + at;
        let after = start + OPEN.len();
        // Not the start of a longer name, as `w:sectPrChange` is.
        if !matches!(
            bytes.get(after),
            Some(b' ' | b'>' | b'/' | b'\t' | b'\r' | b'\n')
        ) {
            from = after;
            continue;
        }
        let Some(close) = xml[after..].find('>') else {
            break;
        };
        let opened = after + close + 1;
        let end = if bytes[opened - 2] == b'/' {
            opened
        } else {
            xml[opened..]
                .find(CLOSE)
                .map_or(xml.len(), |at| opened + at + CLOSE.len())
        };
        found.push((start, end));
        if found.len() >= MOST_PAGES {
            break;
        }
        from = end;
    }
    found
}

/// How many pages the file says it had when it was last written.
fn pages_said<R: Read + Seek>(package: &mut Package<R>) -> Option<usize> {
    let (xml, _) = package.text("docProps/app.xml")?;
    let tree = Element::parse(&xml);
    tree.find("Pages")?
        .text()
        .trim()
        .parse()
        .ok()
        .filter(|pages| *pages > 0)
}

/// A document whose parts are read and whose text is not yet.
struct Started<'a> {
    reader: Reader<'a>,
    /// The body as it is written.
    xml: String,
    /// Where its sections say what their paper is.
    said: Vec<(usize, usize)>,
}

/// Reads all of a document but its text: what its styles, its lists and
/// its theme say, the paper of each section with its heads and feet, and
/// where its notes are. Nothing of the zip is needed after this.
fn start<'a, R: Read + Seek>(
    package: &mut Package<R>,
    stop: &'a AtomicBool,
    sink: &'a mut dyn FnMut(&mut Paper) -> bool,
) -> Option<Started<'a>> {
    // The body is the part the list of kinds calls the main document.
    let body = package
        .text("[Content_Types].xml")
        .and_then(|(xml, _)| {
            Tokens::new(&xml).find_map(|token| match token {
                Token::Open {
                    name, attributes, ..
                } if name.ends_with("Override") => {
                    let kind = attribute(attributes, "ContentType")?;
                    (kind.ends_with("document.main+xml")
                        || kind.ends_with("template.main+xml")
                        || kind.ends_with("macroEnabled.main+xml")
                        || kind.ends_with("macroEnabledTemplate.main+xml"))
                    .then(|| attribute(attributes, "PartName"))
                    .flatten()
                    .map(|part| part.trim_start_matches('/').to_string())
                }
                _ => None,
            })
        })
        .unwrap_or_else(|| "word/document.xml".to_string());
    let (xml, cut) = package.text(&body)?;
    let folder = body
        .rsplit_once('/')
        .map_or(String::new(), |(folder, _)| format!("{folder}/"));
    let relations = package.relations(&body);
    let mut reader = Reader {
        stop,
        sink,
        styles: Styles::default(),
        lists: Lists::default(),
        theme: Theme::default(),
        paper: Paper {
            tab: 36.,
            cut,
            said: pages_said(package),
            ..Paper::default()
        },
        relations,
        letters: 0,
        blocks: 0,
        full: false,
        margin: false,
        deep: 0,
        fields: Vec::new(),
        footnotes: Notes::default(),
        endnotes: Notes::default(),
        noted: 0,
        ended: Vec::new(),
        boxes: Vec::new(),
        margins: HashMap::new(),
        heads: [None, None],
        feet: [None, None],
    };
    let part = |package: &mut Package<R>, name: &str| {
        package.text(&format!("{folder}{name}")).map(|(xml, _)| xml)
    };
    if let Some(xml) = part(package, "theme/theme1.xml") {
        reader.theme = theme(&xml);
    }
    if let Some(xml) = part(package, "styles.xml") {
        reader.styles = styles(&xml, &reader.theme);
    }
    if let Some(xml) = part(package, "numbering.xml") {
        reader.lists = lists(&xml, &reader.theme, &reader.styles);
    }
    if let Some(xml) = part(package, "fontTable.xml") {
        reader.paper.kinds = kinds(&xml);
    }
    if let Some(xml) = part(package, "settings.xml") {
        let tree = Element::parse(&xml);
        if let Some(tab) = tree
            .find("w:defaultTabStop")
            .and_then(|tab| twips(tab, "w:val"))
            .filter(|tab| *tab >= 1.)
        {
            reader.paper.tab = tab;
        }
    }
    reader.footnotes = notes(
        package,
        &folder,
        "footnotes.xml",
        "w:footnotes",
        "w:footnote",
    );
    reader.endnotes = notes(package, &folder, "endnotes.xml", "w:endnotes", "w:endnote");

    let said = sections_said(&xml);
    for (from, to) in &said {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let tree = Element::parse(&xml[*from..*to]);
        let section = match tree.child("w:sectPr") {
            Some(said) => reader.section(package, said),
            None => Section::default(),
        };
        reader.paper.sections.push(section);
    }
    if reader.paper.sections.is_empty() {
        reader.paper.sections.push(Section::default());
    }
    Some(Started { reader, xml, said })
}

/// Reads the text of a document a block at a time, handing each over as
/// it is read. `None` when it is told to stop.
fn text(started: Started) -> Option<Paper> {
    let Started {
        mut reader,
        xml,
        said,
    } = started;
    let base = xml.as_ptr() as usize;
    // The section being read.
    let mut section = 0;
    let mut blocks = Vec::new();
    for (name, source) in each(&xml, "w:body") {
        if reader.stop.load(Ordering::Relaxed) {
            return None;
        }
        if reader.full {
            reader.paper.cut = true;
            break;
        }
        if name == "w:sectPr" {
            continue;
        }
        let tree = Element::parse(source);
        reader.blocks_into(&tree, None, &mut blocks);
        // A section ends in the paragraph that says what its paper was.
        let until = source.as_ptr() as usize - base + source.len();
        while said.get(section).is_some_and(|(from, _)| *from < until) {
            section += 1;
            if section < reader.paper.sections.len() {
                blocks.push(Block::Section(section));
            }
        }
        reader.paper.blocks.append(&mut blocks);
        reader.flush();
    }
    if reader.stop.load(Ordering::Relaxed) {
        return None;
    }
    // The notes that go to the end of the document.
    for note in std::mem::take(&mut reader.ended) {
        reader.paper.blocks.extend(note);
    }
    Some(reader.paper)
}

#[cfg(test)]
fn document<R: Read + Seek>(package: &mut Package<R>, stop: &AtomicBool) -> Option<Paper> {
    text(start(package, stop, &mut |_| true)?)
}

/// Reads a Word document as paper, a block at a time: `sink` is given the
/// paper each time it has gained a block or a stretch of a table, takes
/// those from it, and says whether to go on. What comes back is the paper
/// with what `sink` was not given. `None` when the file is not one or the
/// reading is stopped.
pub fn open(
    path: &Path,
    stop: &AtomicBool,
    sink: &mut dyn FnMut(&mut Paper) -> bool,
) -> Option<Paper> {
    let file = BufReader::new(File::open(path).ok()?);
    // The file is let go before its text is read, which can take as long
    // as the document is on show.
    let started = start(&mut Package::open(file)?, stop, sink)?;
    text(started)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use super::*;

    fn package(parts: &[(&str, &str)]) -> Package<Cursor<Vec<u8>>> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in parts {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        Package::open(Cursor::new(zip.finish().unwrap().into_inner())).unwrap()
    }

    fn paper(parts: &[(&str, &str)]) -> Paper {
        document(&mut package(parts), &AtomicBool::new(false)).unwrap()
    }

    fn body(inside: &str) -> String {
        format!("<w:document><w:body>{inside}</w:body></w:document>")
    }

    fn paragraphs(paper: &Paper) -> Vec<&Paragraph> {
        paper
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(paragraph) => Some(paragraph),
                _ => None,
            })
            .collect()
    }

    fn texts(paragraph: &Paragraph) -> Vec<(&str, &Look)> {
        paragraph
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Text(text, look) => Some((text.as_str(), look)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn blocks_are_cut_out_of_their_parent_one_by_one() {
        let xml = "<?xml?><a><b x=\"1\"><c/><b>in</b></b>text<d/><e>cut";
        assert_eq!(
            inner(xml, "a"),
            vec![
                ("b", "<b x=\"1\"><c/><b>in</b></b>"),
                ("d", "<d/>"),
                ("e", "<e>cut")
            ]
        );
        assert!(inner("<a/>", "a").is_empty() && inner("<x></x>", "a").is_empty());
    }

    const STYLES: &str = r#"<w:styles>
        <w:docDefaults>
          <w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi"/><w:sz w:val="22"/></w:rPr></w:rPrDefault>
          <w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault>
        </w:docDefaults>
        <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
        <w:style w:type="paragraph" w:styleId="Base"><w:basedOn w:val="Normal"/>
          <w:pPr><w:keepNext/><w:spacing w:before="240" w:after="0"/></w:pPr>
          <w:rPr><w:rFonts w:asciiTheme="majorHAnsi"/><w:b/><w:color w:val="2F5496" w:themeColor="accent1"/><w:sz w:val="32"/></w:rPr></w:style>
        <w:style w:type="paragraph" w:styleId="Heading2"><w:basedOn w:val="Base"/>
          <w:pPr><w:jc w:val="center"/><w:ind w:left="720" w:hanging="360"/></w:pPr>
          <w:rPr><w:b w:val="0"/><w:sz w:val="26"/></w:rPr></w:style>
        <w:style w:type="character" w:styleId="Strong"><w:rPr><w:b/><w:i/><w:u w:val="single"/></w:rPr></w:style>
      </w:styles>"#;
    const THEME: &str = r#"<a:theme><a:themeElements>
        <a:clrScheme name="Office"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
          <a:accent1><a:srgbClr val="4472C4"/></a:accent1></a:clrScheme>
        <a:fontScheme><a:majorFont><a:latin typeface="Calibri Light"/></a:majorFont>
          <a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme>
      </a:themeElements></a:theme>"#;

    #[test]
    fn a_stretch_looks_as_its_styles_say_each_over_the_one_before() {
        let paper = paper(&[
            ("word/styles.xml", STYLES),
            ("word/theme/theme1.xml", THEME),
            (
                "word/document.xml",
                &body(
                    r#"<w:p><w:r><w:t>plain</w:t></w:r></w:p>
                    <w:p><w:pPr><w:pStyle w:val="Heading2"/><w:ind w:left="1440"/></w:pPr>
                      <w:r><w:t xml:space="preserve">head </w:t></w:r>
                      <w:r><w:rPr><w:rStyle w:val="Strong"/><w:i w:val="0"/><w:color w:themeColor="accent1" w:themeTint="80"/>
                        <w:highlight w:val="yellow"/><w:vertAlign w:val="superscript"/><w:smallCaps/></w:rPr><w:t>strong</w:t></w:r>
                      <w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden</w:t></w:r></w:p>"#,
                ),
            ),
        ]);
        let found = paragraphs(&paper);
        // What the document is like where nothing is said.
        let plain = found[0];
        assert_eq!(texts(plain)[0].0, "plain");
        let look = texts(plain)[0].1;
        assert_eq!(
            (&*look.family, look.size, look.bold),
            ("Calibri", 11., false)
        );
        assert_eq!(plain.after, 8.);
        assert_eq!(plain.leading, Leading::Times(259. / 240.));
        assert!(!plain.with_next && plain.widows);
        // The style over the one it is based on, and the paragraph over
        // both.
        let head = found[1];
        assert_eq!((head.before, head.after), (12., 0.));
        assert_eq!((head.left, head.first), (72., -18.));
        assert!(head.with_next && head.align == Align::Centre);
        let runs = texts(head);
        assert_eq!(runs.len(), 2);
        let look = runs[0].1;
        assert_eq!((&*look.family, look.size), ("Calibri Light", 13.));
        assert_eq!((look.bold, look.colour), (false, 0x2F54_96FF));
        // The style of the stretch over that of the paragraph, and the
        // stretch over its style.
        let look = runs[1].1;
        assert!(look.bold && !look.italic && look.underline);
        assert_eq!(look.colour, mixed(0x4472_C4FF, 0xFFFF_FFFF, 128. / 255.));
        assert_eq!(look.highlight, Some(0xFFFF_00FF));
        assert_eq!((look.raise, look.caps), (Raise::Above, Caps::Small));
    }

    const NUMBERING: &str = r#"<w:numbering>
        <w:abstractNum w:abstractNumId="0">
          <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/>
            <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl>
          <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%1.%2)"/>
            <w:suff w:val="space"/><w:pPr><w:ind w:left="1440" w:hanging="360"/></w:pPr></w:lvl>
        </w:abstractNum>
        <w:abstractNum w:abstractNumId="1">
          <w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="&#xF0B7;"/>
            <w:rPr><w:rFonts w:ascii="Symbol" w:hAnsi="Symbol"/><w:color w:val="FF0000"/></w:rPr></w:lvl>
        </w:abstractNum>
        <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
        <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
        <w:num w:numId="3"><w:abstractNumId w:val="0"/>
          <w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>
      </w:numbering>"#;

    #[test]
    fn lists_count_as_their_levels_say_and_stand_at_their_indents() {
        let item = |list: u32, level: u32, text: &str| {
            format!(
                "<w:p><w:pPr><w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{list}\"/></w:numPr></w:pPr>\
                 <w:r><w:t>{text}</w:t></w:r></w:p>"
            )
        };
        let items = [
            item(1, 0, "one"),
            item(1, 1, "deep"),
            item(1, 1, "deeper"),
            item(1, 0, "two"),
            item(2, 0, "dot"),
            item(1, 0, "three"),
            item(3, 0, "again"),
            item(3, 0, "on"),
            item(0, 0, "none"),
        ]
        .concat();
        let paper = paper(&[
            ("word/numbering.xml", NUMBERING),
            ("word/document.xml", &body(&items)),
        ]);
        let found = paragraphs(&paper);
        let labels: Vec<&str> = found.iter().map(|one| texts(one)[0].0).collect();
        assert_eq!(
            labels,
            [
                "1.",
                "1.a) deep",
                "1.b) deeper",
                "2.",
                "\u{2022}",
                "3.",
                "5.",
                "6.",
                "none"
            ]
        );
        // A number is followed by a tab, which the indent of its level
        // gives a stop.
        assert!(matches!(found[0].items[1], Item::Tab(_)));
        assert_eq!((found[0].left, found[0].first), (36., -18.));
        assert_eq!((found[1].left, found[1].first), (72., -18.));
        assert_eq!(found[1].items.len(), 1);
        // The sign of a list is in the colour its level gives it, and in a
        // family of letters where it was in one of signs.
        let dot = texts(found[4])[0].1;
        assert_eq!(dot.colour, 0xFF00_00FF);
        assert_eq!(&*dot.family, "Times New Roman");
    }

    #[test]
    fn lengths_are_read_in_their_units() {
        let paper = paper(&[(
            "word/document.xml",
            &body(
                r#"<w:p><w:pPr><w:spacing w:before="240" w:line="360" w:lineRule="exact"/>
                    <w:tabs><w:tab w:val="right" w:leader="dot" w:pos="9026"/><w:tab w:val="left" w:pos="1440"/></w:tabs>
                    <w:pBdr><w:bottom w:val="single" w:sz="12" w:space="4" w:color="FF0000"/></w:pBdr>
                    <w:shd w:val="clear" w:fill="D9E2F3"/></w:pPr>
                    <w:r><w:rPr><w:sz w:val="21"/></w:rPr><w:t>x</w:t><w:tab/><w:br w:type="page"/></w:r></w:p>
                  <w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/>
                    <w:pgMar w:top="1440" w:right="1080" w:bottom="1440" w:left="1800" w:header="708" w:footer="708"/></w:sectPr>"#,
            ),
        )]);
        let one = paragraphs(&paper)[0];
        assert_eq!(one.before, 12.);
        assert_eq!(one.leading, Leading::Exactly(18.));
        assert_eq!(
            one.tabs,
            vec![
                Tab {
                    at: 72.,
                    stop: Stop::Left,
                    leader: None
                },
                Tab {
                    at: 451.3,
                    stop: Stop::Right,
                    leader: Some('.')
                }
            ]
        );
        assert_eq!(one.fill, Some(0xD9E2_F3FF));
        assert_eq!(
            one.edges[3],
            Some(Edge {
                colour: 0xFF00_00FF,
                width: 1.5,
                space: 4.
            })
        );
        assert_eq!(texts(one)[0].1.size, 10.5);
        assert!(matches!(one.items[1], Item::Tab(_)) && one.items[2] == Item::Page);
        let section = &paper.sections[0];
        assert_eq!(section.size, (841.9, 595.3));
        assert_eq!(section.margins, [90., 72., 54., 72.]);
        assert_eq!((section.head_at, section.foot_at), (35.4, 35.4));
    }

    const TABLE_STYLE: &str = r#"<w:styles>
        <w:style w:type="table" w:default="1" w:styleId="TableNormal">
          <w:tblPr><w:tblCellMar><w:left w:w="108" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>
        <w:style w:type="table" w:styleId="Grid"><w:basedOn w:val="TableNormal"/>
          <w:tblPr><w:tblStyleRowBandSize w:val="1"/><w:tblBorders>
            <w:top w:val="single" w:sz="4" w:color="000000"/><w:left w:val="single" w:sz="4" w:color="000000"/>
            <w:bottom w:val="single" w:sz="4" w:color="000000"/><w:right w:val="single" w:sz="4" w:color="000000"/>
            <w:insideH w:val="single" w:sz="4" w:color="AAAAAA"/><w:insideV w:val="nil"/></w:tblBorders></w:tblPr>
          <w:tblStylePr w:type="firstRow"><w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr>
            <w:tcPr><w:shd w:val="clear" w:fill="4472C4"/></w:tcPr></w:tblStylePr>
          <w:tblStylePr w:type="band1Horz"><w:tcPr><w:shd w:val="clear" w:fill="D9E2F3"/></w:tcPr></w:tblStylePr>
        </w:style></w:styles>"#;

    #[test]
    fn a_table_has_the_widths_the_fills_and_the_lines_its_style_and_its_cells_give() {
        let cell = |about: &str, text: &str| {
            format!("<w:tc><w:tcPr>{about}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>")
        };
        let table = format!(
            r#"<w:tbl><w:tblPr><w:tblStyle w:val="Grid"/><w:tblInd w:w="200"/>
                 <w:tblLook w:firstRow="1" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/></w:tblPr>
               <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="3000"/><w:gridCol w:w="1000"/></w:tblGrid>
               <w:tr><w:trPr><w:trHeight w:val="400"/><w:tblHeader/></w:trPr>{}{}</w:tr>
               <w:tr>{}{}{}</w:tr>
               <w:tr>{}{}{}</w:tr></w:tbl>"#,
            cell("<w:gridSpan w:val=\"2\"/>", "Head"),
            cell("<w:vAlign w:val=\"center\"/>", "H3"),
            cell("<w:vMerge w:val=\"restart\"/>", "a"),
            cell("", "b"),
            cell(
                "<w:shd w:val=\"clear\" w:fill=\"FF0000\"/><w:tcMar><w:left w:w=\"40\"/></w:tcMar>",
                "c"
            ),
            cell("<w:vMerge/>", ""),
            cell(
                "<w:tcBorders><w:right w:val=\"single\" w:sz=\"16\" w:color=\"00FF00\"/></w:tcBorders>",
                "e"
            ),
            cell("", "f"),
        );
        let paper = paper(&[
            ("word/styles.xml", TABLE_STYLE),
            ("word/document.xml", &body(&table)),
        ]);
        let Block::Table(table) = &paper.blocks[0] else {
            panic!("no table");
        };
        assert_eq!(table.columns, [100., 150., 50.]);
        assert_eq!(table.indent, 10.);
        let (head, second, third) = (&table.rows[0], &table.rows[1], &table.rows[2]);
        assert!(head.head && head.least == 20.);
        // The first row is as its style has the first row of a table.
        assert_eq!(head.cells[0].span, 2);
        assert_eq!(head.cells[0].fill, Some(0x4472_C4FF));
        assert_eq!(head.cells[1].anchor, Anchor::Middle);
        let Block::Paragraph(words) = &head.cells[0].blocks[0] else {
            panic!("no paragraph");
        };
        let look = texts(words)[0].1;
        assert!(look.bold && look.colour == 0xFFFF_FFFF);
        // The rows under it are in bands, the first of them filled, and a
        // cell fills itself over its band.
        assert_eq!(second.cells[1].fill, Some(0xD9E2_F3FF));
        assert_eq!(second.cells[2].fill, Some(0xFF00_00FF));
        assert_eq!(third.cells[1].fill, None);
        assert_eq!(second.cells[2].insets, [2., 0., 5.4, 0.]);
        assert_eq!(
            (second.cells[0].joined, third.cells[0].joined),
            (Joined::Starts, Joined::GoesOn)
        );
        // Around the table its own lines, between its rows the lines the
        // style has there, none between its columns, and a cell's own
        // over all of them.
        let line = |colour: u32, width: f32| {
            Some(Edge {
                colour,
                width,
                space: 0.,
            })
        };
        assert_eq!(
            second.cells[0].edges,
            [
                line(BLACK, 0.5),
                line(0xAAAA_AAFF, 0.5),
                None,
                line(0xAAAA_AAFF, 0.5)
            ]
        );
        assert_eq!(third.cells[1].edges[2], line(0x00FF_00FF, 2.));
        assert_eq!(third.cells[2].edges[2], line(BLACK, 0.5));
        assert_eq!(third.cells[2].edges[3], line(BLACK, 0.5));
    }

    #[test]
    fn notes_heads_and_fields_are_read_where_they_belong() {
        let rels = r#"<Relationships>
            <Relationship Id="rId1" Type="x/header" Target="header1.xml"/>
            <Relationship Id="rId2" Type="x/image" Target="media/image1.png"/>
          </Relationships>"#;
        let paper = paper(&[
            ("word/_rels/document.xml.rels", rels),
            (
                "word/header1.xml",
                r#"<w:hdr><w:p><w:r><w:t xml:space="preserve">Page </w:t></w:r>
                   <w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r>
                   <w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>7</w:t></w:r>
                   <w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:hdr>"#,
            ),
            (
                "word/footnotes.xml",
                r#"<w:footnotes><w:footnote w:type="separator" w:id="0"><w:p><w:r><w:t>no</w:t></w:r></w:p></w:footnote>
                   <w:footnote w:id="2"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> said below</w:t></w:r></w:p></w:footnote>
                   </w:footnotes>"#,
            ),
            (
                "word/document.xml",
                &body(
                    r#"<w:p><w:r><w:t>Text</w:t></w:r><w:r><w:footnoteReference w:id="2"/></w:r>
                       <w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>REF x</w:instrText></w:r>
                       <w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>shown</w:t></w:r>
                       <w:r><w:fldChar w:fldCharType="end"/></w:r>
                       <w:del><w:r><w:delText>gone</w:delText></w:r></w:del><w:ins><w:r><w:t>new</w:t></w:r></w:ins>
                       <w:r><w:drawing><wp:inline><wp:extent cx="1270000" cy="635000"/><a:graphic><a:graphicData>
                         <pic:pic><pic:blipFill><a:blip r:embed="rId2"/><a:srcRect l="25000"/></pic:blipFill></pic:pic>
                       </a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                       <w:r><mc:AlternateContent><mc:Choice><w:drawing><wp:anchor><wp:extent cx="2540000" cy="635000"/>
                         <a:graphic><a:graphicData><wps:wsp><wps:spPr><a:solidFill><a:srgbClr val="FFFF00"/></a:solidFill></wps:spPr>
                         <wps:txbx><w:txbxContent><w:p><w:r><w:t>In a box</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp>
                         </a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice>
                         <mc:Fallback><w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>Twice</w:t></w:r></w:p>
                         </w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>
                       <w:sectPr><w:headerReference w:type="default" r:id="rId1"/></w:sectPr>"#,
                ),
            ),
        ]);
        // The box of text stands before the paragraph it is in, once.
        let Block::Table(boxed) = &paper.blocks[0] else {
            panic!("no box");
        };
        assert_eq!(boxed.columns, [200.]);
        assert_eq!(boxed.rows[0].cells[0].fill, Some(0xFFFF_00FF));
        let Block::Paragraph(text) = &paper.blocks[1] else {
            panic!("no paragraph");
        };
        let words: String = texts(text).iter().map(|(text, _)| *text).collect();
        assert_eq!(words, "Text1shownnew");
        assert!(text.items.contains(&Item::Note(0)));
        let Block::Paragraph(note) = &paper.notes[0][0] else {
            panic!("no note");
        };
        assert_eq!(texts(note)[0].0, "1 said below");
        let picture = text.items.iter().find_map(|item| match item {
            Item::Picture(picture) => Some(picture),
            _ => None,
        });
        assert_eq!(
            picture.map(|picture| (picture.wide, picture.tall, picture.place)),
            Some((100., 50., Place::Inline))
        );
        assert_eq!(
            paper.pictures[0].kept,
            Kept::Part("word/media/image1.png".into())
        );
        assert_eq!(paper.pictures[0].crop, [0.25, 0., 0., 0.]);
        // The number of the page is worked out at the head, where the file
        // has the one it had when it was saved.
        let Block::Paragraph(head) = &paper.sections[0].head[0] else {
            panic!("no head");
        };
        assert_eq!(texts(head)[0].0, "Page ");
        assert!(matches!(head.items[1], Item::PageNumber(_)));
        assert_eq!(head.items.len(), 2);
    }

    #[test]
    fn sections_change_the_paper_where_their_last_paragraph_says() {
        let paper = paper(&[(
            "word/document.xml",
            &body(
                r#"<w:p><w:r><w:t>one</w:t></w:r></w:p>
                   <w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr></w:p>
                   <w:p><w:r><w:t>two</w:t></w:r></w:p>
                   <w:sectPr><w:type w:val="continuous"/><w:pgSz w:w="15840" w:h="12240"/></w:sectPr>"#,
            ),
        )]);
        assert_eq!(paper.sections.len(), 2);
        assert_eq!(paper.sections[0].size, (612., 792.));
        assert_eq!(paper.sections[1].size, (792., 612.));
        assert!(paper.sections[0].new_page && !paper.sections[1].new_page);
        assert_eq!(paper.blocks[2], Block::Section(1));
        assert_eq!(paper.blocks.len(), 4);
    }

    #[test]
    fn a_file_that_is_no_document_gives_nothing_and_a_read_can_be_stopped() {
        assert!(
            document(
                &mut package(&[("other.xml", "<a/>")]),
                &AtomicBool::new(false)
            )
            .is_none()
        );
        let stopped = document(
            &mut package(&[("word/document.xml", &body("<w:p/>"))]),
            &AtomicBool::new(true),
        );
        assert!(stopped.is_none());
    }
}
