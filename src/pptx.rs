//! A PowerPoint presentation (pptx) as slides. Without GPUI.
//!
//! A slide says little itself: where a title is, how large its text is and
//! in which colour come from its layout, the master of that layout and the
//! theme of that master. Each of the three is read once into what it says
//! and leaves unsaid, and a slide is settled from them: its own words win,
//! then the layout, then the master, then the presentation.
//!
//! Left out: charts, SmartArt, shapes that are neither a box nor an ellipse
//! nor a straight line, turned shapes, effects, animations and notes.

use std::{
    collections::HashMap,
    fs::File,
    io::{BufReader, Seek},
    path::Path,
    rc::Rc,
};

use crate::{
    ooxml::{Package, decodable},
    slides::{
        Align, Anchor, Bullet, Cell, Deck, Element, Fill, Frame, Inside, MOST_PARAGRAPHS,
        MOST_SHAPES, MOST_SLIDES, MOST_TABLE_COLUMNS, MOST_TABLE_ROWS, Paragraph, Reader, Round,
        Row, Run, Shape, Slide, Table, Text, WHITE, bullet_sign, counted, family_here,
    },
};

/// A length of Office in points: 12,700 of its units make one.
fn points(element: &Element, name: &str) -> Option<f32> {
    element
        .number::<f64>(name)
        .filter(|units| units.is_finite())
        .map(|units| (units / 12_700.) as f32)
}

/// A share written in thousandths of a percent.
fn share(element: &Element, name: &str) -> Option<f32> {
    element
        .number::<f32>(name)
        .filter(|share| share.is_finite())
        .map(|share| share / 100_000.)
}

// Colours.

/// The colours of a theme, in the order they are kept.
const THEME: [&str; 12] = [
    "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6",
    "hlink", "folHlink",
];
/// The names a slide calls them by, which the map of its master leads to
/// the ones above.
const MAPPED: [&str; 12] = [
    "bg1", "tx1", "bg2", "tx2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6",
    "hlink", "folHlink",
];
const USUAL_MAP: [usize; 12] = [1, 0, 3, 2, 4, 5, 6, 7, 8, 9, 10, 11];
const TEXT_1: usize = 1;
const LINK: usize = 10;

#[derive(Clone, Debug, PartialEq)]
enum Ink {
    /// `0xRRGGBB`.
    Plain(u32),
    Theme(usize),
    Mapped(usize),
    /// The colour of whatever uses the style this one is written in.
    Holder,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Alpha,
    LumMod,
    LumOff,
    Tint,
    Shade,
    SatMod,
}

/// A colour as the file writes it, before the theme and the map say which
/// it is.
#[derive(Clone, Debug, PartialEq)]
struct Paint {
    ink: Ink,
    changes: Vec<(Change, f32)>,
}

impl Paint {
    fn mapped(index: usize) -> Paint {
        Paint {
            ink: Ink::Mapped(index),
            changes: Vec::new(),
        }
    }

    fn with(mut self, change: Change, by: f32) -> Paint {
        self.changes.push((change, by));
        self
    }
}

fn hex(text: &str) -> Option<u32> {
    let text = text.trim().trim_start_matches('#');
    (text.len() == 6)
        .then(|| u32::from_str_radix(text, 16).ok())
        .flatten()
}

fn named_colour(name: &str) -> Option<u32> {
    Some(match name {
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        "red" => 0xFF0000,
        "green" => 0x008000,
        "blue" => 0x0000FF,
        "yellow" => 0xFFFF00,
        "cyan" | "aqua" => 0x00FFFF,
        "magenta" | "fuchsia" => 0xFF00FF,
        "gray" | "grey" => 0x808080,
        "ltGray" | "ltGrey" | "lightGray" => 0xD3D3D3,
        "dkGray" | "dkGrey" | "darkGray" => 0xA9A9A9,
        "silver" => 0xC0C0C0,
        "orange" => 0xFFA500,
        "navy" => 0x000080,
        "maroon" => 0x800000,
        "purple" => 0x800080,
        "teal" => 0x008080,
        "olive" => 0x808000,
        "lime" => 0x00FF00,
        "brown" => 0xA52A2A,
        "pink" => 0xFFC0CB,
        "gold" => 0xFFD700,
        _ => return None,
    })
}

fn paint_of(element: &Element) -> Option<Paint> {
    let value = element.get("val");
    let ink = match element.name {
        "a:srgbClr" => Ink::Plain(hex(&value?)?),
        "a:sysClr" => Ink::Plain(
            element
                .get("lastClr")
                .and_then(|last| hex(&last))
                .unwrap_or(match value.as_deref() {
                    Some("window") => 0xFFFFFF,
                    _ => 0x000000,
                }),
        ),
        "a:prstClr" => Ink::Plain(named_colour(&value?)?),
        "a:scrgbClr" => {
            let part = |name: &str| {
                (share(element, name).unwrap_or(0.).clamp(0., 1.) * 255.).round() as u32
            };
            Ink::Plain(part("r") << 16 | part("g") << 8 | part("b"))
        }
        "a:schemeClr" => {
            let value = value?;
            if value == "phClr" {
                Ink::Holder
            } else if let Some(index) = MAPPED.iter().position(|name| *name == value) {
                Ink::Mapped(index)
            } else {
                Ink::Theme(THEME.iter().position(|name| *name == value)?)
            }
        }
        _ => return None,
    };
    let changes = element
        .elements()
        .filter_map(|change| {
            let kind = match change.name {
                "a:alpha" => Change::Alpha,
                "a:lumMod" => Change::LumMod,
                "a:lumOff" => Change::LumOff,
                "a:tint" => Change::Tint,
                "a:shade" => Change::Shade,
                "a:satMod" => Change::SatMod,
                _ => return None,
            };
            Some((kind, share(change, "val")?))
        })
        .collect();
    Some(Paint { ink, changes })
}

/// The colour written inside an element: the fill of a shape, a stop of a
/// gradient, the reference of a style.
fn paint_in(element: &Element) -> Option<Paint> {
    element.elements().find_map(paint_of)
}

fn to_hsl([red, green, blue]: [f32; 3]) -> [f32; 3] {
    let most = red.max(green).max(blue);
    let least = red.min(green).min(blue);
    let light = (most + least) / 2.;
    let spread = most - least;
    if spread < 1e-6 {
        return [0., 0., light];
    }
    let saturation = spread / (1. - (2. * light - 1.).abs()).max(1e-6);
    let hue = if most == red {
        ((green - blue) / spread).rem_euclid(6.)
    } else if most == green {
        (blue - red) / spread + 2.
    } else {
        (red - green) / spread + 4.
    };
    [hue * 60., saturation.min(1.), light]
}

fn from_hsl([hue, saturation, light]: [f32; 3]) -> [f32; 3] {
    let chroma = (1. - (2. * light - 1.).abs()) * saturation;
    let side = chroma * (1. - ((hue / 60.).rem_euclid(2.) - 1.).abs());
    let (red, green, blue) = match (hue / 60.) as u32 {
        0 => (chroma, side, 0.),
        1 => (side, chroma, 0.),
        2 => (0., chroma, side),
        3 => (0., side, chroma),
        4 => (side, 0., chroma),
        _ => (chroma, 0., side),
    };
    let least = light - chroma / 2.;
    [red + least, green + least, blue + least]
}

/// A colour of `0xRRGGBB` after what the file does to it, as `0xRRGGBBAA`.
fn changed(colour: u32, changes: &[(Change, f32)]) -> u32 {
    let mut parts = [16, 8, 0].map(|by| ((colour >> by) & 0xff) as f32 / 255.);
    let mut alpha = 1.;
    for &(change, by) in changes {
        match change {
            Change::Alpha => alpha = by.clamp(0., 1.),
            Change::Tint => parts = parts.map(|part| part * by + (1. - by)),
            Change::Shade => parts = parts.map(|part| part * by),
            Change::LumMod | Change::LumOff | Change::SatMod => {
                let mut hsl = to_hsl(parts);
                match change {
                    Change::LumMod => hsl[2] = (hsl[2] * by).clamp(0., 1.),
                    Change::LumOff => hsl[2] = (hsl[2] + by).clamp(0., 1.),
                    _ => hsl[1] = (hsl[1] * by).clamp(0., 1.),
                }
                parts = from_hsl(hsl);
            }
        }
    }
    let [red, green, blue] = parts.map(|part| (part.clamp(0., 1.) * 255.).round() as u32);
    red << 24 | green << 16 | blue << 8 | (alpha * 255.).round() as u32
}

#[derive(Clone, Debug, PartialEq)]
struct Theme {
    colours: [u32; 12],
    /// The families of headings and of everything else.
    major: Option<String>,
    minor: Option<String>,
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            colours: [
                0x000000, 0xFFFFFF, 0x44546A, 0xE7E6E6, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000,
                0x5B9BD5, 0x70AD47, 0x0563C1, 0x954F72,
            ],
            major: None,
            minor: None,
        }
    }
}

fn theme(xml: &str) -> Theme {
    let tree = Element::parse(xml);
    let mut theme = Theme::default();
    if let Some(scheme) = tree.find("a:clrScheme") {
        for (index, name) in THEME.iter().enumerate() {
            let plain = scheme
                .child(&format!("a:{name}"))
                .and_then(paint_in)
                .and_then(|paint| match paint.ink {
                    Ink::Plain(colour) => Some(colour),
                    _ => None,
                });
            if let Some(colour) = plain {
                theme.colours[index] = colour;
            }
        }
    }
    let family = |name: &str| {
        tree.find(name)
            .and_then(|font| font.child("a:latin"))
            .and_then(|latin| latin.get("typeface"))
            .map(|family| family.into_owned())
            .filter(|family| !family.is_empty())
    };
    theme.major = family("a:majorFont");
    theme.minor = family("a:minorFont");
    theme
}

/// Which colour of the theme each name of a slide leads to.
fn map_of(element: &Element) -> [usize; 12] {
    let mut map = USUAL_MAP;
    for (index, name) in MAPPED.iter().enumerate() {
        if let Some(place) = element
            .get(name)
            .and_then(|to| THEME.iter().position(|name| *name == to))
        {
            map[index] = place;
        }
    }
    map
}

#[derive(Clone)]
struct Palette {
    theme: [u32; 12],
    map: [usize; 12],
}

impl Palette {
    fn colour(&self, paint: &Paint, holder: Option<u32>) -> u32 {
        let plain = match paint.ink {
            Ink::Plain(colour) => colour,
            Ink::Theme(index) => self.theme[index],
            Ink::Mapped(index) => self.theme[self.map[index]],
            Ink::Holder => holder.map_or(0, |colour| colour >> 8),
        };
        let colour = changed(plain, &paint.changes);
        // What uses a style may be see-through itself.
        match (&paint.ink, holder) {
            (Ink::Holder, Some(holder)) if holder & 0xff != 0xff => {
                (colour & !0xff) | ((colour & 0xff) * (holder & 0xff) / 0xff)
            }
            _ => colour,
        }
    }
}

