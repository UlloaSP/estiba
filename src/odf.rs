//! An OpenDocument text or spreadsheet (odt, ods, their templates ott and
//! ots, and the flat kinds fodt and fods that are one XML file) as the
//! blocks of a page: the headings, lists, tables, pictures and notes of a
//! document, and the sheets of a workbook as grids. Without GPUI.
//!
//! Such a file is a zip with its body in `content.xml` and the styles that
//! have a name in `styles.xml`. Both are read with `markup`, which asks
//! nothing of them. What is bold or slanted is not said in the text but by
//! a style, which may take it from the style it comes from, so each one is
//! followed up to its first. Fonts, colours, columns and positions are left
//! out, as they are for a Word document.

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufReader, Read, Seek},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use zip::ZipArchive;

use crate::{
    markdown::{
        Block, Cell, EMPHASIS, LINK, MOST_PICTURES, Marker, Part, Pen, Picture, Rich, STRONG,
        STRUCK, Source, UNDERLINED, in_letters, in_roman,
    },
    markup::{Token, Tokens, attribute, decoded, text_of},
    ooxml::{self, Cells, MOST_MERGED, MOST_ROWS, MOST_SHEETS, Page},
};

/// The most of one XML part that is read. A longer one gives its start.
const MOST_XML: u64 = 48 << 20;
/// A picture file larger than this is left out.
const MOST_PICTURE: u64 = 16 << 20;
/// The most text taken from a document. A longer one shows its start.
const MOST_LETTERS: usize = 400_000;
/// The most rows of one table of a document.
const MOST_TABLE_ROWS: usize = 200;
/// The most cells kept of one row of a sheet, and the most copies made of
/// a cell that says it stands for many.
const MOST_ROW_CELLS: usize = 512;
const MOST_REPEATED: u32 = 64;
/// The deepest a list counts.
const LEVELS: usize = 10;
/// The name the numbering of the headings is kept under, among the lists.
const OUTLINE: &str = "\u{0}outline";

/// The file asks for a password.
#[derive(Debug, PartialEq)]
pub struct Locked;

/// The page of a document, going by the kind its name says. `None` when the
/// file is not what its name says or has nothing to show.
pub fn read(path: &Path, stop: &AtomicBool) -> Result<Option<Page>, Locked> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let flat = match extension.as_deref() {
        Some("odt" | "ott" | "ods" | "ots") => false,
        Some("fodt" | "fods") => true,
        _ => return Ok(None),
    };
    let Ok(file) = File::open(path) else {
        return Ok(None);
    };
    let file = BufReader::new(file);
    if !flat {
        return match ZipArchive::new(file) {
            Ok(zip) => package(zip, stop),
            Err(_) => Ok(None),
        };
    }
    let mut bytes = Vec::new();
    if file.take(MOST_XML).read_to_end(&mut bytes).is_err() {
        return Ok(None);
    }
    let page = flat_file(&text_of(&bytes), bytes.len() as u64 == MOST_XML, stop);
    Ok(page.filter(|page| !page.blocks.is_empty()))
}

/// A file that is one XML document, with its styles and its body.
fn flat_file(xml: &str, cut: bool, stop: &AtomicBool) -> Option<Page> {
    let mut styles = Styles::default();
    styles.read(xml, false);
    body::<File>(xml, cut, &styles, None, stop)
}

fn package<R: Read + Seek>(
    mut zip: ZipArchive<R>,
    stop: &AtomicBool,
) -> Result<Option<Page>, Locked> {
    // A file with a password says how each part is locked, or is one
    // locked part.
    let locked = zip.by_name("encrypted-package").is_ok()
        || bytes_of(&mut zip, "META-INF/manifest.xml", 4 << 20)
            .is_some_and(|(manifest, _)| text_of(&manifest).contains("encryption-data"));
    if locked {
        return Err(Locked);
    }
    let Some((content, cut)) = bytes_of(&mut zip, "content.xml", MOST_XML) else {
        return Ok(None);
    };
    let xml = text_of(&content);
    drop(content);
    let mut styles = Styles::default();
    if let Some((named, _)) = bytes_of(&mut zip, "styles.xml", MOST_XML) {
        styles.read(&text_of(&named), true);
    }
    styles.read(&xml, false);
    let page = body(&xml, cut, &styles, Some(&mut zip), stop);
    Ok(page.filter(|page| !page.blocks.is_empty()))
}

/// The start of a part, and whether there was more of it.
fn bytes_of<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    name: &str,
    most: u64,
) -> Option<(Vec<u8>, bool)> {
    let entry = zip.by_name(name).ok()?;
    let cut = entry.size() > most;
    let mut bytes = Vec::new();
    entry.take(most).read_to_end(&mut bytes).ok()?;
    Some((bytes, cut))
}

/// What the body of the file holds, read as what it is.
fn body<R: Read + Seek>(
    xml: &str,
    cut: bool,
    styles: &Styles,
    zip: Option<&mut ZipArchive<R>>,
    stop: &AtomicBool,
) -> Option<Page> {
    let text = xml.find("<office:text");
    let sheets = xml.find("<office:spreadsheet");
    let mut page = match (text, sheets) {
        (Some(text), sheets) if sheets.is_none_or(|sheets| text < sheets) => {
            document(&xml[text..], styles, zip, stop)
        }
        (_, Some(sheets)) => spreadsheet(&xml[sheets..], styles, stop),
        _ => None,
    }?;
    page.cut |= cut;
    Some(page)
}

fn number<T: std::str::FromStr>(attributes: &str, name: &str) -> Option<T> {
    attribute(attributes, name)?.trim().parse().ok()
}

fn owned(attributes: &str, name: &str) -> Option<String> {
    attribute(attributes, name).map(|value| value.into_owned())
}

/// A length such as "2.54cm" in pixels, 96 to the inch. Zero for one that
/// is not given or is a share of something else.
fn length(attributes: &str, name: &str) -> f32 {
    let Some(value) = attribute(attributes, name) else {
        return 0.;
    };
    let value = value.trim();
    let digits = value
        .find(|letter: char| letter.is_ascii_alphabetic() || letter == '%')
        .unwrap_or(value.len());
    let by = match &value[digits..] {
        "cm" => 96. / 2.54,
        "mm" => 96. / 25.4,
        "in" => 96.,
        "pt" => 96. / 72.,
        "pc" => 16.,
        "px" | "" => 1.,
        _ => return 0.,
    };
    value[..digits]
        .parse::<f32>()
        .map_or(0., |number| (number * by).max(0.))
}

/// A piece of text as XML means it: what is between words is one space,
/// however many spaces, tabs and line ends are written. `spaced` says that
/// a space, or the start of the line, stands before it.
fn collapsed(piece: &str, mut spaced: bool) -> String {
    let mut text = String::with_capacity(piece.len());
    for letter in piece.chars() {
        if matches!(letter, ' ' | '\t' | '\n' | '\r') {
            if !spaced {
                text.push(' ');
                spaced = true;
            }
        } else {
            text.push(letter);
            spaced = false;
        }
    }
    text
}

/// What base64 stands for: the pictures of a flat file are written so.
fn from_base64(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let (mut held, mut bits) = (0u32, 0);
    for letter in text.bytes() {
        let six = match letter {
            b'A'..=b'Z' => letter - b'A',
            b'a'..=b'z' => letter - b'a' + 26,
            b'0'..=b'9' => letter - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        held = held << 6 | u32::from(six);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((held >> bits) as u8);
        }
    }
    bytes
}

/// Whether bytes that come without a name start as a picture that is
/// decoded here does.
fn pictured(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG")
        || bytes.starts_with(&[0xff, 0xd8, 0xff])
        || bytes.starts_with(b"GIF8")
        || bytes.starts_with(b"BM")
        || bytes.starts_with(b"II*\0")
        || bytes.starts_with(b"MM\0*")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}

// The styles.

/// What a style of paragraphs or of text says, as far as it is shown.
#[derive(Clone, Default)]
struct Look {
    parent: Option<String>,
    /// The marks it puts on, and the ones it takes off.
    on: u8,
    off: u8,
    hidden: Option<bool>,
    /// The style of the title of a document.
    title: bool,
}

