//! An HTML file as the blocks of a page: its headings, paragraphs, lists,
//! quotes, code, tables, rules and pictures. Without GPUI.
//!
//! Nothing is fetched and nothing is run. A picture shows when it is in the
//! file itself or is a file beside it, and one on the network leaves the
//! words that describe it. Scripts, styles, the head, comments and what is
//! marked as hidden are left out. A real page is seldom well formed, so tags
//! that are never closed, or closed twice, are taken as a browser would.

use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use crate::{
    markdown::{
        Block, CODE, EMPHASIS, LINK, Marker, Part, Pen, Picture, Rich, STRONG, STRUCK, Source,
        UNDERLINED, in_letters, in_roman,
    },
    markup::{Token, Tokens, attribute, decoded},
};

/// A picture written into the page that is larger than this is left out.
const MOST_PICTURE: usize = 16 << 20;
const MOST_TABLE_ROWS: usize = 200;
/// A picture no larger than this on a side is a sign in a line of text, and
/// would break the line in two.
const SIGN: f32 = 24.;

/// Tags that hold nothing and are never closed.
const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
/// Tags whose insides are not markup.
const RAW: [&str; 8] = [
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes",
];
/// Tags whose insides have no place on a page that is only read.
const UNSEEN: [&str; 13] = [
    "head", "template", "svg", "math", "select", "datalist", "object", "audio", "video", "canvas",
    "noscript", "button", "map",
];
/// Tags that start on a line of their own and end the paragraph before.
const BLOCKS: [&str; 42] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "caption",
    "center",
    "dd",
    "details",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "td",
    "th",
    "tr",
    "ul",
    "dialog",
];
const KINDS: usize = 6;

struct Element {
    name: String,
    /// The marks its text carries.
    marks: u8,
    unseen: bool,
}

struct List {
    /// How its items are counted: `1`, `a`, `A`, `i` or `I`. `None` for
    /// bullets.
    counted: Option<char>,
    next: u64,
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<Rich>>,
    row: Vec<Rich>,
    in_cell: bool,
    /// It lays the page out and holds no figures: what is in its cells
    /// comes one block after another.
    layout: bool,
    /// The pictures in its cells, which are shown after it.
    pictures: Vec<Picture>,
}

struct Reader<'a> {
    folder: Option<&'a Path>,
    blocks: Vec<Block>,
    stack: Vec<Element>,
    /// How many of the open elements are left out with all inside them.
    unseen: u32,
    pen: Pen,
    /// How many open elements put each mark on.
    marks: [u8; KINDS],
    lists: Vec<List>,
    marker: Option<Marker>,
    /// How far in the items of a list of terms stand.
    indent: u8,
    quotes: u32,
    heading: Option<u8>,
    code: Option<String>,
    tables: Vec<Table>,
    pictures: usize,
    most_pictures: usize,
}

fn marks_of(name: &str, attributes: &str) -> u8 {
    match name {
        "b" | "strong" | "dt" | "th" => STRONG,
        "i" | "em" | "cite" | "dfn" | "var" => EMPHASIS,
        "u" | "ins" => UNDERLINED,
        "s" | "strike" | "del" => STRUCK,
        "code" | "kbd" | "samp" | "tt" => CODE,
        "a" if attribute(attributes, "href").is_some() => LINK,
        _ => 0,
    }
}

fn hidden(attributes: &str) -> bool {
    if attributes.is_empty() {
        return false;
    }
    attribute(attributes, "hidden").is_some()
        || attribute(attributes, "style").is_some_and(|style| {
            let style: String = style
                .chars()
                .filter(|letter| !letter.is_whitespace())
                .collect::<String>()
                .to_ascii_lowercase();
            style.contains("display:none") || style.contains("visibility:hidden")
        })
}