// What a text says about itself, and what it leaves to the next one up.

#[derive(Clone, Debug, Default, PartialEq)]
struct Letters {
    size: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    struck: Option<bool>,
    capitals: Option<bool>,
    paint: Option<Paint>,
    family: Option<String>,
    link: bool,
}

/// Takes from `$below` what `$own` leaves unsaid.
macro_rules! under {
    ($own:expr, $below:expr, $($field:ident),+) => {
        $(if $own.$field.is_none() {
            $own.$field.clone_from(&$below.$field);
        })+
    };
}

impl Letters {
    fn under(&mut self, below: &Letters) {
        under!(
            self, below, size, bold, italic, underline, struck, capitals, paint, family
        );
    }
}

fn letters(element: &Element) -> Letters {
    Letters {
        size: element
            .number::<f32>("sz")
            .filter(|size| size.is_finite() && *size > 0.)
            .map(|size| size / 100.),
        bold: element.on("b"),
        italic: element.on("i"),
        underline: element.get("u").map(|line| line != "none"),
        struck: element.get("strike").map(|line| line != "noStrike"),
        capitals: element.get("cap").map(|capitals| capitals != "none"),
        paint: element.child("a:solidFill").and_then(paint_in).or_else(|| {
            element
                .path(&["a:gradFill", "a:gsLst", "a:gs"])
                .and_then(paint_in)
        }),
        family: element
            .child("a:latin")
            .and_then(|latin| latin.get("typeface"))
            .map(|family| family.into_owned()),
        link: element.child("a:hlinkClick").is_some(),
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Space {
    /// A share of the height of a line.
    Share(f32),
    Points(f32),
}

fn space(element: Option<&Element>) -> Option<Space> {
    let element = element?;
    if let Some(by) = element.child("a:spcPct") {
        share(by, "val").map(Space::Share)
    } else {
        let points = element.child("a:spcPts")?.number::<f32>("val")?;
        points.is_finite().then_some(Space::Points(points / 100.))
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Mark {
    None,
    Sign(String),
    /// How it counts, and from where.
    Count(String, u64),
}

/// What a paragraph at one level of a list is like.
#[derive(Clone, Debug, Default, PartialEq)]
struct Level {
    align: Option<Align>,
    left: Option<f32>,
    indent: Option<f32>,
    leading: Option<Space>,
    before: Option<Space>,
    after: Option<Space>,
    mark: Option<Mark>,
    mark_paint: Option<Paint>,
    mark_family: Option<String>,
    mark_scale: Option<f32>,
    letters: Letters,
}

impl Level {
    fn under(&mut self, below: &Level) {
        under!(
            self,
            below,
            align,
            left,
            indent,
            leading,
            before,
            after,
            mark,
            mark_paint,
            mark_family,
            mark_scale
        );
        self.letters.under(&below.letters);
    }
}

fn level(element: &Element) -> Level {
    let mark = element.elements().find_map(|mark| match mark.name {
        "a:buNone" => Some(Mark::None),
        "a:buChar" => Some(Mark::Sign(mark.get("char").map(|sign| sign.into_owned())?)),
        "a:buBlip" => Some(Mark::Sign("\u{2022}".into())),
        "a:buAutoNum" => Some(Mark::Count(
            mark.get("type")
                .map_or_else(|| "arabicPeriod".into(), |kind| kind.into_owned()),
            mark.number("startAt").unwrap_or(1),
        )),
        _ => None,
    });
    Level {
        align: element.get("algn").map(|align| match &*align {
            "ctr" => Align::Centre,
            "r" => Align::Right,
            _ => Align::Left,
        }),
        left: points(element, "marL"),
        indent: points(element, "indent"),
        leading: space(element.child("a:lnSpc")),
        before: space(element.child("a:spcBef")),
        after: space(element.child("a:spcAft")),
        mark,
        mark_paint: element.child("a:buClr").and_then(paint_in),
        mark_family: element
            .child("a:buFont")
            .and_then(|font| font.get("typeface"))
            .map(|family| family.into_owned()),
        mark_scale: element
            .child("a:buSzPct")
            .and_then(|size| share(size, "val")),
        letters: element.child("a:defRPr").map(letters).unwrap_or_default(),
    }
}

const LEVELS: usize = 9;

/// The levels of a list, as a shape, a placeholder or a master gives them.
#[derive(Clone, Debug, PartialEq)]
struct List(Vec<Level>);

impl Default for List {
    fn default() -> Self {
        List(vec![Level::default(); LEVELS])
    }
}

fn list(element: Option<&Element>) -> List {
    let mut list = List::default();
    let Some(element) = element else {
        return list;
    };
    let all = element.child("a:defPPr").map(level);
    for (index, slot) in list.0.iter_mut().enumerate() {
        if let Some(said) = element.child(&format!("a:lvl{}pPr", index + 1)) {
            *slot = level(said);
        }
        if let Some(all) = &all {
            slot.under(all);
        }
    }
    list
}

/// Where the text of a shape stands in it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Room {
    anchor: Option<Anchor>,
    insets: [Option<f32>; 4],
    wraps: Option<bool>,
}

impl Room {
    fn under(&mut self, below: &Room) {
        under!(self, below, anchor, wraps);
        for (own, below) in self.insets.iter_mut().zip(below.insets) {
            *own = own.or(below);
        }
    }

    fn settled(&self, text: &mut Text) {
        text.anchor = self.anchor.unwrap_or_default();
        for (inset, said) in text.insets.iter_mut().zip(self.insets) {
            *inset = said.unwrap_or(*inset).max(0.);
        }
        text.wraps = self.wraps.unwrap_or(true);
    }
}

fn anchor(element: &Element, name: &str) -> Option<Anchor> {
    element.get(name).map(|anchor| match &*anchor {
        "ctr" => Anchor::Middle,
        "b" => Anchor::Bottom,
        _ => Anchor::Top,
    })
}

fn room(element: &Element, sides: [&str; 4]) -> Room {
    Room {
        anchor: anchor(element, "anchor"),
        insets: sides.map(|side| points(element, side)),
        wraps: element.get("wrap").map(|wrap| wrap != "none"),
    }
}

struct Words {
    text: String,
    letters: Letters,
    /// The number of the slide stands here, whatever the file wrote.
    number: bool,
}

struct Line {
    level: usize,
    own: Level,
    words: Vec<Words>,
    /// The size the end of the paragraph has, which an empty one is as tall
    /// as.
    end: Option<f32>,
}

struct Body {
    room: Room,
    list: List,
    lines: Vec<Line>,
    /// What PowerPoint made the text smaller and its lines closer by, for it
    /// to fit its shape.
    scale: f32,
    tighter: f32,
}

fn body(element: &Element) -> Body {
    let said = element.child("a:bodyPr");
    let fit = said.and_then(|said| said.child("a:normAutofit"));
    let lines = element
        .all("a:p")
        .take(MOST_PARAGRAPHS)
        .map(|paragraph| {
            let said = paragraph.child("a:pPr");
            let mut words = Vec::new();
            for piece in paragraph.elements() {
                let style = || piece.child("a:rPr").map(letters).unwrap_or_default();
                match piece.name {
                    "a:r" | "a:fld" => words.push(Words {
                        text: piece
                            .child("a:t")
                            .map(Element::text)
                            .unwrap_or_default()
                            .replace(['\u{b}', '\n'], " "),
                        letters: style(),
                        number: piece.get("type").as_deref() == Some("slidenum"),
                    }),
                    "a:br" => words.push(Words {
                        text: "\n".into(),
                        letters: style(),
                        number: false,
                    }),
                    _ => {}
                }
            }
            Line {
                level: said
                    .and_then(|said| said.number::<usize>("lvl"))
                    .unwrap_or(0)
                    .min(LEVELS - 1),
                own: said.map(level).unwrap_or_default(),
                words,
                end: paragraph
                    .child("a:endParaRPr")
                    .and_then(|end| letters(end).size),
            }
        })
        .collect();
    Body {
        room: said
            .map(|said| room(said, ["lIns", "tIns", "rIns", "bIns"]))
            .unwrap_or_default(),
        list: list(element.child("a:lstStyle")),
        lines,
        scale: fit
            .and_then(|fit| share(fit, "fontScale"))
            .filter(|scale| (0.1..=1.).contains(scale))
            .unwrap_or(1.),
        tighter: fit
            .and_then(|fit| share(fit, "lnSpcReduction"))
            .filter(|tighter| (0. ..=0.5).contains(tighter))
            .unwrap_or(0.),
    }
}

// The shapes of a slide, a layout or a master, as each says them.

#[derive(Clone, Debug, PartialEq)]
enum RawFill {
    None,
    Solid(Paint),
    Blend(Paint, Paint, f32),
    /// A picture of the zip, and what is cut off its sides.
    Picture(String, [f32; 4]),
}

#[derive(Clone, Debug, PartialEq)]
struct RawLine {
    none: bool,
    paint: Option<Paint>,
    width: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Box,
    /// Corners round by this share of the shorter side.
    Round(f32),
    Ellipse,
    Line,
    Other,
}

struct RawCell {
    span: usize,
    /// Part of the cell at its left or above it.
    covered: bool,
    fill: Option<RawFill>,
    room: Room,
    body: Option<Body>,
}

struct RawTable {
    columns: Vec<f32>,
    rows: Vec<(f32, Vec<RawCell>)>,
    style: Option<String>,
    first_row: bool,
    last_row: bool,
    first_column: bool,
    last_column: bool,
    bands: bool,
}

/// The kind of a placeholder and its number, by which a slide finds the one
/// of its layout that it stands for.
#[derive(Clone, Debug, PartialEq)]
struct Holder {
    kind: String,
    index: u32,
}

impl Holder {
    /// The kind of placeholder of a master it takes after.
    fn family(&self) -> &str {
        match self.kind.as_str() {
            "title" | "ctrTitle" => "title",
            "dt" | "ftr" | "sldNum" | "hdr" => &self.kind,
            _ => "body",
        }
    }
}

#[derive(Default)]
struct Raw {
    holder: Option<Holder>,
    frame: Option<Frame>,
    form: Option<Form>,
    fill: Option<RawFill>,
    line: Option<RawLine>,
    /// What the style of the shape gives where the shape says nothing: its
    /// fill, its outline with a width, and the colour of its text.
    style_fill: Option<Paint>,
    style_line: Option<(Paint, f32)>,
    style_text: Option<Paint>,
    body: Option<Body>,
    table: Option<RawTable>,
    picture: bool,
}

/// How the children of a group are moved and scaled into the slide.
#[derive(Clone, Copy)]
struct Shift {
    scale: (f32, f32),
    offset: (f32, f32),
}

const STILL: Shift = Shift {
    scale: (1., 1.),
    offset: (0., 0.),
};

fn pair(element: Option<&Element>, across: &str, down: &str) -> Option<(f32, f32)> {
    let element = element?;
    Some((points(element, across)?, points(element, down)?))
}

fn frame_of(transform: &Element, shift: Shift) -> Option<Frame> {
    let (x, y) = pair(transform.child("a:off"), "x", "y")?;
    let (w, h) = pair(transform.child("a:ext"), "cx", "cy")?;
    let frame = Frame {
        x: x * shift.scale.0 + shift.offset.0,
        y: y * shift.scale.1 + shift.offset.1,
        w: w * shift.scale.0,
        h: h * shift.scale.1,
    };
    frame.sound().then_some(frame)
}

/// The shift of a group inside the shift of what the group is in.
fn shift_of(transform: &Element, outer: Shift) -> Shift {
    let offset = pair(transform.child("a:off"), "x", "y").unwrap_or((0., 0.));
    let extent = pair(transform.child("a:ext"), "cx", "cy");
    let child_offset = pair(transform.child("a:chOff"), "x", "y").unwrap_or(offset);
    let child_extent = pair(transform.child("a:chExt"), "cx", "cy");
    let by = |own: f32, child: f32| {
        if own > 0. && child > 0. {
            own / child
        } else {
            1.
        }
    };
    let scale = match (extent, child_extent) {
        (Some(own), Some(child)) => (by(own.0, child.0), by(own.1, child.1)),
        _ => (1., 1.),
    };
    Shift {
        scale: (outer.scale.0 * scale.0, outer.scale.1 * scale.1),
        offset: (
            outer.offset.0 + outer.scale.0 * (offset.0 - child_offset.0 * scale.0),
            outer.offset.1 + outer.scale.1 * (offset.1 - child_offset.1 * scale.1),
        ),
    }
}

/// The picture a fill or a picture shape points at, when it is in the file
/// and of a kind that is decoded.
fn blip(element: &Element, relations: &HashMap<String, String>) -> Option<RawFill> {
    let embedded = element.child("a:blip")?.get("r:embed")?;
    let part = relations.get(&*embedded)?;
    if !decodable(part) {
        return None;
    }
    let crop = element.child("a:srcRect").map_or([0.; 4], |cut| {
        ["l", "t", "r", "b"].map(|side| share(cut, side).unwrap_or(0.).clamp(0., 1.))
    });
    Some(RawFill::Picture(part.clone(), crop))
}

fn blend(element: &Element) -> Option<RawFill> {
    let mut stops: Vec<(f32, Paint)> = element
        .child("a:gsLst")?
        .all("a:gs")
        .filter_map(|stop| Some((share(stop, "pos").unwrap_or(0.), paint_in(stop)?)))
        .collect();
    stops.sort_by(|one, other| one.0.total_cmp(&other.0));
    let first = stops.first()?.1.clone();
    let last = stops.last()?.1.clone();
    let angle = element
        .child("a:lin")
        .and_then(|line| line.number::<f32>("ang"))
        .filter(|angle| angle.is_finite())
        .map_or(90., |angle| angle / 60_000.);
    Some(RawFill::Blend(first, last, angle))
}

/// The fill an element says it has, if it says anything.
fn fill_in(element: &Element, relations: &HashMap<String, String>) -> Option<RawFill> {
    element.elements().find_map(|fill| match fill.name {
        "a:noFill" => Some(RawFill::None),
        "a:solidFill" => paint_in(fill).map(RawFill::Solid),
        "a:gradFill" => blend(fill),
        "a:blipFill" => blip(fill, relations),
        "a:pattFill" => fill.child("a:bgClr").and_then(paint_in).map(RawFill::Solid),
        _ => None,
    })
}

fn line_in(element: &Element) -> Option<RawLine> {
    let line = element.child("a:ln")?;
    Some(RawLine {
        none: line.child("a:noFill").is_some(),
        paint: line.child("a:solidFill").and_then(paint_in).or_else(|| {
            line.path(&["a:gradFill", "a:gsLst", "a:gs"])
                .and_then(paint_in)
        }),
        width: points(line, "w"),
    })
}

fn form_of(properties: &Element) -> Option<Form> {
    if properties.child("a:custGeom").is_some() {
        return Some(Form::Other);
    }
    let preset = properties.child("a:prstGeom")?;
    Some(match preset.get("prst").as_deref() {
        Some("rect" | "flowChartProcess") => Form::Box,
        Some("roundRect" | "flowChartAlternateProcess") => Form::Round(
            preset
                .path(&["a:avLst", "a:gd"])
                .and_then(|guide| guide.get("fmla"))
                .and_then(|formula| formula.strip_prefix("val ")?.trim().parse::<f32>().ok())
                .map_or(1. / 6., |by| (by / 100_000.).clamp(0., 0.5)),
        ),
        Some("ellipse" | "flowChartConnector") => Form::Ellipse,
        Some("line" | "straightConnector1") => Form::Line,
        _ => Form::Other,
    })
}

fn shape(element: &Element, shift: Shift, relations: &HashMap<String, String>) -> Raw {
    let mut raw = Raw {
        picture: element.name == "p:pic",
        ..Raw::default()
    };
    raw.holder = element
        .elements()
        .find(|about| matches!(about.name, "p:nvSpPr" | "p:nvPicPr" | "p:nvCxnSpPr"))
        .and_then(|about| about.path(&["p:nvPr", "p:ph"]))
        .map(|holder| Holder {
            kind: holder
                .get("type")
                .map_or_else(|| "obj".into(), |kind| kind.into_owned()),
            index: holder.number("idx").unwrap_or(0),
        });
    if let Some(properties) = element.child("p:spPr") {
        raw.frame = properties
            .child("a:xfrm")
            .and_then(|transform| frame_of(transform, shift));
        raw.form = form_of(properties);
        raw.fill = fill_in(properties, relations);
        raw.line = line_in(properties);
    }
    if raw.picture {
        raw.fill = element
            .child("p:blipFill")
            .and_then(|fill| blip(fill, relations));
    }
    if element.name == "p:cxnSp" && raw.form.is_none() {
        raw.form = Some(Form::Line);
    }
    if let Some(style) = element.child("p:style") {
        let numbered = |name: &str| {
            style
                .child(name)
                .filter(|reference| reference.number::<u32>("idx").unwrap_or(0) > 0)
        };
        raw.style_fill = numbered("a:fillRef").and_then(paint_in);
        raw.style_line = numbered("a:lnRef").and_then(|reference| {
            let width = match reference.number::<u32>("idx") {
                Some(1) => 0.5,
                Some(3) => 1.5,
                _ => 1.,
            };
            Some((paint_in(reference)?, width))
        });
        raw.style_text = style.child("a:fontRef").and_then(paint_in);
    }
    raw.body = element.child("p:txBody").map(body);
    raw
}

fn table(element: &Element, relations: &HashMap<String, String>) -> RawTable {
    let said = element.child("a:tblPr");
    let on = |name: &str| said.and_then(|said| said.on(name)).unwrap_or(false);
    let columns = element
        .child("a:tblGrid")
        .map(|grid| {
            grid.all("a:gridCol")
                .take(MOST_TABLE_COLUMNS)
                .map(|column| points(column, "w").unwrap_or(0.).max(0.))
                .collect()
        })
        .unwrap_or_default();
    let rows = element
        .all("a:tr")
        .take(MOST_TABLE_ROWS)
        .map(|row| {
            let cells = row
                .all("a:tc")
                .take(MOST_TABLE_COLUMNS)
                .map(|cell| {
                    let said = cell.child("a:tcPr");
                    RawCell {
                        span: cell.number("gridSpan").unwrap_or(1).clamp(1, 64),
                        covered: cell.on("hMerge").unwrap_or(false),
                        fill: said.and_then(|said| fill_in(said, relations)),
                        room: said
                            .map(|said| room(said, ["marL", "marT", "marR", "marB"]))
                            .unwrap_or_default(),
                        body: cell.child("a:txBody").map(body),
                    }
                })
                .collect();
            (points(row, "h").unwrap_or(0.).max(0.), cells)
        })
        .collect();
    RawTable {
        columns,
        rows,
        style: said
            .and_then(|said| said.child("a:tableStyleId"))
            .map(|style| style.text().trim().to_ascii_uppercase()),
        first_row: on("firstRow"),
        last_row: on("lastRow"),
        first_column: on("firstCol"),
        last_column: on("lastCol"),
        bands: on("bandRow"),
    }
}

/// A table, or the picture that stands for something else: a sheet of
/// another program, an equation. A chart and a diagram give nothing.
fn graphic(element: &Element, shift: Shift, relations: &HashMap<String, String>) -> Option<Raw> {
    let frame = element
        .child("p:xfrm")
        .and_then(|transform| frame_of(transform, shift));
    let data = element.path(&["a:graphic", "a:graphicData"])?;
    if let Some(cells) = data.child("a:tbl") {
        return Some(Raw {
            frame,
            table: Some(table(cells, relations)),
            ..Raw::default()
        });
    }
    let mut raw = shape(data.find("p:pic")?, STILL, relations);
    raw.frame = frame.or(raw.frame);
    raw.holder = None;
    Some(raw)
}

fn gather(
    tree: &Element,
    shift: Shift,
    relations: &HashMap<String, String>,
    found: &mut Vec<Raw>,
    depth: usize,
) {
    for element in tree.elements() {
        if found.len() >= MOST_SHAPES {
            return;
        }
        match element.name {
            "p:sp" | "p:cxnSp" | "p:pic" => found.push(shape(element, shift, relations)),
            "p:graphicFrame" => found.extend(graphic(element, shift, relations)),
            "p:grpSp" if depth < 24 => {
                let inner = element
                    .path(&["p:grpSpPr", "a:xfrm"])
                    .map_or(shift, |transform| shift_of(transform, shift));
                gather(element, inner, relations, found, depth + 1);
            }
            // What a newer PowerPoint draws comes with what an older one
            // would draw in its place, which is a picture or plain shapes.
            "mc:AlternateContent" if depth < 24 => {
                let older = element
                    .child("mc:Fallback")
                    .filter(|older| older.elements().next().is_some());
                if let Some(chosen) = older.or_else(|| element.child("mc:Choice")) {
                    gather(chosen, shift, relations, found, depth + 1);
                }
            }
            _ => {}
        }
    }
}

/// A slide, a layout or a master, as it says itself.
#[derive(Default)]
struct Sheet {
    ground: Option<RawFill>,
    shapes: Vec<Raw>,
    map: Option<[usize; 12]>,
    /// Whether the shapes of what it is made from show on it.
    shows_master: bool,
    /// The text of titles, of bodies and of everything else. A master has
    /// them.
    title: List,
    body: List,
    other: List,
}

fn sheet(xml: &str, relations: &HashMap<String, String>) -> Sheet {
    let tree = Element::parse(xml);
    let Some(root) = tree.elements().next() else {
        return Sheet::default();
    };
    let inside = root.child("p:cSld");
    let ground = inside
        .and_then(|inside| inside.child("p:bg"))
        .and_then(|ground| {
            if let Some(said) = ground.child("p:bgPr") {
                fill_in(said, relations)
            } else {
                paint_in(ground.child("p:bgRef")?).map(RawFill::Solid)
            }
        });
    let mut shapes = Vec::new();
    if let Some(tree) = inside.and_then(|inside| inside.child("p:spTree")) {
        gather(tree, STILL, relations, &mut shapes, 0);
    }
    let styles = root.child("p:txStyles");
    let styled = |name: &str| list(styles.and_then(|styles| styles.child(name)));
    Sheet {
        ground,
        shapes,
        map: root
            .child("p:clrMap")
            .or_else(|| root.path(&["p:clrMapOvr", "a:overrideClrMapping"]))
            .map(map_of),
        shows_master: root.on("showMasterSp").unwrap_or(true),
        title: styled("p:titleStyle"),
        body: styled("p:bodyStyle"),
        other: styled("p:otherStyle"),
    }
}

// How a table looks, from the styles the file keeps for its tables.

#[derive(Clone, Default)]
struct Wash {
    fill: Option<Paint>,
    paint: Option<Paint>,
    bold: Option<bool>,
}

#[derive(Clone, Default)]
struct Look {
    whole: Wash,
    band: Wash,
    first_row: Wash,
    last_row: Wash,
    first_column: Wash,
    last_column: Wash,
    line: Option<Paint>,
}

/// The style PowerPoint gives a new table, which a file made by something
/// else names without carrying it: "Medium Style 2 - Accent 1".
const USUAL_LOOK: &str = "{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}";

fn usual_look() -> Look {
    const ACCENT: usize = 4;
    let head = Wash {
        fill: Some(Paint::mapped(ACCENT)),
        paint: Some(Paint::mapped(0)),
        bold: Some(true),
    };
    Look {
        whole: Wash {
            fill: Some(Paint::mapped(ACCENT).with(Change::Tint, 0.2)),
            paint: Some(Paint::mapped(TEXT_1)),
            bold: None,
        },
        band: Wash {
            fill: Some(Paint::mapped(ACCENT).with(Change::Tint, 0.4)),
            ..Wash::default()
        },
        first_row: head.clone(),
        last_row: head.clone(),
        first_column: head.clone(),
        last_column: head,
        line: Some(Paint::mapped(0)),
    }
}

fn looks(xml: &str) -> HashMap<String, Look> {
    let tree = Element::parse(xml);
    let Some(styles) = tree.child("a:tblStyleLst") else {
        return HashMap::new();
    };
    let wash = |style: &Element, name: &str| {
        let Some(part) = style.child(name) else {
            return Wash::default();
        };
        let text = part.child("a:tcTxStyle");
        Wash {
            fill: part
                .path(&["a:tcStyle", "a:fill", "a:solidFill"])
                .and_then(paint_in),
            paint: text.and_then(|text| {
                paint_in(text).or_else(|| text.child("a:fontRef").and_then(paint_in))
            }),
            bold: text.and_then(|text| text.get("b")).map(|bold| bold == "on"),
        }
    };
    styles
        .all("a:tblStyle")
        .take(64)
        .filter_map(|style| {
            let look = Look {
                whole: wash(style, "a:wholeTbl"),
                band: wash(style, "a:band1H"),
                first_row: wash(style, "a:firstRow"),
                last_row: wash(style, "a:lastRow"),
                first_column: wash(style, "a:firstCol"),
                last_column: wash(style, "a:lastCol"),
                line: style
                    .path(&["a:wholeTbl", "a:tcStyle", "a:tcBdr"])
                    .and_then(|sides| {
                        sides
                            .elements()
                            .find_map(|side| paint_in(side.path(&["a:ln", "a:solidFill"])?))
                    }),
            };
            Some((style.get("styleId")?.to_ascii_uppercase(), look))
        })
        .collect()
}

// A slide settled from what it, its layout and its master say.

struct Master {
    sheet: Sheet,
    theme: Theme,
}

struct Layout {
    sheet: Sheet,
    master: Option<Rc<Master>>,
}

/// The placeholder of a layout that one of a slide stands for: the one
/// with its number, or else the one of its kind.
fn in_layout<'a>(shapes: &'a [Raw], holder: &Holder) -> Option<&'a Raw> {
    let holders = || {
        shapes
            .iter()
            .filter_map(|raw| Some((raw, raw.holder.as_ref()?)))
    };
    holders()
        .find(|(_, other)| other.index == holder.index && other.family() == holder.family())
        .or_else(|| holders().find(|(_, other)| other.index == holder.index))
        .or_else(|| holders().find(|(_, other)| other.kind == holder.kind))
        .map(|(raw, _)| raw)
}

/// The placeholder of a master that one of a layout takes after: the one of
/// its kind, a centred title after the title and any content after the
/// body.
fn in_master<'a>(shapes: &'a [Raw], holder: &Holder) -> Option<&'a Raw> {
    let holders = || {
        shapes
            .iter()
            .filter_map(|raw| Some((raw, raw.holder.as_ref()?)))
    };
    holders()
        .find(|(_, other)| other.kind == holder.kind)
        .or_else(|| holders().find(|(_, other)| other.kind == holder.family()))
        .map(|(raw, _)| raw)
}