impl Look {
    fn read(&mut self, attributes: &str) {
        let mut mark = |mark: u8, on: Option<bool>| match on {
            Some(true) => (self.on, self.off) = (self.on | mark, self.off & !mark),
            Some(false) => (self.on, self.off) = (self.on & !mark, self.off | mark),
            None => {}
        };
        let value = |name: &str| attribute(attributes, name);
        mark(
            STRONG,
            value("fo:font-weight").map(|weight| match weight.parse::<u32>() {
                Ok(weight) => weight >= 600,
                Err(_) => weight == "bold",
            }),
        );
        mark(
            EMPHASIS,
            value("fo:font-style").map(|style| style == "italic" || style == "oblique"),
        );
        mark(
            UNDERLINED,
            value("style:text-underline-style").map(|line| line != "none"),
        );
        mark(
            STRUCK,
            value("style:text-line-through-style")
                .or(value("style:text-line-through-type"))
                .map(|line| line != "none"),
        );
        if let Some(display) = value("text:display") {
            self.hidden = Some(display == "none");
        }
    }
}

/// What a style comes to once the ones it comes from are counted in.
#[derive(Clone, Copy, Default)]
struct Settled {
    marks: u8,
    hidden: bool,
    title: bool,
}

/// `from` is what holds around it: nothing for a paragraph, and for a span
/// what the paragraph and the spans it is in come to.
fn settled(looks: &HashMap<String, Look>, name: &str, from: Settled) -> Settled {
    let mut chain = Vec::new();
    let mut next = Some(name);
    while let Some(look) = next.and_then(|name| looks.get(name)) {
        chain.push(look);
        if chain.len() >= 12 {
            break;
        }
        next = look.parent.as_deref();
    }
    let mut all = from;
    for look in chain.into_iter().rev() {
        all.marks = (all.marks | look.on) & !look.off;
        all.hidden = look.hidden.unwrap_or(all.hidden);
        all.title |= look.title;
    }
    all
}

/// How the items of one level of a list are marked.
#[derive(Clone, Default)]
struct Level {
    bullet: bool,
    /// How it counts: "1", "a", "A", "i", "I", or nothing for no number.
    format: String,
    prefix: String,
    suffix: String,
    start: u64,
    /// How many levels the number shows: three for "2.1.3".
    shown: usize,
}

type Levels = [Option<Level>; LEVELS];

fn written(count: u64, format: &str) -> String {
    match format {
        "a" => in_letters(count),
        "A" => in_letters(count).to_uppercase(),
        "i" => in_roman(count),
        "I" => in_roman(count).to_uppercase(),
        _ => count.to_string(),
    }
}

#[derive(Default)]
struct Styles {
    paragraphs: HashMap<String, Look>,
    texts: HashMap<String, Look>,
    /// The styles of the sheets that are not on show.
    away: HashSet<String>,
    lists: HashMap<String, Levels>,
}

impl Styles {
    fn keep(&mut self, family: &str, name: String, look: Look, away: bool) {
        match family {
            "paragraph" => {
                self.paragraphs.insert(name, look);
            }
            "text" => {
                self.texts.insert(name, look);
            }
            "table" if away => {
                self.away.insert(name);
            }
            _ => {}
        }
    }

    /// Takes the styles of a part. `named` leaves out the ones a part makes
    /// up for itself: those of `styles.xml` are for its headers and
    /// footers, and bear the names the body gives its own.
    fn read(&mut self, xml: &str, named: bool) {
        // The family and the name of the open style, what it says, and
        // whether it keeps a sheet away.
        let mut open: Option<(String, String, Look, bool)> = None;
        let mut list: Option<(String, Levels)> = None;
        let mut tokens = Tokens::new(xml);
        while let Some(token) = tokens.next() {
            match token {
                Token::Open {
                    name,
                    attributes,
                    closed,
                } => match name {
                    "office:automatic-styles" if named && !closed => tokens.skip_past(name),
                    "office:master-styles" if !closed => tokens.skip_past(name),
                    "office:body" => break,
                    "style:style" => {
                        let (Some(family), Some(style)) = (
                            owned(attributes, "style:family"),
                            owned(attributes, "style:name"),
                        ) else {
                            continue;
                        };
                        let look = Look {
                            parent: owned(attributes, "style:parent-style-name"),
                            title: style == "Title"
                                || attribute(attributes, "style:display-name").as_deref()
                                    == Some("Title"),
                            ..Look::default()
                        };
                        if closed {
                            self.keep(&family, style, look, false);
                        } else {
                            open = Some((family, style, look, false));
                        }
                    }
                    "style:text-properties" => {
                        if let Some((_, _, look, _)) = &mut open {
                            look.read(attributes);
                        }
                    }
                    "style:table-properties" => {
                        if let Some((_, _, _, away)) = &mut open {
                            *away =
                                attribute(attributes, "table:display").as_deref() == Some("false");
                        }
                    }
                    "text:list-style" => {
                        list = owned(attributes, "style:name").map(|name| (name, Levels::default()))
                    }
                    "text:outline-style" => list = Some((OUTLINE.into(), Levels::default())),
                    "text:list-level-style-bullet"
                    | "text:list-level-style-image"
                    | "text:list-level-style-number"
                    | "text:outline-level-style" => {
                        let level = number::<usize>(attributes, "text:level").unwrap_or(1);
                        let (Some((_, levels)), 1..=LEVELS) = (&mut list, level) else {
                            continue;
                        };
                        let value = |name: &str| owned(attributes, name).unwrap_or_default();
                        levels[level - 1] = Some(Level {
                            bullet: name.ends_with("bullet") || name.ends_with("image"),
                            format: value("style:num-format"),
                            prefix: value("style:num-prefix"),
                            suffix: value("style:num-suffix"),
                            start: number(attributes, "text:start-value").unwrap_or(1),
                            shown: number(attributes, "text:display-levels").unwrap_or(1),
                        });
                    }
                    _ => {}
                },
                Token::Close("style:style") => {
                    if let Some((family, name, look, away)) = open.take() {
                        self.keep(&family, name, look, away);
                    }
                }
                Token::Close("text:list-style" | "text:outline-style") => {
                    if let Some((name, levels)) = list.take() {
                        self.lists.insert(name, levels);
                    }
                }
                _ => {}
            }
        }
    }
}

// A text document.

#[derive(Default)]
struct Paragraph {
    pen: Pen,
    heading: Option<u8>,
    marker: Option<Marker>,
    depth: u8,
    /// The marks of the paragraph and whether it is hidden, then those of
    /// each span that is open in it.
    looks: Vec<(u8, bool)>,
    links: u32,
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<Rich>>,
    row: Vec<Rich>,
    cell: Option<Pen>,
    /// The pictures in its cells, which are shown after it.
    pictures: Vec<Picture>,
}

enum Frame {
    Paragraph(Box<Paragraph>),
    Table(Table),
}

struct List {
    style: Option<String>,
    /// An item has begun, and its first paragraph is still to come.
    fresh: bool,
    /// The number that item says it has.
    start: Option<u64>,
}

/// A frame that may hold a picture: its size, and what it says it shows.
#[derive(Default)]
struct Drawn {
    width: f32,
    height: f32,
    bytes: Option<Vec<u8>>,
    says: String,
}

fn marker_text(marker: &Marker) -> String {
    match marker {
        Marker::Bullet => "\u{2022}".into(),
        Marker::Number(number) => format!("{number}."),
        Marker::Label(label) => label.clone(),
        Marker::Task(_) => String::new(),
    }
}

/// The mark of a note as it stands in the text: small and raised when it
/// is a number, and between brackets when it is not.
fn raised(mark: &str) -> String {
    const SMALL: [char; 10] = [
        '\u{2070}', '\u{b9}', '\u{b2}', '\u{b3}', '\u{2074}', '\u{2075}', '\u{2076}', '\u{2077}',
        '\u{2078}', '\u{2079}',
    ];
    if mark.bytes().all(|digit| digit.is_ascii_digit()) {
        mark.bytes()
            .map(|digit| SMALL[usize::from(digit - b'0')])
            .collect()
    } else {
        format!("[{mark}]")
    }
}

struct Writer<'a, R: Read + Seek> {
    styles: &'a Styles,
    zip: Option<&'a mut ZipArchive<R>>,
    page: Page,
    /// The notes, which stand at the end of the page.
    notes: Vec<Block>,
    letters: usize,
    pictures: usize,
    stack: Vec<Frame>,
    lists: Vec<List>,
    /// The lists around a table, a text box or a note, until it ends: what
    /// is inside is not in them.
    held: Vec<Vec<List>>,
    /// Where each list has counted to, level by level.
    counts: HashMap<String, [Option<u64>; LEVELS]>,
    drawn: Vec<Drawn>,
    /// Where on the stack each open note began.
    floors: Vec<usize>,
    /// The mark of the note whose text comes next.
    cited: Option<String>,
}