/// The number an attribute gives in pixels. A share of the width is none.
fn length(attributes: &str, name: &str) -> f32 {
    attribute(attributes, name)
        .and_then(|value| {
            let value = value.trim();
            value
                .strip_suffix("px")
                .unwrap_or(value)
                .parse::<f32>()
                .ok()
        })
        .filter(|length| length.is_finite() && *length > 0.)
        .unwrap_or(0.)
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let (mut held, mut bits) = (0u32, 0);
    for letter in text.bytes() {
        let six = match letter {
            b'A'..=b'Z' => letter - b'A',
            b'a'..=b'z' => letter - b'a' + 26,
            b'0'..=b'9' => letter - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        held = (held << 6 | u32::from(six)) & 0xffff;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((held >> bits) as u8);
        }
    }
    Some(bytes)
}

/// A text with its `%20` and the like read.
fn unescaped(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let code = match (first, after) {
            (b'%', [high, low, ..]) => std::str::from_utf8(&[*high, *low])
                .ok()
                .and_then(|digits| u8::from_str_radix(digits, 16).ok()),
            _ => None,
        };
        match code {
            Some(code) => {
                bytes.push(code);
                rest = &after[2..];
            }
            None => {
                bytes.push(*first);
                rest = after;
            }
        }
    }
    bytes
}

fn decodable(extension: &str) -> bool {
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "jpe" | "gif" | "bmp" | "tif" | "tiff" | "webp" | "ico"
    )
}

/// Where the pixels of a picture are, when they are in the page itself or
/// in a file beside it. Anything with an address is left where it is: a
/// site, another drive, another machine.
fn source(src: &str, folder: Option<&Path>) -> Option<Source> {
    let src = src.trim();
    if src
        .get(..5)
        .is_some_and(|start| start.eq_ignore_ascii_case("data:"))
    {
        let (kind, written) = src[5..].split_once(',')?;
        let kind = kind.to_ascii_lowercase();
        if !kind.starts_with("image/") || kind.starts_with("image/svg") {
            return None;
        }
        let bytes = if kind.ends_with(";base64") {
            base64(written)?
        } else {
            unescaped(written)
        };
        return (!bytes.is_empty() && bytes.len() <= MOST_PICTURE)
            .then(|| Source::Bytes(Arc::from(bytes)));
    }
    let folder = folder?;
    let end = src.find(['?', '#']).unwrap_or(src.len());
    let written = String::from_utf8(unescaped(&src[..end])).ok()?;
    let written = written.replace('\\', "/");
    if written.is_empty() || written.starts_with('/') || written.contains(':') {
        return None;
    }
    let mut path = PathBuf::new();
    for step in written.split('/') {
        match step {
            "" | "." => {}
            ".." => path.push(".."),
            step => path.push(step),
        }
    }
    // What the steps came to is still a path from the folder, and nothing
    // Windows reads another way.
    if !path
        .components()
        .all(|step| matches!(step, Component::Normal(_) | Component::ParentDir))
        || !path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(decodable)
    {
        return None;
    }
    Some(Source::File(folder.join(path)))
}