struct Scene<'a> {
    palette: Palette,
    theme: &'a Theme,
    /// What the presentation says of any text.
    usual: &'a List,
    master: Option<&'a Master>,
    looks: &'a HashMap<String, Look>,
    /// The number of the slide, from one.
    number: usize,
    width: f32,
}

impl Scene<'_> {
    fn fill(&self, fill: &RawFill, frame: &Frame, holder: Option<u32>, deck: &mut Deck) -> Fill {
        match fill {
            RawFill::None => Fill::None,
            RawFill::Solid(paint) => Fill::Solid(self.palette.colour(paint, holder)),
            RawFill::Blend(from, to, angle) => Fill::Blend(
                self.palette.colour(from, holder),
                self.palette.colour(to, holder),
                *angle,
            ),
            RawFill::Picture(part, crop) => {
                Fill::Picture(deck.picture(part, *crop, frame.w / self.width.max(1.)))
            }
        }
    }

    fn family(&self, said: Option<&str>) -> Option<std::sync::Arc<str>> {
        let family = match said {
            Some(family) if family.starts_with("+mj") => self.theme.major.as_deref(),
            Some(family) if family.starts_with("+mn") => self.theme.minor.as_deref(),
            Some(family) => Some(family),
            None => self.theme.minor.as_deref(),
        };
        family_here(family?)
    }

    /// The paragraphs of a body, each level taking what it leaves unsaid
    /// from the lists in `chain`, the nearest first.
    fn text(&self, body: &Body, chain: &[&List], room: &Room) -> Text {
        let mut text = Text::default();
        room.settled(&mut text);
        let mut counts = [0u64; LEVELS];
        for line in &body.lines {
            let mut level = line.own.clone();
            for list in chain {
                level.under(&list.0[line.level]);
            }
            let usual_size = level.letters.size.unwrap_or(18.);
            let runs: Vec<Run> = line
                .words
                .iter()
                .map(|words| {
                    let mut letters = words.letters.clone();
                    letters.under(&level.letters);
                    let mut text = if words.number {
                        self.number.to_string()
                    } else {
                        words.text.clone()
                    };
                    if letters.capitals == Some(true) {
                        text = text.to_uppercase();
                    }
                    let paint = if words.letters.link && words.letters.paint.is_none() {
                        Paint::mapped(LINK)
                    } else {
                        letters.paint.unwrap_or_else(|| Paint::mapped(TEXT_1))
                    };
                    Run {
                        text,
                        size: (letters.size.unwrap_or(18.) * body.scale).clamp(1., 4000.),
                        bold: letters.bold.unwrap_or(false),
                        italic: letters.italic.unwrap_or(false),
                        underline: letters.underline.unwrap_or(false) || words.letters.link,
                        struck: letters.struck.unwrap_or(false),
                        colour: self.palette.colour(&paint, None),
                        family: self.family(letters.family.as_deref()),
                    }
                })
                .collect();
            let worded = runs.iter().any(|run| !run.text.trim().is_empty());
            let size = runs.first().map_or(
                (line.end.unwrap_or(usual_size) * body.scale).clamp(1., 4000.),
                |run| run.size,
            );
            let bullet = match &level.mark {
                Some(Mark::Count(kind, start)) if worded => {
                    counts[line.level] += 1;
                    counts[line.level + 1..].fill(0);
                    Some(counted(start + counts[line.level] - 1, kind))
                }
                other => {
                    counts[line.level..].fill(0);
                    match other {
                        Some(Mark::Sign(sign)) if worded => {
                            Some(bullet_sign(sign, level.mark_family.as_deref()))
                        }
                        _ => None,
                    }
                }
            }
            .filter(|sign| !sign.is_empty())
            .map(|sign| Bullet {
                text: sign,
                colour: level
                    .mark_paint
                    .as_ref()
                    .map(|paint| self.palette.colour(paint, None))
                    .or(runs.first().map(|run| run.colour))
                    .unwrap_or(crate::slides::BLACK),
                scale: level.mark_scale.unwrap_or(1.).clamp(0.25, 4.),
            });
            let left = level.left.unwrap_or(0.);
            let indent = level.indent.unwrap_or(0.);
            // A bullet hangs before the text by what the first line stands
            // out of the others.
            let (left, hang) = match &bullet {
                Some(_) if indent < 0. => (left, -indent),
                _ => ((left + indent).max(0.), 0.),
            };
            let (leading, fixed) = match level.leading {
                Some(Space::Points(points)) => ((points * body.scale).max(1.), true),
                Some(Space::Share(by)) => (1.2 * (by - body.tighter).clamp(0.5, 5.), false),
                None => (1.2 * (1. - body.tighter), false),
            };
            let gap = |space: &Option<Space>| match space {
                Some(Space::Points(points)) => points.max(0.),
                Some(Space::Share(by)) => (by * size * 1.2).max(0.),
                None => 0.,
            };
            text.paragraphs.push(Paragraph {
                runs,
                align: level.align.unwrap_or_default(),
                left: left.max(0.),
                hang: hang.max(0.),
                bullet,
                leading,
                fixed,
                before: gap(&level.before),
                after: gap(&level.after),
                size,
            });
        }
        text
    }

    /// The colour of all the text of a shape that says none, as the first
    /// level of a list.
    fn inked(paint: Option<&Paint>, bold: Option<bool>) -> List {
        let mut list = List::default();
        for level in &mut list.0 {
            level.letters.paint = paint.cloned();
            level.letters.bold = bold;
        }
        list
    }

    fn table(&self, raw: &RawTable, frame: &Frame) -> Table {
        let look = raw.style.as_ref().and_then(|style| {
            self.looks
                .get(style)
                .cloned()
                .or_else(|| (style == USUAL_LOOK).then(usual_look))
        });
        let wide: f32 = raw.columns.iter().sum();
        let by = if wide > 0. && frame.w > 0. {
            frame.w / wide
        } else {
            1.
        };
        let last = raw.rows.len().saturating_sub(1);
        let rows = raw
            .rows
            .iter()
            .enumerate()
            .map(|(down, (height, cells))| {
                let mut across = 0;
                let cells = cells
                    .iter()
                    .filter(|cell| !cell.covered)
                    .map(|cell| {
                        let column = across;
                        across += cell.span;
                        let washes: Vec<&Wash> = look
                            .iter()
                            .flat_map(|look| {
                                let banded = raw.bands
                                    && down >= usize::from(raw.first_row)
                                    && (down - usize::from(raw.first_row)) % 2 == 0;
                                [
                                    (raw.first_row && down == 0).then_some(&look.first_row),
                                    (raw.last_row && down == last).then_some(&look.last_row),
                                    (raw.first_column && column == 0).then_some(&look.first_column),
                                    (raw.last_column && across >= raw.columns.len())
                                        .then_some(&look.last_column),
                                    banded.then_some(&look.band),
                                    Some(&look.whole),
                                ]
                            })
                            .flatten()
                            .collect();
                        let first = |pick: fn(&Wash) -> Option<&Paint>| {
                            washes.iter().find_map(|wash| pick(wash))
                        };
                        let fill = match &cell.fill {
                            Some(RawFill::Solid(paint)) => Some(self.palette.colour(paint, None)),
                            Some(RawFill::Blend(paint, ..)) => {
                                Some(self.palette.colour(paint, None))
                            }
                            Some(_) => None,
                            None => first(|wash| wash.fill.as_ref())
                                .map(|paint| self.palette.colour(paint, None)),
                        };
                        let inked = Self::inked(
                            first(|wash| wash.paint.as_ref()),
                            washes.iter().find_map(|wash| wash.bold),
                        );
                        let text = cell.body.as_ref().map_or_else(Text::default, |body| {
                            let mut chain = vec![&body.list, &inked];
                            chain.extend(self.master.map(|master| &master.sheet.other));
                            chain.push(self.usual);
                            let mut room = cell.room.clone();
                            room.under(&body.room);
                            self.text(body, &chain, &room)
                        });
                        Cell {
                            span: cell.span,
                            fill,
                            text,
                        }
                    })
                    .collect();
                Row {
                    height: *height,
                    cells,
                }
            })
            .collect();
        Table {
            columns: raw.columns.iter().map(|column| column * by).collect(),
            rows,
            line: Some(match look.as_ref().and_then(|look| look.line.as_ref()) {
                Some(paint) => self.palette.colour(paint, None),
                None => self.palette.colour(&Paint::mapped(TEXT_1), None) & !0xff | 0x66,
            }),
        }
    }

    /// A shape of a slide as it is drawn, with what its placeholders in the
    /// layout and in the master say where it says nothing.
    fn settle(
        &self,
        raw: &Raw,
        layout: Option<&Raw>,
        master: Option<&Raw>,
        deck: &mut Deck,
    ) -> Option<Shape> {
        let above = [layout, master];
        let above = || above.iter().flatten();
        let mut frame = raw
            .frame
            .or_else(|| above().find_map(|above| above.frame))?;
        let form = raw
            .form
            .or_else(|| above().find_map(|above| above.form))
            .unwrap_or(Form::Box);
        let holder_fill = raw
            .style_fill
            .as_ref()
            .map(|paint| self.palette.colour(paint, None));
        let said_fill = raw
            .fill
            .as_ref()
            .or_else(|| above().find_map(|above| above.fill.as_ref()));
        let mut fill = match said_fill {
            Some(fill) => self.fill(fill, &frame, holder_fill, deck),
            None if raw.picture => Fill::None,
            None => holder_fill.map_or(Fill::None, Fill::Solid),
        };
        let said_line = raw
            .line
            .as_ref()
            .or_else(|| above().find_map(|above| above.line.as_ref()));
        let styled_line = raw
            .style_line
            .as_ref()
            .map(|(paint, width)| (self.palette.colour(paint, None), *width));
        let mut line = match said_line {
            Some(line) if line.none => None,
            Some(line) => line
                .paint
                .as_ref()
                .map(|paint| {
                    self.palette
                        .colour(paint, styled_line.map(|(colour, _)| colour))
                })
                .or(styled_line.map(|(colour, _)| colour))
                .map(|colour| {
                    let width = line.width.or(styled_line.map(|(_, width)| width));
                    (colour, width.unwrap_or(0.75).clamp(0.25, 200.))
                }),
            None => styled_line,
        };

        let mut inside = Inside::Nothing;
        if let Some(table) = &raw.table {
            inside = Inside::Table(self.table(table, &frame));
        } else if let Some(body) = &raw.body {
            let inked = Self::inked(raw.style_text.as_ref(), None);
            let mut chain = vec![&body.list, &inked];
            chain.extend(above().filter_map(|above| above.body.as_ref().map(|body| &body.list)));
            if let Some(master) = self.master {
                chain.push(match raw.holder.as_ref().map(Holder::family) {
                    Some("title") => &master.sheet.title,
                    Some("body") => &master.sheet.body,
                    _ => &master.sheet.other,
                });
            }
            chain.push(self.usual);
            let mut room = body.room.clone();
            for above in above().filter_map(|above| above.body.as_ref()) {
                room.under(&above.room);
            }
            let text = self.text(body, &chain, &room);
            if !text.is_empty() {
                inside = Inside::Text(text);
            }
        }

        let round = match form {
            Form::Round(by) => Round::By(by * frame.w.min(frame.h)),
            Form::Ellipse => Round::Full,
            Form::Line => {
                // A straight line is a box as thin as the line is wide. One
                // that slants is left out.
                let (colour, width) = line.take()?;
                if frame.w.min(frame.h) > 1. {
                    return None;
                }
                if frame.h <= frame.w {
                    frame.y -= width / 2.;
                    frame.h = width;
                } else {
                    frame.x -= width / 2.;
                    frame.w = width;
                }
                fill = Fill::Solid(colour);
                Round::Square
            }
            // A shape that is drawn another way would be a box that is not
            // there. With words in it, the box keeps them readable.
            Form::Other if inside == Inside::Nothing && !matches!(fill, Fill::Picture(_)) => {
                return None;
            }
            Form::Box | Form::Other => Round::Square,
        };
        if fill == Fill::None && line.is_none() && inside == Inside::Nothing {
            return None;
        }
        Some(Shape {
            frame,
            fill,
            line,
            round,
            inside,
        })
    }
}

