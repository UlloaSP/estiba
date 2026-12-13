//! The blocks a page is made of: headings, paragraphs, the items of lists,
//! code, tables, pictures and rules, each with the text and what is bold,
//! slanted, code or a link in it. And a Markdown file as such a page. The
//! other documents that show as a page (`ooxml`, `html`) are read into the
//! same blocks. Without GPUI but for the picture of a page, which is kept
//! here as the window draws it once it is decoded.

use std::{ops::Range, path::PathBuf, sync::Arc};

use gpui::RenderImage;
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

pub const STRONG: u8 = 1;
pub const EMPHASIS: u8 = 1 << 1;
pub const CODE: u8 = 1 << 2;
pub const LINK: u8 = 1 << 3;
pub const STRUCK: u8 = 1 << 4;
pub const UNDERLINED: u8 = 1 << 5;
const KINDS: usize = 6;

/// The most blocks a page is made of. A longer file shows its start.
pub const MOST_BLOCKS: usize = 1500;
/// The most pictures a page shows. The rest are left out.
pub const MOST_PICTURES: usize = 40;

/// A stretch of text, and the parts of it that are marked. The parts are in
/// order and do not overlap: where two marks meet, one part carries both.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rich {
    pub text: String,
    pub marks: Vec<(Range<usize>, u8)>,
}

impl Rich {
    pub fn plain(text: String) -> Self {
        Rich {
            text,
            marks: Vec::new(),
        }
    }

    /// The same with words before it.
    pub fn after(mut self, before: &str) -> Self {
        self.text.insert_str(0, before);
        for (range, _) in &mut self.marks {
            *range = range.start + before.len()..range.end + before.len();
        }
        self
    }
}

/// Writes a stretch of text a piece at a time, each piece with its marks.
#[derive(Default)]
pub struct Pen {
    rich: Rich,
    marks: u8,
    /// Where the part that carries the marks in force began.
    since: usize,
}

impl Pen {
    /// What is written from now on carries these marks.
    pub fn set(&mut self, marks: u8) {
        if marks != self.marks {
            self.turn();
            self.marks = marks;
        }
    }

    fn turn(&mut self) {
        let end = self.rich.text.len();
        if self.marks != 0 && end > self.since {
            self.rich.marks.push((self.since..end, self.marks));
        }
        self.since = end;
    }

    pub fn push(&mut self, text: &str) {
        self.rich.text.push_str(text);
    }

    pub fn text(&self) -> &str {
        &self.rich.text
    }

    /// Another stretch after what is written, with the marks it has.
    pub fn append(&mut self, rich: &Rich) {
        self.turn();
        let start = self.rich.text.len();
        self.rich.text.push_str(&rich.text);
        self.rich.marks.extend(
            rich.marks
                .iter()
                .map(|(range, marks)| (range.start + start..range.end + start, *marks)),
        );
        self.since = self.rich.text.len();
    }