impl Reader<'_> {
    fn in_cell(&self) -> bool {
        self.tables
            .last()
            .is_some_and(|table| table.in_cell && !table.layout)
    }

    fn mark_set(&self) -> u8 {
        (0..KINDS).fold(0, |marks, kind| {
            marks | (u8::from(self.marks[kind] > 0) << kind)
        })
    }

    fn count_marks(&mut self, marks: u8, opens: bool) {
        for kind in (0..KINDS).filter(|kind| marks & (1 << kind) != 0) {
            self.marks[kind] = if opens {
                self.marks[kind].saturating_add(1)
            } else {
                self.marks[kind].saturating_sub(1)
            };
        }
    }

    fn block(&mut self, part: Part) {
        let marker = self.marker.take();
        let depth = (self.lists.len() + usize::from(self.indent))
            .max(usize::from(marker.is_some()))
            .min(usize::from(u8::MAX)) as u8;
        self.blocks.push(Block {
            depth,
            marker,
            quoted: self.quotes > 0,
            part,
        });
    }

    /// A line ends where it is: in code, in the cell of a table, or in the
    /// text of a paragraph.
    fn line_break(&mut self) {
        if let Some(code) = &mut self.code {
            code.push('\n');
        } else if !self.pen.text().is_empty() {
            self.pen.push("\n");
        }
    }

    /// The text gathered so far becomes a paragraph or a heading. In the
    /// cell of a table it stays in the cell, on a line of its own.
    fn paragraph(&mut self) {
        if let Some(code) = &mut self.code {
            if !code.is_empty() && !code.ends_with('\n') {
                code.push('\n');
            }
            return;
        }
        if self.in_cell() {
            if !self.pen.text().is_empty() && !self.pen.text().ends_with('\n') {
                self.pen.push("\n");
            }
            return;
        }
        let rich = self.pen.take();
        if rich.text.is_empty() {
            return;
        }
        self.block(match self.heading {
            Some(level) => Part::Heading(level, rich),
            None => Part::Paragraph(rich),
        });
    }

    fn text(&mut self, text: &str) {
        if self.unseen > 0 {
            return;
        }
        if let Some(code) = &mut self.code {
            code.push_str(text);
            return;
        }
        // Spaces and line ends of any number come to one space, and to none
        // at the start of a line.
        let mut spaced = self.pen.text().is_empty() || self.pen.text().ends_with([' ', '\n']);
        let mut written = String::with_capacity(text.len());
        for letter in text.chars() {
            if matches!(letter, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
                if !spaced {
                    written.push(' ');
                    spaced = true;
                }
            } else {
                written.push(letter);
                spaced = false;
            }
        }
        if !written.is_empty() {
            self.pen.set(self.mark_set());
            self.pen.push(&written);
        }
    }

    /// The table that is open turns out to lay the page out: what its cells
    /// hold so far goes on the page as it is.
    fn unfold(&mut self) {
        let Some(table) = self.tables.last_mut() else {
            return;
        };
        table.layout = true;
        table.in_cell = false;
        let rows = std::mem::take(&mut table.rows);
        let row = std::mem::take(&mut table.row);
        let pictures = std::mem::take(&mut table.pictures);
        for cell in rows.into_iter().flatten().chain(row) {
            if !cell.text.is_empty() {
                self.block(Part::Paragraph(cell));
            }
        }
        for picture in pictures {
            self.block(Part::Picture(picture));
        }
        self.paragraph();
    }

    fn end_cell(&mut self) {
        if !self.in_cell() {
            self.paragraph();
            return;
        }
        let cell = self.pen.take();
        if let Some(table) = self.tables.last_mut() {
            table.row.push(cell);
            table.in_cell = false;
        }
    }

    fn end_row(&mut self) {
        self.end_cell();
        if let Some(table) = self.tables.last_mut() {
            let row = std::mem::take(&mut table.row);
            if row.iter().any(|cell| !cell.text.is_empty()) {
                table.rows.push(row);
            }
        }
    }

    fn end_table(&mut self) {
        self.end_row();
        let Some(mut table) = self.tables.pop() else {
            return;
        };
        // One cell to a row is a box around some text, not a table.
        if table.rows.iter().all(|row| row.len() < 2) {
            for cell in table.rows.into_iter().flatten() {
                self.block(Part::Paragraph(cell));
            }
        } else {
            table.rows.truncate(MOST_TABLE_ROWS);
            self.block(Part::Table(table.rows));
        }
        for picture in table.pictures {
            self.block(Part::Picture(picture));
        }
    }

    fn picture(&mut self, attributes: &str) {
        let (width, height) = (length(attributes, "width"), length(attributes, "height"));
        if (width > 0. && width <= SIGN) || (height > 0. && height <= SIGN) {
            return;
        }
        let says = attribute(attributes, "alt")
            .map(|says| says.trim().to_string())
            .unwrap_or_default();
        let found = (self.pictures < self.most_pictures)
            .then(|| attribute(attributes, "src"))
            .flatten()
            .and_then(|src| source(&src, self.folder));
        let Some(source) = found else {
            self.text(&says);
            return;
        };
        self.pictures += 1;
        let picture = Picture {
            source,
            width,
            height,
            says,
        };
        if self.in_cell() {
            if let Some(table) = self.tables.last_mut() {
                table.pictures.push(picture);
            }
            return;
        }
        self.paragraph();
        self.block(Part::Picture(picture));
    }

    /// What opening a tag does to the page.
    fn enter(&mut self, name: &str, attributes: &str) {
        // A table with a heading, a quote or another table in a cell lays
        // the page out. One with figures has words in its cells, and at the
        // most a paragraph or a short list.
        const NOT_IN_FIGURES: [&str; 18] = [
            "h1",
            "h2",
            "h3",
            "h4",
            "h5",
            "h6",
            "table",
            "blockquote",
            "pre",
            "hr",
            "nav",
            "article",
            "section",
            "header",
            "footer",
            "main",
            "aside",
            "form",
        ];
        if self.in_cell() && NOT_IN_FIGURES.contains(&name) {
            self.unfold();
        }
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.paragraph();
                self.heading = name[1..].parse().ok();
            }
            "ul" | "menu" | "dir" | "ol" => {
                self.paragraph();
                let counted = (name == "ol").then(|| {
                    attribute(attributes, "type")
                        .and_then(|kind| kind.chars().next())
                        .filter(|kind| matches!(kind, 'a' | 'A' | 'i' | 'I'))
                        .unwrap_or('1')
                });
                let next = attribute(attributes, "start")
                    .and_then(|start| start.trim().parse().ok())
                    .unwrap_or(1);
                self.lists.push(List { counted, next });
            }
            "li" => {
                self.paragraph();
                let asked =
                    attribute(attributes, "value").and_then(|value| value.trim().parse().ok());
                self.marker = Some(match self.lists.last_mut() {
                    Some(List {
                        counted: Some(kind),
                        next,
                    }) => {
                        let number = asked.unwrap_or(*next);
                        *next = number + 1;
                        match kind {
                            'a' => Marker::Label(format!("{}.", in_letters(number))),
                            'A' => Marker::Label(format!("{}.", in_letters(number).to_uppercase())),
                            'i' => Marker::Label(format!("{}.", in_roman(number))),
                            'I' => Marker::Label(format!("{}.", in_roman(number).to_uppercase())),
                            _ => Marker::Number(number),
                        }
                    }
                    _ => Marker::Bullet,
                });
            }
            "dd" => {
                self.paragraph();
                self.indent = self.indent.saturating_add(1);
            }
            "blockquote" => {
                self.paragraph();
                self.quotes += 1;
            }
            "pre" => {
                self.paragraph();
                self.code = Some(String::new());
            }
            "hr" => {
                self.paragraph();
                if self.code.is_none() {
                    self.block(Part::Rule);
                }
            }
            "br" => self.line_break(),
            "img" => self.picture(attributes),
            "q" => self.text("\u{201c}"),
            "table" => {
                self.paragraph();
                self.tables.push(Table {
                    layout: attribute(attributes, "role").as_deref() == Some("presentation"),
                    ..Table::default()
                });
            }
            "tr" => self.end_row(),
            "td" | "th" => {
                self.end_cell();
                if let Some(table) = self.tables.last_mut() {
                    table.in_cell = true;
                }
            }
            name if BLOCKS.contains(&name) => self.paragraph(),
            _ => {}
        }
    }

    /// What closing a tag does to the page.
    fn leave(&mut self, name: &str) {
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.paragraph();
                self.heading = None;
            }
            "ul" | "menu" | "dir" | "ol" => {
                self.paragraph();
                self.lists.pop();
                // An item with nothing in it leaves its marker behind.
                self.marker = None;
            }
            "dd" => {
                self.paragraph();
                self.indent = self.indent.saturating_sub(1);
            }
            "blockquote" => {
                self.paragraph();
                self.quotes = self.quotes.saturating_sub(1);
            }
            "pre" => {
                if let Some(code) = self.code.take() {
                    let code = code.replace("\r\n", "\n").replace('\t', "    ");
                    let code = code.trim_start_matches('\n').trim_end();
                    if !code.is_empty() {
                        self.block(Part::Code(code.to_string()));
                    }
                }
            }
            "q" => self.text("\u{201d}"),
            "table" => {
                self.paragraph();
                self.end_table();
            }
            "tr" => self.end_row(),
            "td" | "th" => self.end_cell(),
            name if BLOCKS.contains(&name) => self.paragraph(),
            _ => {}
        }
    }

    /// Whether an open tag of one of these names stands above the nearest
    /// one of `within`, and where.
    fn open_above(&self, names: &[&str], within: &[&str]) -> Option<usize> {
        for (index, element) in self.stack.iter().enumerate().rev() {
            if names.contains(&element.name.as_str()) {
                return Some(index);
            }
            if within.contains(&element.name.as_str()) {
                return None;
            }
        }
        None
    }

    fn close_from(&mut self, index: usize) {
        while self.stack.len() > index {
            let Some(element) = self.stack.pop() else {
                break;
            };
            if element.unseen {
                self.unseen = self.unseen.saturating_sub(1);
            } else if self.unseen == 0 {
                self.count_marks(element.marks, false);
                self.leave(&element.name);
            }
        }
    }

    fn open(&mut self, name: &str, attributes: &str, closed: bool) {
        // A page seldom says where its head ends: the first thing that has
        // no place in one says it.
        if self.stack.last().is_some_and(|top| top.name == "head")
            && !matches!(name, "meta" | "link" | "base" | "noscript" | "template")
        {
            self.close_from(self.stack.len() - 1);
        }
        let closed = closed || VOID.contains(&name);
        if self.unseen > 0 {
            if !closed {
                self.stack.push(Element {
                    name: name.to_string(),
                    marks: 0,
                    unseen: false,
                });
            }
            return;
        }
        // What a tag ends without saying so.
        const CELLS: [&str; 2] = ["td", "th"];
        let ended = match name {
            "li" => self.open_above(&["li"], &["ul", "ol", "menu", "dir"]),
            "dt" | "dd" => self.open_above(&["dt", "dd"], &["dl"]),
            "tr" => self.open_above(&["tr"], &["table"]),
            "td" | "th" => self.open_above(&CELLS, &["tr", "table"]),
            "thead" | "tbody" | "tfoot" => {
                self.open_above(&["thead", "tbody", "tfoot"], &["table"])
            }
            name if BLOCKS.contains(&name) => {
                self.open_above(&["p"], &["td", "th", "li", "blockquote", "div", "table"])
            }
            _ => None,
        };
        if let Some(index) = ended {
            self.close_from(index);
        }
        if UNSEEN.contains(&name)
            || hidden(attributes)
            || (name == "dialog" && attribute(attributes, "open").is_none())
        {
            if !closed {
                self.stack.push(Element {
                    name: name.to_string(),
                    marks: 0,
                    unseen: true,
                });
                self.unseen += 1;
            }
            return;
        }
        self.enter(name, attributes);
        if closed {
            self.leave(name);
            return;
        }
        let marks = marks_of(name, attributes);
        self.count_marks(marks, true);
        self.stack.push(Element {
            name: name.to_string(),
            marks,
            unseen: false,
        });
    }

    fn close(&mut self, name: &str) {
        let Some(index) = self.stack.iter().rposition(|element| element.name == name) else {
            return;
        };
        // A closing tag that strays into the cell of a table ends nothing
        // outside it.
        let of_table = matches!(
            name,
            "table" | "tr" | "td" | "th" | "thead" | "tbody" | "tfoot" | "body" | "html"
        );
        if !of_table
            && self.stack[index + 1..]
                .iter()
                .any(|above| matches!(above.name.as_str(), "td" | "th" | "table"))
        {
            return;
        }
        self.close_from(index);
    }
}