/// The layouts, masters and themes read so far, by their part.
#[derive(Default)]
struct Known {
    layouts: HashMap<String, Rc<Layout>>,
    masters: HashMap<String, Rc<Master>>,
}

impl Known {
    fn master<R: std::io::Read + Seek>(
        &mut self,
        package: &mut Package<R>,
        part: &str,
    ) -> Option<Rc<Master>> {
        if let Some(known) = self.masters.get(part) {
            return Some(known.clone());
        }
        let (xml, _) = package.text(part)?;
        let relations = package.relations(part);
        let theme = relations
            .values()
            .find(|target| target.contains("theme/"))
            .and_then(|part| package.text(part))
            .map(|(xml, _)| theme(&xml))
            .unwrap_or_default();
        let master = Rc::new(Master {
            sheet: sheet(&xml, &relations),
            theme,
        });
        self.masters.insert(part.to_string(), master.clone());
        Some(master)
    }

    fn layout<R: std::io::Read + Seek>(
        &mut self,
        package: &mut Package<R>,
        part: &str,
    ) -> Option<Rc<Layout>> {
        if let Some(known) = self.layouts.get(part) {
            return Some(known.clone());
        }
        let (xml, _) = package.text(part)?;
        let relations = package.relations(part);
        let master = relations
            .values()
            .find(|target| target.contains("slideMasters/"))
            .and_then(|part| self.master(package, part));
        let layout = Rc::new(Layout {
            sheet: sheet(&xml, &relations),
            master,
        });
        self.layouts.insert(part.to_string(), layout.clone());
        Some(layout)
    }
}