    /// What was written, without the space at its end.
    pub fn take(&mut self) -> Rich {
        self.turn();
        self.since = 0;
        let mut rich = std::mem::take(&mut self.rich);
        let trimmed = rich.text.trim_end().len();
        rich.text.truncate(trimmed);
        rich.marks.retain_mut(|(range, _)| {
            range.end = range.end.min(trimmed);
            range.start < range.end
        });
        rich
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Marker {
    Bullet,
    Number(u64),
    /// A number written another way: "b.", "iv)", "2.1".
    Label(String),
    Task(bool),
}

/// A number as letters, the way a list counts with them: a, b, … z, aa, ab.
pub fn in_letters(mut number: u64) -> String {
    let mut letters = Vec::new();
    while number > 0 {
        number -= 1;
        letters.push(b'a' + (number % 26) as u8);
        number /= 26;
    }
    letters.reverse();
    String::from_utf8(letters).unwrap_or_default()
}

/// A number in Roman numerals, small. Past what they reach, in digits.
pub fn in_roman(mut number: u64) -> String {
    if number == 0 || number >= 4000 {
        return number.to_string();
    }
    const STEPS: [(u64, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut text = String::new();
    for (value, letters) in STEPS {
        while number >= value {
            text.push_str(letters);
            number -= value;
        }
    }
    text
}

/// Where the pixels of a picture are.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A picture file as the document carries it.
    Bytes(Arc<[u8]>),
    /// A picture file beside the document.
    File(PathBuf),
    /// Decoded, as the window draws it.
    Drawn(Arc<RenderImage>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub source: Source,
    /// The width and height the document gives it, zero where it gives
    /// none. Once decoded, the ones it is drawn at where there is room.
    pub width: f32,
    pub height: f32,
    /// What the document says the picture shows.
    pub says: String,
}

/// One cell of a sheet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    pub text: String,
    /// A number, a date or the like, which stands at the right of its
    /// column.
    pub figure: bool,
    /// How many columns at its right it takes as well, where cells are
    /// merged.
    pub span: u8,
    /// It is under the merged cell at its left, and is not drawn.
    pub covered: bool,
    /// It is one with the cell under it: no line stands between the two.
    pub open_below: bool,
}

/// The cells of a spreadsheet as a grid, under the name of the sheet. They
/// are one part, so that the name stands over the grid wherever the page
/// puts it.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub name: String,
    /// What is said under the name: how far the sheet goes on past what is
    /// shown, or that it is empty. Empty when all of it is there.
    pub note: String,
    /// The letters of the columns on show.
    pub columns: Vec<String>,
    /// The number of each row, and its cells.
    pub rows: Vec<(u32, Vec<Cell>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// The level, from one.
    Heading(u8, Rich),
    Paragraph(Rich),
    Code(String),
    Rule,
    /// Rows of cells. The first row is the head.
    Table(Vec<Vec<Rich>>),
    Picture(Picture),
    Sheet(Sheet),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// How many lists the block is inside.
    pub depth: u8,
    /// What stands before the block that starts an item of a list.
    pub marker: Option<Marker>,
    pub quoted: bool,
    pub part: Part,
}

#[derive(Default)]
struct Reader {
    blocks: Vec<Block>,
    /// The number the next item of each open list gets. `None` for bullets.
    lists: Vec<Option<u64>>,
    marker: Option<Marker>,
    quotes: u32,
    pen: Pen,
    /// How many marks of each kind are open.
    open: [u8; KINDS],
    heading: Option<u8>,
    code: Option<String>,
    table: Option<Vec<Vec<Rich>>>,
    row: Vec<Rich>,
    skipped: u32,
}

impl Reader {
    fn marks(&self) -> u8 {
        (0..KINDS).fold(0, |marks, kind| {
            marks | (u8::from(self.open[kind] > 0) << kind)
        })
    }

    fn mark(&mut self, kind: u8, opens: bool) {
        let slot = kind.trailing_zeros() as usize;
        self.open[slot] = if opens {
            self.open[slot] + 1
        } else {
            self.open[slot].saturating_sub(1)
        };
        self.pen.set(self.marks());
    }

    fn take(&mut self) -> Rich {
        self.pen.take()
    }

    fn block(&mut self, part: Part) {
        self.blocks.push(Block {
            depth: self.lists.len().min(usize::from(u8::MAX)) as u8,
            marker: self.marker.take(),
            quoted: self.quotes > 0,
            part,
        });
    }

    /// The text gathered so far becomes a paragraph. The text of a short
    /// item comes without one of its own.
    fn paragraph(&mut self) {
        let rich = self.take();
        if !rich.text.is_empty() {
            self.block(Part::Paragraph(rich));
        }
    }

    fn text(&mut self, text: &str) {
        match &mut self.code {
            Some(code) => code.push_str(text),
            None => self.pen.push(text),
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Heading { level, .. } => {
                self.paragraph();
                self.heading = Some(match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                });
            }
            Tag::BlockQuote(_) => {
                self.paragraph();
                self.quotes += 1;
            }
            Tag::CodeBlock(_) => {
                self.paragraph();
                self.code = Some(String::new());
            }
            Tag::List(first) => {
                self.paragraph();
                self.lists.push(first);
            }
            Tag::Item => {
                self.paragraph();
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        Marker::Number(*number - 1)
                    }
                    _ => Marker::Bullet,
                });
            }
            Tag::Table(_) => {
                self.paragraph();
                self.table = Some(Vec::new());
            }
            Tag::TableHead | Tag::TableRow => self.row = Vec::new(),
            Tag::Emphasis => self.mark(EMPHASIS, true),
            Tag::Strong => self.mark(STRONG, true),
            Tag::Strikethrough => self.mark(STRUCK, true),
            Tag::Link { .. } => self.mark(LINK, true),
            Tag::MetadataBlock(_) | Tag::HtmlBlock => self.skipped += 1,
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Item => self.paragraph(),
            TagEnd::Heading(_) => {
                let rich = self.take();
                let level = self.heading.take().unwrap_or(1);
                self.block(Part::Heading(level, rich));
            }
            TagEnd::BlockQuote(_) => {
                self.paragraph();
                self.quotes = self.quotes.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                let code = self.code.take().unwrap_or_default();
                self.block(Part::Code(code.trim_end().replace('\t', "    ")));
            }
            TagEnd::List(_) => {
                self.paragraph();
                self.lists.pop();
                // An item with nothing in it leaves its marker behind.
                self.marker = None;
            }
            TagEnd::TableCell => {
                let cell = self.take();
                self.row.push(cell);
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                let row = std::mem::take(&mut self.row);
                if let Some(table) = &mut self.table {
                    table.push(row);
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.block(Part::Table(table));
                }
            }
            TagEnd::Emphasis => self.mark(EMPHASIS, false),
            TagEnd::Strong => self.mark(STRONG, false),
            TagEnd::Strikethrough => self.mark(STRUCK, false),
            TagEnd::Link => self.mark(LINK, false),
            TagEnd::MetadataBlock(_) | TagEnd::HtmlBlock => {
                self.skipped = self.skipped.saturating_sub(1);
            }
            _ => {}
        }
    }
}