/// The blocks of an HTML text, and whether there were more than `most` of
/// them. `folder` is where the file is, for the pictures beside it, of which
/// `most_pictures` are taken.
pub fn blocks(
    text: &str,
    folder: Option<&Path>,
    most: usize,
    most_pictures: usize,
) -> (Vec<Block>, bool) {
    let mut reader = Reader {
        folder,
        most_pictures,
        blocks: Vec::new(),
        stack: Vec::new(),
        unseen: 0,
        pen: Pen::default(),
        marks: [0; KINDS],
        lists: Vec::new(),
        marker: None,
        indent: 0,
        quotes: 0,
        heading: None,
        code: None,
        tables: Vec::new(),
        pictures: 0,
    };
    let mut tokens = Tokens::new(text);
    while let Some(token) = tokens.next() {
        if reader.blocks.len() >= most {
            return (reader.blocks, true);
        }
        match token {
            Token::Open {
                name,
                attributes,
                closed,
            } => {
                let name = name.to_ascii_lowercase();
                if RAW.contains(&name.as_str()) {
                    if !closed {
                        tokens.until_close(&name);
                    }
                    continue;
                }
                reader.open(&name, attributes, closed);
            }
            Token::Close(name) => reader.close(&name.to_ascii_lowercase()),
            Token::Text(text) => reader.text(&decoded(text)),
            Token::Raw(text) => reader.text(text),
        }
    }
    // A page cut short leaves its last tags open.
    reader.close_from(0);
    reader.code = None;
    reader.paragraph();
    (reader.blocks, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{MOST_BLOCKS, MOST_PICTURES};

    fn read(text: &str) -> Vec<Block> {
        blocks(text, None, MOST_BLOCKS, MOST_PICTURES).0
    }

    fn parts(text: &str) -> Vec<Part> {
        read(text).into_iter().map(|block| block.part).collect()
    }

    fn plain(text: &str) -> Part {
        Part::Paragraph(Rich::plain(text.into()))
    }

    #[test]
    fn a_page_keeps_its_headings_and_its_marks() {
        let read = parts(
            "<!DOCTYPE html><html><head><title>Tab</title><style>p { color: red }</style>\n\
             <script>document.write('<p>no</p>')</script></head>\n<body>\n\
             <h1>The   title</h1>\n\
             <p>Some <b>bold and <i>both</i></b>,\n   <a href=\"x\">a link</a>, <a>no link</a>,\n\
             <code>code</code>, <u>under</u> &amp; <del>gone</del>.</p>\n\
             <!-- <p>unseen</p> --><p hidden>unseen</p><div style=\"display: none\">unseen <p>too</p></div>\n\
             <H2 class=x>Caf&eacute;&nbsp;&#8212; two</H2>trailing</body></html>",
        );
        assert_eq!(read[0], Part::Heading(1, Rich::plain("The title".into())));
        let Part::Paragraph(rich) = &read[1] else {
            panic!("{read:?}");
        };
        assert_eq!(
            rich.text,
            "Some bold and both, a link, no link, code, under & gone."
        );
        assert_eq!(
            rich.marks,
            vec![
                (5..14, STRONG),
                (14..18, STRONG | EMPHASIS),
                (20..26, LINK),
                (37..41, CODE),
                (43..48, UNDERLINED),
                (51..55, STRUCK),
            ]
        );
        assert_eq!(
            read[2],
            Part::Heading(2, Rich::plain("Caf\u{e9}\u{a0}\u{2014} two".into()))
        );
        assert_eq!(read[3], plain("trailing"));
        assert_eq!(read.len(), 4);
    }

    #[test]
    fn lists_keep_their_depth_and_count_as_they_are_told() {
        let seen: Vec<_> = read(
            "<ul><li>one<li>two<ol start=3><li>three</li><li value=7><p>seven</p><p>more</p>\
             <li>eight</ol></li><li></li></ul>\
             <ol type=a><li>first</li></ol><ol type=\"I\" start=\"4\"><li>fourth</ol>\
             <dl><dt>Term</dt><dd>What it means</dd></dl><li>stray</li>after",
        )
        .into_iter()
        .map(|block| {
            let Part::Paragraph(rich) = block.part else {
                panic!("{block:?}");
            };
            (block.depth, block.marker, rich.text)
        })
        .collect();
        let label = |label: &str| Some(Marker::Label(label.into()));
        let expected = vec![
            (1, Some(Marker::Bullet), "one"),
            (1, Some(Marker::Bullet), "two"),
            (2, Some(Marker::Number(3)), "three"),
            (2, Some(Marker::Number(7)), "seven"),
            (2, None, "more"),
            (2, Some(Marker::Number(8)), "eight"),
            (1, label("a."), "first"),
            (1, label("IV."), "fourth"),
            (0, None, "Term"),
            (1, None, "What it means"),
            (1, Some(Marker::Bullet), "stray"),
            (0, None, "after"),
        ];
        let seen: Vec<_> = seen
            .iter()
            .map(|(depth, marker, text)| (*depth, marker.clone(), text.as_str()))
            .collect();
        assert_eq!(seen, expected);
    }

    #[test]
    fn quotes_code_rules_and_breaks_come_through() {
        let read = read(
            "<blockquote><p>Said <q>so</q></p></blockquote><hr>\
             <pre>\nfn main() {\n\t<span class=k>let</span> a = 1 &lt; 2;<br>}\n</pre>\
             <p>one<br>two<br/>  three<br></p><p>  </p><textarea><p>typed</p></textarea>",
        );
        assert!(read[0].quoted && !read[1].quoted);
        assert_eq!(read[0].part, plain("Said \u{201c}so\u{201d}"));
        assert_eq!(read[1].part, Part::Rule);
        assert_eq!(
            read[2].part,
            Part::Code("fn main() {\n    let a = 1 < 2;\n}".into())
        );
        assert_eq!(read[3].part, plain("one\ntwo\nthree"));
        assert_eq!(read.len(), 4);
    }

    #[test]
    fn a_table_of_figures_is_a_table_and_one_of_layout_is_not() {
        let read = parts(
            "<table><caption>Sizes</caption><thead><tr><th>Name<th>Size</thead>\
             <tr><td>one<td><b>2</b> KB<p>more</p><ul><li>item</ul></td></tr>\
             <tr><td></td><td> </td></tr><tr><td>last</table>\
             <table><tr><td>Menu</td><td><table><tr><td>a</td><td>b</td></tr></table>\
             <p>Body</p></td></tr></table>\
             <table><tr><td>A box</td></tr></table>\
             <table><tr><td>Side<td><center><h2>Head</h2></center><p>Para<p>More</table>",
        );
        assert_eq!(read[0], plain("Sizes"));
        let Part::Table(rows) = &read[1] else {
            panic!("{read:?}");
        };
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0][0].marks, vec![(0..4, STRONG)]);
        assert_eq!(rows[1][1].text, "2 KB\nmore\nitem");
        assert_eq!(rows[1][1].marks, vec![(0..1, STRONG)]);
        assert_eq!(rows[2].len(), 1);
        assert_eq!(read[2], plain("Menu"));
        let Part::Table(inner) = &read[3] else {
            panic!("{read:?}");
        };
        assert_eq!(inner[0][1].text, "b");
        assert_eq!(read[4], plain("Body"));
        assert_eq!(read[5], plain("A box"));
        assert_eq!(
            read[6..],
            [
                plain("Side"),
                Part::Heading(2, Rich::plain("Head".into())),
                plain("Para"),
                plain("More")
            ]
        );
    }

    #[test]
    fn pictures_come_from_the_page_or_from_beside_it_and_from_nowhere_else() {
        let folder = Path::new("C:\\pages");
        let read: Vec<_> = blocks(
            "<p>Before <img src=\"data:image/png;base64,aGk=\" alt=\"dot\" width=\"40\"> after\
             <img src=\"pics/a%20b.PNG?v=2#x\" height=\"30px\">\
             <img src=\"https://example.com/a.png\" alt=\"far\">\
             <img src=\"//example.com/a.png\"><img src=\"\\\\server\\share\\a.png\">\
             <img src=\"C:/other/a.png\"><img src=\"/root.png\"><img src=\"file:///c:/a.png\">\
             <img src=\"notes.txt\"><img src=\"icon.png\" width=16>\
             <img src=\"data:text/html;base64,aGk=\"><img src=\"../up.jpg\"></p>",
            Some(folder),
            MOST_BLOCKS,
            MOST_PICTURES,
        )
        .0
        .into_iter()
        .map(|block| block.part)
        .collect();
        assert_eq!(read[0], plain("Before"));
        assert_eq!(
            read[1],
            Part::Picture(Picture {
                source: Source::Bytes(Arc::from(&b"hi"[..])),
                width: 40.,
                height: 0.,
                says: "dot".into(),
            })
        );
        assert_eq!(read[2], plain("after"));
        let Part::Picture(beside) = &read[3] else {
            panic!("{read:?}");
        };
        assert_eq!(
            beside.source,
            Source::File(folder.join("pics").join("a b.PNG"))
        );
        assert_eq!(beside.height, 30.);
        assert_eq!(read[4], plain("far"));
        let Part::Picture(above) = &read[5] else {
            panic!("{read:?}");
        };
        assert_eq!(above.source, Source::File(folder.join("..").join("up.jpg")));
        assert_eq!(read.len(), 6);
        // Without a folder, only what the page carries shows.
        assert_eq!(parts("<img src=\"a.png\">"), vec![]);
    }

    #[test]
    fn a_page_that_is_not_well_formed_is_read_all_the_same() {
        assert_eq!(
            parts("<p>one<p>two</b></p></div><div>three<span>four</div>five<svg><text>no</svg>six"),
            vec![
                plain("one"),
                plain("two"),
                plain("threefour"),
                plain("fivesix")
            ]
        );
        assert_eq!(parts("<b>never closed <i>and cut"), {
            let mut pen = Pen::default();
            pen.set(STRONG);
            pen.push("never closed ");
            pen.set(STRONG | EMPHASIS);
            pen.push("and cut");
            vec![Part::Paragraph(pen.take())]
        });
        assert_eq!(
            parts("<head><meta charset=utf-8><p>no body tag"),
            vec![plain("no body tag")]
        );
        assert_eq!(parts("a < b and <3 & c"), vec![plain("a < b and <3 & c")]);
        assert_eq!(parts(""), vec![]);
    }

    #[test]
    fn a_long_page_is_cut() {
        let (read, cut) = blocks(
            &"<p>line</p>".repeat(MOST_BLOCKS + 10),
            None,
            MOST_BLOCKS,
            MOST_PICTURES,
        );
        assert!(cut);
        assert_eq!(read.len(), MOST_BLOCKS);
    }

    #[test]
    fn what_a_page_carries_is_decoded() {
        assert_eq!(
            base64("aGVsbG8gd29ybGQ=").as_deref(),
            Some(&b"hello world"[..])
        );
        assert_eq!(base64("aGVs\nbG8").as_deref(), Some(&b"hello"[..]));
        assert_eq!(base64("a*b"), None);
        assert_eq!(unescaped("a%20b%2"), b"a b%2");
    }
}