fn slide<R: std::io::Read + Seek>(
    package: &mut Package<R>,
    part: &str,
    known: &mut Known,
    usual: &List,
    looks: &HashMap<String, Look>,
    number: usize,
    deck: &mut Deck,
) -> Option<Slide> {
    let (xml, _) = package.text(part)?;
    let relations = package.relations(part);
    let own = sheet(&xml, &relations);
    let layout = relations
        .values()
        .find(|target| target.contains("slideLayouts/"))
        .cloned()
        .and_then(|part| known.layout(package, &part));
    let master = layout.as_ref().and_then(|layout| layout.master.clone());
    let no_theme = Theme::default();
    let theme = master.as_ref().map_or(&no_theme, |master| &master.theme);
    let scene = Scene {
        palette: Palette {
            theme: theme.colours,
            map: own
                .map
                .or(layout.as_ref().and_then(|layout| layout.sheet.map))
                .or(master.as_ref().and_then(|master| master.sheet.map))
                .unwrap_or(USUAL_MAP),
        },
        theme,
        usual,
        master: master.as_deref(),
        looks,
        number,
        width: deck.size.0,
    };
    let whole = Frame {
        x: 0.,
        y: 0.,
        w: deck.size.0,
        h: deck.size.1,
    };
    let ground = own
        .ground
        .as_ref()
        .or(layout
            .as_ref()
            .and_then(|layout| layout.sheet.ground.as_ref()))
        .or(master
            .as_ref()
            .and_then(|master| master.sheet.ground.as_ref()))
        .map(|ground| scene.fill(ground, &whole, None, deck))
        .filter(|ground| *ground != Fill::None)
        .unwrap_or(Fill::Solid(WHITE));

    let mut shapes = Vec::new();
    // What a master and a layout draw themselves stands behind the slide.
    // Their placeholders are not drawn: they are where a slide looks things
    // up.
    if own.shows_master {
        let layout_shows = layout
            .as_ref()
            .is_none_or(|layout| layout.sheet.shows_master);
        let behind = master
            .iter()
            .filter(|_| layout_shows)
            .flat_map(|master| &master.sheet.shapes)
            .chain(layout.iter().flat_map(|layout| &layout.sheet.shapes))
            .filter(|raw| raw.holder.is_none());
        for raw in behind {
            shapes.extend(scene.settle(raw, None, None, deck));
        }
    }
    for raw in &own.shapes {
        let in_layout = raw.holder.as_ref().and_then(|holder| {
            layout
                .as_ref()
                .and_then(|layout| in_layout(&layout.sheet.shapes, holder))
        });
        let in_master = raw.holder.as_ref().and_then(|holder| {
            let holder = in_layout
                .and_then(|above| above.holder.as_ref())
                .unwrap_or(holder);
            master
                .as_ref()
                .and_then(|master| in_master(&master.sheet.shapes, holder))
        });
        shapes.extend(scene.settle(raw, in_layout, in_master, deck));
    }
    shapes.truncate(MOST_SHAPES);
    Some(Slide { ground, shapes })
}