impl<R: Read + Seek> Writer<'_, R> {
    fn put(&mut self, depth: u8, marker: Option<Marker>, part: Part) {
        let block = Block {
            depth,
            marker,
            quoted: false,
            part,
        };
        if self.floors.is_empty() {
            self.page.blocks.push(block);
        } else {
            self.notes.push(block);
        }
    }

    fn table(&mut self) -> Option<&mut Table> {
        match self.stack.last_mut() {
            Some(Frame::Table(table)) => Some(table),
            _ => None,
        }
    }

    /// The table a paragraph or a picture is inside, when it is in one.
    fn around(&mut self) -> Option<&mut Table> {
        let floor = self.floors.last().copied().unwrap_or(0);
        self.stack
            .iter_mut()
            .skip(floor)
            .rev()
            .find_map(|frame| match frame {
                Frame::Table(table) => Some(table),
                Frame::Paragraph(_) => None,
            })
    }

    /// Counts one more item of a list at a level, and gives what stands
    /// before it.
    fn next(&mut self, list: &str, level: usize, start: Option<u64>) -> Option<Marker> {
        let level = level.min(LEVELS - 1);
        let styles = self.styles;
        let levels = styles.lists.get(list);
        let at = |level: usize| levels.and_then(|levels| levels[level].as_ref());
        let first = |level: usize| at(level).map_or(1, |level| level.start);
        let counts = self.counts.entry(list.to_string()).or_default();
        for (above, count) in counts[..level].iter_mut().enumerate() {
            count.get_or_insert_with(|| first(above));
        }
        counts[level] = Some(match (start, counts[level]) {
            (Some(start), _) => start,
            (None, Some(count)) => count + 1,
            (None, None) => first(level),
        });
        for below in &mut counts[level + 1..] {
            *below = None;
        }
        // A list nobody describes has bullets.
        let Some(this) = at(level).filter(|level| !level.bullet) else {
            return Some(Marker::Bullet);
        };
        if this.format.is_empty() {
            return None;
        }
        let numbers: Vec<String> = ((level + 1).saturating_sub(this.shown.max(1))..=level)
            .filter_map(|place| {
                let format = match at(place) {
                    Some(above) if above.bullet || above.format.is_empty() => return None,
                    Some(above) => above.format.as_str(),
                    None => "1",
                };
                Some(written(counts[place].unwrap_or(1), format))
            })
            .collect();
        let label = format!("{}{}{}", this.prefix, numbers.join("."), this.suffix);
        let label = label.trim();
        Some(match label.strip_suffix('.').map(str::parse) {
            Some(Ok(count)) => Marker::Number(count),
            _ => Marker::Label(label.to_string()),
        })
    }

    fn open_paragraph(&mut self, heading: bool, attributes: &str) {
        let styles = self.styles;
        let style = attribute(attributes, "text:style-name")
            .map(|name| settled(&styles.paragraphs, &name, Settled::default()))
            .unwrap_or_default();
        let level = number::<usize>(attributes, "text:outline-level")
            .unwrap_or(1)
            .max(1);
        let noted = !self.floors.is_empty();
        let mut paragraph = Paragraph {
            heading: if heading {
                Some(level.min(6) as u8)
            } else {
                style.title.then_some(1)
            },
            depth: (self.lists.len().min(LEVELS - 1) + usize::from(noted)) as u8,
            ..Paragraph::default()
        };
        // A heading is bold as it is.
        let marks = match paragraph.heading {
            Some(_) => style.marks & !STRONG,
            None => style.marks,
        };
        paragraph.looks.push((marks, style.hidden));
        let numbered = |level: &Level| !level.bullet && !level.format.is_empty();
        if let Some(list) = self.lists.last_mut() {
            if std::mem::take(&mut list.fresh) {
                let start = list.start.take();
                let named = self.lists.iter().rev().find_map(|list| list.style.clone());
                let depth = self.lists.len() - 1;
                paragraph.marker = self.next(named.as_deref().unwrap_or(""), depth, start);
            }
        } else if noted {
            paragraph.marker = self.cited.take().map(Marker::Label);
        } else if heading
            && attribute(attributes, "text:is-list-header").as_deref() != Some("true")
            && styles
                .lists
                .get(OUTLINE)
                .and_then(|levels| levels.get(level - 1)?.as_ref())
                .is_some_and(numbered)
        {
            paragraph.marker = self.next(OUTLINE, level - 1, None);
        }
        self.stack.push(Frame::Paragraph(Box::new(paragraph)));
    }

    /// Text as it is written, with what is between its words as one space.
    fn write(&mut self, text: &str) {
        if let Some(Frame::Paragraph(paragraph)) = self.stack.last() {
            let written = paragraph.pen.text();
            let spaced = written.is_empty() || written.ends_with([' ', '\n']);
            self.write_whole(&collapsed(text, spaced));
        }
    }

    /// Text with every space of it kept.
    fn write_whole(&mut self, text: &str) {
        let Some(Frame::Paragraph(paragraph)) = self.stack.last_mut() else {
            return;
        };
        let (marks, hidden) = paragraph.looks.last().copied().unwrap_or_default();
        if !hidden {
            paragraph
                .pen
                .set(marks | if paragraph.links > 0 { LINK } else { 0 });
            paragraph.pen.push(text);
        }
    }

    /// Puts what the open paragraph has so far on the page.
    fn flush(&mut self, paragraph: &mut Paragraph) {
        let rich = paragraph.pen.take();
        if rich.text.trim().is_empty() {
            return;
        }
        let marker = paragraph.marker.take();
        self.letters += rich.text.len();
        if let Some(cell) = self.around().and_then(|table| table.cell.as_mut()) {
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
                self.put(0, None, Part::Heading(level, rich));
            }
            None => self.put(paragraph.depth, marker, Part::Paragraph(rich)),
        }
    }

    fn end_paragraph(&mut self) {
        if matches!(self.stack.last(), Some(Frame::Paragraph(_)))
            && let Some(Frame::Paragraph(mut paragraph)) = self.stack.pop()
        {
            self.flush(&mut paragraph);
        }
    }

    /// Takes the picture a frame points at, when it is one that is drawn
    /// here and the frame has none yet.
    fn image(&mut self, attributes: &str) {
        let Some(href) = attribute(attributes, "xlink:href") else {
            return;
        };
        let name = href.trim_start_matches("./");
        // A picture kept somewhere else is not fetched.
        if name.contains(':') || name.starts_with("../") || name.starts_with('/') {
            return;
        }
        let (Some(drawn), Some(zip)) = (self.drawn.last_mut(), self.zip.as_mut()) else {
            return;
        };
        if drawn.bytes.is_some() || self.pictures >= MOST_PICTURES {
            return;
        }
        // What stands in for a chart or a formula has no ending to its
        // name, and is a picture in some files and a drawing in others.
        let named = name
            .rsplit('/')
            .next()
            .is_some_and(|file| file.contains('.'));
        if named && !ooxml::decodable(name) {
            return;
        }
        if let Some((bytes, false)) = bytes_of(zip, name, MOST_PICTURE)
            && (named || pictured(&bytes))
        {
            drawn.bytes = Some(bytes);
        }
    }

    fn end_frame(&mut self) {
        let Some(Drawn {
            width,
            height,
            bytes: Some(bytes),
            says,
        }) = self.drawn.pop()
        else {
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
        let mut depth = 0;
        if matches!(self.stack.last(), Some(Frame::Paragraph(_)))
            && let Some(Frame::Paragraph(mut paragraph)) = self.stack.pop()
        {
            self.flush(&mut paragraph);
            depth = paragraph.depth;
            self.stack.push(Frame::Paragraph(paragraph));
        }
        self.put(depth, None, Part::Picture(picture));
    }

    fn end_table(&mut self) {
        if !matches!(self.stack.last(), Some(Frame::Table(_))) {
            return;
        }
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
            self.put(0, None, Part::Table(table.rows));
        }
        for picture in table.pictures {
            self.put(0, None, Part::Picture(picture));
        }
    }

    fn open(&mut self, name: &str, attributes: &str, closed: bool) {
        match name {
            "text:p" | "text:h" => {
                self.open_paragraph(name == "text:h", attributes);
                if closed {
                    self.end_paragraph();
                }
            }
            "text:span" if !closed => {
                let styles = self.styles;
                if let Some(Frame::Paragraph(paragraph)) = self.stack.last_mut() {
                    let (marks, hidden) = paragraph.looks.last().copied().unwrap_or_default();
                    let around = Settled {
                        marks,
                        hidden,
                        title: false,
                    };
                    let look = attribute(attributes, "text:style-name")
                        .map_or(around, |name| settled(&styles.texts, &name, around));
                    paragraph.looks.push((look.marks, look.hidden));
                }
            }
            "text:a" if !closed => {
                if let Some(Frame::Paragraph(paragraph)) = self.stack.last_mut() {
                    paragraph.links += 1;
                }
            }
            "text:s" => {
                let spaces = number::<usize>(attributes, "text:c").unwrap_or(1).min(200);
                self.write_whole(&" ".repeat(spaces));
            }
            "text:tab" => self.write_whole("    "),
            "text:line-break" => self.write_whole("\n"),
            "text:list" if !closed => {
                let style = owned(attributes, "text:style-name");
                let goes_on = attribute(attributes, "text:continue-numbering").as_deref()
                    == Some("true")
                    || attribute(attributes, "text:continue-list").is_some();
                if self.lists.is_empty() && !goes_on {
                    self.counts.remove(style.as_deref().unwrap_or(""));
                }
                self.lists.push(List {
                    style,
                    fresh: false,
                    start: None,
                });
            }
            "text:list-item" | "text:list-header" => {
                if let Some(list) = self.lists.last_mut() {
                    list.fresh = name == "text:list-item";
                    list.start = number(attributes, "text:start-value");
                }
            }
            "table:table" if !closed => {
                self.held.push(std::mem::take(&mut self.lists));
                self.stack.push(Frame::Table(Table::default()));
            }
            "table:table-row" => {
                if let Some(table) = self.table() {
                    if !table.row.is_empty() {
                        table.rows.push(std::mem::take(&mut table.row));
                    }
                    table.cell = None;
                }
            }
            "table:table-cell" | "table:covered-table-cell" => {
                let copies = number::<u32>(attributes, "table:number-columns-repeated")
                    .unwrap_or(1)
                    .clamp(1, MOST_REPEATED);
                if let Some(table) = self.table() {
                    if closed {
                        table.cell = None;
                        table.row.extend((0..copies).map(|_| Rich::default()));
                    } else {
                        table.cell = Some(Pen::default());
                    }
                }
            }
            "draw:frame" if !closed => self.drawn.push(Drawn {
                width: length(attributes, "svg:width"),
                height: length(attributes, "svg:height"),
                ..Drawn::default()
            }),
            "draw:image" => self.image(attributes),
            "draw:text-box" if !closed => self.held.push(std::mem::take(&mut self.lists)),
            "text:note" if !closed => {
                self.held.push(std::mem::take(&mut self.lists));
                self.floors.push(self.stack.len());
            }
            _ => {}
        }
    }

    fn close(&mut self, name: &str) {
        match name {
            "text:p" | "text:h" => self.end_paragraph(),
            "text:span" => {
                if let Some(Frame::Paragraph(paragraph)) = self.stack.last_mut()
                    && paragraph.looks.len() > 1
                {
                    paragraph.looks.pop();
                }
            }
            "text:a" => {
                if let Some(Frame::Paragraph(paragraph)) = self.stack.last_mut() {
                    paragraph.links = paragraph.links.saturating_sub(1);
                }
            }
            "text:list" => {
                self.lists.pop();
            }
            "text:list-item" | "text:list-header" => {
                if let Some(list) = self.lists.last_mut() {
                    list.fresh = false;
                }
            }
            "table:table-cell" | "table:covered-table-cell" => {
                if let Some(table) = self.table()
                    && let Some(mut cell) = table.cell.take()
                {
                    table.row.push(cell.take());
                }
            }
            "table:table-row" => {
                if let Some(table) = self.table() {
                    let row = std::mem::take(&mut table.row);
                    table.rows.push(row);
                }
            }
            "table:table" => {
                // A paragraph cut short would hide the table under it.
                while matches!(self.stack.last(), Some(Frame::Paragraph(_))) {
                    self.end_paragraph();
                }
                self.end_table();
                self.lists = self.held.pop().unwrap_or_default();
            }
            "draw:frame" => self.end_frame(),
            "draw:text-box" => self.lists = self.held.pop().unwrap_or_default(),
            "text:note" => {
                self.floors.pop();
                self.cited = None;
                self.lists = self.held.pop().unwrap_or_default();
            }
            _ => {}
        }
    }
}