/// The blocks of a Markdown text, and whether there were more than a page
/// holds.
pub fn blocks(text: &str) -> (Vec<Block>, bool) {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut reader = Reader::default();
    for event in Parser::new_ext(text, options) {
        if reader.blocks.len() >= MOST_BLOCKS {
            return (reader.blocks, true);
        }
        match event {
            Event::Start(tag) => reader.start(tag),
            Event::End(tag) => reader.end(tag),
            // What a page of the web would do with its own marks is left out:
            // a picture in the middle, a line break, a key.
            Event::Html(_) | Event::InlineHtml(_) => {}
            _ if reader.skipped > 0 => {}
            Event::Text(text) | Event::InlineMath(text) | Event::DisplayMath(text) => {
                reader.text(&text);
            }
            Event::Code(code) => {
                reader.mark(CODE, true);
                reader.text(&code);
                reader.mark(CODE, false);
            }
            Event::FootnoteReference(name) => {
                reader.text("[");
                reader.text(&name);
                reader.text("]");
            }
            Event::SoftBreak => reader.text(" "),
            Event::HardBreak => reader.text("\n"),
            Event::Rule => {
                reader.paragraph();
                reader.block(Part::Rule);
            }
            Event::TaskListMarker(done) => reader.marker = Some(Marker::Task(done)),
        }
    }
    reader.paragraph();
    (reader.blocks, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(text: &str) -> Vec<Part> {
        blocks(text).0.into_iter().map(|block| block.part).collect()
    }

    #[test]
    fn headings_and_paragraphs_keep_their_marks() {
        let read = parts("# Title\n\nSome **bold and *both*** here,\nand `code`.\n");
        assert_eq!(read[0], Part::Heading(1, Rich::plain("Title".into())));
        let Part::Paragraph(rich) = &read[1] else {
            panic!("{read:?}");
        };
        assert_eq!(rich.text, "Some bold and both here, and code.");
        assert_eq!(
            rich.marks,
            vec![(5..14, STRONG), (14..18, STRONG | EMPHASIS), (29..33, CODE)]
        );
    }

    #[test]
    fn a_link_shows_its_words_and_a_picture_its_caption() {
        let read = parts("See [the **site**](https://example.com) and ![a cat](cat.png).");
        let Part::Paragraph(rich) = &read[0] else {
            panic!("{read:?}");
        };
        assert_eq!(rich.text, "See the site and a cat.");
        assert_eq!(rich.marks, vec![(4..8, LINK), (8..12, LINK | STRONG)]);
    }

    #[test]
    fn lists_keep_their_depth_and_their_numbers() {
        let (read, cut) =
            blocks("- one\n- two\n  1. first\n  2. second\n\n     more\n- [x] done\n\ntext\n");
        assert!(!cut);
        let seen: Vec<_> = read
            .iter()
            .map(|block| {
                let Part::Paragraph(rich) = &block.part else {
                    panic!("{block:?}");
                };
                (block.depth, block.marker.clone(), rich.text.as_str())
            })
            .collect();
        assert_eq!(
            seen,
            vec![
                (1, Some(Marker::Bullet), "one"),
                (1, Some(Marker::Bullet), "two"),
                (2, Some(Marker::Number(1)), "first"),
                (2, Some(Marker::Number(2)), "second"),
                (2, None, "more"),
                (1, Some(Marker::Task(true)), "done"),
                (0, None, "text"),
            ]
        );
    }

    #[test]
    fn code_tables_quotes_and_rules_come_through() {
        let (read, _) = blocks(
            "---\ntitle: hidden\n---\n\n```rust\nfn main() {\n\tprintln!();\n}\n```\n\n> quoted\n\n\
             ***\n\n| a | b |\n|---|---|\n| 1 | **2** |\n\n<p align=\"center\">gone</p>\n",
        );
        assert_eq!(
            read[0].part,
            Part::Code("fn main() {\n    println!();\n}".into())
        );
        assert!(read[1].quoted && !read[0].quoted);
        assert_eq!(read[2].part, Part::Rule);
        let Part::Table(rows) = &read[3].part else {
            panic!("{read:?}");
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][1].text, "b");
        assert_eq!(rows[1][1].marks, vec![(0..1, STRONG)]);
        assert_eq!(read.len(), 4);
    }

    #[test]
    fn numbers_are_written_as_letters_and_as_roman_numerals() {
        let letters: Vec<_> = [1, 2, 26, 27, 28, 703].map(in_letters).into();
        assert_eq!(letters, ["a", "b", "z", "aa", "ab", "aaa"]);
        let roman: Vec<_> = [1, 4, 9, 14, 40, 1994, 4000].map(in_roman).into();
        assert_eq!(roman, ["i", "iv", "ix", "xiv", "xl", "mcmxciv", "4000"]);
    }

    #[test]
    fn a_pen_keeps_the_marks_of_each_piece() {
        let mut pen = Pen::default();
        pen.push("plain ");
        pen.set(STRONG);
        pen.push("bold");
        pen.set(STRONG | UNDERLINED);
        pen.push(" both ");
        let mut whole = Pen::default();
        whole.push("x");
        whole.append(&pen.take());
        whole.push("\n");
        let rich = whole.take().after("1. ");
        assert_eq!(rich.text, "1. xplain bold both");
        assert_eq!(
            rich.marks,
            vec![(10..14, STRONG), (14..19, STRONG | UNDERLINED)]
        );
    }

    #[test]
    fn a_long_file_is_cut() {
        let text = "line\n\n".repeat(MOST_BLOCKS + 10);
        let (read, cut) = blocks(&text);
        assert!(cut);
        assert_eq!(read.len(), MOST_BLOCKS);
    }
}