/// A presentation that is open: what its slides have in common, and the
/// part each of them is in. A slide is read from its own part when it is
/// asked for, whatever was read before it. The layouts and masters it
/// names are read with the first slide that names them.
struct Opened<'a, R: std::io::Read + Seek> {
    package: &'a mut Package<R>,
    size: (f32, f32),
    /// The part of each slide, in the order of the presentation.
    parts: Vec<String>,
    /// The presentation has more slides than are taken.
    cut: bool,
    /// What the presentation says of any text.
    usual: List,
    looks: HashMap<String, Look>,
    known: Known,
}

impl<'a, R: std::io::Read + Seek> Opened<'a, R> {
    /// `None` when the file is no presentation.
    fn new(package: &'a mut Package<R>) -> Option<Self> {
        const SHOW: &str = "ppt/presentation.xml";
        let (show, _) = package.text(SHOW)?;
        let relations = package.relations(SHOW);
        let tree = Element::parse(&show);
        let root = tree.child("p:presentation")?;
        let side = |name: &str, usual: f32| {
            root.child("p:sldSz")
                .and_then(|size| points(size, name))
                .filter(|side| (10. ..=20_000.).contains(side))
                .unwrap_or(usual)
        };
        let mut parts = root
            .child("p:sldIdLst")
            .into_iter()
            .flat_map(|slides| slides.all("p:sldId"))
            .filter_map(|slide| relations.get(&*slide.get("r:id")?));
        let taken: Vec<String> = parts.by_ref().take(MOST_SLIDES).cloned().collect();
        let cut = parts.next().is_some();
        let looks = package
            .text("ppt/tableStyles.xml")
            .map(|(xml, _)| looks(&xml))
            .unwrap_or_default();
        Some(Opened {
            size: (side("cx", 720.), side("cy", 540.)),
            parts: taken,
            cut,
            usual: list(root.child("p:defaultTextStyle")),
            looks,
            known: Known::default(),
            package,
        })
    }
}

impl<R: std::io::Read + Seek> Reader for Opened<'_, R> {
    fn size(&self) -> (f32, f32) {
        self.size
    }

    /// Every slide is a part of its own, so the presentation says how
    /// many there are before one is read.
    fn find(&mut self) -> (usize, Option<bool>) {
        (self.parts.len(), Some(!self.cut))
    }

    fn slide(&mut self, index: usize, deck: &mut Deck) -> Slide {
        self.parts
            .get(index)
            .and_then(|part| {
                slide(
                    self.package,
                    part,
                    &mut self.known,
                    &self.usual,
                    &self.looks,
                    index + 1,
                    deck,
                )
            })
            .unwrap_or_else(|| Slide {
                ground: Fill::Solid(WHITE),
                shapes: Vec::new(),
            })
    }
}