fn document<R: Read + Seek>(
    xml: &str,
    styles: &Styles,
    zip: Option<&mut ZipArchive<R>>,
    stop: &AtomicBool,
) -> Option<Page> {
    let mut writer = Writer {
        styles,
        zip,
        page: Page::default(),
        notes: Vec::new(),
        letters: 0,
        pictures: 0,
        stack: Vec::new(),
        lists: Vec::new(),
        held: Vec::new(),
        counts: HashMap::new(),
        drawn: Vec::new(),
        floors: Vec::new(),
        cited: None,
    };
    let mut tokens = Tokens::new(xml);
    while let Some(token) = tokens.next() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        if writer.page.blocks.len() + writer.notes.len() >= crate::markdown::MOST_BLOCKS
            || writer.letters >= MOST_LETTERS
        {
            writer.page.cut = true;
            break;
        }
        match token {
            Token::Open {
                name,
                attributes,
                closed,
            } => match name {
                // What someone noted beside the text, what was deleted
                // with changes tracked, how a word is said aloud, the
                // forms, what an index is made from, and what a frame
                // holds that is no picture.
                "office:annotation"
                | "text:tracked-changes"
                | "office:forms"
                | "text:ruby-text"
                | "draw:object"
                | "draw:object-ole"
                | "draw:plugin"
                | "draw:applet"
                    if !closed =>
                {
                    tokens.skip_past(name)
                }
                name if !closed && name.starts_with("text:") && name.ends_with("-source") => {
                    tokens.skip_past(name)
                }
                "svg:title" | "svg:desc" if !closed => {
                    let says = decoded(tokens.until_close(name));
                    if let Some(drawn) = writer.drawn.last_mut()
                        && drawn.says.is_empty()
                    {
                        drawn.says = says.trim().to_string();
                    }
                }
                "office:binary-data" if !closed => {
                    let written = tokens.until_close(name);
                    if let Some(drawn) = writer.drawn.last_mut()
                        && drawn.bytes.is_none()
                        && writer.pictures < MOST_PICTURES
                        && written.len() as u64 <= MOST_PICTURE / 3 * 4
                    {
                        let bytes = from_base64(written);
                        drawn.bytes = pictured(&bytes).then_some(bytes);
                    }
                }
                "text:note-citation" if !closed => {
                    let mark = decoded(tokens.until_close(name)).trim().to_string();
                    if !mark.is_empty() {
                        // The mark stands in the text the note is about.
                        writer.write_whole(&raised(&mark));
                        writer.cited = Some(mark);
                    }
                }
                name => writer.open(name, attributes, closed),
            },
            Token::Close(name) => writer.close(name),
            Token::Text(text) => writer.write(&decoded(text)),
            Token::Raw(text) => writer.write(text),
        }
    }
    // A file cut short leaves its last paragraphs and tables open.
    while let Some(frame) = writer.stack.last() {
        match frame {
            Frame::Paragraph(_) => writer.end_paragraph(),
            Frame::Table(_) => writer.end_table(),
        }
    }
    let mut page = writer.page;
    if !writer.notes.is_empty() {
        page.push(0, None, Part::Rule);
        page.blocks.append(&mut writer.notes);
    }
    Some(page)
}

// A spreadsheet.

/// The hour a length of time such as "PT12H30M00S" stands for.
fn clock(written: &str) -> Option<String> {
    let (hours, rest) = written.strip_prefix("PT")?.split_once('H')?;
    let (minutes, rest) = rest.split_once('M')?;
    let seconds = rest.strip_suffix('S')?.parse::<f64>().ok()?.round() as u64;
    let (hours, minutes) = (hours.parse::<u64>().ok()?, minutes.parse::<u64>().ok()?);
    Some(if seconds == 0 {
        format!("{hours:02}:{minutes:02}")
    } else {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    })
}

/// What a cell holds, for one that does not say how it shows it.
fn held(kind: &str, attributes: &str) -> String {
    let value = |name: &str| owned(attributes, name).unwrap_or_default();
    let figure = || number::<f64>(attributes, "office:value");
    match kind {
        "float" => figure().map(ooxml::tidy).unwrap_or_default(),
        "percentage" => figure()
            .map(|share| format!("{}%", ooxml::tidy((share * 1e4).round() / 100.)))
            .unwrap_or_default(),
        "currency" => {
            let amount = figure().map(ooxml::tidy).unwrap_or_default();
            format!("{amount} {}", value("office:currency"))
                .trim()
                .to_string()
        }
        "date" => value("office:date-value").replace('T', " "),
        "time" => {
            let written = value("office:time-value");
            clock(&written).unwrap_or(written)
        }
        "boolean" => match value("office:boolean-value").as_str() {
            "true" => "TRUE".into(),
            "false" => "FALSE".into(),
            _ => String::new(),
        },
        "string" => value("office:string-value"),
        _ => String::new(),
    }
}

