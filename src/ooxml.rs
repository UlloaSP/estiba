//! A Word, Excel or PowerPoint file of the zipped kind (docx, xlsx, pptx)
//! as the blocks of a page: the headings, lists, tables and pictures of a
//! document, the sheets of a workbook as grids, and a presentation slide by
//! slide. Without GPUI.
//!
//! Such a file is a zip of XML parts. They are read with `markup`, which
//! asks nothing of them, so a part that is cut short or odd gives what it
//! has. What the look of a page takes from fonts, colours, columns and
//! positions is left out.

use std::{
    collections::HashMap,
    fs::File,
    io::{BufReader, Read, Seek},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use chrono::{Duration, NaiveDate};
use zip::ZipArchive;

use crate::{
    files::format_count,
    lang::{t, tf, tn},
    markdown::{
        Block, Cell, EMPHASIS, LINK, MOST_BLOCKS, MOST_PICTURES, Marker, Part, Pen, Picture, Rich,
        STRONG, STRUCK, Sheet, Source, UNDERLINED, in_letters, in_roman,
    },
    markup::{Token, Tokens, attribute, decoded},
};

/// The most of one XML part that is read. A longer one gives its start.
const MOST_XML: u64 = 48 << 20;
/// A picture file larger than this is left out.
const MOST_PICTURE: u64 = 16 << 20;
/// The most text taken from a document. A longer one shows its start.
const MOST_LETTERS: usize = 400_000;
/// The most rows of one table of a document.
const MOST_TABLE_ROWS: usize = 200;
/// The most rows and columns of a sheet, and the most sheets of a workbook.
pub(crate) const MOST_ROWS: usize = 100;
const MOST_COLUMNS: usize = 20;
pub(crate) const MOST_SHEETS: usize = 20;
/// The most merged cells of a sheet that are looked at.
pub(crate) const MOST_MERGED: usize = 2000;
/// The most letters of one cell. A longer one ends in an ellipsis.
const MOST_CELL_LETTERS: usize = 400;
const MOST_SLIDES: usize = 300;

#[derive(Debug, Default, PartialEq)]
pub struct Page {
    pub blocks: Vec<Block>,
    /// There was more than is taken.
    pub cut: bool,
}

impl Page {
    pub(crate) fn full(&self) -> bool {
        self.blocks.len() >= MOST_BLOCKS
    }

    pub(crate) fn push(&mut self, depth: u8, marker: Option<Marker>, part: Part) {
        self.blocks.push(Block {
            depth,
            marker,
            quoted: false,
            part,
        });
    }
}

/// The page of a document, going by the kind its name says. `None` when the
/// file is not what its name says or has nothing to show.
pub fn read(path: &Path, stop: &AtomicBool) -> Option<Page> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let file = BufReader::new(File::open(path).ok()?);
    let mut package = Package::open(file)?;
    let page = match extension.as_str() {
        "docx" | "docm" => document(&mut package, stop),
        "xlsx" | "xlsm" => workbook(&mut package, stop),
        "pptx" | "pptm" => presentation(&mut package, stop),
        _ => None,
    }?;
    (!page.blocks.is_empty()).then_some(page)
}

struct Package<R: Read + Seek> {
    zip: ZipArchive<R>,
}

impl<R: Read + Seek> Package<R> {
    fn open(file: R) -> Option<Self> {
        Some(Package {
            zip: ZipArchive::new(file).ok()?,
        })
    }

    /// The start of a part, and whether there was more of it.
    fn bytes(&mut self, name: &str, most: u64) -> Option<(Vec<u8>, bool)> {
        let entry = self.zip.by_name(name).ok()?;
        let cut = entry.size() > most;
        let mut bytes = Vec::new();
        entry.take(most).read_to_end(&mut bytes).ok()?;
        Some((bytes, cut))
    }

    fn text(&mut self, name: &str) -> Option<(String, bool)> {
        let (bytes, cut) = self.bytes(name, MOST_XML)?;
        Some((crate::markup::text_of(&bytes), cut))
    }

    /// The parts another part points at, by the name it gives each.
    fn relations(&mut self, part: &str) -> HashMap<String, String> {
        let (folder, file) = part.rsplit_once('/').unwrap_or(("", part));
        let Some((xml, _)) = self.text(&format!("{folder}/_rels/{file}.rels")) else {
            return HashMap::new();
        };
        let mut found = HashMap::new();
        for token in Tokens::new(&xml) {
            let Token::Open {
                name, attributes, ..
            } = token
            else {
                continue;
            };
            if local(name) != "Relationship"
                || attribute(attributes, "TargetMode").as_deref() == Some("External")
            {
                continue;
            }
            if let (Some(id), Some(target)) =
                (attribute(attributes, "Id"), attribute(attributes, "Target"))
            {
                found.insert(id.into_owned(), beside(part, &target));
            }
        }
        found
    }
}

/// A name without what stands before its colon.
fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

/// The path in the zip of what a part points at.
fn beside(part: &str, target: &str) -> String {
    if let Some(whole) = target.strip_prefix('/') {
        return whole.to_string();
    }
    let mut steps: Vec<&str> = part.split('/').collect();
    steps.pop();
    for step in target.split('/') {
        match step {
            "" | "." => {}
            ".." => {
                steps.pop();
            }
            step => steps.push(step),
        }
    }
    steps.join("/")
}

fn value<'a>(attributes: &'a str, name: &str) -> Option<std::borrow::Cow<'a, str>> {
    attribute(attributes, name)
}

fn number<T: std::str::FromStr>(attributes: &str, name: &str) -> Option<T> {
    attribute(attributes, name)?.trim().parse().ok()
}

/// Whether a switch such as `<w:b/>` or `<w:b w:val="0"/>` is on.
fn on(attributes: &str, name: &str) -> bool {
    !matches!(
        attribute(attributes, name).as_deref(),
        Some("0" | "false" | "off" | "none")
    )
}

/// Whether a switch that is off unless it is written, such as `hidden="1"`,
/// is on.
fn set(attributes: &str, name: &str) -> bool {
    attribute(attributes, name).is_some() && on(attributes, name)
}

/// Whether the picture is of a kind that is decoded here. Word also keeps
/// drawings as EMF and WMF, which only Windows draws.
pub(crate) fn decodable(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(
            extension.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "jpe" | "gif" | "bmp" | "tif" | "tiff" | "webp"
        )
    })
}

/// A length of Office in pixels: 914,400 of its units make an inch.
fn pixels(units: f32) -> f32 {
    (units / 9525.).max(0.)
}

// A Word document.

#[derive(Clone, Default)]
struct Style {
    name: String,
    based_on: Option<String>,
    outline: Option<u8>,
    /// The list its paragraphs are in, and the level when it gives one.
    list: Option<(String, Option<usize>)>,
    /// The marks it puts on, and the ones it takes off.
    on: u8,
    off: u8,
}

fn mark_of(name: &str) -> Option<u8> {
    Some(match name {
        "w:b" => STRONG,
        "w:i" => EMPHASIS,
        "w:u" => UNDERLINED,
        "w:strike" | "w:dstrike" => STRUCK,
        _ => return None,
    })
}

fn styles(xml: &str) -> HashMap<String, Style> {
    let mut found = HashMap::new();
    let mut open: Option<(String, Style)> = None;
    let mut tokens = Tokens::new(xml);
    while let Some(token) = tokens.next() {
        match token {
            Token::Open {
                name, attributes, ..
            } => {
                if name == "w:style" {
                    open = value(attributes, "w:styleId")
                        .map(|id| (id.into_owned(), Style::default()));
                    continue;
                }
                let Some((_, style)) = &mut open else {
                    continue;
                };
                let val = || value(attributes, "w:val").map(|val| val.into_owned());
                match name {
                    "w:name" => style.name = val().unwrap_or_default().to_lowercase(),
                    "w:basedOn" => style.based_on = val(),
                    "w:outlineLvl" => style.outline = number(attributes, "w:val"),
                    "w:numId" => style.list = val().map(|list| (list, None)),
                    "w:ilvl" => {
                        if let Some((_, level)) = &mut style.list {
                            *level = number(attributes, "w:val");
                        }
                    }
                    "w:rPrChange" | "w:pPrChange" => tokens.skip_past(name),
                    name => {
                        if let Some(mark) = mark_of(name) {
                            if on(attributes, "w:val") {
                                style.on |= mark;
                            } else {
                                style.off |= mark;
                            }
                        }
                    }
                }
            }
            Token::Close("w:style") => {
                if let Some((id, mut style)) = open.take() {
                    // The level stands before the list in the file.
                    if style.list.as_ref().is_some_and(|(list, _)| list == "0") {
                        style.list = None;
                    }
                    found.insert(id, style);
                }
            }
            _ => {}
        }
    }
    found
}

/// What a style comes to once the ones it is based on are counted in.
#[derive(Default)]
struct Settled {
    heading: Option<u8>,
    list: Option<(String, Option<usize>)>,
    marks: u8,
    link: bool,
    /// How far in a style of Word's own stands: "List Bullet 2" is at the
    /// second level without being in a list of two levels.
    depth: u8,
}

fn settled(styles: &HashMap<String, Style>, id: &str) -> Settled {
    let mut chain = Vec::new();
    let mut next = Some(id);
    while let Some(style) = next.and_then(|id| styles.get(id)) {
        chain.push(style);
        if chain.len() >= 12 {
            break;
        }
        next = style.based_on.as_deref();
    }
    let mut all = Settled::default();
    for style in chain.into_iter().rev() {
        all.marks = (all.marks | style.on) & !style.off;
        if style.list.is_some() {
            all.list = style.list.clone();
        }
        if style.name.starts_with("list ") {
            all.depth = style
                .name
                .rsplit(' ')
                .next()
                .and_then(|last| last.parse().ok())
                .filter(|depth| (2..=9).contains(depth))
                .unwrap_or(all.depth);
        }
        let named = match style.name.as_str() {
            "title" => Some(1),
            name => name
                .strip_prefix("heading ")
                .and_then(|level| level.trim().parse::<u8>().ok()),
        };
        if let Some(level) = named.or(style.outline.filter(|level| *level < 9).map(|l| l + 1)) {
            all.heading = Some(level.clamp(1, 6));
        }
        all.link |= style.name == "hyperlink";
    }
    all
}

#[derive(Clone)]
struct Level {
    format: String,
    text: String,
    start: u64,
    /// The style whose paragraphs are at this level.
    style: Option<String>,
}