/// Opens a presentation for `serve`, which asks it for the slides it
/// wants for as long as it wants any. `None` when the file is not one.
pub fn open(path: &Path, serve: &mut dyn FnMut(&mut dyn Reader)) -> Option<()> {
    let file = BufReader::new(File::open(path).ok()?);
    let mut package = Package::open(file)?;
    serve(&mut Opened::new(&mut package)?);
    Some(())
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

    /// The presentation read in one go.
    fn deck<R: std::io::Read + Seek>(package: &mut Package<R>) -> Option<Deck> {
        Some(crate::slides::whole(&mut Opened::new(package)?))
    }

    fn relations(of: &[(&str, &str)]) -> String {
        let lines: String = of
            .iter()
            .map(|(id, target)| format!(r#"<Relationship Id="{id}" Target="{target}"/>"#))
            .collect();
        format!("<Relationships>{lines}</Relationships>")
    }

    const THEME_XML: &str = r#"<a:theme><a:themeElements><a:clrScheme name="x">
        <a:dk1><a:sysClr val="windowText" lastClr="101010"/></a:dk1>
        <a:lt1><a:srgbClr val="FAFAFA"/></a:lt1>
        <a:dk2><a:srgbClr val="1F2A44"/></a:dk2><a:lt2><a:srgbClr val="EEEEEE"/></a:lt2>
        <a:accent1><a:srgbClr val="3366CC"/></a:accent1><a:accent2><a:srgbClr val="CC3333"/></a:accent2>
        </a:clrScheme><a:fontScheme><a:majorFont><a:latin typeface="Georgia"/></a:majorFont>
        <a:minorFont><a:latin typeface="Verdana"/></a:minorFont></a:fontScheme>
        </a:themeElements></a:theme>"#;

    const MASTER_XML: &str = r#"<p:sldMaster><p:cSld>
        <p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg><p:spTree>
        <p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
          <p:spPr><a:xfrm><a:off x="127000" y="254000"/><a:ext cx="8890000" cy="1270000"/></a:xfrm></p:spPr>
          <p:txBody><a:bodyPr anchor="ctr"/><a:p><a:r><a:t>Click to edit</a:t></a:r></a:p></p:txBody></p:sp>
        <p:sp><p:nvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr>
          <p:spPr><a:xfrm><a:off x="127000" y="1778000"/><a:ext cx="8890000" cy="3810000"/></a:xfrm></p:spPr>
          <p:txBody><a:bodyPr/><a:p><a:r><a:t>Click to edit</a:t></a:r></a:p></p:txBody></p:sp>
        <p:sp><p:nvSpPr><p:nvPr/></p:nvSpPr>
          <p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="9144000" cy="127000"/></a:xfrm>
          <a:solidFill><a:schemeClr val="accent1"/></a:solidFill></p:spPr></p:sp>
        </p:spTree></p:cSld>
        <p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2"/>
        <p:txStyles><p:titleStyle><a:lvl1pPr algn="ctr"><a:defRPr sz="4400" b="1">
            <a:solidFill><a:schemeClr val="tx2"/></a:solidFill><a:latin typeface="+mj-lt"/></a:defRPr></a:lvl1pPr></p:titleStyle>
          <p:bodyStyle>
            <a:lvl1pPr marL="342900" indent="-342900"><a:spcBef><a:spcPct val="20000"/></a:spcBef>
              <a:buFont typeface="Arial"/><a:buChar char="&#8226;"/>
              <a:defRPr sz="3200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill></a:defRPr></a:lvl1pPr>
            <a:lvl2pPr marL="742950" indent="-285750"><a:buFont typeface="Arial"/><a:buChar char="&#8211;"/>
              <a:defRPr sz="2800"/></a:lvl2pPr>
          </p:bodyStyle><p:otherStyle><a:lvl1pPr><a:defRPr sz="1800"/></a:lvl1pPr></p:otherStyle></p:txStyles>
        </p:sldMaster>"#;

    const LAYOUT_XML: &str = r#"<p:sldLayout><p:cSld><p:spTree>
        <p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr/>
          <p:txBody><a:bodyPr/><a:lstStyle><a:lvl1pPr algn="l"><a:defRPr sz="3600"/></a:lvl1pPr></a:lstStyle>
          <a:p/></p:txBody></p:sp>
        <p:sp><p:nvSpPr><p:nvPr><p:ph idx="1"/></p:nvPr></p:nvSpPr>
          <p:spPr><a:xfrm><a:off x="254000" y="1905000"/><a:ext cx="4445000" cy="3175000"/></a:xfrm></p:spPr>
          <p:txBody><a:bodyPr/><a:p/></p:txBody></p:sp>
        <p:pic><p:nvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId9"/></p:blipFill>
          <p:spPr><a:xfrm><a:off x="8255000" y="6223000"/><a:ext cx="635000" cy="381000"/></a:xfrm></p:spPr></p:pic>
        </p:spTree></p:cSld></p:sldLayout>"#;

    fn show(slides: &[&str]) -> Package<Cursor<Vec<u8>>> {
        let ids: String = (1..=slides.len())
            .map(|number| format!(r#"<p:sldId id="{}" r:id="rId{number}"/>"#, 255 + number))
            .collect();
        let presentation = format!(
            r#"<p:presentation><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/>
            <p:defaultTextStyle><a:lvl1pPr><a:defRPr sz="1800"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill>
            </a:defRPr></a:lvl1pPr></p:defaultTextStyle></p:presentation>"#
        );
        let targets: Vec<(String, String)> = (1..=slides.len())
            .map(|number| (format!("rId{number}"), format!("slides/slide{number}.xml")))
            .collect();
        let targets: Vec<(&str, &str)> = targets
            .iter()
            .map(|(id, target)| (id.as_str(), target.as_str()))
            .collect();
        let mut parts: Vec<(String, String)> = vec![
            ("ppt/presentation.xml".into(), presentation),
            (
                "ppt/_rels/presentation.xml.rels".into(),
                relations(&targets),
            ),
            ("ppt/theme/theme1.xml".into(), THEME_XML.into()),
            (
                "ppt/slideMasters/slideMaster1.xml".into(),
                MASTER_XML.into(),
            ),
            (
                "ppt/slideMasters/_rels/slideMaster1.xml.rels".into(),
                relations(&[("rId1", "../theme/theme1.xml")]),
            ),
            (
                "ppt/slideLayouts/slideLayout1.xml".into(),
                LAYOUT_XML.into(),
            ),
            (
                "ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(),
                relations(&[
                    ("rId1", "../slideMasters/slideMaster1.xml"),
                    ("rId9", "../media/logo.png"),
                ]),
            ),
            ("ppt/media/logo.png".into(), "png".into()),
            ("ppt/media/photo.jpeg".into(), "jpeg".into()),
        ];
        for (index, slide) in slides.iter().enumerate() {
            let number = index + 1;
            parts.push((format!("ppt/slides/slide{number}.xml"), slide.to_string()));
            parts.push((
                format!("ppt/slides/_rels/slide{number}.xml.rels"),
                relations(&[
                    ("rId1", "../slideLayouts/slideLayout1.xml"),
                    ("rId2", "../media/photo.jpeg"),
                    ("rId3", "../media/drawing.emf"),
                ]),
            ));
        }
        let parts: Vec<(&str, &str)> = parts
            .iter()
            .map(|(name, text)| (name.as_str(), text.as_str()))
            .collect();
        package(&parts)
    }

    fn text_of(shape: &Shape) -> &Text {
        match &shape.inside {
            Inside::Text(text) => text,
            other => panic!("no text: {other:?}"),
        }
    }

    #[test]
    fn a_placeholder_takes_from_its_layout_and_its_master_what_it_leaves_unsaid() {
        let mut package = show(&[r#"<p:sld><p:cSld><p:spTree>
            <p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr/>
              <p:txBody><a:bodyPr/><a:p><a:r><a:t>Results</a:t></a:r></a:p></p:txBody></p:sp>
            <p:sp><p:nvSpPr><p:nvPr><p:ph idx="1"/></p:nvPr></p:nvSpPr><p:spPr/>
              <p:txBody><a:bodyPr><a:normAutofit fontScale="50000" lnSpcReduction="10000"/></a:bodyPr>
              <a:p><a:r><a:t>First</a:t></a:r></a:p>
              <a:p><a:pPr lvl="1"/><a:r><a:rPr b="1" sz="2000"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:rPr>
                <a:t>Second</a:t></a:r><a:r><a:rPr/><a:t> and more</a:t></a:r></a:p>
              <a:p><a:pPr><a:buNone/></a:pPr><a:r><a:t>Plain</a:t></a:r></a:p>
              <a:p><a:endParaRPr sz="1200"/></a:p></p:txBody></p:sp>
            </p:spTree></p:cSld></p:sld>"#]);
        let deck = deck(&mut package).unwrap();
        assert_eq!(deck.size, (720., 540.));
        let slide = &deck.slides[0];
        // The white of the theme through the map of the master.
        assert_eq!(slide.ground, Fill::Solid(0xFAFAFAFF));
        // The bar of the master and the picture of the layout stand behind,
        // and their placeholders do not show.
        assert_eq!(slide.shapes.len(), 4);
        assert_eq!(slide.shapes[0].fill, Fill::Solid(0x3366CCFF));
        assert_eq!(slide.shapes[0].frame.h, 10.);
        assert_eq!(slide.shapes[1].fill, Fill::Picture(0));
        assert_eq!(deck.pictures[0].part, "ppt/media/logo.png");
        assert!((deck.pictures[0].share - 50. / 720.).abs() < 1e-4);

        // The title: where the master has it, as large as the layout says,
        // in the colour, the weight and the family the master gives titles.
        let title = &slide.shapes[2];
        assert_eq!(
            title.frame,
            Frame {
                x: 10.,
                y: 20.,
                w: 700.,
                h: 100.
            }
        );
        let text = text_of(title);
        assert_eq!(text.anchor, Anchor::Middle);
        assert_eq!(text.paragraphs[0].align, Align::Left);
        let run = &text.paragraphs[0].runs[0];
        assert_eq!(
            (run.text.as_str(), run.size, run.bold),
            ("Results", 36., true)
        );
        assert_eq!(run.colour, 0x1F2A44FF);
        assert_eq!(run.family.as_deref(), Some("Georgia"));

        // The body: where the layout has it, with the bullets, the indents
        // and the sizes of the master, made smaller as the slide asks.
        let body = &slide.shapes[3];
        assert_eq!((body.frame.x, body.frame.w), (20., 350.));
        let text = text_of(body);
        let first = &text.paragraphs[0];
        assert_eq!(first.bullet.as_ref().unwrap().text, "\u{2022}");
        assert_eq!((first.left, first.hang), (27., 27.));
        assert_eq!(
            (first.runs[0].size, first.runs[0].colour),
            (16., 0x101010FF)
        );
        assert_eq!(first.runs[0].family.as_deref(), Some("Verdana"));
        assert!((first.leading - 1.2 * 0.9).abs() < 1e-4 && !first.fixed);
        assert!((first.before - 0.2 * 16. * 1.2).abs() < 1e-3);
        let second = &text.paragraphs[1];
        assert_eq!(second.bullet.as_ref().unwrap().text, "\u{2013}");
        assert_eq!((second.left, second.hang), (58.5, 22.5));
        assert_eq!(
            (
                second.runs[0].size,
                second.runs[0].bold,
                second.runs[0].colour
            ),
            (10., true, 0xFF0000FF)
        );
        assert_eq!((second.runs[1].size, second.runs[1].bold), (14., false));
        // One that says it has no bullet starts where the bullet would.
        let plain = &text.paragraphs[2];
        assert_eq!(
            (plain.bullet.as_ref(), plain.left, plain.hang),
            (None, 0., 0.)
        );
        // An empty one has no bullet, and the height its end says.
        assert_eq!(
            (text.paragraphs[3].bullet.as_ref(), text.paragraphs[3].size),
            (None, 6.)
        );
    }

    #[test]
    fn a_slide_says_its_own_ground_its_own_colours_and_hides_what_is_behind() {
        let mut package = show(&[
            r#"<p:sld showMasterSp="0"><p:cSld><p:bg><p:bgPr><a:gradFill><a:gsLst>
              <a:gs pos="100000"><a:srgbClr val="000000"/></a:gs>
              <a:gs pos="0"><a:schemeClr val="accent2"><a:lumMod val="50000"/></a:schemeClr></a:gs>
            </a:gsLst><a:lin ang="5400000"/></a:gradFill></p:bgPr></p:bg><p:spTree>
            <p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr/>
              <p:txBody><a:bodyPr/><a:p><a:r><a:rPr cap="all"/><a:t>Dark</a:t></a:r></a:p></p:txBody></p:sp>
            </p:spTree></p:cSld><p:clrMapOvr><a:overrideClrMapping bg1="dk1" tx1="lt1" bg2="dk2" tx2="lt2"/></p:clrMapOvr></p:sld>"#,
            r#"<p:sld><p:cSld><p:bg><p:bgPr><a:blipFill><a:blip r:embed="rId2"/></a:blipFill></p:bgPr></p:bg>
            <p:spTree/></p:cSld></p:sld>"#,
        ]);
        let deck = deck(&mut package).unwrap();
        let dark = &deck.slides[0];
        assert_eq!(dark.ground, Fill::Blend(0x661919FF, 0x000000FF, 90.));
        assert_eq!(dark.shapes.len(), 1);
        let run = &text_of(&dark.shapes[0]).paragraphs[0].runs[0];
        // The second colour of text is the light one on this slide.
        assert_eq!((run.text.as_str(), run.colour), ("DARK", 0xEEEEEEFF));
        // A picture for a ground, and the shapes behind again.
        assert_eq!(deck.slides[1].ground, Fill::Picture(0));
        assert_eq!(deck.pictures[0].part, "ppt/media/photo.jpeg");
        assert_eq!(deck.pictures[0].share, 1.);
        assert_eq!(deck.slides[1].shapes.len(), 2);
    }

    #[test]
    fn shapes_stand_where_their_groups_put_them() {
        let mut package = show(&[r#"<p:sld><p:cSld><p:spTree>
            <p:grpSp><p:grpSpPr><a:xfrm><a:off x="1270000" y="1270000"/><a:ext cx="2540000" cy="1270000"/>
                <a:chOff x="0" y="0"/><a:chExt cx="5080000" cy="2540000"/></a:xfrm></p:grpSpPr>
              <p:sp><p:spPr><a:xfrm><a:off x="2540000" y="1270000"/><a:ext cx="2540000" cy="1270000"/></a:xfrm>
                <a:prstGeom prst="roundRect"><a:avLst><a:gd name="adj" fmla="val 25000"/></a:avLst></a:prstGeom>
                <a:ln w="25400"><a:solidFill><a:srgbClr val="00FF00"><a:alpha val="50000"/></a:srgbClr></a:solidFill></a:ln></p:spPr>
                <p:style><a:lnRef idx="2"><a:schemeClr val="accent1"/></a:lnRef>
                  <a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef>
                  <a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></p:style>
                <p:txBody><a:bodyPr lIns="0" wrap="none" anchor="b"/><a:p><a:pPr algn="ctr"/><a:r><a:t>Box</a:t></a:r></a:p></p:txBody></p:sp>
              <p:grpSp><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="1270000"/>
                  <a:chOff x="1270000" y="0"/><a:chExt cx="1270000" cy="1270000"/></a:xfrm></p:grpSpPr>
                <p:sp><p:spPr><a:xfrm><a:off x="1270000" y="0"/><a:ext cx="1270000" cy="1270000"/></a:xfrm>
                  <a:prstGeom prst="ellipse"/><a:solidFill><a:srgbClr val="112233"/></a:solidFill></p:spPr></p:sp>
              </p:grpSp>
            </p:grpSp>
            <p:cxnSp><p:spPr><a:xfrm><a:off x="0" y="2540000"/><a:ext cx="1270000" cy="0"/></a:xfrm>
              <a:prstGeom prst="line"/><a:ln w="25400"><a:solidFill><a:srgbClr val="0000FF"/></a:solidFill></a:ln></p:spPr></p:cxnSp>
            <p:sp><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="1270000"/></a:xfrm>
              <a:prstGeom prst="rightArrow"/><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></p:spPr></p:sp>
            <p:sp><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="1270000"/></a:xfrm>
              <a:prstGeom prst="rightArrow"/><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></p:spPr>
              <p:txBody><a:bodyPr/><a:p><a:r><a:t>Next</a:t></a:r></a:p></p:txBody></p:sp>
            <mc:AlternateContent><mc:Choice Requires="a14"><p:sp><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="12700" cy="12700"/></a:xfrm>
                <a:solidFill><a:srgbClr val="ABCDEF"/></a:solidFill></p:spPr></p:sp></mc:Choice>
              <mc:Fallback><p:pic><p:blipFill><a:blip r:embed="rId2"/><a:srcRect l="10000" b="25000"/></p:blipFill>
                <p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="4572000" cy="127000"/></a:xfrm></p:spPr></p:pic></mc:Fallback>
            </mc:AlternateContent>
            <p:pic><p:blipFill><a:blip r:embed="rId3"/></p:blipFill>
              <p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="127000" cy="127000"/></a:xfrm></p:spPr></p:pic>
            </p:spTree></p:cSld></p:sld>"#]);
        let deck = deck(&mut package).unwrap();
        // After the two the master and the layout put behind.
        let shapes = &deck.slides[0].shapes[2..];
        assert_eq!(shapes.len(), 5);
        // Half as large as written, and moved with the group.
        let boxed = &shapes[0];
        assert_eq!(
            boxed.frame,
            Frame {
                x: 200.,
                y: 150.,
                w: 100.,
                h: 50.
            }
        );
        assert_eq!(boxed.round, Round::By(12.5));
        // The fill of its style, its own line, and the text colour of the
        // style over what the presentation says of any text.
        assert_eq!(boxed.fill, Fill::Solid(0x3366CCFF));
        assert_eq!(boxed.line, Some((0x00FF0080, 2.)));
        let text = text_of(boxed);
        assert_eq!(
            (text.anchor, text.wraps, text.insets[0]),
            (Anchor::Bottom, false, 0.)
        );
        assert_eq!(text.paragraphs[0].align, Align::Centre);
        assert_eq!(text.paragraphs[0].runs[0].colour, 0xFAFAFAFF);
        // A group in the group.
        assert_eq!(
            (shapes[1].frame, shapes[1].round),
            (
                Frame {
                    x: 100.,
                    y: 100.,
                    w: 50.,
                    h: 50.
                },
                Round::Full
            )
        );
        // A straight line is a thin box. An arrow is left out, unless it
        // has words, which stay readable on its colour.
        assert_eq!(
            (shapes[2].frame, shapes[2].fill),
            (
                Frame {
                    x: 0.,
                    y: 199.,
                    w: 100.,
                    h: 2.
                },
                Fill::Solid(0x0000FFFF)
            )
        );
        assert_eq!(shapes[3].fill, Fill::Solid(0xFF0000FF));
        assert_eq!(text_of(&shapes[3]).paragraphs[0].runs[0].text, "Next");
        // What an older PowerPoint would draw, cut as the slide says. A
        // drawing of a kind that is not decoded is left out.
        assert_eq!(shapes[4].fill, Fill::Picture(1));
        assert_eq!(deck.pictures[1].crop, [0.1, 0., 0., 0.25]);
        assert_eq!(deck.pictures[1].share, 0.5);
    }

    #[test]
    fn lists_count_and_a_table_is_a_grid() {
        let mut package = show(&[r#"<p:sld><p:cSld><p:spTree>
            <p:sp><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="1270000"/></a:xfrm></p:spPr>
              <p:txBody><a:bodyPr/>
              <a:p><a:pPr marL="457200" indent="-457200"><a:buAutoNum type="alphaLcParenR"/></a:pPr><a:r><a:t>one</a:t></a:r></a:p>
              <a:p><a:pPr marL="457200" indent="-457200"><a:buAutoNum type="alphaLcParenR"/></a:pPr><a:r><a:t>two</a:t></a:r><a:br/>
                <a:fld type="slidenum"><a:rPr/><a:t>‹#›</a:t></a:fld></a:p>
              <a:p><a:r><a:t>break</a:t></a:r></a:p>
              <a:p><a:pPr><a:buAutoNum type="arabicPeriod" startAt="4"/></a:pPr>
                <a:r><a:rPr u="sng"><a:hlinkClick r:id="rId7"/></a:rPr><a:t>link</a:t></a:r></a:p>
              </p:txBody></p:sp>
            <p:graphicFrame><p:xfrm><a:off x="0" y="0"/><a:ext cx="2540000" cy="1270000"/></p:xfrm>
              <a:graphic><a:graphicData><a:tbl><a:tblPr firstRow="1" bandRow="1">
                <a:tableStyleId>{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}</a:tableStyleId></a:tblPr>
              <a:tblGrid><a:gridCol w="2540000"/><a:gridCol w="2540000"/></a:tblGrid>
              <a:tr h="381000"><a:tc gridSpan="2"><a:txBody><a:bodyPr/><a:p><a:r><a:t>Head</a:t></a:r></a:p></a:txBody></a:tc>
                <a:tc hMerge="1"><a:txBody><a:bodyPr/><a:p/></a:txBody></a:tc></a:tr>
              <a:tr h="381000"><a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>a</a:t></a:r></a:p></a:txBody></a:tc>
                <a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>b</a:t></a:r></a:p></a:txBody>
                  <a:tcPr anchor="ctr" marL="0"><a:solidFill><a:srgbClr val="FFFF00"/></a:solidFill></a:tcPr></a:tc></a:tr>
              </a:tbl></a:graphicData></a:graphic></p:graphicFrame>
            <p:graphicFrame><p:xfrm><a:off x="0" y="0"/><a:ext cx="2540000" cy="1270000"/></p:xfrm>
              <a:graphic><a:graphicData><c:chart r:id="rId5"/></a:graphicData></a:graphic></p:graphicFrame>
            </p:spTree></p:cSld></p:sld>"#]);
        let deck = deck(&mut package).unwrap();
        let shapes = &deck.slides[0].shapes[2..];
        assert_eq!(shapes.len(), 2);
        let text = text_of(&shapes[0]);
        let bullets: Vec<Option<&str>> = text
            .paragraphs
            .iter()
            .map(|paragraph| paragraph.bullet.as_ref().map(|bullet| bullet.text.as_str()))
            .collect();
        assert_eq!(bullets, [Some("a)"), Some("b)"), None, Some("4.")]);
        assert_eq!(
            (text.paragraphs[0].left, text.paragraphs[0].hang),
            (36., 36.)
        );
        let texts: Vec<&str> = text.paragraphs[1]
            .runs
            .iter()
            .map(|run| run.text.as_str())
            .collect();
        assert_eq!(texts, ["two", "\n", "1"]);
        let link = &text.paragraphs[3].runs[0];
        assert_eq!((link.underline, link.colour), (true, 0x0563C1FF));

        let Inside::Table(table) = &shapes[1].inside else {
            panic!("no table");
        };
        // As wide as its frame, whatever its columns add up to.
        assert_eq!(table.columns, [100., 100.]);
        assert_eq!(table.line, Some(0xFAFAFAFF));
        let head = &table.rows[0].cells;
        assert_eq!((head.len(), head[0].span), (1, 2));
        assert_eq!(head[0].fill, Some(0x3366CCFF));
        let run = &head[0].text.paragraphs[0].runs[0];
        assert_eq!((run.bold, run.colour), (true, 0xFAFAFAFF));
        let row = &table.rows[1].cells;
        // A band of the style, and a cell with a colour of its own.
        assert_eq!(row[0].fill, Some(changed(0x3366CC, &[(Change::Tint, 0.4)])));
        assert_eq!(row[1].fill, Some(0xFFFF00FF));
        assert_eq!(
            (row[1].text.anchor, row[1].text.insets[0]),
            (Anchor::Middle, 0.)
        );
        assert_eq!(row[0].text.paragraphs[0].runs[0].colour, 0x101010FF);
    }

    #[test]
    fn colours_change_as_the_file_says() {
        assert_eq!(changed(0x336699, &[]), 0x336699FF);
        assert_eq!(changed(0x000000, &[(Change::LumOff, 0.5)]), 0x808080FF);
        assert_eq!(
            changed(0xFF0000, &[(Change::LumMod, 0.5), (Change::Alpha, 0.5)]),
            0x80000080
        );
        assert_eq!(changed(0x0000FF, &[(Change::Tint, 0.2)]), 0xCCCCFFFF);
        assert_eq!(changed(0xFFFFFF, &[(Change::Shade, 0.5)]), 0x808080FF);
        for colour in [0x123456, 0xFEDCBA, 0x00FF7F, 0x808080, 0xFFFFFF] {
            assert_eq!(changed(colour, &[(Change::LumMod, 1.)]), colour << 8 | 0xff);
        }
        let palette = Palette {
            theme: Theme::default().colours,
            map: USUAL_MAP,
        };
        let holder = Paint {
            ink: Ink::Holder,
            changes: vec![(Change::Shade, 0.5)],
        };
        assert_eq!(palette.colour(&holder, Some(0x80808080)), 0x40404080);
        assert_eq!(
            paint_in(&Element::parse(
                r#"<a:prstClr val="red"/><a:srgbClr val="00FF00"/>"#
            ))
            .map(|paint| palette.colour(&paint, None)),
            Some(0xFF0000FF)
        );
    }

    #[test]
    fn a_long_presentation_shows_its_start_and_a_file_that_is_none_gives_nothing() {
        let slide = r#"<p:sld><p:cSld><p:spTree/></p:cSld></p:sld>"#;
        let slides = vec![slide; MOST_SLIDES + 2];
        let mut long = show(&slides);
        let mut long = Opened::new(&mut long).unwrap();
        assert_eq!(long.find(), (MOST_SLIDES, Some(false)));
        // No slides is a presentation still.
        let empty = deck(&mut show(&[])).unwrap();
        assert!(empty.slides.is_empty() && !empty.cut);
        assert!(deck(&mut package(&[("word/document.xml", "<w:document/>")])).is_none());
        // A slide whose part is missing is an empty one, not the end.
        let mut package = package(&[
            (
                "ppt/presentation.xml",
                r#"<p:presentation><p:sldIdLst><p:sldId r:id="rId1"/></p:sldIdLst></p:presentation>"#,
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                &relations(&[("rId1", "slides/gone.xml")]),
            ),
        ]);
        let lone = deck(&mut package).unwrap();
        assert_eq!(
            lone.slides,
            [Slide {
                ground: Fill::Solid(WHITE),
                shapes: Vec::new()
            }]
        );
    }

    #[test]
    fn a_slide_read_out_of_turn_is_the_slide_read_in_its_turn() {
        let plain = r#"<p:sld><p:cSld><p:spTree><p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
            <p:txBody><a:p><a:r><a:t>Said</a:t></a:r><a:fld type="slidenum"><a:t>9</a:t></a:fld></a:p></p:txBody>
            </p:sp></p:spTree></p:cSld></p:sld>"#;
        let pictured = r#"<p:sld><p:cSld><p:bg><p:bgPr><a:blipFill><a:blip r:embed="rId2"/></a:blipFill></p:bgPr></p:bg>
            <p:spTree/></p:cSld></p:sld>"#;
        let slides = [plain, pictured, plain];
        let in_turn = deck(&mut show(&slides)).unwrap();
        assert_eq!(in_turn.pictures.len(), 2);

        let mut package = show(&slides);
        let mut opened = Opened::new(&mut package).unwrap();
        // How many there are is known before one is read.
        assert_eq!(opened.find(), (3, Some(true)));
        let mut read = Deck {
            size: opened.size(),
            ..Deck::default()
        };
        for index in [1, 2, 0, 1] {
            let slide = opened.slide(index, &mut read);
            assert_eq!(
                crate::slides::named(&slide, &read.pictures),
                crate::slides::named(&in_turn.slides[index], &in_turn.pictures)
            );
        }
        // The pictures are listed as they were come upon, each once.
        assert_eq!(read.pictures.len(), 2);
        assert_eq!(read.pictures[0], in_turn.pictures[1]);
    }
}
