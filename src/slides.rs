//! A presentation as its slides: where each shape of a slide is, how large,
//! what fills it and what it says, in the colours and sizes of the file.
//! `pptx` and `odp` read a file into this, and `view_slides` draws it.
//! Without GPUI but for the pictures of the slides on show, which are kept
//! here as the window draws them.
//!
//! A presentation is not read whole before it shows. `pptx` and `odp` open
//! one as a `Reader` that gives any slide when asked, and `serve` reads
//! the slides the window has in view and a few around them, on a thread of
//! the presentation's own that waits on a `Feed` until the view moves. A
//! `Show` is what the window has of it: a place for every slide, and the
//! slides that are read so far.
//!
//! Lengths are in points, 72 to the inch, from the top left of the slide. A
//! colour is `0xRRGGBBAA`.

use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
    fs::File,
    io::{BufReader, Cursor, Read as _},
    path::Path,
    sync::Arc,
};

use gpui::RenderImage;
use image::{DynamicImage, ImageDecoder as _, ImageReader, Limits, RgbaImage, imageops};
use zip::ZipArchive;

use crate::{
    feed,
    lang::en,
    listing::NOT_ON_THIS_DISK,
    markdown::{in_letters, in_roman},
    markup::{Token, Tokens, decoded},
};

/// The most slides of a file that have a place in the list. A longer one
/// shows its start.
pub const MOST_SLIDES: usize = 5_000;
/// The most slides kept read at once, and the most text in them. Past
/// either, the ones furthest from the view are let go, and read again when
/// the view comes back to them.
const MOST_HELD: usize = 300;
const MOST_LETTERS: usize = 400_000;
/// How many slides are read before a presentation is shown: a short one is
/// whole from its first draw.
const FIRST: usize = 4;
/// How many slides before the view and after it are read before the view
/// gets to them.
const AHEAD: usize = 8;
/// The most shapes drawn on one slide, and the most paragraphs in one shape.
pub const MOST_SHAPES: usize = 400;
pub const MOST_PARAGRAPHS: usize = 200;
/// The most rows and columns of a table on a slide.
pub const MOST_TABLE_ROWS: usize = 60;
pub const MOST_TABLE_COLUMNS: usize = 30;
/// A picture file larger than this is left out.
const MOST_PICTURE: u64 = 16 << 20;
/// The pixels across a slide that its pictures are kept for. A picture that
/// takes half the slide is kept half as wide.
const SLIDE_PIXELS: f32 = 1920.;
/// The most pixels one picture is kept with.
const PICTURE_PIXELS: f64 = 4_000_000.;
/// The memory the pictures of one presentation may take before the ones of
/// slides far from the view are let go.
const PICTURES_BYTES: usize = 128 << 20;

pub const WHITE: u32 = 0xFFFF_FFFF;
pub const BLACK: u32 = 0x0000_00FF;

pub const NO_SLIDES: &str = en!("This presentation has no slides.");

/// What the slides of a presentation have in common, and the slides
/// themselves where it was read in one go.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Deck {
    /// The width and height of every slide.
    pub size: (f32, f32),
    pub slides: Vec<Slide>,
    /// The picture files the slides draw, each of them once. A file keeps
    /// its place: the slides read later add to the end.
    pub pictures: Vec<PictureFile>,
    /// There are more slides than are taken.
    pub cut: bool,
}

impl Deck {
    /// The place of a picture file in the list, which it joins when it is
    /// new. `share` is how much of the width of a slide it is drawn across.
    pub fn picture(&mut self, part: &str, crop: [f32; 4], share: f32) -> usize {
        let share = if share.is_finite() {
            share.clamp(0.02, 1.)
        } else {
            1.
        };
        let known = self
            .pictures
            .iter()
            .position(|file| file.part == part && file.crop == crop);
        match known {
            Some(index) => {
                let file = &mut self.pictures[index];
                file.share = file.share.max(share);
                index
            }
            None => {
                self.pictures.push(PictureFile {
                    part: part.to_string(),
                    crop,
                    share,
                });
                self.pictures.len() - 1
            }
        }
    }
}

/// A picture inside the file of the presentation.
#[derive(Clone, Debug, PartialEq)]
pub struct PictureFile {
    /// Its path in the zip.
    pub part: String,
    /// How much is cut off its left, top, right and bottom, as shares of its
    /// width and height.
    pub crop: [f32; 4],
    pub share: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Slide {
    pub ground: Fill,
    /// From the one at the back to the one in front.
    pub shapes: Vec<Shape>,
}

impl Slide {
    pub fn letters(&self) -> usize {
        self.shapes
            .iter()
            .map(|shape| match &shape.inside {
                Inside::Text(text) => text.letters(),
                Inside::Table(table) => table
                    .rows
                    .iter()
                    .flat_map(|row| &row.cells)
                    .map(|cell| cell.text.letters())
                    .sum(),
                Inside::Nothing => 0,
            })
            .sum()
    }