impl Level {
    fn of(level: usize) -> Level {
        Level {
            format: "decimal".into(),
            text: format!("%{}.", level + 1),
            start: 1,
            style: None,
        }
    }
}

#[derive(Default)]
struct Numbering {
    /// The levels of each kind of list.
    kinds: HashMap<String, Vec<Level>>,
    /// The kind each list is of, and the levels it starts elsewhere.
    lists: HashMap<String, (String, HashMap<usize, u64>)>,
    /// Where each list has counted to, level by level.
    counts: HashMap<String, [Option<u64>; 9]>,
}

fn numbering(xml: &str) -> Numbering {
    let mut found = Numbering::default();
    let mut kind: Option<String> = None;
    let mut list: Option<String> = None;
    let mut level = 0;
    for token in Tokens::new(xml) {
        let Token::Open {
            name, attributes, ..
        } = token
        else {
            continue;
        };
        let val = || value(attributes, "w:val").map(|val| val.into_owned());
        match name {
            "w:abstractNum" => {
                kind = value(attributes, "w:abstractNumId").map(|id| id.into_owned());
                list = None;
                if let Some(kind) = &kind {
                    found
                        .kinds
                        .insert(kind.clone(), (0..9).map(Level::of).collect());
                }
            }
            "w:num" => {
                list = value(attributes, "w:numId").map(|id| id.into_owned());
                kind = None;
            }
            "w:abstractNumId" => {
                if let (Some(list), Some(kind)) = (&list, val()) {
                    found.lists.insert(list.clone(), (kind, HashMap::new()));
                }
            }
            "w:lvl" | "w:lvlOverride" => {
                level = number::<usize>(attributes, "w:ilvl").unwrap_or(0).min(8);
            }
            "w:startOverride" => {
                if let (Some(list), Some(start)) = (&list, number(attributes, "w:val"))
                    && let Some((_, starts)) = found.lists.get_mut(list)
                {
                    starts.insert(level, start);
                }
            }
            _ => {
                let Some(open) = kind.as_ref().and_then(|kind| found.kinds.get_mut(kind)) else {
                    continue;
                };
                let open = &mut open[level];
                match name {
                    "w:start" => open.start = number(attributes, "w:val").unwrap_or(1),
                    "w:numFmt" => open.format = val().unwrap_or_default(),
                    "w:lvlText" => open.text = val().unwrap_or_default(),
                    "w:pStyle" => open.style = val(),
                    _ => {}
                }
            }
        }
    }
    found
}

fn written(count: u64, format: &str) -> String {
    match format {
        "lowerLetter" => in_letters(count),
        "upperLetter" => in_letters(count).to_uppercase(),
        "lowerRoman" => in_roman(count),
        "upperRoman" => in_roman(count).to_uppercase(),
        "decimalZero" => format!("{count:02}"),
        _ => count.to_string(),
    }
}

impl Numbering {
    /// The level a style stands for in a list.
    fn level_of(&self, list: &str, style: &str) -> Option<usize> {
        let (kind, _) = self.lists.get(list)?;
        self.kinds
            .get(kind)?
            .iter()
            .position(|level| level.style.as_deref() == Some(style))
    }

    /// Counts one more item of a list at a level, and gives what stands
    /// before it.
    fn next(&mut self, list: &str, level: usize) -> Option<Marker> {
        let level = level.min(8);
        let (kind, starts) = self.lists.get(list)?;
        let levels = self.kinds.get(kind)?;
        let start = |level: usize| starts.get(&level).copied().unwrap_or(levels[level].start);
        let counts = self.counts.entry(list.to_string()).or_default();
        for (above, count) in counts[..level].iter_mut().enumerate() {
            count.get_or_insert_with(|| start(above));
        }
        counts[level] = Some(match counts[level] {
            Some(count) => count + 1,
            None => start(level),
        });
        for below in &mut counts[level + 1..] {
            *below = None;
        }
        let this = &levels[level];
        if this.format == "bullet" {
            return Some(Marker::Bullet);
        }
        let mut label = String::new();
        let mut letters = this.text.chars().peekable();
        while let Some(letter) = letters.next() {
            match (letter, letters.peek().and_then(|next| next.to_digit(10))) {
                ('%', Some(place @ 1..=9)) => {
                    letters.next();
                    let place = place as usize - 1;
                    label.push_str(&written(counts[place].unwrap_or(1), &levels[place].format));
                }
                _ => label.push(letter),
            }
        }
        let label = label.trim();
        if label.is_empty() {
            return None;
        }
        Some(match label.strip_suffix('.').map(str::parse) {
            Some(Ok(count)) => Marker::Number(count),
            _ => Marker::Label(label.to_string()),
        })
    }
}

#[derive(Default)]
struct Paragraph {
    pen: Pen,
    style: Option<String>,
    list: Option<String>,
    level: Option<usize>,
    outline: Option<u8>,
    /// What its style and its list come to, worked out when its first text
    /// or its end is reached.
    settled: bool,
    heading: Option<u8>,
    marker: Option<Marker>,
    depth: u8,
    marks: u8,
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<Rich>>,
    row: Vec<Rich>,
    cell: Option<Pen>,
    /// How many columns the open cell takes besides its own.
    span: usize,
    /// The pictures in its cells, which are shown after it.
    pictures: Vec<Picture>,
}

enum Frame {
    Paragraph(Box<Paragraph>),
    Table(Table),
}

fn marker_text(marker: &Marker) -> String {
    match marker {
        Marker::Bullet => "\u{2022}".into(),
        Marker::Number(number) => format!("{number}."),
        Marker::Label(label) => label.clone(),
        Marker::Task(_) => String::new(),
    }
}

struct Word<'a, R: Read + Seek> {
    package: &'a mut Package<R>,
    relations: HashMap<String, String>,
    styles: HashMap<String, Style>,
    numbering: Numbering,
    page: Page,
    letters: usize,
    pictures: usize,
    stack: Vec<Frame>,
    /// The marks of the run that is open.
    run: Option<u8>,
    in_run_properties: bool,
    in_text: bool,
    hidden: bool,
    links: u32,
    /// The size and the description of the picture that comes next.
    extent: (f32, f32),
    says: String,
}