/// The sheet that is being read.
struct Open<'a> {
    cells: Cells,
    /// The numbers of the next row and of the next column.
    row: u32,
    column: u32,
    /// How many times the open row stands for itself, whether it is
    /// hidden, and its cells so far.
    repeated: u32,
    hidden: bool,
    kept: Vec<(u32, Cell)>,
    said: bool,
    cell: Option<Stands<'a>>,
    text: String,
    lines: usize,
    taking: bool,
}

/// The open cell of a sheet.
struct Stands<'a> {
    /// How many times it stands for itself.
    copies: u32,
    /// How many columns and rows it takes.
    wide: u32,
    tall: u32,
    /// Whether it is under a merged one.
    covered: bool,
    kind: String,
    attributes: &'a str,
}

impl Open<'_> {
    fn say(&mut self, piece: &str) {
        if self.taking {
            let spaced = self.text.is_empty() || self.text.ends_with([' ', '\n']);
            self.text.push_str(&collapsed(piece, spaced));
        }
    }

    fn end_cell(&mut self) {
        let Some(Stands {
            copies,
            wide,
            tall,
            covered,
            kind,
            attributes,
        }) = self.cell.take()
        else {
            return;
        };
        self.taking = false;
        let mut text = std::mem::take(&mut self.text).trim().to_string();
        if text.is_empty() {
            text = held(&kind, attributes);
        }
        let first = self.column;
        self.column = first.saturating_add(copies);
        if covered || self.hidden {
            return;
        }
        let full = self.cells.rows.len() >= MOST_ROWS;
        if (wide > 1 || tall > 1) && !full && self.cells.merged.len() < MOST_MERGED {
            self.cells.merged.push([
                first,
                self.row,
                first.saturating_add(wide - 1),
                self.row.saturating_add(tall - 1),
            ]);
        }
        if text.is_empty() {
            return;
        }
        self.said = true;
        self.cells.last.0 = self.cells.last.0.max(self.column - 1);
        if full {
            return;
        }
        let cell = Cell {
            text,
            figure: matches!(
                kind.as_str(),
                "float" | "percentage" | "currency" | "date" | "time" | "boolean"
            ),
            ..Cell::default()
        };
        for copy in 0..copies.min(MOST_REPEATED) {
            if self.kept.len() < MOST_ROW_CELLS {
                self.kept.push((first + copy, cell.clone()));
            }
        }
    }

    fn end_row(&mut self) {
        self.end_cell();
        let first = self.row;
        self.row = first.saturating_add(self.repeated);
        let kept = std::mem::take(&mut self.kept);
        if !std::mem::take(&mut self.said) || self.hidden {
            return;
        }
        self.cells.last.1 = self.row - 1;
        let room = MOST_ROWS.saturating_sub(self.cells.rows.len()) as u32;
        for copy in 0..self.repeated.min(room) {
            self.cells.rows.push((first + copy, kept.clone()));
        }
    }
}