    /// The pictures the slide draws, as places in the list of the deck.
    pub fn pictures(&self) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(&self.ground)
            .chain(self.shapes.iter().map(|shape| &shape.fill))
            .filter_map(|fill| match fill {
                Fill::Picture(index) => Some(*index),
                _ => None,
            })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Fill {
    #[default]
    None,
    Solid(u32),
    /// From one colour to another, at an angle in degrees clockwise from
    /// left to right.
    Blend(u32, u32, f32),
    Picture(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Frame {
    pub fn sound(&self) -> bool {
        [self.x, self.y, self.w, self.h]
            .iter()
            .all(|side| side.is_finite())
            && self.w >= 0.
            && self.h >= 0.
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Round {
    #[default]
    Square,
    /// The radius of its corners.
    By(f32),
    /// An ellipse, or the nearest to one that round corners give.
    Full,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub frame: Frame,
    pub fill: Fill,
    /// The colour and the width of its outline.
    pub line: Option<(u32, f32)>,
    pub round: Round,
    pub inside: Inside,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Inside {
    #[default]
    Nothing,
    Text(Text),
    Table(Table),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Anchor {
    #[default]
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Align {
    #[default]
    Left,
    Centre,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub paragraphs: Vec<Paragraph>,
    pub anchor: Anchor,
    /// The room kept free at the left, top, right and bottom.
    pub insets: [f32; 4],
    pub wraps: bool,
}

impl Default for Text {
    fn default() -> Self {
        Text {
            paragraphs: Vec::new(),
            anchor: Anchor::Top,
            insets: [7.2, 3.6, 7.2, 3.6],
            wraps: true,
        }
    }
}

impl Text {
    pub fn is_empty(&self) -> bool {
        self.paragraphs
            .iter()
            .all(|paragraph| paragraph.runs.iter().all(|run| run.text.trim().is_empty()))
    }

    pub fn letters(&self) -> usize {
        self.paragraphs
            .iter()
            .flat_map(|paragraph| &paragraph.runs)
            .map(|run| run.text.len())
            .sum()
    }

    /// How tall the text is thought to be in a room this wide, with its
    /// sizes multiplied by `by`. Nothing is measured: a letter is taken as
    /// half as wide as it is tall, and as wide as tall in the scripts that
    /// fill their square.
    fn tall_at(&self, wide: f32, by: f32) -> f32 {
        self.paragraphs
            .iter()
            .map(|paragraph| {
                let room = (wide - paragraph.left).max(wide / 4.);
                let (mut lines, mut across) = (1., 0.);
                for run in &paragraph.runs {
                    for letter in run.text.chars() {
                        if letter == '\n' {
                            lines += 1.;
                            across = 0.;
                            continue;
                        }
                        let square = letter >= '\u{2e80}';
                        let letter = run.size * by * if square { 1. } else { 0.5 };
                        across += letter;
                        if across > room && self.wraps {
                            lines += 1.;
                            across = letter;
                        }
                    }
                }
                let line = if paragraph.fixed {
                    paragraph.leading
                } else {
                    paragraph.leading * paragraph.drawn_size()
                };
                lines * line * by + (paragraph.before + paragraph.after) * by
            })
            .sum()
    }

    /// Makes the text smaller until it is thought to fit the shape it is
    /// in, as a program does for a box that is told to shrink its text.
    pub fn shrink_into(&mut self, wide: f32, tall: f32) {
        let wide = wide - self.insets[0] - self.insets[2];
        let tall = tall - self.insets[1] - self.insets[3];
        if wide <= 0. || tall <= 0. {
            return;
        }
        let Some(by) = (5..=20)
            .rev()
            .map(|step| step as f32 / 20.)
            .find(|by| self.tall_at(wide, *by) <= tall || *by <= 0.25)
            .filter(|by| *by < 1.)
        else {
            return;
        };
        for paragraph in &mut self.paragraphs {
            paragraph.size *= by;
            paragraph.before *= by;
            paragraph.after *= by;
            if paragraph.fixed {
                paragraph.leading *= by;
            }
            for run in &mut paragraph.runs {
                run.size *= by;
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paragraph {
    pub runs: Vec<Run>,
    pub align: Align,
    /// Where its text starts, from the left of the room of the shape.
    pub left: f32,
    /// The room before the text that its bullet stands in.
    pub hang: f32,
    pub bullet: Option<Bullet>,
    /// The height of a line: a multiple of the size of the text, or a
    /// length when `fixed`.
    pub leading: f32,
    pub fixed: bool,
    pub before: f32,
    pub after: f32,
    /// The size of its text, which an empty paragraph is as tall as.
    pub size: f32,
}

impl Paragraph {
    /// The size most of its text has. A paragraph is drawn in one size.
    pub fn drawn_size(&self) -> f32 {
        let mut sizes: Vec<(f32, usize)> = Vec::new();
        for run in &self.runs {
            let letters = run.text.trim().len();
            match sizes.iter_mut().find(|(size, _)| *size == run.size) {
                Some((_, count)) => *count += letters,
                None => sizes.push((run.size, letters)),
            }
        }
        sizes
            .into_iter()
            .filter(|(_, letters)| *letters > 0)
            .max_by_key(|(_, letters)| *letters)
            .map_or(self.size, |(size, _)| size)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bullet {
    pub text: String,
    pub colour: u32,
    /// Its size as a share of the size of the text.
    pub scale: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub text: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub struck: bool,
    pub colour: u32,
    pub family: Option<Arc<str>>,
}

impl Default for Run {
    fn default() -> Self {
        Run {
            text: String::new(),
            size: 18.,
            bold: false,
            italic: false,
            underline: false,
            struck: false,
            colour: BLACK,
            family: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    /// The width of each column.
    pub columns: Vec<f32>,
    pub rows: Vec<Row>,
    /// The colour of the lines between its cells.
    pub line: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub height: f32,
    pub cells: Vec<Cell>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    /// How many columns it takes.
    pub span: usize,
    pub fill: Option<u32>,
    pub text: Text,
}

/// A number the way a list of a slide counts with it: `arabicPeriod` is
/// "3.", `alphaLcParenR` is "c)", `romanUcParenBoth` is "(III)".
pub fn counted(number: u64, kind: &str) -> String {
    let (figure, rest) = if let Some(rest) = kind.strip_prefix("alphaLc") {
        (in_letters(number), rest)
    } else if let Some(rest) = kind.strip_prefix("alphaUc") {
        (in_letters(number).to_uppercase(), rest)
    } else if let Some(rest) = kind.strip_prefix("romanLc") {
        (in_roman(number), rest)
    } else if let Some(rest) = kind.strip_prefix("romanUc") {
        (in_roman(number).to_uppercase(), rest)
    } else {
        (
            number.to_string(),
            kind.strip_prefix("arabic").unwrap_or("Period"),
        )
    };
    match rest {
        "ParenR" => format!("{figure})"),
        "ParenBoth" => format!("({figure})"),
        "Plain" => figure,
        "Minus" => format!("{figure} -"),
        _ => format!("{figure}."),
    }
}

/// The sign of a bullet as a font of letters can draw it. Fonts of symbols
/// keep their signs where other fonts keep letters, or where no font keeps
/// anything.
pub fn bullet_sign(sign: &str, family: Option<&str>) -> String {
    let symbols = family.is_some_and(|family| {
        let family = family.to_ascii_lowercase();
        // StarSymbol and OpenSymbol are no such fonts: their signs are where
        // Unicode has them.
        family.trim() == "symbol"
            || ["wingdings", "webdings", "marlett"]
                .iter()
                .any(|known| family.contains(known))
    });
    let Some(first) = sign.chars().next() else {
        return String::new();
    };
    let private = ('\u{e000}'..='\u{f8ff}').contains(&first);
    if !symbols && !private {
        return sign.to_string();
    }
    // Wingdings, which the signs in the private range also count in.
    let code = (first as u32) & 0xff;
    let wingdings = family.is_none_or(|family| family.to_ascii_lowercase().contains("wingdings"));
    let drawn = match code {
        0xa7 | 0x6e if wingdings => '\u{25aa}',
        0xfc if wingdings => '\u{2713}',
        0xd8 if wingdings => '\u{27a2}',
        0x71 | 0x6f | 0xa8 if wingdings => '\u{25ab}',
        0x76 if wingdings => '\u{2756}',
        0xe0 | 0xe8 | 0xf0 if wingdings => '\u{2192}',
        0x2d => '\u{2013}',
        _ => '\u{2022}',
    };
    drawn.to_string()
}

/// A family of letters as this machine has it: the free fonts a document
/// from elsewhere names are drawn with the ones they were cut to match.
pub fn family_here(family: &str) -> Option<Arc<str>> {
    let family = family.trim().trim_matches(['\'', '"']);
    if family.is_empty() || family.len() > 64 {
        return None;
    }
    let here = match family.to_ascii_lowercase().as_str() {
        "liberation sans" | "helvetica" | "arimo" => "Arial",
        "liberation serif" | "tinos" | "times" => "Times New Roman",
        "liberation mono" | "cousine" => "Courier New",
        "carlito" => "Calibri",
        "caladea" => "Cambria",
        "dejavu sans" | "noto sans" | "open sans" => "Segoe UI",
        _ => family,
    };
    Some(Arc::from(here))
}

// The elements of an XML part as a tree.

#[derive(Debug, Default)]
pub struct Element<'a> {
    pub name: &'a str,
    attributes: &'a str,
    pub children: Vec<Node<'a>>,
}

#[derive(Debug)]
pub enum Node<'a> {
    Element(Element<'a>),
    /// Text, and whether its entities are still to be read.
    Text(&'a str, bool),
}

/// The deepest an element is taken, and the most nodes of one part. Past
/// them the part gives what it had so far.
const MOST_DEPTH: usize = 160;
const MOST_NODES: usize = 1_500_000;

impl<'a> Element<'a> {
    /// The elements of a part under one that has no name. Nothing is asked
    /// of the part: a tag that is never closed ends where its parent does.
    pub fn parse(xml: &'a str) -> Element<'a> {
        let mut open: Vec<Element<'a>> = vec![Element::default()];
        let mut nodes = 0;
        fn close<'a>(open: &mut Vec<Element<'a>>) {
            if let Some(done) = open.pop()
                && let Some(parent) = open.last_mut()
            {
                parent.children.push(Node::Element(done));
            }
        }
        for token in Tokens::new(xml) {
            nodes += 1;
            if nodes > MOST_NODES {
                break;
            }
            match token {
                Token::Open {
                    name,
                    attributes,
                    closed,
                } => {
                    let element = Element {
                        name,
                        attributes,
                        children: Vec::new(),
                    };
                    if closed || open.len() >= MOST_DEPTH {
                        if let Some(parent) = open.last_mut() {
                            parent.children.push(Node::Element(element));
                        }
                    } else {
                        open.push(element);
                    }
                }
                Token::Close(name) => {
                    if let Some(place) = open.iter().rposition(|element| element.name == name)
                        && place > 0
                    {
                        while open.len() > place {
                            close(&mut open);
                        }
                    }
                }
                Token::Text(text) => {
                    if let Some(parent) = open.last_mut() {
                        parent.children.push(Node::Text(text, true));
                    }
                }
                Token::Raw(text) => {
                    if let Some(parent) = open.last_mut() {
                        parent.children.push(Node::Text(text, false));
                    }
                }
            }
        }
        while open.len() > 1 {
            close(&mut open);
        }
        open.pop().unwrap_or_default()
    }

    pub fn get(&self, name: &str) -> Option<Cow<'a, str>> {
        crate::markup::attribute(self.attributes, name)
    }

    pub fn number<T: std::str::FromStr>(&self, name: &str) -> Option<T> {
        self.get(name)?.trim().parse().ok()
    }

    /// Whether an attribute that switches something says it is on.
    pub fn on(&self, name: &str) -> Option<bool> {
        self.get(name)
            .map(|value| !matches!(&*value, "0" | "false" | "off" | "none"))
    }

    pub fn elements(&self) -> impl Iterator<Item = &Element<'a>> {
        self.children.iter().filter_map(|node| match node {
            Node::Element(element) => Some(element),
            Node::Text(..) => None,
        })
    }

    pub fn child(&self, name: &str) -> Option<&Element<'a>> {
        self.elements().find(|element| element.name == name)
    }

    pub fn all<'s>(&'s self, name: &'s str) -> impl Iterator<Item = &'s Element<'a>> {
        self.elements().filter(move |element| element.name == name)
    }

    /// The element at the end of a path of names from this one.
    pub fn path(&self, names: &[&str]) -> Option<&Element<'a>> {
        names
            .iter()
            .try_fold(self, |element, name| element.child(name))
    }

    /// The first element of that name anywhere below this one.
    pub fn find(&self, name: &str) -> Option<&Element<'a>> {
        self.elements().find_map(|element| {
            if element.name == name {
                Some(element)
            } else {
                element.find(name)
            }
        })
    }

    /// All the text below this element, with its entities read.
    pub fn text(&self) -> String {
        let mut text = String::new();
        self.gather(&mut text);
        text
    }

    fn gather(&self, text: &mut String) {
        for node in &self.children {
            match node {
                Node::Element(element) => element.gather(text),
                Node::Text(words, true) => text.push_str(&decoded(words)),
                Node::Text(words, false) => text.push_str(words),
            }
        }
    }
}

// The pictures of the slides on show.

/// The pixels of a picture of a presentation as the screen takes them, blue
/// first, no larger than a slide shows them.
pub fn pixels(path: &Path, file: &PictureFile) -> Option<RgbaImage> {
    use std::os::windows::fs::MetadataExt as _;
    // Reading a file that is kept in the cloud would download it.
    if std::fs::metadata(path).ok()?.file_attributes() & NOT_ON_THIS_DISK != 0 {
        return None;
    }
    let mut zip = ZipArchive::new(BufReader::new(File::open(path).ok()?)).ok()?;
    let entry = zip.by_name(&file.part).ok()?;
    if entry.size() > MOST_PICTURE {
        return None;
    }
    let mut bytes = Vec::new();
    entry.take(MOST_PICTURE).read_to_end(&mut bytes).ok()?;
    drawn(&bytes, file)
}

pub(crate) fn drawn(bytes: &[u8], file: &PictureFile) -> Option<RgbaImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(orientation) = orientation {
        picture.apply_orientation(orientation);
    }
    let (wide, tall) = (picture.width(), picture.height());
    let [left, top, right, bottom] = file.crop.map(|side| side.clamp(0., 0.95));
    if left + right < 0.98 && top + bottom < 0.98 && (left + top + right + bottom) > 0. {
        let share = |side: f32, of: u32| (side * of as f32).round() as u32;
        let (x, y) = (share(left, wide), share(top, tall));
        picture = picture.crop_imm(
            x,
            y,
            (wide - x).saturating_sub(share(right, wide)).max(1),
            (tall - y).saturating_sub(share(bottom, tall)).max(1),
        );
    }
    let (wide, tall) = (picture.width(), picture.height());
    if wide == 0 || tall == 0 {
        return None;
    }
    let mut pixels = picture.into_rgba8();
    let by = (f64::from(SLIDE_PIXELS * file.share) / f64::from(wide))
        .min((PICTURE_PIXELS / (f64::from(wide) * f64::from(tall))).sqrt());
    if by < 1. {
        let smaller = |side: u32| ((f64::from(side) * by).round() as u32).max(1);
        pixels = imageops::thumbnail(&pixels, smaller(wide), smaller(tall));
    }
    let (colours, _) = pixels.as_chunks_mut::<4>();
    for colour in colours {
        colour.swap(0, 2);
    }
    Some(pixels)
}

// A presentation read as the view goes through it.

/// A presentation that is open. It gives any of its slides when asked, in
/// any order, and the same slide again when asked again.
pub trait Reader {
    /// The width and height of every slide.
    fn size(&self) -> (f32, f32);
    /// Looks further into the file for slides. Says how many it has found
    /// so far and, once it has looked through all of it, whether those are
    /// all there are: false where the file has more than are taken.
    fn find(&mut self) -> (usize, Option<bool>);
    /// Reads a slide, from zero. Its pictures join the list of `deck`.
    fn slide(&mut self, index: usize, deck: &mut Deck) -> Slide;
}

/// A presentation read in one go.
#[cfg(test)]
pub fn whole(reader: &mut dyn Reader) -> Deck {
    let mut deck = Deck {
        size: reader.size(),
        ..Deck::default()
    };
    let (slides, all) = loop {
        if let (slides, Some(all)) = reader.find() {
            break (slides, all);
        }
    };
    for index in 0..slides {
        let slide = reader.slide(index, &mut deck);
        deck.slides.push(slide);
    }
    deck.cut = !all;
    deck
}

/// A slide with the files of its pictures in place of where they are in a
/// list, which depends on what was read before it.
#[cfg(test)]
pub fn named(slide: &Slide, files: &[PictureFile]) -> (Slide, Vec<PictureFile>) {
    let pictures = slide.pictures().map(|index| files[index].clone()).collect();
    let mut slide = slide.clone();
    for fill in
        std::iter::once(&mut slide.ground).chain(slide.shapes.iter_mut().map(|one| &mut one.fill))
    {
        if let Fill::Picture(index) = fill {
            *index = 0;
        }
    }
    (slide, pictures)
}

/// What the window asks of a presentation.
#[derive(Default)]
pub struct Ask {
    /// The first and the last slide in view.
    view: (usize, usize),
    /// The slides it had and let go of.
    gone: Vec<usize>,
}

/// What was read of a presentation that the window has not taken.
#[derive(Default)]
pub struct Read {
    size: (f32, f32),
    slides: Vec<(usize, Slide)>,
    /// The picture files that are new, or drawn wider than was said, with
    /// their places in the list.
    pictures: Vec<(usize, PictureFile)>,
    /// How many slides were found in the file.
    count: usize,
    /// Those are all it was looked through for, and whether they are all
    /// it has.
    whole: Option<bool>,
}

pub type Feed = feed::Feed<Ask, Read>;
/// The hold a window has on a presentation being read.
pub type Asked = feed::Asked<Ask, Read>;

/// The slide to read next for a view: the first in view that is not read,
/// or else the nearest to the view, after it before before it, and no
/// further than `AHEAD`.
fn next(view: (usize, usize), slides: usize, read: impl Fn(usize) -> bool) -> Option<usize> {
    let last = slides.checked_sub(1)?;
    let from = view.0.min(last);
    let to = view.1.clamp(from, last);
    (from..=to)
        .chain(
            (1..=AHEAD)
                .flat_map(|by| [to.checked_add(by), from.checked_sub(by)])
                .flatten(),
        )
        .find(|index| *index <= last && !read(*index))
}

/// Reads the slides of a presentation as the window asks for them through
/// `feed`: the ones in view first, then the ones around them. Between two
/// it looks further for how many slides the file has, where that is not
/// known yet, and with nothing to do it waits for the view to move. Comes
/// back when the window lets go.
pub fn serve(reader: &mut dyn Reader, feed: &Feed) {
    let mut deck = Deck {
        size: reader.size(),
        ..Deck::default()
    };
    // Which slides the window has, and how wide it was told each picture
    // is drawn.
    let mut read: Vec<bool> = Vec::new();
    let mut shares: Vec<f32> = Vec::new();
    let mut whole = None;
    let mut begun = false;
    loop {
        let found = feed.wait(|ask| {
            for gone in ask.gone.drain(..) {
                if let Some(read) = read.get_mut(gone) {
                    *read = false;
                }
            }
            match next(ask.view, read.len(), |index| read[index]) {
                Some(index) => Some(Some(index)),
                None if whole.is_none() => Some(None),
                None => None,
            }
        });
        match found {
            None => return,
            Some(Some(index)) => {
                let slide = reader.slide(index, &mut deck);
                read[index] = true;
                let mut fresh = Vec::new();
                for (place, file) in deck.pictures.iter().enumerate() {
                    if shares.get(place) != Some(&file.share) {
                        fresh.push((place, file.clone()));
                    }
                }
                shares.clear();
                shares.extend(deck.pictures.iter().map(|file| file.share));
                begun = begun || read.iter().take(FIRST).all(|read| *read);
                feed.give(|goods| {
                    goods.slides.push((index, slide));
                    goods.pictures.extend(fresh);
                    begun
                });
            }
            Some(None) => {
                let (slides, all) = reader.find();
                if slides == 0 && all.is_some() {
                    feed.fail(Some(NO_SLIDES));
                    return;
                }
                read.resize(slides.max(read.len()), false);
                whole = all;
                let size = deck.size;
                feed.give(|goods| {
                    goods.size = size;
                    goods.count = read.len();
                    goods.whole = all;
                    false
                });
            }
        }
    }
}

struct Held {
    picture: Arc<RenderImage>,
    bytes: usize,
    /// How wide a slide drew it when it was decoded.
    share: f32,
    /// The draw that last asked for it.
    seen: u64,
}

/// A presentation on show: a place for each of its slides, the slides
/// that are read, and the pictures of the ones in view and near it.
pub struct Show {
    /// The width and height of every slide.
    pub size: (f32, f32),
    /// Every slide the file is known to have. One that is not read has
    /// its place and nothing in it.
    slides: Vec<Option<Arc<Slide>>>,
    /// Which are read, and how much text they have.
    read: BTreeSet<usize>,
    letters: usize,
    /// The picture files the slides draw.
    files: Vec<PictureFile>,
    asked: Asked,
    /// The first and the last slide in view, as the reader was told.
    view: (usize, usize),
    /// The slides are all counted, and whether they are all the file has.
    pub whole: Option<bool>,
    /// The reader is gone: what is not read stays so.
    over: bool,
    /// The slide the view was sent to, where that is the last found so
    /// far or one beyond it: the view goes there as the slides are found.
    pub goal: Option<usize>,
    /// Something is waiting for the slides that were asked for.
    pub watching: bool,
    held: HashMap<usize, Held>,
    /// The pictures the list asked for at the last draw.
    wanted: Vec<usize>,
    /// The pictures that could not be decoded, which are not tried again.
    blank: HashSet<usize>,
    draw: u64,
    /// One is being decoded.
    pub loading: bool,
    /// The room the heights of the list were worked out for.
    laid_for: (f32, f32),
}

impl Show {
    /// A presentation whose first slides are read.
    pub fn new(asked: Asked) -> Self {
        let mut show = Show {
            size: (0., 0.),
            slides: Vec::new(),
            read: BTreeSet::new(),
            letters: 0,
            files: Vec::new(),
            asked,
            view: (0, 0),
            whole: None,
            over: false,
            goal: None,
            watching: false,
            held: HashMap::new(),
            wanted: Vec::new(),
            blank: HashSet::new(),
            draw: 0,
            loading: false,
            laid_for: (0., 0.),
        };
        show.gain();
        show
    }

    /// How many slides the list has.
    pub fn count(&self) -> usize {
        self.slides.len()
    }

    /// A slide, where it is read.
    pub fn slide(&self, index: usize) -> Option<&Arc<Slide>> {
        self.slides.get(index)?.as_ref()
    }

    pub fn file(&self, index: usize) -> Option<&PictureFile> {
        self.files.get(index)
    }

    /// Takes what was read since it last did. Says how many places for
    /// slides that added to the list, or nothing when no news came.
    pub fn gain(&mut self) -> Option<usize> {
        let (news, over) = self.asked.0.take(|read, over| {
            let news = Read {
                size: read.size,
                slides: std::mem::take(&mut read.slides),
                pictures: std::mem::take(&mut read.pictures),
                count: read.count,
                whole: read.whole,
            };
            (news, over)
        })?;
        self.size = news.size;
        let had = self.slides.len();
        self.slides.resize(news.count.max(had), None);
        self.whole = news.whole.or(over.then_some(false));
        self.over = over;
        for (place, file) in news.pictures {
            match self.files.get_mut(place) {
                Some(known) => *known = file,
                None => self.files.push(file),
            }
        }
        for (index, slide) in news.slides {
            let Some(place) = self.slides.get_mut(index) else {
                continue;
            };
            self.letters += slide.letters();
            if let Some(old) = place.replace(Arc::new(slide)) {
                self.letters = self.letters.saturating_sub(old.letters());
            }
            self.read.insert(index);
        }
        self.let_go();
        Some(self.slides.len() - had)
    }

    /// Lets go of the slides furthest from the view while there are more
    /// read, or more text in them, than is kept. The ones in view and
    /// around it stay.
    fn let_go(&mut self) {
        let near = self.view.0.saturating_sub(AHEAD)..=self.view.1.saturating_add(AHEAD);
        let mut gone = Vec::new();
        while self.read.len() > MOST_HELD || self.letters > MOST_LETTERS {
            let (Some(&first), Some(&last)) = (self.read.first(), self.read.last()) else {
                break;
            };
            let before = near.start().saturating_sub(first);
            let after = last.saturating_sub(*near.end());
            let furthest = if before >= after { first } else { last };
            if near.contains(&furthest) {
                break;
            }
            self.read.remove(&furthest);
            if let Some(slide) = self.slides[furthest].take() {
                self.letters = self.letters.saturating_sub(slide.letters());
            }
            gone.push(furthest);
        }
        if !gone.is_empty() {
            self.asked.0.ask(|ask| {
                ask.gone.extend(gone);
                false
            });
        }
    }

    /// Says which slides are in view, the first and the last: they are
    /// read, and the ones around them.
    pub fn look(&mut self, view: (usize, usize)) {
        if view != self.view {
            self.view = view;
            self.asked.0.ask(|ask| {
                ask.view = view;
                true
            });
        }
    }

    /// Slides are still looked for, or some that were asked for have not
    /// come.
    pub fn waiting(&self) -> bool {
        !self.over
            && (self.whole.is_none()
                || next(self.view, self.slides.len(), |index| {
                    self.slides[index].is_some()
                })
                .is_some())
    }

    /// Before a draw: nothing is wanted until the list says so again. Says
    /// whether the room is another than the list was laid out for.
    pub fn begin(&mut self, room: (f32, f32)) -> bool {
        self.draw += 1;
        self.wanted.clear();
        std::mem::replace(&mut self.laid_for, room) != room
    }

    /// The list is about to draw this slide, or keeps it ready.
    pub fn want(&mut self, slide: usize) {
        let Some(Some(slide)) = self.slides.get(slide) else {
            return;
        };
        for index in slide.pictures() {
            if let Some(held) = self.held.get_mut(&index) {
                held.seen = self.draw;
            }
            if !self.wanted.contains(&index) {
                self.wanted.push(index);
            }
        }
    }

    pub fn picture(&self, index: usize) -> Option<Arc<RenderImage>> {
        self.held.get(&index).map(|held| held.picture.clone())
    }

    /// The picture to decode next: the first the list asked for that is
    /// not held and not known to be undrawable, or that a slide read since
    /// draws a good deal wider than it was decoded for.
    pub fn next(&self) -> Option<usize> {
        self.wanted.iter().copied().find(|index| {
            !self.blank.contains(index)
                && self.held.get(index).is_none_or(|held| {
                    self.files
                        .get(*index)
                        .is_some_and(|file| file.share > held.share * 1.25)
                })
        })
    }

    /// Takes a picture that was decoded to be drawn across that share of
    /// a slide, or notes that it could not be. Gives back the ones let go
    /// to make room.
    pub fn take(
        &mut self,
        index: usize,
        share: f32,
        picture: Option<Arc<RenderImage>>,
    ) -> Vec<Arc<RenderImage>> {
        let Some(picture) = picture else {
            self.blank.insert(index);
            return Vec::new();
        };
        let bytes = picture.as_bytes(0).map_or(0, <[u8]>::len);
        let held = Held {
            picture,
            bytes,
            share,
            seen: self.draw,
        };
        let mut dropped: Vec<_> = self
            .held
            .insert(index, held)
            .map(|old| old.picture)
            .into_iter()
            .collect();
        dropped.extend(self.forget_far());
        dropped
    }

    /// Lets go of the pictures that were wanted longest ago while they take
    /// more memory than allowed. The ones the list wants stay.
    fn forget_far(&mut self) -> Vec<Arc<RenderImage>> {
        let mut dropped = Vec::new();
        let mut held: usize = self.held.values().map(|held| held.bytes).sum();
        while held > PICTURES_BYTES {
            let oldest = self
                .held
                .iter()
                .filter(|(index, _)| !self.wanted.contains(index))
                .min_by_key(|(_, held)| held.seen)
                .map(|(index, _)| *index);
            let Some(gone) = oldest.and_then(|index| self.held.remove(&index)) else {
                break;
            };
            held -= gone.bytes;
            dropped.push(gone.picture);
        }
        dropped
    }

    /// Every picture it holds, for the window to let go of.
    pub fn pictures(self) -> Vec<Arc<RenderImage>> {
        self.held.into_values().map(|held| held.picture).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Mutex, atomic::AtomicBool},
        time::Duration,
    };

    use super::*;

    #[test]
    fn a_part_is_a_tree_however_it_is_closed() {
        let tree = Element::parse(
            "<?xml version=\"1.0\"?><a:root x=\"1\"><a:one n=\"A &amp; B\"/>\
             <a:two><a:t>Tom &amp; </a:t><a:t><![CDATA[<Jerry>]]></a:t></a:two>\
             <a:open><a:deep/></a:root><a:after/>",
        );
        let root = tree.child("a:root").unwrap();
        assert_eq!(root.number::<u32>("x"), Some(1));
        assert_eq!(root.child("a:one").unwrap().get("n").unwrap(), "A & B");
        assert_eq!(root.child("a:two").unwrap().text(), "Tom & <Jerry>");
        assert_eq!(root.all("a:two").count(), 1);
        // What was never closed ends where its parent does.
        assert!(root.path(&["a:open", "a:deep"]).is_some());
        assert!(tree.child("a:after").is_some());
        assert_eq!(tree.find("a:deep").unwrap().name, "a:deep");
        // A closing tag that closes nothing is passed over.
        let odd = Element::parse("<a></b><c/></a>");
        assert!(odd.path(&["a", "c"]).is_some());
    }

    #[test]
    fn a_tree_too_deep_gives_what_it_has() {
        let xml = "<a>".repeat(MOST_DEPTH * 2);
        let mut element = &Element::parse(&xml);
        let mut depth = 0;
        while let Some(inner) = element.child("a") {
            element = inner;
            depth += 1;
        }
        assert_eq!(depth, MOST_DEPTH);
    }

    #[test]
    fn lists_count_as_the_slide_says() {
        assert_eq!(counted(3, "arabicPeriod"), "3.");
        assert_eq!(counted(3, "alphaLcParenR"), "c)");
        assert_eq!(counted(4, "romanUcParenBoth"), "(IV)");
        assert_eq!(counted(2, "alphaUcPeriod"), "B.");
        assert_eq!(counted(7, "arabicPlain"), "7");
        assert_eq!(counted(7, "something"), "7.");
    }

    #[test]
    fn a_sign_from_a_font_of_symbols_becomes_one_any_font_has() {
        assert_eq!(bullet_sign("\u{2022}", Some("Arial")), "\u{2022}");
        assert_eq!(bullet_sign("\u{a7}", Some("Wingdings")), "\u{25aa}");
        assert_eq!(bullet_sign("\u{fc}", Some("Wingdings")), "\u{2713}");
        assert_eq!(bullet_sign("\u{f0b7}", Some("Symbol")), "\u{2022}");
        assert_eq!(bullet_sign("\u{f0a7}", None), "\u{25aa}");
        assert_eq!(bullet_sign("\u{2013}", None), "\u{2013}");
        assert_eq!(bullet_sign("", None), "");
    }

    #[test]
    fn text_told_to_shrink_is_made_to_fit_its_box() {
        let line = |words: &str, size: f32| Paragraph {
            runs: vec![Run {
                text: words.into(),
                size,
                ..Run::default()
            }],
            leading: 1.2,
            size,
            before: 10.,
            ..Paragraph::default()
        };
        let mut text = Text {
            paragraphs: vec![line("One", 40.), line("Two", 40.), line("Three", 40.)],
            wraps: true,
            ..Text::default()
        };
        // Three lines of 48 and 10 before each: 174 with the insets of 7.2.
        let fits = text.clone();
        text.shrink_into(400., 190.);
        assert_eq!(text, fits);
        text.shrink_into(400., 100.);
        let size = text.paragraphs[0].runs[0].size;
        assert!((20. ..40.).contains(&size), "{size}");
        assert_eq!(text.paragraphs[0].size, size);
        assert_eq!(text.paragraphs[0].before, 10. * size / 40.);
        assert!(text.tall_at(400. - 14.4, 1.) <= 100. - 7.2);
        // A long line counts the lines it wraps into, and nothing goes
        // below a quarter.
        let mut long = Text {
            paragraphs: vec![line(&"word ".repeat(400), 40.)],
            wraps: true,
            ..Text::default()
        };
        long.shrink_into(400., 100.);
        assert_eq!(long.paragraphs[0].runs[0].size, 10.);
    }

    #[test]
    fn a_picture_file_is_listed_once_at_its_widest() {
        let mut deck = Deck::default();
        let none = [0.; 4];
        assert_eq!(deck.picture("ppt/media/a.png", none, 0.25), 0);
        assert_eq!(deck.picture("ppt/media/b.png", none, 0.5), 1);
        assert_eq!(deck.picture("ppt/media/a.png", none, 0.75), 0);
        assert_eq!(deck.picture("ppt/media/a.png", [0.1, 0., 0., 0.], 9.), 2);
        assert_eq!(deck.pictures[0].share, 0.75);
        assert_eq!(deck.pictures[2].share, 1.);
    }

    fn sheet(bytes: usize) -> Arc<RenderImage> {
        let pixels = RgbaImage::new((bytes / 4) as u32, 1);
        Arc::new(RenderImage::new([image::Frame::new(pixels)]))
    }

    #[test]
    fn pictures_far_from_the_view_are_let_go() {
        let mut made = Made::new(6, 6);
        made.shared = false;
        let mut show = shown(made);
        settle(&mut show);
        assert!(show.begin((400., 300.)));
        assert!(!show.begin((400., 300.)));
        show.want(0);
        show.want(1);
        assert_eq!(show.next(), Some(0));
        let third = PICTURES_BYTES / 3;
        assert!(show.take(0, 1., Some(sheet(third))).is_empty());
        assert_eq!(show.next(), Some(1));
        // One that cannot be decoded is not asked for again.
        assert!(show.take(1, 1., None).is_empty());
        assert_eq!(show.next(), None);

        show.begin((400., 300.));
        show.want(2);
        show.want(3);
        assert!(show.take(2, 1., Some(sheet(third))).is_empty());
        assert!(show.take(3, 1., Some(sheet(third))).is_empty());
        show.begin((400., 300.));
        show.want(4);
        show.want(3);
        // Over the allowance: the one wanted longest ago goes first, and
        // what the list shows stays.
        assert_eq!(show.take(4, 1., Some(sheet(third))).len(), 1);
        assert!(show.picture(0).is_none());
        assert!(show.picture(2).is_some() && show.picture(3).is_some());
        assert_eq!(show.take(4, 1., Some(sheet(third * 2))).len(), 2);
        assert!(show.picture(3).is_some() && show.picture(4).is_some());
        assert_eq!(show.pictures().len(), 2);
    }

    #[test]
    fn a_picture_a_later_slide_draws_wider_is_decoded_again() {
        let mut show = shown(Made::new(40, 40));
        settle(&mut show);
        show.begin((400., 300.));
        show.want(0);
        assert_eq!(show.next(), Some(0));
        let share = show.file(0).unwrap().share;
        show.take(0, share, Some(sheet(400)));
        show.take(1, 0.5, Some(sheet(400)));
        assert_eq!(show.next(), None);
        show.look((30, 31));
        settle(&mut show);
        show.begin((400., 300.));
        show.want(30);
        // What there is of it is drawn meanwhile.
        assert!(show.picture(0).is_some());
        assert_eq!(show.next(), Some(0));
        let share = show.file(0).unwrap().share;
        assert_eq!(show.take(0, share, Some(sheet(800))).len(), 1);
        // The picture of its own is the first found since the start.
        assert_eq!(show.next(), Some(AHEAD + 2));
    }

    #[test]
    fn a_picture_is_cut_and_kept_no_larger_than_it_shows() {
        let mut source = RgbaImage::new(400, 200);
        for (x, _, pixel) in source.enumerate_pixels_mut() {
            *pixel = image::Rgba([if x < 200 { 255 } else { 0 }, 0, 9, 255]);
        }
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(source)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        let whole = PictureFile {
            part: String::new(),
            crop: [0.; 4],
            share: 1.,
        };
        let kept = drawn(&bytes, &whole).unwrap();
        assert_eq!((kept.width(), kept.height()), (400, 200));
        // Blue first: the red of the file is the third of four.
        assert_eq!(kept.get_pixel(0, 0).0, [9, 0, 255, 255]);
        let half = PictureFile {
            crop: [0.5, 0., 0., 0.5],
            share: 0.05,
            ..whole
        };
        let kept = drawn(&bytes, &half).unwrap();
        assert_eq!((kept.width(), kept.height()), (96, 48));
        assert_eq!(kept.get_pixel(0, 0).0, [9, 0, 0, 255]);
        assert!(drawn(b"not a picture", &half).is_none());
    }

    /// A presentation of so many slides, found `step` at a time. Each says
    /// its number, and draws a picture all of them share and one of its
    /// own.
    struct Made {
        slides: usize,
        step: usize,
        found: usize,
        /// The file has more slides than these.
        cut: bool,
        /// How long the text of each slide is.
        letters: usize,
        /// Every slide draws one picture that is the same for all.
        shared: bool,
        /// The slides that were read, in the order they were.
        read: Arc<Mutex<Vec<usize>>>,
    }

    impl Made {
        fn new(slides: usize, step: usize) -> Self {
            Made {
                slides,
                step,
                found: 0,
                cut: false,
                letters: 4,
                shared: true,
                read: Arc::default(),
            }
        }
    }

    impl Reader for Made {
        fn size(&self) -> (f32, f32) {
            (960., 540.)
        }

        fn find(&mut self) -> (usize, Option<bool>) {
            self.found = (self.found + self.step).min(self.slides);
            (self.found, (self.found == self.slides).then_some(!self.cut))
        }

        fn slide(&mut self, index: usize, deck: &mut Deck) -> Slide {
            self.read.lock().unwrap().push(index);
            // One slide draws the picture of all much wider.
            let share = if index == 30 { 0.9 } else { 0.2 };
            let own = |deck: &mut Deck| deck.picture(&format!("media/{index}.png"), [0.; 4], 0.5);
            let ground = if self.shared {
                deck.picture("media/all.png", [0.; 4], share)
            } else {
                own(deck)
            };
            let own = own(deck);
            let run = Run {
                text: format!("{index:0>width$}", width = self.letters),
                ..Run::default()
            };
            let text = Text {
                paragraphs: vec![Paragraph {
                    runs: vec![run],
                    ..Paragraph::default()
                }],
                ..Text::default()
            };
            Slide {
                ground: Fill::Picture(ground),
                shapes: vec![Shape {
                    fill: Fill::Picture(own),
                    inside: Inside::Text(text),
                    ..Shape::default()
                }],
            }
        }
    }

    /// Starts a thread on a presentation, as the window does.
    fn started(made: Made) -> Asked {
        let asked = Asked::default();
        let feed = asked.0.clone();
        std::thread::spawn(move || {
            let _ends = feed::Ends(&*feed);
            let mut made = made;
            serve(&mut made, &feed);
        });
        asked
    }

    fn shown(made: Made) -> Show {
        let asked = started(made);
        let never = AtomicBool::new(false);
        assert!(matches!(asked.0.first(&never), feed::First::Ready));
        Show::new(asked)
    }

    /// Takes what comes until nothing more is waited for.
    fn settle(show: &mut Show) {
        for _ in 0..10_000 {
            show.gain();
            if !show.waiting() {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("the slides never came");
    }

    fn read_of(show: &Show) -> Vec<usize> {
        (0..show.count())
            .filter(|index| show.slide(*index).is_some())
            .collect()
    }

    /// What a slide says, and the files of the pictures it draws with how
    /// wide each is drawn.
    fn told(slide: &Slide, files: &[PictureFile]) -> (String, Vec<(String, f32)>) {
        let said = match &slide.shapes[0].inside {
            Inside::Text(text) => text.paragraphs[0].runs[0].text.clone(),
            _ => String::new(),
        };
        let pictures = slide
            .pictures()
            .map(|index| (files[index].part.clone(), files[index].share))
            .collect();
        (said, pictures)
    }

    #[test]
    fn the_slides_next_to_read_are_those_in_view_and_then_those_around_it() {
        let none = |_: usize| false;
        assert_eq!(next((0, 0), 0, none), None);
        assert_eq!(next((0, 1), 40, none), Some(0));
        assert_eq!(next((0, 1), 40, |index| index < 2), Some(2));
        // After the view before before it, one step at a time.
        assert_eq!(
            next((10, 11), 40, |index| (10..=12).contains(&index)),
            Some(9)
        );
        assert_eq!(
            next((10, 11), 40, |index| (9..=12).contains(&index)),
            Some(13)
        );
        // No further than a few slides, and no further than there are.
        let near = |index: usize| (10 - AHEAD..=11 + AHEAD).contains(&index);
        assert_eq!(next((10, 11), 40, near), None);
        assert_eq!(next((38, 90), 40, |index| index >= 38 - AHEAD), None);
        assert_eq!(next((90, 95), 40, none), Some(39));
    }

    #[test]
    fn slides_read_as_the_view_moves_are_the_slides_read_in_one_go() {
        let in_one_go = whole(&mut Made::new(40, 40));
        let made = Made::new(40, 7);
        let log = made.read.clone();
        let mut show = shown(made);
        settle(&mut show);
        // The length of the list is known, and only its start is read.
        assert_eq!((show.count(), show.whole), (40, Some(true)));
        assert_eq!(read_of(&show), (0..=AHEAD).collect::<Vec<_>>());
        assert_eq!(*log.lock().unwrap(), (0..=AHEAD).collect::<Vec<_>>());
        let files_then: Vec<String> = show.files.iter().map(|file| file.part.clone()).collect();
        assert_eq!(files_then.len(), AHEAD + 2);
        assert_eq!(show.files[0].share, 0.2);

        // A jump far ahead reads what is there, not what was passed over.
        show.look((30, 31));
        settle(&mut show);
        assert_eq!(read_of(&show).len(), (AHEAD + 1) + (2 + 2 * AHEAD));
        assert!(show.slide(15).is_none() && show.slide(39).is_some());
        assert_eq!(
            log.lock().unwrap()[AHEAD + 1..AHEAD + 6],
            [30, 31, 32, 29, 33]
        );
        // The pictures found before keep their places, and the one a later
        // slide draws wider says so.
        let files_now: Vec<String> = show.files.iter().map(|file| file.part.clone()).collect();
        assert_eq!(files_now[..files_then.len()], files_then);
        assert_eq!(show.files[0].share, 0.9);

        show.look((12, 13));
        settle(&mut show);
        assert_eq!(read_of(&show), (0..40).collect::<Vec<_>>());
        // No slide was read twice.
        assert_eq!(log.lock().unwrap().len(), 40);
        for (index, slide) in in_one_go.slides.iter().enumerate() {
            assert_eq!(
                told(show.slide(index).unwrap(), &show.files),
                told(slide, &in_one_go.pictures)
            );
        }
        assert_eq!(show.files.len(), in_one_go.pictures.len());
    }

    #[test]
    fn a_presentation_let_go_in_the_middle_is_read_no_further() {
        // While its slides are still being found.
        let made = Made::new(1_000_000, 1);
        let log = made.read.clone();
        let asked = started(made);
        let feed = asked.0.clone();
        let never = AtomicBool::new(false);
        assert!(matches!(asked.0.first(&never), feed::First::Ready));
        drop(asked);
        let mut over = false;
        for _ in 0..10_000 {
            over = feed.take(|_, over| over).unwrap_or(over);
            if over {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(over);
        assert!(log.lock().unwrap().len() <= AHEAD + 1);
        // A wait for its first slides that is given up lets it go too.
        let slow = Feed::default();
        assert!(matches!(
            slow.first(&AtomicBool::new(true)),
            feed::First::Stopped
        ));
        let mut made = Made::new(40, 40);
        serve(&mut made, &slow);
        assert!(made.read.lock().unwrap().is_empty());
    }

    #[test]
    fn a_presentation_shorter_than_its_start_is_whole_and_an_empty_one_says_so() {
        let mut short = shown(Made::new(2, 1));
        settle(&mut short);
        assert_eq!((read_of(&short), short.whole), (vec![0, 1], Some(true)));
        // The view is never asked beyond the slides there are.
        short.look((5, 9));
        settle(&mut short);
        assert_eq!(short.count(), 2);

        let mut cut = Made::new(6, 6);
        cut.cut = true;
        let mut cut = shown(cut);
        settle(&mut cut);
        assert_eq!((cut.count(), cut.whole), (6, Some(false)));

        let empty = started(Made::new(0, 1));
        let never = AtomicBool::new(false);
        assert!(matches!(
            empty.0.first(&never),
            feed::First::Failed(NO_SLIDES)
        ));
    }

    #[test]
    fn the_slides_furthest_from_the_view_are_let_go_and_read_again() {
        let slides = MOST_HELD + 200;
        let made = Made::new(slides, slides);
        let log = made.read.clone();
        let mut show = shown(made);
        for top in (0..slides).step_by(AHEAD) {
            show.look((top, top + 1));
            settle(&mut show);
        }
        assert_eq!(read_of(&show), (200..slides).collect::<Vec<_>>());
        assert_eq!(show.letters, MOST_HELD * 4);
        let pictures = show.files.len();
        show.look((0, 1));
        settle(&mut show);
        assert_eq!(told(show.slide(0).unwrap(), &show.files).0, "0000");
        assert_eq!(read_of(&show).len(), MOST_HELD);
        // The other end of the presentation is now the furthest.
        assert!(show.slide(slides - 1).is_none() && show.slide(200).is_some());
        assert_eq!(
            log.lock()
                .unwrap()
                .iter()
                .filter(|read| **read == 0)
                .count(),
            2
        );
        // A slide read again finds its pictures where they were.
        assert_eq!(show.files.len(), pictures);

        // Long texts count before the slides do. Those around the view
        // stay whatever they hold.
        let mut wordy = Made::new(40, 40);
        wordy.letters = MOST_LETTERS / 8;
        let mut wordy = shown(wordy);
        settle(&mut wordy);
        assert_eq!(read_of(&wordy), (0..=AHEAD).collect::<Vec<_>>());
        wordy.look((30, 31));
        settle(&mut wordy);
        assert_eq!(read_of(&wordy), (30 - AHEAD..40).collect::<Vec<_>>());
    }
}
