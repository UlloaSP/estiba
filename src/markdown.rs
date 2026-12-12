//! A Markdown file as the blocks of a page: headings, paragraphs, the items
//! of lists, code, tables and rules, each with the text and what is bold,
//! slanted, code or a link in it. Without GPUI.

use std::ops::Range;

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

pub const STRONG: u8 = 1;
pub const EMPHASIS: u8 = 1 << 1;
pub const CODE: u8 = 1 << 2;
pub const LINK: u8 = 1 << 3;
pub const STRUCK: u8 = 1 << 4;
const KINDS: usize = 5;

/// The most blocks a page is made of. A longer file shows its start.
pub const MOST_BLOCKS: usize = 1500;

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
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Marker {
    Bullet,
    Number(u64),
    Task(bool),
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
    rich: Rich,
    /// How many marks of each kind are open, and where the part that carries
    /// the ones open now began.
    open: [u8; KINDS],
    since: usize,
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

    /// Ends the part that carries the marks open until now.
    fn turn(&mut self, change: impl FnOnce(&mut [u8; KINDS])) {
        let marks = self.marks();
        let end = self.rich.text.len();
        if marks != 0 && end > self.since {
            self.rich.marks.push((self.since..end, marks));
        }
        change(&mut self.open);
        self.since = end;
    }

    fn mark(&mut self, kind: u8, opens: bool) {
        let slot = kind.trailing_zeros() as usize;
        self.turn(|open| {
            open[slot] = if opens {
                open[slot] + 1
            } else {
                open[slot].saturating_sub(1)
            }
        });
    }

    fn take(&mut self) -> Rich {
        self.turn(|_| {});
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
            None => self.rich.text.push_str(text),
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
                (block.depth, block.marker, rich.text.as_str())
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
    fn a_long_file_is_cut() {
        let text = "line\n\n".repeat(MOST_BLOCKS + 10);
        let (read, cut) = blocks(&text);
        assert!(cut);
        assert_eq!(read.len(), MOST_BLOCKS);
    }
}