fn spreadsheet(xml: &str, styles: &Styles, stop: &AtomicBool) -> Option<Page> {
    let mut sheets = Vec::new();
    let mut more = 0;
    let mut open: Option<Open> = None;
    let mut tokens = Tokens::new(xml);
    while let Some(token) = tokens.next() {
        match token {
            Token::Open {
                name,
                attributes,
                closed,
            } => match name {
                "table:table" if !closed => {
                    let away = attribute(attributes, "table:style-name")
                        .is_some_and(|style| styles.away.contains(&*style));
                    if open.is_some() || away || sheets.len() >= MOST_SHEETS {
                        more += usize::from(open.is_none() && !away);
                        tokens.skip_past(name);
                        continue;
                    }
                    open = Some(Open {
                        cells: Cells {
                            name: owned(attributes, "table:name").unwrap_or_default(),
                            rows: Vec::new(),
                            merged: Vec::new(),
                            hidden: Vec::new(),
                            last: (0, 0),
                        },
                        row: 1,
                        column: 1,
                        repeated: 1,
                        hidden: false,
                        kept: Vec::new(),
                        said: false,
                        cell: None,
                        text: String::new(),
                        lines: 0,
                        taking: false,
                    });
                }
                // What a cell held before a change, what another file
                // said when it was last asked, and what is drawn over the
                // cells.
                "table:tracked-changes"
                | "table:dde-links"
                | "table:shapes"
                | "office:annotation"
                | "office:forms"
                    if !closed =>
                {
                    tokens.skip_past(name)
                }
                name if !closed && name.starts_with("draw:") => tokens.skip_past(name),
                _ => {
                    let Some(sheet) = &mut open else {
                        continue;
                    };
                    let away = || {
                        matches!(
                            attribute(attributes, "table:visibility").as_deref(),
                            Some("collapse" | "filter")
                        )
                    };
                    let times = |name: &str| number::<u32>(attributes, name).unwrap_or(1).max(1);
                    match name {
                        "table:table-column" => {
                            let last = sheet
                                .column
                                .saturating_add(times("table:number-columns-repeated") - 1);
                            if away() {
                                sheet.cells.hidden.push((sheet.column, last));
                            }
                            sheet.column = last.saturating_add(1);
                        }
                        "table:table-row" => {
                            if stop.load(Ordering::Relaxed) {
                                return None;
                            }
                            sheet.column = 1;
                            sheet.repeated = times("table:number-rows-repeated");
                            sheet.hidden = away();
                            if closed {
                                sheet.end_row();
                            } else if sheet.cells.rows.len() >= MOST_ROWS {
                                // Past the rows that are shown, all that
                                // is asked of a row is whether it says
                                // something: a long sheet is gone through
                                // without reading its cells.
                                let inside = tokens.until_close(name);
                                sheet.said = inside.contains("office:value-type=")
                                    || inside.contains("<text:p>");
                                sheet.end_row();
                            }
                        }
                        "table:table-cell" | "table:covered-table-cell" => {
                            sheet.end_cell();
                            let kind = attribute(attributes, "office:value-type")
                                .or(attribute(attributes, "calcext:value-type"))
                                .unwrap_or_default()
                                .into_owned();
                            sheet.cell = Some(Stands {
                                copies: times("table:number-columns-repeated"),
                                wide: times("table:number-columns-spanned"),
                                tall: times("table:number-rows-spanned"),
                                covered: name == "table:covered-table-cell",
                                kind,
                                attributes,
                            });
                            sheet.lines = 0;
                            if closed {
                                sheet.end_cell();
                            }
                        }
                        "text:p" if sheet.cell.is_some() => {
                            if sheet.lines > 0 {
                                sheet.text.push('\n');
                            }
                            sheet.lines += 1;
                            sheet.taking = !closed;
                        }
                        "text:s" if sheet.taking => {
                            let spaces = number::<usize>(attributes, "text:c").unwrap_or(1);
                            sheet.text.push_str(&" ".repeat(spaces.min(200)));
                        }
                        "text:tab" if sheet.taking => sheet.text.push(' '),
                        "text:line-break" if sheet.taking => sheet.text.push('\n'),
                        _ => {}
                    }
                }
            },
            Token::Close(name) => {
                let Some(sheet) = &mut open else {
                    continue;
                };
                match name {
                    "text:p" => sheet.taking = false,
                    "table:table-cell" | "table:covered-table-cell" => sheet.end_cell(),
                    "table:table-row" => sheet.end_row(),
                    "table:table" => sheets.extend(open.take().map(|sheet| sheet.cells)),
                    _ => {}
                }
            }
            Token::Text(piece) => {
                if let Some(sheet) = &mut open {
                    sheet.say(&decoded(piece));
                }
            }
            Token::Raw(piece) => {
                if let Some(sheet) = &mut open {
                    sheet.say(piece);
                }
            }
        }
    }
    // A file cut short leaves its last sheet open.
    if let Some(mut sheet) = open {
        sheet.end_row();
        sheets.push(sheet.cells);
    }
    if sheets.is_empty() {
        return None;
    }
    let mut page = Page::default();
    for cells in sheets {
        let (grid, cut) = ooxml::grid(cells);
        page.cut |= cut;
        page.push(0, None, Part::Sheet(grid));
    }
    ooxml::left_out(&mut page, more);
    Some(page)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use super::*;

    fn read_parts(parts: &[(&str, &[u8])]) -> Result<Option<Page>, Locked> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in parts {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        package(
            ZipArchive::new(zip.finish().unwrap()).unwrap(),
            &AtomicBool::new(false),
        )
    }

    /// The page of a text document with these styles of its own and this
    /// body.
    fn text(styles: &str, body: &str) -> Page {
        let content = format!(
            "<office:document-content><office:automatic-styles>{styles}</office:automatic-styles>\
             <office:body><office:text>{body}</office:text></office:body>\
             </office:document-content>"
        );
        read_parts(&[("content.xml", content.as_bytes())])
            .unwrap()
            .unwrap()
    }

    fn sheets(styles: &str, body: &str) -> Page {
        let content = format!(
            "<office:document-content><office:automatic-styles>{styles}</office:automatic-styles>\
             <office:body><office:spreadsheet>{body}</office:spreadsheet></office:body>\
             </office:document-content>"
        );
        read_parts(&[("content.xml", content.as_bytes())])
            .unwrap()
            .unwrap()
    }

    fn paragraph(block: &Block) -> (u8, Option<Marker>, &str) {
        match &block.part {
            Part::Paragraph(rich) => (block.depth, block.marker.clone(), rich.text.as_str()),
            other => panic!("{other:?}"),
        }
    }

    fn grid(block: &Block) -> &crate::markdown::Sheet {
        match &block.part {
            Part::Sheet(sheet) => sheet,
            other => panic!("{other:?}"),
        }
    }

    /// What the cells of a grid say, row by row.
    fn said(grid: &crate::markdown::Sheet) -> Vec<(u32, Vec<&str>)> {
        grid.rows
            .iter()
            .map(|(number, cells)| (*number, cells.iter().map(|cell| &*cell.text).collect()))
            .collect()
    }

    #[test]
    fn a_style_takes_what_the_ones_before_it_say() {
        // The styles with a name are in a part of their own, whose own
        // "P1" is for a header and is not the one of the body.
        let named = r#"<office:document-styles><office:styles>
            <style:style style:name="Standard" style:family="paragraph"/>
            <style:style style:name="Heading" style:family="paragraph"
                style:parent-style-name="Standard"><style:text-properties
                fo:font-weight="bold" fo:font-style="italic"/></style:style>
            <style:style style:name="Heading_20_2" style:display-name="Heading 2"
                style:family="paragraph" style:parent-style-name="Heading"/>
            <style:style style:name="Title" style:family="paragraph"/>
            <style:style style:name="Loud" style:family="paragraph"><style:text-properties
                fo:font-weight="700" style:text-underline-style="solid"/></style:style>
            <style:style style:name="Strong" style:family="text"><style:text-properties
                fo:font-weight="bold"/></style:style>
            <style:style style:name="Loud" style:family="text"><style:text-properties
                style:text-line-through-type="single"/></style:style>
            </office:styles><office:automatic-styles>
            <style:style style:name="P1" style:family="paragraph"><style:text-properties
                fo:font-weight="bold"/></style:style>
            </office:automatic-styles></office:document-styles>"#;
        let content = r#"<office:document-content><office:automatic-styles>
            <style:style style:name="P1" style:family="paragraph"
                style:parent-style-name="Standard"/>
            <style:style style:name="P2" style:family="paragraph"
                style:parent-style-name="Heading_20_2"/>
            <style:style style:name="P3" style:family="paragraph"
                style:parent-style-name="Loud"><style:text-properties
                fo:font-weight="normal"/></style:style>
            <style:style style:name="P4" style:family="paragraph"
                style:parent-style-name="Title"/>
            <style:style style:name="T1" style:family="text"
                style:parent-style-name="Strong"><style:text-properties
                fo:font-style="italic"/></style:style>
            <style:style style:name="T2" style:family="text"><style:text-properties
                fo:font-weight="normal" text:display="none"/></style:style>
            </office:automatic-styles><office:body><office:text>
            <text:h text:style-name="P2" text:outline-level="2">Second <text:span
                text:style-name="Loud">level</text:span></text:h>
            <text:p text:style-name="P4">The title</text:p>
            <text:p text:style-name="P1">Plain, <text:span text:style-name="T1">both
                <text:span text:style-name="Loud">struck</text:span></text:span> and
                <text:a xlink:href="https://example.com/">a link</text:a>.</text:p>
            <text:p text:style-name="P3">Lined<text:span text:style-name="T2"> unseen</text:span
                ><text:span text:style-name="Strong"> bold</text:span></text:p>
            </office:text></office:body></office:document-content>"#;
        let page = read_parts(&[
            ("content.xml", content.as_bytes()),
            ("styles.xml", named.as_bytes()),
        ])
        .unwrap()
        .unwrap();
        let [
            Part::Heading(2, second),
            Part::Heading(1, title),
            Part::Paragraph(plain),
            Part::Paragraph(lined),
        ] = [
            &page.blocks[0].part,
            &page.blocks[1].part,
            &page.blocks[2].part,
            &page.blocks[3].part,
        ]
        else {
            panic!("{page:?}");
        };
        // A heading is bold as it is, and keeps what else its style says.
        assert_eq!(second.text, "Second level");
        assert_eq!(second.marks, [(0..7, EMPHASIS), (7..12, EMPHASIS | STRUCK)]);
        assert_eq!((title.text.as_str(), title.marks.len()), ("The title", 0));
        assert_eq!(plain.text, "Plain, both struck and a link.");
        assert_eq!(
            plain.marks,
            [
                (7..12, STRONG | EMPHASIS),
                (12..18, STRONG | EMPHASIS | STRUCK),
                (23..29, LINK)
            ]
        );
        assert_eq!(lined.text, "Lined bold");
        assert_eq!(
            lined.marks,
            [(0..5, UNDERLINED), (5..10, UNDERLINED | STRONG)]
        );
    }

    #[test]
    fn spaces_tabs_and_breaks_are_what_the_file_says_they_are() {
        let page = text(
            "",
            "<text:p>\n  one\n  two <text:span> three</text:span><text:s text:c=\"3\"/>four\
             <text:tab/>five<text:line-break/>  six &amp; seven</text:p>\n<text:p/>\n\
             <text:p>  <text:s/> </text:p>",
        );
        assert_eq!(page.blocks.len(), 1);
        assert_eq!(
            paragraph(&page.blocks[0]).2,
            "one two three   four    five\nsix & seven"
        );
    }

    #[test]
    fn lists_count_at_each_level_the_way_they_are_told() {
        let styles = r#"<text:list-style style:name="L1">
            <text:list-level-style-number text:level="1" style:num-format="1"
                style:num-suffix="."/>
            <text:list-level-style-number text:level="2" style:num-format="a"
                style:num-suffix=")" text:start-value="3"/>
            <text:list-level-style-number text:level="3" style:num-format="i"
                text:display-levels="3"/>
            </text:list-style>
            <text:list-style style:name="L2">
            <text:list-level-style-bullet text:level="1" text:bullet-char="&#8226;"/>
            <text:list-level-style-number text:level="2" style:num-format="I"
                style:num-prefix="(" style:num-suffix=")"/>
            <text:list-level-style-number text:level="3" style:num-format=""/>
            </text:list-style>"#;
        let body = r#"<text:list text:style-name="L1">
            <text:list-header><text:p>Before</text:p></text:list-header>
            <text:list-item><text:p>one</text:p><text:p>still one</text:p>
                <text:list><text:list-item><text:p>inner</text:p>
                    <text:list><text:list-item><text:p>deep</text:p></text:list-item></text:list>
                </text:list-item><text:list-item><text:p>next</text:p></text:list-item></text:list>
            </text:list-item>
            <text:list-item><text:p/></text:list-item>
            <text:list-item><text:list><text:list-item><text:p>under no item</text:p>
                </text:list-item></text:list></text:list-item>
            <text:list-item><text:p>three</text:p></text:list-item></text:list>
            <text:p>Between</text:p>
            <text:list text:style-name="L1" text:continue-numbering="true">
            <text:list-item><text:p>goes on</text:p></text:list-item>
            <text:list-item text:start-value="9"><text:p>jumps</text:p></text:list-item></text:list>
            <text:list text:style-name="L1"><text:list-item><text:p>again</text:p></text:list-item>
            </text:list>
            <text:list text:style-name="L2"><text:list-item><text:p>dot</text:p>
                <text:list><text:list-item><text:p>roman</text:p>
                    <text:list><text:list-item><text:p>bare</text:p></text:list-item></text:list>
                </text:list-item></text:list></text:list-item></text:list>
            <text:list><text:list-item><text:p>nobody said how</text:p></text:list-item>
            </text:list>"#;
        let page = text(styles, body);
        let read: Vec<_> = page.blocks.iter().map(paragraph).collect();
        let label = |label: &str| Some(Marker::Label(label.into()));
        assert_eq!(
            read,
            vec![
                (1, None, "Before"),
                (1, Some(Marker::Number(1)), "one"),
                (1, None, "still one"),
                (2, label("c)"), "inner"),
                (3, label("1.c.i"), "deep"),
                (2, label("d)"), "next"),
                (2, label("c)"), "under no item"),
                (1, Some(Marker::Number(3)), "three"),
                (0, None, "Between"),
                (1, Some(Marker::Number(4)), "goes on"),
                (1, Some(Marker::Number(9)), "jumps"),
                (1, Some(Marker::Number(1)), "again"),
                (1, Some(Marker::Bullet), "dot"),
                (2, label("(I)"), "roman"),
                (3, None, "bare"),
                (1, Some(Marker::Bullet), "nobody said how"),
            ]
        );
    }

    #[test]
    fn headings_are_numbered_when_the_outline_says_so() {
        let named = r#"<office:document-styles><office:styles><text:outline-style
            style:name="Outline"><text:outline-level-style text:level="1"
            style:num-format="1"/><text:outline-level-style text:level="2"
            style:num-format="1" text:display-levels="2"/><text:outline-level-style
            text:level="3" style:num-format=""/></text:outline-style></office:styles>
            </office:document-styles>"#;
        let content = r#"<office:document-content><office:body><office:text>
            <text:h text:outline-level="1">One</text:h>
            <text:h text:outline-level="2">Inner</text:h>
            <text:h text:outline-level="3">Bare</text:h>
            <text:h text:outline-level="1" text:is-list-header="true">Apart</text:h>
            <text:h text:outline-level="1">Two</text:h>
            </office:text></office:body></office:document-content>"#;
        let page = read_parts(&[
            ("styles.xml", named.as_bytes()),
            ("content.xml", content.as_bytes()),
        ])
        .unwrap()
        .unwrap();
        let read: Vec<_> = page
            .blocks
            .iter()
            .map(|block| match &block.part {
                Part::Heading(level, rich) => (*level, rich.text.as_str()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            read,
            vec![
                (1, "1 One"),
                (2, "1.1 Inner"),
                (3, "Bare"),
                (1, "Apart"),
                (1, "2 Two")
            ]
        );
    }

    #[test]
    fn tables_and_pictures_stand_where_they_are() {
        let body = r#"<text:p>Before <draw:frame svg:width="2.54cm" svg:height="0.5in">
            <draw:image xlink:href="Pictures/drawing.svm"/>
            <draw:image xlink:href="Pictures/one.png"/>
            <draw:image xlink:href="Pictures/two.png"/>
            <svg:title>A &amp; B</svg:title><svg:desc>longer</svg:desc></draw:frame> after</text:p>
            <table:table><table:table-column table:number-columns-repeated="3"/>
            <table:table-header-rows><table:table-row>
                <table:table-cell table:number-columns-spanned="2"><text:p>Wide</text:p>
                </table:table-cell><table:covered-table-cell/>
                <table:table-cell><text:p>C</text:p></table:table-cell>
            </table:table-row></table:table-header-rows>
            <table:table-row>
                <table:table-cell table:number-rows-spanned="2"><text:p>Tall</text:p>
                    <text:p><text:span>second</text:span></text:p></table:table-cell>
                <table:table-cell><table:table table:is-sub-table="true"><table:table-row>
                    <table:table-cell><text:p>in</text:p></table:table-cell>
                    <table:table-cell><text:p>ner</text:p></table:table-cell>
                    </table:table-row></table:table></table:table-cell>
                <table:table-cell><text:p><draw:frame><draw:image
                    xlink:href="./Pictures/two.png"/></draw:frame>pictured</text:p>
                </table:table-cell></table:table-row>
            <table:table-row><table:covered-table-cell/>
                <table:table-cell table:number-columns-repeated="2"/></table:table-row>
            <table:table-row><table:covered-table-cell/><table:table-cell><text:list>
                <text:list-item><text:p>item</text:p></text:list-item></text:list>
                </table:table-cell><table:table-cell/></table:table-row>
            </table:table>
            <text:p><draw:frame><draw:image xlink:href="https://example.com/far.png"/>
                </draw:frame><draw:frame><draw:image xlink:href="../beside.png"/></draw:frame>
                <draw:frame><draw:object xlink:href="./Object 1"/><draw:image
                xlink:href="./ObjectReplacements/Object 1"/></draw:frame>End</text:p>"#;
        let content = format!(
            "<office:document-content><office:body><office:text>{body}</office:text>\
             </office:body></office:document-content>"
        );
        let page = read_parts(&[
            ("content.xml", content.as_bytes()),
            ("Pictures/one.png", b"one"),
            ("Pictures/two.png", b"two"),
            ("Pictures/drawing.svm", b"VCLMTF"),
            ("ObjectReplacements/Object 1", b"\x89PNG chart"),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(paragraph(&page.blocks[0]).2, "Before");
        let Part::Picture(picture) = &page.blocks[1].part else {
            panic!("{page:?}");
        };
        assert_eq!(picture.source, Source::Bytes(Arc::from(&b"one"[..])));
        assert_eq!((picture.width, picture.height), (96., 48.));
        assert_eq!(picture.says, "A & B");
        assert_eq!(paragraph(&page.blocks[2]).2, "after");
        let Part::Table(rows) = &page.blocks[3].part else {
            panic!("{page:?}");
        };
        let texts: Vec<Vec<&str>> = rows
            .iter()
            .map(|row| row.iter().map(|cell| cell.text.as_str()).collect())
            .collect();
        assert_eq!(
            texts,
            vec![
                vec!["Wide", "", "C"],
                vec!["Tall\nsecond", "in\nner", "pictured"],
                vec!["", "\u{2022} item", ""]
            ]
        );
        // The picture of a cell comes after its table, and what stands in
        // for a chart is a picture when its bytes are one.
        let pictures: Vec<&[u8]> = page.blocks[4..]
            .iter()
            .filter_map(|block| match &block.part {
                Part::Picture(Picture {
                    source: Source::Bytes(bytes),
                    ..
                }) => Some(&bytes[..]),
                _ => None,
            })
            .collect();
        assert_eq!(pictures, [&b"two"[..], &b"\x89PNG chart"[..]]);
        assert_eq!(paragraph(page.blocks.last().unwrap()).2, "End");
        assert_eq!(page.blocks.len(), 7);
    }

    #[test]
    fn notes_stand_at_the_end_and_what_is_not_the_text_is_left_out() {
        let body = r#"<text:tracked-changes><text:changed-region><text:deletion>
            <text:p>deleted</text:p></text:deletion></text:changed-region></text:tracked-changes>
            <text:table-of-content><text:table-of-content-source><text:index-title-template>
            Template</text:index-title-template></text:table-of-content-source>
            <text:index-body><text:p>Contents</text:p></text:index-body></text:table-of-content>
            <text:p>Said<text:note text:note-class="footnote"><text:note-citation>12
            </text:note-citation><text:note-body><text:p>The <text:span>note</text:span>.</text:p>
            <text:p>More of it.</text:p></text:note-body></text:note> and<office:annotation>
            <dc:creator>Someone</dc:creator><text:p>a comment</text:p></office:annotation> done
            <text:note text:note-class="endnote"><text:note-citation>iv</text:note-citation>
            <text:note-body><text:p>The last.</text:p></text:note-body></text:note></text:p>
            <text:p>After.</text:p>"#;
        let page = text("", body);
        assert_eq!(paragraph(&page.blocks[0]).2, "Contents");
        assert_eq!(
            paragraph(&page.blocks[1]).2,
            "Said\u{b9}\u{b2} and done [iv]"
        );
        assert_eq!(paragraph(&page.blocks[2]).2, "After.");
        assert_eq!(page.blocks[3].part, Part::Rule);
        let notes: Vec<_> = page.blocks[4..].iter().map(paragraph).collect();
        let label = |label: &str| Some(Marker::Label(label.into()));
        assert_eq!(
            notes,
            vec![
                (1, label("12"), "The note."),
                (1, None, "More of it."),
                (1, label("iv"), "The last.")
            ]
        );
    }

    #[test]
    fn a_sheet_is_a_grid_of_what_its_cells_show() {
        let styles = r#"<style:style style:name="ta1" style:family="table">
            <style:table-properties table:display="true"/></style:style>
            <style:style style:name="ta2" style:family="table">
            <style:table-properties table:display="false"/></style:style>"#;
        // A million rows and a thousand columns that say nothing end the
        // sheet, as they do in a file LibreOffice writes.
        let body = r#"<table:table table:name="Hidden" table:style-name="ta2">
            <table:table-row><table:table-cell><text:p>unseen</text:p></table:table-cell>
            </table:table-row></table:table>
            <table:table table:name="Sums &amp; such" table:style-name="ta1">
            <table:table-column/><table:table-column table:visibility="collapse"/>
            <table:table-column table:number-columns-repeated="1022"/>
            <table:table-row table:number-rows-repeated="2"><table:table-cell
                table:number-columns-repeated="1024"/></table:table-row>
            <table:table-row>
                <table:table-cell table:number-columns-spanned="3" table:number-rows-spanned="3"
                    office:value-type="string"><text:p>Title</text:p><text:p>of
                    <text:span>two</text:span> lines</text:p></table:table-cell>
                <table:covered-table-cell table:number-columns-repeated="2"/>
                <table:table-cell office:value-type="float" office:value="1234.5">
                    <text:p>1.234,50 €</text:p></table:table-cell>
                <table:table-cell office:value-type="date" office:date-value="2024-03-05">
                    <office:annotation><text:p>a comment</text:p></office:annotation>
                    <text:p>5 mar 24</text:p></table:table-cell>
                <table:table-cell table:number-columns-repeated="1019"/></table:table-row>
            <table:table-row table:visibility="collapse"><table:table-cell><text:p>away</text:p>
                </table:table-cell></table:table-row>
            <table:table-row><table:covered-table-cell table:number-columns-repeated="3"/>
                <table:table-cell office:value-type="percentage" office:value="0.125"/>
                <table:table-cell office:value-type="time" office:time-value="PT07H05M00S"/>
                <table:table-cell office:value-type="boolean" office:boolean-value="true"/>
                <table:table-cell office:value-type="date"
                    office:date-value="2024-03-05T10:30:00"/>
                <table:table-cell office:value-type="currency" office:value="3"
                    office:currency="EUR"/></table:table-row>
            <table:table-row table:number-rows-repeated="2"><table:table-cell
                office:value-type="float" office:value="7" table:number-columns-repeated="2">
                <text:p>7</text:p></table:table-cell><table:table-cell
                table:number-columns-repeated="1022"/></table:table-row>
            <table:table-row table:number-rows-repeated="1048569"><table:table-cell
                table:number-columns-repeated="1024"/></table:table-row>
            </table:table>
            <table:table table:name="Bare"><table:table-row table:number-rows-repeated="1048576">
            <table:table-cell table:number-columns-repeated="1024"/></table:table-row>
            </table:table>"#;
        let page = sheets(styles, body);
        assert_eq!(page.blocks.len(), 2);
        assert!(!page.cut);
        let sums = grid(&page.blocks[0]);
        assert_eq!(
            (sums.name.as_str(), sums.note.as_str()),
            ("Sums & such", "")
        );
        assert_eq!(sums.columns, ["A", "C", "D", "E", "F", "G", "H"]);
        assert_eq!(
            said(sums),
            vec![
                (
                    3,
                    vec![
                        "Title\nof two lines",
                        "",
                        "1.234,50 €",
                        "5 mar 24",
                        "",
                        "",
                        ""
                    ]
                ),
                (
                    5,
                    vec![
                        "",
                        "",
                        "12.5%",
                        "07:05",
                        "TRUE",
                        "2024-03-05 10:30:00",
                        "3 EUR"
                    ]
                ),
                (6, vec!["7", "", "", "", "", "", ""]),
                (7, vec!["7", "", "", "", "", "", ""]),
            ]
        );
        let title = &sums.rows[0].1[0];
        assert_eq!(
            (title.span, title.open_below, title.figure),
            (1, true, false)
        );
        assert!(sums.rows[0].1[1].covered && sums.rows[1].1[1].covered);
        assert!(!sums.rows[1].1[0].open_below && sums.rows[1].1[0].text.is_empty());
        assert!(sums.rows[0].1[2].figure && sums.rows[0].1[3].figure);
        let bare = grid(&page.blocks[1]);
        assert_eq!(bare.note, "This sheet is empty.");
        assert!(bare.rows.is_empty());
    }

    #[test]
    fn a_long_sheet_shows_its_start_and_says_how_far_it_goes() {
        let mut body = String::from("<table:table table:name=\"Long\">");
        for row in 1..=MOST_ROWS + 40 {
            body.push_str(&format!(
                "<table:table-row><table:table-cell office:value-type=\"float\" \
                 office:value=\"{row}\"><text:p>{row}</text:p></table:table-cell>\
                 <table:table-cell table:number-columns-repeated=\"30\" \
                 office:value-type=\"string\"><text:p>x</text:p></table:table-cell>\
                 </table:table-row>"
            ));
        }
        body.push_str(
            "<table:table-row table:number-rows-repeated=\"5\"><table:table-cell/>\
             </table:table-row><table:table-row table:number-rows-repeated=\"3\">\
             <table:table-cell office:value-type=\"string\"><text:p>same</text:p>\
             </table:table-cell></table:table-row>\
             <table:table-row table:number-rows-repeated=\"1000000\"><table:table-cell/>\
             </table:table-row></table:table>",
        );
        for sheet in 0..MOST_SHEETS + 2 {
            body.push_str(&format!(
                "<table:table table:name=\"S{sheet}\"><table:table-row><table:table-cell>\
                 <text:p>1</text:p></table:table-cell></table:table-row></table:table>"
            ));
        }
        let page = sheets("", &body);
        assert!(page.cut);
        assert_eq!(page.blocks.len(), MOST_SHEETS + 1);
        let long = grid(&page.blocks[0]);
        assert_eq!((long.rows.len(), long.columns.len()), (MOST_ROWS, 20));
        assert_eq!(
            long.note,
            format!("The sheet goes on to row {} and column AE.", MOST_ROWS + 48)
        );
        assert_eq!(
            paragraph(page.blocks.last().unwrap()).2,
            "3 more sheets are not shown."
        );
    }

    #[test]
    fn a_file_with_a_password_says_so_and_a_broken_one_gives_what_it_has() {
        let manifest = r#"<manifest:manifest><manifest:file-entry manifest:full-path="content.xml">
            <manifest:encryption-data manifest:checksum="x"/></manifest:file-entry>
            </manifest:manifest>"#;
        let locked = read_parts(&[
            ("META-INF/manifest.xml", manifest.as_bytes()),
            ("content.xml", b"\x01\x02\x03"),
        ]);
        assert_eq!(locked, Err(Locked));
        assert_eq!(read_parts(&[("mimetype", b"x")]), Ok(None));
        let cut = "<office:document-content><office:body><office:text><text:list>\
                   <text:list-item><text:p>An item</text:p></text:list-item><text:list-item>\
                   <text:p>cut in the mid";
        let page = read_parts(&[("content.xml", cut.as_bytes())])
            .unwrap()
            .unwrap();
        assert_eq!(
            page.blocks.iter().map(paragraph).collect::<Vec<_>>(),
            vec![
                (1, Some(Marker::Bullet), "An item"),
                (1, Some(Marker::Bullet), "cut in the mid")
            ]
        );
    }

    #[test]
    fn a_flat_file_carries_its_styles_and_its_pictures() {
        let flat = r#"<?xml version="1.0"?><office:document><office:styles>
            <style:style style:name="Strong" style:family="text"><style:text-properties
                fo:font-weight="bold"/></style:style></office:styles>
            <office:automatic-styles><style:style style:name="T1" style:family="text"
                style:parent-style-name="Strong"/></office:automatic-styles>
            <office:master-styles><style:master-page><style:header><text:p>A header</text:p>
                </style:header></style:master-page></office:master-styles>
            <office:body><office:text><text:p>Flat <text:span text:style-name="T1">bold</text:span>
                <draw:frame svg:width="10mm"><draw:image><office:binary-data>
                iVBORw0K
                Ggo=</office:binary-data></draw:image></draw:frame></text:p>
            </office:text></office:body></office:document>"#;
        let page = flat_file(flat, false, &AtomicBool::new(false)).unwrap();
        let Part::Paragraph(rich) = &page.blocks[0].part else {
            panic!("{page:?}");
        };
        assert_eq!(
            (rich.text.as_str(), &rich.marks[..]),
            ("Flat bold", &[(5..9, STRONG)][..])
        );
        let Part::Picture(picture) = &page.blocks[1].part else {
            panic!("{page:?}");
        };
        assert_eq!(
            picture.source,
            Source::Bytes(Arc::from(&b"\x89PNG\r\n\x1a\n"[..]))
        );
        assert!((picture.width - 37.795).abs() < 0.01 && picture.height == 0.);
        assert_eq!(page.blocks.len(), 2);
    }
}