impl<R: Read + Seek> Word<'_, R> {
    fn paragraph(&mut self) -> Option<&mut Paragraph> {
        match self.stack.last_mut() {
            Some(Frame::Paragraph(paragraph)) => Some(&mut **paragraph),
            _ => None,
        }
    }

    fn table(&mut self) -> Option<&mut Table> {
        match self.stack.last_mut() {
            Some(Frame::Table(table)) => Some(table),
            _ => None,
        }
    }

    /// Works out what the paragraph is from its style and its list.
    fn settle(&mut self) {
        let Some(Frame::Paragraph(paragraph)) = self.stack.last_mut() else {
            return;
        };
        if std::mem::replace(&mut paragraph.settled, true) {
            return;
        }
        let style = paragraph
            .style
            .as_deref()
            .map(|style| settled(&self.styles, style))
            .unwrap_or_default();
        paragraph.heading = paragraph
            .outline
            .filter(|level| *level < 9)
            .map(|level| (level + 1).min(6))
            .or(style.heading);
        // A heading is bold as it is.
        paragraph.marks = match paragraph.heading {
            Some(_) => style.marks & !STRONG,
            None => style.marks,
        };
        paragraph.depth = style.depth;
        let (list, level) = match (paragraph.list.take(), style.list) {
            // Zero is how a paragraph says it is in no list.
            (Some(list), _) if list == "0" => return,
            (Some(list), _) => (list, paragraph.level),
            (None, Some((list, level))) => {
                let level = paragraph.level.or(level).or_else(|| {
                    self.numbering
                        .level_of(&list, paragraph.style.as_deref().unwrap_or(""))
                });
                (list, level)
            }
            (None, None) => return,
        };
        let level = level.unwrap_or(0).min(8);
        paragraph.marker = self.numbering.next(&list, level);
        paragraph.depth = (level as u8 + 1).max(style.depth);
    }

    fn write(&mut self, text: &str) {
        if self.hidden || self.run.is_none() {
            return;
        }
        self.settle();
        let marks = self.run.unwrap_or(0) | if self.links > 0 { LINK } else { 0 };
        if let Some(paragraph) = self.paragraph() {
            paragraph.pen.set(marks);
            paragraph.pen.push(text);
        }
    }

    /// The table a paragraph or a picture is inside, when it is in one.
    fn around(&mut self) -> Option<&mut Table> {
        self.stack.iter_mut().rev().find_map(|frame| match frame {
            Frame::Table(table) => Some(table),
            Frame::Paragraph(_) => None,
        })
    }

    /// Puts what the open paragraph has so far on the page.
    fn flush(&mut self, paragraph: &mut Paragraph) {
        let rich = paragraph.pen.take();
        if rich.text.trim().is_empty() {
            return;
        }
        let marker = paragraph.marker.take();
        self.letters += rich.text.len();
        if let Some(cell) = self.table().and_then(|table| table.cell.as_mut()) {
            if !cell.text().is_empty() {
                cell.push("\n");
            }
            if let Some(marker) = &marker {
                cell.push(&marker_text(marker));
                cell.push(" ");
            }
            cell.append(&rich);
            return;
        }
        match paragraph.heading {
            Some(level) => {
                let rich = match &marker {
                    Some(marker @ (Marker::Number(_) | Marker::Label(_))) => {
                        rich.after(&format!("{} ", marker_text(marker)))
                    }
                    _ => rich,
                };
                self.page.push(0, None, Part::Heading(level, rich));
            }
            None => self
                .page
                .push(paragraph.depth, marker, Part::Paragraph(rich)),
        }
    }

    fn end_paragraph(&mut self) {
        self.settle();
        let Some(Frame::Paragraph(mut paragraph)) = self.stack.pop() else {
            return;
        };
        self.flush(&mut paragraph);
    }

    fn picture(&mut self, relation: &str) {
        let says = std::mem::take(&mut self.says);
        let (width, height) = std::mem::take(&mut self.extent);
        let Some(name) = self.relations.get(relation) else {
            return;
        };
        if self.pictures >= MOST_PICTURES || !decodable(name) {
            return;
        }
        let Some((bytes, false)) = self.package.bytes(name, MOST_PICTURE) else {
            return;
        };
        self.pictures += 1;
        let picture = Picture {
            source: Source::Bytes(Arc::from(bytes)),
            width,
            height,
            says,
        };
        if let Some(table) = self.around() {
            table.pictures.push(picture);
            return;
        }
        // The words before the picture stand before it on the page.
        self.settle();
        let depth = match self.stack.pop() {
            Some(Frame::Paragraph(mut paragraph)) => {
                self.flush(&mut paragraph);
                let depth = paragraph.depth;
                self.stack.push(Frame::Paragraph(paragraph));
                depth
            }
            Some(other) => {
                self.stack.push(other);
                0
            }
            None => 0,
        };
        self.page.push(depth, None, Part::Picture(picture));
    }

    fn end_table(&mut self) {
        let Some(Frame::Table(mut table)) = self.stack.pop() else {
            return;
        };
        // A file cut short leaves a cell and a row open.
        if let Some(mut cell) = table.cell.take() {
            table.row.push(cell.take());
        }
        if !table.row.is_empty() {
            table.rows.push(std::mem::take(&mut table.row));
        }
        // A table in a cell of another gives that cell its words.
        if let Some(outer) = self.around() {
            if let Some(cell) = &mut outer.cell {
                for row in &table.rows {
                    for inner in row.iter().filter(|inner| !inner.text.is_empty()) {
                        if !cell.text().is_empty() {
                            cell.push("\n");
                        }
                        cell.append(inner);
                    }
                }
            }
            outer.pictures.append(&mut table.pictures);
            return;
        }
        table
            .rows
            .retain(|row| row.iter().any(|cell| !cell.text.is_empty()));
        if table.rows.len() > MOST_TABLE_ROWS {
            table.rows.truncate(MOST_TABLE_ROWS);
            self.page.cut = true;
        }
        if !table.rows.is_empty() {
            self.page.push(0, None, Part::Table(table.rows));
        }
        for picture in table.pictures {
            self.page.push(0, None, Part::Picture(picture));
        }
    }

    fn open(&mut self, name: &str, attributes: &str, closed: bool) {
        let val = || value(attributes, "w:val").map(|val| val.into_owned());
        match name {
            "w:p" if !closed => self.stack.push(Frame::Paragraph(Box::default())),
            "w:tbl" if !closed => self.stack.push(Frame::Table(Table::default())),
            "w:tr" => {
                if let Some(table) = self.table() {
                    if !table.row.is_empty() {
                        table.rows.push(std::mem::take(&mut table.row));
                    }
                    table.cell = None;
                }
            }
            "w:tc" => {
                if let Some(table) = self.table() {
                    table.cell = Some(Pen::default());
                    table.span = 0;
                    if closed {
                        table.row.push(Rich::default());
                        table.cell = None;
                    }
                }
            }
            "w:gridSpan" => {
                if let Some(table) = self.table() {
                    table.span = number::<usize>(attributes, "w:val")
                        .unwrap_or(1)
                        .clamp(1, 64)
                        - 1;
                }
            }
            "w:r" if !closed => {
                self.settle();
                self.run = Some(self.paragraph().map_or(0, |paragraph| paragraph.marks));
                self.hidden = false;
            }
            "w:rPr" if self.run.is_some() && !closed => self.in_run_properties = true,
            "w:rStyle" if self.in_run_properties => {
                let style = settled(&self.styles, &val().unwrap_or_default());
                if let Some(marks) = &mut self.run {
                    *marks |= style.marks | if style.link { LINK } else { 0 };
                }
            }
            "w:vanish" if self.in_run_properties => self.hidden = on(attributes, "w:val"),
            "w:t" if !closed => self.in_text = true,
            // The same name is a tab stop in the properties of a paragraph.
            "w:tab" if self.run.is_some() && !self.in_run_properties => self.write("    "),
            "w:br" | "w:cr" => {
                if !matches!(
                    value(attributes, "w:type").as_deref(),
                    Some("page" | "column")
                ) {
                    self.write("\n");
                }
            }
            "w:noBreakHyphen" => self.write("\u{2011}"),
            "w:hyperlink" if !closed => self.links += 1,
            "wp:extent" => {
                self.extent = (
                    pixels(number(attributes, "cx").unwrap_or(0.)),
                    pixels(number(attributes, "cy").unwrap_or(0.)),
                );
            }
            "wp:docPr" => {
                self.says = value(attributes, "descr")
                    .map(|says| says.into_owned())
                    .unwrap_or_default();
            }
            "a:blip" => {
                if let Some(relation) = value(attributes, "r:embed") {
                    self.picture(&relation);
                }
            }
            "v:imagedata" => {
                if let Some(relation) = value(attributes, "r:id") {
                    self.picture(&relation);
                }
            }
            name if self.in_run_properties => {
                if let (Some(mark), Some(marks)) = (mark_of(name), &mut self.run) {
                    if on(attributes, "w:val") {
                        *marks |= mark;
                    } else {
                        *marks &= !mark;
                    }
                }
            }
            // The properties of a paragraph stand before its runs.
            _ if self.run.is_some() => {}
            "w:pStyle" => {
                if let Some(paragraph) = self.paragraph() {
                    paragraph.style = val();
                }
            }
            "w:numId" => {
                if let Some(paragraph) = self.paragraph() {
                    paragraph.list = val();
                }
            }
            "w:ilvl" => {
                if let Some(paragraph) = self.paragraph() {
                    paragraph.level = number(attributes, "w:val");
                }
            }
            "w:outlineLvl" => {
                if let Some(paragraph) = self.paragraph() {
                    paragraph.outline = number(attributes, "w:val");
                }
            }
            _ => {}
        }
    }

    fn close(&mut self, name: &str) {
        match name {
            "w:t" => self.in_text = false,
            "w:rPr" => self.in_run_properties = false,
            "w:r" => {
                self.run = None;
                self.in_run_properties = false;
            }
            "w:hyperlink" => self.links = self.links.saturating_sub(1),
            "w:p" => {
                self.run = None;
                self.in_text = false;
                self.end_paragraph();
            }
            "w:tc" => {
                if let Some(table) = self.table()
                    && let Some(mut cell) = table.cell.take()
                {
                    table.row.push(cell.take());
                    // The cells under it in the other rows keep their
                    // columns.
                    let span = std::mem::take(&mut table.span);
                    table.row.extend((0..span).map(|_| Rich::default()));
                }
            }
            "w:tr" => {
                if let Some(table) = self.table() {
                    let row = std::mem::take(&mut table.row);
                    table.rows.push(row);
                }
            }
            "w:tbl" => {
                // A paragraph cut short would hide the table under it.
                while matches!(self.stack.last(), Some(Frame::Paragraph(_))) {
                    self.end_paragraph();
                }
                self.end_table();
            }
            _ => {}
        }
    }
}

fn document<R: Read + Seek>(package: &mut Package<R>, stop: &AtomicBool) -> Option<Page> {
    const BODY: &str = "word/document.xml";
    let (xml, cut) = package.text(BODY)?;
    let styles = package
        .text("word/styles.xml")
        .map(|(xml, _)| styles(&xml))
        .unwrap_or_default();
    let numbering = package
        .text("word/numbering.xml")
        .map(|(xml, _)| numbering(&xml))
        .unwrap_or_default();
    let relations = package.relations(BODY);
    let mut word = Word {
        package,
        relations,
        styles,
        numbering,
        page: Page {
            blocks: Vec::new(),
            cut,
        },
        letters: 0,
        pictures: 0,
        stack: Vec::new(),
        run: None,
        in_run_properties: false,
        in_text: false,
        hidden: false,
        links: 0,
        extent: (0., 0.),
        says: String::new(),
    };
    let mut tokens = Tokens::new(&xml);
    while let Some(token) = tokens.next() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        if word.page.full() || word.letters >= MOST_LETTERS {
            word.page.cut = true;
            break;
        }
        match token {
            Token::Open {
                name,
                attributes,
                closed,
            } => match name {
                // What a newer Word wrote twice, what was deleted with
                // changes tracked, and what a property was before.
                "mc:Fallback" | "w:del" | "w:moveFrom" | "w:rPrChange" | "w:pPrChange"
                    if !closed =>
                {
                    tokens.skip_past(name)
                }
                name => word.open(name, attributes, closed),
            },
            Token::Close(name) => word.close(name),
            Token::Text(text) if word.in_text => word.write(&decoded(text)),
            Token::Raw(text) if word.in_text => word.write(text),
            _ => {}
        }
    }
    // A file cut short leaves its last paragraphs and tables open.
    while !word.stack.is_empty() {
        if matches!(word.stack.last(), Some(Frame::Paragraph(_))) {
            word.end_paragraph();
        } else {
            word.end_table();
        }
    }
    Some(word.page)
}

// An Excel workbook.

/// How the number of a cell is to be read.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Number,
    Date,
    Percent,
}

fn shown_as(id: u32, code: Option<&str>) -> Shown {
    match (id, code) {
        (9 | 10, _) => Shown::Percent,
        (14..=22 | 27..=36 | 45..=47 | 50..=58, _) => Shown::Date,
        (_, Some(code)) => {
            // What is in quotes or brackets is not part of the pattern.
            let mut bare = String::new();
            let mut closing = None;
            let mut letters = code.chars();
            while let Some(letter) = letters.next() {
                match (closing, letter) {
                    (Some(end), letter) if letter == end => closing = None,
                    (Some(_), _) => {}
                    (None, '"') => closing = Some('"'),
                    (None, '[') => closing = Some(']'),
                    (None, '\\') => {
                        letters.next();
                    }
                    (None, letter) => bare.push(letter.to_ascii_lowercase()),
                }
            }
            if bare.contains('%') {
                Shown::Percent
            } else if bare.contains(['d', 'm', 'y', 'h', 's']) && bare != "general" {
                Shown::Date
            } else {
                Shown::Number
            }
        }
        _ => Shown::Number,
    }
}

/// How the cells of each style are to be read, in the order of the styles.
fn cell_styles(xml: &str) -> Vec<Shown> {
    let mut codes: HashMap<u32, String> = HashMap::new();
    let mut found = Vec::new();
    let mut inside = false;
    for token in Tokens::new(xml) {
        match token {
            Token::Open {
                name, attributes, ..
            } => match local(name) {
                "numFmt" => {
                    if let (Some(id), Some(code)) = (
                        number(attributes, "numFmtId"),
                        value(attributes, "formatCode"),
                    ) {
                        codes.insert(id, code.into_owned());
                    }
                }
                "cellXfs" => inside = true,
                "xf" if inside => {
                    let id = number(attributes, "numFmtId").unwrap_or(0);
                    found.push(shown_as(id, codes.get(&id).map(String::as_str)));
                }
                _ => {}
            },
            Token::Close(name) if local(name) == "cellXfs" => inside = false,
            _ => {}
        }
    }
    found
}

