//! An OpenDocument text (odt, its template ott, and the flat kind fodt that
//! is one XML file) as the blocks of a page: the headings, lists, tables,
//! pictures and notes of a document. Without GPUI. A spreadsheet is a zip
//! of the same make, which `ods` reads into sheets.
//!
//! Such a file is a zip with its body in `content.xml` and the styles that
//! have a name in `styles.xml`. Both are read with `markup`, which asks
//! nothing of them. What is bold or slanted is not said in the text but by
//! a style, which may take it from the style it comes from, so each one is
//! followed up to its first. Fonts, colours, columns and positions are left
//! out, as they are for a Word document.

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

use zip::ZipArchive;

use crate::{
    markdown::{
        Block, EMPHASIS, LINK, MOST_PICTURES, Marker, Part, Pen, Picture, Rich, STRONG, STRUCK,
        Source, UNDERLINED, in_letters, in_roman,
    },
    markup::{Token, Tokens, attribute, decoded, text_of},
    ooxml::{self, Page},
};

/// The most of one XML part that is read. A longer one gives its start.
const MOST_XML: u64 = 48 << 20;
/// A picture file larger than this is left out.
const MOST_PICTURE: u64 = 16 << 20;
/// The most text taken from a document. A longer one shows its start.
const MOST_LETTERS: usize = 400_000;
/// The most rows of one table of a document.
const MOST_TABLE_ROWS: usize = 200;
/// The most copies made of a cell that says it stands for many.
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
        Some("odt" | "ott") => false,
        Some("fodt") => true,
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
    let text = xml.find("<office:text")?;
    let mut page = document(&xml[text..], styles, zip, stop)?;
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
    lists: HashMap<String, Levels>,
}

impl Styles {
    fn keep(&mut self, family: &str, name: String, look: Look) {
        match family {
            "paragraph" => {
                self.paragraphs.insert(name, look);
            }
            "text" => {
                self.texts.insert(name, look);
            }
            _ => {}
        }
    }

    /// Takes the styles of a part. `named` leaves out the ones a part makes
    /// up for itself: those of `styles.xml` are for its headers and
    /// footers, and bear the names the body gives its own.
    fn read(&mut self, xml: &str, named: bool) {
        // The family and the name of the open style, and what it says.
        let mut open: Option<(String, String, Look)> = None;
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
                            self.keep(&family, style, look);
                        } else {
                            open = Some((family, style, look));
                        }
                    }
                    "style:text-properties" => {
                        if let Some((_, _, look)) = &mut open {
                            look.read(attributes);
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
                    if let Some((family, name, look)) = open.take() {
                        self.keep(&family, name, look);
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

    fn paragraph(block: &Block) -> (u8, Option<Marker>, &str) {
        match &block.part {
            Part::Paragraph(rich) => (block.depth, block.marker.clone(), rich.text.as_str()),
            other => panic!("{other:?}"),
        }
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