/// A number without the noise a binary fraction leaves at its end.
pub(crate) fn tidy(number: f64) -> String {
    if number == number.trunc() && number.abs() < 1e15 {
        return format!("{number:.0}");
    }
    if number.abs() >= 1e15 || number.abs() < 1e-7 {
        return format!("{number:e}");
    }
    let text = format!("{number:.10}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The day and the time a number stands for: days since the end of 1899,
/// or since the start of 1904 in a workbook that says so.
fn moment(serial: f64, from_1904: bool) -> Option<String> {
    if !(0. ..2_958_466.).contains(&serial) {
        return None;
    }
    let days = serial.floor();
    let seconds = ((serial - days) * 86_400.).round() as i64;
    let time = match (seconds % 3600 / 60, seconds % 60) {
        (minutes, 0) => format!("{:02}:{minutes:02}", seconds / 3600),
        (minutes, rest) => format!("{:02}:{minutes:02}:{rest:02}", seconds / 3600),
    };
    // A time alone is a fraction of the first day.
    if days == 0. && !from_1904 {
        return Some(time);
    }
    let start = if from_1904 {
        NaiveDate::from_ymd_opt(1904, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(1899, 12, 30)
    }?;
    let day = start.checked_add_signed(Duration::days(days as i64))?;
    Some(if seconds == 0 {
        day.format("%Y-%m-%d").to_string()
    } else {
        format!("{} {time}", day.format("%Y-%m-%d"))
    })
}

fn cell_text(written: &str, shown: Shown, from_1904: bool) -> String {
    let Ok(number) = written.trim().parse::<f64>() else {
        return written.to_string();
    };
    match shown {
        Shown::Date => moment(number, from_1904).unwrap_or_else(|| tidy(number)),
        Shown::Percent => format!("{}%", tidy((number * 1e4).round() / 100.)),
        Shown::Number => tidy(number),
    }
}

/// The column and the row a cell says it is at: "BC12" is (55, 12).
fn place(reference: &str) -> Option<(u32, u32)> {
    let digits = reference
        .find(|letter: char| letter.is_ascii_digit())
        .filter(|digits| *digits > 0)?;
    let column = reference[..digits]
        .bytes()
        .try_fold(0u32, |column, letter| {
            letter
                .is_ascii_alphabetic()
                .then(|| column * 26 + u32::from(letter.to_ascii_uppercase() - b'A') + 1)
        })?;
    Some((column, reference[digits..].parse().ok()?))
}

/// What was read of one sheet, before it is laid out as a grid.
pub(crate) struct Cells {
    pub name: String,
    /// The number of each row, and its cells that say something, each with
    /// its column.
    pub rows: Vec<(u32, Vec<(u32, Cell)>)>,
    /// The cells that are merged into one: the first column and row of
    /// each, then the last.
    pub merged: Vec<[u32; 4]>,
    /// The columns the sheet hides, from one to another.
    pub hidden: Vec<(u32, u32)>,
    /// The last column and the last row that say something, in all of the
    /// sheet and not only in the rows that were read.
    pub last: (u32, u32),
}

/// A sheet as the grid the page shows: its first rows and columns, without
/// the columns it hides, and how far it goes on past them. Whether it does
/// comes with it.
pub(crate) fn grid(mut cells: Cells) -> (Sheet, bool) {
    let hidden = |column: u32| {
        cells
            .hidden
            .iter()
            .any(|(first, last)| (*first..=*last).contains(&column))
    };
    for (_, row) in &mut cells.rows {
        row.retain(|(column, _)| !hidden(*column));
    }
    cells.rows.retain(|(_, row)| !row.is_empty());
    let used = || {
        cells
            .rows
            .iter()
            .flat_map(|(_, row)| row)
            .map(|cell| cell.0)
    };
    let (Some(first), Some(last)) = (used().min(), used().max()) else {
        let empty = Sheet {
            name: cells.name,
            note: t("This sheet is empty.").into(),
            columns: Vec::new(),
            rows: Vec::new(),
        };
        return (empty, false);
    };
    let columns: Vec<u32> = (first..=last)
        .filter(|column| !hidden(*column))
        .take(MOST_COLUMNS)
        .collect();
    let mut rows: Vec<(u32, Vec<Cell>)> = cells
        .rows
        .into_iter()
        .map(|(number, row)| {
            let mut shown = vec![Cell::default(); columns.len()];
            for (column, mut cell) in row {
                let Ok(place) = columns.binary_search(&column) else {
                    continue;
                };
                if let Some((end, _)) = cell.text.char_indices().nth(MOST_CELL_LETTERS) {
                    cell.text.truncate(end);
                    cell.text.push('\u{2026}');
                }
                shown[place] = cell;
            }
            (number, shown)
        })
        .collect();
    for [left, top, right, bottom] in cells.merged {
        let across = columns.partition_point(|column| *column < left)
            ..columns.partition_point(|column| *column <= right);
        let down = rows.partition_point(|(number, _)| *number < top)
            ..rows.partition_point(|(number, _)| *number <= bottom);
        if across.len() * down.len() < 2 {
            continue;
        }
        for row in down.clone() {
            for column in across.clone() {
                let cell = &mut rows[row].1[column];
                if (row, column) != (down.start, across.start) {
                    cell.text.clear();
                }
                cell.covered = column > across.start;
                cell.span = if cell.covered {
                    0
                } else {
                    (across.len() - 1) as u8
                };
                cell.open_below = row + 1 < down.end;
            }
        }
    }
    let shown = (
        columns.last().copied().unwrap_or(last),
        rows.last().map_or(0, |(number, _)| *number),
    );
    let further = (cells.last.0.max(last), cells.last.1);
    let letters = |column: u32| in_letters(u64::from(column)).to_uppercase();
    let note = match (further.1 > shown.1, further.0 > shown.0) {
        (true, true) => tf!(
            "The sheet goes on to row {} and column {}.",
            format_count(u64::from(further.1)),
            letters(further.0)
        ),
        (true, false) => tf!(
            "The sheet goes on to row {}.",
            format_count(u64::from(further.1))
        ),
        (false, true) => tf!("The sheet goes on to column {}.", letters(further.0)),
        (false, false) => String::new(),
    };
    let cut = !note.is_empty();
    let sheet = Sheet {
        name: cells.name,
        note,
        columns: columns.into_iter().map(letters).collect(),
        rows,
    };
    (sheet, cut)
}

/// Says under the sheets how many more the file has than the page shows.
pub(crate) fn left_out(page: &mut Page, sheets: usize) {
    if sheets > 0 {
        page.cut = true;
        let says = tn!(
            sheets,
            "{} more sheet is not shown.",
            "{} more sheets are not shown."
        );
        page.push(0, None, Part::Paragraph(Rich::plain(says)));
    }
}

/// What a cell holds before the texts the workbook shares are looked up.
enum Held {
    Text(String),
    Shared(usize),
}

/// The cells of a row that say something: the column of each, what it
/// holds, and whether that is a figure.
type Row = Vec<(u32, Held, bool)>;

/// One sheet as its part has it.
#[derive(Default)]
struct Taken {
    /// The number of each row, and its cells.
    rows: Vec<(u32, Row)>,
    merged: Vec<[u32; 4]>,
    hidden: Vec<(u32, u32)>,
    /// The last row that says something, past the ones that were read.
    last_row: u32,
}

/// The row of the last cell of a sheet that holds something. Rows that
/// only have a look come after it in many a file, and do not count.
fn last_row(xml: &str) -> Option<u32> {
    let value = ["</v>", "</is>", ":v>", ":is>"]
        .iter()
        .filter_map(|end| xml.rfind(end))
        .max()?;
    let before = &xml[..value];
    let row = ["<row ", ":row "]
        .iter()
        .filter_map(|start| before.rfind(start))
        .max()?;
    let attributes = &before[row + 4..];
    let attributes = &attributes[..attributes.find('>').unwrap_or(attributes.len())];
    // A file that does not number its rows has them one after another.
    number(attributes, "r").or_else(|| Some(before.matches("<row").count() as u32))
}

/// The cells a sheet merges into one.
fn merges(xml: &str) -> Vec<[u32; 4]> {
    let Some(start) = xml
        .find("mergeCells")
        .and_then(|found| xml[..found].rfind('<'))
    else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for token in Tokens::new(&xml[start..]) {
        match token {
            Token::Open {
                name, attributes, ..
            } if local(name) == "mergeCell" => {
                let reference = value(attributes, "ref").unwrap_or_default();
                if let Some((first, last)) = reference.split_once(':')
                    && let (Some((left, top)), Some((right, bottom))) = (place(first), place(last))
                {
                    found.push([left, top, right, bottom]);
                }
                if found.len() >= MOST_MERGED {
                    break;
                }
            }
            Token::Close(name) if local(name) == "mergeCells" => break,
            _ => {}
        }
    }
    found
}

/// The first rows of a sheet, without the ones it hides.
fn rows_of(xml: &str, styles: &[Shown], from_1904: bool, stop: &AtomicBool) -> Option<Taken> {
    let mut read = Taken::default();
    let mut row = 0;
    let mut column = 0;
    let mut hidden = false;
    // The kind and the style of the open cell, and the text gathered for it.
    let mut cell: Option<(String, Shown)> = None;
    let mut text = String::new();
    let mut taking = false;
    let mut cut = false;
    for token in Tokens::new(xml) {
        match token {
            Token::Open {
                name,
                attributes,
                closed,
            } => match local(name) {
                "col" if set(attributes, "hidden") => {
                    if let (Some(first), Some(last)) =
                        (number(attributes, "min"), number(attributes, "max"))
                    {
                        read.hidden.push((first, last));
                    }
                }
                "row" => {
                    if stop.load(Ordering::Relaxed) {
                        return None;
                    }
                    if read.rows.len() >= MOST_ROWS
                        && read.rows.last().is_some_and(|(_, row)| !row.is_empty())
                    {
                        cut = true;
                        break;
                    }
                    row = number(attributes, "r").unwrap_or(row + 1);
                    column = 0;
                    hidden = set(attributes, "hidden");
                    if hidden {
                        continue;
                    }
                    if read.rows.last().is_none_or(|(_, cells)| !cells.is_empty()) {
                        read.rows.push((row, Vec::new()));
                    } else if let Some(last) = read.rows.last_mut() {
                        last.0 = row;
                    }
                }
                "c" => {
                    column = value(attributes, "r")
                        .and_then(|reference| place(&reference))
                        .map_or(column + 1, |(column, _)| column);
                    let style = number::<usize>(attributes, "s")
                        .and_then(|style| styles.get(style).copied())
                        .unwrap_or(Shown::Number);
                    let kind = value(attributes, "t").unwrap_or_default().into_owned();
                    cell = (!closed && !hidden).then_some((kind, style));
                    text.clear();
                }
                // What a cell says, and not how it is said aloud in Japanese.
                "v" | "t" if cell.is_some() && !closed => taking = true,
                "rPh" if !closed => taking = false,
                _ => {}
            },
            Token::Close(name) => match local(name) {
                "v" | "t" => taking = false,
                "c" => {
                    let Some((kind, shown)) = cell.take() else {
                        continue;
                    };
                    let figure = match kind.as_str() {
                        "" | "n" => text.trim().parse::<f64>().is_ok(),
                        "d" => true,
                        _ => false,
                    };
                    let held = match kind.as_str() {
                        "s" => text.trim().parse().ok().map(Held::Shared),
                        "b" => Some(Held::Text(
                            if text.trim() == "1" { "TRUE" } else { "FALSE" }.into(),
                        )),
                        "inlineStr" | "str" | "e" => Some(Held::Text(text.clone())),
                        _ => Some(Held::Text(cell_text(&text, shown, from_1904))),
                    };
                    let empty = matches!(&held, Some(Held::Text(text)) if text.trim().is_empty());
                    if let (Some(held), false, Some((_, cells))) =
                        (held, empty, read.rows.last_mut())
                    {
                        cells.push((column, held, figure));
                    }
                }
                _ => {}
            },
            Token::Text(piece) if taking => text.push_str(&decoded(piece)),
            Token::Raw(piece) if taking => text.push_str(piece),
            _ => {}
        }
    }
    read.rows.retain(|(_, cells)| !cells.is_empty());
    if cut {
        read.last_row = last_row(xml).unwrap_or(0);
    }
    read.merged = merges(xml);
    Some(read)
}

/// The texts a workbook shares between its cells, up to the last one asked
/// for.
fn shared_texts(xml: &str, last: usize) -> Vec<String> {
    let mut found = Vec::new();
    let mut text = String::new();
    let mut taking = false;
    let mut spoken = 0u32;
    for token in Tokens::new(xml) {
        match token {
            Token::Open { name, closed, .. } => match local(name) {
                "si" => {
                    text.clear();
                    if closed {
                        found.push(String::new());
                    }
                }
                "rPh" if !closed => spoken += 1,
                "t" if !closed && spoken == 0 => taking = true,
                _ => {}
            },
            Token::Close(name) => match local(name) {
                "t" => taking = false,
                "rPh" => spoken = spoken.saturating_sub(1),
                "si" => {
                    found.push(std::mem::take(&mut text));
                    if found.len() > last {
                        break;
                    }
                }
                _ => {}
            },
            Token::Text(piece) if taking => text.push_str(&decoded(piece)),
            Token::Raw(piece) if taking => text.push_str(piece),
            _ => {}
        }
    }
    found
}

fn workbook<R: Read + Seek>(package: &mut Package<R>, stop: &AtomicBool) -> Option<Page> {
    const BOOK: &str = "xl/workbook.xml";
    let (book, _) = package.text(BOOK)?;
    let relations = package.relations(BOOK);
    let mut from_1904 = false;
    // The name and the part of each sheet that is on show.
    let mut sheets = Vec::new();
    for token in Tokens::new(&book) {
        let Token::Open {
            name, attributes, ..
        } = token
        else {
            continue;
        };
        match local(name) {
            "workbookPr" => from_1904 = set(attributes, "date1904"),
            "sheet" => {
                let hidden = value(attributes, "state").is_some_and(|state| state != "visible");
                let part = value(attributes, "r:id").and_then(|id| relations.get(&*id));
                if let (false, Some(part), Some(name)) = (hidden, part, value(attributes, "name"))
                    && part.contains("worksheets/")
                {
                    sheets.push((name.into_owned(), part.clone()));
                }
            }
            _ => {}
        }
    }
    let styles = package
        .text("xl/styles.xml")
        .map(|(xml, _)| cell_styles(&xml))
        .unwrap_or_default();
    let mut page = Page::default();
    let mut read = Vec::new();
    for (name, part) in sheets.iter().take(MOST_SHEETS) {
        let Some((xml, cut_short)) = package.text(part) else {
            continue;
        };
        page.cut |= cut_short;
        read.push((name.clone(), rows_of(&xml, &styles, from_1904, stop)?));
    }
    let last_shared = read
        .iter()
        .flat_map(|(_, sheet)| &sheet.rows)
        .flat_map(|(_, cells)| cells)
        .filter_map(|(_, held, _)| match held {
            Held::Shared(index) => Some(*index),
            Held::Text(_) => None,
        })
        .max();
    let shared = match last_shared {
        Some(last) => package
            .text("xl/sharedStrings.xml")
            .map(|(xml, _)| shared_texts(&xml, last))
            .unwrap_or_default(),
        None => Vec::new(),
    };
    for (name, sheet) in read {
        let rows = sheet
            .rows
            .into_iter()
            .map(|(number, cells)| {
                let cells = cells
                    .into_iter()
                    .map(|(column, held, figure)| {
                        let text = match held {
                            Held::Text(text) => text,
                            Held::Shared(index) => shared.get(index).cloned().unwrap_or_default(),
                        };
                        let cell = Cell {
                            text,
                            figure,
                            ..Cell::default()
                        };
                        (column, cell)
                    })
                    .collect();
                (number, cells)
            })
            .collect();
        let (grid, cut) = grid(Cells {
            name,
            rows,
            merged: sheet.merged,
            hidden: sheet.hidden,
            last: (0, sheet.last_row),
        });
        page.cut |= cut;
        page.push(0, None, Part::Sheet(grid));
    }
    left_out(&mut page, sheets.len().saturating_sub(MOST_SHEETS));
    Some(page)
}

// A PowerPoint presentation.

#[derive(Clone, Copy, PartialEq)]
enum Holds {
    Title,
    Body,
    /// The date, the footer and the number of the slide.
    Furniture,
    Other,
}

#[derive(Default)]
struct Line {
    pen: Pen,
    level: u8,
    /// Whether it says it has a bullet, or says it has none.
    bullet: Option<bool>,
    numbered: bool,
}

struct Shape {
    holds: Holds,
    lines: Vec<(u8, Option<bool>, bool, Rich)>,
}

enum Piece {
    Shape(Shape),
    Table(Vec<Vec<Rich>>),
    Picture(Picture),
}

fn slide<R: Read + Seek>(
    package: &mut Package<R>,
    part: &str,
    pictures: &mut usize,
) -> Option<Vec<Piece>> {
    let (xml, _) = package.text(part)?;
    let relations = package.relations(part);
    let mut pieces = Vec::new();
    let mut shape: Option<Shape> = None;
    let mut line: Option<Line> = None;
    let mut table: Option<Table> = None;
    // The picture that is open: its part, and the size that follows it.
    let mut picture: Option<(String, (f32, f32), String)> = None;
    let mut marks = 0;
    let mut in_run_properties = false;
    let mut in_text = false;
    let mut tokens = Tokens::new(&xml);
    while let Some(token) = tokens.next() {
        match token {
            Token::Open {
                name,
                attributes,
                closed,
            } => match name {
                "mc:Fallback" if !closed => tokens.skip_past(name),
                "p:sp" => {
                    shape = Some(Shape {
                        holds: Holds::Other,
                        lines: Vec::new(),
                    })
                }
                "p:ph" => {
                    if let Some(shape) = &mut shape {
                        shape.holds = match value(attributes, "type").as_deref() {
                            Some("title" | "ctrTitle") => Holds::Title,
                            Some("dt" | "ftr" | "sldNum" | "hdr") => Holds::Furniture,
                            Some("body" | "obj") | None => Holds::Body,
                            Some(_) => Holds::Other,
                        };
                    }
                }
                "p:pic" => picture = Some((String::new(), (0., 0.), String::new())),
                "p:cNvPr" => {
                    if let Some((_, _, says)) = &mut picture {
                        *says = value(attributes, "descr")
                            .map(|says| says.into_owned())
                            .unwrap_or_default();
                    }
                }
                "a:blip" => {
                    if let (Some((part, ..)), Some(relation)) =
                        (&mut picture, value(attributes, "r:embed"))
                    {
                        *part = relations.get(&*relation).cloned().unwrap_or_default();
                    }
                }
                "a:ext" => {
                    if let Some((_, size, _)) = &mut picture {
                        *size = (
                            pixels(number(attributes, "cx").unwrap_or(0.)),
                            pixels(number(attributes, "cy").unwrap_or(0.)),
                        );
                    }
                }
                "a:tbl" => table = Some(Table::default()),
                "a:tr" => {
                    if let Some(table) = &mut table {
                        table.row.clear();
                    }
                }
                "a:tc" => {
                    if let Some(table) = &mut table {
                        table.cell = Some(Pen::default());
                    }
                }
                "a:p" if !closed => line = Some(Line::default()),
                "a:pPr" => {
                    if let Some(line) = &mut line {
                        line.level = number(attributes, "lvl").unwrap_or(0);
                    }
                }
                "a:buNone" => {
                    if let Some(line) = &mut line {
                        line.bullet = Some(false);
                    }
                }
                "a:buChar" | "a:buAutoNum" | "a:buBlip" => {
                    if let Some(line) = &mut line {
                        line.bullet = Some(true);
                        line.numbered = name == "a:buAutoNum";
                    }
                }
                "a:r" | "a:fld" => marks = 0,
                "a:rPr" => {
                    let is = |name: &str| value(attributes, name);
                    marks = if is("b").is_some() && on(attributes, "b") {
                        STRONG
                    } else {
                        0
                    } | if is("i").is_some() && on(attributes, "i") {
                        EMPHASIS
                    } else {
                        0
                    } | if is("u").is_some_and(|line| line != "none") {
                        UNDERLINED
                    } else {
                        0
                    } | if is("strike").is_some_and(|line| line != "noStrike") {
                        STRUCK
                    } else {
                        0
                    };
                    in_run_properties = !closed;
                }
                "a:hlinkClick" if in_run_properties => marks |= LINK,
                "a:t" if !closed => in_text = true,
                "a:br" => {
                    if let Some(line) = &mut line {
                        line.pen.push("\n");
                    }
                }
                _ => {}
            },
            Token::Close(name) => match name {
                "a:t" => in_text = false,
                "a:rPr" => in_run_properties = false,
                "a:p" => {
                    let Some(mut line) = line.take() else {
                        continue;
                    };
                    let rich = line.pen.take();
                    if rich.text.trim().is_empty() {
                        continue;
                    }
                    if let Some(cell) = table.as_mut().and_then(|table| table.cell.as_mut()) {
                        if !cell.text().is_empty() {
                            cell.push("\n");
                        }
                        cell.append(&rich);
                    } else if let Some(shape) = &mut shape {
                        shape
                            .lines
                            .push((line.level, line.bullet, line.numbered, rich));
                    }
                }
                "a:tc" => {
                    if let Some(table) = &mut table
                        && let Some(mut cell) = table.cell.take()
                    {
                        table.row.push(cell.take());
                    }
                }
                "a:tr" => {
                    if let Some(table) = &mut table
                        && table.row.iter().any(|cell| !cell.text.is_empty())
                    {
                        table.rows.push(std::mem::take(&mut table.row));
                    }
                }
                "a:tbl" => {
                    if let Some(mut table) = table.take()
                        && !table.rows.is_empty()
                    {
                        table.rows.truncate(MOST_TABLE_ROWS);
                        pieces.push(Piece::Table(table.rows));
                    }
                }
                "p:sp" => {
                    if let Some(shape) = shape.take()
                        && !shape.lines.is_empty()
                        && shape.holds != Holds::Furniture
                    {
                        pieces.push(Piece::Shape(shape));
                    }
                }
                "p:pic" => {
                    let Some((part, (width, height), says)) = picture.take() else {
                        continue;
                    };
                    if *pictures >= MOST_PICTURES || !decodable(&part) {
                        continue;
                    }
                    if let Some((bytes, false)) = package.bytes(&part, MOST_PICTURE) {
                        *pictures += 1;
                        pieces.push(Piece::Picture(Picture {
                            source: Source::Bytes(Arc::from(bytes)),
                            width,
                            height,
                            says,
                        }));
                    }
                }
                _ => {}
            },
            Token::Text(text) if in_text => {
                if let Some(line) = &mut line {
                    line.pen.set(marks);
                    line.pen.push(&decoded(text));
                }
            }
            Token::Raw(text) if in_text => {
                if let Some(line) = &mut line {
                    line.pen.set(marks);
                    line.pen.push(text);
                }
            }
            _ => {}
        }
    }
    Some(pieces)
}

fn presentation<R: Read + Seek>(package: &mut Package<R>, stop: &AtomicBool) -> Option<Page> {
    const SHOW: &str = "ppt/presentation.xml";
    let (show, _) = package.text(SHOW)?;
    let relations = package.relations(SHOW);
    let slides: Vec<&String> = Tokens::new(&show)
        .filter_map(|token| match token {
            Token::Open {
                name: "p:sldId",
                attributes,
                ..
            } => value(attributes, "r:id").and_then(|id| relations.get(&*id)),
            _ => None,
        })
        .collect();
    let mut page = Page::default();
    let mut pictures = 0;
    for (index, part) in slides.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        if page.full() || index >= MOST_SLIDES {
            page.cut = true;
            break;
        }
        let pieces = slide(package, part, &mut pictures).unwrap_or_default();
        let number = index + 1;
        let title = pieces.iter().find_map(|piece| match piece {
            Piece::Shape(shape) if shape.holds == Holds::Title => Some(
                shape
                    .lines
                    .iter()
                    .map(|(.., rich)| rich.text.replace('\n', " "))
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        });
        let heading = match title {
            Some(title) => format!("{number}. {title}"),
            None => tf!("Slide {}", number.to_string()),
        };
        page.push(0, None, Part::Heading(2, Rich::plain(heading)));
        for piece in pieces {
            match piece {
                Piece::Shape(shape) if shape.holds == Holds::Title => {}
                Piece::Shape(shape) => {
                    // The body of a slide has bullets unless it says it has
                    // none. One line alone reads better without.
                    let by_default = shape.holds == Holds::Body && shape.lines.len() > 1;
                    let mut counts = [0u64; 9];
                    for (level, bullet, numbered, rich) in shape.lines {
                        let level = usize::from(level.min(8));
                        let marker = match (bullet.unwrap_or(by_default), numbered) {
                            (true, true) => {
                                counts[level] += 1;
                                counts[level + 1..].fill(0);
                                Some(Marker::Number(counts[level]))
                            }
                            (true, false) => Some(Marker::Bullet),
                            (false, _) => None,
                        };
                        let depth = level as u8 + u8::from(marker.is_some());
                        page.push(depth, marker, Part::Paragraph(rich));
                    }
                }
                Piece::Table(rows) => page.push(0, None, Part::Table(rows)),
                Piece::Picture(picture) => page.push(0, None, Part::Picture(picture)),
            }
        }
    }
    Some(page)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use super::*;

    fn package(parts: &[(&str, &[u8])]) -> Package<Cursor<Vec<u8>>> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in parts {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        Package::open(zip.finish().unwrap()).unwrap()
    }

    fn going() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn paragraph(block: &Block) -> (u8, Option<Marker>, &str) {
        match &block.part {
            Part::Paragraph(rich) => (block.depth, block.marker.clone(), rich.text.as_str()),
            other => panic!("{other:?}"),
        }
    }

    const STYLES: &str = r#"<w:styles>
        <w:style w:type="paragraph" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
        <w:style w:type="paragraph" w:styleId="Ttulo1"><w:name w:val="heading 1"/>
            <w:basedOn w:val="Normal"/><w:rPr><w:b/><w:bCs/></w:rPr></w:style>
        <w:style w:type="paragraph" w:styleId="Sub"><w:name w:val="Mine"/>
            <w:basedOn w:val="Ttulo1"/><w:pPr><w:outlineLvl w:val="2"/></w:pPr></w:style>
        <w:style w:type="paragraph" w:styleId="Loud"><w:name w:val="Loud"/>
            <w:rPr><w:b/><w:i/></w:rPr></w:style>
        <w:style w:type="paragraph" w:styleId="Listaconvietas2"><w:name w:val="List Bullet 2"/>
            <w:pPr><w:numPr><w:numId w:val="6"/></w:numPr></w:pPr></w:style>
        <w:style w:type="character" w:styleId="Enlace"><w:name w:val="Hyperlink"/>
            <w:rPr><w:u w:val="single"/></w:rPr></w:style>
    </w:styles>"#;

    #[test]
    fn a_document_keeps_its_headings_and_its_marks() {
        let body = r#"<w:document><w:body>
            <w:p><w:pPr><w:pStyle w:val="Ttulo1"/><w:rPr><w:i/></w:rPr></w:pPr>
                <w:r><w:t>The &amp; title</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Sub"/></w:pPr><w:r><w:t>Deeper</w:t></w:r></w:p>
            <w:p/>
            <w:p><w:r><w:t xml:space="preserve">Plain </w:t></w:r>
                <w:r><w:rPr><w:b/><w:i w:val="0"/></w:rPr><w:t>bold</w:t></w:r>
                <w:r><w:rPr><w:u w:val="single"/><w:strike/></w:rPr><w:t> both</w:t></w:r>
                <w:r><w:rPr><w:vanish/></w:rPr><w:t>unseen</w:t></w:r>
                <w:r><w:br/><w:t>next</w:t><w:tab/><w:t>line</w:t><w:br w:type="page"/></w:r>
                <w:hyperlink r:id="rId9"><w:r><w:t>a link</w:t></w:r></w:hyperlink>
                <w:r><w:rPr><w:rStyle w:val="Enlace"/></w:rPr><w:t>too</w:t></w:r>
                <w:del><w:r><w:delText>gone</w:delText><w:t>gone</w:t></w:r></w:del>
                <w:r><w:instrText>HYPERLINK "x"</w:instrText></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Loud"/></w:pPr><w:r><w:t>All of it</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Listaconvietas2"/></w:pPr><w:r><w:t>Under</w:t></w:r></w:p>
        </w:body></w:document>"#;
        let lists = r#"<w:numbering><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0">
            <w:numFmt w:val="bullet"/><w:lvlText w:val="-"/></w:lvl></w:abstractNum>
            <w:num w:numId="6"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#;
        let mut package = package(&[
            ("word/document.xml", body.as_bytes()),
            ("word/styles.xml", STYLES.as_bytes()),
            ("word/numbering.xml", lists.as_bytes()),
        ]);
        let page = document(&mut package, &going()).unwrap();
        assert!(!page.cut);
        let parts: Vec<_> = page.blocks.iter().map(|block| &block.part).collect();
        assert_eq!(
            parts[0],
            &Part::Heading(1, Rich::plain("The & title".into()))
        );
        assert_eq!(parts[1], &Part::Heading(3, Rich::plain("Deeper".into())));
        let Part::Paragraph(rich) = parts[2] else {
            panic!("{parts:?}");
        };
        assert_eq!(rich.text, "Plain bold both\nnext    linea linktoo");
        assert_eq!(
            rich.marks,
            vec![
                (6..10, STRONG),
                (10..15, UNDERLINED | STRUCK),
                (28..34, LINK),
                (34..37, UNDERLINED | LINK)
            ]
        );
        let Part::Paragraph(rich) = parts[3] else {
            panic!("{parts:?}");
        };
        assert_eq!(rich.marks, vec![(0..9, STRONG | EMPHASIS)]);
        // A style of Word's own for the second level of a list.
        assert_eq!(
            paragraph(&page.blocks[4]),
            (2, Some(Marker::Bullet), "Under")
        );
        assert_eq!(parts.len(), 5);
    }

    #[test]
    fn lists_count_at_each_level_the_way_they_are_told() {
        let numbering = r#"<w:numbering>
            <w:abstractNum w:abstractNumId="4">
                <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/>
                    <w:lvlText w:val="%1."/></w:lvl>
                <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/>
                    <w:lvlText w:val="%2)"/></w:lvl>
                <w:lvl w:ilvl="2"><w:start w:val="1"/><w:numFmt w:val="lowerRoman"/>
                    <w:lvlText w:val="%1.%2.%3"/></w:lvl>
            </w:abstractNum>
            <w:abstractNum w:abstractNumId="7">
                <w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="&#61623;"/></w:lvl>
                <w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/><w:lvlText w:val="o"/></w:lvl>
            </w:abstractNum>
            <w:num w:numId="1"><w:abstractNumId w:val="4"/></w:num>
            <w:num w:numId="2"><w:abstractNumId w:val="7"/></w:num>
            <w:num w:numId="3"><w:abstractNumId w:val="4"/>
                <w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>
        </w:numbering>"#;
        let item = |list: u32, level: u32, text: &str| {
            format!(
                "<w:p><w:pPr><w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{list}\"/>\
                 </w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"
            )
        };
        let body = [
            item(1, 0, "one"),
            item(1, 1, "one a"),
            item(1, 1, "one b"),
            item(1, 2, "deep"),
            item(1, 0, "two"),
            item(1, 1, "two a"),
            item(2, 0, "dot"),
            item(2, 1, "ring"),
            item(3, 0, "five"),
            item(0, 0, "none"),
        ]
        .concat();
        let mut package = package(&[
            ("word/document.xml", body.as_bytes()),
            ("word/numbering.xml", numbering.as_bytes()),
        ]);
        let page = document(&mut package, &going()).unwrap();
        let seen: Vec<_> = page.blocks.iter().map(paragraph).collect();
        let label = |label: &str| Some(Marker::Label(label.into()));
        assert_eq!(
            seen,
            vec![
                (1, Some(Marker::Number(1)), "one"),
                (2, label("a)"), "one a"),
                (2, label("b)"), "one b"),
                (3, label("1.b.i"), "deep"),
                (1, Some(Marker::Number(2)), "two"),
                (2, label("a)"), "two a"),
                (1, Some(Marker::Bullet), "dot"),
                (2, Some(Marker::Bullet), "ring"),
                (1, Some(Marker::Number(5)), "five"),
                (0, None, "none"),
            ]
        );
    }

    #[test]
    fn tables_and_pictures_stand_where_they_are() {
        let body = r#"<w:body>
            <w:p><w:r><w:t>Before</w:t></w:r>
                <w:r><mc:AlternateContent><mc:Choice><w:drawing><wp:inline>
                    <wp:extent cx="952500" cy="476250"/><wp:docPr id="1" descr="A chart"/>
                    <a:blip r:embed="rId2"/></wp:inline></w:drawing></mc:Choice>
                    <mc:Fallback><w:pict><v:imagedata r:id="rId2"/></w:pict></mc:Fallback>
                </mc:AlternateContent></w:r>
                <w:r><w:t>After</w:t></w:r>
                <w:r><w:drawing><a:blip r:embed="rId3"/></w:drawing></w:r></w:p>
            <w:tbl>
                <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr>
                        <w:p><w:r><w:t>Wide</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Last</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:t>Name</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Size</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>one</w:t></w:r></w:p>
                        <w:p><w:r><w:t>more</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tbl><w:tr><w:tc><w:p><w:r><w:t>inner</w:t></w:r></w:p></w:tc>
                        </w:tr></w:tbl><w:p/></w:tc></w:tr>
                <w:tr><w:tc><w:p/></w:tc><w:tc/></w:tr>
            </w:tbl>
        </w:body>"#;
        let relations = r#"<Relationships>
            <Relationship Id="rId2" Type="image" Target="media/image1.png"/>
            <Relationship Id="rId3" Type="image" Target="media/drawing.emf"/>
            <Relationship Id="rId4" Type="hyperlink" Target="media/image1.png" TargetMode="External"/>
        </Relationships>"#;
        let mut package = package(&[
            ("word/document.xml", body.as_bytes()),
            ("word/_rels/document.xml.rels", relations.as_bytes()),
            ("word/media/image1.png", b"pixels"),
            ("word/media/drawing.emf", b"lines"),
        ]);
        let page = document(&mut package, &going()).unwrap();
        let parts: Vec<_> = page.blocks.iter().map(|block| &block.part).collect();
        assert_eq!(parts[0], &Part::Paragraph(Rich::plain("Before".into())));
        assert_eq!(
            parts[1],
            &Part::Picture(Picture {
                source: Source::Bytes(Arc::from(&b"pixels"[..])),
                width: 100.,
                height: 50.,
                says: "A chart".into(),
            })
        );
        assert_eq!(parts[2], &Part::Paragraph(Rich::plain("After".into())));
        let Part::Table(rows) = parts[3] else {
            panic!("{parts:?}");
        };
        assert_eq!(rows.len(), 3);
        let wide: Vec<&str> = rows[0].iter().map(|cell| cell.text.as_str()).collect();
        assert_eq!(wide, ["Wide", "", "Last"]);
        assert_eq!(rows[1][1].text, "Size");
        assert_eq!(rows[2][0].text, "one\nmore");
        assert_eq!(rows[2][0].marks, vec![(0..3, STRONG)]);
        assert_eq!(rows[2][1].text, "inner");
        assert_eq!(parts.len(), 4);
    }

    #[test]
    fn a_document_cut_short_gives_what_it_has() {
        let body = "<w:body><w:tbl><w:tr><w:tc><w:p><w:r><w:t>half a ce";
        let mut package = package(&[("word/document.xml", body.as_bytes())]);
        let page = document(&mut package, &going()).unwrap();
        let Part::Table(rows) = &page.blocks[0].part else {
            panic!("{page:?}");
        };
        assert_eq!(rows[0][0].text, "half a ce");
    }

    /// What the cells of a grid say, row by row.
    fn said(grid: &Sheet) -> Vec<(u32, Vec<&str>)> {
        grid.rows
            .iter()
            .map(|(number, cells)| (*number, cells.iter().map(|cell| &*cell.text).collect()))
            .collect()
    }

    #[test]
    fn each_sheet_on_show_is_a_grid_of_what_its_cells_say() {
        let book = r#"<workbook><workbookPr/><sheets>
            <sheet name="Hidden" sheetId="1" state="hidden" r:id="rId1"/>
            <sheet name="Sales &amp; costs" sheetId="2" r:id="rId2"/>
            <sheet name="Other" sheetId="3" r:id="rId3"/></sheets></workbook>"#;
        let relations = r#"<Relationships>
            <Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
            <Relationship Id="rId2" Target="/xl/worksheets/sheet2.xml"/>
            <Relationship Id="rId3" Target="worksheets/sheet3.xml"/></Relationships>"#;
        let styles = r##"<styleSheet><numFmts>
            <numFmt numFmtId="164" formatCode="yyyy\-mm\-dd\ hh:mm"/>
            <numFmt numFmtId="165" formatCode="#,##0.00 &quot;days&quot;"/></numFmts>
            <cellStyleXfs><xf numFmtId="14"/></cellStyleXfs>
            <cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="164"/>
                <xf numFmtId="9"/><xf numFmtId="165"/></cellXfs></styleSheet>"##;
        let shared = r#"<sst><si><t>Name</t></si><si><r><t>Ri</t></r><r><t>ch</t></r>
            <rPh><t>spoken</t></rPh></si><si><t>unused</t></si></sst>"#;
        let sheet = r#"<worksheet><sheetData>
            <row r="2"><c r="B2" t="s"><v>0</v></c><c r="C2" t="inlineStr"><is><t>When</t></is></c>
                <c r="E2" t="str"><f>A1&amp;"x"</f><v>made</v></c></row>
            <row r="3"></row>
            <row r="5"><c r="B5" t="s"><v>1</v></c><c r="C5" s="1"><v>45000</v></c>
                <c r="D5" s="2"><v>45000.75</v></c><c r="E5" s="3"><v>0.125</v></c>
                <c r="F5" s="4"><v>0.30000000000000004</v></c><c r="G5" t="b"><v>1</v></c>
                <c r="H5" t="e"><v>#DIV/0!</v></c><c r="I5"/></row>
        </sheetData></worksheet>"#;
        // A row and a column that are hidden, and a title over three
        // columns and two rows.
        let other = r#"<worksheet><cols><col min="2" max="2" hidden="1"/></cols><sheetData>
            <row r="1"><c r="A1" t="inlineStr"><is><t>Title</t></is></c><c r="B1" s="1"/></row>
            <row r="2" hidden="1"><c r="A2"><v>7</v></c></row>
            <row r="3"><c r="A3" t="str"><v>stale</v></c><c r="D3"><v>4</v></c></row>
            <row r="4"><c r="A4"><v>1</v></c><c r="B4"><v>2</v></c><c r="C4"><v>3</v></c></row>
            </sheetData><mergeCells count="1"><mergeCell ref="A1:C3"/></mergeCells></worksheet>"#;
        let mut package = package(&[
            ("xl/workbook.xml", book.as_bytes()),
            ("xl/_rels/workbook.xml.rels", relations.as_bytes()),
            ("xl/styles.xml", styles.as_bytes()),
            ("xl/sharedStrings.xml", shared.as_bytes()),
            ("xl/worksheets/sheet2.xml", sheet.as_bytes()),
            ("xl/worksheets/sheet3.xml", other.as_bytes()),
        ]);
        let page = workbook(&mut package, &going()).unwrap();
        let [Part::Sheet(grid), Part::Sheet(second)] = [&page.blocks[0].part, &page.blocks[1].part]
        else {
            panic!("{page:?}");
        };
        assert_eq!(
            (grid.name.as_str(), grid.note.as_str()),
            ("Sales & costs", "")
        );
        assert_eq!(grid.columns, ["B", "C", "D", "E", "F", "G", "H"]);
        assert_eq!(
            said(grid),
            vec![
                (2, vec!["Name", "When", "", "made", "", "", ""]),
                (
                    5,
                    vec![
                        "Rich",
                        "2023-03-15",
                        "2023-03-15 18:00",
                        "12.5%",
                        "0.3",
                        "TRUE",
                        "#DIV/0!"
                    ]
                ),
            ]
        );
        let figures: Vec<bool> = grid.rows[1].1.iter().map(|cell| cell.figure).collect();
        assert_eq!(figures, [false, true, true, true, true, false, false]);
        assert_eq!(second.name, "Other");
        assert_eq!(second.columns, ["A", "C", "D"]);
        assert_eq!(
            said(second),
            vec![
                (1, vec!["Title", "", ""]),
                (3, vec!["", "", "4"]),
                (4, vec!["1", "3", ""])
            ]
        );
        let merged = |row: usize, column: usize| {
            let cell = &second.rows[row].1[column];
            (cell.span, cell.covered, cell.open_below)
        };
        assert_eq!(merged(0, 0), (1, false, true));
        assert_eq!(merged(0, 1), (0, true, true));
        assert_eq!(merged(1, 0), (1, false, false));
        assert_eq!(merged(1, 2), (0, false, false));
        assert_eq!(merged(2, 0), (0, false, false));
        assert!(!page.cut && page.blocks.len() == 2);
    }

    #[test]
    fn a_workbook_says_which_sheets_it_leaves_out() {
        let mut book = String::from("<workbook><sheets>");
        let mut relations = String::from("<Relationships>");
        for sheet in 0..MOST_SHEETS + 2 {
            book.push_str(&format!("<sheet name=\"S{sheet}\" r:id=\"r{sheet}\"/>"));
            relations.push_str(&format!(
                "<Relationship Id=\"r{sheet}\" Target=\"worksheets/s{}.xml\"/>",
                sheet % 2
            ));
        }
        book.push_str("</sheets></workbook>");
        relations.push_str("</Relationships>");
        let mut package = package(&[
            ("xl/workbook.xml", book.as_bytes()),
            ("xl/_rels/workbook.xml.rels", relations.as_bytes()),
            (
                "xl/worksheets/s0.xml",
                b"<worksheet><sheetData><row><c><v>1</v></c></row></sheetData></worksheet>",
            ),
            (
                "xl/worksheets/s1.xml",
                b"<worksheet><sheetData/></worksheet>",
            ),
        ]);
        let page = workbook(&mut package, &going()).unwrap();
        assert_eq!(page.blocks.len(), MOST_SHEETS + 1);
        let Part::Sheet(empty) = &page.blocks[1].part else {
            panic!("{page:?}");
        };
        assert_eq!(empty.note, "This sheet is empty.");
        assert!(empty.columns.is_empty() && empty.rows.is_empty());
        assert_eq!(
            paragraph(&page.blocks[MOST_SHEETS]).2,
            "2 more sheets are not shown."
        );
        assert!(page.cut);
    }

    #[test]
    fn a_long_or_wide_sheet_shows_its_start() {
        let mut sheet = String::from("<worksheet><sheetData>");
        for row in 1..=MOST_ROWS + 5 {
            sheet.push_str(&format!(
                "<row r=\"{row}\"><c r=\"A{row}\"><v>{row}</v></c></row>"
            ));
        }
        let wide = "<worksheet><sheetData><row><c r=\"C1\"><v>1</v></c><c r=\"AZ1\"><v>2</v></c>\
                    </row></sheetData></worksheet>";
        let book = |part: &str| {
            let relations = format!(
                "<Relationships><Relationship Id=\"r\" Target=\"worksheets/{part}\"/></Relationships>"
            );
            (
                "<workbook><sheets><sheet name=\"S\" r:id=\"r\"/></sheets></workbook>",
                relations,
            )
        };
        // Rows that only have a look come after the last that says
        // something.
        sheet.push_str("<row r=\"900\"><c r=\"A900\" s=\"1\"/></row>");
        sheet.push_str("</sheetData></worksheet>");
        let goes_on = format!("The sheet goes on to row {}.", MOST_ROWS + 5);
        for (part, xml, rows, columns, note) in [
            ("long.xml", sheet.as_str(), MOST_ROWS, 1, goes_on.as_str()),
            (
                "wide.xml",
                wide,
                1,
                MOST_COLUMNS,
                "The sheet goes on to column AZ.",
            ),
        ] {
            let (workbook_xml, relations) = book(part);
            let mut package = package(&[
                ("xl/workbook.xml", workbook_xml.as_bytes()),
                ("xl/_rels/workbook.xml.rels", relations.as_bytes()),
                (&format!("xl/worksheets/{part}"), xml.as_bytes()),
            ]);
            let page = workbook(&mut package, &going()).unwrap();
            assert!(page.cut, "{part}");
            let Part::Sheet(grid) = &page.blocks[0].part else {
                panic!("{page:?}");
            };
            assert_eq!(grid.note, note);
            assert_eq!((grid.rows.len(), grid.columns.len()), (rows, columns));
        }
    }

    #[test]
    fn numbers_dates_and_places_are_read() {
        assert_eq!(place("A1"), Some((1, 1)));
        assert_eq!(place("bc12"), Some((55, 12)));
        assert_eq!(place("12"), None);
        assert_eq!(tidy(1234.5), "1234.5");
        assert_eq!(tidy(-3.), "-3");
        assert_eq!(tidy(0.1 + 0.2), "0.3");
        assert_eq!(tidy(1e20), "1e20");
        assert_eq!(moment(0.5, false).as_deref(), Some("12:00"));
        assert_eq!(moment(1., true).as_deref(), Some("1904-01-02"));
        assert_eq!(moment(-1., false), None);
        assert!(shown_as(164, Some("[$-409]d\\-mmm\\-yy")) == Shown::Date);
        assert!(shown_as(164, Some("0.0%")) == Shown::Percent);
        assert!(shown_as(164, Some("#,##0 \"s\"")) == Shown::Number);
        assert!(shown_as(0, None) == Shown::Number);
    }

    #[test]
    fn a_presentation_goes_slide_by_slide() {
        let show = r#"<p:presentation><p:sldIdLst><p:sldId id="256" r:id="rId3"/>
            <p:sldId id="257" r:id="rId2"/></p:sldIdLst></p:presentation>"#;
        let relations = r#"<Relationships>
            <Relationship Id="rId2" Target="slides/slide1.xml"/>
            <Relationship Id="rId3" Target="slides/slide2.xml"/></Relationships>"#;
        let first = r#"<p:sld><p:cSld><p:spTree>
            <p:sp><p:nvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:txBody>
                <a:p><a:r><a:rPr lang="en" b="1"/><a:t>Point</a:t></a:r>
                    <a:r><a:rPr><a:hlinkClick r:id="x"/></a:rPr><a:t> linked</a:t></a:r></a:p>
                <a:p><a:pPr lvl="1"/><a:r><a:t>Under it</a:t></a:r></a:p>
                <a:p><a:pPr><a:buNone/></a:pPr><a:r><a:t>Bare</a:t></a:r></a:p>
                <a:p><a:endParaRPr/></a:p></p:txBody></p:sp>
            <p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:txBody>
                <a:p><a:r><a:t>Second</a:t></a:r><a:br/><a:r><a:t>slide</a:t></a:r></a:p>
                </p:txBody></p:sp>
            <p:sp><p:nvSpPr><p:nvPr><p:ph type="sldNum"/></p:nvPr></p:nvSpPr><p:txBody>
                <a:p><a:fld><a:t>2</a:t></a:fld></a:p></p:txBody></p:sp>
            <p:pic><p:nvPicPr><p:cNvPr id="4" descr="A photo"/></p:nvPicPr>
                <p:blipFill><a:blip r:embed="rId7"/></p:blipFill>
                <p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1905000" cy="952500"/></a:xfrm>
                </p:spPr></p:pic>
            <p:graphicFrame><a:graphic><a:graphicData><a:tbl>
                <a:tr><a:tc><a:txBody><a:p><a:r><a:t>k</a:t></a:r></a:p></a:txBody></a:tc>
                    <a:tc><a:txBody><a:p><a:r><a:t>v</a:t></a:r></a:p></a:txBody></a:tc></a:tr>
                </a:tbl></a:graphicData></a:graphic></p:graphicFrame>
        </p:spTree></p:cSld></p:sld>"#;
        let second = r#"<p:sld><p:cSld><p:spTree><p:sp><p:txBody>
            <a:p><a:pPr><a:buAutoNum type="arabicPeriod"/></a:pPr><a:r><a:t>Step</a:t></a:r></a:p>
            <a:p><a:pPr><a:buAutoNum type="arabicPeriod"/></a:pPr><a:r><a:t>Next</a:t></a:r></a:p>
            </p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;
        let slide_relations = r#"<Relationships>
            <Relationship Id="rId7" Target="../media/photo.jpeg"/></Relationships>"#;
        let mut package = package(&[
            ("ppt/presentation.xml", show.as_bytes()),
            ("ppt/_rels/presentation.xml.rels", relations.as_bytes()),
            ("ppt/slides/slide1.xml", second.as_bytes()),
            ("ppt/slides/slide2.xml", first.as_bytes()),
            (
                "ppt/slides/_rels/slide2.xml.rels",
                slide_relations.as_bytes(),
            ),
            ("ppt/media/photo.jpeg", b"jpeg"),
        ]);
        let page = presentation(&mut package, &going()).unwrap();
        let parts: Vec<_> = page.blocks.iter().map(|block| &block.part).collect();
        assert_eq!(
            parts[0],
            &Part::Heading(2, Rich::plain("1. Second slide".into()))
        );
        let Part::Paragraph(rich) = parts[1] else {
            panic!("{parts:?}");
        };
        assert_eq!(rich.text, "Point linked");
        assert_eq!(rich.marks, vec![(0..5, STRONG), (5..12, LINK)]);
        assert_eq!(
            page.blocks[1..4]
                .iter()
                .map(|block| (block.depth, block.marker.clone()))
                .collect::<Vec<_>>(),
            vec![
                (1, Some(Marker::Bullet)),
                (2, Some(Marker::Bullet)),
                (0, None)
            ]
        );
        assert_eq!(
            parts[4],
            &Part::Picture(Picture {
                source: Source::Bytes(Arc::from(&b"jpeg"[..])),
                width: 200.,
                height: 100.,
                says: "A photo".into(),
            })
        );
        let Part::Table(rows) = parts[5] else {
            panic!("{parts:?}");
        };
        assert_eq!(rows[0][1].text, "v");
        assert_eq!(parts[6], &Part::Heading(2, Rich::plain("Slide 2".into())));
        assert_eq!(
            page.blocks[7..].iter().map(paragraph).collect::<Vec<_>>(),
            vec![
                (1, Some(Marker::Number(1)), "Step"),
                (1, Some(Marker::Number(2)), "Next")
            ]
        );
    }

    #[test]
    fn a_part_is_found_from_the_one_that_points_at_it() {
        assert_eq!(
            beside("word/document.xml", "media/a.png"),
            "word/media/a.png"
        );
        assert_eq!(
            beside("ppt/slides/slide1.xml", "../media/a.png"),
            "ppt/media/a.png"
        );
        assert_eq!(
            beside("xl/workbook.xml", "/xl/worksheets/s.xml"),
            "xl/worksheets/s.xml"
        );
        assert!(decodable("x/IMAGE.JPG") && !decodable("x/image.emf") && !decodable("png"));
    }
}
